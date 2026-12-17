//! Indirect light: an irradiance probe volume the Engine bakes from the
//! renderer's own triangles and light rows, and the standard shader samples
//! as the ambient term where the volume covers a fragment (#9596, #9597).
//!
//! A product asks for one volume (`SetIndirectLight`: a box, the spacing
//! between probes, the bounces, and whether the ambient light is the sky or a
//! floor). Probes sit on a world lattice `spacing` apart over the box, so a
//! volume that moves keeps the probes it still covers. Each probe gathers
//! the radiance arriving from a Fibonacci sphere of rays, baked on worker
//! threads, or in a worker of the host's where none starts (`away.rs`), never
//! the render thread: a ray that leaves the scene sees the sky (the ambient
//! and hemisphere rows and, when the sky's light is on, its irradiance
//! harmonics); a ray that hits a surface sees its emission, its
//! albedo times the direct light rows reaching it through shadow rays, and
//! from the second pass its albedo times the probe irradiance there (one more
//! bounce per pass). Each probe keeps its irradiance as L1 spherical
//! harmonics (four RGB coefficients, cosine convolved), and a probe whose
//! rays mostly hit back faces sits inside geometry and is filled from its
//! neighbours, so the shader's trilinear sample never reads a dark hole.
//!
//! The volume is kept in 16 m bricks (`bricks.rs` layout in `Bricks`): each
//! brick's triangles have their own BVH under the brick grid a ray walks, so
//! a change rebuilds one brick's BVH and re-traces the probes of the bricks
//! it can reach (its own and one around, or a light's range), each relaxing
//! against its neighbours' current probes and uploading alone while the old
//! probes keep drawing. The volume is one RGBA16F 3D texture, the three
//! colour channels stacked along its depth (on a software adapter one
//! slab: the ambient coefficient in colour and the vertical coefficient's
//! luminance, so a fragment reads one texel instead of three), that the
//! shader samples trilinearly at the
//! surface offset along its normal, fading over one cell past the box. A change starts a bake once the scene has been still for
//! `DEBOUNCE` (or every `MAX_WAIT` while something inside keeps moving).

mod away;
mod bake;
pub(crate) mod thumb;
mod trace;

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use crate::Instant;

use glam::{IVec3, Mat4, Vec3};
use render_model::{IndirectAmbient, IndirectLightDescriptor, RenderHandle};

use crate::sky_light::SkySource;
use crate::tables::{Aabb, CpuGeometry, PartId, Reading};
use crate::{Gpu, Renderer};
use away::Away;
pub use away::{bake_indirect_light_in, BakeWorker, Baker};
use bake::{bake_brick, cells_in, dilate_region, ms, pack_region, parallel, BrickBaked, Field};
pub(crate) use thumb::{material_mean, Thumb};
use trace::{Bvh, Scene, Sky, Triangle};

/// Rays per probe: L1 is low-frequency, so few are enough.
const RAYS: u32 = 64;
/// How long the scene stays unchanged before a bake starts.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(250);
/// A scene that never stays still (something moving inside the box every
/// frame) bakes this often.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(2);
/// A lamp that only changes its colour or brightness rebakes nothing until a
/// channel is further than this from what its bricks were baked from, as a
/// share of the brighter of the two: a flame that flickers 14% about its level
/// stays within it, from its dimmest to its brightest.
const FLICKER: f32 = 0.25;
/// The sun, the sky or an ambient or hemisphere light that moves slowly
/// rebakes nothing until its light on a surface facing any way may be further
/// than this from what the volume was baked from, as a share of its brightest:
/// a sun's turn of 2.9 degrees, or a blend of skies that much further on.
const DRIFT: f32 = 0.05;
/// A light that has drifted less, then kept still this long, is baked as it
/// stands. Longer than the steps a product moves its sun by.
pub(crate) const DRIFT_OVER: Duration = Duration::from_secs(10);
/// A probe with more back-face hits than this sits inside geometry.
const BACKFACE_LIMIT: f32 = 0.25;
/// Rays and surface lookups start this far off a surface.
const SURFACE_OFFSET: f32 = 0.01;
/// The shader's normal offset, in probe spacings (`lighting.wgsl`).
const NORMAL_OFFSET: f32 = 0.3;
/// A probe whose open rays' mean direction is at least this long (a
/// hemisphere's is 0.5) is open to one side; its fill comes from there.
const OPEN_SIDE: f32 = 0.25;
/// Triangles per BVH leaf.
const LEAF: usize = 4;
/// Light rows are 16 floats (`frame.rs`).
const LIGHT_ROW: usize = 16;
/// A brick's side in metres: the unit of rebake.
pub(crate) const BRICK: f32 = 16.0;

/// What the volume reports through `engine.renderer`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IndirectLightReadout {
    /// A volume is requested.
    pub enabled: bool,
    /// Probes per axis of the volume (0 before the first bake).
    pub dims: [u32; 3],
    pub probes: u32,
    /// Probes inside geometry, filled from their neighbours.
    pub invalid: u32,
    /// Triangles in the bricks' and the outside's BVHs.
    pub triangles: u32,
    /// The last batch's wall time, collection included.
    pub bake_ms: f64,
    /// Batches of bricks baked since the renderer was made.
    pub bakes: u32,
    /// A change is waiting for the debounce, or bricks are dirty or baking.
    pub pending: bool,
    /// GPU bytes the texture holds.
    pub bytes: u64,
    /// 16 m bricks the volume is kept in.
    pub bricks: u32,
    /// Bricks dirty or baking.
    pub bricks_pending: u32,
    /// The last brick's bake wall milliseconds.
    pub brick_ms: f64,
    /// The slowest brick since the renderer was made.
    pub brick_ms_max: f64,
    /// Bricks the last batch baked.
    pub last_batch_bricks: u32,
    /// Bytes the last frame that uploaded bricks wrote to the texture.
    pub upload_bytes: u64,
    /// Samples keep to their side of the walls across their cells
    /// (`lighting.wgsl` `probe_cell_side`): hardware adapters; a software
    /// adapter's one-read encoding samples trilinearly across them.
    pub walls: bool,
}

/// The volume's grid as the frame uniform carries it: probes on the world
/// lattice `offset + k × spacing`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Grid {
    pub min: Vec3,
    pub spacing: f32,
    pub dims: [u32; 3],
    pub ambient: IndirectAmbient,
}

impl Grid {
    /// The lattice's offset from the world origin: half a spacing up to half
    /// a metre, so probes of common spacings sit clear of 1 m voxel faces.
    fn offset(spacing: f32) -> f32 {
        0.5 * spacing.min(1.0)
    }

    pub fn of(descriptor: &IndirectLightDescriptor) -> Self {
        let spacing = descriptor.spacing;
        let offset = Self::offset(spacing);
        let mut min = Vec3::ZERO;
        let mut dims = [0; 3];
        for axis in 0..3 {
            let lo = f64::from(descriptor.center[axis] - descriptor.extent[axis]);
            let hi = f64::from(descriptor.center[axis] + descriptor.extent[axis]);
            let k0 = ((lo - f64::from(offset)) / f64::from(spacing)).ceil() as i64;
            let k1 = (((hi - f64::from(offset)) / f64::from(spacing)).floor() as i64)
                .max(k0.saturating_add(1));
            // Saturating: a lattice too wide for its counts reads as the
            // most probes, never wraps.
            dims[axis] = u32::try_from(k1.saturating_sub(k0).saturating_add(1)).unwrap_or(u32::MAX);
            min[axis] = (f64::from(offset) + k0 as f64 * f64::from(spacing)) as f32;
        }
        Self {
            min,
            spacing,
            dims,
            ambient: descriptor.ambient,
        }
    }

    /// The lattice index of the first probe on each axis.
    pub fn lattice(&self) -> [i64; 3] {
        let offset = Self::offset(self.spacing);
        [0, 1, 2].map(|axis| ((self.min[axis] - offset) / self.spacing).round() as i64)
    }

