use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use asset_catalog::{AssetCatalog, CatalogEntry};
use core_assets::{AssetHash, AssetId, AssetKind};
use gltf::buffer::Source as BufferSource;
use gltf::image::Source as ImageSource;
use render_model::{
    animation_rig_bind_rest, AnimatedMeshAsset, AnimatedMeshEmbeddedMaterialSlot,
    AnimatedMeshRuntimeFormat, AnimationBindRestConvention, AnimationClipDescriptor,
    AnimationRigJoint, AnimationRigRestJoint, AnimationRigSignature, AnimationRootConvention,
    MeshBoundsDescriptor,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use voxel_convert::{
    import_animated_mesh_source_for_visual_metadata, import_parsed_mesh_source,
    AnimationChannelValues, AnimationProperty, ImportMode, MeshSourceFormat,
    MeshSourceImportRequest, ParsedGltf,
};

use crate::{
    gltf_package::glb_json_document, ImportCode, ImportContext, ImportDiagnostic, ImportSeverity,
    ParsedGlb, SourceUri,
};

pub const SUPPORTED_ANIMATED_GLB_VERSION: u32 = 2;
/// Texture transforms may select TEXCOORD_0 through TEXCOORD_3. render-wgpu
/// reads TEXCOORD_0 and TEXCOORD_1; a later set reads TEXCOORD_0.
pub const MAX_ANIMATED_GLB_TEXTURE_COORD_SET: u64 = 3;
/// The admitted GLB's embedded animation classification. Both variants retain
/// the existing GLB mesh resource and `AnimatedMeshAsset` wire lifecycle; this
/// readout avoids describing a zero-clip resource as animated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GlbAnimationKind {
    Static,
    Animated,
}

