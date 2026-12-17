//! The bake where no thread can start (a browser module): a worker with a
//! module of its own bakes ([`Baker`]), and messages carry a batch to it and
//! its bricks back. The batch is the one a thread would take, and
//! `run_batch` bakes it there.
//!
//! The worker keeps the meshes' trees, so a mesh's triangles cross once, and
//! a batch carries where its parts are, the light rows and the probes. A mesh
//! that a batch has no part of is gone there too. Messages are 32-bit words,
//! the size of all that is in them.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use glam::{Mat4, Vec3};
use render_model::IndirectAmbient;

use crate::Instant;

use super::bake::{ms, BrickBaked, Field};
use super::trace::{MeshTree, MeshTrees, Placed, Scene, Sky};
use super::{cells_in, Batch, BrickResult, Bricks, Grid, MeshRange, Source};

/// How long a frame hands a batch's meshes over for; the next frame goes on.
const HAND_OVER: Duration = Duration::from_millis(2);

/// A worker that bakes: a [`Baker`] and the messages to and from it.
/// Dropping it ends the worker.
pub trait BakeWorker: Send {
    fn send(&mut self, message: &[u32]);
    /// The next message it sent.
    fn take(&mut self) -> Option<Vec<u32>>;
}

static START: OnceLock<fn() -> Box<dyn BakeWorker>> = OnceLock::new();

/// Bakes every indirect light volume in a worker that `start` makes instead
/// of on a thread: for a host whose module can start none.
pub fn bake_indirect_light_in(start: fn() -> Box<dyn BakeWorker>) {
    let _ = START.set(start);
}

// What a message to the worker starts with.
const MESH: u32 = 0;
const BATCH: u32 = 1;
// What a message from it starts with, after its batch's number.
const BAKED: u32 = 0;
const DONE: u32 = 1;

/// The renderer's side: the worker, and the batch it was last given.
pub(super) struct Away {
    worker: Box<dyn BakeWorker>,
    /// The last batch's number, which its bricks come back under: what a
    /// batch before it still sends is not wanted.
    number: u32,
    /// What the last batch's meshes are called in the messages, and what the
    /// next new one will be.
    names: HashMap<MeshRange, u32>,
    next: u32,
    /// The last batch's messages not sent yet.
    meshes: VecDeque<(u32, Source)>,
    batch: Option<Vec<u32>>,
    bricks: Bricks,
    collect_ms: f64,
}

impl Away {
    /// The worker the host has for bakes, if it has one.
    pub fn new() -> Option<Self> {
        Some(Self::with(START.get()?()))
    }

    fn with(worker: Box<dyn BakeWorker>) -> Self {
        Self {
            worker,
            number: 0,
            names: HashMap::new(),
            next: 0,
            meshes: VecDeque::new(),
            batch: None,
            bricks: Bricks {
                b0: [0; 3],
                nb: [0; 3],
                ranges: Vec::new(),
            },
            collect_ms: 0.0,
        }
    }

    /// Gives the worker `batch` in place of the one it has, over the next
    /// calls of [`Self::take`].
    pub fn start(&mut self, batch: Batch) {
        self.number = self.number.wrapping_add(1);
        let mut had = std::mem::take(&mut self.names);
        // The worker never got these.
        for (_, source) in self.meshes.drain(..) {
            had.remove(&source.range());
        }
        let mut words = Words::default();
        words.u32s(&[BATCH, self.number]);
        words.grid(&batch.grid);
        words.0.push(batch.bounces);
        words.indices(&batch.bake);
        words.list(&batch.rows);
        words.sky(&batch.sky);
        let count = batch.sources.iter().flatten().count();
        words.0.push(count as u32);
        for source in batch.sources.iter().flatten() {
            let range = source.range();
            let name = *self.names.entry(range).or_insert_with_key(|range| {
                had.remove(range).unwrap_or_else(|| {
                    self.next = self.next.wrapping_add(1);
                    self.meshes.push_back((self.next, source.clone()));
                    self.next
                })
            });
            words.part(name, &source.placed);
        }
        // Only a second bounce reads the probes there are.
        let bounced = batch.bounces > 1;
        words.0.push(u32::from(bounced));
        if bounced {
            words.floats(bytemuck::cast_slice(batch.snapshot.sh.as_flattened()));
            words.flags(&batch.snapshot.filled);
        }
        self.batch = Some(words.0);
        self.bricks = batch.bricks;
        self.collect_ms = batch.collect_ms;
    }

