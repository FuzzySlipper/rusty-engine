//! The brick bake: each of a brick's probes gathers its rays, the bounces
//! relax against the probes there are, probes inside geometry are filled from
//! their neighbours, and what changed is packed for upload.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::Instant;

use glam::{IVec2, IVec3, UVec3, Vec3};

use super::pool::{texel, Texel, SLOT};
use super::trace::{direct, fibonacci, Scene, Sky};
use super::{BACKFACE_LIMIT, FAINTEST, NORMAL_OFFSET, OPEN_SHARE, OPEN_SIDE, RAYS};

pub(super) const SH_Y0: f32 = 0.282_095;
pub(super) const SH_Y1: f32 = 0.488_603;

/// A probe's L1 coefficients: Y0, then Y1 by y, z and x.
pub(super) type Sh = [Vec3; 4];

/// Probes along a brick's side.
pub(super) const SIDE: i32 = 8;
/// Probes in a brick.
pub(super) const PROBES: usize = (SIDE * SIDE * SIDE) as usize;

/// Where probes are: on the world lattice `offset + k × spacing`, `SIDE` of
/// them along each axis of a brick, whose number is the same wherever the
/// volume and the scene's origin stand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Lattice {
    pub spacing: f32,
    /// Where the world's origin is in the scene, which the lattice counts from.
    pub from: IVec3,
}

impl Lattice {
    /// The lattice's offset from the world origin: half a spacing up to half
    /// a metre, so probes of common spacings sit clear of 1 m voxel faces.
    pub fn offset(&self) -> f32 {
        0.5 * self.spacing.min(1.0)
    }

    pub fn position(&self, place: IVec3) -> Vec3 {
        let at = place.as_dvec3() * f64::from(self.spacing) + f64::from(self.offset());
        (at + self.from.as_dvec3()).as_vec3()
    }

    /// The place at or before `position` on each axis, and how far past it
    /// that is, in spacings.
    pub fn place(&self, position: Vec3) -> (IVec3, Vec3) {
        let at = position.as_dvec3() - self.from.as_dvec3() - f64::from(self.offset());
        let at = at / f64::from(self.spacing);
        let place = at.floor();
        (place.as_ivec3(), (at - place).as_vec3())
    }

    /// A brick's side in metres. Its probes lie within the world's cell of
    /// that size and number.
    pub fn side(&self) -> f32 {
        SIDE as f32 * self.spacing
    }

    /// The brick whose cell holds `position`.
    pub fn brick(&self, position: Vec3) -> IVec3 {
        let at = position.as_dvec3() - self.from.as_dvec3();
        (at / f64::from(self.side())).floor().as_ivec3()
    }
}

/// The brick a probe is of, and which of its probes it is (x fastest).
pub(super) fn within(place: IVec3) -> (IVec3, usize) {
    let local = place & (SIDE - 1);
    (
        place.div_euclid(IVec3::splat(SIDE)),
        ((local.z * SIDE + local.y) * SIDE + local.x) as usize,
    )
}

/// The places of a brick's probes, in its order.
pub(super) fn places(brick: IVec3) -> impl Iterator<Item = IVec3> {
    cells([IVec3::ZERO, IVec3::splat(SIDE - 1)]).map(move |local| brick * SIDE + local)
}

/// Every place from `lo` to `hi`, both among them, x fastest.
pub(super) fn cells([lo, hi]: [IVec3; 2]) -> impl Iterator<Item = IVec3> {
    (lo.z..=hi.z).flat_map(move |z| {
        (lo.y..=hi.y).flat_map(move |y| (lo.x..=hi.x).map(move |x| IVec3::new(x, y, z)))
    })
}

/// A baked brick's probes.
#[derive(Clone, PartialEq)]
pub(super) struct Brick {
    /// Each probe's coefficients: its own, or what `ring` says.
    sh: [Sh; PROBES],
    /// The same after each bounce but the last, of a probe with light of its
    /// own: a surface gives on what it has after one bounce less, so that
    /// what bakes again, alone or beside others, ends at the same light.
    before: Vec<[Sh; PROBES]>,
    /// How many steps from probes with light of their own the probe's was
    /// filled over: 0 for such a probe, whose rays mostly left geometry, up
    /// to [`RINGS`], or [`UNFILLED`].
    ring: [u8; PROBES],
    /// Which of its neighbours a probe inside geometry is filled from, a bit
    /// for each of [`BESIDE`]; none: any.
    ways: [u8; PROBES],
    reach: [Reach; PROBES],
}

/// For each axis, what stands between a probe and the next one along it: how
/// far a ray from the first gets, and one back from the next, in 255ths of the
/// spacing; [`CLEAR`] where nothing does.
type Reach = [[u8; 2]; 3];

/// The neighbours of a probe.
const BESIDE: [IVec3; 6] = [
    IVec3::NEG_X,
    IVec3::X,
    IVec3::NEG_Y,
    IVec3::Y,
    IVec3::NEG_Z,
    IVec3::Z,
];

/// No surface within a spacing ([`Brick::reach`]).
const CLEAR: u8 = 255;

/// The share of a probe's light, or of the faintest that counts, by which it
/// may change and is still the same.
const SAME: f32 = 1.0 / 256.0;

/// The baked bricks, kept by the bake from one batch to the next. One like it
/// has the same bricks, and copies those that change.
#[derive(Clone, Default)]
pub(super) struct Field {
    bricks: HashMap<IVec3, Arc<Brick>>,
    /// The sheltered bricks the volume keeps, baked or not.
    sheltered: HashSet<IVec3>,
    /// Bricks beside one that went, to pack again.
    beside: HashSet<IVec3>,
}

impl Brick {
    fn new(bounces: u32) -> Self {
        Self {
            sh: [[Vec3::ZERO; 4]; PROBES],
            before: vec![[[Vec3::ZERO; 4]; PROBES]; bounces.max(1) as usize - 1],
            ring: [UNFILLED; PROBES],
            ways: [0; PROBES],
            reach: [[[CLEAR; 2]; 3]; PROBES],
        }
    }

    /// Whether a probe has light of its own.
    pub fn is_open(&self, index: usize) -> bool {
        self.ring[index] == 0
    }

    /// The luminance of a probe's irradiance, whichever way a surface faces.
    pub fn level(&self, index: usize) -> f32 {
        luminance_of(self.sh[index][0]) * SH_Y0
    }
}

/// Where a bounce finds the light in a brick.
#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    /// Among those of its batch.
    Here(&'a [Corner]),
    Held(&'a Brick),
    /// The place is sheltered and its brick has not been baked.
    Unbaked,
    /// No probes, and the sky over it.
    Open,
}

impl Source<'_> {
    /// What a surface reads there of a probe's light after a `bounce`, the
    /// first of them 0, given the light of a place in the `open`.
    fn corner(&self, index: usize, bounce: usize, open: Sh) -> Corner {
        let outside = |sh| Corner {
            sh,
            inside: false,
            reach: [[CLEAR; 2]; 3],
        };
        match self {
            Self::Here(corners) => corners[index],
            Self::Held(held) => Corner {
                sh: held.is_open(index).then(|| held.before[bounce][index]),
                inside: !held.is_open(index),
                reach: held.reach[index],
            },
            Self::Unbaked => outside(None),
            Self::Open => outside(Some(open)),
        }
    }
}

