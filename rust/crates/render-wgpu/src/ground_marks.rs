//! Soft ground and the marks pressed into it (#12376), as the standard
//! shader draws them (`rusty::ground_marks`, `rusty::ground_patch`). The
//! scene has the grounds and the tiles of marks (`SetGroundMarks`,
//! `SetMarkTile`); here they are runs of texels (`texel_runs.rs`): what each
//! ground looks like, a table of the tiles, and each tile with its means. A
//! fragment stage has room for one more texture, so theirs is one, and not
//! those of the heightfield pages.
//!
//! A heightfield's own quads are far too wide to hold a footprint, so the
//! cells that are marked, near the eye, draw as patches of finer squares
//! instead. Each soft tile of ground keeps which of its cells are marked, as
//! bits its vertex shader reads to leave those out, and a view lists the
//! patches it sees. The triangles of a mesh, as smooth voxel ground is, do
//! the same (`meshes.rs`).
//!
//! What a light's map, a ray, the picker and the collision have is the
//! ground under the soft layer: marks are never deeper than that lies.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

mod meshes;

use glam::{DVec3, Mat4, Vec3};
use render_model::{GroundMarksDescriptor, SceneEnvironment};
use svc_ground_marks::{Marks, TileKey, MOST_GROUNDS, TILE_CELLS};

use crate::batch::{self, Frustum};
use crate::frame::ViewLayer;
use crate::shaders::Features;
use crate::tables::{Aabb, GpuMesh, PartId, Parts};
use crate::terrain_pages::{TerrainPage, TerrainPages};
use crate::texel_runs::{TexelRuns, Texels, TEXEL_BYTES};
use crate::Gpu;

pub(crate) use meshes::MeshCorners;
use meshes::MeshGround;

/// `rusty::ground_marks` `ground_texels`.
pub(crate) const BINDINGS: [u32; 1] = [26];
/// The lines of its texture at most, 512 MiB.
const TEXTURE_LINES: u32 = 8192;
/// `rusty::ground_marks`: the means of a tile, after its cells.
const MEANS: usize = 6;
const PROBES: u32 = 8;
const LOOKS: u32 = 16;
const LEAST_PLACES: u32 = 8;
/// `rusty::ground_patch`: the squares a side of a patch a metre wide near the
/// eye, and how many levels there are of half as many each. A narrower patch
/// has as wide squares, so fewer of them: down to one.
const PATCH_SQUARES: u32 = 64;
const PATCH_LEVELS: usize = 5;
const PATCH_GRIDS: usize = PATCH_SQUARES.ilog2() as usize + 1;
/// How far from the eye patches draw, metres, when a view's patches are few
/// enough: the finest are drawn to a sixteenth of it.
const PATCH_DISTANCE: f32 = 64.0;
/// The patches a view draws at most: with more in reach they draw less far.
const MOST_PATCHES: usize = 8192;
/// About how wide a patch is, metres.
const PATCH_WIDTH: f32 = 1.0;
/// A cell is marked when a mark is this near it, metres: what the smoothing
/// of the marks spreads them.
const SPREAD: f64 = 0.15;
/// How much farther than the shader leaves a quad out its patches are listed,
/// metres: the two find the distance apart.
const MARGIN: f32 = 1.0;
/// The marks, for diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GroundMarksReadout {
    /// Tiles of marks held on the GPU, and their bytes.
    pub tiles: usize,
    pub tile_bytes: u64,
    /// Tiles that found no room there.
    pub overflowed: usize,
    /// Bytes written for marks since the renderer was made.
    pub written_bytes: u64,
    /// Cells of the shown heightfields that are marked, and triangles of the
    /// shown meshes.
    pub marked_cells: usize,
    pub marked_triangles: usize,
    /// The patches the last world view drew, and their triangles.
    pub patches: u32,
    pub triangles: u32,
}

/// One tile of marks on the GPU.
struct Tile {
    run: Texels,
    /// Its cells, then their means over 2, 4 and on to 64 cells a side.
    means: [Vec<i16>; MEANS + 1],
    /// Which of its 8 by 8 blocks of cells have a mark, x fastest.
    blocks: u64,
}

/// A shown heightfield tile whose ground is soft.
struct Ground {
    page: Arc<TerrainPage>,
    model: Mat4,
    /// Its cells a side, and one's width in the world, metres.
    cells: u32,
    width: f32,
    /// A cell's patches a side, as a power of two, and how much narrower
    /// than `PATCH_WIDTH` a cell is, as one.
    splits: u32,
    halvings: u32,
    /// The cells that are marked, z then x.
    marked: BTreeSet<u32>,
    /// Their bits, once some were, and where the page says they are.
    bits: Option<Texels>,
    told: u32,
    changed: bool,
}

/// The patches of one grid of squares and material: a draw.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PatchDraw {
    /// One of the parts, for what they draw alike.
    pub part: PartId,
    /// Where its grid is among the indices (`GroundMarks::grids`).
    pub indices: (u32, u32),
    /// The first entry's half texel, and how many.
    pub first: u32,
    pub count: u32,
}

/// The entries of each grid's patches.
type Grids = [Vec<[u32; 2]>; PATCH_GRIDS];
/// A mesh a view sees with its patches: how far its nearest is, and each one's
/// distance and place among them.
type SeenMesh = (f32, PartId, Vec<(f32, usize)>);
type Tiles = BTreeMap<TileKey, Tile>;

/// What patches of meshes draw alike: their material's bindings, and their
/// pipelines.
type Alike = ((u32, usize), Features, batch::Pass);

