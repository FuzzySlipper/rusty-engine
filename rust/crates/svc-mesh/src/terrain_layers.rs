//! Per-vertex terrain layer weights for reconstructed voxel surfaces.
//!
//! A terrain layer set maps material slots to up to 32 layers; several
//! slots may share a layer, so physically distinct materials (grass and the
//! dirt under it) draw as one texture. Each reconstructed vertex gets one
//! weight per layer: the share, under a tent filter `transition_cells` voxels
//! wide around the vertex, of the solid voxels of the slots mapped to that
//! layer. Weights come from absolute voxel positions and the same voxels on
//! both sides of a chunk seam, so neighbouring chunks give a shared vertex
//! the same weights, and a world-origin rebase changes none. They only colour
//! the surface: geometry, material slots and collision are unchanged.
//!
//! A chunk draws at most [`CHUNK_TERRAIN_LAYERS`] of them, its palette: the
//! layers its vertices weigh ([`narrow`]). Its vertices carry one unorm8
//! weight per palette layer, and the shader draws the four heaviest at each
//! pixel.

use core_space::{ChunkCoord, LocalVoxelCoord, VoxelCoord, VoxelGridSpec};
use svc_spatial::VoxelWorld;

use crate::MeshError;

/// The most layers one set blends.
pub const MAX_TERRAIN_LAYERS: usize = 32;
/// The most layers one chunk's vertices weigh, its palette: a mesh carries
/// this many unorm8 weights per vertex.
pub const CHUNK_TERRAIN_LAYERS: usize = 16;
/// The most material slots one set maps onto its layers, twice the layers.
/// Weights are per layer, so slots cost no vertex or shader space; meshing
/// looks each voxel's slot up in the set, so the set stays short.
pub const MAX_TERRAIN_LAYER_SLOTS: usize = 64;
/// The widest transition, in voxels on each side of a vertex.
pub const MAX_TERRAIN_TRANSITION_CELLS: u8 = 4;

const NO_LAYER: u8 = u8::MAX;

/// The material slots a terrain layer material blends, the layer each draws
/// as, and how far a transition reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainLayers {
    slots: Vec<u16>,
    layers: Vec<u8>,
    transition_cells: u8,
}

impl TerrainLayers {
    /// One to [`MAX_TERRAIN_LAYERS`] distinct slots, in layer order, and a
    /// transition of 1 to [`MAX_TERRAIN_TRANSITION_CELLS`] voxels. A
    /// transition of 1 blends across the one voxel between two materials;
    /// wider ones blend further.
    pub fn new(slots: Vec<u16>, transition_cells: u8) -> Result<Self, MeshError> {
        if slots.len() > MAX_TERRAIN_LAYERS {
            return Err(MeshError::InvalidTerrainLayers);
        }
        let layers = (0..slots.len() as u8).collect();
        Self::mapped(slots, layers, transition_cells)
    }

    /// One to [`MAX_TERRAIN_LAYER_SLOTS`] distinct slots, each drawn as the
    /// layer (below [`MAX_TERRAIN_LAYERS`]) at the same index of `layers`.
    pub fn mapped(
        slots: Vec<u16>,
        layers: Vec<u8>,
        transition_cells: u8,
    ) -> Result<Self, MeshError> {
        let distinct = slots
            .iter()
            .enumerate()
            .all(|(index, slot)| !slots[..index].contains(slot));
        if slots.is_empty()
            || slots.len() > MAX_TERRAIN_LAYER_SLOTS
            || layers.len() != slots.len()
            || layers
                .iter()
                .any(|layer| usize::from(*layer) >= MAX_TERRAIN_LAYERS)
            || !distinct
            || !(1..=MAX_TERRAIN_TRANSITION_CELLS).contains(&transition_cells)
        {
            return Err(MeshError::InvalidTerrainLayers);
        }
        Ok(Self {
            slots,
            layers,
            transition_cells,
        })
    }

    pub fn slots(&self) -> &[u16] {
        &self.slots
    }

    /// The layer of each of [`Self::slots`].
    pub fn layers(&self) -> &[u8] {
        &self.layers
    }

    pub const fn transition_cells(&self) -> u8 {
        self.transition_cells
    }

    /// The weights meshing keeps per vertex until [`narrow`]: one per
    /// layer, and at least [`CHUNK_TERRAIN_LAYERS`].
    pub(crate) fn width(&self) -> usize {
        let count = self
            .layers
            .iter()
            .max()
            .map_or(0, |layer| usize::from(*layer) + 1);
        count.max(CHUNK_TERRAIN_LAYERS)
    }

    fn layer(&self, slot: u16) -> Option<u8> {
        self.slots
            .iter()
            .position(|candidate| *candidate == slot)
            .map(|index| self.layers[index])
    }

