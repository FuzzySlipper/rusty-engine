use std::fs;
use std::path::PathBuf;
use std::process::Command;

use asset_catalog::{decode_catalog, AdmittedAssetCatalog};
use asset_import::*;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use core_space::{WorldPos, WorldVec};
use render_model::{
    pack_mesh_resources, AnimatedMeshAsset, CollisionResolution, MeshPayloadSource,
    MeshResourceEncoding, MESH_RESOURCE_MAGIC_V2,
};
use sha2::Digest;
use svc_collision::{
    Ray, StaticMeshAssetId, StaticMeshColliderAsset, StaticMeshColliderInstance,
    StaticMeshCollisionProjection, StaticMeshInstanceId, StaticMeshTransform,
};

const VALID: &str = r#"{
  "schemaVersion": 1,
  "name": "fixture-triangle",
  "positions": [0, 0, 0, 1, 0, 0, 0, 1, 0],
  "normals": [0, 0, 1, 0, 0, 1, 0, 0, 1],
  "indices": [0, 1, 2],
  "materials": [
    {"slot": 0, "name": "steel", "color": [0.5, 0.6, 0.7, 1], "texture": "steel-plate"}
  ],
  "groups": [{"materialSlot": 0, "start": 0, "count": 3}],
  "collision": "aabbFallback"
}"#;

const TEXTURED_VALID: &str = r#"{
  "schemaVersion": 1,
  "name": "textured-triangle",
  "positions": [0, 0, 0, 1, 0, 0, 0, 1, 0],
  "normals": [0, 0, 1, 0, 0, 1, 0, 0, 1],
  "uvs": [0, 0, 1, 0, 0, 1],
  "indices": [0, 1, 2],
  "materials": [
    {"slot": 0, "name": "checker", "color": [1, 1, 1, 1], "texture": "checker"}
  ],
  "groups": [{"materialSlot": 0, "start": 0, "count": 3}],
  "collision": "visualOnly"
}"#;

const ANIMATED_GLB: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
));

const LOADING_BAY_BUTTON_GLB: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../fixtures/render/assets/kenney-factory-kit/button-floor-square.glb"
));

const STATIC_UNLIT_GLB_BASE64: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../fixtures/render/assets/static-unlit-triangle.glb.base64"
));

const STATIC_RAMP: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../fixtures/collision/static-ramp.mesh.json"
));

fn uri() -> SourceUri {
    SourceUri::RelativePath("assets/fixture-triangle.mesh.json".to_owned())
}

fn animated_asset_stem(source: &[u8]) -> String {
    format!("{:x}", sha2::Sha256::digest(source))
}

#[test]
fn unsupported_source_fields_remain_rejected_even_when_null() {
    for field in ["animations", "skins", "morphTargets", "cameras", "lights"] {
        let mut document: serde_json::Value = serde_json::from_str(VALID).unwrap();
        document[field] = serde_json::Value::Null;
        let parsed = parse_source(&document.to_string(), "fixture");
        assert!(parsed.mesh.is_none());
        assert!(parsed.diagnostics.iter().any(|diagnostic| diagnostic.code
            == ImportCode::UnsupportedFeature
            && diagnostic.locus.ends_with(field)));
    }
}

#[test]
fn valid_source_produces_deterministic_native_assets_and_manifest() {
    let context = ImportContext::with_textures(["steel-plate".to_owned()]);
    let first = plan_import(&uri(), VALID, &context, ImportMode::DryRun, None, None);
    let second = plan_import(&uri(), VALID, &context, ImportMode::DryRun, None, None);
    assert_eq!(first.files, second.files);
    assert_eq!(first.manifest, second.manifest);
    assert!(!first.has_errors);
    assert!(first.report.contains("dry-run leaves storage unchanged"));

    let imported = import_text(VALID, uri().value(), &context);
    let assets = imported.assets.unwrap();
    assets.static_mesh.validate().unwrap();
    assert!(AdmittedAssetCatalog::admit(assets.catalog.clone()).is_ok());
    assert_eq!(
        assets.static_mesh.payload.provenance,
        render_model::MeshProvenance::StaticAsset
    );
}

#[test]
fn authored_uvs_reach_static_mesh_and_partition_into_packed_v2_bytes() {
    let imported = import_text(
        TEXTURED_VALID,
        "textured-triangle.mesh.json",
        &ImportContext::with_textures(["checker".to_owned()]),
    );
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let mesh = imported.assets.unwrap().static_mesh;
    assert!(mesh
        .payload
        .layout
        .attributes
        .iter()
        .any(|attribute| attribute.name == render_model::MeshAttributeName::Uv));
    assert!(matches!(
        &mesh.payload.source,
        MeshPayloadSource::Inline { uvs: Some(uvs), .. }
            if uvs == &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]
    ));

    let packed = pack_mesh_resources(&[mesh.payload], 1024).unwrap();
    assert_eq!(packed.payloads.len(), 1);
    assert_eq!(packed.resources.len(), 1);
    assert_eq!(&packed.resources[0].bytes[..8], &MESH_RESOURCE_MAGIC_V2);
    assert!(matches!(
        packed.payloads[0].source,
        MeshPayloadSource::Resource {
            encoding: MeshResourceEncoding::PackedStreamsLeV2,
            uvs_byte_offset: Some(_),
            ..
        }
    ));
}

#[test]
fn authored_uvs_are_optional_but_must_match_vertices_and_be_finite() {
    let legacy = import_text(VALID, "legacy.mesh.json", &ImportContext::default());
    assert!(!legacy.has_errors(), "{:?}", legacy.diagnostics);
    assert!(matches!(
        legacy.assets.unwrap().static_mesh.payload.source,
        MeshPayloadSource::Inline { uvs: None, .. }
    ));

    let mismatched = TEXTURED_VALID.replace("\"uvs\": [0, 0, 1, 0, 0, 1]", "\"uvs\": [0, 0, 1, 0]");
    let rejected = import_text(
        &mismatched,
        "mismatched-uv.mesh.json",
        &ImportContext::default(),
    );
    assert!(rejected.assets.is_none());
    assert!(rejected
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::AttributeLengthMismatch));

    let mut parsed = parse_source(TEXTURED_VALID, "non-finite-uv.mesh.json")
        .mesh
        .unwrap();
    parsed.uvs.as_mut().unwrap()[2] = f32::INFINITY;
    let rejected = import(&parsed);
    assert!(rejected.assets.is_none());
    assert!(rejected
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::NonFiniteValue));
}

#[test]
fn golden_static_ramp_imports_into_the_shared_trimesh_query_service() {
    let imported = import_text(
        STATIC_RAMP,
        "fixtures/collision/static-ramp.mesh.json",
        &ImportContext::default(),
    );
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let mesh = imported.assets.unwrap().static_mesh;
    let CollisionResolution::Trimesh { payload } = mesh.resolve_collision() else {
        panic!("fixture must resolve exact triangle collision");
    };
    let MeshPayloadSource::Inline {
        positions, indices, ..
    } = payload.source
    else {
        panic!("offline import collision geometry is resolved before renderer packing");
    };
    let asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(1),
        positions
            .as_chunks::<3>()
            .0
            .iter()
            .map(|point| [point[0] as f64, point[1] as f64, point[2] as f64])
            .collect(),
        indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| [triangle[0], triangle[1], triangle[2]])
            .collect(),
    )
    .unwrap();
    let mut collision = StaticMeshCollisionProjection::default();
    collision
        .replace_all(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(2),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    let ramp = collision
        .raycast(
            Ray::new(WorldPos::new(1.0, 3.0, 0.0), WorldVec::new(0.0, -1.0, 0.0)),
            10.0,
        )
        .unwrap();
    assert!((ramp.point.y - 1.0).abs() < 1.0e-6);
    assert!(collision.swept_aabb_overlaps(
        WorldPos::new(2.0, 0.5, -0.25),
        WorldPos::new(2.5, 1.5, 0.25),
        WorldVec::new(1.0, 0.0, 0.0),
    ));
}

#[test]
fn animated_glb_produces_deterministic_runtime_resource_descriptor_and_provenance() {
    let uri = SourceUri::RelativePath("content/actors/character-medium.glb".to_owned());
    let asset_stem = animated_asset_stem(ANIMATED_GLB);
    let first = plan_animated_glb_import(
        &uri,
        ANIMATED_GLB,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    let second = plan_animated_glb_import(
        &uri,
        ANIMATED_GLB,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(!first.has_errors);
    assert_eq!(first.files, second.files);
    assert_eq!(first.manifest, second.manifest);
    assert!(matches!(
        first.reimport,
        Some(ReimportPlan::StructuralReload { .. })
    ));

    let resource = artifact(&first, "character-medium.glb");
    assert_eq!(resource.bytes, ANIMATED_GLB);
    let descriptor: AnimatedMeshAsset = serde_json::from_slice(
        &artifact(&first, &format!("{asset_stem}.animated-mesh.json")).bytes,
    )
    .unwrap();
    descriptor.validate().unwrap();
    assert_eq!(descriptor.asset, format!("mesh-animation/{asset_stem}"));
    assert_eq!(
        descriptor.identity.as_deref(),
        Some("sha256:c71255a41c0373f0d2ef52593369d5fd9d2f6220ae548aff8cd6bf5edb403674")
    );
    assert_eq!(
        descriptor
            .clips
            .iter()
            .map(|clip| clip.id.as_str())
            .collect::<Vec<_>>(),
        ["idle", "run", "jump"]
    );
    assert_eq!(descriptor.default_clip.as_deref(), Some("idle"));
    // The rig's rest matrices are held in the process, not written.
    let rig = descriptor.rig.as_ref().expect("a named skin rig");
    assert_eq!((rig.joints.len(), rig.bind_rest.len()), (45, 0));
    assert_eq!(
        descriptor.embedded_material_slots,
        vec![render_model::AnimatedMeshEmbeddedMaterialSlot {
            slot: 0,
            source_material_slot: 0,
        }]
    );
    assert!(descriptor.material_slots.is_empty());

    let catalog = decode_catalog(
        std::str::from_utf8(&artifact(&first, &format!("{asset_stem}.catalog.json")).bytes)
            .unwrap(),
    )
    .unwrap();
    assert!(AdmittedAssetCatalog::admit(catalog.clone()).is_ok());
    let entry = catalog.entries.first().unwrap();
    assert_eq!(entry.id.as_str(), descriptor.asset);
    assert_eq!(entry.source_path.as_deref(), Some("character-medium.glb"));

    let manifest = first.manifest.as_ref().unwrap();
    assert_eq!(
        manifest.source_schema_version,
        SUPPORTED_ANIMATED_GLB_VERSION
    );
    assert_eq!(manifest.importer_version, IMPORTER_VERSION);
    assert_eq!(manifest.mesh_asset_id, descriptor.asset);
    assert_eq!(
        manifest.source_hash,
        "c71255a41c0373f0d2ef52593369d5fd9d2f6220ae548aff8cd6bf5edb403674"
    );

    let imported = import_animated_glb_asset(&uri, ANIMATED_GLB, &ImportContext::default())
        .assets
        .unwrap();
    assert_eq!(imported.receipt.node_count, 61);
    assert_eq!(imported.receipt.skin_count, 1);
    assert_eq!(imported.receipt.joint_count, 45);
    assert_eq!(imported.receipt.material_count, 1);
    assert_eq!(imported.receipt.texture_count, 1);
    assert_eq!(imported.receipt.image_count, 1);
    assert_eq!(imported.receipt.animation_kind, GlbAnimationKind::Animated);
    assert_eq!(imported.receipt.clip_count, 3);
    assert_eq!(imported.receipt.channel_count, 56);
    assert_eq!(imported.receipt.keyframe_count, 1048);
    let rig = descriptor
        .rig
        .as_ref()
        .expect("multi-root animated GLB retains an importer-derived rig");
    assert!(rig.structural_root_ids.len() > 1);
    assert!(rig.designated_motion_root_ids.is_empty());
    assert!(!rig.authored_pose_translation_joint_ids.is_empty());
}

#[test]
fn animated_glb_filename_spelling_is_provenance_only_for_identity() {
    let expected_asset = format!("mesh-animation/{}", animated_asset_stem(ANIMATED_GLB));
    for source_path in [
        "content/actors/UAL1_Standard.glb",
        "content/actors/UAL1 Standard.glb",
        "content/actors/ual1-standard.glb",
    ] {
        let imported = import_animated_glb_asset(
            &SourceUri::RelativePath(source_path.to_owned()),
            ANIMATED_GLB,
            &ImportContext::default(),
        );
        assert!(
            !imported.has_errors(),
            "{source_path}: {:?}",
            imported.diagnostics
        );
        let assets = imported.assets.expect("filename spelling is not identity");
        assert_eq!(assets.animated_mesh.asset, expected_asset);
        assert_eq!(
            assets.catalog.entries[0].id.as_str(),
            expected_asset.as_str()
        );
    }
}

#[test]
fn animated_glb_invalid_content_still_rejects_after_filename_admission() {
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("content/actors/Not A Real GLB.glb".to_owned()),
        b"not a GLB",
        &ImportContext::default(),
    );
    assert!(imported.assets.is_none());
    assert!(imported.has_errors());
    assert!(imported
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::InvalidContainer));
}