pub(crate) struct GroundMarks {
    pub runs: TexelRuns,
    tiles: Tiles,
    /// Tiles the scene changed since the last frame.
    dirty: BTreeSet<TileKey>,
    /// The looks and the table after them, and the table as written.
    head: Option<Texels>,
    table: Vec<[u32; 4]>,
    /// What was last drawn with.
    descriptor: Option<GroundMarksDescriptor>,
    grounds: HashMap<PartId, Ground>,
    /// Those gone whose pages still say which cells patches draw.
    released: Vec<Ground>,
    /// `Parts::terrain_revision` the grounds follow.
    revision: Option<u64>,
    /// The meshes' parts, and the `Parts::soft_revision` they follow.
    meshes: HashMap<PartId, MeshGround>,
    meshes_revision: Option<u64>,
    /// The view's patches: half a texel each.
    entries: Option<Texels>,
    draws: Vec<PatchDraw>,
    /// How far from the eye the view's patches draw; 0 for a view that has
    /// none.
    reach: f32,
    grids: Option<wgpu::Buffer>,
    readout: GroundMarksReadout,
}

/// A tile's cells a side at a mean.
const fn side(mean: usize) -> usize {
    TILE_CELLS as usize >> mean
}

/// The texels a mean takes across and down, with the cells about it.
const fn texels(mean: usize) -> [usize; 2] {
    let side = side(mean) + 2;
    [side.div_ceil(4), side.div_ceil(2)]
}

/// The first texel of each mean in a tile's run, then the run's length.
const MEAN_STARTS: [u32; MEANS + 2] = {
    let mut starts = [0; MEANS + 2];
    let mut mean = 0;
    while mean <= MEANS {
        let [across, down] = texels(mean);
        starts[mean + 1] = starts[mean] + (across * down) as u32;
        mean += 1;
    }
    starts
};

/// `rusty::ground_marks` `ground_hash`.
fn hash(key: TileKey) -> u32 {
    let [x, z, level] = [key.x, key.z, key.level].map(|v| v as u32);
    let h =
        x.wrapping_mul(0x9e37_79b1) ^ z.wrapping_mul(0x85eb_ca77) ^ level.wrapping_mul(0xc2b2_ae3d);
    h ^ (h >> 15)
}

/// A table of `places` that holds every tile near enough its own place, if
/// they fit.
fn table(tiles: &Tiles, places: u32) -> Option<Vec<[u32; 4]>> {
    let mut table = vec![[0; 4]; places as usize];
    for (key, tile) in tiles {
        let own = hash(*key);
        let place = (0..PROBES)
            .map(|probe| (own.wrapping_add(probe) & (places - 1)) as usize)
            .find(|place| table[*place][3] == 0)?;
        table[place] = [
            key.x as u32,
            key.z as u32,
            key.level as u32,
            tile.run.first(),
        ];
    }
    Some(table)
}

/// A tile's cells and their means.
fn means(marks: &Marks) -> [Vec<i16>; MEANS + 1] {
    let mut means: [Vec<i16>; MEANS + 1] = Default::default();
    means[0] = marks.0.clone();
    means[0].resize(side(0) * side(0), 0);
    for mean in 1..=MEANS {
        let (finer, side) = (side(mean - 1), side(mean));
        let from = &means[mean - 1];
        let mut cells = Vec::with_capacity(side * side);
        for z in 0..side {
            for x in 0..side {
                let at = z * 2 * finer + x * 2;
                let sum: i32 = [at, at + 1, at + finer, at + finer + 1]
                    .iter()
                    .map(|cell| i32::from(from[*cell]))
                    .sum();
                cells.push((sum + 2).div_euclid(4) as i16);
            }
        }
        means[mean] = cells;
    }
    means
}

fn blocks(cells: &[i16]) -> u64 {
    let side = side(0);
    let mut blocks = 0;
    for (at, height) in cells.iter().enumerate() {
        if *height != 0 {
            blocks |= 1 << ((at / side / 8) * 8 + at % side / 8);
        }
    }
    blocks
}