    /// All weight on `slot`'s layer: a vertex with no layer voxel in reach,
    /// or a cube face. A slot outside the set reads layer 0, or past
    /// [`CHUNK_TERRAIN_LAYERS`] layers no weight, so it widens no palette,
    /// and then [`narrow`] gives it the palette's first.
    pub(crate) fn one_hot(&self, slot: u16) -> [f32; MAX_TERRAIN_LAYERS] {
        let Some(layer) = self.layer(slot) else {
            return self.outside();
        };
        let mut weights = [0.0; MAX_TERRAIN_LAYERS];
        weights[usize::from(layer)] = 1.0;
        weights
    }

    /// The weights of a vertex outside the set ([`Self::one_hot`]).
    pub(crate) fn outside(&self) -> [f32; MAX_TERRAIN_LAYERS] {
        let mut weights = [0.0; MAX_TERRAIN_LAYERS];
        if self.width() == CHUNK_TERRAIN_LAYERS {
            weights[0] = 1.0;
        }
        weights
    }
}

/// The layer of every voxel around one chunk, as far as its vertices' tents
/// reach.
pub(crate) struct LayerField<'a> {
    layers: &'a TerrainLayers,
    low: [i64; 3],
    dims: [usize; 3],
    cells: Vec<u8>,
}

impl<'a> LayerField<'a> {
    /// The field for a chunk at `origin` of `size` voxels. Reconstructed
    /// vertices lie within one voxel of the chunk, so it spans the chunk, one
    /// voxel and the transition reach on each side. Absent chunks read as
    /// empty, as they do for the surface.
    pub(crate) fn around_chunk(
        world: &VoxelWorld,
        spec: &VoxelGridSpec,
        layers: &'a TerrainLayers,
        origin: [i64; 3],
        size: [i64; 3],
    ) -> Self {
        let reach = i64::from(layers.transition_cells) + 1;
        let low = origin.map(|value| value - reach);
        let dims: [usize; 3] = std::array::from_fn(|axis| (size[axis] + 2 * reach + 1) as usize);
        let mut cells = vec![NO_LAYER; dims[0] * dims[1] * dims[2]];
        let high: [i64; 3] = std::array::from_fn(|axis| low[axis] + dims[axis] as i64 - 1);
        let first = spec.voxel_to_chunk(VoxelCoord::new(low[0], low[1], low[2]));
        let last = spec.voxel_to_chunk(VoxelCoord::new(high[0], high[1], high[2]));
        let extent = spec.chunk_dims().to_array().map(i64::from);
        for cz in first.z..=last.z {
            for cy in first.y..=last.y {
                for cx in first.x..=last.x {
                    let coord = ChunkCoord::new(cx, cy, cz);
                    let Some(chunk) = world.get(coord) else {
                        continue;
                    };
                    let chunk_origin = spec.chunk_origin_voxel(coord).to_array();
                    let from: [i64; 3] =
                        std::array::from_fn(|axis| low[axis].max(chunk_origin[axis]));
                    let to: [i64; 3] = std::array::from_fn(|axis| {
                        high[axis].min(chunk_origin[axis] + extent[axis] - 1)
                    });
                    for z in from[2]..=to[2] {
                        for y in from[1]..=to[1] {
                            for x in from[0]..=to[0] {
                                let local = LocalVoxelCoord::new(
                                    (x - chunk_origin[0]) as u32,
                                    (y - chunk_origin[1]) as u32,
                                    (z - chunk_origin[2]) as u32,
                                );
                                let layer = chunk
                                    .get(local)
                                    .and_then(|value| value.material())
                                    .and_then(|material| layers.layer(material.raw()));
                                if let Some(layer) = layer {
                                    let index = ((z - low[2]) as usize * dims[1]
                                        + (y - low[1]) as usize)
                                        * dims[0]
                                        + (x - low[0]) as usize;
                                    cells[index] = layer;
                                }
                            }
                        }
                    }
                }
            }
        }
        Self {
            layers,
            low,
            dims,
            cells,
        }
    }

    /// The weights meshing keeps per vertex ([`TerrainLayers::width`]).
    pub(crate) fn width(&self) -> usize {
        self.layers.width()
    }

    /// The weights at `point`, or all on `slot`'s layer with no layer voxel
    /// in reach.
    pub(crate) fn weights_or_slot(&self, point: [f64; 3], slot: u16) -> [f32; MAX_TERRAIN_LAYERS] {
        self.weights(point)
            .unwrap_or_else(|| self.layers.one_hot(slot))
    }

