//! What an edit reaches: which voxels of each chunk own surface whose
//! geometry or shading a set of changed voxels can have changed.
//!
//! A cell reads its eight corner samples and the crossings on its edges, and
//! a quad reads the four cells around its edge, so a triangle can move only
//! when its owner lies within one voxel of a changed sample: this holds
//! beside an edit even where solidity did not change. Vertex occlusion reads
//! [`occlusion::REACH`] voxels out and terrain layer weights their transition
//! and one more, so shading reaches further than geometry.

use std::collections::BTreeMap;

use core_space::{ChunkCoord, VoxelCoord, VoxelGridSpec};

use crate::{occlusion, SurfaceMeshOptions};

/// What changed at one voxel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoxelChange {
    /// Its density, or a stored crossing on one of its edges.
    Density,
    /// Its material: it was solid and still is.
    Material,
    /// It became solid or empty.
    Solidity,
}

/// The owner's triangles can have moved or changed material.
const GEOMETRY: u8 = 1;
/// The owner's triangles can have changed at all, shading included.
const REACHED: u8 = 2;
/// The cell whose lowest sample is this voxel has a changed corner.
const CELL: u8 = 4;

/// The voxels of one chunk an edit reaches, in a box of them.
#[derive(Debug, Clone)]
pub struct ChunkReach {
    /// The box's first voxel, absolute, and its extent; within the chunk.
    pub(crate) min: [i64; 3],
    pub(crate) dims: [usize; 3],
    flags: Vec<u8>,
}

impl ChunkReach {
    /// How many voxels the box holding those reached has.
    pub fn box_voxels(&self) -> usize {
        self.flags.len()
    }

    fn at(&self, voxel: [i64; 3]) -> u8 {
        let mut index = 0;
        for axis in [2, 1, 0] {
            let at = voxel[axis] - self.min[axis];
            if at < 0 || at >= self.dims[axis] as i64 {
                return 0;
            }
            index = index * self.dims[axis] + at as usize;
        }
        self.flags[index]
    }

    /// Whether `voxel`'s triangles may have changed.
    pub(crate) fn reaches(&self, voxel: [i64; 3]) -> bool {
        self.at(voxel) & REACHED != 0
    }

    /// Whether a corner of the cell at `cell` changed.
    pub(crate) fn changes_cell(&self, cell: [i64; 3]) -> bool {
        self.at(cell) & CELL != 0
    }

    /// The voxels whose triangles may have moved or changed material.
    pub fn moved(&self) -> impl Iterator<Item = [i64; 3]> + '_ {
        self.voxels(GEOMETRY)
    }

    /// The voxels whose triangles may have changed.
    pub(crate) fn reached(&self) -> impl Iterator<Item = [i64; 3]> + '_ {
        self.voxels(REACHED)
    }

    fn voxels(&self, flag: u8) -> impl Iterator<Item = [i64; 3]> + '_ {
        let [width, height, _] = self.dims;
        self.flags
            .iter()
            .enumerate()
            .filter(move |(_, flags)| **flags & flag != 0)
            .map(move |(index, _)| {
                [
                    self.min[0] + (index % width) as i64,
                    self.min[1] + (index / width % height) as i64,
                    self.min[2] + (index / (width * height)) as i64,
                ]
            })
    }
}

/// How far from a change the triangles' owners can be, geometry at least.
fn reach_of(options: &SurfaceMeshOptions, change: VoxelChange) -> i64 {
    let layers = match (&options.terrain_layers, change) {
        (Some(layers), VoxelChange::Material | VoxelChange::Solidity) => {
            i64::from(layers.transition_cells()) + 1
        }
        _ => 1,
    };
    let occludes = match change {
        VoxelChange::Density => false,
        // Paint can make a voxel see-through.
        VoxelChange::Material => !options.non_occluding.is_empty(),
        VoxelChange::Solidity => true,
    };
    if occludes && options.vertex_occlusion > 0.0 {
        layers.max(occlusion::REACH)
    } else {
        layers
    }
}

/// A changed voxel and how far its change reaches.
type Seed = ([i64; 3], i64);

