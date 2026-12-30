//! Crowds (`engine.Crowd`, #12375). A crowd is with the product's calls while
//! one is open, and with its worker in between: as a call settles it goes there
//! to be stepped by the time the call admitted, and the next call takes it back,
//! waiting for what is left of the step. So nothing of it is ever behind by
//! more than an update, and what it does never depends on how fast a thread is.
//! As a call may wait for it, the worker runs as high as the update on Windows.
//! On a browser page, which has one thread, the call that settles steps it. One
//! that the product steps never goes anywhere: `Step` steps it in its call.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

use csharp_engine_abi::*;
use svc_crowd::{Alone, Body, Danger, Focus, Goal, Mover, Plan, State, Threads};

use crate::{
    composition::borrowed_slice,
    crowd_dangers::{Dangers, Worth},
    fire::RuntimeFireBridge,
    job::{self, WORKERS},
    operation_diagnostics::{serve, BorrowedResult},
    spatial::{CellCosts, CrowdCells, GroundMark, RuntimeSpatialBridge},
    voxel_place::RuntimeVoxelPlaceBridge,
    CsharpEngineServicesError,
};

/// Updates after which a changed grid is taken over, whenever its worker is
/// done: what a crowd does then does not depend on the machine.
const TAKES_OVER: u64 = 6;
/// The same where dangers are looked at, which takes longer, and the updates
/// from one look at them to the next.
const LOOKS_OVER: u64 = 12;
/// The longest a call may step a crowd by.
const LONGEST: f64 = 0.25;
/// The longest single step; more time is taken in several.
const COARSEST: f32 = 1.0 / 30.0;
/// Fewer bodies are stepped on one thread: handing work out takes longer.
const MANY: usize = 150;
/// How many help the thread that steps it: more gain little.
const HELPERS: usize = 3;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_CROWD", message)
}

/// The calling thread with others that help it.
struct Helped;

impl Threads for Helped {
    fn each(&self, count: usize, work: &(dyn Fn(usize) + Sync)) {
        core_threads::each(HELPERS, count, work);
    }
}

/// The threads for so many bodies or cells.
fn threads_for(many: bool) -> &'static dyn Threads {
    if many {
        &Helped
    } else {
        &Alone
    }
}

/// A crowd on its way to be stepped by some seconds.
struct Job {
    crowd: Box<svc_crowd::Crowd>,
    seconds: f32,
    /// Grounds that take over before.
    grounds: Vec<(u64, Plan)>,
    dangers: Option<Arc<Dangers>>,
}

impl Job {
    fn run(self) -> Box<svc_crowd::Crowd> {
        let Self {
            mut crowd,
            seconds,
            grounds,
            dangers,
        } = self;
        for (id, plan) in grounds {
            crowd.set_ground(id, plan);
        }
        let threads = threads_for(crowd.len() >= MANY);
        if let Some(dangers) = dangers {
            let feel = |at: [f32; 3], tall: f32| dangers.feel(at, tall);
            crowd.feel(dangers.wades(), threads, &feel);
        }
        let steps = (seconds / COARSEST - 0.01).ceil().max(1.0);
        for _ in 0..steps as u32 {
            crowd.step(seconds / steps, threads);
        }
        crowd
    }

    fn timed(self) -> Away {
        let started = Instant::now();
        let crowd = self.run();
        (crowd, started.elapsed())
    }
}

type Away = (Box<svc_crowd::Crowd>, Duration);

/// Who steps a crowd.
enum Worker {
    Thread {
        to: mpsc::Sender<Job>,
        from: mpsc::Receiver<Away>,
    },
    /// The call that hands it over: the product steps it, or there is no
    /// thread to be had.
    Call(Option<Away>),
}

