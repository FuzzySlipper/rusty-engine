//! Everybody who walks, stepped together.

mod faces;
mod side;

use crate::field::{Down, Field, Flight};
use crate::ground::{Air, Ground, Leap, Shut, BESIDE, NONE};
use crate::near::{Squares, Stood};
use crate::passage::Passages;
use crate::steer::{self, Near, Walls};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub use faces::Face;
use faces::Faces;
use side::{Asks, Spot, LEADS, STANDS};
pub use side::{Collision, Side};

/// Runs `work` for every number below a count, on threads if it has any.
pub trait Threads: Sync {
    fn each(&self, count: usize, work: &(dyn Fn(usize) + Sync));
}

/// Works on the calling thread alone.
pub struct Alone;

impl Threads for Alone {
    fn each(&self, count: usize, work: &(dyn Fn(usize) + Sync)) {
        (0..count).for_each(work);
    }
}

/// Bodies one piece of work goes over.
const PIECE: usize = 32;

fn spread<T: Send>(threads: &dyn Threads, items: &mut [T], work: impl Fn(usize, &mut T) + Sync) {
    if items.len() <= PIECE * 2 {
        for (index, item) in items.iter_mut().enumerate() {
            work(index, item);
        }
        return;
    }
    let pieces: Vec<Mutex<&mut [T]>> = items.chunks_mut(PIECE).map(Mutex::new).collect();
    threads.each(pieces.len(), &|piece| {
        let mut items = pieces[piece].lock().unwrap_or_else(|bad| bad.into_inner());
        for (within, item) in items.iter_mut().enumerate() {
            work(piece * PIECE + within, item);
        }
    });
}

/// Who moves a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mover {
    /// The crowd does.
    #[default]
    Crowd,
    /// The product does, by the velocity the crowd wants for it.
    Steered,
    /// The product does as it likes: the others go round it.
    Product,
}

/// What a body is and how it walks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub radius: f32,
    /// Metres from its front to its back; up to twice the radius it is round.
    pub length: f32,
    pub height: f32,
    /// Metres a second along the ground it walks when nothing hinders it.
    pub speed: f32,
    /// How much others make way for it, against 1.
    pub weight: f32,
    /// Metres it likes to keep from others where there is room.
    pub room: f32,
    /// The part of its radius it takes in a press, turned sideways; 1 for one
    /// that cannot turn.
    pub narrows: f32,
    /// How fast it gains and loses speed, in m/s².
    pub acceleration: f32,
    /// The ground it walks on: by it, which doors it may pass.
    pub ground: u64,
    /// Whether it takes the ground's drops and jumps.
    pub leaps: bool,
    pub mover: Mover,
}

impl Body {
    /// Metres from its middle to the middle of either end.
    fn half(&self) -> f32 {
        (self.length * 0.5 - self.radius).max(0.0)
    }
}

impl Default for Body {
    fn default() -> Self {
        Self {
            radius: 0.3,
            length: 0.0,
            height: 1.8,
            speed: 1.4,
            weight: 1.0,
            room: 0.2,
            narrows: 0.6,
            acceleration: 2.0,
            ground: 0,
            leaps: false,
            mover: Mover::Crowd,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Danger {
    One(u64),
    At([f32; 3]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Goal {
    /// Stays where it stands and comes back when it was pushed away.
    Stand,
    /// Goes to a point, which it has reached within so many metres.
    Go {
        to: [f32; 3],
        within: f32,
        /// The way it faces once there.
        yaw: Option<f32>,
        /// The body it goes there for. It neither goes round that one nor
        /// brakes for it, but doesn't walk into it either.
        whom: Option<u64>,
        /// Comes there as fast as it walks, and brakes no earlier than its
        /// acceleration needs.
        at_full_speed: bool,
    },
    /// Keeps a place behind another and to the right of its way.
    Follow { whom: u64, back: f32, right: f32 },
    /// Goes where the danger has at least so many metres to come.
    Flee { from: Danger, distance: f32 },
    /// Goes to whichever of the points with a number has the shortest way.
    Nearest { of: u64, within: f32 },
}

/// What it is like where a body is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Feeling {
    /// Grams in a cubic metre of the air it breathes.
    pub smoke: f32,
    /// Watts of light and heat on a square metre of it.
    pub glare: f32,
    /// Metres of water over its feet.
    pub water: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    /// Where it wants to be.
    #[default]
    Stands,
    Walks,
    /// Lets those from the other side of a narrow place through first.
    Waits,
    /// No way leads there. It stays where it is.
    NoWay,
    /// Drops or jumps, and is in the air.
    Leaps,
    /// In water too deep to walk in. The crowd leaves it where it is.
    Afloat,
}

/// One in the air.
#[derive(Debug, Clone, Copy)]
struct Flies {
    from: [f32; 3],
    to: [f32; 3],
    time: f32,
    takes: f32,
    /// Metres a second up at first, and lost each second.
    up: f32,
    gravity: f32,
    /// The part of its time it rises before it goes across, so as to come
    /// over a ledge.
    late: f32,
}

impl Flies {
    fn new(from: [f32; 3], to: [f32; 3], leap: &Leap, air: Air, speed: f32) -> Self {
        let rise = to[1] - from[1];
        let gravity = air.gravity.max(1.0);
        let takes = if leap.jump {
            let falls = (air.jump * air.jump - 2.0 * gravity * rise).max(0.0).sqrt();
            (air.jump + falls) / gravity
        } else {
            let across = apart(flat(from), flat(to));
            ((-rise).max(0.0) * 2.0 / gravity)
                .sqrt()
                .max(across / (speed.max(1.0) * 1.6))
        }
        .max(0.1);
        // Across once its feet are as high as the ledge.
        let clears = (air.jump * air.jump - 2.0 * gravity * rise.max(0.0)).max(0.0);
        let late = if leap.jump && rise > 0.0 {
            ((air.jump - clears.sqrt()) / gravity / takes).min(LATEST)
        } else {
            0.0
        };
        Self {
            from,
            to,
            time: 0.0,
            takes,
            up: rise / takes + gravity * takes * 0.5,
            gravity,
            late,
        }
    }

    fn at(&self) -> [f32; 3] {
        let across = ((self.time / self.takes - self.late) / (1.0 - self.late)).clamp(0.0, 1.0);
        let [x, z] = mix(flat(self.from), flat(self.to), across);
        let up = (self.up - self.gravity * self.time * 0.5) * self.time;
        [x, self.from[1] + up, z]
    }

    /// Metres a second across.
    fn velocity(&self) -> [f32; 2] {
        let across = self.takes * (1.0 - self.late);
        [0, 2].map(|axis| (self.to[axis] - self.from[axis]) / across)
    }

    fn rise(&self) -> f32 {
        self.up - self.gravity * self.time
    }

    /// How one the product moves is to go across now, from where it is, so
    /// that it is over the landing when it comes down.
    fn guides(&self, at: [f32; 2]) -> [f32; 2] {
        if self.time < self.takes * self.late {
            return [0.0; 2];
        }
        let left = (self.takes - self.time).max(LONGEST_STEP * 0.5);
        let most = 2.0 * self.velocity()[0].hypot(self.velocity()[1]);
        at_most(
            [0, 1].map(|axis| (self.to[axis * 2] - at[axis]) / left),
            most,
        )
    }
}

/// Metres over its landing at which one the product moves is down, and the
/// seconds more it has for it.
const DOWN: f32 = 0.2;
const LATE: f32 = 1.0;
/// The part of a jump up that at the latest one begins to go across.
const LATEST: f32 = 0.6;

/// Points a leader came by, a step apart, the newest last.
#[derive(Debug, Clone, Default)]
struct Trail {
    points: Vec<[f32; 2]>,
}

const PACE: f32 = 0.2;
const LONGEST_TRAIL: usize = 400;

impl Trail {
    fn start(at: [f32; 2], yaw: f32) -> Self {
        let ahead = heading(yaw);
        Self {
            points: (0..LONGEST_TRAIL)
                .rev()
                .map(|step| {
                    let far = step as f32 * PACE;
                    [at[0] - ahead[0] * far, at[1] - ahead[1] * far]
                })
                .collect(),
        }
    }

    fn come(&mut self, at: [f32; 2]) {
        while let Some(last) = self.points.last().copied() {
            let far = apart(last, at);
            if far < PACE {
                break;
            }
            let share = PACE / far;
            self.points.push([
                last[0] + (at[0] - last[0]) * share,
                last[1] + (at[1] - last[1]) * share,
            ]);
        }
        if self.points.len() > LONGEST_TRAIL * 2 {
            self.points.drain(..LONGEST_TRAIL);
        }
    }

    /// The point `back` metres behind a leader at `at`, and the way there.
    fn place(&self, at: [f32; 2], yaw: f32, back: f32, right: f32) -> ([f32; 2], [f32; 2]) {
        let point = |back: f32| -> [f32; 2] {
            let last = self.points.len() - 1;
            let first = apart(self.points[last], at);
            if back <= first {
                let share = if first > 1e-4 {
                    (back / first).max(0.0)
                } else {
                    0.0
                };
                return mix(at, self.points[last], share);
            }
            let steps = (back - first) / PACE;
            let whole = (steps as usize).min(last.saturating_sub(1));
            mix(
                self.points[last - whole],
                self.points[last - whole - 1],
                (steps - whole as f32).min(1.0),
            )
        };
        let (front, behind) = (point(back - 0.5), point(back + 0.5));
        let way = [front[0] - behind[0], front[1] - behind[1]];
        let long = way[0].hypot(way[1]);
        let ahead = if long > 0.05 && back > 0.5 {
            [way[0] / long, way[1] / long]
        } else {
            heading(yaw)
        };
        let on = if back >= 0.0 {
            point(back)
        } else {
            [at[0] - ahead[0] * back, at[1] - ahead[1] * back]
        };
        ([on[0] - ahead[1] * right, on[1] + ahead[0] * right], ahead)
    }
}

/// Where a walker whose goal is out of sight found its way to lead, while it
/// stays in one cell.
#[derive(Debug, Clone, Copy)]
struct Aim {
    /// What it was found from: the goal's point or the danger's, and the cell.
    to: [f32; 3],
    cell: u32,
    until: u64,
    /// The point it goes toward.
    point: [f32; 2],
    field: u32,
    left: f32,
    parted: bool,
    door: Door,
}

#[derive(Debug, Clone)]
struct Walker {
    id: u64,
    body: Body,
    goal: Goal,
    /// Where one who stands belongs.
    spot: [f32; 3],
    at: [f32; 3],
    cell: u32,
    /// The ground, the view's faces cache, and the cell whose walls it has asked for.
    looked: (u64, u32, u32),
    /// Navigation area numbers this body leaves out, sorted and unique.
    ignored: Box<[u64]>,
    /// The view of its ground it walks on (0 is the default).
    view: u32,
    velocity: [f32; 2],
    wanted: [f32; 2],
    /// Toward the next stretch of its way.
    ahead: [f32; 2],
    yaw: f32,
    face: Option<f32>,
    state: State,
    /// Seconds in this state, and seconds it got nowhere.
    since: f32,
    held: f32,
    /// Seconds it has been almost there.
    close: f32,
    /// How far it has turned sideways to come through, 0 to 1.
    slim: f32,
    left: f32,
    field: u32,
    /// The passage it is in or before, and the side it came from.
    pass: Option<(u32, u8)>,
    /// Metres to that passage, less than nothing inside.
    far: f32,
    inside: bool,
    /// Where two like it cannot be side by side next on its way.
    gap: Option<Gap>,
    /// The side it came into its last passage from.
    came: u8,
    /// The passage it has just come out of and where.
    leaves: Option<(u32, [f32; 2])>,
    fresh: bool,
    in_ranks: bool,
    trail: Option<Box<Trail>>,
    flies: Option<Flies>,
    aim: Option<Aim>,
    /// A wall is between it and the end of its way, however little is left of that.
    parted: bool,
    /// The cell in which it got nowhere, until it is past it.
    lost: u32,
    feels: Feeling,
    afloat: bool,
    /// Put somewhere, and not yet on the ground there: it may be in water.
    put: bool,
    /// Where it comes out of what was put down on it, or of a wall or somebody it was
    /// pressed into. Until it is there it goes nowhere else, and nobody moves it.
    out: Option<[f32; 3]>,
    /// Its ground changed under it, and its walls have not been asked for since.
    pressed: bool,
    /// Where it came in, until its side is known.
    lands: Option<[f32; 3]>,
    /// From where its cell is looked for next.
    side: Side,
    asks: Asks,
    /// From where the cell of its goal's point is looked for.
    goal_side: Side,
}

/// What reading a walker gives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub id: u64,
    pub at: [f32; 3],
    /// Metres a second along x and z: how it went, or for one that is steered
    /// how it wants to go.
    pub velocity: [f32; 2],
    /// Metres a second up, in the air.
    pub rise: f32,
    pub yaw: f32,
    pub state: State,
    /// Seconds others have kept it from getting on.
    pub held: f32,
    /// Metres its way still is.
    pub left: f32,
    /// How far it turns its shoulders to come through, 0 to 1.
    pub sideways: f32,
    pub feels: Feeling,
}

/// Who thinks how often.
#[derive(Debug, Clone, Default)]
pub struct Focus {
    /// Where somebody looks; without any, everybody is near.
    pub points: Vec<[f32; 3]>,
    /// Up to here everybody thinks each step.
    pub near: f32,
    /// Beyond here nobody goes round others.
    pub far: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tally {
    pub walkers: u32,
    pub walking: u32,
    pub waiting: u32,
    pub no_way: u32,
    pub leaping: u32,
    pub afloat: u32,
    /// Those who thought in the last step.
    pub thought: u32,
    pub fields: u32,
    pub passages: u32,
    /// Cells fields grew over in the last step.
    pub cells: u32,
}

/// Where a field leads.
#[derive(Clone, Copy, PartialEq)]
enum End {
    Cell(u32),
    /// Any of the points with a number.
    Any(u64),
}

/// A navigation area on a ground that individual bodies may leave out.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub id: u64,
    /// What a metre over its cells costs, or infinite when it closes them.
    pub cost: f32,
    pub cells: Vec<u32>,
}

struct Shared {
    id: u32,
    ground: u64,
    view: u32,
    goal: End,
    /// For those who take drops and jumps.
    leaps: bool,
    field: Field,
    /// Its successor, while the ground or the queues have changed.
    next: Option<Field>,
    stale: bool,
    /// Costs changed once more while its successor grew.
    again: bool,
    /// Only costs are others, so that its ways still lead there.
    leads: bool,
    /// The step in which it was made or its latest successor took over.
    renewed: u64,
    used: u64,
    wanted: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Key {
    One(u64),
    Cell(u32),
}

struct Escape {
    key: Key,
    ground: u64,
    view: u32,
    leaps: bool,
    /// Whether the danger comes over drops and jumps too.
    comes: bool,
    from: u32,
    reach: f32,
    flight: Flight,
    used: u64,
}

struct View {
    ground: Arc<Ground>,
    passages: Passages,
    faces: Faces,
}

struct Variant {
    id: u32,
    /// Area numbers present on this floor that this view leaves out, sorted and unique.
    ignored: Box<[u64]>,
    ground: Arc<Ground>,
    /// Own passages when leaving out closed areas changed which cells are open;
    /// None shares the floor's default passages.
    passages: Option<Passages>,
    /// Own faces when leaving out closed areas changed which cells are open;
    /// None shares the floor's default faces.
    faces: Option<Faces>,
}

/// Per-cell danger readings for pricing a ground view against its own previous
/// costs (reopening threshold and cost-step hysteresis).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DangerCell {
    pub cell: u32,
    pub water: f32,
    pub more: f32,
}

/// Danger readings over the open cells of a ground, independent of which
/// navigation areas an individual body leaves out.
#[derive(Debug, Clone, PartialEq)]
pub struct DangerCosts {
    pub wades: f32,
    pub cells: Vec<DangerCell>,
}

impl DangerCosts {
    /// What a way costs by a danger that is not worth telling.
    pub const NOTHING: f32 = 0.4;
    /// The part of the depth one walks in at which a cell is open again.
    pub const OPENS: f32 = 0.85;
    /// The dearest a danger makes a metre; a way takes none for more.
    pub const DEAREST: f32 = 64.0;

    /// Applies these danger readings to `cost`. For each cell with danger,
    /// `prev(cell)` returns `(previous_cost, previously_closed_by_water)` for
    /// cost-step smoothing and the `OPENS` water reopening threshold. Returns
    /// how many open cells were made dearer or closed.
    pub fn apply(&self, cost: &mut [f32], prev: impl Fn(u32) -> (f32, bool)) -> u32 {
        let mut dearer = 0;
        for cell in &self.cells {
            let slot = &mut cost[cell.cell as usize];
            if slot.is_infinite() {
                continue;
            }
            let (was, was_flooded) = prev(cell.cell);
            let least = if was_flooded { Self::OPENS } else { 1.0 };
            if cell.water > self.wades * least {
                *slot = f32::INFINITY;
                dearer += 1;
            } else if cell.more > Self::NOTHING {
                *slot = dearer_by(*slot, cell.more, was);
                dearer += 1;
            }
        }
        dearer
    }

    /// Sorted cell indices closed by water under these danger readings, given
    /// whether each cell was previously closed by water.
    fn water_closed(&self, was_flooded: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut closed = Vec::new();
        for cell in &self.cells {
            let least = if was_flooded(cell.cell) {
                Self::OPENS
            } else {
                1.0
            };
            if cell.water > self.wades * least {
                closed.push(cell.cell);
            }
        }
        closed
    }
}

/// What a cell costs with a danger that is worth so much, and that was priced
/// before: never less than without it.
pub fn dearer_by(cost: f32, more: f32, was: f32) -> f32 {
    stepped((cost + more).min(DangerCosts::DEAREST), was).max(cost)
}

/// The nearest step to a cost, or the one there was while it is about right.
fn stepped(cost: f32, was: f32) -> f32 {
    if was > 1.0 && (0.75..1.34).contains(&(cost / was)) {
        was
    } else {
        ((cost.log2() * 2.0).round() * 0.5).exp2()
    }
}

struct Floor {
    id: u64,
    default: View,
    base_cost: Option<Vec<f32>>,
    areas: Vec<Area>,
    dangers: Option<DangerCosts>,
    /// Sorted cell indices currently closed by water, independent of areas.
    water_closed: Vec<u32>,
    variants: Vec<Variant>,
    next_view: u32,
}

#[derive(Clone, Copy)]
struct FloorView<'a> {
    id: u64,
    view: u32,
    ground: &'a Ground,
    passages: &'a Passages,
    faces: &'a Faces,
}

impl Floor {
    fn new(
        id: u64,
        default: View,
        base_cost: Option<Vec<f32>>,
        areas: Vec<Area>,
        dangers: Option<DangerCosts>,
        water_closed: Vec<u32>,
    ) -> Self {
        Self {
            id,
            default,
            base_cost,
            areas,
            dangers,
            water_closed,
            variants: Vec::new(),
            next_view: 0,
        }
    }

    fn view(&self, view: u32) -> FloorView<'_> {
        if view != 0 {
            if let Some(variant) = self.variants.iter().find(|variant| variant.id == view) {
                return FloorView {
                    id: self.id,
                    view,
                    ground: &variant.ground,
                    passages: variant.passages.as_ref().unwrap_or(&self.default.passages),
                    faces: variant.faces.as_ref().unwrap_or(&self.default.faces),
                };
            }
        }
        FloorView {
            id: self.id,
            view: 0,
            ground: &self.default.ground,
            passages: &self.default.passages,
            faces: &self.default.faces,
        }
    }

    /// Which faces cache a view uses (0 for default and cost-only variants).
    fn faces_of(&self, view: u32) -> u32 {
        if view != 0
            && self
                .variants
                .iter()
                .any(|variant| variant.id == view && variant.faces.is_some())
        {
            view
        } else {
            0
        }
    }

    /// Mutable access to a view's ground and its faces cache.
    fn ground_and_faces_mut(&mut self, view: u32) -> (&Ground, &mut Faces, u32) {
        if view != 0 {
            if let Some(index) = self.variants.iter().position(|variant| variant.id == view) {
                let variant = &mut self.variants[index];
                if let Some(faces) = &mut variant.faces {
                    return (&variant.ground, faces, view);
                }
                return (&variant.ground, &mut self.default.faces, 0);
            }
        }
        (&self.default.ground, &mut self.default.faces, 0)
    }

    fn has_view(&self, view: u32) -> bool {
        view == 0 || self.variants.iter().any(|variant| variant.id == view)
    }

    fn effective_ignored(&self, ignored: &[u64]) -> Vec<u64> {
        if ignored.is_empty()
            || self.areas.is_empty()
            || self.base_cost.is_none()
            || !self
                .areas
                .iter()
                .any(|area| ignored.binary_search(&area.id).is_ok())
        {
            return Vec::new();
        }
        let mut effective = Vec::new();
        for &id in ignored {
            if self.areas.iter().any(|area| area.id == id) {
                effective.push(id);
            }
        }
        effective
    }

    fn cost_without(&self, effective: &[u64], prior: Option<&Ground>) -> Vec<f32> {
        let mut cost = self
            .base_cost
            .as_ref()
            .expect("base cost with areas")
            .clone();
        let mut affected = if prior.is_none() && self.dangers.is_some() {
            vec![false; cost.len()]
        } else {
            Vec::new()
        };
        for area in &self.areas {
            if effective.binary_search(&area.id).is_ok() {
                if !affected.is_empty() {
                    for &cell in &area.cells {
                        affected[cell as usize] = true;
                    }
                }
                continue;
            }
            for &cell in &area.cells {
                let slot = &mut cost[cell as usize];
                *slot = slot.max(area.cost);
            }
        }
        if let Some(dangers) = &self.dangers {
            dangers.apply(&mut cost, |cell| {
                let was = match prior {
                    Some(ground) => ground.cost(cell),
                    None if affected[cell as usize] => 1.0,
                    None => self.default.ground.cost(cell),
                };
                let was_flooded = self.water_closed.binary_search(&cell).is_ok();
                (was, was_flooded)
            });
        }
        cost
    }

    /// Finds or builds the view leaving out `ignored` (sorted and unique).
    fn resolve(&mut self, ignored: &[u64]) -> u32 {
        let effective = self.effective_ignored(ignored);
        if effective.is_empty() {
            return 0;
        }
        if let Some(variant) = self
            .variants
            .iter()
            .find(|variant| variant.ignored.as_ref() == effective.as_slice())
        {
            return variant.id;
        }
        let cost = self.cost_without(&effective, None);
        if self.dangers.is_none() && self.default.ground.same_costs(&cost) {
            return 0;
        }
        let (ground, closed) = self.default.ground.with_costs(cost);
        let (passages, faces) = if closed {
            (Some(Passages::new(&ground)), Some(Faces::default()))
        } else {
            (None, None)
        };
        self.next_view += 1;
        let id = self.next_view;
        self.variants.push(Variant {
            id,
            ignored: effective.into_boxed_slice(),
            ground: Arc::new(ground),
            passages,
            faces,
        });
        id
    }

    fn shift(&mut self, by: [f32; 3]) {
        let ground = Arc::make_mut(&mut self.default.ground);
        ground.set_origin(moved(ground.origin(), by));
        self.default.passages.shift([by[0], by[2]]);
        for variant in &mut self.variants {
            let ground = Arc::make_mut(&mut variant.ground);
            ground.set_origin(moved(ground.origin(), by));
            if let Some(passages) = &mut variant.passages {
                passages.shift([by[0], by[2]]);
            }
        }
    }
}

/// A ground with its narrow places found, ready for a crowd.
#[derive(Debug, Clone)]
pub struct Plan {
    ground: Arc<Ground>,
    /// None where they are those the crowd has.
    passages: Option<Passages>,
    /// What each cell costs before `Dear` and `Closed` navigation areas.
    base_cost: Option<Vec<f32>>,
    /// The `Dear` and `Closed` navigation areas on this ground.
    areas: Vec<Area>,
    /// Danger readings applied on top of each view's applicable areas.
    dangers: Option<DangerCosts>,
}

impl Plan {
    pub fn new(ground: Ground) -> Self {
        Self {
            passages: Some(Passages::new(&ground)),
            ground: Arc::new(ground),
            base_cost: None,
            areas: Vec::new(),
            dangers: None,
        }
    }

