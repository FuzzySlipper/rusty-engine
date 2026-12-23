//! Heightfield tiles as triangles (#12193): a tile's payload carries its
//! samples (`render_model::HeightfieldPayload`), which this expands to the
//! streams any other mesh uploads. It serves what reads terrain as triangles:
//! the mesh path (an adapter or a setting without terrain pages), a
//! wireframe, an export.

use std::borrow::Cow;

use render_model::{
    HeightfieldPayload, MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
    MeshGroupDescriptor, MeshMorph, MeshPayloadDescriptor, MeshPayloadSource,
    LAYER_WEIGHTS_PER_VERTEX,
};
use svc_heightfield::{Coarser, Heights, Page};

/// A heightfield payload's samples as `svc_heightfield` reads them.
pub(crate) fn page<'a>(
    payload: &'a MeshPayloadDescriptor,
    page: &'a HeightfieldPayload,
) -> Page<'a> {
    let cell = f64::from(page.cell_size);
    let grid = |cells: u32, cell: f64, values: &'a [f32]| Heights {
        cells: cells as usize,
        cell,
        values,
    };
    Page {
        ground: grid(page.cells, cell, &page.heights),
        skirt: page.skirt,
        colors: page.colors.as_deref(),
        layer_weights: payload
            .layer_weights
            .as_deref()
            .map(|weights| (weights, LAYER_WEIGHTS_PER_VERTEX)),
        materials: page.materials.as_deref(),
        water: page
            .water_heights
            .as_deref()
            .map(|water| grid(page.cells, cell, water)),
        water_data: payload.product_data.as_deref(),
        coarser: page.coarser.as_ref().map(|coarser| {
            let cell = cell * f64::from(coarser.ratio);
            Coarser {
                ratio: coarser.ratio,
                offset: coarser.offset,
                heights: grid(coarser.cells, cell, &coarser.heights),
                water: coarser
                    .water_heights
                    .as_deref()
                    .map(|water| grid(coarser.cells, cell, water)),
            }
        }),
    }
}

/// `payload` as triangles: itself, unless it holds a heightfield tile's
/// samples.
pub fn expanded(payload: &MeshPayloadDescriptor) -> Cow<'_, MeshPayloadDescriptor> {
    let MeshPayloadSource::Heightfield(source) = &payload.source else {
        return Cow::Borrowed(payload);
    };
    let page = page(payload, source);
    let origin = payload.texture_space.map_or([0.0; 2], |space| {
        [f64::from(space.origin[0]), f64::from(space.origin[2])]
    });
    let range = source
        .coarser
        .as_ref()
        .map(|coarser| (coarser.start, coarser.end));
    let morph = |targets: Option<Vec<f32>>| {
        targets.zip(range).map(|(targets, (start, end))| MeshMorph {
            targets,
            start,
            end,
        })
    };
    let mut out = MeshPayloadDescriptor {
        layer_weights: None,
        product_data: None,
        ..payload.clone()
    };
    let (positions, normals, uvs, colors, indices);
    if source.water {
        let water = svc_heightfield::water_mesh(&page, origin).unwrap_or_default();
        out.groups = vec![MeshGroupDescriptor {
            material_slot: 0,
            start: 0,
            count: water.indices.len() as u32,
        }];
        out.bounds = MeshBoundsDescriptor {
            min: water.min,
            max: water.max,
        };
        out.morph = morph(water.morph);
        out.product_data = water.data.map(Into::into);
        out.water_bed = Some(water.bed.into());
        (positions, normals, uvs) = (water.positions, water.normals, water.uvs);
        (colors, indices) = (None, water.indices);
    } else {
        let mesh = svc_heightfield::mesh(&page, origin).unwrap_or_default();
        out.groups = mesh
            .groups
            .iter()
            .map(|(material, start, count)| MeshGroupDescriptor {
                material_slot: *material as u16,
                start: *start,
                count: *count,
            })
            .collect();
        out.bounds = MeshBoundsDescriptor {
            min: mesh.min,
            max: mesh.max,
        };
        out.morph = morph(mesh.morph);
        out.layer_weights = payload
            .layer_weights
            .is_some()
            .then(|| mesh.layer_weights.into());
        (positions, normals, uvs) = (mesh.positions, mesh.normals, mesh.uvs);
        (colors, indices) = (mesh.colors, mesh.indices);
    }
    out.layout.vertex_count = (positions.len() / 3) as u32;
    out.layout.index_count = indices.len() as u32;
    out.layout.attributes = [
        (MeshAttributeName::Position, 3),
        (MeshAttributeName::Normal, 3),
        (MeshAttributeName::Uv, 2),
    ]
    .into_iter()
    .chain(colors.is_some().then_some((MeshAttributeName::Color, 4)))
    .map(|(name, components)| MeshAttribute {
        name,
        components,
        kind: MeshAttributeKind::F32,
    })
    .collect();
    out.source = MeshPayloadSource::Inline {
        positions: positions.into(),
        normals: normals.into(),
        uvs: Some(uvs.into()),
        colors: colors.map(Into::into),
        indices: indices.into(),
    };
    Cow::Owned(out)
}

/// A heightfield payload's triangles for what reads positions alone, with the
/// index range of each of its groups' materials.
pub(crate) fn triangles(
    payload: &MeshPayloadDescriptor,
) -> (Vec<glam::Vec3>, Vec<u32>, Vec<(u32, u32)>) {
    let expanded = expanded(payload);
    let MeshPayloadSource::Inline {
        positions, indices, ..
    } = &expanded.source
    else {
        return Default::default();
    };
    let owned = payload
        .groups
        .iter()
        .map(|group| {
            expanded
                .groups
                .iter()
                .find(|drawn| drawn.material_slot == group.material_slot)
                .map_or((0, 0), |drawn| (drawn.start, drawn.count))
        })
        .collect();
    let positions = positions.as_chunks::<3>().0;
    (
        positions.iter().map(|p| glam::Vec3::from(*p)).collect(),
        indices.to_vec(),
        owned,
    )
}