    /// Sends what is left of the batch, a frame's worth, and answers the
    /// next of its results.
    pub fn take(&mut self) -> Option<BrickResult> {
        let started = Instant::now();
        while self.batch.is_some() && started.elapsed() < HAND_OVER {
            match self.meshes.pop_front() {
                Some((name, source)) => {
                    let mut words = Words(vec![MESH, name]);
                    words.0.reserve((source.end - source.first) as usize * 3);
                    for corners in source.corners() {
                        words.floats(bytemuck::cast_slice(&corners));
                    }
                    self.worker.send(&words.0);
                }
                None => {
                    if let Some(batch) = self.batch.take() {
                        self.worker.send(&batch);
                    }
                }
            }
        }
        loop {
            let message = self.worker.take()?;
            let mut read = Read(&message);
            if read.u32() == self.number {
                return Some(self.result(&mut read));
            }
        }
    }

    fn result(&self, read: &mut Read) -> BrickResult {
        match read.u32() {
            BAKED => {
                let brick = read.u32() as usize;
                let probes = cells_in(self.bricks.ranges[brick]).len();
                BrickResult::Baked {
                    brick,
                    baked: BrickBaked {
                        ms: f64::from(read.f32()),
                        sh: read.values(probes),
                        opens: read.values(probes),
                        exits: read.values(probes),
                        reach: read.values(probes),
                        raw_valid: read.flags(probes),
                    },
                }
            }
            _ => BrickResult::Done {
                ms: self.collect_ms + f64::from(read.f32()),
                triangles: read.u32(),
            },
        }
    }
}

/// The worker's side: bakes the batches it is told, a brick a step, so that
/// the worker can take a newer batch in between.
#[derive(Default)]
pub struct Baker {
    /// The trees of the meshes it was told, by their names.
    trees: MeshTrees<u32>,
    batch: Option<Running>,
}

struct Running {
    number: u32,
    batch: Batch,
    scene: Scene,
    started: Instant,
}

impl Baker {
    /// Takes one message. A batch replaces the one there is.
    pub fn tell(&mut self, message: &[u32]) {
        let mut read = Read(message);
        if read.u32() == MESH {
            let name = read.u32();
            let corners: Vec<[Vec3; 3]> = read.values(read.0.len() / 9);
            self.trees.insert(name, MeshTree::over(corners.into_iter()));
            return;
        }
        let started = Instant::now();
        let number = read.u32();
        let grid = read.grid();
        let (bounces, mut bake) = (read.u32(), read.indices());
        // A step takes the last one left.
        bake.reverse();
        let rows = read.u32() as usize;
        let rows = read.values(rows);
        let sky = read.sky();
        let parts: Vec<_> = (0..read.u32()).map(|_| read.part()).collect();
        self.trees.keep(parts.iter(), |(name, _)| *name);
        let scene = Scene::new(
            (parts.iter()).filter_map(|(name, placed)| Some((self.trees.get(name)?, *placed))),
        );
        let mut snapshot = Field::new(grid);
        if read.flag() {
            let probes = grid.probes();
            snapshot.sh = read.values(probes);
            snapshot.filled = read.flags(probes);
        }
        self.batch = Some(Running {
            number,
            batch: Batch {
                generation: 0,
                grid,
                bricks: Bricks::of(&grid),
                bounces,
                sources: Arc::default(),
                bake,
                rows,
                sky,
                snapshot: Arc::new(snapshot),
                collect_ms: 0.0,
            },
            scene,
            started,
        });
    }

