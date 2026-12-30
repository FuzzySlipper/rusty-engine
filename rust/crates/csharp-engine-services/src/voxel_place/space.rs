//! A place's voxels with what stands in them, and the pockets of air read
//! from both.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use core_space::LocalVoxelCoord;
use flow_water::Gratings;
use svc_volume::VoxelChunk;
use voxel_pockets::{spread, Change, Pockets, Voxels, AIR, DEFAULT_WIDEST};

use super::{
    bodies::{Block, Cast},
    ground::{Fill, Ground, Surfaces, Wrote, EMPTY},
    stands::Stands,
};

/// The most materials a place tells apart; those met after them count as the
/// last and are reported through runtime diagnostics.
const MATERIALS: usize = u8::MAX as usize;
/// Largest session-to-fine pooling edge supported by `pool_block` (4³ = 64).
pub(super) const MAX_COARSEN: u32 = 4;
/// Standard doorway width that `voxel-pockets` throat parting keeps separated
/// regardless of fine voxel size.
const DOORWAY_METRES: f64 = 1.0;

/// Which voxels of a session a place is, and how finely it reads them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Area {
    /// The lowest voxel, in the session's addresses, and voxels along x, y, z.
    pub(super) min: [i64; 3],
    pub(super) size: [usize; 3],
    /// Fine voxels along a voxel's side, session voxels pooled into one fine
    /// voxel along a side (`coarsen > 1` only when `subdivide == 1`), and fine
    /// voxels along a cell's side.
    pub(super) subdivide: usize,
    pub(super) coarsen: usize,
    pub(super) side: usize,
    /// The session's voxels along a chunk's side.
    pub(super) chunk: i64,
    /// Metres along a session voxel's side.
    pub(super) voxel: f64,
}

impl Area {
    /// Metres along a fine voxel's side.
    pub(super) fn fine(&self) -> f64 {
        self.voxel * self.coarsen as f64 / self.subdivide as f64
    }

    /// Fine voxels along x, y and z.
    pub(super) fn fine_size(&self) -> [usize; 3] {
        self.size.map(|along| along * self.subdivide / self.coarsen)
    }

    pub(super) fn cells(&self) -> [usize; 3] {
        self.fine_size().map(|along| along / self.side)
    }

    /// Throat half-width in fine voxels sized so standard doorways remain
    /// parted into separate rooms at fine voxel resolutions.
    pub(super) fn widest(&self) -> usize {
        let needed = (DOORWAY_METRES * 0.5 / self.fine()).ceil() as usize;
        needed.clamp(DEFAULT_WIDEST.min(self.side), self.side)
    }

    /// The part of the box from `min` up to but not with `max`, in session
    /// addresses, that is in the area, from the area's corner.
    fn within(&self, min: [i64; 3], max: [i64; 3]) -> Option<[[usize; 3]; 2]> {
        let clip = |to: [i64; 3]| {
            [0, 1, 2].map(|axis| (to[axis] - self.min[axis]).clamp(0, self.size[axis] as i64))
        };
        let (low, high) = (clip(min), clip(max));
        (0..3)
            .all(|axis| low[axis] < high[axis])
            .then(|| [low, high].map(|corner| corner.map(|along| along as usize)))
    }
}

/// A turned box of solid set into a place: a door, a shutter, a built wall.
/// Lengths are in fine voxels, from the place's corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Solid {
    pub(super) centre: [f64; 3],
    pub(super) axes: [[f64; 3]; 3],
    pub(super) half: [f64; 3],
    pub(super) material: u16,
}

impl Solid {
    /// A box thinner than a voxel still shuts what it stands in: along each of
    /// its axes it holds at least one voxel of every row that crosses it.
    fn held(&self) -> [f64; 3] {
        [0, 1, 2].map(|axis| {
            let steepest = self.axes[axis]
                .iter()
                .fold(0.0_f64, |most, part| most.max(part.abs()));
            self.half[axis].max(steepest * 0.5)
        })
    }

    /// The fine voxels it may reach in a box of `size`.
    fn bounds(&self, size: [usize; 3]) -> [[usize; 3]; 2] {
        let half = self.held();
        let reach = [0, 1, 2].map(|along| {
            (0..3)
                .map(|a| self.axes[a][along].abs() * half[a])
                .sum::<f64>()
        });
        let clip = |along: usize, to: f64| to.clamp(0.0, size[along] as f64) as usize;
        [
            [0, 1, 2].map(|along| clip(along, (self.centre[along] - reach[along]).floor())),
            [0, 1, 2].map(|along| clip(along, (self.centre[along] + reach[along]).ceil())),
        ]
    }
}

/// A solid ready to be set into fine voxels.
pub(super) struct Stamp {
    solid: Solid,
    half: [f64; 3],
    pub(super) bounds: [[usize; 3]; 2],
    kind: u8,
}

impl Stamp {
    /// `size` is the place's, in fine voxels.
    pub(super) fn of(solid: Solid, size: [usize; 3], kind: u8) -> Self {
        Self {
            solid,
            half: solid.held(),
            bounds: solid.bounds(size),
            kind,
        }
    }

    /// Whether it holds the middle of the fine voxel `at`.
    pub(super) fn holds(&self, at: [usize; 3]) -> bool {
        let [low, high] = self.bounds;
        let from = [0, 1, 2].map(|along| at[along] as f64 + 0.5 - self.solid.centre[along]);
        (0..3).all(|axis| {
            let along: f64 = (0..3).map(|k| from[k] * self.solid.axes[axis][k]).sum();
            // Half open, so a plate one voxel thick between two rows of
            // middles holds one of them.
            (low[axis]..high[axis]).contains(&at[axis])
                && -self.half[axis] <= along
                && along < self.half[axis]
        })
    }
}

fn meet(one: [[usize; 3]; 2], other: [[usize; 3]; 2]) -> bool {
    (0..3).all(|axis| one[0][axis] < other[1][axis] && other[0][axis] < one[1][axis])
}

/// What reading a place again found.
pub(super) enum Read {
    /// Nothing that air would notice.
    Same,
    /// The whole place, for the first time.
    First,
    Changed(Change),
}

/// Where the session's voxels are read from. When `subdivide == 1` (including
/// all `coarsen >= 1` places), the place pools directly from the session's
/// retained `Arc<VoxelChunk>`s with no duplicate `Ground` grid.
enum Base {
    Direct {
        chunks: Arc<BTreeMap<[i64; 3], Arc<VoxelChunk>>>,
        /// Sparse open-material slots (grass, gratings) indexed by fine voxel.
        open: BTreeMap<usize, u16>,
    },
    Subdivided(Ground),
}

impl Base {
    fn new(area: Area) -> Self {
        if area.subdivide > 1 {
            Self::Subdivided(Ground::new(area.size, area.subdivide))
        } else {
            Self::Direct {
                chunks: Arc::default(),
                open: BTreeMap::new(),
            }
        }
    }

    fn may_be_open(&self) -> bool {
        match self {
            Self::Direct { open, .. } => !open.is_empty(),
            Self::Subdivided(ground) => ground.may_be_open(),
        }
    }

    fn open(&self, fine_at: [usize; 3], fine_size: [usize; 3], subdivide: usize) -> Option<u16> {
        match self {
            Self::Direct { open, .. } => {
                let index = fine_at[0] + fine_size[0] * (fine_at[1] + fine_size[1] * fine_at[2]);
                open.get(&index).copied()
            }
            Self::Subdivided(ground) => ground.open(fine_at.map(|along| along / subdivide)),
        }
    }

    fn draw_by(&mut self, surfaces: Surfaces) {
        if let Self::Subdivided(ground) = self {
            ground.draw_by(surfaces);
        }
    }
}

