//! The geometry a GLB's default scene draws at rest: every mesh node's
//! triangles in model space, a skinned or morphed one in its bind pose.

use std::collections::{BTreeMap, BTreeSet};

use gltf::{buffer::Source as BufferSource, mesh::Mode, scene::Transform, Semantic};

use crate::glb_document::ParsedGltf;
use crate::import_mode::ImportMode;
use crate::{ImportCode, ImportDiagnostic};

const MAX_NAME_BYTES: usize = 4_096;
const MAX_MORPH_TARGETS: usize = 64;
const MAX_MORPH_POSITION_DELTAS: usize = 4_000_000;
/// JOINTS accessors address a skin-local table with unsigned 16-bit ordinals.
const MAX_JOINTS_PER_SKIN: usize = u16::MAX as usize + 1;

const IDENTITY: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MeshBounds {
    pub(crate) min: [f64; 3],
    pub(crate) max: [f64; 3],
}

/// The default scene, flattened.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SceneMesh {
    pub(crate) positions: Vec<[f64; 3]>,
    /// Corner indices into `positions`, wound to face out: a node that
    /// mirrors its mesh has its triangles turned back.
    pub(crate) triangles: Vec<[u32; 3]>,
    /// The materials its triangles name.
    pub(crate) material_slots: BTreeSet<usize>,
}

impl SceneMesh {
    /// Leaves out the vertices no triangle names.
    pub(crate) fn keep_named_vertices(&mut self) {
        let mut named = vec![false; self.positions.len()];
        for index in self.triangles.iter().flatten() {
            named[*index as usize] = true;
        }
        let mut kept = 0;
        let moved: Vec<u32> = named
            .iter()
            .map(|named| {
                let index = kept;
                kept += u32::from(*named);
                index
            })
            .collect();
        let mut index = 0;
        self.positions.retain(|_| {
            index += 1;
            named[index - 1]
        });
        for index in self.triangles.iter_mut().flatten() {
            *index = moved[*index as usize];
        }
    }

    pub(crate) fn bounds(&self) -> MeshBounds {
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for position in &self.positions {
            for axis in 0..3 {
                min[axis] = min[axis].min(position[axis]);
                max[axis] = max[axis].max(position[axis]);
            }
        }
        MeshBounds { min, max }
    }
}

/// One node the default scene reaches, parents before children.
pub(crate) struct SceneNode<'a> {
    pub(crate) node: gltf::Node<'a>,
    /// Whether its transform is authored as a matrix, which no TRS channel
    /// can animate.
    pub(crate) matrix: bool,
    /// The weights its morph targets rest at, one for each target.
    pub(crate) morph_weights: Vec<f64>,
    model_transform: [f64; 16],
}

/// A GLB's default scene, or its first when it names none.
pub(crate) struct Scene<'a> {
    pub(crate) nodes: Vec<SceneNode<'a>>,
    primitives: BTreeMap<usize, Vec<Primitive>>,
    skins: BTreeMap<usize, Skin>,
}

/// Up to four joints a vertex, by skin joint, and their weights.
type InfluenceSet = Vec<([u16; 4], [f64; 4])>;

struct Primitive {
    /// `None` draws the renderer's default material.
    material: Option<usize>,
    positions: Vec<[f64; 3]>,
    indices: Vec<u32>,
    /// What skins it (`read_influences`): empty for a mesh without a skin.
    influences: Vec<InfluenceSet>,
    morph_deltas: Vec<Vec<[f64; 3]>>,
}

struct Skin {
    joints: Vec<usize>,
    inverse_binds: Vec<[f64; 16]>,
}

/// A fault in a GLB, with the remedy its code calls for.
pub(crate) fn fault(
    code: ImportCode,
    locus: impl Into<String>,
    message: impl Into<String>,
) -> ImportDiagnostic {
    let remedy = match code {
        ImportCode::ResourceLimit => "reduce the GLB below the documented import limits",
        ImportCode::UnsupportedFeature => {
            "remove unsupported GLB features and embed every resource"
        }
        ImportCode::InvalidAnimation => {
            "repair animation channels, skin bindings, or morph targets"
        }
        _ => "repair the GLB container, hierarchy, geometry, or transforms",
    };
    ImportDiagnostic::error(code, locus, message, remedy)
}