    /// The frame uniform's two rows: origin and spacing; dims and mode (0
    /// off, 1 the ambient light is the sky, 2 a floor; 3 and 4 the same
    /// with the one-slab encoding).
    pub fn uniform(grid: Option<&Grid>, compact: bool) -> [f32; 8] {
        match grid {
            None => [0.0; 8],
            Some(grid) => [
                grid.min.x,
                grid.min.y,
                grid.min.z,
                grid.spacing,
                grid.dims[0] as f32,
                grid.dims[1] as f32,
                grid.dims[2] as f32,
                match grid.ambient {
                    IndirectAmbient::Sky => 1.0,
                    IndirectAmbient::Floor => 2.0,
                } + if compact { 2.0 } else { 0.0 },
            ],
        }
    }

    pub fn probes(&self) -> usize {
        (self.dims[0] * self.dims[1] * self.dims[2]) as usize
    }

    pub fn index(&self, [x, y, z]: [u32; 3]) -> usize {
        ((z * self.dims[1] + y) * self.dims[0] + x) as usize
    }

    pub fn coords(&self, index: usize) -> [u32; 3] {
        let index = index as u32;
        let x = index % self.dims[0];
        let y = index / self.dims[0] % self.dims[1];
        let z = index / (self.dims[0] * self.dims[1]);
        [x, y, z]
    }

    pub fn position(&self, [x, y, z]: [u32; 3]) -> Vec3 {
        self.min + Vec3::new(x as f32, y as f32, z as f32) * self.spacing
    }

    #[cfg(test)]
    pub fn max(&self) -> Vec3 {
        self.position([self.dims[0] - 1, self.dims[1] - 1, self.dims[2] - 1])
    }
}

/// The volume's 16 m bricks: world-aligned cells over the grid, each with
/// the probe indices it holds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Bricks {
    /// The first cell on each axis, in bricks from the world origin.
    pub b0: [i64; 3],
    /// Cells per axis.
    pub nb: [u32; 3],
    /// Each brick's inclusive probe index range per axis.
    pub ranges: Vec<[[u32; 2]; 3]>,
}

impl Bricks {
    pub fn of(grid: &Grid) -> Self {
        let mut b0 = [0; 3];
        let mut nb = [0; 3];
        let mut axis_ranges: [Vec<[u32; 2]>; 3] = Default::default();
        for axis in 0..3 {
            let cell_of = |i: u32| {
                let position = f64::from(grid.min[axis]) + f64::from(i) * f64::from(grid.spacing);
                (position / f64::from(BRICK)).floor() as i64
            };
            let first = cell_of(0);
            let last = cell_of(grid.dims[axis] - 1);
            b0[axis] = first;
            nb[axis] = (last - first + 1) as u32;
            let mut ranges = vec![[u32::MAX, 0]; nb[axis] as usize];
            for i in 0..grid.dims[axis] {
                let cell = (cell_of(i) - first) as usize;
                ranges[cell][0] = ranges[cell][0].min(i);
                ranges[cell][1] = ranges[cell][1].max(i);
            }
            axis_ranges[axis] = ranges;
        }
        let mut ranges = Vec::with_capacity((nb[0] * nb[1] * nb[2]) as usize);
        for bz in 0..nb[2] {
            for by in 0..nb[1] {
                for bx in 0..nb[0] {
                    ranges.push([
                        axis_ranges[0][bx as usize],
                        axis_ranges[1][by as usize],
                        axis_ranges[2][bz as usize],
                    ]);
                }
            }
        }
        Self { b0, nb, ranges }
    }

    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    /// A brick by its cell coordinates relative to the first cell.
    pub fn index_of(&self, cell: IVec3) -> usize {
        ((cell.z as u32 * self.nb[1] + cell.y as u32) * self.nb[0] + cell.x as u32) as usize
    }

    pub fn coords(&self, index: usize) -> [u32; 3] {
        let index = index as u32;
        [
            index % self.nb[0],
            index / self.nb[0] % self.nb[1],
            index / (self.nb[0] * self.nb[1]),
        ]
    }

    /// A brick's world cell.
    pub fn cell(&self, index: usize) -> [i64; 3] {
        let c = self.coords(index);
        [0, 1, 2].map(|axis| self.b0[axis] + i64::from(c[axis]))
    }

    pub fn cell_box(&self, index: usize) -> (Vec3, Vec3) {
        let cell = self.cell(index);
        let min = Vec3::new(cell[0] as f32, cell[1] as f32, cell[2] as f32) * BRICK;
        (min, min + Vec3::splat(BRICK))
    }

    /// The box every brick together covers.
    pub fn world_bounds(&self) -> (Vec3, Vec3) {
        let min = Vec3::new(self.b0[0] as f32, self.b0[1] as f32, self.b0[2] as f32) * BRICK;
        (
            min,
            min + Vec3::new(self.nb[0] as f32, self.nb[1] as f32, self.nb[2] as f32) * BRICK,
        )
    }

    /// The bricks whose cells overlap `min..=max`.
    pub fn touching(&self, min: Vec3, max: Vec3) -> Vec<usize> {
        let mut lo = [0; 3];
        let mut hi = [0; 3];
        for axis in 0..3 {
            let last = self.b0[axis] + i64::from(self.nb[axis]) - 1;
            let first = ((min[axis] / BRICK).floor() as i64).clamp(self.b0[axis], last);
            let end = ((max[axis] / BRICK).floor() as i64).clamp(self.b0[axis], last);
            if max[axis] < self.b0[axis] as f32 * BRICK || min[axis] >= (last + 1) as f32 * BRICK {
                return Vec::new();
            }
            lo[axis] = (first - self.b0[axis]) as u32;
            hi[axis] = (end - self.b0[axis]) as u32;
        }
        let mut out = Vec::new();
        for bz in lo[2]..=hi[2] {
            for by in lo[1]..=hi[1] {
                for bx in lo[0]..=hi[0] {
                    out.push(self.index_of(IVec3::new(bx as i32, by as i32, bz as i32)));
                }
            }
        }
        out
    }
}

/// One brick's bake state.
#[derive(Clone, Default)]
struct BrickState {
    /// The BVH over the triangles in the brick's cell; `None` when empty or
    /// not built yet.
    blas: Option<Arc<Bvh>>,
    blas_dirty: bool,
    /// Its BVH is being rebuilt.
    rebuilding: bool,
    probes_dirty: bool,
    /// Baked at least once since the volume was made or scrolled over it.
    baked: bool,
    /// Bricks of this cell being baked.
    in_flight: bool,
    ms: f64,
}

/// The requested volume on the CPU: its grid, bricks and probes, and what
/// is dirty.
pub(crate) struct Volume {
    request: IndirectLightDescriptor,
    grid: Grid,
    bricks: Bricks,
    states: Vec<BrickState>,
    field: Field,
    /// The BVH over triangles that reach beyond the bricks, also those that
    /// cross their edge: a ray that has left the bricks meets them there.
    outside: Option<Arc<Bvh>>,
    outside_dirty: bool,
    /// Every brick has been baked at least once: the shader may read the
    /// volume. A scroll keeps it, drawing the new bricks' placeholders.
    complete: bool,
}

/// Whether a row is a point or spot light's.
fn is_lamp(row: &[f32; LIGHT_ROW]) -> bool {
    matches!(row[3] as u32, 3 | 4)
}

/// Whether `row` differs from `baked`, the row a light's bricks were baked
/// from, by no more than a flame's flicker.
fn flickers(baked: &[f32; LIGHT_ROW], row: &[f32; LIGHT_ROW]) -> bool {
    let (was, is) = (&baked[..3], &row[..3]);
    let brightest = was.iter().chain(is).copied().fold(0.0, f32::max);
    is_lamp(row)
        && baked[3..] == row[3..]
        && was
            .iter()
            .zip(is)
            .all(|(was, is)| (was - is).abs() <= FLICKER * brightest)
}

/// Whether the light `row` of the sun, the sky or the surroundings is within
/// `DRIFT` of `baked`, the row the volume was baked from.
fn drifts(baked: &[f32; LIGHT_ROW], row: &[f32; LIGHT_ROW]) -> bool {
    if is_lamp(row) || baked[3] != row[3] {
        return false;
    }
    let (was, is) = (&baked[..3], &row[..3]);
    let brightest = was.iter().chain(is).copied().fold(0.0, f32::max);
    if row[3] as u32 == 2 {
        // The most a surface facing any way can gain or lose of a channel.
        let (from, to) = (Vec3::from_slice(&baked[8..]), Vec3::from_slice(&row[8..]));
        return (was.iter().zip(is))
            .all(|(was, is)| (from * *was - to * *is).length() <= DRIFT * brightest);
    }
    // A hemisphere's ground colour follows; an ambient row has none.
    (baked.iter().zip(row)).all(|(was, is)| (was - is).abs() <= DRIFT * brightest)
}

