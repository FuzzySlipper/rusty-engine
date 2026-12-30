//! The ocean worker: one thread that evaluates the sea's keyframes ahead of
//! the calls that read them.
//!
//! A keyframe is a function of the sea's state and its index, so it does not
//! matter who computes it. A call that needs one the worker has not reached
//! computes it itself, or waits for the worker to finish it, and counts the
//! time: samples are always of the time asked for, on a loaded machine too.

use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    thread::JoinHandle,
    time::Instant,
};

use svc_ocean::{
    surface::first_keyframe,
    waves::{Workspace, KEYFRAMES_READ, KEYFRAME_SECONDS},
    Coast, Keyframe, Moment, SeaState, SeaWaves,
};

/// Sea time the worker prepares past the latest admitted time, at least.
const AHEAD_SECONDS: f64 = 0.25;

/// What an ocean's evaluation has cost since it was created.
#[derive(Debug, Default)]
pub(super) struct Costs {
    pub(super) keyframes: AtomicU64,
    pub(super) keyframe_microseconds: AtomicU64,
    pub(super) waited_keyframes: AtomicU64,
    pub(super) waited_microseconds: AtomicU64,
}

/// A sea between two changes of its conditions, and its waves.
pub(super) struct Stretch {
    pub(super) state: SeaState,
    waves: OnceLock<SeaWaves>,
}

/// A keyframe, once somebody has evaluated it, and the sea it is of.
pub(super) struct Slot {
    stretch: Arc<Stretch>,
    frame: OnceLock<Arc<Keyframe>>,
}

/// An ocean's sea around the present: what it is now, what it becomes by a
/// change that has not begun, and the keyframes made of them so far.
pub(super) struct Evaluation {
    held: Mutex<Held>,
    costs: Arc<Costs>,
}

struct Held {
    /// In the order they begin; never empty.
    stretches: Vec<Arc<Stretch>>,
    frames: BTreeMap<i64, Arc<Slot>>,
}

impl Held {
    /// The sea at `time`. The earliest one holds for all time before it.
    fn stretch(&self, time: f64) -> &Arc<Stretch> {
        (self.stretches.iter())
            .rfind(|stretch| stretch.state.begun(time))
            .unwrap_or(&self.stretches[0])
    }

    fn slot(&mut self, index: i64) -> Arc<Slot> {
        if let Some(slot) = self.frames.get(&index) {
            return slot.clone();
        }
        let slot = Arc::new(Slot {
            stretch: self.stretch(index as f64 * KEYFRAME_SECONDS).clone(),
            frame: OnceLock::new(),
        });
        self.frames.insert(index, slot.clone());
        slot
    }
}

impl Evaluation {
    pub(super) fn new(state: SeaState, costs: Arc<Costs>) -> Self {
        Self {
            held: Mutex::new(Held {
                stretches: vec![Arc::new(Stretch {
                    state,
                    waves: OnceLock::new(),
                })],
                frames: BTreeMap::new(),
            }),
            costs,
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().expect("ocean keyframes")
    }

    /// The sea at `time`.
    pub(super) fn at(&self, time: f64) -> Arc<Stretch> {
        self.held().stretch(time).clone()
    }

    /// The sea now, or lately, and what it becomes by each change it knows of.
    pub(super) fn course(&self) -> (SeaState, Vec<SeaState>) {
        let held = self.held();
        let mut seas = held.stretches.iter().map(|stretch| stretch.state.clone());
        (seas.next().expect("a sea"), seas.collect())
    }

    /// The sea after every change it knows of.
    pub(super) fn newest(&self) -> Arc<Stretch> {
        self.held().stretches.last().expect("a sea").clone()
    }

    /// The sea becomes `state` when its change starts: the keyframes before
    /// that stand. One at once leaves nothing of the sea before it.
    pub(super) fn change(&self, state: SeaState) {
        let mut held = self.held();
        if state.from.is_empty() {
            held.stretches.clear();
            held.frames.clear();
        } else {
            held.frames
                .retain(|&index, _| (index as f64 * KEYFRAME_SECONDS) < state.start);
        }
        held.stretches.push(Arc::new(Stretch {
            state,
            waves: OnceLock::new(),
        }));
    }

    fn evaluate(&self, slot: &Slot, index: i64, work: &mut Workspace) -> Arc<Keyframe> {
        let frame = slot.frame.get_or_init(|| {
            let waves = slot.stretch.waves();
            let start = Instant::now();
            let frame = Arc::new(waves.keyframe(index, work));
            self.costs.keyframes.fetch_add(1, Ordering::Relaxed);
            self.costs
                .keyframe_microseconds
                .store(start.elapsed().as_micros() as u64, Ordering::Relaxed);
            frame
        });
        frame.clone()
    }

    /// The sea at `time`, evaluating here what the worker has not.
    pub(super) fn moment(
        &self,
        coast: Option<Arc<Coast>>,
        outer_coast: Option<Arc<Coast>>,
        time: f64,
    ) -> Moment {
        let first = first_keyframe(time);
        let mut work = None;
        let frames = std::array::from_fn(|i| {
            let index = first + i as i64;
            let slot = self.held().slot(index);
            if let Some(frame) = slot.frame.get() {
                return frame.clone();
            }
            let start = Instant::now();
            let frame = self.evaluate(&slot, index, work.get_or_insert_with(Workspace::default));
            self.costs.waited_keyframes.fetch_add(1, Ordering::Relaxed);
            self.costs
                .waited_microseconds
                .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
            frame
        });
        Moment::new(&self.at(time).state, coast, time, frames).with_outer_coast(outer_coast)
    }

    /// Keeps the keyframes from the one before `from` to `ahead` seconds past
    /// `to`, and names those still to evaluate.
    fn window(&self, from: f64, to: f64, ahead: f64) {
        let keep = first_keyframe(from) - 1..=first_keyframe(to + ahead) + KEYFRAMES_READ - 1;
        let mut held = self.held();
        held.frames.retain(|index, _| keep.contains(index));
        let earliest = *keep.start() as f64 * KEYFRAME_SECONDS;
        while (held.stretches.get(1)).is_some_and(|next| next.state.begun(earliest)) {
            held.stretches.remove(0);
        }
        for index in keep.skip(1) {
            held.slot(index);
        }
    }

    /// The earliest keyframe nobody has finished.
    pub(super) fn next(&self) -> Option<(i64, Arc<Slot>)> {
        (self.held().frames.iter())
            .find(|(_, slot)| slot.frame.get().is_none())
            .map(|(index, slot)| (*index, slot.clone()))
    }

    /// Bytes of waves and keyframes held now.
    pub(super) fn resident_bytes(&self) -> usize {
        let held = self.held();
        let frames: usize = (held.frames.values())
            .filter_map(|slot| slot.frame.get())
            .map(|frame| frame.bytes())
            .sum();
        let waves: usize = (held.stretches.iter())
            .filter_map(|stretch| stretch.waves.get())
            .map(SeaWaves::bytes)
            .sum();
        frames + waves
    }
}

impl Stretch {
    fn waves(&self) -> &SeaWaves {
        self.waves.get_or_init(|| SeaWaves::new(&self.state))
    }

