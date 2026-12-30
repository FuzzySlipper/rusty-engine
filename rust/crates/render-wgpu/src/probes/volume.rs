//! Which bricks the volume keeps, and what of them there is to bake.
//!
//! A brick is a cell of the world with a number, and what it holds does not
//! depend on where the volume stands. The volume keeps the bricks of the
//! requested box and, as far as its window reaches, those of the places that
//! are sheltered (`survey.rs`), the nearest first, up to [`CAPACITY`]. A
//! sheltered place keeps its bricks while the box is elsewhere.

use std::collections::{BTreeSet, HashMap, HashSet};

use glam::{IVec2, IVec3, Vec3, Vec3Swizzles as _};
use render_model::IndirectLightDescriptor;

use super::bake::{cells, Lattice, Report, PROBES};
use super::mend::Changes;
use super::{is_lamp, LIGHT_ROW, RAYS};
use crate::tables::Aabb;

/// The most bricks the volume keeps: 48 MB of texture. A town of Dagger's
/// needs some 1,300.
pub(super) const CAPACITY: usize = 2048;
/// The bricks around the box's centre the volume may keep, along each axis: a
/// power of two, half to either side.
pub(super) const WINDOW: IVec3 = IVec3::new(64, 32, 64);
/// Metres after which the bricks' numbers begin again: the places of the
/// finest lattice stay whole numbers of 32 bits.
const AROUND_THE_WORLD: i64 = 1 << 28;
/// The most bricks a batch bakes, which light each other. Each probe keeps
/// the records of its rays until its batch is done.
pub(super) const BAKED_TOGETHER: usize = 64;
/// ... and while the box has bricks without any light: what the player waits
/// for comes sooner in one batch than in several, one after the other.
const OPENED_TOGETHER: usize = 256;
/// The most columns of bricks a batch surveys.
const SURVEYED_TOGETHER: usize = 1024;
/// A brick bakes once more if this share of its rays met a sheltered place
/// whose bounced light was not known yet: with fewer it is a few percent off.
pub(super) const UNLIT: f32 = 0.1;

/// How many times as long as it took the worker rests after a batch without a
/// brick of the box: one that has no light yet, or one that has. A town that
/// comes into reach, or a sun that moves over it, leaves the game its cores.
const REST_NEW: f64 = 1.0;
const REST_LATER: f64 = 4.0;

/// How soon a brick bakes, the first first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Turn {
    /// Something changed in reach of it.
    Now,
    /// It has no light of its own yet.
    New,
    /// The rest: far off, and what changed keeps changing or is the light of
    /// the whole world.
    Later,
}

/// A brick the volume keeps.
#[derive(Clone, Debug)]
pub(super) struct Kept {
    /// Its place in the texture.
    pub slot: u32,
    /// In the requested box.
    boxed: bool,
    sheltered: bool,
    /// Something changed since the last release: here, or everywhere.
    marked: Option<Change>,
    /// To bake, and since which release.
    due: Option<(Turn, u32)>,
    baking: bool,
    baked: bool,
    /// Which reading of the scene ([`Parts::readings`]) it last baked from.
    ///
    /// [`Parts::readings`]: crate::tables::Parts::readings
    read: u64,
    invalid: u32,
}

impl Kept {
    /// Of the box, and without any light yet.
    fn dark(&self) -> bool {
        self.boxed && !self.baked
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    Everywhere,
    Here,
}

/// What a batch is to do.
#[derive(Clone, Default)]
pub(super) struct Work {
    /// Columns of bricks to look for sheltered places in.
    pub survey: Vec<IVec2>,
    /// What changed that single probes bake again for, and then no bricks.
    pub mend: Option<Changes>,
    pub bake: Vec<IVec3>,
    /// Bricks of the box that have no light yet are among them.
    pub opens: bool,
    /// Every brick there is, with whether it is sheltered.
    pub kept: Vec<(IVec3, bool)>,
    /// How many times as long as it took to rest after it.
    pub rest: f64,
}

/// The requested volume: its bricks, and what is to do.
pub(super) struct Volume {
    pub request: IndirectLightDescriptor,
    pub lattice: Lattice,
    /// The first and the last brick of the box.
    boxed: [IVec3; 2],
    /// The first brick of the window.
    pub window: IVec3,
    bricks: HashMap<IVec3, Kept>,
    slots: BTreeSet<u32>,
    /// The sheltered bricks of each column surveyed.
    columns: HashMap<IVec2, Vec<IVec3>>,
    /// Columns to survey, and those once what changed there is released.
    unsurveyed: HashSet<IVec2>,
    changed: HashSet<IVec2>,
    release: u32,
    /// Bricks there was no room for.
    pub refused: u32,
    /// Bricks baked for the first time or gone since the texture was told.
    pub shown: HashSet<IVec3>,
}

impl Volume {
    pub fn new(request: IndirectLightDescriptor) -> Self {
        let mut volume = Self {
            request,
            lattice: Lattice {
                spacing: request.spacing,
                from: IVec3::ZERO,
            },
            boxed: [IVec3::ZERO; 2],
            window: IVec3::ZERO,
            bricks: HashMap::new(),
            slots: (0..CAPACITY as u32).collect(),
            columns: HashMap::new(),
            unsurveyed: HashSet::new(),
            changed: HashSet::new(),
            release: 0,
            refused: 0,
            shown: HashSet::new(),
        };
        volume.place(request);
        volume
    }