/// The sky whose light the bake reads: what it is built from, and its mean
/// colour at its intensity, where that is known.
#[derive(Clone, PartialEq)]
pub(crate) struct BakedSky {
    source: SkySource,
    level: Option<[f32; 3]>,
}

impl BakedSky {
    /// Whether `now` is within `DRIFT` of this one.
    fn drifts(&self, now: &Self) -> bool {
        let near = match (&self.source, &now.source) {
            (SkySource::Color(_), SkySource::Color(_)) => true,
            (
                SkySource::Panorama {
                    first,
                    second,
                    amount,
                },
                SkySource::Panorama {
                    first: now_first,
                    second: now_second,
                    amount: now_amount,
                },
            ) => (first, second) == (now_first, now_second) && (amount - now_amount).abs() <= DRIFT,
            _ => false,
        };
        let (Some(was), Some(is)) = (self.level, now.level) else {
            return false;
        };
        let brightest = was.iter().chain(&is).copied().fold(0.0, f32::max);
        near && (was.iter().zip(&is)).all(|(was, is)| (was - is).abs() <= DRIFT * brightest)
    }
}

/// What a batch has to do, taken from the dirty flags.
pub(crate) struct Work {
    rebuild: Vec<usize>,
    bake: Vec<usize>,
    outside: bool,
}

impl Volume {
    fn new(request: IndirectLightDescriptor) -> Self {
        let grid = Grid::of(&request);
        let bricks = Bricks::of(&grid);
        let states = vec![
            BrickState {
                blas_dirty: true,
                probes_dirty: true,
                ..BrickState::default()
            };
            bricks.len()
        ];
        Self {
            request,
            grid,
            bricks,
            states,
            field: Field::new(grid),
            outside: None,
            outside_dirty: true,
            complete: false,
        }
    }

    /// Whether `request` keeps this volume's lattice: only its centre moved.
    fn same_lattice(&self, request: &IndirectLightDescriptor) -> bool {
        self.request.spacing == request.spacing
            && self.request.extent == request.extent
            && self.request.bounces == request.bounces
            && self.request.ambient == request.ambient
    }

    /// The volume moved to `request`: probes keep their world positions and
    /// values, bricks their BVHs, and a probe new to the volume takes the
    /// nearest old probe's value until its brick bakes.
    fn scrolled(&self, request: IndirectLightDescriptor) -> Self {
        let mut next = Self::new(request);
        let old = &self.grid;
        let new = &next.grid;
        let (old_k, new_k) = (old.lattice(), new.lattice());
        let delta = [0, 1, 2].map(|axis| new_k[axis] - old_k[axis]);
        let mut carried = vec![false; new.probes()];
        for (index, carried) in carried.iter_mut().enumerate() {
            let coords = new.coords(index);
            let mut old_coords = [0; 3];
            let mut inside = true;
            for axis in 0..3 {
                let k = i64::from(coords[axis]) + delta[axis];
                inside &= (0..i64::from(old.dims[axis])).contains(&k);
                old_coords[axis] = k.clamp(0, i64::from(old.dims[axis]) - 1) as u32;
            }
            let from = old.index(old_coords);
            next.field.sh[index] = self.field.sh[from];
            if inside {
                next.field.raw_valid[index] = self.field.raw_valid[from];
                next.field.filled[index] = self.field.filled[from];
                next.field.opens[index] = self.field.opens[from];
                next.field.exits[index] = self.field.exits[from];
                next.field.reach[index] = self.field.reach[from];
                *carried = true;
            } else {
                next.field.filled[index] = self.field.filled[from];
            }
        }
        let by_cell: HashMap<[i64; 3], &BrickState> = (0..self.bricks.len())
            .map(|index| (self.bricks.cell(index), &self.states[index]))
            .collect();
        for index in 0..next.bricks.len() {
            let range = next.bricks.ranges[index];
            let all_carried = cells_in(range)
                .into_iter()
                .all(|cell| carried[new.index(cell)]);
            let state = &mut next.states[index];
            if let Some(old) = by_cell.get(&next.bricks.cell(index)) {
                state.blas = old.blas.clone();
                // What the batch that stops here had not finished is still
                // to do.
                state.blas_dirty = old.blas_dirty || old.rebuilding;
                state.baked = old.baked && all_carried;
                state.probes_dirty = !state.baked || old.probes_dirty || old.in_flight;
            }
        }
        next.outside = self.outside.clone();
        next.outside_dirty = true;
        next.complete = self.complete;
        next
    }

    /// A change within `min..=max`: the bricks it touches rebuild their
    /// BVHs, those plus one around rebake, and the outside rebuilds when
    /// the box reaches past the bricks.
    fn mark_bounds(&mut self, min: Vec3, max: Vec3) -> bool {
        let mut marked = false;
        for brick in self.bricks.touching(min, max) {
            self.states[brick].blas_dirty = true;
            marked = true;
        }
        for brick in self
            .bricks
            .touching(min - Vec3::splat(BRICK), max + Vec3::splat(BRICK))
        {
            self.states[brick].probes_dirty = true;
            marked = true;
        }
        let (lo, hi) = self.bricks.world_bounds();
        if min.cmplt(lo).any() || max.cmpgt(hi).any() {
            self.outside_dirty = true;
            marked = true;
        }
        marked
    }

    /// The bricks a light row reaches: those within its range and one
    /// around, or every brick for an unbounded or global light.
    fn lit_by(&self, row: &[f32; LIGHT_ROW]) -> Vec<usize> {
        let range = row[7];
        if is_lamp(row) && range > 0.0 {
            let position = Vec3::new(row[4], row[5], row[6]);
            let reach = Vec3::splat(range + BRICK);
            self.bricks.touching(position - reach, position + reach)
        } else {
            (0..self.bricks.len()).collect()
        }
    }

    /// A light changed: the bricks it reaches rebake.
    fn mark_light(&mut self, row: &[f32; LIGHT_ROW]) {
        for brick in self.lit_by(row) {
            self.states[brick].probes_dirty = true;
        }
    }

    /// Every brick rebakes, from the trees there are.
    fn mark_probes(&mut self) {
        for state in &mut self.states {
            state.probes_dirty = true;
        }
    }

    /// Whether the next batch bakes every brick.
    fn all_dirty(&self) -> bool {
        self.states.iter().all(|state| state.probes_dirty)
    }

    fn pending_bricks(&self) -> u32 {
        self.states
            .iter()
            .filter(|state| state.probes_dirty || state.in_flight)
            .count() as u32
    }

    /// Take what is dirty, clearing the flags; `None` when nothing is.
    fn take_work(&mut self) -> Option<Work> {
        let mut work = Work {
            rebuild: Vec::new(),
            bake: Vec::new(),
            outside: std::mem::take(&mut self.outside_dirty),
        };
        for (index, state) in self.states.iter_mut().enumerate() {
            if std::mem::take(&mut state.blas_dirty) {
                state.rebuilding = true;
                work.rebuild.push(index);
            }
            if std::mem::take(&mut state.probes_dirty) {
                state.in_flight = true;
                work.bake.push(index);
            }
        }
        (!work.rebuild.is_empty() || !work.bake.is_empty() || work.outside).then_some(work)
    }
}

/// When the next bake starts.
#[derive(Default)]
struct Schedule {
    /// When changes inside the box were first and last seen since the last
    /// bake started.
    dirty: Option<(Instant, Instant)>,
    /// When a light of the sky last drifted, since what it drifted to was
    /// last marked.
    drifted: Option<Instant>,
}

impl Schedule {
    /// Whether a light of the sky drifted and has kept still for `still`
    /// since; once.
    fn drift_over(&mut self, now: Instant, still: Duration) -> bool {
        let over = (self.drifted).is_some_and(|last| now.duration_since(last) >= still);
        if over {
            self.drifted = None;
        }
        over
    }

    fn touch(&mut self, now: Instant) {
        let first = self.dirty.map_or(now, |(first, _)| first);
        self.dirty = Some((first, now));
    }

