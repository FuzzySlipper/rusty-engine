//! The bake where no thread can start (a browser module): a worker with a
//! module of its own bakes ([`Baker`]), and messages carry a batch to it and
//! its bricks back. The batch is the one a thread would take, and
//! `run_batch` bakes it there.
//!
//! The worker keeps the meshes' trees, so a mesh's triangles cross once, and
//! the volumes' cells, of which the tiles that changed cross; a batch carries
//! where its parts are and the light rows. A mesh or a volume that a batch
//! has no part of is gone there too, and a batch of the scene the last one
//! had says only that. The worker also keeps the probes: what comes back is
//! what the texture takes. Messages are 32-bit words, the size of all that is
//! in them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use glam::{IVec2, IVec3, Mat4, Vec3};
use render_model::{VolumeBox, VolumeTile};
use svc_cube_faces::{CubeShape, PackedFace};

use crate::tables::{Aabb, CellLook, Look};
use crate::Instant;

use super::bake::{ms, Field, Lattice, Report, Settled};
use super::cells::{Cells, Head};
use super::mend::Changes;
use super::places::Place;
use super::trace::{Mesh, MeshTrees, Placed, Scene, Sky, Solid};
use super::volume::Work;
use super::{
    gathered, Answer, Batch, BatchEnd, BrickResult, Form, MeshRange, MeshSource, Run, Source,
    LIGHT_ROW,
};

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
const TILES: u32 = 2;
const CUBES: u32 = 3;
/// Tiles a message of a volume's carries, of 8 KiB each.
const TILES_TOGETHER: usize = 32;
// What an answer from it starts with.
const BAKED: u32 = 0;
const SURVEYED: u32 = 1;
const TOO_MUCH: u32 = 2;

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
    /// The tiles the worker has of each volume, by its number.
    told: HashMap<u64, Vec<Option<Arc<VolumeTile>>>>,
    /// The volumes the last batch has parts of.
    drawn: HashSet<u64>,
    /// The last batch's messages not sent yet: its meshes, tiles of its
    /// volumes by their places, and the batch.
    meshes: VecDeque<(u32, MeshSource)>,
    tiles: VecDeque<(u64, Vec<PlacedTile>)>,
    batch: Option<Vec<u32>>,
    /// The scene's generation that the last batch had.
    seen: Option<u64>,
    collect_ms: f64,
}