    /// The batch's next brick, or its end, as the message that says so;
    /// `None` when there is nothing to do.
    pub fn step(&mut self) -> Option<Vec<u32>> {
        let Running {
            number,
            batch,
            scene,
            started,
        } = self.batch.as_mut()?;
        let mut words = Words(vec![*number]);
        if let Some(brick) = batch.bake.pop() {
            let baked = batch.bake_bricks(scene, &[brick]).remove(0);
            words.u32s(&[BAKED, brick as u32, (baked.ms as f32).to_bits()]);
            words.floats(bytemuck::cast_slice(baked.sh.as_flattened()));
            words.floats(bytemuck::cast_slice(&baked.opens));
            words.floats(bytemuck::cast_slice(&baked.exits));
            words.floats(baked.reach.as_flattened());
            words.flags(&baked.raw_valid);
        } else {
            let triangles = scene.triangles() as u32;
            words.u32s(&[DONE, (ms(*started) as f32).to_bits(), triangles]);
            self.batch = None;
        }
        Some(words.0)
    }
}

/// A message being written.
#[derive(Default)]
struct Words(Vec<u32>);

impl Words {
    fn u32s(&mut self, values: &[u32]) {
        self.0.extend_from_slice(values);
    }

    fn floats(&mut self, values: &[f32]) {
        self.u32s(bytemuck::cast_slice(values));
    }

    /// Floats after their count.
    fn list(&mut self, values: &[f32]) {
        self.0.push(values.len() as u32);
        self.floats(values);
    }

    fn indices(&mut self, values: &[usize]) {
        self.0.push(values.len() as u32);
        self.0.extend(values.iter().map(|value| *value as u32));
    }

    fn flags(&mut self, values: &[bool]) {
        self.0.extend(values.iter().map(|value| u32::from(*value)));
    }

    fn grid(&mut self, grid: &Grid) {
        self.floats(&grid.min.to_array());
        self.floats(&[grid.spacing]);
        self.u32s(&grid.dims);
        self.0
            .push(u32::from(grid.ambient == IndirectAmbient::Floor));
    }

    fn sky(&mut self, sky: &Sky) {
        for colour in [sky.uniform, sky.a, sky.b] {
            self.floats(&colour.to_array());
        }
        self.flags(&[sky.harmonics.is_some()]);
        self.floats(bytemuck::cast_slice(&sky.harmonics.unwrap_or_default()));
    }

    fn part(&mut self, mesh: u32, placed: &Placed) {
        self.0.push(mesh);
        self.floats(&placed.model.to_cols_array());
        self.floats(&placed.albedo.to_array());
        self.floats(&placed.emission.to_array());
        self.flags(&[placed.two_sided]);
    }
}

/// A message being read, in the order [`Words`] wrote it.
struct Read<'a>(&'a [u32]);

impl<'a> Read<'a> {
    fn words(&mut self, count: usize) -> &'a [u32] {
        let (words, rest) = self.0.split_at(count);
        self.0 = rest;
        words
    }

    /// `count` values made of floats.
    fn values<T: bytemuck::Pod>(&mut self, count: usize) -> Vec<T> {
        let words = self.words(count * size_of::<T>() / size_of::<u32>());
        bytemuck::cast_slice(words).to_vec()
    }

    fn u32(&mut self) -> u32 {
        self.words(1)[0]
    }

    fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }

    fn vec3(&mut self) -> Vec3 {
        Vec3::new(self.f32(), self.f32(), self.f32())
    }

    fn flag(&mut self) -> bool {
        self.u32() != 0
    }

    fn flags(&mut self, count: usize) -> Vec<bool> {
        self.words(count).iter().map(|word| *word != 0).collect()
    }

    fn indices(&mut self) -> Vec<usize> {
        let count = self.u32() as usize;
        self.words(count)
            .iter()
            .map(|word| *word as usize)
            .collect()
    }

    fn grid(&mut self) -> Grid {
        Grid {
            min: self.vec3(),
            spacing: self.f32(),
            dims: [self.u32(), self.u32(), self.u32()],
            ambient: if self.flag() {
                IndirectAmbient::Floor
            } else {
                IndirectAmbient::Sky
            },
        }
    }

    fn sky(&mut self) -> Sky {
        let (uniform, a, b) = (self.vec3(), self.vec3(), self.vec3());
        let lit = self.flag();
        let harmonics = [(); 9].map(|()| self.vec3());
        Sky {
            uniform,
            a,
            b,
            harmonics: lit.then_some(harmonics),
        }
    }

    /// A part: its mesh's name, where it is and its surface.
    fn part(&mut self) -> (u32, Placed) {
        let mesh = self.u32();
        let model = [(); 16].map(|()| self.f32());
        let placed = Placed {
            model: Mat4::from_cols_array(&model),
            albedo: self.vec3(),
            emission: self.vec3(),
            two_sided: self.flag(),
        };
        (mesh, placed)
    }
}

