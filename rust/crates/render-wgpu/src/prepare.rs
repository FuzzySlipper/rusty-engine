//! Deferred preparation (#10693). A texture, static mesh or animated mesh
//! defined `deferred` is decoded (and a texture or static mesh uploaded) on
//! a worker rather than in the call that defines it, and taken in the next
//! time an output or a reading takes the scene
//! ([`SceneDriver`](crate::SceneDriver)), whether or not the product has
//! made another call: every reading shows it from then on. Until then what
//! draws it waits: a node naming a mesh being prepared, an animated
//! instance of an animated mesh being prepared, or a material sampling a
//! texture being prepared, draws nothing (`rebuild_parts`).
//!
//! Shader variants are made here too, always (`variants.rs`): what draws
//! one draws nothing until it is taken in.
//! So is what draws powder smoke (`powder.rs`) and the water about the eye
//! (`eye_water.rs`), likewise, and the passes a driver takes seconds over
//! (`slow_passes.rs`). What draws particles
//! is not (`effects/maker.rs`): nothing waits for it, and a level that has none
//! would.
//!
//! Each call's definitions belong to the batch the Engine numbered for it
//! ([`Renderer::set_preparation_batch`]); the readout says which batches
//! are done, as the services' deferred residency does. A variant that
//! taking a mesh or texture in asks for belongs to that one's batch, so a
//! batch is done when what it brought can draw. No batch waits for a variant
//! made ahead for a material that nothing draws ([`Definition::Ahead`]).
//!
//! A browser has no workers: a job runs where it starts. A shader
//! variant's pipelines are asked of the browser there, which compiles them
//! off its queue, and the variant is finished when it has
//! (`VariantWork::make_later`): frames are drawn meanwhile, and a batch
//! there covers the compile too.

use std::collections::{BTreeMap, HashMap};
#[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
use std::sync::Mutex;
use std::sync::{mpsc, Arc};

use render_model::{AnimatedMeshAsset, StaticMeshAsset, TextureDescriptor};

use crate::probes::Thumb;
use crate::tables::{GpuMesh, GpuTexture};
use crate::workers::{Job, Workers};

/// Threads at most that decode and upload: decoding is the cost, and the
/// product's thread and the draw keep theirs.
const MAX_LOADERS: usize = 4;

/// Threads at most that compile. A driver takes a second for a world shader it
/// has not seen, and a level seen for the first time waits for a dozen: that
/// takes every processor there is, up to these.
const MAX_COMPILERS: usize = 8;

/// What is waiting to be taken in.
pub(crate) enum Definition {
    Texture(TextureDescriptor),
    Mesh(Box<StaticMeshAsset>),
    Animated(Box<AnimatedMeshAsset>),
    /// A shader variant something draws with, or will by its product's word.
    Variant,
    /// A shader variant for what nothing draws yet: no batch waits for it.
    Ahead,
    /// What draws the scene's powder smoke (`powder.rs`).
    Powder,
    /// What draws the water of a place from inside it (`eye_water.rs`).
    EyeWater,
    /// A pass that traces rays, or the sea (`slow_passes.rs`).
    Slow,
}

impl Definition {
    /// Whether what prepares it is a shader compiler.
    fn compiles(&self) -> bool {
        !matches!(self, Self::Texture(_) | Self::Mesh(_) | Self::Animated(_))
    }

    /// Whether an object waits for it before it asks for the variants it
    /// draws with.
    fn opens(&self) -> bool {
        match self {
            Self::Texture(_) | Self::Mesh(_) | Self::Animated(_) => true,
            Self::Variant | Self::Ahead | Self::Powder | Self::EyeWater | Self::Slow => false,
        }
    }
}

/// What a worker made of a definition, boxed: it waits in the finished
/// queue until it is taken in.
pub(crate) enum Prepared {
    Texture {
        thumb: Thumb,
        texture: Box<GpuTexture>,
    },
    Mesh(Box<GpuMesh>),
    /// An animated mesh's GLB, decoded; it is uploaded as it is taken in.
    Animated(Box<crate::glb::GlbModel>),
    Variant(Box<crate::variants::MadeVariant>),
    Powder(Box<crate::powder::Powder>),
    EyeWater(Box<crate::eye_water::EyeWater>),
    Slow(
        crate::slow_passes::SlowPass,
        crate::slow_passes::SlowPipelines,
    ),
}