/// The BIN chunk, which must hold every buffer.
pub(crate) fn embedded_blob<'a>(parsed: &'a ParsedGltf<'_>) -> Result<&'a [u8], ImportDiagnostic> {
    let blob = parsed.blob.as_deref().ok_or_else(|| {
        fault(
            ImportCode::UnsupportedFeature,
            "source",
            "GLB source must contain one embedded BIN chunk",
        )
    })?;
    for buffer in parsed.document.buffers() {
        if !matches!(buffer.source(), BufferSource::Bin) {
            return Err(fault(
                ImportCode::UnsupportedFeature,
                format!("source.buffers[{}].uri", buffer.index()),
                "GLB import never resolves external buffer resources",
            ));
        }
    }
    Ok(blob)
}

/// Reads the default scene. Unless `animated`, a skin, a morph target or an
/// animation is refused.
pub(crate) fn read_scene<'a>(
    parsed: &'a ParsedGltf<'_>,
    animated: bool,
    mode: &mut ImportMode,
) -> Result<Scene<'a>, ImportDiagnostic> {
    let blob = embedded_blob(parsed)?;
    let document = &parsed.document;
    if !animated && (document.animations().next().is_some() || document.skins().next().is_some()) {
        return Err(fault(
            ImportCode::UnsupportedFeature,
            "source",
            "animations and skins belong to the animated import",
        ));
    }
    // The default-scene property is optional; use the first scene when it is
    // omitted so imported bounds and visible geometry agree.
    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next())
        .ok_or_else(|| {
            fault(
                ImportCode::UnsupportedFeature,
                "source.scene",
                "GLB import requires at least one scene",
            )
        })?;
    check_name(
        scene.name(),
        || format!("source.scenes[{}].name", scene.index()),
        mode,
    )?;
    let mut nodes = scene_nodes(document, &scene, animated, mode)?;
    let mut primitives = BTreeMap::new();
    let mut morph_deltas = 0usize;
    for node in &nodes {
        if let Some(mesh) = node.node.mesh() {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                primitives.entry(mesh.index())
            {
                entry.insert(read_mesh(&mesh, blob, animated, &mut morph_deltas, mode)?);
            }
        }
    }
    if primitives.is_empty() && !animated {
        return Err(fault(
            ImportCode::MalformedSource,
            "source.scene",
            "default scene contains no mesh instances",
        ));
    }
    for node in &mut nodes {
        node.morph_weights = morph_weights(&node.node, &primitives, mode)?;
    }
    let skins = if animated {
        read_skins(document, &nodes, &primitives, blob, mode)?
    } else {
        BTreeMap::new()
    };
    Ok(Scene {
        nodes,
        primitives,
        skins,
    })
}

/// The nodes the scene reaches, depth first from its roots.
fn scene_nodes<'a>(
    document: &'a gltf::Document,
    scene: &gltf::Scene<'a>,
    animated: bool,
    mode: &mut ImportMode,
) -> Result<Vec<SceneNode<'a>>, ImportDiagnostic> {
    let all: Vec<_> = document.nodes().collect();
    for node in &all {
        let index = node.index();
        if !animated && (node.skin().is_some() || node.weights().is_some()) {
            return Err(fault(
                ImportCode::UnsupportedFeature,
                format!("source.nodes[{index}]"),
                "skins and instance morph weights belong to the animated import",
            ));
        }
        check_name(node.name(), || format!("source.nodes[{index}].name"), mode)?;
    }
    let mut stack: Vec<(usize, Option<usize>)> = scene
        .nodes()
        .map(|root| (root.index(), None))
        .collect::<Vec<_>>();
    if stack.is_empty() {
        return Err(fault(
            ImportCode::MalformedSource,
            "source.scene.nodes",
            "default scene has no root nodes",
        ));
    }
    stack.reverse();
    let mut nodes: Vec<SceneNode<'a>> = Vec::with_capacity(all.len());
    let mut seen = vec![false; all.len()];
    while let Some((index, parent)) = stack.pop() {
        let node = all.get(index).cloned().ok_or_else(|| {
            fault(
                ImportCode::MalformedSource,
                "source.nodes",
                format!("the scene hierarchy references missing node {index}"),
            )
        })?;
        // Covers a cycle too, whose first node is reached again.
        if std::mem::replace(&mut seen[index], true) {
            return Err(fault(
                ImportCode::MalformedSource,
                format!("source.nodes[{index}]"),
                "the default scene reaches one node by more than one path",
            ));
        }
        let (local, matrix) = local_transform(&node, mode)?;
        let model_transform = match parent {
            Some(parent) => multiply(nodes[parent].model_transform, local),
            None => local,
        };
        check_affine(model_transform, || {
            format!("source.nodes[{index}].transform")
        })?;
        let position = nodes.len();
        let first_child = stack.len();
        stack.extend(node.children().map(|child| (child.index(), Some(position))));
        stack[first_child..].reverse();
        nodes.push(SceneNode {
            node,
            matrix,
            morph_weights: Vec::new(),
            model_transform,
        });
    }
    Ok(nodes)
}