    /// The ground a crowd has, with what a metre over each cell costs now and
    /// which steps are closed, as [`Ground::set_costs`] takes them. It is only
    /// for that crowd, and until it is given another ground.
    pub fn with_costs(mut ground: Ground, cost: Vec<f32>, shut: Shut) -> Self {
        if ground.set_costs(cost, shut) {
            Self::new(ground)
        } else {
            Self {
                ground: Arc::new(ground),
                passages: None,
                base_cost: None,
                areas: Vec::new(),
                dangers: None,
            }
        }
    }

    /// What each cell costs before `Dear` and `Closed` navigation areas, and
    /// the areas that individual bodies may leave out.
    pub fn with_areas(mut self, base_cost: Vec<f32>, areas: Vec<Area>) -> Self {
        if !areas.is_empty() {
            self.base_cost = Some(base_cost);
            self.areas = areas;
        }
        self
    }

    /// Danger readings applied on top of each view's effective area costs.
    pub fn with_dangers(mut self, dangers: DangerCosts) -> Self {
        if !dangers.cells.is_empty() {
            self.dangers = Some(dangers);
        }
        self
    }

    /// Moves it as [`Crowd::shift`] does everything else.
    pub fn shift(&mut self, by: [f32; 3]) {
        let ground = Arc::make_mut(&mut self.ground);
        ground.set_origin(moved(ground.origin(), by));
        if let Some(passages) = &mut self.passages {
            passages.shift([by[0], by[2]]);
        }
    }

    pub fn ground(&self) -> &Ground {
        &self.ground
    }
}

fn moved(at: [f32; 3], by: [f32; 3]) -> [f32; 3] {
    [at[0] + by[0], at[1] + by[1], at[2] + by[2]]
}

#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Nothing,
    /// A field to an end.
    Field(End),
    /// A field to grow as far as where the walker stands.
    Grow(u32),
    /// From a danger, that may leap or not, in a cell, with metres to safety.
    Flight(Key, bool, u32, f32),
}

/// Where a way leads: to a point, or to any of those with a number, of which
/// it is the first.
#[derive(Clone, Copy)]
struct Toward {
    point: [f32; 3],
    side: Side,
    any: Option<u64>,
}

impl From<[f32; 3]> for Toward {
    fn from(point: [f32; 3]) -> Self {
        Self {
            point,
            side: Side::Here,
            any: None,
        }
    }
}

/// The cells a field to an end grows from.
fn seeds(end: End, points: &BTreeMap<u64, Vec<Spot>>, floor: FloorView<'_>) -> Vec<(u32, f32)> {
    match end {
        End::Cell(cell) => vec![(cell, 0.0)],
        End::Any(of) => (points.get(&of).into_iter().flatten())
            .filter_map(|point| Some((point.cell(floor)?, 0.0)))
            .collect(),
    }
}

#[derive(Clone, Copy)]
struct Thought {
    new: bool,
    wanted: [f32; 2],
    ahead: [f32; 2],
    face: Option<f32>,
    state: State,
    left: f32,
    field: u32,
    pass: Option<(u32, u8)>,
    far: f32,
    inside: bool,
    gap: Option<Gap>,
    in_ranks: bool,
    /// The leap its way goes on with from here.
    leap: Option<u32>,
    aim: Option<Aim>,
    parted: bool,
    lost: u32,
    /// The cell beside its own that it stands in, if that is so.
    over: u32,
    ask: Ask,
}

#[derive(Clone, Copy, Default)]
struct Stand {
    at: [f32; 2],
    y: f32,
    cell: u32,
    radius: f32,
    /// From its middle to the middle of its front end.
    half: [f32; 2],
    weight: f32,
    /// Nobody pushes it here.
    fixed: bool,
    alone: bool,
}

const TOUCHING: usize = 12;

#[derive(Default)]
pub struct Crowd {
    walkers: Vec<Walker>,
    floors: Vec<Floor>,
    fields: Vec<Shared>,
    escapes: Vec<Escape>,
    next_field: u32,
    clock: u64,
    focus: Focus,
    points: BTreeMap<u64, Vec<Spot>>,
    /// Metres of water from which a body no longer walks; none as long as
    /// nobody has felt anything.
    wades: Option<f32>,
    felt: Vec<Feeling>,
    squares: Squares,
    /// Those longer than wide, and who of them stands where.
    long: Vec<u32>,
    longest: f32,
    long_squares: Squares,
    thoughts: Vec<Thought>,
    stands: Vec<Stand>,
    moved: Vec<Stand>,
    touching: Vec<[u32; TOUCHING]>,
    cells: u32,
}

