//! Cards: scatter copies drawn as views of their mesh (`rusty::card`,
//! `impostor_bake.wgsl`).
//!
//! A scatter patch's card level shows its mesh as a quad facing the eye. The
//! renderer draws the mesh from each of a grid of directions around it into
//! three atlases: its colour and coverage, its normals and the light it lets
//! through, and its depth, roughness and occlusion, each mesh group with its
//! own material. The atlases are the textures of a material of their own,
//! whose parameters say how the grid lies, and a fragment of the quad follows
//! its ray through the views around its direction.
//!
//! A bake is spread over frames, as many views each as the GPU draws in
//! [`BUDGET_MS`], or in [`BUDGET_SHARE`] of the frame before where that is
//! more, the smallest cards first. Until it is done, copies at that distance
//! go on drawing the level before, and after a change to the mesh or its
//! materials the cards baked before it. A change during a bake starts it
//! again. Cards the patches ask for no more, having changed to another grid
//! or to none, are let go of, a bake of them included. What the atlases hold
//! is derived from the mesh and its materials alone.

use crate::Instant;
use std::collections::{BTreeSet, HashMap, VecDeque};

use glam::{Mat4, Vec2, Vec3, Vec4};
use render_model::{
    MaterialAlphaModeDescriptor, MaterialFoliageDescriptor, MaterialNormalMapDescriptor,
    MaterialOcclusionMapDescriptor, MaterialWindDescriptor, RenderMaterialDescriptor,
    ScatterImpostor,
};

use crate::apply::MaterialParams;
use crate::shaders::{Entry, Features};
use crate::tables::{GpuMesh, GpuTexture, NodeKind};
use crate::timing::{GpuPassTiming, PassTimer};
use crate::Renderer;

/// What a frame's part of a bake may take of the GPU, in milliseconds.
const BUDGET_MS: f64 = 1.0;
/// Or as a share of the time since the frame before, up to
/// [`LONGEST_FRAME_MS`] of it: copies whose cards are not baked draw as
/// meshes, and a wood of them makes frames so slow that a millisecond of each
/// would keep them so for long.
const BUDGET_SHARE: f64 = 0.1;
const LONGEST_FRAME_MS: f64 = 250.0;
/// What a view's pixels and passes cost, in triangles. A view's work is this
/// and its mesh's triangles, so what a light mesh's views took says what a
/// heavy one's will.
const VIEW_WORK: f64 = 100_000.0;
/// Views of a light mesh a frame bakes for each [`BUDGET_MS`] before one has
/// been timed, or where none can be.
const UNTIMED_VIEWS: u32 = 2;
/// The most views of a light mesh a frame bakes for each [`BUDGET_MS`], and so
/// the most work whatever was timed: their passes are recorded on the CPU, and
/// a frame of a heavy mesh's could outlast the driver's patience.
const MOST_VIEWS: u32 = 32;
/// Samples a texel side a view is drawn at, each of [`SAMPLES`]; it reads the
/// mesh's maps as much finer (`FINER` in impostor_bake.wgsl).
const SUPERSAMPLED: u32 = 4;
/// The widest a view is drawn; wider ones have fewer samples a texel.
const WIDEST_VIEW: u32 = 1024;
/// The bake's samples a pixel (`SAMPLES` in impostor_bake.wgsl).
const SAMPLES: u32 = 4;
/// Texels around a view the mesh never reaches: a filtered read at its edge
/// finds nothing there.
const GUARD: u32 = 2;
/// A view's least side at its smallest level.
const LEAST_CELL: u32 = 4;
/// The bounds a view is fitted to, over the mesh's own.
const MARGIN: f32 = 1.01;
/// `Bake` in impostor_bake.wgsl, at a uniform offset each.
const BAKE_BYTES: u64 = 112;
/// `Reduce` in impostor_bake.wgsl.
const REDUCE_BYTES: u64 = 16;
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DATA_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The atlases' formats: colour; normal and transmission; depth, roughness
/// and occlusion.
const FORMATS: [wgpu::TextureFormat; 3] = [COLOR_FORMAT, DATA_FORMAT, DATA_FORMAT];
const ATLASES: [&str; 3] = ["colour", "normals", "surface"];
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const PASS: &str = "impostor-bake";

/// The cards baked and being baked, for diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ImpostorReadout {
    /// Meshes with cards, a mesh with other materials or other views again.
    pub impostors: u32,
    /// Their atlases' bytes.
    pub bytes: u64,
    /// Bakes asked for and not yet drawn.
    pub pending: u32,
    /// The most bytes the atlases and the targets baking draws into have
    /// taken together.
    pub peak_bytes: u64,
    /// Cards this device had no memory for: their copies draw the level
    /// before.
    pub refused: u32,
    /// The last bake's milliseconds from when it was asked for to when its
    /// cards could draw, and the frames it was spread over.
    pub ready_ms: f64,
    pub frames: u32,
    /// Bakes done since the renderer was made.
    pub bakes: u64,
}

/// How a card's grid of views lies: everything a bake depends on beside the
/// mesh and its materials.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Grid {
    views: u32,
    texels: u32,
    /// Degrees below level the lowest views look up from.
    lowest: f32,
    levels: u32,
}

impl Grid {
    /// What `asked` gives on a device whose textures are at most `widest`
    /// texels a side: at least the least grid that surrounds a mesh.
    fn of(asked: &ScatterImpostor, widest: u32) -> Self {
        let views = u32::from(asked.views).clamp(2, 32);
        let mut texels = (u32::from(asked.texels).clamp(16, 1024) / 8) * 8;
        while views * texels > widest && texels > 16 {
            texels -= 8;
        }
        let levels = (1..16)
            .take_while(|level| texels % (1 << level) == 0 && texels >> level >= LEAST_CELL)
            .count() as u32
            + 1;
        Self {
            views,
            texels,
            lowest: asked.lowest_elevation.clamp(0.0, 90.0),
            levels,
        }
    }

    fn side(&self) -> u32 {
        self.views * self.texels
    }

    /// The bytes of its three atlases with their levels.
    fn bytes(&self) -> u64 {
        (0..self.levels)
            .map(|level| u64::from(self.side() >> level).pow(2) * 4 * 3)
            .sum()
    }

    /// The side a view is drawn at, and its samples a texel side.
    fn drawn(&self) -> (u32, u32) {
        let across = (WIDEST_VIEW / self.texels).clamp(1, SUPERSAMPLED);
        (self.texels * across, across)
    }

