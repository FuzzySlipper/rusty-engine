use std::collections::{BTreeMap, BTreeSet};

use gltf::{buffer::Source as BufferSource, mesh::Mode, Semantic};

use super::{
    ensure_total_limit, identity_matrix, matrix_from_gltf, multiply_matrices,
    validate_affine_matrix, validate_imported_name, ImportedMaterial, ImportedModelMesh,
    ImportedModelNode, ImportedModelPrimitive, ImportedModelScene, ImportedTextureCoordinates,
    MAX_SOURCE_STREAM_COUNT,
};
use crate::{ConversionError, ImportMode, ParsedGltf};

#[derive(Debug)]
struct SourceNode {
    source_node_index: usize,
    source_node_name: Option<String>,
    child_node_indices: Vec<usize>,
    source_mesh_index: Option<usize>,
    local_transform: [f64; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Unseen,
    Visiting,
    Complete,
}

pub(super) fn import_static_glb_scene(
    parsed: &ParsedGltf<'_>,
    mode: &mut ImportMode,
) -> Result<ImportedModelScene, ConversionError> {
    require_embedded_glb(parsed)?;
    import_glb_scene(parsed, false, mode)
}

pub(super) fn import_animated_glb_scene(
    parsed: &ParsedGltf<'_>,
    mode: &mut ImportMode,
) -> Result<ImportedModelScene, ConversionError> {
    require_embedded_glb(parsed)?;
    import_glb_scene(parsed, true, mode)
}

/// Decodes a GLB source for the scene importers.
pub(crate) fn parse_glb(source: &[u8]) -> Result<ParsedGltf<'_>, ConversionError> {
    crate::parse_gltf_document(source).map_err(|error| {
        ConversionError::one(
            "conversion.invalidSource",
            "source",
            format!("invalid GLB 2.0 source: {error}"),
        )
    })
}

fn require_embedded_glb(parsed: &ParsedGltf<'_>) -> Result<(), ConversionError> {
    parsed.blob.as_deref().ok_or_else(|| {
        ConversionError::one(
            "conversion.unsupportedFeature",
            "source",
            "GLB source must contain one embedded BIN chunk",
        )
    })?;
    for buffer in parsed.document.buffers() {
        if !matches!(buffer.source(), BufferSource::Bin) {
            return Err(ConversionError::one(
                "conversion.unsupportedFeature",
                format!("source.buffers[{}].uri", buffer.index()),
                "GLB conversion never resolves external buffer resources",
            ));
        }
    }
    Ok(())
}

fn import_glb_scene(
    parsed: &ParsedGltf<'_>,
    allow_animated_features: bool,
    mode: &mut ImportMode,
) -> Result<ImportedModelScene, ConversionError> {
    let blob = parsed
        .blob
        .as_deref()
        .expect("embedded GLB parser requires a BIN chunk");
    if !allow_animated_features
        && (parsed.document.animations().next().is_some()
            || parsed.document.skins().next().is_some())
    {
        return Err(ConversionError::one(
            "conversion.unsupportedFeature",
            "source",
            "animation and skin sampling belong to the animated import stage",
        ));
    }
    // The default-scene property is optional; use the first scene when it is
    // omitted so imported bounds and visible geometry agree.
    let default_scene = parsed
        .document
        .default_scene()
        .or_else(|| parsed.document.scenes().next())
        .ok_or_else(|| {
            ConversionError::one(
                "conversion.unsupportedFeature",
                "source.scene",
                "GLB conversion requires at least one scene",
            )
        })?;
    let source_scene_index = u32::try_from(default_scene.index()).map_err(|_| {
        ConversionError::one(
            "conversion.resourceLimit",
            "source.scene",
            "default scene index exceeds u32",
        )
    })?;
    let source_scene_name = validate_imported_name(
        default_scene.name(),
        format!("source.scenes[{}].name", default_scene.index()),
        mode,
    )?;
    let source_nodes = collect_source_nodes(&parsed.document, allow_animated_features, mode)?;
    let roots = default_scene
        .nodes()
        .map(|node| node.index())
        .collect::<Vec<_>>();
    let (nodes, referenced_meshes) =
        traverse_default_scene(&source_nodes, &roots, allow_animated_features)?;
    let (meshes, materials) = import_referenced_meshes(
        &parsed.document,
        blob,
        &referenced_meshes,
        allow_animated_features,
        mode,
    )?;

    Ok(ImportedModelScene {
        source_scene_index,
        source_scene_name,
        nodes,
        meshes,
        materials,
    })
}