#[test]
fn animated_glb_admits_large_texture_transform_and_retains_exact_bytes() {
    let source = rewrite_glb_json(ANIMATED_GLB, |root| {
        root["extensionsUsed"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::Value::String(
                "KHR_texture_transform".to_owned(),
            ));
        root["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"] = serde_json::json!({
            "KHR_texture_transform": {
                "offset": [-0.25, 2_000_000.0],
                "rotation": 0.75,
                "scale": [2.0, -3.0],
                "texCoord": 0
            }
        });
    });
    let uri = SourceUri::RelativePath("content/actors/transformed-character.glb".to_owned());
    let imported = import_animated_glb_asset(&uri, &source, &ImportContext::default());
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let assets = imported
        .assets
        .expect("an f32-finite transform is admitted");
    assert_eq!(
        assets.receipt.source_hash,
        format!("sha256:{:x}", sha2::Sha256::digest(&source))
    );
    assert_eq!(assets.receipt.clip_count, 3);
}

#[test]
fn animated_glb_preserves_physical_material_extensions_and_optional_polygon_hints() {
    let source = rewrite_glb_json(ANIMATED_GLB, |root| {
        root["extensionsUsed"] = serde_json::json!([
            "KHR_materials_specular",
            "KHR_materials_volume",
            "KHR_materials_ior",
            "FB_ngon_encoding"
        ]);
        root["extensionsRequired"] = serde_json::json!([
            "KHR_materials_specular",
            "KHR_materials_volume",
            "KHR_materials_ior"
        ]);
        root["materials"][0]["extensions"] = serde_json::json!({
            "KHR_materials_specular": {"specularFactor": 0.6, "specularColorFactor": [0.8, 0.7, 0.6]},
            "KHR_materials_volume": {"thicknessFactor": 0.2, "attenuationDistance": 2.0},
            "KHR_materials_ior": {"ior": 1.7}
        });
    });
    let uri = SourceUri::RelativePath("content/physical.glb".to_owned());
    let imported = import_animated_glb_asset(&uri, &source, &ImportContext::default());
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let assets = imported.assets.unwrap();
    assert_eq!(assets.receipt.clip_count, 3);
    let closure = admit_glb(&source, Vec::new()).unwrap();
    let json = |bytes: &[u8]| -> serde_json::Value {
        let glb = gltf::binary::Glb::from_slice(bytes).unwrap();
        serde_json::from_slice(&glb.json).unwrap()
    };
    for key in ["materials", "extensionsUsed", "extensionsRequired"] {
        assert_eq!(json(&closure)[key], json(&source)[key]);
    }
    let invalid = rewrite_glb_json(&source, |root| {
        root["accessors"][0]["componentType"] = serde_json::json!(0);
    });
    assert!(import_animated_glb_asset(&uri, &invalid, &ImportContext::default()).has_errors());

    // Optional exporter metadata must not become support for required semantics.
    for extension in ["FB_ngon_encoding", "VENDOR_unknown"] {
        let required = rewrite_glb_json(&source, |root| {
            root["extensionsRequired"] = serde_json::json!([extension]);
        });
        let rejected = import_animated_glb_asset(&uri, &required, &ImportContext::default());
        assert!(rejected.assets.is_none());
        assert!(rejected
            .diagnostics
            .iter()
            .any(|d| d.code == ImportCode::UnsupportedFeature));
    }
}

#[test]
fn animated_glb_admits_required_embedded_webp_texture_extension_and_retains_exact_bytes() {
    let source = embedded_webp_texture_extension_glb();
    let uri = SourceUri::RelativePath("content/actors/webp-character.glb".to_owned());

    let imported = import_animated_glb_asset(&uri, &source, &ImportContext::default());
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let assets = imported.assets.expect("embedded WebP GLB is admitted");
    assert_eq!(
        assets.receipt.source_hash,
        format!("sha256:{:x}", sha2::Sha256::digest(&source))
    );
    assert_eq!(assets.receipt.texture_count, 1);
    assert_eq!(assets.receipt.image_count, 1);
    assert_eq!(
        assets.animated_mesh.embedded_material_slots,
        vec![render_model::AnimatedMeshEmbeddedMaterialSlot {
            slot: 0,
            source_material_slot: 0,
        }]
    );
}

#[test]
fn animated_glb_rejects_empty_or_malformed_webp_extension_texture_sources() {
    let valid = embedded_webp_texture_extension_glb();
    let cases = [
        (
            rewrite_glb_json(&valid, |root| {
                root["textures"][0]["extensions"]["EXT_texture_webp"]["source"] =
                    serde_json::json!("0");
            }),
            ImportCode::InvalidContainer,
            "source.textures[0].extensions.EXT_texture_webp.source",
        ),
        (
            rewrite_glb_json(&valid, |root| {
                root["textures"][0]["extensions"]["EXT_texture_webp"]["source"] =
                    serde_json::json!(99);
            }),
            ImportCode::InvalidContainer,
            "source.textures[0].extensions.EXT_texture_webp.source",
        ),
        (
            rewrite_glb_json(&valid, |root| {
                root["images"][0]["mimeType"] = serde_json::json!("image/png");
            }),
            ImportCode::UnsupportedFeature,
            "source.images[0].mimeType",
        ),
        (
            rewrite_glb_json(&valid, |root| {
                root["textures"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("extensions");
            }),
            ImportCode::InvalidContainer,
            "source.textures[0].source",
        ),
    ];
    for (source, code, locus) in cases {
        let imported = import_animated_glb_asset(
            &SourceUri::RelativePath("content/actors/invalid-webp.glb".to_owned()),
            &source,
            &ImportContext::default(),
        );
        assert!(imported.assets.is_none());
        assert_eq!(
            imported.diagnostics[0].code, code,
            "{:?}",
            imported.diagnostics
        );
        assert_eq!(
            imported.diagnostics[0].locus, locus,
            "{:?}",
            imported.diagnostics
        );
    }
}

#[test]
fn animated_glb_rejects_malformed_or_unrealizable_texture_transforms_atomically() {
    let cases = [
        (
            serde_json::json!({"offset": [0.0]}),
            ImportCode::InvalidContainer,
        ),
        (
            serde_json::json!({"rotation": "quarter-turn"}),
            ImportCode::InvalidContainer,
        ),
        (
            serde_json::json!({"scale": [1.0e39, 1.0]}),
            ImportCode::InvalidContainer,
        ),
        (
            serde_json::json!({"texCoord": 4}),
            ImportCode::UnsupportedFeature,
        ),
        (
            serde_json::json!({"center": [0.5, 0.5]}),
            ImportCode::UnsupportedFeature,
        ),
    ];
    for (transform, expected_code) in cases {
        let source = rewrite_glb_json(ANIMATED_GLB, |root| {
            root["extensionsUsed"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::Value::String(
                    "KHR_texture_transform".to_owned(),
                ));
            root["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"] =
                serde_json::json!({"KHR_texture_transform": transform});
        });
        let plan = plan_animated_glb_import(
            &SourceUri::RelativePath("content/actors/invalid-transform.glb".to_owned()),
            &source,
            &ImportContext::default(),
            ImportMode::DryRun,
            None,
            None,
        );
        assert!(plan.has_errors);
        assert!(plan.files.is_empty());
        assert!(
            plan.diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == expected_code),
            "{:?}",
            plan.diagnostics
        );
    }

    // glTF types the base colour transform as f32 and refuses a larger
    // number itself; the normal texture's extension stays untyped JSON, so
    // the import refuses what the renderer's f32 cannot hold.
    let source = rewrite_glb_json(ANIMATED_GLB, |root| {
        root["extensionsUsed"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::Value::String(
                "KHR_texture_transform".to_owned(),
            ));
        root["materials"][0]["normalTexture"] = serde_json::json!({
            "index": 0,
            "extensions": {"KHR_texture_transform": {"scale": [1.0e39, 1.0]}}
        });
    });
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("content/actors/invalid-transform.glb".to_owned()),
        &source,
        &ImportContext::default(),
    );
    assert!(imported.assets.is_none());
    assert!(
        imported
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == ImportCode::NonFiniteValue),
        "{:?}",
        imported.diagnostics
    );
}

