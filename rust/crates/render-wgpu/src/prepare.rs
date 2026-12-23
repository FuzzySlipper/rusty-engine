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
//!
//! Each call's definitions belong to the batch the Engine numbered for it
//! ([`Renderer::set_preparation_batch`]); the readout says which batches
//! are done, as the services' deferred residency does. A variant that
//! taking a mesh or texture in asks for belongs to that one's batch, so a
//! batch is done when what it brought can draw.
//!
//! A browser has no workers: a job runs where it starts. A shader
//! variant's pipelines are asked of the browser there, which compiles them
//! off its queue, and the variant is finished when it has
//! (`VariantWork::make_later`): frames are drawn meanwhile, and a batch
//! there covers the compile too.

use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};

use render_model::{AnimatedMeshAsset, StaticMeshAsset, TextureDescriptor};

use crate::probes::Thumb;
use crate::tables::{GpuMesh, GpuTexture};

/// Workers at most: decoding is the cost, and the product's thread and the
/// draw keep theirs.
const MAX_WORKERS: usize = 4;

/// What is waiting to be taken in.
pub(crate) enum Definition {
    Texture(TextureDescriptor),
    Mesh(Box<StaticMeshAsset>),
    Animated(Box<AnimatedMeshAsset>),
    /// A shader variant: these features, wanted for this.
    Variant {
        features: crate::shaders::Features,
        wanted: crate::variants::Wanted,
    },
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
}

impl Prepared {
    /// A variant the shader did not compose under counts as failed, though
    /// what it made (with the standard stages) is taken in.
    fn failed(&self) -> bool {
        matches!(self, Self::Variant(made) if !made.errors.is_empty())
    }
}

type Work = Box<dyn FnOnce() -> Result<Prepared, String> + Send>;

struct Job {
    id: String,
    generation: u64,
    work: Work,
}

struct Finished {
    id: String,
    generation: u64,
    result: Result<Prepared, String>,
}

struct Pending {
    generation: u64,
    batch: u64,
    definition: Definition,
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
    jobs: Option<Workers>,
    finished_sender: mpsc::Sender<Finished>,
    finished: mpsc::Receiver<Finished>,
    generation: u64,
    /// The batch the definitions now applied belong to.
    batch: u64,
    /// The earliest batch of what is being taken in now: what taking it in
    /// starts belongs to that batch.
    taking_in: Option<u64>,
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
            jobs: None,
            finished_sender,
            finished,
            generation: 0,
            batch: 0,
            taking_in: None,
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
    /// and meshes and the shader variants its parts draw with were
    /// prepared and taken in, or failed.
    pub completed_batch: u64,
    /// Deferred textures and meshes, and shader variants, not yet taken
    /// in.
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
        match self.pending.get_mut(id) {
            Some(pending) => {
                pending.batch = pending.batch.min(batch);
                true
            }
            None => false,
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.pending.is_empty()
    }

    pub(crate) fn set_batch(&mut self, batch: u64) {
        self.batch = batch;
    }

    /// Prepare `definition` with `work` on a worker. A definition still
    /// being prepared under the same id is replaced.
    pub(crate) fn start(&mut self, id: String, definition: Definition, work: Work) {
        self.generation += 1;
        let generation = self.generation;
        self.pending.insert(
            id.clone(),
            Pending {
                generation,
                batch: self.taking_in.unwrap_or(self.batch),
                definition,
                #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
                at_once: None,
            },
        );
        let job = Job {
            id,
            generation,
            work,
        };
        match self.workers() {
            Some(workers) => {
                if let Err(mpsc::SendError(job)) = workers.jobs.send(job) {
                    run(job, &self.finished_sender);
                }
            }
            // No thread to spare: prepared here, taken in as one that was.
            None => run(job, &self.finished_sender),
        }
    }

    /// Run `work` on a worker. It leaves what it makes where who asked for it
    /// looks: nothing here waits for it or takes it in.
    pub(crate) fn aside(&mut self, work: impl FnOnce() + Send + 'static) {
        let job = Job {
            id: String::new(),
            generation: 0,
            work: Box::new(move || {
                work();
                Err(String::new())
            }),
        };
        match self.workers() {
            Some(workers) => {
                if let Err(mpsc::SendError(job)) = workers.jobs.send(job) {
                    run(job, &self.finished_sender);
                }
            }
            None => run(job, &self.finished_sender),
        }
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
        wait: bool,
    ) -> Vec<(Definition, Result<Prepared, String>)> {
        let mut taken = Vec::new();
        self.taking_in = None;
        // What the browser has finished is taken as it is; what it has not
        // is made here, and its own making of it is dropped when it comes.
        #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
        if wait {
            self.receive(false, &mut taken);
            for (id, pending) in &mut self.pending {
                if let Some(work) = pending.at_once.take() {
                    let job = Job {
                        id: id.clone(),
                        generation: pending.generation,
                        work,
                    };
                    run(job, &self.finished_sender);
                }
            }
        }
        self.receive(wait, &mut taken);
        taken
    }

