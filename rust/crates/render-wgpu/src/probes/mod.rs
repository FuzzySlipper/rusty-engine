//! Indirect light: an irradiance probe volume the Engine bakes from the
//! renderer's own triangles and light rows, and the standard shader samples
//! as the ambient term where the volume covers a fragment (#9596, #9597).
//!
//! A product asks for one volume (`SetIndirectLight`: a box, the spacing
//! between probes, the bounces, and whether the ambient light is the sky or a
//! floor). Probes sit on a world lattice, 8 along each side of a brick, and a
//! brick is the same cell of the world wherever the volume stands. The volume
//! keeps the bricks of its box and those of the sheltered places as far as
//! its window reaches (`volume.rs`, `survey.rs`), so a hall is as dark from
//! across the valley as from its door. Each probe gathers
//! the radiance arriving from a Fibonacci sphere of rays, baked on worker
//! threads, or in a worker of the host's where none starts (`away.rs`), never
//! the render thread: a ray that leaves the scene sees the sky (the ambient
//! and hemisphere rows and, when the sky's light is on, its irradiance
//! harmonics); a ray that hits a surface sees its emission, its
//! albedo times the direct light rows reaching it through shadow rays, and
//! from the second pass its albedo times the probe irradiance there (one more
//! bounce per pass). Each probe keeps its irradiance as L1 spherical
//! harmonics (four RGB coefficients, cosine convolved), and a probe whose
//! rays mostly hit back faces sits inside geometry and is filled from its
//! neighbours, so the shader's trilinear sample never reads a dark hole.
//!
//! Rays walk a tree over each mesh's triangles, or the cells of a mesh of cubes
//! (`cubes.rs`), kept as long as a part draws the mesh, or a voxel volume's
//! cells (`cells.rs`), of which an edit replaces the tiles it touched, under a tree over the parts that each batch of a
//! changed scene makes (`trace.rs`): a part that moves and a volume that does
//! rebuild neither. A small change bakes the probes again that see it
//! (`mend.rs`, `places.rs`), a large one the bricks it can reach (its own and
//! one around, or a light's range). Those baked
//! together bounce light between them, and off what the others
//! hold, and a few upload at a time while the old probes keep drawing. The
//! bricks are slots of one RGBA16F 3D texture (`pool.rs`), the three colour
//! channels stacked along its depth (on a software adapter one
//! slab: the ambient coefficient in colour and the vertical coefficient's
//! luminance, so a fragment reads one texel instead of three), that the
//! shader samples trilinearly at the surface offset along its normal, fading
//! over the last cell before a missing brick. A new volume, and a change after
//! a quiet while, bake at once; a scene that keeps changing once it has been still for
//! `DEBOUNCE`, or every `MAX_WAIT`.

mod away;
mod bake;
mod cells;
mod cubes;
mod mend;
mod places;
mod pool;
mod survey;
pub(crate) mod thumb;
mod trace;
mod volume;

pub(crate) use bake::{half_bits, luminance_of};

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::task::Poll;
use std::time::Duration;

use crate::Instant;

use glam::{IVec2, IVec3, Vec3};
use render_model::{IndirectAmbient, IndirectLightDescriptor, RenderHandle, VoxelVolume};
use svc_cube_faces::{CubeShape, PackedFace};

use crate::animated::SkinnedPose;
use crate::sky_light::SkySource;
use crate::tables::{Aabb, CellLook, Corners, CpuGeometry, PartId, Reading, Shape, Stand, STILL};
use crate::{Gpu, Renderer};
use away::Away;
pub use away::{bake_indirect_light_in, BakeWorker, Baker};
use bake::{bake_bricks, ms, Field, Lattice, Light, Settled};
use cells::Cells;
use mend::{mend, Changes};
use places::Place;
use pool::Pool;
pub(crate) use thumb::{emission_mean, material_mean, MaterialMean, Thumb};
use trace::{Mesh, MeshTrees, Placed, Scene, Sky, Solid};
use volume::{Volume, Work, CAPACITY, WINDOW};

/// Rays per probe: L1 is low-frequency, so few are enough.
const RAYS: u32 = 64;
/// How long the scene stays unchanged before a bake starts.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(250);
/// How long the first change after a quiet waits for more: what starts to
/// move does so again in the next frame, and is left out from then on.
const GATHER: Duration = Duration::from_millis(50);
/// A scene that never stays still (something large moving inside the box
/// every frame) bakes this often.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(2);
/// A lamp that only changes its colour or brightness rebakes nothing until a
/// channel is further than this from what its bricks were baked from, as a
/// share of the brighter of the two: a flame that flickers 14% about its level
/// stays within it, from its dimmest to its brightest.
const FLICKER: f32 = 0.25;
/// The sun, the sky or an ambient or hemisphere light that moves slowly
/// rebakes nothing until its light on a surface facing any way may be further
/// than this from what the volume was baked from, as a share of its brightest:
/// a sun's turn of 2.9 degrees, or a blend of skies that much further on.
const DRIFT: f32 = 0.05;
/// A light that has drifted less, then kept still this long, is baked as it
/// stands. Longer than the steps a product moves its sun by.
pub(crate) const DRIFT_OVER: Duration = Duration::from_secs(10);
/// A probe with more back-face hits than this sits inside geometry.
const BACKFACE_LIMIT: f32 = 0.25;
/// Rays and surface lookups start this far off a surface.
const SURFACE_OFFSET: f32 = 0.01;
/// The shader's normal offset, in probe spacings (`lighting.wgsl`).
const NORMAL_OFFSET: f32 = 0.3;
/// A probe whose open rays' mean direction is at least this long (a
/// hemisphere's is 0.5) is open to one side; its fill comes from there.
const OPEN_SIDE: f32 = 0.25;
/// ... and at least this share of its rays is open: an eighth is in a corner,
/// while inside a wall a few find the seams between meshes that touch.
const OPEN_SHARE: f32 = 0.1;
/// Triangles in a leaf of a mesh's tree.
const LEAF: usize = 4;
/// Light rows are 16 floats (`frame.rs`).
const LIGHT_ROW: usize = 16;
/// Bricks a batch sends at a time: few enough that a frame takes them in its
/// share.
const TOGETHER: usize = if cfg!(test) { 3 } else { 8 };
/// How long the render thread goes on taking bricks in a frame.
const SHARE: Duration = Duration::from_micros(400);
/// ... and while bricks of the box have no light yet.
const OPENING_SHARE: Duration = Duration::from_millis(4);
/// How wide cubes may be, in the probes' spacing, for light baked from them to
/// be as good as from finer ones. From wider ones it leaks into rooms.
const FINE: f32 = 0.2;
/// From how wide on, in the same, they may shelter what is open, or leave a
/// roof out. A wood's crowns shelter the ground by a hair more or less at each
/// level, and it is not to change its light each time.
const ROUGH: f32 = 1.0;
/// How far around it a change rebakes what is there, in metres.
pub(crate) const BRICK: f32 = 16.0;
/// The faintest irradiance from a part's own glow that a change to the part
/// rebakes probes for: farther off, they keep the light they had from it.
const FAINTEST: f32 = 0.01;

/// How far a glow gives a probe [`FAINTEST`] or more: its luminance times its
/// area falls with the square of the distance.
fn glow_reach(glow: f32) -> f32 {
    (glow / FAINTEST).sqrt()
}

/// The luminance a part gives off times the area that gives it: at most that
/// of its bounds' three faces, or as many of each glowing cell of a volume.
fn glow_of(reading: &Reading) -> f32 {
    match &reading.shape {
        Shape::Mesh { look, .. } => {
            let size = reading.bounds.max - reading.bounds.min;
            let area = size.x * size.y + size.y * size.z + size.z * size.x;
            luminance_of(look.emission) * area
        }
        Shape::Volume(volume) => volume.glow * reading.model.determinant().abs().powf(2.0 / 3.0),
    }
}

/// A lamp that came on or changed and has not kept its light since.
struct Unsteady {
    /// Its row when it last changed by more than a flicker, and when that was.
    row: [f32; LIGHT_ROW],
    since: Instant,
    /// When it began to.
    first: Instant,
}

