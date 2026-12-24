//! Everybody who walks, stepped together.

use crate::field::{Field, Flight};
use crate::ground::{Ground, NONE};
use crate::near::Squares;
use crate::passage::Passages;
use crate::steer::{self, Near};
use std::sync::{Arc, Mutex};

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
    pub height: f32,
    /// Metres a second it walks when nothing hinders it.
    pub speed: f32,
    /// How much others make way for it, against 1.
    pub weight: f32,
    /// Metres it likes to keep from others where there is room.
    pub room: f32,
    /// The ground it walks on: by it, which doors it may pass.
    pub ground: u64,
    pub mover: Mover,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            radius: 0.3,
            height: 1.8,
            speed: 1.4,
            weight: 1.0,
            room: 0.2,
            ground: 0,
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
    },
    /// Keeps a place behind another and to the right of its way.
    Follow { whom: u64, back: f32, right: f32 },
    /// Goes where the danger has at least so many metres to come.
    Flee { from: Danger, distance: f32 },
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
}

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

#[derive(Debug, Clone)]
struct Walker {
    id: u64,
    body: Body,
    goal: Goal,
    /// Where one who stands belongs.
    spot: [f32; 3],
    at: [f32; 3],
    cell: u32,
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
    /// The side it came into its last passage from.
    came: u8,
    /// The passage it has just come out of and where.
    leaves: Option<(u32, [f32; 2])>,
    fresh: bool,
    in_ranks: bool,
    trail: Option<Box<Trail>>,
}

/// What reading a walker gives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub id: u64,
    pub at: [f32; 3],
    /// Metres a second along x and z: how it went, or for one that is steered
    /// how it wants to go.
    pub velocity: [f32; 2],
    pub yaw: f32,
    pub state: State,
    /// Seconds others have kept it from getting on.
    pub held: f32,
    /// Metres its way still is.
    pub left: f32,
    /// How far it turns its shoulders to come through, 0 to 1.
    pub sideways: f32,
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
    /// Those who thought in the last step.
    pub thought: u32,
    pub fields: u32,
    pub passages: u32,
    /// Cells fields grew over in the last step.
    pub cells: u32,
}

struct Shared {
    id: u32,
    ground: u64,
    goal: u32,
    field: Field,
    /// Its successor, while the ground or the queues have changed.
    next: Option<Field>,
    stale: bool,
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
    from: u32,
    reach: f32,
    flight: Flight,
    used: u64,
}

struct Floor {
    id: u64,
    ground: Arc<Ground>,
    passages: Passages,
}

/// A ground with its narrow places found, ready for a crowd.
#[derive(Debug, Clone)]
pub struct Plan {
    ground: Arc<Ground>,
    passages: Passages,
}

impl Plan {
    pub fn new(ground: Ground) -> Self {
        Self {
            passages: Passages::new(&ground),
            ground: Arc::new(ground),
        }
    }