impl GlbAnimationKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Static => "staticGlb",
            Self::Animated => "animatedGlb",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimatedGlbImportReceipt {
    /// `Static` means the admitted GLB has zero embedded clips.
    pub animation_kind: GlbAnimationKind,
    pub source_hash: String,
    pub source_byte_count: u64,
    pub node_count: u32,
    pub mesh_count: u32,
    pub primitive_count: u32,
    pub material_count: u32,
    pub texture_count: u32,
    pub image_count: u32,
    pub skin_count: u32,
    pub joint_count: u32,
    pub clip_count: u32,
    pub channel_count: u32,
    pub keyframe_count: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportedAnimatedGlb {
    pub animated_mesh: AnimatedMeshAsset,
    pub catalog: AssetCatalog,
    /// Where the runtime resource is published: the imported source bytes,
    /// unchanged.
    pub runtime_resource_path: String,
    pub receipt: AnimatedGlbImportReceipt,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimatedGlbImportOutcome {
    pub assets: Option<ImportedAnimatedGlb>,
    pub diagnostics: Vec<ImportDiagnostic>,
}

impl AnimatedGlbImportOutcome {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(ImportDiagnostic::is_error)
    }
}

/// The triangles a GLB draws at rest, in its own model space: positions and
/// each triangle's corner indices into them.
#[derive(Debug, Clone, PartialEq)]
pub struct GlbModelTriangles {
    pub positions: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

/// The triangles an admitted GLB draws at rest, in its own model space: each
/// mesh node's primitives under the node's model transform (an animated or
/// skinned model in its bind pose), as a surface query builds them into a
/// placed mesh. `source_hash` is the admitted body's content identity
/// (`sha256:<hex>`).
pub fn glb_model_triangles(source: &[u8], source_hash: &str) -> Result<GlbModelTriangles, String> {
    // Admitted content is decoded without validation; a document the gltf
    // crate cannot walk is an error, not a panic.
    std::panic::catch_unwind(|| model_triangles(source, source_hash))
        .unwrap_or_else(|_| Err("the GLB document could not be decoded".to_owned()))
}

fn model_triangles(source: &[u8], source_hash: &str) -> Result<GlbModelTriangles, String> {
    let parsed = voxel_convert::decode_glb_document(source)
        .map_err(|error| format!("undecodable GLB 2.0 source: {error}"))?;
    let request = MeshSourceImportRequest {
        source_asset_id: "mesh/model-surface".to_owned(),
        asset_version: 1,
        source_path: "model.glb".to_owned(),
        format: MeshSourceFormat::Glb,
        source_bytes: source.into(),
        expected_source_sha256: None,
        mesh_primitive: None,
    };
    // The static importer refuses skins, animations and morph targets; the
    // animated one gives those models' bind pose.
    let source_hash = source_hash.to_owned();
    let imported = match import_parsed_mesh_source(
        &request,
        source_hash.clone(),
        &parsed,
        &mut ImportMode::trusted(),
    ) {
        Ok(imported) => imported,
        Err(_) => {
            let request = MeshSourceImportRequest {
                source_asset_id: "mesh-animation/model-surface".to_owned(),
                ..request
            };
            import_animated_mesh_source_for_visual_metadata(
                &request,
                source_hash,
                &parsed,
                &mut ImportMode::trusted(),
            )
            .map(|imported| imported.source)
            .map_err(|error| error.to_string())?
        }
    };
    let (scene, mesh) = (imported.scene, imported.mesh);
    let mut triangles: Vec<[u32; 3]> = mesh
        .triangles
        .iter()
        .map(|triangle| triangle.indices)
        .collect();
    // Flattening keeps each primitive's winding; under a node that mirrors it
    // (a negative determinant) that winding faces inward, so turn it back
    // out, as the renderer draws such a node.
    let mirrored: BTreeSet<u32> = scene
        .nodes
        .iter()
        .filter(|node| mirrors(&node.model_transform))
        .map(|node| node.source_node_index)
        .collect();
    for group in &mesh.primitive_groups {
        if mirrored.contains(&group.source_node_index) {
            let start = group.triangle_start as usize;
            let end = start + group.triangle_count as usize;
            for triangle in triangles.get_mut(start..end).into_iter().flatten() {
                triangle.swap(1, 2);
            }
        }
    }
    Ok(GlbModelTriangles {
        positions: mesh.positions,
        triangles,
    })
}

/// Whether a column-major transform turns space inside out.
fn mirrors(transform: &[f64; 16]) -> bool {
    let column = |index: usize| {
        [
            transform[index * 4],
            transform[index * 4 + 1],
            transform[index * 4 + 2],
        ]
    };
    let [x, y, z] = [column(0), column(1), column(2)];
    let cross = [
        y[1] * z[2] - y[2] * z[1],
        y[2] * z[0] - y[0] * z[2],
        y[0] * z[1] - y[1] * z[0],
    ];
    x[0] * cross[0] + x[1] * cross[1] + x[2] * cross[2] < 0.0
}

pub fn import_animated_glb_asset(
    source_uri: &SourceUri,
    source: &[u8],
    context: &ImportContext,
) -> AnimatedGlbImportOutcome {
    import_glb(source_uri, source, None, context, Admission::Checked)
}

/// [`import_animated_glb_asset`] of a GLB the caller already parsed, such as
/// a self-contained root that closure admission returned as it is.
pub fn import_parsed_animated_glb_asset(
    source_uri: &SourceUri,
    source: &ParsedGlb<'_>,
    context: &ImportContext,
) -> AnimatedGlbImportOutcome {
    import_glb(
        source_uri,
        source.bytes(),
        Some(&source.gltf),
        context,
        Admission::Checked,
    )
}

/// Imports a running product's GLB, decoded with [`ParsedGlb::decode`].
/// Runtime content is trusted: `identity`, 64 lowercase hexadecimal digits
/// (the content's SHA-256, which the Engine already knows), stands for its
/// content digest, so its bytes are not hashed, and neither it nor the
/// descriptor made from it is checked. It is measured as
/// [`import_animated_glb_asset`] measures it.
pub fn import_trusted_animated_glb(
    source_uri: &SourceUri,
    source: &ParsedGlb<'_>,
    identity: &str,
) -> AnimatedGlbImportOutcome {
    import_glb(
        source_uri,
        source.bytes(),
        Some(&source.gltf),
        &ImportContext::default(),
        Admission::Trusted(identity),
    )
}

/// How far an import trusts its GLB.
#[derive(Clone, Copy)]
enum Admission<'i> {
    /// A source the import tools admit: hashed and checked.
    Checked,
    /// Runtime content named by its known identity: only decoded.
    Trusted(&'i str),
}

/// `parsed`, when given, is `source` decoded.
fn import_glb(
    source_uri: &SourceUri,
    source: &[u8],
    parsed: Option<&ParsedGltf<'_>>,
    context: &ImportContext,
    admission: Admission<'_>,
) -> AnimatedGlbImportOutcome {
    let mut diagnostics = Vec::new();
    // Animated mesh IDs are content identities, not filename-derived labels.
    // Hashing before source-name inspection means a source can retain its
    // authored spelling (including spaces or uppercase characters) without
    // weakening the canonical AssetId grammar.
    let (source_hash_hex, trusted) = match admission {
        Admission::Checked => (sha256_hex(source), false),
        Admission::Trusted(identity) => (identity.to_owned(), true),
    };
    let Some((asset_id, name, runtime_resource_path)) =
        source_identity(source_uri, &source_hash_hex, trusted, &mut diagnostics)
    else {
        return failed(diagnostics);
    };
    if context.settings.scale != 1.0
        || context.settings.generate_collision
        || context.settings.material_namespace.is_some()
    {
        diagnostics.push(ImportDiagnostic::error(
            ImportCode::InvalidImportSettings,
            asset_id.as_str(),
            "animated GLB import retains exact source bytes and requires scale=1, collision disabled, and no material namespace",
            "apply scale on authored instances and keep GLB-owned materials/collision policy outside the import",
        ));
        return failed(diagnostics);
    }
    let owned;
    let preflight = match parsed {
        Some(parsed) if trusted => {
            glb_json_document(source, source_uri.value()).map(|json| (json, parsed))
        }
        Some(parsed) => preflight(source, parsed, source_uri.value()).map(|json| (json, parsed)),
        None => match parse_and_preflight(source, source_uri.value()) {
            Ok((json, parsed)) => {
                owned = parsed;
                Ok((json, &owned))
            }
            Err(diagnostic) => Err(diagnostic),
        },
    };
    let (json_document, parsed) = match preflight {
        Ok(preflight) => preflight,
        Err(diagnostic) => {
            diagnostics.push(diagnostic);
            return failed(diagnostics);
        }
    };
    let source_hash = format!("sha256:{source_hash_hex}");
    // What the import does with a fault it perceives: the conversion's
    // (`mode`) and this crate's own (`checks`, splats and rigs).
    let mut mode = ImportMode::new(trusted);
    let mut checks = ImportMode::<ImportDiagnostic>::new(trusted);
    let animated_request = MeshSourceImportRequest {
        source_asset_id: asset_id.as_str().to_owned(),
        asset_version: 1,
        source_path: source_uri.value().to_owned(),
        format: MeshSourceFormat::Glb,
        source_bytes: source.into(),
        expected_source_sha256: None,
        mesh_primitive: None,
    };
    let (
        animation_kind,
        source_bounds,
        source_material_slots,
        clips,
        rig,
        channel_count,
        keyframe_count,
    ) = if let Some(measured) = crate::splat_glb::measure(parsed, &mut checks) {
        // Gaussian splats: no triangles to measure or voxelize, no materials.
        // A skinned one names its rig, for clip packs and joint reads; a
        // refused one has none to read.
        let rig = match measured
            .as_ref()
            .map(|_| derive_clipless_rig_signature(&json_document, parsed, &mut checks))
        {
            Err(_) => None,
            Ok(Ok(rig)) => rig,
            Ok(Err(message)) => {
                diagnostics.push(ImportDiagnostic::warning(
                    ImportCode::InvalidAnimation,
                    asset_id.as_str(),
                    message,
                    "export one named skin joint forest before associating clip packs",
                ));
                None
            }
        };
        match measured {
            Ok(bounds) => (
                GlbAnimationKind::Static,
                bounds,
                Vec::new(),
                Vec::new(),
                rig,
                0,
                0,
            ),
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                return failed(diagnostics);
            }
        }
    } else if parsed.document.animations().next().is_some() || skinned_meshes(parsed) {
        // A GLB with a skeleton and clips but no geometry is a clip pack: it
        // has no bind-pose mesh to measure, no materials and empty bounds.
        // A skinned mesh without clips of its own is measured as an animated
        // one and named by its rig, as a skinned splat GLB is, so a clip pack
        // can drive it.
        let clipless = parsed.document.animations().next().is_none();
        let skeleton_only = parsed.document.meshes().next().is_none();
        let conversion_failed = |error: voxel_convert::ConversionError| {
            error
                .diagnostics()
                .iter()
                .map(|item| {
                    ImportDiagnostic::error(
                        map_conversion_code(item.code, &item.message),
                        item.path.clone(),
                        item.message.clone(),
                        conversion_remedy(item.code),
                    )
                })
                .collect::<Vec<_>>()
        };
        let (model, source_bounds, source_material_slots) = if skeleton_only {
            // The document is already decoded and the source named: neither
            // is done again.
            match voxel_convert::import_parsed_animated_glb(
                parsed,
                source_hash.clone(),
                true,
                &mut mode,
            ) {
                Ok(model) => (
                    model,
                    voxel_convert::MeshSourceBounds {
                        min: [0.0; 3],
                        max: [0.0; 3],
                    },
                    Vec::new(),
                ),
                Err(error) => {
                    diagnostics.extend(conversion_failed(error));
                    return failed(diagnostics);
                }
            }
        } else {
            match import_animated_mesh_source_for_visual_metadata(
                &animated_request,
                source_hash.clone(),
                parsed,
                &mut mode,
            ) {
                Ok(imported) => {
                    let slots = imported
                        .source
                        .receipt
                        .metadata
                        .material_slots
                        .iter()
                        .map(|material| material.source_material_slot)
                        .collect::<Vec<_>>();
                    (
                        imported.model,
                        imported.source.receipt.metadata.source_bounds,
                        slots,
                    )
                }
                Err(error) => {
                    diagnostics.extend(conversion_failed(error));
                    return failed(diagnostics);
                }
            }
        };
        let clips = model
            .clips
            .iter()
            .map(|clip| AnimationClipDescriptor {
                id: clip.name.clone(),
                name: Some(clip.name.clone()),
                duration_seconds: Some(
                    clip.duration_microseconds as f32
                        / voxel_convert::ANIMATION_TIMESTAMP_TICKS_PER_SECOND as f32,
                ),
            })
            .collect::<Vec<_>>();
        let channel_count = model
            .clips
            .iter()
            .map(|clip| clip.channels.len())
            .sum::<usize>();
        let keyframe_count = model
            .clips
            .iter()
            .flat_map(|clip| &clip.channels)
            .map(|channel| channel.timestamps_microseconds.len() as u64)
            .sum::<u64>();
        let rig = if clipless {
            derive_clipless_rig_signature(&json_document, parsed, &mut checks)
        } else {
            derive_animation_rig_signature(&model, &json_document, &mut checks)
        };
        // A trusted clip pack without a rig is admitted with none, as a
        // primary is; associating it with a primary needs one.
        let rig = match rig {
            Ok(Some(rig)) => Some(rig),
            Ok(None) if skeleton_only => {
                if let Err(diagnostic) = checks.perceived(ImportDiagnostic::error(
                    ImportCode::InvalidAnimation,
                    asset_id.as_str(),
                    "a GLB without meshes is an animation clip pack and needs one named skin",
                    "export the skeleton as one named skin joint forest with the clips",
                )) {
                    diagnostics.push(diagnostic);
                    return failed(diagnostics);
                }
                None
            }
            Ok(None) => None,
            Err(message) if skeleton_only => {
                if let Err(diagnostic) = checks.perceived(ImportDiagnostic::error(
                    ImportCode::InvalidAnimation,
                    asset_id.as_str(),
                    message,
                    "export one named skin joint forest with a supported designated root-motion policy",
                )) {
                    diagnostics.push(diagnostic);
                    return failed(diagnostics);
                }
                None
            }
            Err(message) => {
                // Embedded clips remain independently usable. We retain no
                // approximate signature, so a later clip-pack association
                // fails closed while this primary resource can still serve
                // its own decoded animations.
                diagnostics.push(ImportDiagnostic::warning(
                    ImportCode::InvalidAnimation,
                    asset_id.as_str(),
                    message,
                    "export one named skin joint forest with a supported designated root-motion policy before using this GLB as a clip-pack endpoint",
                ));
                None
            }
        };
        (
            // `Static` is a GLB without clips of its own.
            if clipless {
                GlbAnimationKind::Static
            } else {
                GlbAnimationKind::Animated
            },
            source_bounds,
            source_material_slots,
            clips,
            rig,
            channel_count,
            keyframe_count,
        )
    } else {
        // `voxel-convert` retains separate static and animated source parsers.
        // This uses the existing bounded static scene parser only to validate
        // and measure a zero-clip GLB without skinned meshes; publication
        // remains the same GLB mesh
        // descriptor/resource lifecycle below.
        let static_request = MeshSourceImportRequest {
            source_asset_id: format!("mesh/{source_hash_hex}"),
            ..animated_request
        };
        let imported = match import_parsed_mesh_source(
            &static_request,
            source_hash.clone(),
            parsed,
            &mut mode,
        ) {
            Ok(imported) => imported,
            Err(error) => {
                diagnostics.extend(error.diagnostics().iter().map(|item| {
                    ImportDiagnostic::error(
                        map_conversion_code(item.code, &item.message),
                        item.path.clone(),
                        item.message.clone(),
                        conversion_remedy(item.code),
                    )
                }));
                return failed(diagnostics);
            }
        };
        (
            GlbAnimationKind::Static,
            imported.receipt.metadata.source_bounds,
            imported
                .receipt
                .metadata
                .material_slots
                .iter()
                .map(|material| material.source_material_slot)
                .collect::<Vec<_>>(),
            Vec::new(),
            None,
            0,
            0,
        )
    };
    let bounds = match render_bounds(source_bounds) {
        Ok(bounds) => bounds,
        Err(diagnostic) => {
            diagnostics.push(diagnostic);
            return failed(diagnostics);
        }
    };
    let clip_count = clips.len();
    let embedded_material_slots =
        match embedded_material_slots(source_material_slots, parsed.document.materials().count()) {
            Ok(slots) => slots,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                return failed(diagnostics);
            }
        };
    let default_clip = clips
        .iter()
        .find(|clip| clip.id == "idle")
        .or_else(|| clips.first())
        .map(|clip| clip.id.clone());
    let animated_mesh = AnimatedMeshAsset {
        asset: asset_id.as_str().to_owned(),
        runtime_format: AnimatedMeshRuntimeFormat::Glb,
        identity: Some(source_hash.clone()),
        clips,
        rig,
        clip_packs: Vec::new(),
        default_clip,
        embedded_material_slots,
        material_slots: Vec::new(),
        bounds,
        deferred: false,
        splat_color_sets: crate::splat_glb::color_sets(&parsed.document),
    };
    // A trusted GLB's descriptor is not checked.
    let checked = if trusted {
        Ok(())
    } else {
        animated_mesh.validate()
    };
    if let Err(error) = checked {
        diagnostics.push(ImportDiagnostic::error(
            ImportCode::InvalidDescriptor,
            asset_id.as_str(),
            format!("generated animated mesh descriptor is invalid: {error:?}"),
            "repair source clip names, durations, transforms, or bounds",
        ));
        return failed(diagnostics);
    }
    // The identity is taken as written: a catalog hash is recorded only when it
    // is one.
    let mut entry = CatalogEntry::new(asset_id, 1)
        .with_source(runtime_resource_path.clone())
        .with_label(name);
    if let Ok(asset_hash) = AssetHash::parse(&source_hash_hex) {
        entry = entry.with_hash(asset_hash);
    }
    let catalog = AssetCatalog::from_entries(vec![entry]);
    let primitive_count = parsed
        .document
        .meshes()
        .map(|mesh| mesh.primitives().count())
        .sum::<usize>();
    let joint_count = parsed
        .document
        .skins()
        .map(|skin| skin.joints().count())
        .sum::<usize>();
    // What a trusted import perceived and went on past.
    diagnostics.extend(
        mode.into_warnings()
            .iter()
            .flat_map(voxel_convert::ConversionError::diagnostics)
            .map(|item| {
                ImportDiagnostic::warning(
                    map_conversion_code(item.code, &item.message),
                    item.path.clone(),
                    item.message.clone(),
                    conversion_remedy(item.code),
                )
            }),
    );
    diagnostics.extend(
        checks
            .into_warnings()
            .into_iter()
            .map(|diagnostic| ImportDiagnostic {
                severity: ImportSeverity::Warning,
                ..diagnostic
            }),
    );
    AnimatedGlbImportOutcome {
        assets: Some(ImportedAnimatedGlb {
            animated_mesh,
            catalog: catalog.canonical(),
            runtime_resource_path,
            receipt: AnimatedGlbImportReceipt {
                animation_kind,
                source_hash,
                source_byte_count: source.len() as u64,
                node_count: count_u32(parsed.document.nodes().count()),
                mesh_count: count_u32(parsed.document.meshes().count()),
                primitive_count: count_u32(primitive_count),
                material_count: count_u32(parsed.document.materials().count()),
                texture_count: count_u32(parsed.document.textures().count()),
                image_count: count_u32(parsed.document.images().count()),
                skin_count: count_u32(parsed.document.skins().count()),
                joint_count: count_u32(joint_count),
                clip_count: count_u32(clip_count),
                channel_count: count_u32(channel_count),
                keyframe_count,
            },
        }),
        diagnostics,
    }
}

