//! The working copy a density batch is evaluated against: the samples and
//! edge crossings its edits set, in dense pages the size of a chunk, so a
//! large brush costs its voxels and not a search for each.

use std::cell::Cell;
use std::collections::BTreeMap;

use core_space::{ChunkCoord, LocalVoxelCoord, VoxelCoord, VoxelGridSpec};
use core_voxel::VoxelState;
use svc_spatial::VoxelWorld;
use svc_volume::{EdgeCrossing, VoxelChunk, DEFAULT_DENSITY_MAGNITUDE};

/// One voxel as an edit sees it: its material when solid, and its signed
/// density.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sample {
    pub material: Option<u16>,
    /// The state of a solid voxel, which only cube faces read.
    pub state: VoxelState,
    pub density: f32,
}

impl Sample {
    /// This voxel with another density and material. One that keeps its
    /// material keeps its state.
    pub fn with(self, material: Option<u16>, density: f32) -> Self {
        Self {
            material,
            state: match material == self.material {
                true => self.state,
                false => VoxelState::default(),
            },
            density,
        }
    }

    /// Whether the surface goes through both alike, whatever they are made of.
    /// Only a density's magnitude is stored, its sign follows the material.
    fn same_shape(self, other: Self) -> bool {
        self.material.is_some() == other.material.is_some()
            && self.density.abs().to_bits() == other.density.abs().to_bits()
    }
}

/// The current material and signed density of a chunk's voxel. Voxels
/// outside the resident chunks read as empty with the default magnitude.
fn sample(chunk: Option<&VoxelChunk>, local: LocalVoxelCoord) -> Sample {
    match chunk {
        Some(chunk) => {
            let value = chunk.get(local).unwrap_or_default();
            Sample {
                material: value.material().map(|material| material.raw()),
                state: value.state(),
                density: chunk
                    .density(local)
                    .expect("local coordinate from the grid"),
            }
        }
        None => Sample {
            material: None,
            state: VoxelState::default(),
            density: DEFAULT_DENSITY_MAGNITUDE,
        },
    }
}

/// Whether a voxel changes.
fn differs(before: Sample, after: Sample) -> bool {
    before.material != after.material || before.state != after.state || !before.same_shape(after)
}

/// No edit has touched the edge.
const UNTOUCHED: u32 = 0;
/// An edit changed the shape of a voxel beside the edge, and its crossing with
/// it.
const CLEARED: u32 = 1;

/// One chunk's share of the batch. The arrays start as untouched zeroed
/// memory, so a page costs what the batch visits of it.
struct Page {
    /// The voxels written or with an edge touched lie in this range of
    /// storage indices.
    touched: std::ops::Range<usize>,
    /// Whether the batch wrote each voxel.
    written: Vec<u8>,
    /// Each written voxel's material slot plus one, 0 when empty.
    materials: Vec<u32>,
    /// Each written voxel's raw state.
    states: Vec<u16>,
    densities: Vec<f32>,
    /// The number of the last edit whose brush set each voxel's density.
    winners: Vec<u32>,
    /// By voxel and axis: untouched, cleared, or two past its place in
    /// `crossings`.
    edges: Vec<u32>,
    crossings: Vec<EdgeCrossing>,
}

impl Page {
    fn new(voxels: usize) -> Self {
        Self {
            touched: voxels..0,
            written: vec![0; voxels],
            materials: vec![0; voxels],
            states: vec![0; voxels],
            densities: vec![0.0; voxels],
            winners: vec![0; voxels],
            edges: vec![0; voxels * 3],
            crossings: Vec::new(),
        }
    }

    fn touch(&mut self, index: usize) {
        self.touched = self.touched.start.min(index)..self.touched.end.max(index + 1);
    }
}

/// A voxel a batch changed.
pub(crate) struct Change {
    pub voxel: VoxelCoord,
    pub local: LocalVoxelCoord,
    pub before: Sample,
    pub after: Sample,
}

/// An edge whose crossing a batch set or cleared, by its lower voxel.
pub(crate) struct EdgeChange {
    pub local: LocalVoxelCoord,
    pub axis: usize,
    pub crossing: Option<EdgeCrossing>,
    /// The batch changed the shape of neither voxel of the edge, only its
    /// crossing.
    pub alone: bool,
}