    fn receive(&mut self, wait: bool, taken: &mut Vec<(Definition, Result<Prepared, String>)>) {
        loop {
            let finished = if wait && !self.pending.is_empty() {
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
            self.taking_in = Some(
                self.taking_in
                    .map_or(pending.batch, |batch| batch.min(pending.batch)),
            );
            taken.push((pending.definition, finished.result));
        }
    }

    /// What [`Self::take_finished`] returned is taken in: what starts from
    /// now on belongs to the batch being applied.
    pub(crate) fn taken_in(&mut self) {
        self.taking_in = None;
    }

    pub(crate) fn readout(&self) -> PreparationReadout {
        let completed_batch = self
            .pending
            .values()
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

    /// The workers' queue, started on first use.
    fn workers(&mut self) -> Option<&Workers> {
        if self.jobs.is_none() {
            let (jobs, queue) = mpsc::channel::<Job>();
            let queue = Arc::new(Mutex::new(queue));
            let count = std::thread::available_parallelism()
                .map_or(1, |threads| threads.get() / 2)
                .clamp(1, MAX_WORKERS);
            let mut threads = Vec::with_capacity(count);
            for _ in 0..count {
                let queue = Arc::clone(&queue);
                let finished = self.finished_sender.clone();
                let spawned = std::thread::Builder::new()
                    .name("rusty-render-prepare".to_owned())
                    .spawn(move || loop {
                        let job = queue
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .recv();
                        match job {
                            Ok(job) => run(job, &finished),
                            // The renderer is gone.
                            Err(_) => return,
                        }
                    });
                threads.extend(spawned);
            }
            if threads.is_empty() {
                return None;
            }
            self.jobs = Some(Workers {
                jobs,
                queue,
                threads,
            });
        }
        self.jobs.as_ref()
    }
}

/// The worker threads and the queue they take from.
struct Workers {
    jobs: mpsc::Sender<Job>,
    queue: Arc<Mutex<mpsc::Receiver<Job>>>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

/// A job holds the device, and the last to let go of it unloads the graphics
/// drivers: the workers end with the renderer, not some time after it, when
/// the process may be exiting. What they have not begun is dropped.
impl Drop for Workers {
    fn drop(&mut self) {
        self.jobs = mpsc::channel().0;
        // A worker waiting for a job holds the queue until it sees that no
        // more come.
        while self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .try_recv()
            .is_ok()
        {}
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

fn run(job: Job, finished: &mpsc::Sender<Finished>) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job.work))
        .unwrap_or_else(|_| Err("preparing it panicked".to_owned()));
    // A renderer replaced since has no use for it.
    let _ = finished.send(Finished {
        id: job.id,
        generation: job.generation,
        result,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variant() -> Definition {
        Definition::Variant {
            features: crate::shaders::Features::default(),
            wanted: crate::variants::Wanted::Part(None),
        }
    }

    fn made() -> Work {
        Box::new(|| Ok(Prepared::Variant(Box::default())))
    }

    /// What taking a batch's work in starts belongs to that batch, not the
    /// one being applied; what a call starts itself belongs to the call's.
    #[test]
    fn what_taking_a_batch_in_starts_joins_that_batch() {
        let mut preparation = Preparation::default();
        preparation.set_batch(1);
        preparation.start("mesh".to_owned(), variant(), made());
        preparation.set_batch(3);
        assert_eq!(preparation.take_finished(true).len(), 1);
        preparation.start("its pipelines".to_owned(), variant(), made());
        assert_eq!(preparation.readout().completed_batch, 0);
        preparation.taken_in();
        preparation.start("the call's".to_owned(), variant(), made());
        assert_eq!(preparation.take_finished(true).len(), 2);
        assert_eq!(preparation.readout().completed_batch, 3);
    }

    /// A batch's mesh taken in while a later batch's variant is still being
    /// made: the mesh's node draws with that variant, so its batch is not
    /// drawn until the variant is in.
    #[test]
    fn work_an_earlier_batch_comes_to_wait_on_keeps_that_batch_open() {
        let mut preparation = Preparation::default();
        preparation.set_batch(1);
        preparation.start("mesh".to_owned(), variant(), made());
        preparation.set_batch(2);
        let (release, held) = mpsc::channel::<()>();
        preparation.start(
            "its pipeline".to_owned(),
            variant(),
            Box::new(move || {
                let _ = held.recv();
                Ok(Prepared::Variant(Box::default()))
            }),
        );
        // The mesh arrives; taking it in rebuilds its node, which asks for
        // the pipeline the later batch is already making.
        while preparation.take_finished(false).is_empty() {
            std::thread::yield_now();
        }
        assert!(preparation.join("its pipeline"));
        assert!(!preparation.join("another"));
        preparation.taken_in();
        assert_eq!(preparation.readout().completed_batch, 0);
        release.send(()).expect("the worker waits");
        assert_eq!(preparation.take_finished(true).len(), 1);
        assert_eq!(preparation.readout().completed_batch, 2);
    }
}