fn collect_source_nodes(
    document: &gltf::Document,
    allow_animated_features: bool,
    mode: &mut ImportMode,
) -> Result<Vec<SourceNode>, ConversionError> {
    let node_count = document.nodes().count();
    if node_count == 0 {
        return Err(ConversionError::one(
            "conversion.resourceLimit",
            "source.nodes",
            "source must contain nodes",
        ));
    }
    let mesh_count = document.meshes().count();
    if mesh_count == 0 && !allow_animated_features {
        return Err(ConversionError::one(
            "conversion.resourceLimit",
            "source.meshes",
            "source must contain meshes",
        ));
    }

    document
        .nodes()
        .map(|node| {
            let source_node_index = node.index();
            if !allow_animated_features && (node.skin().is_some() || node.weights().is_some()) {
                return Err(ConversionError::one(
                    "conversion.unsupportedFeature",
                    format!("source.nodes[{source_node_index}]"),
                    "skins and instance morph weights belong to animated import",
                ));
            }
            let child_node_indices = node
                .children()
                .map(|child| child.index())
                .collect::<Vec<_>>();
            let local_transform = matrix_from_gltf(node.transform().matrix());
            validate_affine_matrix(
                local_transform,
                format!("source.nodes[{source_node_index}].transform"),
            )?;
            Ok(SourceNode {
                source_node_index,
                source_node_name: validate_imported_name(
                    node.name(),
                    format!("source.nodes[{source_node_index}].name"),
                    mode,
                )?,
                child_node_indices,
                source_mesh_index: node.mesh().map(|mesh| mesh.index()),
                local_transform,
            })
        })
        .collect()
}

fn traverse_default_scene(
    source_nodes: &[SourceNode],
    roots: &[usize],
    allow_animated_features: bool,
) -> Result<(Vec<ImportedModelNode>, BTreeSet<usize>), ConversionError> {
    if roots.is_empty() {
        return Err(ConversionError::one(
            "conversion.invalidGeometry",
            "source.scene.nodes",
            "default scene has no root nodes",
        ));
    }
    let mut states = vec![VisitState::Unseen; source_nodes.len()];
    let mut parents = vec![None; source_nodes.len()];
    let mut model_transforms = vec![identity_matrix(); source_nodes.len()];
    let mut ordered_indices = Vec::new();

    for &root in roots {
        if root >= source_nodes.len() {
            return Err(ConversionError::one(
                "conversion.invalidSceneHierarchy",
                "source.scene.nodes",
                format!("default scene references missing node {root}"),
            ));
        }
        if states[root] != VisitState::Unseen {
            return Err(ambiguous_node(root));
        }
        states[root] = VisitState::Visiting;
        model_transforms[root] = source_nodes[root].local_transform;
        validate_affine_matrix(
            model_transforms[root],
            format!("source.nodes[{root}].transform"),
        )?;
        ordered_indices.push(root);
        traverse_root(
            root,
            source_nodes,
            &mut states,
            &mut parents,
            &mut model_transforms,
            &mut ordered_indices,
        )?;
    }

    let mut referenced_meshes = BTreeSet::new();
    let mut nodes = Vec::with_capacity(ordered_indices.len());
    for source_node_index in ordered_indices {
        let source = &source_nodes[source_node_index];
        if let Some(mesh_index) = source.source_mesh_index {
            referenced_meshes.insert(mesh_index);
        }
        nodes.push(ImportedModelNode {
            source_node_index: u32::try_from(source.source_node_index)
                .map_err(|_| hierarchy_limit("source node index exceeds u32"))?,
            source_node_name: source.source_node_name.clone(),
            parent_node_index: parents[source_node_index]
                .map(u32::try_from)
                .transpose()
                .map_err(|_| hierarchy_limit("parent node index exceeds u32"))?,
            child_node_indices: source
                .child_node_indices
                .iter()
                .copied()
                .map(u32::try_from)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| hierarchy_limit("child node index exceeds u32"))?,
            source_mesh_index: source
                .source_mesh_index
                .map(u32::try_from)
                .transpose()
                .map_err(|_| hierarchy_limit("source mesh index exceeds u32"))?,
            local_transform: source.local_transform,
            model_transform: model_transforms[source_node_index],
        });
    }
    if referenced_meshes.is_empty() && !allow_animated_features {
        return Err(ConversionError::one(
            "conversion.invalidGeometry",
            "source.scene",
            "default scene contains no mesh instances",
        ));
    }
    Ok((nodes, referenced_meshes))
}