/// What the volume reports through `engine.renderer`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IndirectLightReadout {
    /// A volume is requested.
    pub enabled: bool,
    /// Probes of the bricks the volume keeps.
    pub probes: u32,
    /// Probes inside geometry, filled from their neighbours.
    pub invalid: u32,
    /// Triangles of the parts the last batch traced.
    pub triangles: u32,
    /// Parts it leaves out while they move.
    pub moving: u32,
    /// The last bake's wall time, collection included: that of all the batches
    /// from the first after a change to the last there was to do.
    pub bake_ms: f64,
    /// Bakes since the renderer was made.
    pub bakes: u32,
    /// A change is waiting for the debounce, or bricks are dirty or baking.
    pub pending: bool,
    /// GPU bytes the texture holds.
    pub bytes: u64,
    /// CPU bytes of the bricks the bake keeps.
    pub kept_bytes: u64,
    /// Bricks the volume keeps, of 8 probes a side.
    pub bricks: u32,
    /// Those of them that sheltered places keep, wherever the box is.
    pub bricks_sheltered: u32,
    /// The most there can be, and how many more there would be.
    pub bricks_most: u32,
    pub bricks_refused: u32,
    /// Bricks dirty or baking.
    pub bricks_pending: u32,
    /// Bricks of the box that have had no light yet.
    pub box_unlit: u32,
    /// Wall milliseconds of the last look for sheltered places.
    pub survey_ms: f64,
    /// The last brick's bake wall milliseconds.
    pub brick_ms: f64,
    /// The slowest brick since the renderer was made.
    pub brick_ms_max: f64,
    /// Bricks the last bake baked whole, and the probes it baked in all: of a
    /// small change those alone that see it.
    pub last_batch_bricks: u32,
    pub last_batch_probes: u32,
    /// Bytes the last frame that uploaded bricks wrote to the texture.
    pub upload_bytes: u64,
    /// Samples keep to their side of the walls across their cells
    /// (`lighting.wgsl` `probe_cell_side`): hardware adapters; a software
    /// adapter's one-read encoding samples trilinearly across them.
    pub walls: bool,
}

/// Whether a row is a point or spot light's.
fn is_lamp(row: &[f32; LIGHT_ROW]) -> bool {
    matches!(row[3] as u32, 3 | 4)
}

/// Whether `row` differs from `baked`, the row a light's bricks were baked
/// from, by no more than a flame's flicker.
fn flickers(baked: &[f32; LIGHT_ROW], row: &[f32; LIGHT_ROW]) -> bool {
    let (was, is) = (&baked[..3], &row[..3]);
    let brightest = was.iter().chain(is).copied().fold(0.0, f32::max);
    is_lamp(row)
        && baked[3..] == row[3..]
        && was
            .iter()
            .zip(is)
            .all(|(was, is)| (was - is).abs() <= FLICKER * brightest)
}

/// Whether the light `row` of the sun, the sky or the surroundings is within
/// `DRIFT` of `baked`, the row the volume was baked from.
fn drifts(baked: &[f32; LIGHT_ROW], row: &[f32; LIGHT_ROW]) -> bool {
    if is_lamp(row) || baked[3] != row[3] {
        return false;
    }
    let (was, is) = (&baked[..3], &row[..3]);
    let brightest = was.iter().chain(is).copied().fold(0.0, f32::max);
    if row[3] as u32 == 2 {
        // The most a surface facing any way can gain or lose of a channel.
        let (from, to) = (Vec3::from_slice(&baked[8..]), Vec3::from_slice(&row[8..]));
        return (was.iter().zip(is))
            .all(|(was, is)| (from * *was - to * *is).length() <= DRIFT * brightest);
    }
    // A hemisphere's ground colour follows; an ambient row has none.
    (baked.iter().zip(row)).all(|(was, is)| (was - is).abs() <= DRIFT * brightest)
}

/// The sky whose light the bake reads: what it is built from, and its mean
/// colour at its intensity, where that is known.
#[derive(Clone, PartialEq)]
pub(crate) struct BakedSky {
    source: SkySource,
    level: Option<[f32; 3]>,
}

impl BakedSky {
    /// Whether `now` is within `DRIFT` of this one.
    fn drifts(&self, now: &Self) -> bool {
        let near = match (&self.source, &now.source) {
            (SkySource::Color(_), SkySource::Color(_)) => true,
            (
                SkySource::Panorama {
                    first,
                    second,
                    amount,
                },
                SkySource::Panorama {
                    first: now_first,
                    second: now_second,
                    amount: now_amount,
                },
            ) => (first, second) == (now_first, now_second) && (amount - now_amount).abs() <= DRIFT,
            _ => false,
        };
        let (Some(was), Some(is)) = (self.level, now.level) else {
            return false;
        };
        let brightest = was.iter().chain(&is).copied().fold(0.0, f32::max);
        near && (was.iter().zip(&is)).all(|(was, is)| (was - is).abs() <= DRIFT * brightest)
    }
}

/// When the next bake starts.
#[derive(Default)]
struct Schedule {
    /// When changes were first and last seen since the last release.
    dirty: Option<(Instant, Instant)>,
    /// Nothing had changed for a while when the first was.
    at_once: bool,
    /// When a change that marked bricks was last seen.
    changed: Option<Instant>,
    /// When a light of the sky last drifted, since what it drifted to was
    /// last marked.
    drifted: Option<Instant>,
}

impl Schedule {
    /// Whether a light of the sky drifted and has kept still for `still`
    /// since; once.
    fn drift_over(&mut self, now: Instant, still: Duration) -> bool {
        let over = (self.drifted).is_some_and(|last| now.duration_since(last) >= still);
        if over {
            self.drifted = None;
        }
        over
    }

    fn touch(&mut self, now: Instant) {
        let first = self.dirty.map_or(now, |(first, _)| first);
        if self.dirty.is_none() {
            let quiet = |last: Instant| now.duration_since(last) >= DEBOUNCE;
            self.at_once = self.changed.is_none_or(quiet);
        }
        self.dirty = Some((first, now));
    }

    /// What was seen is released, and `marked` bricks: what came and left
    /// again in the meantime did not, and is no change to a quiet scene.
    fn release(&mut self, marked: bool) {
        let seen = self.dirty.take();
        if let Some((_, last)) = seen.filter(|_| marked) {
            self.changed = Some(last);
        }
    }

    /// The scene had been still before it changed `GATHER` ago, has been for
    /// `DEBOUNCE` since, or has kept changing for `MAX_WAIT`.
    fn due(&self, now: Instant) -> bool {
        self.dirty.is_some_and(|(first, last)| {
            now.duration_since(last) >= DEBOUNCE
                || now.duration_since(first) >= if self.at_once { GATHER } else { MAX_WAIT }
        })
    }
}

/// A mesh's ranges of triangles, by the geometry itself: a mesh defined again
/// is another, and a geometry's place in memory is not taken while this
/// names it.
#[derive(Clone)]
struct MeshRange {
    geometry: Weak<CpuGeometry>,
    /// The pose it is drawn in, as a mesh of its own.
    pose: Option<Weak<SkinnedPose>>,
    runs: Vec<IndexRun>,
}

impl MeshRange {
    fn id(&self) -> (*const CpuGeometry, Option<*const SkinnedPose>, &[IndexRun]) {
        let pose = self.pose.as_ref().map(Weak::as_ptr);
        (self.geometry.as_ptr(), pose, &self.runs)
    }
}

impl PartialEq for MeshRange {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for MeshRange {}

impl Hash for MeshRange {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id().hash(state);
    }
}

/// Every part as the last batch read it; `None` where none counts. The render
/// thread brings the parts written since up to date, and copies the list
/// only if a batch still reads it.
type Sources = Arc<Vec<Option<Source>>>;

/// A part as a batch reads it: what it is, and where.
#[derive(Clone)]
pub(crate) struct Source {
    form: Form,
    placed: Placed,
    /// A scatter run's: it stands at each of these from there.
    stand: Option<Arc<Stand>>,
}

#[derive(Clone)]
enum Form {
    /// A mesh, and the look of each of its runs.
    Mesh(MeshSource, Arc<[CellLook]>),
    /// The volume of a number (`Batch::volumes`), and its materials' looks.
    Volume(u64, Arc<[CellLook]>),
}

#[derive(Clone)]
struct MeshSource {
    cpu: Arc<CpuGeometry>,
    /// What a skinned mesh's positions come from in place of its own.
    pose: Option<Arc<SkinnedPose>>,
    /// Its triangles: one run, or of a mesh of cubes one of each of its parts
    /// in a place, in the order of the mesh ([`gathered`]).
    runs: Vec<IndexRun>,
}

/// `CpuGeometry::range`'s first and count.
type IndexRun = (u32, u32);

impl Source {
    fn mesh(&self) -> Option<&MeshSource> {
        match &self.form {
            Form::Mesh(mesh, _) => Some(mesh),
            Form::Volume(..) => None,
        }
    }

    fn volume(&self) -> Option<u64> {
        match &self.form {
            Form::Volume(number, _) => Some(*number),
            Form::Mesh(..) => None,
        }
    }
}

impl MeshSource {
    fn range(&self) -> MeshRange {
        MeshRange {
            geometry: Arc::downgrade(&self.cpu),
            pose: self.pose.as_ref().map(Arc::downgrade),
            runs: self.runs.clone(),
        }
    }