impl Worker {
    fn new(threads: bool) -> Result<Self, CsharpEngineServicesError> {
        if !threads {
            return Ok(Self::Call(None));
        }
        let (to, work) = mpsc::channel::<Job>();
        let (done, from) = mpsc::channel();
        std::thread::Builder::new()
            .name("rusty-crowd".to_owned())
            .spawn(move || {
                // The next update waits for the step.
                core_threads::run_above_normal();
                while let Ok(job) = work.recv() {
                    if done.send(job.timed()).is_err() {
                        return;
                    }
                }
            })
            .map_err(|error| refused(format!("the crowd's worker did not start: {error}")))?;
        Ok(Self::Thread { to, from })
    }

    fn hand_over(&mut self, job: Job) {
        match self {
            // A crowd whose worker stopped is refused in the next call.
            Self::Thread { to, .. } => drop(to.send(job)),
            Self::Call(stepped) => *stepped = Some(job.timed()),
        }
    }

    /// The crowd, how long its step took, and what of that a call paid for.
    fn take_back(&mut self) -> Option<(Box<svc_crowd::Crowd>, Duration, Duration)> {
        match self {
            Self::Thread { from, .. } => {
                let started = Instant::now();
                let (crowd, step) = from.recv().ok()?;
                Some((crowd, step, started.elapsed()))
            }
            Self::Call(stepped) => stepped.take().map(|(crowd, step)| (crowd, step, step)),
        }
    }
}

/// What a crowd is to walk on, before a worker makes it.
struct Making {
    from: From,
    costs: Arc<CellCosts>,
    had_areas: Vec<svc_crowd::Area>,
    had_base: Option<Vec<f32>>,
    had_dangers: Option<svc_crowd::DangerCosts>,
    had_water_closed: Vec<u32>,
    corner: [f64; 3],
    dangers: Option<Arc<Dangers>>,
}

struct Made {
    /// None where all is as it was.
    plan: Option<Plan>,
    /// Cells the dangers make dearer, and the time it took to find them.
    dearer: u32,
    took: Duration,
}

impl Making {
    fn make(self) -> Made {
        let Self {
            from,
            costs,
            had_areas,
            had_base,
            had_dangers,
            had_water_closed,
            corner,
            dangers,
        } = self;
        let (ground, new) = match from {
            From::Cells(cells) => (Arc::new(cells.ground()), true),
            From::Ground(ground) => (ground, false),
        };
        let origin = corner.map(|along| along as f32);
        let ground = if ground.origin() == origin {
            ground
        } else {
            let mut ground = Arc::unwrap_or_clone(ground);
            ground.set_origin(origin);
            Arc::new(ground)
        };
        let base = costs.base_price(&ground);
        let areas = costs.crowd_areas(&ground);
        let started = Instant::now();
        let (cost, base, cell_dangers, dearer) = if areas.is_empty() {
            let mut cost = base;
            let mut dearer = 0;
            if let Some(dangers) = &dangers {
                (cost, dearer) = dangers.price(&ground, cost, threads_for(true));
            }
            (cost, None, None, dearer)
        } else {
            let mut cost = base.clone();
            for area in &areas {
                for &cell in &area.cells {
                    let slot = &mut cost[cell as usize];
                    *slot = slot.max(area.cost);
                }
            }
            let (cell_dangers, dearer) = if let Some(dangers) = &dangers {
                let sampled = dangers.sample(&ground, &base, threads_for(true));
                let dearer = sampled.apply(&mut cost, |cell| {
                    let was = ground.cost(cell);
                    let was_flooded = if had_dangers.is_some() {
                        had_water_closed.binary_search(&cell).is_ok()
                    } else if had_areas.is_empty() {
                        was.is_infinite()
                    } else {
                        false
                    };
                    (was, was_flooded)
                });
                ((!sampled.cells.is_empty()).then_some(sampled), dearer)
            } else {
                (None, 0)
            };
            (cost, Some(base), cell_dangers, dearer)
        };
        let took = started.elapsed();
        let shut = costs.shut(&ground);
        let same = ground.has(&cost, &shut)
            && had_areas == areas
            && had_base.as_deref() == base.as_deref()
            && had_dangers == cell_dangers;
        let plan = if new {
            let mut ground = Arc::unwrap_or_clone(ground);
            if !ground.has(&cost, &shut) {
                ground.set_costs(cost, shut);
            }
            let mut plan = Plan::new(ground);
            if let Some(base) = base {
                plan = plan.with_areas(base, areas);
            }
            if let Some(cell_dangers) = cell_dangers {
                plan = plan.with_dangers(cell_dangers);
            }
            Some(plan)
        } else if !same {
            let mut plan = Plan::with_costs(Arc::unwrap_or_clone(ground), cost, shut);
            if let Some(base) = base {
                plan = plan.with_areas(base, areas);
            }
            if let Some(cell_dangers) = cell_dangers {
                plan = plan.with_dangers(cell_dangers);
            }
            Some(plan)
        } else {
            None
        };
        Made { plan, dearer, took }
    }
}