fn apart(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn point(at: [f32; 2], half: [f32; 2], share: f32) -> [f32; 2] {
    [at[0] + half[0] * share, at[1] + half[1] * share]
}

/// How far along itself, from its back at −1 to its front at 1, a long body is
/// nearest to a point.
fn along(at: [f32; 2], half: [f32; 2], to: [f32; 2]) -> f32 {
    let long = dot(half, half);
    if long < 1e-6 {
        return 0.0;
    }
    (dot([to[0] - at[0], to[1] - at[1]], half) / long).clamp(-1.0, 1.0)
}

/// Where two bodies are nearest to one another, along their middles.
fn between(a: ([f32; 2], [f32; 2]), b: ([f32; 2], [f32; 2])) -> ([f32; 2], [f32; 2]) {
    if a.1 == [0.0; 2] && b.1 == [0.0; 2] {
        return (a.0, b.0);
    }
    // Two lines are nearest at an end of one of them, or cross.
    let mut best = (f32::INFINITY, (a.0, b.0));
    let mut meet = |on: [f32; 2], under: [f32; 2]| {
        let far = apart(on, under);
        if far < best.0 {
            best = (far, (on, under));
        }
    };
    for end in [-1.0, 1.0] {
        let on = point(a.0, a.1, end);
        meet(on, point(b.0, b.1, along(b.0, b.1, on)));
        let under = point(b.0, b.1, end);
        meet(point(a.0, a.1, along(a.0, a.1, under)), under);
    }
    let cross = a.1[0] * b.1[1] - a.1[1] * b.1[0];
    if cross.abs() > 1e-6 {
        let off = [b.0[0] - a.0[0], b.0[1] - a.0[1]];
        let share = (off[0] * b.1[1] - off[1] * b.1[0]) / cross;
        let other = (off[0] * a.1[1] - off[1] * a.1[0]) / cross;
        if share.abs() < 1.0 && other.abs() < 1.0 {
            let on = point(a.0, a.1, share);
            meet(on, on);
        }
    }
    best.1
}

fn mix(a: [f32; 2], b: [f32; 2], share: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share]
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn flat(at: [f32; 3]) -> [f32; 2] {
    [at[0], at[2]]
}

/// Yaw 0 looks along −z, a quarter turn along +x.
fn heading(yaw: f32) -> [f32; 2] {
    [yaw.sin(), -yaw.cos()]
}

fn unit(v: [f32; 2]) -> Option<([f32; 2], f32)> {
    let long = v[0].hypot(v[1]);
    (long > 1e-4).then(|| ([v[0] / long, v[1] / long], long))
}

fn at_most(v: [f32; 2], most: f32) -> [f32; 2] {
    match unit(v) {
        Some((way, long)) if long > most => [way[0] * most, way[1] * most],
        _ => v,
    }
}

/// Metres others are looked for.
const SIGHT: f32 = 3.5;
/// The most that are gone round at once.
const HEEDED: usize = 10;
/// Seconds one gets nowhere before those who stand in the way step aside.
const ASKS_AFTER: f32 = 0.5;
/// Metres before a narrow place where one asks for its turn, and how much
/// further the queue reaches that way for the root of those in it.
const ASKS: f32 = 5.0;
const QUEUE_GROWS: f32 = 0.9;
/// Half the way kept free before a narrow place, beside one's own radius, and
/// how much wider it is each metre further out.
const LANE: f32 = 0.45;
const WIDENS: f32 = 0.15;
/// Whoever stands in the way of the others when a turn ends, this near, still
/// goes in.
const LAST: f32 = 2.2;
/// Metres before the first narrow cell where one counts as inside.
const THRESHOLD: f32 = 0.6;
/// Metres one goes on from a narrow place before the others come.
const CLEARS: f32 = 1.5;
/// Metres from a narrow place where one has forgotten it.
const PAST: f32 = 12.0;
/// Metres between two who wait one behind the other, without their bodies.
const QUEUES: f32 = 0.25;
/// How much of the distance to somebody one may lose in a press at
/// a door.
const BRUSH: f32 = 0.2;
/// Those who cannot turn sideways can lock before a door, each a little in the
/// way of the next. So one held there for `LOCKED` seconds steps back at so many
/// metres a second for a part of each `ROUND` seconds, each at its own time.
const LOCKED: f32 = 2.0;
const ROUND: f32 = 4.0;
const BACK: f32 = 0.2;
const BACKS: f32 = 0.5;
/// Cells a field may grow over in a step, and how many fields grow.
const GROWTH: usize = 6_000;
const GROWING: usize = 8;
/// Bodies for each field that is found anew in a step because of costs: those
/// who follow it can do so meanwhile, and the step stays short.
const RENEWS: usize = 400;
/// Steps after which an unused field goes.
const KEPT: u64 = 300;
/// The longest step; a longer one is taken in parts.
const LONGEST_STEP: f32 = 1.0 / 20.0;
/// Metres a second that one who has fallen behind his place adds.
const CATCH_UP: f32 = 1.4;
/// The part of a pace that one keeps from what it had after a sixtieth of a
/// second; the rest is how fast it came along.
const KEEPS: f32 = 0.75;
/// How much more those give way who are further from a door than who they
/// touch.
const PRESS: f32 = 0.7;
/// How often those who touch are parted in a step, and how often more those
/// who cannot turn, while they stand more metres than `DEEP` in another.
const PARTS: usize = 4;
const PARTS_WHOLE: usize = 8;
const DEEP: f32 = 0.002;
/// How often it is then looked who has to stay where it stood.
const STAYS: usize = 32;
/// Metres to a point of its way at which one looks for the next.
const REACHED: f32 = 0.3;
/// Seconds after which one whom nobody hinders and who gets nowhere leaves off
/// looking ahead: while it stands, and while it goes to and fro.
const LOST: [f32; 2] = [0.5, 1.0];
/// Metres a second at which one stands.
const STILL: f32 = 0.1;
/// Metres between two bodies at which neither hinders the other.
const LEAVES_ALONE: f32 = 0.3;
/// Metres to where a way ends at which one is there.
const NEAREST: f32 = 0.05;
/// Steps after which one looks for its way again in the same cell.
const LOOKS: u64 = 12;
/// Seconds one waits above for the place where it lands to be free.
const LETS_LAND: f32 = 2.0;
/// Seconds before it has to brake that one who comes at full speed thinks each
/// step, however far away it is: longer than there are between two thoughts.
const MINDS: f32 = 0.5;
/// Metres to one of several points at which one goes to that one.
const CLOSE: f32 = 4.0;
/// How much slower one is in water in which one only just walks.
const WADES: f32 = 0.5;
/// The part of that depth at which one finds the ground again.
const SHALLOWS: f32 = 0.8;
/// The most round pieces a long body is gone round as.
const PIECES: usize = 5;

impl Crowd {
    pub fn new() -> Self {
        Self::default()
    }

    fn find(&self, id: u64) -> Result<usize, usize> {
        self.walkers.binary_search_by_key(&id, |walker| walker.id)
    }

    fn floor(&self, id: u64) -> Option<&Floor> {
        self.floors.iter().find(|floor| floor.id == id)
    }

    fn view_of(&self, walker: &Walker) -> Option<FloorView<'_>> {
        self.floor(walker.body.ground)
            .map(|floor| floor.view(walker.view))
    }

    /// The ground bodies with this number walk on. Where only costs and doors
    /// changed, ways are followed on until new ones are found.
    pub fn set_ground(&mut self, id: u64, plan: Plan) {
        let Plan {
            ground,
            passages,
            base_cost,
            areas,
            dangers,
        } = plan;
        let Some(passages) = passages else {
            self.reprice(id, ground, base_cost, areas, dangers);
            return;
        };
        let (same, old_variants) = match self.floors.iter_mut().find(|floor| floor.id == id) {
            Some(floor) => {
                let same = floor.default.ground.cells() == ground.cells();
                let mut faces = std::mem::take(&mut floor.default.faces);
                if same {
                    faces.renew(&floor.default.ground, &ground);
                } else {
                    faces = Faces::default();
                }
                let old_water_closed = std::mem::take(&mut floor.water_closed);
                let had_dangers = floor.dangers.is_some();
                let old_areas_empty = floor.areas.is_empty();
                let old_default = floor.default.ground.clone();
                let water_closed = match &dangers {
                    Some(dangers) if same => dangers.water_closed(|cell| {
                        if had_dangers {
                            old_water_closed.binary_search(&cell).is_ok()
                        } else if old_areas_empty {
                            old_default.cost(cell).is_infinite()
                        } else {
                            false
                        }
                    }),
                    Some(dangers) => dangers.water_closed(|_| false),
                    None => Vec::new(),
                };
                let old_variants = std::mem::take(&mut floor.variants);
                let next_view = floor.next_view;
                *floor = Floor::new(
                    id,
                    View {
                        ground,
                        passages,
                        faces,
                    },
                    base_cost,
                    areas,
                    dangers,
                    water_closed,
                );
                floor.next_view = next_view;
                (same, old_variants)
            }
            None => {
                let water_closed = match &dangers {
                    Some(dangers) => dangers.water_closed(|_| false),
                    None => Vec::new(),
                };
                self.floors.push(Floor::new(
                    id,
                    View {
                        ground,
                        passages,
                        faces: Faces::default(),
                    },
                    base_cost,
                    areas,
                    dangers,
                    water_closed,
                ));
                (false, Vec::new())
            }
        };
        self.rebuild_variants(id, old_variants, same, true);
        self.escapes.retain(|escape| escape.ground != id);
        if same {
            let floor = self
                .floors
                .iter()
                .find(|floor| floor.id == id)
                .expect("just updated");
            self.fields
                .retain(|field| field.ground != id || floor.has_view(field.view));
            for field in self.fields.iter_mut().filter(|field| field.ground == id) {
                field.stale = true;
                field.again = false;
                field.leads = false;
                field.next = None;
            }
        } else {
            self.fields.retain(|field| field.ground != id);
        }
        for index in 0..self.walkers.len() {
            if self.walkers[index].body.ground == id {
                let faces_id = self
                    .floor(id)
                    .map_or(0, |floor| floor.faces_of(self.walkers[index].view));
                self.walkers[index].leaves = None;
                self.walkers[index].looked = (id, faces_id, NONE);
                self.relocate(index);
                let walker = &mut self.walkers[index];
                // Out of a leaf it goes to the side of it that it is on.
                if walker.out.is_some() {
                    walker.lands = Some(walker.at);
                }
                walker.fresh = true;
                if !same {
                    self.walkers[index].lost = NONE;
                }
                self.walkers[index].pass = None;
            }
        }
    }

    /// The same cells open, at other costs: nobody has to look where he is, and
    /// a way that is being found goes on.
    fn reprice(
        &mut self,
        id: u64,
        ground: Arc<Ground>,
        base_cost: Option<Vec<f32>>,
        areas: Vec<Area>,
        dangers: Option<DangerCosts>,
    ) {
        let Some(floor) = self.floors.iter_mut().find(|floor| floor.id == id) else {
            return;
        };
        let old_water_closed = std::mem::take(&mut floor.water_closed);
        let had_dangers = floor.dangers.is_some();
        let old_areas_empty = floor.areas.is_empty();
        let old_default = floor.default.ground.clone();
        floor.water_closed = match &dangers {
            Some(dangers) => dangers.water_closed(|cell| {
                if had_dangers {
                    old_water_closed.binary_search(&cell).is_ok()
                } else if old_areas_empty {
                    old_default.cost(cell).is_infinite()
                } else {
                    false
                }
            }),
            None => Vec::new(),
        };
        floor.default.ground = ground;
        floor.base_cost = base_cost;
        floor.areas = areas;
        floor.dangers = dangers;
        let old_variants = std::mem::take(&mut floor.variants);
        let reopened = self.rebuild_variants(id, old_variants, true, false);
        self.escapes.retain(|escape| escape.ground != id);
        let floor = self
            .floors
            .iter()
            .find(|floor| floor.id == id)
            .expect("still present");
        self.fields
            .retain(|field| field.ground != id || floor.has_view(field.view));
        for field in self.fields.iter_mut().filter(|field| field.ground == id) {
            if reopened.contains(&field.view) {
                field.stale = true;
                field.again = false;
                field.leads = false;
                field.next = None;
            } else {
                let view_ground = floor.view(field.view).ground;
                field.leads |= !field.stale;
                field.stale = true;
                field.next.take_if(|next| !next.bears(view_ground));
                field.again = field.next.is_some();
            }
        }
    }

    /// Rebuilds the active area-omission views on `id`, re-resolving every
    /// walker on it. Returns view IDs whose open cells changed.
    fn rebuild_variants(
        &mut self,
        id: u64,
        mut old_variants: Vec<Variant>,
        same_cells: bool,
        default_topology_changed: bool,
    ) -> Vec<u32> {
        let mut reopened = Vec::new();
        let mut relocate = Vec::new();
        let Some(floor_index) = self.floors.iter().position(|floor| floor.id == id) else {
            return reopened;
        };
        for index in 0..self.walkers.len() {
            if self.walkers[index].body.ground != id {
                continue;
            }
            if self.walkers[index].ignored.is_empty() && self.walkers[index].view == 0 {
                continue;
            }
            let floor = &mut self.floors[floor_index];
            let effective = floor.effective_ignored(&self.walkers[index].ignored);
            let new_view = if effective.is_empty() {
                0
            } else if let Some(existing) = floor
                .variants
                .iter()
                .find(|variant| variant.ignored.as_ref() == effective.as_slice())
            {
                existing.id
            } else {
                let prior = same_cells
                    .then(|| {
                        old_variants
                            .iter()
                            .position(|variant| variant.ignored.as_ref() == effective.as_slice())
                    })
                    .flatten()
                    .map(|pos| old_variants.swap_remove(pos));
                let cost = floor.cost_without(
                    &effective,
                    prior.as_ref().map(|variant| variant.ground.as_ref()),
                );
                if floor.dangers.is_none() && floor.default.ground.same_costs(&cost) {
                    0
                } else {
                    let (ground, closed_vs_default) = floor.default.ground.with_costs(cost);
                    let (view_id, passages, faces) = match prior {
                        Some(old) => {
                            let same_open = old.ground.same_open(&ground);
                            if !same_open {
                                reopened.push(old.id);
                            }
                            let passages = if closed_vs_default {
                                if same_open && old.passages.is_some() {
                                    old.passages
                                } else {
                                    Some(Passages::new(&ground))
                                }
                            } else {
                                None
                            };
                            let faces = if closed_vs_default {
                                let mut faces = old.faces.unwrap_or_default();
                                if !same_open || default_topology_changed {
                                    faces.renew(&old.ground, &ground);
                                }
                                Some(faces)
                            } else {
                                None
                            };
                            (old.id, passages, faces)
                        }
                        None => {
                            floor.next_view += 1;
                            let view_id = floor.next_view;
                            reopened.push(view_id);
                            let (passages, faces) = if closed_vs_default {
                                (Some(Passages::new(&ground)), Some(Faces::default()))
                            } else {
                                (None, None)
                            };
                            (view_id, passages, faces)
                        }
                    };
                    floor.variants.push(Variant {
                        id: view_id,
                        ignored: effective.into_boxed_slice(),
                        ground: Arc::new(ground),
                        passages,
                        faces,
                    });
                    view_id
                }
            };
            let faces_id = floor.faces_of(new_view);
            let walker = &mut self.walkers[index];
            let changed = walker.view != new_view || reopened.contains(&new_view);
            walker.view = new_view;
            if changed {
                walker.field = NONE;
                walker.aim = None;
                walker.fresh = true;
                walker.pass = None;
                walker.leaves = None;
                walker.inside = false;
                walker.looked = (id, faces_id, NONE);
                walker.asks = Asks::Now;
                walker.goal_side = Side::Here;
                walker.side = Side::Here;
                walker.lands = Some(walker.at);
                walker.pressed = true;
                if walker.goal != Goal::Stand
                    && matches!(walker.state, State::NoWay | State::Stands)
                {
                    walker.state = State::Walks;
                    walker.since = 0.0;
                }
                if !default_topology_changed {
                    relocate.push(index);
                }
            }
        }
        for index in relocate {
            self.relocate(index);
        }
        reopened
    }

    fn prune_views(&mut self, ground_id: u64) {
        let Some(floor) = self.floors.iter_mut().find(|floor| floor.id == ground_id) else {
            return;
        };
        if floor.variants.is_empty() {
            return;
        }
        let walkers = &self.walkers;
        floor.variants.retain(|variant| {
            walkers
                .iter()
                .any(|walker| walker.body.ground == ground_id && walker.view == variant.id)
        });
        let has_view =
            |view: u32| view == 0 || floor.variants.iter().any(|variant| variant.id == view);
        self.fields
            .retain(|field| field.ground != ground_id || has_view(field.view));
        self.escapes
            .retain(|escape| escape.ground != ground_id || has_view(escape.view));
    }

    pub fn remove_ground(&mut self, id: u64) {
        self.floors.retain(|floor| floor.id != id);
        self.fields.retain(|field| field.ground != id);
        self.escapes.retain(|escape| escape.ground != id);
        for walker in &mut self.walkers {
            if walker.body.ground == id {
                walker.cell = NONE;
                walker.view = 0;
            }
        }
    }

    pub fn set_focus(&mut self, focus: Focus) {
        self.focus = focus;
    }

    /// The points of a number, for [`Goal::Nearest`]; without any it is gone.
    pub fn set_points(&mut self, id: u64, points: Vec<[f32; 3]>) {
        let had = self.points.get(&id).into_iter().flatten();
        if had.map(|spot| &spot.at).eq(&points) {
            return;
        }
        if points.is_empty() {
            self.points.remove(&id);
        } else {
            let points = points.into_iter().map(Spot::new).collect();
            self.points.insert(id, points);
        }
        self.fields.retain(|shared| shared.goal != End::Any(id));
        for walker in &mut self.walkers {
            if matches!(walker.goal, Goal::Nearest { of, .. } if of == id) {
                walker.fresh = true;
                walker.close = 0.0;
            }
        }
    }

    /// Has everybody feel what it is like where they are: `feel` says it for
    /// feet at a point and a body of so many metres. Who stands in more than
    /// `wades` metres of water is afloat until there is clearly less.
    pub fn feel(
        &mut self,
        wades: f32,
        threads: &dyn Threads,
        feel: &(dyn Fn([f32; 3], f32) -> Feeling + Sync),
    ) {
        self.wades = Some(wades);
        let mut felt = std::mem::take(&mut self.felt);
        felt.clear();
        felt.resize(self.walkers.len(), Feeling::default());
        spread(threads, &mut felt, |index, felt| {
            let walker = &self.walkers[index];
            *felt = feel(walker.at, walker.body.height);
        });
        for (index, felt) in felt.iter().enumerate() {
            let walker = &mut self.walkers[index];
            walker.feels = *felt;
            let put = std::mem::take(&mut walker.put);
            let walks = walker.body.mover != Mover::Product && walker.flies.is_none();
            let least = if walker.afloat {
                wades * SHALLOWS
            } else {
                wades
            };
            let deep = walks && felt.water > least;
            if deep && !walker.afloat {
                walker.afloat = true;
                walker.since = 0.0;
                walker.velocity = [0.0; 2];
                walker.wanted = [0.0; 2];
                walker.held = 0.0;
                walker.pass = None;
                walker.leaves = None;
                walker.inside = false;
                walker.trail = None;
            } else if put && !deep || walker.afloat && !deep {
                walker.afloat = false;
                walker.fresh = true;
                self.locate(index);
            }
        }
        self.felt = felt;
    }

    /// The grounds bodies walk on.
    pub fn grounds(&self) -> impl Iterator<Item = u64> + '_ {
        let mut grounds: Vec<u64> = self
            .walkers
            .iter()
            .map(|walker| walker.body.ground)
            .collect();
        grounds.sort_unstable();
        grounds.dedup();
        grounds.into_iter()
    }

    /// The ground a number stands for now.
    pub fn ground(&self, id: u64) -> Option<&Arc<Ground>> {
        self.floor(id).map(|floor| &floor.default.ground)
    }

    /// The navigation areas on a ground now.
    pub fn areas(&self, id: u64) -> &[Area] {
        self.floor(id).map_or(&[], |floor| &floor.areas)
    }

    /// What each cell of a ground costs before `Dear` and `Closed` areas, if
    /// the ground carries any.
    pub fn base_cost(&self, id: u64) -> Option<&[f32]> {
        self.floor(id).and_then(|floor| floor.base_cost.as_deref())
    }

    /// Danger readings carried by a ground for omitted-area views.
    pub fn dangers(&self, id: u64) -> Option<&DangerCosts> {
        self.floor(id).and_then(|floor| floor.dangers.as_ref())
    }

    /// Sorted cell indices currently closed by water on a ground.
    pub fn water_closed(&self, id: u64) -> &[u32] {
        self.floor(id).map_or(&[], |floor| &floor.water_closed)
    }

    /// Moves everybody and every ground by a vector: positions are measured
    /// from elsewhere now.
    pub fn shift(&mut self, by: [f32; 3]) {
        for floor in &mut self.floors {
            floor.shift(by);
        }
        let moved = |at: [f32; 3]| moved(at, by);
        for walker in &mut self.walkers {
            walker.at = moved(walker.at);
            walker.spot = moved(walker.spot);
            walker.lands = walker.lands.map(moved);
            walker.out = walker.out.map(moved);
            walker.side.shift(by);
            walker.goal_side.shift(by);
            match &mut walker.goal {
                Goal::Go { to, .. } => *to = moved(*to),
                Goal::Flee {
                    from: Danger::At(at),
                    ..
                } => *at = moved(*at),
                _ => {}
            }
            if let Some(trail) = &mut walker.trail {
                for point in &mut trail.points {
                    *point = [point[0] + by[0], point[1] + by[2]];
                }
            }
            if let Some((_, from)) = &mut walker.leaves {
                *from = [from[0] + by[0], from[1] + by[2]];
            }
            walker.aim = None;
            if let Some(gap) = &mut walker.gap {
                gap.middle = [gap.middle[0] + by[0], gap.middle[1] + by[2]];
            }
            if let Some(flies) = &mut walker.flies {
                flies.from = moved(flies.from);
                flies.to = moved(flies.to);
            }
        }
        for point in self.points.values_mut().flatten() {
            point.shift(by);
        }
        for point in &mut self.focus.points {
            *point = moved(*point);
        }
    }

    /// Adds a body, or changes one that is there and stays where it is.
    pub fn set(&mut self, id: u64, body: Body, at: [f32; 3], yaw: f32) {
        match self.find(id) {
            Ok(index) => {
                let walker = &mut self.walkers[index];
                let was = walker.body;
                walker.body = body;
                if (was.ground, was.leaps) != (body.ground, body.leaps) {
                    walker.field = NONE;
                    walker.fresh = true;
                    if was.ground != body.ground {
                        let old_view = walker.view;
                        walker.lands = Some(walker.at);
                        walker.asks = Asks::Now;
                        walker.goal_side = Side::Here;
                        walker.side = Side::Here;
                        // Its narrow places are those of the other ground.
                        walker.pass = None;
                        walker.leaves = None;
                        walker.inside = false;
                        let (new_view, faces_id) =
                            match self.floors.iter_mut().find(|floor| floor.id == body.ground) {
                                Some(floor) => {
                                    let view = floor.resolve(&self.walkers[index].ignored);
                                    (view, floor.faces_of(view))
                                }
                                None => (0, 0),
                            };
                        let walker = &mut self.walkers[index];
                        walker.view = new_view;
                        walker.looked = (body.ground, faces_id, NONE);
                        if old_view != 0 {
                            self.prune_views(was.ground);
                        }
                    }
                    self.locate(index);
                }
            }
            Err(index) => {
                self.walkers.insert(
                    index,
                    Walker {
                        id,
                        body,
                        goal: Goal::Stand,
                        spot: at,
                        at,
                        cell: NONE,
                        velocity: [0.0; 2],
                        wanted: [0.0; 2],
                        ahead: heading(yaw),
                        yaw,
                        face: None,
                        state: State::Stands,
                        since: 0.0,
                        held: 0.0,
                        close: 0.0,
                        slim: 0.0,
                        looked: (0, 0, NONE),
                        ignored: Box::new([]),
                        view: 0,
                        left: 0.0,
                        field: NONE,
                        pass: None,
                        far: 0.0,
                        inside: false,
                        gap: None,
                        leaves: None,
                        came: 0,
                        fresh: true,
                        in_ranks: false,
                        trail: None,
                        flies: None,
                        aim: None,
                        parted: false,
                        lost: NONE,
                        feels: Feeling::default(),
                        afloat: false,
                        put: false,
                        out: None,
                        pressed: false,
                        lands: Some(at),
                        side: Side::Here,
                        asks: Asks::Now,
                        goal_side: Side::Here,
                    },
                );
                self.put(index);
            }
        }
    }

    pub fn remove(&mut self, id: u64) {
        if let Ok(index) = self.find(id) {
            let walker = self.walkers.remove(index);
            if walker.view != 0 {
                self.prune_views(walker.body.ground);
            }
        }
    }

    /// Navigation area numbers this body leaves out; empty means none.
    pub fn set_ignored_areas(&mut self, id: u64, areas: &[u64]) {
        let Ok(index) = self.find(id) else { return };
        let mut ignored: Vec<u64> = areas.to_vec();
        ignored.sort_unstable();
        ignored.dedup();
        if self.walkers[index].ignored.as_ref() == ignored.as_slice() {
            return;
        }
        self.walkers[index].ignored = ignored.into_boxed_slice();
        let ground_id = self.walkers[index].body.ground;
        let old_view = self.walkers[index].view;
        let (new_view, faces_id) = match self.floors.iter_mut().find(|floor| floor.id == ground_id)
        {
            Some(floor) => {
                let view = floor.resolve(&self.walkers[index].ignored);
                (view, floor.faces_of(view))
            }
            None => (0, 0),
        };
        if new_view != old_view {
            let walker = &mut self.walkers[index];
            walker.view = new_view;
            walker.field = NONE;
            walker.aim = None;
            walker.fresh = true;
            walker.held = 0.0;
            walker.close = 0.0;
            walker.lost = NONE;
            walker.pass = None;
            walker.leaves = None;
            walker.inside = false;
            walker.looked = (ground_id, faces_id, NONE);
            walker.asks = Asks::Now;
            walker.goal_side = Side::Here;
            walker.side = Side::Here;
            walker.lands = Some(walker.at);
            if walker.goal != Goal::Stand && matches!(walker.state, State::NoWay | State::Stands) {
                walker.state = State::Walks;
                walker.since = 0.0;
            }
            self.locate(index);
            if old_view != 0 {
                self.prune_views(ground_id);
            }
        }
    }

    pub fn has(&self, id: u64) -> bool {
        self.find(id).is_ok()
    }

    /// Where a body the product moves stands now, or puts one elsewhere.
    pub fn place(&mut self, id: u64, at: [f32; 3], velocity: [f32; 2], yaw: f32) {
        let Ok(index) = self.find(id) else { return };
        let goes_on = self.goes_on(index, at);
        let walker = &mut self.walkers[index];
        let far = apart(flat(walker.at), flat(at)) > 2.0;
        if !goes_on || walker.lands.is_some() {
            walker.lands = Some(at);
        }
        walker.at = at;
        walker.out = None;
        walker.pressed = false;
        walker.velocity = velocity;
        walker.yaw = yaw;
        if walker.body.mover == Mover::Crowd || far {
            walker.spot = at;
            walker.trail = None;
            walker.pass = None;
            walker.leaves = None;
            walker.held = 0.0;
            walker.fresh = true;
            walker.flies = None;
            if walker.goal == Goal::Stand {
                walker.asks = Asks::Now;
            }
        }
        self.put(index);
    }

    /// Finds where a body stands that was put somewhere: at once, or once it is
    /// known whether that is in water.
    fn put(&mut self, index: usize) {
        if self.wades.is_some() && self.walkers[index].body.mover != Mover::Product {
            self.walkers[index].put = true;
        } else {
            self.locate(index);
        }
    }

    pub fn set_goal(&mut self, id: u64, goal: Goal) {
        let Ok(index) = self.find(id) else { return };
        let walker = &mut self.walkers[index];
        if walker.goal == goal {
            return;
        }
        walker.goal = goal;
        walker.asks = Asks::Now;
        walker.goal_side = Side::Here;
        walker.spot = walker.at;
        walker.fresh = true;
        walker.held = 0.0;
        walker.close = 0.0;
        if walker.state != State::Walks {
            walker.since = 0.0;
        }
        walker.state = State::Walks;
    }

    #[cfg(test)]
    pub(crate) fn passages(&self) -> &Passages {
        &self.floors[0].default.passages
    }

    /// Finds the cell a body stands in or nearest to.
    fn locate(&mut self, index: usize) {
        let walker = &self.walkers[index];
        let cell = self.view_of(walker).and_then(|floor| {
            let tall = walker.body.height.max(1.0);
            (walker.side).cell(floor.ground, walker.at, STANDS, tall)
        });
        let moves = walker.body.mover == Mover::Crowd && walker.flies.is_none() && !walker.afloat;
        let floor = self.view_of(walker);
        let at = match (cell, floor) {
            (Some(cell), Some(floor)) if moves => {
                let on = floor.within(cell, flat(walker.at), walker.body.radius);
                [on[0], floor.ground.floor(cell, on), on[1]]
            }
            _ => walker.at,
        };
        let walker = &mut self.walkers[index];
        walker.cell = cell.unwrap_or(NONE);
        walker.at = at;
        walker.side = Side::Here;
        walker.out = None;
        walker.pressed = false;
    }

    /// Finds the cell of a body whose ground changed. It is not there at once if it
    /// has to leave where it is, but who was only put there is.
    fn relocate(&mut self, index: usize) {
        let walker = &self.walkers[index];
        let from = walker.at;
        let only_put = walker.cell == NONE || walker.lands.is_some() && !walker.pressed;
        self.locate(index);
        if only_put {
            return;
        }
        let walker = &mut self.walkers[index];
        let to = std::mem::replace(&mut walker.at, from);
        walker.pressed = true;
        walker.comes_out(to);
    }

    pub fn len(&self) -> usize {
        self.walkers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.walkers.is_empty()
    }

    /// Everybody, by their number.
    pub fn read(&self) -> impl ExactSizeIterator<Item = Reading> + '_ {
        self.walkers.iter().map(|walker| Reading {
            id: walker.id,
            at: walker.at,
            velocity: match walker.flies {
                _ if walker.body.mover != Mover::Steered => walker.velocity,
                Some(flies) => flies.guides(flat(walker.at)),
                None => walker.wanted,
            },
            rise: match walker.flies {
                None => 0.0,
                // Its own controller does the rest, whenever it hears of it.
                Some(flies) if walker.body.mover == Mover::Steered => flies.up,
                Some(flies) => flies.rise(),
            },
            yaw: walker.yaw,
            state: if walker.flies.is_some() {
                State::Leaps
            } else if walker.afloat {
                State::Afloat
            } else {
                walker.state
            },
            held: walker.held,
            left: walker.left,
            // Who cannot turn only gets closer to the others.
            sideways: match walker.body.narrows < 1.0 {
                true => walker.slim,
                false => 0.0,
            },
            feels: walker.feels,
        })
    }

    pub fn tally(&self) -> Tally {
        let of = |state: State| {
            let on_foot =
                (self.walkers.iter()).filter(|walker| walker.flies.is_none() && !walker.afloat);
            on_foot.filter(|walker| walker.state == state).count() as u32
        };
        Tally {
            walkers: self.walkers.len() as u32,
            walking: of(State::Walks),
            waiting: of(State::Waits),
            no_way: of(State::NoWay),
            afloat: self.walkers.iter().filter(|walker| walker.afloat).count() as u32,
            leaping: self
                .walkers
                .iter()
                .filter(|walker| walker.flies.is_some())
                .count() as u32,
            thought: self.thoughts.iter().filter(|thought| thought.new).count() as u32,
            fields: self.fields.len() as u32,
            passages: self
                .floors
                .iter()
                .map(|floor| {
                    let extra: usize = floor
                        .variants
                        .iter()
                        .filter_map(|variant| variant.passages.as_ref())
                        .map(|passages| passages.all.len())
                        .sum();
                    (floor.default.passages.all.len() + extra) as u32
                })
                .sum(),
            cells: self.cells,
        }
    }

    /// Steps everybody by some seconds.
    pub fn step(&mut self, seconds: f32, threads: &dyn Threads) {
        let parts = (seconds / LONGEST_STEP).ceil().clamp(1.0, 5.0);
        let dt = (seconds / parts).min(LONGEST_STEP);
        if dt > 0.0 {
            for _ in 0..parts as u32 {
                self.step_once(dt, threads);
            }
        }
    }

    fn step_once(&mut self, dt: f32, threads: &dyn Threads) {
        self.clock += 1;
        self.lead();
        let walkers = &self.walkers;
        self.squares.sort(walkers.iter().map(|walker| {
            let met = walker.flies.is_none() && walker.body.half() == 0.0;
            let y = if met { walker.at[1] } else { f32::INFINITY };
            (flat(walker.at), y, walker.body.radius)
        }));
        self.long.clear();
        self.longest = 0.0;
        for (index, walker) in walkers.iter().enumerate() {
            let half = walker.body.half();
            if half > 0.0 {
                self.long.push(index as u32);
                self.longest = self.longest.max(half);
            }
        }
        let long = self.long.iter().map(|index| &walkers[*index as usize]);
        self.long_squares
            .sort(long.map(|walker| (flat(walker.at), walker.at[1], walker.body.radius)));
        let mut thoughts = std::mem::take(&mut self.thoughts);
        thoughts.clear();
        thoughts.extend(walkers.iter().map(Thought::last));
        spread(threads, &mut thoughts, |index, thought| {
            if self.thinks(index) {
                *thought = self.think(index, dt);
                thought.new = true;
            }
        });
        for (walker, thought) in self.walkers.iter_mut().zip(&thoughts) {
            if thought.new {
                walker.take(thought);
            }
        }
        self.grow(&thoughts, threads);
        self.leap(&thoughts);
        self.thoughts = thoughts;
        self.go(dt, threads);
        self.turns(dt);
    }

    /// Lets those go who are to drop or jump, one after the other where they
    /// land in one place.
    fn leap(&mut self, thoughts: &[Thought]) {
        let mut landing: Option<Vec<([f32; 3], f32)>> = None;
        for (index, thought) in thoughts.iter().enumerate() {
            let Some(leap) = thought.leap.filter(|_| thought.new) else {
                continue;
            };
            let walker = &self.walkers[index];
            let Some(floor) = self.view_of(walker).filter(|_| walker.out.is_none()) else {
                continue;
            };
            let landing = landing.get_or_insert_with(|| {
                let flying = |walker: &Walker| Some((walker.flies?.to, walker.body.radius));
                self.walkers.iter().filter_map(flying).collect()
            });
            let (ground, air) = (floor.ground, floor.ground.air());
            let leap = ground.leap(leap);
            let (from, to) = (ground.middle(leap.from), ground.middle(leap.to));
            let point = [0, 2].map(|axis| to[axis] + walker.at[axis] - from[axis]);
            let point = floor.within(leap.to, point, walker.body.radius);
            let to = [point[0], ground.floor(leap.to, point), point[1]];
            let radius = walker.body.radius;
            if self.every(walker) < 8 {
                let on = |at: [f32; 3], other: f32| {
                    apart(flat(at), point) < (radius + other) * 0.8 && (at[1] - to[1]).abs() < 1.0
                };
                let mut taken = landing.iter().any(|(at, other)| on(*at, *other));
                // Who only stands there is pushed aside in the end.
                if walker.held < LETS_LAND {
                    self.squares.around(point, radius + 1.0, |stood| {
                        let other = &self.walkers[stood.who as usize];
                        taken |= stood.who as usize != index
                            && other.flies.is_none()
                            && on(other.at, other.body.radius);
                    });
                }
                if taken {
                    continue;
                }
            }
            landing.push((to, radius));
            let flies = Flies::new(walker.at, to, &leap, air, walker.body.speed);
            let walker = &mut self.walkers[index];
            walker.flies = Some(flies);
            walker.velocity = flies.velocity();
            walker.wanted = walker.velocity;
            walker.held = 0.0;
            walker.pass = None;
            walker.leaves = None;
            walker.inside = false;
        }
    }

    /// Keeps the trails of those who are followed.
    fn lead(&mut self) {
        let mut leaders: Vec<u64> = self
            .walkers
            .iter()
            .filter_map(|walker| match walker.goal {
                Goal::Follow { whom, .. } => Some(whom),
                _ => None,
            })
            .collect();
        leaders.sort_unstable();
        leaders.dedup();
        for walker in &mut self.walkers {
            if leaders.binary_search(&walker.id).is_err() {
                walker.trail = None;
                continue;
            }
            let (at, yaw) = (flat(walker.at), walker.yaw);
            walker
                .trail
                .get_or_insert_with(|| Box::new(Trail::start(at, yaw)))
                .come(at);
        }
    }

    /// How many steps there are between two thoughts of a body.
    fn every(&self, walker: &Walker) -> u64 {
        let away = self
            .focus
            .points
            .iter()
            .map(|point| apart(flat(*point), flat(walker.at)))
            .fold(f32::INFINITY, f32::min);
        if self.focus.points.is_empty() || away <= self.focus.near {
            1
        } else if away <= (self.focus.near + self.focus.far) * 0.5 {
            2
        } else if away <= self.focus.far {
            4
        } else {
            8
        }
    }

    fn thinks(&self, index: usize) -> bool {
        let walker = &self.walkers[index];
        walker.body.mover != Mover::Product
            && walker.flies.is_none()
            && !walker.afloat
            && (walker.fresh
                || (self.clock + index as u64).is_multiple_of(self.every(walker))
                || walker.brakes_soon())
    }

    fn think(&self, index: usize, dt: f32) -> Thought {
        let walker = &self.walkers[index];
        let mut thought = Thought::last(walker);
        thought.wanted = [0.0; 2];
        thought.face = None;
        thought.in_ranks = false;
        thought.leap = None;
        thought.gap = None;
        let Some(floor) = self.view_of(walker) else {
            thought.state = State::NoWay;
            return thought;
        };
        if walker.cell == NONE {
            thought.state = State::NoWay;
            return thought;
        }
        let at = flat(walker.at);
        let speed = self.pace(walker);
        let mut top = speed;
        match walker.goal {
            Goal::Stand => {
                let back = apart(flat(walker.spot), at);
                let near = if walker.state == State::Stands {
                    0.6
                } else {
                    0.15
                };
                if back > near {
                    let to = Toward {
                        side: walker.goal_side,
                        ..walker.spot.into()
                    };
                    self.route(floor, walker, to, speed * 0.7, &mut thought);
                } else {
                    thought.state = State::Stands;
                    thought.left = 0.0;
                }
            }
            Goal::Nearest { of, within } => {
                let points = self.points.get(&of).map_or(&[][..], |points| points);
                let far = |point: &Spot| apart(flat(point.at), at);
                let level = |point: &&Spot| (point.at[1] - walker.at[1]).abs() < 1.0;
                let near = points.iter().filter(level);
                let near = near.min_by(|one, other| far(one).total_cmp(&far(other)));
                // Straight there where that costs no more than elsewhere, and
                // where it has arrived whatever that costs.
                let sees = |point: &&Spot| {
                    let line = |costs: f32| {
                        let cheap = |cell: u32| floor.ground.cost(cell) <= costs;
                        let end = (floor.ground).line(walker.cell, at, flat(point.at), cheap);
                        end.is_some_and(|cell| point.has(floor, cell))
                    };
                    far(point) < CLOSE
                        && (line(1.0) || {
                            let to = Toward {
                                side: point.side(floor.id),
                                ..point.at.into()
                            };
                            self.arrived(floor, index, to, within) && line(f32::MAX)
                        })
                };
                // One whose cell it is in: no way leads any nearer.
                let here =
                    |point: &&Spot| far(point) < CLOSE && point.cell(floor) == Some(walker.cell);
                let near = near
                    .filter(sees)
                    .or_else(|| points.iter().filter(level).find(here));
                match (near, points.first()) {
                    (Some(point), _) => {
                        let to = Toward {
                            side: point.side(floor.id),
                            ..point.at.into()
                        };
                        self.arrive(floor, index, to, within, None, false, &mut thought);
                    }
                    (None, Some(first)) => {
                        let to = Toward {
                            point: first.at,
                            side: Side::Here,
                            any: Some(of),
                        };
                        self.route(floor, walker, to, speed, &mut thought);
                    }
                    (None, None) => thought.state = State::NoWay,
                }
            }
            Goal::Go {
                to,
                within,
                yaw,
                at_full_speed,
                ..
            } => {
                let to = Toward {
                    side: walker.goal_side,
                    ..to.into()
                };
                self.arrive(floor, index, to, within, yaw, at_full_speed, &mut thought);
                if at_full_speed && thought.state != State::Stands {
                    let far = apart(flat(to.point), at);
                    let mut left = thought.left;
                    if thought.parted || left == 0.0 {
                        left = left.max(far);
                    } else if self.comes_to(floor, walker, to) {
                        left = left.min(far);
                    }
                    top = top.min(stops_in(left, walker.body.acceleration, dt));
                    thought.wanted = at_most(thought.wanted, top);
                }
            }
            Goal::Follow { whom, back, right } => {
                if let Some((slot, way, going)) = self.slot(floor, whom, back, right) {
                    let off = [slot[0] - at[0], slot[1] - at[1]];
                    let far = off[0].hypot(off[1]);
                    top = speed * CATCH_UP;
                    let straight =
                        far < 6.0 && floor.ground.line(walker.cell, at, slot, |_| true).is_some();
                    let yaw = way[0].atan2(-way[1]);
                    thought.left = far;
                    let settled = if walker.state == State::Stands {
                        0.3
                    } else {
                        0.12
                    };
                    if going < 0.05 && far < settled {
                        thought.state = State::Stands;
                        thought.face = Some(yaw);
                        thought.in_ranks = true;
                    } else if straight && far < 1.5 {
                        // In its place: it goes as the place goes.
                        thought.wanted = at_most(
                            [way[0] * going + off[0] * 2.0, way[1] * going + off[1] * 2.0],
                            top,
                        );
                        thought.state = State::Walks;
                        thought.ahead = way;
                        thought.face = Some(yaw);
                        thought.in_ranks = true;
                        thought.pass = None;
                    } else {
                        let point = [slot[0], walker.at[1], slot[1]];
                        let leader = self.find(whom).map(|index| self.walkers[index].at[1]);
                        let point = [point[0], leader.unwrap_or(point[1]), point[2]];
                        self.route(floor, walker, point.into(), top, &mut thought);
                    }
                } else {
                    thought.state = State::NoWay;
                }
            }
            Goal::Flee { from, distance } => {
                self.flee(floor, walker, from, distance, &mut thought);
            }
        }
        if self.every(walker) < 8 && thought.leap.is_none() {
            self.go_round(floor, index, top, &mut thought);
        }
        thought
    }

    /// Metres a second it walks where it is: in water it wades.
    fn pace(&self, walker: &Walker) -> f32 {
        let deep = walker.feels.water / self.wades.unwrap_or(f32::INFINITY).max(0.01);
        walker.body.speed * (1.0 - WADES * deep.clamp(0.0, 1.0))
    }

    /// Goes to a point, and stands there once it is near enough. Before that it
    /// slows down as people do, unless it comes at full speed.
    #[allow(clippy::too_many_arguments)]
    fn arrive(
        &self,
        floor: FloorView<'_>,
        index: usize,
        toward: Toward,
        within: f32,
        yaw: Option<f32>,
        at_full_speed: bool,
        thought: &mut Thought,
    ) {
        let walker = &self.walkers[index];
        let to = toward.point;
        let far = apart(flat(to), flat(walker.at));
        if self.arrived(floor, index, toward, within) {
            thought.state = State::Stands;
            thought.left = far;
            thought.face = yaw;
        } else {
            let slows = match at_full_speed {
                true => f32::INFINITY,
                false => (far - within * 0.5).max(0.2) * 2.5,
            };
            let pace = self.pace(walker).min(slows);
            let end = self.route(floor, walker, toward, pace, thought);
            let about = match walker.state {
                State::Stands => NEAREST * 4.0,
                _ => NEAREST,
            };
            // Where nobody can stand at the point itself, it is there already.
            if end.is_some_and(|end| {
                apart(end, flat(to)) > within.max(NEAREST) && apart(end, flat(walker.at)) < about
            }) {
                thought.state = State::Stands;
                thought.left = far;
                thought.face = yaw;
                thought.wanted = [0.0; 2];
                thought.gap = None;
            }
        }
    }

    /// Whether it is near enough to a point to stand there, with nothing between.
    fn arrived(&self, floor: FloorView<'_>, index: usize, toward: Toward, within: f32) -> bool {
        let walker = &self.walkers[index];
        let to = toward.point;
        let far = apart(flat(to), flat(walker.at));
        let level = (to[1] - walker.at[1]).abs() < walker.body.height.max(1.0);
        let there = walker.state == State::Stands && far <= within + 0.6;
        // Who has tried for a while is as near as he gets.
        let near = far <= within + ((walker.close - 1.5) * 0.4).clamp(0.0, 1.5);
        level
            && ((near || there) && self.comes_to(floor, walker, toward)
                || self.crowded(floor, index, toward))
    }

    /// Whether the way ends at somebody who has arrived at the same point.
    fn crowded(&self, floor: FloorView<'_>, index: usize, toward: Toward) -> bool {
        let walker = &self.walkers[index];
        let to = toward.point;
        // What it wants may be another point, beyond a wall.
        let is_there = |other: &Walker, theirs: [f32; 3]| {
            theirs == to
                || (self.view_of(other))
                    .is_some_and(|on| other.cell != NONE && self.comes_to(on, other, toward))
        };
        let mut crowded = false;
        self.squares.around(flat(walker.at), 1.0, |stood| {
            let other = &self.walkers[stood.who as usize];
            let theirs = match other.goal {
                Goal::Go { to, .. } => to,
                Goal::Nearest { .. } if other.goal == walker.goal => to,
                _ => return,
            };
            crowded |= stood.who as usize != index
                && other.state == State::Stands
                && other.since > 0.4
                && apart(flat(theirs), flat(to)) < 0.5
                && apart(flat(other.at), flat(walker.at))
                    < other.body.radius + walker.body.radius + 0.12
                && apart(flat(other.at), flat(to)) < apart(flat(walker.at), flat(to))
                && ((floor.ground)
                    .line(walker.cell, flat(walker.at), flat(other.at), |_| true)
                    .is_some()
                    // One of another ground or view may stand where this one has no cell.
                    || (other.body.ground, other.view) != (floor.id, floor.view)
                        && self.comes_to(floor, walker, toward))
                && is_there(other, theirs);
        });
        crowded
    }

    /// The place behind a leader, its way, and how fast it goes along. Where
    /// a wall is in the way the ranks draw in toward where the leader went.
    fn slot(
        &self,
        floor: FloorView<'_>,
        whom: u64,
        back: f32,
        right: f32,
    ) -> Option<([f32; 2], [f32; 2], f32)> {
        let leader = &self.walkers[self.find(whom).ok()?];
        let trail = leader.trail.as_ref()?;
        let (at, yaw) = (flat(leader.at), leader.yaw);
        let (middle, way) = trail.place(at, yaw, back, 0.0);
        let mut point = trail.place(at, yaw, back, right).0;
        let ground = floor.ground;
        let level = [middle[0], leader.at[1], middle[1]];
        if let Some(cell) = ground.nearest(level, 0.5, 3.0) {
            for share in [1.0, 0.75, 0.5, 0.25, 0.0] {
                let to = mix(middle, point, share);
                if share == 0.0 || ground.line(cell, middle, to, |_| true).is_some() {
                    point = to;
                    break;
                }
            }
        }
        let going = leader.velocity[0].hypot(leader.velocity[1]);
        Some((point, way, if going < 0.05 { 0.0 } else { going }))
    }

    /// Wants to go along the way to a point, or to the nearest of several. Says
    /// where that way ends, as near the point as one can stand, if it goes
    /// straight there.
    fn route(
        &self,
        floor: FloorView<'_>,
        walker: &Walker,
        toward: Toward,
        speed: f32,
        thought: &mut Thought,
    ) -> Option<[f32; 2]> {
        let (ground, passages) = (floor.ground, floor.passages);
        let at = flat(walker.at);
        let to = toward.point;
        thought.state = State::Walks;
        thought.lost = self.lost(floor, walker);
        let lost = thought.lost != NONE;
        let mut over = None;
        if lost {
            thought.over = floor.over(walker.cell, at, walker.radius());
            if thought.over != NONE {
                over = Some(Walker {
                    cell: thought.over,
                    ..walker.clone()
                });
            }
        }
        // It goes on from that cell at once: its own leads back.
        let walker = over.as_ref().unwrap_or(walker);
        if let Some(aim) = self.aims(walker, to).filter(|_| !lost) {
            thought.field = aim.field;
            thought.left = aim.left;
            thought.parted = aim.parted;
            if let Some((way, _)) = unit([aim.point[0] - at[0], aim.point[1] - at[1]]) {
                thought.ahead = way;
            }
            thought.wanted = thought.ahead.map(|along| along * speed);
            self.pass(floor, walker, aim.door, speed, thought);
            return None;
        }
        thought.aim = None;
        let leaps = walker.body.leaps;
        let mut door = Door::new(ground, walker);
        let (mut end, mut far, mut goal) = (at, 0.0, End::Any(toward.any.unwrap_or(0)));
        let (mut seen, mut straight) = (None, false);
        if toward.any.is_none() {
            let cell = toward.side.cell(ground, to, LEADS, LEADS);
            let Some(own) = cell.filter(|cell| ground.joined(walker.cell, *cell, leaps)) else {
                thought.state = State::NoWay;
                return None;
            };
            let cell;
            (cell, end) = floor.end(walker, own, flat(to));
            goal = End::Cell(cell);
            far = apart(at, end);
            // Straight there, if nothing is in the way.
            let mut look = || {
                floor.sees(walker, end, |cell| {
                    door.meet(ground, passages, cell, at);
                    !(ground.cost(cell) > 1.0
                        || passages
                            .of(cell)
                            .is_some_and(|passage| passages.dear(passage)))
                })
            };
            seen = if far < 40.0 { look() } else { None };
            // The end may be on the edge of the cell it is in.
            straight = seen == Some(cell) || seen.is_some() && cell == walker.cell;
            if lost && !(cell == walker.cell && apart(at, floor.stand(cell)) < REACHED) {
                straight = false;
            }
        }
        let mut toward = None;
        if straight {
            thought.left = far;
            thought.field = NONE;
            if let Some((way, _)) = unit([end[0] - at[0], end[1] - at[1]]) {
                thought.ahead = way;
            }
        } else {
            let fits = |shared: &&Shared| {
                // The cells of another ground or view are not this one's.
                shared.ground == floor.id
                    && shared.view == floor.view
                    && shared.leaps == leaps
                    && match (shared.goal, goal) {
                        (End::Cell(theirs), End::Cell(goal)) => {
                            let middle = flat(ground.middle(theirs));
                            let near = ground.size() * 0.75;
                            // One beside it may be beyond a wall.
                            theirs == goal
                                || ground.joined(theirs, goal, false)
                                    && apart(middle, end) <= (far * 0.2).max(near)
                                    && (far * 0.2 > near
                                        || ground.line(theirs, middle, end, |_| true) == Some(goal)
                                            && floor.clears(
                                                theirs,
                                                [floor.stand(theirs), end],
                                                walker.body.radius,
                                            ))
                        }
                        (theirs, goal) => theirs == goal,
                    }
            };
            let own = self.field(thought.field);
            let shared = match own.filter(fits).or_else(|| self.fields.iter().find(fits)) {
                Some(shared) => shared,
                None => {
                    thought.ask = Ask::Field(goal);
                    match own
                        .filter(|shared| shared.ground == floor.id && shared.view == floor.view)
                    {
                        Some(shared) => shared,
                        None => {
                            // On as before until there is one.
                            thought.wanted = walker.wanted;
                            return None;
                        }
                    }
                }
            };
            thought.field = shared.id;
            let Some(left) = shared.field.at(walker.cell, ground) else {
                if thought.ask == Ask::Nothing {
                    thought.ask = Ask::Grow(shared.id);
                }
                thought.wanted = walker.wanted;
                return None;
            };
            if left.is_infinite() {
                thought.state = State::NoWay;
                return None;
            }
            thought.left = left;
            // In the end's own cell a wall may still be between.
            thought.parted = left < far && floor.parts(walker.cell, [at, end]);
            (door, toward) = self.descend(floor, walker, &shared.field, thought);
            if thought.leap.is_some() {
                return None;
            }
        }
        // A goal on the edge of its cell may be seen in the next step.
        thought.aim = toward.filter(|_| seen.is_none()).map(|point| Aim {
            to,
            cell: walker.cell,
            until: self.clock + LOOKS,
            point,
            field: thought.field,
            left: thought.left,
            parted: thought.parted,
            door,
        });
        thought.wanted = [thought.ahead[0] * speed, thought.ahead[1] * speed];
        self.pass(floor, walker, door, speed, thought);
        straight.then_some(end)
    }

    /// The cell in which it got nowhere, if it is not past that yet. A look tells
    /// where a line leads, not how walls and the ground hold off together who
    /// slides along them: the steps are known to lead on.
    fn lost(&self, floor: FloorView<'_>, walker: &Walker) -> u32 {
        let at = flat(walker.at);
        let speed = walker.velocity[0].hypot(walker.velocity[1]);
        let lost = if walker.lost != NONE {
            walker.lost
        } else if walker.held > LOST[usize::from(speed > STILL)]
            && (speed < STILL || walker.gap.is_none())
        {
            walker.cell
        } else {
            return NONE;
        };
        if walker.cell != lost && apart(at, floor.stand(walker.cell)) < REACHED {
            return NONE;
        }
        // In a press it is others who hold it.
        let mut alone = true;
        self.squares.around(at, 1.5, |stood| {
            let other = &self.walkers[stood.who as usize];
            let near = walker.body.radius + other.body.radius + LEAVES_ALONE;
            alone &= other.id == walker.id || apart(flat(other.at), at) > near;
        });
        if alone {
            lost
        } else {
            NONE
        }
    }

    /// Where its way led when it last looked, if that still holds.
    fn aims(&self, walker: &Walker, to: [f32; 3]) -> Option<Aim> {
        walker.aim.filter(|aim| {
            !walker.fresh
                && aim.cell == walker.cell
                && aim.to == to
                && aim.until > self.clock
                && apart(aim.point, flat(walker.at)) > REACHED
        })
    }

    fn field(&self, id: u32) -> Option<&Shared> {
        let index = self.fields.binary_search_by_key(&id, |shared| shared.id);
        index.ok().map(|index| &self.fields[index])
    }

    /// Finds the way down a field: toward the furthest point of the next
    /// stretch that is in sight.
    fn descend(
        &self,
        floor: FloorView<'_>,
        walker: &Walker,
        field: &Field,
        thought: &mut Thought,
    ) -> (Door, Option<[f32; 2]>) {
        const STRETCH: usize = 20;
        /// How far along the way to the next cell one goes for it, in cells.
        const AHEAD: f32 = 0.75;
        let (ground, passages) = (floor.ground, floor.passages);
        let at = flat(walker.at);
        let mut door = Door::new(ground, walker);
        let mut cells = [NONE; STRETCH];
        let (mut count, mut cell) = (0, walker.cell);
        while count < STRETCH {
            let next = match field.down(cell, ground, passages) {
                Some(Down::Step(next)) => next,
                Some(Down::Leap(leap)) if count == 0 => {
                    let to = flat(ground.middle(ground.leap(leap).to));
                    if let Some((way, _)) = unit([to[0] - at[0], to[1] - at[1]]) {
                        thought.ahead = way;
                    }
                    thought.leap = Some(leap);
                    return (door, None);
                }
                // It walks there first.
                Some(Down::Leap(_)) | None => break,
            };
            door.meet(ground, passages, next, at);
            cells[count] = next;
            count += 1;
            cell = next;
        }
        let mut look = match thought.lost {
            NONE => count,
            _ => count.min(1),
        };
        let mut toward = None;
        while look > 0 {
            let stand = floor.stand(cells[look - 1]);
            let mut to = floor.within(cells[look - 1], stand, walker.radius());
            // The line may end on another storey, over or under that cell.
            let mut seen = floor.sees(walker, to, |cell| {
                ground.cost(cell) <= ground.cost(walker.cell).max(1.0)
            }) == Some(cells[look - 1])
                && thought.lost == NONE;
            if look == 1 && !seen {
                // A step leads there from where one stands in this cell: onto
                // that way first, and along it the nearer it is.
                let from = floor.stand(walker.cell);
                let along = [to[0] - from[0], to[1] - from[1]];
                let long = dot(along, along).max(1e-6);
                let off = [at[0] - from[0], at[1] - from[1]];
                let share = (dot(off, along) / long).clamp(0.0, 1.0);
                let by = |share: f32| [0, 1].map(|axis| from[axis] + along[axis] * share);
                let on = (ground.size() * AHEAD - apart(by(share), at)).max(0.0);
                to = by((share + on / long.sqrt()).min(1.0));
                if apart(by(share), at) > ground.size() * BESIDE {
                    to = self.onto(floor, walker, to);
                }
                seen = true;
            }
            let way = unit([to[0] - at[0], to[1] - at[1]]).filter(|_| seen);
            if let Some((way, _)) = way {
                thought.ahead = way;
                toward = Some(to);
                break;
            }
            look = if look > 3 { look * 2 / 3 } else { look - 1 };
        }
        if count == 0 {
            // The goal's own cell, and it is not in sight: by where one stands.
            let to = self.onto(floor, walker, floor.stand(walker.cell));
            let way = unit([to[0] - at[0], to[1] - at[1]]);
            thought.ahead = way.map_or([0.0; 2], |(way, _)| way);
            toward = way.map(|_| to);
        }
        (door, toward)
    }

    /// Where one goes to get to a point of its cell. A wall may end between them,
    /// where one came in past the end of it: the steps that lead into the cell go
    /// round that, so it goes onto one of those, as far along as is in sight.
    fn onto(&self, floor: FloorView<'_>, walker: &Walker, to: [f32; 2]) -> [f32; 2] {
        let sees = |to: [f32; 2]| floor.sees(walker, to, |_| true).is_some();
        if sees(to) {
            return to;
        }
        let (ground, at) = (floor.ground, flat(walker.at));
        let stand = floor.stand(walker.cell);
        for share in [1.0, 0.75, 0.5, 0.25, 0.0] {
            let ways = (0..crate::WAYS.len()).map(|way| ground.back(walker.cell, way));
            let points = ways
                .filter(|from| *from != NONE && !ground.closed(*from))
                .map(|from| mix(floor.stand(from), stand, share))
                .filter(|point| sees(*point));
            let near = points.min_by(|a, b| apart(*a, at).total_cmp(&apart(*b, at)));
            if let Some(point) = near {
                return point;
            }
        }
        to
    }

    /// Asks for its turn at a narrow place and keeps out of the way until
    /// then.
    fn pass(
        &self,
        floor: FloorView<'_>,
        walker: &Walker,
        door: Door,
        speed: f32,
        thought: &mut Thought,
    ) {
        let passages = floor.passages;
        let at = flat(walker.at);
        thought.gap = door.gap(floor.ground, walker.cell, at);
        if let Some(passage) = passages.of(walker.cell) {
            let mouths = &passages.all[passage as usize].mouths;
            let side = match walker.pass {
                Some((of, side)) if of == passage => side,
                // It goes away from the mouth it came in by.
                _ => {
                    u8::from(dot(mouths[0].out, thought.ahead) > dot(mouths[1].out, thought.ahead))
                }
            };
            thought.pass = Some((passage, side));
            thought.inside = true;
            let mouth = &mouths[side as usize];
            thought.far = dot(
                [at[0] - mouth.middle[0], at[1] - mouth.middle[1]],
                mouth.out,
            )
            .min(0.0);
            // Against those whose turn it is: back out.
            if walker.held > 1.5 && passages.going(passage) == Some(1 - side) {
                let back = mouths[side as usize].middle;
                if let Some((way, _)) = unit([back[0] - at[0], back[1] - at[1]]) {
                    thought.ahead = way;
                    thought.wanted = [way[0] * speed, way[1] * speed];
                }
            }
            return;
        }
        thought.inside = false;
        thought.pass = None;
        // Out of a narrow place one first walks on past those who wait there,
        // not through the midst of them.
        if let Some((passage, from)) = walker.leaves {
            let passage = &passages.all[passage as usize];
            let side = 1 - walker.came as usize;
            let deep = QUEUE_GROWS * (passage.want[side] as f32).sqrt();
            let mouth = &passage.mouths[side];
            let off = [at[0] - mouth.middle[0], at[1] - mouth.middle[1]];
            if passage.want[side] > 3 && dot(off, mouth.out) < deep && thought.left > deep {
                let on = [0, 1].map(|axis| mouth.out[axis] + thought.ahead[axis] * 0.3);
                if let Some((way, _)) = unit(on).filter(|_| apart(from, at) < deep + CLEARS) {
                    thought.ahead = way;
                    thought.wanted = way.map(|along| along * speed);
                }
            }
        }
        let Some((passage, side)) = door.first else {
            return;
        };
        let queue = passages.all[passage as usize].want[side as usize] as f32;
        let far = apart(at, door.middle);
        if far > ASKS.max(2.0 + QUEUE_GROWS * queue.sqrt()) {
            return;
        }
        thought.pass = Some((passage, side));
        thought.far = far;
        if passages.lets(passage, side) || walker.pass == thought.pass && walker.enters(passages) {
            return;
        }
        thought.state = State::Waits;
        thought.gap = None;
        thought.wanted = [0.0; 2];
        let mouth = passages.all[passage as usize].mouths[side as usize];
        let off = [at[0] - mouth.middle[0], at[1] - mouth.middle[1]];
        let across = off[0] * mouth.out[1] - off[1] * mouth.out[0];
        // The way by which the others come out stays free, as far as people
        // wait. They stand on both sides of it, the first beside the door.
        let least = LANE + walker.body.radius;
        let lane = least + WIDENS * dot(off, mouth.out).max(0.0);
        let hand = if across.abs() > 0.1 {
            across.signum()
        } else if walker.id.is_multiple_of(2) {
            1.0
        } else {
            -1.0
        };
        let (out, aside) = (mouth.out, [mouth.out[1] * hand, -mouth.out[0] * hand]);
        if across.abs() < lane {
            thought.wanted = [0, 1].map(|axis| (aside[axis] + out[axis] * 0.3) * speed * 0.8);
            return;
        }
        let place = [0, 1].map(|axis| {
            mouth.middle[axis] + out[axis] * 0.4 + aside[axis] * (least + 0.2) - at[axis]
        });
        let Some((way, far)) = unit(place) else {
            return;
        };
        let mut behind = far < 0.3;
        self.squares.around(at, 1.5, |stood| {
            let other = &self.walkers[stood.who as usize];
            let off = [other.at[0] - at[0], other.at[2] - at[1]];
            let apart = off[0].hypot(off[1]);
            behind |= other.id != walker.id
                && other.state == State::Waits
                && dot(off, way) > apart * 0.6
                && apart < walker.body.radius + other.body.radius + QUEUES;
        });
        if !behind {
            thought.wanted = [way[0] * speed * 0.6, way[1] * speed * 0.6];
        }
    }

    fn flee(
        &self,
        floor: FloorView<'_>,
        walker: &Walker,
        from: Danger,
        distance: f32,
        thought: &mut Thought,
    ) {
        let ground = floor.ground;
        let at = flat(walker.at);
        // What only happens at a point reaches as far as who flees it can go.
        let (danger, key, comes, stands) = match from {
            Danger::One(id) => match self.find(id) {
                Ok(index) => {
                    let who = &self.walkers[index];
                    let stands =
                        who.body.ground == floor.id && who.cell != NONE && !ground.closed(who.cell);
                    let stands = stands.then_some(who.cell);
                    (who.at, Some(Key::One(id)), who.body.leaps, stands)
                }
                Err(_) => {
                    thought.state = State::Stands;
                    return;
                }
            },
            Danger::At(point) => (point, None, walker.body.leaps, None),
        };
        thought.state = State::Walks;
        let far = apart(at, flat(danger));
        let safe = if walker.state == State::Stands {
            distance
        } else {
            distance + 2.0
        };
        // It need not come through walls.
        if far >= safe {
            thought.state = State::Stands;
            thought.left = 0.0;
            return;
        }
        thought.left = safe - far;
        let speed = self.pace(walker);
        let straight = |thought: &mut Thought| {
            let way = unit([at[0] - danger[0], at[1] - danger[2]]);
            thought.ahead = way.map_or(walker.ahead, |way| way.0);
        };
        let near = || (walker.goal_side).cell(ground, danger, STANDS, STANDS);
        let Some(cell) = stands.or_else(near) else {
            straight(thought);
            thought.wanted = thought.ahead.map(|along| along * speed);
            return;
        };
        let key = key.unwrap_or(Key::Cell(cell));
        let reach = distance + 2.0;
        let escape = self.escapes.iter().find(|escape| {
            escape.ground == floor.id
                && escape.view == floor.view
                && escape.leaps == walker.body.leaps
                && escape.comes == comes
                && escape.key == key
                && escape.reach >= reach * 0.99
        });
        let moved = escape.is_none_or(|escape| {
            apart(flat(ground.middle(escape.from)), flat(ground.middle(cell))) > 1.0
        });
        if moved {
            thought.ask = Ask::Flight(key, comes, cell, reach);
        }
        let mut door = Door::new(ground, walker);
        match escape {
            Some(escape) if escape.flight.danger(walker.cell).is_finite() => {
                let danger = escape.flight.danger(walker.cell);
                if danger >= safe {
                    thought.state = State::Stands;
                    thought.left = 0.0;
                    return;
                }
                thought.left = safe - danger;
                let from = ground.middle(escape.from);
                let aim = self.aims(walker, from);
                let toward = if let Some(aim) = aim {
                    door = aim.door;
                    let way = unit([aim.point[0] - at[0], aim.point[1] - at[1]]);
                    thought.ahead = way.map_or(thought.ahead, |way| way.0);
                    Some(aim)
                } else {
                    let away = escape.flight.away();
                    let (first, point) = self.descend(floor, walker, away, thought);
                    door = first;
                    point.map(|point| Aim {
                        to: from,
                        cell: walker.cell,
                        until: self.clock + LOOKS,
                        point,
                        field: NONE,
                        left: thought.left,
                        parted: false,
                        door,
                    })
                };
                thought.aim = toward;
                if thought.leap.is_some() {
                    return;
                }
                if thought.ahead == [0.0; 2] {
                    // Cornered.
                    thought.state = State::NoWay;
                    thought.ahead = walker.ahead;
                    return;
                }
            }
            // It cannot come here as the ground is.
            Some(_) if !moved => {
                thought.state = State::Stands;
                return;
            }
            _ => straight(thought),
        }
        thought.wanted = thought.ahead.map(|along| along * speed);
        self.pass(floor, walker, door, speed, thought);
    }

    /// Bends the wanted velocity round those who are near.
    fn go_round(&self, floor: FloorView<'_>, index: usize, top: f32, thought: &mut Thought) {
        let walker = &self.walkers[index];
        let at = flat(walker.at);
        let still = thought.wanted == [0.0; 2];
        let half = walker.half();
        let mut near = [(f32::INFINITY, 0u32); HEEDED];
        let own = walker.body.half();
        let tall = walker.body.height.max(1.0);
        let mut see = |stood: &Stood, who: u32, gap: f32| {
            // Whoever is not to be met here stands infinitely high.
            if gap < near[HEEDED - 1].0
                && gap < SIGHT
                && (stood.y - walker.at[1]).abs() <= tall
                && who as usize != index
            {
                let place = near.partition_point(|have| (have.0, have.1) < (gap, who));
                near[place..].rotate_right(1);
                near[place] = (gap, who);
            }
        };
        self.squares.around(at, SIGHT + own, |stood| {
            let on = if own > 0.0 {
                point(at, half, along(at, half, stood.at))
            } else {
                at
            };
            see(stood, stood.who, apart(on, stood.at) - stood.radius);
        });
        if !self.long.is_empty() {
            let reach = SIGHT + own + self.longest;
            self.long_squares.around(at, reach, |stood| {
                let who = self.long[stood.who as usize];
                let other = &self.walkers[who as usize];
                let (on, under) = between((at, half), (stood.at, other.half()));
                if other.flies.is_none() {
                    see(stood, who, apart(on, under) - stood.radius);
                }
            });
        }
        let mut heeded = [Near::default(); steer::HEEDS];
        let mut before_others = false;
        let mut count = 0;
        let me = walker.radius();
        let mut aside = [0.0f32; 2];
        for (_, who) in near.iter().filter(|near| near.0.is_finite()) {
            let other = &self.walkers[*who as usize];
            // Those in the same ranks keep their places and so apart.
            if thought.in_ranks
                && (leader(walker) == Some(other.id)
                    || other.in_ranks && leader(walker) == leader(other))
                || other.in_ranks && leader(other) == Some(walker.id)
            {
                continue;
            }
            // Those who wait stand together and do not dodge one another.
            if thought.state == State::Waits && other.state == State::Waits {
                continue;
            }
            // One held long looks whether a wall is between them: by a grid
            // for smaller bodies they can be as near as in one room.
            if walker.body.narrows >= 1.0
                && walker.held > LOCKED
                && other.body.ground == walker.body.ground
                && (floor.ground)
                    .line(walker.cell, at, flat(other.at), |_| true)
                    .is_none()
            {
                continue;
            }
            // Who stands steps aside for one who cannot get by, and so does who
            // waits, also on its way to where it waits.
            if (still || thought.state == State::Waits)
                && (thought.state != State::Waits || other.state != State::Waits)
                && other.held > ASKS_AFTER
                && other.left > 1.5
            {
                let to = [at[0] - other.at[0], at[1] - other.at[2]];
                let along = dot(to, other.ahead);
                let across = to[0] * other.ahead[1] - to[1] * other.ahead[0];
                let lane = walker.body.radius + other.body.radius + 0.1;
                if along > 0.0 && along < 1.5 && across.abs() < lane {
                    let hand = if across.abs() > 0.02 {
                        across.signum()
                    } else {
                        1.0
                    };
                    let part = hand * (1.0 - along / 2.0);
                    aside = [
                        aside[0] + other.ahead[1] * part,
                        aside[1] - other.ahead[0] * part,
                    ];
                }
            }
            if goes_for(walker) == Some(other.id) {
                continue;
            }
            // Where only one gets through, the nearest goes and the others make
            // way. If each did half of that, two who come from both sides of a
            // door would stand there.
            let first = goes_first(walker, other);
            if first == Some(true) && other.body.mover == Mover::Crowd {
                before_others = true;
                continue;
            }
            let them = (flat(other.at), other.half());
            let (on, under) = between((at, half), them);
            let away = [under[0] - on[0], under[1] - on[1]];
            let far = away[0].hypot(away[1]);
            let going = other.velocity[0].hypot(other.velocity[1]);
            if still && (going < 0.3 || dot(other.velocity, away) > 0.0) {
                continue;
            }
            let rests = matches!(other.state, State::Stands | State::NoWay | State::Waits);
            let share = if other.body.mover == Mover::Product {
                1.0
            } else if still {
                0.25
            } else if thought.state == State::Waits {
                0.9
            } else if rests && going < 0.3 {
                0.85
            } else if first == Some(false) {
                0.9
            } else {
                let base = other.body.weight / (walker.body.weight + other.body.weight).max(1e-3);
                if dot(thought.ahead, other.ahead) > 0.3 {
                    // Who is ahead goes first, and both agree on who that is,
                    // so nobody locks an arch before a door.
                    let common = [
                        thought.ahead[0] + other.ahead[0],
                        thought.ahead[1] + other.ahead[1],
                    ];
                    let ahead = if thought.pass.is_some() && thought.pass == other.pass {
                        thought.far - other.far
                    } else {
                        dot(away, common)
                    };
                    if ahead > 0.0 || ahead == 0.0 && other.id < walker.id {
                        base.max(0.9)
                    } else {
                        base.min(0.1)
                    }
                } else {
                    base
                }
            };
            let touch = me + other.radius();
            let room = touch + walker.body.room * (1.0 - walker.slim);
            let mut reach = room.min((far - 0.03).max(touch));
            if thought.pass.is_some() {
                // In the press at a door one brushes past: nobody finds the
                // one way that just does not touch, and all would stand.
                reach = reach.min(far * (1.0 - BRUSH * walker.slim));
            }
            if count < heeded.len() {
                heeded[count] = Near {
                    away,
                    velocity: other.velocity,
                    reach,
                    share,
                };
                count += 1;
            }
            // The rest of a long one, in round pieces.
            let long = other.body.half();
            if long > 0.0 {
                let pieces = (long * 2.0 / (other.body.radius * 1.5)).ceil();
                let pieces = (pieces as usize + 1).min(PIECES);
                for piece in 0..pieces {
                    let share = piece as f32 / (pieces - 1).max(1) as f32 * 2.0 - 1.0;
                    let middle = point(them.0, them.1, share);
                    if apart(middle, under) < other.body.radius * 0.5 || count == heeded.len() {
                        continue;
                    }
                    let on = point(at, half, along(at, half, middle));
                    let away = [middle[0] - on[0], middle[1] - on[1]];
                    heeded[count] = Near {
                        away,
                        reach: reach.min((away[0].hypot(away[1]) - 0.03).max(touch)),
                        ..heeded[count - 1]
                    };
                    count += 1;
                }
            }
        }
        if aside != [0.0; 2] {
            thought.wanted = at_most(aside.map(|along| along * 1.5), walker.body.speed * 0.6);
            return;
        }
        if count == 0 && !before_others {
            return;
        }
        let open = floor.ground.walls(walker.cell);
        // A door may be too wide for a narrow place and still lock.
        let tight = |open: &f32| *open < walker.body.radius * 2.0;
        if walker.steps_back() && (thought.pass.is_some() || open.iter().any(tight)) {
            thought.wanted = thought.ahead.map(|along| along * -BACKS);
        }
        if count == 0 {
            return;
        }
        thought.wanted = steer::choose(
            thought.wanted,
            walker.velocity,
            top.max(0.5),
            &heeded[..count],
            Walls {
                open,
                // The way itself is clear as far as it was looked along.
                clear: thought.ahead,
            },
            walker.slim > 0.0 && walker.body.narrows >= 1.0,
        );
    }

    /// Makes and grows the fields that were asked for.
    fn grow(&mut self, thoughts: &[Thought], threads: &dyn Threads) {
        let clock = self.clock;
        for (walker, thought) in self.walkers.iter().zip(thoughts) {
            let (ground, view, leaps) = (walker.body.ground, walker.view, walker.body.leaps);
            let by_id = |shared: &Shared| shared.id;
            if let Ok(index) = self.fields.binary_search_by_key(&thought.field, by_id) {
                self.fields[index].used = clock;
            }
            match thought.ask {
                Ask::Nothing => {}
                Ask::Grow(id) => {
                    if let Ok(index) = self.fields.binary_search_by_key(&id, |shared| shared.id) {
                        self.fields[index].wanted.push(walker.cell);
                    }
                }
                Ask::Field(goal) => {
                    let had = self.fields.iter_mut().find(|shared| {
                        (shared.ground, shared.view, shared.goal, shared.leaps)
                            == (ground, view, goal, leaps)
                    });
                    if let Some(shared) = had {
                        shared.wanted.push(walker.cell);
                        shared.used = clock;
                        continue;
                    }
                    let Some(floor) = self.floors.iter().find(|floor| floor.id == ground) else {
                        continue;
                    };
                    let floor = floor.view(view);
                    let id = self.next_field;
                    self.next_field += 1;
                    self.fields.push(Shared {
                        id,
                        ground,
                        view,
                        goal,
                        leaps,
                        field: Field::new(floor.ground, &seeds(goal, &self.points, floor), leaps),
                        next: None,
                        stale: false,
                        again: false,
                        leads: false,
                        renewed: clock,
                        used: clock,
                        wanted: vec![walker.cell],
                    });
                }
                Ask::Flight(key, comes, from, reach) => {
                    let had = self.escapes.iter_mut().find(|escape| {
                        escape.ground == ground
                            && escape.view == view
                            && escape.leaps == leaps
                            && escape.comes == comes
                            && escape.key == key
                    });
                    if let Some(escape) = had {
                        escape.used = clock;
                        if escape.from == from && escape.reach >= reach {
                            continue;
                        }
                        let reach = escape.reach.max(reach);
                        if let Some(floor) = self.floors.iter().find(|floor| floor.id == ground) {
                            let floor = floor.view(view);
                            escape.flight = Flight::new(
                                floor.ground,
                                floor.passages,
                                from,
                                reach,
                                leaps,
                                comes,
                            );
                            escape.from = from;
                            escape.reach = reach;
                        }
                    } else if let Some(floor) = self.floors.iter().find(|floor| floor.id == ground)
                    {
                        let floor = floor.view(view);
                        self.escapes.push(Escape {
                            key,
                            ground,
                            view,
                            leaps,
                            comes,
                            from,
                            reach,
                            flight: Flight::new(
                                floor.ground,
                                floor.passages,
                                from,
                                reach,
                                leaps,
                                comes,
                            ),
                            used: clock,
                        });
                    }
                }
            }
        }
        self.fields.retain(|shared| shared.used + KEPT > clock);
        for walker in self
            .walkers
            .iter()
            .filter(|walker| matches!(walker.goal, Goal::Flee { .. }))
        {
            let Goal::Flee { from, .. } = walker.goal else {
                continue;
            };
            for escape in &mut self.escapes {
                let same = match (from, escape.key) {
                    (Danger::One(id), Key::One(of)) => id == of,
                    (Danger::At(_), Key::Cell(_)) => true,
                    _ => false,
                };
                if same {
                    escape.used = clock;
                }
            }
        }
        self.escapes.retain(|escape| escape.used + KEPT > clock);
        // Where only costs changed, those that are followed take turns.
        let followed = |shared: &&Shared| {
            let used = !shared.wanted.is_empty() || shared.used + LOOKS > clock;
            shared.stale && shared.leads && used
        };
        let mut turns: Vec<(bool, u64, u32)> = (self.fields.iter().filter(followed))
            .map(|shared| (shared.wanted.is_empty(), shared.renewed, shared.id))
            .collect();
        turns.sort_unstable();
        turns.truncate(self.walkers.len() / RENEWS + 1);
        // The longest waiting first, a few each step.
        let (floors, points) = (&self.floors, &self.points);
        let mut growing: Vec<(&mut Shared, usize)> = self
            .fields
            .iter_mut()
            .filter(|shared| {
                if shared.stale && shared.leads {
                    turns.iter().any(|turn| turn.2 == shared.id)
                } else {
                    !shared.wanted.is_empty() || shared.stale
                }
            })
            .map(|shared| (shared, 0))
            .collect();
        let count = growing.len();
        if count > GROWING {
            growing.rotate_left(clock as usize * GROWING % count);
            growing.truncate(GROWING);
        }
        let work = |(shared, over): &mut (&mut Shared, usize)| {
            let Some(floor) = floors.iter().find(|floor| floor.id == shared.ground) else {
                return;
            };
            let floor = floor.view(shared.view);
            let (ground, passages) = (floor.ground, floor.passages);
            if shared.stale {
                let reach = shared.field.reach(ground);
                let (goal, leaps) = (shared.goal, shared.leaps);
                let next = (shared.next)
                    .get_or_insert_with(|| Field::new(ground, &seeds(goal, points, floor), leaps));
                *over += next.grow(ground, passages, &[], reach, GROWTH);
                if next.reach(ground) >= reach || next.done() {
                    shared.field = shared.next.take().expect("just grown");
                    shared.stale = std::mem::take(&mut shared.again);
                    shared.leads = shared.stale;
                    shared.renewed = clock;
                }
            } else {
                *over += shared
                    .field
                    .grow(ground, passages, &shared.wanted, f32::INFINITY, GROWTH);
            }
            shared.wanted.clear();
        };
        if growing.len() > 1 {
            let growing: Vec<_> = growing.iter_mut().map(Mutex::new).collect();
            threads.each(growing.len(), &|index| {
                work(&mut growing[index].lock().unwrap_or_else(|bad| bad.into_inner()));
            });
        } else {
            growing.iter_mut().for_each(work);
        }
        self.cells = growing.iter().map(|(_, over)| *over as u32).sum();
    }

    /// Moves everybody, then parts those who touch.
    fn go(&mut self, dt: f32, threads: &dyn Threads) {
        let mut stands = std::mem::take(&mut self.stands);
        stands.clear();
        stands.resize(self.walkers.len(), Stand::default());
        spread(threads, &mut stands, |index, stand| {
            let walker = &self.walkers[index];
            *stand = Stand {
                at: flat(walker.at),
                y: walker.at[1],
                cell: walker.cell,
                radius: walker.radius(),
                half: walker.half(),
                weight: walker.body.weight.max(1e-3),
                fixed: walker.body.mover != Mover::Crowd
                    || walker.cell == NONE
                    || walker.flies.is_some()
                    || walker.afloat
                    || walker.out.is_some(),
                alone: walker.flies.is_some() || self.every(walker) == 8,
            };
            if stand.fixed {
                return;
            }
            // A long one turns before it goes.
            let wanted = match unit(walker.wanted).filter(|_| stand.half != [0.0; 2]) {
                Some((way, speed)) => {
                    let ahead = heading(walker.yaw);
                    let speed = speed * dot(ahead, way).max(0.0);
                    ahead.map(|along| along * speed)
                }
                None => walker.wanted,
            };
            let floor = self.view_of(walker);
            let level = floor.map_or(1.0, |floor| floor.level(stand.cell, stand.at, wanted));
            let wanted = wanted.map(|along| along * level);
            let change = at_most(
                [
                    wanted[0] - walker.velocity[0],
                    wanted[1] - walker.velocity[1],
                ],
                // It takes on only a part of this, so that its pace changes by
                // its acceleration, however long the step is.
                walker.body.acceleration * dt / takes_on(dt),
            );
            let to =
                [0, 1].map(|axis| stand.at[axis] + (walker.velocity[axis] + change[axis]) * dt);
            if to == stand.at {
                return;
            }
            if let Some(floor) = floor {
                (stand.cell, stand.at) = floor.go(stand.cell, stand.at, to, stand.radius);
            }
        });
        // Who may touch whom while they are parted.
        let stood = |stand: &Stand| (stand.at, stand.y, stand.radius);
        self.squares.sort(stands.iter().map(|stand| {
            let met = !stand.alone && stand.half == [0.0; 2];
            let y = if met { stand.y } else { f32::INFINITY };
            (stand.at, y, stand.radius)
        }));
        let long = self.long.iter().map(|index| &stands[*index as usize]);
        self.long_squares.sort(long.map(stood));
        let mut touching = std::mem::take(&mut self.touching);
        touching.clear();
        touching.resize(stands.len(), [NONE; TOUCHING]);
        spread(threads, &mut touching, |index, touching| {
            let stand = &stands[index];
            if stand.fixed || stand.alone {
                return;
            }
            let mut near = [(f32::INFINITY, NONE); TOUCHING];
            let own = self.walkers[index].body.half();
            let mut meet = |other: &Stood, who: u32, far: f32| {
                let gap = far - other.radius - stand.radius;
                if gap < 0.15
                    && gap < near[TOUCHING - 1].0
                    && (other.y - stand.y).abs() < 1.5
                    && who as usize != index
                {
                    let place = near.partition_point(|have| (have.0, have.1) < (gap, who));
                    near[place..].rotate_right(1);
                    near[place] = (gap, who);
                }
            };
            let reach = stand.radius + own + 1.0;
            self.squares.around(stand.at, reach, |other| {
                let on = if own > 0.0 {
                    point(stand.at, stand.half, along(stand.at, stand.half, other.at))
                } else {
                    stand.at
                };
                meet(other, other.who, apart(on, other.at));
            });
            if !self.long.is_empty() {
                let reach = reach + self.longest + 1.0;
                self.long_squares.around(stand.at, reach, |other| {
                    let who = self.long[other.who as usize];
                    let long = &stands[who as usize];
                    let (on, under) = between((stand.at, stand.half), (long.at, long.half));
                    if !long.alone {
                        meet(other, who, apart(on, under));
                    }
                });
            }
            *touching = near.map(|near| near.1);
        });
        let mut moved = std::mem::take(&mut self.moved);
        let deep_still = AtomicBool::new(false);
        for round in 0..PARTS + PARTS_WHOLE {
            // Then only those who cannot turn, while any stand in another.
            let more = round >= PARTS;
            if more && !deep_still.swap(false, Ordering::Relaxed) {
                break;
            }
            moved.clone_from(&stands);
            spread(threads, &mut moved, |index, stand| {
                let (mut push, mut count) = ([0.0; 2], 0.0f32);
                let whole = self.walkers[index].body.narrows >= 1.0;
                if more && !whole {
                    return;
                }
                for who in touching[index].iter().take_while(|who| **who != NONE) {
                    let other = &stands[*who as usize];
                    let (on, under) = between((stand.at, stand.half), (other.at, other.half));
                    let off = [on[0] - under[0], on[1] - under[1]];
                    let far = off[0].hypot(off[1]);
                    let deep = stand.radius + other.radius - far;
                    if deep <= 0.0 {
                        continue;
                    }
                    if whole && deep > DEEP {
                        deep_still.store(true, Ordering::Relaxed);
                    }
                    let (me, them) = (&self.walkers[index], &self.walkers[*who as usize]);
                    let share = if other.fixed || leader(me) == Some(them.id) {
                        1.0
                    } else if leader(them) == Some(me.id) {
                        // Nobody is driven on by those who follow.
                        0.0
                    } else {
                        let share = other.weight / (stand.weight + other.weight);
                        let first = goes_first(me, them);
                        if first.is_some() || me.pass.is_some() && me.pass == them.pass {
                            // Nor pressed fast before a door by those behind.
                            let behind = first.map_or(me.far > them.far, |first| !first);
                            share * if behind { 1.0 + PRESS } else { 1.0 - PRESS }
                        } else {
                            share
                        }
                    };
                    let way = if far > 1e-3 {
                        [off[0] / far, off[1] / far]
                    } else if index < *who as usize {
                        [1.0, 0.0]
                    } else {
                        [-1.0, 0.0]
                    };
                    push = [
                        push[0] + way[0] * deep * share,
                        push[1] + way[1] * deep * share,
                    ];
                    count += 1.0;
                }
                if count == 0.0 {
                    return;
                }
                // Many who push at once each count for less.
                let part = 1.3 / (1.0 + 0.3 * (count - 1.0));
                let push = at_most([push[0] * part, push[1] * part], 0.1);
                let to = [stand.at[0] + push[0], stand.at[1] + push[1]];
                if let Some(floor) = self.view_of(&self.walkers[index]) {
                    (stand.cell, stand.at) = floor.go(stand.cell, stand.at, to, stand.radius);
                }
            });
            std::mem::swap(&mut stands, &mut moved);
        }
        // Where a press leaves no room, one who cannot turn stays where it stood,
        // and so does another who took that place.
        for _ in 0..STAYS {
            if !deep_still.swap(false, Ordering::Relaxed) {
                break;
            }
            moved.clone_from(&stands);
            spread(threads, &mut moved, |index, stand| {
                let walker = &self.walkers[index];
                let stood = flat(walker.at);
                if stand.fixed || walker.body.narrows < 1.0 || stand.at == stood {
                    return;
                }
                let mut others = touching[index].iter().take_while(|who| **who != NONE);
                let stays = others.any(|who| {
                    let (other, them) = (&stands[*who as usize], &self.walkers[*who as usize]);
                    let deep = |at: [f32; 2], theirs: [f32; 2]| {
                        let (on, under) = between((at, stand.half), (theirs, other.half));
                        stand.radius + other.radius - apart(on, under)
                    };
                    let now = deep(stand.at, other.at);
                    now > DEEP && deep(stood, flat(them.at)) < now
                });
                if stays {
                    (stand.at, stand.cell) = (stood, walker.cell);
                    deep_still.store(true, Ordering::Relaxed);
                }
            });
            std::mem::swap(&mut stands, &mut moved);
        }
        let floors = &self.floors;
        spread(threads, &mut self.walkers, |index, walker| {
            walker.finish(&stands[index], floors, dt);
        });
        self.stands = stands;
        self.moved = moved;
        self.touching = touching;
    }

    /// Counts who is in and before narrow places and gives turns.
    fn turns(&mut self, dt: f32) {
        for floor in &mut self.floors {
            let shared_views: Vec<u32> = floor
                .variants
                .iter()
                .filter(|variant| variant.passages.is_none())
                .map(|variant| variant.id)
                .collect();
            let floor_id = floor.id;
            if step_passages(
                &mut floor.default.passages,
                &mut self.walkers,
                |walker| {
                    walker.body.ground == floor_id
                        && (walker.view == 0 || shared_views.contains(&walker.view))
                },
                dt,
            ) {
                for shared in self.fields.iter_mut().filter(|shared| {
                    shared.ground == floor_id
                        && (shared.view == 0 || shared_views.contains(&shared.view))
                }) {
                    shared.leads |= !shared.stale;
                    shared.stale = true;
                    shared.again = false;
                    shared.next = None;
                }
            }
            for variant in &mut floor.variants {
                let Some(passages) = &mut variant.passages else {
                    continue;
                };
                let view = variant.id;
                if step_passages(
                    passages,
                    &mut self.walkers,
                    |walker| walker.body.ground == floor_id && walker.view == view,
                    dt,
                ) {
                    for shared in self
                        .fields
                        .iter_mut()
                        .filter(|shared| shared.ground == floor_id && shared.view == view)
                    {
                        shared.leads |= !shared.stale;
                        shared.stale = true;
                        shared.again = false;
                        shared.next = None;
                    }
                }
            }
        }
    }
}