/// Whether a node of the GLB draws a mesh through a skin.
fn skinned_meshes(parsed: &ParsedGltf<'_>) -> bool {
    parsed
        .document
        .nodes()
        .any(|node| node.mesh().is_some() && node.skin().is_some())
}

/// Derives the exact renderer compatibility signature from the already
/// bounded voxel-convert model. Only named skin joints participate: container
/// ancestry stays out of the skeleton and is never promoted into a joint.
fn derive_animation_rig_signature(
    model: &voxel_convert::ImportedAnimatedModel,
    root: &serde_json::Value,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<Option<AnimationRigSignature>, String> {
    if model.skins.is_empty() {
        return Ok(None);
    }
    let scene_nodes = model
        .scene
        .nodes
        .iter()
        .map(|node| (node.source_node_index, node))
        .collect::<BTreeMap<_, _>>();
    let mut inverse_binds = BTreeMap::<u32, [f64; 16]>::new();
    let raw_nodes = root
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "GLB has no node table for its rig signature".to_owned())?;
    let local_rests = raw_nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let index = u32::try_from(index)
                .map_err(|_| "GLB node index exceeds the renderer identity range".to_owned())?;
            Ok((index, three_local_rest_matrix(node)?))
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    let mut joint_nodes = BTreeSet::new();
    for skin in &model.skins {
        for (node_index, inverse_bind) in skin
            .joint_node_indices
            .iter()
            .copied()
            .zip(skin.inverse_bind_matrices.iter().copied())
        {
            joint_nodes.insert(node_index);
            if let Some(prior) = inverse_binds.insert(node_index, inverse_bind) {
                if prior != inverse_bind {
                    // A trusted import keeps the first skin's matrix.
                    checks
                        .perceived(rig_fault(format!(
                            "named skin joint node {node_index} has conflicting inverse-bind matrices"
                        )))
                        .map_err(|fault| fault.message)?;
                    inverse_binds.insert(node_index, prior);
                }
            }
        }
    }
    // A trusted import leaves out of the rig a joint without a name of its
    // own, which no clip could name.
    let mut names = BTreeMap::new();
    for node_index in &joint_nodes {
        let node = scene_nodes.get(node_index).ok_or_else(|| {
            format!("skin joint node {node_index} is absent from the imported scene")
        })?;
        let Some(name) = node.source_node_name.clone() else {
            checks
                .perceived(rig_fault(format!(
                    "skin joint node {node_index} has no name; joint identities are never synthesized"
                )))
                .map_err(|fault| fault.message)?;
            continue;
        };
        if let Some(prior) = names.get(&name) {
            checks
                .perceived(rig_fault(format!(
                    "named skin joints {prior} and {node_index} both use the identity `{name}`"
                )))
                .map_err(|fault| fault.message)?;
            continue;
        }
        names.insert(name, *node_index);
    }
    let ids_by_node = names
        .iter()
        .map(|(name, node)| (*node, name.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut rest_joints = Vec::with_capacity(ids_by_node.len());
    let mut joints = Vec::with_capacity(ids_by_node.len());
    for node_index in ids_by_node.keys() {
        let node = scene_nodes[node_index];
        let id = ids_by_node[node_index].clone();
        let parent = node
            .parent_node_index
            .filter(|parent| ids_by_node.contains_key(parent))
            .map(|parent| ids_by_node[&parent].clone());
        let inverse_bind = inverse_binds
            .get(node_index)
            .copied()
            .ok_or_else(|| format!("skin joint node {node_index} has no inverse-bind matrix"))?;
        rest_joints.push(AnimationRigRestJoint {
            id: id.clone(),
            local_rest_matrix: *local_rests.get(node_index).ok_or_else(|| {
                format!("skin joint node {node_index} is absent from the GLB transform table")
            })?,
            inverse_bind_matrix: inverse_bind,
        });
        joints.push(AnimationRigJoint { id, parent });
    }
    joints.sort_by(|left, right| left.id.cmp(&right.id));
    let roots = joints
        .iter()
        .filter(|joint| joint.parent.is_none())
        .map(|joint| joint.id.clone())
        .collect::<Vec<_>>();
    let default_root = roots
        .first()
        .cloned()
        .ok_or_else(|| "the named skin joint forest has no structural root".to_owned())?;

    // Root motion is a product meaning, not something an importer can infer
    // from a node name or from the fact that a node happens to be a root.  A
    // single unambiguous changing root retains the historical authored-motion
    // convention.  As soon as more than one root changes (or clips disagree),
    // retain every joint translation as authored pose and leave selection to a
    // future explicit product policy.
    let mut changing_horizontal_roots = BTreeSet::new();
    let mut translated_joints = BTreeSet::new();
    let mut every_clip_has_changing_root = true;
    for clip in &model.clips {
        let mut clip_changing_roots = BTreeSet::new();
        for channel in &clip.channels {
            if channel.property != AnimationProperty::Translation {
                continue;
            }
            let Some(joint_id) = ids_by_node.get(&channel.target_node_index) else {
                // Animation channels outside a named skin joint are ordinary
                // GLB animation data, not a root-motion declaration.
                continue;
            };
            let AnimationChannelValues::Translations(values) = &channel.values else {
                return Err(format!(
                    "clip `{}` has malformed translation values",
                    clip.name
                ));
            };
            // `values[0]` is read below. A trusted import does not read each
            // value for being finite, and a channel without values says
            // nothing of root motion.
            if values.is_empty()
                || (checks.checks_each_value()
                    && values
                        .iter()
                        .any(|value| !value.iter().all(|item| item.is_finite())))
            {
                checks
                    .perceived(rig_fault(format!(
                        "clip `{}` has non-finite joint translation values",
                        clip.name
                    )))
                    .map_err(|fault| fault.message)?;
                continue;
            }
            translated_joints.insert(joint_id.clone());
            if !roots.contains(joint_id) {
                // Child translation is always authored pose data. The
                // renderer validates the eventual clip pack independently;
                // deriving metadata must not reduce primary compatibility.
                continue;
            }
            let origin = values[0];
            if values.iter().any(|value| {
                (value[0] - origin[0]).abs() > 1e-6 || (value[2] - origin[2]).abs() > 1e-6
            }) {
                clip_changing_roots.insert(joint_id.clone());
            }
        }
        // A clip may contain several structural-root translations. They are
        // still valid authored pose channels; only one changing root across
        // every clip is sufficiently unambiguous for the legacy motion mode.
        every_clip_has_changing_root &= !clip_changing_roots.is_empty();
        changing_horizontal_roots.extend(clip_changing_roots);
    }
    let designated_motion_root_ids =
        if changing_horizontal_roots.len() == 1 && every_clip_has_changing_root {
            changing_horizontal_roots
                .iter()
                .cloned()
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
    let designated_motion_roots = designated_motion_root_ids
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let authored_pose_translation_joint_ids = translated_joints
        .difference(&designated_motion_roots)
        .cloned()
        .collect::<Vec<_>>();
    let root_joint_id = designated_motion_root_ids
        .first()
        .cloned()
        .unwrap_or(default_root);
    let root_convention = if designated_motion_root_ids.is_empty() {
        AnimationRootConvention::InPlace
    } else {
        AnimationRootConvention::AuthoredRootTranslation
    };
    let signature = AnimationRigSignature {
        joints,
        bind_rest: animation_rig_bind_rest(&rest_joints),
        bind_rest_convention: AnimationBindRestConvention::LocalMatrixV1,
        root_convention,
        root_joint_id,
        structural_root_ids: roots,
        designated_motion_root_ids,
        authored_pose_translation_joint_ids,
    };
    // A trusted GLB's derived signature is not checked.
    if !checks.is_trusted() {
        signature.validate().map_err(|_| {
            "derived named skin joint forest is not a valid renderer rig signature".to_owned()
        })?;
    }
    Ok(Some(signature))
}

/// A fault in deriving a rig signature.
fn rig_fault(message: String) -> ImportDiagnostic {
    ImportDiagnostic::error(
        ImportCode::InvalidAnimation,
        "source.skins",
        message,
        "export one named skin joint forest",
    )
}

/// The rig signature of a skinned GLB without clips of its own: its named
/// skin joints, held in place (`InPlace`, no designated motion root), so
/// clip packs can bind to it and its joints can be read and posed. `None`
/// without a skin.
fn derive_clipless_rig_signature(
    root: &serde_json::Value,
    parsed: &ParsedGltf<'_>,
    checks: &mut ImportMode<ImportDiagnostic>,
) -> Result<Option<AnimationRigSignature>, String> {
    let document = &parsed.document;
    if document.skins().next().is_none() {
        return Ok(None);
    }
    let raw_nodes = root
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "GLB has no node table for its rig signature".to_owned())?;
    let mut parents = vec![None; document.nodes().count()];
    for node in document.nodes() {
        for child in node.children() {
            parents[child.index()] = Some(node.index());
        }
    }
    let blob = parsed.blob.as_deref();
    let mut inverse_binds = BTreeMap::<usize, [f64; 16]>::new();
    for skin in document.skins() {
        let matrices: Vec<[f64; 16]> = match skin
            .reader(|buffer| match buffer.source() {
                BufferSource::Bin => blob,
                BufferSource::Uri(_) => None,
            })
            .read_inverse_bind_matrices()
        {
            Some(matrices) => matrices
                .map(|matrix| std::array::from_fn(|index| f64::from(matrix[index / 4][index % 4])))
                .collect(),
            None => vec![
                [
                    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
                ];
                skin.joints().count()
            ],
        };
        for (joint, inverse_bind) in skin.joints().zip(matrices) {
            if let Some(prior) = inverse_binds.insert(joint.index(), inverse_bind) {
                if prior != inverse_bind {
                    // A trusted import keeps the first skin's matrix.
                    checks
                        .perceived(rig_fault(format!(
                            "named skin joint node {} has conflicting inverse-bind matrices",
                            joint.index()
                        )))
                        .map_err(|fault| fault.message)?;
                    inverse_binds.insert(joint.index(), prior);
                }
            }
        }
    }
    // A trusted import leaves out of the rig a joint without a name of its
    // own, which no clip could name.
    let mut ids = BTreeMap::new();
    for &node in inverse_binds.keys() {
        let Some(name) = document
            .nodes()
            .nth(node)
            .and_then(|node| node.name().map(str::to_owned))
        else {
            checks
                .perceived(rig_fault(format!(
                    "skin joint node {node} has no name; joint identities are never synthesized"
                )))
                .map_err(|fault| fault.message)?;
            continue;
        };
        if ids.values().any(|existing| *existing == name) {
            checks
                .perceived(rig_fault(format!(
                    "two skin joints both use the identity `{name}`"
                )))
                .map_err(|fault| fault.message)?;
            continue;
        }
        ids.insert(node, name);
    }
    let mut rest_joints = Vec::with_capacity(ids.len());
    let mut joints = Vec::with_capacity(ids.len());
    for (&node, id) in &ids {
        let parent = parents[node]
            .filter(|parent| ids.contains_key(parent))
            .map(|parent| ids[&parent].clone());
        rest_joints.push(AnimationRigRestJoint {
            id: id.clone(),
            local_rest_matrix: three_local_rest_matrix(&raw_nodes[node])?,
            inverse_bind_matrix: inverse_binds[&node],
        });
        joints.push(AnimationRigJoint {
            id: id.clone(),
            parent,
        });
    }
    joints.sort_by(|left, right| left.id.cmp(&right.id));
    let roots: Vec<String> = joints
        .iter()
        .filter(|joint| joint.parent.is_none())
        .map(|joint| joint.id.clone())
        .collect();
    let root_joint_id = roots
        .first()
        .cloned()
        .ok_or_else(|| "the named skin joint forest has no structural root".to_owned())?;
    let signature = AnimationRigSignature {
        joints,
        bind_rest: animation_rig_bind_rest(&rest_joints),
        bind_rest_convention: AnimationBindRestConvention::LocalMatrixV1,
        root_convention: AnimationRootConvention::InPlace,
        root_joint_id,
        structural_root_ids: roots,
        designated_motion_root_ids: Vec::new(),
        authored_pose_translation_joint_ids: Vec::new(),
    };
    // A trusted GLB's derived signature is not checked.
    if !checks.is_trusted() {
        signature.validate().map_err(|_| {
            "derived named skin joint forest is not a valid renderer rig signature".to_owned()
        })?;
    }
    Ok(Some(signature))
}

/// A joint node's local rest matrix, in the form the rig signature
/// quantizes. Authored TRS is composed from the raw JSON components in f64.
/// An authored matrix is decomposed to TRS and composed again, so both forms
/// go through the same compose. The glTF reader's eager f32 matrix is not
/// used: rounding it directly can cross a six-decimal boundary even for the
/// same GLB. The rig signature's `bind_rest` compares this derivation,
/// including the order of floating-point operations, between assets.
fn three_local_rest_matrix(node: &serde_json::Value) -> Result<[f64; 16], String> {
    let node = node
        .as_object()
        .ok_or_else(|| "GLB node transform is not an object".to_owned())?;
    if let Some(matrix) = node.get("matrix") {
        let matrix = json_number_array::<16>(matrix, "matrix")?;
        let (translation, rotation, scale) = three_decompose_matrix(matrix);
        return Ok(render_model::compose_rig_local_matrix(
            translation,
            rotation,
            scale,
        ));
    }
    let translation = match node.get("translation") {
        Some(value) => json_number_array::<3>(value, "translation")?,
        None => [0.0, 0.0, 0.0],
    };
    let rotation = match node.get("rotation") {
        Some(value) => json_number_array::<4>(value, "rotation")?,
        None => [0.0, 0.0, 0.0, 1.0],
    };
    let scale = match node.get("scale") {
        Some(value) => json_number_array::<3>(value, "scale")?,
        None => [1.0, 1.0, 1.0],
    };
    Ok(render_model::compose_rig_local_matrix(
        translation,
        rotation,
        scale,
    ))
}

fn json_number_array<const N: usize>(
    value: &serde_json::Value,
    field: &str,
) -> Result<[f64; N], String> {
    let values = value
        .as_array()
        .ok_or_else(|| format!("GLB node {field} is not an array"))?;
    if values.len() != N {
        return Err(format!("GLB node {field} must contain {N} numeric values"));
    }
    let parsed = values
        .iter()
        .map(|value| {
            value
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(|| format!("GLB node {field} contains a non-finite number"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    parsed
        .try_into()
        .map_err(|_| format!("GLB node {field} must contain {N} numeric values"))
}

/// Decompose a column-major affine matrix to TRS: translation from the last
/// column, scale from the basis column lengths (X negated when the determinant
/// is negative), and rotation from the basis divided by that scale. A singular
/// matrix decomposes to identity rotation and unit scale.
fn three_decompose_matrix(matrix: [f64; 16]) -> ([f64; 3], [f64; 4], [f64; 3]) {
    let translation = [matrix[12], matrix[13], matrix[14]];
    let determinant = three_matrix_determinant(matrix);
    if determinant == 0.0 {
        return (translation, [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
    }
    let mut sx = (matrix[0] * matrix[0] + matrix[1] * matrix[1] + matrix[2] * matrix[2]).sqrt();
    let sy = (matrix[4] * matrix[4] + matrix[5] * matrix[5] + matrix[6] * matrix[6]).sqrt();
    let sz = (matrix[8] * matrix[8] + matrix[9] * matrix[9] + matrix[10] * matrix[10]).sqrt();
    if determinant < 0.0 {
        sx = -sx;
    }
    let mut rotation_matrix = matrix;
    for index in [0, 1, 2] {
        rotation_matrix[index] /= sx;
    }
    for index in [4, 5, 6] {
        rotation_matrix[index] /= sy;
    }
    for index in [8, 9, 10] {
        rotation_matrix[index] /= sz;
    }
    let rotation = three_quaternion_from_rotation_matrix(rotation_matrix);
    (translation, rotation, [sx, sy, sz])
}

fn three_matrix_determinant(matrix: [f64; 16]) -> f64 {
    let n11 = matrix[0];
    let n12 = matrix[4];
    let n13 = matrix[8];
    let n14 = matrix[12];
    let n21 = matrix[1];
    let n22 = matrix[5];
    let n23 = matrix[9];
    let n24 = matrix[13];
    let n31 = matrix[2];
    let n32 = matrix[6];
    let n33 = matrix[10];
    let n34 = matrix[14];
    let n41 = matrix[3];
    let n42 = matrix[7];
    let n43 = matrix[11];
    let n44 = matrix[15];
    let t11 = n23 * n34 - n24 * n33;
    let t12 = n22 * n34 - n24 * n32;
    let t13 = n22 * n33 - n23 * n32;
    let t21 = n21 * n34 - n24 * n31;
    let t22 = n21 * n33 - n23 * n31;
    let t23 = n21 * n32 - n22 * n31;
    n11 * (n42 * t11 - n43 * t12 + n44 * t13) - n12 * (n41 * t11 - n43 * t21 + n44 * t22)
        + n13 * (n41 * t12 - n42 * t21 + n44 * t23)
        - n14 * (n41 * t13 - n42 * t22 + n43 * t23)
}

fn three_quaternion_from_rotation_matrix(matrix: [f64; 16]) -> [f64; 4] {
    let m11 = matrix[0];
    let m12 = matrix[4];
    let m13 = matrix[8];
    let m21 = matrix[1];
    let m22 = matrix[5];
    let m23 = matrix[9];
    let m31 = matrix[2];
    let m32 = matrix[6];
    let m33 = matrix[10];
    let trace = m11 + m22 + m33;
    if trace > 0.0 {
        let scale = 0.5 / (trace + 1.0).sqrt();
        [
            (m32 - m23) * scale,
            (m13 - m31) * scale,
            (m21 - m12) * scale,
            0.25 / scale,
        ]
    } else if m11 > m22 && m11 > m33 {
        let scale = 2.0 * (1.0 + m11 - m22 - m33).sqrt();
        [
            0.25 * scale,
            (m12 + m21) / scale,
            (m13 + m31) / scale,
            (m32 - m23) / scale,
        ]
    } else if m22 > m33 {
        let scale = 2.0 * (1.0 + m22 - m11 - m33).sqrt();
        [
            (m12 + m21) / scale,
            0.25 * scale,
            (m23 + m32) / scale,
            (m13 - m31) / scale,
        ]
    } else {
        let scale = 2.0 * (1.0 + m33 - m11 - m22).sqrt();
        [
            (m13 + m31) / scale,
            (m23 + m32) / scale,
            0.25 * scale,
            (m21 - m12) / scale,
        ]
    }
}

/// Derive dense Engine-facing slots from the admitted source parser's used
/// material slots. Only explicit GLB material indices participate: primitives
/// without a `material` property draw with the renderer's default material and
/// have no source material index suitable for an Engine override slot.
fn embedded_material_slots(
    source_material_slots: Vec<u32>,
    glb_material_count: usize,
) -> Result<Vec<AnimatedMeshEmbeddedMaterialSlot>, ImportDiagnostic> {
    source_material_slots
        .into_iter()
        .filter(|source_material_slot| u64::from(*source_material_slot) < glb_material_count as u64)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(slot, source_material_slot)| {
            Ok(AnimatedMeshEmbeddedMaterialSlot {
                slot: u16::try_from(slot).map_err(|_| {
                    resource_limit(
                        "source.materials",
                        "used material slot exceeds renderer u16 representation",
                    )
                })?,
                source_material_slot: u16::try_from(source_material_slot).map_err(|_| {
                    resource_limit(
                        "source.materials",
                        "used source material index exceeds renderer u16 representation",
                    )
                })?,
            })
        })
        .collect()
}

/// Decodes `source` after the checks on its raw JSON, so an unadmitted
/// required extension is reported as such rather than as a decoding failure,
/// and returns the raw JSON with the document.
fn parse_and_preflight<'a>(
    source: &'a [u8],
    locus: &str,
) -> Result<(serde_json::Value, ParsedGltf<'a>), ImportDiagnostic> {
    let json_document = preflight_json(source, locus)?;
    let parsed = voxel_convert::parse_gltf_document(source).map_err(|error| {
        ImportDiagnostic::error(
            ImportCode::InvalidContainer,
            locus,
            format!("invalid GLB 2.0 source: {error}"),
            "export a valid binary glTF 2.0 file",
        )
    })?;
    preflight_document(&json_document, &parsed, locus)?;
    Ok((json_document, parsed))
}

/// The animated import's checks on an already decoded `source`, returning
/// its raw JSON.
fn preflight(
    source: &[u8],
    parsed: &ParsedGltf<'_>,
    locus: &str,
) -> Result<serde_json::Value, ImportDiagnostic> {
    let json_document = preflight_json(source, locus)?;
    preflight_document(&json_document, parsed, locus)?;
    Ok(json_document)
}

fn preflight_json(source: &[u8], locus: &str) -> Result<serde_json::Value, ImportDiagnostic> {
    let json_document = glb_json_document(source, locus)?;
    for extension in extension_names(&json_document, "extensionsRequired")? {
        if !is_admitted_extension(&extension) {
            return Err(ImportDiagnostic::error(
                ImportCode::UnsupportedFeature,
                "source.extensionsRequired",
                format!("required GLB extension `{extension}` is not admitted"),
                "export core glTF 2.0 data or an admitted material extension",
            ));
        }
    }
    validate_webp_texture_extensions(&json_document)?;
    Ok(json_document)
}

fn preflight_document(
    json_document: &serde_json::Value,
    parsed: &ParsedGltf<'_>,
    locus: &str,
) -> Result<(), ImportDiagnostic> {
    if parsed.blob.is_none() {
        return Err(ImportDiagnostic::error(
            ImportCode::InvalidContainer,
            locus,
            "animated import requires a GLB with one embedded BIN chunk",
            "embed all buffers and select binary glTF export",
        ));
    }
    let document = &parsed.document;
    // Blender polygon hints are optional exporter metadata over core triangles.
    // The bytes are kept as authored, but it is never accepted as required.
    for extension in document.extensions_used() {
        if !is_admitted_extension(extension) && extension != "FB_ngon_encoding" {
            return Err(ImportDiagnostic::error(
                ImportCode::UnsupportedFeature,
                "source.extensionsUsed",
                format!("GLB extension `{extension}` is not admitted"),
                "export core glTF 2.0 data or an admitted material extension",
            ));
        }
    }
    for extension in document.extensions_required() {
        if !is_admitted_extension(extension) {
            return Err(ImportDiagnostic::error(
                ImportCode::UnsupportedFeature,
                "source.extensionsRequired",
                format!("required GLB extension `{extension}` is not admitted"),
                "export core glTF 2.0 data or an admitted material extension",
            ));
        }
    }
    validate_texture_transforms(json_document)?;
    for buffer in document.buffers() {
        if let BufferSource::Uri(uri) = buffer.source() {
            return Err(ImportDiagnostic::error(
                ImportCode::ExternalResource,
                format!("source.buffers[{}]", buffer.index()),
                format!("animated GLB import never resolves external buffer URI `{uri}`"),
                "embed every buffer in the GLB BIN chunk",
            ));
        }
    }
    if document.cameras().next().is_some() {
        return Err(ImportDiagnostic::error(
            ImportCode::UnsupportedFeature,
            "source.cameras",
            "animated mesh resources do not import authored cameras",
            "remove cameras from the exported actor resource",
        ));
    }
    for image in document.images() {
        match image.source() {
            ImageSource::Uri { .. } => {
                return Err(ImportDiagnostic::error(
                    ImportCode::ExternalResource,
                    format!("source.images[{}]", image.index()),
                    "animated GLB import never resolves external image URIs",
                    "embed PNG or JPEG images in the GLB",
                ));
            }
            ImageSource::View { view, mime_type } => {
                if !matches!(mime_type, "image/png" | "image/jpeg" | "image/webp") {
                    return Err(ImportDiagnostic::error(
                        ImportCode::UnsupportedFeature,
                        format!("source.images[{}].mimeType", image.index()),
                        format!("embedded image MIME type `{mime_type}` is not admitted"),
                        "embed a PNG, JPEG, or WebP image",
                    ));
                }
                if view.length() == 0 {
                    return Err(resource_limit(
                        &format!("source.images[{}]", image.index()),
                        "embedded image body is empty",
                    ));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn is_admitted_extension(extension: &str) -> bool {
    matches!(
        extension,
        "EXT_texture_webp"
            | "KHR_materials_unlit"
            | "KHR_materials_emissive_strength"
            | "KHR_materials_specular"
            | "KHR_materials_volume"
            | "KHR_materials_ior"
            | "KHR_texture_transform"
    )
}

/// `gltf`'s `allow_empty_texture` feature is necessary because the glTF 2.0
/// representation of `EXT_texture_webp` deliberately omits the core texture
/// source. Keep that parser accommodation narrow at the Engine boundary: an
/// otherwise empty texture remains invalid unless the extension supplies one
/// indexed embedded WebP image.
fn validate_webp_texture_extensions(document: &serde_json::Value) -> Result<(), ImportDiagnostic> {
    let images = document
        .get("images")
        .and_then(serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let Some(textures) = document
        .get("textures")
        .and_then(serde_json::Value::as_array)
    else {
        return Ok(());
    };

    for (texture_index, texture) in textures.iter().enumerate() {
        let Some(texture) = texture.as_object() else {
            // The glTF parser provides the ordinary structural diagnostic.
            continue;
        };
        let extension = texture
            .get("extensions")
            .and_then(serde_json::Value::as_object)
            .and_then(|extensions| extensions.get("EXT_texture_webp"));
        let texture_locus = format!("source.textures[{texture_index}]");
        let Some(extension) = extension else {
            if !texture.contains_key("source") {
                return Err(ImportDiagnostic::error(
                    ImportCode::InvalidContainer,
                    format!("{texture_locus}.source"),
                    "texture omits core source without EXT_texture_webp source",
                    "provide a core image source or one EXT_texture_webp image source",
                ));
            }
            continue;
        };
        let source = extension
            .as_object()
            .and_then(|extension| extension.get("source"))
            .and_then(serde_json::Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < images.len())
            .ok_or_else(|| {
                ImportDiagnostic::error(
                    ImportCode::InvalidContainer,
                    format!("{texture_locus}.extensions.EXT_texture_webp.source"),
                    "EXT_texture_webp source must be one valid image index",
                    "reference one declared embedded WebP image",
                )
            })?;
        let mime_type = images[source]
            .as_object()
            .and_then(|image| image.get("mimeType"))
            .and_then(serde_json::Value::as_str);
        if mime_type != Some("image/webp") {
            return Err(ImportDiagnostic::error(
                ImportCode::UnsupportedFeature,
                format!("source.images[{source}].mimeType"),
                "EXT_texture_webp must reference an image/webp image",
                "embed a WebP image for the extension texture source",
            ));
        }
    }
    Ok(())
}

fn extension_names(
    document: &serde_json::Value,
    property: &str,
) -> Result<Vec<String>, ImportDiagnostic> {
    let Some(extensions) = document.get(property) else {
        return Ok(Vec::new());
    };
    let extensions = extensions.as_array().ok_or_else(|| {
        ImportDiagnostic::error(
            ImportCode::InvalidContainer,
            format!("source.{property}"),
            format!("{property} must be an array"),
            "repair the embedded glTF JSON document",
        )
    })?;
    extensions
        .iter()
        .map(|extension| {
            extension.as_str().map(str::to_owned).ok_or_else(|| {
                ImportDiagnostic::error(
                    ImportCode::InvalidContainer,
                    format!("source.{property}"),
                    format!("{property} names must be strings"),
                    "repair the embedded glTF JSON document",
                )
            })
        })
        .collect()
}

fn validate_texture_transforms(document: &serde_json::Value) -> Result<(), ImportDiagnostic> {
    let Some(materials) = document
        .get("materials")
        .and_then(serde_json::Value::as_array)
    else {
        return Ok(());
    };
    for (material_index, material) in materials.iter().enumerate() {
        let texture_infos = [
            (
                "pbrMetallicRoughness.baseColorTexture",
                material.pointer("/pbrMetallicRoughness/baseColorTexture"),
            ),
            (
                "pbrMetallicRoughness.metallicRoughnessTexture",
                material.pointer("/pbrMetallicRoughness/metallicRoughnessTexture"),
            ),
            ("normalTexture", material.get("normalTexture")),
            ("occlusionTexture", material.get("occlusionTexture")),
            ("emissiveTexture", material.get("emissiveTexture")),
        ];
        for (property, texture_info) in texture_infos {
            let Some(transform) =
                texture_info.and_then(|value| value.pointer("/extensions/KHR_texture_transform"))
            else {
                continue;
            };
            let path = format!(
                "source.materials[{material_index}].{property}.extensions.KHR_texture_transform"
            );
            validate_texture_transform(transform, &path)?;
        }
    }
    Ok(())
}

fn validate_texture_transform(
    transform: &serde_json::Value,
    path: &str,
) -> Result<(), ImportDiagnostic> {
    let object = transform
        .as_object()
        .ok_or_else(|| invalid_texture_transform(path, "texture transform must be an object"))?;
    for property in object.keys() {
        if !matches!(
            property.as_str(),
            "offset" | "rotation" | "scale" | "texCoord" | "extensions" | "extras"
        ) {
            return Err(ImportDiagnostic::error(
                ImportCode::UnsupportedFeature,
                format!("{path}.{property}"),
                format!("texture transform property `{property}` is not supported"),
                "use offset, rotation, scale, texCoord, extensions, or extras only",
            ));
        }
    }
    if let Some(offset) = object.get("offset") {
        validate_texture_transform_pair(offset, &format!("{path}.offset"))?;
    }
    if let Some(rotation) = object.get("rotation") {
        validate_texture_transform_number(rotation, &format!("{path}.rotation"))?;
    }
    if let Some(scale) = object.get("scale") {
        validate_texture_transform_pair(scale, &format!("{path}.scale"))?;
    }
    if let Some(tex_coord) = object.get("texCoord") {
        let Some(tex_coord) = tex_coord.as_u64() else {
            return Err(invalid_texture_transform(
                &format!("{path}.texCoord"),
                "texture coordinate override must be a non-negative integer",
            ));
        };
        if tex_coord > MAX_ANIMATED_GLB_TEXTURE_COORD_SET {
            return Err(ImportDiagnostic::error(
                ImportCode::UnsupportedFeature,
                format!("{path}.texCoord"),
                format!(
                    "texture coordinate set {tex_coord} exceeds the admitted TEXCOORD_0 through TEXCOORD_{MAX_ANIMATED_GLB_TEXTURE_COORD_SET}"
                ),
                "author the texture against TEXCOORD_0 through TEXCOORD_3",
            ));
        }
    }
    Ok(())
}

fn validate_texture_transform_pair(
    value: &serde_json::Value,
    path: &str,
) -> Result<(), ImportDiagnostic> {
    let Some(values) = value.as_array().filter(|values| values.len() == 2) else {
        return Err(invalid_texture_transform(
            path,
            "texture transform vector must contain exactly two numbers",
        ));
    };
    for (index, value) in values.iter().enumerate() {
        validate_texture_transform_number(value, &format!("{path}[{index}]"))?;
    }
    Ok(())
}

fn validate_texture_transform_number(
    value: &serde_json::Value,
    path: &str,
) -> Result<(), ImportDiagnostic> {
    let Some(value) = value.as_f64() else {
        return Err(invalid_texture_transform(
            path,
            "texture transform component must be a finite number",
        ));
    };
    // The renderer applies the transform in f32.
    if !(value as f32).is_finite() {
        return Err(ImportDiagnostic::error(
            ImportCode::NonFiniteValue,
            path,
            "texture transform component must be finite as a 32-bit float",
            "author a finite UV transform",
        ));
    }
    Ok(())
}

fn invalid_texture_transform(path: &str, message: &str) -> ImportDiagnostic {
    ImportDiagnostic::error(
        ImportCode::InvalidContainer,
        path,
        message,
        "repair the KHR_texture_transform texture-info payload",
    )
}

/// The import's asset id, display name and resource file name. A tool's
/// source must be a named `.glb` file; runtime content is a GLB because the
/// API that opened it says so, so a `trusted` import takes its name from the
/// file name with any `.glb` suffix removed.
fn source_identity(
    source_uri: &SourceUri,
    source_hash_hex: &str,
    trusted: bool,
    diagnostics: &mut Vec<ImportDiagnostic>,
) -> Option<(AssetId, String, String)> {
    let value = source_uri.value();
    let path = value.strip_prefix("file://").unwrap_or(value);
    let Some(file_name) = Path::new(path).file_name().and_then(|value| value.to_str()) else {
        diagnostics.push(ImportDiagnostic::error(
            ImportCode::MalformedSource,
            value,
            "animated GLB source URI has no UTF-8 filename",
            "select a named binary GLB source",
        ));
        return None;
    };
    let name = file_name
        .strip_suffix(".glb")
        .or_else(|| file_name.strip_suffix(".GLB"))
        .or(trusted.then_some(file_name));
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        diagnostics.push(ImportDiagnostic::error(
            ImportCode::UnsupportedFeature,
            value,
            "animated import accepts binary .glb source files only",
            "select a named binary GLB source",
        ));
        return None;
    };
    // AssetId intentionally remains strict while source filenames are
    // ordinary provenance/display metadata. The source hash is deterministic
    // for the exact copied bytes, survives a project move or filename rename,
    // and prevents collisions that a lossy filename normalization would hide.
    let asset_text = format!("mesh-animation/{source_hash_hex}");
    match AssetId::parse(&asset_text) {
        Ok(asset_id) if asset_id.kind() == AssetKind::AnimatedMesh => {
            Some((asset_id, name.to_owned(), format!("{name}.glb")))
        }
        Ok(_) => unreachable!("mesh-animation prefix always selects animated mesh kind"),
        Err(error) => {
            diagnostics.push(ImportDiagnostic::error(
                ImportCode::MalformedSource,
                value,
                format!("Engine-derived animated mesh identity is invalid: {error}"),
                "repair the Engine-derived source identity",
            ));
            None
        }
    }
}

fn render_bounds(
    bounds: voxel_convert::MeshSourceBounds,
) -> Result<MeshBoundsDescriptor, ImportDiagnostic> {
    let min = bounds.min.map(|value| value as f32);
    let max = bounds.max.map(|value| value as f32);
    if !min.iter().chain(max.iter()).all(|value| value.is_finite()) {
        return Err(ImportDiagnostic::error(
            ImportCode::NonFiniteValue,
            "source.bounds",
            "animated GLB bounds do not fit finite renderer coordinates",
            "normalize the source geometry into finite f32 coordinates",
        ));
    }
    Ok(MeshBoundsDescriptor { min, max })
}

fn resource_limit(path: &str, message: &str) -> ImportDiagnostic {
    ImportDiagnostic::error(
        ImportCode::ResourceLimit,
        path,
        message,
        "reduce the authored resource below the documented animated GLB limit",
    )
}

fn map_conversion_code(code: &str, message: &str) -> ImportCode {
    match code {
        "conversion.resourceLimit" => ImportCode::ResourceLimit,
        "conversion.unsupportedFeature" | "conversion.unsupportedSource" => {
            ImportCode::UnsupportedFeature
        }
        "conversion.invalidAnimation"
        | "conversion.invalidSkin"
        | "conversion.invalidMorphTarget"
        | "conversion.invalidDeformation" => ImportCode::InvalidAnimation,
        "conversion.invalidGeometry" if message.contains("finite") => ImportCode::NonFiniteValue,
        "conversion.invalidSource" => ImportCode::InvalidContainer,
        _ => ImportCode::MalformedSource,
    }
}

fn conversion_remedy(code: &str) -> &'static str {
    match code {
        "conversion.resourceLimit" => "reduce the GLB below the documented import limits",
        "conversion.unsupportedFeature" | "conversion.unsupportedSource" => {
            "remove unsupported GLB features and embed every resource"
        }
        "conversion.invalidAnimation"
        | "conversion.invalidSkin"
        | "conversion.invalidMorphTarget"
        | "conversion.invalidDeformation" => {
            "repair animation channels, skin bindings, or morph targets"
        }
        _ => "repair the GLB container, hierarchy, geometry, or transforms",
    }
}

fn count_u32(value: usize) -> u32 {
    u32::try_from(value).expect("admission limits keep counts within u32")
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn failed(diagnostics: Vec<ImportDiagnostic>) -> AnimatedGlbImportOutcome {
    AnimatedGlbImportOutcome {
        assets: None,
        diagnostics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_material_slots_check_used_indices_at_renderer_representation() {
        // Unused materials beyond u16 do not consume renderer override slots.
        let slots = embedded_material_slots(vec![0, 65_535], 65_537).unwrap();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[1].slot, 1);
        assert_eq!(slots[1].source_material_slot, u16::MAX);
        let error = embedded_material_slots(vec![65_536], 65_537).unwrap_err();
        assert_eq!(error.code, ImportCode::ResourceLimit);
        assert!(error.message.contains("u16 representation"));
    }

    #[test]
    fn matrix_form_rig_rest_uses_the_singular_decompose_fallback() {
        // A singular authored matrix (det == 0) decomposes to identity scale
        // and rotation, and composing that keeps only its translation.
        let node = serde_json::json!({
            "matrix": [
                0.0, 0.0, 0.0, 0.0,
                0.0, 0.0, 0.0, 0.0,
                0.0, 0.0, 0.0, 0.0,
                3.0, -2.0, 7.0, 1.0
            ]
        });
        assert_eq!(
            three_local_rest_matrix(&node).unwrap(),
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 3.0, -2.0, 7.0, 1.0,],
        );
    }

    #[test]
    fn texture_transform_validation_covers_every_core_texture_info() {
        let transform = serde_json::json!({
            "offset": [-1_000_000.0, 1_000_000.0],
            "rotation": 0.25,
            "scale": [-2.0, 3.0],
            "texCoord": 3,
            "extras": {"fixture": true}
        });
        let mut document = serde_json::json!({
            "materials": [{
                "pbrMetallicRoughness": {
                    "baseColorTexture": {"extensions": {"KHR_texture_transform": transform.clone()}},
                    "metallicRoughnessTexture": {"extensions": {"KHR_texture_transform": transform.clone()}}
                },
                "normalTexture": {"extensions": {"KHR_texture_transform": transform.clone()}},
                "occlusionTexture": {"extensions": {"KHR_texture_transform": transform.clone()}},
                "emissiveTexture": {"extensions": {"KHR_texture_transform": transform}}
            }]
        });
        validate_texture_transforms(&document).expect("all core texture-info transforms");

        for pointer in [
            "/materials/0/pbrMetallicRoughness/baseColorTexture/extensions/KHR_texture_transform",
            "/materials/0/pbrMetallicRoughness/metallicRoughnessTexture/extensions/KHR_texture_transform",
            "/materials/0/normalTexture/extensions/KHR_texture_transform",
            "/materials/0/occlusionTexture/extensions/KHR_texture_transform",
            "/materials/0/emissiveTexture/extensions/KHR_texture_transform",
        ] {
            let original = document.pointer(pointer).unwrap().clone();
            *document.pointer_mut(pointer).unwrap() = serde_json::json!({"texCoord": 4});
            let diagnostic = validate_texture_transforms(&document)
                .expect_err("each texture-info location is validated");
            assert_eq!(diagnostic.code, ImportCode::UnsupportedFeature);
            *document.pointer_mut(pointer).unwrap() = original;
        }
    }
}

#[cfg(test)]
mod image_capacity_tests {
    use super::parse_and_preflight;

    #[test]
    fn shared_image_views_exceed_old_byte_and_count_quotas() {
        // All images refer to one body: summing reference lengths is not memory use.
        let body_length = 16 * 1024 * 1024 + 4;
        let images = vec![serde_json::json!({"bufferView":0,"mimeType":"image/png"}); 257];
        let textures = (0..257)
            .map(|source| serde_json::json!({"source":source}))
            .collect::<Vec<_>>();
        let mut json = serde_json::to_vec(&serde_json::json!({
            "asset":{"version":"2.0"},"buffers":[{"byteLength":body_length}],
            "bufferViews":[{"buffer":0,"byteLength":body_length}],
            "images":images,"textures":textures
        }))
        .unwrap();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let length = 12 + 8 + json.len() + 8 + body_length;
        let mut glb = Vec::with_capacity(length);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(length as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json);
        glb.extend_from_slice(&(body_length as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.resize(length, 0);
        let (_, parsed) = parse_and_preflight(&glb, "fixture").unwrap();
        assert_eq!(parsed.document.images().count(), 257);
        assert_eq!(parsed.document.textures().count(), 257);
    }
}