/// A node's local transform, and whether it is authored as a matrix.
fn local_transform(
    node: &gltf::Node<'_>,
    mode: &mut ImportMode,
) -> Result<([f64; 16], bool), ImportDiagnostic> {
    let index = node.index();
    match node.transform() {
        Transform::Matrix { matrix } => Ok((matrix_from_gltf(matrix), true)),
        Transform::Decomposed {
            translation,
            rotation,
            scale,
        } => {
            // A trusted import turns a rotation without a direction into no
            // rotation.
            let rotation = match unit_quaternion(rotation.map(f64::from)) {
                Some(rotation) => rotation,
                None => {
                    mode.perceived(fault(
                        ImportCode::InvalidAnimation,
                        format!("source.nodes[{index}].rotation"),
                        "rotation quaternion must have non-zero finite length",
                    ))?;
                    [0.0, 0.0, 0.0, 1.0]
                }
            };
            Ok((
                compose_trs(translation.map(f64::from), rotation, scale.map(f64::from)),
                false,
            ))
        }
    }
}

fn read_mesh(
    mesh: &gltf::Mesh<'_>,
    blob: &[u8],
    animated: bool,
    morph_deltas: &mut usize,
    mode: &mut ImportMode,
) -> Result<Vec<Primitive>, ImportDiagnostic> {
    let index = mesh.index();
    check_name(mesh.name(), || format!("source.meshes[{index}].name"), mode)?;
    let mut primitives: Vec<Primitive> = Vec::with_capacity(mesh.primitives().len());
    for primitive in mesh.primitives() {
        let path = format!("source.meshes[{index}].primitives[{}]", primitive.index());
        let Some(read) = read_primitive(&primitive, &path, blob, animated, morph_deltas, mode)?
        else {
            continue;
        };
        if primitives
            .first()
            .is_some_and(|first| first.morph_deltas.len() != read.morph_deltas.len())
        {
            // A trusted import keeps each primitive's targets; the node's
            // weights (the first primitive's count) move as many of them as
            // both have.
            mode.perceived(fault(
                ImportCode::InvalidAnimation,
                format!("{path}.targets"),
                "every primitive in one mesh must expose the same morph target count",
            ))?;
        }
        primitives.push(read);
    }
    if mesh.primitives().len() == 0 {
        // A trusted import keeps the mesh, which draws nothing.
        mode.perceived(fault(
            ImportCode::MalformedSource,
            format!("source.meshes[{index}]"),
            "referenced mesh contains no primitives",
        ))?;
    }
    Ok(primitives)
}