fn step_passages(
    passages: &mut Passages,
    walkers: &mut [Walker],
    matches: impl Fn(&Walker) -> bool,
    dt: f32,
) -> bool {
    if passages.all.is_empty() {
        return false;
    }
    for passage in &mut passages.all {
        passage.inside = [0; 2];
        passage.want = [0; 2];
    }
    for walker in walkers {
        if !matches(walker)
            || walker.flies.is_some()
            || walker.afloat
            || walker.body.mover == Mover::Product
            || matches!(walker.state, State::Stands | State::NoWay)
        {
            continue;
        }
        let within = (walker.cell != NONE)
            .then(|| passages.of(walker.cell))
            .flatten();
        let at = flat(walker.at);
        if let Some(passage) = within {
            walker.leaves = Some((passage, at));
            let side = walker.pass.map_or(0, |(_, side)| side);
            walker.came = side;
            passages.all[passage as usize].inside[side as usize] += 1;
            continue;
        }
        walker.leaves = walker.leaves.filter(|(_, from)| apart(*from, at) < PAST);
        // Who was pushed out again and goes back in waits its turn as
        // the others do, or it would wait for itself.
        let again = walker.pass.map(|(passage, _)| passage);
        let clears = |(passage, from): &(u32, [f32; 2])| {
            apart(*from, at) < CLEARS && walker.held < 1.0 && again != Some(*passage)
        };
        let leaves = walker.leaves.filter(clears).map(|(passage, _)| passage);
        if let Some(passage) = leaves {
            passages.all[passage as usize].inside[walker.came as usize] += 1;
        }
        // One narrow place may follow right on another.
        let wants = walker.pass.filter(|(passage, _)| leaves != Some(*passage));
        if let Some((passage, side)) = wants.filter(|_| walker.inside) {
            // It only now came out, and may be back in the next step:
            // it keeps its turn.
            passages.all[passage as usize].inside[side as usize] += 1;
        } else if let Some((passage, side)) = wants {
            let enters = walker.enters(passages);
            let passage = &mut passages.all[passage as usize];
            if enters {
                passage.inside[side as usize] += 1;
            }
            passage.want[side as usize] += 1;
        }
    }
    passages.turn(dt)
}