fn traverse_root(
    root: usize,
    source_nodes: &[SourceNode],
    states: &mut [VisitState],
    parents: &mut [Option<usize>],
    model_transforms: &mut [[f64; 16]],
    ordered_indices: &mut Vec<usize>,
) -> Result<(), ConversionError> {
    let mut stack = vec![(root, 0usize)];
    while !stack.is_empty() {
        let (node_index, child_index) = *stack.last().expect("checked non-empty stack");
        if child_index == source_nodes[node_index].child_node_indices.len() {
            states[node_index] = VisitState::Complete;
            stack.pop();
            continue;
        }
        stack.last_mut().expect("checked non-empty stack").1 += 1;
        let child = source_nodes[node_index].child_node_indices[child_index];
        if child >= source_nodes.len() {
            return Err(ConversionError::one(
                "conversion.invalidSceneHierarchy",
                format!("source.nodes[{node_index}].children[{child_index}]"),
                format!("child references missing node {child}"),
            ));
        }
        match states[child] {
            VisitState::Visiting => {
                return Err(ConversionError::one(
                    "conversion.invalidSceneHierarchy",
                    format!("source.nodes[{node_index}].children[{child_index}]"),
                    format!("node hierarchy contains a cycle through node {child}"),
                ));
            }
            VisitState::Complete => return Err(ambiguous_node(child)),
            VisitState::Unseen => {}
        }
        parents[child] = Some(node_index);
        model_transforms[child] = multiply_matrices(
            model_transforms[node_index],
            source_nodes[child].local_transform,
        );
        validate_affine_matrix(
            model_transforms[child],
            format!("source.nodes[{child}].transform"),
        )?;
        states[child] = VisitState::Visiting;
        ordered_indices.push(child);
        stack.push((child, 0));
    }
    Ok(())
}