/// A primitive; `None` when a trusted import leaves out one it cannot draw
/// as a triangle list.
fn read_primitive(
    primitive: &gltf::Primitive<'_>,
    path: &str,
    blob: &[u8],
    animated: bool,
    morph_deltas: &mut usize,
    mode: &mut ImportMode,
) -> Result<Option<Primitive>, ImportDiagnostic> {
    if primitive.mode() != Mode::Triangles {
        mode.perceived(fault(
            ImportCode::MalformedSource,
            format!("{path}.mode"),
            "primitive mode must be TRIANGLES",
        ))?;
        return Ok(None);
    }
    if !animated && primitive.morph_targets().next().is_some() {
        return Err(fault(
            ImportCode::UnsupportedFeature,
            format!("{path}.targets"),
            "morph targets belong to the animated import",
        ));
    }
    let reader = primitive.reader(|_| Some(blob));
    let positions: Vec<[f64; 3]> = reader
        .read_positions()
        .into_iter()
        .flatten()
        .map(|position| position.map(f64::from))
        .collect();
    if positions.is_empty() {
        mode.perceived(fault(
            ImportCode::MalformedSource,
            format!("{path}.attributes.POSITION"),
            "primitive has no POSITION data",
        ))?;
        return Ok(None);
    }
    if mode.checks_each_value() && !all_finite(&positions) {
        return Err(fault(
            ImportCode::NonFiniteValue,
            format!("{path}.attributes.POSITION"),
            "POSITION must contain finite vertices",
        ));
    }
    let vertices = positions.len();
    let indices = match reader.read_indices() {
        Some(indices) => indices.into_u32().collect::<Vec<_>>(),
        None => {
            // A trusted import draws the vertices in order, as glTF does.
            mode.perceived(fault(
                ImportCode::MalformedSource,
                format!("{path}.indices"),
                "primitive must provide an explicit index accessor",
            ))?;
            (0..vertices as u32).collect()
        }
    };
    let indices_fault = || {
        fault(
            ImportCode::MalformedSource,
            format!("{path}.indices"),
            "indices are not a valid triangle list for this primitive",
        )
    };
    // An index past the vertices is read out of range: refused on every
    // import. A trusted import draws no triangle from trailing indices.
    if indices.iter().any(|index| *index as usize >= vertices) {
        return Err(indices_fault());
    }
    if indices.is_empty() || !indices.len().is_multiple_of(3) {
        mode.perceived(indices_fault())?;
    }
    for (semantic, accessor) in primitive.attributes() {
        let Semantic::TexCoords(set) = semantic else {
            continue;
        };
        if accessor.count() != vertices
            || (mode.checks_each_value()
                && reader.read_tex_coords(set).is_some_and(|coordinates| {
                    coordinates
                        .into_f32()
                        .flatten()
                        .any(|component| !component.is_finite())
                }))
        {
            mode.perceived(fault(
                ImportCode::NonFiniteValue,
                format!("{path}.attributes.TEXCOORD_{set}"),
                "TEXCOORD must contain one finite value per POSITION",
            ))?;
        }
    }
    let material = primitive.material();
    if let Some(index) = material.index() {
        check_name(
            material.name(),
            || format!("source.materials[{index}].name"),
            mode,
        )?;
    }
    let (influences, deltas) = if animated {
        let influences = read_influences(primitive, path, blob, vertices, mode)?;
        let deltas = read_morph_deltas(primitive, path, blob, vertices, morph_deltas, mode)?;
        (influences, deltas)
    } else {
        Default::default()
    };
    Ok(Some(Primitive {
        material: material.index(),
        positions,
        indices,
        influences,
        morph_deltas: deltas,
    }))
}

/// Each vertex's joints and weights, a set of four at a time: none without
/// `JOINTS_0` and `WEIGHTS_0`, two with `JOINTS_1` and `WEIGHTS_1`. A vertex's
/// weights sum to 1 over its sets.
fn read_influences(
    primitive: &gltf::Primitive<'_>,
    path: &str,
    blob: &[u8],
    vertices: usize,
    mode: &mut ImportMode,
) -> Result<Vec<InfluenceSet>, ImportDiagnostic> {
    // A trusted import deforms by the first two sets alone.
    if primitive.attributes().any(|(semantic, _)| {
        matches!(semantic, Semantic::Joints(set) | Semantic::Weights(set) if set > 1)
    }) {
        mode.perceived(fault(
            ImportCode::UnsupportedFeature,
            format!("{path}.attributes"),
            "only the first two sets of JOINTS and WEIGHTS deform a vertex",
        ))?;
    }
    let reader = primitive.reader(|_| Some(blob));
    let mut sets = Vec::new();
    for set in 0..2 {
        // Both are read by vertex index.
        for (semantic, name) in [
            (Semantic::Joints(set), "JOINTS"),
            (Semantic::Weights(set), "WEIGHTS"),
        ] {
            if let Some(accessor) = primitive.get(&semantic) {
                check_count(accessor.count(), vertices, || {
                    format!("{path}.attributes.{name}_{set}")
                })?;
            }
        }
        match (reader.read_joints(set), reader.read_weights(set)) {
            (Some(joints), Some(weights)) => sets.push(
                (joints.into_u16())
                    .zip(weights.into_f32().map(|weights| weights.map(f64::from)))
                    .collect::<InfluenceSet>(),
            ),
            (None, None) => break,
            _ => {
                // A trusted import leaves the primitive unskinned, or with
                // its first set; a skin on the node of one without any is
                // then refused, as it must be.
                mode.perceived(fault(
                    ImportCode::InvalidAnimation,
                    format!("{path}.attributes"),
                    format!("JOINTS_{set} and WEIGHTS_{set} must either both be present or both be absent"),
                ))?;
                break;
            }
        }
    }
    if sets.is_empty() {
        return Ok(sets);
    }
    for vertex in 0..vertices {
        let weights = || sets.iter().flat_map(|set| set[vertex].1);
        let sum = weights().sum::<f64>();
        if mode.checks_each_value()
            && (weights().any(|weight| !weight.is_finite() || weight < 0.0)
                || !sum.is_finite()
                || sum <= f64::EPSILON)
        {
            return Err(fault(
                ImportCode::InvalidAnimation,
                format!("{path}.attributes.WEIGHTS_0[{vertex}]"),
                "a skinned vertex needs finite, non-negative weights with a positive sum",
            ));
        }
        // A trusted import never divides by a sum that is not positive.
        if sum > f64::EPSILON {
            for set in &mut sets {
                set[vertex].1 = set[vertex].1.map(|weight| weight / sum);
            }
        }
    }
    Ok(sets)
}