/// Whether one goes before another where only one of them can be at a time, if
/// both go on to such a place and the same way through. Both say the same.
fn goes_first(one: &Walker, other: &Walker) -> Option<bool> {
    let (gap, theirs) = (one.gap?, other.gap?);
    if one.body.ground != other.body.ground
        || apart(gap.middle, theirs.middle) >= one.body.radius + other.body.radius
        || dot(gap.way, theirs.way) <= 0.0
    {
        return None;
    }
    let order = gap.far.total_cmp(&theirs.far);
    let order = order.then(one.left.total_cmp(&other.left));
    Some(order.then(one.id.cmp(&other.id)).is_lt())
}

fn leader(walker: &Walker) -> Option<u64> {
    match walker.goal {
        Goal::Follow { whom, .. } => Some(whom),
        _ => None,
    }
}

/// The body it goes to a point for.
fn goes_for(walker: &Walker) -> Option<u64> {
    match walker.goal {
        Goal::Go { whom, .. } => whom,
        _ => None,
    }
}

/// The most metres a second at which one may go on for a step of `dt` seconds
/// and still stop within `left` metres, losing `acceleration` metres a second
/// each second.
fn stops_in(left: f32, acceleration: f32, dt: f32) -> f32 {
    // Each step is gone at one speed, and the next at `acceleration * dt` less.
    let half = acceleration * dt * 0.5;
    ((half * half + 2.0 * acceleration * left).sqrt() - half).min(left / dt)
}