/// What a batch does to one chunk, resident or not.
pub(crate) struct ChunkChanges {
    pub chunk: ChunkCoord,
    pub voxels: Vec<Change>,
    pub edges: Vec<EdgeChange>,
}

pub(crate) struct Batch<'a> {
    world: &'a VoxelWorld,
    grid: VoxelGridSpec,
    places: BTreeMap<ChunkCoord, usize>,
    pages: Vec<Page>,
    /// The page the last lookup found: lookups come in runs of one chunk.
    last: Cell<Option<(ChunkCoord, Option<usize>)>>,
    /// The chunk the last address fell in, and its first voxel.
    last_chunk: Cell<(ChunkCoord, [i64; 3])>,
}

impl<'a> Batch<'a> {
    pub fn new(world: &'a VoxelWorld) -> Self {
        Self {
            world,
            grid: world.grid(),
            places: BTreeMap::new(),
            pages: Vec::new(),
            last: Cell::new(None),
            last_chunk: Cell::new((ChunkCoord::new(0, 0, 0), [0; 3])),
        }
    }

    fn index(&self, local: LocalVoxelCoord) -> usize {
        let [width, height, _] = self.grid.chunk_dims().to_array();
        ((local.z * height + local.y) * width + local.x) as usize
    }

    fn locate(&self, address: [i64; 3]) -> (ChunkCoord, LocalVoxelCoord) {
        let size = self.grid.chunk_dims().to_array();
        let (chunk, origin) = self.last_chunk.get();
        let at: [i64; 3] = std::array::from_fn(|axis| address[axis] - origin[axis]);
        if (0..3).all(|axis| (0..i64::from(size[axis])).contains(&at[axis])) {
            let [x, y, z] = at.map(|at| at as u32);
            return (chunk, LocalVoxelCoord::new(x, y, z));
        }
        let (chunk, local) = self
            .grid
            .voxel_to_chunk_local(VoxelCoord::new(address[0], address[1], address[2]));
        self.last_chunk
            .set((chunk, self.grid.chunk_origin_voxel(chunk).to_array()));
        (chunk, local)
    }

    fn page(&self, chunk: ChunkCoord) -> Option<&Page> {
        let place = match self.last.get() {
            Some((last, place)) if last == chunk => place,
            _ => {
                let place = self.places.get(&chunk).copied();
                self.last.set(Some((chunk, place)));
                place
            }
        };
        place.map(|place| &self.pages[place])
    }

    fn page_mut(&mut self, chunk: ChunkCoord) -> &mut Page {
        if let Some((last, Some(place))) = self.last.get() {
            if last == chunk {
                return &mut self.pages[place];
            }
        }
        let place = *self.places.entry(chunk).or_insert_with(|| {
            let voxels = self.grid.chunk_dims().to_array().map(|edge| edge as usize);
            self.pages.push(Page::new(voxels.iter().product()));
            self.pages.len() - 1
        });
        self.last.set(Some((chunk, Some(place))));
        &mut self.pages[place]
    }

    /// The voxel at `address` as the batch has left it so far.
    pub fn read(&self, address: [i64; 3]) -> Sample {
        let (chunk, local) = self.locate(address);
        if let Some(page) = self.page(chunk) {
            let index = self.index(local);
            if page.written[index] != 0 {
                return Sample {
                    material: page.materials[index].checked_sub(1).map(|slot| slot as u16),
                    state: VoxelState::from_raw(page.states[index]).unwrap_or_default(),
                    density: page.densities[index],
                };
            }
        }
        sample(self.world.get(chunk), local)
    }

    /// Write a voxel, and clear the crossings of its edges when that changes
    /// its shape: they described another surface. Paint keeps them.
    pub fn write(&mut self, address: [i64; 3], after: Sample) {
        let reshaped = !self.read(address).same_shape(after);
        let (chunk, local) = self.locate(address);
        let index = self.index(local);
        let page = self.page_mut(chunk);
        page.touch(index);
        page.written[index] = 1;
        page.materials[index] = after.material.map_or(0, |slot| u32::from(slot) + 1);
        page.states[index] = after.state.raw();
        page.densities[index] = after.density;
        if reshaped {
            for (edge, axis) in voxel_edges(address) {
                self.set_edge(edge, axis, CLEARED);
            }
        }
    }