    /// Moves it as [`Crowd::shift`] does everything else.
    pub fn shift(&mut self, by: [f32; 3]) {
        let ground = Arc::make_mut(&mut self.ground);
        ground.set_origin(moved(ground.origin(), by));
        self.passages.shift([by[0], by[2]]);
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
    /// A field to a cell.
    Field(u32),
    /// A field to grow as far as where the walker stands.
    Grow(u32),
    Flight(Key, u32, f32),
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
    in_ranks: bool,
    ask: Ask,
}

#[derive(Clone, Copy, Default)]
struct Stand {
    at: [f32; 2],
    y: f32,
    cell: u32,
    radius: f32,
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
    squares: Squares,
    thoughts: Vec<Thought>,
    stands: Vec<Stand>,
    moved: Vec<Stand>,
    touching: Vec<[u32; TOUCHING]>,
    cells: u32,
}

fn apart(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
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
/// How much of its radius one saves by turning sideways.
const SIDEWAYS: f32 = 0.4;
/// Cells a field may grow over in a step, and how many fields grow.
const GROWTH: usize = 6_000;
const GROWING: usize = 8;
/// Steps after which an unused field goes.
const KEPT: u64 = 300;
/// The longest step; a longer one is taken in parts.
const LONGEST_STEP: f32 = 1.0 / 20.0;
/// Metres a second that one who has fallen behind his place adds.
const CATCH_UP: f32 = 1.4;
const GAINS: f32 = 8.0;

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

    /// The ground bodies with this number walk on. Where only costs and doors
    /// changed, ways are followed on until new ones are found.
    pub fn set_ground(&mut self, id: u64, plan: Plan) {
        let Plan { ground, passages } = plan;
        let same = match self.floors.iter_mut().find(|floor| floor.id == id) {
            Some(floor) => {
                let same = floor.ground.cells() == ground.cells();
                *floor = Floor {
                    id,
                    ground,
                    passages,
                };
                same
            }
            None => {
                self.floors.push(Floor {
                    id,
                    ground,
                    passages,
                });
                false
            }
        };
        self.escapes.retain(|escape| escape.ground != id);
        if same {
            for field in self.fields.iter_mut().filter(|field| field.ground == id) {
                field.stale = true;
                field.next = None;
            }
        } else {
            self.fields.retain(|field| field.ground != id);
        }
        for index in 0..self.walkers.len() {
            if self.walkers[index].body.ground == id {
                self.walkers[index].leaves = None;
                self.locate(index);
                self.walkers[index].fresh = true;
                self.walkers[index].pass = None;
            }
        }
    }

    pub fn remove_ground(&mut self, id: u64) {
        self.floors.retain(|floor| floor.id != id);
        self.fields.retain(|field| field.ground != id);
        self.escapes.retain(|escape| escape.ground != id);
        for walker in &mut self.walkers {
            if walker.body.ground == id {
                walker.cell = NONE;
            }
        }
    }

    pub fn set_focus(&mut self, focus: Focus) {
        self.focus = focus;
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
    pub fn ground(&self, id: u64) -> Option<&Ground> {
        self.floor(id).map(|floor| &*floor.ground)
    }

    /// Moves everybody and every ground by a vector: positions are measured
    /// from elsewhere now.
    pub fn shift(&mut self, by: [f32; 3]) {
        for floor in &mut self.floors {
            let ground = Arc::make_mut(&mut floor.ground);
            ground.set_origin(moved(ground.origin(), by));
            floor.passages.shift([by[0], by[2]]);
        }
        let moved = |at: [f32; 3]| moved(at, by);
        for walker in &mut self.walkers {
            walker.at = moved(walker.at);
            walker.spot = moved(walker.spot);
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
        }
        for point in &mut self.focus.points {
            *point = moved(*point);
        }
    }

    /// Adds a body, or changes one that is there and stays where it is.
    pub fn set(&mut self, id: u64, body: Body, at: [f32; 3], yaw: f32) {
        match self.find(id) {
            Ok(index) => {
                let ground = self.walkers[index].body.ground;
                self.walkers[index].body = body;
                if ground != body.ground {
                    self.locate(index);
                    self.walkers[index].field = NONE;
                    self.walkers[index].fresh = true;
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
                        left: 0.0,
                        field: NONE,
                        pass: None,
                        far: 0.0,
                        inside: false,
                        leaves: None,
                        came: 0,
                        fresh: true,
                        in_ranks: false,
                        trail: None,
                    },
                );
                self.locate(index);
            }
        }
    }

    pub fn remove(&mut self, id: u64) {
        if let Ok(index) = self.find(id) {
            self.walkers.remove(index);
        }
    }

    pub fn has(&self, id: u64) -> bool {
        self.find(id).is_ok()
    }

    /// Where a body the product moves stands now, or puts one elsewhere.
    pub fn place(&mut self, id: u64, at: [f32; 3], velocity: [f32; 2], yaw: f32) {
        let Ok(index) = self.find(id) else { return };
        let walker = &mut self.walkers[index];
        let far = apart(flat(walker.at), flat(at)) > 2.0;
        walker.at = at;
        walker.velocity = velocity;
        walker.yaw = yaw;
        if walker.body.mover == Mover::Crowd || far {
            walker.spot = at;
            walker.trail = None;
            walker.pass = None;
            walker.leaves = None;
            walker.held = 0.0;
            walker.fresh = true;
        }
        self.locate(index);
    }

    pub fn set_goal(&mut self, id: u64, goal: Goal) {
        let Ok(index) = self.find(id) else { return };
        let walker = &mut self.walkers[index];
        if walker.goal == goal {
            return;
        }
        walker.goal = goal;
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
        &self.floors[0].passages
    }

    /// Finds the cell a body stands in or nearest to.
    fn locate(&mut self, index: usize) {
        let walker = &self.walkers[index];
        let cell = self.floor(walker.body.ground).and_then(|floor| {
            let ground = &floor.ground;
            ground.nearest(walker.at, 3.0, walker.body.height.max(1.0))
        });
        let moves = walker.body.mover == Mover::Crowd;
        let floor = self.floor(walker.body.ground);
        let at = match (cell, floor) {
            (Some(cell), Some(floor)) if moves => {
                let on = floor.ground.within(cell, flat(walker.at));
                [on[0], floor.ground.floor(cell, on), on[1]]
            }
            _ => walker.at,
        };
        let walker = &mut self.walkers[index];
        walker.cell = cell.unwrap_or(NONE);
        walker.at = at;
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
            velocity: if walker.body.mover == Mover::Steered {
                walker.wanted
            } else {
                walker.velocity
            },
            yaw: walker.yaw,
            state: walker.state,
            held: walker.held,
            left: walker.left,
            sideways: walker.slim,
        })
    }

    pub fn tally(&self) -> Tally {
        let of = |state: State| {
            let among = self.walkers.iter().filter(|walker| walker.state == state);
            among.count() as u32
        };
        Tally {
            walkers: self.walkers.len() as u32,
            walking: of(State::Walks),
            waiting: of(State::Waits),
            no_way: of(State::NoWay),
            thought: self.thoughts.iter().filter(|thought| thought.new).count() as u32,
            fields: self.fields.len() as u32,
            passages: self
                .floors
                .iter()
                .map(|floor| floor.passages.all.len() as u32)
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
        self.squares
            .sort(walkers.iter().map(|walker| flat(walker.at)));
        let mut thoughts = std::mem::take(&mut self.thoughts);
        thoughts.clear();
        thoughts.extend(walkers.iter().map(Thought::last));
        spread(threads, &mut thoughts, |index, thought| {
            if self.thinks(index) {
                *thought = self.think(index);
                thought.new = true;
            }
        });
        for (walker, thought) in self.walkers.iter_mut().zip(&thoughts) {
            if thought.new {
                walker.take(thought);
            }
        }
        self.grow(&thoughts, threads);
        self.thoughts = thoughts;
        self.go(dt, threads);
        self.turns(dt);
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
            && (walker.fresh || (self.clock + index as u64).is_multiple_of(self.every(walker)))
    }

    fn think(&self, index: usize) -> Thought {
        let walker = &self.walkers[index];
        let mut thought = Thought::last(walker);
        thought.wanted = [0.0; 2];
        thought.face = None;
        thought.in_ranks = false;
        let Some(floor) = self.floor(walker.body.ground) else {
            thought.state = State::NoWay;
            return thought;
        };
        if walker.cell == NONE {
            thought.state = State::NoWay;
            return thought;
        }
        let at = flat(walker.at);
        let speed = walker.body.speed;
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
                    self.route(floor, walker, walker.spot, speed * 0.7, &mut thought);
                } else {
                    thought.state = State::Stands;
                    thought.left = 0.0;
                }
            }
            Goal::Go { to, within, yaw } => {
                let far = apart(flat(to), at);
                let level = (to[1] - walker.at[1]).abs() < walker.body.height.max(1.0);
                let there = walker.state == State::Stands && far <= within + 0.6;
                // Who has tried for a while is as near as he gets.
                let near = far <= within + ((walker.close - 1.5) * 0.4).clamp(0.0, 1.5);
                if level && (near || there || self.crowded(index, to)) {
                    thought.state = State::Stands;
                    thought.left = far;
                    thought.face = yaw;
                } else {
                    let pace = speed.min((far - within * 0.5).max(0.2) * 2.5);
                    self.route(floor, walker, to, pace, &mut thought);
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
                        self.route(floor, walker, point, top, &mut thought);
                    }
                } else {
                    thought.state = State::NoWay;
                }
            }
            Goal::Flee { from, distance } => {
                self.flee(floor, walker, from, distance, &mut thought);
            }
        }
        if self.every(walker) < 8 {
            self.go_round(floor, index, top, &mut thought);
        }
        thought
    }

    /// Whether the way ends at somebody who has arrived at the same point.
    fn crowded(&self, index: usize, to: [f32; 3]) -> bool {
        let walker = &self.walkers[index];
        let mut crowded = false;
        self.squares.around(flat(walker.at), 1.0, |who| {
            let other = &self.walkers[who as usize];
            let Goal::Go { to: theirs, .. } = other.goal else {
                return;
            };
            crowded |= who as usize != index
                && other.state == State::Stands
                && other.since > 0.4
                && apart(flat(theirs), flat(to)) < 0.5
                && apart(flat(other.at), flat(walker.at))
                    < other.body.radius + walker.body.radius + 0.12
                && apart(flat(other.at), flat(to)) < apart(flat(walker.at), flat(to));
        });
        crowded
    }

    /// The place behind a leader, its way, and how fast it goes along. Where
    /// a wall is in the way the ranks draw in toward where the leader went.
    fn slot(
        &self,
        floor: &Floor,
        whom: u64,
        back: f32,
        right: f32,
    ) -> Option<([f32; 2], [f32; 2], f32)> {
        let leader = &self.walkers[self.find(whom).ok()?];
        let trail = leader.trail.as_ref()?;
        let (at, yaw) = (flat(leader.at), leader.yaw);
        let (middle, way) = trail.place(at, yaw, back, 0.0);
        let mut point = trail.place(at, yaw, back, right).0;
        let ground = &floor.ground;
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

    /// Wants to go along the way to a point.
    fn route(
        &self,
        floor: &Floor,
        walker: &Walker,
        to: [f32; 3],
        speed: f32,
        thought: &mut Thought,
    ) {
        let (ground, passages) = (&*floor.ground, &floor.passages);
        let at = flat(walker.at);
        thought.state = State::Walks;
        let Some(goal) = ground.nearest(to, 2.0, 2.0) else {
            thought.state = State::NoWay;
            return;
        };
        if !ground.joined(walker.cell, goal) {
            thought.state = State::NoWay;
            return;
        }
        let end = ground.within(goal, flat(to));
        let far = apart(at, end);
        // Straight there, if nothing is in the way.
        let mut door = Door::none(walker.cell);
        let straight = far < 40.0
            && ground.line(walker.cell, at, end, |cell| {
                door.meet(ground, passages, cell, at);
                !(ground.cost(cell) > 1.0
                    || passages
                        .of(cell)
                        .is_some_and(|passage| passages.dear(passage)))
            }) == Some(goal);
        if straight {
            thought.left = far;
            thought.field = NONE;
            if let Some((way, _)) = unit([end[0] - at[0], end[1] - at[1]]) {
                thought.ahead = way;
            }
        } else {
            let fits = |shared: &&Shared| {
                let middle = flat(ground.middle(shared.goal));
                shared.ground == floor.id
                    && ground.joined(shared.goal, goal)
                    && apart(middle, end) <= (far * 0.2).max(ground.size() * 0.75)
            };
            let own = self.field(thought.field);
            let shared = match own.filter(fits).or_else(|| self.fields.iter().find(fits)) {
                Some(shared) => shared,
                None => {
                    thought.ask = Ask::Field(goal);
                    match own.filter(|shared| shared.ground == floor.id) {
                        Some(shared) => shared,
                        None => {
                            // On as before until there is one.
                            thought.wanted = walker.wanted;
                            return;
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
                return;
            };
            if left.is_infinite() {
                thought.state = State::NoWay;
                return;
            }
            thought.left = left;
            door = self.descend(floor, walker, &shared.field, thought);
        }
        thought.wanted = [thought.ahead[0] * speed, thought.ahead[1] * speed];
        self.pass(floor, walker, door, speed, thought);
    }

    fn field(&self, id: u32) -> Option<&Shared> {
        let index = self.fields.binary_search_by_key(&id, |shared| shared.id);
        index.ok().map(|index| &self.fields[index])
    }

    /// Finds the way down a field: toward the furthest point of the next
    /// stretch that is in sight.
    fn descend(
        &self,
        floor: &Floor,
        walker: &Walker,
        field: &Field,
        thought: &mut Thought,
    ) -> Door {
        const STRETCH: usize = 20;
        let (ground, passages) = (&*floor.ground, &floor.passages);
        let at = flat(walker.at);
        let mut door = Door::none(walker.cell);
        let mut cells = [NONE; STRETCH];
        let (mut count, mut cell) = (0, walker.cell);
        while count < STRETCH {
            let Some(next) = field.down(cell, ground, passages) else {
                break;
            };
            door.meet(ground, passages, next, at);
            cells[count] = next;
            count += 1;
            cell = next;
        }
        let mut look = count;
        while look > 0 {
            let to = flat(ground.middle(cells[look - 1]));
            let seen = look == 1
                || ground
                    .line(walker.cell, at, to, |cell| {
                        ground.cost(cell) <= ground.cost(walker.cell).max(1.0)
                    })
                    .is_some();
            let way = unit([to[0] - at[0], to[1] - at[1]]).filter(|_| seen);
            if let Some((way, _)) = way {
                thought.ahead = way;
                break;
            }
            look = if look > 3 { look * 2 / 3 } else { look - 1 };
        }
        if count == 0 {
            thought.ahead = [0.0; 2];
        }
        door
    }

    /// Asks for its turn at a narrow place and keeps out of the way until
    /// then.
    fn pass(&self, floor: &Floor, walker: &Walker, door: Door, speed: f32, thought: &mut Thought) {
        let passages = &floor.passages;
        let at = flat(walker.at);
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
        if door.far > ASKS.max(2.0 + QUEUE_GROWS * queue.sqrt()) {
            return;
        }
        thought.pass = Some((passage, side));
        thought.far = door.far;
        if passages.lets(passage, side) || walker.pass == thought.pass && walker.enters(passages) {
            return;
        }
        thought.state = State::Waits;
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
        self.squares.around(at, 1.5, |who| {
            let other = &self.walkers[who as usize];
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
        floor: &Floor,
        walker: &Walker,
        from: Danger,
        distance: f32,
        thought: &mut Thought,
    ) {
        let ground = &*floor.ground;
        let at = flat(walker.at);
        let (danger, key) = match from {
            Danger::One(id) => match self.find(id) {
                Ok(index) => (self.walkers[index].at, Some(Key::One(id))),
                Err(_) => {
                    thought.state = State::Stands;
                    return;
                }
            },
            Danger::At(point) => (point, None),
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
        let speed = walker.body.speed;
        let straight = |thought: &mut Thought| {
            let way = unit([at[0] - danger[0], at[1] - danger[2]]);
            thought.ahead = way.map_or(walker.ahead, |way| way.0);
        };
        let Some(cell) = ground.nearest(danger, 3.0, 3.0) else {
            straight(thought);
            thought.wanted = thought.ahead.map(|along| along * speed);
            return;
        };
        let key = key.unwrap_or(Key::Cell(cell));
        let reach = distance + 2.0;
        let escape = self.escapes.iter().find(|escape| {
            escape.ground == floor.id && escape.key == key && escape.reach >= reach * 0.99
        });
        let moved = escape.is_none_or(|escape| {
            apart(flat(ground.middle(escape.from)), flat(ground.middle(cell))) > 1.0
        });
        if moved {
            thought.ask = Ask::Flight(key, cell, reach);
        }
        let mut door = Door::none(walker.cell);
        match escape {
            Some(escape) if escape.flight.danger(walker.cell).is_finite() => {
                let danger = escape.flight.danger(walker.cell);
                if danger >= safe {
                    thought.state = State::Stands;
                    thought.left = 0.0;
                    return;
                }
                thought.left = safe - danger;
                door = self.descend(floor, walker, escape.flight.away(), thought);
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
    fn go_round(&self, floor: &Floor, index: usize, top: f32, thought: &mut Thought) {
        let walker = &self.walkers[index];
        let at = flat(walker.at);
        let still = thought.wanted == [0.0; 2];
        let mut near = [(f32::INFINITY, 0u32); HEEDED];
        self.squares.around(at, SIGHT, |who| {
            let other = &self.walkers[who as usize];
            if who as usize == index
                || (other.at[1] - walker.at[1]).abs() > walker.body.height.max(1.0)
            {
                return;
            }
            let gap = apart(at, flat(other.at)) - other.body.radius;
            if gap < SIGHT && gap < near[HEEDED - 1].0 {
                let place = near.partition_point(|have| (have.0, have.1) < (gap, who));
                near[place..].rotate_right(1);
                near[place] = (gap, who);
            }
        });
        let mut heeded = [Near::default(); HEEDED];
        let mut count = 0;
        let me = walker.body.radius * (1.0 - SIDEWAYS * walker.slim);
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
            // Who stands steps aside for one who cannot get by.
            if still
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
            let away = [other.at[0] - at[0], other.at[2] - at[1]];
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
            let touch = me + other.body.radius * (1.0 - SIDEWAYS * other.slim);
            let room = touch + walker.body.room * (1.0 - walker.slim);
            heeded[count] = Near {
                away,
                velocity: other.velocity,
                reach: room.min((far - 0.03).max(touch)),
                share,
            };
            count += 1;
        }
        if aside != [0.0; 2] {
            thought.wanted = at_most(aside.map(|along| along * 1.5), walker.body.speed * 0.6);
            return;
        }
        if count == 0 {
            return;
        }
        let ground = &floor.ground;
        let ahead = thought.ahead;
        thought.wanted = steer::choose(
            thought.wanted,
            walker.velocity,
            top.max(0.5),
            &heeded[..count],
            |heading| {
                // The way itself is clear as far as it was looked along.
                if dot(heading, ahead) > 0.95 {
                    f32::INFINITY
                } else {
                    ground.wall(walker.cell, heading)
                }
            },
        );
    }

    /// Makes and grows the fields that were asked for.
    fn grow(&mut self, thoughts: &[Thought], threads: &dyn Threads) {
        let clock = self.clock;
        for (walker, thought) in self.walkers.iter().zip(thoughts) {
            let ground = walker.body.ground;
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
                    let had = self
                        .fields
                        .iter_mut()
                        .find(|shared| shared.ground == ground && shared.goal == goal);
                    if let Some(shared) = had {
                        shared.wanted.push(walker.cell);
                        shared.used = clock;
                        continue;
                    }
                    let Some(floor) = self.floors.iter().find(|floor| floor.id == ground) else {
                        continue;
                    };
                    let id = self.next_field;
                    self.next_field += 1;
                    self.fields.push(Shared {
                        id,
                        ground,
                        goal,
                        field: Field::new(&floor.ground, &[(goal, 0.0)], false),
                        next: None,
                        stale: false,
                        used: clock,
                        wanted: vec![walker.cell],
                    });
                }
                Ask::Flight(key, from, reach) => {
                    let had = self
                        .escapes
                        .iter_mut()
                        .find(|escape| escape.ground == ground && escape.key == key);
                    if let Some(escape) = had {
                        escape.used = clock;
                        if escape.from == from && escape.reach >= reach {
                            continue;
                        }
                        let reach = escape.reach.max(reach);
                        if let Some(floor) = self.floors.iter().find(|floor| floor.id == ground) {
                            escape.flight =
                                Flight::new(&floor.ground, &floor.passages, from, reach);
                            escape.from = from;
                            escape.reach = reach;
                        }
                    } else if let Some(floor) = self.floors.iter().find(|floor| floor.id == ground)
                    {
                        self.escapes.push(Escape {
                            key,
                            ground,
                            from,
                            reach,
                            flight: Flight::new(&floor.ground, &floor.passages, from, reach),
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
        // The longest waiting first, a few each step.
        let floors = &self.floors;
        let mut growing: Vec<(&mut Shared, usize)> = self
            .fields
            .iter_mut()
            .filter(|shared| !shared.wanted.is_empty() || shared.stale)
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
            let (ground, passages) = (&*floor.ground, &floor.passages);
            if shared.stale {
                let reach = shared.field.reach(ground);
                let goal = shared.goal;
                let next = shared
                    .next
                    .get_or_insert_with(|| Field::new(ground, &[(goal, 0.0)], false));
                *over += next.grow(ground, passages, &[], reach, GROWTH);
                if next.reach(ground) >= reach || next.done() {
                    shared.field = shared.next.take().expect("just grown");
                    shared.stale = false;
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
                radius: walker.body.radius * (1.0 - SIDEWAYS * walker.slim),
                weight: walker.body.weight.max(1e-3),
                fixed: walker.body.mover != Mover::Crowd || walker.cell == NONE,
                alone: self.every(walker) == 8,
            };
            if stand.fixed {
                return;
            }
            let change = at_most(
                [
                    walker.wanted[0] - walker.velocity[0],
                    walker.wanted[1] - walker.velocity[1],
                ],
                GAINS * dt,
            );
            let to =
                [0, 1].map(|axis| stand.at[axis] + (walker.velocity[axis] + change[axis]) * dt);
            if to == stand.at {
                return;
            }
            if let Some(floor) = self.floor(walker.body.ground) {
                (stand.cell, stand.at) = floor.ground.go(stand.cell, stand.at, to);
            }
        });
        // Who may touch whom while they are parted.
        self.squares.sort(stands.iter().map(|stand| stand.at));
        let mut touching = std::mem::take(&mut self.touching);
        touching.clear();
        touching.resize(stands.len(), [NONE; TOUCHING]);
        spread(threads, &mut touching, |index, touching| {
            let stand = &stands[index];
            if stand.fixed || stand.alone {
                return;
            }
            let mut near = [(f32::INFINITY, NONE); TOUCHING];
            self.squares.around(stand.at, stand.radius + 1.0, |who| {
                let other = &stands[who as usize];
                let gap = apart(stand.at, other.at) - other.radius - stand.radius;
                if who as usize != index
                    && gap < 0.15
                    && !other.alone
                    && (other.y - stand.y).abs() < 1.5
                    && gap < near[TOUCHING - 1].0
                {
                    let place = near.partition_point(|have| (have.0, have.1) < (gap, who));
                    near[place..].rotate_right(1);
                    near[place] = (gap, who);
                }
            });
            *touching = near.map(|near| near.1);
        });
        let mut moved = std::mem::take(&mut self.moved);
        for _ in 0..4 {
            moved.clone_from(&stands);
            spread(threads, &mut moved, |index, stand| {
                let (mut push, mut count) = ([0.0; 2], 0.0f32);
                for who in touching[index].iter().take_while(|who| **who != NONE) {
                    let other = &stands[*who as usize];
                    let off = [stand.at[0] - other.at[0], stand.at[1] - other.at[1]];
                    let far = off[0].hypot(off[1]);
                    let deep = stand.radius + other.radius - far;
                    if deep <= 0.0 {
                        continue;
                    }
                    let (me, them) = (&self.walkers[index], &self.walkers[*who as usize]);
                    let share = if other.fixed || leader(me) == Some(them.id) {
                        1.0
                    } else if leader(them) == Some(me.id) {
                        // Nobody is driven on by those who follow.
                        0.0
                    } else {
                        other.weight / (stand.weight + other.weight)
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
                if let Some(floor) = self.floor(self.walkers[index].body.ground) {
                    (stand.cell, stand.at) = floor.ground.go(stand.cell, stand.at, to);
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
            if floor.passages.all.is_empty() {
                continue;
            }
            for passage in &mut floor.passages.all {
                passage.inside = [0; 2];
                passage.want = [0; 2];
            }
            for walker in &mut self.walkers {
                if walker.body.ground != floor.id
                    || walker.body.mover == Mover::Product
                    || matches!(walker.state, State::Stands | State::NoWay)
                {
                    continue;
                }
                let within = (walker.cell != NONE)
                    .then(|| floor.passages.of(walker.cell))
                    .flatten();
                let at = flat(walker.at);
                if let Some(passage) = within {
                    walker.leaves = Some((passage, at));
                    let side = walker.pass.map_or(0, |(_, side)| side);
                    walker.came = side;
                    floor.passages.all[passage as usize].inside[side as usize] += 1;
                    continue;
                }
                walker.leaves = walker.leaves.filter(|(_, from)| apart(*from, at) < PAST);
                let clears =
                    |(_, from): &(u32, [f32; 2])| apart(*from, at) < CLEARS && walker.held < 1.0;
                let leaves = walker.leaves.filter(clears).map(|(passage, _)| passage);
                if let Some(passage) = leaves {
                    floor.passages.all[passage as usize].inside[walker.came as usize] += 1;
                }
                // One narrow place may follow right on another.
                let wants = walker
                    .pass
                    .filter(|(passage, _)| !walker.inside && leaves != Some(*passage));
                if let Some((passage, side)) = wants {
                    let enters = walker.enters(&floor.passages);
                    let passage = &mut floor.passages.all[passage as usize];
                    if enters {
                        passage.inside[side as usize] += 1;
                    }
                    passage.want[side as usize] += 1;
                }
            }
            if floor.passages.turn(dt) {
                for shared in self
                    .fields
                    .iter_mut()
                    .filter(|shared| shared.ground == floor.id)
                {
                    shared.stale = true;
                    shared.next = None;
                }
            }
        }
    }
}

fn leader(walker: &Walker) -> Option<u64> {
    match walker.goal {
        Goal::Follow { whom, .. } => Some(whom),
        _ => None,
    }
}

/// The first narrow place on a way.
struct Door {
    before: u32,
    first: Option<(u32, u8)>,
    far: f32,
}

impl Door {
    fn none(cell: u32) -> Self {
        Self {
            before: cell,
            first: None,
            far: f32::INFINITY,
        }
    }

    fn meet(&mut self, ground: &Ground, passages: &Passages, cell: u32, at: [f32; 2]) {
        let passage = passages.of(cell).filter(|_| self.first.is_none());
        if let Some(passage) = passage {
            self.first = Some((passage, passages.side(passage, self.before, at)));
            self.far = apart(at, flat(ground.middle(cell)));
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
            in_ranks: walker.in_ranks,
            ask: Ask::Nothing,
        }
    }
}

impl Walker {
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
        self.in_ranks = thought.in_ranks;
        self.fresh = false;
    }

    /// Takes on where it came to.
    fn finish(&mut self, stand: &Stand, floors: &[Floor], dt: f32) {
        self.since += dt;
        let mut went = self.velocity;
        if !stand.fixed {
            went = [
                (stand.at[0] - self.at[0]) / dt,
                (stand.at[1] - self.at[2]) / dt,
            ];
            self.velocity = mix(self.velocity, went, (dt * 15.0).min(1.0));
            if self.wanted == [0.0; 2] && dot(self.velocity, self.velocity) < 1e-4 {
                self.velocity = [0.0; 2];
            }
            let ground = floors.iter().find(|floor| floor.id == self.body.ground);
            if let Some(floor) = ground {
                self.at = [
                    stand.at[0],
                    floor.ground.floor(stand.cell, stand.at),
                    stand.at[1],
                ];
            }
            self.cell = stand.cell;
        }
        if self.body.mover == Mover::Product {
            return;
        }
        let walks = self.state == State::Walks && self.left > 0.3;
        if self.state == State::Walks && self.left < 2.0 {
            self.close += dt;
        }
        if walks && dot(went, self.ahead) < 0.3 * self.body.speed {
            self.held += dt;
        } else {
            self.held = (self.held - dt * 2.0).max(0.0);
        }
        let slim = ((self.held - 0.6) / 0.8).clamp(0.0, 1.0);
        self.slim += (slim - self.slim).clamp(-dt * 0.7, dt * 2.0);
        if self.body.mover == Mover::Steered {
            return;
        }
        let going = self.velocity[0].hypot(self.velocity[1]);
        let to = if self.in_ranks || going < 0.25 {
            self.face
        } else {
            Some(self.velocity[0].atan2(-self.velocity[1]))
        };
        if let Some(to) = to {
            let whole = std::f32::consts::TAU;
            let turn = (to - self.yaw + whole * 0.5).rem_euclid(whole) - whole * 0.5;
            let most = 5.0 * dt;
            self.yaw = (self.yaw + (turn * (dt * 8.0).min(1.0)).clamp(-most, most) + whole * 0.5)
                .rem_euclid(whole)
                - whole * 0.5;
        }
    }
}