    /// The bytes of the targets a view is drawn into: three colours and a
    /// depth at [`SAMPLES`], and the colours resolved.
    fn scratch_bytes(&self) -> u64 {
        let (side, _) = self.drawn();
        u64::from(side).pow(2) * 4 * (4 * u64::from(SAMPLES) + 3)
    }

    /// The direction view `(x, y)` is seen from (`rusty::card`
    /// `card_direction`).
    fn direction(&self, x: u32, y: u32) -> Vec3 {
        let low = self.lowest.to_radians().sin();
        let f = Vec2::new(x as f32, y as f32) / (self.views - 1) as f32 * 2.0 - Vec2::ONE;
        let p = Vec2::new(f.x + f.y, f.x - f.y) * 0.5;
        let spread = Vec3::new(p.x, (1.0 - p.x.abs() - p.y.abs()).max(0.0), p.y).normalize();
        let height = spread.y * (1.0 + low) - low;
        let level =
            ((1.0 - height * height).max(0.0) / (1.0 - spread.y * spread.y).max(1e-8)).sqrt();
        Vec3::new(spread.x * level, height, spread.z * level)
    }
}

/// The mesh's reach a view is fitted to (`rusty::card` `card_reach`).
#[derive(Clone, Copy)]
struct Extent {
    middle: Vec3,
    half: Vec3,
    radius: f32,
    /// Its outlines as the shader reads them (`packed`), a near card's first.
    outlines: [[[f32; 4]; 4]; 2],
}

impl Extent {
    fn of(mesh: &GpuMesh) -> Self {
        let middle = (mesh.bounds.min + mesh.bounds.max) * 0.5;
        let positions = mesh.cpu.positions();
        let radius = (positions.iter())
            .map(|point| (point.x - middle.x).hypot(point.z - middle.z))
            .fold(0.0, f32::max);
        let mut extent = Self {
            middle,
            half: ((mesh.bounds.max - mesh.bounds.min) * 0.5 * MARGIN).max(Vec3::splat(1e-3)),
            radius: (radius * MARGIN).max(1e-3),
            outlines: Default::default(),
        };
        let points = (positions.iter()).map(|point| Vec3::new(point.x, point.y, point.z));
        extent.outlines = outlines(points, &extent).map(|outlines| packed(&outlines));
        extent
    }

    fn reach(&self, axis: Vec3) -> f32 {
        let level = Vec2::new(axis.x, axis.z).length();
        (axis.abs().dot(self.half)).min(self.radius * level + self.half.y * axis.y.abs())
    }

    /// The mesh's space to the view from `toward`, at `share` of the view's
    /// side.
    fn view(&self, toward: Vec3, share: f32) -> Mat4 {
        let level = Vec2::new(toward.z, -toward.x);
        let right = match level.length() {
            across if across < 1e-4 => Vec3::X,
            across => Vec3::new(level.x / across, 0.0, level.y / across),
        };
        let up = toward.cross(right);
        let row = |axis: Vec3, scale: f32, offset: f32| {
            let axis = axis * scale;
            axis.extend(offset - axis.dot(self.middle))
        };
        Mat4::from_cols(
            row(right, share / self.reach(right), 0.0),
            row(up, share / self.reach(up), 0.0),
            row(toward, 0.5 / self.reach(toward), 0.5),
            Vec4::W,
        )
        .transpose()
    }
}

/// The bands of heights an eye looks from that have outlines of their own
/// (`rusty::card` `CARD_BANDS`).
const BANDS: usize = 6;
/// The heights a mesh's radii are taken over.
const RINGS: usize = 64;
/// The widest a corner stands, in radii of its mesh.
const WIDEST: f32 = 2.0;
/// The numbers of the outlines: a band's four corners.
type Outlines = [[[f32; 2]; 4]; BANDS];

/// What `points` show an eye at any height and from any side, in outline: of
/// each band the corners on the right, bottom to top, `rusty::card`
/// `card_corner`: four of them for a near card, and the first and the last for
/// any other, whose copies are mostly too small for more to pay. What a mesh
/// reaches at each height it reaches all round.
fn outlines(points: impl Iterator<Item = Vec3>, extent: &Extent) -> [Outlines; 2] {
    // How far the mesh reaches at each height, below 0 where it has no point:
    // a crown's tip alone in its ring reaches 0.
    let mut rings = [-1f32; RINGS];
    let bottom = extent.middle.y - extent.half.y;
    let tall = extent.half.y * 2.0 / RINGS as f32;
    for point in points {
        let across = (point.x - extent.middle.x).hypot(point.z - extent.middle.z);
        let ring = &mut rings[(((point.y - bottom) / tall) as usize).min(RINGS - 1)];
        *ring = ring.max(across * MARGIN);
    }
    let bands: [[_; 2]; BANDS] = std::array::from_fn(|band| {
        let heights = [0.0, 0.25, 0.5, 0.75, 1.0].map(|at| (band as f32 + at) / BANDS as f32);
        // How far the outline reaches along a direction, with its place's
        // two numbers for axes.
        let reach = |angle: f32| {
            let (up, right) = angle.sin_cos();
            let mut most = f32::MIN;
            for height in heights {
                let level = (1.0 - height * height).max(0.0).sqrt();
                let along = up / (extent.radius * height + extent.half.y * level);
                let round = (right / extent.radius).hypot(along * height);
                for (at, radius) in rings
                    .iter()
                    .enumerate()
                    .filter(|(_, radius)| **radius >= 0.0)
                {
                    let low = at as f32 * tall - extent.half.y;
                    let up = (low * level * along).max((low + tall) * level * along);
                    most = most.max(up + radius * round);
                }
            }
            most
        };
        const LINES: usize = 32;
        let lines: [[f32; 3]; LINES - 1] = std::array::from_fn(|at| {
            let angle = ((at + 1) as f32 / LINES as f32 - 0.5) * std::f32::consts::PI;
            [angle.cos(), angle.sin(), reach(angle)]
        });
        let quarter = std::f32::consts::FRAC_PI_2;
        let [low, high] = [-reach(-quarter), reach(quarter)];
        let level = |line: [f32; 3], up: f32| [(line[2] - line[1] * up) / line[0], up];
        let meet = |a: [f32; 3], b: [f32; 3]| {
            let up = (a[2] * b[0] - b[2] * a[0]) / (a[1] * b[0] - b[1] * a[0]);
            level(a, up)
        };
        // The one or three of those lines that with the lowest and the
        // highest level hold the least.
        let mut least = [(f32::MAX, [[0.0; 2]; 4]); 2];
        let mut hold = |kind: usize, corners: [[f32; 2]; 4]| {
            let area = (corners.windows(2))
                .map(|pair| (pair[1][1] - pair[0][1]) * (pair[0][0] + pair[1][0]))
                .sum::<f32>();
            let turns = corners.windows(2).all(|pair| pair[1][1] >= pair[0][1]);
            let fits = corners.iter().all(|at| (0.0..=WIDEST).contains(&at[0]));
            if turns && fits && area < least[kind].0 {
                least[kind] = (area, corners);
            }
        };
        for (at, &lower) in lines.iter().enumerate() {
            let ends = [level(lower, low), level(lower, high)];
            for kind in 0..2 {
                hold(kind, [ends[0], ends[0], ends[1], ends[1]]);
            }
            for (at, &middle) in lines.iter().enumerate().skip(at + 1) {
                for &upper in &lines[at + 1..] {
                    let turns = [meet(lower, middle), meet(middle, upper)];
                    hold(0, [ends[0], turns[0], turns[1], level(upper, high)]);
                }
            }
        }
        least.map(|(_, corners)| corners)
    });
    [0, 1].map(|kind| bands.map(|band| band[kind]))
}