/// The voxels and what is known of them, owned by the places' worker.
pub(super) struct Space {
    area: Area,
    /// Materials that are as good as air.
    open: Arc<BTreeSet<u16>>,
    /// The material of each kind of solid voxel, the first being kind 1, and
    /// its O(1) reverse map.
    materials: Vec<u16>,
    material_kinds: HashMap<u16, u8>,
    /// First material slot that exceeded [`MATERIALS`], and how many distinct
    /// overflowed slots were seen.
    overflow_first: Option<u16>,
    overflow_slots: BTreeSet<u16>,
    /// The session's voxels, and the fine ones with every solid set in.
    base: Base,
    voxels: Voxels,
    stands: Arc<Stands>,
    pockets: Option<Arc<Pockets>>,
    /// What of the open materials is in it, which the pockets have as air.
    gratings: Arc<Gratings>,
}

/// Temporary per-chunk cache of `pool_block` results computed during
/// `write_chunk` so `compose` does not re-pool the same blocks twice.
struct PooledChunk {
    bmin: [usize; 3],
    dims: [usize; 3],
    /// `None` = block was skipped (unchanged); `Some(solid)` = pooled solid slot.
    solids: Vec<Option<Option<u16>>>,
}

impl PooledChunk {
    fn new(bmin: [usize; 3], bmax: [usize; 3]) -> Self {
        let dims = [0, 1, 2].map(|a| bmax[a] - bmin[a]);
        Self {
            bmin,
            dims,
            solids: vec![None; dims[0] * dims[1] * dims[2]],
        }
    }

    fn index(&self, at: [usize; 3]) -> Option<usize> {
        let [dx, dy, dz] = [0, 1, 2].map(|a| at[a].checked_sub(self.bmin[a]));
        let (Some(dx), Some(dy), Some(dz)) = (dx, dy, dz) else {
            return None;
        };
        (dx < self.dims[0] && dy < self.dims[1] && dz < self.dims[2])
            .then_some(dx + self.dims[0] * (dy + self.dims[1] * dz))
    }

    fn set(&mut self, at: [usize; 3], solid: Option<u16>) {
        if let Some(idx) = self.index(at) {
            self.solids[idx] = Some(solid);
        }
    }

    fn get(&self, at: [usize; 3]) -> Option<Option<u16>> {
        self.solids[self.index(at)?]
    }
}

impl Space {
    pub(super) fn new(area: Area, open: BTreeSet<u16>) -> Self {
        Self {
            area,
            open: Arc::new(open),
            materials: Vec::new(),
            material_kinds: HashMap::new(),
            overflow_first: None,
            overflow_slots: BTreeSet::new(),
            base: Base::new(area),
            voxels: Voxels::filled(area.fine_size(), AIR),
            stands: Arc::default(),
            pockets: None,
            gratings: Arc::default(),
        }
    }

    pub(super) fn gratings(&self) -> &Arc<Gratings> {
        &self.gratings
    }

    pub(super) fn stands(&self) -> &Arc<Stands> {
        &self.stands
    }

    /// Retained session chunks for direct (non-subdivided) places, shared with
    /// readings so coarsened ground breaks expand to every solid session voxel.
    pub(super) fn chunks(&self) -> Option<Arc<BTreeMap<[i64; 3], Arc<VoxelChunk>>>> {
        match &self.base {
            Base::Direct { chunks, .. } => Some(Arc::clone(chunks)),
            Base::Subdivided(_) => None,
        }
    }

    pub(super) fn open_slots(&self) -> Arc<BTreeSet<u16>> {
        Arc::clone(&self.open)
    }

    /// The material slots of its solid voxels, that of kind 1 first.
    pub(super) fn materials(&self) -> &[u16] {
        &self.materials
    }

    /// First material slot that aliased to the last kind and total distinct
    /// overflowed slots, if the place exceeded [`MATERIALS`].
    pub(super) fn overflow(&self) -> Option<(u16, u32)> {
        self.overflow_first
            .map(|first| (first, self.overflow_slots.len() as u32))
    }

    /// Takes how the session draws its materials, before the chunks that go by
    /// it.
    pub(super) fn draw_by(&mut self, surfaces: Surfaces) {
        self.base.draw_by(surfaces);
    }

    /// Reads the place with changed chunks of the session, and solids and voxel
    /// bodies set or, by none, taken away. Only cells with a voxel that is not
    /// as it was are read again.
    pub(super) fn change(
        &mut self,
        chunks: BTreeMap<[i64; 3], Arc<VoxelChunk>>,
        solids: BTreeMap<u64, Option<Solid>>,
        bodies: BTreeMap<u64, Option<Block>>,
    ) -> (Arc<Pockets>, Read) {
        let mut boxes = Vec::new();
        let mut pooled: BTreeMap<[i64; 3], PooledChunk> = BTreeMap::new();
        for (corner, chunk) in chunks {
            boxes.extend(self.write_chunk(corner, chunk, &mut pooled));
        }
        for (id, solid) in solids {
            let old = self.stands.solids.get(&id).copied();
            if old != solid {
                let stands = Arc::make_mut(&mut self.stands);
                match solid {
                    Some(solid) => stands.solids.insert(id, solid),
                    None => stands.solids.remove(&id),
                };
                let size = self.voxels.size();
                boxes.extend(
                    [old, solid]
                        .into_iter()
                        .flatten()
                        .map(|solid| solid.bounds(size)),
                );
            }
        }
        for (id, block) in bodies {
            let size = self.voxels.size();
            let new = block.and_then(|block| Cast::of(&block, size, |raw| self.kind(raw)));
            let stands = Arc::make_mut(&mut self.stands);
            let old = stands.bodies.remove(&id);
            boxes.extend(Cast::apart(old.as_deref(), new.as_ref()));
            (stands.bodies).extend(new.map(|cast| (id, Arc::new(cast))));
        }
        let mut touched = Vec::new();
        if self.pockets.is_none() {
            // All at once, as long rows are made faster than a chunk's.
            let around = boxes.iter().copied().reduce(|[min, max], [low, high]| {
                let of = |k: usize| [min[k].min(low[k]), max[k].max(high[k])];
                let [x, y, z] = [0, 1, 2].map(of);
                [[x[0], y[0], z[0]], [x[1], y[1], z[1]]]
            });
            if let Some([min, max]) = around {
                self.compose(min, max, &pooled, &mut touched);
            }
        } else {
            for [min, max] in &boxes {
                self.compose(*min, *max, &pooled, &mut touched);
            }
        }
        self.grate(&boxes);
        let read = match &mut self.pockets {
            None => Read::First,
            Some(_) if touched.is_empty() => Read::Same,
            // Copies the list of cells if a reader still has the last one.
            Some(pockets) => {
                touched.sort_unstable();
                touched.dedup();
                let pockets = Arc::make_mut(pockets);
                let todo = pockets.to_read_again(touched, true);
                let read = spread(todo.len(), |i| pockets.read_again(&self.voxels, todo[i]));
                let change = pockets.put(read);
                let faces = pockets.faces_of(&change);
                let read_faces = spread(faces.len(), |i| pockets.read_face_again(faces[i]));
                pockets.put_faces(read_faces);
                Read::Changed(change)
            }
        };
        let (voxels, side, widest) = (&self.voxels, self.area.side, self.area.widest());
        let read_all = || Arc::new(Pockets::read_with_widest(voxels, side, widest));
        (self.pockets.get_or_insert_with(read_all).clone(), read)
    }