/// What stands on a crowd's grids.
struct Standing<'a> {
    spatial: &'a RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
}

impl svc_crowd::Collision for Standing<'_> {
    fn side(&mut self, ground: u64, at: [f32; 3], reach: f32, ignored: &[u64]) -> svc_crowd::Side {
        self.spatial
            .crowd_side(self.session, ground, at, reach, ignored)
    }

    fn faces(
        &mut self,
        ground: u64,
        cell: [i32; 3],
        open: &[[i32; 3]],
        faces: &mut Vec<svc_crowd::Face>,
    ) -> [f32; 2] {
        self.spatial
            .crowd_faces(self.session, ground, cell, open, faces)
    }
}

/// What a ground is made from: new cells, or those there with other costs.
enum From {
    Cells(CrowdCells),
    Ground(Arc<svc_crowd::Ground>),
}

/// A grid being made into a ground.
struct Coming {
    worker: job::Job<Made>,
    due: u64,
    /// How the origin moved since it was begun.
    shift: [f32; 3],
}

struct Known {
    mark: GroundMark,
    costs: Arc<CellCosts>,
    /// The dangers that are in it, or are coming.
    dangers: Option<Arc<Dangers>>,
    /// The update they were looked at in.
    looked: u64,
    dearer: u32,
    coming: Option<Coming>,
}

/// What a crowd was told to keep away from.
struct Heeds {
    places: Vec<u64>,
    fires: Vec<u64>,
    worth: Worth,
}

impl Heeds {
    fn now(&self, places: &RuntimeVoxelPlaceBridge, fires: &RuntimeFireBridge) -> Dangers {
        Dangers {
            worth: self.worth,
            // What is gone is no danger.
            places: (self.places.iter())
                .filter_map(|place| places.at(*place))
                .collect(),
            fires: (self.fires.iter())
                .filter_map(|fire| fires.blaze(*fire))
                .collect(),
        }
    }
}

/// What crowds walk on and keep away from.
#[derive(Clone, Copy)]
struct Around<'a> {
    spatial: &'a RuntimeSpatialBridge,
    places: &'a RuntimeVoxelPlaceBridge,
    fires: &'a RuntimeFireBridge,
}

struct Walkers {
    session: NativeSpatialSessionHandle,
    stepping: NativeCrowdStepping,
    /// Away with the worker between calls.
    crowd: Option<Box<svc_crowd::Crowd>>,
    worker: Worker,
    grids: BTreeMap<u64, Known>,
    heeds: Option<Heeds>,
    /// The session's origin that positions are measured from.
    origin: Option<[i64; 3]>,
    updates: u64,
    step: Duration,
    /// What the last update waited for, and what this one did so far.
    waited: Duration,
    waits: Duration,
    looked: Duration,
}

impl Walkers {
    fn here(&mut self) -> Result<&mut svc_crowd::Crowd, CsharpEngineServicesError> {
        self.crowd
            .as_deref_mut()
            .ok_or_else(|| refused("the crowd's worker stopped"))
    }