impl Field {
    /// The bricks the volume keeps now, each with whether it is sheltered:
    /// others go.
    pub fn keep(&mut self, kept: &[(IVec3, bool)]) {
        let all: HashSet<IVec3> = kept.iter().map(|(brick, _)| *brick).collect();
        self.sheltered = (kept.iter())
            .filter_map(|(brick, sheltered)| sheltered.then_some(*brick))
            .collect();
        let gone: Vec<IVec3> = (self.bricks.keys())
            .filter(|brick| !all.contains(brick))
            .copied()
            .collect();
        for brick in &gone {
            self.bricks.remove(brick);
        }
        for brick in gone {
            let around = [brick - 1, brick + 1];
            self.beside
                .extend(cells(around).filter(|brick| self.bricks.contains_key(brick)));
        }
        self.beside.retain(|brick| all.contains(brick));
    }

    pub fn source(&self, brick: IVec3) -> Source<'_> {
        match self.bricks.get(&brick) {
            Some(held) => Source::Held(held),
            None if self.sheltered.contains(&brick) => Source::Unbaked,
            None => Source::Open,
        }
    }

    /// Take `baked` bricks, and that of others the places from the first to the
    /// last of `mended` have other light, and fill what lies inside geometry in
    /// and around them, once for all; answers what of each brick that touched
    /// changed.
    pub fn settle(
        &mut self,
        baked: Vec<(IVec3, BrickBaked)>,
        mended: Vec<[IVec3; 2]>,
        compact: bool,
    ) -> Settled {
        let mut changed = mended;
        let mut bricks = Vec::with_capacity(baked.len());
        for (brick, baked) in baked {
            changed.push([brick * SIDE, brick * SIDE + SIDE - 1]);
            bricks.push((brick, baked.report));
            self.bricks.insert(brick, baked.probes.into());
        }
        let rings = i32::from(RINGS);
        let filled = |[low, high]: &[IVec3; 2]| [low - rings, high + rings];
        fill(self, changed.iter().map(filled).flat_map(cells));
        // What each brick holds of the places that changed, and of the cells
        // over them, whose walls read them.
        let mut shown: HashMap<IVec3, [IVec3; 2]> = HashMap::new();
        for brick in self.beside.drain() {
            shown.insert(brick, [IVec3::ZERO, IVec3::splat(SIDE)]);
        }
        for [low, high] in changed.iter().map(filled) {
            let low = low - 1;
            // One that shows the next brick's first probes too.
            let first = (low - 1).div_euclid(IVec3::splat(SIDE));
            for brick in cells([first, high.div_euclid(IVec3::splat(SIDE))]) {
                if !self.bricks.contains_key(&brick) {
                    continue;
                }
                let first = brick * SIDE;
                let own = [
                    (low - first).max(IVec3::ZERO),
                    (high - first).min(IVec3::splat(SIDE)),
                ];
                let whole = shown.entry(brick).or_insert(own);
                *whole = [whole[0].min(own[0]), whole[1].max(own[1])];
            }
        }
        let mut blocks: Vec<IVec3> = shown.keys().copied().collect();
        blocks.sort_unstable_by_key(IVec3::to_array);
        let mut texels = Vec::new();
        for (block, brick) in (0..).zip(&blocks) {
            self.pack(block, *brick, shown[brick], compact, &mut texels);
        }
        Settled {
            probes: (bricks.len() * PROBES) as u32,
            bricks,
            blocks,
            texels,
        }
    }

    /// A probe's rays looked anew. Answers whether it is in geometry now where
    /// it was not, or the other way round, or finds other walls beside it.
    pub fn look_at(&mut self, probe: &Probe) -> bool {
        let (brick, index) = within(probe.place);
        let Some(held) = self.edit(brick) else {
            return false;
        };
        let (open, ways) = (held.is_open(index), held.ways[index]);
        let walls = std::mem::replace(&mut held.reach[index], probe.reach);
        held.ways[index] = probe.ways;
        if open != probe.valid {
            held.ring[index] = if probe.valid { 0 } else { UNFILLED };
            let lights = held.before.iter_mut().chain([&mut held.sh]);
            lights.for_each(|light| light[index] = [Vec3::ZERO; 4]);
            return true;
        }
        walls != probe.reach || (!open && ways != probe.ways)
    }

    /// Gives a probe its light after a `bounce`, the first of them 0. Answers
    /// the most by which the luminance of its irradiance changed: 0 where that
    /// is so little that it keeps what it had.
    pub fn put(&mut self, place: IVec3, bounce: usize, sh: Sh) -> f32 {
        let (brick, index) = within(place);
        let Some(held) = self.edit(brick) else {
            return 0.0;
        };
        let light = match held.before.get_mut(bounce) {
            Some(before) => &mut before[index],
            None => &mut held.sh[index],
        };
        let most = |sh: &Sh| {
            let [even, y, z, x] = sh.map(|c| luminance_of(c.abs()));
            even * SH_Y0 + Vec3::new(x, y, z).length() * SH_Y1
        };
        let moved = most(&std::array::from_fn(|c| sh[c] - light[c]));
        if moved <= SAME * most(&sh).max(most(light)).max(FAINTEST) {
            return 0.0;
        }
        *light = sh;
        moved
    }

    /// The sheltered bricks that have no light yet.
    pub fn unbaked(&self) -> HashSet<IVec3> {
        let unbaked = |brick: &&IVec3| !self.bricks.contains_key(*brick);
        self.sheltered.iter().filter(unbaked).copied().collect()
    }

    /// These sheltered places were found just now: what bakes next knows that
    /// they are not in the open.
    pub fn shelter(&mut self, found: &[(IVec2, Vec<IVec3>)]) {
        let bricks = found.iter().flat_map(|(_, bricks)| bricks);
        self.sheltered.extend(bricks.copied());
    }

    /// Whether bricks beside ones that went are to pack again.
    pub fn frayed(&self) -> bool {
        !self.beside.is_empty()
    }

    /// The bytes of the bricks.
    pub fn bytes(&self) -> u64 {
        let before = |brick: &Brick| size_of_val(&brick.before[..]);
        let bricks = self.bricks.values();
        bricks
            .map(|brick| (size_of::<Brick>() + before(brick)) as u64)
            .sum()
    }

    pub fn bricks(&self) -> impl Iterator<Item = (IVec3, &Brick)> {
        self.bricks.iter().map(|(place, brick)| (*place, &**brick))
    }

    pub fn brick(&self, brick: IVec3) -> Option<&Brick> {
        self.bricks.get(&brick).map(|held| &**held)
    }

    /// How many of a probe's six sides have a wall within a spacing, or may:
    /// a floor often lies where the bricks end.
    pub fn walls_beside(&self, place: IVec3) -> u32 {
        let wall = |place: IVec3, axis: usize| {
            let (brick, index) = within(place);
            let held = self.bricks.get(&brick);
            held.is_none_or(|held| held.reach[index][axis][0] != CLEAR || !held.is_open(index))
        };
        (0..3)
            .map(|axis| {
                let before = place - IVec3::AXES[axis];
                u32::from(wall(place, axis)) + u32::from(wall(before, axis))
            })
            .sum()
    }

    fn edit(&mut self, brick: IVec3) -> Option<&mut Brick> {
        self.bricks.get_mut(&brick).map(Arc::make_mut)
    }

    fn set(&mut self, brick: IVec3, local: IVec3, sh: Sh, ring: u8) {
        if let Some(held) = self.edit(brick) {
            let (_, index) = within(local);
            (held.sh[index], held.ring[index]) = (sh, ring);
        }
    }

    /// A brick there is, and those around it.
    fn around(&self, brick: IVec3) -> Around<'_> {
        let steps = cells([IVec3::NEG_ONE, IVec3::ONE]);
        let mut all = [None; 27];
        for (held, step) in all.iter_mut().zip(steps) {
            *held = self.bricks.get(&(brick + step)).map(|held| &**held);
        }
        Around {
            own: &self.bricks[&brick],
            all,
        }
    }

    /// Adds the texels of `range` of a brick's places to `texels`, as those of
    /// `block`, slab after slab of its slot: red's probes, then green's, then
    /// blue's, each probe its four coefficients, and a last slab of each
    /// probe's cell walls ([`Around::walls`]) and weight; or `compact`, two
    /// slabs: the ambient coefficient's colour with the vertical coefficient's
    /// luminance (`lighting.wgsl` gives it the ambient's hue; the horizontal
    /// coefficients are dropped), and the weight.
    fn pack(
        &self,
        block: u32,
        brick: IVec3,
        range: [IVec3; 2],
        compact: bool,
        texels: &mut Vec<Texel>,
    ) {
        let around = self.around(brick);
        let places = || cells(range);
        let mut put = |slab: u32, local: IVec3, four: [f32; 4]| {
            let place = local.as_uvec3() + slab * SLOT * UVec3::Z;
            texels.push(texel(block, place, &four.map(half_bits)));
        };
        if compact {
            for local in places() {
                let (held, index) = around.shown(local);
                let sh = held.sh[index];
                put(0, local, sh[0].extend(luminance_of(sh[1])).to_array());
            }
            for local in places() {
                put(1, local, [0.0, 0.0, 0.0, around.weight(local)]);
            }
            return;
        }
        for channel in 0..3 {
            for local in places() {
                let (held, index) = around.shown(local);
                let four = held.sh[index].map(|coefficient| coefficient[channel]);
                put(channel as u32, local, four);
            }
        }
        for local in places() {
            let [x, y, z] = around.walls(local);
            put(3, local, [x, y, z, around.weight(local)]);
        }
    }
}