const AROUND: [[i32; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [-1, 0],
    [1, 0],
    [-1, 1],
    [0, 1],
    [1, 1],
];

fn beside(key: TileKey, [x, z]: [i32; 2]) -> TileKey {
    TileKey {
        x: key.x.wrapping_add(x),
        z: key.z.wrapping_add(z),
        ..key
    }
}

/// The finest mean at which the cells of a tile that the one `toward` it
/// reads differ, `None` for a tile that has no marks.
fn edge_differs(
    before: Option<&[Vec<i16>; MEANS + 1]>,
    after: Option<&[Vec<i16>; MEANS + 1]>,
    toward: [i32; 2],
) -> Option<usize> {
    (0..=MEANS).find(|&mean| {
        let side = side(mean);
        let along = |toward: i32| match toward {
            0 => 0..side,
            1 => side - 1..side,
            _ => 0..1,
        };
        let read = |means: Option<&[Vec<i16>; MEANS + 1]>, at: usize| {
            means.map_or(0, |means| means[mean][at])
        };
        along(toward[1]).any(|z| {
            along(toward[0]).any(|x| read(before, z * side + x) != read(after, z * side + x))
        })
    })
}

impl GroundMarks {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            runs: TexelRuns::new(
                gpu,
                "render-wgpu ground marks",
                BINDINGS.len(),
                TEXTURE_LINES,
            ),
            tiles: Default::default(),
            dirty: Default::default(),
            head: None,
            table: Vec::new(),
            descriptor: None,
            grounds: Default::default(),
            released: Vec::new(),
            revision: None,
            meshes: Default::default(),
            meshes_revision: None,
            entries: None,
            draws: Vec::new(),
            reach: 0.0,
            grids: None,
            readout: Default::default(),
        }
    }

    /// A tile of the scene's marks changed.
    pub fn changed(&mut self, key: TileKey) {
        self.dirty.insert(key);
    }

    pub fn readout(&self) -> GroundMarksReadout {
        GroundMarksReadout {
            tiles: self.tiles.len(),
            tile_bytes: self.tiles.len() as u64 * u64::from(MEAN_STARTS[MEANS + 1]) * 16,
            marked_cells: self
                .grounds
                .values()
                .map(|ground| ground.marked.len())
                .sum(),
            marked_triangles: self.meshes.values().map(MeshGround::marked).sum(),
            ..self.readout
        }
    }

    /// Some runs moved: maybe the bits that a page names.
    fn follow_runs(&mut self) {
        for ground in self.grounds.values_mut() {
            let bits = ground.bits.as_ref().map(Texels::first);
            ground.changed |= bits.is_some_and(|bits| bits != ground.told);
        }
    }

    /// Bring the runs up to date with the scene, after the pages' own texels
    /// are written.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        pages: &TerrainPages,
        environment: &SceneEnvironment,
        parts: &mut Parts,
    ) {
        self.runs.prepare(gpu);
        if !self.runs.moved().is_empty() {
            self.follow_runs();
        }
        let Some(descriptor) = &environment.ground_marks else {
            if self.descriptor.take().is_some() {
                self.forget(gpu, pages, parts);
            }
            self.dirty.clear();
            return;
        };
        let mut writes = Writes::default();
        let last = self.descriptor.replace(descriptor.clone());
        if last.is_none() {
            // Marks laid down before the grounds were said.
            self.dirty.extend(environment.mark_tiles.keys());
        }
        let grid = |of: &GroundMarksDescriptor| (of.origin, of.cell_size, of.level_height);
        let placed = last.as_ref().map(grid) == Some(grid(descriptor));
        let marked = self.take_tiles(gpu, environment, &mut writes);
        self.write_head(
            gpu,
            descriptor,
            last.as_ref() != Some(descriptor),
            &mut writes,
        );
        if !placed {
            self.grounds.values_mut().for_each(|ground| {
                ground.model = Mat4::ZERO;
            });
            self.meshes.values_mut().for_each(|ground| {
                ground.model = Mat4::ZERO;
            });
            self.revision = None;
            self.meshes_revision = None;
        }
        self.follow_grounds(descriptor, parts);
        self.follow_meshes(descriptor, parts);
        for key in &marked {
            for ground in self.grounds.values_mut() {
                ground.mark_near(descriptor, &self.tiles, *key);
            }
        }
        if !marked.is_empty() {
            for (id, ground) in &mut self.meshes {
                let bounds = parts.cull_bounds(*id);
                ground.look(descriptor, &self.tiles, marked.iter(), bounds);
            }
        }
        for (id, ground) in &mut self.meshes {
            ground.write(gpu, &mut self.runs, &mut writes);
            parts.set_cut(*id, ground.is_cut());
        }
        self.write_bits(gpu, &mut writes);
        self.readout.written_bytes += writes.flush(gpu, &self.runs, pages);
        if self.grids.is_none() && self.entries.is_some() {
            self.grids = Some(grids(gpu));
        }
    }

    /// Take the changed tiles' marks: which of them have marks in other
    /// blocks than before.
    fn take_tiles(
        &mut self,
        gpu: &Gpu,
        environment: &SceneEnvironment,
        writes: &mut Writes,
    ) -> Vec<TileKey> {
        // Each tile to write, and the mean it is written from.
        let mut stale: BTreeMap<TileKey, usize> = BTreeMap::new();
        let mut marked = Vec::new();
        for key in std::mem::take(&mut self.dirty) {
            let (held, before) = match self.tiles.remove(&key) {
                Some(tile) => (Some(tile.run), Some((tile.means, tile.blocks))),
                None => (None, None),
            };
            let after = environment.mark_tiles.get(&key).and_then(|marks| {
                let run = held.or_else(|| self.runs.take(gpu, MEAN_STARTS[MEANS + 1]));
                let Some(run) = run else {
                    self.readout.overflowed += 1;
                    return None;
                };
                let means = means(marks);
                let blocks = blocks(&means[0]);
                Some(Tile { run, means, blocks })
            });
            for toward in AROUND {
                let differs = edge_differs(
                    before.as_ref().map(|(means, _)| means),
                    after.as_ref().map(|tile| &tile.means),
                    toward,
                );
                if let Some(mean) = differs {
                    let from = stale.entry(beside(key, toward)).or_insert(mean);
                    *from = mean.min(*from);
                }
            }
            let blocks = before.map_or(0, |(_, blocks)| blocks);
            if blocks != after.as_ref().map_or(0, |tile| tile.blocks) {
                marked.push(key);
            }
            if let Some(tile) = after {
                stale.insert(key, 0);
                self.tiles.insert(key, tile);
            }
        }
        for (key, from) in stale {
            let Some(tile) = self.tiles.get(&key) else {
                continue;
            };
            let about: [Option<&Tile>; 9] = std::array::from_fn(|at| {
                let toward = [at as i32 % 3 - 1, at as i32 / 3 - 1];
                self.tiles.get(&beside(key, toward))
            });
            let words = tile_texels(&about, from);
            writes.push(tile.run.first() + MEAN_STARTS[from], words);
        }
        marked
    }

    /// Write the looks where they changed, and the table where it did.
    fn write_head(
        &mut self,
        gpu: &Gpu,
        descriptor: &GroundMarksDescriptor,
        mut looks: bool,
        writes: &mut Writes,
    ) {
        let mut places = (self.tiles.len() as u32 * 4)
            .next_power_of_two()
            .max(LEAST_PLACES)
            // It shrinks only when it holds far too few.
            .max(self.table.len() as u32 / 4);
        let table = loop {
            match table(&self.tiles, places) {
                Some(table) => break table,
                None => places *= 2,
            }
        };
        let needed = LOOKS + places;
        if self.head.as_ref().is_none_or(|head| head.count != needed) {
            self.head = None;
            self.head = self.runs.take(gpu, needed);
            self.table.clear();
            looks = true;
        }
        let Some(head) = self.head.as_ref().map(Texels::first) else {
            return;
        };
        if looks {
            let mut texels = vec![[0; 4]; LOOKS as usize];
            let snow = descriptor.snow_cover().map(|snow| (0, snow));
            let grounds = (1..=MOST_GROUNDS).zip(&descriptor.grounds);
            for (id, ground) in snow.into_iter().chain(grounds) {
                let [r, g, b] = ground.pressed_color;
                let firm = ground.depth * ground.firm.clamp(0.0, 1.0);
                texels[id * 2] = [r, g, b, ground.pressed_roughness].map(f32::to_bits);
                texels[id * 2 + 1] = [ground.depth, firm, ground.water, 1.0].map(f32::to_bits);
            }
            writes.push(head, texels);
        }
        let first = head + LOOKS;
        if self.table.len() != table.len() {
            writes.push(first, table.clone());
        } else {
            let differs = (0..table.len()).filter(|at| self.table[*at] != table[*at]);
            for at in differs {
                writes.push(first + at as u32, vec![table[at]]);
            }
        }
        self.table = table;
    }

    /// Follow the shown heightfield tiles whose ground is soft.
    fn follow_grounds(&mut self, descriptor: &GroundMarksDescriptor, parts: &Parts) {
        if self.revision == Some(parts.terrain_revision) {
            return;
        }
        self.revision = Some(parts.terrain_revision);
        let mut before = std::mem::take(&mut self.grounds);
        let mut drawn: HashMap<u32, u32> = HashMap::new();
        for &id in &parts.terrain {
            let state = &parts.state[id as usize];
            if let (true, Some(page)) = (state.shown, parts.page(id)) {
                *drawn.entry(page.base()).or_default() += 1;
            }
        }
        for &id in &parts.terrain {
            let state = &parts.state[id as usize];
            let Some(page) = parts.page(id) else {
                continue;
            };
            let soft = Features::SOFT_GROUND | Features::TERRAIN_PAGE;
            // Two parts of one page would each leave out what the other's
            // marks do.
            if !state.shown
                || !state.class.features.contains(soft)
                || state.class.blend
                || ViewLayer::of(state.layer) != ViewLayer::World
                || drawn.get(&page.base()) != Some(&1)
            {
                continue;
            }
            let model = parts.world(id);
            if let Some(ground) = before.remove(&id) {
                if ground.model == model && Arc::ptr_eq(&ground.page, page) {
                    self.grounds.insert(id, ground);
                    continue;
                }
                before.insert(id, ground);
            }
            let Some(mut ground) = Ground::new(page.clone(), model) else {
                continue;
            };
            // Its page's bits may be the ones it had elsewhere.
            if let Some(old) = before.get_mut(&id) {
                if Arc::ptr_eq(&old.page, page) {
                    ground.bits = old.bits.take();
                    ground.changed = ground.bits.is_some();
                }
            }
            ground.mark_all(descriptor, &self.tiles);
            self.grounds.insert(id, ground);
        }
        // A page still held but no longer soft, or drawn twice, draws its own
        // quads again.
        self.released
            .extend(before.into_values().filter(|ground| ground.bits.is_some()));
    }

    /// Follow the shown parts of meshes whose ground is soft.
    fn follow_meshes(&mut self, descriptor: &GroundMarksDescriptor, parts: &mut Parts) {
        if self.meshes_revision == Some(parts.soft_revision) {
            return;
        }
        self.meshes_revision = Some(parts.soft_revision);
        let mut before = std::mem::take(&mut self.meshes);
        for &id in &parts.soft {
            let state = &parts.state[id as usize];
            let Some(part) = parts.meta[id as usize].as_ref() else {
                continue;
            };
            let Some(mesh) = part.held.as_ref().filter(|mesh| {
                state.shown
                    && !state.class.lines
                    && ViewLayer::of(state.layer) == ViewLayer::World
                    && has_patches(state.class.features, state.class.blend, mesh)
            }) else {
                continue;
            };
            let model = parts.world(id);
            if let Some(ground) = before.remove(&id) {
                if ground.model == model && Arc::ptr_eq(&ground.mesh, mesh) {
                    self.meshes.insert(id, ground);
                    continue;
                }
                before.insert(id, ground);
            }
            let made = MeshGround::new(mesh.clone(), model, part.first_index, part.index_count);
            if let Some(mut ground) = made {
                let bounds = parts.cull_bounds(id);
                ground.look(descriptor, &self.tiles, self.tiles.keys(), bounds);
                self.meshes.insert(id, ground);
            }
        }
        for (id, mut ground) in before {
            ground.release();
            if !self.meshes.contains_key(&id) {
                parts.set_cut(id, false);
            }
        }
    }

    fn write_bits(&mut self, gpu: &Gpu, writes: &mut Writes) {
        for ground in self.released.drain(..) {
            writes.pages.push((ground.page.end(), [0; 4]));
        }
        for ground in self.grounds.values_mut() {
            if !std::mem::take(&mut ground.changed) {
                continue;
            }
            let texels = (ground.cells * ground.cells).div_ceil(128);
            if ground.bits.is_none() {
                if ground.marked.is_empty() {
                    continue;
                }
                ground.bits = self.runs.take(gpu, texels);
            }
            let Some(bits) = ground.bits.as_ref().map(Texels::first) else {
                ground.marked.clear();
                continue;
            };
            ground.told = bits;
            writes.pages.push((ground.page.end(), [bits, 0, 0, 0]));
            let mut words = vec![[0u32; 4]; texels as usize];
            for cell in &ground.marked {
                words[*cell as usize / 128][*cell as usize / 32 % 4] |= 1 << (cell % 32);
            }
            writes.push(bits, words);
        }
        let marked = (self.grounds.values()).any(|ground| !ground.marked.is_empty())
            || self.meshes.values().any(MeshGround::is_cut);
        if marked && self.entries.is_none() {
            self.entries = self.runs.take(gpu, MOST_PATCHES as u32 / 2);
        }
    }

    fn forget(&mut self, gpu: &Gpu, pages: &TerrainPages, parts: &mut Parts) {
        let mut writes = Writes::default();
        for ground in std::mem::take(&mut self.grounds).into_values() {
            self.released.push(ground);
        }
        for (id, mut ground) in std::mem::take(&mut self.meshes) {
            ground.release();
            parts.set_cut(id, false);
        }
        self.write_bits(gpu, &mut writes);
        self.readout.written_bytes += writes.flush(gpu, &self.runs, pages);
        self.tiles.clear();
        (self.head, self.entries) = (None, None);
        self.table.clear();
        self.revision = None;
        self.meshes_revision = None;
        self.draws.clear();
        self.reach = 0.0;
    }

    /// List the patches a view from `eye` sees, for `uniform` and the draws
    /// that follow; none of another layer's.
    pub fn list(&mut self, gpu: &Gpu, parts: &Parts, view_proj: &Mat4, eye: Vec3, draws: bool) {
        self.draws.clear();
        self.reach = 0.0;
        self.readout.patches = 0;
        self.readout.triangles = 0;
        self.meshes
            .values_mut()
            .for_each(|ground| ground.drawn = false);
        let entries = self.entries.as_ref().map(Texels::first);
        let (Some(entries), Some(descriptor), true) = (entries, &self.descriptor, draws) else {
            return;
        };
        let lift = descriptor.deepest() + 0.1;
        let frustum = Frustum::new(view_proj);
        let mut seen: Vec<(f32, PartId, u32)> = Vec::new();
        for (id, ground) in &self.grounds {
            if ground.marked.is_empty() || ground.bits.is_none() {
                continue;
            }
            let bounds = parts.cull_bounds(*id);
            if away(bounds, eye) > PATCH_DISTANCE + MARGIN || !frustum.intersects(bounds) {
                continue;
            }
            for &cell in &ground.marked {
                let cell_box = ground.cell_box(cell, lift);
                let away = away(&cell_box, eye);
                if away < PATCH_DISTANCE + MARGIN && frustum.intersects(&cell_box) {
                    seen.push((away, *id, cell));
                }
            }
        }
        // A mesh's patches all draw, or it draws whole.
        let mut seen_meshes: Vec<SeenMesh> = Vec::new();
        for (id, ground) in &self.meshes {
            let bounds = parts.cull_bounds(*id);
            if !ground.is_cut()
                || away(bounds, eye) > PATCH_DISTANCE + MARGIN
                || !frustum.intersects(bounds)
            {
                continue;
            }
            let pieces: Vec<(f32, usize)> = (ground.pieces().iter().enumerate())
                .filter(|(_, piece)| frustum.intersects(&piece.bounds))
                .map(|(at, piece)| (away(&piece.bounds, eye), at))
                .collect();
            let nearest = (pieces.iter()).fold(f32::MAX, |near, (away, _)| near.min(*away));
            if nearest < PATCH_DISTANCE + MARGIN {
                seen_meshes.push((nearest, *id, pieces));
            }
        }
        // The patches of a cell all draw, or its own quad does: with more
        // than fit, they reach less far.
        seen.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        seen_meshes.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut wanted: Vec<(f32, usize)> = (seen.iter())
            .map(|(away, id, _)| (*away, 1usize << (2 * self.grounds[id].splits)))
            .chain((seen_meshes.iter()).map(|(away, _, pieces)| (*away, pieces.len())))
            .collect();
        wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reach = PATCH_DISTANCE;
        let mut count = 0;
        for (away, patches) in wanted {
            count += patches;
            if count > MOST_PATCHES {
                reach = (away - MARGIN - 0.01).max(0.0);
                break;
            }
        }
        seen.retain(|(away, ..)| *away < reach + MARGIN);
        seen_meshes.retain(|(away, ..)| *away < reach + MARGIN);
        if reach <= 0.0 {
            return;
        }
        self.reach = reach;
        let steps = (self.descriptor.as_ref()).is_some_and(|marks| marks.texels_per_metre > 0.0);
        let level_of = |away: f32| {
            // Steps are found in a flat patch.
            (0..PATCH_LEVELS - 1)
                .find(|level| !steps && away < reach / (1 << (PATCH_LEVELS - 1 - level)) as f32)
                .unwrap_or(PATCH_LEVELS - 1)
        };
        // By what they draw alike, then by grid.
        let mut alike: BTreeMap<u32, (PartId, Grids)> = BTreeMap::new();
        for (_, id, cell) in seen {
            let ground = &self.grounds[&id];
            let key = parts.state[id as usize].key;
            let (_, grids) = alike.entry(key).or_insert_with(|| (id, Default::default()));
            let splits = 1u32 << ground.splits;
            let place = [cell % ground.cells, cell / ground.cells];
            let cell_box = ground.cell_box(cell, lift);
            for own in 0..splits * splits {
                let own = [own % splits, own / splits];
                let patch = split_box(&cell_box, own, splits);
                if !frustum.intersects(&patch) {
                    continue;
                }
                let level = level_of(away(&patch, eye));
                let grid = (level + ground.halvings as usize).min(PATCH_GRIDS - 1);
                grids[grid].push([
                    id | (level as u32) << 20 | ground.splits << 23 | ground.halvings << 26,
                    place[0] | place[1] << 8 | own[0] << 16 | own[1] << 24,
                ]);
            }
        }
        let mut meshes: BTreeMap<Alike, (PartId, Grids)> = BTreeMap::new();
        for (_, id, pieces) in seen_meshes {
            let Some(ground) = self.meshes.get_mut(&id) else {
                continue;
            };
            ground.drawn = true;
            let state = &parts.state[id as usize];
            let material = (parts.meta[id as usize].as_ref()).map(|part| part.material.bound());
            let pass = batch::Pass::of(state.class, state.mirrored);
            let features = state.class.features;
            let alike = (material.unwrap_or_default(), features, pass);
            let (_, grids) = meshes
                .entry(alike)
                .or_insert_with(|| (id, Default::default()));
            for (away, at) in pieces {
                let piece = &ground.pieces()[at];
                let level = level_of(away);
                let grid = (level + piece.halvings as usize).min(PATCH_GRIDS - 1);
                let entry = MeshGround::entry(piece, level as u32, features);
                grids[grid].push([id | entry, ground.corners(at)]);
            }
        }
        let mut words: Vec<[u32; 2]> = Vec::new();
        let grounds = (alike.into_values()).map(|(part, grids)| (part, grids, false));
        let meshes = (meshes.into_values()).map(|(part, grids)| (part, grids, true));
        for (part, grids, mesh) in grounds.chain(meshes) {
            for (grid, patches) in grids.into_iter().enumerate() {
                if patches.is_empty() {
                    continue;
                }
                let count = patches.len() as u32;
                let indices = grid_range(grid, mesh);
                self.draws.push(PatchDraw {
                    part,
                    indices: (indices.start, indices.end),
                    first: entries * 2 + words.len() as u32,
                    count,
                });
                self.readout.patches += count;
                self.readout.triangles += count * indices.len() as u32 / 3;
                words.extend(patches);
            }
        }
        if words.len() % 2 == 1 {
            words.push([0; 2]);
        }
        let texels: &[[u32; 4]] = bytemuck::cast_slice(&words);
        self.runs.write(gpu, entries, texels);
        self.readout.written_bytes += texels.len() as u64 * 16;
    }

    /// The patches of the view last listed.
    pub fn draws(&self) -> &[PatchDraw] {
        &self.draws
    }

    /// The pass a patch draws in, its part's, and what it draws with.
    pub fn patch_pass(&self, parts: &Parts, part: PartId) -> (batch::Pass, Features) {
        let state = &parts.state[part as usize];
        (
            batch::Pass::of(state.class, state.mirrored),
            patch_features(state.class.features, self.descriptor.as_ref()),
        )
    }

    /// The runs of its indices a part draws in the view last listed, whose
    /// patches draw the rest; none for a part that draws whole.
    pub fn cut(&self, part: PartId) -> Option<&[std::ops::Range<u32>]> {
        let ground = self.meshes.get(&part).filter(|ground| ground.drawn)?;
        Some(ground.cut())
    }

    /// How many runs `cut` has of all parts.
    pub fn cut_runs(&self) -> usize {
        let drawn = self.meshes.values().filter(|ground| ground.drawn);
        drawn.map(|ground| ground.cut().len()).sum()
    }

    /// The patches' indices, and where each level's are among them.
    pub fn grids(&self) -> Option<&wgpu::Buffer> {
        self.grids.as_ref()
    }

    /// `Frame.ground_marks`, `ground_grid` and `ground_level` for the view
    /// last listed.
    pub fn uniform(&self) -> [[f32; 4]; 3] {
        let (Some(descriptor), Some(head)) = (&self.descriptor, &self.head) else {
            return [[0.0; 4]; 3];
        };
        // The tile the scene's origin is in, from where the shader counts, so
        // its places are small wherever the grid begins.
        let size = descriptor.cell_size * TILE_CELLS as f64;
        let [x, y, z] = descriptor.origin;
        let [tile_x, tile_z] = [x, z].map(|origin| (-origin / size).floor());
        let word = |value: u32| f32::from_bits(value);
        [
            [
                word(head.first()),
                word(self.table.len() as u32),
                word(tile_x as i32 as u32),
                word(tile_z as i32 as u32),
            ],
            [
                (x + tile_x * size) as f32,
                (z + tile_z * size) as f32,
                (1.0 / descriptor.cell_size) as f32,
                if descriptor.level_height > 0.0 {
                    (1.0 / descriptor.level_height) as f32
                } else {
                    0.0
                },
            ],
            [y as f32, self.reach, descriptor.texels_per_metre, 0.0],
        ]
    }
}