    fn set_edge(&mut self, lower: [i64; 3], axis: usize, state: u32) {
        let (chunk, local) = self.locate(lower);
        let index = self.index(local);
        let page = self.page_mut(chunk);
        page.touch(index);
        page.edges[index * 3 + axis] = state;
    }

    /// Note that edit `number`, from 1, set the density at `address`.
    pub fn win(&mut self, address: [i64; 3], number: u32) {
        let (chunk, local) = self.locate(address);
        let index = self.index(local);
        self.page_mut(chunk).winners[index] = number;
    }

    pub fn won(&self, address: [i64; 3], number: u32) -> bool {
        let (chunk, local) = self.locate(address);
        self.page(chunk)
            .is_some_and(|page| page.winners[self.index(local)] == number)
    }

    /// Whether the crossing of an edge beside a voxel of another shape is
    /// cleared and not set since.
    pub fn is_cleared(&self, lower: [i64; 3], axis: usize) -> bool {
        let (chunk, local) = self.locate(lower);
        self.page(chunk)
            .is_some_and(|page| page.edges[self.index(local) * 3 + axis] == CLEARED)
    }

    pub fn set_crossing(&mut self, lower: [i64; 3], axis: usize, crossing: EdgeCrossing) {
        let (chunk, local) = self.locate(lower);
        let index = self.index(local) * 3 + axis;
        let page = self.page_mut(chunk);
        page.crossings.push(crossing);
        page.edges[index] = page.crossings.len() as u32 + 1;
    }

    /// What the batch changes, by chunk in coordinate order. A chunk holds
    /// voxels, edges or both.
    pub fn changes(self) -> Vec<ChunkChanges> {
        let [width, height, _] = self.grid.chunk_dims().to_array();
        let local_at = |index: usize| {
            let index = index as u32;
            LocalVoxelCoord::new(
                index % width,
                index / width % height,
                index / (width * height),
            )
        };
        self.places
            .iter()
            .map(|(chunk, place)| {
                let page = &self.pages[*place];
                let resident = self.world.get(*chunk);
                let mut voxels = Vec::new();
                for index in page.touched.clone() {
                    if page.written[index] == 0 {
                        continue;
                    }
                    let local = local_at(index);
                    let before = sample(resident, local);
                    let after = Sample {
                        material: page.materials[index].checked_sub(1).map(|slot| slot as u16),
                        state: VoxelState::from_raw(page.states[index]).unwrap_or_default(),
                        density: page.densities[index],
                    };
                    if differs(before, after) {
                        voxels.push(Change {
                            voxel: self.grid.chunk_local_to_voxel(*chunk, local),
                            local,
                            before,
                            after,
                        });
                    }
                }
                let mut edges = Vec::new();
                for index in page.touched.start * 3..page.touched.end * 3 {
                    let state = page.edges[index];
                    if state == UNTOUCHED {
                        continue;
                    }
                    let (local, axis) = (local_at(index / 3), index % 3);
                    let crossing = state
                        .checked_sub(CLEARED + 1)
                        .map(|place| page.crossings[place as usize]);
                    let stored = resident.and_then(|chunk| chunk.edge_crossing(local, axis));
                    if crossing.is_none() && stored.is_none() {
                        continue;
                    }
                    let lower = self.grid.chunk_local_to_voxel(*chunk, local).to_array();
                    let mut upper = lower;
                    upper[axis] += 1;
                    let reshaped = |address: [i64; 3]| {
                        let (chunk, local) = self.locate(address);
                        !sample(self.world.get(chunk), local).same_shape(self.read(address))
                    };
                    edges.push(EdgeChange {
                        local,
                        axis,
                        crossing,
                        alone: !reshaped(lower) && !reshaped(upper),
                    });
                }
                ChunkChanges {
                    chunk: *chunk,
                    voxels,
                    edges,
                }
            })
            .collect()
    }
}

/// The six edges touching a voxel, by lower voxel and axis.
pub(crate) fn voxel_edges(address: [i64; 3]) -> [([i64; 3], usize); 6] {
    std::array::from_fn(|index| {
        let axis = index % 3;
        let mut lower = address;
        if index >= 3 {
            lower[axis] -= 1;
        }
        (lower, axis)
    })
}