    /// Reads the open materials again in the cells of some boxes.
    fn grate(&mut self, boxes: &[[[usize; 3]; 2]]) {
        let size = self.voxels.size();
        let stamps: Vec<Stamp> = (self.stands.solids.values())
            .filter(|solid| self.open.contains(&solid.material))
            .map(|solid| Stamp::of(*solid, size, AIR))
            .collect();
        if stamps.is_empty() && !self.base.may_be_open() && self.gratings.is_empty() {
            return;
        }
        let (subdivide, side, cells) = (self.area.subdivide, self.area.side, self.area.cells());
        let mut read = BTreeSet::new();
        for [min, max] in boxes {
            let [xs, ys, zs] = [0, 1, 2].map(|k| min[k] / side..max[k].div_ceil(side));
            for z in zs {
                for y in ys.clone() {
                    read.extend(xs.clone().map(|x| [x, y, z]));
                }
            }
        }
        for cell in read {
            let corner = cell.map(|along| along * side);
            let voxels = (0..side.pow(3)).filter_map(|voxel| {
                let past = [voxel % side, voxel / side % side, voxel / (side * side)];
                let at = [0, 1, 2].map(|k| corner[k] + past[k]);
                if !self.voxels.is_air(at) {
                    return None;
                }
                let solid = stamps.iter().rev().find(|stamp| stamp.holds(at));
                let slot = solid.map(|stamp| stamp.solid.material);
                let slot = slot.or_else(|| self.base.open(at, size, subdivide));
                Some((voxel as u16, slot?))
            });
            let voxels: Vec<(u16, u16)> = voxels.collect();
            let [x, y, z] = cell;
            let index = (x + cells[0] * (y + cells[1] * z)) as u32;
            if voxels.is_empty() {
                if self.gratings.contains_key(&index) {
                    Arc::make_mut(&mut self.gratings).remove(&index);
                }
            } else {
                Arc::make_mut(&mut self.gratings).insert(index, voxels.into());
            }
        }
    }