/// A brick and those around it, to pack it by.
struct Around<'a> {
    own: &'a Brick,
    /// Those from one before it to one after it along each axis, x fastest.
    all: [Option<&'a Brick>; 27],
}

impl<'a> Around<'a> {
    /// One of them by its steps from the brick.
    fn beside(&self, step: IVec3) -> Option<&'a Brick> {
        let at = step + 1;
        self.all[((at.z * 3 + at.y) * 3 + at.x) as usize]
    }

    /// The probe that the brick shows at `local`, 0 to [`SIDE`] along each
    /// axis: a neighbour's past its own, or its own nearest where there is
    /// none.
    fn shown(&self, local: IVec3) -> (&'a Brick, usize) {
        let (step, index) = within(local);
        if let Some(held) = self.beside(step) {
            return (held, index);
        }
        let (_, index) = within(local.min(IVec3::splat(SIDE - 1)));
        (self.own, index)
    }

    /// How much of the light is the probes' at `local`: none where a brick
    /// that shows the place too is missing, so that the light fades over the
    /// cell before it.
    fn weight(&self, local: IVec3) -> f32 {
        let side = IVec3::from_array(local.to_array().map(|at| match at {
            0 => -1,
            SIDE => 1,
            _ => 0,
        }));
        let [low, high] = [side.min(IVec3::ZERO), side.max(IVec3::ZERO)];
        let all = cells([low, high]).all(|side| self.beside(side).is_some());
        f32::from(u8::from(all))
    }

    /// Where walls cross the cell whose lowest probe is at `low` of the brick,
    /// along each axis ([`cell_walls`]). `lighting.wgsl` keeps a sample on its
    /// own side of them, so a wall thinner than the spacing does not pass the
    /// light beyond it, and one with an opening passes it through the opening;
    /// a face's edges are shared with the neighbouring cell, so the sample
    /// stays continuous between cells.
    fn walls(&self, low: IVec3) -> [f32; 3] {
        if low.max_element() == SIDE {
            // The next brick's cell.
            return [NO_WALL; 3];
        }
        cell_walls(&std::array::from_fn(|corner| {
            let (held, index) = self.shown(low + corner_of(corner));
            (held.ring[index] != 0, held.reach[index])
        }))
    }
}

/// A cell's corner by its number, x fastest.
fn corner_of(number: usize) -> IVec3 {
    let bit = |bit: usize| (number >> bit & 1) as i32;
    IVec3::new(bit(0), bit(1), bit(2))
}

/// The steps of a cell that the place of a wall across it is kept in: also
/// the step that says there is none.
const STEPS: u32 = 7;

/// Half of the numbers that four edges make, three bits each: half floats hold
/// the whole numbers up to it either side of zero.
const MIDDLE: f32 = 2048.0;

/// No wall across a cell's axis: [`STEPS`] on every edge.
const NO_WALL: f32 = 4095.0 - MIDDLE;

/// [`Around::walls`] from whether each of the cell's corners ([`corner_of`])
/// is inside geometry, and its reach: for each axis the wall's step on each of
/// the four edges along it, three bits each, the next axis then the one after
/// it varying. A wall is seen from both ends of an edge, as one end alone does
/// not tell where its other face is: it lies halfway between the faces, or
/// between one and the end that stands in it. An edge with both ends in
/// geometry takes the mean of the others, and a cell with every probe there
/// has no walls.
fn cell_walls(corners: &[(bool, Reach); 8]) -> [f32; 3] {
    if corners.iter().all(|(inside, _)| *inside) {
        // Passages narrower than the spacing: no side of such a cell is
        // the better one, and a corner of it may have no light.
        return [NO_WALL; 3];
    }
    std::array::from_fn(|axis| {
        // How far each end of an edge is from the wall.
        let edges: [[u8; 2]; 4] = std::array::from_fn(|edge| {
            let first = (edge & 1) << ((axis + 1) % 3) | (edge >> 1) << ((axis + 2) % 3);
            let inside = [corners[first].0, corners[first | 1 << axis].0];
            let reach = corners[first].1[axis];
            std::array::from_fn(|end| if inside[end] { 0 } else { reach[end] })
        });
        // In 510ths of the edge; an end that sees no wall counts as in it.
        let halfway = |ends: [u8; 2]| {
            let [first, last] = ends.map(|reach| u32::from(reach % CLEAR));
            255 + first - last
        };
        let told = (edges.iter()).filter(|ends| !matches!(ends, [0, 0] | [CLEAR, CLEAR]));
        let places = told.map(|ends| halfway(*ends));
        let mean = places.clone().sum::<u32>() / (places.count() as u32).max(1);
        let packed = (0..).zip(edges).fold(0, |packed, (edge, ends)| {
            let place = match ends {
                [CLEAR, CLEAR] => 511,
                [0, 0] if mean > 0 => mean,
                _ => halfway(ends),
            };
            packed | (place * STEPS / 511) << (3 * edge)
        });
        packed as f32 - MIDDLE
    })
}