fn import_referenced_meshes(
    document: &gltf::Document,
    blob: &[u8],
    referenced_meshes: &BTreeSet<usize>,
    allow_animated_features: bool,
    mode: &mut ImportMode,
) -> Result<(Vec<ImportedModelMesh>, Vec<ImportedMaterial>), ConversionError> {
    let material_count = u32::try_from(document.materials().count()).map_err(|_| {
        ConversionError::one(
            "conversion.resourceLimit",
            "source.materials",
            "material count exceeds u32",
        )
    })?;
    let mut total_vertices = 0usize;
    let mut total_indices = 0usize;
    let mut primitive_ordinal = 0u32;
    let mut meshes = Vec::new();
    let mut materials = BTreeMap::<u32, Option<String>>::new();

    for mesh in document.meshes() {
        let mesh_index = mesh.index();
        let primitive_count = mesh.primitives().count();
        if !referenced_meshes.contains(&mesh_index) {
            primitive_ordinal = primitive_ordinal
                .checked_add(
                    u32::try_from(primitive_count)
                        .map_err(|_| primitive_limit("document primitive count exceeds u32"))?,
                )
                .ok_or_else(|| primitive_limit("document primitive count overflowed"))?;
            continue;
        }
        if primitive_count == 0 {
            // A trusted import keeps the mesh, which draws nothing.
            mode.perceived(ConversionError::one(
                "conversion.invalidGeometry",
                format!("source.meshes[{mesh_index}]"),
                "referenced mesh contains no primitives",
            ))?;
        }
        let source_mesh_name = validate_imported_name(
            mesh.name(),
            format!("source.meshes[{mesh_index}].name"),
            mode,
        )?;
        let mut primitives = Vec::with_capacity(primitive_count);
        for primitive in mesh.primitives() {
            let imported = import_primitive(
                mesh_index,
                primitive,
                blob,
                material_count,
                primitive_ordinal,
                &mut total_vertices,
                &mut total_indices,
                &mut materials,
                allow_animated_features,
                mode,
            )?;
            primitive_ordinal = primitive_ordinal
                .checked_add(1)
                .ok_or_else(|| primitive_limit("document primitive count overflowed"))?;
            primitives.extend(imported);
        }
        meshes.push(ImportedModelMesh {
            source_mesh_index: u32::try_from(mesh_index)
                .map_err(|_| primitive_limit("source mesh index exceeds u32"))?,
            source_mesh_name,
            primitives,
        });
    }
    // A skeleton with clips and no geometry (an animation clip pack) has no
    // materials either.
    if materials.is_empty() && !(allow_animated_features && meshes.is_empty()) {
        // Every imported primitive has a material slot, so a trusted import
        // without one has no primitive and is measured as having none.
        mode.perceived(ConversionError::one(
            "conversion.resourceLimit",
            "source.materials",
            "selected scene must contain a material",
        ))?;
    }
    Ok((
        meshes,
        materials
            .into_iter()
            .map(
                |(source_material_slot, source_material_name)| ImportedMaterial {
                    source_material_slot,
                    source_material_name,
                },
            )
            .collect(),
    ))
}