/// A place where only one can be of those who cannot turn.
#[derive(Debug, Clone, Copy)]
struct Gap {
    middle: [f32; 2],
    /// The way on from there.
    way: [f32; 2],
    /// Metres there.
    far: f32,
}

/// The first narrow place on a way.
#[derive(Debug, Clone, Copy)]
struct Door {
    before: u32,
    first: Option<(u32, u8)>,
    middle: [f32; 2],
    /// Metres between two like it who are side by side, if they cannot turn.
    beside: f32,
    /// The first cell in which they are not, and the one after it.
    gap: Option<(u32, u32)>,
}

impl Door {
    fn new(ground: &Ground, walker: &Walker) -> Self {
        let cannot_turn = walker.body.narrows >= 1.0;
        let mut door = Self {
            before: walker.cell,
            first: None,
            middle: [0.0; 2],
            beside: if cannot_turn {
                walker.body.radius * 2.0
            } else {
                0.0
            },
            gap: None,
        };
        door.tight(ground, walker.cell);
        door
    }

    fn tight(&mut self, ground: &Ground, cell: u32) {
        match self.gap {
            None if ground.width(cell) < self.beside => self.gap = Some((cell, NONE)),
            Some((gap, NONE)) => self.gap = Some((gap, cell)),
            _ => {}
        }
    }

