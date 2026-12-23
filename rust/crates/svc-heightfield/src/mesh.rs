//! A page expanded to vertex and index streams: the CPU mesh path, and what
//! reads terrain as triangles (rays, probes, wireframes).

use std::collections::BTreeMap;

use crate::{triangles, Page};

/// A meshed tile in its own coordinates (its first vertex at the origin).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TileMesh {
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    /// Each vertex's x and z past `uv_origin`.
    pub uvs: Vec<f32>,
    /// Linear RGBA colours, a tint.
    pub colors: Option<Vec<f32>>,
    /// The page's layer weights, for skirts too; empty without.
    pub layer_weights: Vec<u8>,
    pub indices: Vec<u32>,
    /// (material index, first index, index count), by material.
    pub groups: Vec<(u32, u32, u32)>,
    /// Each vertex's height change and target normal x and z, for a ring
    /// with a coarser one.
    pub morph: Option<Vec<f32>>,
    /// Bounds of every vertex and its target.
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// A tile's water: the ground's grid over its wet cells, split by the
/// ground's diagonals so water and ground are linear on the same triangles,
/// without skirts. It morphs over the ground's range onto the coarser ring's
/// water.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TileWater {
    pub positions: Vec<f32>,
    /// From the water heights.
    pub normals: Vec<f32>,
    /// As the ground's.
    pub uvs: Vec<f32>,
    /// Per vertex the bed depth (water over the drawn ground) and its change
    /// by the morph's end, as the water and the ground both morph.
    pub bed: Vec<f32>,
    /// Four values per vertex for the material's shade stage.
    pub data: Option<Vec<f32>>,
    pub indices: Vec<u32>,
    /// Each vertex's height change and target normal x and z, for a ring
    /// with a coarser one.
    pub morph: Option<Vec<f32>>,
    /// Bounds of every vertex and its target.
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// The ground a page draws, unmorphed, its uvs the vertices' x and z past
/// `uv_origin`. None where nothing in it is sampled.
pub fn mesh(page: &Page, uv_origin: [f64; 2]) -> Option<TileMesh> {
    let cells = page.cells();
    let side = page.side();
    let cell = page.ground.cell;
    let mut grid = vec![-1_i32; side * side];
    let mut positions = Vec::with_capacity(side * side * 3);
    let mut normals = Vec::with_capacity(side * side * 3);
    let mut uvs = Vec::with_capacity(side * side * 2);
    let mut colors = page.colors.map(|_| Vec::with_capacity(side * side * 4));
    let mut layer_weights = Vec::new();
    let mut materials = Vec::with_capacity(side * side);
    let mut morph = page.coarser.map(|_| Vec::with_capacity(side * side * 3));
    for j in 0..side {
        for i in 0..side {
            let height = page.ground.height(i, j);
            if crate::is_hole(height) {
                continue;
            }
            let at = j * side + i;
            grid[at] = (positions.len() / 3) as i32;
            let (x, z) = (i as f64 * cell, j as f64 * cell);
            positions.extend_from_slice(&[x as f32, height, z as f32]);
            normals.extend_from_slice(&page.ground.normal(i, j));
            uvs.extend_from_slice(&[(uv_origin[0] + x) as f32, (uv_origin[1] + z) as f32]);
            if let (Some(colors), Some(stream)) = (colors.as_mut(), page.colors) {
                colors.extend_from_slice(&stream[at * 4..at * 4 + 4]);
            }
            if let Some((stream, width)) = page.layer_weights {
                layer_weights.extend_from_slice(&stream[at * width..][..width]);
            }
            materials.push(page.material(i, j));
            if let Some(morph) = morph.as_mut() {
                let (rise, normal) = page.target(i, j);
                morph.extend_from_slice(&[rise, normal[0], normal[2]]);
            }
        }
    }
    let mut by_material: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for j in 0..cells {
        for i in 0..cells {
            let corners =
                [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(di, dj)| grid[(j + dj) * side + i + di]);
            if corners.into_iter().any(|corner| corner < 0) {
                continue;
            }
            for triangle in triangles(corners, page.ground.falling(i, j)) {
                let material = triangle_material(triangle.map(|vertex| materials[vertex as usize]));
                by_material
                    .entry(material)
                    .or_default()
                    .extend(triangle.map(|vertex| vertex as u32));
            }
        }
    }
    if by_material.is_empty() {
        return None;
    }
    // A skirt hangs below each edge, facing out, drawn as its top's material.
    // (first vertex, step along the edge, wound the other way)
    #[allow(clippy::type_complexity)]
    let edges: [((usize, usize), (usize, usize), bool); 4] = [
        ((0, 0), (1, 0), false),
        ((cells, 0), (0, 1), false),
        ((0, cells), (1, 0), true),
        ((0, 0), (0, 1), true),
    ];
    for ((x0, z0), (dx, dz), flip) in edges {
        for step in 0..cells {
            let (i, j) = (x0 + step * dx, z0 + step * dz);
            let (a, b) = (grid[j * side + i], grid[(j + dz) * side + i + dx]);
            if a < 0 || b < 0 {
                continue;
            }
            let start = (positions.len() / 3) as u32;
            for top in [a as usize, b as usize] {
                positions.extend_from_slice(&[
                    positions[top * 3],
                    positions[top * 3 + 1] - page.skirt,
                    positions[top * 3 + 2],
                ]);
                normals.extend_from_within(top * 3..top * 3 + 3);
                uvs.extend_from_within(top * 2..top * 2 + 2);
                if let Some(colors) = colors.as_mut() {
                    colors.extend_from_within(top * 4..top * 4 + 4);
                }
                if let Some(morph) = morph.as_mut() {
                    morph.extend_from_within(top * 3..top * 3 + 3);
                }
                if let Some((_, width)) = page.layer_weights {
                    layer_weights.extend_from_within(top * width..(top + 1) * width);
                }
            }
            let (a, b) = (a as u32, b as u32);
            let quad = if flip {
                [b, a, start + 1, start + 1, a, start]
            } else {
                [a, b, start, start, b, start + 1]
            };
            by_material
                .entry(materials[a as usize])
                .or_default()
                .extend(quad);
        }
    }
    let mut indices = Vec::new();
    let mut groups = Vec::new();
    for (material, triangles) in by_material {
        groups.push((material, indices.len() as u32, triangles.len() as u32));
        indices.extend(triangles);
    }
    let (min, max) = bounds(&positions, morph.as_deref());
    Some(TileMesh {
        positions,
        normals,
        uvs,
        colors,
        layer_weights,
        indices,
        groups,
        morph,
        min,
        max,
    })
}

