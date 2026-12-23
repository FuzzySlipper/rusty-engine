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
//! Rays walk a tree over each mesh's triangles, kept as long as a part draws
//! the mesh, under a tree over the parts that each batch makes (`trace.rs`):
//! a part that moves and a volume that does rebuild no mesh's tree. The
//! volume is kept in 16 m bricks: a change re-traces the probes of those it
//! can reach (its own and one around, or a light's range). Those baked
//! together bounce light between them, and off what the bricks beside them
//! hold, and a few upload at a time while the old probes keep drawing. The
//! volume is one RGBA16F 3D texture, the three colour channels stacked along its depth (on a software adapter one
//! slab: the ambient coefficient in colour and the vertical coefficient's
//! luminance, so a fragment reads one texel instead of three), that the
//! shader samples trilinearly at the
//! surface offset along its normal, fading over one cell past the box. A change starts a bake once the scene has been still for
//! `DEBOUNCE` (or every `MAX_WAIT` while something inside keeps moving).

mod away;
mod bake;
pub(crate) mod thumb;
mod trace;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::task::Poll;
use std::time::Duration;

use crate::Instant;

use glam::{IVec3, Vec3};
use render_model::{IndirectAmbient, IndirectLightDescriptor, RenderHandle};

use crate::animated::SkinnedPose;
use crate::sky_light::SkySource;
use crate::tables::{CpuGeometry, PartId, Reading};
use crate::{Gpu, Renderer};
use away::Away;
pub use away::{bake_indirect_light_in, BakeWorker, Baker};
use bake::{
    bake_bricks, cells_in, fill, luminance_of, ms, pack_region, Block, BrickBaked, Field, Settled,
    PLACEHOLDER, RINGS, UNFILLED,
};
pub(crate) use thumb::{emission_mean, material_mean, MaterialMean, Thumb};
use trace::{MeshTree, MeshTrees, Placed, Scene, Sky};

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
/// Triangles in a leaf of a mesh's tree.
const LEAF: usize = 4;
/// Light rows are 16 floats (`frame.rs`).
const LIGHT_ROW: usize = 16;
/// Bricks a batch sends at a time: few enough that a frame takes them in its
/// share.
const TOGETHER: usize = 8;
/// Probes baked at a time: a full brick's at the finest spacing. Each keeps
/// the records of its rays until its brick is done.
const PROBES_TOGETHER: u32 = 32 * 32 * 32;
/// How long the render thread goes on taking bricks in a frame.
const SHARE: Duration = Duration::from_micros(400);
/// A brick's side in metres: the unit of rebake.
pub(crate) const BRICK: f32 = 16.0;
/// The faintest irradiance from a part's own glow that a change to the part
/// rebakes probes for: farther off, they keep the light they had from it.
const FAINTEST: f32 = 0.01;