fn read_morph_deltas(
    primitive: &gltf::Primitive<'_>,
    path: &str,
    blob: &[u8],
    vertices: usize,
    total: &mut usize,
    mode: &mut ImportMode,
) -> Result<Vec<Vec<[f64; 3]>>, ImportDiagnostic> {
    let targets = primitive.morph_targets().count();
    if targets > MAX_MORPH_TARGETS {
        mode.perceived(fault(
            ImportCode::ResourceLimit,
            format!("{path}.targets"),
            format!("morph target count exceeds {MAX_MORPH_TARGETS}"),
        ))?;
    }
    *total = total.saturating_add(targets.saturating_mul(vertices));
    if *total > MAX_MORPH_POSITION_DELTAS {
        mode.perceived(fault(
            ImportCode::ResourceLimit,
            "source.meshes.morphPositionDeltas",
            format!("total morph displacement count exceeds {MAX_MORPH_POSITION_DELTAS}"),
        ))?;
    }
    for (index, target) in primitive.morph_targets().enumerate() {
        if let Some(accessor) = target.positions() {
            check_count(accessor.count(), vertices, || {
                format!("{path}.targets[{index}].POSITION")
            })?;
        }
    }
    let reader = primitive.reader(|_| Some(blob));
    let mut morphs = Vec::with_capacity(targets);
    for (index, (positions, _normals, _tangents)) in reader.read_morph_targets().enumerate() {
        let deltas: Vec<[f64; 3]> = match positions {
            Some(values) => values.map(|value| value.map(f64::from)).collect(),
            None => vec![[0.0; 3]; vertices],
        };
        // A displacement for each vertex is read by vertex index.
        if deltas.len() != vertices || (mode.checks_each_value() && !all_finite(&deltas)) {
            return Err(fault(
                ImportCode::InvalidAnimation,
                format!("{path}.targets[{index}].POSITION"),
                "morph POSITION must contain one finite displacement per vertex",
            ));
        }
        morphs.push(deltas);
    }
    Ok(morphs)
}

/// The weights a node's morph targets rest at: the node's, or its mesh's.
fn morph_weights(
    node: &gltf::Node<'_>,
    primitives: &BTreeMap<usize, Vec<Primitive>>,
    mode: &mut ImportMode,
) -> Result<Vec<f64>, ImportDiagnostic> {
    let mesh = node.mesh();
    let targets = mesh
        .as_ref()
        .and_then(|mesh| primitives[&mesh.index()].first())
        .map_or(0, |primitive| primitive.morph_deltas.len());
    let authored = node
        .weights()
        .or_else(|| mesh.as_ref().and_then(gltf::Mesh::weights));
    match authored {
        Some(weights)
            if weights.len() == targets && weights.iter().all(|weight| weight.is_finite()) =>
        {
            Ok(weights.iter().copied().map(f64::from).collect())
        }
        None => Ok(vec![0.0; targets]),
        Some(_) => {
            // A trusted import ignores weights it cannot apply: the node's
            // targets rest at zero.
            mode.perceived(fault(
                ImportCode::InvalidAnimation,
                format!("source.nodes[{}].weights", node.index()),
                "morph weights must contain one finite value per target",
            ))?;
            Ok(vec![0.0; targets])
        }
    }
}