#[test]
fn exact_loading_bay_fixture_reaches_the_independent_external_image_boundary() {
    assert_eq!(
        format!("{:x}", sha2::Sha256::digest(LOADING_BAY_BUTTON_GLB)),
        "f32def1dd9a57939b096d64361fc5058a8ba240a0394951e8681fb7326ebdeb6"
    );
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("content/loading-bay/button-floor-square.glb".to_owned()),
        LOADING_BAY_BUTTON_GLB,
        &ImportContext::default(),
    );
    assert!(imported.assets.is_none());
    assert_eq!(imported.diagnostics.len(), 1, "{:?}", imported.diagnostics);
    assert_eq!(imported.diagnostics[0].code, ImportCode::ExternalResource);
    assert_eq!(imported.diagnostics[0].locus, "source.images[0]");
}

#[test]
fn binary_glb_closure_packs_external_image_and_admits_embedded_clips() {
    let png = BASE64
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScL95wAAAABJRU5ErkJggg==")
        .unwrap();
    let external_character = rewrite_glb_json(ANIMATED_GLB, |root| {
        let image = root["images"][0].as_object_mut().unwrap();
        image.remove("bufferView");
        image.remove("mimeType");
        image.insert(
            "uri".to_owned(),
            serde_json::Value::String("Textures/character.png".to_owned()),
        );
    });
    let resources = || {
        vec![GltfResource {
            uri: "Textures/character.png".to_owned(),
            bytes: png.as_slice().into(),
        }]
    };
    assert_eq!(
        relative_uris(&external_character).unwrap(),
        ["Textures/character.png"]
    );
    let first = admit_glb(&external_character, resources()).unwrap();
    let second = admit_glb(&external_character, resources()).unwrap();
    assert_eq!(first, second);
    assert_ne!(*first, external_character[..]);
    assert!(relative_uris(&first).unwrap().is_empty());

    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("content/actors/character.glb".to_owned()),
        &first,
        &ImportContext::default(),
    );
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let descriptor = imported.assets.unwrap().animated_mesh;
    let clips = descriptor
        .clips
        .iter()
        .map(|clip| clip.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(clips, ["idle", "run", "jump"]);
}

/// A running product's closure takes URIs as written: an image it does not
/// hold stays a URI, which the renderer decodes to its white fallback, and a
/// missing buffer still refuses, as there is no geometry without it.
#[test]
fn an_as_written_glb_closure_leaves_a_missing_or_undeclared_image_and_refuses_a_missing_buffer() {
    let external_character = rewrite_glb_json(ANIMATED_GLB, |root| {
        let image = root["images"][0].as_object_mut().unwrap();
        image.remove("bufferView");
        image.remove("mimeType");
        image.insert(
            "uri".to_owned(),
            serde_json::Value::String("../Textures/character%20skin.png".to_owned()),
        );
    });
    let root = ParsedGlb::parse(&external_character).unwrap();
    assert_eq!(
        root.relative_resource_uris(ResourceUris::AsWritten)
            .unwrap(),
        ["../Textures/character skin.png"]
    );
    let packed = admit_glb_source(&GlbSourceClosure {
        root: &root,
        resources: Vec::new(),
        uris: ResourceUris::AsWritten,
    })
    .expect("a missing image is admitted")
    .0
    .into_owned();
    assert_eq!(
        ParsedGlb::parse(&packed)
            .unwrap()
            .relative_resource_uris(ResourceUris::AsWritten)
            .unwrap(),
        ["../Textures/character skin.png"]
    );
    let imported = import_trusted_animated_glb(
        &SourceUri::RelativePath("content/actors/character.glb".to_owned()),
        &ParsedGlb::decode(&packed).unwrap(),
        &"0".repeat(64),
    );
    assert!(imported.assets.is_some(), "{:?}", imported.diagnostics);

    // An image the closure holds but whose kind nothing declares (no
    // `mimeType`, no `.png`/`.jpg`/`.jpeg` extension) is left as a URI too,
    // and named for its owner to report. The tool's rules still refuse it.
    let undeclared = rewrite_glb_json(ANIMATED_GLB, |root| {
        let image = root["images"][0].as_object_mut().unwrap();
        image.remove("bufferView");
        image.remove("mimeType");
        image.insert(
            "uri".to_owned(),
            serde_json::Value::String("skin.tex".to_owned()),
        );
    });
    let root = ParsedGlb::parse(&undeclared).unwrap();
    assert_eq!(root.undeclared_images(), ["skin.tex"]);
    let held = || {
        vec![GltfResource {
            uri: "skin.tex".to_owned(),
            bytes: (&b"an image"[..]).into(),
        }]
    };
    let packed = admit_glb_source(&GlbSourceClosure {
        root: &root,
        resources: held(),
        uris: ResourceUris::AsWritten,
    })
    .expect("an undeclared image is admitted")
    .0
    .into_owned();
    assert_eq!(
        ParsedGlb::parse(&packed)
            .unwrap()
            .relative_resource_uris(ResourceUris::AsWritten)
            .unwrap(),
        ["skin.tex"]
    );
    assert_eq!(
        admit_glb(&undeclared, held()).unwrap_err().code,
        ImportCode::UnsupportedFeature
    );

    let external_buffer = test_glb(
        r#"{
          "asset":{"version":"2.0"},
          "buffers":[
            {"byteLength":4},
            {"uri":"actor.bin","byteLength":4}
          ]
        }"#,
        &[0; 4],
    );
    let root = ParsedGlb::parse(&external_buffer).unwrap();
    let error = admit_glb_source(&GlbSourceClosure {
        root: &root,
        resources: Vec::new(),
        uris: ResourceUris::AsWritten,
    })
    .expect_err("a missing buffer refuses");
    assert_eq!(error.code, ImportCode::ExternalResource);
}

/// Trusted content is packed as its files hold it: a buffer file longer than
/// its declared `byteLength` is admitted with no warning and its views read
/// what they read before, and a shorter one is padded with zeros to the
/// declared length, with one warning, so its views read zeros and never the
/// next buffer's bytes. The tool's rules still refuse both.
#[test]
fn a_trusted_closure_packs_a_longer_buffer_and_pads_a_shorter_one() {
    let root = test_glb(
        r#"{
          "asset":{"version":"2.0"},
          "buffers":[
            {"byteLength":4},
            {"uri":"short.bin","byteLength":8},
            {"uri":"next.bin","byteLength":8}
          ],
          "bufferViews":[
            {"buffer":1,"byteLength":8},
            {"buffer":2,"byteLength":8}
          ]
        }"#,
        &[0; 4],
    );
    let parsed = ParsedGlb::parse(&root).unwrap();
    let admit = |uris, short: &'static [u8]| {
        admit_glb_source(&GlbSourceClosure {
            root: &parsed,
            resources: vec![
                GltfResource {
                    uri: "short.bin".to_owned(),
                    bytes: short.into(),
                },
                GltfResource {
                    uri: "next.bin".to_owned(),
                    bytes: (&[0xff; 8][..]).into(),
                },
            ],
            uris,
        })
        .map(|(packed, warnings)| (packed.into_owned(), warnings))
    };
    let views = |packed: &[u8]| {
        let gltf = gltf::Gltf::from_slice_without_validation(packed).unwrap();
        let blob = gltf.blob.unwrap();
        gltf.document
            .views()
            .map(|view| blob[view.offset()..view.offset() + view.length()].to_vec())
            .collect::<Vec<_>>()
    };

    let (packed, warnings) = admit(ResourceUris::AsWritten, &[1, 2, 3, 4]).unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].severity, ImportSeverity::Warning);
    assert_eq!(warnings[0].locus, "source.buffers[1]");
    assert!(
        warnings[0].message.contains("byteLength 8") && warnings[0].message.contains("4 bytes"),
        "{}",
        warnings[0].message
    );
    assert_eq!(
        views(&packed),
        [vec![1, 2, 3, 4, 0, 0, 0, 0], vec![0xff; 8]]
    );

    let longer: &[u8] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    let (packed, warnings) = admit(ResourceUris::AsWritten, longer).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(views(&packed), [longer[..8].to_vec(), vec![0xff; 8]]);

    for bytes in [&[1, 2, 3, 4][..], longer] {
        let refused = admit(ResourceUris::Canonical, bytes).unwrap_err();
        assert_eq!(refused.code, ImportCode::InvalidContainer);
        assert_eq!(refused.locus, "source.buffers[1].byteLength");
    }
}

#[test]
fn glb_closure_keeps_basisu_and_dds_required_extensions_outside_the_admitted_contract() {
    for extension in ["KHR_texture_basisu", "MSFT_texture_dds"] {
        let source = test_glb(
            &format!(
                r#"{{
                  "asset":{{"version":"2.0"}},
                  "extensionsRequired":["{extension}"],
                  "buffers":[{{"byteLength":4}}]
                }}"#
            ),
            &[0; 4],
        );
        let error = admit_glb(&source, Vec::new())
            .expect_err("generic GLB packing must not admit {extension}");
        assert_eq!(error.code, ImportCode::UnsupportedFeature);
        assert_eq!(error.locus, "source.extensionsRequired");
    }
}

#[test]
fn exact_loading_bay_closure_admits_visual_metadata_and_embedded_clips() {
    let png = BASE64
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScL95wAAAABJRU5ErkJggg==")
        .unwrap();
    let packed = admit_glb(
        LOADING_BAY_BUTTON_GLB,
        vec![GltfResource {
            uri: "Textures/colormap.png".to_owned(),
            bytes: png.into(),
        }],
    )
    .unwrap();
    assert!(relative_uris(&packed).unwrap().is_empty());
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("content/loading-bay/button-floor-square.glb".to_owned()),
        &packed,
        &ImportContext::default(),
    );
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let assets = imported.assets.unwrap();
    assets.animated_mesh.validate().unwrap();
    assert_eq!(
        assets
            .animated_mesh
            .clips
            .iter()
            .map(|clip| clip.id.as_str())
            .collect::<Vec<_>>(),
        ["toggle-on", "toggle-off", "toggle"]
    );
    assert!(!assets.animated_mesh.embedded_material_slots.is_empty());
    assert!(assets
        .animated_mesh
        .bounds
        .min
        .iter()
        .chain(assets.animated_mesh.bounds.max.iter())
        .all(|value| value.is_finite()));
}