/// Where a grid's indices are in `GroundMarks::grids`: a square one's, or a
/// `mesh`'s triangle's after all of those.
fn grid_range(grid: usize, mesh: bool) -> std::ops::Range<u32> {
    let square = |grid: usize| 6 * (PATCH_SQUARES >> grid).pow(2);
    let triangle = |grid: usize| 3 * (PATCH_SQUARES >> grid).pow(2) + 3;
    if mesh {
        let squares: u32 = (0..PATCH_GRIDS).map(square).sum();
        let first = squares + (0..grid).map(triangle).sum::<u32>();
        first..first + triangle(grid)
    } else {
        let first = (0..grid).map(square).sum();
        first..first + square(grid)
    }
}

fn grids(gpu: &Gpu) -> wgpu::Buffer {
    let mut indices: Vec<u32> = Vec::new();
    for grid in 0..PATCH_GRIDS {
        let squares = PATCH_SQUARES >> grid;
        for z in 0..squares {
            for x in 0..squares {
                let a = z * (squares + 1) + x;
                let (b, c, d) = (a + 1, a + squares + 1, a + squares + 2);
                indices.extend([a, c, d, a, d, b]);
            }
        }
    }
    // Half of each, its corners the first of all, the last along x and the
    // last along z, then three more vertices (`rusty::ground_patch`).
    for grid in 0..PATCH_GRIDS {
        let squares = PATCH_SQUARES >> grid;
        let side = squares + 1;
        for z in 0..squares {
            for x in 0..squares - z {
                let a = z * side + x;
                indices.extend([a, a + 1, a + side]);
                if x + z + 1 < squares {
                    indices.extend([a + 1, a + side + 1, a + side]);
                }
            }
        }
        indices.extend((0..3).map(|under| side * side + under));
    }
    crate::gpu::buffer_init(
        &gpu.device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("render-wgpu ground patches"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        },
    )
}