    /// The runs' faces, if it is a mesh of cubes.
    fn cubes(&self) -> Option<(CubeShape, Vec<&[PackedFace]>)> {
        let mut shared = None;
        let faces = (self.runs.iter())
            .map(|run| match (&self.pose, self.run(*run)) {
                (None, Corners::Cubes(mesh)) => {
                    shared = Some(mesh.shape);
                    Some(mesh.faces)
                }
                _ => None,
            })
            .collect::<Option<_>>()?;
        Some((shared?, faces))
    }

    fn run(&self, (first, count): IndexRun) -> Corners<'_> {
        self.cpu.corners(self.cpu.range(first, count))
    }

    /// It as rays meet it.
    fn read(&self) -> Option<Mesh> {
        match self.cubes() {
            Some((shape, runs)) => Mesh::cubes(shape, &runs),
            None => Mesh::over(self.corners()),
        }
    }

    /// Its triangles' corners, in its mesh's space.
    fn corners(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        let (first, count) = self.runs[0];
        let (posed, own) = match &self.pose {
            Some(pose) => {
                let indices = self.cpu.indices()[self.cpu.range(first, count)].to_vec();
                (Some((pose.positions(), indices)), None)
            }
            None => (None, Some(self.run((first, count)))),
        };
        let posed = posed.into_iter().flat_map(|(positions, indices)| {
            let triangles = indices.as_chunks::<3>().0.iter();
            let triangles = triangles.map(|corners| corners.map(|index| positions[index as usize]));
            triangles.collect::<Vec<_>>()
        });
        posed.chain(own.into_iter().flat_map(|corners| corners.iter()))
    }
}

/// The parts there are, those that draw one mesh of cubes in one place as one:
/// a chunk has a part for each of its materials, and a ray goes through it
/// once. A scatter run's parts are there once for each copy.
fn gathered(sources: &[Option<Source>]) -> Vec<Source> {
    let mut parts: Vec<Source> = Vec::new();
    let mut cubes: HashMap<_, Vec<(IndexRun, CellLook)>> = HashMap::new();
    let place = |source: &Source, mesh: &MeshSource| {
        let model = source.placed.model.to_cols_array().map(f32::to_bits);
        let stand = source.stand.as_ref().map(Arc::as_ptr);
        (Arc::as_ptr(&mesh.cpu), model, stand)
    };
    for source in sources.iter().flatten() {
        match &source.form {
            Form::Mesh(mesh, looks) if mesh.cubes().is_some() => {
                let drawn = cubes.entry(place(source, mesh)).or_insert_with(|| {
                    parts.push(source.clone());
                    Vec::new()
                });
                drawn.push((mesh.runs[0], looks[0]));
            }
            _ => parts.push(source.clone()),
        }
    }
    for part in &mut parts {
        let drawn = match &part.form {
            Form::Mesh(mesh, _) => cubes.remove(&place(part, mesh)),
            Form::Volume(..) => None,
        };
        let Form::Mesh(mesh, looks) = &mut part.form else {
            continue;
        };
        if let Some(mut drawn) = drawn {
            drawn.sort_by_key(|(run, _)| *run);
            (mesh.runs, *looks) = (
                drawn.iter().map(|(run, _)| *run).collect(),
                drawn.iter().map(|(_, look)| *look).collect(),
            );
        }
    }
    let copies = parts.iter().flat_map(|part| {
        let stand = part.stand.iter().flat_map(|stand| &stand.copies);
        stand.map(|copy| {
            let mut one = part.clone();
            one.stand = None;
            one.placed.model *= *copy;
            one
        })
    });
    let copies: Vec<Source> = copies.collect();
    parts.retain(|part| part.stand.is_none());
    parts.extend(copies);
    parts
}

/// Everything a batch of bricks needs, collected on the render thread.
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Batch {
    /// The volume the bricks are of: another number, and none of what the
    /// bake kept is of it.
    volume: u32,
    /// The renderer's scene generation the batch reads.
    generation: u64,
    lattice: Lattice,
    bounces: u32,
    /// The parts there are, by their ids.
    sources: Sources,
    /// The voxel volumes there are, by their numbers.
    volumes: Vec<(u64, Arc<VoxelVolume>)>,
    work: Work,
    /// The world's light rows (`frame.rs` `light_row`).
    rows: Vec<f32>,
    sky: Sky,
    /// How the texture holds a probe.
    compact: bool,
    collect_ms: f64,
}

/// What a batch sends back, a few bricks at a time. The last of it carries
/// its end: a batch whose bricks have all come is over, wherever a frame
/// stopped taking them.
struct BrickResult {
    answer: Answer,
    end: Option<BatchEnd>,
}

enum Answer {
    Surveyed {
        found: Vec<(IVec2, Vec<IVec3>)>,
        ms: f64,
    },
    Baked(Settled),
    /// What was to mend is too much for that: its bricks are to bake whole.
    TooMuch,
}

struct BatchEnd {
    ms: f64,
    /// Triangles of the parts the batch traced.
    triangles: u32,
    /// Bytes of the bricks the bake keeps.
    bytes: u64,
}

/// A batch on its way, on the threads or in the host's worker.
struct Run {
    batch: Batch,
    /// The bricks baked and not sent yet, and where single probes were.
    baked: VecDeque<(IVec3, bake::BrickBaked)>,
    mended: VecDeque<[IVec3; 2]>,
    /// `next` gave the batch's last answer.
    over: bool,
}

impl Run {
    /// `field` is what the bake kept of the last batch.
    fn new(batch: Batch, field: &mut (u32, Field)) -> Self {
        if field.0 != batch.volume {
            *field = (batch.volume, Field::default());
        }
        field.1.keep(&batch.work.kept);
        Self {
            batch,
            baked: VecDeque::new(),
            mended: VecDeque::new(),
            over: false,
        }
    }

    /// The batch's next answer; `None` once it is over.
    fn next(&mut self, scene: &Scene, field: &mut Field) -> Option<Answer> {
        if self.over {
            return None;
        }
        let batch = &mut self.batch;
        let columns = std::mem::take(&mut batch.work.survey);
        if !columns.is_empty() {
            let started = Instant::now();
            let mut found: Vec<_> = (columns.into_iter())
                .map(|column| (column, Vec::new()))
                .collect();
            bake::parallel(&mut found, |(column, bricks)| {
                *bricks = survey::sheltered(scene, batch.lattice, *column);
            });
            field.shelter(&found);
            let ms = ms(started);
            let baked = batch.work.bake.is_empty() && batch.work.mend.is_none();
            self.over = baked && !field.frayed();
            return Some(Answer::Surveyed { found, ms });
        }
        let light = Light {
            lattice: batch.lattice,
            bounces: batch.bounces,
            rows: &batch.rows,
            sky: &batch.sky,
            opens: batch.work.opens,
        };
        let mut probes = 0;
        if let Some(changes) = batch.work.mend.take() {
            let Some(mended) = mend(scene, &light, field, changes) else {
                self.over = true;
                return Some(Answer::TooMuch);
            };
            probes = mended.probes;
            self.mended.extend(mended.changed);
        }
        let bricks = std::mem::take(&mut batch.work.bake);
        if !bricks.is_empty() {
            let baked = bake_bricks(scene, &light, field, &bricks);
            self.baked.extend(bricks.into_iter().zip(baked));
        }
        let some = self.baked.drain(..self.baked.len().min(TOGETHER)).collect();
        let mended = self.mended.drain(..self.mended.len().min(TOGETHER));
        let mut settled = field.settle(some, mended.collect(), batch.compact);
        settled.probes += probes;
        self.over = self.baked.is_empty() && self.mended.is_empty();
        Some(Answer::Baked(settled))
    }
}

/// Run a batch: build the trees of the meshes there are none of yet, then
/// bake its bricks. `emit` answers whether the batch is still wanted; once it
/// is not, the batch stops after the bricks it is at.
fn run_batch(mut batch: Batch, solids: &Mutex<Solids>, emit: &mut dyn FnMut(BrickResult) -> bool) {
    let started = Instant::now();
    // The render thread's alone again before it edits one, or it copies it.
    let volumes = std::mem::take(&mut batch.volumes);
    // One batch at a time: the one before may be at its last bricks.
    let mut solids = solids.lock().unwrap_or_else(PoisonError::into_inner);
    let sources = std::mem::take(&mut batch.sources);
    solids.see(batch.generation, &sources, volumes);
    // The parts are the render thread's alone again when it hears of it.
    drop(sources);
    let Solids { scene, field, .. } = &mut *solids;
    let Some((_, scene)) = scene else { return };
    let mut run = Run::new(batch, field);
    while let Some(answer) = run.next(scene, &mut field.1) {
        let end = run.over.then(|| BatchEnd {
            ms: run.batch.collect_ms + ms(started),
            triangles: scene.triangles() as u32,
            bytes: field.1.bytes(),
        });
        if !emit(BrickResult { answer, end }) {
            return;
        }
    }
}