    /// That place, for somebody at a point in a cell.
    fn gap(&self, ground: &Ground, cell: u32, at: [f32; 2]) -> Option<Gap> {
        let (gap, next) = self.gap?;
        let middle = flat(ground.middle(gap));
        let on = if next == NONE {
            middle
        } else {
            flat(ground.middle(next))
        };
        Some(Gap {
            middle,
            way: [on[0] - middle[0], on[1] - middle[1]],
            far: if gap == cell { 0.0 } else { apart(at, middle) },
        })
    }

    fn meet(&mut self, ground: &Ground, passages: &Passages, cell: u32, at: [f32; 2]) {
        self.tight(ground, cell);
        let passage = passages.of(cell).filter(|_| self.first.is_none());
        if let Some(passage) = passage {
            self.first = Some((passage, passages.side(passage, self.before, at)));
            self.middle = flat(ground.middle(cell));
        }
        self.before = cell;
    }
}

impl Thought {
    fn last(walker: &Walker) -> Self {
        Self {
            new: false,
            wanted: walker.wanted,
            ahead: walker.ahead,
            face: walker.face,
            state: walker.state,
            left: walker.left,
            field: walker.field,
            pass: walker.pass,
            far: walker.far,
            inside: walker.inside,
            gap: walker.gap,
            in_ranks: walker.in_ranks,
            leap: None,
            aim: walker.aim,
            parted: false,
            lost: walker.lost,
            over: NONE,
            ask: Ask::Nothing,
        }
    }
}