    /// The scene has been still for `DEBOUNCE`, or has kept changing for
    /// `MAX_WAIT`.
    fn due(&self, now: Instant) -> bool {
        self.dirty.is_some_and(|(first, last)| {
            now.duration_since(last) >= DEBOUNCE || now.duration_since(first) >= MAX_WAIT
        })
    }
}

/// A part's triangles as a batch reads them: its mesh, where it is, and
/// its surface. The worker places them, so the render thread only names
/// the parts.
#[derive(Clone)]
pub(crate) struct Source {
    cpu: Arc<CpuGeometry>,
    first: usize,
    end: usize,
    model: Mat4,
    mirrored: bool,
    albedo: Vec3,
    emission: Vec3,
    two_sided: bool,
    /// Its world bounds; empty when not known, which no box leaves out.
    bounds: Aabb,
}

impl Source {
    /// Whether any of its triangles may overlap `min..=max`.
    fn touches(&self, min: Vec3, max: Vec3) -> bool {
        self.bounds.is_empty()
            || (self.bounds.min.cmple(max).all() && self.bounds.max.cmpge(min).all())
    }

    /// Whether every triangle lies within `min..=max`.
    fn within(&self, min: Vec3, max: Vec3) -> bool {
        !self.bounds.is_empty()
            && self.bounds.min.cmpge(min).all()
            && self.bounds.max.cmple(max).all()
    }

    /// Its triangles in world space that `keep` admits.
    fn triangles(&self, keep: impl Fn(&Triangle) -> bool, out: &mut Vec<Triangle>) {
        for corner in self.cpu.indices[self.first..self.end].as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|k| {
                self.model
                    .transform_point3(self.cpu.positions[corner[k] as usize])
            });
            // Mirrored parts wind the other way.
            let (b, c) = if self.mirrored { (c, b) } else { (b, c) };
            let e1 = b - a;
            let e2 = c - a;
            let normal = e1.cross(e2);
            if normal.length_squared() <= 0.0 {
                continue;
            }
            let triangle = Triangle {
                v0: a,
                e1,
                e2,
                normal: normal.normalize(),
                albedo: self.albedo,
                emission: self.emission,
                two_sided: self.two_sided,
            };
            if keep(&triangle) {
                out.push(triangle);
            }
        }
    }
}

/// Everything a batch of bricks needs, collected on the render thread.
pub(crate) struct Batch {
    /// The renderer's scene generation the batch reads.
    generation: u64,
    grid: Grid,
    bricks: Bricks,
    bounces: u32,
    /// Bricks whose BVH to rebuild from their cells' triangles.
    rebuild: Vec<usize>,
    /// Every brick's current BVH.
    blas: Vec<Option<Arc<Bvh>>>,
    outside: Option<Arc<Bvh>>,
    /// The outside rebuilds from the triangles that reach beyond the bricks.
    outside_rebuild: bool,
    /// The parts whose triangles the rebuilds may take.
    sources: Vec<Source>,
    /// Bricks to bake.
    bake: Vec<usize>,
    /// The world's light rows (`frame.rs` `light_row`).
    rows: Vec<f32>,
    sky: Sky,
    /// The volume's probes as the batch starts: what bounces read beyond
    /// the brick being baked.
    snapshot: Arc<Field>,
    collect_ms: f64,
}

/// What a batch sends back, brick by brick.
enum BrickResult {
    Blas {
        brick: usize,
        blas: Option<Arc<Bvh>>,
    },
    Outside {
        blas: Option<Arc<Bvh>>,
    },
    Baked {
        brick: usize,
        baked: BrickBaked,
    },
    Done {
        ms: f64,
        /// Triangles in the batch's BVHs.
        triangles: u32,
    },
}

/// Run a batch: rebuild the BVHs, then bake its bricks one after another.
/// `emit` answers whether the batch is still wanted; once it is not, the
/// batch stops at the next brick.
fn run_batch(batch: Batch, emit: &mut dyn FnMut(BrickResult) -> bool) {
    let started = Instant::now();
    let mut blas = batch.blas;
    let mut rebuilt: Vec<(usize, Option<Arc<Bvh>>)> =
        batch.rebuild.iter().map(|brick| (*brick, None)).collect();
    parallel(&mut rebuilt, |(brick, built)| {
        let (min, max) = batch.bricks.cell_box(*brick);
        let mut triangles = Vec::new();
        for source in batch
            .sources
            .iter()
            .filter(|source| source.touches(min, max))
        {
            source.triangles(|t| t.touches(min, max), &mut triangles);
        }
        *built = (!triangles.is_empty()).then(|| Arc::new(Bvh::build(triangles)));
    });
    for (brick, built) in rebuilt {
        blas[brick] = built.clone();
        if !emit(BrickResult::Blas { brick, blas: built }) {
            return;
        }
    }
    let mut outside = batch.outside;
    if batch.outside_rebuild {
        let (min, max) = batch.bricks.world_bounds();
        let mut triangles = Vec::new();
        for source in batch
            .sources
            .iter()
            .filter(|source| !source.within(min, max))
        {
            source.triangles(|t| !t.within(min, max), &mut triangles);
        }
        outside = (!triangles.is_empty()).then(|| Arc::new(Bvh::build(triangles)));
        if !emit(BrickResult::Outside {
            blas: outside.clone(),
        }) {
            return;
        }
    }
    let scene = Scene {
        bricks: batch.bricks,
        blas,
        outside,
    };
    for brick in batch.bake {
        let baked = bake_brick(
            &scene,
            &batch.grid,
            scene.bricks.ranges[brick],
            batch.bounces,
            &batch.rows,
            &batch.sky,
            &batch.snapshot,
        );
        if !emit(BrickResult::Baked { brick, baked }) {
            return;
        }
    }
    let blas = scene.blas.iter().chain([&scene.outside]).flatten();
    emit(BrickResult::Done {
        ms: batch.collect_ms + ms(started),
        triangles: blas.map(|blas| blas.len()).sum::<usize>() as u32,
    });
}

/// Where a batch is being baked; dropping it stops the batch.
enum Job {
    Thread(Receiver<BrickResult>),
    /// In the host's worker ([`ProbeVolume::away`]).
    Away,
}

/// The volume on the GPU, and the bakes that keep it current.
pub(crate) struct ProbeVolume {
    texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    texture_dims: [u32; 3],
    /// One slab instead of three: on a software adapter, where each
    /// filtered read costs a share of the frame.
    compact: bool,
    volume: Option<Volume>,
    schedule: Schedule,
    /// The scene generation the last batch started from.
    baked_generation: u64,
    /// The batch being baked.
    job: Option<Job>,
    /// The host's worker that bakes, from the first bake in it on.
    away: Option<Away>,
    /// Bricks the running batch has baked so far.
    batch_bricks: u32,
    /// The row each retained world light's bricks were last baked from, or
    /// are marked to bake from, and the neutral rig's rows: a change marks the
    /// bricks the old and the new row reach.
    pub light_rows: HashMap<RenderHandle, [f32; LIGHT_ROW]>,
    pub rig_rows: Vec<f32>,
    /// The sky the volume follows, as `light_rows` keeps the lights.
    followed_sky: Option<BakedSky>,
    /// The sky light's intensity and irradiance the last batch of every brick
    /// read: one that bakes fewer bakes them by the same.
    sky_light: Option<(f32, [[f32; 4]; 9])>,
    readout: IndirectLightReadout,
    /// Bytes uploaded since the frame began.
    frame_upload: u64,
}

impl ProbeVolume {
    pub fn new(gpu: &Gpu) -> Self {
        let compact = gpu.adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        let (texture, view) = texture(gpu, [1, 1, 1], slabs(compact));
        Self {
            texture,
            view,
            compact,
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu probes"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            texture_dims: [1, 1, 1],
            volume: None,
            schedule: Schedule::default(),
            baked_generation: 0,
            job: None,
            away: None,
            batch_bricks: 0,
            light_rows: HashMap::new(),
            rig_rows: Vec::new(),
            followed_sky: None,
            sky_light: None,
            readout: IndirectLightReadout::default(),
            frame_upload: 0,
        }
    }