/// How far from its bounds a part's glow gives a probe [`FAINTEST`] or more:
/// light of its luminance over at most the area of its bounds' three faces,
/// falling with the square of the distance.
fn glow_reach(
    Reading {
        emission, bounds, ..
    }: &Reading,
) -> f32 {
    let size = bounds.max - bounds.min;
    let area = size.x * size.y + size.y * size.z + size.z * size.x;
    (luminance_of(*emission) * area / FAINTEST).sqrt()
}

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
    /// Triangles of the parts the last batch traced.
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
    pub fn uniform(grid: Option<&Grid>, compact: bool) -> [[f32; 4]; 2] {
        match grid {
            None => [[0.0; 4]; 2],
            Some(grid) => [
                [grid.min.x, grid.min.y, grid.min.z, grid.spacing],
                [
                    grid.dims[0] as f32,
                    grid.dims[1] as f32,
                    grid.dims[2] as f32,
                    match grid.ambient {
                        IndirectAmbient::Sky => 1.0,
                        IndirectAmbient::Floor => 2.0,
                    } + if compact { 2.0 } else { 0.0 },
                ],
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
    /// A batch holds it too until it has copied what it reads, so that no
    /// brick it sends finds it shared.
    field: Arc<Field>,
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

impl Volume {
    fn new(request: IndirectLightDescriptor) -> Self {
        let grid = Grid::of(&request);
        let bricks = Bricks::of(&grid);
        let states = vec![
            BrickState {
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
            field: Arc::new(Field::new(grid)),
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
    /// values, and a probe new to the volume takes the nearest old probe's
    /// value until its brick bakes.
    fn scrolled(&self, request: IndirectLightDescriptor) -> Self {
        let mut next = Self::new(request);
        let old = &self.grid;
        let new = &next.grid;
        let (old_k, new_k) = (old.lattice(), new.lattice());
        let delta = [0, 1, 2].map(|axis| new_k[axis] - old_k[axis]);
        let mut carried = vec![false; new.probes()];
        let mut field = Field::new(*new);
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
            field.sh[index] = self.field.sh[from];
            if inside {
                field.raw_valid[index] = self.field.raw_valid[from];
                field.ring[index] = self.field.ring[from];
                field.opens[index] = self.field.opens[from];
                field.exits[index] = self.field.exits[from];
                field.reach[index] = self.field.reach[from];
                *carried = true;
            } else {
                field.ring[index] = if self.field.lit(from) {
                    PLACEHOLDER
                } else {
                    UNFILLED
                };
            }
        }
        // What was filled from probes that the volume has left.
        let mut edges = Vec::new();
        for axis in 0..3 {
            let mut edge = new.dims.map(|count| [0, count - 1]);
            let rings = u32::from(RINGS).min(new.dims[axis]);
            if delta[axis] > 0 {
                edge[axis] = [0, rings - 1];
                edges.push(edge);
            }
            if delta[axis] + i64::from(new.dims[axis]) < i64::from(old.dims[axis]) {
                edge[axis] = [new.dims[axis] - rings, new.dims[axis] - 1];
                edges.push(edge);
            }
        }
        fill(&mut field, &edges);
        next.field = Arc::new(field);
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
                state.baked = old.baked && all_carried;
                // What the batch that stops here had not finished is still
                // to do.
                state.probes_dirty = !state.baked || old.probes_dirty || old.in_flight;
            }
        }
        // A brick beside one new to the volume bounced no light off it.
        if request.bounces > 1 {
            let new: Vec<usize> = (0..next.bricks.len())
                .filter(|index| !next.states[*index].baked)
                .collect();
            for index in new {
                let coords = next.bricks.coords(index);
                for step in cells_in([[0, 2]; 3]) {
                    let at = [0, 1, 2].map(|axis| coords[axis] as i32 + step[axis] as i32 - 1);
                    if (0..3).all(|axis| (0..next.bricks.nb[axis] as i32).contains(&at[axis])) {
                        let beside = next.bricks.index_of(IVec3::from_array(at));
                        next.states[beside].probes_dirty = true;
                    }
                }
            }
        }
        next.complete = self.complete;
        next
    }

    /// A change within `min..=max` that reaches `beyond` farther: the bricks
    /// it touches and those one around, or those within its reach, rebake.
    /// Returns whether there are any.
    fn mark_bounds(&mut self, min: Vec3, max: Vec3, beyond: f32) -> bool {
        let around = Vec3::splat(BRICK.max(beyond));
        let bricks = self.bricks.touching(min - around, max + around);
        for brick in &bricks {
            self.states[*brick].probes_dirty = true;
        }
        !bricks.is_empty()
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

    /// Every brick rebakes.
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

    /// Take the bricks to bake, clearing their flags; `None` without any.
    fn take_work(&mut self) -> Option<Vec<usize>> {
        let mut bake = Vec::new();
        for (index, state) in self.states.iter_mut().enumerate() {
            if std::mem::take(&mut state.probes_dirty) {
                state.in_flight = true;
                bake.push(index);
            }
        }
        (!bake.is_empty()).then_some(bake)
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
    fn due(&self, now: Instant, wait: Duration) -> bool {
        self.dirty.is_some_and(|(first, last)| {
            now.duration_since(last) >= wait || now.duration_since(first) >= MAX_WAIT
        })
    }
}

/// A mesh's range of triangles, by the geometry itself: a mesh defined again
/// is another, and a geometry's place in memory is not taken while this
/// names it.
#[derive(Clone)]
struct MeshRange {
    geometry: Weak<CpuGeometry>,
    /// The pose it is drawn in, as a mesh of its own.
    pose: Option<Weak<SkinnedPose>>,
    first: u32,
    count: u32,
}

impl MeshRange {
    fn id(&self) -> (*const CpuGeometry, Option<*const SkinnedPose>, u32, u32) {
        let pose = self.pose.as_ref().map(Weak::as_ptr);
        (self.geometry.as_ptr(), pose, self.first, self.count)
    }
}

impl PartialEq for MeshRange {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for MeshRange {}

impl Hash for MeshRange {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id().hash(state);
    }
}

/// Every part as the last batch read it; `None` where none counts. The render
/// thread brings the parts written since up to date, and copies the list
/// only if a batch still reads it.
type Sources = Arc<Vec<Option<Source>>>;

/// A part as a batch reads it: its mesh, where it is, and its surface.
#[derive(Clone)]
pub(crate) struct Source {
    cpu: Arc<CpuGeometry>,
    /// What a skinned mesh's positions come from in place of its own.
    pose: Option<Arc<SkinnedPose>>,
    /// `CpuGeometry::range`'s.
    first: u32,
    count: u32,
    placed: Placed,
}

impl Source {
    fn range(&self) -> MeshRange {
        MeshRange {
            geometry: Arc::downgrade(&self.cpu),
            pose: self.pose.as_ref().map(Arc::downgrade),
            first: self.first,
            count: self.count,
        }
    }

    /// Its triangles' corners, in its mesh's space.
    fn corners(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        let positions = match &self.pose {
            Some(pose) => Cow::Owned(pose.positions()),
            None => Cow::Borrowed(&self.cpu.positions[..]),
        };
        let indices = &self.cpu.indices[self.cpu.range(self.first, self.count)];
        (indices.as_chunks::<3>().0.iter())
            .map(move |corners| corners.map(|index| positions[index as usize]))
    }
}

/// Everything a batch of bricks needs, collected on the render thread.
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Batch {
    /// The renderer's scene generation the batch reads.
    generation: u64,
    grid: Grid,
    bricks: Bricks,
    bounces: u32,
    /// The parts there are, inside the volume and beyond it, by their ids.
    sources: Sources,
    /// Bricks to bake.
    bake: Vec<usize>,
    /// The world's light rows (`frame.rs` `light_row`).
    rows: Vec<f32>,
    sky: Sky,
    /// The volume's probes as the batch starts: what bounces read beyond
    /// the brick being baked. The baking thread makes itself a copy before it
    /// sends a brick.
    snapshot: Arc<Field>,
    /// How the texture holds a probe.
    compact: bool,
    collect_ms: f64,
}

impl Batch {
    fn bake_bricks(&self, scene: &Scene, bricks: &[usize]) -> Vec<BrickBaked> {
        bake_bricks(
            scene,
            &self.grid,
            bricks.iter().map(|brick| self.bricks.ranges[*brick]),
            self.bounces,
            &self.rows,
            &self.sky,
            &self.snapshot,
        )
    }
}

/// What a batch sends back, a few bricks at a time.
enum BrickResult {
    Baked(Settled),
    Done {
        ms: f64,
        /// Triangles of the parts the batch traced.
        triangles: u32,
    },
}

/// How many of the bricks of these `ranges` bake next: the first, and those
/// after it that fit beside it. They bounce light between them, so what they
/// hold does not depend on their order.
fn together(ranges: impl Iterator<Item = [[u32; 2]; 3]>) -> usize {
    let mut probes = 0;
    let fitting = ranges.take_while(|range| {
        probes += range.map(|[lo, hi]| hi + 1 - lo).iter().product::<u32>();
        probes <= PROBES_TOGETHER
    });
    fitting.count().max(1)
}

/// A batch on its way, on the threads or in the host's worker.
struct Run {
    batch: Batch,
    /// The volume as its bricks come, which the render thread follows.
    field: Field,
    /// How many of the batch's bricks are baked.
    done: usize,
    /// Those baked and not sent yet.
    baked: VecDeque<(usize, BrickBaked)>,
}

impl Run {
    fn new(mut batch: Batch) -> Self {
        let field = Field::clone(&batch.snapshot);
        batch.snapshot = Arc::new(if batch.bounces > 1 {
            field.clone()
        } else {
            Field::new(batch.grid)
        });
        Self {
            batch,
            field,
            done: 0,
            baked: VecDeque::new(),
        }
    }

    /// The batch's next few bricks, baked with those beside them once none
    /// is left of the ones before; `None` at its end.
    fn next(&mut self, scene: &Scene) -> Option<Settled> {
        let batch = &mut self.batch;
        if self.baked.is_empty() {
            let left = &batch.bake[self.done..];
            if left.is_empty() {
                return None;
            }
            // These bounce light off what the bricks before them hold now.
            if self.done > 0 && batch.bounces > 1 {
                batch.snapshot = Arc::new(self.field.clone());
            }
            let next = together(left.iter().map(|brick| batch.bricks.ranges[*brick]));
            let bricks = &left[..next];
            let baked = batch.bake_bricks(scene, bricks);
            self.baked.extend(bricks.iter().copied().zip(baked));
            self.done += next;
        }
        let some = self.baked.drain(..self.baked.len().min(TOGETHER)).collect();
        Some(self.field.settle(&batch.bricks, some, batch.compact))
    }
}

/// Run a batch: build the trees of the meshes `trees` does not have, then
/// bake its bricks. `emit` answers whether the batch is still wanted; once it
/// is not, the batch stops after the bricks it is at.
fn run_batch(batch: Batch, trees: &Trees, emit: &mut dyn FnMut(BrickResult) -> bool) {
    let started = Instant::now();
    let mut run = Run::new(batch);
    let batch = &run.batch;
    let scene = {
        let mut trees = trees.lock().unwrap_or_else(PoisonError::into_inner);
        let missing = trees.keep(batch.sources.iter().flatten(), Source::range);
        trees.build(missing, |source| MeshTree::over(source.corners()));
        let scene = Scene::new((batch.sources.iter().flatten()).filter_map(|source| {
            let tree = trees.get(&source.range())?;
            Some((tree, source.placed))
        }));
        scene
    };
    while let Some(settled) = run.next(&scene) {
        if !emit(BrickResult::Baked(settled)) {
            return;
        }
    }
    let ms = run.batch.collect_ms + ms(started);
    let triangles = scene.triangles() as u32;
    // The parts are the render thread's alone again when it hears of it.
    drop(run);
    emit(BrickResult::Done { ms, triangles });
}

/// The meshes' trees, which the batches' threads keep from one to the next.
type Trees = Mutex<MeshTrees<MeshRange>>;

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
    trees: Arc<Trees>,
    sources: Sources,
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
    /// `LightTrial::probe_wait` and `LightTrial::probe_fade`.
    pub wait: Option<Duration>,
    pub fade: Option<Duration>,
    fading: Fading,
}

/// The texture's texels on the CPU while they settle to what was baked.
#[derive(Default)]
struct Fading {
    shown: Vec<f32>,
    target: Vec<f32>,
    /// The probes still settling, and since when.
    boxes: Vec<([[u32; 2]; 3], Instant)>,
    last: Option<Instant>,
}

/// Where the texel row of probes from `cell` along x starts in the texture's
/// `slab`, as the CPU holds it.
fn texel_row(dims: [u32; 3], slab: u32, [x, y, z]: [u32; 3]) -> usize {
    ((((slab * dims[2] + z) * dims[1] + y) * dims[0] + x) * 4) as usize
}

fn from_half(bits: u16) -> f32 {
    let (sign, exponent, part) = (
        bits >> 15,
        i32::from(bits >> 10 & 31),
        f32::from(bits & 1023),
    );
    let value = match exponent {
        0 => part * 2f32.powi(-24),
        _ => (1.0 + part / 1024.0) * 2f32.powi(exponent - 15),
    };
    if sign == 1 {
        -value
    } else {
        value
    }
}

impl ProbeVolume {
    /// Take `block` as what its probes settle to, or, `now`, as what they show.
    fn aim(&mut self, block: &Block, now: bool) {
        let dims = self.texture_dims;
        let size = texel_row(dims, slabs(self.compact), [0; 3]);
        self.fading.target.resize(size, 0.0);
        self.fading.shown.resize(size, 0.0);
        let [[x0, x1], [y0, y1], [z0, z1]] = block.range;
        let mut from = block.texels.chunks_exact(((x1 - x0 + 1) * 4) as usize);
        for slab in 0..slabs(self.compact) {
            for z in z0..=z1 {
                for y in y0..=y1 {
                    let row = from.next().expect("a row of the block");
                    let at = texel_row(dims, slab, [x0, y, z]);
                    for (index, bits) in row.iter().enumerate() {
                        let value = from_half(*bits);
                        self.fading.target[at + index] = value;
                        // Walls are where they are at once.
                        if now || slab == 3 {
                            self.fading.shown[at + index] = value;
                        }
                    }
                }
            }
        }
        if now {
            self.fading.boxes.clear();
        } else {
            self.fading.boxes.push((block.range, Instant::now()));
        }
    }

    /// Step the probes that settle and write them.
    fn settle_light(&mut self, gpu: &Gpu) {
        let Some(fade) = self.fade else { return };
        let now = Instant::now();
        let since = (self.fading.last.replace(now)).map_or(Duration::ZERO, |last| now - last);
        let share = 1.0 - (-since.as_secs_f32() / fade.as_secs_f32()).exp();
        let dims = self.texture_dims;
        let boxes = std::mem::take(&mut self.fading.boxes);
        // Boxes overlap: each texel steps once a frame.
        let mut stepped = vec![false; (dims[0] * dims[1] * dims[2]) as usize];
        for (range, began) in boxes {
            let over = now - began > fade * 6;
            let mut texels = Vec::new();
            for slab in 0..slabs(self.compact) {
                for cell in cells_in(range) {
                    let at = texel_row(dims, slab, cell);
                    let probe = texel_row(dims, 0, cell) / 4;
                    for index in at..at + 4 {
                        let target = self.fading.target[index];
                        let shown = &mut self.fading.shown[index];
                        if over {
                            *shown = target;
                        } else if !stepped[probe] {
                            *shown += (target - *shown) * share;
                        }
                        texels.push(bake::half_bits(*shown));
                    }
                }
            }
            for cell in cells_in(range) {
                stepped[texel_row(dims, 0, cell) / 4] = true;
            }
            self.upload(gpu, &Block { range, texels });
            if !over {
                self.fading.boxes.push((range, began));
            }
        }
    }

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
            trees: Arc::default(),
            sources: Arc::default(),
            away: None,
            batch_bricks: 0,
            light_rows: HashMap::new(),
            rig_rows: Vec::new(),
            followed_sky: None,
            sky_light: None,
            readout: IndirectLightReadout::default(),
            frame_upload: 0,
            wait: None,
            fade: None,
            fading: Fading::default(),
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
    pub fn uniform(&self) -> [[f32; 4]; 2] {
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
        self.job.is_none() && self.schedule.due(now, self.wait.unwrap_or(DEBOUNCE))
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
        if let Some(away) = &mut self.away {
            away.forget();
        }
        let rebind = self.ensure_texture(gpu, volume.grid.dims);
        let complete = volume.complete;
        self.volume = Some(volume);
        if complete {
            // The moved volume keeps drawing from what it carried.
            let range = self.texture_dims.map(|count| [0, count - 1]);
            let field = &self.volume.as_ref().expect("set above").field;
            let texels = pack_region(field, range, self.compact);
            let block = Block { range, texels };
            if self.fade.is_some() {
                self.aim(&block, true);
            }
            self.upload(gpu, &block);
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

    /// A retained change within `min..=max` whose light reaches `beyond`.
    pub fn mark_bounds(&mut self, min: Vec3, max: Vec3, beyond: f32) -> bool {
        self.volume
            .as_mut()
            .is_some_and(|volume| volume.mark_bounds(min, max, beyond))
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
        let trees = self.trees.clone();
        self.job = Some(Job::Thread(receiver));
        let spawned = std::thread::Builder::new()
            .name("rusty-probe-bake".to_owned())
            .spawn(move || {
                run_batch(batch, &trees, &mut |result| sender.send(result).is_ok());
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

    /// Take finished bricks of the running batch and upload them, for about
    /// [`SHARE`] of a frame; the next frame goes on.
    pub fn poll(&mut self, gpu: &Gpu) {
        self.settle_light(gpu);
        let started = Instant::now();
        while started.elapsed() < SHARE {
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
        if let Some(away) = &mut self.away {
            away.forget();
        }
        let mut results = Vec::new();
        run_batch(batch, &self.trees, &mut |result| {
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
            BrickResult::Baked(settled) => {
                Arc::make_mut(&mut volume.field).follow(&volume.bricks, &settled);
                for (brick, baked) in &settled.bricks {
                    let state = &mut volume.states[*brick];
                    state.baked = true;
                    state.in_flight = false;
                    state.ms = baked.ms;
                    self.readout.brick_ms = baked.ms;
                    self.readout.brick_ms_max = self.readout.brick_ms_max.max(baked.ms);
                    self.batch_bricks += 1;
                }
                let fades = self.fade.is_some() && volume.complete;
                for block in &settled.blocks {
                    if self.fade.is_some() {
                        self.aim(block, !fades);
                    }
                    if !fades {
                        self.upload(gpu, block);
                    }
                }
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

    /// Write the texels of some probes to the texture.
    fn upload(&mut self, gpu: &Gpu, Block { range, texels }: &Block) {
        let lo = range.map(|[lo, _]| lo);
        let extent = range.map(|[lo, hi]| hi - lo + 1);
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
        self.trees = Arc::default();
        self.sources = Arc::default();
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
            let lit = self
                .tables
                .environment
                .sky_light
                .filter(|light| light.intensity > 0.0);
            let read = match lit {
                Some(_) => match self.sky_light.read_irradiance(&self.gpu) {
                    Poll::Ready(read) => read,
                    Poll::Pending => return Poll::Pending,
                },
                None => None,
            };
            // The light read may still be an earlier sky's: later ones are
            // compared with that.
            let wanted = self.baked_sky();
            self.probes.followed_sky =
                (read.as_ref()).and_then(|(background, _)| self.baked_sky_of(background.clone()));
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
            .environment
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
        let descriptor = self.tables.environment.indirect_light?;
        let started = Instant::now();
        let bake = self.probes.volume.as_mut()?.take_work()?;
        let sources = self.probe_sources();
        let mut lights: Vec<_> = self
            .tables
            .lights
            .iter()
            .filter_map(|handle| Some((*handle, self.world_light_row(*handle)?)))
            .collect();
        lights.sort_by_key(|(handle, _)| *handle);
        // What this batch reads is not a change for the next frame.
        let lights = self.probes.bakes_from(lights, &bake);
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
            grid: volume.grid,
            bricks: volume.bricks.clone(),
            bounces: descriptor.bounces.max(1),
            sources,
            bake,
            rows,
            sky,
            snapshot: volume.field.clone(),
            compact: self.probes.compact,
            collect_ms: ms(started),
        })
    }

    /// What the bake reads of every part: of those written since the last
    /// batch, anew.
    fn probe_sources(&mut self) -> Sources {
        let written = std::mem::take(&mut self.tables.parts.written);
        let mut sources = std::mem::take(&mut self.probes.sources);
        let list = Arc::make_mut(&mut sources);
        list.resize(self.tables.parts.meta.len(), None);
        for id in written {
            list[id as usize] = self.probe_source(id);
        }
        self.probes.sources = sources.clone();
        sources
    }

    fn probe_source(&self, id: PartId) -> Option<Source> {
        let read = self.tables.parts.reading(id)?;
        let part = self.tables.parts.meta[id as usize].as_ref()?;
        // A mesh skinned on the CPU has new geometry in every pose.
        let cpu = self
            .part_mesh(part)
            .map_or(read.geometry, |mesh| mesh.cpu.clone());
        Some(Source {
            first: read.first,
            count: read.count,
            cpu,
            pose: self.skinned_pose(&part.mesh).map(Arc::new),
            placed: Placed {
                model: read.model,
                albedo: read.albedo,
                emission: read.emission,
                two_sided: read.two_sided,
            },
        })
    }

    /// Mark the bricks of every part that changed, since the last frame, in
    /// what the bake reads of it: where it was and where it is. A part
    /// written again as it was, or made again (a material stepping its
    /// texture through a flipbook), marks nothing.
    #[allow(
        clippy::mutable_key_type,
        reason = "a reading hashes and compares its geometry by address"
    )]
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
        for reading in former.symmetric_difference(&now).chain(&posed) {
            let (reach, glow) = (reading.reach, glow_reach(reading));
            marked |= !reach.is_empty() && self.probes.mark_bounds(reach.min, reach.max, glow);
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
        assert_eq!(uniform[0], [6.5, 0.5, -7.5, 1.0]);
        assert_eq!(uniform[1], [8.0, 4.0, 8.0, 1.0]);
        assert_eq!(Grid::uniform(Some(&grid), true)[1][3], 3.0);
        assert_eq!(Grid::uniform(None, true), [[0.0; 4]; 2]);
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
                let min = bricks.cell(brick).map(|cell| cell as f32 * BRICK);
                let (min, max) = (Vec3::from(min), Vec3::from(min) + BRICK);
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
        assert!(volume.mark_bounds(Vec3::new(19.0, 1.0, 19.0), Vec3::new(21.0, 3.0, 21.0), 0.0));
        assert_eq!(volume.take_work().expect("marked").len(), 8);
        // One beyond the bricks marks those within a brick of it, and one
        // further out none.
        assert!(volume.mark_bounds(Vec3::new(40.0, 0.0, 1.0), Vec3::new(41.0, 1.0, 2.0), 0.0));
        assert_eq!(volume.take_work().expect("marked").len(), 2 * 3);
        assert!(!volume.mark_bounds(Vec3::new(49.0, 0.0, 1.0), Vec3::new(50.0, 1.0, 2.0), 0.0));
        assert!(volume.take_work().is_none());
        // A ranged point light marks the bricks within its range plus one.
        let mut row = [0.0_f32; LIGHT_ROW];
        row[3] = 3.0;
        row[4] = -20.0;
        row[5] = 2.0;
        row[6] = -20.0;
        row[7] = 6.0;
        volume.mark_light(&row);
        assert_eq!(volume.take_work().expect("marked").len(), 3 * 2 * 3);
        // An ambient row marks every brick.
        volume.mark_light(&[0.0; LIGHT_ROW]);
        assert_eq!(volume.take_work().expect("marked").len(), 32);
    }

    /// What a bake gives of the probes of `range`, whose volume starts at
    /// `lattice`: open, or inside geometry with a way out, or with none.
    /// Any numbers that follow from the place.
    fn baked_by_place(range: [[u32; 2]; 3], lattice: [i64; 3]) -> BrickBaked {
        let cells = cells_in(range);
        let mut baked = BrickBaked {
            sh: Vec::new(),
            raw_valid: Vec::new(),
            opens: Vec::new(),
            exits: Vec::new(),
            reach: vec![[1.0; 3]; cells.len()],
            ms: 0.0,
        };
        for cell in cells {
            // splitmix64
            let mut state = (0..3).fold(1_u64, |state, axis| {
                let k = lattice[axis] + i64::from(cell[axis]);
                (state ^ k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            });
            let mut next = || {
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                ((z ^ (z >> 31)) >> 40) as f32 / (1 << 24) as f32
            };
            let (open, on_a_surface, inside) = (next() < 0.06, next() < 0.3, next() < 0.5);
            let mut any = || Vec3::new(next(), next(), next());
            let side = any() - 0.5;
            baked.raw_valid.push(open);
            baked.sh.push([any(), any(), any(), any()]);
            baked
                .opens
                .push(if on_a_surface { side } else { Vec3::ZERO });
            baked.exits.push(if inside { -side } else { Vec3::ZERO });
        }
        baked
    }

    /// Bakes `bricks` of `volume` in that order, so many to a frame, and
    /// answers the texture that the volume then draws from.
    fn arrive(volume: &mut Volume, bricks: &[usize], to_a_frame: usize) -> Vec<u16> {
        let dims = volume.grid.dims;
        let whole = dims.map(|count| [0, count - 1]);
        let mut texture = pack_region(&volume.field, whole, false);
        let mut worker = Field::clone(&volume.field);
        let lattice = volume.grid.lattice();
        for arrived in bricks.chunks(to_a_frame) {
            let baked = (arrived.iter())
                .map(|brick| {
                    (
                        *brick,
                        baked_by_place(volume.bricks.ranges[*brick], lattice),
                    )
                })
                .collect();
            let settled = worker.settle(&volume.bricks, baked, false);
            Arc::make_mut(&mut volume.field).follow(&volume.bricks, &settled);
            for Block { range, texels } in &settled.blocks {
                let cells = cells_in(*range);
                for (at, texel) in texels.as_chunks::<4>().0.iter().enumerate() {
                    let (slab, cell) = (at / cells.len(), cells[at % cells.len()]);
                    let to = (slab * volume.grid.probes() + volume.grid.index(cell)) * 4;
                    texture[to..to + 4].copy_from_slice(texel);
                }
            }
        }
        assert!(volume.field.sh == worker.sh, "the render thread follows");
        assert!(
            volume.field.ring == worker.ring,
            "the render thread follows"
        );
        texture
    }

    #[test]
    fn what_fills_geometry_is_the_same_in_whatever_order_the_bricks_came() {
        let at = |x: f32| Volume::new(descriptor([x, 2.0, 0.0], [32.0, 24.0, 32.0], 2.0));
        let mut standing = at(0.0);
        let all: Vec<usize> = (0..standing.bricks.len()).collect();
        let texture = arrive(&mut standing, &all, all.len());
        for ring in [0, 1, 2, RINGS, UNFILLED] {
            let probes = standing.field.ring.iter().filter(|r| **r == ring);
            assert!(probes.count() > 20, "probes of ring {ring}");
        }
        let same = |volume: &Volume, drawn: Vec<u16>| {
            assert_eq!(volume.grid, standing.grid);
            assert!(volume.field.ring == standing.field.ring, "the rings");
            assert!(volume.field.sh == standing.field.sh, "the light");
            assert!(drawn == texture, "the texture");
        };
        for to_a_frame in [1, 3] {
            let mut order: Vec<usize> = all.iter().rev().copied().collect();
            let mut volume = at(0.0);
            let drawn = arrive(&mut volume, &order, to_a_frame);
            same(&volume, drawn);
            // Again, over the fills there are, in an order of no rule.
            order.sort_by_key(|brick| (brick * 7) % 11);
            let drawn = arrive(&mut volume, &order, to_a_frame);
            same(&volume, drawn);
        }
        // Walked there, with only the bricks that a move leaves to bake.
        for from in [-48.0, 48.0] {
            let mut volume = at(from);
            let mut drawn = arrive(&mut volume, &all, 2);
            for x in [from / 1.5, from / 3.0, 0.0] {
                volume.take_work();
                for state in &mut volume.states {
                    state.baked = true;
                    state.in_flight = false;
                }
                volume = volume.scrolled(at(x).request);
                let bake = volume.take_work().expect("new bricks");
                assert!(bake.len() < all.len());
                drawn = arrive(&mut volume, &bake, 2);
            }
            same(&volume, drawn);
        }
    }

    #[test]
    fn a_moved_volume_keeps_its_probes_and_bakes_only_the_new_bricks() {
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0));
        volume.take_work();
        let field = Arc::make_mut(&mut volume.field);
        for (index, sh) in field.sh.iter_mut().enumerate() {
            *sh = [Vec3::splat(index as f32); 4];
        }
        field.raw_valid.fill(true);
        field.ring.fill(0);
        // Walls the bake found within a spacing of each probe.
        for (index, reach) in field.reach.iter_mut().enumerate() {
            *reach = [0.25, 0.5, 0.75].map(|fraction| fraction + (index % 3) as f32 * 0.05);
        }
        for state in &mut volume.states {
            state.baked = true;
            state.in_flight = false;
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
            pack_region(&moved.field, [[0, 4], [0, height], [0, depth]], false),
            pack_region(&volume.field, [[8, 12], [0, height], [0, depth]], false),
        );
        // New probes take the nearest old value until their bricks bake.
        let new = moved.grid.index([23, 1, 5]);
        assert_eq!(
            moved.field.sh[new],
            volume.field.sh[volume.grid.index([23, 1, 5])]
        );
        assert!(moved.field.ring[new] == PLACEHOLDER && !moved.field.raw_valid[new]);
        // The new column of cells bakes, and the column the old volume only
        // partly covered bakes again (its new probes hold placeholders).
        let mut moved = moved;
        let bake = moved.take_work().expect("new bricks");
        assert_eq!(bake.len(), 2 * (2 * 4));
        // The move stopped a batch that was baking a kept cell, which is
        // still to do.
        let kept = volume
            .bricks
            .touching(Vec3::new(1.0, 1.0, 1.0), Vec3::new(2.0, 2.0, 2.0))[0];
        volume.states[kept].in_flight = true;
        let bake = volume
            .scrolled(descriptor([16.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0))
            .take_work()
            .expect("new bricks and the kept one");
        assert_eq!(bake.len(), 2 * (2 * 4) + 1);
    }

    #[test]
    fn bricks_bake_together_while_their_rays_need_no_more_than_a_dense_one() {
        let groups = |center: f32, extent: f32, spacing: f32| {
            let volume = Volume::new(descriptor([center; 3], [extent; 3], spacing));
            let mut left = &volume.bricks.ranges[..];
            let mut groups = Vec::new();
            while !left.is_empty() {
                let (group, after) = left.split_at(together(left.iter().copied()));
                let probes: usize = group.iter().map(|range| cells_in(*range).len()).sum();
                groups.push((group.len(), probes));
                left = after;
            }
            groups
        };
        // The densest volume there can be: eight full bricks, one at a time.
        assert_eq!(groups(16.0, 15.875, 0.5), [(1, 32 * 32 * 32); 8]);
        assert_eq!(groups(16.0, 15.75, 1.0), [(8, 8 * 16 * 16 * 16)]);
        assert_eq!(groups(32.0, 31.5, 2.0), [(64, 64 * 8 * 8 * 8)]);
        assert_eq!(groups(64.0, 63.5, 2.0), [(64, 64 * 8 * 8 * 8); 8]);
    }

    #[test]
    fn the_light_of_the_sky_rebakes_every_brick() {
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0], 2.0));
        while volume.take_work().is_some() {}
        assert!(!volume.all_dirty());
        volume.mark_probes();
        assert!(volume.all_dirty());
        let bake = volume.take_work().expect("the bricks bake");
        assert_eq!(bake.len(), volume.bricks.len());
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
        assert!(!schedule.due(start, DEBOUNCE));
        schedule.touch(start);
        assert!(!schedule.due(start + DEBOUNCE / 2, DEBOUNCE));
        assert!(schedule.due(start + DEBOUNCE, DEBOUNCE));
        // Every frame changes something: the first change's age decides.
        let mut now = start;
        while now < start + MAX_WAIT - DEBOUNCE / 2 {
            now += DEBOUNCE / 2;
            schedule.touch(now);
            assert!(!schedule.due(now, DEBOUNCE), "{:?}", now - start);
        }
        assert!(schedule.due(start + MAX_WAIT, DEBOUNCE));
    }
}