/// `outlines` as `rusty::card` reads them: bytes, rounded outward, three to a
/// float.
fn packed(outlines: &Outlines) -> [[f32; 4]; 4] {
    let mut bytes = [0u32; BANDS * 8];
    for (corner, into) in (outlines.iter().flatten()).zip(bytes.as_chunks_mut::<2>().0) {
        let up = (corner[1] * 0.5 + 0.5) * 255.0;
        let up = if corner[1] > 0.0 {
            up.ceil()
        } else {
            up.floor()
        };
        into[0] = (corner[0] / WIDEST * 255.0).ceil().clamp(0.0, 255.0) as u32;
        into[1] = up.clamp(0.0, 255.0) as u32;
    }
    let mut out = [[0f32; 4]; 4];
    for (into, bytes) in out
        .as_flattened_mut()
        .iter_mut()
        .zip(bytes.as_chunks::<3>().0)
    {
        *into = (bytes[0] | bytes[1] << 8 | bytes[2] << 16) as f32;
    }
    out
}

/// How a card draws what was baked: the same atlases under each.
type Drawn = (bool, bool);

/// One set of cards: a mesh under the materials its slots are bound to, seen
/// from a grid.
struct Card {
    asset: String,
    overrides: Vec<(u16, String)>,
    grid: Grid,
    /// The materials asked for it: views blended, depth written.
    drawn: BTreeSet<Drawn>,
    /// When it was asked for, or changed, and not yet baked since.
    asked: Option<Instant>,
    /// The mesh and materials the cards drawn now were baked from; empty
    /// before the first bake.
    sources: Vec<String>,
    refused: bool,
    /// The mesh's reach when it was last baked.
    extent: Option<Extent>,
}

impl Card {
    fn material(key: &str, (blended, depth): Drawn) -> String {
        let views = if blended { "blended" } else { "nearest" };
        let depth = if depth { "/depth" } else { "" };
        format!("{key}/{views}{depth}")
    }
}

/// One mesh group as a bake draws it.
struct Group {
    material: wgpu::BindGroup,
    first: u32,
    count: u32,
}

/// The bake under way: everything it reads, held as it was when it started.
struct Bake {
    key: String,
    sources: Vec<String>,
    mesh: std::sync::Arc<GpuMesh>,
    groups: Vec<Group>,
    extent: Extent,
    /// The descriptor its materials are made from.
    descriptor: RenderMaterialDescriptor,
    atlases: [wgpu::Texture; 3],
    /// Each atlas's first level, drawn into.
    cells: [wgpu::TextureView; 3],
    /// The view's targets: multisampled, resolved, and the depth.
    targets: [wgpu::TextureView; 3],
    resolved: [wgpu::TextureView; 3],
    depth: wgpu::TextureView,
    views: wgpu::BindGroup,
    view_stride: u32,
    reduces: wgpu::Buffer,
    reduce_stride: u32,
    grid: Grid,
    /// The views drawn so far, and the frames they took.
    done: u32,
    frames: u32,
}

impl Bake {
    fn left(&self) -> u32 {
        self.grid.views * self.grid.views - self.done
    }

    /// What one of its views costs, in views of a light mesh.
    fn work(&self) -> f64 {
        let indices: u32 = self.groups.iter().map(|group| group.count).sum();
        1.0 + f64::from(indices / 3) / VIEW_WORK
    }
}

/// The work `budget` milliseconds of a frame hold, in views of a light mesh of
/// which one takes `view_ms`.
fn share_of(budget: f64, view_ms: Option<f64>) -> f64 {
    let most = budget / BUDGET_MS * f64::from(MOST_VIEWS);
    let views = view_ms.map_or(budget / BUDGET_MS * f64::from(UNTIMED_VIEWS), |ms| {
        budget / ms.max(1e-3)
    });
    views.min(most)
}

struct Pipelines {
    bake: wgpu::RenderPipeline,
    reduce: wgpu::RenderPipeline,
}

pub(crate) struct Impostors {
    layout: wgpu::BindGroupLayout,
    reduce_layout: wgpu::BindGroupLayout,
    pipelines: Option<Pipelines>,
    /// Every card asked for, by the key its textures are named by.
    cards: HashMap<String, Card>,
    /// Those to bake.
    queue: VecDeque<String>,
    /// When a frame last baked its share.
    advanced: Option<Instant>,
    baking: Option<Bake>,
    timer: Option<PassTimer>,
    /// The work the frame being timed baked ([`Bake::work`]).
    timed: Option<f64>,
    /// The measured GPU milliseconds of a light mesh's view, [`VIEW_WORK`].
    view_ms: Option<f64>,
    /// The triangles drawn in the place of cards yet to bake.
    standing_in: u64,
    readout: ImpostorReadout,
}

/// The most triangles, over every patch, that draw in the place of cards yet
/// to bake: a wood of heavy trees drawn whole outlasts the driver's patience,
/// and the first cards are a few frames away.
const MOST_STANDING_IN: u64 = 100_000_000;