    pub fn readout(&self) -> IndirectLightReadout {
        let pending_bricks = self.volume.as_ref().map_or(0, Volume::pending_bricks);
        IndirectLightReadout {
            pending: self.schedule.dirty.is_some() || self.job.is_some() || pending_bricks > 0,
            bricks_pending: pending_bricks,
            walls: self.readout.enabled && !self.compact,
            ..self.readout
        }
    }

    /// The frame uniform's rows: the grid once every brick has baked, and
    /// its encoding.
    pub fn uniform(&self) -> [f32; 8] {
        let grid = self
            .volume
            .as_ref()
            .filter(|volume| volume.complete)
            .map(|volume| &volume.grid);
        Grid::uniform(grid, self.compact)
    }

    /// A change inside the volume (or to the request) was seen now.
    pub fn touch(&mut self, now: Instant) {
        self.schedule.touch(now);
    }

    /// Whether a batch should start now and none is running.
    pub fn due(&self, now: Instant) -> bool {
        self.job.is_none() && self.schedule.due(now)
    }

    /// Whether the scene has changed since the last batch started.
    pub fn stale(&self, generation: u64) -> bool {
        self.baked_generation != generation
    }

    /// The frame began: the frame before is the last one, uploads or none.
    pub fn begin_frame(&mut self) {
        self.readout.upload_bytes = self.frame_upload;
        self.frame_upload = 0;
    }

    /// Request a volume, move the one there is, or with `None` drop it.
    /// Returns whether the frame bind group must be rebuilt (the texture
    /// changed).
    pub fn request(&mut self, gpu: &Gpu, descriptor: Option<IndirectLightDescriptor>) -> bool {
        let Some(descriptor) = descriptor else {
            return self.clear(gpu);
        };
        if self
            .volume
            .as_ref()
            .is_some_and(|volume| volume.request == descriptor)
        {
            return false;
        }
        let volume = match &self.volume {
            Some(old) if old.same_lattice(&descriptor) => old.scrolled(descriptor),
            _ => Volume::new(descriptor),
        };
        // A running batch belongs to the old grid.
        self.job = None;
        self.batch_bricks = 0;
        let rebind = self.ensure_texture(gpu, volume.grid.dims);
        let complete = volume.complete;
        self.volume = Some(volume);
        if complete {
            // The moved volume keeps drawing from what it carried.
            let dims = self.texture_dims;
            self.upload_region(gpu, [0, 0, 0], [dims[0] - 1, dims[1] - 1, dims[2] - 1]);
        }
        self.readout.enabled = true;
        self.readout.dims = self.texture_dims;
        self.readout.probes = self.volume.as_ref().map_or(0, |v| v.grid.probes() as u32);
        self.readout.bricks = self.volume.as_ref().map_or(0, |v| v.bricks.len() as u32);
        self.readout.bytes = texture_bytes(self.texture_dims, slabs(self.compact));
        self.schedule.touch(Instant::now());
        rebind
    }

    fn ensure_texture(&mut self, gpu: &Gpu, dims: [u32; 3]) -> bool {
        if self.texture_dims == dims {
            return false;
        }
        let (texture, view) = texture(gpu, dims, slabs(self.compact));
        self.texture = texture;
        self.view = view;
        self.texture_dims = dims;
        true
    }

    /// A retained change within `min..=max`.
    pub fn mark_bounds(&mut self, min: Vec3, max: Vec3) -> bool {
        self.volume
            .as_mut()
            .is_some_and(|volume| volume.mark_bounds(min, max))
    }

    /// A light changed and lights the world with `row` now (`None`: not at
    /// all): the bricks within reach of its old and new row rebake, unless it
    /// only flickers or drifts.
    pub fn mark_light(&mut self, handle: RenderHandle, row: Option<[f32; LIGHT_ROW]>) -> bool {
        let Some(volume) = self.volume.as_mut() else {
            return false;
        };
        let old = self.light_rows.get(&handle).copied();
        if old == row {
            return false;
        }
        if let (Some(old), Some(row)) = (&old, &row) {
            if drifts(old, row) {
                self.schedule.drifted = Some(Instant::now());
                return false;
            }
            if flickers(old, row) {
                return false;
            }
        }
        match row {
            Some(row) => self.light_rows.insert(handle, row),
            None => self.light_rows.remove(&handle),
        };
        for row in old.iter().chain(&row) {
            volume.mark_light(row);
        }
        true
    }

    /// The rows a batch of the bricks `bake` bakes from, given the world
    /// lights' rows now in order of their handles. A light whose bricks are
    /// not all among them lights these by the row it has, as the others are:
    /// every brick of a light holds one level, which a flicker or a slow
    /// fade is measured from.
    fn bakes_from(
        &mut self,
        mut rows: Vec<(RenderHandle, [f32; LIGHT_ROW])>,
        bake: &[usize],
    ) -> Vec<(RenderHandle, [f32; LIGHT_ROW])> {
        let Some(volume) = &self.volume else {
            return rows;
        };
        let mut baking = vec![false; volume.bricks.len()];
        for brick in bake {
            baking[*brick] = true;
        }
        let whole = |row: &[f32; LIGHT_ROW]| {
            let bricks = volume.lit_by(row);
            bricks.into_iter().all(|brick| baking[brick])
        };
        self.light_rows.retain(|handle, row| {
            let lit = rows.binary_search_by_key(handle, |(handle, _)| *handle);
            lit.is_ok() || !whole(row)
        });
        for (handle, row) in &mut rows {
            match self.light_rows.get(handle) {
                Some(kept) if !(whole(row) && whole(kept)) => *row = *kept,
                None if !whole(row) => {}
                _ => {
                    self.light_rows.insert(*handle, *row);
                }
            }
        }
        rows
    }

    /// The neutral rig's rows now: if they changed, the bricks within reach
    /// of the old and new rows rebake.
    pub fn mark_rig(&mut self, rows: Vec<f32>) -> bool {
        if rows == self.rig_rows {
            return false;
        }
        let Some(volume) = self.volume.as_mut() else {
            return false;
        };
        for row in self.rig_rows.as_chunks::<LIGHT_ROW>().0 {
            volume.mark_light(row);
        }
        for row in rows.as_chunks::<LIGHT_ROW>().0 {
            volume.mark_light(row);
        }
        self.rig_rows = rows;
        true
    }

    /// The light of the sky changed: every brick rebakes.
    pub fn mark_probes(&mut self) -> bool {
        match self.volume.as_mut() {
            Some(volume) => {
                volume.mark_probes();
                true
            }
            None => false,
        }
    }