#[test]
fn zero_clip_unlit_glb_uses_the_existing_mesh_resource_lifecycle() {
    let uri = SourceUri::RelativePath("content/environment/static-unlit-triangle.glb".to_owned());
    let source = static_unlit_glb();
    let asset_stem = animated_asset_stem(&source);
    let first = plan_animated_glb_import(
        &uri,
        &source,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    let second = plan_animated_glb_import(
        &uri,
        &source,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(!first.has_errors, "{:?}", first.diagnostics);
    assert_eq!(first.files, second.files);
    assert_eq!(first.manifest, second.manifest);
    assert!(first.report.contains("kind: staticGlb"));

    let resource = artifact(&first, "static-unlit-triangle.glb");
    assert_eq!(resource.bytes, source);
    let descriptor: AnimatedMeshAsset = serde_json::from_slice(
        &artifact(&first, &format!("{asset_stem}.animated-mesh.json")).bytes,
    )
    .unwrap();
    descriptor.validate().unwrap();
    assert_eq!(descriptor.asset, format!("mesh-animation/{asset_stem}"));
    assert!(descriptor.clips.is_empty());
    assert_eq!(descriptor.default_clip, None);
    assert_eq!(
        descriptor.embedded_material_slots,
        vec![render_model::AnimatedMeshEmbeddedMaterialSlot {
            slot: 0,
            source_material_slot: 0,
        }]
    );
    assert!(descriptor.material_slots.is_empty());

    let imported = import_animated_glb_asset(&uri, &source, &ImportContext::default())
        .assets
        .unwrap();
    assert_eq!(imported.receipt.animation_kind, GlbAnimationKind::Static);
    assert_eq!(imported.receipt.clip_count, 0);
    assert_eq!(imported.receipt.channel_count, 0);
    assert_eq!(imported.receipt.keyframe_count, 0);
    assert_eq!(imported.receipt.material_count, 1);
    assert_eq!(imported.receipt.primitive_count, 1);
}

/// `source` with its `animations` removed from the JSON chunk: a skinned
/// mesh with no clips of its own (#11009). Buffers and nodes are untouched.
fn without_clips(source: &[u8]) -> Vec<u8> {
    let json_length = u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
    let mut root: serde_json::Value =
        serde_json::from_slice(&source[20..20 + json_length]).unwrap();
    root.as_object_mut().unwrap().remove("animations");
    let mut json = serde_json::to_vec(&root).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let binary = &source[20 + json_length..];
    let mut glb = Vec::with_capacity(20 + json.len() + binary.len());
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&((20 + json.len() + binary.len()) as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json);
    glb.extend_from_slice(binary);
    glb
}

/// A skinned triangle mesh without clips of its own admits, measured as an
/// animated mesh in its bind pose, with the rig its skin names: the same
/// joints the GLB with its clips names, so a clip pack binds to it by joint
/// names (#11009).
#[test]
fn a_skinned_mesh_without_clips_admits_with_the_rig_its_skin_names() {
    let uri = SourceUri::RelativePath("content/actors/character-medium-clipless.glb".to_owned());
    let clipless = without_clips(ANIMATED_GLB);
    let admitted = import_animated_glb_asset(&uri, &clipless, &ImportContext::default());
    let imported = admitted
        .assets
        .unwrap_or_else(|| panic!("admitted: {:?}", admitted.diagnostics));
    assert_eq!(imported.receipt.animation_kind, GlbAnimationKind::Static);
    assert_eq!(imported.receipt.clip_count, 0);
    assert!(imported.receipt.skin_count > 0);
    let descriptor = &imported.animated_mesh;
    descriptor.validate().unwrap();
    assert!(descriptor.clips.is_empty());
    assert_eq!(descriptor.default_clip, None);
    let rig = descriptor.rig.as_ref().expect("its skin names a rig");
    assert!(rig.designated_motion_root_ids.is_empty(), "held in place");

    // The same skin with its clips names the same joints, in the same
    // hierarchy: a clip pack made from it binds by joint names.
    let clipped = import_animated_glb_asset(&uri, ANIMATED_GLB, &ImportContext::default())
        .assets
        .unwrap();
    let ids = |rig: &render_model::AnimationRigSignature| {
        rig.joints
            .iter()
            .map(|joint| (joint.id.clone(), joint.parent.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(rig), ids(clipped.animated_mesh.rig.as_ref().unwrap()));
    assert_eq!(descriptor.bounds, clipped.animated_mesh.bounds);
}

#[test]
fn gltf_closure_converges_with_glb_for_static_and_animated_sources() {
    let static_glb = static_triangle_glb();
    let static_source = external_gltf(&static_glb, "geometry.bin", None);
    let packed = admit_gltf_source(&static_source).unwrap();
    let model = glb_model_triangles(&packed.glb_bytes).unwrap();
    assert_eq!(model.positions.len(), 3);
    assert_eq!(model.triangles, [[0, 1, 2]]);

    let animated_source = external_gltf(ANIMATED_GLB, "actor.bin", Some("textures/actor.png"));
    let uri = SourceUri::RelativePath("content/actors/actor-external.gltf".to_owned());
    let first = plan_animated_gltf_import(
        &uri,
        &animated_source,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    let second = plan_animated_gltf_import(
        &uri,
        &animated_source,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(!first.has_errors, "{:?}", first.diagnostics);
    assert_eq!(first.files, second.files);
    assert_eq!(first.manifest, second.manifest);
    assert!(artifact(&first, "actor-external.glb")
        .bytes
        .starts_with(b"glTF"));
    let asset_stem = animated_asset_stem(&artifact(&first, "actor-external.glb").bytes);
    let descriptor: AnimatedMeshAsset = serde_json::from_slice(
        &artifact(&first, &format!("{asset_stem}.animated-mesh.json")).bytes,
    )
    .unwrap();
    assert_eq!(descriptor.clips.len(), 3);
    assert_eq!(first.manifest.as_ref().unwrap().source_uri, uri.value());
}

#[test]
fn gltf_data_uris_and_resource_fingerprint_are_bounded_and_deterministic() {
    let mut source = external_gltf(ANIMATED_GLB, "actor.bin", Some("actor.png"));
    let buffer = source.resources.remove(0);
    let mut root: serde_json::Value = serde_json::from_slice(&source.root_json).unwrap();
    root["buffers"][0]["uri"] = serde_json::Value::String(format!(
        "data:application/octet-stream;base64,{}",
        BASE64.encode(&buffer.bytes)
    ));
    let image = source.resources.remove(0);
    root["images"][0]["uri"] = serde_json::Value::String(format!(
        "data:image/png;base64,{}",
        BASE64.encode(&image.bytes)
    ));
    source.root_json = serde_json::to_vec(&root).unwrap();
    assert!(gltf_relative_resource_uris(&source.root_json)
        .unwrap()
        .is_empty());
    let packed = admit_gltf_source(&source).unwrap();
    assert!(packed.external_resource_uris.is_empty());

    let external = external_gltf(ANIMATED_GLB, "actor.bin", None);
    let first = admit_gltf_source(&external).unwrap();
    let mut changed = external.clone();
    changed.resources[0].bytes.to_mut()[0] ^= 1;
    let second = admit_gltf_source(&changed).unwrap();
    assert_ne!(first.source_hash, second.source_hash);
}

#[test]
fn gltf_closure_rejects_ambient_paths_collisions_missing_and_unsupported_resources() {
    let base = external_gltf(&static_triangle_glb(), "geometry.bin", None);
    for uri in [
        "https://example.invalid/geometry.bin",
        "/tmp/geometry.bin",
        "../geometry.bin",
        "nested\\geometry.bin",
        "geometry.bin?revision=1",
    ] {
        let mut root: serde_json::Value = serde_json::from_slice(&base.root_json).unwrap();
        root["buffers"][0]["uri"] = serde_json::Value::String(uri.to_owned());
        let failure = gltf_relative_resource_uris(&serde_json::to_vec(&root).unwrap()).unwrap_err();
        assert_eq!(failure.code, ImportCode::ExternalResource, "{uri}");
    }

    let missing = GltfSourceClosure {
        root_json: base.root_json.clone(),
        resources: Vec::new(),
    };
    assert_eq!(
        admit_gltf_source(&missing).unwrap_err().code,
        ImportCode::ExternalResource
    );

    let mut duplicate = base.clone();
    duplicate.resources.push(duplicate.resources[0].clone());
    assert_eq!(
        admit_gltf_source(&duplicate).unwrap_err().code,
        ImportCode::MalformedSource
    );

    let mut wrong_length = base.clone();
    let mut wrong_root: serde_json::Value =
        serde_json::from_slice(&wrong_length.root_json).unwrap();
    wrong_root["buffers"][0]["byteLength"] = serde_json::Value::from(1);
    wrong_length.root_json = serde_json::to_vec(&wrong_root).unwrap();
    assert_eq!(
        admit_gltf_source(&wrong_length).unwrap_err().code,
        ImportCode::InvalidContainer
    );

    let mut unsupported_root: serde_json::Value = serde_json::from_slice(&base.root_json).unwrap();
    unsupported_root["images"] = serde_json::json!([{"uri":"texture.gif"}]);
    let unsupported = GltfSourceClosure {
        root_json: serde_json::to_vec(&unsupported_root).unwrap(),
        resources: vec![
            base.resources[0].clone(),
            GltfResource {
                uri: "texture.gif".to_owned(),
                bytes: vec![1, 2, 3].into(),
            },
        ],
    };
    assert_eq!(
        admit_gltf_source(&unsupported).unwrap_err().code,
        ImportCode::UnsupportedFeature
    );

    let mut collision_root: serde_json::Value = serde_json::from_slice(&base.root_json).unwrap();
    collision_root["images"] = serde_json::json!([{"uri":"geometry%2Ebin"}]);
    let failure =
        gltf_relative_resource_uris(&serde_json::to_vec(&collision_root).unwrap()).unwrap_err();
    assert_eq!(failure.code, ImportCode::MalformedSource);
}

#[test]
fn gltf_json_above_retired_byte_quota_preserves_packed_mesh() {
    let mut source = external_gltf(&static_triangle_glb(), "geometry.bin", None);
    let expected = admit_gltf_source(&source).unwrap();
    source.root_json.resize(64 * 1024 * 1024 + 1, b' ');
    let actual = admit_gltf_source(&source).unwrap();
    assert_eq!(actual.glb_bytes, expected.glb_bytes);
    assert_eq!(
        actual.external_resource_uris,
        expected.external_resource_uris
    );
}

#[test]
fn gltf_closure_packs_above_retired_external_resource_quotas() {
    let mut source = external_gltf(&static_triangle_glb(), "geometry.bin", None);
    let mut root: serde_json::Value = serde_json::from_slice(&source.root_json).unwrap();
    // Two real buffers exceed both the former per-file and aggregate quotas;
    // the remaining referenced buffers cross the former 256-resource ceiling.
    for index in 1..257 {
        let uri = format!("resource-{index}.bin");
        let length = if index <= 2 { 64 * 1024 * 1024 + 4 } else { 4 };
        root["buffers"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "uri": uri, "byteLength": length,
            }));
        source.resources.push(GltfResource {
            uri,
            bytes: vec![index as u8; length].into(),
        });
    }
    source.root_json = serde_json::to_vec(&root).unwrap();
    let packed = admit_gltf_source(&source).unwrap();
    assert_eq!(packed.external_resource_uris.len(), 257);
    assert_eq!(
        packed.source_byte_count,
        source.root_json.len() as u64
            + source
                .resources
                .iter()
                .map(|resource| resource.bytes.len() as u64)
                .sum::<u64>()
    );
    let json_length = u32::from_le_bytes(packed.glb_bytes[12..16].try_into().unwrap()) as usize;
    let mut offset = 20 + json_length + 8;
    for resource in &source.resources {
        assert_eq!(
            &packed.glb_bytes[offset..offset + resource.bytes.len()],
            &resource.bytes[..]
        );
        offset += resource.bytes.len().next_multiple_of(4);
    }
    assert_eq!(offset, packed.glb_bytes.len());
}

#[test]
fn animated_glb_reimport_and_settings_are_closed_and_structural() {
    let uri = SourceUri::RelativePath("content/actors/character-medium.glb".to_owned());
    let prior = plan_animated_glb_import(
        &uri,
        ANIMATED_GLB,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    )
    .manifest
    .unwrap();
    assert_eq!(plan_reimport(&prior, &prior), ReimportPlan::Noop);

    let mut changed = ANIMATED_GLB.to_vec();
    let last = changed.last_mut().expect("fixture is non-empty");
    *last ^= 1;
    let changed_plan = plan_animated_glb_import(
        &uri,
        &changed,
        &ImportContext::default(),
        ImportMode::DryRun,
        Some(&prior),
        None,
    );
    assert!(!changed_plan.has_errors, "{:?}", changed_plan.diagnostics);
    assert!(matches!(
        changed_plan.reimport,
        Some(ReimportPlan::StructuralReload { .. })
    ));

    for settings in [
        ImportSettings {
            scale: 2.0,
            ..ImportSettings::default()
        },
        ImportSettings {
            generate_collision: true,
            ..ImportSettings::default()
        },
        ImportSettings {
            material_namespace: Some("actors".to_owned()),
            ..ImportSettings::default()
        },
    ] {
        let plan = plan_animated_glb_import(
            &uri,
            ANIMATED_GLB,
            &ImportContext {
                available_textures: None,
                settings,
            },
            ImportMode::DryRun,
            Some(&prior),
            None,
        );
        assert!(plan.has_errors);
        assert!(plan.files.is_empty());
        assert!(plan
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == ImportCode::InvalidImportSettings));
    }
}

#[test]
fn animated_glb_rejects_external_over_quota_and_non_finite_sources_without_artifacts() {
    let external = test_glb(
        r#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":4}],"images":[{"uri":"actor.png"}]}"#,
        &[0; 4],
    );
    let external_plan = plan_animated_glb_import(
        &SourceUri::RelativePath("content/actors/external.glb".to_owned()),
        &external,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(external_plan.has_errors);
    assert!(external_plan.files.is_empty());
    assert!(external_plan
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::ExternalResource));

    let external_buffer = test_glb(
        r#"{
          "asset":{"version":"2.0"},
          "buffers":[
            {"byteLength":4},
            {"uri":"actor.bin","byteLength":4}
          ]
        }"#,
        &[0; 4],
    );
    let external_buffer_plan = plan_animated_glb_import(
        &SourceUri::RelativePath("content/actors/external-buffer.glb".to_owned()),
        &external_buffer,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(external_buffer_plan.has_errors);
    assert!(external_buffer_plan.files.is_empty());
    assert!(external_buffer_plan
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::ExternalResource));

    let malformed_plan = plan_animated_glb_import(
        &SourceUri::RelativePath("content/actors/malformed.glb".to_owned()),
        b"not a GLB",
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(malformed_plan.has_errors);
    assert!(malformed_plan.files.is_empty());
    assert!(malformed_plan
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::InvalidContainer));

    let required_extension = test_glb(
        r#"{
          "asset":{"version":"2.0"},
          "extensionsUsed":["EXT_meshopt_compression"],
          "buffers":[{"byteLength":4}]
        }"#,
        &[0; 4],
    );
    let extension_plan = plan_animated_glb_import(
        &SourceUri::RelativePath("content/actors/compressed.glb".to_owned()),
        &required_extension,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(extension_plan.has_errors);
    assert!(extension_plan.files.is_empty());
    assert!(extension_plan
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::UnsupportedFeature));

    let mut non_finite = static_unlit_glb();
    let bin = non_finite
        .windows(4)
        .rposition(|window| window == b"BIN\0")
        .expect("fixture contains a BIN chunk");
    non_finite[bin + 4..bin + 8].copy_from_slice(&f32::INFINITY.to_le_bytes());
    let non_finite_plan = plan_animated_glb_import(
        &SourceUri::RelativePath("content/actors/non-finite-static.glb".to_owned()),
        &non_finite,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(non_finite_plan.has_errors);
    assert!(non_finite_plan.files.is_empty());
    assert!(
        non_finite_plan
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == ImportCode::NonFiniteValue),
        "{:?}",
        non_finite_plan.diagnostics
    );

    let mut duplicate_clip = ANIMATED_GLB.to_vec();
    let jump = duplicate_clip
        .windows(4)
        .position(|window| window == b"jump")
        .expect("fixture contains jump clip");
    duplicate_clip[jump..jump + 4].copy_from_slice(b"idle");
    let duplicate_clip_plan = plan_animated_glb_import(
        &SourceUri::RelativePath("content/actors/duplicate-clip.glb".to_owned()),
        &duplicate_clip,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(duplicate_clip_plan.has_errors);
    assert!(duplicate_clip_plan.files.is_empty());
    assert!(
        duplicate_clip_plan
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == ImportCode::InvalidAnimation),
        "{:?}",
        duplicate_clip_plan.diagnostics
    );
}

#[test]
fn strict_source_and_topology_fail_without_artifacts() {
    let unsupported = VALID.replace(
        "  \"collision\": \"aabbFallback\"",
        "  \"animations\": [],\n  \"collision\": \"aabbFallback\"",
    );
    let plan = plan_import(
        &uri(),
        &unsupported,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(plan.has_errors);
    assert!(plan.files.is_empty());
    assert!(plan
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::UnsupportedFeature));

    let bad_topology = VALID.replace("\"indices\": [0, 1, 2]", "\"indices\": [0, 1]");
    let outcome = import_text(&bad_topology, "bad.mesh.json", &ImportContext::default());
    assert!(outcome.assets.is_none());
    assert!(outcome
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::UnsupportedTopology));
}