    /// Writes a chunk whose lowest voxel is `corner` into the place's backing
    /// store, and gives the fine box around those that are not as they were.
    fn write_chunk(
        &mut self,
        corner: [i64; 3],
        chunk: Arc<VoxelChunk>,
        pooled: &mut BTreeMap<[i64; 3], PooledChunk>,
    ) -> Option<[[usize; 3]; 2]> {
        let far = corner.map(|along| along + self.area.chunk);
        let [min, max] = self.area.within(corner, far)?;
        // Where the area's corner is in the chunk.
        let into = [0, 1, 2].map(|axis| self.area.min[axis] - corner[axis]);
        if matches!(self.base, Base::Direct { .. }) {
            let area = self.area;
            let fine_size = area.fine_size();
            let k = area.coarsen;
            let prev = match &mut self.base {
                Base::Direct { chunks, .. } => {
                    if chunks
                        .get(&corner)
                        .is_some_and(|old| Arc::ptr_eq(old, &chunk))
                    {
                        return None;
                    }
                    Arc::make_mut(chunks).insert(corner, Arc::clone(&chunk))
                }
                Base::Subdivided(_) => unreachable!(),
            };
            let bmin = min.map(|along| along / k);
            let bmax = max.map(|along| along / k);
            let mut changed: Option<[[usize; 3]; 2]> = None;
            let mut grow = |at: [usize; 3]| {
                let [low, high] = changed.get_or_insert([at, at]);
                for axis in 0..3 {
                    low[axis] = low[axis].min(at[axis]);
                    high[axis] = high[axis].max(at[axis] + 1);
                }
            };
            let mut open_updates: Vec<(usize, Option<u16>)> = Vec::new();
            let has_open = match &self.base {
                Base::Direct { open, .. } => !open.is_empty(),
                Base::Subdivided(_) => false,
            };
            let open_slots = &self.open;
            if k == 1 {
                for z in bmin[2]..bmax[2] {
                    for y in bmin[1]..bmax[1] {
                        let [ry, rz] = [y as i64 + into[1], z as i64 + into[2]].map(|at| at as u32);
                        let new_row = chunk.row(ry, rz);
                        let xs = [bmin[0], bmax[0]].map(|x| (x as i64 + into[0]) as usize);
                        let row_base = fine_size[0] * (y + fine_size[1] * z);
                        if let Some(old) = &prev {
                            let old_row = old.row(ry, rz);
                            if old_row
                                .columns(xs[0]..xs[1])
                                .runs()
                                .eq(new_row.columns(xs[0]..xs[1]).runs())
                            {
                                continue;
                            }
                            for x in bmin[0]..bmax[0] {
                                let lx = (x as i64 + into[0]) as usize;
                                let nv = new_row.at(lx);
                                let ov = old_row.at(lx);
                                if nv != ov {
                                    grow([x, y, z]);
                                    let slot = nv.material().map(|s| s.raw());
                                    let open = slot.filter(|s| open_slots.contains(s));
                                    if open.is_some() || has_open {
                                        open_updates.push((row_base + x, open));
                                    }
                                }
                            }
                        } else {
                            let mut offset = 0usize;
                            for (value, count) in new_row.columns(xs[0]..xs[1]).runs() {
                                if let Some(slot) = value.material().map(|s| s.raw()) {
                                    grow([bmin[0] + offset, y, z]);
                                    grow([bmin[0] + offset + count - 1, y, z]);
                                    if open_slots.contains(&slot) {
                                        for dx in 0..count {
                                            open_updates.push((
                                                row_base + bmin[0] + offset + dx,
                                                Some(slot),
                                            ));
                                        }
                                    }
                                }
                                offset += count;
                            }
                        }
                    }
                }
            } else {
                let mut solids = [0_u16; 64];
                let mut opens = [0_u16; 64];
                let mut cache = PooledChunk::new(bmin, bmax);
                for bz in bmin[2]..bmax[2] {
                    for by in bmin[1]..bmax[1] {
                        let base_z = (bz * k) as i64 + into[2];
                        let base_y = (by * k) as i64 + into[1];
                        let row_base = fine_size[0] * (by + fine_size[1] * bz);
                        for bx in bmin[0]..bmax[0] {
                            let base_x = (bx * k) as i64 + into[0];
                            if let Some(old) = &prev {
                                let mut same = true;
                                'cmp: for dz in 0..k {
                                    let rz = (base_z + dz as i64) as u32;
                                    for dy in 0..k {
                                        let ry = (base_y + dy as i64) as u32;
                                        let x0 = base_x as usize;
                                        if !old
                                            .row(ry, rz)
                                            .columns(x0..x0 + k)
                                            .runs()
                                            .eq(chunk.row(ry, rz).columns(x0..x0 + k).runs())
                                        {
                                            same = false;
                                            break 'cmp;
                                        }
                                    }
                                }
                                if same {
                                    continue;
                                }
                            }
                            let (solid, open_slot) = pool_block(
                                &chunk,
                                [base_x as usize, base_y as usize, base_z as usize],
                                k,
                                open_slots,
                                &mut solids,
                                &mut opens,
                            );
                            cache.set([bx, by, bz], solid);
                            if prev.is_some() || solid.is_some() || open_slot.is_some() {
                                grow([bx, by, bz]);
                            }
                            let open = open_slot.filter(|_| solid.is_none());
                            if open.is_some() || has_open {
                                open_updates.push((row_base + bx, open));
                            }
                        }
                    }
                }
                if changed.is_some() {
                    pooled.insert(corner, cache);
                }
            }
            if !open_updates.is_empty() {
                if let Base::Direct { open, .. } = &mut self.base {
                    for (idx, slot) in open_updates {
                        match slot {
                            Some(slot) => {
                                open.insert(idx, slot);
                            }
                            None => {
                                open.remove(&idx);
                            }
                        }
                    }
                }
            }
            return changed;
        }
        let mut changed: Option<[[usize; 3]; 2]> = None;
        let mut grow = |at: [usize; 3]| {
            let [low, high] = changed.get_or_insert([at, at]);
            for axis in 0..3 {
                low[axis] = low[axis].min(at[axis]);
                high[axis] = high[axis].max(at[axis] + 1);
            }
        };
        // Voxels that are as they were but for how deep they are.
        let mut deeper = Vec::new();
        // The last material looked up: they come in runs.
        let mut last = (None, AIR);
        let mut kinds = Vec::new();
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                let [row_y, row_z] = [y as i64 + into[1], z as i64 + into[2]].map(|at| at as u32);
                let row = chunk.row(row_y, row_z);
                let ground_smooth =
                    matches!(&self.base, Base::Subdivided(ground) if ground.smooth());
                if !ground_smooth {
                    let xs = [min[0], max[0]].map(|x| (x as i64 + into[0]) as usize);
                    kinds.clear();
                    let mut open = false;
                    for (value, count) in row.columns(xs[0]..xs[1]).runs() {
                        let material = value.material().map(|slot| slot.raw());
                        if material != last.0 {
                            last = (material, material.map_or(AIR, |raw| self.kind(raw)));
                        }
                        open |= material.is_some() && last.1 == AIR;
                        kinds.resize(kinds.len() + count, last.1);
                    }
                    if !open {
                        if let Base::Subdivided(ground) = &mut self.base {
                            let others = ground.write([min[0], y, z], &kinds);
                            for x in others.into_iter().flatten() {
                                grow([min[0] + x, y, z]);
                            }
                        }
                        continue;
                    }
                }
                // The first and the last in the row that are not as they were.
                let mut others: Option<[usize; 2]> = None;
                for x in min[0]..max[0] {
                    let row_x = (x as i64 + into[0]) as u32;
                    let material = row.at(row_x as usize).material().map(|slot| slot.raw());
                    if material != last.0 {
                        last = (material, material.map_or(AIR, |raw| self.kind(raw)));
                    }
                    let density = ground_smooth
                        .then(|| chunk.density(LocalVoxelCoord::new(row_x, row_y, row_z)))
                        .flatten()
                        .unwrap_or(EMPTY);
                    let at = [x, y, z];
                    if let Base::Subdivided(ground) = &mut self.base {
                        match ground.set(at, material, last.1, density) {
                            Wrote::Same => {}
                            Wrote::Depth => deeper.push(at),
                            Wrote::Other => {
                                others = Some([others.map_or(x, |[first, _]| first), x])
                            }
                        }
                    }
                }
                for x in others.into_iter().flatten() {
                    grow([x, y, z]);
                }
            }
        }
        // That matters only where the surface runs by.
        if let Base::Subdivided(ground) = &self.base {
            let beside = |at: &[usize; 3]| matches!(ground.fill(*at), Fill::Cut(_));
            deeper.into_iter().filter(beside).for_each(grow);
            return changed.map(|corners| ground.reach(corners));
        }
        None
    }

    /// The kind a material's voxels are, air for one that lets air through.
    fn kind(&mut self, material: u16) -> u8 {
        if self.open.contains(&material) {
            return AIR;
        }
        if let Some(&kind) = self.material_kinds.get(&material) {
            return kind;
        }
        if self.materials.len() < MATERIALS {
            let kind = self.materials.len() as u8 + 1;
            self.materials.push(material);
            self.material_kinds.insert(material, kind);
            kind
        } else {
            self.overflow_first.get_or_insert(material);
            self.overflow_slots.insert(material);
            let kind = MATERIALS as u8;
            self.material_kinds.insert(material, kind);
            kind
        }
    }

    /// Makes the fine voxels from `min` up to but not with `max` from the
    /// session's, the voxel bodies over them and the solids over those, a later
    /// id over an earlier one. Once the place was read, the cells of those that
    /// changed join `touched`, some more than once.
    fn compose(
        &mut self,
        min: [usize; 3],
        max: [usize; 3],
        pooled: &BTreeMap<[i64; 3], PooledChunk>,
        touched: &mut Vec<u32>,
    ) {
        let size = self.voxels.size();
        let stands = self.stands.clone();
        let solids: Vec<Stamp> = (stands.solids.values())
            .map(|solid| Stamp::of(*solid, size, self.kind(solid.material)))
            .filter(|stamp| meet(stamp.bounds, [min, max]))
            .collect();
        let bodies: Vec<(&Cast, [[usize; 3]; 2])> = (stands.bodies.values())
            .map(|cast| (&**cast, cast.bounds()))
            .filter(|(_, bounds)| meet(*bounds, [min, max]))
            .collect();
        let (subdivide, coarsen, side, cells) = (
            self.area.subdivide,
            self.area.coarsen,
            self.area.side,
            self.area.cells(),
        );
        let chunk_edge = self.area.chunk;
        let area_min = self.area.min;
        // A row of smooth ground's voxels, and where it is; and how far the
        // middle of each fine voxel in one is from its own, in voxels.
        let voxels = min[0] / subdivide..max[0].div_ceil(subdivide);
        let (mut row, mut row_at): (Vec<Fill>, _) = (Vec::new(), None);
        let off = |fine: usize| (fine as f32 + 0.5) / subdivide as f32 - 0.5;
        let offs: Vec<f32> = (0..subdivide).map(off).collect();
        // The fine voxels of a row, by kind.
        let mut fine = Vec::with_capacity(max[0] - min[0]);
        let mut pool_solids = [0_u16; 64];
        let mut pool_opens = [0_u16; 64];
        let mut last = (None, AIR);
        let Self {
            base,
            open,
            materials,
            material_kinds,
            overflow_first,
            overflow_slots,
            voxels: out_voxels,
            pockets,
            ..
        } = self;
        let mut lookup_kind = |raw: u16| -> u8 {
            if open.contains(&raw) {
                return AIR;
            }
            if let Some(&kind) = material_kinds.get(&raw) {
                return kind;
            }
            if materials.len() < MATERIALS {
                let kind = materials.len() as u8 + 1;
                materials.push(raw);
                material_kinds.insert(raw, kind);
                kind
            } else {
                overflow_first.get_or_insert(raw);
                overflow_slots.insert(raw);
                let kind = MATERIALS as u8;
                material_kinds.insert(raw, kind);
                kind
            }
        };
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                let now = [y, z].map(|along| along / subdivide);
                fine.clear();
                match base {
                    Base::Subdivided(ground) if ground.smooth() => {
                        if row_at != Some(now) {
                            let voxels = voxels.clone();
                            row.clear();
                            row.extend(voxels.map(|x| ground.fill([x, now[0], now[1]])));
                            row_at = Some(now);
                        }
                        let [off_y, off_z] = [y, z].map(|along| offs[along % subdivide]);
                        fine.extend((min[0]..max[0]).map(|x| {
                            let fill = &row[x / subdivide - voxels.start];
                            fill.kind([offs[x % subdivide], off_y, off_z])
                        }));
                    }
                    Base::Subdivided(ground) => {
                        let row = [voxels.start, now[0], now[1]];
                        let row = ground.row(row, voxels.len());
                        if subdivide == 1 {
                            fine.extend_from_slice(row);
                        } else {
                            let voxel = |x: usize| row[x / subdivide - voxels.start];
                            fine.extend((min[0]..max[0]).map(voxel));
                        }
                    }
                    Base::Direct { chunks, .. } => {
                        let sz0 = area_min[2] + (z * coarsen) as i64;
                        let sy0 = area_min[1] + (y * coarsen) as i64;
                        let cz = sz0.div_euclid(chunk_edge) * chunk_edge;
                        let cy = sy0.div_euclid(chunk_edge) * chunk_edge;
                        let ly = (sy0 - cy) as usize;
                        let lz = (sz0 - cz) as usize;
                        let mut x = min[0];
                        while x < max[0] {
                            let sx0 = area_min[0] + (x * coarsen) as i64;
                            let cx = sx0.div_euclid(chunk_edge) * chunk_edge;
                            let lx = (sx0 - cx) as usize;
                            let left_in_chunk = ((chunk_edge - (sx0 - cx)) as usize) / coarsen;
                            let count = left_in_chunk.min(max[0] - x);
                            let Some(chunk) = chunks.get(&[cx, cy, cz]) else {
                                fine.resize(fine.len() + count, AIR);
                                x += count;
                                continue;
                            };
                            if coarsen == 1 {
                                let grow_row = chunk.row(ly as u32, lz as u32);
                                for (value, run) in grow_row.columns(lx..lx + count).runs() {
                                    let slot = value.material().map(|s| s.raw());
                                    if slot != last.0 {
                                        last = (slot, slot.map_or(AIR, &mut lookup_kind));
                                    }
                                    fine.resize(fine.len() + run, last.1);
                                }
                            } else {
                                let cached = pooled.get(&[cx, cy, cz]);
                                for step in 0..count {
                                    let solid = cached
                                        .and_then(|c| c.get([x + step, y, z]))
                                        .unwrap_or_else(|| {
                                            pool_block(
                                                chunk,
                                                [lx + step * coarsen, ly, lz],
                                                coarsen,
                                                open,
                                                &mut pool_solids,
                                                &mut pool_opens,
                                            )
                                            .0
                                        });
                                    let kind = match solid {
                                        None => AIR,
                                        Some(raw) if last.0 == Some(raw) => last.1,
                                        Some(raw) => {
                                            let k = lookup_kind(raw);
                                            last = (Some(raw), k);
                                            k
                                        }
                                    };
                                    fine.push(kind);
                                }
                            }
                            x += count;
                        }
                    }
                }
                // Where in the row something stands that holds any of it.
                let on_row = |[low, high]: [[usize; 3]; 2]| {
                    let is_on = (low[1]..high[1]).contains(&y) && (low[2]..high[2]).contains(&z);
                    is_on.then(|| low[0].max(min[0])..high[0].min(max[0]))
                };
                for (cast, bounds) in &bodies {
                    for x in on_row(*bounds).into_iter().flatten() {
                        let kind = cast.kind([x, y, z]);
                        if kind != AIR {
                            fine[x - min[0]] = kind;
                        }
                    }
                }
                for stamp in &solids {
                    for x in on_row(stamp.bounds).into_iter().flatten() {
                        if stamp.holds([x, y, z]) {
                            fine[x - min[0]] = stamp.kind;
                        }
                    }
                }
                if pockets.is_none() {
                    out_voxels.write([min[0], y, z], &fine);
                    continue;
                }
                let row = cells[0] * (y / side + cells[1] * (z / side));
                let mut from = min[0];
                while from < max[0] {
                    let cell = from / side;
                    let to = ((cell + 1) * side).min(max[0]);
                    let own = &fine[from - min[0]..to - min[0]];
                    if out_voxels.write([from, y, z], own).is_some() {
                        touched.push((cell + row) as u32);
                    }
                    from = to;
                }
            }
        }
    }
}

