use asset_import::*;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};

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

/// `bytes` as `rusty asset check` reads them.
fn import(bytes: &[u8]) -> GlbImport {
    match ParsedGlb::parse(bytes) {
        Ok(glb) => check_glb(&glb),
        Err(refusal) => GlbImport {
            mesh: None,
            diagnostics: vec![refusal],
        },
    }
}

#[test]
fn an_animated_glb_is_described_by_its_clips_rig_and_materials() {
    let identity = "c71255a41c0373f0d2ef52593369d5fd9d2f6220ae548aff8cd6bf5edb403674";
    let opened = import_trusted_glb(&ParsedGlb::decode(ANIMATED_GLB).unwrap(), identity);
    let mesh = opened.mesh.unwrap();
    assert_eq!(opened.diagnostics, []);
    mesh.validate().unwrap();
    assert_eq!(mesh.asset, format!("mesh-animation/{identity}"));
    assert_eq!(mesh.identity, Some(format!("sha256:{identity}")));
    assert_eq!(
        mesh.clips
            .iter()
            .map(|clip| clip.id.as_str())
            .collect::<Vec<_>>(),
        ["idle", "run", "jump"]
    );
    assert_eq!(mesh.default_clip.as_deref(), Some("idle"));
    assert_eq!(
        mesh.embedded_material_slots,
        vec![render_model::AnimatedMeshEmbeddedMaterialSlot {
            slot: 0,
            source_material_slot: 0,
        }]
    );
    assert!(mesh.material_slots.is_empty());
    let rig = mesh.rig.as_ref().expect("a named skin rig");
    assert_eq!(rig.joints.len(), 45);
    assert!(
        rig.joints
            .iter()
            .filter(|joint| joint.parent.is_none())
            .count()
            > 1
    );
    // A tool's check reads the same descriptor, under no identity.
    let checked = import(ANIMATED_GLB).mesh.unwrap();
    assert_eq!(checked.identity, None);
    assert_eq!((checked.clips, checked.rig), (mesh.clips, mesh.rig));
}

#[test]
fn animated_glb_admits_large_texture_transform() {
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
    let imported = import(&source);
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let assets = imported.mesh.expect("an f32-finite transform is admitted");
    assert_eq!(assets.clips.len(), 3);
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
    let imported = import(&source);
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let assets = imported.mesh.unwrap();
    assert_eq!(assets.clips.len(), 3);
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
    assert!(import(&invalid).has_errors());

    // Optional exporter metadata must not become support for required semantics.
    for extension in ["FB_ngon_encoding", "VENDOR_unknown"] {
        let required = rewrite_glb_json(&source, |root| {
            root["extensionsRequired"] = serde_json::json!([extension]);
        });
        let rejected = import(&required);
        assert!(rejected.mesh.is_none());
        assert!(rejected
            .diagnostics
            .iter()
            .any(|d| d.code == ImportCode::UnsupportedFeature));
    }
}

