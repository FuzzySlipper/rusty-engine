//! The bake where no thread can start (a browser module): a worker with a
//! module of its own bakes ([`Baker`]), and messages carry a batch to it and
//! its bricks back. The batch is the one a thread would take, and
//! `run_batch` bakes it there.
//!
//! The worker keeps the BVHs, so a batch carries the triangles of the bricks
//! that rebuild and nothing for the others: a light's change carries the
//! light rows and the probes. Messages are 32-bit words, the size of all
//! that is in them.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use glam::{Mat4, Vec3};
use render_model::IndirectAmbient;

use crate::tables::{Aabb, CpuGeometry};
use crate::Instant;

use super::bake::{ms, BrickBaked, Field};
use super::trace::{Bvh, Sky};
use super::{cells_in, run_batch, Batch, BrickResult, Bricks, Grid, Source};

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
const REBUILT: u32 = 0;
const OUTSIDE: u32 = 1;
const BAKED: u32 = 2;
const DONE: u32 = 3;

/// The renderer's side: the worker, and the batch it was last given.
pub(super) struct Away {
    worker: Box<dyn BakeWorker>,
    /// The last batch's number, which its bricks come back under: what a
    /// batch before it still sends is not wanted.
    number: u32,
    /// The last batch's messages not sent yet.
    meshes: VecDeque<Arc<CpuGeometry>>,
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
        let mut meshes: HashMap<*const CpuGeometry, u32> = HashMap::new();
        self.meshes.clear();
        let mut words = Words::default();
        words.u32s(&[BATCH, self.number]);
        words.grid(&batch.grid);
        words.u32s(&[batch.bounces, u32::from(batch.outside_rebuild)]);
        words.indices(&batch.rebuild);
        words.indices(&batch.bake);
        words.list(&batch.rows);
        words.sky(&batch.sky);
        words.0.push(batch.sources.len() as u32);
        for source in &batch.sources {
            let mesh = *meshes.entry(Arc::as_ptr(&source.cpu)).or_insert_with(|| {
                self.meshes.push_back(source.cpu.clone());
                self.meshes.len() as u32 - 1
            });
            words.source(mesh, source);
        }
        words.0.push(self.meshes.len() as u32);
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
                Some(mesh) => {
                    let mut words = Words::default();
                    words
                        .0
                        .reserve(3 + mesh.positions.len() * 3 + mesh.indices.len());
                    words.0.push(MESH);
                    words.list(bytemuck::cast_slice(&mesh.positions));
                    words.0.push(mesh.indices.len() as u32);
                    words.u32s(&mesh.indices);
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
            // The worker keeps the BVH.
            REBUILT => BrickResult::Blas {
                brick: read.u32() as usize,
                blas: None,
            },
            OUTSIDE => BrickResult::Outside { blas: None },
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
    /// The meshes of the batch to come.
    meshes: Vec<Arc<CpuGeometry>>,
    /// The BVHs of the last batch's bricks by their world cells, and the one
    /// beyond them.
    blas: HashMap<[i64; 3], Arc<Bvh>>,
    outside: Option<Arc<Bvh>>,
    batch: Option<Running>,
}

struct Running {
    number: u32,
    batch: Batch,
    started: Instant,
}

impl Baker {
    /// Takes one message. A batch replaces the one there is.
    pub fn tell(&mut self, message: &[u32]) {
        let mut read = Read(message);
        if read.u32() == MESH {
            let positions = read.u32() as usize / 3;
            let positions = read.values(positions);
            let indices = read.u32() as usize;
            let indices = read.words(indices).to_vec();
            self.meshes
                .push(Arc::new(CpuGeometry { positions, indices }));
            return;
        }
        let number = read.u32();
        let grid = read.grid();
        let bricks = Bricks::of(&grid);
        let (bounces, outside_rebuild) = (read.u32(), read.flag());
        let (mut rebuild, mut bake) = (read.indices(), read.indices());
        // A step takes the last one left.
        rebuild.reverse();
        bake.reverse();
        let rows = read.u32() as usize;
        let rows = read.values(rows);
        let sky = read.sky();
        let mut sources = Vec::new();
        for _ in 0..read.u32() {
            sources.push(read.source());
        }
        // A batch given up before it was all sent left meshes ahead of this
        // one's.
        let own = self.meshes.len() - read.u32() as usize;
        let meshes = std::mem::take(&mut self.meshes);
        let sources = sources
            .into_iter()
            .map(|(mesh, source)| Source {
                cpu: meshes[own + mesh].clone(),
                ..source
            })
            .collect();
        let mut snapshot = Field::new(grid);
        if read.flag() {
            let probes = grid.probes();
            snapshot.sh = read.values(probes);
            snapshot.filled = read.flags(probes);
        }
        let mut kept = std::mem::take(&mut self.blas);
        self.blas = (0..bricks.len())
            .filter_map(|brick| kept.remove_entry(&bricks.cell(brick)))
            .collect();
        self.batch = Some(Running {
            number,
            batch: Batch {
                generation: 0,
                grid,
                bricks,
                bounces,
                rebuild,
                blas: Vec::new(),
                outside: None,
                outside_rebuild,
                sources,
                bake,
                rows,
                sky,
                snapshot: Arc::new(snapshot),
                collect_ms: 0.0,
            },
            started: Instant::now(),
        });
    }