/// How many times its own speed somebody comes out of what it is in, and the metres a
/// second it does so at least. That is as fast as somebody steps aside, so it can be
/// drawn, and it is out from under a box of 2 m in 0.4 s.
const COMES_OUT: f32 = 2.0;
const COMES_OUT_LEAST: f32 = 2.0;

/// Metres by which a changed ground may move somebody at once: less than one walks in
/// a step.
const BARELY: f32 = 0.01;

/// How much of how fast one came along in a step it takes on as its pace.
fn takes_on(dt: f32) -> f32 {
    1.0 - KEEPS.powf(dt * 60.0)
}

impl Walker {
    /// Has it leave where it is for a point of its cell.
    fn comes_out(&mut self, to: [f32; 3]) {
        let far = apart(flat(self.at), flat(to));
        self.out = (far > BARELY).then_some(to);
        if self.out.is_none() {
            self.at = to;
        }
    }

    /// Metres a second at which it comes out.
    fn comes_out_at(&self) -> f32 {
        (self.body.speed * COMES_OUT).max(COMES_OUT_LEAST)
    }

    /// Takes it on to where it comes out, and says whether it was not there yet.
    fn come_out(&mut self, dt: f32) -> bool {
        let walks = self.body.mover == Mover::Crowd && !self.afloat;
        let Some(out) = self.out.filter(|_| walks) else {
            self.out = None;
            return false;
        };
        let off = [0, 1, 2].map(|axis| out[axis] - self.at[axis]);
        let far = off[0].hypot(off[2]);
        if self.pressed {
            // Its walls may say it is another way.
            self.velocity = [0.0; 2];
            return true;
        }
        let step = self.comes_out_at() * dt;
        if far <= step {
            // It goes on from there as if it had stood: that pace was not its own.
            (self.at, self.out, self.velocity) = (out, None, [0.0; 2]);
        } else {
            self.at = [0, 1, 2].map(|axis| self.at[axis] + off[axis] * (step / far));
            self.velocity = [off[0], off[2]].map(|off| off * (step / far) / dt);
        }
        true
    }

    /// The point it comes to at full speed.
    fn goes_at_full_speed(&self) -> Option<[f32; 3]> {
        match self.goal {
            Goal::Go {
                to,
                at_full_speed: true,
                ..
            } => Some(to),
            _ => None,
        }
    }

    /// Whether it comes at full speed to where it is to stop.
    fn brakes_soon(&self) -> bool {
        self.goes_at_full_speed().is_some_and(|to| {
            let speed = self.body.speed;
            let brakes = speed * speed / (2.0 * self.body.acceleration.max(1e-3));
            self.state == State::Walks && apart(flat(to), flat(self.at)) < brakes + speed * MINDS
        })
    }

    fn steps_back(&self) -> bool {
        // By the golden ratio, those of following numbers are far apart.
        let own = (self.id % 1_000) as f32 * 0.618_034;
        self.body.narrows >= 1.0 && self.held > LOCKED && (self.held / ROUND + own).fract() < BACK
    }

    /// From its middle to the middle of its front end.
    fn half(&self) -> [f32; 2] {
        let half = self.body.half();
        if half > 0.0 {
            heading(self.yaw).map(|along| along * half)
        } else {
            [0.0; 2]
        }
    }

    /// Goes on in the air, and lands.
    fn fly(&mut self, mut flies: Flies, floors: &[Floor], dt: f32) {
        flies.time += dt;
        // Its own controller may take a little longer over the edge.
        let down = self.body.mover != Mover::Steered
            || (self.at[1] - flies.to[1]).abs() < DOWN
            || flies.time >= flies.takes + LATE;
        let lands = flies.time >= flies.takes && down;
        self.flies = (!lands).then_some(flies);
        self.fresh = lands;
        if self.body.mover == Mover::Crowd {
            self.at = if lands { flies.to } else { flies.at() };
            self.turn(Some(flies.velocity()), dt);
        }
        let ground = floors.iter().find(|floor| floor.id == self.body.ground);
        if let Some(floor) = ground.filter(|_| lands) {
            let cell = floor.view(self.view).ground.nearest(self.at, 1.0, 1.5);
            self.cell = cell.unwrap_or(NONE);
        }
    }

    /// Turns towards where it goes.
    fn turn(&mut self, way: Option<[f32; 2]>, dt: f32) {
        let Some([x, z]) = way else { return };
        let whole = std::f32::consts::TAU;
        let turn = (x.atan2(-z) - self.yaw + whole * 0.5).rem_euclid(whole) - whole * 0.5;
        // The ends of a long one go no faster round than others walk.
        let most = 5.0 * dt / (1.0 + self.body.half() * 3.0);
        self.yaw = (self.yaw + (turn * (dt * 8.0).min(1.0)).clamp(-most, most) + whole * 0.5)
            .rem_euclid(whole)
            - whole * 0.5;
    }

    /// Whether it is so far on its way into a narrow place that it goes in,
    /// though its turn may be over.
    fn enters(&self, passages: &Passages) -> bool {
        let Some((passage, side)) = self.pass.filter(|_| self.state == State::Walks) else {
            return false;
        };
        let mouth = passages.all[passage as usize].mouths[side as usize];
        let off = [self.at[0] - mouth.middle[0], self.at[2] - mouth.middle[1]];
        let across = off[0] * mouth.out[1] - off[1] * mouth.out[0];
        passages.going(passage) == Some(side)
            && (self.far < THRESHOLD || self.far < LAST && across.abs() < LANE + self.body.radius)
    }

    fn take(&mut self, thought: &Thought) {
        if self.state != thought.state {
            self.since = 0.0;
        }
        self.wanted = thought.wanted;
        self.ahead = thought.ahead;
        self.face = thought.face;
        self.state = thought.state;
        self.left = thought.left;
        self.field = thought.field;
        self.pass = thought.pass;
        self.far = thought.far;
        self.inside = thought.inside;
        self.gap = thought.gap;
        self.in_ranks = thought.in_ranks;
        self.aim = thought.aim;
        self.parted = thought.parted;
        self.lost = thought.lost;
        if thought.over != NONE {
            self.cell = thought.over;
        }
        self.fresh = false;
    }

    /// Takes on where it came to.
    fn finish(&mut self, stand: &Stand, floors: &[Floor], dt: f32) {
        self.since += dt;
        if let Some(flies) = self.flies {
            self.fly(flies, floors, dt);
            return;
        }
        let ground = floors.iter().find(|floor| floor.id == self.body.ground);
        // Who was knocked goes on as fast as that.
        let own = (self.velocity[0].hypot(self.velocity[1])).max(self.comes_out_at());
        let thrown = !stand.fixed && apart(flat(self.at), stand.at) > own * dt;
        if let Some(floor) = ground.filter(|_| thrown) {
            let [x, z] = stand.at;
            self.cell = stand.cell;
            let y = floor.view(self.view).ground.floor(stand.cell, [x, z]);
            self.comes_out([x, y, z]);
        }
        if self.come_out(dt) {
            return;
        }
        let mut went = self.velocity;
        if !stand.fixed {
            went = [
                (stand.at[0] - self.at[0]) / dt,
                (stand.at[1] - self.at[2]) / dt,
            ];
            self.velocity = mix(self.velocity, went, takes_on(dt));
            if self.wanted == [0.0; 2] && dot(self.velocity, self.velocity) < 1e-4 {
                self.velocity = [0.0; 2];
            }
            if let Some(floor) = ground {
                self.at = [
                    stand.at[0],
                    floor.view(self.view).ground.floor(stand.cell, stand.at),
                    stand.at[1],
                ];
            }
            self.cell = stand.cell;
        }
        if self.body.mover == Mover::Product || self.afloat {
            return;
        }
        let walks = self.state == State::Walks && (self.left > 0.3 || self.parted);
        let slow = dot(went, self.ahead) < 0.3 * self.body.speed;
        // One who comes at full speed is not there yet while it gets on.
        let gets_on = self.goes_at_full_speed().is_some() && !slow;
        if self.state == State::Walks && self.left < 2.0 && !self.parted && !gets_on {
            self.close += dt;
        }
        if walks && slow {
            self.held += dt;
        } else {
            self.held = (self.held - dt * 2.0).max(0.0);
        }
        let slim = ((self.held - 0.6) / 0.8).clamp(0.0, 1.0);
        self.slim += (slim - self.slim).clamp(-dt * 0.7, dt * 2.0);
        if self.body.mover == Mover::Steered {
            return;
        }
        // A long one turns first and then goes.
        let goes = if self.body.half() > 0.0 {
            self.wanted
        } else {
            self.velocity
        };
        let way = if self.in_ranks || goes[0].hypot(goes[1]) < 0.25 {
            self.face.map(heading)
        } else {
            Some(goes)
        };
        self.turn(way, dt);
    }
}