/// What the batches' threads keep from one to the next: the meshes' trees and
/// the volumes' cells, what rays meet of a generation of the scene, and the
/// probes of a volume by its number.
#[derive(Default)]
struct Solids {
    trees: MeshTrees<MeshRange>,
    volumes: HashMap<u64, Arc<Cells>>,
    scene: Option<(u64, Scene)>,
    field: (u32, Field),
}

impl Solids {
    /// Have what rays meet of `sources`, the scene's at `generation`, once
    /// each mesh of theirs has a tree and each volume the cells it has now.
    fn see(
        &mut self,
        generation: u64,
        sources: &[Option<Source>],
        volumes: Vec<(u64, Arc<VoxelVolume>)>,
    ) {
        if (self.scene.as_ref()).is_some_and(|(seen, _)| *seen == generation) {
            return;
        }
        // It holds the cells, which the volumes' edits write.
        self.scene = None;
        let sources = gathered(sources);
        let meshes = sources.iter().filter_map(Source::mesh);
        let missing = (self.trees).keep(meshes, MeshSource::range);
        (self.trees).build(missing, MeshSource::read);
        let drawn: HashSet<u64> = sources.iter().filter_map(Source::volume).collect();
        self.volumes.retain(|number, _| drawn.contains(number));
        for (number, volume) in volumes {
            if drawn.contains(&number) {
                let cells = self.volumes.entry(number).or_default();
                Arc::make_mut(cells).follow(&volume);
            }
        }
        let scene = Scene::new(sources.iter().filter_map(|source| {
            let solid = match &source.form {
                Form::Mesh(mesh, looks) => self.trees.get(&mesh.range())?.solid(looks),
                Form::Volume(number, looks) => {
                    Solid::Cells(self.volumes.get(number)?.clone(), looks.clone())
                }
            };
            Some((solid, source.placed))
        }));
        self.scene = Some((generation, scene));
    }
}

/// Where a batch is being baked; dropping it stops the batch.
enum Job {
    Thread(Receiver<BrickResult>),
    /// In the host's worker ([`ProbeVolume::away`]).
    Away,
}

/// The volume on the GPU, and the bakes that keep it current.
pub(crate) struct ProbeVolume {
    pool: Pool,
    pub sampler: wgpu::Sampler,
    /// One slab instead of three: on a software adapter, where each
    /// filtered read costs a share of the frame.
    compact: bool,
    volume: Option<Volume>,
    /// The volume's number: a new one for another lattice or light.
    number: u32,
    schedule: Schedule,
    /// Its first bake began.
    open: bool,
    /// When it was asked for.
    asked: Instant,
    /// Bricks far off that did not just change wait until then.
    rest: Option<Instant>,
    /// The batch being baked, the columns it surveys and the rest after it.
    job: Option<Job>,
    surveying: Vec<IVec2>,
    rests: f64,
    solids: Arc<Mutex<Solids>>,
    /// The parts as the bake last read them.
    sources: Sources,
    /// The host's worker that bakes, from the first bake in it on.
    away: Option<Away>,
    /// The last batch baked here, not in the host's worker.
    here: bool,
    /// Bricks and probes the running bake has baked so far, and its
    /// milliseconds.
    bake_bricks: u32,
    bake_probes: u32,
    bake_ms: f64,
    /// The row each retained world light's bricks were last baked from, or
    /// are marked to bake from, and the neutral rig's rows: a change marks the
    /// bricks the old and the new row reach.
    pub light_rows: HashMap<RenderHandle, [f32; LIGHT_ROW]>,
    pub rig_rows: Vec<f32>,
    /// The lamps that wait to be taken in as they are now.
    unsteady: HashMap<RenderHandle, Unsteady>,
    /// The parts that changed since a bake last began, as it read them and as
    /// the next one will. One that came and left again in between, as a shot
    /// in flight does, is no change: it is not among them.
    changed: HashSet<Reading>,
    /// What else did since then.
    changes: Changes,
    /// A frame bakes next: single probes, where few see what changed.
    mends: bool,
    /// What the running batch mends.
    mending: Option<Changes>,
    /// The sky the volume follows, as `light_rows` keeps the lights.
    followed_sky: Option<BakedSky>,
    /// The sky light's intensity and irradiance the last batch of every brick
    /// read: one that bakes fewer bakes them by the same.
    sky_light: Option<(f32, [[f32; 4]; 9])>,
    readout: IndirectLightReadout,
    /// Bytes uploaded since the frame began.
    frame_upload: u64,
}

impl ProbeVolume {
    pub fn new(gpu: &Gpu) -> Self {
        let compact = gpu.adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        Self {
            pool: Pool::new(gpu, compact),
            compact,
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu probes"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            volume: None,
            number: 0,
            schedule: Schedule::default(),
            open: false,
            asked: Instant::now(),
            rest: None,
            job: None,
            surveying: Vec::new(),
            rests: 0.0,
            solids: Arc::default(),
            sources: Arc::default(),
            away: None,
            here: true,
            bake_bricks: 0,
            bake_probes: 0,
            bake_ms: 0.0,
            light_rows: HashMap::new(),
            rig_rows: Vec::new(),
            unsteady: HashMap::new(),
            changed: HashSet::new(),
            changes: Changes::default(),
            mends: false,
            mending: None,
            followed_sky: None,
            sky_light: None,
            readout: IndirectLightReadout::default(),
            frame_upload: 0,
        }
    }

    pub fn readout(&self) -> IndirectLightReadout {
        let Some(volume) = &self.volume else {
            return self.readout;
        };
        IndirectLightReadout {
            pending: self.schedule.dirty.is_some()
                || self.job.is_some()
                || volume.waiting()
                || !self.unsteady.is_empty(),
            probes: volume.probes() as u32,
            invalid: volume.invalid(),
            bricks: volume.len() as u32,
            bricks_sheltered: volume.sheltered() as u32,
            bricks_most: CAPACITY as u32,
            bricks_refused: volume.refused,
            bricks_pending: volume.pending_bricks(),
            box_unlit: volume.box_unlit(),
            bytes: self.pool.bytes(),
            walls: !self.compact,
            ..self.readout
        }
    }

    /// The frame uniform's rows: the place of the window's first brick in the
    /// table that says the slots, the spacing, and the mode (0 off, 1 the
    /// ambient light is the sky, 2 a floor; 3 and 4 the same with the one-slab
    /// encoding); and where that brick's first probe is.
    pub fn uniform(&self) -> [[f32; 4]; 2] {
        let Some(volume) = &self.volume else {
            return [[0.0; 4]; 2];
        };
        let mode = match volume.request.ambient {
            IndirectAmbient::Sky => 1.0,
            IndirectAmbient::Floor => 2.0,
        } + if self.compact { 2.0 } else { 0.0 };
        let first = volume.window & (WINDOW - 1);
        let first = (first.z * WINDOW.y + first.y) * WINDOW.x + first.x;
        let [x, y, z] = (volume.lattice)
            .position(volume.window * bake::SIDE)
            .to_array();
        [
            [first as f32, volume.lattice.spacing, mode, 0.0],
            [x, y, z, 0.0],
        ]
    }