/// The skins the scene's mesh nodes use, each with the joints its
/// primitives' vertices name. A document without meshes, a skeleton exported
/// with its clips, has its skins checked too.
fn read_skins(
    document: &gltf::Document,
    nodes: &[SceneNode<'_>],
    primitives: &BTreeMap<usize, Vec<Primitive>>,
    blob: &[u8],
    mode: &mut ImportMode,
) -> Result<BTreeMap<usize, Skin>, ImportDiagnostic> {
    let reachable: BTreeSet<usize> = nodes.iter().map(|node| node.node.index()).collect();
    let mut skins = BTreeMap::new();
    if primitives.is_empty() {
        for skin in document.skins() {
            skins.insert(skin.index(), read_skin(&skin, &reachable, blob, mode)?);
        }
    }
    for node in nodes {
        let Some(skin) = node.node.skin() else {
            continue;
        };
        let Some(mesh) = node.node.mesh() else {
            // A trusted import ignores a skin on a node without a mesh: it
            // deforms nothing.
            mode.perceived(fault(
                ImportCode::InvalidAnimation,
                format!("source.nodes[{}].skin", node.node.index()),
                "a selected skin must be attached to a mesh node",
            ))?;
            continue;
        };
        let index = skin.index();
        if let std::collections::btree_map::Entry::Vacant(entry) = skins.entry(index) {
            entry.insert(read_skin(&skin, &reachable, blob, mode)?);
        }
        let joint_count = skins[&index].joints.len();
        for primitive in &primitives[&mesh.index()] {
            let locus = || format!("source.meshes[{}].attributes.JOINTS_0", mesh.index());
            if primitive.influences.is_empty() {
                return Err(fault(
                    ImportCode::InvalidAnimation,
                    locus(),
                    "a skinned mesh primitive must define JOINTS_0 and WEIGHTS_0",
                ));
            }
            if let Some(joint) = (primitive.influences.iter().flatten())
                .flat_map(|(joints, _)| joints)
                .find(|joint| usize::from(**joint) >= joint_count)
            {
                return Err(fault(
                    ImportCode::InvalidAnimation,
                    locus(),
                    format!("joint index {joint} exceeds skin {index}'s joint table"),
                ));
            }
        }
    }
    Ok(skins)
}

fn read_skin(
    skin: &gltf::Skin<'_>,
    reachable: &BTreeSet<usize>,
    blob: &[u8],
    mode: &mut ImportMode,
) -> Result<Skin, ImportDiagnostic> {
    let path = format!("source.skins[{}]", skin.index());
    check_name(skin.name(), || format!("{path}.name"), mode)?;
    let joints: Vec<usize> = skin.joints().map(|joint| joint.index()).collect();
    if joints.is_empty() || joints.len() > MAX_JOINTS_PER_SKIN {
        // A trusted import keeps the joints; a vertex that names a joint the
        // skin does not have is refused.
        mode.perceived(fault(
            ImportCode::ResourceLimit,
            format!("{path}.joints"),
            format!("joint count must be in 1..={MAX_JOINTS_PER_SKIN}"),
        ))?;
    }
    if joints.iter().collect::<BTreeSet<_>>().len() != joints.len() {
        mode.perceived(fault(
            ImportCode::InvalidAnimation,
            format!("{path}.joints"),
            "skin joint node identities must be unique",
        ))?;
    }
    if let Some(missing) = joints.iter().find(|joint| !reachable.contains(joint)) {
        return Err(fault(
            ImportCode::InvalidAnimation,
            format!("{path}.joints"),
            format!("joint node {missing} is not reachable from the selected scene"),
        ));
    }
    if skin
        .skeleton()
        .is_some_and(|node| !reachable.contains(&node.index()))
    {
        // Nothing reads the skeleton node.
        mode.perceived(fault(
            ImportCode::InvalidAnimation,
            format!("{path}.skeleton"),
            "skeleton node is not reachable from the selected scene",
        ))?;
    }
    let inverse_binds = inverse_bind_matrices(skin, Some(blob));
    // Read by joint ordinal.
    check_count(inverse_binds.len(), joints.len(), || {
        format!("{path}.inverseBindMatrices")
    })?;
    if mode.checks_each_value() {
        for (index, matrix) in inverse_binds.iter().enumerate() {
            check_affine(*matrix, || format!("{path}.inverseBindMatrices[{index}]"))?;
        }
    }
    Ok(Skin {
        joints,
        inverse_binds,
    })
}

/// A skin's inverse bind matrices; identities when it authors none.
pub(crate) fn inverse_bind_matrices(skin: &gltf::Skin<'_>, blob: Option<&[u8]>) -> Vec<[f64; 16]> {
    match skin.reader(|_| blob).read_inverse_bind_matrices() {
        Some(matrices) => matrices.map(matrix_from_gltf).collect(),
        None => vec![IDENTITY; skin.joints().count()],
    }
}

/// What a flattened scene does with a triangle without an area.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Degenerate {
    Refuse,
    /// Leaves it out.
    Drop,
}