/// Where in its cell a sample at `within` of a surface facing `normal` reads,
/// kept on its side of the cell's walls: `probe_cell_side` in `lighting.wgsl`.
fn beside_walls(within: Vec3, normal: Vec3, walls: [f32; 3]) -> Vec3 {
    let ahead = within + normal * NORMAL_OFFSET;
    let mut kept = within;
    for axis in [0, 1, 2, 0, 1, 2] {
        let next = [kept[(axis + 1) % 3], kept[(axis + 2) % 3]];
        let packed = (walls[axis] + MIDDLE) as u32;
        let (mut share, mut wall) = (0.0, 0.0);
        for edge in 0..4 {
            let step = packed >> (3 * edge) & STEPS;
            if step != STEPS {
                let along = |bit: u32, at: f32| if edge & bit != 0 { at } else { 1.0 - at };
                let weight = along(1, next[0]) * along(2, next[1]);
                share += weight;
                wall += weight * step as f32;
            }
        }
        let beyond = (ahead[axis] * STEPS as f32 - 0.5) * share > wall;
        let side = f32::from(u8::from(beyond));
        kept[axis] = within[axis] + (side - within[axis]) * share;
    }
    kept
}

/// What a surface reads at a corner of its cell.
#[derive(Clone, Copy)]
pub(super) struct Corner {
    /// None for a probe without light.
    sh: Option<Sh>,
    inside: bool,
    reach: Reach,
}

/// Trilinear irradiance at a surface from the probes with light around it, on
/// its own side of the walls between them as a fragment's is; `None` among
/// probes without light only.
fn irradiance_with(
    lattice: Lattice,
    position: Vec3,
    normal: Vec3,
    mut lookup: impl FnMut(IVec3) -> Corner,
) -> Option<Vec3> {
    let sample = position + normal * (lattice.spacing * NORMAL_OFFSET);
    let (base, t) = lattice.place(sample);
    let corners: [Corner; 8] = std::array::from_fn(|corner| lookup(base + corner_of(corner)));
    let walls = cell_walls(&corners.map(|corner| (corner.inside, corner.reach)));
    let at = |t: Vec3| {
        let mut sum = [Vec3::ZERO; 4];
        let mut total = 0.0;
        for (corner, number) in corners.iter().zip(0..) {
            let Some(sh) = corner.sh else {
                continue;
            };
            let at = corner_of(number).as_vec3();
            let weight = (at * t + (1.0 - at) * (1.0 - t)).element_product();
            for (sum, coefficient) in sum.iter_mut().zip(sh) {
                *sum += coefficient * weight;
            }
            total += weight;
        }
        (total > 1e-4).then(|| irradiance_along(&sum.map(|c| c / total), normal))
    };
    // Only probes in geometry on its side: what there is, as they are filled.
    at(beside_walls(t, normal, walls)).or_else(|| at(t))
}

/// Irradiance along `normal` from a probe's coefficients.
pub(super) fn irradiance_along(sh: &Sh, normal: Vec3) -> Vec3 {
    (sh[0] * SH_Y0
        + sh[1] * (SH_Y1 * normal.y)
        + sh[2] * (SH_Y1 * normal.z)
        + sh[3] * (SH_Y1 * normal.x))
        .max(Vec3::ZERO)
}

/// Project radiance samples over uniform directions to cosine-convolved L1
/// irradiance coefficients.
pub(super) fn project(directions: &[Vec3], radiance: impl Iterator<Item = Vec3>) -> Sh {
    let mut sum = [Vec3::ZERO; 4];
    for (d, l) in directions.iter().zip(radiance) {
        sum[0] += l * SH_Y0;
        sum[1] += l * (SH_Y1 * d.y);
        sum[2] += l * (SH_Y1 * d.z);
        sum[3] += l * (SH_Y1 * d.x);
    }
    let solid_angle = 4.0 * std::f32::consts::PI / directions.len() as f32;
    let pi = std::f32::consts::PI;
    [
        sum[0] * solid_angle * pi,
        sum[1] * solid_angle * (2.0 * pi / 3.0),
        sum[2] * solid_angle * (2.0 * pi / 3.0),
        sum[3] * solid_angle * (2.0 * pi / 3.0),
    ]
}

/// What a probe ray found, kept across passes.
#[derive(Clone, Copy)]
pub(super) struct Ray {
    /// Radiance that does not change between passes: the sky on a miss, or
    /// a hit's emission plus its albedo times the direct light.
    fixed: Vec3,
    /// A front-face hit: where, facing, and its albedo over π.
    position: Vec3,
    normal: Vec3,
    reflectance: Vec3,
    kind: RayKind,
}

impl Ray {
    /// Nothing, and no light from there.
    pub const NONE: Self = Self {
        fixed: Vec3::ZERO,
        position: Vec3::ZERO,
        normal: Vec3::ZERO,
        reflectance: Vec3::ZERO,
        kind: RayKind::Miss,
    };

    /// Where it met a surface that gives light on.
    pub fn met(&self) -> Option<Vec3> {
        (self.kind == RayKind::Front).then_some(self.position)
    }

    /// How much of the light on them the surfaces that some rays met give on
    /// every way: the mean of their albedos' luminance over π.
    pub fn reflectance(rays: &[Self]) -> f32 {
        let met = rays.iter().filter(|ray| ray.kind == RayKind::Front);
        let (all, sum) = met.fold((0, 0.0), |(all, sum), ray| {
            (all + 1, sum + luminance_of(ray.reflectance))
        });
        sum / all.max(1) as f32
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RayKind {
    Miss,
    Front,
    Back,
}

/// A brick's probes, baked.
pub(super) struct BrickBaked {
    probes: Box<Brick>,
    pub report: Report,
}

/// What a brick's bake says of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Report {
    /// Probes inside geometry.
    pub invalid: u32,
    /// Rays that met a sheltered place whose brick was not baked yet: the
    /// brick has less light than it will.
    pub unlit: u32,
    /// Wall milliseconds: its share of the bricks baked together with it.
    pub ms: f64,
}

/// Bricks as they go to the volume that is drawn.
pub(super) struct Settled {
    pub bricks: Vec<(IVec3, Report)>,
    /// Probes baked, those of the bricks and others.
    pub probes: u32,
    /// The bricks that hold something else now, these and some around them:
    /// each a block of `texels`, by its number here.
    pub blocks: Vec<IVec3>,
    /// What changed in them ([`Field::pack`]).
    pub texels: Vec<Texel>,
}

/// A probe being baked.
pub(super) struct Probe {
    pub place: IVec3,
    pub sh: Sh,
    pub valid: bool,
    ways: u8,
    reach: Reach,
    unlit: u32,
}

impl Probe {
    pub fn at(place: IVec3) -> Self {
        Self {
            place,
            sh: [Vec3::ZERO; 4],
            valid: true,
            ways: 0,
            reach: [[CLEAR; 2]; 3],
            unlit: 0,
        }
    }
}

/// What a batch bakes by.
pub(super) struct Light<'a> {
    pub lattice: Lattice,
    pub bounces: u32,
    pub rows: &'a [f32],
    pub sky: &'a Sky,
    /// The box has no light yet: more of the machine's threads bake.
    pub opens: bool,
}

/// How the probes of a batch bake.
pub(super) struct Baking<'a> {
    pub scene: &'a Scene,
    pub light: &'a Light<'a>,
    /// Those of a probe's rays.
    pub directions: Vec<Vec3>,
    pub horizon: f32,
    /// The light of a place in the open that has no probes: as off a surface
    /// under the whole sky.
    open: Sh,
}

impl<'a> Baking<'a> {
    pub fn new(scene: &'a Scene, light: &'a Light<'a>) -> Self {
        let directions = fibonacci(RAYS);
        let sky = |direction: &Vec3| light.sky.radiance(*direction);
        Self {
            scene,
            light,
            horizon: scene.horizon(),
            open: project(&directions, directions.iter().map(sky)),
            directions,
        }
    }