    /// Whether `request` is this volume in another place, about another origin
    /// or of another size:
    /// what its bricks hold is what they would.
    pub fn same_light(&self, request: &IndirectLightDescriptor) -> bool {
        self.request.spacing == request.spacing
            && self.request.bounces == request.bounces
            && self.request.ambient == request.ambient
    }

    /// The box is where `request` says now.
    pub fn place(&mut self, request: IndirectLightDescriptor) {
        self.request = request;
        self.lattice.from = IVec3::from_array(
            request
                .origin
                .map(|cell| -((cell % AROUND_THE_WORLD) as i32)),
        );
        let (centre, extent) = (Vec3::from(request.center), Vec3::from(request.extent));
        // The bricks of the probes around every cell the box touches: a floor
        // on its face takes its light from the probes on both sides.
        let (first, _) = self.lattice.place(centre - extent);
        let (last, past) = self.lattice.place(centre + extent);
        let last = last + IVec3::from(past.cmpgt(Vec3::ZERO));
        let brick = |place: IVec3| place.div_euclid(IVec3::splat(super::bake::SIDE));
        self.window = self.lattice.brick(centre) - WINDOW / 2;
        let edge = self.window + WINDOW - 1;
        self.boxed = [
            brick(first).clamp(self.window, edge),
            brick(last).clamp(self.window, edge),
        ];
        let columns = cells([self.window.with_y(0), edge.with_y(0)]).map(|at| at.xz());
        let all: HashSet<IVec2> = columns.collect();
        self.columns.retain(|column, _| all.contains(column));
        self.changed.retain(|column| all.contains(column));
        self.unsurveyed.retain(|column| all.contains(column));
        let new = all.into_iter().filter(|at| !self.columns.contains_key(at));
        self.unsurveyed.extend(new);
        self.reside();
    }

    /// Keep the box's bricks and the sheltered ones, the nearest first, and
    /// let the others go.
    fn reside(&mut self) {
        let middle = self.window + WINDOW / 2;
        let edge = self.window + WINDOW;
        let far = |brick: &IVec3| ((*brick - middle).length_squared(), brick.to_array());
        let boxed: Vec<IVec3> = cells(self.boxed).collect();
        let boxed: HashSet<IVec3> = boxed.into_iter().collect();
        let sheltered: HashSet<IVec3> = (self.columns.values().flatten().copied())
            .filter(|brick| brick.cmpge(self.window).all() && brick.cmplt(edge).all())
            .collect();
        let mut wanted: Vec<IVec3> = boxed.union(&sheltered).copied().collect();
        wanted.sort_unstable_by_key(|brick| (!boxed.contains(brick), far(brick)));
        self.refused = wanted.len().saturating_sub(CAPACITY) as u32;
        wanted.truncate(CAPACITY);
        let kept: HashSet<IVec3> = wanted.iter().copied().collect();
        self.bricks.retain(|brick, state| {
            let stays = kept.contains(brick);
            if !stays {
                self.slots.insert(state.slot);
                if state.baked {
                    self.shown.insert(*brick);
                }
            }
            stays
        });
        for brick in wanted {
            let state = self.bricks.entry(brick).or_insert_with(|| Kept {
                slot: self.slots.pop_first().expect("a slot for each brick"),
                boxed: false,
                sheltered: false,
                marked: None,
                due: Some((Turn::New, self.release)),
                baking: false,
                baked: false,
                read: 0,
                invalid: 0,
            });
            state.boxed = boxed.contains(&brick);
            state.sheltered = sheltered.contains(&brick);
        }
    }

    pub fn brick(&self, brick: IVec3) -> Option<&Kept> {
        self.bricks.get(&brick)
    }

    pub fn len(&self) -> usize {
        self.bricks.len()
    }