    /// The texture the bricks are in.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.pool.view
    }

    /// A change inside the volume (or to the request) was seen now.
    pub fn touch(&mut self, now: Instant) {
        self.schedule.touch(now);
    }

    /// Whether the probes stand for the sky's shadow within `half_extent` of
    /// `centre`: the sky is the ambient light (or that is `dark`, and the
    /// sky's own light all there is), and what is sheltered there has its
    /// light.
    pub fn shades_sky(&self, centre: Vec3, half_extent: f32, dark: bool) -> bool {
        self.volume.as_ref().is_some_and(|volume| {
            (dark || volume.request.ambient == IndirectAmbient::Sky)
                && volume.shelters(centre - half_extent, centre + half_extent)
        })
    }

    /// Whether a batch should start now and none is running: something changed
    /// and its time has come, or a bake goes on.
    pub fn due(&self, now: Instant) -> bool {
        let Some(volume) = &self.volume else {
            return false;
        };
        let rested = self.rest.is_none_or(|rest| now >= rest);
        self.job.is_none()
            && (self.releases(now)
                || (self.open && (volume.busy() || (rested && volume.waiting()))))
    }

    /// Whether the volume's first bake is still to start, and may wait for
    /// the light of the sky: with another, every brick bakes again.
    pub fn opening(&self, now: Instant) -> bool {
        let waits = |(first, _)| now.duration_since(first) < MAX_WAIT;
        !self.open && self.schedule.dirty.is_some_and(waits)
    }

    /// Whether what changed is to be marked and released now. A new volume
    /// waits for nothing more.
    fn releases(&self, now: Instant) -> bool {
        let opens = !self.open && self.schedule.dirty.is_some();
        opens || self.schedule.due(now)
    }

    /// What changed is to bake, `at_once` if nothing had for a while before it:
    /// the bricks around it, or in a frame's own batch the probes that see it,
    /// which this answers.
    pub fn release(&mut self, at_once: bool) -> Option<Changes> {
        self.open = true;
        let mut changes = std::mem::take(&mut self.changes);
        changes.parts.extend(self.changed.drain());
        changes.at_once = at_once;
        let Some(volume) = &mut self.volume else {
            self.schedule.release(false);
            return None;
        };
        let mends = self.mends && !changes.is_empty() && volume.is_lit();
        if mends {
            volume.look_again(&changes);
        } else {
            volume.mark_changes(&changes);
        }
        let marked = volume.release(at_once);
        self.schedule.release(marked || mends);
        // With every brick all of it bakes.
        (mends && !volume.all_due()).then_some(changes)
    }

    /// The frame began: the frame before is the last one, uploads or none.
    pub fn begin_frame(&mut self) {
        self.readout.upload_bytes = self.frame_upload;
        self.frame_upload = 0;
    }

    /// Request a volume, move the one there is, or with `None` drop it.
    /// Returns whether the frame bind group must be rebuilt (the texture
    /// changed). `module` is `probe_texels.wgsl`, for the first volume.
    pub fn request(
        &mut self,
        gpu: &Gpu,
        descriptor: Option<IndirectLightDescriptor>,
        module: impl FnOnce() -> wgpu::ShaderModule,
    ) -> bool {
        let Some(descriptor) = descriptor else {
            return self.clear(gpu);
        };
        let kernel = &mut self.pool.kernel;
        kernel.get_or_insert_with(|| pool::kernel(gpu, &module()));
        let mut rebind = false;
        let now = Instant::now();
        match &mut self.volume {
            Some(volume) if volume.request == descriptor => return false,
            Some(volume) if volume.same_light(&descriptor) => volume.place(descriptor),
            _ => {
                // A running batch belongs to the old volume.
                self.job = None;
                self.rest = None;
                self.open = false;
                // It bakes at once, however the scene comes: until then its
                // places have no light of their own.
                self.schedule.dirty = None;
                self.schedule.changed = None;
                self.schedule.touch(now);
                self.asked = now;
                self.forget_changes();
                self.number = self.number.wrapping_add(1);
                self.volume = Some(Volume::new(descriptor));
                rebind = self.pool.clear(gpu);
            }
        }
        self.readout.enabled = true;
        rebind | self.show(gpu)
    }

    /// Bring the texture up to the bricks that came and went; answers whether
    /// it is another now.
    fn show(&mut self, gpu: &Gpu) -> bool {
        let Some(volume) = &mut self.volume else {
            return false;
        };
        let rebind = self.pool.grow(gpu, volume.slots());
        self.frame_upload += self.pool.show(gpu, volume);
        rebind
    }

    fn forget_changes(&mut self) {
        self.changed.clear();
        self.changes = Changes::default();
        self.mending = None;
    }

    /// Rays meet something else in a place now. Returns whether that is a
    /// change to any brick.
    fn note_place(&mut self, at: Aabb, glow: f32) -> bool {
        let reached = |volume: &Volume| volume.is_reached(at.min, at.max, glow_reach(glow));
        let reached = self.volume.as_ref().is_some_and(reached);
        if reached {
            self.changes.places.push(Place { at, glow });
        }
        reached
    }

    fn mark_refined(&mut self, min: Vec3, max: Vec3, since: u64, rough: bool) -> bool {
        self.volume
            .as_mut()
            .is_some_and(|volume| volume.mark_refined(min, max, since, rough))
    }

    /// The bake read `part` and does no longer, or will from its next time on.
    /// Returns whether that is a change to any brick.
    fn note_change(&mut self, part: &Reading) -> bool {
        let (reach, glow) = (part.reach, glow_reach(glow_of(part)));
        let reached = |volume: &Volume| volume.is_reached(reach.min, reach.max, glow);
        if reach.is_empty() || !self.volume.as_ref().is_some_and(reached) {
            return false;
        }
        if !self.changed.remove(part) {
            self.changed.insert(part.clone());
        }
        true
    }

    /// When what a light of the sky drifted to is baked, if one did.
    pub fn drift_due(&self) -> Option<Instant> {
        self.schedule.drifted.map(|last| last + DRIFT_OVER)
    }

    /// The scene is `by` from where it was, with every light in it.
    pub fn shift(&mut self, by: Vec3) {
        self.changed = (self.changed.drain())
            .map(|mut part| {
                part.shift(by);
                part
            })
            .collect();
        let changes = self.mending.iter_mut().chain([&mut self.changes]);
        changes.for_each(|changes| changes.shift(by));
        let unsteady = self.unsteady.values_mut().map(|lamp| &mut lamp.row);
        let rows = self.light_rows.values_mut().chain(unsteady);
        for row in rows.filter(|row| is_lamp(row)) {
            for (at, by) in row[4..7].iter_mut().zip(by.to_array()) {
                *at += by;
            }
        }
    }

    /// The lamps that came on or changed and have kept their light since for
    /// `after`, or gone on changing for [`MAX_WAIT`]: they are taken in now.
    pub fn steadied(&mut self, now: Instant, after: Duration) -> Vec<RenderHandle> {
        let steady = |_: &RenderHandle, lamp: &mut Unsteady| {
            now.duration_since(lamp.since) >= after || now.duration_since(lamp.first) >= MAX_WAIT
        };
        (self.unsteady.extract_if(steady))
            .map(|(handle, _)| handle)
            .collect()
    }

    /// A light changed and lights the world with `row` now (`None`: not at
    /// all): the bricks within reach of its old and new row rebake, unless it
    /// only flickers or drifts, or a lamp moved less than anything counts by.
    /// A lamp that comes on or changes once the volume bakes is taken in when
    /// it has been `steady`: a flash and a spark's glow never are. One that
    /// goes out is out at once.
    pub fn mark_light(
        &mut self,
        handle: RenderHandle,
        mut row: Option<[f32; LIGHT_ROW]>,
        steady: bool,
    ) -> bool {
        let Some(volume) = self.volume.as_mut() else {
            return false;
        };
        let unsteady = self.unsteady.remove(&handle);
        let old = self.light_rows.get(&handle).copied();
        if let (Some(old), Some(row)) = (&old, &mut row) {
            let at = |row: &[f32; LIGHT_ROW]| Vec3::from_slice(&row[4..7]);
            if is_lamp(old) && is_lamp(row) && at(old).abs_diff_eq(at(row), STILL) {
                row[4..7].copy_from_slice(&old[4..7]);
            }
        }
        if old == row {
            return false;
        }
        if let (Some(old), Some(row)) = (&old, &row) {
            if drifts(old, row) {
                self.schedule.drifted = Some(Instant::now());
                return false;
            }
            if flickers(old, row) {
                return false;
            }
        }
        if let Some(row) = row.filter(|row| is_lamp(row) && self.open && !steady) {
            let now = Instant::now();
            let changed = |first| Unsteady {
                row,
                since: now,
                first,
            };
            let lamp = match unsteady {
                Some(lamp) if flickers(&lamp.row, &row) => lamp,
                Some(lamp) => changed(lamp.first),
                None => changed(now),
            };
            self.unsteady.insert(handle, lamp);
            return false;
        }
        match row {
            Some(row) => self.light_rows.insert(handle, row),
            None => self.light_rows.remove(&handle),
        };
        let mut rows = [old, row];
        if let [Some(old), Some(row)] = &mut rows {
            if old[3..] == row[3..] {
                // What it changed by, once.
                for (row, old) in row[..3].iter_mut().zip(&old[..3]) {
                    *row = (*row - old).abs();
                }
                rows[0] = None;
            }
        }
        for row in rows.iter().flatten() {
            if !is_lamp(row) {
                volume.mark_light(row);
            } else if !volume.lit_by(row).is_empty() {
                self.changes.lamps.push(*row);
            }
        }
        true
    }

    /// The rows a batch bakes from, given the world lights' rows now in order
    /// of their handles, before it takes its work. A light whose bricks are
    /// not all to bake lights these by the row it has, as the others are:
    /// every brick of a light holds one level, which a flicker or a slow
    /// fade is measured from. So does a lamp that waits to be taken in, and
    /// one that never was is left out.
    fn bakes_from(
        &mut self,
        mut rows: Vec<(RenderHandle, [f32; LIGHT_ROW])>,
    ) -> Vec<(RenderHandle, [f32; LIGHT_ROW])> {
        let Some(volume) = &self.volume else {
            return rows;
        };
        let whole = |row: &[f32; LIGHT_ROW]| volume.all_lit_due(row);
        self.light_rows.retain(|handle, row| {
            let lit = rows.binary_search_by_key(handle, |(handle, _)| *handle);
            lit.is_ok() || !whole(row)
        });
        let waits = |handle: &RenderHandle| self.unsteady.contains_key(handle);
        rows.retain(|(handle, _)| !waits(handle) || self.light_rows.contains_key(handle));
        for (handle, row) in &mut rows {
            match self.light_rows.get(handle) {
                Some(kept) if waits(handle) || !(whole(row) && whole(kept)) => *row = *kept,
                None if !whole(row) => {}
                _ => {
                    self.light_rows.insert(*handle, *row);
                }
            }
        }
        rows
    }

    /// The neutral rig's rows now: if they changed, the bricks within reach
    /// of the old and new rows rebake.
    pub fn mark_rig(&mut self, rows: Vec<f32>) -> bool {
        if rows == self.rig_rows {
            return false;
        }
        let Some(volume) = self.volume.as_mut() else {
            return false;
        };
        for row in self.rig_rows.as_chunks::<LIGHT_ROW>().0 {
            volume.mark_light(row);
        }
        for row in rows.as_chunks::<LIGHT_ROW>().0 {
            volume.mark_light(row);
        }
        self.rig_rows = rows;
        true
    }

    /// The light of the sky changed: every brick rebakes.
    pub fn mark_probes(&mut self) -> bool {
        match self.volume.as_mut() {
            Some(volume) => {
                volume.mark_all();
                true
            }
            None => false,
        }
    }

    /// The next batches bake here and whole bricks, or where and what a frame's
    /// do: in the host's worker, if there is one. Each place keeps the probes
    /// it baked, so in another the volume starts anew.
    pub fn bakes_here(&mut self, here: bool) {
        self.mends = !here;
        if !here {
            self.away = self.away.take().or_else(Away::new);
        }
        let here = here || self.away.is_none();
        if std::mem::replace(&mut self.here, here) != here && self.readout.bakes > 0 {
            if let Some(volume) = &mut self.volume {
                self.number = self.number.wrapping_add(1);
                volume.mark_all();
                volume.release(true);
            }
        }
    }

    /// Take `batch` as the one that runs.
    fn begin(&mut self, batch: &Batch) {
        self.surveying.clone_from(&batch.work.survey);
        self.mending.clone_from(&batch.work.mend);
        self.rests = batch.work.rest;
    }

    /// Start `batch` on a worker thread.
    pub fn start(&mut self, batch: Batch) {
        self.begin(&batch);
        if let Some(away) = &mut self.away {
            away.start(batch);
            self.job = Some(Job::Away);
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let solids = self.solids.clone();
        self.job = Some(Job::Thread(receiver));
        let spawned = std::thread::Builder::new()
            .name("rusty-probe-bake".to_owned())
            .spawn(move || {
                run_batch(batch, &solids, &mut |result| sender.send(result).is_ok());
            });
        if spawned.is_err() {
            // The batch is dropped: the volume stays as it was.
            self.job = None;
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                crate::gpu::report(
                    "render-wgpu: the indirect light volume does not bake: its thread could not start",
                );
            });
        }
    }

    /// Take finished bricks of the running batch and upload them, for about
    /// [`SHARE`] of a frame or [`OPENING_SHARE`]; the next frame goes on. Returns whether the frame
    /// bind group must be rebuilt.
    pub fn poll(&mut self, gpu: &Gpu) -> bool {
        let started = Instant::now();
        let dark = (self.volume.as_ref()).is_some_and(|volume| volume.box_unlit() > 0);
        let share = if dark { OPENING_SHARE } else { SHARE };
        while started.elapsed() < share {
            let result = match &self.job {
                Some(Job::Thread(results)) => match results.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.job = None;
                        None
                    }
                    Err(mpsc::TryRecvError::Empty) => None,
                },
                Some(Job::Away) => self.away.as_mut().and_then(Away::take),
                None => None,
            };
            let Some(result) = result else { break };
            self.absorb(gpu, result);
        }
        self.show(gpu)
    }

    /// Stop the running batch, if there is one, and take what it sent: what it
    /// still had to do is to do again, for the next.
    pub fn recall(&mut self, gpu: &Gpu) {
        if let Some(Job::Thread(results)) = self.job.take() {
            for result in results.try_iter() {
                self.absorb(gpu, result);
            }
        }
        if let Some(volume) = &mut self.volume {
            volume.recall(&std::mem::take(&mut self.surveying));
        }
        self.bake_whole();
    }

    /// What the first bake reads changed. While none of its light is there it
    /// starts over: a level comes in several calls, and without the roof of
    /// the last its rooms would be lit as open ones until they bake again.
    /// One that keeps changing has the light of a first look by `MAX_WAIT`.
    pub fn begin_again(&mut self, gpu: &Gpu, now: Instant) {
        let dark = !self.volume.as_ref().is_some_and(Volume::is_lit);
        if self.open && dark && now.duration_since(self.asked) < MAX_WAIT {
            self.recall(gpu);
            self.open = false;
        }
    }

    /// What was to be mended bakes in whole bricks.
    fn bake_whole(&mut self) {
        let volume = self.volume.as_mut();
        if let Some((volume, changes)) = volume.zip(self.mending.take()) {
            volume.mark_changes(&changes);
            volume.release(changes.at_once);
        }
    }

    /// Run `batch` inline, on this thread's workers, and upload it: for
    /// tools and tests that want the volume before the next frame. Returns
    /// whether the frame bind group must be rebuilt.
    pub fn bake_now(&mut self, gpu: &Gpu, batch: Batch) -> bool {
        self.begin(&batch);
        let mut results = Vec::new();
        run_batch(batch, &self.solids, &mut |result| {
            results.push(result);
            true
        });
        for result in results {
            self.absorb(gpu, result);
        }
        self.show(gpu)
    }

    fn absorb(&mut self, gpu: &Gpu, BrickResult { answer, end }: BrickResult) {
        let Some(volume) = self.volume.as_mut() else {
            return;
        };
        match answer {
            Answer::Surveyed { found, ms } => {
                self.surveying.clear();
                self.readout.survey_ms = ms;
                volume.surveyed(found);
            }
            Answer::TooMuch => self.bake_whole(),
            Answer::Baked(settled) => {
                self.bake_probes += settled.probes;
                let slots = (settled.blocks.iter()).map(|brick| Some(volume.brick(*brick)?.slot));
                self.frame_upload += self.pool.upload(gpu, &settled.texels, slots);
                for (brick, report) in &settled.bricks {
                    if volume.arrived(*brick, report) {
                        self.bake_bricks += 1;
                    }
                    self.readout.brick_ms = report.ms;
                    self.readout.brick_ms_max = self.readout.brick_ms_max.max(report.ms);
                }
            }
        }
        let Some(BatchEnd {
            ms,
            triangles,
            bytes,
        }) = end
        else {
            return;
        };
        self.job = None;
        self.readout.triangles = triangles;
        self.readout.kept_bytes = bytes;
        self.bake_ms += ms;
        if self.mending.take().is_none() {
            let rest = Duration::from_secs_f64(ms * self.rests / 1000.0);
            self.rest = Some(Instant::now() + rest);
        }
        if !self.volume.as_ref().is_some_and(Volume::waiting) {
            let ms = std::mem::take(&mut self.bake_ms);
            let bricks = std::mem::take(&mut self.bake_bricks);
            let probes = std::mem::take(&mut self.bake_probes);
            if probes > 0 {
                self.readout.bake_ms = ms;
                self.readout.bakes += 1;
                self.readout.last_batch_bricks = bricks;
                self.readout.last_batch_probes = probes;
            }
        }
    }

    /// Drop the volume (the request went away). Returns whether the frame
    /// bind group must be rebuilt.
    pub fn clear(&mut self, gpu: &Gpu) -> bool {
        self.schedule.dirty = None;
        self.job = None;
        self.away = None;
        self.solids = Arc::default();
        self.sources = Arc::default();
        self.volume = None;
        let rebind = self.pool.clear(gpu);
        self.light_rows.clear();
        self.rig_rows.clear();
        self.unsteady.clear();
        self.forget_changes();
        self.readout = IndirectLightReadout {
            bakes: self.readout.bakes,
            brick_ms_max: self.readout.brick_ms_max,
            ..IndirectLightReadout::default()
        };
        rebind
    }
}