/// The bounds of every vertex and its target.
fn bounds(positions: &[f32], morph: Option<&[f32]>) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for (index, point) in positions.as_chunks::<3>().0.iter().enumerate() {
        let rise = morph.map_or(0.0, |morph| morph[index * 3]);
        for axis in 0..3 {
            min[axis] = min[axis].min(point[axis]);
            max[axis] = max[axis].max(point[axis]);
        }
        min[1] = min[1].min(point[1] + rise);
        max[1] = max[1].max(point[1] + rise);
    }
    (min, max)
}

/// The water over a page's ground. None where no cell draws water.
pub fn water_mesh(page: &Page, uv_origin: [f64; 2]) -> Option<TileWater> {
    let levels = page.water?;
    let cells = page.cells();
    let side = page.side();
    let cell = page.ground.cell;
    let mut indices = Vec::new();
    let mut grid = vec![u32::MAX; side * side];
    let mut count = 0_u32;
    for j in 0..cells {
        for i in 0..cells {
            if !page.wet(i, j) {
                continue;
            }
            let corners = [(i, j), (i + 1, j), (i, j + 1), (i + 1, j + 1)].map(|(x, z)| {
                let index = &mut grid[z * side + x];
                if *index == u32::MAX {
                    *index = count;
                    count += 1;
                }
                *index
            });
            // The ground's diagonal, so the bed depth is linear on each
            // triangle and its zero is where the drawn ground meets it.
            indices.extend(
                triangles(corners, page.ground.falling(i, j))
                    .into_iter()
                    .flatten(),
            );
        }
    }
    if indices.is_empty() {
        return None;
    }
    let vertices = count as usize;
    let mut water = TileWater {
        positions: vec![0.0; vertices * 3],
        normals: vec![0.0; vertices * 3],
        uvs: vec![0.0; vertices * 2],
        bed: vec![0.0; vertices * 2],
        data: page.water_data.map(|_| vec![0.0; vertices * 4]),
        indices,
        morph: page.coarser.map(|_| vec![0.0; vertices * 3]),
        ..TileWater::default()
    };
    for j in 0..side {
        for i in 0..side {
            let at = j * side + i;
            if grid[at] == u32::MAX {
                continue;
            }
            let v = grid[at] as usize;
            let (x, z) = (i as f64 * cell, j as f64 * cell);
            let level = levels.height(i, j);
            water.positions[v * 3..v * 3 + 3].copy_from_slice(&[x as f32, level, z as f32]);
            water.normals[v * 3..v * 3 + 3].copy_from_slice(&levels.normal(i, j));
            water.uvs[v * 2..v * 2 + 2]
                .copy_from_slice(&[(uv_origin[0] + x) as f32, (uv_origin[1] + z) as f32]);
            // How far the water, and the ground under it, rise by the end.
            let mut rise = 0.0;
            let mut ground_rise = 0.0;
            if let Some(morph) = water.morph.as_mut() {
                let normal;
                (rise, normal) = page.water_target(i, j);
                ground_rise = page.target(i, j).0;
                morph[v * 3..v * 3 + 3].copy_from_slice(&[rise, normal[0], normal[2]]);
            }
            water.bed[v * 2..v * 2 + 2]
                .copy_from_slice(&[level - page.ground.height(i, j), rise - ground_rise]);
            if let (Some(data), Some(stream)) = (water.data.as_mut(), page.water_data) {
                data[v * 4..v * 4 + 4].copy_from_slice(&stream[at * 4..at * 4 + 4]);
            }
        }
    }
    (water.min, water.max) = bounds(&water.positions, water.morph.as_deref());
    Some(water)
}

/// A triangle's material: the one most of its corners have, else the
/// highest, so a product orders its materials by which wins a three-way
/// meeting.
pub fn triangle_material(corners: [u32; 3]) -> u32 {
    let [a, b, c] = corners;
    if a == b || a == c {
        a
    } else if b == c {
        b
    } else {
        a.max(b).max(c)
    }
}
