//! Crowds (`engine.Crowd`, #12375). A crowd is with the product's calls while
//! one is open, and with its worker in between: as a call settles it goes there
//! to be stepped by the time the call admitted, and the next call takes it back,
//! waiting for what is left of the step. So nothing of it is ever behind by
//! more than an update, and what it does never depends on how fast a thread is.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    sync::{mpsc, LazyLock},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use csharp_engine_abi::*;
use rayon::prelude::*;
use svc_crowd::{Alone, Body, Danger, Focus, Goal, Mover, Plan, State, Threads};

use crate::{
    composition::borrowed_slice,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::{CellCosts, CrowdCells, GroundMark, RuntimeSpatialBridge},
    CsharpEngineServicesError,
};

/// Updates after which a changed grid is taken over, whenever its worker is
/// done: what a crowd does then does not depend on the machine.
const TAKES_OVER: u64 = 6;
/// The longest a call may step a crowd by.
const LONGEST: f64 = 0.25;
/// The longest single step; more time is taken in several.
const COARSEST: f32 = 1.0 / 30.0;
/// Fewer bodies are stepped on one thread: handing work out takes longer.
const MANY: usize = 150;
/// The most threads that step a crowd.
const MOST_THREADS: usize = 4;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_CROWD", message)
}

/// Half of the machine's threads, up to [`MOST_THREADS`].
fn threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    (cores / 2).clamp(1, MOST_THREADS)
}

static POOL: LazyLock<Option<rayon::ThreadPool>> = LazyLock::new(|| {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads())
        .thread_name(|index| format!("crowd-{index}"))
        .start_handler(|_| crate::worker_priority::below_normal())
        .build()
        .ok()
});