    /// Start `batch` on a worker thread.
    pub fn start(&mut self, batch: Batch) {
        self.schedule.dirty = None;
        self.baked_generation = batch.generation;
        self.batch_bricks = 0;
        self.away = self.away.take().or_else(Away::new);
        if let Some(away) = &mut self.away {
            away.start(batch);
            self.job = Some(Job::Away);
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.job = Some(Job::Thread(receiver));
        let spawned = std::thread::Builder::new()
            .name("rusty-probe-bake".to_owned())
            .spawn(move || {
                run_batch(batch, &mut |result| sender.send(result).is_ok());
            });
        if spawned.is_err() {
            // The batch is dropped: the volume stays as it was.
            self.job = None;
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                crate::gpu::report(
                    "render-wgpu: the indirect light volume does not bake: its thread could not start",
                );
            });
        }
    }

    /// Nothing was dirty after all: the debounce is over.
    pub fn settle(&mut self) {
        self.schedule.dirty = None;
    }

    /// Take the finished bricks of the running batch and upload them.
    pub fn poll(&mut self, gpu: &Gpu) {
        loop {
            let result = match &self.job {
                Some(Job::Thread(results)) => match results.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.job = None;
                        None
                    }
                    Err(mpsc::TryRecvError::Empty) => None,
                },
                Some(Job::Away) => self.away.as_mut().and_then(Away::take),
                None => None,
            };
            let Some(result) = result else { return };
            self.absorb(gpu, result);
        }
    }

    /// Run `batch` inline, on this thread's workers, and upload it: for
    /// tools and tests that want the volume before the next frame.
    pub fn bake_now(&mut self, gpu: &Gpu, batch: Batch) {
        self.schedule.dirty = None;
        self.baked_generation = batch.generation;
        self.job = None;
        self.batch_bricks = 0;
        let mut results = Vec::new();
        run_batch(batch, &mut |result| {
            results.push(result);
            true
        });
        for result in results {
            self.absorb(gpu, result);
        }
    }

    fn absorb(&mut self, gpu: &Gpu, result: BrickResult) {
        let Some(volume) = self.volume.as_mut() else {
            return;
        };
        match result {
            BrickResult::Blas { brick, blas } => {
                let state = &mut volume.states[brick];
                state.blas = blas;
                state.rebuilding = false;
            }
            BrickResult::Outside { blas } => volume.outside = blas,
            BrickResult::Baked { brick, baked } => {
                let range = volume.bricks.ranges[brick];
                for (local, cell) in cells_in(range).into_iter().enumerate() {
                    let index = volume.grid.index(cell);
                    volume.field.sh[index] = baked.sh[local];
                    volume.field.raw_valid[index] = baked.raw_valid[local];
                    volume.field.filled[index] = baked.raw_valid[local];
                    volume.field.opens[index] = baked.opens[local];
                    volume.field.exits[index] = baked.exits[local];
                    volume.field.reach[index] = baked.reach[local];
                }
                let dims = volume.grid.dims;
                let lo = [0, 1, 2].map(|axis| range[axis][0].saturating_sub(1));
                let hi = [0, 1, 2].map(|axis| (range[axis][1] + 1).min(dims[axis] - 1));
                dilate_region(&mut volume.field, lo, hi);
                let state = &mut volume.states[brick];
                state.baked = true;
                state.in_flight = false;
                state.ms = baked.ms;
                self.readout.brick_ms = baked.ms;
                self.readout.brick_ms_max = self.readout.brick_ms_max.max(baked.ms);
                self.batch_bricks += 1;
                self.upload_region(gpu, lo, hi);
            }
            BrickResult::Done { ms, triangles } => {
                self.job = None;
                let volume = self.volume.as_mut().expect("checked above");
                volume.complete = volume.states.iter().all(|state| state.baked);
                self.readout.bake_ms = ms;
                self.readout.bakes += 1;
                self.readout.last_batch_bricks = self.batch_bricks;
                self.readout.invalid = volume
                    .field
                    .raw_valid
                    .iter()
                    .filter(|valid| !**valid)
                    .count() as u32;
                self.readout.triangles = triangles;
            }
        }
    }

    /// Write the probes of `lo..=hi` to the texture.
    fn upload_region(&mut self, gpu: &Gpu, lo: [u32; 3], hi: [u32; 3]) {
        let Some(volume) = self.volume.as_ref() else {
            return;
        };
        let texels = pack_region(&volume.field, lo, hi, self.compact);
        let extent = [0, 1, 2].map(|axis| hi[axis] - lo[axis] + 1);
        let per_channel = (extent[0] * extent[1] * extent[2] * 4) as usize;
        let depth = self.texture_dims[2];
        for channel in 0..slabs(self.compact) {
            let block =
                &texels[channel as usize * per_channel..(channel as usize + 1) * per_channel];
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: lo[0],
                        y: lo[1],
                        z: channel * depth + lo[2],
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(block),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(extent[0] * 8),
                    rows_per_image: Some(extent[1]),
                },
                wgpu::Extent3d {
                    width: extent[0],
                    height: extent[1],
                    depth_or_array_layers: extent[2],
                },
            );
        }
        self.frame_upload += (texels.len() * 2) as u64;
    }

    /// Drop the volume (the request went away). Returns whether the frame
    /// bind group must be rebuilt.
    pub fn clear(&mut self, gpu: &Gpu) -> bool {
        self.schedule.dirty = None;
        self.job = None;
        self.away = None;
        let had = self.volume.take().is_some();
        let rebind = self.ensure_texture(gpu, [1, 1, 1]);
        self.light_rows.clear();
        self.rig_rows.clear();
        self.readout = IndirectLightReadout {
            bakes: self.readout.bakes,
            brick_ms_max: self.readout.brick_ms_max,
            ..IndirectLightReadout::default()
        };
        had && rebind
    }
}

/// Texels a probe takes: one per colour channel and one for its cell's
/// walls, or one in the compact encoding, which keeps no walls.
fn slabs(compact: bool) -> u32 {
    if compact {
        1
    } else {
        4
    }
}

fn texture_bytes(dims: [u32; 3], slabs: u32) -> u64 {
    u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2]) * 8 * u64::from(slabs)
}