#[test]
fn animated_glb_admits_required_embedded_webp_texture_extension() {
    let source = embedded_webp_texture_extension_glb();

    let imported = import(&source);
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let assets = imported.mesh.expect("embedded WebP GLB is admitted");
    assert_eq!(
        assets.embedded_material_slots,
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
        let imported = import(&source);
        assert!(imported.mesh.is_none());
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
        let plan = import(&source);
        assert!(plan.has_errors());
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
    let imported = import(&source);
    assert!(imported.mesh.is_none());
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
    let imported = import(LOADING_BAY_BUTTON_GLB);
    assert!(imported.mesh.is_none());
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

    let imported = import(&first);
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let descriptor = imported.mesh.unwrap();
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
    let imported = import_trusted_glb(&ParsedGlb::decode(&packed).unwrap(), &"0".repeat(64));
    assert!(imported.mesh.is_some(), "{:?}", imported.diagnostics);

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
    let imported = import(&packed);
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    let assets = imported.mesh.unwrap();
    assets.validate().unwrap();
    assert_eq!(
        assets
            .clips
            .iter()
            .map(|clip| clip.id.as_str())
            .collect::<Vec<_>>(),
        ["toggle-on", "toggle-off", "toggle"]
    );
    assert!(!assets.embedded_material_slots.is_empty());
    assert!(assets
        .bounds
        .min
        .iter()
        .chain(assets.bounds.max.iter())
        .all(|value| value.is_finite()));
}

#[test]
fn a_glb_without_clips_or_skin_is_a_mesh_with_neither() {
    let mesh = import(&static_unlit_glb()).mesh.unwrap();
    assert!(mesh.clips.is_empty());
    assert_eq!(mesh.default_clip, None);
    assert_eq!(mesh.rig, None);
    assert_eq!(mesh.embedded_material_slots.len(), 1);
}

/// A static mesh is measured over every vertex it holds, whether a tool
/// checks it or a running product opens it.
#[test]
fn a_static_mesh_is_measured_with_the_vertices_no_triangle_names() {
    let mut bin = Vec::new();
    for value in [
        0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 10.0, 0.0, 0.0,
    ] {
        bin.extend_from_slice(&value.to_le_bytes());
    }
    for index in [0u16, 1, 2, 0] {
        bin.extend_from_slice(&index.to_le_bytes());
    }
    let glb = test_glb(
        r#"{
          "asset":{"version":"2.0"},
          "scene":0,
          "scenes":[{"nodes":[0]}],
          "nodes":[{"mesh":0}],
          "buffers":[{"byteLength":56}],
          "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":48,"target":34962},
            {"buffer":0,"byteOffset":48,"byteLength":6,"target":34963}
          ],
          "accessors":[
            {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[10,1,0]},
            {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}
          ],
          "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1,"mode":4}]}]
        }"#,
        &bin,
    );
    let checked = import(&glb).mesh.unwrap();
    let trusted = import_trusted_glb(&ParsedGlb::decode(&glb).unwrap(), "test")
        .mesh
        .unwrap();
    assert_eq!(checked.bounds.max, [10.0, 1.0, 0.0]);
    assert_eq!(trusted.bounds, checked.bounds);
    // A surface query needs only the vertices its triangles name.
    assert_eq!(glb_model_triangles(&glb).unwrap().positions.len(), 3);
}

/// A skinned triangle mesh without clips of its own admits, measured as an
/// animated mesh in its bind pose, with the rig its skin names: the same
/// joints the GLB with its clips names, so a clip pack binds to it by joint
/// names (#11009).
#[test]
fn a_skinned_mesh_without_clips_admits_with_the_rig_its_skin_names() {
    let clipless = rewrite_glb_json(ANIMATED_GLB, |root| {
        root.as_object_mut().unwrap().remove("animations");
    });
    let admitted = import(&clipless);
    let imported = admitted
        .mesh
        .unwrap_or_else(|| panic!("admitted: {:?}", admitted.diagnostics));
    let descriptor = &imported;
    descriptor.validate().unwrap();
    assert!(descriptor.clips.is_empty());
    assert_eq!(descriptor.default_clip, None);
    let rig = descriptor.rig.as_ref().expect("its skin names a rig");

    // The same skin with its clips names the same joints, in the same
    // hierarchy: a clip pack made from it binds by joint names.
    let clipped = import(ANIMATED_GLB).mesh.unwrap();
    let ids = |rig: &render_model::AnimationRigSignature| {
        rig.joints
            .iter()
            .map(|joint| (joint.id.clone(), joint.parent.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(rig), ids(clipped.rig.as_ref().unwrap()));
    assert_eq!(descriptor.bounds, clipped.bounds);
}

#[test]
fn animated_glb_rejects_external_over_quota_and_non_finite_sources_without_artifacts() {
    let external = test_glb(
        r#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":4}],"images":[{"uri":"actor.png"}]}"#,
        &[0; 4],
    );
    let external_plan = import(&external);
    assert!(external_plan.has_errors());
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
    let external_buffer_plan = import(&external_buffer);
    assert!(external_buffer_plan.has_errors());
    assert!(external_buffer_plan
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == ImportCode::ExternalResource));

    let malformed_plan = import(b"not a GLB");
    assert!(malformed_plan.has_errors());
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
    let extension_plan = import(&required_extension);
    assert!(extension_plan.has_errors());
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
    let non_finite_plan = import(&non_finite);
    assert!(non_finite_plan.has_errors());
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
    let duplicate_clip_plan = import(&duplicate_clip);
    assert!(duplicate_clip_plan.has_errors());
    assert!(
        duplicate_clip_plan
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == ImportCode::InvalidAnimation),
        "{:?}",
        duplicate_clip_plan.diagnostics
    );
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
    let outcome = import(&source);
    let assets = outcome
        .mesh
        .unwrap_or_else(|| panic!("{:?}", outcome.diagnostics));
    let rig = assets.rig.expect("large named rig is retained");
    assert_eq!(rig.joints.len(), 257);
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
    let imported = import(&packed);
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
}