#[cfg(test)]
mod tests {
    use render_model::IndirectLightDescriptor;

    use std::sync::Mutex;

    use super::super::{run_batch, Volume, LIGHT_ROW};
    use crate::tables::CpuGeometry;

    use super::*;

    /// A room with a floor and a lit corner, sampled by a volume of several
    /// bricks, and a wall beyond them.
    fn room() -> Batch {
        let quad = |corners: [Vec3; 4], albedo: Vec3, emission: Vec3| Source {
            cpu: Arc::new(CpuGeometry {
                positions: corners.to_vec(),
                indices: vec![0, 1, 2, 0, 2, 3],
            }),
            pose: None,
            first: 0,
            end: 6,
            placed: Placed {
                model: Mat4::IDENTITY,
                albedo,
                emission,
                two_sided: false,
            },
        };
        let grey = Vec3::splat(0.6);
        let sources = vec![
            quad(
                [
                    Vec3::new(-20.0, 0.0, 20.0),
                    Vec3::new(20.0, 0.0, 20.0),
                    Vec3::new(20.0, 0.0, -20.0),
                    Vec3::new(-20.0, 0.0, -20.0),
                ],
                grey,
                Vec3::ZERO,
            ),
            quad(
                [
                    Vec3::new(-4.0, 0.0, -6.0),
                    Vec3::new(4.0, 0.0, -6.0),
                    Vec3::new(4.0, 5.0, -6.0),
                    Vec3::new(-4.0, 5.0, -6.0),
                ],
                Vec3::new(0.8, 0.2, 0.1),
                Vec3::new(0.5, 0.0, 0.0),
            ),
            quad(
                [
                    Vec3::new(-60.0, -5.0, -70.0),
                    Vec3::new(60.0, -5.0, -70.0),
                    Vec3::new(60.0, 40.0, -70.0),
                    Vec3::new(-60.0, 40.0, -70.0),
                ],
                grey,
                Vec3::ZERO,
            ),
        ];
        let mut volume = Volume::new(IndirectLightDescriptor {
            bounces: 2,
            center: [0.0, 2.0, 0.0],
            extent: [10.0, 4.0, 10.0],
            spacing: 2.0,
            ambient: IndirectAmbient::Sky,
        });
        let bake = volume.take_work().expect("a new volume");
        let mut lamp = [0.0_f32; LIGHT_ROW];
        lamp[..8].copy_from_slice(&[9.0, 8.0, 6.0, 3.0, 1.0, 3.0, 1.0, 12.0]);
        lamp[11] = 2.0;
        Batch {
            generation: 1,
            grid: volume.grid,
            bricks: volume.bricks.clone(),
            bounces: 2,
            sources: Arc::new(sources.into_iter().map(Some).collect()),
            bake,
            rows: lamp.to_vec(),
            sky: Sky {
                uniform: Vec3::new(0.2, 0.3, 0.5),
                ..Sky::NONE
            },
            snapshot: volume.field.clone(),
            collect_ms: 0.0,
        }
    }