#[test]
fn sidecar_guid_provenance_reconcile_and_override_are_typed() {
    let metadata = init_metadata(
        uri(),
        VALID.as_bytes(),
        "mesh",
        IMPORTER_VERSION,
        ImportSettings::default(),
        "fixture-salt",
    );
    let encoded = encode_sidecar(&metadata);
    assert_eq!(decode_sidecar(&encoded).unwrap(), metadata);
    // Whatever source path the CLI was given reads back as written.
    let mut dotted = metadata.clone();
    dotted.source_uri = SourceUri::RelativePath("./models/../fixture.mesh.json".to_owned());
    assert_eq!(decode_sidecar(&encode_sidecar(&dotted)).unwrap(), dotted);
    assert!(
        decode_sidecar(&encoded.replace("\"schemaVersion\": 1", "\"schemaVersion\": 2")).is_err()
    );
    assert_eq!(
        reconcile(Some(&metadata), &uri(), VALID.as_bytes()),
        SidecarStatus::Unchanged
    );
    assert!(matches!(
        reconcile(
            Some(&metadata),
            &SourceUri::RelativePath("moved.mesh.json".to_owned()),
            VALID.as_bytes()
        ),
        SidecarStatus::MovedFile { .. }
    ));
    assert!(matches!(
        reconcile(Some(&metadata), &uri(), b"changed"),
        SidecarStatus::ContentChanged { .. }
    ));
    assert_eq!(
        detect_duplicate_guids(&[metadata.clone(), metadata.clone()]),
        vec![metadata.guid.clone()]
    );

    let base = metadata.import_settings.clone();
    let override_settings = ProjectOverride {
        guid: Some(metadata.guid.clone()),
        scale: Some(2.0),
        generate_collision: Some(true),
        material_namespace: Some(Some("factory".to_owned())),
    };
    let effective = override_settings.apply(&metadata.guid, &base).unwrap();
    assert_eq!(effective.scale, 2.0);
    assert_eq!(
        base, metadata.import_settings,
        "shared sidecar remains unchanged"
    );
}

#[test]
fn reimport_distinguishes_visual_and_structural_changes() {
    let context = ImportContext::default();
    let prior = plan_import(&uri(), VALID, &context, ImportMode::DryRun, None, None)
        .manifest
        .unwrap();
    assert_eq!(plan_reimport(&prior, &prior), ReimportPlan::Noop);

    let recolored = VALID.replace("0.5, 0.6, 0.7", "0.2, 0.3, 0.4");
    let visual = plan_import(
        &uri(),
        &recolored,
        &context,
        ImportMode::DryRun,
        Some(&prior),
        None,
    );
    assert!(matches!(
        visual.reimport,
        Some(ReimportPlan::VisualUpdate { .. })
    ));

    let reshaped = VALID.replace("1, 0, 0, 0, 1, 0", "2, 0, 0, 0, 1, 0");
    let structural = plan_import(
        &uri(),
        &reshaped,
        &context,
        ImportMode::DryRun,
        Some(&prior),
        None,
    );
    assert!(matches!(
        structural.reimport,
        Some(ReimportPlan::StructuralReload { .. })
    ));
}

#[test]
fn comparing_a_plan_with_its_prior_afterwards_matches_planning_against_it() {
    let context = ImportContext::default();
    let prior = plan_import(&uri(), VALID, &context, ImportMode::DryRun, None, None)
        .manifest
        .unwrap();
    let recolored = VALID.replace("0.5, 0.6, 0.7", "0.2, 0.3, 0.4");
    let direct = plan_import(
        &uri(),
        &recolored,
        &context,
        ImportMode::DryRun,
        Some(&prior),
        None,
    );
    let afterwards = plan_import(&uri(), &recolored, &context, ImportMode::DryRun, None, None)
        .against_prior(&prior);
    assert_eq!(afterwards, direct);
    assert!(afterwards.report.contains("reimportPlan: visualUpdate"));
}