impl Prepared {
    /// A variant the shader did not compose under counts as failed, though
    /// what it made (with the standard stages) is taken in.
    fn failed(&self) -> bool {
        matches!(self, Self::Variant(made) if !made.errors.is_empty())
    }
}

/// What a call that takes in what is prepared waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    /// Nothing: it takes in what is there.
    No,
    /// What a batch waits for: everything but what is made ahead.
    Batches,
    All,
}

type Work = Box<dyn FnOnce() -> Result<Prepared, String> + Send>;

struct Finished {
    id: String,
    generation: u64,
    result: Result<Prepared, String>,
}

struct Pending {
    generation: u64,
    batch: u64,
    definition: Definition,
    /// Dropped with this: work no worker has begun by then is not done.
    _wanted: Arc<()>,
    /// The work of a definition a browser is preparing
    /// ([`Preparation::start_later`]), to do in a call that waits for it.
    #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
    at_once: Option<Work>,
}

/// The definitions being prepared, and the workers preparing them.
pub(crate) struct Preparation {
    /// By texture id or mesh asset: the latest deferred definition. A later
    /// definition or release replaces it, and an earlier one's work is
    /// dropped when it finishes.
    pending: HashMap<String, Pending>,
    /// What decodes and uploads, and what compiles.
    loaders: Option<Workers>,
    compilers: Option<Workers>,
    /// What the compilers are given to do in their spare time once they have
    /// what the calls applied by then ask for
    /// ([`Self::compile_in_spare_time`]).
    spare: Vec<Job>,
    finished_sender: mpsc::Sender<Finished>,
    finished: mpsc::Receiver<Finished>,
    generation: u64,
    /// The batch the definitions now applied belong to.
    batch: u64,
    /// The earliest batch of what is being taken in now, but for what was made
    /// ahead: what taking it in starts belongs to that batch.
    taking_in: Option<u64>,
    /// The materials to have variants made that no object asks for, each with
    /// its batch ([`Self::expect`]).
    expected: BTreeMap<u32, u64>,
    /// Definitions prepared and taken in, and those that failed.
    installed: u64,
    failed: u64,
    /// How many definitions a browser is preparing
    /// ([`Self::start_later`]), and who waits for them ([`Self::later`]).
    #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
    later: Arc<Mutex<(usize, Option<std::task::Waker>)>>,
}

impl Default for Preparation {
    fn default() -> Self {
        let (finished_sender, finished) = mpsc::channel();
        Self {
            pending: HashMap::new(),
            loaders: None,
            compilers: None,
            spare: Vec::new(),
            finished_sender,
            finished,
            generation: 0,
            batch: 0,
            taking_in: None,
            expected: BTreeMap::new(),
            installed: 0,
            failed: 0,
            #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
            later: Arc::default(),
        }
    }
}

/// How far deferred preparation is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PreparationReadout {
    /// Every batch numbered up to this one is drawn: its deferred textures
    /// and meshes and the shader variants its parts draw with were prepared
    /// and taken in, or failed.
    pub completed_batch: u64,
    /// Deferred textures and meshes, and shader variants, not yet taken
    /// in: those that are made ahead of what will draw them too, which no
    /// batch waits for.
    pub pending: u32,
    /// Taken in, and failed (the renderer's skipped ops name why; a
    /// product shader that does not compose fails).
    pub installed: u64,
    pub failed: u64,
}

impl Preparation {
    /// Whether `id` (a texture id, mesh asset or shader variant) is being
    /// prepared, asked for something that waits on it: the work belongs to
    /// the earliest batch that waits on it, so a batch whose resource is
    /// taken in while a later batch's variant or texture is still being
    /// prepared stays open until its own parts can draw.
    pub(crate) fn join(&mut self, id: &str) -> bool {
        let batch = self.taking_in.unwrap_or(self.batch);
        let Some(pending) = self.pending.get_mut(id) else {
            return false;
        };
        if let Definition::Ahead = pending.definition {
            pending.definition = Definition::Variant;
            pending.batch = batch;
        }
        pending.batch = pending.batch.min(batch);
        true
    }