/// One RGBA16F 3D texture of `dims` probes, `slabs` texels a probe stacked
/// along its depth.
fn texture(gpu: &Gpu, dims: [u32; 3], slabs: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render-wgpu probes"),
        size: wgpu::Extent3d {
            width: dims[0],
            height: dims[1],
            depth_or_array_layers: dims[2] * slabs,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

impl Renderer {
    /// The next batch of probe work from the retained scene as it stands:
    /// the parts the bricks whose BVHs rebuild take their triangles from,
    /// the light rows, the sky, and the probes as they are; `None` when
    /// nothing is dirty. Pending while the sky's light is read back, with
    /// nothing taken yet.
    pub(crate) fn probe_batch(&mut self) -> Poll<Option<Batch>> {
        // A batch of some bricks lights them by the sky the others have.
        if (self.probes.volume.as_ref()).is_some_and(Volume::all_dirty) {
            let lit = self.tables.sky_light.filter(|light| light.intensity > 0.0);
            let read = match lit {
                Some(_) => match self.sky_light.read_irradiance(&self.gpu) {
                    Poll::Ready(read) => read,
                    Poll::Pending => return Poll::Pending,
                },
                None => None,
            };
            // The light read may still be an earlier sky's: later ones are
            // compared with that. A capture does not tell which it shows.
            let wanted = self.baked_sky();
            self.probes.followed_sky = read.as_ref().and_then(|(source, _)| match source {
                SkySource::Captured { .. } => wanted.clone(),
                source => self.baked_sky_of(source.clone()),
            });
            self.probes.sky_light = lit
                .zip(read)
                .map(|(light, (_, coefficients))| (light.intensity, coefficients));
            // What drifted so far is in this batch, but for a sky not read yet.
            let drifted = &mut self.probes.schedule.drifted;
            *drifted =
                (self.probes.followed_sky != wanted).then(|| drifted.unwrap_or_else(Instant::now));
        }
        Poll::Ready(self.probe_batch_under(self.probes.sky_light))
    }

    /// The sky the bake reads now, while its light is on.
    fn baked_sky(&self) -> Option<BakedSky> {
        self.baked_sky_of(self.sky_source())
    }

    /// `source` as the bake reads it now, while the sky's light is on.
    fn baked_sky_of(&self, source: SkySource) -> Option<BakedSky> {
        let light = self
            .tables
            .sky_light
            .filter(|light| light.intensity > 0.0)?;
        let mean = |id| Some(self.tables.texture_thumbs.get(id)?.mean_all());
        let color = match &source {
            SkySource::Color(color) => Some(*color),
            SkySource::Panorama {
                first,
                second,
                amount,
            } => mean(first)
                .zip(mean(second))
                .map(|(a, b)| std::array::from_fn(|c| a[c] + (b[c] - a[c]) * amount)),
            SkySource::Captured { .. } => None,
        };
        let level = color.map(|color| color.map(|c| c * light.intensity));
        Some(BakedSky { source, level })
    }

    /// The sky or its light changed: every brick of the volume follows it,
    /// at once or, while it only drifts, once that adds up or ends.
    pub(crate) fn touch_sky(&mut self) {
        let sky = self.baked_sky();
        if sky == self.probes.followed_sky {
            return;
        }
        if let (Some(was), Some(is)) = (&self.probes.followed_sky, &sky) {
            if was.drifts(is) {
                self.probes.schedule.drifted = Some(Instant::now());
                return;
            }
        }
        self.follow_sky();
    }

    /// Every brick of the volume rebakes by the sky and its lights as they
    /// are now. The sky's light is built from it over the next frames.
    pub(crate) fn follow_sky(&mut self) {
        self.probes.followed_sky = self.baked_sky();
        self.sky_light.change(self.scene_generation);
        self.touch_indirect_light();
    }

    /// What the sky and its lights drifted to is baked once they have kept
    /// still for `still`.
    pub(crate) fn settle_sky(&mut self, now: Instant, still: Duration) {
        if self.probes.schedule.drift_over(now, still) && self.sky_drifted() {
            self.follow_sky();
        }
    }

    /// Whether the sky or a light of it is not as the volume follows it: one
    /// that drifted away and back is.
    fn sky_drifted(&self) -> bool {
        self.probes.followed_sky != self.baked_sky()
            || self.probes.light_rows.iter().any(|(handle, baked)| {
                !is_lamp(baked) && self.world_light_row(*handle).as_ref() != Some(baked)
            })
    }

    /// The batch under a sky light of this intensity and these irradiance
    /// coefficients, if one is lit.
    fn probe_batch_under(&mut self, sky_light: Option<(f32, [[f32; 4]; 9])>) -> Option<Batch> {
        let descriptor = self.tables.indirect_light?;
        let started = Instant::now();
        let work = self.probes.volume.as_mut()?.take_work()?;
        let volume = self.probes.volume.as_ref()?;
        let (grid, bricks) = (volume.grid, volume.bricks.clone());
        let boxes: Vec<_> = work
            .rebuild
            .iter()
            .map(|brick| bricks.cell_box(*brick))
            .collect();
        let (lo, hi) = bricks.world_bounds();
        let sources = self.probe_sources(|source| {
            boxes.iter().any(|(min, max)| source.touches(*min, *max))
                || (work.outside && !source.within(lo, hi))
        });
        let mut lights: Vec<_> = self
            .tables
            .lights
            .iter()
            .filter_map(|handle| Some((*handle, self.world_light_row(*handle)?)))
            .collect();
        lights.sort_by_key(|(handle, _)| *handle);
        // What this batch reads is not a change for the next frame.
        let lights = self.probes.bakes_from(lights, &work.bake);
        let mut rows = self.world_rig_rows();
        self.probes.rig_rows = rows.clone();
        rows.extend(lights.iter().flat_map(|(_, row)| row));
        self.tables.parts.read_by_bake();
        let pi = std::f32::consts::PI;
        let mut sky = Sky::NONE;
        for row in rows.as_chunks::<LIGHT_ROW>().0 {
            let color = Vec3::new(row[0], row[1], row[2]);
            match row[3] as u32 {
                // Uniform radiance L gives irradiance πL; a floor keeps its
                // ambient rows in the shader instead.
                0 if descriptor.ambient == IndirectAmbient::Sky => sky.uniform += color / pi,
                1 => {
                    // E(n) = mix(ground, sky, n.y/2 + 1/2) from L = a + b·y.
                    let ground = Vec3::new(row[12], row[13], row[14]);
                    sky.a += (ground + color) / (2.0 * pi);
                    sky.b += (color - ground) * (3.0 / (4.0 * pi));
                }
                _ => {}
            }
        }
        if let Some((intensity, coefficients)) = sky_light {
            // Irradiance coefficients become radiance through the band
            // factors (π, 2π/3, π/4), scaled by the light's intensity.
            let bands = [
                pi,
                2.0 * pi / 3.0,
                2.0 * pi / 3.0,
                2.0 * pi / 3.0,
                pi / 4.0,
                pi / 4.0,
                pi / 4.0,
                pi / 4.0,
                pi / 4.0,
            ];
            let mut harmonics = [Vec3::ZERO; 9];
            for (index, c) in coefficients.iter().enumerate() {
                harmonics[index] = Vec3::new(c[0], c[1], c[2]) * (intensity / bands[index]);
            }
            sky.harmonics = Some(harmonics);
        }
        let volume = self.probes.volume.as_ref()?;
        Some(Batch {
            generation: self.scene_generation,
            grid,
            bricks,
            bounces: descriptor.bounces.max(1),
            rebuild: work.rebuild,
            blas: volume
                .states
                .iter()
                .map(|state| state.blas.clone())
                .collect(),
            outside: volume.outside.clone(),
            outside_rebuild: work.outside,
            sources,
            bake: work.bake,
            rows,
            sky,
            snapshot: Arc::new(volume.field.clone()),
            collect_ms: ms(started),
        })
    }

    /// What the bake reads of every part `keep` admits.
    fn probe_sources(&self, keep: impl Fn(&Source) -> bool) -> Vec<Source> {
        let parts = &self.tables.parts;
        let mut sources = Vec::new();
        for id in 0..parts.meta.len() {
            let Some(read) = parts.reading(id as PartId) else {
                continue;
            };
            let first = read.first as usize;
            let source = Source {
                first,
                end: (first + read.count as usize).min(read.geometry.indices.len()),
                cpu: read.geometry,
                model: read.model,
                mirrored: read.mirrored,
                albedo: read.albedo,
                emission: read.emission,
                two_sided: read.two_sided,
                bounds: read.bounds,
            };
            if keep(&source) {
                // A skinned mesh is posed on the CPU here.
                let cpu = parts.meta[id]
                    .as_ref()
                    .and_then(|part| self.posed_geometry(&part.mesh))
                    .unwrap_or(source.cpu.clone());
                sources.push(Source { cpu, ..source });
            }
        }
        sources
    }

    /// Mark the bricks of every part that changed, since the last frame, in
    /// what the bake reads of it: where it was and where it is. A part
    /// written again as it was, or made again (a material stepping its
    /// texture through a flipbook), marks nothing.
    pub(crate) fn mark_part_changes(&mut self) -> bool {
        let parts = &mut self.tables.parts;
        let former: HashSet<Reading> = parts.former.drain(..).collect();
        let relit = std::mem::take(&mut parts.relit);
        let posed = std::mem::take(&mut parts.posed);
        if !self.probes.stale(self.scene_generation) {
            return false;
        }
        let parts = &self.tables.parts;
        let now: HashSet<Reading> = relit.iter().filter_map(|id| parts.reading(*id)).collect();
        let posed: Vec<Reading> = posed.iter().filter_map(|id| parts.reading(*id)).collect();
        let mut marked = false;
        for Reading { reach, .. } in former.symmetric_difference(&now).chain(&posed) {
            marked |= !reach.is_empty() && self.probes.mark_bounds(reach.min, reach.max);
        }
        marked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(center: [f32; 3], extent: [f32; 3], spacing: f32) -> IndirectLightDescriptor {
        IndirectLightDescriptor {
            center,
            extent,
            spacing,
            bounces: 1,
            ambient: IndirectAmbient::Sky,
        }
    }

    #[test]
    fn probes_sit_on_a_world_lattice_shared_by_overlapping_volumes() {
        let grid = Grid::of(&descriptor([10.0, 2.0, -4.0], [3.5, 1.5, 3.5], 1.0));
        assert_eq!(grid.dims, [8, 4, 8]);
        assert_eq!(grid.min, Vec3::new(6.5, 0.5, -7.5));
        assert_eq!(grid.max(), Vec3::new(13.5, 3.5, -0.5));
        assert_eq!(grid.lattice(), [6, 0, -8]);
        // A spacing of 2 m puts probes at 0.5 + 2k, clear of 1 m voxel faces.
        let two = Grid::of(&descriptor([0.0, 0.0, 0.0], [4.0, 4.0, 4.0], 2.0));
        assert_eq!(two.min, Vec3::splat(-3.5));
        assert_eq!(two.dims, [4, 4, 4]);
        // Moved 3 m, the box holds the lattice probes 0.5 to 6.5: two cells on.
        let moved = Grid::of(&descriptor([3.0, 0.0, 0.0], [4.0, 4.0, 4.0], 2.0));
        assert_eq!(moved.min, Vec3::new(0.5, -3.5, -3.5));
        assert_eq!(moved.dims, [4, 4, 4]);
        assert_eq!(moved.lattice()[0] - two.lattice()[0], 2);
        for (index, coords) in [(0, [0, 0, 0]), (5, [1, 1, 0]), (63, [3, 3, 3])] {
            assert_eq!(two.coords(index), coords);
            assert_eq!(two.index(coords), index);
        }
        let uniform = Grid::uniform(Some(&grid), false);
        assert_eq!(&uniform[..4], &[6.5, 0.5, -7.5, 1.0]);
        assert_eq!(&uniform[4..], &[8.0, 4.0, 8.0, 1.0]);
        assert_eq!(Grid::uniform(Some(&grid), true)[7], 3.0);
        assert_eq!(Grid::uniform(None, true), [0.0; 8]);
    }

    #[test]
    fn bricks_are_world_cells_that_hold_every_probe_once() {
        let grid = Grid::of(&descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0));
        assert_eq!(grid.dims, [24, 4, 24]);
        let bricks = Bricks::of(&grid);
        assert_eq!(bricks.b0, [-2, -1, -2]);
        assert_eq!(bricks.nb, [4, 2, 4]);
        assert_eq!(bricks.len(), 32);
        let mut seen = vec![0; grid.probes()];
        for brick in 0..bricks.len() {
            for cell in cells_in(bricks.ranges[brick]) {
                let (min, max) = bricks.cell_box(brick);
                let p = grid.position(cell);
                assert!(
                    p.cmpge(min).all() && p.cmplt(max).all(),
                    "{p} in {min}..{max}"
                );
                seen[grid.index(cell)] += 1;
            }
        }
        assert!(seen.iter().all(|count| *count == 1));
        assert_eq!(bricks.cell(bricks.index_of(IVec3::new(2, 1, 3))), [0, 0, 1]);
        // A box in one corner touches its cell and, widened by a brick, its
        // neighbours too.
        let touched = bricks.touching(Vec3::new(19.0, 1.0, 19.0), Vec3::new(21.0, 3.0, 21.0));
        assert_eq!(touched, vec![bricks.index_of(IVec3::new(3, 1, 3))]);
        let around = bricks.touching(Vec3::new(3.0, -15.0, 3.0), Vec3::new(37.0, 19.0, 37.0));
        assert_eq!(around.len(), 2 * 2 * 2);
        assert!(bricks
            .touching(Vec3::splat(100.0), Vec3::splat(101.0))
            .is_empty());
    }

    #[test]
    fn a_change_marks_the_bricks_it_reaches_and_a_light_those_in_its_range() {
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0));
        assert!(volume.take_work().is_some());
        assert!(volume.take_work().is_none());
        assert!(volume.mark_bounds(Vec3::new(19.0, 1.0, 19.0), Vec3::new(21.0, 3.0, 21.0)));
        let work = volume.take_work().expect("marked");
        assert_eq!(work.rebuild.len(), 1);
        assert_eq!(work.bake.len(), 8);
        assert!(!work.outside);
        // A box reaching past the bricks rebuilds the outside too.
        assert!(volume.mark_bounds(Vec3::new(30.0, 0.0, 0.0), Vec3::new(40.0, 1.0, 1.0)));
        assert!(volume.take_work().expect("marked").outside);
        // A ranged point light marks the bricks within its range plus one.
        let mut row = [0.0_f32; LIGHT_ROW];
        row[3] = 3.0;
        row[4] = -20.0;
        row[5] = 2.0;
        row[6] = -20.0;
        row[7] = 6.0;
        volume.mark_light(&row);
        let work = volume.take_work().expect("marked");
        assert_eq!(work.bake.len(), 3 * 2 * 3);
        // An ambient row marks every brick.
        volume.mark_light(&[0.0; LIGHT_ROW]);
        assert_eq!(volume.take_work().expect("marked").bake.len(), 32);
    }

    #[test]
    fn a_moved_volume_keeps_its_probes_and_bakes_only_the_new_bricks() {
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0));
        volume.take_work();
        for (index, sh) in volume.field.sh.iter_mut().enumerate() {
            *sh = [Vec3::splat(index as f32); 4];
        }
        volume.field.raw_valid.fill(true);
        volume.field.filled.fill(true);
        // Walls the bake found within a spacing of each probe.
        for (index, reach) in volume.field.reach.iter_mut().enumerate() {
            *reach = [0.25, 0.5, 0.75].map(|fraction| fraction + (index % 3) as f32 * 0.05);
        }
        for state in &mut volume.states {
            state.baked = true;
            state.in_flight = false;
            state.rebuilding = false;
            state.blas = Some(Arc::new(Bvh::build(Vec::new())));
        }
        volume.complete = true;
        let moved = volume.scrolled(descriptor([16.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0));
        assert!(moved.complete);
        assert_eq!(moved.grid.dims, volume.grid.dims);
        // A probe at the same world position keeps its value.
        let probe = moved.grid.index([0, 1, 5]);
        let world = moved.grid.position([0, 1, 5]);
        let old = volume.grid.index([8, 1, 5]);
        assert_eq!(volume.grid.position([8, 1, 5]), world);
        assert_eq!(moved.field.sh[probe], volume.field.sh[old]);
        assert!(moved.field.raw_valid[probe]);
        // It keeps the walls it saw too, so the carried region packs the
        // same wall slab and its leak protection survives the scroll.
        assert_eq!(moved.field.reach[probe], volume.field.reach[old]);
        let [_, height, depth] = moved.grid.dims.map(|dim| dim - 1);
        assert_eq!(
            pack_region(&moved.field, [0, 0, 0], [4, height, depth], false),
            pack_region(&volume.field, [8, 0, 0], [12, height, depth], false),
        );
        // New probes take the nearest old value until their bricks bake.
        let new = moved.grid.index([23, 1, 5]);
        assert_eq!(
            moved.field.sh[new],
            volume.field.sh[volume.grid.index([23, 1, 5])]
        );
        assert!(moved.field.filled[new] && !moved.field.raw_valid[new]);
        // The new column of cells bakes and builds its BVHs; the column the
        // old volume only partly covered bakes again (its new probes hold
        // placeholders) with the BVHs it kept.
        let work = moved.clone_for_test().take_work().expect("new bricks");
        assert_eq!(work.bake.len(), 2 * (2 * 4));
        assert_eq!(work.rebuild.len(), 2 * 4);
        assert!(work.outside);
        // The move stopped a batch that was rebuilding a kept cell and
        // baking it: both are still to do.
        let kept = volume
            .bricks
            .touching(Vec3::new(1.0, 1.0, 1.0), Vec3::new(2.0, 2.0, 2.0))[0];
        volume.states[kept].rebuilding = true;
        volume.states[kept].in_flight = true;
        let work = volume
            .scrolled(descriptor([16.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0))
            .take_work()
            .expect("new bricks and the kept one");
        assert_eq!(work.bake.len(), 2 * (2 * 4) + 1);
        assert_eq!(work.rebuild.len(), 2 * 4 + 1);
    }

    #[test]
    fn the_light_of_the_sky_rebakes_every_brick_and_no_tree() {
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0));
        while volume.take_work().is_some() {}
        assert!(!volume.all_dirty());
        volume.mark_probes();
        assert!(volume.all_dirty());
        let work = volume.take_work().expect("the bricks bake");
        assert!(work.rebuild.is_empty() && !work.outside);
        assert_eq!(work.bake.len(), volume.bricks.len());
    }

    #[test]
    fn a_drift_is_over_once_after_it_has_been_still_long_enough() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        assert!(!schedule.drift_over(start, Duration::ZERO));
        schedule.drifted = Some(start);
        assert!(!schedule.drift_over(start + DRIFT_OVER / 2, DRIFT_OVER));
        schedule.drifted = Some(start + DRIFT_OVER / 2);
        assert!(!schedule.drift_over(start + DRIFT_OVER, DRIFT_OVER));
        assert!(schedule.drift_over(start + DRIFT_OVER * 2, DRIFT_OVER));
        assert!(!schedule.drift_over(start + DRIFT_OVER * 3, DRIFT_OVER));
    }

    #[test]
    fn a_bake_is_due_after_the_scene_is_still_or_has_kept_moving_long_enough() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        assert!(!schedule.due(start));
        schedule.touch(start);
        assert!(!schedule.due(start + DEBOUNCE / 2));
        assert!(schedule.due(start + DEBOUNCE));
        // Every frame changes something: the first change's age decides.
        let mut now = start;
        while now < start + MAX_WAIT - DEBOUNCE / 2 {
            now += DEBOUNCE / 2;
            schedule.touch(now);
            assert!(!schedule.due(now), "{:?}", now - start);
        }
        assert!(schedule.due(start + MAX_WAIT));
    }

    impl Volume {
        fn clone_for_test(&self) -> Self {
            Self {
                request: self.request,
                grid: self.grid,
                bricks: self.bricks.clone(),
                states: self.states.clone(),
                field: self.field.clone(),
                outside: self.outside.clone(),
                outside_dirty: self.outside_dirty,
                complete: self.complete,
            }
        }
    }
}