impl Renderer {
    /// The next batch of probe work from the retained scene as it stands:
    /// the parts, the light rows and the sky; `None` when nothing is to do.
    /// Pending while the sky's light is read back, with nothing taken yet.
    pub(crate) fn probe_batch(&mut self, now: Instant) -> Poll<Option<Batch>> {
        let mut mend = None;
        if self.probes.releases(now) {
            mend = self.probes.release(self.probes.schedule.at_once);
        }
        // A batch of some bricks lights them by the sky the others have.
        if (self.probes.volume.as_ref()).is_some_and(Volume::all_due) {
            let lit = self
                .tables
                .environment
                .sky_light
                .filter(|light| light.intensity > 0.0);
            let read = match lit {
                Some(_) => match self.sky_light.read_irradiance(&self.gpu) {
                    Poll::Ready(read) => read,
                    Poll::Pending => return Poll::Pending,
                },
                None => None,
            };
            // The light read may still be an earlier sky's: later ones are
            // compared with that.
            let wanted = self.baked_sky();
            self.probes.followed_sky = (read.as_ref())
                .and_then(|(of, _)| self.baked_sky_of(of.background.clone(), of.intensity));
            self.probes.sky_light = read.map(|(of, coefficients)| (of.intensity, coefficients));
            // What drifted so far is in this batch, but for a sky not read yet.
            let drifted = &mut self.probes.schedule.drifted;
            *drifted =
                (self.probes.followed_sky != wanted).then(|| drifted.unwrap_or_else(Instant::now));
        }
        Poll::Ready(self.probe_batch_under(self.probes.sky_light, mend))
    }