    /// Whether `id` is being prepared, whoever waits for it.
    pub(crate) fn prepares(&self, id: &str) -> bool {
        self.pending.contains_key(id)
    }

    /// Whether something `wait` waits for is being prepared.
    pub(crate) fn awaits(&self, wait: Wait) -> bool {
        let batched = |one: &Pending| !matches!(one.definition, Definition::Ahead);
        match wait {
            Wait::No => false,
            Wait::Batches => self.pending.values().any(batched),
            Wait::All => !self.pending.is_empty(),
        }
    }

    pub(crate) fn set_batch(&mut self, batch: u64) {
        self.batch = batch;
    }

    /// Prepare `definition` with `work` on a worker. A definition still
    /// being prepared under the same id is replaced.
    pub(crate) fn start(&mut self, id: String, definition: Definition, work: Work) {
        self.generation += 1;
        let generation = self.generation;
        let compiles = definition.compiles();
        let wanted = Arc::new(());
        let still = Arc::downgrade(&wanted);
        self.pending.insert(
            id.clone(),
            Pending {
                generation,
                batch: self.taking_in.unwrap_or(self.batch),
                definition,
                _wanted: wanted,
                #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
                at_once: None,
            },
        );
        let finished = self.finished_sender.clone();
        let job = move || {
            if still.strong_count() > 0 {
                run(id, generation, work, &finished);
            }
        };
        let workers = if compiles {
            self.compilers()
        } else {
            self.loaders()
        };
        match workers {
            Some(workers) => workers.add(Box::new(job)),
            // No thread to spare: prepared here, taken in as one that was.
            None => job(),
        }
    }

    /// Let go of `gone` beside the frame: a driver takes its time to take
    /// memory back.
    pub(crate) fn let_go(&mut self, gone: impl Send + 'static) {
        if let Some(workers) = self.loaders() {
            workers.add(Box::new(move || drop(gone)));
        }
    }

    /// Have the compilers do `jobs` in the time that what something waits for
    /// leaves them: pipelines that nothing asks for yet. They begin once the
    /// call being applied is, or its own would find every thread at one of
    /// them. False without a thread to spare, and then none is done.
    pub(crate) fn compile_in_spare_time(&mut self, jobs: Vec<Job>) -> bool {
        let compiles = self.compilers().is_some();
        if compiles {
            self.spare.extend(jobs);
        }
        compiles
    }

    /// Prepare `definition`, finished when `later` resolves: a variant's
    /// pipelines, which a browser compiles off its queue
    /// (`VariantWork::make_later`). No call can wait for that, so one that
    /// must ([`Self::take_finished`]) does `at_once`, the same work, itself.
    #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
    pub(crate) fn start_later(
        &mut self,
        id: String,
        definition: Definition,
        later: impl std::future::Future<Output = Result<Prepared, String>> + 'static,
        at_once: Work,
    ) {
        self.generation += 1;
        let generation = self.generation;
        self.pending.insert(
            id.clone(),
            Pending {
                generation,
                batch: self.taking_in.unwrap_or(self.batch),
                definition,
                _wanted: Arc::default(),
                at_once: Some(at_once),
            },
        );
        let finished = self.finished_sender.clone();
        let asked = Arc::clone(&self.later);
        asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0 += 1;
        wasm_bindgen_futures::spawn_local(async move {
            let result = later.await;
            // A renderer dropped since has no use for it.
            let _ = finished.send(Finished {
                id,
                generation,
                result,
            });
            let mut asked = asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            asked.0 -= 1;
            if let Some(waker) = asked.1.take() {
                waker.wake();
            }
        });
    }