impl Impostors {
    pub fn new(gpu: &crate::Gpu) -> Self {
        let device = &gpu.device;
        let uniform = |bytes, visibility| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(bytes),
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(PASS),
            entries: &[uniform(BAKE_BYTES, wgpu::ShaderStages::VERTEX_FRAGMENT)],
        });
        let read = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let reduce_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("impostor-reduce"),
            entries: &[
                uniform(REDUCE_BYTES, wgpu::ShaderStages::FRAGMENT),
                read(1),
                read(2),
                read(3),
            ],
        });
        Self {
            layout,
            reduce_layout,
            pipelines: None,
            cards: HashMap::new(),
            queue: VecDeque::new(),
            advanced: None,
            baking: None,
            timer: PassTimer::new(gpu, PASS),
            timed: None,
            view_ms: None,
            standing_in: 0,
            readout: ImpostorReadout::default(),
        }
    }

    pub fn readout(&self) -> ImpostorReadout {
        let drawn = || self.cards.values().filter(|card| !card.sources.is_empty());
        ImpostorReadout {
            impostors: drawn().count() as u32,
            bytes: drawn().map(|card| card.grid.bytes()).sum(),
            pending: self.pending() as u32,
            refused: self.cards.values().filter(|card| card.refused).count() as u32,
            ..self.readout
        }
    }

    pub fn timing(&self) -> GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }

    /// Bakes asked for and not yet drawn.
    fn pending(&self) -> usize {
        self.queue.len() + usize::from(self.baking.is_some())
    }

    /// Whether a patch's copies, of so many triangles, draw as meshes in the
    /// place of cards yet to bake. The count starts again with the next bakes.
    pub(crate) fn stand_in(&mut self, triangles: u64) -> bool {
        let standing = self.standing_in.saturating_add(triangles);
        let room = standing <= MOST_STANDING_IN;
        if room && self.pending() > 0 {
            self.standing_in = standing;
        }
        room
    }

    /// Bake `key` again, or for the first time.
    fn ask(&mut self, key: &str) {
        if self.pending() == 0 {
            self.standing_in = 0;
        }
        if let Some(card) = self.cards.get_mut(key) {
            card.asked.get_or_insert_with(Instant::now);
            card.refused = false;
        }
        if self.baking.as_ref().is_some_and(|bake| bake.key == key) {
            self.baking = None;
        }
        if !self.queue.iter().any(|queued| queued == key) {
            self.queue.push_back(key.to_owned());
        }
    }

    /// The keys baked, or being baked, from `source`.
    fn made_from(&self, source: &str) -> Vec<String> {
        let baking = (self.baking.iter())
            .filter(|bake| bake.sources.iter().any(|from| from == source))
            .map(|bake| bake.key.clone());
        let baked = (self.cards.iter())
            .filter(|(_, card)| card.sources.iter().any(|from| from == source))
            .map(|(key, _)| key.clone());
        baking
            .chain(baked)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// How much work this frame bakes, in views of a light mesh.
    fn share(&mut self) -> f64 {
        let frame = (self.advanced.replace(Instant::now()))
            .map_or(0.0, |before| before.elapsed().as_secs_f64() * 1e3);
        let budget = (frame.min(LONGEST_FRAME_MS) * BUDGET_SHARE).max(BUDGET_MS);
        share_of(budget, self.view_ms)
    }

    /// The smallest card waiting: it is the soonest done, and the farther
    /// copies' cards, which most copies draw, are the smaller.
    fn next(&mut self) -> Option<String> {
        let bytes = |key: &String| self.cards.get(key).map_or(0, |card| card.grid.bytes());
        let (at, _) = (self.queue.iter().enumerate()).min_by_key(|(_, key)| bytes(key))?;
        self.queue.remove(at)
    }

    fn collect(&mut self, gpu: &crate::Gpu) {
        let Some(timer) = &mut self.timer else {
            return;
        };
        if let (Some(ms), Some(work)) = (timer.collect_newest(gpu), self.timed) {
            let ms = ms / work;
            // Smoothed: a view's cost varies with the mesh's side and what
            // else the GPU does.
            self.view_ms = Some(self.view_ms.map_or(ms, |before| before * 0.7 + ms * 0.3));
        }
    }

    fn pipelines(
        &mut self,
        device: &wgpu::Device,
        layouts: &mut crate::pipelines::Layouts,
    ) -> &Pipelines {
        self.pipelines.get_or_insert_with(|| {
            let shader = crate::pipelines::standard(layouts.shaders.module(
                device,
                Entry::ImpostorBake,
                Features::default(),
            ));
            let targets = FORMATS.map(|format| Some(format.into()));
            let make = |groups: &[Option<&wgpu::BindGroupLayout>],
                        vertex,
                        buffers: &[_],
                        fragment,
                        samples| {
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(fragment),
                    bind_group_layouts: groups,
                    immediate_size: 0,
                });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(fragment),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some(vertex),
                        compilation_options: Default::default(),
                        buffers,
                    },
                    primitive: Default::default(),
                    depth_stencil: (samples > 1).then_some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(crate::depth::NEARER),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(fragment),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
            Pipelines {
                bake: make(
                    &[Some(&self.layout), Some(&layouts.material)],
                    "vs_bake",
                    &crate::pipelines::mesh_buffers(Features::default(), false),
                    "fs_bake",
                    SAMPLES,
                ),
                reduce: make(
                    &[None, None, Some(&self.reduce_layout)],
                    "vs_reduce",
                    &[],
                    "fs_reduce",
                    1,
                ),
            }
        })
    }
}

fn views<const N: usize>(textures: &[wgpu::Texture; N], level: u32) -> [wgpu::TextureView; N] {
    textures.each_ref().map(|texture| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    })
}

/// A buffer of uniforms, each at an aligned offset, and that stride.
fn uniforms(gpu: &crate::Gpu, label: &str, rows: &[Vec<u8>]) -> (wgpu::Buffer, u32) {
    let alignment = gpu.device.limits().min_uniform_buffer_offset_alignment as usize;
    let stride = rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .next_multiple_of(alignment.max(1));
    let mut bytes = vec![0u8; (stride * rows.len()).max(16)];
    for (row, at) in rows.iter().zip((0..).step_by(stride)) {
        bytes[at..at + row.len()].copy_from_slice(row);
    }
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    gpu.queue.write_buffer(&buffer, 0, &bytes);
    (buffer, stride as u32)
}