#[test]
fn published_import_resolves_its_material_and_texture_from_the_written_files() {
    let root = temp_directory("publication");
    let output = root.join("imported");
    fs::create_dir(&output).unwrap();
    fs::write(output.join("prior.txt"), b"prior").unwrap();
    let plan = plan_import(
        &uri(),
        VALID,
        &ImportContext::default(),
        ImportMode::Write,
        None,
        None,
    );
    let receipt = publish_directory_atomically(&plan, &output).unwrap();
    assert!(receipt.replaced_previous);
    assert!(!output.join("prior.txt").exists());
    assert_eq!(receipt.written_files.len(), plan.files.len());

    // The manifest names every published artifact by the hash of the bytes
    // now on disk.
    let manifest = decode_import_manifest(
        &fs::read_to_string(output.join("fixture-triangle.import.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest, *plan.manifest.as_ref().unwrap());
    for artifact in &manifest.artifacts {
        let bytes = fs::read(output.join(&artifact.relative_path)).unwrap();
        assert_eq!(artifact.byte_len, bytes.len() as u64);
        assert_eq!(
            artifact.content_hash,
            format!("{:x}", sha2::Sha256::digest(&bytes))
        );
    }

    // The published catalog resolves the mesh through its material to the
    // texture it depends on.
    let catalog =
        decode_catalog(&fs::read_to_string(output.join("fixture-triangle.catalog.json")).unwrap())
            .unwrap();
    assert!(AdmittedAssetCatalog::admit(catalog.clone()).is_ok());
    let mesh = catalog
        .entries
        .iter()
        .find(|entry| entry.id.as_str() == "mesh/fixture-triangle")
        .unwrap();
    let material = catalog
        .entries
        .iter()
        .find(|entry| entry.id == *mesh.dependencies[0].id())
        .unwrap();
    assert_eq!(material.id.as_str(), "material/steel");
    let texture = material
        .material
        .as_ref()
        .unwrap()
        .style
        .texture
        .as_ref()
        .unwrap();
    assert_eq!(texture.id().as_str(), "texture/steel-plate");
    assert!(catalog
        .entries
        .iter()
        .any(|entry| entry.id == *texture.id()));
    let static_mesh: render_model::StaticMeshAsset = serde_json::from_slice(
        &fs::read(output.join("fixture-triangle.static-mesh.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(static_mesh.material_slots[0].material, "material/steel");

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_staging_write_preserves_the_previous_publication() {
    let root = temp_directory("failed-write");
    let output = root.join("imported");
    let mut plan = plan_import(
        &uri(),
        VALID,
        &ImportContext::default(),
        ImportMode::Write,
        None,
        None,
    );
    publish_directory_atomically(&plan, &output).unwrap();
    let published = fs::read(output.join("fixture-triangle.static-mesh.json")).unwrap();

    // A file cannot also be a directory, so staging this plan fails part-way.
    plan.files.push(GeneratedArtifact {
        relative_path: "fixture-triangle.catalog.json/nested.json".to_owned(),
        bytes: b"{}".to_vec(),
        sha256: None,
    });
    assert!(matches!(
        publish_directory_atomically(&plan, &output),
        Err(PublicationError::Io(_))
    ));
    assert_eq!(
        fs::read(output.join("fixture-triangle.static-mesh.json")).unwrap(),
        published
    );
    let leftovers: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, ["imported"], "the staging directory is removed");

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sidecar_and_output_publication_roll_back_as_one_transaction() {
    let root = temp_directory("sidecar-transaction");
    let output = root.join("imported");
    fs::create_dir(&output).unwrap();
    fs::write(output.join("prior.txt"), b"prior-output").unwrap();
    let sidecar = root.join("source.meta");
    fs::write(&sidecar, b"prior-sidecar").unwrap();

    let dry_run = plan_import(
        &uri(),
        VALID,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(matches!(
        publish_directory_with_sidecar_atomically(&dry_run, &output, &sidecar, b"next-sidecar"),
        Err(PublicationError::DryRun)
    ));
    assert_eq!(fs::read(output.join("prior.txt")).unwrap(), b"prior-output");
    assert_eq!(fs::read(&sidecar).unwrap(), b"prior-sidecar");

    let write_plan = plan_import(
        &uri(),
        VALID,
        &ImportContext::default(),
        ImportMode::Write,
        None,
        None,
    );
    let invalid_sidecar = root.join("sidecar-directory");
    fs::create_dir(&invalid_sidecar).unwrap();
    assert!(matches!(
        publish_directory_with_sidecar_atomically(
            &write_plan,
            &output,
            &invalid_sidecar,
            b"next-sidecar"
        ),
        Err(PublicationError::SidecarTargetIsNotFile(_))
    ));
    assert_eq!(fs::read(output.join("prior.txt")).unwrap(), b"prior-output");

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sidecar_nested_in_output_is_not_reported_as_successfully_published() {
    let root = temp_directory("nested-sidecar");
    let output = root.join("imported");
    fs::create_dir(&output).unwrap();
    fs::write(output.join("prior.txt"), b"prior-output").unwrap();
    let sidecar = output.join("source.meta");
    fs::write(&sidecar, b"prior-sidecar").unwrap();
    let plan = plan_import(
        &uri(),
        VALID,
        &ImportContext::default(),
        ImportMode::Write,
        None,
        None,
    );

    assert!(matches!(
        publish_directory_with_sidecar_atomically(&plan, &output, &sidecar, b"next-sidecar"),
        Err(PublicationError::OverlappingTargets { .. })
    ));
    assert_eq!(fs::read(output.join("prior.txt")).unwrap(), b"prior-output");
    assert_eq!(fs::read(&sidecar).unwrap(), b"prior-sidecar");

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn dry_run_cannot_be_published() {
    let root = temp_directory("dry-run");
    let output = root.join("imported");
    let plan = plan_import(
        &uri(),
        VALID,
        &ImportContext::default(),
        ImportMode::DryRun,
        None,
        None,
    );
    assert!(matches!(
        publish_directory_atomically(&plan, &output),
        Err(PublicationError::DryRun)
    ));
    assert!(!output.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_initializes_validates_plans_and_publishes_offline() {
    let root = temp_directory("cli");
    let source = root.join("fixture-triangle.mesh.json");
    let output = root.join("imported");
    fs::write(&source, VALID).unwrap();
    let binary = env!("CARGO_BIN_EXE_rusty-asset-import");

    let init = Command::new(binary)
        .arg("init-sidecar")
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let validate = Command::new(binary)
        .arg("validate-sidecar")
        .arg(&source)
        .output()
        .unwrap();
    assert!(validate.status.success());
    assert!(String::from_utf8_lossy(&validate.stdout).contains("status unchanged"));

    let dry_run = Command::new(binary)
        .arg("plan")
        .arg(&source)
        .arg(&output)
        .output()
        .unwrap();
    assert!(dry_run.status.success());
    assert!(!output.exists());
    let write = Command::new(binary)
        .arg("write")
        .arg(&source)
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        write.status.success(),
        "{}",
        String::from_utf8_lossy(&write.stderr)
    );
    assert!(output.join("fixture-triangle.import.json").is_file());
    assert!(output.join("fixture-triangle.static-mesh.json").is_file());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_publishes_animated_glb_without_utf8_or_original_path_dependency() {
    let root = temp_directory("animated-cli");
    let source = root.join("actor-medium.glb");
    let output = root.join("imported");
    let asset_stem = animated_asset_stem(ANIMATED_GLB);
    fs::write(&source, ANIMATED_GLB).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rusty-asset-import"))
        .arg("write")
        .arg(&source)
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read(output.join("actor-medium.glb")).unwrap(),
        ANIMATED_GLB
    );
    assert!(output
        .join(format!("{asset_stem}.animated-mesh.json"))
        .is_file());
    assert!(output.join(format!("{asset_stem}.catalog.json")).is_file());
    assert!(output.join(format!("{asset_stem}.import.json")).is_file());
    fs::remove_file(source).unwrap();
    let descriptor: AnimatedMeshAsset = serde_json::from_slice(
        &fs::read(output.join(format!("{asset_stem}.animated-mesh.json"))).unwrap(),
    )
    .unwrap();
    descriptor.validate().unwrap();
    assert_eq!(descriptor.asset, format!("mesh-animation/{asset_stem}"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_loads_gltf_closure_and_missing_resource_failure_preserves_publication() {
    let root = temp_directory("gltf-cli");
    let source = root.join("actor-external.gltf");
    let output = root.join("imported");
    let closure = external_gltf(
        ANIMATED_GLB,
        "buffers/actor.bin",
        Some("textures/actor.png"),
    );
    fs::write(&source, &closure.root_json).unwrap();
    for resource in &closure.resources {
        let path = root.join(&resource.uri);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, &resource.bytes).unwrap();
    }
    let binary = env!("CARGO_BIN_EXE_rusty-asset-import");
    let initialized = Command::new(binary)
        .arg("init-sidecar")
        .arg(&source)
        .output()
        .unwrap();
    assert!(initialized.status.success());
    let unchanged = Command::new(binary)
        .arg("validate-sidecar")
        .arg(&source)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&unchanged.stdout).contains("status unchanged"));
    let buffer_path = root.join("buffers/actor.bin");
    let original_buffer = fs::read(&buffer_path).unwrap();
    let mut changed_buffer = original_buffer.clone();
    *changed_buffer.last_mut().unwrap() ^= 1;
    fs::write(&buffer_path, &changed_buffer).unwrap();
    let changed = Command::new(binary)
        .arg("validate-sidecar")
        .arg(&source)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&changed.stdout).contains("status contentChanged"));
    fs::write(&buffer_path, original_buffer).unwrap();
    let result = Command::new(binary)
        .arg("write")
        .arg(&source)
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(output.join("actor-external.glb").is_file());
    let runtime_before = fs::read(output.join("actor-external.glb")).unwrap();
    let asset_stem = animated_asset_stem(&runtime_before);
    let manifest_path = format!("{asset_stem}.import.json");
    let manifest_before = fs::read(output.join(&manifest_path)).unwrap();

    fs::remove_file(root.join("textures/actor.png")).unwrap();
    let rejected = Command::new(binary)
        .arg("write")
        .arg(&source)
        .arg(&output)
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("referenced resource"));
    assert_eq!(
        fs::read(output.join(&manifest_path)).unwrap(),
        manifest_before
    );
    assert_eq!(
        fs::read(output.join("actor-external.glb")).unwrap(),
        runtime_before
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_imports_valid_json_above_retired_source_byte_quota() {
    let root = temp_directory("oversized-source");
    let source = root.join("oversized.mesh.json");
    let output = root.join("imported");
    let mut padded = VALID.as_bytes().to_vec();
    padded.resize(64 * 1024 * 1024 + 1, b' ');
    fs::write(&source, padded).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_rusty-asset-import"))
        .arg("write")
        .arg(&source)
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(output.is_dir());

    let manifest = output.join("fixture-triangle.import.json");
    let mut existing = fs::read(&manifest).unwrap();
    existing.resize(4 * 1024 * 1024 + 1, b' ');
    fs::write(manifest, existing).unwrap();
    let plan = Command::new(env!("CARGO_BIN_EXE_rusty-asset-import"))
        .arg("plan")
        .arg(&source)
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    assert!(String::from_utf8_lossy(&plan.stdout).contains("reimportPlan: noop"));

    fs::remove_dir_all(root).unwrap();
}

fn temp_directory(tag: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("rusty-asset-import-{tag}-{}", std::process::id()));
    if path.exists() {
        fs::remove_dir_all(&path).unwrap();
    }
    fs::create_dir(&path).unwrap();
    path
}

fn artifact<'a>(plan: &'a ImportPlan, path: &str) -> &'a GeneratedArtifact {
    plan.files
        .iter()
        .find(|artifact| artifact.relative_path == path)
        .unwrap_or_else(|| panic!("missing artifact {path}"))
}

fn test_glb(json: &str, bin: &[u8]) -> Vec<u8> {
    let mut json = json.as_bytes().to_vec();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut bin = bin.to_vec();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut bytes = Vec::with_capacity(total);
    bytes.extend_from_slice(b"glTF");
    bytes.extend_from_slice(&2u32.to_le_bytes());
    bytes.extend_from_slice(&(total as u32).to_le_bytes());
    bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0x4e4f_534au32.to_le_bytes());
    bytes.extend_from_slice(&json);
    bytes.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0x004e_4942u32.to_le_bytes());
    bytes.extend_from_slice(&bin);
    bytes
}

#[test]
fn skinned_import_preserves_large_rig_and_shared_skin_tables() {
    let base = static_triangle_glb();
    let json_length = u32::from_le_bytes(base[12..16].try_into().unwrap()) as usize;
    let mut json: serde_json::Value = serde_json::from_slice(&base[20..20 + json_length]).unwrap();
    let mut bin = base[28 + json_length..].to_vec();
    for _ in 0..3 {
        for joint in [256u16, 0, 0, 0] {
            bin.extend_from_slice(&joint.to_le_bytes());
        }
    }
    for _ in 0..3 {
        for weight in [1f32, 0., 0., 0.] {
            bin.extend_from_slice(&weight.to_le_bytes());
        }
    }
    for time in [0f32, 1.] {
        bin.extend_from_slice(&time.to_le_bytes());
    }
    for _ in 0..6 {
        bin.extend_from_slice(&0f32.to_le_bytes());
    }
    json["buffers"][0]["byteLength"] = bin.len().into();
    json["bufferViews"].as_array_mut().unwrap().extend([
        serde_json::json!({"buffer":0,"byteOffset":44,"byteLength":24,"target":34962}),
        serde_json::json!({"buffer":0,"byteOffset":68,"byteLength":48,"target":34962}),
    ]);
    json["accessors"].as_array_mut().unwrap().extend([
        serde_json::json!({"bufferView":2,"componentType":5123,"count":3,"type":"VEC4"}),
        serde_json::json!({"bufferView":3,"componentType":5126,"count":3,"type":"VEC4"}),
    ]);
    json["meshes"][0]["primitives"][0]["attributes"]["JOINTS_0"] = 2.into();
    json["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"] = 3.into();
    let nodes = json["nodes"].as_array_mut().unwrap();
    nodes[0] = serde_json::json!({"name":"Mesh0","mesh":0,"skin":0});
    for index in 0..257 {
        nodes.push(serde_json::json!({"name":format!("Joint{index:03}")}));
    }
    nodes[1]["children"] = serde_json::json!((2..258).collect::<Vec<_>>());
    for index in 1..129 {
        nodes.push(serde_json::json!({"name":format!("Mesh{index}"),"mesh":0,"skin":index}));
    }
    json["scenes"][0]["nodes"] = serde_json::json!([vec![0, 1], (258..386).collect()].concat());
    json["skins"] = serde_json::json!(vec![
        serde_json::json!({
            "joints": (1..258).collect::<Vec<_>>()
        });
        129
    ]);
    json["bufferViews"].as_array_mut().unwrap().extend([
        serde_json::json!({"buffer":0,"byteOffset":116,"byteLength":8}),
        serde_json::json!({"buffer":0,"byteOffset":124,"byteLength":24}),
    ]);
    json["accessors"].as_array_mut().unwrap().extend([
        serde_json::json!({"bufferView":4,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]}),
        serde_json::json!({"bufferView":5,"componentType":5126,"count":2,"type":"VEC3"}),
    ]);
    json["animations"] = serde_json::json!([{"name":"idle",
        "samplers":[{"input":4,"output":5,"interpolation":"LINEAR"}],
        "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}}]
    }]);
    let source = test_glb(&serde_json::to_string(&json).unwrap(), &bin);
    let outcome = import_animated_glb_asset(
        &SourceUri::RelativePath("shared-large-rig.glb".to_owned()),
        &source,
        &ImportContext::default(),
    );
    let assets = outcome
        .assets
        .unwrap_or_else(|| panic!("{:?}", outcome.diagnostics));
    let rig = assets
        .animated_mesh
        .rig
        .expect("large named rig is retained");
    assert_eq!(rig.joints.len(), 257);
    assert_eq!(assets.receipt.skin_count, 129);
    assert_eq!(assets.receipt.joint_count, 129 * 257);
}

#[test]
fn imported_materials_are_not_limited_by_voxel_palette_capacity() {
    let source = rewrite_glb_json(&static_triangle_glb(), |json| {
        json["materials"] = serde_json::json!(vec![serde_json::json!({}); 4096]);
        let primitive = json["meshes"][0]["primitives"][0].clone();
        json["meshes"][0]["primitives"] = serde_json::Value::Array(
            (0..4096)
                .map(|index| {
                    let mut p = primitive.clone();
                    p["material"] = index.into();
                    p
                })
                .collect(),
        );
    });
    let outcome = import_animated_glb_asset(
        &SourceUri::RelativePath("many-materials.glb".to_owned()),
        &source,
        &ImportContext::default(),
    );
    let assets = outcome
        .assets
        .expect("4096 used materials fit renderer slots");
    assert_eq!(assets.receipt.material_count, 4096);
    assert_eq!(assets.animated_mesh.embedded_material_slots.len(), 4096);
    assert_eq!(
        assets.animated_mesh.embedded_material_slots[4095].source_material_slot,
        4095
    );
}

#[test]
fn static_and_animated_glb_import_accept_bodies_above_old_conversion_byte_cap() {
    for (name, mut source) in [
        ("static", static_triangle_glb()),
        ("animated", ANIMATED_GLB.to_vec()),
    ] {
        let json_length = u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
        let bin_header = 20 + json_length;
        let bin_start = bin_header + 8;
        source.resize(64 * 1024 * 1024 + 4, 0);
        let bin_length = source.len() - bin_start;
        source[bin_header..bin_header + 4].copy_from_slice(&(bin_length as u32).to_le_bytes());
        let source_length = source.len() as u32;
        source[8..12].copy_from_slice(&source_length.to_le_bytes());
        let source = rewrite_glb_json(&source, |json| {
            json["buffers"][0]["byteLength"] = serde_json::json!(bin_length);
        });
        let result = import_animated_glb_asset(
            &SourceUri::RelativePath(format!("content/{name}-large.glb")),
            &source,
            &ImportContext::default(),
        );
        assert!(result.assets.is_some(), "{name}: {:?}", result.diagnostics);
    }
}

fn rewrite_glb_json(source: &[u8], mutate: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    assert_eq!(&source[..4], b"glTF");
    let json_length = u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
    let old_json_end = 20 + json_length;
    let mut root: serde_json::Value = serde_json::from_slice(&source[20..old_json_end]).unwrap();
    mutate(&mut root);
    let mut json = serde_json::to_vec(&root).unwrap();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + source.len() - old_json_end;
    let mut rewritten = Vec::with_capacity(total);
    rewritten.extend_from_slice(b"glTF");
    rewritten.extend_from_slice(&2u32.to_le_bytes());
    rewritten.extend_from_slice(&(total as u32).to_le_bytes());
    rewritten.extend_from_slice(&(json.len() as u32).to_le_bytes());
    rewritten.extend_from_slice(&0x4e4f_534au32.to_le_bytes());
    rewritten.extend_from_slice(&json);
    rewritten.extend_from_slice(&source[old_json_end..]);
    rewritten
}

fn static_triangle_glb() -> Vec<u8> {
    let mut bin = Vec::new();
    for value in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend_from_slice(&value.to_le_bytes());
    }
    for index in [0u16, 1, 2] {
        bin.extend_from_slice(&index.to_le_bytes());
    }
    bin.extend_from_slice(&[0, 0]);
    test_glb(
        r#"{
          "asset":{"version":"2.0"},
          "scene":0,
          "scenes":[{"nodes":[0]}],
          "nodes":[{"mesh":0}],
          "buffers":[{"byteLength":44}],
          "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":36,"target":34962},
            {"buffer":0,"byteOffset":36,"byteLength":6,"target":34963}
          ],
          "accessors":[
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}
          ],
          "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1,"mode":4}]}]
        }"#,
        &bin,
    )
}