    /// The layer weights at `point` in lattice units (voxel `c`'s centre at
    /// `c + 0.5`), summing to 1, or `None` with no layer voxel in reach.
    pub(crate) fn weights(&self, point: [f64; 3]) -> Option<[f32; MAX_TERRAIN_LAYERS]> {
        let radius = f64::from(self.layers.transition_cells);
        let range = |axis: usize| {
            let first = ((point[axis] - 0.5 - radius).ceil() as i64).max(self.low[axis]);
            let last = ((point[axis] - 0.5 + radius).floor() as i64)
                .min(self.low[axis] + self.dims[axis] as i64 - 1);
            first..=last
        };
        let tent =
            |axis: usize, sample: i64| 1.0 - (point[axis] - 0.5 - sample as f64).abs() / radius;
        let mut sums = [0.0_f64; MAX_TERRAIN_LAYERS];
        for z in range(2) {
            let wz = tent(2, z);
            if wz <= 0.0 {
                continue;
            }
            for y in range(1) {
                let wy = wz * tent(1, y);
                if wy <= 0.0 {
                    continue;
                }
                let row = ((z - self.low[2]) as usize * self.dims[1] + (y - self.low[1]) as usize)
                    * self.dims[0];
                for x in range(0) {
                    let layer = self.cells[row + (x - self.low[0]) as usize];
                    let weight = wy * tent(0, x);
                    if layer != NO_LAYER && weight > 0.0 {
                        sums[layer as usize] += weight;
                    }
                }
            }
        }
        let total: f64 = sums.iter().sum();
        (total > 0.0).then(|| sums.map(|sum| (sum / total) as f32))
    }
}

/// Narrows `weights`, [`TerrainLayers::width`] per vertex, to
/// [`CHUNK_TERRAIN_LAYERS`] unorm8 weights per vertex and the palette they
/// stand for: the layers any vertex weighs, in layer order. Neighbouring
/// chunks weigh a seam vertex alike, so both palettes hold its layers and it
/// blends alike in both. Past [`CHUNK_TERRAIN_LAYERS`] layers in one chunk
/// the most weighed draw, and a vertex's share of the others goes to them;
/// a vertex weighing none of them (a slot outside the set) takes the first.
pub(crate) fn narrow(layers: &TerrainLayers, weights: Vec<f32>) -> (Vec<u8>, Vec<u8>) {
    narrow_wide(layers.width(), &weights)
}

/// [`narrow`] for `width` weights per vertex in layer order.
pub(crate) fn narrow_wide(width: usize, weights: &[f32]) -> (Vec<u8>, Vec<u8>) {
    let mut totals = [0.0_f64; MAX_TERRAIN_LAYERS];
    let mut add = |vertex: &[f32]| {
        for (total, weight) in totals.iter_mut().zip(vertex) {
            *total += f64::from(*weight);
        }
    };
    if width == MAX_TERRAIN_LAYERS {
        // A width the compiler knows: a terrain tile's, on a call.
        for vertex in weights.as_chunks::<MAX_TERRAIN_LAYERS>().0 {
            add(vertex);
        }
    } else {
        weights.chunks_exact(width).for_each(add);
    }
    let mut palette: Vec<u8> = (0..width as u8)
        .filter(|layer| totals[usize::from(*layer)] > 0.0)
        .collect();
    if palette.len() > CHUNK_TERRAIN_LAYERS {
        palette.sort_by(|a, b| totals[usize::from(*b)].total_cmp(&totals[usize::from(*a)]));
        palette.truncate(CHUNK_TERRAIN_LAYERS);
        palette.sort_unstable();
    }
    if palette.is_empty() {
        palette.push(0);
    }
    (narrow_to(&palette, width, weights), palette)
}

/// `weights`, `width` per vertex in layer order, as each vertex's unorm8
/// shares of the layers in `palette`.
pub(crate) fn narrow_to(palette: &[u8], width: usize, weights: &[f32]) -> Vec<u8> {
    let mut narrowed = vec![0; weights.len() / width * CHUNK_TERRAIN_LAYERS];
    let vertices = narrowed.as_chunks_mut::<CHUNK_TERRAIN_LAYERS>().0;
    for (kept, vertex) in vertices.iter_mut().zip(weights.chunks_exact(width)) {
        let of = |layer: &u8| vertex[usize::from(*layer)];
        let total: f32 = palette.iter().map(of).sum();
        if total > 0.0 {
            for (kept, layer) in kept.iter_mut().zip(palette) {
                *kept = unorm8(of(layer) / total);
            }
        } else {
            kept[0] = 255;
        }
    }
    narrowed
}

/// A weight of 0 to 1 as unorm8.
pub(crate) fn unorm8(weight: f32) -> u8 {
    // Not `round`, which is a call for each of a terrain tile's thousands.
    (weight.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}