/// How often `whole` is halved to come to about `part`.
fn halvings(whole: f32, part: f32) -> u32 {
    (whole / part).log2().round().clamp(0.0, 7.0) as u32
}

/// How far `eye` is from a box.
fn away(bounds: &Aabb, eye: Vec3) -> f32 {
    eye.distance(eye.clamp(bounds.min, bounds.max))
}

/// One of the `splits` by `splits` a box is split into over the ground.
fn split_box(whole: &Aabb, own: [u32; 2], splits: u32) -> Aabb {
    let width = (whole.max - whole.min) / splits as f32;
    let first = |own: u32, min: f32, width: f32| min + own as f32 * width;
    let min = Vec3::new(
        first(own[0], whole.min.x, width.x),
        whole.min.y,
        first(own[1], whole.min.z, width.z),
    );
    Aabb {
        min,
        max: Vec3::new(min.x + width.x, whole.max.y, min.z + width.z),
    }
}

/// A tile's texels from mean `from` on, with the cells of those about it
/// (`about[4]` is itself) one deep round each mean.
fn tile_texels(about: &[Option<&Tile>; 9], from: usize) -> Vec<[u32; 4]> {
    let mut out = Vec::with_capacity((MEAN_STARTS[MEANS + 1] - MEAN_STARTS[from]) as usize);
    let mut row = Vec::new();
    for mean in from..=MEANS {
        let side = side(mean);
        let [across, down] = texels(mean);
        // Two rows a texel, four cells each.
        row.clear();
        row.resize(across * 4 * down * 2, 0i16);
        for z in 0..side + 2 {
            let (tz, z_in) = about_place(z, side);
            for x in 0..side + 2 {
                let (tx, x_in) = about_place(x, side);
                if let Some(tile) = about[tz * 3 + tx] {
                    row[z * across * 4 + x] = tile.means[mean][z_in * side + x_in];
                }
            }
        }
        let pair = |at: usize| u32::from(row[at] as u16) | u32::from(row[at + 1] as u16) << 16;
        for z in 0..down {
            for x in 0..across {
                let (upper, lower) = (z * 2 * across * 4 + x * 4, (z * 2 + 1) * across * 4 + x * 4);
                out.push([pair(upper), pair(upper + 2), pair(lower), pair(lower + 2)]);
            }
        }
    }
    out
}