fn static_unlit_glb() -> Vec<u8> {
    BASE64.decode(STATIC_UNLIT_GLB_BASE64.trim()).unwrap()
}

fn embedded_webp_texture_extension_glb() -> Vec<u8> {
    // A valid one-pixel VP8 WebP. The fixture deliberately uses the extension
    // form with no core texture source, matching the historical source shape.
    const WEBP_1X1: &[u8] = &[
        0x52, 0x49, 0x46, 0x46, 0x22, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50, 0x38,
        0x20, 0x16, 0x00, 0x00, 0x00, 0xd0, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0x01, 0x00, 0x01, 0x00,
        0x01, 0x40, 0x26, 0x25, 0xa4, 0x00, 0x03, 0x70, 0x00, 0xfe, 0xfb, 0x94, 0x00, 0x00,
    ];
    assert_eq!(&ANIMATED_GLB[..4], b"glTF");
    let json_length = u32::from_le_bytes(ANIMATED_GLB[12..16].try_into().unwrap()) as usize;
    let json_end = 20 + json_length;
    let bin_header = json_end;
    assert_eq!(
        u32::from_le_bytes(
            ANIMATED_GLB[bin_header + 4..bin_header + 8]
                .try_into()
                .unwrap()
        ),
        0x004e_4942
    );
    let bin_length =
        u32::from_le_bytes(ANIMATED_GLB[bin_header..bin_header + 4].try_into().unwrap()) as usize;
    let bin_start = bin_header + 8;
    let mut root: serde_json::Value = serde_json::from_slice(&ANIMATED_GLB[20..json_end]).unwrap();
    let mut bin = ANIMATED_GLB[bin_start..bin_start + bin_length].to_vec();
    let webp_offset = bin.len();
    bin.extend_from_slice(WEBP_1X1);

    root["buffers"][0]["byteLength"] = serde_json::json!(bin.len());
    let buffer_view_index = root["bufferViews"].as_array().unwrap().len();
    root["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "buffer": 0,
            "byteOffset": webp_offset,
            "byteLength": WEBP_1X1.len()
        }));
    root["images"][0] = serde_json::json!({
        "name": "embedded-webp",
        "mimeType": "image/webp",
        "bufferView": buffer_view_index
    });
    root["textures"][0] = serde_json::json!({
        "sampler": 0,
        "extensions": {"EXT_texture_webp": {"source": 0}}
    });
    root["extensionsUsed"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("EXT_texture_webp"));
    root["extensionsRequired"] = serde_json::json!(["EXT_texture_webp"]);
    test_glb(&serde_json::to_string(&root).unwrap(), &bin)
}

