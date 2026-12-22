use std::collections::{BTreeMap, BTreeSet};

use gltf::buffer::Source as BufferSource;
use gltf::image::Source as ImageSource;
use render_model::{
    animation_rig_bind_rest, AnimatedMeshAsset, AnimatedMeshEmbeddedMaterialSlot,
    AnimatedMeshRuntimeFormat, AnimationBindRestConvention, AnimationClipDescriptor,
    AnimationRigJoint, AnimationRigRestJoint, AnimationRigSignature, AnimationRootConvention,
    MeshBoundsDescriptor,
};

use crate::{
    glb_clips::{read_clips, Clip},
    glb_document::{decode_glb_document, ParsedGltf},
    glb_mesh::{flatten, inverse_bind_matrices, read_scene, Degenerate, MeshBounds},
    gltf_package::glb_json_document,
    import_mode::ImportMode,
    ImportCode, ImportDiagnostic, ImportSeverity, ParsedGlb,
};

/// Texture transforms may select TEXCOORD_0 through TEXCOORD_3. render-wgpu
/// reads TEXCOORD_0 and TEXCOORD_1; a later set reads TEXCOORD_0.
pub const MAX_ANIMATED_GLB_TEXTURE_COORD_SET: u64 = 3;
/// What an import made of a GLB: the descriptor the renderer opens it by, or
/// `None` with the reason among the diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct GlbImport {
    pub mesh: Option<AnimatedMeshAsset>,
    pub diagnostics: Vec<ImportDiagnostic>,
}