    /// Takes the crowd back from its worker.
    fn take(&mut self) {
        if self.crowd.is_none() {
            let mut waited = std::mem::take(&mut self.waits);
            if let Some((crowd, step, paid)) = self.worker.take_back() {
                self.crowd = Some(crowd);
                self.step = step;
                waited += paid;
            }
            self.waited = waited;
        }
    }

    /// Gives it the grids that changed and has it stepped by some seconds.
    fn set_off(&mut self, around: Around, seconds: f32) {
        let heeds = self.heeds.as_ref();
        let dangers = heeds.map(|heeds| Arc::new(heeds.now(around.places, around.fires)));
        let grounds = self.follow_grids(around.spatial, &dangers);
        if let Some(crowd) = self.crowd.take() {
            self.worker.hand_over(Job {
                crowd,
                seconds,
                grounds,
                dangers,
            });
        }
    }

    /// Measures positions from where the session does now.
    fn follow_origin(&mut self, origin: Option<[i64; 3]>) {
        let Some(now) = origin else { return };
        let Some(was) = self.origin.replace(now).filter(|was| *was != now) else {
            return;
        };
        let by = [0, 1, 2].map(|axis| was[axis].saturating_sub(now[axis]) as f32);
        for coming in self
            .grids
            .values_mut()
            .filter_map(|grid| grid.coming.as_mut())
        {
            coming.shift = [0, 1, 2].map(|axis| coming.shift[axis] + by[axis]);
        }
        if let Some(crowd) = &mut self.crowd {
            crowd.shift(by);
        }
    }

    /// Takes in the grids its bodies walk on where they or the dangers on them
    /// changed. Gives those that take over now.
    fn follow_grids(
        &mut self,
        spatial: &RuntimeSpatialBridge,
        dangers: &Option<Arc<Dangers>>,
    ) -> Vec<(u64, Plan)> {
        let mut grounds = Vec::new();
        let Some(crowd) = &mut self.crowd else {
            return grounds;
        };
        let mut changed = Vec::new();
        self.updates += 1;
        let mut settled = Vec::new();
        for (id, grid) in &mut self.grids {
            let due = |coming: &mut Coming| self.updates >= coming.due;
            let Some(coming) = grid.coming.take_if(due) else {
                continue;
            };
            settled.push(*id);
            let started = Instant::now();
            let made = coming.worker.join();
            self.waits += started.elapsed();
            let Ok(Made { plan, dearer, took }) = made else {
                continue;
            };
            grid.dearer = dearer;
            self.looked = took;
            if let Some(mut plan) = plan {
                if coming.shift != [0.0; 3] {
                    plan.shift(coming.shift);
                }
                grounds.push((*id, plan));
            }
        }
        let ids: Vec<u64> = crowd.grounds().collect();
        self.grids.retain(|id, _| ids.contains(id));
        for id in ids {
            let Some((mark, corner)) = spatial.crowd_mark(self.session, id) else {
                if self.grids.remove(&id).is_some() {
                    crowd.remove_ground(id);
                    grounds.retain(|(of, _)| *of != id);
                }
                continue;
            };
            let known = self.grids.get(&id);
            let had = known.is_some();
            if let Some(known) = known {
                // What takes over now is what the next is made from.
                if known.coming.is_some() || settled.contains(&id) {
                    continue;
                }
                let other = match (&known.dangers, dangers) {
                    (Some(was), Some(now)) => !was.same(now),
                    (was, now) => was.is_some() != now.is_some(),
                };
                let looks = other && self.updates >= known.looked + LOOKS_OVER;
                if known.mark == mark && !looks {
                    continue;
                }
            }
            if known.is_some_and(|known| known.mark != mark) {
                changed.push(id);
            }
            let costs = match known.filter(|known| known.mark == mark) {
                Some(known) => known.costs.clone(),
                None => Arc::new(spatial.crowd_costs(self.session, id)),
            };
            let same = known.is_some_and(|known| known.mark.same_cells(&mark));
            let from = if let Some(ground) = crowd.ground(id).filter(|_| same) {
                From::Ground(ground.clone())
            } else if let Some(cells) = spatial.crowd_cells(self.session, id) {
                From::Cells(cells)
            } else {
                continue;
            };
            let had_areas = if same {
                crowd.areas(id).to_vec()
            } else {
                Vec::new()
            };
            let had_base = if same {
                crowd.base_cost(id).map(<[f32]>::to_vec)
            } else {
                None
            };
            let had_dangers = if same {
                crowd.dangers(id).cloned()
            } else {
                None
            };
            let had_water_closed = if same {
                crowd.water_closed(id).to_vec()
            } else {
                Vec::new()
            };
            // The first is taken in at once: nobody walks without it. What is
            // dangerous there comes after.
            let dangers = dangers.clone().filter(|_| had);
            let making = Making {
                from,
                costs: costs.clone(),
                had_areas,
                had_base,
                had_dangers,
                had_water_closed,
                corner,
                dangers: dangers.clone(),
            };
            let takes = if dangers.is_some() {
                LOOKS_OVER
            } else {
                TAKES_OVER
            };
            let coming = if had {
                let started = Instant::now();
                let worker = job::Job::start("rusty-crowd-ground", move || making.make());
                self.waits += started.elapsed();
                worker.ok().map(|worker| Coming {
                    worker,
                    due: self.updates + takes,
                    shift: [0.0; 3],
                })
            } else {
                if let Some(plan) = making.make().plan {
                    crowd.set_ground(id, plan);
                }
                None
            };
            let known = Known {
                mark,
                costs,
                dangers,
                looked: self.updates,
                dearer: known.map_or(0, |known| known.dearer),
                coming,
            };
            self.grids.insert(id, known);
        }
        // Its own thread does not have the walls.
        let mut standing = Standing {
            spatial,
            session: self.session,
        };
        crowd.mind_walls(&changed, &mut standing);
        grounds
    }