/// A primitive; `None` when a trusted import leaves out one it cannot draw
/// as a triangle list.
#[allow(clippy::too_many_arguments)]
fn import_primitive(
    mesh_index: usize,
    primitive: gltf::Primitive<'_>,
    blob: &[u8],
    material_count: u32,
    primitive_ordinal: u32,
    total_vertices: &mut usize,
    total_indices: &mut usize,
    materials: &mut BTreeMap<u32, Option<String>>,
    allow_animated_features: bool,
    mode: &mut ImportMode,
) -> Result<Option<ImportedModelPrimitive>, ConversionError> {
    let primitive_index = primitive.index();
    let primitive_path = format!("source.meshes[{mesh_index}].primitives[{primitive_index}]");
    if primitive.mode() != Mode::Triangles {
        mode.perceived(ConversionError::one(
            "conversion.unsupportedPrimitive",
            format!("{primitive_path}.mode"),
            "primitive mode must be TRIANGLES",
        ))?;
        return Ok(None);
    }
    if !allow_animated_features && primitive.morph_targets().next().is_some() {
        return Err(ConversionError::one(
            "conversion.unsupportedFeature",
            format!("{primitive_path}.targets"),
            "morph targets belong to animated import",
        ));
    }
    let reader = primitive.reader(|buffer| match buffer.source() {
        BufferSource::Bin => Some(blob),
        BufferSource::Uri(_) => None,
    });
    let Some(positions) = reader.read_positions() else {
        mode.perceived(ConversionError::one(
            "conversion.invalidGeometry",
            format!("{primitive_path}.attributes.POSITION"),
            "primitive is missing POSITION data",
        ))?;
        return Ok(None);
    };
    let positions = positions
        .map(|position| position.map(f64::from))
        .collect::<Vec<_>>();
    let positions_error = || {
        ConversionError::one(
            "conversion.invalidGeometry",
            format!("{primitive_path}.attributes.POSITION"),
            "POSITION must contain finite vertices",
        )
    };
    if positions.is_empty() {
        mode.perceived(positions_error())?;
        return Ok(None);
    }
    if mode.checks_each_value()
        && positions
            .iter()
            .flatten()
            .any(|component| !component.is_finite())
    {
        return Err(positions_error());
    }
    ensure_total_limit(
        *total_vertices,
        positions.len(),
        MAX_SOURCE_STREAM_COUNT,
        "source.positions",
    )?;
    *total_vertices += positions.len();

    let indices = match reader.read_indices() {
        Some(indices) => indices.into_u32().collect::<Vec<_>>(),
        None => {
            // A trusted import draws the vertices in order, as glTF does.
            mode.perceived(ConversionError::one(
                "conversion.unsupportedPrimitive",
                format!("{primitive_path}.indices"),
                "primitive must provide an explicit index accessor",
            ))?;
            (0..positions.len() as u32).collect()
        }
    };
    let indices_error = || {
        ConversionError::one(
            "conversion.invalidGeometry",
            format!("{primitive_path}.indices"),
            "indices are not a valid triangle list for this primitive",
        )
    };
    // An index past the vertices is read out of range: refused on every
    // import. A trusted import draws no triangle from trailing indices.
    if indices
        .iter()
        .any(|index| *index as usize >= positions.len())
    {
        return Err(indices_error());
    }
    if indices.is_empty() || !indices.len().is_multiple_of(3) {
        mode.perceived(indices_error())?;
    }
    ensure_total_limit(
        *total_indices,
        indices.len(),
        MAX_SOURCE_STREAM_COUNT,
        "source.indices",
    )?;
    *total_indices += indices.len();

    let texture_set_indices = primitive
        .attributes()
        .filter_map(|(semantic, _)| match semantic {
            Semantic::TexCoords(set_index) => Some(set_index),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let mut texture_coordinates = Vec::with_capacity(texture_set_indices.len());
    for source_set_index in texture_set_indices {
        let mut coordinates = reader
            .read_tex_coords(source_set_index)
            .expect("attribute enumeration found TEXCOORD set")
            .into_f32()
            .map(|coordinate| coordinate.map(f64::from))
            .collect::<Vec<_>>();
        let coordinates_error = || {
            ConversionError::one(
                "conversion.invalidGeometry",
                format!("{primitive_path}.attributes.TEXCOORD_{source_set_index}"),
                "TEXCOORD must contain one finite value per POSITION",
            )
        };
        if coordinates.len() != positions.len() {
            // A trusted import keeps one coordinate per vertex.
            mode.perceived(coordinates_error())?;
            coordinates.resize(positions.len(), [0.0; 2]);
        }
        if mode.checks_each_value()
            && coordinates
                .iter()
                .flatten()
                .any(|component| !component.is_finite())
        {
            return Err(coordinates_error());
        }
        texture_coordinates.push(ImportedTextureCoordinates {
            source_set_index,
            coordinates,
        });
    }

    let material = primitive.material();
    let source_material_slot = match material.index() {
        Some(index) => u32::try_from(index).map_err(|_| {
            ConversionError::one(
                "conversion.resourceLimit",
                format!("{primitive_path}.material"),
                "source material index exceeds u32",
            )
        })?,
        None => material_count
            .checked_add(primitive_ordinal)
            .ok_or_else(|| {
                ConversionError::one(
                    "conversion.resourceLimit",
                    format!("{primitive_path}.material"),
                    "synthetic default material slot overflowed",
                )
            })?,
    };
    let source_material_name = match material.index() {
        Some(index) => validate_imported_name(
            material.name(),
            format!("source.materials[{index}].name"),
            mode,
        )?
        .or_else(|| Some(format!("gltf-material/{index}"))),
        None => None,
    };
    materials
        .entry(source_material_slot)
        .or_insert(source_material_name);

    Ok(Some(ImportedModelPrimitive {
        source_primitive_index: u32::try_from(primitive_index)
            .map_err(|_| primitive_limit("source primitive index exceeds u32"))?,
        source_material_slot,
        positions,
        texture_coordinates,
        indices,
    }))
}

fn hierarchy_limit(message: &str) -> ConversionError {
    ConversionError::one(
        "conversion.resourceLimit",
        "source.nodes",
        message.to_owned(),
    )
}

fn primitive_limit(message: &str) -> ConversionError {
    ConversionError::one(
        "conversion.resourceLimit",
        "source.meshes",
        message.to_owned(),
    )
}

fn ambiguous_node(node_index: usize) -> ConversionError {
    ConversionError::one(
        "conversion.ambiguousSceneNode",
        format!("source.nodes[{node_index}]"),
        "selected scene references one node from more than one parent or root",
    )
}