/// Which of three tiles in a row a cell counted from one before a tile is
/// in, and where in it.
fn about_place(at: usize, side: usize) -> (usize, usize) {
    if at == 0 {
        (0, side - 1)
    } else if at <= side {
        (1, at - 1)
    } else {
        (2, 0)
    }
}

/// Texels to write: put off until the runs are all taken, which may have them
/// in a larger texture.
#[derive(Default)]
struct Writes {
    marks: Vec<(u32, Vec<[u32; 4]>)>,
    /// The last texels of heightfield pages.
    pages: Vec<(u32, [u32; 4])>,
}

impl Writes {
    fn push(&mut self, first: u32, texels: Vec<[u32; 4]>) {
        self.marks.push((first, texels));
    }

    fn flush(self, gpu: &Gpu, runs: &TexelRuns, pages: &TerrainPages) -> u64 {
        let mut texels = self.pages.len();
        for (first, words) in self.marks {
            runs.write(gpu, first, &words);
            texels += words.len();
        }
        for (first, word) in self.pages {
            pages.runs.write(gpu, first, &[word]);
        }
        texels as u64 * TEXEL_BYTES
    }
}

impl Ground {
    /// None for a tile that patches cannot draw: one of several materials,
    /// turned or mirrored, or of more cells than an entry counts.
    fn new(page: Arc<TerrainPage>, model: Mat4) -> Option<Self> {
        let (cells, cell_size) = page.cells();
        let scale = model.x_axis.x;
        let upright = Mat4::from_cols(
            glam::Vec4::new(scale, 0.0, 0.0, 0.0),
            glam::Vec4::new(0.0, model.y_axis.y, 0.0, 0.0),
            glam::Vec4::new(0.0, 0.0, scale, 0.0),
            model.w_axis,
        );
        if model != upright || scale <= 0.0 || cells > 256 || !page.is_one_material() {
            return None;
        }
        let width = cell_size * scale;
        Some(Self {
            page,
            model,
            cells,
            width,
            splits: halvings(width, PATCH_WIDTH),
            halvings: halvings(PATCH_WIDTH, width),
            marked: BTreeSet::new(),
            bits: None,
            told: 0,
            changed: false,
        })
    }