struct Pool(&'static rayon::ThreadPool);

impl Threads for Pool {
    fn each(&self, count: usize, work: &(dyn Fn(usize) + Sync)) {
        self.0
            .install(|| (0..count).into_par_iter().with_max_len(1).for_each(work));
    }
}

type Away = (Box<svc_crowd::Crowd>, Duration);

/// The thread a crowd is stepped on.
struct Worker {
    to: mpsc::Sender<(Box<svc_crowd::Crowd>, f32)>,
    from: mpsc::Receiver<Away>,
}

impl Worker {
    fn spawn() -> Result<Self, CsharpEngineServicesError> {
        let (to, work) = mpsc::channel::<(Box<svc_crowd::Crowd>, f32)>();
        let (done, from) = mpsc::channel();
        std::thread::Builder::new()
            .name("rusty-crowd".to_owned())
            .spawn(move || {
                crate::worker_priority::below_normal();
                while let Ok((mut crowd, seconds)) = work.recv() {
                    let started = Instant::now();
                    let pool = (crowd.len() >= MANY && threads() > 1)
                        .then(|| POOL.as_ref())
                        .flatten();
                    let steps = (seconds / COARSEST - 0.01).ceil().max(1.0);
                    for _ in 0..steps as u32 {
                        match pool {
                            Some(pool) => crowd.step(seconds / steps, &Pool(pool)),
                            None => crowd.step(seconds / steps, &Alone),
                        }
                    }
                    if done.send((crowd, started.elapsed())).is_err() {
                        return;
                    }
                }
            })
            .map_err(|error| refused(format!("the crowd's worker did not start: {error}")))?;
        Ok(Self { to, from })
    }
}

/// A grid being made into a ground.
struct Coming {
    worker: JoinHandle<Plan>,
    due: u64,
    /// How the origin moved since it was begun.
    shift: [f32; 3],
}

struct Known {
    mark: GroundMark,
    coming: Option<Coming>,
}

struct Walkers {
    session: NativeSpatialSessionHandle,
    /// Away with the worker between calls.
    crowd: Option<Box<svc_crowd::Crowd>>,
    worker: Worker,
    grids: BTreeMap<u64, Known>,
    /// The session's origin that positions are measured from.
    origin: Option<[i64; 3]>,
    updates: u64,
    step: Duration,
    waited: Duration,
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
            let started = Instant::now();
            if let Ok((crowd, step)) = self.worker.from.recv() {
                self.crowd = Some(crowd);
                self.step = step;
            }
            self.waited = started.elapsed();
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

    /// Takes in the grids its bodies walk on where they changed.
    fn follow_grids(&mut self, spatial: &RuntimeSpatialBridge) {
        let Some(crowd) = &mut self.crowd else { return };
        self.updates += 1;
        for (id, grid) in &mut self.grids {
            let due = |coming: &mut Coming| self.updates >= coming.due;
            if let Some(coming) = grid.coming.take_if(due) {
                if let Ok(mut plan) = coming.worker.join() {
                    if coming.shift != [0.0; 3] {
                        plan.shift(coming.shift);
                    }
                    crowd.set_ground(*id, plan);
                }
            }
        }
        let ids: Vec<u64> = crowd.grounds().collect();
        self.grids.retain(|id, _| ids.contains(id));
        for id in ids {
            let Some((mark, corner)) = spatial.crowd_mark(self.session, id) else {
                if self.grids.remove(&id).is_some() {
                    crowd.remove_ground(id);
                }
                continue;
            };
            let known = self.grids.get(&id);
            if known.is_some_and(|known| known.mark == mark || known.coming.is_some()) {
                continue;
            }
            let costs = spatial.crowd_costs(self.session, id);
            // The first is taken in at once: nobody walks without it.
            let had = known.is_some();
            let same = known.is_some_and(|known| known.mark.same_cells(&mark));
            let from = if let Some(ground) = crowd.ground(id).filter(|_| same) {
                From::Ground(Box::new(ground.clone()))
            } else if let Some(cells) = spatial.crowd_cells(self.session, id) {
                From::Cells(cells)
            } else {
                continue;
            };
            let make = move || from.plan(costs, corner);
            let coming = if had {
                std::thread::Builder::new()
                    .name("rusty-crowd-ground".to_owned())
                    .spawn(move || {
                        crate::worker_priority::below_normal();
                        make()
                    })
                    .ok()
                    .map(|worker| Coming {
                        worker,
                        due: self.updates + TAKES_OVER,
                        shift: [0.0; 3],
                    })
            } else {
                crowd.set_ground(id, make());
                None
            };
            self.grids.insert(id, Known { mark, coming });
        }
    }

    fn readout(&mut self) -> Result<NativeCrowdReadout, CsharpEngineServicesError> {
        let tally = self.here()?.tally();
        Ok(NativeCrowdReadout {
            bodies: tally.walkers,
            walking: tally.walking,
            waiting: tally.waiting,
            no_way: tally.no_way,
            leaping: tally.leaping,
            thought: tally.thought,
            ways: tally.fields,
            ways_cells: tally.cells,
            narrow_places: tally.passages,
            grid_pending: self.grids.values().any(|grid| grid.coming.is_some()),
            step_microseconds: self.step.as_micros() as u64,
            waited_microseconds: self.waited.as_micros() as u64,
        })
    }
}

/// What a ground is made from: new cells, or those there with other costs.
enum From {
    Cells(CrowdCells),
    Ground(Box<svc_crowd::Ground>),
}

impl From {
    fn plan(self, costs: CellCosts, corner: [f32; 3]) -> Plan {
        let (mut ground, new) = match self {
            Self::Cells(cells) => (cells.ground(), true),
            Self::Ground(ground) => (*ground, false),
        };
        if !(new && costs.is_empty()) {
            ground.set_listed_costs(costs);
        }
        ground.set_origin(corner);
        Plan::new(ground)
    }
}

pub(crate) struct RuntimeCrowdBridge {
    spatial: crate::spatial::SpatialCollisionSource,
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
            crowds: BTreeMap::new(),
            next: 1,
            admitted: 0.0,
            borrowed: BorrowedResult::default(),
        }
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
    pub(crate) fn settle(&mut self, spatial: &RuntimeSpatialBridge) {
        let seconds = std::mem::take(&mut self.admitted).min(LONGEST) as f32;
        if seconds <= 0.0 {
            return;
        }
        for crowd in self.crowds.values_mut() {
            let origin = self.spatial.world_origin(crowd.session);
            crowd.follow_origin(origin.map(|origin| origin.cell()));
            crowd.follow_grids(spatial);
            if let Some(walkers) = crowd.crowd.take() {
                let _ = crowd.worker.to.send((walkers, seconds));
            }
        }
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
            crowd: Some(Box::default()),
            worker: Worker::spawn()?,
            grids: BTreeMap::new(),
            origin: None,
            updates: 0,
            step: Duration::ZERO,
            waited: Duration::ZERO,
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
                },
                held_seconds: walker.held,
                distance_left: walker.left,
                sideways: walker.sideways,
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