impl Renderer {
    /// The material the cards of static mesh `asset` draw with, its slots
    /// bound as `overrides` say (its own bindings otherwise): defined once
    /// they are baked, which this asks for.
    pub(crate) fn impostor_material(
        &mut self,
        asset: &str,
        overrides: &[(u16, String)],
        asked: &ScatterImpostor,
    ) -> String {
        let grid = Grid::of(asked, self.gpu.device.limits().max_texture_dimension_2d);
        let mut key = format!(
            "impostor/{}x{}@{}/{asset}",
            grid.views, grid.texels, grid.lowest
        );
        for (slot, material) in overrides {
            key.push_str(&format!("/{slot}={material}"));
        }
        let drawn = (asked.blend, asked.depth);
        let card = self
            .impostors
            .cards
            .entry(key.clone())
            .or_insert_with(|| Card {
                asset: asset.to_owned(),
                overrides: overrides.to_vec(),
                grid,
                drawn: BTreeSet::new(),
                asked: None,
                sources: Vec::new(),
                refused: false,
                extent: None,
            });
        let added = card.drawn.insert(drawn);
        let material = Card::material(&key, drawn);
        if card.sources.is_empty() {
            if card.asked.is_none() && !card.refused {
                self.impostors.ask(&key);
            }
        } else if added {
            // Its atlases are there already: another material over them.
            let made = (card.drawn.iter())
                .find_map(|drawn| self.tables.names.get(&Card::material(&key, *drawn)))
                .and_then(|id| self.tables.materials.get(id))
                .map(|row| (row.descriptor.clone(), self.impostors.cards[&key].grid));
            if let Some((descriptor, grid)) = made {
                self.insert_card_material(&key, drawn, descriptor, grid);
            }
        }
        material
    }

    /// Bake again what was baked from `source`, a mesh or material defined
    /// anew: what was baked draws until then.
    pub(crate) fn renew_impostors(&mut self, source: &str) {
        for key in self.impostors.made_from(source) {
            self.impostors.ask(&key);
        }
    }

    /// Release what was baked from `source`, a mesh or material released.
    /// Answers the released materials, whose users the caller rebuilds.
    pub(crate) fn forget_impostors(&mut self, source: &str) -> Vec<u32> {
        let made = self.impostors.made_from(source);
        made.iter().flat_map(|key| self.release_card(key)).collect()
    }

    /// Let go of a card's atlases and materials, answering the materials.
    fn release_card(&mut self, key: &str) -> Vec<u32> {
        let impostors = &mut self.impostors;
        impostors.queue.retain(|queued| queued != key);
        if impostors
            .baking
            .as_ref()
            .is_some_and(|bake| bake.key == key)
        {
            impostors.baking = None;
        }
        let Some(card) = impostors.cards.remove(key) else {
            return Vec::new();
        };
        for atlas in ATLASES {
            self.tables.textures.remove(&format!("{key}/{atlas}"));
        }
        (card.drawn.iter())
            .filter_map(|drawn| self.tables.names.get(&Card::material(key, *drawn)))
            .filter(|id| self.tables.materials.remove(*id))
            .collect()
    }