fn external_gltf(glb: &[u8], buffer_uri: &str, image_uri: Option<&str>) -> GltfSourceClosure {
    assert_eq!(&glb[..4], b"glTF");
    let json_length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json_end = 20 + json_length;
    let mut root: serde_json::Value = serde_json::from_slice(&glb[20..json_end]).unwrap();
    let bin_header = json_end;
    assert_eq!(
        u32::from_le_bytes(glb[bin_header + 4..bin_header + 8].try_into().unwrap()),
        0x004e_4942
    );
    let bin_start = bin_header + 8;
    let declared_buffer_length = root["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    let bin = glb[bin_start..bin_start + declared_buffer_length].to_vec();
    root["buffers"][0]["uri"] = serde_json::Value::String(buffer_uri.to_owned());
    let mut resources = vec![GltfResource {
        uri: buffer_uri.to_owned(),
        bytes: bin.clone().into(),
    }];
    if let Some(image_uri) = image_uri {
        let view_index = root["images"][0]["bufferView"].as_u64().unwrap() as usize;
        let view = &root["bufferViews"][view_index];
        let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
        let length = view["byteLength"].as_u64().unwrap() as usize;
        let image_bytes = bin[offset..offset + length].to_vec();
        let image = root["images"][0].as_object_mut().unwrap();
        image.remove("bufferView");
        image.insert(
            "uri".to_owned(),
            serde_json::Value::String(image_uri.to_owned()),
        );
        resources.push(GltfResource {
            uri: image_uri.to_owned(),
            bytes: image_bytes.into(),
        });
        resources.sort_by(|left, right| left.uri.cmp(&right.uri));
    }
    GltfSourceClosure {
        root_json: serde_json::to_vec(&root).unwrap(),
        resources,
    }
}

#[test]
fn glb_embedded_buffer_is_packed_without_companions() {
    let original = static_triangle_glb();
    let parsed = gltf::Gltf::from_slice(&original).unwrap();
    let data = BASE64.encode(parsed.blob.as_ref().unwrap());
    let source = rewrite_glb_json(&original, |root| {
        let mut buffer = root["buffers"][0].clone();
        buffer["uri"] = serde_json::json!(format!("data:application/octet-stream;base64,{data}"));
        root["buffers"].as_array_mut().unwrap().push(buffer);
        for view in root["bufferViews"].as_array_mut().unwrap() {
            view["buffer"] = serde_json::json!(1);
        }
    });
    assert!(relative_uris(&source).unwrap().is_empty());
    let packed = admit_glb(&source, Vec::new()).unwrap();
    let parsed = gltf::Gltf::from_slice(&packed).unwrap();
    assert_eq!(parsed.buffers().count(), 1);
    assert!(parsed
        .buffers()
        .all(|buffer| matches!(buffer.source(), gltf::buffer::Source::Bin)));
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("embedded.glb".into()),
        &packed,
        &ImportContext::default(),
    );
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
}

#[test]
fn animated_glb_uses_first_scene_when_default_is_omitted() {
    let source = rewrite_glb_json(&static_triangle_glb(), |root| {
        root.as_object_mut().unwrap().remove("scene");
    });
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("no-default.glb".into()),
        &source,
        &ImportContext::default(),
    );
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    assert!(imported.assets.is_some());
}

#[test]
fn glb_exact_byte_fast_path_preserves_embedded_buffer_validation() {
    for count in [0, 2] {
        let source = rewrite_glb_json(&static_triangle_glb(), |root| {
            root.as_object_mut().unwrap().remove("bufferViews");
            root.as_object_mut().unwrap().remove("accessors");
            root.as_object_mut().unwrap().remove("meshes");
            root["nodes"] = serde_json::json!([{}]);
            root["buffers"] = serde_json::Value::Array(
                (0..count)
                    .map(|_| serde_json::json!({"byteLength": 4}))
                    .collect(),
            );
        });
        assert!(admit_glb(&source, Vec::new()).is_err());
    }
}

#[test]
fn animated_glb_preserves_mixamo_names_for_joint_attachments() {
    let source = rewrite_glb_json(ANIMATED_GLB, |document| {
        for node in document["nodes"].as_array_mut().unwrap() {
            if let Some(name) = node["name"].as_str() {
                node["name"] = serde_json::json!(format!("mixamorig:{name}"));
            }
        }
    });
    let result = import_animated_glb_asset(
        &SourceUri::RelativePath("actor.glb".to_owned()),
        &source,
        &ImportContext::default(),
    );
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let mesh = result.assets.unwrap().animated_mesh;
    let rig = mesh
        .rig
        .expect("authored names must not discard the named skin rig");
    assert!(!rig.joints.is_empty());
    assert!(rig
        .joints
        .iter()
        .all(|joint| joint.id.starts_with("mixamorig:")));
    rig.validate().unwrap();
    assert_eq!(mesh.clips.len(), 3);
}

/// Closure admission of a GLB root, parsed for the call.
fn admit_glb(root: &[u8], resources: Vec<GltfResource<'_>>) -> Result<Vec<u8>, ImportDiagnostic> {
    let root = ParsedGlb::parse(root)?;
    admit_glb_source(&GlbSourceClosure {
        root: &root,
        resources,
        uris: ResourceUris::Canonical,
    })
    .map(|(packed, _)| packed.into_owned())
}

fn relative_uris(root: &[u8]) -> Result<Vec<String>, ImportDiagnostic> {
    ParsedGlb::parse(root)?.relative_resource_uris(ResourceUris::Canonical)
}

#[test]
fn a_skinned_animated_glb_gives_its_bind_pose_triangles() {
    let model = glb_model_triangles(ANIMATED_GLB).expect("bind-pose triangles");
    assert!(!model.triangles.is_empty());
    assert!(model
        .triangles
        .iter()
        .flatten()
        .all(|index| (*index as usize) < model.positions.len()));
}

fn import_rewritten(
    source: &[u8],
    mutate: impl FnOnce(&mut serde_json::Value),
) -> AnimatedGlbImportOutcome {
    import_animated_glb_asset(
        &SourceUri::RelativePath("fixture.glb".to_owned()),
        &rewrite_glb_json(source, mutate),
        &ImportContext::default(),
    )
}

/// A scene the import cannot read names the place at fault.
#[test]
fn hierarchy_primitive_and_skin_refusals_are_source_locatable() {
    let refusal = |source: &[u8], mutate: &dyn Fn(&mut serde_json::Value)| {
        let outcome = import_rewritten(source, mutate);
        assert!(outcome.assets.is_none());
        let refusal = &outcome.diagnostics[0];
        (refusal.code, refusal.locus.clone())
    };
    let triangle = static_triangle_glb();
    assert_eq!(
        refusal(&triangle, &|json| json["nodes"][0]["children"] =
            serde_json::json!([0])),
        (ImportCode::MalformedSource, "source.nodes[0]".to_owned()),
        "a cycle"
    );
    assert_eq!(
        refusal(&triangle, &|json| {
            json["nodes"] = serde_json::json!([{"mesh": 0, "children": [1]}, {"mesh": 0}]);
            json["scenes"][0]["nodes"] = serde_json::json!([0, 1]);
        }),
        (ImportCode::MalformedSource, "source.nodes[1]".to_owned()),
        "a node under two parents"
    );
    assert_eq!(
        refusal(&triangle, &|json| json["meshes"][0]["primitives"][0]
            ["mode"] = 1.into()),
        (
            ImportCode::MalformedSource,
            "source.meshes[0].primitives[0].mode".to_owned()
        )
    );
    assert_eq!(
        refusal(&triangle, &|json| json["nodes"][0]["scale"] =
            serde_json::json!([1.0, 0.0, 0.0])),
        (
            ImportCode::MalformedSource,
            "source.triangles[0]".to_owned()
        ),
        "a flattened triangle"
    );
    assert_eq!(
        refusal(ANIMATED_GLB, &|json| {
            let joints = json["skins"][0]["joints"].as_array_mut().unwrap();
            joints.truncate(1);
            json["skins"][0]
                .as_object_mut()
                .unwrap()
                .remove("inverseBindMatrices");
        })
        .0,
        ImportCode::InvalidAnimation,
        "a vertex names a joint its skin does not have"
    );
}

/// Nodes place, morph targets move and a mirroring node turns the triangles
/// it draws, so they still face out.
#[test]
fn a_scene_at_rest_is_placed_morphed_and_faces_out() {
    let source = rewrite_glb_json(&static_triangle_glb(), |json| {
        json["meshes"][0]["primitives"][0]["targets"] = serde_json::json!([{"POSITION": 0}]);
        json["meshes"][0]["weights"] = serde_json::json!([1.0]);
        json["nodes"] = serde_json::json!([
            {"translation": [10.0, 0.0, 0.0], "children": [1]},
            {"mesh": 0, "scale": [-1.0, 1.0, 1.0]}
        ]);
    });
    let model = glb_model_triangles(&source).unwrap();
    assert_eq!(
        model.positions,
        [[10.0, 0.0, 0.0], [8.0, 0.0, 0.0], [10.0, 2.0, 0.0]]
    );
    assert_eq!(model.triangles, [[0, 2, 1]]);
}