/// Pools a `k * k * k` block of session voxels with the `AnySolid` rule: any
/// non-open solid voxel makes the pooled voxel solid (modal solid material).
/// Returns `(modal_solid, modal_open)` where `modal_open` is populated only
/// when no solid voxel was present.
fn pool_block(
    chunk: &VoxelChunk,
    [x0, y0, z0]: [usize; 3],
    k: usize,
    open_slots: &BTreeSet<u16>,
    solids: &mut [u16; 64],
    opens: &mut [u16; 64],
) -> (Option<u16>, Option<u16>) {
    debug_assert!(k <= MAX_COARSEN as usize);
    let mut n_solid = 0usize;
    let mut n_open = 0usize;
    for dz in 0..k {
        let rz = (z0 + dz) as u32;
        for dy in 0..k {
            let ry = (y0 + dy) as u32;
            let row = chunk.row(ry, rz);
            for dx in 0..k {
                if let Some(slot) = row.at(x0 + dx).material().map(|s| s.raw()) {
                    if open_slots.contains(&slot) {
                        if n_solid == 0 {
                            opens[n_open] = slot;
                            n_open += 1;
                        }
                    } else {
                        solids[n_solid] = slot;
                        n_solid += 1;
                    }
                }
            }
        }
    }
    if n_solid > 0 {
        (Some(modal_slot(&solids[..n_solid])), None)
    } else if n_open > 0 {
        (None, Some(modal_slot(&opens[..n_open])))
    } else {
        (None, None)
    }
}