    /// Let go of the cards, baked or on their way, that no patch asks for
    /// while patches still scatter their mesh: those drew it from another
    /// grid. A mesh no patch scatters just now keeps its cards until it is
    /// released, for the patches a field makes when its trees come back.
    fn retire_impostors(&mut self) {
        let unused: Vec<String> = (self.impostors.cards.iter())
            .filter(|(key, card)| {
                let users = |name: &str| {
                    (self.tables.names.get(name)).map_or_else(Vec::new, |id| self.users_of(id))
                };
                (card.drawn.iter()).all(|drawn| users(&Card::material(key, *drawn)).is_empty())
                    && users(&card.asset).into_iter().any(|user| {
                        matches!(
                            self.tables.nodes.get(&user).map(|node| &node.kind),
                            Some(NodeKind::Scatter(patch))
                                if crate::apply::scatters(patch, &card.asset, &card.overrides)
                        )
                    })
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in unused {
            self.release_card(&key);
        }
    }

    /// Bake the frame's share of the cards asked for; with `all`, every one
    /// of them. Those done draw from this frame on.
    pub(crate) fn advance_impostors(&mut self, all: bool) {
        self.retire_impostors();
        self.impostors.collect(&self.gpu);
        let mut share = if all {
            f64::INFINITY
        } else {
            self.impostors.share()
        };
        let mut timed = !all;
        while share > 0.0 {
            if self.impostors.baking.is_none() && !self.start_bake() {
                return;
            }
            let (left, work) = (self.impostors.baking.as_ref())
                .map_or((0, 1.0), |bake| (bake.left(), bake.work()));
            // A frame bakes one view at least, and starts none it has no room for.
            let most = if all { f64::from(MOST_VIEWS) } else { share };
            let room = (most / work) as u32;
            if room == 0 && !timed && !all {
                return;
            }
            let views = left.min(room.max(1));
            if self.bake_views(views, timed) {
                self.finish_bake();
            }
            timed = false;
            share -= f64::from(views) * work;
        }
    }

    /// Cards are asked for and not yet drawn.
    pub(crate) fn impostors_pending(&self) -> bool {
        self.impostors.pending() > 0
    }

    /// Start the first bake asked for whose mesh and materials are defined.
    /// One whose are not is left out: the patch asks again when they are.
    fn start_bake(&mut self) -> bool {
        while let Some(key) = self.impostors.next() {
            match self.prepare_bake(&key) {
                Some(Ok(bake)) => {
                    let baked: u64 = (self.impostors.cards.values())
                        .filter(|card| !card.sources.is_empty())
                        .map(|card| card.grid.bytes())
                        .sum();
                    let peak = &mut self.impostors.readout.peak_bytes;
                    *peak = (*peak).max(baked + bake.grid.bytes() + bake.grid.scratch_bytes());
                    self.impostors.baking = Some(bake);
                    return true;
                }
                Some(Err(())) => {
                    if let Some(card) = self.impostors.cards.get_mut(&key) {
                        card.refused = true;
                        card.asked = None;
                    }
                }
                None => {
                    if let Some(card) = self.impostors.cards.get_mut(&key) {
                        card.asked = None;
                    }
                }
            }
        }
        false
    }

    /// Everything the bake of `key` reads and draws into: None while the
    /// mesh or a material it draws is not defined, an error where the device
    /// has no memory for it.
    fn prepare_bake(&mut self, key: &str) -> Option<Result<Bake, ()>> {
        let card = self.impostors.cards.get(key)?;
        let grid = card.grid;
        let mut sources = vec![card.asset.clone()];
        let mesh_id = self.tables.names.get(&card.asset)?;
        let mut mesh = self.tables.static_meshes.get(mesh_id)?.clone();
        let extent = Extent::of(&mesh);
        if mesh.cubes.is_some() {
            // The bake's pass draws vertex streams, which are there for the
            // bake alone.
            match crate::apply::as_streams(&self.gpu, &mesh) {
                Ok(streams) => mesh = std::sync::Arc::new(streams),
                Err(_) => return Some(Err(())),
            }
        }
        let mut rows = Vec::new();
        for (slot, first, count) in &mesh.groups {
            let name = (card.overrides.iter())
                .rfind(|(bound, _)| bound == slot)
                .map(|(_, material)| material)
                .or_else(|| mesh.slots.get(slot))?;
            sources.push(name.clone());
            let id = self.tables.names.get(name)?;
            if self.tables.materials.waiting().contains_key(&id) {
                return None;
            }
            rows.push((self.tables.materials.get(id)?.clone(), *first, *count));
        }
        // What the whole card takes from the materials it shows: the most
        // any of them has.
        let mut transmission = [0f32; 3];
        let mut wind: Option<MaterialWindDescriptor> = None;
        for (row, _, _) in &rows {
            if let Some(foliage) = row.descriptor.foliage {
                for (most, own) in transmission.iter_mut().zip(foliage.transmission) {
                    *most = most.max(own);
                }
            }
            let own = row.descriptor.wind.map(|own| MaterialWindDescriptor {
                flutter: 0.0,
                ..own
            });
            wind = own
                .filter(|own| own.bend > wind.map_or(0.0, |most| most.bend))
                .or(wind);
        }
        let most = transmission.iter().sum::<f32>();
        let any = |held: fn(&RenderMaterialDescriptor) -> bool| {
            rows.iter().any(|(row, _, _)| held(&row.descriptor))
        };
        let descriptor = RenderMaterialDescriptor {
            texture: Some(format!("{key}/{}", ATLASES[0])),
            roughness: 1.0,
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            double_sided: true,
            normal_map: Some(MaterialNormalMapDescriptor {
                texture: format!("{key}/{}", ATLASES[1]),
                scale: 1.0,
            }),
            occlusion_map: Some(MaterialOcclusionMapDescriptor {
                texture: format!("{key}/{}", ATLASES[2]),
                strength: 1.0,
                roughness_metalness: false,
            }),
            foliage: (most > 0.0).then_some(MaterialFoliageDescriptor { transmission }),
            wind,
            sinks_under_snow: any(|material| material.sinks_under_snow),
            keep_dry: !rows.is_empty() && !any(|material| !material.keep_dry),
            ..RenderMaterialDescriptor::plain(key.to_owned())
        };
        let gpu = self.gpu.clone();
        let device = &gpu.device;
        let layout = self.impostors.layout.clone();
        self.impostors.pipelines(device, &mut self.layouts);

        // Each view of each group.
        let inner = grid.texels as f32;
        let share = (inner - 2.0 * GUARD as f32) / inner;
        let mut draws = Vec::new();
        for view in 0..grid.views * grid.views {
            let toward = grid.direction(view % grid.views, view / grid.views);
            let to_view = extent.view(toward, share);
            for (row, _, _) in &rows {
                let material = &row.descriptor;
                let [color, tint] = [material.color, material.texture_tint];
                let cutoff = match material.alpha_mode {
                    MaterialAlphaModeDescriptor::Mask { cutoff } => cutoff,
                    _ => 0.0,
                };
                let lets = material.foliage.map_or(0.0, |foliage| {
                    foliage.transmission.iter().sum::<f32>() / most.max(1e-6)
                });
                let occlusion = (material.occlusion_map.as_ref()).map_or(0.0, |map| {
                    if map.roughness_metalness {
                        2.0
                    } else {
                        1.0
                    }
                });
                let mut floats = to_view.to_cols_array().to_vec();
                floats.extend([
                    color[0] * tint[0],
                    color[1] * tint[1],
                    color[2] * tint[2],
                    1.0,
                    cutoff,
                    lets,
                    0.0,
                    0.0,
                    f32::from(u8::from(material.normal_map.is_some())),
                    occlusion,
                    f32::from(u8::from(mesh.vertex_occlusion)),
                    f32::from(u8::from(material.voxel_surface.is_some())),
                ]);
                draws.push(bytemuck::cast_slice(&floats).to_vec());
            }
        }
        let (view_buffer, view_stride) = uniforms(&gpu, "impostor views", &draws);
        // Each view's cell, then each level's.
        let (side, across) = grid.drawn();
        let mut reduces: Vec<Vec<u8>> = (0..grid.views * grid.views)
            .map(|view| {
                let first = [view % grid.views, view / grid.views].map(|at| -((at * side) as i32));
                bytemuck::cast_slice(&[first[0], first[1], across as i32, 0]).to_vec()
            })
            .collect();
        reduces.push(bytemuck::cast_slice(&[0i32, 0, 2, 0]).to_vec());
        let (reduce_buffer, reduce_stride) = uniforms(&gpu, "impostor cells", &reduces);

        let target = |label, format, side, samples, levels| {
            let sampled = if samples == 1 {
                wgpu::TextureUsages::TEXTURE_BINDING
            } else {
                wgpu::TextureUsages::empty()
            };
            wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
                mip_level_count: levels,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | sampled,
                view_formats: &[],
            }
        };
        let mut wanted: Vec<wgpu::TextureDescriptor<'_>> = Vec::new();
        for format in FORMATS {
            wanted.push(target(
                "impostor atlas",
                format,
                grid.side(),
                1,
                grid.levels,
            ));
            wanted.push(target("impostor view", format, side, SAMPLES, 1));
            wanted.push(target("impostor view resolved", format, side, 1, 1));
        }
        wanted.push(target("impostor depth", DEPTH_FORMAT, side, SAMPLES, 1));
        let mut made = Vec::new();
        for descriptor in &wanted {
            match crate::gpu::allocating(device, || device.create_texture(descriptor)) {
                Ok(texture) => made.push(texture),
                Err(_) => return Some(Err(())),
            }
        }
        let depth = made.pop()?;
        let pick = |offset: usize| std::array::from_fn(|at| made[at * 3 + offset].clone());
        let atlases: [wgpu::Texture; 3] = pick(0);
        Some(Ok(Bake {
            key: key.to_owned(),
            sources,
            groups: (rows.iter())
                .map(|(row, first, count)| Group {
                    material: row.bind_group.clone(),
                    first: *first,
                    count: *count,
                })
                .collect(),
            mesh,
            extent,
            descriptor,
            cells: views(&atlases, 0),
            atlases,
            targets: views(&pick(1), 0),
            resolved: views(&pick(2), 0),
            depth: depth.create_view(&Default::default()),
            views: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("impostor views"),
                layout: &layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &view_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(BAKE_BYTES),
                    }),
                }],
            }),
            view_stride,
            reduces: reduce_buffer,
            reduce_stride,
            grid,
            done: 0,
            frames: 0,
        }))
    }

    /// Draw the next `count` views of the bake under way; after the last,
    /// the atlases' smaller levels. True when it is done.
    fn bake_views(&mut self, count: u32, timed: bool) -> bool {
        let device = &self.gpu.device;
        let impostors = &mut self.impostors;
        let (Some(bake), Some(pipelines)) = (&mut impostors.baking, &impostors.pipelines) else {
            return false;
        };
        let grid = bake.grid;
        let total = grid.views * grid.views;
        let last = (bake.done + count).min(total);
        let bind = |sources: &[wgpu::TextureView; 3]| {
            let texture = |at: usize| wgpu::BindGroupEntry {
                binding: at as u32 + 1,
                resource: wgpu::BindingResource::TextureView(&sources[at]),
            };
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("impostor cells"),
                layout: &impostors.reduce_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &bake.reduces,
                            offset: 0,
                            size: wgpu::BufferSize::new(REDUCE_BYTES),
                        }),
                    },
                    texture(0),
                    texture(1),
                    texture(2),
                ],
            })
        };
        let resolved = bind(&bake.resolved);
        let timer = impostors.timer.as_ref().filter(|_| timed);
        let writes = |begin, end| timer.and_then(|timer| timer.render_writes_between(begin, end));
        let finishes = last == total;
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(PASS) });
        for view in bake.done..last {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("impostor view"),
                color_attachments: &std::array::from_fn::<_, 3, _>(|at| {
                    Some(wgpu::RenderPassColorAttachment {
                        view: &bake.targets[at],
                        depth_slice: None,
                        resolve_target: Some(&bake.resolved[at]),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Discard,
                        },
                    })
                }),
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &bake.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: crate::depth::CLEAR,
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: writes(view == bake.done, false),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipelines.bake);
            pass.set_vertex_buffer(0, bake.mesh.vertices.slice());
            pass.set_index_buffer(bake.mesh.indices.slice(), wgpu::IndexFormat::Uint32);
            for (group, at) in bake.groups.iter().zip(view * bake.groups.len() as u32..) {
                pass.set_bind_group(0, &bake.views, &[at * bake.view_stride]);
                pass.set_bind_group(1, &group.material, &[]);
                pass.draw_indexed(group.first..group.first + group.count, 0, 0..1);
            }
            drop(pass);
            let mut pass = reduce_pass(
                &mut encoder,
                &bake.cells,
                writes(false, view + 1 == last && !finishes),
            );
            pass.set_pipeline(&pipelines.reduce);
            pass.set_bind_group(2, &resolved, &[view * bake.reduce_stride]);
            let [x, y] = [view % grid.views, view / grid.views].map(|at| at * grid.texels);
            pass.set_scissor_rect(x, y, grid.texels, grid.texels);
            pass.draw(0..3, 0..1);
        }
        if finishes {
            let mut above = views(&bake.atlases, 0);
            for level in 1..grid.levels {
                let sources = bind(&above);
                let into = views(&bake.atlases, level);
                let mut pass =
                    reduce_pass(&mut encoder, &into, writes(false, level + 1 == grid.levels));
                pass.set_pipeline(&pipelines.reduce);
                pass.set_bind_group(2, &sources, &[total * bake.reduce_stride]);
                pass.draw(0..3, 0..1);
                drop(pass);
                above = into;
            }
        }
        let work = f64::from(last - bake.done) * bake.work();
        bake.done = last;
        bake.frames += 1;
        if let Some(timer) = impostors.timer.as_mut().filter(|_| timed) {
            if timer.resolve(&mut encoder) {
                impostors.timed = Some(work);
            }
        }
        self.gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = impostors.timer.as_mut().filter(|_| timed) {
            timer.submitted();
        }
        finishes
    }

    /// Draw the bake under way in place of what its cards drew before.
    fn finish_bake(&mut self) {
        let Some(bake) = self.impostors.baking.take() else {
            return;
        };
        let Some(card) = self.impostors.cards.get_mut(&bake.key) else {
            return;
        };
        let side = bake.grid.side();
        let sampler = self.gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("impostor"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        for (name, texture) in ATLASES.iter().zip(bake.atlases) {
            let whole = texture.create_view(&Default::default());
            self.tables.textures.insert(
                format!("{}/{name}", bake.key),
                GpuTexture {
                    view: texture.create_view(&wgpu::TextureViewDescriptor {
                        mip_level_count: Some(1),
                        ..Default::default()
                    }),
                    texture,
                    nearest: false,
                    sampler: sampler.clone(),
                    size: (side, side),
                    repeat: false,
                    mipped: Some((whole, sampler.clone())),
                },
            );
        }
        let ready = card.asked.take().map(|asked| asked.elapsed());
        card.sources = bake.sources;
        card.extent = Some(bake.extent);
        let drawn = card.drawn.clone();
        let readout = &mut self.impostors.readout;
        readout.ready_ms = ready.map_or(0.0, |ready| ready.as_secs_f64() * 1e3);
        readout.frames = bake.frames;
        readout.bakes += 1;
        for drawn in drawn {
            self.insert_card_material(&bake.key, drawn, bake.descriptor.clone(), bake.grid);
        }
    }

    /// Define the material that draws `key`'s atlases as `drawn` says; the
    /// patches waiting for it are rebuilt.
    fn insert_card_material(
        &mut self,
        key: &str,
        drawn: Drawn,
        descriptor: RenderMaterialDescriptor,
        grid: Grid,
    ) {
        let Some(extent) = self.impostors.cards.get(key).and_then(|card| card.extent) else {
            return;
        };
        let (blended, depth) = drawn;
        let descriptor = RenderMaterialDescriptor {
            id: Card::material(key, drawn),
            ..descriptor
        };
        let mut params = MaterialParams::of(&descriptor, Some((grid.side(), grid.side())));
        let [middle, half] = [extent.middle, extent.half];
        params.parameters[0] = [middle.x, middle.y, middle.z, grid.lowest.to_radians().sin()];
        params.parameters[1] = [half.x, half.y, half.z, extent.radius];
        params.parameters[2] = [
            grid.views as f32,
            grid.texels as f32,
            GUARD as f32,
            (grid.levels - 1) as f32,
        ];
        params.parameters[3] = [if blended { 3.0 } else { 1.0 }, 1.0, 0.0, 0.0];
        params.parameters[4..].copy_from_slice(&extent.outlines[usize::from(!depth)]);
        params.card = Some(crate::apply::CardParams { depth });
        // Its textures are the ones just made and it has no shader, so
        // nothing about it can fail.
        let _ = self.insert_material(descriptor, &params);
    }
}