    pub fn sheltered(&self) -> usize {
        (self.bricks.values()).filter(|kept| kept.sheltered).count()
    }

    pub fn invalid(&self) -> u32 {
        self.bricks.values().map(|kept| kept.invalid).sum()
    }

    /// Slots of the texture up to the last one taken.
    pub fn slots(&self) -> u32 {
        (self.bricks.values())
            .map(|kept| kept.slot + 1)
            .max()
            .unwrap_or(0)
    }

    /// Whether the shader reads the brick.
    pub fn is_shown(&self, brick: IVec3) -> bool {
        self.bricks.get(&brick).is_some_and(|kept| kept.baked)
    }

    /// Whether every sheltered place of the columns `min..=max` overlaps is
    /// known and has its light.
    pub fn shelters(&self, min: Vec3, max: Vec3) -> bool {
        let [low, high] = [min, max].map(|at| self.lattice.brick(at).with_y(0));
        cells([low, high]).all(|column| {
            (self.columns.get(&column.xz()))
                .is_some_and(|bricks| bricks.iter().all(|brick| self.is_shown(*brick)))
        })
    }

    /// The kept bricks whose cells `min..=max` overlaps.
    pub fn touching(&self, min: Vec3, max: Vec3) -> Vec<IVec3> {
        let edge = self.window + WINDOW - 1;
        let [low, high] = [self.lattice.brick(min), self.lattice.brick(max)];
        if low.cmpgt(edge).any() || high.cmplt(self.window).any() {
            return Vec::new();
        }
        let (low, high) = (low.max(self.window), high.min(edge));
        let size = (high - low + 1).element_product() as usize;
        if size < self.bricks.len() {
            return (cells([low, high]))
                .filter(|brick| self.bricks.contains_key(brick))
                .collect();
        }
        (self.bricks.keys())
            .filter(|brick| brick.cmpge(low).all() && brick.cmple(high).all())
            .copied()
            .collect()
    }

    fn mark(&mut self, bricks: impl IntoIterator<Item = IVec3>, change: Change) {
        for brick in bricks {
            if let Some(kept) = self.bricks.get_mut(&brick) {
                kept.marked = kept.marked.max(Some(change));
            }
        }
    }

    /// What a change within `min..=max` that reaches `beyond` farther
    /// touches: the bricks there and those one around, or those within its
    /// reach, and the columns where it shelters something or lays it open.
    fn within(&self, min: Vec3, max: Vec3, beyond: f32) -> (Vec<IVec3>, Vec<IVec2>) {
        let around = Vec3::splat(self.lattice.side().max(beyond));
        let bricks = self.touching(min - around, max + around);
        let edge = self.window + WINDOW - 1;
        let low = self.lattice.brick(min).max(self.window);
        let high = self.lattice.brick(max).min(edge);
        let columns = cells([low.with_y(0), high.with_y(0)]).map(|at| at.xz());
        let columns = columns.filter(|_| low.y <= high.y).collect();
        (bricks, columns)
    }

    /// Whether such a change touches anything.
    pub fn is_reached(&self, min: Vec3, max: Vec3, beyond: f32) -> bool {
        let (bricks, columns) = self.within(min, max, beyond);
        !bricks.is_empty() || !columns.is_empty()
    }

    /// Such a change was: the bricks rebake, and the columns are looked at
    /// again.
    pub fn mark_bounds(&mut self, min: Vec3, max: Vec3, beyond: f32) {
        let (bricks, columns) = self.within(min, max, beyond);
        self.mark(bricks, Change::Here);
        self.changed.extend(columns);
    }

    /// `changes` were: the bricks they reach rebake.
    pub fn mark_changes(&mut self, changes: &Changes) {
        for (at, beyond) in changes.reaches() {
            self.mark_bounds(at.min, at.max, beyond);
        }
        for row in &changes.lamps {
            self.mark_light(row);
        }
    }

    /// `changes` were, and single probes rebake for them: only the columns are
    /// looked at again.
    pub fn look_again(&mut self, changes: &Changes) {
        for (at, _) in changes.reaches() {
            let (_, columns) = self.within(at.min, at.max, 0.0);
            self.changed.extend(columns);
        }
    }

    /// The bricks that `changes` reach have probes that baked from `reading`.
    fn mended(&mut self, changes: &Changes, reading: u64) {
        let around = |(at, beyond): (Aabb, f32)| self.within(at.min, at.max, beyond).0;
        let bricks = changes.reaches().flat_map(around);
        let lit = changes.lamps.iter().flat_map(|row| self.lit_by(row));
        let bricks: HashSet<IVec3> = bricks.chain(lit).collect();
        for brick in bricks {
            self.bricks.get_mut(&brick).expect("a kept brick").read = reading;
        }
    }