/// A tile's place among its volume's, and its cells if one is solid.
type PlacedTile = (usize, Option<Arc<VolumeTile>>);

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
            told: HashMap::new(),
            drawn: HashSet::new(),
            meshes: VecDeque::new(),
            tiles: VecDeque::new(),
            batch: None,
            seen: None,
            collect_ms: 0.0,
        }
    }

    /// Gives the worker `batch` in place of the one it has, over the next
    /// calls of [`Self::take`].
    pub fn start(&mut self, mut batch: Batch) {
        self.number = self.number.wrapping_add(1);
        let mut words = Words::default();
        words.u32s(&[BATCH, self.number, batch.volume]);
        words.floats(&[batch.lattice.spacing]);
        words.u32s(&batch.lattice.from.to_array().map(|part| part as u32));
        words.0.push(batch.bounces);
        words.flags(&[batch.compact]);
        // Where parts differ is found here: the worker has none that went.
        batch.work.mend.iter_mut().for_each(Changes::place);
        words.work(&batch.work);
        words.list(&batch.rows);
        words.sky(&batch.sky);
        // The worker has seen the scene, if the last batch was sent.
        let seen = self.batch.is_none() && self.seen == Some(batch.generation);
        words.flags(&[seen]);
        if !seen {
            self.scene(&batch, &mut words);
        }
        self.seen = Some(batch.generation);
        self.batch = Some(words.0);
        self.collect_ms = batch.collect_ms;
    }

    /// The parts of `batch`, and the meshes and tiles to send before it.
    fn scene(&mut self, batch: &Batch, words: &mut Words) {
        let mut had = std::mem::take(&mut self.names);
        // The worker never got these.
        for (_, mesh) in self.meshes.drain(..) {
            had.remove(&mesh.range());
        }
        self.drawn = (batch.sources.iter().flatten())
            .filter_map(Source::volume)
            .collect();
        let volumes: Vec<_> = (batch.volumes.iter())
            .filter(|(number, _)| self.drawn.contains(number))
            .collect();
        self.tiles.clear();
        for (number, volume) in &volumes {
            let told = self.told.get(number).map_or(&[][..], Vec::as_slice);
            let has = |tile: usize| told.get(tile).and_then(Option::as_ref).map(Arc::as_ptr);
            let other: Vec<PlacedTile> = (volume.cells.tiles().iter().enumerate())
                .filter(|(at, tile)| has(*at) != tile.as_ref().map(Arc::as_ptr))
                .map(|(at, tile)| (at, tile.clone()))
                .collect();
            let pieces = other.chunks(TILES_TOGETHER);
            self.tiles
                .extend(pieces.map(|tiles| (*number, tiles.to_vec())));
        }
        words.0.push(volumes.len() as u32);
        for (number, volume) in volumes {
            words.number(*number);
            words.head(&Head::of(volume));
        }
        let sources = gathered(&batch.sources);
        words.0.push(sources.len() as u32);
        for source in &sources {
            match &source.form {
                Form::Mesh(mesh, looks) => {
                    let name = *self.names.entry(mesh.range()).or_insert_with_key(|range| {
                        had.remove(range).unwrap_or_else(|| {
                            self.next = self.next.wrapping_add(1);
                            self.meshes.push_back((self.next, mesh.clone()));
                            self.next
                        })
                    });
                    words.flags(&[false]);
                    words.0.push(name);
                    words.looks(looks);
                }
                Form::Volume(number, looks) => {
                    words.flags(&[true]);
                    words.number(*number);
                    words.looks(looks);
                }
            }
            words.placed(&source.placed);
        }
    }

    /// Sends what is left of the batch, a frame's worth, and answers the
    /// next of its results.
    pub fn take(&mut self) -> Option<BrickResult> {
        let started = Instant::now();
        while self.batch.is_some() && started.elapsed() < HAND_OVER {
            if let Some((number, tiles)) = self.tiles.pop_front() {
                self.send_tiles(number, tiles);
                continue;
            }
            match self.meshes.pop_front() {
                Some((name, mesh)) => {
                    if let Some((shape, runs)) = mesh.cubes() {
                        self.worker.send(&Words::cubes(name, &shape, &runs).0);
                        continue;
                    }
                    let mut words = Words(vec![MESH, name]);
                    for corners in mesh.corners() {
                        words.floats(bytemuck::cast_slice(&corners));
                    }
                    self.worker.send(&words.0);
                }
                None => {
                    if let Some(batch) = self.batch.take() {
                        self.worker.send(&batch);
                        // It keeps the volumes the batch has.
                        self.told.retain(|number, _| self.drawn.contains(number));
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

    fn send_tiles(&mut self, number: u64, tiles: Vec<PlacedTile>) {
        let mut words = Words(vec![TILES]);
        words.number(number);
        words.0.push(tiles.len() as u32);
        let told = self.told.entry(number).or_default();
        for (at, tile) in tiles {
            words.0.push(at as u32);
            words.flags(&[tile.is_some()]);
            if let Some(tile) = &tile {
                let pairs = tile.as_chunks::<2>().0.iter();
                (words.0).extend(pairs.map(|pair| bytemuck::cast::<[u16; 2], u32>(*pair)));
            }
            if told.len() <= at {
                told.resize(at + 1, None);
            }
            told[at] = tile;
        }
        self.worker.send(&words.0);
    }

    fn result(&mut self, read: &mut Read) -> BrickResult {
        let end = read.flag().then(|| BatchEnd {
            ms: self.collect_ms + f64::from(read.f32()),
            triangles: read.u32(),
            bytes: read.number(),
        });
        let answer = match read.u32() {
            BAKED => Answer::Baked(read.settled()),
            TOO_MUCH => Answer::TooMuch,
            _ => Answer::Surveyed {
                ms: f64::from(read.f32()),
                found: (0..read.u32())
                    .map(|_| (read.column(), read.places()))
                    .collect(),
            },
        };
        BrickResult { answer, end }
    }
}

/// The worker's side: bakes the batches it is told, a brick a step, so that
/// the worker can take a newer batch in between.
#[derive(Default)]
pub struct Baker {
    /// The trees of the meshes it was told, by their names, and the cells of
    /// the volumes, by their numbers.
    trees: MeshTrees<u32>,
    volumes: HashMap<u64, Arc<Cells>>,
    /// What rays meet of the last batch's parts.
    scene: Option<Scene>,
    batch: Option<Running>,
    /// The probes it baked of a volume, by the volume's number.
    field: (u32, Field),
}

struct Running {
    number: u32,
    run: Run,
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
                self.trees.insert(name, Mesh::over(corners.into_iter()));
                return;
            }
            CUBES => {
                let name = read.u32();
                let shape = CubeShape {
                    base: [(); 3].map(|()| read.u32() as i32),
                    cell_size: f64::from_bits(read.number()),
                    tile_scale: 1.0,
                    corner_light: None,
                    brighter_diagonal: false,
                };
                let runs: Vec<_> = (0..read.u32())
                    .map(|_| {
                        let faces = read.u32() as usize;
                        read.words(faces * 2).as_chunks::<2>().0
                    })
                    .collect();
                self.trees.insert(name, Mesh::cubes(shape, &runs));
                return;
            }
            TILES => {
                let cells = self.volumes.entry(read.number()).or_default();
                let cells = Arc::make_mut(cells);
                for _ in 0..read.u32() {
                    let at = read.u32() as usize;
                    cells.set(at, read.flag().then(|| read.tile()));
                }
                return;
            }
            _ => {}
        }
        let started = Instant::now();
        let number = read.u32();
        let volume = read.u32();
        let lattice = Lattice {
            spacing: read.f32(),
            from: IVec3::from_array([(); 3].map(|()| read.u32() as i32)),
        };
        let (bounces, compact, work) = (read.u32(), read.flag(), read.work());
        let rows = read.u32() as usize;
        let rows = read.values(rows);
        let sky = read.sky();
        if !read.flag() {
            self.see(&mut read);
        }
        let batch = Batch {
            volume,
            generation: 0,
            lattice,
            bounces,
            sources: Arc::default(),
            volumes: Vec::new(),
            work,
            rows,
            sky,
            compact,
            collect_ms: 0.0,
        };
        self.batch = Some(Running {
            number,
            run: Run::new(batch, &mut self.field),
            started,
        });
    }

    /// Takes a batch's parts.
    fn see(&mut self, read: &mut Read) {
        // It holds the cells, which the volumes' tiles change.
        self.scene = None;
        let mut drawn = HashSet::new();
        for _ in 0..read.u32() {
            let number = read.number();
            Arc::make_mut(self.volumes.entry(number).or_default()).begin(read.head());
            drawn.insert(number);
        }
        self.volumes.retain(|number, _| drawn.contains(number));
        let parts: Vec<_> = (0..read.u32()).map(|_| read.part()).collect();
        let meshes = parts.iter().filter_map(|(told, _)| match told {
            Told::Mesh(name, _) => Some(name),
            Told::Volume(..) => None,
        });
        self.trees.keep(meshes, |name| *name);
        self.scene = Some(Scene::new(parts.into_iter().filter_map(
            |(told, placed)| {
                let solid = match told {
                    Told::Mesh(name, looks) => self.trees.get(&name)?.solid(&looks),
                    Told::Volume(number, looks) => {
                        Solid::Cells(self.volumes.get(&number)?.clone(), looks)
                    }
                };
                Some((solid, placed))
            },
        )));
    }

    /// The batch's next answer as the message that carries it, with its end
    /// before the last; `None` when there is nothing to do.
    pub fn step(&mut self) -> Option<Vec<u32>> {
        let Running {
            number,
            run,
            started,
        } = self.batch.as_mut()?;
        let scene = self.scene.as_ref()?;
        let answer = run.next(scene, &mut self.field.1)?;
        let mut words = Words(vec![*number]);
        words.flags(&[run.over]);
        if run.over {
            let triangles = scene.triangles() as u32;
            words.u32s(&[(ms(*started) as f32).to_bits(), triangles]);
            words.number(self.field.1.bytes());
            self.batch = None;
        }
        match answer {
            Answer::Baked(settled) => {
                words.0.push(BAKED);
                words.settled(&settled);
            }
            Answer::TooMuch => words.0.push(TOO_MUCH),
            Answer::Surveyed { found, ms } => {
                words.u32s(&[SURVEYED, (ms as f32).to_bits(), found.len() as u32]);
                for (column, bricks) in &found {
                    words.i32s(&column.to_array());
                    words.places(bricks);
                }
            }
        }
        Some(words.0)
    }
}

/// What a batch says a part is: a mesh by its name, or a volume by its
/// number.
enum Told {
    Mesh(u32, Arc<[CellLook]>),
    Volume(u64, Arc<[CellLook]>),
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

    fn i32s(&mut self, values: &[i32]) {
        self.u32s(bytemuck::cast_slice(values));
    }

    /// Bricks after their count.
    fn places(&mut self, bricks: &[IVec3]) {
        self.0.push(bricks.len() as u32);
        self.i32s(bytemuck::cast_slice(bricks));
    }

    fn work(&mut self, work: &Work) {
        self.0.push(work.survey.len() as u32);
        self.i32s(bytemuck::cast_slice(&work.survey));
        self.flags(&[work.mend.is_some()]);
        if let Some(changes) = &work.mend {
            self.0.push(changes.places.len() as u32);
            for Place { at, glow } in &changes.places {
                self.floats(&at.min.to_array());
                self.floats(&at.max.to_array());
                self.floats(&[*glow]);
            }
            self.list(changes.lamps.as_flattened());
        }
        self.places(&work.bake);
        self.0.push(work.kept.len() as u32);
        for (brick, sheltered) in &work.kept {
            self.i32s(&brick.to_array());
            self.flags(&[*sheltered]);
        }
    }

    fn flags(&mut self, values: &[bool]) {
        self.0.extend(values.iter().map(|value| u32::from(*value)));
    }

    fn settled(&mut self, settled: &Settled) {
        self.u32s(&[settled.probes, settled.bricks.len() as u32]);
        for (brick, Report { invalid, unlit, ms }) in &settled.bricks {
            self.i32s(&brick.to_array());
            self.u32s(&[*invalid, *unlit, (*ms as f32).to_bits()]);
        }
        self.0.push(settled.blocks.len() as u32);
        for brick in &settled.blocks {
            self.i32s(&brick.to_array());
        }
        self.0.push(settled.texels.len() as u32);
        self.u32s(settled.texels.as_flattened());
    }

    fn sky(&mut self, sky: &Sky) {
        for colour in [sky.uniform, sky.a, sky.b] {
            self.floats(&colour.to_array());
        }
        self.flags(&[sky.harmonics.is_some()]);
        self.floats(bytemuck::cast_slice(&sky.harmonics.unwrap_or_default()));
    }

    fn number(&mut self, number: u64) {
        self.u32s(&bytemuck::cast::<u64, [u32; 2]>(number));
    }

    fn head(&mut self, head: &Head) {
        self.u32s(&head.dims);
        self.floats(&[head.cell_size]);
        self.flags(&[head.occupied.is_some()]);
        if let Some(VolumeBox { min, max }) = head.occupied {
            self.u32s(&min);
            self.u32s(&max);
        }
        self.0.push(head.palette.len() as u32);
        for faces in &head.palette {
            self.u32s(&bytemuck::cast::<[u16; 6], [u32; 3]>(*faces));
        }
        self.u32s(&head.kinds);
    }

    fn looks(&mut self, looks: &[CellLook]) {
        self.0.push(looks.len() as u32);
        for cell in looks {
            self.look(&cell.look);
            self.floats(&cell.shadow_transmission.to_array());
            self.flags(&[cell.blended, cell.masked, cell.two_sided]);
        }
    }

    /// The message that carries a mesh of cubes: the faces of its runs.
    fn cubes(name: u32, shape: &CubeShape, runs: &[&[PackedFace]]) -> Self {
        let mut words = Self(vec![CUBES, name]);
        words.i32s(&shape.base);
        words.number(shape.cell_size.to_bits());
        words.0.push(runs.len() as u32);
        for run in runs {
            words.0.push(run.len() as u32);
            words.u32s(run.as_flattened());
        }
        words
    }

    fn look(&mut self, look: &Look) {
        self.floats(&look.albedo.to_array());
        self.floats(&look.emission.to_array());
    }

    fn placed(&mut self, placed: &Placed) {
        self.floats(&placed.model.to_cols_array());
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

    fn column(&mut self) -> IVec2 {
        IVec2::new(self.u32() as i32, self.u32() as i32)
    }

    fn place(&mut self) -> IVec3 {
        IVec3::new(self.u32() as i32, self.u32() as i32, self.u32() as i32)
    }

    fn places(&mut self) -> Vec<IVec3> {
        (0..self.u32()).map(|_| self.place()).collect()
    }

    fn work(&mut self) -> Work {
        Work {
            survey: (0..self.u32()).map(|_| self.column()).collect(),
            mend: self.flag().then(|| self.changes()),
            bake: self.places(),
            // The worker has one thread.
            opens: false,
            kept: (0..self.u32())
                .map(|_| (self.place(), self.flag()))
                .collect(),
            rest: 0.0,
        }
    }

    fn changes(&mut self) -> Changes {
        let place = |read: &mut Self| Place {
            at: Aabb {
                min: read.vec3(),
                max: read.vec3(),
            },
            glow: read.f32(),
        };
        Changes {
            places: (0..self.u32()).map(|_| place(self)).collect(),
            lamps: {
                let rows = self.u32() as usize / LIGHT_ROW;
                self.values(rows)
            },
            ..Changes::default()
        }
    }

    fn settled(&mut self) -> Settled {
        Settled {
            probes: self.u32(),
            bricks: (0..self.u32())
                .map(|_| {
                    let report = |read: &mut Self| Report {
                        invalid: read.u32(),
                        unlit: read.u32(),
                        ms: f64::from(read.f32()),
                    };
                    (self.place(), report(self))
                })
                .collect(),
            blocks: (0..self.u32()).map(|_| self.place()).collect(),
            texels: {
                let texels = self.u32() as usize;
                self.words(texels * 3).as_chunks().0.to_vec()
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

    fn number(&mut self) -> u64 {
        bytemuck::cast([self.u32(), self.u32()])
    }

    fn head(&mut self) -> Head {
        let corner = |read: &mut Self| [(); 3].map(|()| read.u32());
        let dims = corner(self);
        let cell_size = self.f32();
        let occupied = self.flag().then(|| VolumeBox {
            min: corner(self),
            max: corner(self),
        });
        let palette: Vec<_> = (0..self.u32())
            .map(|_| bytemuck::cast::<[u32; 3], [u16; 6]>(corner(self)))
            .collect();
        Head {
            dims,
            cell_size,
            occupied,
            kinds: self.words(palette.len()).to_vec(),
            palette,
        }
    }

    fn tile(&mut self) -> Arc<VolumeTile> {
        let mut tile: VolumeTile = [0; size_of::<VolumeTile>() / 2];
        let words = self.words(tile.len() / 2);
        tile.copy_from_slice(bytemuck::cast_slice(words));
        Arc::new(tile)
    }

    fn look(&mut self) -> Look {
        Look {
            albedo: self.vec3(),
            emission: self.vec3(),
        }
    }

    fn cell_look(&mut self) -> CellLook {
        CellLook {
            look: self.look(),
            shadow_transmission: self.vec3(),
            blended: self.flag(),
            masked: self.flag(),
            two_sided: self.flag(),
        }
    }

    fn looks(&mut self) -> Arc<[CellLook]> {
        (0..self.u32()).map(|_| self.cell_look()).collect()
    }

    /// A part: what it is and where.
    fn part(&mut self) -> (Told, Placed) {
        let told = if self.flag() {
            Told::Volume(self.number(), self.looks())
        } else {
            Told::Mesh(self.u32(), self.looks())
        };
        let model = [(); 16].map(|()| self.f32());
        let placed = Placed {
            model: Mat4::from_cols_array(&model),
            two_sided: self.flag(),
        };
        (told, placed)
    }
}

#[cfg(test)]
mod tests {
    use core_space::Direction6;
    use render_model::{
        CubeFacesPayload, IndirectAmbient, IndirectLightDescriptor, VolumeCells, VolumeEdit,
        VolumePaletteEntry, VolumePatch, VoxelVolume,
    };

    use std::sync::Mutex;

    use svc_cube_faces::CubeFace;

    use super::super::pool::Texel;
    use super::super::volume::Volume;
    use super::super::{run_batch, LIGHT_ROW};
    use crate::animated::SkinnedPose;
    use crate::tables::CpuGeometry;

    use super::*;

    /// A room with a floor and a lit corner, sampled by a volume of several
    /// bricks, and a wall beyond them.
    fn look(albedo: Vec3, emission: Vec3) -> CellLook {
        CellLook {
            look: Look { albedo, emission },
            ..CellLook::default()
        }
    }

    fn room() -> Batch {
        let quad = |corners: [Vec3; 4], albedo: Vec3, emission: Vec3| Source {
            form: Form::Mesh(
                MeshSource {
                    cpu: Arc::new(CpuGeometry::new(corners.to_vec(), vec![0, 1, 2, 0, 2, 3])),
                    pose: None,
                    runs: vec![(0, 6)],
                },
                Arc::new([look(albedo, emission)]),
            ),
            placed: Placed {
                model: Mat4::IDENTITY,
                two_sided: false,
            },
            stand: None,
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
            origin: [0; 3],
        });
        let work = loop {
            let work = volume.take_work(1, None).expect("a new volume");
            if !work.bake.is_empty() {
                break Work {
                    survey: vec![IVec2::ZERO, IVec2::new(0, -1)],
                    ..work
                };
            }
            let surveyed = work.survey.iter().map(|at| (*at, Vec::new()));
            volume.surveyed(surveyed.collect());
        };
        let mut lamp = [0.0_f32; LIGHT_ROW];
        lamp[..8].copy_from_slice(&[9.0, 8.0, 6.0, 3.0, 1.0, 3.0, 1.0, 12.0]);
        lamp[11] = 2.0;
        Batch {
            volume: 1,
            generation: 1,
            lattice: volume.lattice,
            bounces: 2,
            sources: Arc::new(sources.into_iter().map(Some).collect()),
            volumes: Vec::new(),
            work,
            rows: lamp.to_vec(),
            sky: Sky {
                uniform: Vec3::new(0.2, 0.3, 0.5),
                ..Sky::NONE
            },
            compact: false,
            collect_ms: 0.0,
        }
    }

    /// The bricks of a batch in the order they came, the light the texture
    /// takes of them, the sheltered bricks found, and the triangles the batch
    /// ended with.
    type Came = (Vec<IVec3>, Vec<Texel>, Vec<IVec3>, u32);

    fn came(results: impl Iterator<Item = BrickResult>) -> Came {
        let (mut bricks, mut light, mut sheltered) = (Vec::new(), Vec::new(), Vec::new());
        let mut ended = None;
        for BrickResult { answer, end } in results {
            assert!(ended.is_none());
            match answer {
                Answer::Surveyed { found, .. } => {
                    sheltered.extend(found.into_iter().flat_map(|(_, bricks)| bricks));
                }
                Answer::Baked(settled) => {
                    let blocks = settled.blocks.len() as u32;
                    assert!(settled
                        .texels
                        .iter()
                        .all(|[place, ..]| place >> 14 < blocks));
                    light.extend(settled.texels);
                    bricks.extend(settled.bricks.iter().map(|(brick, _)| *brick));
                }
                Answer::TooMuch => panic!("bricks are never too much"),
            }
            ended = end.map(|end| {
                assert!(end.bytes > 0);
                end.triangles
            });
        }
        (bricks, light, sheltered, ended.expect("the batch ended"))
    }

    fn away(away: &mut Away, batch: Batch) -> Came {
        away.start(batch);
        came(taken(away))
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
                ended = result.end.is_some();
                result
            })
        })
    }

    /// `batch` for another volume, of which nothing is baked.
    fn anew(batch: &Batch, volume: u32) -> Batch {
        Batch {
            volume,
            ..batch.clone()
        }
    }

    /// The glowing wall of [`room`].
    fn wall(batch: &mut Batch) -> &mut Source {
        Arc::make_mut(&mut batch.sources)[1]
            .as_mut()
            .expect("a wall")
    }

    fn wall_mesh(batch: &mut Batch) -> &mut MeshSource {
        match &mut wall(batch).form {
            Form::Mesh(mesh, _) => mesh,
            Form::Volume(..) => panic!("the wall is a mesh"),
        }
    }

    fn on_threads(batch: Batch) -> Came {
        let mut results = Vec::new();
        run_batch(batch, &Mutex::default(), &mut |result| {
            results.push(result);
            true
        });
        came(results.into_iter())
    }

    /// A character that stands still keeps its tree from batch to batch, and
    /// one in a new pose gets a new one in its place.
    #[test]
    fn a_skinned_mesh_keeps_its_tree_until_its_pose_changes() {
        let mut batch = room();
        let pose = |batch: &mut Batch, x: f32| {
            let wall = wall_mesh(batch);
            let corners = [0, 1, 2, 3].map(|at| wall.cpu.positions()[at].to_array());
            let joint = Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
            wall.pose = Some(Arc::new(SkinnedPose::of_square(corners, joint)));
        };
        pose(&mut batch, 0.0);
        let solids = Mutex::default();
        let tree_after = |mut batch: Batch| {
            let range = wall_mesh(&mut batch).range();
            run_batch(batch, &solids, &mut |_| true);
            let trees = &solids.lock().expect("solids").trees;
            assert_eq!(trees.len(), 3);
            match trees.get(&range) {
                Some(Mesh::Tree(tree)) => tree,
                _ => panic!("the wall has a tree"),
            }
        };
        let first = tree_after(batch.clone());
        let relit = Batch {
            rows: Vec::new(),
            ..batch.clone()
        };
        assert!(Arc::ptr_eq(&first, &tree_after(relit)));
        pose(&mut batch, 2.0);
        batch.generation += 1;
        assert!(!Arc::ptr_eq(&first, &tree_after(batch)));
    }

    /// The worker in the same process, which the test can look into.
    #[derive(Default, Clone)]
    struct Seen(Arc<Mutex<Told>>);

    #[derive(Default)]
    struct Told {
        baker: Baker,
        meshes: usize,
        tiles: u32,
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
            told.meshes += usize::from(matches!(message[0], MESH | CUBES));
            told.tiles += if message[0] == TILES { message[3] } else { 0 };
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
                moved.generation += 1;
                wall(&mut moved).placed.model = Mat4::from_translation(Vec3::new(3.0, 0.0, 2.0));
                moved
            },
        );
        let baked = [&lit, &dark, &moved].map(|batch| on_threads(batch.clone()));
        assert_eq!(baked[0].0, lit.work.bake);
        assert_ne!(baked[0].1, baked[1].1);
        assert_ne!(baked[0].1, baked[2].1);

        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        // A batch given up after its first bricks leaves nothing behind.
        renderer.start(lit.clone());
        next(&mut renderer);
        for (volume, (batch, baked)) in (2..).zip([&lit, &dark, &moved].into_iter().zip(baked)) {
            // Each starts from no light, not from what the one before left.
            assert_eq!(away(&mut renderer, anew(batch, volume)), baked);
            assert_eq!(worker.counts(), (3, 3));
        }
    }

    /// A post of cubes of two materials, a part each, one of which glows: the
    /// worker gets its faces as they are, and it is one mesh there and here.
    #[test]
    fn a_worker_bakes_the_cubes_the_threads_do_and_gets_their_faces_once() {
        let mut batch = room();
        let alone = on_threads(batch.clone());
        let faces: Vec<_> = (0..12_u16)
            .flat_map(|y| {
                Direction6::ALL.map(|direction| CubeFace {
                    cell: [4, y, 4],
                    sides: [1, 1],
                    direction,
                    turns: 0,
                    levels: [3; 4],
                    cut: None,
                })
            })
            .map(CubeFace::pack)
            .collect();
        let cpu = Arc::new(CpuGeometry::Cubes(CubeFacesPayload {
            faces: faces.into(),
            shape: CubeShape {
                base: [0; 3],
                cell_size: 0.25,
                tile_scale: 1.0,
                corner_light: None,
                brighter_diagonal: false,
            },
            runs: Vec::new(),
        }));
        let half = 6 * 6 * 6;
        for (first, emission) in [(half, Vec3::X * 9.0), (0, Vec3::ZERO)] {
            let mesh = MeshSource {
                cpu: cpu.clone(),
                pose: None,
                runs: vec![(first, half)],
            };
            Arc::make_mut(&mut batch.sources).push(Some(Source {
                form: Form::Mesh(mesh, Arc::new([look(Vec3::splat(0.5), emission)])),
                placed: Placed {
                    model: Mat4::IDENTITY,
                    two_sided: false,
                },
                stand: None,
            }));
        }
        assert_eq!(gathered(&batch.sources).len(), 4);
        let here = on_threads(batch.clone());
        assert_ne!(here.1, alone.1);
        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        for volume in 2..4 {
            assert_eq!(away(&mut renderer, anew(&batch, volume)), here);
            assert_eq!(worker.counts(), (4, 4));
        }
    }

    /// The room with a wall of cells between the lamp and the glowing wall,
    /// and a post of them that glows.
    fn room_of_cells() -> (Batch, VoxelVolume) {
        let cells = VolumeCells::from_fn([40, 12, 18], |[x, y, z]| match [x, y, z] {
            [_, _, 9] => 1,
            [30, 0..4, 2] => 2,
            _ => 0,
        });
        let entry = |face| VolumePaletteEntry {
            faces: [face; 6],
            ..VolumePaletteEntry::default()
        };
        let volume = VoxelVolume {
            id: "wall".to_owned(),
            cell_size: 0.5,
            texture_origin: [0; 3],
            half_cells: false,
            corner_occlusion: 0.0,
            materials: vec!["stone".to_owned(), "lamp".to_owned()],
            palette: vec![entry(0), entry(0), entry(1)],
            occupied: Some(VolumeBox {
                min: [0; 3],
                max: [40, 12, 10],
            }),
            cells,
        };
        let look = |albedo, emission| CellLook {
            look: Look {
                albedo: Vec3::splat(albedo),
                emission: Vec3::splat(emission),
            },
            ..CellLook::default()
        };
        let mut batch = room();
        batch.generation = 2;
        Arc::make_mut(&mut batch.sources).push(Some(Source {
            form: Form::Volume(7, [look(0.5, 0.0), look(0.1, 2.0)].into()),
            placed: Placed {
                model: Mat4::from_translation(Vec3::new(-10.0, 0.0, -5.0)),
                two_sided: false,
            },
            stand: None,
        }));
        batch.volumes = vec![(7, Arc::new(volume.clone())), (8, Arc::new(volume.clone()))];
        (batch, volume)
    }

    /// A volume's tiles cross once, and after an edit those it touched.
    #[test]
    fn a_worker_bakes_the_cells_the_threads_do_and_gets_each_tile_once() {
        let (stood, mut volume) = room_of_cells();
        let region = VolumeBox {
            min: [16, 0, 8],
            max: [24, 8, 12],
        };
        volume.apply(&VolumeEdit {
            occupied: volume.occupied,
            patches: vec![VolumePatch {
                region,
                cells: vec![0; region.cells()],
            }],
            palette: Vec::new(),
            materials: Vec::new(),
        });
        let breached = Batch {
            generation: 3,
            volumes: vec![(7, Arc::new(volume))],
            ..stood.clone()
        };
        let baked = [&room(), &stood, &breached].map(|batch| on_threads(batch.clone()));
        assert_ne!(baked[0].1, baked[1].1);
        assert_ne!(baked[1].1, baked[2].1);

        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        let tiles = || worker.0.lock().expect("told").tiles;
        // The second batch replaces the first before all of it is sent.
        renderer.start(stood.clone());
        // Three tiles along x hold the wall and two of them, past z = 16,
        // nothing.
        for (volume, (batch, baked, sent)) in (2..).zip([
            (&stood, &baked[1], 3),
            (&stood, &baked[1], 3),
            (&breached, &baked[2], 4),
            (&room(), &baked[0], 4),
            (&breached, &baked[2], 7),
        ]) {
            assert_eq!(away(&mut renderer, anew(batch, volume)), *baked);
            assert_eq!(tiles(), sent);
        }
        assert_eq!(worker.0.lock().expect("told").baker.volumes.len(), 1);
    }

    /// The player travels: each batch has parts of a new mesh and none of an
    /// old one's.
    #[test]
    fn a_mesh_no_part_draws_any_more_goes_from_the_worker() {
        let worker = Seen::default();
        let mut renderer = Away::with(Box::new(worker.clone()));
        let mut batch = room();
        for sent in 3..10 {
            batch.volume += 1;
            batch.generation += 1;
            assert_eq!(
                away(&mut renderer, batch.clone()),
                on_threads(batch.clone())
            );
            assert_eq!(worker.counts(), (sent, 3));
            let wall = wall_mesh(&mut batch);
            let cpu = wall.cpu.clone();
            wall.cpu = Arc::new(CpuGeometry::new(
                cpu.positions().into_owned(),
                cpu.indices().into_owned(),
            ));
        }
        // A batch replaced before its mesh was sent: the next one sends it.
        batch.volume += 1;
        batch.generation += 1;
        renderer.start(batch.clone());
        assert_eq!(worker.counts(), (9, 3));
        assert_eq!(away(&mut renderer, batch.clone()), on_threads(batch));
        assert_eq!(worker.counts(), (10, 3));
    }

    /// The next batch of a volume lights its bricks with those the worker has
    /// of the last, sends the scene only if it changed, and one given up in
    /// between leaves the bricks it settled.
    #[test]
    fn the_worker_keeps_the_probes_and_the_scene_from_batch_to_batch() {
        let lit = room();
        let some = Batch {
            work: Work {
                survey: Vec::new(),
                bake: lit.work.bake[..2].to_vec(),
                ..lit.work.clone()
            },
            rows: Vec::new(),
            ..lit.clone()
        };
        let solids = Mutex::default();
        let on_threads = |batch: &Batch, take: usize| {
            let mut results = Vec::new();
            run_batch(batch.clone(), &solids, &mut |result| {
                results.push(result);
                results.len() < take
            });
            results
        };
        let mut renderer = Away::with(Box::new(Seen::default()));
        for batch in [&lit, &some] {
            let baked = came(on_threads(batch, usize::MAX).into_iter());
            assert_eq!(away(&mut renderer, batch.clone()), baked);
        }
        // The survey and the first bricks.
        on_threads(&lit, 2);
        renderer.start(lit.clone());
        next(&mut renderer);
        assert!(next(&mut renderer).end.is_none());
        let baked = came(on_threads(&some, usize::MAX).into_iter());
        assert_eq!(away(&mut renderer, some), baked);
    }
}
