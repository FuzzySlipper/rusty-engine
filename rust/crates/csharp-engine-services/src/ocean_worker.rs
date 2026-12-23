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

type Slot = Arc<OnceLock<Arc<Keyframe>>>;

/// A sea between two changes of its conditions: its waves, and the keyframes
/// made of them so far.
pub(super) struct Evaluation {
    pub(super) state: SeaState,
    waves: OnceLock<SeaWaves>,
    frames: Mutex<BTreeMap<i64, Slot>>,
    costs: Arc<Costs>,
}

impl Evaluation {
    pub(super) fn new(state: SeaState, costs: Arc<Costs>) -> Self {
        Self {
            state,
            waves: OnceLock::new(),
            frames: Mutex::default(),
            costs,
        }
    }

    fn slot(&self, index: i64) -> Slot {
        self.frames
            .lock()
            .expect("ocean keyframes")
            .entry(index)
            .or_default()
            .clone()
    }

    fn evaluate(&self, slot: &Slot, index: i64, work: &mut Workspace) -> Arc<Keyframe> {
        slot.get_or_init(|| {
            let waves = self.waves.get_or_init(|| SeaWaves::new(&self.state));
            let start = Instant::now();
            let frame = Arc::new(waves.keyframe(index, work));
            self.costs.keyframes.fetch_add(1, Ordering::Relaxed);
            self.costs
                .keyframe_microseconds
                .store(start.elapsed().as_micros() as u64, Ordering::Relaxed);
            frame
        })
        .clone()
    }

    /// The sea at `time`, evaluating here what the worker has not.
    pub(super) fn moment(&self, coast: Option<Arc<Coast>>, time: f64) -> Moment {
        let first = first_keyframe(time);
        let mut work = None;
        let frames = std::array::from_fn(|i| {
            let index = first + i as i64;
            let slot = self.slot(index);
            if let Some(frame) = slot.get() {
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
        Moment::new(&self.state, coast, time, frames)
    }

    /// Keeps the keyframes from the one before `from` to `ahead` seconds past
    /// `to`, and names those still to evaluate.
    fn window(&self, from: f64, to: f64, ahead: f64) {
        let keep = first_keyframe(from) - 1..=first_keyframe(to + ahead) + KEYFRAMES_READ - 1;
        let mut frames = self.frames.lock().expect("ocean keyframes");
        frames.retain(|index, _| keep.contains(index));
        for index in keep.skip(1) {
            frames.entry(index).or_default();
        }
    }

    /// The earliest keyframe nobody has started on or finished.
    fn next(&self) -> Option<(i64, Slot)> {
        self.frames
            .lock()
            .expect("ocean keyframes")
            .iter()
            .find(|(_, slot)| slot.get().is_none())
            .map(|(index, slot)| (*index, slot.clone()))
    }

    /// The open sea's significant wave height, once its waves are made.
    pub(super) fn significant_height(&self, time: f64) -> f64 {
        self.waves
            .get()
            .map_or(0.0, |waves| waves.significant_height(time))
    }

    /// Bytes of waves and keyframes held now.
    pub(super) fn resident_bytes(&self) -> usize {
        let frames = self.frames.lock().expect("ocean keyframes");
        let held: usize = frames
            .values()
            .filter_map(|slot| slot.get())
            .map(|frame| frame.bytes())
            .sum();
        held + self.waves.get().map_or(0, SeaWaves::bytes)
    }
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
    /// past them: as much as the last call moved time, twice over.
    pub(super) fn prepare(&self, ocean: u64, evaluation: &Arc<Evaluation>, from: f64, to: f64) {
        let ahead = (2.0 * (to - from)).max(AHEAD_SECONDS) + KEYFRAME_SECONDS;
        evaluation.window(from, to, ahead);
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