    /// The box a cell's soft ground stands in, `lift` over its ground.
    fn cell_box(&self, cell: u32, lift: f32) -> Aabb {
        let place = [cell % self.cells, cell / self.cells];
        let (low, high) = self.page.cell_heights(place).unwrap_or((0.0, 0.0));
        let from = self.model.w_axis.truncate();
        let rise = self.model.y_axis.y;
        let min = Vec3::new(
            from.x + place[0] as f32 * self.width,
            from.y + low * rise,
            from.z + place[1] as f32 * self.width,
        );
        Aabb {
            min,
            max: Vec3::new(
                min.x + self.width,
                from.y + high * rise + lift,
                min.z + self.width,
            ),
        }
    }

    /// Whether a mark is on a cell or near it.
    fn is_marked(
        &self,
        descriptor: &GroundMarksDescriptor,
        tiles: &Tiles,
        place: [u32; 2],
    ) -> bool {
        // A hole has no ground to mark.
        let Some((low, high)) = self.page.cell_heights(place) else {
            return false;
        };
        let from = self.model.w_axis.as_dvec4();
        let rise = f64::from(self.model.y_axis.y);
        let width = f64::from(self.width);
        let near = |from: f64, place: u32| from + f64::from(place) * width;
        let low = DVec3::new(
            near(from.x, place[0]),
            from.y + f64::from(low) * rise,
            near(from.z, place[1]),
        );
        let high = DVec3::new(
            low.x + width,
            from.y + f64::from(high) * rise + f64::from(descriptor.deepest()),
            low.z + width,
        );
        marked_between(descriptor, tiles, low, high)
    }