fn modal_slot(slots: &[u16]) -> u16 {
    let first = slots[0];
    if slots.iter().all(|&s| s == first) {
        return first;
    }
    let mut best = first;
    let mut best_n = 0usize;
    for (i, &slot) in slots.iter().enumerate() {
        if slots[..i].contains(&slot) {
            continue;
        }
        let n = slots[i..].iter().filter(|&&x| x == slot).count();
        if n > best_n {
            best_n = n;
            best = slot;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::super::{bodies, ground::tests::options as ground_options};
    use super::*;
    use core_space::{ChunkDims, GridId, WorldPos};
    use core_voxel::VoxelValue;
    use engine_spatial::{VoxelBody, VoxelBodyId, VoxelBodyPose};

    const STONE: u16 = 7;
    const GRASS: u16 = 9;
    const CHUNK: u32 = 16;

    fn area(size: [usize; 3], subdivide: usize) -> Area {
        Area {
            min: [-8, 0, 100],
            size,
            subdivide,
            coarsen: 1,
            side: 8,
            chunk: i64::from(CHUNK),
            voxel: 0.125 * subdivide as f64,
        }
    }

    type Chunks = BTreeMap<[i64; 3], Arc<VoxelChunk>>;

    /// Chunks holding `material` wherever `at` says, over all of an area.
    fn chunks(area: &Area, material: impl Fn([i64; 3]) -> Option<u16>) -> Chunks {
        let edge = i64::from(CHUNK);
        let first = area.min.map(|along| along.div_euclid(edge));
        let last = [0, 1, 2].map(|k| (area.min[k] + area.size[k] as i64 - 1).div_euclid(edge));
        let mut chunks = BTreeMap::new();
        for z in first[2]..=last[2] {
            for y in first[1]..=last[1] {
                for x in first[0]..=last[0] {
                    let corner = [x, y, z].map(|along| along * edge);
                    let dims = ChunkDims::cubic(CHUNK).unwrap();
                    let mut chunk = VoxelChunk::new(GridId::new(1), dims);
                    for index in 0..CHUNK.pow(3) {
                        let local = [
                            index % CHUNK,
                            index / CHUNK % CHUNK,
                            index / (CHUNK * CHUNK),
                        ];
                        let at = [0, 1, 2].map(|k| corner[k] + i64::from(local[k]));
                        if let Some(material) = material(at) {
                            let [x, y, z] = local;
                            chunk
                                .set(
                                    LocalVoxelCoord::new(x, y, z),
                                    VoxelValue::solid_raw(material),
                                )
                                .unwrap();
                        }
                    }
                    chunks.insert(corner, Arc::new(chunk));
                }
            }
        }
        chunks
    }

    /// The same as reading everything anew.
    fn as_fresh(space: &Space) {
        let fresh = Pockets::read_with_widest(&space.voxels, space.area.side, space.area.widest());
        let kept = space.pockets.as_ref().unwrap();
        for cell in 0..kept.cell_count() as u32 {
            assert_eq!(kept.pockets(cell), fresh.pockets(cell));
            assert_eq!(kept.parts(cell), fresh.parts(cell));
        }
        assert!(kept.openings().eq(fresh.openings()));
    }

    /// Whether air gets from one fine voxel to another, cell by cell.
    fn joined(space: &Space, from: [usize; 3], to: [usize; 3]) -> bool {
        let pockets = space.pockets.as_ref().unwrap();
        let (from, to) = (pockets.pocket_at(from), pockets.pocket_at(to));
        let mut found = vec![from.expect("air")];
        let mut next = 0;
        while let Some(&node) = found.get(next) {
            next += 1;
            for opening in pockets.openings_of(node.cell) {
                for (a, b) in [(opening.low, opening.high), (opening.high, opening.low)] {
                    if let (true, Some(b)) = (a == Some(node), b) {
                        if !found.contains(&b) {
                            found.push(b);
                        }
                    }
                }
            }
        }
        found.contains(&to.expect("air"))
    }

    #[test]
    fn a_place_is_the_sessions_voxels_from_its_corner_and_follows_what_changes_there() {
        let area = area([32, 16, 24], 1);
        let mut space = Space::new(area, BTreeSet::from([GRASS]));
        // A wall across the place, with grass standing in it for a gap.
        let wall = |at: [i64; 3]| match at {
            [4, y, 110..=112] if y < 4 => Some(GRASS),
            [4, ..] => Some(STONE),
            _ => None,
        };
        let first = chunks(&area, wall);
        assert!(matches!(
            space
                .change(first.clone(), BTreeMap::new(), BTreeMap::new())
                .1,
            Read::First
        ));
        assert_eq!(space.voxels.get([12, 9, 0]), 1);
        assert_eq!(space.voxels.get([12, 0, 10]), AIR);
        assert!(joined(&space, [2, 2, 2], [30, 2, 2]));

        // The same chunks again are no change.
        assert!(matches!(
            space
                .change(first.clone(), BTreeMap::new(), BTreeMap::new())
                .1,
            Read::Same
        ));

        // Stone in the gap shuts it, and only cells about it are read again.
        let shut = chunks(&area, |at| (at[0] == 4).then_some(STONE));
        let Read::Changed(change) = space.change(shut, BTreeMap::new(), BTreeMap::new()).1 else {
            panic!("the gap was shut");
        };
        assert!(change.cells.len() < space.pockets.as_ref().unwrap().cell_count());
        assert!(!joined(&space, [2, 2, 2], [30, 2, 2]));
        as_fresh(&space);

        // A chunk with nothing left in it is air.
        let empty = chunks(&area, |_| None);
        assert!(matches!(
            space.change(empty, BTreeMap::new(), BTreeMap::new()).1,
            Read::Changed(_)
        ));
        assert!(space.voxels.materials().iter().all(|kind| *kind == AIR));
        as_fresh(&space);
    }

    #[test]
    fn a_door_thinner_than_a_voxel_shuts_its_doorway_however_it_stands_and_opens_again() {
        // Voxels of a metre read as eight fine ones, and a doorway a metre
        // wide in a wall a metre thick.
        let area = area([6, 3, 4], 8);
        let mut space = Space::new(area, BTreeSet::new());
        let house = chunks(&area, |at| {
            (at[0] == -6 && !(at[2] == 102 && at[1] < 2)).then_some(STONE)
        });
        space.change(house, BTreeMap::new(), BTreeMap::new());
        let sides = [[4, 4, 20], [40, 4, 20]];
        assert!(joined(&space, sides[0], sides[1]));

        for degrees in [0.0_f64, 7.0, 45.0, 90.0] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            // Four centimetres thick; hung in the middle of the doorway and
            // wide enough to meet its sides at up to 45 degrees.
            let door = Solid {
                centre: [20.0, 8.0, 20.0],
                axes: [[cos, 0.0, sin], [0.0, 1.0, 0.0], [-sin, 0.0, cos]],
                half: [0.16, 8.0, 8.0],
                material: STONE,
            };
            space.change(
                BTreeMap::new(),
                BTreeMap::from([(3, Some(door))]),
                BTreeMap::new(),
            );
            as_fresh(&space);
            let shut = !joined(&space, sides[0], sides[1]);
            assert_eq!(shut, degrees < 60.0, "at {degrees} degrees");
        }
        space.change(
            BTreeMap::new(),
            BTreeMap::from([(3, None)]),
            BTreeMap::new(),
        );
        assert!(joined(&space, sides[0], sides[1]));
        as_fresh(&space);
    }

    /// The kind of a fine voxel: of the last solid that holds it, or else of
    /// the last body there, or else of the session's voxel it is part of.
    fn stands_at(space: &Space, session: &impl Fn([i64; 3]) -> Option<u16>, at: [usize; 3]) -> u8 {
        let (area, size) = (&space.area, space.voxels.size());
        let kind = |material: u16| {
            let known = space.materials.iter().position(|slot| *slot == material);
            let open = space.open.contains(&material);
            known.filter(|_| !open).map_or(AIR, |index| index as u8 + 1)
        };
        let mut solids = space.stands.solids.values().rev();
        if let Some(solid) = solids.find(|solid| Stamp::of(**solid, size, AIR).holds(at)) {
            return kind(solid.material);
        }
        let within = |cast: &&Arc<Cast>| {
            let [low, high] = cast.bounds();
            (0..3).all(|k| (low[k]..high[k]).contains(&at[k]))
        };
        let bodies = space.stands.bodies.values().rev().filter(within);
        let body = bodies.map(|cast| cast.kind(at)).find(|kind| *kind != AIR);
        let voxel = [0, 1, 2].map(|k| area.min[k] + (at[k] / area.subdivide) as i64);
        body.unwrap_or_else(|| session(voxel).map_or(AIR, kind))
    }

    #[test]
    fn a_fine_voxel_is_the_last_solid_there_or_else_a_body_or_the_sessions_voxel() {
        const RAIL: u16 = 12;
        // Grass lets air through, and a row with some in it is read voxel by
        // voxel.
        for (subdivide, grows) in [(1, true), (1, false), (2, true), (2, false)] {
            let area = area([24, 16, 32], subdivide);
            let mut space = Space::new(area, BTreeSet::from([GRASS]));
            let session = |turn: i64| {
                move |[x, y, z]: [i64; 3]| match (x * 5 + y * 3 + z * 7 + turn * x * z) % 11 {
                    0..4 => Some(STONE),
                    4 => Some(RAIL),
                    5 if grows && y > 6 => Some(GRASS),
                    _ => None,
                }
            };
            let fine = subdivide as f64;
            let solid = |x: f64, turn: f64, material| {
                let (sin, cos) = turn.sin_cos();
                Solid {
                    centre: [x, 7.2, 15.5].map(|along| along * fine),
                    axes: [[cos, 0.0, sin], [0.0, 1.0, 0.0], [-sin, 0.0, cos]],
                    half: [1.3, 5.0, 6.1].map(|along| along * fine),
                    material,
                }
            };
            // They cross each other, and the last lets air through.
            let solids = [
                BTreeMap::from([
                    (1, Some(solid(9.0, 0.3, STONE))),
                    (4, Some(solid(11.0, -0.4, RAIL))),
                    (5, Some(solid(12.0, 1.2, GRASS))),
                ]),
                BTreeMap::from([(1, None), (4, Some(solid(14.0, 0.9, STONE)))]),
            ];
            let mut seen = BTreeMap::new();
            for (turn, solids) in (0..).zip(solids) {
                let body = plate(
                    [12.0 * fine, 8.0 * fine, 16.0 * fine],
                    [0.5, 0.6],
                    1.0,
                    area.fine(),
                );
                let still = [(VoxelBodyId(7), true, &body)];
                let still = if turn == 0 { &still[..] } else { &[] };
                let bodies = bodies::look(&mut seen, &area, [0.0; 3], still, false, |_| false);
                assert_eq!(bodies.len(), 1);
                let session = session(turn);
                space.change(chunks(&area, session), solids, bodies);
                for index in 0..space.voxels.materials().len() {
                    let at = space.voxels.place(index);
                    let is = space.voxels.get(at);
                    assert_eq!(is, stands_at(&space, &session, at), "{at:?} in turn {turn}");
                    // What of the grass is there and lets air through.
                    let (cell, voxel) = {
                        let ([x, y, z], [u, v, w]) = (at.map(|k| k / 8), at.map(|k| k % 8));
                        let [wide, high, _] = area.cells();
                        (x + wide * (y + high * z), u + 8 * (v + 8 * w))
                    };
                    let held = space.gratings.get(&(cell as u32));
                    let held = held
                        .is_some_and(|open| open.iter().any(|(at, _)| usize::from(*at) == voxel));
                    let mut solids = space.stands.solids.values();
                    let size = space.voxels.size();
                    let grass = solids.any(|solid| {
                        solid.material == GRASS && Stamp::of(*solid, size, AIR).holds(at)
                    }) || session(
                        [0, 1, 2].map(|k| area.min[k] + (at[k] / subdivide) as i64),
                    ) == Some(GRASS);
                    assert_eq!(held, is == AIR && grass, "grass at {at:?} in turn {turn}");
                }
                as_fresh(&space);
            }
        }
    }

    /// A plate of cells one thick as wide as the place's diagonal, its middle
    /// at `centre`, turned by `yaw` about y and then `roll` about x. Cells are
    /// `cell` voxels of `fine` metres a side.
    fn plate(centre: [f64; 3], [yaw, roll]: [f64; 2], cell: f64, fine: f64) -> VoxelBody {
        let wide = (44.0 / cell) as u32;
        let dims = ChunkDims::new(1, wide, wide).unwrap();
        let cells = vec![VoxelValue::solid_raw(STONE); (wide * wide) as usize];
        let mut body = VoxelBody::new(dims, cell * fine, &cells).unwrap();
        let [(sy, cy), (sx, cx)] = [yaw, roll].map(|angle| (angle * 0.5).sin_cos());
        let rotation = [cy * sx, sy * cx, -sy * sx, cy * cx];
        let mut pose = VoxelBodyPose {
            translation: WorldPos::ORIGIN,
            rotation,
        };
        let half = f64::from(wide) * 0.5;
        let middle = pose.to_world([0.5, half, half].map(|along| along * cell * fine));
        pose.translation = WorldPos::new(
            centre[0] * fine - middle.x,
            centre[1] * fine - middle.y,
            centre[2] * fine - middle.z,
        );
        body.set_pose(pose);
        body
    }

    #[test]
    fn a_body_a_cell_thick_parts_a_place_however_it_is_turned_until_it_moves_off() {
        let area = area([32, 16, 24], 1);
        let mut space = Space::new(area, BTreeSet::new());
        space.change(BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        // The last stands between two rows of middles.
        for centre in [[16.3, 8.1, 12.4], [16.05, 8.0, 12.0]] {
            for (cell, turn) in [0.4, 0.5, 0.8, 1.0, 1.5].into_iter().flat_map(|cell| {
                [
                    [0.0, 0.0],
                    [0.3, 0.0],
                    [0.785, 0.0],
                    [0.5, 0.6],
                    [-0.7, 1.1],
                    [0.0, 0.6],
                ]
                .map(|turn| (cell, turn))
            }) {
                let body = plate(centre, turn, cell, area.fine());
                let mut seen = BTreeMap::new();
                let still = [(VoxelBodyId(7), true, &body)];
                let read = bodies::look(&mut seen, &area, [0.0; 3], &still, false, |_| false);
                assert_eq!(read.len(), 1);
                space.change(BTreeMap::new(), BTreeMap::new(), read);
                as_fresh(&space);
                let normal = body.pose().to_world([1.0, 0.0, 0.0]) - body.pose().translation;
                let beside = |far: f64| {
                    let normal = normal.to_array();
                    [0, 1, 2].map(|k| (centre[k] + far * normal[k]) as usize)
                };
                let parted = !joined(&space, beside(-6.0), beside(6.0));
                assert!(parted, "cells of {cell} turned by {turn:?}");

                let read = bodies::look(&mut seen, &area, [0.0; 3], &[], false, |_| false);
                space.change(BTreeMap::new(), BTreeMap::new(), read);
                as_fresh(&space);
                assert!(space.voxels.materials().iter().all(|kind| *kind == AIR));
            }
        }
    }

    /// Whether air leads from one side of a plate through `centre` to the other
    /// in a box of `size`, by faces.
    fn leaks(cast: &Cast, size: [usize; 3], centre: [f64; 3], normal: [f64; 3]) -> bool {
        let far = |at: [usize; 3]| -> f64 {
            (0..3)
                .map(|k| (at[k] as f64 + 0.5 - centre[k]) * normal[k])
                .sum()
        };
        let [low, high] = cast.bounds();
        let air = |at: [usize; 3]| {
            let within = (0..3).all(|k| (low[k]..high[k]).contains(&at[k]));
            !within || cast.kind(at) == AIR
        };
        let index = |at: [usize; 3]| at[0] + size[0] * (at[1] + size[1] * at[2]);
        let all = (0..size.iter().product::<usize>())
            .map(|i| [i % size[0], i / size[0] % size[1], i / (size[0] * size[1])]);
        let mut open: Vec<[usize; 3]> = all.filter(|&at| far(at) < -3.0).collect();
        let mut met = vec![false; size.iter().product()];
        open.iter().for_each(|&at| met[index(at)] = true);
        while let Some(at) = open.pop() {
            if far(at) > 3.0 {
                return true;
            }
            for (axis, step) in [(0, 1), (1, 1), (2, 1), (0, -1), (1, -1), (2, -1)] {
                let mut next = at;
                next[axis] = at[axis].wrapping_add_signed(step);
                if next[axis] < size[axis] && !met[index(next)] && air(next) {
                    met[index(next)] = true;
                    open.push(next);
                }
            }
        }
        false
    }

    #[test]
    fn a_body_a_cell_thick_has_no_holes_wherever_it_stands() {
        let area = area([16, 16, 16], 1);
        let size = area.cells().map(|cells| cells * area.side);
        let mut step = 0.0_f64;
        // Spread evenly over what they are drawn from.
        let mut draw = |ratio: f64, from: f64, to: f64| {
            step += 1.0;
            from + (to - from) * (step * ratio).fract()
        };
        let mut leaking = Vec::new();
        let mut shut = Vec::new();
        for round in 0..600 {
            let cell = [0.25, 0.5, 0.8, 0.95, 1.0, 1.3][round % 6];
            let centre = [0.754_877, 0.569_840, 0.430_159].map(|ratio| draw(ratio, 7.0, 9.0));
            let turn = [0.618_033, 0.414_213].map(|ratio| match round % 5 {
                0 => 0.0,
                _ => draw(ratio, -1.6, 1.6),
            });
            let whole = plate(centre, turn, cell, area.fine());
            let normal = whole.pose().to_world([1.0, 0.0, 0.0]) - whole.pose().translation;
            let through = |body: &VoxelBody| {
                let still = [(VoxelBodyId(7), true, body)];
                let mut seen = BTreeMap::new();
                let mut read = bodies::look(&mut seen, &area, [0.0; 3], &still, false, |_| false);
                let block = read.remove(&7).flatten().unwrap();
                let cast = Cast::of(&block, size, |_| 1).unwrap();
                leaks(&cast, size, centre, normal.to_array())
            };
            if through(&whole) {
                leaking.push((cell, centre, turn));
            }
            // A hole of three voxels across shot in its middle.
            let wide = (44.0 / cell) as u32;
            let hole = 1.5 / cell;
            let far = |at: u32| (f64::from(at) + 0.5 - f64::from(wide) * 0.5).abs();
            let cells: Vec<VoxelValue> = (0..wide * wide)
                .map(|at| match far(at % wide).max(far(at / wide)) < hole {
                    true => VoxelValue::Empty,
                    false => VoxelValue::solid_raw(STONE),
                })
                .collect();
            let dims = ChunkDims::new(1, wide, wide).unwrap();
            let shot = VoxelBody::new(dims, cell * area.fine(), &cells).unwrap();
            if !through(&shot.with_pose(whole.pose())) {
                shut.push((cell, centre, turn));
            }
        }
        let first = leaking.first();
        assert!(leaking.is_empty(), "{} leak: {first:?}", leaking.len());
        let first = shut.first();
        assert!(shut.is_empty(), "{} stay shut: {first:?}", shut.len());
    }

    /// Smooth hills with a ball dug out of them, all of it so much deeper.
    fn hills(area: &Area, [x, y, z, radius]: [f32; 4], deeper: f32) -> Chunks {
        let far = |at: [i64; 3]| {
            let at = [0, 1, 2].map(|axis| (at[axis] - area.min[axis]) as f32 + 0.5);
            let hill = at[1] - 6.0 - 2.0 * (at[0] * 0.5).sin() * (at[2] * 0.4).cos();
            let [x, y, z] = [at[0] - x, at[1] - y, at[2] - z];
            hill.max(radius - (x * x + y * y + z * z).sqrt())
        };
        let mut chunks = chunks(area, |at| (far(at) < 0.0).then_some(STONE));
        for (corner, chunk) in &mut chunks {
            let chunk = Arc::make_mut(chunk);
            for index in 0..CHUNK.pow(3) {
                let local = [index % CHUNK, index / CHUNK % CHUNK, index / CHUNK.pow(2)];
                let far = far([0, 1, 2].map(|k| corner[k] + i64::from(local[k])));
                // What is by the surface stays as it is.
                let far = if far.abs() > 2.0 { far * deeper } else { far };
                let [x, y, z] = local;
                chunk
                    .set_density(LocalVoxelCoord::new(x, y, z), far)
                    .unwrap();
            }
        }
        chunks
    }

    #[test]
    fn a_dig_in_smooth_ground_leaves_what_reading_it_all_anew_does() {
        let area = area([18, 14, 20], 4);
        let surfaces = Surfaces::of(&ground_options());
        let read =
            |space: &mut Space, chunks| space.change(chunks, BTreeMap::new(), BTreeMap::new()).1;
        let mut space = Space::new(area, BTreeSet::new());
        space.draw_by(surfaces.clone());
        let balls = [
            [5.0, 5.0, 6.0, 0.0],
            [5.0, 5.0, 6.0, 1.7],
            [8.5, 6.0, 7.0, 2.6],
            [12.0, 2.0, 15.0, 1.2],
        ];
        for (turn, ball) in balls.into_iter().enumerate() {
            let changed = read(&mut space, hills(&area, ball, 1.0));
            let mut fresh = Space::new(area, BTreeSet::new());
            fresh.draw_by(surfaces.clone());
            read(&mut fresh, hills(&area, ball, 1.0));
            assert!(space.voxels.materials() == fresh.voxels.materials());
            as_fresh(&space);
            if turn > 0 {
                assert!(matches!(changed, Read::Changed(_)), "dig {turn}");
            }
            // How deep the rock is, far from its surface, is no change.
            let deeper = read(&mut space, hills(&area, ball, 3.0));
            assert!(matches!(deeper, Read::Same));
        }
    }

    #[test]
    fn coarsened_any_solid_seals_thin_walls_and_preserves_open_slots_in_gratings() {
        let area = Area {
            min: [0, 0, 0],
            size: [64, 32, 32],
            subdivide: 1,
            coarsen: 2,
            side: 16,
            chunk: i64::from(CHUNK),
            voxel: 0.03,
        };
        let mut space = Space::new(area, BTreeSet::from([GRASS]));
        let wall = |at: [i64; 3]| {
            if at[1] == 16 || (at[0] == 31 && at[1] < 16) {
                Some(STONE)
            } else if at[0] == 31 && at[1] > 16 {
                Some(GRASS)
            } else {
                None
            }
        };
        space.change(chunks(&area, wall), BTreeMap::new(), BTreeMap::new());
        assert_eq!(space.voxels.size(), [32, 16, 16]);
        assert!(!joined(&space, [2, 2, 2], [30, 2, 2]));
        assert!(joined(&space, [2, 12, 2], [30, 12, 2]));
        assert!(
            !space.gratings.is_empty(),
            "open slot grass must remain in gratings under coarsening"
        );
        as_fresh(&space);
        assert_eq!(space.overflow(), None);
        // Overflow past MATERIALS records first aliased slot and count (STONE is slot 1 of 255).
        for slot in 1..=260_u16 {
            space.kind(1000 + slot);
        }
        assert_eq!(space.overflow(), Some((1255, 6)));
    }

    #[test]
    fn coarsened_ground_breaks_emit_every_solid_session_voxel_and_open_the_wall() {
        use super::super::stands::Whose;
        use super::super::worker::Reading;
        let area = Area {
            min: [0, 0, 0],
            size: [32, 32, 32],
            subdivide: 1,
            coarsen: 2,
            side: 16,
            chunk: i64::from(CHUNK),
            voxel: 0.03,
        };
        // 1-voxel-thick wall at x = 31 (half the 2x2x2 block [30..32, 2..4, 2..4]);
        // top half of block has open grass at x = 30 to confirm open slots are skipped.
        let mut space = Space::new(area, BTreeSet::from([GRASS]));
        let wall = |at: [i64; 3]| {
            if at[0] == 31 && (2..4).contains(&at[1]) && (2..4).contains(&at[2]) {
                Some(STONE)
            } else if at == [30, 2, 2] {
                Some(GRASS)
            } else {
                None
            }
        };
        let (pockets, _) = space.change(chunks(&area, wall), BTreeMap::new(), BTreeMap::new());
        assert_ne!(space.voxels.get([15, 1, 1]), AIR);
        let reading = Reading {
            number: 1,
            area,
            pockets,
            change: None,
            materials: space.materials().into(),
            overflow: None,
            open_slots: space.open_slots(),
            chunks: space.chunks(),
            gratings: space.gratings().clone(),
            stands: space.stands().clone(),
            reads: 1,
            cells: 1,
            microseconds: 0,
        };
        let breaks = reading.breaks_of([15, 1, 1], STONE, [1.0, 0.0, 0.0]);
        let mut addrs: Vec<[i64; 3]> = breaks
            .iter()
            .map(|b| match b.whose {
                Whose::Ground(addr) => addr,
                other => panic!("expected Ground break, got {other:?}"),
            })
            .collect();
        addrs.sort();
        assert_eq!(
            addrs,
            vec![[31, 2, 2], [31, 2, 3], [31, 3, 2], [31, 3, 3]],
            "must emit all 4 solid stone voxels and no air/open grass voxels"
        );
        for b in &breaks {
            assert_eq!(b.slot, STONE);
            let told = b.told([0.0; 3], area.fine());
            assert!((told.size - 0.03).abs() < 1e-6, "{told:?}");
        }
        // Removing the emitted voxels re-pools the block to AIR.
        let cleared = |at: [i64; 3]| {
            if addrs.contains(&at) {
                None
            } else {
                wall(at)
            }
        };
        space.change(chunks(&area, cleared), BTreeMap::new(), BTreeMap::new());
        assert_eq!(space.voxels.get([15, 1, 1]), AIR);
    }
}