    fn readout(&mut self) -> Result<NativeCrowdReadout, CsharpEngineServicesError> {
        let tally = self.here()?.tally();
        Ok(NativeCrowdReadout {
            bodies: tally.walkers,
            walking: tally.walking,
            waiting: tally.waiting,
            no_way: tally.no_way,
            leaping: tally.leaping,
            afloat: tally.afloat,
            thought: tally.thought,
            ways: tally.fields,
            ways_cells: tally.cells,
            narrow_places: tally.passages,
            grid_pending: self.grids.values().any(|grid| grid.coming.is_some()),
            step_microseconds: self.step.as_micros() as u64,
            waited_microseconds: self.waited.as_micros() as u64,
            danger_cells: self.grids.values().map(|grid| grid.dearer).sum(),
            danger_microseconds: self.looked.as_micros() as u64,
        })
    }
}

/// The bridges crowds read, for a step in the product's call.
#[derive(Clone, Copy)]
struct Siblings {
    spatial: *const RuntimeSpatialBridge,
    places: *const RuntimeVoxelPlaceBridge,
    fires: *const RuntimeFireBridge,
}

pub(crate) struct RuntimeCrowdBridge {
    spatial: crate::spatial::SpatialCollisionSource,
    siblings: Option<Siblings>,
    crowds: BTreeMap<u64, Walkers>,
    next: u64,
    /// Simulated seconds this call admitted.
    admitted: f64,
    borrowed: BorrowedResult,
}

fn array(vector: NativeVec3) -> [f32; 3] {
    [vector.x, vector.y, vector.z]
}

fn vector([x, y, z]: [f32; 3]) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

impl RuntimeCrowdBridge {
    pub(crate) fn new(spatial: crate::spatial::SpatialCollisionSource) -> Self {
        Self {
            spatial,
            siblings: None,
            crowds: BTreeMap::new(),
            next: 1,
            admitted: 0.0,
            borrowed: BorrowedResult::default(),
        }
    }