    /// Finds what the probe's rays meet, and whether it is in the open, and so
    /// its light after one bounce.
    pub fn look(&self, probe: &mut Probe, rays: &mut [Ray]) {
        let (scene, lattice) = (self.scene, self.light.lattice);
        let origin = lattice.position(probe.place);
        // What stands between it and the next probes, either face.
        for (reach, toward) in probe.reach.iter_mut().zip(Vec3::AXES) {
            let next = origin + toward * lattice.spacing;
            for (reach, (from, toward)) in reach.iter_mut().zip([(origin, toward), (next, -toward)])
            {
                let Some(hit) = scene.trace(from, toward, lattice.spacing, false) else {
                    break;
                };
                *reach = (hit.distance / lattice.spacing * 255.0).min(254.0) as u8;
            }
        }
        let mut backs = 0;
        let mut open_sum = Vec3::ZERO;
        let mut nearest_back = f32::MAX;
        let mut exit = Vec3::ZERO;
        for (ray, direction) in rays.iter_mut().zip(&self.directions) {
            *ray = match scene.trace(origin, *direction, f32::MAX, false) {
                None => {
                    open_sum += *direction;
                    Ray {
                        fixed: self.light.sky.radiance(*direction),
                        ..Ray::NONE
                    }
                }
                Some(t) => {
                    let distance = t.distance;
                    let facing = direction.dot(t.normal) < 0.0;
                    if !facing && !t.two_sided {
                        backs += 1;
                        if distance < nearest_back {
                            nearest_back = distance;
                            exit = *direction;
                        }
                        Ray {
                            kind: RayKind::Back,
                            ..Ray::NONE
                        }
                    } else {
                        open_sum += *direction;
                        let normal = if facing { t.normal } else { -t.normal };
                        let position = origin + *direction * distance;
                        let reflectance = t.albedo / std::f32::consts::PI;
                        let lit = direct(scene, self.light.rows, self.horizon, position, normal);
                        Ray {
                            fixed: t.emission + reflectance * lit,
                            position,
                            normal,
                            reflectance,
                            kind: RayKind::Front,
                        }
                    }
                }
            };
        }
        probe.valid = (backs as f32) <= BACKFACE_LIMIT * RAYS as f32;
        let ahead = (RAYS - backs) as f32;
        let open = open_sum / ahead.max(1.0);
        // A probe on a surface is open to one side; the way out of
        // the wall that one inside it is in is the nearest back face.
        let on_surface = ahead >= OPEN_SHARE * RAYS as f32 && open.length() > OPEN_SIDE;
        let side = if on_surface { open } else { exit };
        probe.ways = (BESIDE.iter().zip(0..))
            .filter(|(toward, _)| toward.as_vec3().dot(side) > 0.0)
            .map(|(_, bit)| 1 << bit)
            .sum();
        probe.sh = project(&self.directions, rays.iter().map(|ray| ray.fixed));
    }

    /// The probe's light after the `bounce`, the first of them 0, by what the
    /// probes of each brick had before it, which `source` finds.
    pub fn bounce<'b>(
        &self,
        probe: &mut Probe,
        rays: &[Ray],
        bounce: usize,
        source: impl Fn(IVec3) -> Source<'b>,
    ) {
        probe.unlit = 0;
        // Most corners of a cell are in one brick, whose place in the
        // tables is looked up once.
        let mut last = None;
        let mut source = |brick: IVec3| match last {
            Some((at, source)) if at == brick => source,
            _ => {
                let source = source(brick);
                last = Some((brick, source));
                source
            }
        };
        let radiance = rays.iter().map(|ray| match ray.kind {
            RayKind::Miss | RayKind::Back => ray.fixed,
            RayKind::Front => {
                let mut missed = false;
                let lookup = |place: IVec3| {
                    let (brick, index) = within(place);
                    let source = source(brick);
                    missed |= matches!(source, Source::Unbaked);
                    source.corner(index, bounce - 1, self.open)
                };
                let lattice = self.light.lattice;
                let irradiance = irradiance_with(lattice, ray.position, ray.normal, lookup)
                    .unwrap_or(Vec3::ZERO);
                probe.unlit += u32::from(missed);
                ray.fixed + ray.reflectance * irradiance
            }
        });
        probe.sh = project(&self.directions, radiance);
    }
}

/// Bake `bricks`: trace every probe in them, relax the bounces against the
/// pass before of all of them and, beyond them, what `field` holds. Light
/// that leaves for a place in the open without probes, wherever the volume
/// stands, comes back as off a surface under the whole sky. The bricks share
/// the threads, which start once for each pass.
pub(super) fn bake_bricks(
    scene: &Scene,
    light: &Light,
    field: &Field,
    bricks: &[IVec3],
) -> Vec<BrickBaked> {
    let started = Instant::now();
    let baking = Baking::new(scene, light);
    // Where each of the bricks baked here is among them.
    let here: HashMap<IVec3, usize> = (bricks.iter().copied()).zip(0..).collect();
    let mut probes: Vec<Probe> = (bricks.iter())
        .flat_map(|brick| places(*brick))
        .map(Probe::at)
        .collect();
    let mut rays = vec![Ray::NONE; probes.len() * RAYS as usize];
    // What the probes had after each bounce but the last.
    let mut before: Vec<Vec<Corner>> = Vec::new();
    for bounce in 0..light.bounces.max(1) as usize {
        if bounce > 0 {
            let had = probes.iter().map(|probe| Corner {
                sh: probe.valid.then_some(probe.sh),
                inside: !probe.valid,
                reach: probe.reach,
            });
            before.push(had.collect());
        }
        let previous = before.last().map_or(&[][..], Vec::as_slice);
        let mut items: Vec<_> = (probes.iter_mut())
            .zip(rays.chunks_mut(RAYS as usize))
            .collect();
        parallel_on(threads(light.opens), &mut items, |(probe, rays)| {
            if bounce == 0 {
                baking.look(probe, rays);
                return;
            }
            baking.bounce(probe, rays, bounce, |brick| match here.get(&brick) {
                Some(at) => Source::Here(&previous[at * PROBES..][..PROBES]),
                None => field.source(brick),
            });
        });
    }
    let each = ms(started) / bricks.len().max(1) as f64;
    (probes.chunks(PROBES).enumerate())
        .map(|(number, probes)| {
            let mut report = Report {
                ms: each,
                ..Report::default()
            };
            let mut brick = Box::new(Brick::new(light.bounces));
            for (index, probe) in probes.iter().enumerate() {
                if probe.valid {
                    (brick.sh[index], brick.ring[index]) = (probe.sh, 0);
                    report.unlit += probe.unlit;
                } else {
                    report.invalid += 1;
                }
                brick.ways[index] = probe.ways;
                brick.reach[index] = probe.reach;
            }
            for (held, before) in brick.before.iter_mut().zip(&before) {
                for (held, had) in held.iter_mut().zip(&before[number * PROBES..]) {
                    *held = had.sh.unwrap_or_default();
                }
            }
            BrickBaked {
                probes: brick,
                report,
            }
        })
        .collect()
}

/// How deep into geometry light is filled, in probes: what a sample on a
/// surface reads is at most a cell's diagonal from a probe outside.
pub(super) const RINGS: u8 = 3;