    /// The sky the bake reads now, while its light is on.
    fn baked_sky(&self) -> Option<BakedSky> {
        let light = self.tables.environment.sky_light?;
        self.baked_sky_of(self.sky_source(), light.intensity)
    }

    /// `source` at `intensity` as the bake reads it, unless that is none.
    fn baked_sky_of(&self, source: SkySource, intensity: f32) -> Option<BakedSky> {
        if intensity <= 0.0 {
            return None;
        }
        let mean = |id| Some(self.tables.texture_thumbs.get(id)?.mean_all());
        let color = match &source {
            SkySource::Color(color) => Some(*color),
            SkySource::Panorama {
                first,
                second,
                amount,
            } => mean(first)
                .zip(mean(second))
                .map(|(a, b)| std::array::from_fn(|c| a[c] + (b[c] - a[c]) * amount)),
            SkySource::Captured { .. } => None,
        };
        let level = color.map(|color| color.map(|c| c * intensity));
        Some(BakedSky { source, level })
    }

    /// The sky or its light changed: every brick of the volume follows it,
    /// at once or, while it only drifts, once that adds up or ends.
    pub(crate) fn touch_sky(&mut self) {
        let sky = self.baked_sky();
        if sky == self.probes.followed_sky {
            return;
        }
        if let (Some(was), Some(is)) = (&self.probes.followed_sky, &sky) {
            if was.drifts(is) {
                self.probes.schedule.drifted = Some(Instant::now());
                return;
            }
        }
        self.follow_sky();
    }

    /// Every brick of the volume rebakes by the sky and its lights as they
    /// are now. The sky's light is built from it over the next frames.
    pub(crate) fn follow_sky(&mut self) {
        self.probes.followed_sky = self.baked_sky();
        self.sky_light.change(self.scene_generation);
        self.touch_indirect_light();
    }

    /// What the sky and its lights drifted to is baked once they have kept
    /// still for `still`.
    pub(crate) fn settle_sky(&mut self, now: Instant, still: Duration) {
        if self.probes.schedule.drift_over(now, still) && self.sky_drifted() {
            self.follow_sky();
        }
    }

    /// Whether the sky or a light of it is not as the volume follows it: one
    /// that drifted away and back is.
    fn sky_drifted(&self) -> bool {
        self.probes.followed_sky != self.baked_sky()
            || self.probes.light_rows.iter().any(|(handle, baked)| {
                !is_lamp(baked) && self.world_light_row(*handle).as_ref() != Some(baked)
            })
    }

    /// The batch under a sky light of this intensity and these irradiance
    /// coefficients, if one is lit: what changed that is to `mend`, or bricks.
    fn probe_batch_under(
        &mut self,
        sky_light: Option<(f32, [[f32; 4]; 9])>,
        mend: Option<Changes>,
    ) -> Option<Batch> {
        let descriptor = self.tables.environment.indirect_light?;
        let started = Instant::now();
        if !self.probes.volume.as_ref()?.waiting() && mend.is_none() {
            return None;
        }
        let sources = self.probe_sources();
        let mut lights: Vec<_> = self
            .tables
            .lights
            .iter()
            .filter_map(|handle| Some((*handle, self.world_light_row(*handle)?)))
            .collect();
        lights.sort_by_key(|(handle, _)| *handle);
        // What this batch reads is not a change for the next frame.
        let lights = self.probes.bakes_from(lights);
        let mut rows = self.world_rig_rows();
        self.probes.rig_rows = rows.clone();
        rows.extend(lights.iter().flat_map(|(_, row)| row));
        let pi = std::f32::consts::PI;
        let mut sky = Sky::NONE;
        for row in rows.as_chunks::<LIGHT_ROW>().0 {
            let color = Vec3::new(row[0], row[1], row[2]);
            match row[3] as u32 {
                // Uniform radiance L gives irradiance πL; a floor keeps its
                // ambient rows in the shader instead.
                0 if descriptor.ambient == IndirectAmbient::Sky => sky.uniform += color / pi,
                1 => {
                    // E(n) = mix(ground, sky, n.y/2 + 1/2) from L = a + b·y.
                    let ground = Vec3::new(row[12], row[13], row[14]);
                    sky.a += (ground + color) / (2.0 * pi);
                    sky.b += (color - ground) * (3.0 / (4.0 * pi));
                }
                _ => {}
            }
        }
        if let Some((intensity, coefficients)) = sky_light {
            // Irradiance coefficients become radiance through the band
            // factors (π, 2π/3, π/4), scaled by the light's intensity.
            let bands = [
                pi,
                2.0 * pi / 3.0,
                2.0 * pi / 3.0,
                2.0 * pi / 3.0,
                pi / 4.0,
                pi / 4.0,
                pi / 4.0,
                pi / 4.0,
                pi / 4.0,
            ];
            let mut harmonics = [Vec3::ZERO; 9];
            for (index, c) in coefficients.iter().enumerate() {
                harmonics[index] = Vec3::new(c[0], c[1], c[2]) * (intensity / bands[index]);
            }
            sky.harmonics = Some(harmonics);
        }
        let volume = self.probes.volume.as_mut()?;
        Some(Batch {
            volume: self.probes.number,
            generation: self.tables.parts.readings,
            lattice: volume.lattice,
            bounces: descriptor.bounces.max(1),
            sources,
            volumes: self.volumes.held(),
            work: volume.take_work(self.tables.parts.readings, mend)?,
            rows,
            sky,
            compact: self.probes.compact,
            collect_ms: ms(started),
        })
    }

    /// What the bake reads of every part: of those written since it last did,
    /// anew. While changes gather that have marked no bricks yet it goes on
    /// with what it has read: the bricks baked meanwhile would hold what no
    /// later change is measured from.
    fn probe_sources(&mut self) -> Sources {
        let gathering = self.probes.schedule.dirty.is_some();
        if gathering || self.tables.parts.written.is_empty() {
            return self.probes.sources.clone();
        }
        self.tables.parts.readings += 1;
        let written = std::mem::take(&mut self.tables.parts.written);
        let mut sources = std::mem::take(&mut self.probes.sources);
        let list = Arc::make_mut(&mut sources);
        list.resize(self.tables.parts.meta.len(), None);
        for id in written.iter() {
            list[id as usize] = self.probe_source(id);
        }
        self.probes.sources = sources.clone();
        sources
    }

    fn probe_source(&self, id: PartId) -> Option<Source> {
        let read = self.tables.parts.reading(id)?;
        let part = self.tables.parts.meta[id as usize].as_ref()?;
        let form = match read.shape {
            Shape::Mesh {
                geometry,
                first,
                count,
                look,
                blended,
                shadow_transmission,
            } => {
                let mesh = MeshSource {
                    // One skinned on the CPU has new geometry in every pose.
                    cpu: (self.part_mesh(part)).map_or(geometry, |mesh| mesh.cpu.clone()),
                    pose: self.skinned_pose(&part.mesh).map(Arc::new),
                    runs: vec![(first, count)],
                };
                let look = CellLook {
                    look,
                    blended,
                    two_sided: read.two_sided,
                    shadow_transmission,
                    ..CellLook::default()
                };
                Form::Mesh(mesh, Arc::new([look]))
            }
            Shape::Volume(volume) => Form::Volume(volume.number, volume.looks),
        };
        Some(Source {
            form,
            placed: Placed {
                model: read.model,
                two_sided: read.two_sided,
            },
            stand: read.stand,
        })
    }