    pub(crate) fn bind_ground(
        &mut self,
        spatial: &RuntimeSpatialBridge,
        places: &RuntimeVoxelPlaceBridge,
        fires: &RuntimeFireBridge,
    ) {
        // The composition owns all of them for the generation and binds them
        // for the length of each synchronous call.
        self.siblings = Some(Siblings {
            spatial,
            places,
            fires,
        });
    }

    /// A call begins: it admits `update`'s steps, and has the crowds.
    pub(crate) fn begin_call(&mut self, update: Option<NativeProductUpdateFacts>) {
        self.admitted = update.map_or(0.0, |facts| {
            facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
        });
        for crowd in self.crowds.values_mut() {
            crowd.take();
        }
    }

    /// As a call settles: gives crowds the grids that changed and has them
    /// stepped by the time it admitted.
    pub(crate) fn settle(
        &mut self,
        spatial: &RuntimeSpatialBridge,
        places: &RuntimeVoxelPlaceBridge,
        fires: &RuntimeFireBridge,
    ) {
        let seconds = std::mem::take(&mut self.admitted).min(LONGEST) as f32;
        if seconds <= 0.0 {
            return;
        }
        let around = Around {
            spatial,
            places,
            fires,
        };
        let crowds = self.crowds.values_mut();
        for crowd in crowds.filter(|crowd| crowd.stepping == NativeCrowdStepping::Updates) {
            let origin = self.spatial.world_origin(crowd.session);
            crowd.follow_origin(origin.map(|origin| origin.cell()));
            crowd.set_off(around, seconds);
        }
    }

    fn step(&mut self, request: &NativeCrowdStepRequest) -> Result<(), CsharpEngineServicesError> {
        let siblings = self.siblings;
        let crowd = self.crowd(request.crowd)?;
        if crowd.stepping != NativeCrowdStepping::Product {
            return Err(refused(
                "this crowd is stepped by the updates; make it with CrowdStepping.Product to step it",
            ));
        }
        if !(request.seconds > 0.0 && request.seconds.is_finite()) {
            return Err(refused(format!(
                "a crowd is stepped by some seconds above 0, not {}",
                request.seconds
            )));
        }
        let siblings = siblings.ok_or_else(|| refused("a crowd is stepped in a product's call"))?;
        // SAFETY: bind_ground points at the sibling owners, which outlive this
        // synchronous call, and nothing else uses them during it.
        let around = unsafe {
            Around {
                spatial: &*siblings.spatial,
                places: &*siblings.places,
                fires: &*siblings.fires,
            }
        };
        crowd.set_off(around, request.seconds);
        crowd.take();
        Ok(())
    }

    fn crowd(
        &mut self,
        handle: NativeCrowdHandle,
    ) -> Result<&mut Walkers, CsharpEngineServicesError> {
        let crowd = self
            .crowds
            .get_mut(&handle.value)
            .ok_or_else(|| refused("the crowd does not live"))?;
        let origin = self.spatial.world_origin(crowd.session);
        crowd.follow_origin(origin.map(|origin| origin.cell()));
        Ok(crowd)
    }

    fn create(
        &mut self,
        request: &NativeCrowdCreateRequest,
    ) -> Result<NativeCrowdHandle, CsharpEngineServicesError> {
        self.spatial.scene(request.session)?;
        let value = self.next;
        self.next += 1;
        let crowd = Walkers {
            session: request.session,
            stepping: request.stepping,
            crowd: Some(Box::default()),
            worker: Worker::new(WORKERS && request.stepping == NativeCrowdStepping::Updates)?,
            grids: BTreeMap::new(),
            heeds: None,
            origin: None,
            updates: 0,
            step: Duration::ZERO,
            waited: Duration::ZERO,
            waits: Duration::ZERO,
            looked: Duration::ZERO,
        };
        self.crowds.insert(value, crowd);
        Ok(NativeCrowdHandle { value })
    }

    fn destroy(&mut self, handle: NativeCrowdHandle) -> Result<(), CsharpEngineServicesError> {
        self.crowds.remove(&handle.value);
        Ok(())
    }