/// Flattens the scene at rest.
pub(crate) fn flatten(
    scene: &Scene<'_>,
    degenerate: Degenerate,
) -> Result<SceneMesh, ImportDiagnostic> {
    let model_transforms: BTreeMap<usize, [f64; 16]> = scene
        .nodes
        .iter()
        .map(|node| (node.node.index(), node.model_transform))
        .collect();
    let mut mesh = SceneMesh {
        positions: Vec::new(),
        triangles: Vec::new(),
        material_slots: BTreeSet::new(),
    };
    for node in &scene.nodes {
        let Some(source) = node.node.mesh() else {
            continue;
        };
        let mirrored = mirrors(&node.model_transform);
        let skin = node.node.skin().and_then(|skin| {
            let skin = scene.skins.get(&skin.index())?;
            Some(
                skin.joints
                    .iter()
                    .zip(&skin.inverse_binds)
                    .map(|(joint, inverse)| multiply(model_transforms[joint], *inverse))
                    .collect::<Vec<_>>(),
            )
        });
        for primitive in &scene.primitives[&source.index()] {
            let base = u32::try_from(mesh.positions.len())
                .ok()
                .filter(|base| base.checked_add(primitive.positions.len() as u32).is_some())
                .ok_or_else(|| {
                    fault(
                        ImportCode::ResourceLimit,
                        "source.positions",
                        "the scene's vertices exceed u32 indices",
                    )
                })?;
            for vertex in 0..primitive.positions.len() {
                let position = place_vertex(primitive, vertex, node, skin.as_deref());
                if !position.iter().all(|component| component.is_finite()) {
                    return Err(fault(
                        ImportCode::MalformedSource,
                        format!("source.nodes[{}]", node.node.index()),
                        "node, morph or skin transforms produced a non-finite position",
                    ));
                }
                mesh.positions.push(position);
            }
            let first = mesh.triangles.len();
            for corners in primitive.indices.as_chunks::<3>().0 {
                let mut triangle = corners.map(|index| index + base);
                if is_degenerate(&mesh.positions, triangle) {
                    if degenerate == Degenerate::Refuse {
                        return Err(fault(
                            ImportCode::MalformedSource,
                            format!("source.triangles[{}]", mesh.triangles.len()),
                            "triangle is degenerate after scene transform composition",
                        ));
                    }
                    continue;
                }
                if mirrored {
                    triangle.swap(1, 2);
                }
                mesh.triangles.push(triangle);
            }
            if mesh.triangles.len() > first {
                mesh.material_slots.extend(primitive.material);
            }
        }
    }
    if mesh.triangles.is_empty() {
        return Err(fault(
            ImportCode::MalformedSource,
            "source.scene",
            "default scene produced no indexed triangle geometry",
        ));
    }
    Ok(mesh)
}

/// One vertex of `node`'s primitive in model space: morphed, then skinned by
/// `skin`'s joint matrices or placed by the node.
fn place_vertex(
    primitive: &Primitive,
    vertex: usize,
    node: &SceneNode<'_>,
    skin: Option<&[[f64; 16]]>,
) -> [f64; 3] {
    let mut position = primitive.positions[vertex];
    for (weight, deltas) in node.morph_weights.iter().zip(&primitive.morph_deltas) {
        for axis in 0..3 {
            position[axis] += weight * deltas[vertex][axis];
        }
    }
    let Some(skin) = skin.filter(|_| !primitive.influences.is_empty()) else {
        return transform_point(node.model_transform, position);
    };
    let mut skinned = [0.0; 3];
    let influences = (primitive.influences.iter()).flat_map(|set| {
        let (joints, weights) = set[vertex];
        joints.into_iter().zip(weights)
    });
    for (joint, weight) in influences {
        if weight == 0.0 {
            continue;
        }
        let moved = transform_point(skin[usize::from(joint)], position);
        for axis in 0..3 {
            skinned[axis] += weight * moved[axis];
        }
    }
    skinned
}