fn reduce_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    into: &'a [wgpu::TextureView; 3],
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("impostor cells"),
        color_attachments: &std::array::from_fn::<_, 3, _>(|at| {
            Some(wgpu::RenderPassColorAttachment {
                view: &into[at],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })
        }),
        depth_stencil_attachment: None,
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::{outlines, packed, share_of, Extent, Outlines};
    use super::{BANDS, BUDGET_SHARE, LONGEST_FRAME_MS, MARGIN, MOST_VIEWS, VIEW_WORK, WIDEST};

    /// Fail where an outline, as the shader reads it, leaves out a point.
    fn hold_all(points: &[Vec3], extent: &Extent) -> [Outlines; 2] {
        let all = outlines(points.iter().copied(), extent);
        for (step, own) in (0..=90u32).flat_map(|step| all.map(|own| (step, own))) {
            let own = unpacked(&packed(&own));
            let toward = (step as f32).to_radians();
            let toward = Vec3::new(0.0, toward.sin(), toward.cos());
            let up = toward.cross(Vec3::X);
            let tall = extent.radius * toward.y + extent.half.y * up.y;
            let corners = own[((toward.y * BANDS as f32) as usize).min(BANDS - 1)];
            for point in points {
                let from = *point - extent.middle;
                let [x, y] = [from.x.abs() / extent.radius, from.dot(up) / tall];
                assert!(
                    y >= corners[0][1] && y <= corners[3][1],
                    "{step} {point} {corners:?}"
                );
                let pair = corners.windows(2).find(|pair| y <= pair[1][1]).unwrap();
                let share = (y - pair[0][1]) / (pair[1][1] - pair[0][1]).max(1e-6);
                let wide = pair[0][0] + (pair[1][0] - pair[0][0]) * share;
                assert!(x <= wide + 1e-4, "{step} {point} {corners:?}");
            }
        }
        all
    }

    /// As `rusty::card` `card_corner` reads them.
    fn unpacked(packed: &[[f32; 4]; 4]) -> Outlines {
        let byte = |at: usize| {
            let whole = packed.as_flattened()[at / 3] as u32;
            (whole >> (at % 3 * 8) & 255) as f32 / 255.0
        };
        std::array::from_fn(|band| {
            std::array::from_fn(|corner| {
                let at = (band * 4 + corner) * 2;
                [byte(at) * WIDEST, byte(at + 1) * 2.0 - 1.0]
            })
        })
    }

    fn extent(half: Vec3, radius: f32) -> Extent {
        Extent {
            middle: Vec3::new(0.0, half.y, 0.0),
            half: half * MARGIN,
            radius: radius * MARGIN,
            outlines: Default::default(),
        }
    }

    #[test]
    fn an_outline_holds_all_of_a_mesh_from_every_side_and_little_else() {
        // A fir: a cone of a crown on a bare trunk.
        let points: Vec<Vec3> = (0..4000)
            .map(|at| {
                let height = at as f32 / 200.0;
                let radius = if height < 3.0 {
                    0.2
                } else {
                    (20.0 - height) * 0.25
                };
                let (z, x) = (at as f32 * 2.4).sin_cos();
                Vec3::new(x * radius, height, z * radius)
            })
            .collect();
        let outlines = hold_all(&points, &extent(Vec3::new(4.25, 10.0, 4.25), 4.25));
        // From level, half of the rectangle around it is empty.
        for (outlines, most) in outlines.into_iter().zip([0.6, 0.7]) {
            let area: f32 = (outlines[0].windows(2))
                .map(|pair| (pair[1][1] - pair[0][1]) * (pair[0][0] + pair[1][0]) / 4.0)
                .sum();
            assert!(area < most, "{area}");
        }
    }

    #[test]
    fn an_outline_holds_a_tip_in_the_middle() {
        // A cone of five points, and a pole with no width at all.
        let tip = Vec3::new(0.0, 10.0, 0.0);
        let foot = [(2.0, 0.0), (0.0, 2.0), (-2.0, 0.0), (0.0, -2.0)];
        let mut cone = foot.map(|(x, z)| Vec3::new(x, 0.0, z)).to_vec();
        cone.push(tip);
        hold_all(&cone, &extent(Vec3::new(2.0, 5.0, 2.0), 2.0));
        hold_all(
            &[Vec3::ZERO, tip],
            &extent(Vec3::new(1e-3, 5.0, 1e-3), 1e-3),
        );
    }

    #[test]
    fn a_frame_of_a_heavy_mesh_is_bounded_whatever_light_ones_took() {
        let budget = LONGEST_FRAME_MS * BUDGET_SHARE;
        let light = share_of(budget, Some(0.001));
        assert_eq!(light, budget * f64::from(MOST_VIEWS));
        // Four million triangles a view: under a hundred million a frame.
        assert!(light * VIEW_WORK < 1e8);
        // A slow GPU's own timing asks for less.
        assert!(share_of(budget, Some(1.0)) < light);
    }
}