    fn set_bodies(
        &mut self,
        request: &NativeCrowdBodiesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let bodies = unsafe { borrowed_slice(request.bodies, request.bodies_len, "crowd bodies")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed bodies")? };
        let crowd = self.crowd(request.crowd)?.here()?;
        for id in removed {
            crowd.remove(*id);
        }
        for body in bodies {
            let facts = Body {
                radius: body.radius,
                length: body.length,
                height: body.height,
                speed: body.speed,
                weight: body.weight,
                room: body.room,
                narrows: match body.narrows > 0.0 {
                    true => body.narrows.min(1.0),
                    false => Body::default().narrows,
                },
                acceleration: match body.acceleration > 0.0 {
                    true => body.acceleration,
                    false => Body::default().acceleration,
                },
                ground: body.grid_id,
                leaps: body.leaps,
                mover: match body.mover {
                    NativeCrowdMover::Crowd => Mover::Crowd,
                    NativeCrowdMover::Steered => Mover::Steered,
                    NativeCrowdMover::Product => Mover::Product,
                },
            };
            crowd.set(body.id, facts, array(body.position), body.yaw_radians);
        }
        Ok(())
    }

    fn set_goals(
        &mut self,
        request: &NativeCrowdGoalsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let goals = unsafe { borrowed_slice(request.goals, request.goals_len, "crowd goals")? };
        let crowd = self.crowd(request.crowd)?.here()?;
        for goal in goals {
            let set = match goal.aim {
                NativeCrowdAim::Stand => Goal::Stand,
                NativeCrowdAim::Go => Goal::Go {
                    to: array(goal.point),
                    within: goal.distance,
                    yaw: goal.faces.then_some(goal.yaw_radians),
                    whom: (goal.whom != 0).then_some(goal.whom),
                    at_full_speed: goal.at_full_speed,
                },
                NativeCrowdAim::Follow => Goal::Follow {
                    whom: goal.whom,
                    back: goal.distance,
                    right: goal.right,
                },
                NativeCrowdAim::Flee => Goal::Flee {
                    from: if goal.whom == 0 {
                        Danger::At(array(goal.point))
                    } else {
                        Danger::One(goal.whom)
                    },
                    distance: goal.distance,
                },
                NativeCrowdAim::Nearest => Goal::Nearest {
                    of: goal.whom,
                    within: goal.distance,
                },
            };
            crowd.set_goal(goal.id, set);
        }
        Ok(())
    }

    fn place(
        &mut self,
        request: &NativeCrowdPlacesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let places = unsafe { borrowed_slice(request.places, request.places_len, "crowd places")? };
        let crowd = self.crowd(request.crowd)?.here()?;
        for place in places {
            let velocity = [place.velocity.x, place.velocity.z];
            crowd.place(place.id, array(place.position), velocity, place.yaw_radians);
        }
        Ok(())
    }

    fn set_focus(
        &mut self,
        request: &NativeCrowdFocusRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "crowd focus points")? };
        self.crowd(request.crowd)?.here()?.set_focus(Focus {
            points: points.iter().copied().map(array).collect(),
            near: request.near,
            far: request.far,
        });
        Ok(())
    }

    fn set_dangers(
        &mut self,
        request: &NativeCrowdDangersRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let places =
            unsafe { borrowed_slice(request.places, request.places_len, "crowd voxel places")? };
        let fires = unsafe { borrowed_slice(request.fires, request.fires_len, "crowd fires")? };
        self.crowd(request.crowd)?.heeds = Some(Heeds {
            places: places.iter().map(|place| place.value).collect(),
            fires: fires.iter().map(|fire| fire.value).collect(),
            worth: Worth::of(request),
        });
        Ok(())
    }

    fn set_points(
        &mut self,
        request: &NativeCrowdPointsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let points = unsafe { borrowed_slice(request.points, request.points_len, "crowd points")? };
        let points = points.iter().copied().map(array).collect();
        let crowd = self.crowd(request.crowd)?.here()?;
        crowd.set_points(request.id, points);
        Ok(())
    }

    fn set_ignored_areas(
        &mut self,
        request: &NativeCrowdIgnoredAreasRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let areas = unsafe {
            borrowed_slice(
                request.areas,
                request.areas_len,
                "crowd ignored navigation areas",
            )?
        };
        let crowd = self.crowd(request.crowd)?.here()?;
        crowd.set_ignored_areas(request.id, areas);
        Ok(())
    }

    fn read_walkers(
        &mut self,
        crowd: NativeCrowdHandle,
    ) -> Result<NativeCrowdWalkersResult, CsharpEngineServicesError> {
        let walkers: Vec<_> = (self.crowd(crowd)?.here()?.read())
            .map(|walker| NativeCrowdWalker {
                id: walker.id,
                position: vector(walker.at),
                velocity: vector([walker.velocity[0], walker.rise, walker.velocity[1]]),
                yaw_radians: walker.yaw,
                state: match walker.state {
                    State::Stands => NativeCrowdState::Stands,
                    State::Walks => NativeCrowdState::Walks,
                    State::Waits => NativeCrowdState::Waits,
                    State::NoWay => NativeCrowdState::NoWay,
                    State::Leaps => NativeCrowdState::Leaps,
                    State::Afloat => NativeCrowdState::Afloat,
                },
                held_seconds: walker.held,
                distance_left: walker.left,
                sideways: walker.sideways,
                smoke: walker.feels.smoke,
                glare: walker.feels.glare,
                water_depth: walker.feels.water,
            })
            .collect();
        let result = NativeCrowdWalkersResult {
            walkers: walkers.as_ptr(),
            walkers_len: walkers.len(),
        };
        self.borrowed.hold(walkers);
        Ok(result)
    }
}