    /// What stood within `min..=max` since the reading `since` is drawn finer:
    /// the bricks around that were baked from it rebake, and if it was so
    /// `rough` that it may have sheltered what is open, or let in light where
    /// there is a roof, the columns are looked at again.
    pub fn mark_refined(&mut self, min: Vec3, max: Vec3, since: u64, rough: bool) -> bool {
        let around = Vec3::splat(self.lattice.side());
        let mut bricks = self.touching(min - around, max + around);
        bricks.retain(|brick| self.bricks.get(brick).is_some_and(|kept| kept.read > since));
        if rough {
            self.changed.extend(bricks.iter().map(|brick| brick.xz()));
        }
        let any = !bricks.is_empty();
        self.mark(bricks, Change::Here);
        any
    }

    /// The bricks a light row reaches: those within its range and one
    /// around, or every brick for an unbounded or global light.
    pub fn lit_by(&self, row: &[f32; LIGHT_ROW]) -> Vec<IVec3> {
        let range = row[7];
        if is_lamp(row) && range > 0.0 {
            let position = Vec3::new(row[4], row[5], row[6]);
            let reach = Vec3::splat(range + self.lattice.side());
            self.touching(position - reach, position + reach)
        } else {
            self.bricks.keys().copied().collect()
        }
    }

    /// A light changed: the bricks it reaches rebake.
    pub fn mark_light(&mut self, row: &[f32; LIGHT_ROW]) {
        let change = if is_lamp(row) {
            Change::Here
        } else {
            Change::Everywhere
        };
        self.mark(self.lit_by(row), change);
    }

    /// Every brick rebakes.
    pub fn mark_all(&mut self) {
        for kept in self.bricks.values_mut() {
            kept.marked = kept.marked.max(Some(Change::Everywhere));
        }
    }

    /// What was marked is to be baked, `at_once` if nothing had changed for a
    /// while before it. Returns whether there was anything.
    pub fn release(&mut self, at_once: bool) -> bool {
        self.release += 1;
        let mut any = !self.changed.is_empty();
        for kept in self.bricks.values_mut() {
            let Some(change) = kept.marked.take() else {
                continue;
            };
            any = true;
            let now = kept.boxed || (at_once && change == Change::Here);
            let turn = if now { Turn::Now } else { Turn::Later };
            // One already waiting keeps its place, or takes the better one.
            let waited = (kept.due).filter(|(before, _)| *before <= turn);
            kept.due = waited.or(Some((turn, self.release)));
        }
        self.unsurveyed.extend(self.changed.drain());
        any
    }

    /// Whether every brick is to bake.
    pub fn all_due(&self) -> bool {
        self.bricks.values().all(|kept| kept.due.is_some())
    }

    /// Whether all the bricks a light row reaches are to bake.
    pub fn all_lit_due(&self, row: &[f32; LIGHT_ROW]) -> bool {
        let lit = self.lit_by(row);
        lit.iter().all(|brick| self.bricks[brick].due.is_some())
    }

    /// Whether something is to do that does not wait for a rest to end.
    pub fn busy(&self) -> bool {
        let pressing = |kept: &Kept| match kept.due {
            Some((Turn::Now, _)) => true,
            Some((Turn::New, _)) => kept.boxed,
            Some((Turn::Later, _)) | None => false,
        };
        !self.unsurveyed.is_empty() || self.bricks.values().any(pressing)
    }

    /// Whether there are bricks with light that may be mended.
    pub fn is_lit(&self) -> bool {
        self.bricks.values().any(|kept| kept.baked)
    }

    /// Whether anything is to do.
    pub fn waiting(&self) -> bool {
        !self.unsurveyed.is_empty() || self.bricks.values().any(|kept| kept.due.is_some())
    }

    pub fn pending_bricks(&self) -> u32 {
        (self.bricks.values())
            .filter(|kept| kept.due.is_some() || kept.marked.is_some() || kept.baking)
            .count() as u32
    }

    /// Bricks of the box that have had no light yet.
    pub fn box_unlit(&self) -> u32 {
        (self.bricks.values()).filter(|kept| kept.dark()).count() as u32
    }