/// Which chunks `changes` reach, resident or not, and which of their voxels.
/// `changes` may name a voxel more than once.
pub fn reached_chunks(
    spec: &VoxelGridSpec,
    options: &SurfaceMeshOptions,
    changes: impl IntoIterator<Item = (VoxelCoord, VoxelChange)>,
) -> BTreeMap<ChunkCoord, ChunkReach> {
    let size = spec.chunk_dims().to_array().map(i64::from);
    let mut seeds = BTreeMap::<ChunkCoord, Vec<Seed>>::new();
    // Changes come in runs of one chunk.
    let mut run: Option<(ChunkCoord, Vec<Seed>)> = None;
    for (voxel, change) in changes {
        let reach = reach_of(options, change);
        let (owner, local) = spec.voxel_to_chunk_local(voxel);
        let at = [local.x, local.y, local.z].map(i64::from);
        let seed = (voxel.to_array(), reach);
        match &mut run {
            Some((chunk, seeds)) if *chunk == owner => seeds.push(seed),
            _ => {
                if let Some((chunk, run)) = run.replace((owner, vec![seed])) {
                    seeds.entry(chunk).or_default().extend(run);
                }
            }
        }
        // More than one chunk away where chunks are smaller than the reach.
        let low: [i64; 3] = std::array::from_fn(|axis| (at[axis] - reach).div_euclid(size[axis]));
        let high: [i64; 3] = std::array::from_fn(|axis| (at[axis] + reach).div_euclid(size[axis]));
        if low == [0; 3] && high == [0; 3] {
            continue;
        }
        for z in low[2]..=high[2] {
            for y in low[1]..=high[1] {
                for x in low[0]..=high[0] {
                    if [x, y, z] != [0; 3] {
                        seeds
                            .entry(ChunkCoord::new(owner.x + x, owner.y + y, owner.z + z))
                            .or_default()
                            .push(seed);
                    }
                }
            }
        }
    }
    if let Some((chunk, run)) = run {
        seeds.entry(chunk).or_default().extend(run);
    }
    seeds
        .into_iter()
        .map(|(chunk, seeds)| {
            let origin = spec.chunk_origin_voxel(chunk).to_array();
            (chunk, chunk_reach(origin, size, &seeds))
        })
        .collect()
}

fn chunk_reach(origin: [i64; 3], size: [i64; 3], seeds: &[Seed]) -> ChunkReach {
    let furthest = seeds.iter().map(|(_, reach)| *reach).max().unwrap_or(1);
    let mut low = [i64::MAX; 3];
    let mut high = [i64::MIN; 3];
    for (voxel, _) in seeds {
        for axis in 0..3 {
            low[axis] = low[axis].min(voxel[axis]);
            high[axis] = high[axis].max(voxel[axis]);
        }
    }
    let min: [i64; 3] = std::array::from_fn(|axis| (low[axis] - furthest).max(origin[axis]));
    let max: [i64; 3] =
        std::array::from_fn(|axis| (high[axis] + furthest).min(origin[axis] + size[axis] - 1));
    // The seeds and the box they reach.
    let from: [i64; 3] = std::array::from_fn(|axis| low[axis].min(min[axis]));
    let extent: [usize; 3] =
        std::array::from_fn(|axis| (high[axis].max(max[axis]) - from[axis] + 1) as usize);
    let spread = |reach: Option<i64>, back: i64, ahead: i64| {
        let mut grid = vec![false; extent[0] * extent[1] * extent[2]];
        for (voxel, own) in seeds {
            if reach.is_none_or(|reach| reach == *own) {
                let at: [usize; 3] =
                    std::array::from_fn(|axis| (voxel[axis] - from[axis]) as usize);
                grid[(at[2] * extent[1] + at[1]) * extent[0] + at[0]] = true;
            }
        }
        spread(&mut grid, extent, back as usize, ahead as usize);
        grid
    };
    let dims: [usize; 3] = std::array::from_fn(|axis| (max[axis] - min[axis] + 1).max(0) as usize);
    let mut flags = vec![0_u8; dims[0] * dims[1] * dims[2]];
    let mut keep = |grid: &[bool], flag: u8| {
        let offset: [usize; 3] = std::array::from_fn(|axis| (min[axis] - from[axis]) as usize);
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                let source = ((z + offset[2]) * extent[1] + y + offset[1]) * extent[0] + offset[0];
                let target = (z * dims[1] + y) * dims[0];
                for x in 0..dims[0] {
                    if grid[source + x] {
                        flags[target + x] |= flag;
                    }
                }
            }
        }
    };
    keep(&spread(None, 1, 1), GEOMETRY | REACHED);
    keep(&spread(None, 1, 0), CELL);
    let mut further: Vec<i64> = seeds.iter().map(|(_, reach)| *reach).collect();
    further.sort_unstable();
    further.dedup();
    for reach in further.into_iter().filter(|reach| *reach > 1) {
        keep(&spread(Some(reach), reach, reach), REACHED);
    }
    ChunkReach { min, dims, flags }
}

/// Spread every set cell of `grid` over the box from `back` cells below it to
/// `ahead` cells above it, one axis after another.
fn spread(grid: &mut [bool], dims: [usize; 3], back: usize, ahead: usize) {
    let mut line = Vec::new();
    let mut stride = 1;
    for length in dims {
        for block in (0..grid.len()).step_by(stride * length) {
            for start in block..block + stride {
                line.clear();
                line.extend((0..length).map(|at| grid[start + at * stride]));
                if !line.contains(&true) {
                    continue;
                }
                // How many more cells the last set one passed still covers.
                let mut left = 0;
                for (at, set) in line.iter().enumerate() {
                    left = if *set { ahead + 1 } else { left };
                    grid[start + at * stride] |= left > 0;
                    left = left.saturating_sub(1);
                }
                left = 0;
                for (at, set) in line.iter().enumerate().rev() {
                    left = if *set { back + 1 } else { left };
                    grid[start + at * stride] |= left > 0;
                    left = left.saturating_sub(1);
                }
            }
        }
        stride *= length;
    }
}