pub(crate) fn api(bridge: &mut RuntimeCrowdBridge) -> NativeCrowdApi {
    NativeCrowdApi {
        context: (bridge as *mut RuntimeCrowdBridge).cast(),
        create,
        destroy,
        set_bodies,
        set_goals,
        place,
        set_focus,
        set_dangers,
        set_points,
        set_ignored_areas,
        step,
        read_walkers,
        read,
    }
}

unsafe extern "C" fn create(
    context: *mut c_void,
    request: *const NativeCrowdCreateRequest,
    result: *mut NativeCrowdHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeCrowdBridge| {
        bridge.create(&*request)
    })
}

unsafe extern "C" fn destroy(
    context: *mut c_void,
    crowd: NativeCrowdHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeCrowdBridge| bridge.destroy(crowd),
    )
}

/// A call that takes a request and gives nothing back.
macro_rules! calls {
    ($($name:ident($request:ty);)*) => {$(
        unsafe extern "C" fn $name(
            context: *mut c_void,
            request: *const $request,
            error: *mut NativeOperationErrorReceipt,
        ) -> i32 {
            serve(context, &mut (), error, |bridge: &mut RuntimeCrowdBridge| {
                bridge.$name(&*request)
            })
        }
    )*};
}

calls! {
    set_bodies(NativeCrowdBodiesRequest);
    set_goals(NativeCrowdGoalsRequest);
    place(NativeCrowdPlacesRequest);
    set_focus(NativeCrowdFocusRequest);
    set_dangers(NativeCrowdDangersRequest);
    set_points(NativeCrowdPointsRequest);
    set_ignored_areas(NativeCrowdIgnoredAreasRequest);
    step(NativeCrowdStepRequest);
}

unsafe extern "C" fn read_walkers(
    context: *mut c_void,
    crowd: NativeCrowdHandle,
    result: *mut NativeCrowdWalkersResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeCrowdBridge| {
        bridge.read_walkers(crowd)
    })
}

unsafe extern "C" fn read(
    context: *mut c_void,
    crowd: NativeCrowdHandle,
    readout: *mut NativeCrowdReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeCrowdBridge| bridge.crowd(crowd)?.readout(),
    )
}

#[cfg(test)]
#[path = "crowd_tests.rs"]
mod tests;