    /// The next batch's work, from a `reading` of the scene; `None` without
    /// any. What changed that is to `mend` comes before any brick.
    pub fn take_work(&mut self, reading: u64, mend: Option<Changes>) -> Option<Work> {
        let middle = self.window + WINDOW / 2;
        let mut survey: Vec<IVec2> = self.unsurveyed.iter().copied().collect();
        survey.sort_unstable_by_key(|at| ((*at - middle.xz()).length_squared(), at.to_array()));
        survey.truncate(SURVEYED_TOGETHER);
        for column in &survey {
            self.unsurveyed.remove(column);
        }
        let kept = |volume: &Self| {
            let bricks = volume.bricks.iter();
            bricks
                .map(|(brick, kept)| (*brick, kept.sheltered))
                .collect()
        };
        if let Some(changes) = &mend {
            self.mended(changes, reading);
            return Some(Work {
                survey,
                kept: kept(self),
                mend,
                ..Work::default()
            });
        }
        // Which bricks there are, and what is a sheltered place, is known
        // once each column has been looked at.
        let unknown = survey.iter().any(|at| !self.columns.contains_key(at));
        let mut due: Vec<_> = (self.bricks.iter())
            .filter_map(|(brick, kept)| {
                let (turn, release) = kept.due?;
                let turn = if kept.dark() { Turn::Now } else { turn };
                Some(((turn, release), !kept.boxed, *brick))
            })
            .filter(|((turn, _), ..)| *turn == Turn::Now || !unknown)
            .map(|((turn, release), outside, brick)| {
                let far = (brick - middle).length_squared();
                (turn, release, outside, far, brick.to_array())
            })
            .collect();
        due.sort_unstable();
        let first = due.first().map(|(turn, ..)| *turn);
        let opens =
            (due.first()).is_some_and(|(.., brick)| self.bricks[&IVec3::from_array(*brick)].dark());
        let most = if opens {
            OPENED_TOGETHER
        } else {
            BAKED_TOGETHER
        };
        let bake: Vec<IVec3> = (due.into_iter())
            .take_while(|(turn, ..)| Some(*turn) == first)
            .take(most)
            .map(|(.., brick)| IVec3::from_array(brick))
            .collect();
        for brick in &bake {
            let kept = self.bricks.get_mut(brick).expect("a kept brick");
            kept.due = None;
            kept.baking = true;
            kept.read = reading;
        }
        let boxed = bake.iter().any(|brick| self.bricks[brick].boxed);
        let rest = match first {
            Some(Turn::New) if !boxed => REST_NEW,
            Some(Turn::Later) => REST_LATER,
            _ => 0.0,
        };
        (!survey.is_empty() || !bake.is_empty()).then(|| Work {
            survey,
            mend: None,
            bake,
            opens,
            kept: kept(self),
            rest,
        })
    }

    /// The sheltered bricks of columns that were surveyed.
    pub fn surveyed(&mut self, found: Vec<(IVec2, Vec<IVec3>)>) {
        let mut other = false;
        for (column, bricks) in found {
            let within = column - self.window.xz();
            if within.cmplt(IVec2::ZERO).any() || within.cmpge(WINDOW.xz()).any() {
                continue;
            }
            let before = self.columns.insert(column, bricks);
            let bricks = &self.columns[&column];
            other |= before
                .as_ref()
                .map_or(!bricks.is_empty(), |before| before != bricks);
        }
        if other {
            self.reside();
        }
    }

    /// A brick came back; whether the volume still keeps it.
    pub fn arrived(&mut self, brick: IVec3, report: &Report) -> bool {
        let release = self.release;
        // One that went and came again bakes anew.
        let Some(kept) = self.bricks.get_mut(&brick).filter(|kept| kept.baking) else {
            return false;
        };
        kept.baking = false;
        kept.invalid = report.invalid;
        if report.unlit as f32 > UNLIT * (PROBES as u32 * RAYS) as f32 && kept.due.is_none() {
            kept.due = Some((Turn::New, release + 1));
        }
        if !std::mem::replace(&mut kept.baked, true) {
            self.shown.insert(brick);
        }
        true
    }

    /// The batch being baked is given up: what it had not finished is still
    /// to do.
    pub fn recall(&mut self, survey: &[IVec2]) {
        self.unsurveyed.extend(survey);
        let release = self.release;
        for kept in self.bricks.values_mut() {
            if std::mem::take(&mut kept.baking) && kept.due.is_none_or(|due| due.0 > Turn::Now) {
                kept.due = Some((Turn::Now, release));
            }
        }
    }

    /// Probes of the bricks there are.
    pub fn probes(&self) -> usize {
        self.bricks.len() * PROBES
    }
}

#[cfg(test)]
pub(super) mod tests {
    use render_model::IndirectAmbient;

    use super::*;

    pub fn descriptor(center: [f32; 3], extent: [f32; 3]) -> IndirectLightDescriptor {
        IndirectLightDescriptor {
            center,
            extent,
            spacing: 2.0,
            bounces: 1,
            ambient: IndirectAmbient::Sky,
            origin: [0; 3],
        }
    }