    fn mark(&mut self, descriptor: &GroundMarksDescriptor, tiles: &Tiles, place: [u32; 2]) {
        let cell = place[1] * self.cells + place[0];
        self.changed |= if self.is_marked(descriptor, tiles, place) {
            self.marked.insert(cell)
        } else {
            self.marked.remove(&cell)
        };
    }

    /// Look again at the cells near one tile of marks.
    fn mark_near(&mut self, descriptor: &GroundMarksDescriptor, tiles: &Tiles, key: TileKey) {
        let size = descriptor.cell_size * TILE_CELLS as f64;
        let from = self.model.w_axis.as_dvec4();
        let cells = |tile: i32, origin: f64, from: f64| {
            let near = origin + f64::from(tile) * size - from - SPREAD;
            let far = near + size + 2.0 * SPREAD;
            let width = f64::from(self.width);
            let first = (near / width).floor().max(0.0);
            let last = (far / width).floor().min(f64::from(self.cells) - 1.0);
            (first <= last).then_some(first as u32..=last as u32)
        };
        let (Some(across), Some(down)) = (
            cells(key.x, descriptor.origin[0], from.x),
            cells(key.z, descriptor.origin[2], from.z),
        ) else {
            return;
        };
        for z in down {
            for x in across.clone() {
                self.mark(descriptor, tiles, [x, z]);
            }
        }
    }

    fn mark_all(&mut self, descriptor: &GroundMarksDescriptor, tiles: &Tiles) {
        for key in tiles.keys() {
            self.mark_near(descriptor, tiles, *key);
        }
    }
}

/// Whether a block of marks lies on the ground between two places, or near.
fn marked_between(
    descriptor: &GroundMarksDescriptor,
    tiles: &Tiles,
    low: DVec3,
    high: DVec3,
) -> bool {
    let block = descriptor.cell_size * TILE_CELLS as f64 / 8.0;
    let blocks = |near: f64, far: f64, origin: f64| {
        [
            ((near - origin - SPREAD) / block).floor() as i64,
            ((far - origin + SPREAD) / block).floor() as i64,
        ]
    };
    let [x, x_last] = blocks(low.x, high.x, descriptor.origin[0]);
    let [z, z_last] = blocks(low.z, high.z, descriptor.origin[2]);
    let level = |y: f64| {
        if descriptor.level_height > 0.0 {
            ((y - descriptor.origin[1]) / descriptor.level_height).floor() as i32
        } else {
            0
        }
    };
    (level(low.y)..=level(high.y)).any(|level| {
        (z.div_euclid(8)..=z_last.div_euclid(8)).any(|tile_z| {
            (x.div_euclid(8)..=x_last.div_euclid(8)).any(|tile_x| {
                let key = TileKey {
                    level,
                    z: tile_z as i32,
                    x: tile_x as i32,
                };
                let Some(tile) = tiles.get(&key) else {
                    return false;
                };
                let within = |first: i64, last: i64, tile: i64| {
                    (first - tile * 8).max(0)..=(last - tile * 8).min(7)
                };
                within(z, z_last, tile_z)
                    .any(|z| within(x, x_last, tile_x).any(|x| tile.blocks >> (z * 8 + x) & 1 != 0))
            })
        })
    })
}

fn marked_within(descriptor: &GroundMarksDescriptor, tiles: &Tiles, bounds: &Aabb) -> bool {
    marked_between(
        descriptor,
        tiles,
        bounds.min.as_dvec3(),
        bounds.max.as_dvec3(),
    )
}

/// The box in the scene that a tile's marks are near.
fn tile_box(descriptor: &GroundMarksDescriptor, key: TileKey) -> Aabb {
    let size = descriptor.cell_size * TILE_CELLS as f64;
    let from = |origin: f64, at: i32| origin + f64::from(at) * size;
    let [x, y, z] = descriptor.origin;
    let (low, high) = if descriptor.level_height > 0.0 {
        let low = y + f64::from(key.level) * descriptor.level_height;
        (low, low + descriptor.level_height)
    } else {
        (f64::from(f32::MIN), f64::from(f32::MAX))
    };
    let [x, z] = [from(x, key.x), from(z, key.z)];
    Aabb {
        min: DVec3::new(x - SPREAD, low, z - SPREAD).as_vec3(),
        max: DVec3::new(x + size + SPREAD, high, z + size + SPREAD).as_vec3(),
    }
}

/// Whether a part of `features` that draws `mesh` draws what of it is marked
/// as patches: a heightfield page, or a mesh whose corners are known.
pub(crate) fn has_patches(features: Features, blend: bool, mesh: &GpuMesh) -> bool {
    features.contains(Features::SOFT_GROUND)
        && features.patches_marks()
        && (features.contains(Features::TERRAIN_PAGE) || mesh.corners.is_some())
        && !blend
}

/// What the patches of a part of `features` draw with, under `marks`.
pub(crate) fn patch_features(
    features: Features,
    marks: Option<&GroundMarksDescriptor>,
) -> Features {
    let steps = marks.is_some_and(|marks| marks.texels_per_metre > 0.0);
    (features | Features::GROUND_PATCH).with(Features::GROUND_STEPS, steps)
}