    /// The open sea's significant wave height, once its waves are made.
    pub(super) fn significant_height(&self, time: f64) -> f64 {
        self.waves
            .get()
            .map_or(0.0, |waves| waves.significant_height(time))
    }
}

/// How far past a call for times `from` to `to` its worker prepares: as much
/// as the call moved time, twice over, and [`AHEAD_SECONDS`] at least.
fn ahead(from: f64, to: f64) -> f64 {
    (2.0 * (to - from)).max(AHEAD_SECONDS) + KEYFRAME_SECONDS
}

/// The sea time of the first keyframe a call for times `from` to `to` does
/// not have prepared. A change that starts there wastes none, and its own
/// waves are made before a call reads them.
pub(super) fn unprepared(from: f64, to: f64) -> f64 {
    (first_keyframe(to + ahead(from, to)) + KEYFRAMES_READ) as f64 * KEYFRAME_SECONDS
}

#[derive(Default)]
struct Registry {
    oceans: Mutex<BTreeMap<u64, Arc<Evaluation>>>,
    woken: Mutex<bool>,
    wake: Condvar,
    stop: AtomicBool,
}

pub(super) struct Worker {
    registry: Arc<Registry>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Without a thread to spare, calls evaluate what they read.
    pub(super) fn spawn() -> Self {
        let registry = Arc::new(Registry::default());
        let shared = registry.clone();
        let thread = std::thread::Builder::new()
            .name("rusty-ocean".to_owned())
            .spawn(move || run(&shared))
            .ok();
        Self { registry, thread }
    }

    /// Has the worker prepare `ocean` for times `from` to `to` and a little
    /// past them.
    pub(super) fn prepare(&self, ocean: u64, evaluation: &Arc<Evaluation>, from: f64, to: f64) {
        evaluation.window(from, to, ahead(from, to));
        self.registry
            .oceans
            .lock()
            .expect("ocean registry")
            .insert(ocean, evaluation.clone());
        *self.registry.woken.lock().expect("ocean wake") = true;
        self.registry.wake.notify_one();
    }

    pub(super) fn retire(&self, ocean: u64) {
        self.registry
            .oceans
            .lock()
            .expect("ocean registry")
            .remove(&ocean);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.registry.stop.store(true, Ordering::Relaxed);
        *self.registry.woken.lock().expect("ocean wake") = true;
        self.registry.wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(registry: &Registry) {
    let mut work = Workspace::default();
    while !registry.stop.load(Ordering::Relaxed) {
        // The ocean whose next keyframe comes soonest in its own window: each
        // pass evaluates one for every ocean that needs one.
        let oceans: Vec<_> = registry
            .oceans
            .lock()
            .expect("ocean registry")
            .values()
            .cloned()
            .collect();
        let mut idle = true;
        for ocean in oceans {
            if let Some((index, slot)) = ocean.next() {
                ocean.evaluate(&slot, index, &mut work);
                idle = false;
            }
        }
        if idle {
            let mut woken = registry.woken.lock().expect("ocean wake");
            while !*woken {
                woken = registry.wake.wait(woken).expect("ocean wake");
            }
            *woken = false;
        }
    }
}