    /// Resolves when the browser has finished everything
    /// [`Self::start_later`] asked of it so far. One waiter at a time
    /// (`SceneDriver::settle_prepared_later`, one a renderer): a second
    /// would take the first's place and leave it waiting.
    #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
    pub(crate) fn later(&self) -> impl std::future::Future<Output = ()> + 'static {
        let asked = Arc::clone(&self.later);
        std::future::poll_fn(move |context| {
            let mut asked = asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if asked.0 == 0 {
                return std::task::Poll::Ready(());
            }
            asked.1 = Some(context.waker().clone());
            std::task::Poll::Pending
        })
    }

    /// The shader variants being made are wanted no more, as they are. What is
    /// asked for in their place belongs to the earliest of their batches,
    /// until [`Self::taken_in`].
    pub(crate) fn drop_variants(&mut self) {
        let is_variant = |definition: &Definition| match definition {
            Definition::Variant => Some(true),
            Definition::Ahead => Some(false),
            _ => None,
        };
        let dropped =
            (self.pending.values()).filter(|one| is_variant(&one.definition) == Some(true));
        self.taking_in = dropped.map(|one| one.batch).min();
        (self.pending).retain(|_, one| is_variant(&one.definition).is_none());
    }

    /// `id` is defined at once, or released: whatever is being prepared
    /// for it is dropped.
    pub(crate) fn forget(&mut self, id: &str) {
        self.pending.remove(id);
    }

    /// What workers have finished that is still wanted, with its
    /// definition; with `wait`, until nothing is pending. What taking
    /// these in starts belongs to the earliest of their batches, until
    /// [`Self::taken_in`].
    pub(crate) fn take_finished(
        &mut self,
        wait: Wait,
    ) -> Vec<(Definition, Result<Prepared, String>)> {
        let mut taken = Vec::new();
        self.taking_in = None;
        let spare = std::mem::take(&mut self.spare);
        if let (false, Some(compilers)) = (spare.is_empty(), &self.compilers) {
            compilers.add_spare(spare);
        }
        // What the browser has finished is taken as it is; what it has not
        // is made here, and its own making of it is dropped when it comes.
        #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
        if wait != Wait::No {
            self.receive(Wait::No, &mut taken);
            for (id, pending) in &mut self.pending {
                if let Some(work) = pending.at_once.take() {
                    run(id.clone(), pending.generation, work, &self.finished_sender);
                }
            }
        }
        self.receive(wait, &mut taken);
        taken
    }

    fn receive(&mut self, wait: Wait, taken: &mut Vec<(Definition, Result<Prepared, String>)>) {
        loop {
            let finished = if self.awaits(wait) {
                match self.finished.recv() {
                    Ok(finished) => finished,
                    Err(_) => break,
                }
            } else {
                match self.finished.try_recv() {
                    Ok(finished) => finished,
                    Err(_) => break,
                }
            };
            let current = self
                .pending
                .get(&finished.id)
                .is_some_and(|pending| pending.generation == finished.generation);
            if !current {
                continue;
            }
            let pending = self
                .pending
                .remove(&finished.id)
                .expect("a current definition is pending");
            match &finished.result {
                Ok(prepared) if !prepared.failed() => self.installed += 1,
                _ => self.failed += 1,
            }
            if !matches!(pending.definition, Definition::Ahead) {
                self.taking_in = Some(
                    self.taking_in
                        .map_or(pending.batch, |batch| batch.min(pending.batch)),
                );
            }
            taken.push((pending.definition, finished.result));
        }
    }

    /// What [`Self::take_finished`] returned is taken in: what starts from
    /// now on belongs to the batch being applied.
    pub(crate) fn taken_in(&mut self) {
        self.taking_in = None;
    }

    /// Material `id` is there: what is to be made for it that no object asks
    /// for is started once its batch's own objects have asked for what they
    /// draw with ([`Self::take_expected`]).
    pub(crate) fn expect(&mut self, id: u32) {
        let batch = self.taking_in.unwrap_or(self.batch);
        let expected = self.expected.entry(id).or_insert(batch);
        *expected = batch.min(*expected);
    }

    /// The materials expected whose batch, and every one before it, has
    /// nothing being prepared that its objects wait for to ask. What is
    /// started for them belongs to the earliest of their batches, until
    /// [`Self::taken_in`].
    pub(crate) fn take_expected(&mut self) -> Vec<u32> {
        let opening = (self.pending.values()).filter(|pending| pending.definition.opens());
        let earliest = opening.map(|pending| pending.batch).min();
        let mut ready = Vec::new();
        self.expected.retain(|id, batch| {
            let waits = earliest.is_some_and(|earliest| earliest <= *batch);
            if !waits {
                ready.push(*id);
                self.taking_in = Some(self.taking_in.map_or(*batch, |at| at.min(*batch)));
            }
            waits
        });
        ready
    }

    pub(crate) fn readout(&self) -> PreparationReadout {
        let completed_batch = (self.pending.values())
            .filter(|pending| !matches!(pending.definition, Definition::Ahead))
            .map(|pending| pending.batch.saturating_sub(1))
            .min()
            .unwrap_or(self.batch);
        PreparationReadout {
            completed_batch,
            pending: self.pending.len() as u32,
            installed: self.installed,
            failed: self.failed,
        }
    }

    /// Both are started on first use.
    fn loaders(&mut self) -> Option<&Workers> {
        if self.loaders.is_none() {
            let count = (processors() / 2).clamp(1, MAX_LOADERS);
            self.loaders = Workers::start("rusty-render-prepare", count);
        }
        self.loaders.as_ref()
    }

    fn compilers(&mut self) -> Option<&Workers> {
        if self.compilers.is_none() {
            let count = processors().min(MAX_COMPILERS);
            self.compilers = Workers::start("rusty-render-compile", count);
        }
        self.compilers.as_ref()
    }
}