impl GlbImport {
    fn refused(mut diagnostics: Vec<ImportDiagnostic>, refusal: ImportDiagnostic) -> Self {
        diagnostics.push(refusal);
        Self {
            mesh: None,
            diagnostics,
        }
    }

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
/// placed mesh.
pub fn glb_model_triangles(source: &[u8]) -> Result<GlbModelTriangles, String> {
    // Admitted content is decoded without validation; a document the gltf
    // crate cannot walk is an error, not a panic.
    std::panic::catch_unwind(|| {
        let parsed = decode_glb_document(source)
            .map_err(|error| format!("undecodable GLB 2.0 source: {error}"))?;
        let mesh = read_scene(&parsed, true, &mut ImportMode::new(true))
            .and_then(|scene| flatten(&scene, Degenerate::Drop))
            .map_err(|fault| format!("{}: {}", fault.locus, fault.message))?;
        Ok(GlbModelTriangles {
            positions: mesh.positions,
            triangles: mesh.triangles,
        })
    })
    .unwrap_or_else(|_| Err("the GLB document could not be decoded".to_owned()))
}

/// Every check a GLB can fail, for a tool to run before a product ships it.
pub fn check_glb(source: &ParsedGlb<'_>) -> GlbImport {
    import_glb(source, None)
}

/// Imports a running product's GLB, decoded with [`ParsedGlb::decode`].
/// Runtime content is trusted, so neither it nor the descriptor made from it
/// is checked. `identity` is the name the Engine already knows it by, lowercase
/// letters, digits and single hyphens; its bytes are not hashed.
pub fn import_trusted_glb(source: &ParsedGlb<'_>, identity: &str) -> GlbImport {
    import_glb(source, Some(identity))
}

fn import_glb(source: &ParsedGlb<'_>, trusted_identity: Option<&str>) -> GlbImport {
    let mut diagnostics = Vec::new();
    let parsed = &source.gltf;
    let trusted = trusted_identity.is_some();
    let preflight = if trusted {
        glb_json_document(source.bytes())
    } else {
        preflight(source.bytes(), parsed)
    };
    let json_document = match preflight {
        Ok(json) => json,
        Err(refusal) => return GlbImport::refused(diagnostics, refusal),
    };
    // What the import does with a fault it perceives.
    let mut mode = ImportMode::new(trusted);
    let measured = measure(&json_document, parsed, &mut mode, &mut diagnostics).and_then(|it| {
        let bounds = render_bounds(it.bounds)?;
        let slots = embedded_material_slots(it.material_slots)?;
        Ok((bounds, slots, it.clips, it.rig))
    });
    let (bounds, embedded_material_slots, clips, rig) = match measured {
        Ok(measured) => measured,
        Err(refusal) => return GlbImport::refused(diagnostics, refusal),
    };
    let clips: Vec<_> = clips
        .into_iter()
        .map(|clip| AnimationClipDescriptor {
            id: clip.name.clone(),
            name: Some(clip.name),
            duration_seconds: Some(clip.duration_seconds),
        })
        .collect();
    let default_clip = clips
        .iter()
        .find(|clip| clip.id == "idle")
        .or_else(|| clips.first())
        .map(|clip| clip.id.clone());
    let mesh = AnimatedMeshAsset {
        asset: format!("mesh-animation/{}", trusted_identity.unwrap_or("checked")),
        runtime_format: AnimatedMeshRuntimeFormat::Glb,
        identity: trusted_identity.map(|identity| format!("sha256:{identity}")),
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
    if !trusted {
        if let Err(error) = mesh.validate() {
            let refusal = ImportDiagnostic::error(
                ImportCode::InvalidDescriptor,
                "source",
                format!("generated animated mesh descriptor is invalid: {error:?}"),
                "repair source clip names, durations, transforms, or bounds",
            );
            return GlbImport::refused(diagnostics, refusal);
        }
    }
    // What a trusted import perceived and went on past.
    diagnostics.extend(
        mode.into_warnings()
            .into_iter()
            .map(|diagnostic| ImportDiagnostic {
                severity: ImportSeverity::Warning,
                ..diagnostic
            }),
    );
    GlbImport {
        mesh: Some(mesh),
        diagnostics,
    }
}

/// What a GLB's descriptor states of its content.
struct Measured {
    bounds: MeshBounds,
    material_slots: BTreeSet<usize>,
    clips: Vec<Clip>,
    rig: Option<AnimationRigSignature>,
}

fn measure(
    json_document: &serde_json::Value,
    parsed: &ParsedGltf<'_>,
    mode: &mut ImportMode,
    diagnostics: &mut Vec<ImportDiagnostic>,
) -> Result<Measured, ImportDiagnostic> {
    let document = &parsed.document;
    let has_clips = document.animations().next().is_some();
    if let Some(bounds) = crate::splat_glb::measure(parsed, mode) {
        // Gaussian splats: no triangles to measure, no materials. A skinned
        // one names its rig, for clip packs and joint reads.
        let bounds = bounds?;
        let rig = match derive_rig_signature(json_document, parsed, &[], mode) {
            Ok(rig) => rig,
            Err(message) => {
                diagnostics.push(ImportDiagnostic::warning(
                    ImportCode::InvalidAnimation,
                    "source",
                    message,
                    "export one named skin joint forest before associating clip packs",
                ));
                None
            }
        };
        return Ok(Measured {
            bounds,
            material_slots: BTreeSet::new(),
            clips: Vec::new(),
            rig,
        });
    }
    // A skinned mesh without clips of its own is measured as an animated one
    // and named by its rig, as a skinned splat GLB is, so a clip pack can
    // drive it.
    let animated = has_clips
        || document
            .nodes()
            .any(|node| node.mesh().is_some() && node.skin().is_some());
    // A GLB with a skeleton and clips but no geometry is a clip pack: it has
    // no bind-pose mesh to measure, no materials and empty bounds.
    let clip_pack = animated && document.meshes().next().is_none();
    let scene = read_scene(parsed, animated, mode)?;
    let clips = read_clips(parsed, &scene.nodes, clip_pack, mode)?;
    let (bounds, material_slots) = if clip_pack {
        let empty = MeshBounds {
            min: [0.0; 3],
            max: [0.0; 3],
        };
        (empty, BTreeSet::new())
    } else {
        // A tool refuses a static mesh with a triangle that has no area.
        let degenerate = if animated || mode.is_trusted() {
            Degenerate::Drop
        } else {
            Degenerate::Refuse
        };
        let mesh = flatten(&scene, degenerate)?;
        (mesh.bounds(), mesh.material_slots)
    };
    let rig = if animated {
        match derive_rig_signature(json_document, parsed, &clips, mode) {
            Ok(None) if clip_pack => {
                // A trusted clip pack without a rig is admitted with none, as
                // a primary is; associating it with a primary needs one.
                mode.perceived(ImportDiagnostic::error(
                    ImportCode::InvalidAnimation,
                    "source",
                    "a GLB without meshes is an animation clip pack and needs one named skin",
                    "export the skeleton as one named skin joint forest with the clips",
                ))?;
                None
            }
            Ok(rig) => rig,
            Err(message) if clip_pack => {
                mode.perceived(ImportDiagnostic::error(
                    ImportCode::InvalidAnimation,
                    "source",
                    message,
                    "export one named skin joint forest with a supported designated root-motion policy",
                ))?;
                None
            }
            Err(message) => {
                // Embedded clips remain independently usable. We retain no
                // approximate signature, so a later clip-pack association
                // fails closed while this primary resource can still serve
                // its own decoded animations.
                diagnostics.push(ImportDiagnostic::warning(
                    ImportCode::InvalidAnimation,
                    "source",
                    message,
                    "export one named skin joint forest with a supported designated root-motion policy before using this GLB as a clip-pack endpoint",
                ));
                None
            }
        }
    } else {
        None
    };
    Ok(Measured {
        bounds,
        material_slots,
        clips,
        rig,
    })
}

/// The rig signature clip packs are matched by and joints are read and posed
/// through: the named joints of the skins the GLB's mesh nodes use, or of
/// every skin when no node uses one. Container ancestry stays out of the
/// skeleton and is never promoted into a joint. `None` without a skin.
fn derive_rig_signature(
    root: &serde_json::Value,
    parsed: &ParsedGltf<'_>,
    clips: &[Clip],
    mode: &mut ImportMode,
) -> Result<Option<AnimationRigSignature>, String> {
    let document = &parsed.document;
    let nodes: Vec<_> = document.nodes().collect();
    let used: BTreeSet<usize> = nodes
        .iter()
        .filter(|node| node.mesh().is_some())
        .filter_map(|node| node.skin().map(|skin| skin.index()))
        .collect();
    if document.skins().next().is_none() {
        return Ok(None);
    }
    let raw_nodes = root
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "GLB has no node table for its rig signature".to_owned())?;
    let mut inverse_binds = BTreeMap::<usize, [f64; 16]>::new();
    for skin in document.skins() {
        if !used.is_empty() && !used.contains(&skin.index()) {
            continue;
        }
        let matrices = inverse_bind_matrices(&skin, parsed.blob.as_deref());
        for (joint, inverse_bind) in skin.joints().zip(matrices) {
            // A trusted import keeps the first skin's matrix.
            if *inverse_binds.entry(joint.index()).or_insert(inverse_bind) != inverse_bind {
                mode.perceived(rig_fault(format!(
                    "named skin joint node {} has conflicting inverse-bind matrices",
                    joint.index()
                )))
                .map_err(|fault| fault.message)?;
            }
        }
    }
    // A trusted import leaves out of the rig a joint without a name of its
    // own, which no clip could name.
    let mut names = BTreeMap::new();
    for &node in inverse_binds.keys() {
        let Some(name) = nodes[node].name() else {
            mode.perceived(rig_fault(format!(
                "skin joint node {node} has no name; joint identities are never synthesized"
            )))
            .map_err(|fault| fault.message)?;
            continue;
        };
        if let Some(prior) = names.get(name) {
            mode.perceived(rig_fault(format!(
                "named skin joints {prior} and {node} both use the identity `{name}`"
            )))
            .map_err(|fault| fault.message)?;
            continue;
        }
        names.insert(name.to_owned(), node);
    }
    let ids: BTreeMap<usize, String> = names.into_iter().map(|(name, node)| (node, name)).collect();
    let mut parents = BTreeMap::new();
    for node in &nodes {
        if let Some(id) = ids.get(&node.index()) {
            parents.extend(node.children().map(|child| (child.index(), id.clone())));
        }
    }
    let mut rest_joints = Vec::with_capacity(ids.len());
    let mut joints = Vec::with_capacity(ids.len());
    for (node, id) in &ids {
        rest_joints.push(AnimationRigRestJoint {
            id: id.clone(),
            local_rest_matrix: three_local_rest_matrix(&raw_nodes[*node])?,
            inverse_bind_matrix: inverse_binds[node],
        });
        joints.push(AnimationRigJoint {
            id: id.clone(),
            parent: parents.get(node).cloned(),
        });
    }
    joints.sort_by(|left, right| left.id.cmp(&right.id));
    let roots: Vec<String> = joints
        .iter()
        .filter(|joint| joint.parent.is_none())
        .map(|joint| joint.id.clone())
        .collect();
    let default_root = roots
        .first()
        .cloned()
        .ok_or_else(|| "the named skin joint forest has no structural root".to_owned())?;

    // Root motion is a product meaning, not something an importer can infer
    // from a node name or from the fact that a node happens to be a root. A
    // single root that changes in every clip keeps the authored-motion
    // convention. As soon as more than one root changes (or clips disagree),
    // every joint translation is authored pose.
    let mut moving_roots = BTreeSet::new();
    let mut translated = BTreeSet::new();
    let mut every_clip_moves_a_root = true;
    for clip in clips {
        let mut moves_a_root = false;
        for (node, values) in &clip.translations {
            // A channel outside the joints, or without values, says nothing
            // of root motion.
            let (Some(id), Some(origin)) = (ids.get(node), values.first()) else {
                continue;
            };
            translated.insert(id.clone());
            if roots.contains(id)
                && values.iter().any(|value| {
                    (value[0] - origin[0]).abs() > 1e-6 || (value[2] - origin[2]).abs() > 1e-6
                })
            {
                moves_a_root = true;
                moving_roots.insert(id.clone());
            }
        }
        every_clip_moves_a_root &= moves_a_root;
    }
    if moving_roots.len() != 1 || !every_clip_moves_a_root {
        moving_roots.clear();
    }
    let signature = AnimationRigSignature {
        joints,
        bind_rest: animation_rig_bind_rest(&rest_joints),
        bind_rest_convention: AnimationBindRestConvention::LocalMatrixV1,
        root_convention: if moving_roots.is_empty() {
            AnimationRootConvention::InPlace
        } else {
            AnimationRootConvention::AuthoredRootTranslation
        },
        root_joint_id: moving_roots.first().cloned().unwrap_or(default_root),
        structural_root_ids: roots,
        authored_pose_translation_joint_ids: translated
            .difference(&moving_roots)
            .cloned()
            .collect(),
        designated_motion_root_ids: moving_roots.into_iter().collect(),
    };
    // A trusted GLB's derived signature is not checked.
    if !mode.is_trusted() {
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

/// Dense Engine-facing slots of the materials the GLB's triangles name.
/// Primitives without a `material` property draw with the renderer's default
/// material and have no slot to override.
fn embedded_material_slots(
    source_material_slots: BTreeSet<usize>,
) -> Result<Vec<AnimatedMeshEmbeddedMaterialSlot>, ImportDiagnostic> {
    source_material_slots
        .into_iter()
        .enumerate()
        .map(|(slot, source_material_slot)| {
            let slot_index = |index: usize| {
                u16::try_from(index).map_err(|_| {
                    resource_limit(
                        "source.materials",
                        "used material index exceeds renderer u16 representation",
                    )
                })
            };
            Ok(AnimatedMeshEmbeddedMaterialSlot {
                slot: slot_index(slot)?,
                source_material_slot: slot_index(source_material_slot)?,
            })
        })
        .collect()
}

/// Decodes `source` after the checks on its raw JSON, so an unadmitted
/// required extension is reported as such rather than as a decoding failure,
/// and returns the raw JSON with the document.
/// The animated import's checks on an already decoded `source`, returning
/// its raw JSON.
fn preflight(
    source: &[u8],
    parsed: &ParsedGltf<'_>,
) -> Result<serde_json::Value, ImportDiagnostic> {
    let json_document = preflight_json(source)?;
    preflight_document(&json_document, parsed)?;
    Ok(json_document)
}

fn preflight_json(source: &[u8]) -> Result<serde_json::Value, ImportDiagnostic> {
    let json_document = glb_json_document(source)?;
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
) -> Result<(), ImportDiagnostic> {
    if parsed.blob.is_none() {
        return Err(ImportDiagnostic::error(
            ImportCode::InvalidContainer,
            "source",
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
fn render_bounds(bounds: MeshBounds) -> Result<MeshBoundsDescriptor, ImportDiagnostic> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_material_slots_check_used_indices_at_renderer_representation() {
        // Unused materials beyond u16 do not consume renderer override slots.
        let slots = embedded_material_slots([0, 65_535].into()).unwrap();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[1].slot, 1);
        assert_eq!(slots[1].source_material_slot, u16::MAX);
        let error = embedded_material_slots([65_536].into()).unwrap_err();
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