/// A probe with no light: deeper in geometry than [`RINGS`].
pub(super) const UNFILLED: u8 = 255;

/// A fill not made yet, within [`fill`].
const PENDING: u8 = 253;

/// Fill the probes at `places` that sit inside geometry from their
/// neighbours, so a trilinear sample at a wall never reads a dark hole. A
/// probe on a surface (half its rays into the wall behind it) takes the
/// neighbours on the side its rays found open; one inside a wall takes the
/// side its nearest way out faces, so the room side of a thin wall does not
/// read the daylight beyond it; one with neither takes every neighbour with
/// a value. All light comes from probes with their own, a ring at a time up
/// to [`RINGS`], so it is the same whatever was filled before: where probes
/// changed, the places take in the `RINGS` around them, the farthest they
/// reach.
fn fill(field: &mut Field, places: impl Iterator<Item = IVec3>) {
    // By brick, whose neighbours are looked up once for each ring.
    let mut pending: HashMap<IVec3, Vec<(IVec3, u8)>> = HashMap::new();
    for place in places {
        let (brick, index) = within(place);
        if let Some(held) = field.edit(brick) {
            if !matches!(held.ring[index], 0 | PENDING) {
                held.ring[index] = PENDING;
                let local = place & (SIDE - 1);
                (pending.entry(brick).or_default()).push((local, held.ways[index]));
            }
        }
    }
    for ring in 1..=RINGS {
        let mut filled = Vec::new();
        for (brick, places) in &mut pending {
            let around = field.around(*brick);
            places.retain(|&(local, ways)| {
                // Of those with a value before this ring.
                let mean = |ways: u8| {
                    let mut sum = [Vec3::ZERO; 4];
                    let mut count = 0.0;
                    for (bit, beside) in BESIDE.iter().enumerate() {
                        if ways & (1 << bit) == 0 {
                            continue;
                        }
                        let (step, index) = within(local + *beside);
                        let Some(held) = around.beside(step).filter(|held| held.ring[index] < ring)
                        else {
                            continue;
                        };
                        for (sum, c) in sum.iter_mut().zip(held.sh[index]) {
                            *sum += c;
                        }
                        count += 1.0;
                    }
                    (count > 0.0).then(|| sum.map(|c| c / count))
                };
                let found = mean(ways).or_else(|| mean(u8::MAX));
                filled.extend(found.map(|sh| (*brick, local, sh)));
                found.is_none()
            });
        }
        for (brick, local, sh) in filled {
            field.set(brick, local, sh, ring);
        }
    }
    for (brick, places) in pending {
        for (local, _) in places {
            field.set(brick, local, [Vec3::ZERO; 4], UNFILLED);
        }
    }
}

/// Rec. 709 luminance.
pub(crate) fn luminance_of(colour: Vec3) -> f32 {
    colour.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// Run `work` over every item on the worker threads. Each takes the next
/// item as it ends one, so that none waits long for the last: a probe is
/// about 0.1 ms of work, and the bricks of a volume are hundreds of ends.
pub(super) fn parallel<T: Send>(items: &mut [T], work: impl Fn(&mut T) + Sync) {
    parallel_on(threads(false), items, work);
}

/// How many threads bake: the others are the product's and the render
/// thread's. While the box has no light yet, `opens`, more of them do.
fn threads(opens: bool) -> usize {
    let available = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    if opens {
        available * 3 / 4
    } else {
        available / 2
    }
}

fn parallel_on<T: Send>(threads: usize, items: &mut [T], work: impl Fn(&mut T) + Sync) {
    let threads = threads.min(items.len());
    if threads <= 1 {
        // This thread can do it, and may be the only one there is.
        items.iter_mut().for_each(work);
        return;
    }
    let items = std::sync::Mutex::new(items.iter_mut());
    let take = || loop {
        let Some(item) = items.lock().expect("items").next() else {
            break;
        };
        work(item);
    };
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(take);
        }
    });
}

/// IEEE half-precision bits of `value`, rounded to nearest even.
pub(crate) fn half_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x7f_ffff;
    if exponent == 0xff {
        // Infinity or NaN.
        return sign | 0x7c00 | if mantissa != 0 { 0x200 } else { 0 };
    }
    let unbiased = exponent - 127 + 15;
    if unbiased >= 0x1f {
        return sign | 0x7c00;
    }
    if unbiased <= 0 {
        if unbiased < -10 {
            return sign;
        }
        let mantissa = mantissa | 0x80_0000;
        let shift = (14 - unbiased) as u32;
        let half = mantissa >> shift;
        let remainder = mantissa & ((1 << shift) - 1);
        let halfway = 1 << (shift - 1);
        let rounded = if remainder > halfway || (remainder == halfway && half & 1 == 1) {
            half + 1
        } else {
            half
        };
        return sign | rounded as u16;
    }
    let half = ((unbiased as u32) << 10) | (mantissa >> 13);
    let remainder = mantissa & 0x1fff;
    let rounded = if remainder > 0x1000 || (remainder == 0x1000 && half & 1 == 1) {
        half + 1
    } else {
        half
    };
    sign | rounded as u16
}