fn is_degenerate(positions: &[[f64; 3]], triangle: [u32; 3]) -> bool {
    let [a, b, c] = triangle.map(|index| positions[index as usize]);
    let subtract = |left: [f64; 3], right: [f64; 3]| -> [f64; 3] {
        std::array::from_fn(|axis| left[axis] - right[axis])
    };
    let dot = |left: [f64; 3], right: [f64; 3]| -> f64 {
        left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
    };
    let ab = subtract(b, a);
    let ac = subtract(c, a);
    let bc = subtract(c, b);
    let largest = ab
        .iter()
        .chain(&ac)
        .map(|component| component.abs())
        .fold(0.0_f64, f64::max);
    if largest == 0.0 {
        return true;
    }
    // Normalized before squared area is compared with squared edge length, so
    // the decision does not depend on the source's unit and finite positions
    // do not overflow.
    let [ab, ac, bc] = [ab, ac, bc].map(|edge| edge.map(|component| component / largest));
    let cross = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let longest = dot(ab, ab).max(dot(ac, ac)).max(dot(bc, bc));
    dot(cross, cross) <= f64::EPSILON * longest * longest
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

fn matrix_from_gltf(matrix: [[f32; 4]; 4]) -> [f64; 16] {
    std::array::from_fn(|index| f64::from(matrix[index / 4][index % 4]))
}

fn multiply(left: [f64; 16], right: [f64; 16]) -> [f64; 16] {
    std::array::from_fn(|index| {
        let (column, row) = (index / 4, index % 4);
        (0..4)
            .map(|inner| left[inner * 4 + row] * right[column * 4 + inner])
            .sum()
    })
}

fn transform_point(matrix: [f64; 16], [x, y, z]: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|row| {
        matrix[row] * x + matrix[4 + row] * y + matrix[8 + row] * z + matrix[12 + row]
    })
}

fn compose_trs(translation: [f64; 3], [x, y, z, w]: [f64; 4], scale: [f64; 3]) -> [f64; 16] {
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (wx, wy, wz) = (w * x, w * y, w * z);
    [
        (1.0 - 2.0 * (yy + zz)) * scale[0],
        (2.0 * (xy + wz)) * scale[0],
        (2.0 * (xz - wy)) * scale[0],
        0.0,
        (2.0 * (xy - wz)) * scale[1],
        (1.0 - 2.0 * (xx + zz)) * scale[1],
        (2.0 * (yz + wx)) * scale[1],
        0.0,
        (2.0 * (xz + wy)) * scale[2],
        (2.0 * (yz - wx)) * scale[2],
        (1.0 - 2.0 * (xx + yy)) * scale[2],
        0.0,
        translation[0],
        translation[1],
        translation[2],
        1.0,
    ]
}

/// `value` at unit length; `None` without a finite, non-zero length.
pub(crate) fn unit_quaternion(value: [f64; 4]) -> Option<[f64; 4]> {
    let length = value
        .iter()
        .map(|component| component * component)
        .sum::<f64>()
        .sqrt();
    (length.is_finite() && length > f64::EPSILON).then(|| value.map(|component| component / length))
}

pub(crate) fn all_finite<const N: usize>(values: &[[f64; N]]) -> bool {
    values.iter().flatten().all(|value| value.is_finite())
}

fn check_affine(matrix: [f64; 16], locus: impl FnOnce() -> String) -> Result<(), ImportDiagnostic> {
    if matrix.iter().any(|value| !value.is_finite())
        || [matrix[3], matrix[7], matrix[11], matrix[15] - 1.0]
            .iter()
            .any(|value| value.abs() > f64::EPSILON)
    {
        return Err(fault(
            ImportCode::MalformedSource,
            locus(),
            "transform must be a finite affine column-major matrix",
        ));
    }
    Ok(())
}

fn check_count(
    actual: usize,
    expected: usize,
    locus: impl FnOnce() -> String,
) -> Result<(), ImportDiagnostic> {
    if actual != expected {
        return Err(fault(
            ImportCode::MalformedSource,
            locus(),
            format!("accessor count must be {expected}; found {actual}"),
        ));
    }
    Ok(())
}

/// A trusted import keeps a blank or overlong name as it is.
#[track_caller]
pub(crate) fn check_name(
    name: Option<&str>,
    locus: impl FnOnce() -> String,
    mode: &mut ImportMode,
) -> Result<(), ImportDiagnostic> {
    if name.is_some_and(|name| name.trim().is_empty() || name.len() > MAX_NAME_BYTES) {
        mode.perceived(fault(
            ImportCode::MalformedSource,
            locus(),
            format!("name must contain 1..={MAX_NAME_BYTES} UTF-8 bytes when present"),
        ))?;
    }
    Ok(())
}