fn processors() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

fn run(id: String, generation: u64, work: Work, finished: &mpsc::Sender<Finished>) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("preparing it panicked".to_owned()));
    // A renderer replaced since has no use for it.
    let _ = finished.send(Finished {
        id,
        generation,
        result,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made() -> Work {
        Box::new(|| Ok(Prepared::Variant(Box::default())))
    }

    /// What taking a batch's work in starts belongs to that batch, not the
    /// one being applied; what a call starts itself belongs to the call's.
    #[test]
    fn what_taking_a_batch_in_starts_joins_that_batch() {
        let mut preparation = Preparation::default();
        preparation.set_batch(1);
        preparation.start("mesh".to_owned(), Definition::Variant, made());
        preparation.set_batch(3);
        assert_eq!(preparation.take_finished(Wait::All).len(), 1);
        preparation.start("its pipelines".to_owned(), Definition::Variant, made());
        assert_eq!(preparation.readout().completed_batch, 0);
        preparation.taken_in();
        preparation.start("the call's".to_owned(), Definition::Variant, made());
        assert_eq!(preparation.take_finished(Wait::All).len(), 2);
        assert_eq!(preparation.readout().completed_batch, 3);
    }

    /// What is made ahead may take a minute: a call that waits for the batches
    /// goes on without it.
    #[test]
    fn waiting_for_the_batches_leaves_what_is_made_ahead() {
        let mut preparation = Preparation::default();
        let (go, held) = mpsc::channel::<()>();
        let ahead = move || {
            let _ = held.recv();
            made()()
        };
        preparation.start("ahead".to_owned(), Definition::Ahead, Box::new(ahead));
        preparation.start("asked for".to_owned(), Definition::Variant, made());
        assert_eq!(preparation.take_finished(Wait::Batches).len(), 1);
        assert!(preparation.prepares("ahead"));
        go.send(()).expect("its worker waits");
        assert_eq!(preparation.take_finished(Wait::All).len(), 1);
    }

    /// A batch's mesh taken in while a later batch's variant is still being
    /// made: the mesh's node draws with that variant, so its batch is not
    /// drawn until the variant is in.
    #[test]
    fn work_an_earlier_batch_comes_to_wait_on_keeps_that_batch_open() {
        let mut preparation = Preparation::default();
        preparation.set_batch(1);
        preparation.start("mesh".to_owned(), Definition::Variant, made());
        preparation.set_batch(2);
        let (release, held) = mpsc::channel::<()>();
        preparation.start(
            "its pipeline".to_owned(),
            Definition::Variant,
            Box::new(move || {
                let _ = held.recv();
                Ok(Prepared::Variant(Box::default()))
            }),
        );
        // The mesh arrives; taking it in rebuilds its node, which asks for
        // the pipeline the later batch is already making.
        while preparation.take_finished(Wait::No).is_empty() {
            std::thread::yield_now();
        }
        assert!(preparation.join("its pipeline"));
        assert!(!preparation.join("another"));
        preparation.taken_in();
        assert_eq!(preparation.readout().completed_batch, 0);
        release.send(()).expect("the worker waits");
        assert_eq!(preparation.take_finished(Wait::All).len(), 1);
        assert_eq!(preparation.readout().completed_batch, 2);
    }

    /// What was made ahead belongs to no batch: taking it in retries every part
    /// that waits, and a later batch's keeps its own.
    #[test]
    fn what_was_made_ahead_holds_back_no_batch_as_it_is_taken_in() {
        let mut preparation = Preparation::default();
        let held = |preparation: &mut Preparation, batch, definition, id: &str| {
            let (release, held) = mpsc::channel::<()>();
            let work: Work = Box::new(move || {
                let _ = held.recv();
                Ok(Prepared::Variant(Box::default()))
            });
            preparation.set_batch(batch);
            preparation.start(id.to_owned(), definition, work);
            release
        };
        let take_one = |preparation: &mut Preparation| {
            while preparation.take_finished(Wait::No).is_empty() {
                std::thread::yield_now();
            }
        };
        let first = held(&mut preparation, 1, Definition::Ahead, "ahead");
        let second = held(&mut preparation, 2, Definition::Variant, "the second's");
        let third = held(&mut preparation, 3, Definition::Variant, "the third's");
        drop(first);
        take_one(&mut preparation);
        assert!(preparation.join("the third's"));
        preparation.taken_in();
        assert_eq!(preparation.readout().completed_batch, 1);
        drop(second);
        take_one(&mut preparation);
        preparation.taken_in();
        assert_eq!(preparation.readout().completed_batch, 2);
        drop(third);
        take_one(&mut preparation);
        assert_eq!(preparation.readout().completed_batch, 3);
    }

    /// What no object asks for of a material is asked for once its batch's
    /// objects know what they draw with, whatever later batches still bring.
    #[test]
    fn a_material_is_made_ahead_once_its_batchs_objects_have_asked() {
        let texture = || {
            Definition::Texture(TextureDescriptor {
                id: String::new(),
                width: 1,
                height: 1,
                filter: render_model::TextureFilter::Nearest,
                wrap: render_model::TextureWrap::Clamp,
                identity: None,
                version: 1,
                payload: None,
                deferred: true,
            })
        };
        let mut preparation = Preparation::default();
        preparation.set_batch(1);
        preparation.start("its texture".to_owned(), texture(), made());
        preparation.expect(7);
        preparation.start("a pipeline".to_owned(), Definition::Variant, made());
        preparation.set_batch(2);
        preparation.start("another texture".to_owned(), texture(), made());
        preparation.expect(8);
        assert!(preparation.take_expected().is_empty());
        preparation.forget("its texture");
        assert_eq!(preparation.take_expected(), [7]);
        preparation.start("skinned".to_owned(), Definition::Variant, made());
        preparation.taken_in();
        preparation.forget("a pipeline");
        assert_eq!(preparation.readout().completed_batch, 0);
        assert_eq!(preparation.take_finished(Wait::All).len(), 2);
        assert_eq!(preparation.take_expected(), [8]);
        assert_eq!(preparation.readout().completed_batch, 2);
    }

    /// No batch waits for what is made ahead of anything that draws it, until
    /// something is to draw it: then that one's does.
    #[test]
    fn a_batch_waits_for_what_is_made_ahead_once_something_draws_it() {
        let mut preparation = Preparation::default();
        preparation.set_batch(1);
        preparation.start("ahead".to_owned(), Definition::Ahead, made());
        let readout = preparation.readout();
        assert_eq!((readout.completed_batch, readout.pending), (1, 1));
        preparation.set_batch(2);
        assert!(preparation.join("ahead"));
        assert_eq!(preparation.readout().completed_batch, 1);
        assert_eq!(preparation.take_finished(Wait::All).len(), 1);
        assert_eq!(preparation.readout().completed_batch, 2);
    }
}