    /// Each baked brick's bits in the order it arrived, and the triangles
    /// the batch ended with.
    fn bits(results: impl Iterator<Item = BrickResult>) -> (Vec<(usize, Vec<u32>)>, u32) {
        let mut bricks = Vec::new();
        let mut ended = None;
        for result in results {
            assert!(ended.is_none());
            match result {
                BrickResult::Baked { brick, baked } => {
                    let mut words = Words::default();
                    words.floats(bytemuck::cast_slice(baked.sh.as_flattened()));
                    words.floats(bytemuck::cast_slice(&baked.opens));
                    words.floats(bytemuck::cast_slice(&baked.exits));
                    words.floats(baked.reach.as_flattened());
                    words.flags(&baked.raw_valid);
                    bricks.push((brick, words.0));
                }
                BrickResult::Done { triangles, .. } => ended = Some(triangles),
            }
        }
        (bricks, ended.expect("the batch ended"))
    }

    fn away(away: &mut Away, batch: Batch) -> (Vec<(usize, Vec<u32>)>, u32) {
        away.start(batch);
        bits(std::iter::from_fn(|| away.take()))
    }

    /// The glowing wall of [`room`].
    fn wall(batch: &mut Batch) -> &mut Source {
        Arc::make_mut(&mut batch.sources)[1]
            .as_mut()
            .expect("a wall")
    }

    fn on_threads(batch: Batch) -> (Vec<(usize, Vec<u32>)>, u32) {
        let mut results = Vec::new();
        run_batch(batch, &Mutex::default(), &mut |result| {
            results.push(result);
            true
        });
        bits(results.into_iter())
    }

    /// The worker in the same process, which the test can look into.
    #[derive(Default, Clone)]
    struct Seen(Arc<Mutex<Told>>);

    #[derive(Default)]
    struct Told {
        baker: Baker,
        meshes: usize,
    }

    impl Seen {
        /// The meshes it was sent so far, and the trees it has.
        fn counts(&self) -> (usize, usize) {
            let told = self.0.lock().expect("told");
            (told.meshes, told.baker.trees.len())
        }
    }

    impl BakeWorker for Seen {
        fn send(&mut self, message: &[u32]) {
            let mut told = self.0.lock().expect("told");
            told.meshes += usize::from(message[0] == MESH);
            told.baker.tell(message);
        }

        fn take(&mut self) -> Option<Vec<u32>> {
            self.0.lock().expect("told").baker.step()
        }
    }

    #[test]
    fn a_worker_bakes_what_the_threads_bake_and_gets_each_mesh_once() {
        let lit = room();
        let (dark, moved) = (
            Batch {
                rows: Vec::new(),
                ..lit.clone()
            },
            {
                let mut moved = lit.clone();
                wall(&mut moved).placed.model = Mat4::from_translation(Vec3::new(3.0, 0.0, 2.0));
                moved
            },
        );
        let baked = [&lit, &dark, &moved].map(|batch| on_threads(batch.clone()));
        assert_eq!(baked[0].0.len(), lit.bricks.len());
        assert_ne!(baked[0].0, baked[1].0);
        assert_ne!(baked[0].0, baked[2].0);

        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        // A batch given up after its first brick leaves nothing behind.
        renderer.start(lit.clone());
        assert!(renderer.take().is_some());
        for (batch, baked) in [&lit, &dark, &moved].into_iter().zip(baked) {
            assert_eq!(away(&mut renderer, batch.clone()), baked);
            assert_eq!(worker.counts(), (3, 3));
        }
    }

    /// The player travels: each batch has parts of a new mesh and none of an
    /// old one's.
    #[test]
    fn a_mesh_no_part_draws_any_more_goes_from_the_worker() {
        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        let mut batch = room();
        for sent in 3..10 {
            assert_eq!(
                away(&mut renderer, batch.clone()),
                on_threads(batch.clone())
            );
            assert_eq!(worker.counts(), (sent, 3));
            let wall = wall(&mut batch);
            let cpu = &wall.cpu;
            wall.cpu = Arc::new(CpuGeometry {
                positions: cpu.positions.clone(),
                indices: cpu.indices.clone(),
            });
        }
        // A batch replaced before its mesh was sent: the next one sends it.
        renderer.start(batch.clone());
        assert_eq!(worker.counts(), (9, 3));
        assert_eq!(away(&mut renderer, batch.clone()), on_threads(batch));
        assert_eq!(worker.counts(), (10, 3));
    }
}