#[test]
fn animated_glb_uses_first_scene_when_default_is_omitted() {
    let source = rewrite_glb_json(&static_triangle_glb(), |root| {
        root.as_object_mut().unwrap().remove("scene");
    });
    let imported = import(&source);
    assert!(!imported.has_errors(), "{:?}", imported.diagnostics);
    assert!(imported.mesh.is_some());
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
    let result = import(&source);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let mesh = result.mesh.unwrap();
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

/// What a tool refuses of the files a GLB names beside it.
#[test]
fn a_closure_refuses_paths_out_of_the_project_and_resources_it_does_not_name() {
    let with_buffer = |uri: &str| {
        test_glb(
            &serde_json::json!({
                "asset": {"version": "2.0"},
                "buffers": [{"byteLength": 4}, {"uri": uri, "byteLength": 4}]
            })
            .to_string(),
            &[0; 4],
        )
    };
    for uri in [
        "https://example.invalid/geometry.bin",
        "/tmp/geometry.bin",
        "../geometry.bin",
        "nested\\geometry.bin",
        "geometry.bin?revision=1",
    ] {
        let refusal = relative_uris(&with_buffer(uri)).unwrap_err();
        assert_eq!(refusal.code, ImportCode::ExternalResource, "{uri}");
    }
    let held = |uri: &str| GltfResource {
        uri: uri.to_owned(),
        bytes: vec![0; 4].into(),
    };
    let root = with_buffer("geometry.bin");
    admit_glb(&root, vec![held("geometry.bin")]).expect("exactly what it names");
    for (resources, code) in [
        (vec![], ImportCode::ExternalResource),
        (
            vec![held("geometry.bin"), held("other.bin")],
            ImportCode::ExternalResource,
        ),
        (
            vec![held("geometry.bin"), held("geometry.bin")],
            ImportCode::MalformedSource,
        ),
    ] {
        assert_eq!(admit_glb(&root, resources).unwrap_err().code, code);
    }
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

/// A vertex's weights sum to 1 over both its sets (#12382).
#[test]
fn a_second_set_of_influences_deforms_with_the_first() {
    let one = glb_model_triangles(ANIMATED_GLB).unwrap();
    let mut skinned = 0;
    let doubled = rewrite_glb_json(ANIMATED_GLB, |json| {
        for mesh in json["meshes"].as_array_mut().unwrap() {
            for primitive in mesh["primitives"].as_array_mut().unwrap() {
                let attributes = primitive["attributes"].as_object_mut().unwrap();
                for name in ["JOINTS", "WEIGHTS"] {
                    if let Some(first) = attributes.get(&format!("{name}_0")).cloned() {
                        attributes.insert(format!("{name}_1"), first);
                        skinned += 1;
                    }
                }
            }
        }
    });
    assert!(skinned > 0);
    let two = glb_model_triangles(&doubled).unwrap();
    assert_eq!(one.positions.len(), two.positions.len());
    for (one, two) in one.positions.iter().zip(&two.positions) {
        for axis in 0..3 {
            assert!((one[axis] - two[axis]).abs() < 1.0e-5, "{one:?} {two:?}");
        }
    }
}

fn import_rewritten(source: &[u8], mutate: impl FnOnce(&mut serde_json::Value)) -> GlbImport {
    import(&rewrite_glb_json(source, mutate))
}

/// A scene the import cannot read names the place at fault.
#[test]
fn hierarchy_primitive_and_skin_refusals_are_source_locatable() {
    let refusal = |source: &[u8], mutate: &dyn Fn(&mut serde_json::Value)| {
        let outcome = import_rewritten(source, mutate);
        assert!(outcome.mesh.is_none());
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