    /// The batch's next piece of work, and the message that says what came
    /// of it; `None` when there is nothing to do.
    pub fn step(&mut self) -> Option<Vec<u32>> {
        let Running {
            number,
            batch,
            started,
        } = self.batch.as_mut()?;
        let mut words = Words(vec![*number]);
        // The piece as a batch of its own.
        let mut piece = Batch {
            rebuild: Vec::new(),
            outside_rebuild: false,
            sources: Vec::new(),
            bake: Vec::new(),
            bricks: batch.bricks.clone(),
            rows: batch.rows.clone(),
            snapshot: batch.snapshot.clone(),
            blas: (0..batch.bricks.len())
                .map(|brick| self.blas.get(&batch.bricks.cell(brick)).cloned())
                .collect(),
            outside: self.outside.clone(),
            ..*batch
        };
        let mut last = false;
        if let Some(brick) = batch.rebuild.pop() {
            let (min, max) = batch.bricks.cell_box(brick);
            piece.rebuild.push(brick);
            piece.sources = batch
                .sources
                .iter()
                .filter(|source| source.touches(min, max))
                .cloned()
                .collect();
        } else if std::mem::take(&mut batch.outside_rebuild) {
            piece.outside_rebuild = true;
            piece.sources = std::mem::take(&mut batch.sources);
        } else if let Some(brick) = batch.bake.pop() {
            piece.bake.push(brick);
        } else {
            last = true;
        }
        run_batch(piece, &mut |result| {
            match result {
                BrickResult::Blas { brick, blas } => {
                    let cell = batch.bricks.cell(brick);
                    match blas {
                        Some(blas) => self.blas.insert(cell, blas),
                        None => self.blas.remove(&cell),
                    };
                    words.u32s(&[REBUILT, brick as u32]);
                }
                BrickResult::Outside { blas } => {
                    self.outside = blas;
                    words.0.push(OUTSIDE);
                }
                BrickResult::Baked { brick, baked } => {
                    words.u32s(&[BAKED, brick as u32, (baked.ms as f32).to_bits()]);
                    words.floats(bytemuck::cast_slice(baked.sh.as_flattened()));
                    words.floats(bytemuck::cast_slice(&baked.opens));
                    words.floats(bytemuck::cast_slice(&baked.exits));
                    words.floats(baked.reach.as_flattened());
                    words.flags(&baked.raw_valid);
                }
                BrickResult::Done { triangles, .. } if last => {
                    words.u32s(&[DONE, (ms(*started) as f32).to_bits(), triangles]);
                }
                BrickResult::Done { .. } => {}
            }
            true
        });
        if last {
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

    fn source(&mut self, mesh: u32, source: &Source) {
        self.u32s(&[mesh, source.first as u32, source.end as u32]);
        self.floats(&source.model.to_cols_array());
        for vector in [
            source.albedo,
            source.emission,
            source.bounds.min,
            source.bounds.max,
        ] {
            self.floats(&vector.to_array());
        }
        self.flags(&[source.mirrored, source.two_sided]);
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

    /// A source without its mesh, and which of the batch's meshes it is.
    fn source(&mut self) -> (usize, Source) {
        let (mesh, first, end) = (self.u32(), self.u32(), self.u32());
        let model = [(); 16].map(|()| self.f32());
        let (albedo, emission) = (self.vec3(), self.vec3());
        let bounds = Aabb {
            min: self.vec3(),
            max: self.vec3(),
        };
        let source = Source {
            cpu: Arc::default(),
            first: first as usize,
            end: end as usize,
            model: Mat4::from_cols_array(&model),
            mirrored: self.flag(),
            albedo,
            emission,
            two_sided: self.flag(),
            bounds,
        };
        (mesh as usize, source)
    }
}

#[cfg(test)]
mod tests {
    use render_model::IndirectLightDescriptor;

    use super::super::{Volume, LIGHT_ROW};
    use super::*;

    /// The worker in the same process.
    #[derive(Default)]
    struct Beside(Baker);

    impl BakeWorker for Beside {
        fn send(&mut self, message: &[u32]) {
            self.0.tell(message);
        }

        fn take(&mut self) -> Option<Vec<u32>> {
            self.0.step()
        }
    }

    /// A room with a floor and a lit corner, sampled by a volume of several
    /// bricks, and a wall beyond them.
    fn room() -> Batch {
        let quad = |corners: [Vec3; 4], albedo: Vec3, emission: Vec3| {
            let mut bounds = Aabb::EMPTY;
            for corner in corners {
                bounds.include(corner);
            }
            Source {
                cpu: Arc::new(CpuGeometry {
                    positions: corners.to_vec(),
                    indices: vec![0, 1, 2, 0, 2, 3],
                }),
                first: 0,
                end: 6,
                model: Mat4::IDENTITY,
                mirrored: false,
                albedo,
                emission,
                two_sided: false,
                bounds,
            }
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
        let work = volume.take_work().expect("a new volume");
        let mut lamp = [0.0_f32; LIGHT_ROW];
        lamp[..8].copy_from_slice(&[9.0, 8.0, 6.0, 3.0, 1.0, 3.0, 1.0, 12.0]);
        lamp[11] = 2.0;
        Batch {
            generation: 1,
            grid: volume.grid,
            bricks: volume.bricks.clone(),
            bounces: 2,
            rebuild: work.rebuild,
            blas: vec![None; volume.bricks.len()],
            outside: None,
            outside_rebuild: work.outside,
            sources,
            bake: work.bake,
            rows: lamp.to_vec(),
            sky: Sky {
                uniform: Vec3::new(0.2, 0.3, 0.5),
                ..Sky::NONE
            },
            snapshot: Arc::new(volume.field.clone()),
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
                BrickResult::Blas { .. } | BrickResult::Outside { .. } => {}
            }
        }
        (bricks, ended.expect("the batch ended"))
    }

    fn away(away: &mut Away, batch: Batch) -> (Vec<(usize, Vec<u32>)>, u32) {
        away.start(batch);
        bits(std::iter::from_fn(|| away.take()))
    }

    #[test]
    fn a_worker_bakes_what_the_threads_bake_and_keeps_the_triangles() {
        let mut blas = room().blas;
        let mut outside = None;
        let mut results = Vec::new();
        run_batch(room(), &mut |result| {
            match &result {
                BrickResult::Blas { brick, blas: built } => blas[*brick] = built.clone(),
                BrickResult::Outside { blas } => outside = blas.clone(),
                _ => {}
            }
            results.push(result);
            true
        });
        let threads = bits(results.into_iter());
        assert_eq!(threads.0.len(), room().bricks.len());
        let mut worker = Away::with(Box::<Beside>::default());
        // A batch given up after its first brick leaves nothing behind.
        worker.start(room());
        assert!(worker.take().is_some());
        assert_eq!(away(&mut worker, room()), threads);

        // The lamp goes out: no triangle crosses again.
        let dark = |blas, outside| Batch {
            rebuild: Vec::new(),
            outside_rebuild: false,
            sources: Vec::new(),
            rows: Vec::new(),
            blas,
            outside,
            ..room()
        };
        let mut results = Vec::new();
        run_batch(dark(blas, outside), &mut |result| {
            results.push(result);
            true
        });
        let threads_dark = bits(results.into_iter());
        assert_ne!(threads_dark.0, threads.0);
        assert_eq!(away(&mut worker, dark(Vec::new(), None)), threads_dark);
    }
}
