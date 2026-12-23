//! The bake where no thread can start (a browser module): a worker with a
//! module of its own bakes ([`Baker`]), and messages carry a batch to it and
//! its bricks back. The batch is the one a thread would take, and
//! `run_batch` bakes it there.
//!
//! The worker keeps the meshes' trees, so a mesh's triangles cross once, and
//! a batch carries where its parts are and the light rows. A mesh that a
//! batch has no part of is gone there too. The worker also keeps the probes
//! as its last batch left them, which are the renderer's once it has taken
//! that batch to its end; otherwise (a new or moved volume, a batch given
//! up) they cross again, a piece a message. Messages are 32-bit words, the
//! size of all that is in them.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use glam::{Mat4, Vec3};
use render_model::IndirectAmbient;

use crate::Instant;

use super::bake::{ms, Block, BrickBaked, Field, Fill, Settled};
use super::trace::{MeshTree, MeshTrees, Placed, Scene, Sky};
use super::{cells_in, Batch, BrickResult, Bricks, Grid, MeshRange, Run, Source};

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
const PROBES: u32 = 2;
/// Probes a message of them carries: a few hundred kilobytes, so that the
/// hand-over can stop between two. A test's small volume crosses in several.
const PIECE: usize = if cfg!(test) { 100 } else { 8192 };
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
    /// The last batch's messages not sent yet: its meshes, the probes it
    /// starts from and the first of them to send next, and the batch.
    meshes: VecDeque<(u32, Source)>,
    probes: Option<(Arc<Field>, usize)>,
    batch: Option<Vec<u32>>,
    /// The worker holds the probes the renderer has: it was told no field
    /// since its last batch, which the renderer took to its end.
    held: bool,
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
            probes: None,
            batch: None,
            held: false,
            bricks: Bricks {
                b0: [0; 3],
                nb: [0; 3],
                ranges: Vec::new(),
            },
            collect_ms: 0.0,
        }
    }

    /// The renderer's probes changed other than by following the worker:
    /// the next batch sends them.
    pub fn forget(&mut self) {
        self.held = false;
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
        words.0.push(u32::from(batch.compact));
        let held = std::mem::take(&mut self.held);
        words.flags(&[held]);
        self.probes = (!held).then(|| (batch.snapshot.clone(), 0));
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
                    words
                        .0
                        .reserve(source.cpu.range(source.first, source.count).len() * 3);
                    for corners in source.corners() {
                        words.floats(bytemuck::cast_slice(&corners));
                    }
                    self.worker.send(&words.0);
                }
                None => match &mut self.probes {
                    Some((field, first)) => {
                        let end = (*first + PIECE).min(field.grid.probes());
                        let mut words = Words(vec![PROBES, *first as u32]);
                        words.grid(&field.grid);
                        words.probes(field, *first..end);
                        *first = end;
                        if end == field.grid.probes() {
                            // The renderer's alone again before a brick comes.
                            self.probes = None;
                        }
                        self.worker.send(&words.0);
                    }
                    None => {
                        if let Some(batch) = self.batch.take() {
                            self.worker.send(&batch);
                        }
                    }
                },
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

    fn result(&mut self, read: &mut Read) -> BrickResult {
        match read.u32() {
            BAKED => BrickResult::Baked(read.settled(&self.bricks)),
            _ => {
                // The renderer follows every brick it took.
                self.held = true;
                BrickResult::Done {
                    ms: self.collect_ms + f64::from(read.f32()),
                    triangles: read.u32(),
                }
            }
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
    /// The probes as its last batch left them, and those being sent.
    held: Option<Field>,
    sent: Option<Field>,
}

struct Running {
    number: u32,
    run: Run,
    scene: Scene,
    started: Instant,
}

impl Baker {
    /// Takes one message. A batch replaces the one there is.
    pub fn tell(&mut self, message: &[u32]) {
        let mut read = Read(message);
        match read.u32() {
            MESH => {
                let name = read.u32();
                let corners: Vec<[Vec3; 3]> = read.values(read.0.len() / 9);
                self.trees.insert(name, MeshTree::over(corners.into_iter()));
                return;
            }
            PROBES => {
                let first = read.u32() as usize;
                let grid = read.grid();
                if first == 0 {
                    self.sent = Some(Field::new(grid));
                }
                let field = self.sent.as_mut().expect("the probes' first piece");
                read.probes(field, first);
                return;
            }
            _ => {}
        }
        let started = Instant::now();
        let number = read.u32();
        let grid = read.grid();
        let (bounces, bake) = (read.u32(), read.indices());
        let rows = read.u32() as usize;
        let rows = read.values(rows);
        let sky = read.sky();
        let parts: Vec<_> = (0..read.u32()).map(|_| read.part()).collect();
        self.trees.keep(parts.iter(), |(name, _)| *name);
        let scene = Scene::new(
            (parts.iter()).filter_map(|(name, placed)| Some((self.trees.get(name)?, *placed))),
        );
        let compact = read.flag();
        let field = if read.flag() {
            self.held.take()
        } else {
            self.held = None;
            self.sent.take()
        };
        let field = field.expect("the probes the batch starts from");
        self.batch = Some(Running {
            number,
            run: Run::new(Batch {
                generation: 0,
                grid,
                bricks: Bricks::of(&grid),
                bounces,
                sources: Arc::default(),
                bake,
                rows,
                sky,
                snapshot: Arc::new(field),
                compact,
                collect_ms: 0.0,
            }),
            scene,
            started,
        });
    }

    /// The batch's next bricks, or its end, as the message that says so;
    /// `None` when there is nothing to do.
    pub fn step(&mut self) -> Option<Vec<u32>> {
        let Running {
            number,
            run,
            scene,
            started,
        } = self.batch.as_mut()?;
        let mut words = Words(vec![*number]);
        if let Some(settled) = run.next(scene) {
            words.0.push(BAKED);
            words.settled(&settled);
        } else {
            let triangles = scene.triangles() as u32;
            words.u32s(&[DONE, (ms(*started) as f32).to_bits(), triangles]);
            self.held = self.batch.take().map(|running| running.run.field);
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

    fn settled(&mut self, settled: &Settled) {
        self.0.push(settled.bricks.len() as u32);
        for (brick, baked) in &settled.bricks {
            self.u32s(&[*brick as u32, (baked.ms as f32).to_bits()]);
            self.floats(bytemuck::cast_slice(baked.sh.as_flattened()));
            self.floats(bytemuck::cast_slice(&baked.opens));
            self.floats(bytemuck::cast_slice(&baked.exits));
            self.floats(baked.reach.as_flattened());
            self.flags(&baked.raw_valid);
        }
        self.0.push(settled.fills.len() as u32);
        for fill in &settled.fills {
            self.u32s(&[fill.index, u32::from(fill.ring)]);
            self.floats(bytemuck::cast_slice(&fill.sh));
        }
        self.0.push(settled.blocks.len() as u32);
        for Block { range, texels } in &settled.blocks {
            self.u32s(range.as_flattened());
            self.0.push(texels.len() as u32 / 2);
            let pairs = texels.as_chunks::<2>().0.iter();
            self.0
                .extend(pairs.map(|pair| bytemuck::cast::<[u16; 2], u32>(*pair)));
        }
    }

    /// The probes `range` of `field`.
    fn probes(&mut self, field: &Field, range: std::ops::Range<usize>) {
        self.floats(bytemuck::cast_slice(field.sh[range.clone()].as_flattened()));
        (self.0).extend(
            field.ring[range.clone()]
                .iter()
                .map(|ring| u32::from(*ring)),
        );
        self.flags(&field.raw_valid[range.clone()]);
        self.floats(bytemuck::cast_slice(&field.opens[range.clone()]));
        self.floats(bytemuck::cast_slice(&field.exits[range.clone()]));
        self.floats(field.reach[range].as_flattened());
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

    /// Probes from `first` on into `field`, as many as there are.
    fn probes(&mut self, field: &mut Field, first: usize) {
        let words = 12 + 1 + 1 + 3 + 3 + 3;
        let range = first..first + self.0.len() / words;
        let count = range.len();
        field.sh[range.clone()].copy_from_slice(&self.values(count));
        let rings = self.words(count).iter().map(|ring| *ring as u8);
        (field.ring[range.clone()].iter_mut())
            .zip(rings)
            .for_each(|(to, ring)| *to = ring);
        field.raw_valid[range.clone()].copy_from_slice(&self.flags(count));
        field.opens[range.clone()].copy_from_slice(&self.values(count));
        field.exits[range.clone()].copy_from_slice(&self.values(count));
        field.reach[range].copy_from_slice(&self.values(count));
    }

    fn settled(&mut self, bricks: &Bricks) -> Settled {
        Settled {
            bricks: (0..self.u32())
                .map(|_| {
                    let brick = self.u32() as usize;
                    let probes = cells_in(bricks.ranges[brick]).len();
                    let baked = BrickBaked {
                        ms: f64::from(self.f32()),
                        sh: self.values(probes),
                        opens: self.values(probes),
                        exits: self.values(probes),
                        reach: self.values(probes),
                        raw_valid: self.flags(probes),
                    };
                    (brick, baked)
                })
                .collect(),
            fills: (0..self.u32())
                .map(|_| Fill {
                    index: self.u32(),
                    ring: self.u32() as u8,
                    sh: [(); 4].map(|()| self.vec3()),
                })
                .collect(),
            blocks: (0..self.u32())
                .map(|_| {
                    let range = [(); 3].map(|()| [self.u32(), self.u32()]);
                    let pairs = self.u32() as usize;
                    Block {
                        range,
                        texels: bytemuck::cast_slice(self.words(pairs)).to_vec(),
                    }
                })
                .collect(),
        }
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
    use crate::animated::SkinnedPose;
    use crate::tables::CpuGeometry;

    use super::*;

    /// A room with a floor and a lit corner, sampled by a volume of several
    /// bricks, and a wall beyond them.
    fn room() -> Batch {
        let quad = |corners: [Vec3; 4], albedo: Vec3, emission: Vec3| Source {
            cpu: Arc::new(CpuGeometry::new(corners.to_vec(), vec![0, 1, 2, 0, 2, 3])),
            pose: None,
            first: 0,
            count: 6,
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
            compact: false,
            collect_ms: 0.0,
        }
    }

    /// The bricks of a batch in the order they came, the light they leave
    /// `grid` with, and the triangles the batch ended with.
    type Came = (Vec<usize>, Vec<u32>, u32);

    fn came(batch: &Batch, results: impl Iterator<Item = BrickResult>) -> Came {
        followed(batch, results).0
    }

    /// What [`came`] says, and the probes the renderer has after it.
    fn followed(batch: &Batch, results: impl Iterator<Item = BrickResult>) -> (Came, Field) {
        let mut field = Field::clone(&batch.snapshot);
        let mut bricks = Vec::new();
        let mut ended = None;
        for result in results {
            assert!(ended.is_none());
            match result {
                BrickResult::Baked(settled) => {
                    field.follow(&batch.bricks, &settled);
                    for Block { range, texels } in &settled.blocks {
                        // Not their values: the field may hold later ones,
                        // of a brick beside these.
                        assert_eq!(texels.len(), cells_in(*range).len() * 16);
                    }
                    bricks.extend(settled.bricks.iter().map(|(brick, _)| *brick));
                }
                BrickResult::Done { triangles, .. } => ended = Some(triangles),
            }
        }
        let mut words = Words::default();
        words.floats(bytemuck::cast_slice(field.sh.as_flattened()));
        words
            .0
            .extend(field.ring.iter().map(|ring| u32::from(*ring)));
        words.floats(bytemuck::cast_slice(&field.opens));
        words.floats(bytemuck::cast_slice(&field.exits));
        words.floats(field.reach.as_flattened());
        let ended = ended.expect("the batch ended");
        ((bricks, words.0, ended), field)
    }

    fn away(away: &mut Away, batch: Batch) -> Came {
        away.start(batch.clone());
        came(&batch, taken(away))
    }

    /// The next result, over as many frames as the hand-over takes: a busy
    /// machine may end a frame's share before the batch is sent.
    fn next(away: &mut Away) -> BrickResult {
        (0..100_000)
            .find_map(|_| away.take())
            .expect("a result within 100,000 frames")
    }

    /// The batch's results to its end.
    fn taken(away: &mut Away) -> impl Iterator<Item = BrickResult> + '_ {
        let mut ended = false;
        std::iter::from_fn(move || {
            (!ended).then(|| {
                let result = next(away);
                ended = matches!(result, BrickResult::Done { .. });
                result
            })
        })
    }

    /// The glowing wall of [`room`].
    fn wall(batch: &mut Batch) -> &mut Source {
        Arc::make_mut(&mut batch.sources)[1]
            .as_mut()
            .expect("a wall")
    }

    fn on_threads(batch: Batch) -> Came {
        let mut results = Vec::new();
        run_batch(batch.clone(), &Mutex::default(), &mut |result| {
            results.push(result);
            true
        });
        came(&batch, results.into_iter())
    }

    /// A character that stands still keeps its tree from batch to batch, and
    /// one in a new pose gets a new one in its place.
    #[test]
    fn a_skinned_mesh_keeps_its_tree_until_its_pose_changes() {
        let mut batch = room();
        let pose = |batch: &mut Batch, x: f32| {
            let wall = wall(batch);
            let corners = [0, 1, 2, 3].map(|at| wall.cpu.positions[at].to_array());
            let joint = Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
            wall.pose = Some(Arc::new(SkinnedPose::of_square(corners, joint)));
        };
        pose(&mut batch, 0.0);
        let trees = Mutex::default();
        let tree_after = |mut batch: Batch| {
            let range = wall(&mut batch).range();
            run_batch(batch, &trees, &mut |_| true);
            let trees = trees.lock().expect("trees");
            assert_eq!(trees.len(), 3);
            trees.get(&range).expect("the wall's")
        };
        let first = tree_after(batch.clone());
        let relit = Batch {
            rows: Vec::new(),
            ..batch.clone()
        };
        assert!(Arc::ptr_eq(&first, &tree_after(relit)));
        pose(&mut batch, 2.0);
        assert!(!Arc::ptr_eq(&first, &tree_after(batch)));
    }

    /// The worker in the same process, which the test can look into.
    #[derive(Default, Clone)]
    struct Seen(Arc<Mutex<Told>>);

    #[derive(Default)]
    struct Told {
        baker: Baker,
        meshes: usize,
        pieces: usize,
    }

    impl Seen {
        /// The meshes it was sent so far, and the trees it has.
        fn counts(&self) -> (usize, usize) {
            let told = self.0.lock().expect("told");
            (told.meshes, told.baker.trees.len())
        }

        /// The messages of probes it was sent so far.
        fn pieces(&self) -> usize {
            self.0.lock().expect("told").pieces
        }
    }

    impl BakeWorker for Seen {
        fn send(&mut self, message: &[u32]) {
            let mut told = self.0.lock().expect("told");
            told.meshes += usize::from(message[0] == MESH);
            told.pieces += usize::from(message[0] == PROBES);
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
        assert_ne!(baked[0].1, baked[1].1);
        assert_ne!(baked[0].1, baked[2].1);

        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        // A batch given up after its first bricks leaves nothing behind.
        renderer.start(lit.clone());
        next(&mut renderer);
        for (batch, baked) in [&lit, &dark, &moved].into_iter().zip(baked) {
            // Each starts from no light, not from what the one before left.
            renderer.forget();
            assert_eq!(away(&mut renderer, batch.clone()), baked);
            assert_eq!(worker.counts(), (3, 3));
        }
    }

    /// A volume baked whole holds the same light whatever it held before: a
    /// room is as bright walked into as it is started in.
    #[test]
    fn a_whole_bake_does_not_depend_on_the_light_before_it() {
        let fresh = room();
        let mut bright = Field::clone(&fresh.snapshot);
        for (sh, ring) in bright.sh.iter_mut().zip(&mut bright.ring) {
            sh[0] = Vec3::splat(9.0);
            *ring = 0;
        }
        let after = Batch {
            snapshot: Arc::new(bright),
            ..fresh.clone()
        };
        assert_eq!(on_threads(after).1, on_threads(fresh).1);
    }

    /// The player travels: each batch has parts of a new mesh and none of an
    /// old one's.
    #[test]
    fn a_mesh_no_part_draws_any_more_goes_from_the_worker() {
        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        let mut batch = room();
        for sent in 3..10 {
            renderer.forget();
            assert_eq!(
                away(&mut renderer, batch.clone()),
                on_threads(batch.clone())
            );
            assert_eq!(worker.counts(), (sent, 3));
            let wall = wall(&mut batch);
            let cpu = &wall.cpu;
            wall.cpu = Arc::new(CpuGeometry::new(cpu.positions.clone(), cpu.indices.clone()));
        }
        // A batch replaced before its mesh was sent: the next one sends it.
        renderer.forget();
        renderer.start(batch.clone());
        assert_eq!(worker.counts(), (9, 3));
        assert_eq!(away(&mut renderer, batch.clone()), on_threads(batch));
        assert_eq!(worker.counts(), (10, 3));
    }

    /// A batch after one the renderer took to its end starts from the probes
    /// the worker kept, which are the renderer's, and sends none; after one
    /// given up, or once the renderer's changed otherwise, they cross again.
    #[test]
    fn the_worker_keeps_the_probes_the_renderer_followed() {
        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        let lit = room();
        let pieces = lit.grid.probes().div_ceil(PIECE);
        assert!(pieces > 2);
        renderer.start(lit.clone());
        let (baked, field) = followed(&lit, taken(&mut renderer));
        assert_eq!(baked, on_threads(lit.clone()));
        assert_eq!(worker.pieces(), pieces);

        let again = |field: Field| Batch {
            rows: Vec::new(),
            snapshot: Arc::new(field),
            ..lit.clone()
        };
        let dark = again(field);
        renderer.start(dark.clone());
        let (baked, field) = followed(&dark, taken(&mut renderer));
        assert_eq!(baked, on_threads(dark.clone()));
        assert_eq!(worker.pieces(), pieces);

        // Given up after its first bricks, which the worker settled and the
        // renderer did not follow.
        let relit = Batch {
            snapshot: Arc::new(field.clone()),
            ..lit.clone()
        };
        renderer.start(relit.clone());
        assert!(matches!(next(&mut renderer), BrickResult::Baked(_)));
        assert_eq!(worker.pieces(), pieces);
        assert_eq!(away(&mut renderer, relit.clone()), on_threads(relit));
        assert_eq!(worker.pieces(), 2 * pieces);

        renderer.forget();
        let moved = again(field);
        assert_eq!(away(&mut renderer, moved.clone()), on_threads(moved));
        assert_eq!(worker.pieces(), 3 * pieces);
    }
}