pub(super) fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const ORIGIN: IVec3 = IVec3::ZERO;

    /// A brick whose every probe has this light of its own and no wall near.
    fn open_brick(sh: Sh) -> Box<Brick> {
        Box::new(Brick {
            sh: [sh; PROBES],
            ring: [0; PROBES],
            ..Brick::new(1)
        })
    }

    fn field(bricks: impl IntoIterator<Item = (IVec3, Sh)>) -> Field {
        let mut field = Field::default();
        for (brick, sh) in bricks {
            field.bricks.insert(brick, open_brick(sh).into());
        }
        field
    }

    fn at(field: &mut Field, place: [i32; 3]) -> (&mut Brick, usize) {
        let (brick, index) = within(IVec3::from_array(place));
        (field.edit(brick).expect("a brick"), index)
    }

    fn light(field: &Field, place: [i32; 3]) -> Sh {
        let (brick, index) = within(IVec3::from_array(place));
        let held = &field.bricks[&brick];
        assert_ne!(held.ring[index], UNFILLED, "no light at {place:?}");
        held.sh[index]
    }

    fn ring(field: &Field, place: IVec3) -> Option<u8> {
        let (brick, index) = within(place);
        Some(field.bricks.get(&brick)?.ring[index])
    }

    fn even(level: f32) -> Sh {
        [Vec3::splat(level), Vec3::ZERO, Vec3::ZERO, Vec3::ZERO]
    }

    fn halves([_, two, other]: Texel) -> [u16; 4] {
        bytemuck::cast([two, other])
    }

    fn all() -> impl Iterator<Item = IVec3> {
        places(ORIGIN)
    }

    /// Every number a field's bricks hold, in an order of their own.
    pub fn numbers(field: &Field) -> Vec<([i32; 3], Vec<f32>)> {
        let mut bricks: Vec<_> = (field.bricks.iter())
            .map(|(brick, held)| {
                let sh = held.sh.iter().flatten().flat_map(|c| c.to_array());
                let reach = held.reach.as_flattened().as_flattened();
                let rest = held.ring.iter().chain(reach);
                let rest = rest.map(|number| f32::from(*number));
                (brick.to_array(), sh.chain(rest).collect())
            })
            .collect();
        bricks.sort_by_key(|(brick, _): &([i32; 3], Vec<f32>)| *brick);
        bricks
    }

    /// The box bakes in the batch that looks around it for the first time.
    #[test]
    fn a_sheltered_place_just_found_is_not_in_the_open() {
        let (column, brick) = (IVec2::new(3, 4), IVec3::new(3, 1, 4));
        let mut field = Field::default();
        assert!(matches!(field.source(brick), Source::Open));
        field.shelter(&[(column, vec![brick])]);
        assert!(matches!(field.source(brick), Source::Unbaked));
    }

    #[test]
    fn probes_sit_on_a_world_lattice_within_the_cells_of_their_bricks() {
        // A spacing of 2 m puts probes at 0.5 + 2k, clear of 1 m voxel faces.
        for (spacing, first) in [(2.0, 0.5), (0.5, 0.25), (4.0, 0.5)] {
            let lattice = Lattice {
                spacing,
                from: IVec3::ZERO,
            };
            assert_eq!(lattice.position(ORIGIN), Vec3::splat(first));
            for brick in [ORIGIN, IVec3::new(-3, 1, -1)] {
                let corner = brick.as_vec3() * lattice.side();
                for (index, place) in places(brick).enumerate() {
                    assert_eq!(within(place), (brick, index));
                    let at = lattice.position(place);
                    assert_eq!(lattice.brick(at), brick);
                    assert!((at - corner).cmpge(Vec3::ZERO).all());
                }
                assert_eq!(places(brick).count(), PROBES);
            }
        }
    }

    #[test]
    fn a_uniform_sky_projects_to_its_irradiance_along_every_normal() {
        let directions = fibonacci(RAYS);
        let sh = project(&directions, directions.iter().map(|_| Vec3::splat(0.5)));
        for normal in [Vec3::Y, Vec3::X, -Vec3::Z, Vec3::new(0.6, 0.0, 0.8)] {
            let irradiance = irradiance_along(&sh, normal);
            let expected = 0.5 * std::f32::consts::PI;
            assert!(
                (irradiance.x - expected).abs() < 0.03,
                "{normal}: {irradiance} vs {expected}"
            );
        }
    }

    #[test]
    fn a_probe_on_a_surface_is_filled_from_the_side_it_is_open_to() {
        let (bright, dark) = (even(4.0), even(0.1));
        // Along x, in two bricks: a bright outdoor probe, one on the wall
        // between, a dark room probe; the wall probe's rays were open toward
        // the room.
        let mut walled = field([(ORIGIN, bright), (IVec3::X, dark)]);
        for index in 0..PROBES {
            if index % 8 == 7 {
                let (brick, _) = at(&mut walled, [0; 3]);
                brick.ring[index] = UNFILLED;
                brick.ways[index] = 1 << 1;
            }
        }
        fill(&mut walled, all());
        for (y, z) in [(0, 0), (3, 7), (7, 0)] {
            assert_eq!(ring(&walled, IVec3::new(7, y, z)), Some(1));
            assert_eq!(light(&walled, [7, y, z]), dark, "from the room's side");
        }
        // One with neither side averages its neighbours, and a later fill of
        // the same probes is made anew from the light there is.
        for _ in 0..2 {
            let (brick, index) = at(&mut walled, [7, 3, 3]);
            brick.ways[index] = 0;
            fill(&mut walled, all());
            let filled = light(&walled, [7, 3, 3])[0].x;
            assert!((filled - (4.0 + 0.1) / 2.0).abs() < 1e-5, "{filled}");
        }
    }

    #[test]
    fn light_is_filled_three_probes_deep() {
        let mut rock = field([(ORIGIN, even(1.0))]);
        for index in 0..PROBES {
            let (brick, _) = at(&mut rock, [0; 3]);
            brick.ring[index] = if index % 8 == 0 { 0 } else { UNFILLED };
        }
        fill(&mut rock, all());
        let rings = [0, 1, 2, 3, UNFILLED, UNFILLED].map(Some);
        for (x, expected) in (0..).zip(rings) {
            assert_eq!(ring(&rock, IVec3::new(x, 4, 4)), expected);
        }
        // Its light gone, so is what was filled from it.
        at(&mut rock, [0; 3]).0.ring = [UNFILLED; PROBES];
        fill(&mut rock, all());
        assert_eq!(ring(&rock, IVec3::new(1, 4, 4)), Some(UNFILLED));
    }

    /// A cell's corners in the open, but for what stands on some of the edges
    /// from them ([`corner_of`]), along an axis.
    fn cell(edges: &[(usize, usize, [u8; 2])]) -> [(bool, Reach); 8] {
        let mut corners = [(false, [[CLEAR; 2]; 3]); 8];
        for (corner, axis, reach) in edges {
            corners[*corner].1[*axis] = *reach;
        }
        corners
    }

    /// The steps packed for an axis ([`cell_walls`]).
    fn steps(walls: f32) -> [u32; 4] {
        let packed = (walls + MIDDLE) as u32;
        std::array::from_fn(|edge| packed >> (3 * edge) & STEPS)
    }

    #[test]
    fn a_cells_walls_say_where_they_cross_its_edges() {
        const OPEN: [u32; 4] = [STEPS; 4];
        // Across x from 0.4 to 0.8 between the first two and the last two
        // corners: at 0.6. The two edges between them pass it by.
        let mut corners = cell(&[(0, 0, [102, 51]), (6, 0, [102, 51])]);
        let crossed = [4, STEPS, STEPS, 4];
        assert_eq!(cell_walls(&corners).map(steps), [crossed, OPEN, OPEN]);
        // The first corner stands in the wall, which ends at 0.8 then.
        corners[0].0 = true;
        let [x, y, z] = cell_walls(&corners).map(steps);
        assert_eq!(x, [2, STEPS, STEPS, 4]);
        // The other edges from there run in the wall as far as is known.
        assert_eq!([y, z], [[3, STEPS, STEPS, STEPS]; 2]);
        // Both ends of an edge in it do not tell where it ends beside them.
        corners[1].0 = true;
        assert_eq!(cell_walls(&corners).map(steps)[0], crossed);
    }

    /// The wall of a round tower under a roof that stands out over it.
    #[test]
    fn a_wall_lies_where_the_edges_nearest_to_the_sample_cross_it() {
        // Between 0.1 and 0.4 along the lower edges, from 0.8 on along one of
        // the upper two.
        let wall = [25, 153];
        let mut corners = cell(&[(0, 0, wall), (4, 0, wall), (2, 0, [204, CLEAR])]);
        corners[3].0 = true;
        let walls = cell_walls(&corners);
        let kept = |x, y, z| beside_walls(Vec3::new(x, y, z), Vec3::ZERO, walls).x;
        // Beyond the wall below, and before the roof above.
        assert_eq!([kept(0.6, 0.0, 0.0), kept(0.1, 0.0, 0.0)], [1.0, 0.0]);
        assert_eq!(kept(0.6, 1.0, 0.0), 0.0);
        // Halfway up it is halfway out, and along the open edge there is none.
        assert_eq!([kept(0.7, 0.5, 0.0), kept(0.5, 0.5, 0.0)], [1.0, 0.0]);
        assert_eq!(kept(0.6, 1.0, 1.0), 0.6);
        // A surface has its own wall behind it.
        let facing = beside_walls(Vec3::new(0.5, 0.5, 0.0), Vec3::X, walls);
        assert_eq!(facing.x, 1.0);
    }

    /// The corner of a room between thin walls, the probes at the other three
    /// corners outside: neither wall goes on past the other.
    #[test]
    fn a_sample_in_a_corner_keeps_out_of_both_walls() {
        let corners = cell(&[(0, 0, [204, 25]), (0, 2, [204, 25])]);
        let kept = beside_walls(Vec3::new(0.6, 0.0, 0.6), Vec3::ZERO, cell_walls(&corners));
        assert!(kept.x < 0.15 && kept.z < 0.1, "{kept}");
    }

    /// A passage between the probes: a surface in it reads all eight, not the
    /// cell's highest alone, which may have no light.
    #[test]
    fn a_cell_with_every_probe_in_geometry_has_no_walls() {
        let mut rock = field([(ORIGIN, even(1.0))]);
        at(&mut rock, [0; 3]).0.ring = [UNFILLED; PROBES];
        let walls = |rock: &Field| rock.around(ORIGIN).walls(IVec3::ZERO);
        assert_eq!(walls(&rock), [NO_WALL; 3]);
        assert_eq!(steps(NO_WALL), [STEPS; 4]);
        // One open probe, and the cell is read from its side.
        let (brick, index) = at(&mut rock, [1, 1, 1]);
        brick.ring[index] = 0;
        assert_eq!(walls(&rock).map(steps), [[3; 4]; 3]);
    }

    #[test]
    fn a_brick_shows_its_neighbours_first_probes_and_fades_before_a_missing_one() {
        let mut pair = field([(ORIGIN, even(1.0)), (IVec3::X, even(2.0))]);
        assert!(!pair.frayed());
        let whole = [ORIGIN, IVec3::splat(SIDE)];
        let mut texels = Vec::new();
        pair.pack(0, ORIGIN, whole, false, &mut texels);
        // 9 × 9 × 9 places, three channels and the walls.
        assert_eq!(texels.len(), 729 * 4);
        let red = |texels: &[Texel], [x, y, z]: [usize; 3]| halves(texels[(z * 9 + y) * 9 + x])[0];
        assert_eq!(red(&texels, [7, 4, 4]), half_bits(1.0));
        assert_eq!(red(&texels, [8, 4, 4]), half_bits(2.0), "the next brick's");
        assert_eq!(red(&texels, [4, 8, 4]), half_bits(1.0), "its own nearest");
        // It counts whole up to the neighbour there is, and not at the sides
        // where there is none.
        for ([x, y, z], weight) in [([7, 4, 4], 1.0), ([8, 4, 4], 1.0), ([0, 4, 4], 0.0)] {
            assert_eq!(pair.around(ORIGIN).weight(IVec3::new(x, y, z)), weight);
            let last = &texels[729 * 3..];
            let at = ((z * 9 + y) * 9 + x) as usize;
            assert_eq!(halves(last[at])[3], half_bits(weight));
        }
        assert_eq!(pair.around(ORIGIN).weight(IVec3::new(8, 0, 4)), 0.0);
        // The neighbour goes: what showed it is to pack again.
        pair.keep(&[(ORIGIN, false)]);
        assert!(pair.frayed());
        let settled = pair.settle(Vec::new(), Vec::new(), false);
        assert!(!pair.frayed() && settled.bricks.is_empty());
        assert_eq!(settled.blocks, [ORIGIN]);
        assert_eq!(settled.texels.len(), 729 * 4);
        assert_eq!(red(&settled.texels, [8, 4, 4]), half_bits(1.0));
    }

    #[test]
    fn the_compact_encoding_keeps_the_colour_and_the_upward_light() {
        let sh = [
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::splat(1.0),
            Vec3::splat(1.0),
        ];
        let lone = field([(ORIGIN, sh)]);
        let mut texels = Vec::new();
        lone.pack(0, ORIGIN, [IVec3::ONE, IVec3::splat(2)], true, &mut texels);
        assert_eq!(texels.len(), 8 * 2);
        assert_eq!(halves(texels[0]), [1.0, 2.0, 3.0, 0.7152].map(half_bits));
        assert_eq!(halves(texels[8]), [0, 0, 0, half_bits(1.0)]);
    }

    /// What a brick's bake gives of the probes there: open, or inside geometry
    /// with a way out, or with none. Any numbers that follow from the place.
    fn baked_by_place(brick: IVec3) -> BrickBaked {
        let mut probes = open_brick(even(0.0));
        for (index, place) in places(brick).enumerate() {
            // splitmix64
            let mut state = (place.to_array().into_iter()).fold(1_u64, |state, k| {
                (state ^ i64::from(k) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            });
            let mut next = || {
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                ((z ^ (z >> 31)) >> 40) as f32 / (1 << 24) as f32
            };
            if next() < 0.06 {
                let mut any = || Vec3::new(next(), next(), next());
                probes.sh[index] = [any(), any(), any(), any()];
            } else {
                probes.sh[index] = [Vec3::ZERO; 4];
                probes.ring[index] = UNFILLED;
                probes.ways[index] = (next() * 64.0) as u8;
            }
        }
        BrickBaked {
            probes,
            report: Report::default(),
        }
    }

    #[test]
    fn what_fills_geometry_is_the_same_in_whatever_order_the_bricks_came() {
        let bricks: Vec<IVec3> = cells([ORIGIN, IVec3::new(2, 2, 2)]).collect();
        // The bricks' texels, as the texture ends with them: by the brick and
        // the place in its slot.
        type Drawn = HashMap<([i32; 3], u32), [u16; 4]>;
        let arrive = |field: &mut Field, drawn: &mut Drawn, order: &[IVec3], at_a_time: usize| {
            for some in order.chunks(at_a_time) {
                let baked = some.iter().map(|brick| (*brick, baked_by_place(*brick)));
                let settled = field.settle(baked.collect(), Vec::new(), false);
                for texel in settled.texels {
                    let (block, place) = (texel[0] >> 14, texel[0] & 0x3fff);
                    let brick = settled.blocks[block as usize].to_array();
                    drawn.insert((brick, place), halves(texel));
                }
            }
        };
        let (mut once, mut drawn) = (Field::default(), Drawn::new());
        arrive(&mut once, &mut drawn, &bricks, bricks.len());
        for ring in [0, 1, 2, RINGS, UNFILLED] {
            let probes = (once.bricks.values())
                .flat_map(|brick| brick.ring)
                .filter(|held| *held == ring);
            assert!(probes.count() > 20, "probes of ring {ring}");
        }
        for at_a_time in [1, 3] {
            let mut order: Vec<IVec3> = bricks.iter().rev().copied().collect();
            let (mut field, mut texture) = (Field::default(), Drawn::new());
            arrive(&mut field, &mut texture, &order, at_a_time);
            assert!(numbers(&field) == numbers(&once), "the light");
            assert!(texture == drawn, "the texture");
            // Again, over the fills there are, in an order of no rule.
            order.sort_by_key(|brick| (brick.dot(IVec3::new(7, 3, 5))) % 11);
            arrive(&mut field, &mut texture, &order, at_a_time);
            assert!(numbers(&field) == numbers(&once), "the light");
            assert!(texture == drawn, "the texture");
            // Some go, and come again.
            let left: Vec<_> = bricks[9..].iter().map(|brick| (*brick, false)).collect();
            field.keep(&left);
            texture.retain(|(brick, ..), _| field.bricks.contains_key(&IVec3::from_array(*brick)));
            arrive(&mut field, &mut texture, &bricks[..9], at_a_time);
            assert!(numbers(&field) == numbers(&once), "the light");
            assert!(texture == drawn, "the texture");
        }
    }
}