    /// The bake reads the parts and the lamps again that have stood, or kept
    /// their light, for long enough, or in a still all of them. Returns
    /// whether a lamp is among them.
    pub(crate) fn take_in_rested(&mut self, now: Instant, still: bool) -> bool {
        self.tables.parts.settle(now, still);
        let after = if still { Duration::ZERO } else { DEBOUNCE };
        let mut marked = false;
        for handle in self.probes.steadied(now, after) {
            let row = self.world_light_row(handle);
            marked |= self.probes.mark_light(handle, row, true);
        }
        marked
    }

    /// Take in every part that changed since the last frame in what the bake
    /// reads of it: the bricks where it was and where it is are marked when the
    /// next bake begins. A part written again as it was, or made again (a
    /// material stepping its texture through a flipbook), marks nothing, and
    /// neither does one that moves on (`Parts::stir`). Returns whether any
    /// brick is to follow.
    #[allow(
        clippy::mutable_key_type,
        reason = "a reading hashes and compares its geometry by address"
    )]
    pub(crate) fn mark_part_changes(&mut self) -> bool {
        let parts = &mut self.tables.parts;
        let former = std::mem::take(&mut parts.former);
        let relit = std::mem::take(&mut parts.relit);
        let posed = std::mem::take(&mut parts.posed);
        let carved = std::mem::take(&mut parts.carved);
        parts.redetailed.clear();
        let refined = std::mem::take(&mut parts.refined);
        if !self.probes.open {
            // Every brick is still to bake.
            return false;
        }
        let parts = &self.tables.parts;
        let now: Vec<Reading> = relit.iter().filter_map(|id| parts.reading(id)).collect();
        // Of a scatter run made again, only the copies that differ changed:
        // they are marked by the place, not one by one.
        let copies = |readings: &[Reading]| -> HashSet<Reading> {
            readings.iter().flat_map(Reading::standing).collect()
        };
        let mut around: HashMap<IVec3, (Aabb, f32)> = HashMap::new();
        for copy in copies(&former).symmetric_difference(&copies(&now)) {
            let place = (copy.bounds.min / BRICK).floor().as_ivec3();
            let (reach, glow) = around.entry(place).or_insert((Aabb::EMPTY, 0.0));
            *reach = reach.union(&copy.bounds);
            *glow = glow.max(glow_of(copy));
        }
        let own = |readings: Vec<Reading>| -> HashSet<Reading> {
            let alone = |reading: &Reading| reading.stand.is_none();
            readings.into_iter().filter(alone).collect()
        };
        let (former, now) = (own(former), own(now));
        let mut marked = false;
        for reading in former.symmetric_difference(&now) {
            marked |= self.probes.note_change(reading);
        }
        for now in posed.iter().filter_map(|id| parts.reading(id)) {
            marked |= self.probes.note_place(now.bounds, glow_of(&now));
        }
        let spacing = (self.tables.environment.indirect_light).map_or(0.0, |light| light.spacing);
        for (at, since, wide) in refined {
            if wide > FINE * spacing {
                marked |=
                    (self.probes).mark_refined(at.min, at.max, since, wide >= ROUGH * spacing);
            }
        }
        for (at, glow) in carved.into_iter().chain(around.into_values()) {
            marked |= self.probes.note_place(at, glow);
        }
        marked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bake is asked for while a frame's own is under way: what that was to
    /// mend bakes in the bricks around it.
    #[test]
    fn what_a_batch_called_back_was_to_mend_bakes_in_whole_bricks() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut probes = ProbeVolume::new(&gpu);
        probes.volume = Some(volume::tests::ground());
        let at = Aabb {
            min: Vec3::new(19.0, 0.0, 19.0),
            max: Vec3::new(21.0, 2.0, 21.0),
        };
        probes.mending = Some(Changes {
            places: vec![Place { at, glow: 0.0 }],
            ..Changes::default()
        });
        // Its thread has sent nothing yet.
        let (_thread, results) = mpsc::channel();
        probes.job = Some(Job::Thread(results));

        probes.recall(&gpu);
        assert!(probes.job.is_none() && probes.mending.is_none());
        let volume = probes.volume.as_mut().expect("the volume");
        let work = volume.take_work(1, None).expect("bricks to bake");
        assert_eq!(work.bake.len(), 8);
    }

    /// A room's roof comes in the call after its first frame, while its first
    /// bake is under way: that one is over, and the next has the roof.
    #[test]
    fn the_first_bake_starts_over_with_what_comes_before_its_light() {
        use render_host_contracts::{
            RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
        };
        use render_model::{Geometry, RenderDiff, RenderFrameDiff, RenderHandle, RenderNode};
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, crate::RendererOptions::default());
        let create = |renderer: &mut Renderer, handle| {
            let ops = vec![RenderDiff::Create {
                handle: RenderHandle::new(handle),
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            }];
            let issues = renderer.apply(&RenderFrameDiff { ops }, &crate::NoResources);
            assert!(issues.is_empty());
        };
        create(&mut renderer, 1);
        // Large enough to still bake when the next frame draws.
        renderer.set_indirect_light(Some(IndirectLightDescriptor {
            center: [0.0; 3],
            extent: [24.0, 12.0, 24.0],
            spacing: 0.5,
            bounces: 4,
            ambient: IndirectAmbient::Sky,
            origin: [0; 3],
        }));
        let camera = RendererCompositionCamera {
            id: "camera".to_owned(),
            pose: RendererCameraPose {
                position: [0.0, 0.0, 3.0],
                pitch_degrees: 0.0,
                yaw_degrees: 0.0,
            },
            basis: None,
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: 60.0,
                near: 0.1,
                far: 100.0,
            },
            motion: None,
            viewmodel_fov_y_degrees: 0.0,
        };
        let target = crate::OffscreenTarget::new(&gpu, 64, 36, renderer.samples());
        renderer.render_offscreen(&camera, &target);
        let read = |renderer: &Renderer| renderer.probes.sources.iter().flatten().count();
        assert!(renderer.probes.open && renderer.probes.job.is_some());
        assert_eq!(read(&renderer), 1);
        create(&mut renderer, 2);
        renderer.render_offscreen(&camera, &target);
        assert!(renderer.probes.open && renderer.probes.job.is_some());
        assert_eq!(read(&renderer), 2);
    }

    #[test]
    fn a_drift_is_over_once_after_it_has_been_still_long_enough() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        assert!(!schedule.drift_over(start, Duration::ZERO));
        schedule.drifted = Some(start);
        assert!(!schedule.drift_over(start + DRIFT_OVER / 2, DRIFT_OVER));
        schedule.drifted = Some(start + DRIFT_OVER / 2);
        assert!(!schedule.drift_over(start + DRIFT_OVER, DRIFT_OVER));
        assert!(schedule.drift_over(start + DRIFT_OVER * 2, DRIFT_OVER));
        assert!(!schedule.drift_over(start + DRIFT_OVER * 3, DRIFT_OVER));
    }

    #[test]
    fn one_change_bakes_soon_and_a_scene_that_keeps_changing_waits() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        assert!(!schedule.due(start));
        schedule.touch(start);
        assert!(!schedule.due(start));
        // More of it by then waits no longer.
        schedule.touch(start + GATHER / 2);
        assert!(schedule.due(start + GATHER));
        // Released, and changed again right after: it waits until it is still.
        schedule.release(true);
        schedule.touch(start + DEBOUNCE / 2);
        assert!(!schedule.due(start + DEBOUNCE));
        assert!(schedule.due(start + DEBOUNCE * 2));
        // Every frame changes something: the first change's age decides.
        let mut now = start + DEBOUNCE / 2;
        let first = now;
        while now < first + MAX_WAIT - DEBOUNCE / 2 {
            now += DEBOUNCE / 2;
            schedule.touch(now);
            assert!(!schedule.due(now), "{:?}", now - first);
        }
        assert!(schedule.due(first + MAX_WAIT));
        // After a quiet while one change is one again, and what was gone by
        // then is none.
        for marked in [true, false] {
            schedule.release(marked);
            schedule.touch(now + DEBOUNCE);
            assert!(schedule.due(now + DEBOUNCE + GATHER), "{marked}");
        }
    }
}