    /// Everything there is to do, batch by batch, as if it had been done:
    /// every column surveyed finds what `sheltered` says.
    fn finish(volume: &mut Volume, sheltered: impl Fn(IVec2) -> Vec<IVec3>) -> Vec<Work> {
        let mut done = Vec::new();
        while let Some(work) = volume.take_work(1, None) {
            let found = work.survey.iter().map(|at| (*at, sheltered(*at)));
            volume.surveyed(found.collect());
            for brick in &work.bake {
                volume.arrived(*brick, &Report::default());
            }
            done.push(work);
        }
        assert_eq!(volume.pending_bricks(), 0);
        done
    }

    fn baked(done: &[Work]) -> usize {
        done.iter().map(|work| work.bake.len()).sum()
    }

    /// 4 × 2 × 4 bricks of 16 m around the origin, baked.
    pub fn ground() -> Volume {
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0]));
        let done = finish(&mut volume, |_| Vec::new());
        // The box bakes once the columns nearest to it were looked at.
        assert_eq!(done[0].survey.len(), SURVEYED_TOGETHER);
        assert_eq!(done[0].bake.len(), 32);
        assert_eq!((volume.len(), baked(&done)), (4 * 2 * 4, 32));
        volume
    }

    fn released(volume: &mut Volume) -> usize {
        volume.release(true);
        baked(&finish(volume, |_| Vec::new()))
    }

    fn torch(position: [f32; 3], range: f32) -> [f32; LIGHT_ROW] {
        let mut row = [0.0; LIGHT_ROW];
        row[3] = 3.0;
        row[4..7].copy_from_slice(&position);
        row[7] = range;
        row
    }

    #[test]
    fn a_change_marks_the_bricks_it_reaches_and_a_light_those_in_its_range() {
        let mut volume = ground();
        let at = Vec3::new(19.0, 1.0, 19.0);
        volume.mark_bounds(at, at + 2.0, 0.0);
        assert_eq!(released(&mut volume), 8);
        // One beyond the bricks marks those within a brick of it.
        volume.mark_bounds(Vec3::new(40.0, 0.0, 1.0), Vec3::new(41.0, 1.0, 2.0), 0.0);
        assert_eq!(released(&mut volume), 2 * 3);
        // One farther out none, but what it shelters is looked at.
        let far = Vec3::new(300.0, 0.0, 1.0);
        assert!(volume.is_reached(far, far + 1.0, 0.0));
        volume.mark_bounds(far, far + 1.0, 0.0);
        volume.release(true);
        let work = volume.take_work(1, None).expect("a column to survey");
        assert_eq!(
            (&work.survey[..], work.bake.len()),
            (&[IVec2::new(18, 0)][..], 0)
        );
        volume.surveyed(vec![(IVec2::new(18, 0), Vec::new())]);
        // Past the window there is nothing to do.
        assert!(!volume.is_reached(Vec3::splat(9000.0), Vec3::splat(9001.0), 0.0));
        volume.mark_light(&torch([-20.0, 2.0, -20.0], 6.0));
        assert_eq!(released(&mut volume), 3 * 2 * 3);
        // An ambient row marks every brick.
        volume.mark_light(&[0.0; LIGHT_ROW]);
        assert_eq!(released(&mut volume), 32);
        volume.mark_all();
        volume.release(false);
        assert!(volume.all_due());
        assert_eq!(baked(&finish(&mut volume, |_| Vec::new())), 32);
    }

    #[test]
    fn a_moved_volume_keeps_its_bricks_and_bakes_only_the_new_ones() {
        let mut volume = ground();
        let slot = |volume: &Volume, brick| volume.brick(brick).map(|kept| kept.slot);
        let stays = IVec3::new(1, 0, 0);
        let before = slot(&volume, stays);
        volume.place(descriptor([16.0, 2.0, 0.0], [24.0, 4.0, 24.0]));
        assert_eq!(slot(&volume, stays), before);
        assert!(volume.is_shown(stays));
        // What went is told, with its slot free for what came.
        let gone = IVec3::new(-2, 0, 0);
        assert!(volume.shown.contains(&gone) && !volume.is_shown(gone));
        assert_eq!(volume.slots(), 32);
        assert_eq!(baked(&finish(&mut volume, |_| Vec::new())), 2 * 4);
        // A step within the same bricks bakes nothing.
        volume.place(descriptor([17.0, 2.0, 0.0], [24.0, 4.0, 24.0]));
        assert_eq!(baked(&finish(&mut volume, |_| Vec::new())), 0);
    }

    #[test]
    fn a_world_origin_that_moves_leaves_every_brick_where_it_is() {
        // About the world's middle, and so far out that an f32 has no metres.
        for origin in [[0, 0, 0], [-150_000_000, 0, 150_000_000]] {
            let request = IndirectLightDescriptor {
                origin,
                ..descriptor([40.0, 2.0, 0.0], [24.0, 4.0, 24.0])
            };
            let mut volume = Volume::new(request);
            finish(&mut volume, |_| Vec::new());
            let (window, place) = (volume.window, volume.window * super::super::bake::SIDE);
            let before = volume.lattice.position(place);
            // By no whole number of bricks.
            let by = [157, -3, 1001];
            let moved = IndirectLightDescriptor {
                origin: std::array::from_fn(|axis| origin[axis] + by[axis]),
                center: std::array::from_fn(|axis| request.center[axis] - by[axis] as f32),
                ..request
            };
            assert!(volume.same_light(&moved));
            volume.place(moved);
            assert!(volume.take_work(1, None).is_none(), "nothing to bake");
            assert_eq!(volume.window, window);
            let by = Vec3::from(by.map(|cell| cell as f32));
            assert_eq!(volume.lattice.position(place), before - by);
        }
    }

    #[test]
    fn a_sheltered_place_keeps_its_bricks_wherever_the_box_is() {
        let hall = [IVec3::new(12, 0, 0), IVec3::new(12, 1, 0)];
        let sheltered = |at: IVec2| {
            let under = hall.iter().filter(|brick| brick.xz() == at);
            under.copied().collect::<Vec<_>>()
        };
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0]));
        assert_eq!(baked(&finish(&mut volume, sheltered)), 32 + 2);
        assert_eq!((volume.len(), volume.sheltered()), (34, 2));
        let hall_and_ground = [Vec3::new(20.0, 0.0, 0.0), Vec3::new(210.0, 0.0, 9.0)];
        assert!(volume.shelters(hall_and_ground[0], hall_and_ground[1]));
        assert!(
            !volume.shelters(Vec3::ZERO, Vec3::X * 900.0),
            "past the window"
        );
        // The box passes over it and on.
        for x in [100.0, 200.0, 0.0] {
            volume.place(descriptor([x, 2.0, 0.0], [24.0, 4.0, 24.0]));
            let done = finish(&mut volume, sheltered);
            assert!(hall.iter().all(|brick| volume.is_shown(*brick)));
            assert!((done.iter()).all(|work| hall.iter().all(|brick| !work.bake.contains(brick))));
        }
        // Drawn a little finer it keeps them, whatever light it lets in now;
        // when it was a rough block before, it is looked at again.
        let roof = [Vec3::new(193.0, 9.0, 1.0), Vec3::new(206.0, 10.0, 14.0)];
        for (rough, left) in [(false, 2), (true, 0)] {
            assert!(volume.mark_refined(roof[0], roof[1], 0, rough));
            volume.release(true);
            finish(&mut volume, |_| Vec::new());
            assert_eq!(volume.sheltered(), left);
        }
        volume.mark_bounds(roof[0], roof[1], 0.0);
        volume.release(true);
        finish(&mut volume, sheltered);
        assert_eq!(volume.sheltered(), 2);
        // The roof goes, and with it the bricks.
        volume.mark_bounds(roof[0], roof[1], 0.0);
        volume.release(true);
        finish(&mut volume, |_| Vec::new());
        assert_eq!(volume.len(), 32);
        // Far past the window's edge it is not kept.
        volume.place(descriptor([5000.0, 2.0, 0.0], [24.0, 4.0, 24.0]));
        finish(&mut volume, sheltered);
        assert_eq!(volume.sheltered(), 0);
    }

    /// A scene with more sheltered bricks than there is room for keeps the
    /// box's and the nearest.
    #[test]
    fn there_is_a_most_of_bricks_and_the_nearest_have_the_room() {
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0]));
        finish(&mut volume, |at| vec![at.extend(0).xzy()]);
        assert_eq!(volume.len(), CAPACITY);
        assert_eq!(volume.slots(), CAPACITY as u32);
        // The window's 64 × 64 columns, and the box's bricks below the ground.
        assert_eq!(volume.refused, 64 * 64 + 16 - CAPACITY as u32);
        assert!(volume.is_shown(IVec3::new(1, -1, 1)) && volume.is_shown(IVec3::new(10, 0, 10)));
        assert!(volume.brick(IVec3::new(30, 0, 30)).is_none());
    }

    /// A new volume in a wood: the box has its light before the shelter all
    /// around it, however near.
    #[test]
    fn a_new_boxs_bricks_bake_before_the_shelter_around_it() {
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [60.0, 4.0, 8.0]));
        let mut baked = Vec::new();
        while volume.busy() {
            let work = volume.take_work(1, None).expect("work");
            let found = (work.survey.iter()).map(|at| (*at, vec![at.extend(1).xzy()]));
            volume.surveyed(found.collect());
            for brick in &work.bake {
                volume.arrived(*brick, &Report::default());
            }
            baked.push((work.bake.len(), work.rest));
        }
        // With the nearest columns; the others are looked at after it.
        assert_eq!(baked, [(32, 0.0), (0, 0.0), (0, 0.0), (0, 0.0)]);
        assert_eq!((volume.box_unlit(), volume.pending_bricks()), (0, 2016));
        assert!(!volume.busy() && volume.waiting());
    }

    #[test]
    fn what_changed_here_bakes_first_and_what_is_far_waits_its_turn() {
        let far = IVec3::new(12, 0, 0);
        let sheltered = |at: IVec2| {
            if at == far.xz() {
                vec![far]
            } else {
                Vec::new()
            }
        };
        let mut volume = Volume::new(descriptor([0.0, 2.0, 0.0], [24.0, 4.0, 24.0]));
        finish(&mut volume, sheltered);
        // The sun moved: the box's bricks, and then the far one.
        volume.mark_all();
        volume.release(true);
        let work = volume.take_work(1, None).expect("work");
        assert_eq!((work.bake.len(), work.rest), (32, 0.0));
        assert!(!volume.busy() && volume.waiting());
        let work = volume.take_work(1, None).expect("work");
        assert_eq!((&work.bake[..], work.rest), (&[far][..], REST_LATER));
        for brick in work.bake.iter().copied().chain(cells(volume.boxed)) {
            volume.arrived(brick, &Report::default());
        }
        // A breach there after a quiet while does not wait.
        let there = Vec3::new(200.0, 1.0, 1.0);
        volume.mark_bounds(there, there, 0.0);
        volume.release(true);
        assert!(volume.busy());
        assert_eq!(volume.take_work(1, None).expect("work").bake, [far]);
        // Given up, it is still to do.
        volume.recall(&[]);
        assert_eq!(volume.take_work(1, None).expect("work").bake, [far]);
        volume.arrived(far, &Report::default());
        // Something that keeps moving there does.
        finish(&mut volume, sheltered);
        volume.mark_bounds(there, there, 0.0);
        volume.release(false);
        let work = volume.take_work(1, None).expect("the column");
        assert_eq!(work.survey.len(), 1);
        assert_eq!(
            (&work.bake[..], volume.brick(far).is_some()),
            (&[far][..], true)
        );
    }

    #[test]
    fn a_brick_whose_light_met_dark_ones_bakes_again() {
        let mut volume = ground();
        let brick = IVec3::ZERO;
        volume.mark_light(&torch([8.0, 2.0, 8.0], 0.1));
        volume.release(true);
        let work = volume.take_work(1, None).expect("work");
        assert!(work.bake.contains(&brick));
        for baked in work.bake {
            let unlit = if baked == brick { 4000 } else { 3000 };
            let report = Report {
                unlit,
                ..Report::default()
            };
            assert!(volume.arrived(baked, &report));
        }
        assert_eq!(volume.take_work(1, None).expect("work").bake, [brick]);
    }

    #[test]
    fn mark_bounds_uses_volume_spacing_brick_size_instead_of_fixed_16m() {
        // Fine spacing = 0.5 m => 1 brick = 4 m. A point edit at origin should
        // reach one brick around (4 m), not 16 m (4 bricks away).
        let mut fine = Volume::new(IndirectLightDescriptor {
            spacing: 0.5,
            ..descriptor([0.0, 2.0, 0.0], [16.0, 4.0, 16.0])
        });
        finish(&mut fine, |_| Vec::new());
        let near_brick = IVec3::new(1, 0, 0); // [4..8 m]
        let far_brick = IVec3::new(3, 0, 0); // [12..16 m]
        assert!(fine.is_shown(near_brick) && fine.is_shown(far_brick));

        fine.mark_bounds(Vec3::splat(0.1), Vec3::splat(0.2), 0.0);
        fine.release(true);
        let work = fine.take_work(1, None).expect("work");
        assert!(
            work.bake.contains(&near_brick),
            "adjacent 4 m brick must rebake"
        );
        assert!(
            !work.bake.contains(&far_brick),
            "brick 12 m away (3 bricks at spacing 0.5) should not rebake"
        );
    }
}
