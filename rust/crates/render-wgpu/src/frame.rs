//! The fixed pass pipeline, in order: propagate dirty transforms, prepare GPU
//! rows (lights and their shadow views, parts) and cull each shadow layer's
//! casters when a part or layer changed, then per view pass: take the layer's
//! draw list (culled and batched, reused while neither the camera nor any
//! part changed), render stale shadow layers before the first world pass, and
//! encode sky and world (or viewmodel) draws (`frame/view.rs`). `composition.rs`
//! orders the view passes.
//! A world view pass with ambient occlusion first draws its opaque batches
//! depth-only and computes the occlusion (`ambient_occlusion.rs`), in the
//! same encoder before its render pass.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::{Add, AddAssign, Range};
use std::sync::Arc;
use std::task::Poll;

use glam::camera::rh::view::look_to_mat4;
use glam::{Mat4, Vec2, Vec3};
use render_host_contracts::RendererCompositionCamera;
use render_model::{
    AmbientOcclusionMode, AtmosphereDescriptor, ColorGradingDescriptor, FogDescriptor,
    LightDescriptor, OceanDryVolumeDescriptor, RenderHandle, RenderLayer, SceneBackground,
    ToneMappingDescriptor, ToneMappingOperator, WindDescriptor,
};

use crate::apply::light_row;
use crate::batch::{self, DrawList, Frustum};
use crate::camera::CameraMatrices;
use crate::composition::PrimaryDraw;
use crate::cube_pages::CubePage;
use crate::culling::CandidateList;
use crate::depth;
use crate::distance_fields::{world_box, FieldEntry};
use crate::effects::EffectsPass;
use crate::finish::{FinishPost, HDR_FORMAT};
use crate::ids::IdSet;
use crate::light_clusters::{ClusterUniform, CLUSTER_CAPACITY};
use crate::pipelines::{reads_marks, Background, CastFaces, Pipelines, ReadsMarks};
use crate::shaders::Features;
use crate::shadow_area::Stale;
use crate::shadows::{self, Casts, ShadowMaps};
use crate::slow_passes::SlowPass;
use crate::tables::{
    Builtin, GpuMesh, MaterialRef, MeshRef, NodeKind, Part, PartId, Parts, PART_ROW_FLOATS,
};
use crate::target::{ColorTarget, TargetView};
use crate::texel_runs::{group_entries, TexelRuns};
use crate::water;
use crate::{
    srgb_to_linear, AmbientOcclusionPath, OffscreenTarget, PresentSkip, Renderer, WindowSurface,
    DEFAULT_CLEAR_SRGB, NEUTRAL_GROUND_SRGB, NEUTRAL_HEMISPHERE_INTENSITY, NEUTRAL_KEY_INTENSITY,
    NEUTRAL_KEY_POSITION, NEUTRAL_VIEWMODEL_KEY_POSITION,
};
use casters::Changes;

pub(crate) mod casters;
mod view;

pub(crate) const LIGHT_ROW_FLOATS: usize = 16;
/// The float each member of the frame uniform (`rusty::types` `Frame`) starts
/// at. `Renderer::frame_uniform` writes those up to [`CLUSTER_GRID`] and
/// `encode_view` the rest.
///
/// [`CLUSTER_GRID`]: frame_float::CLUSTER_GRID
pub(crate) mod frame_float {
    /// One moon's four rows.
    pub const MOON: usize = 16;

    pub const VIEW_PROJ: usize = 0;
    pub const INV_VIEW_PROJ: usize = VIEW_PROJ + 16;
    pub const CAMERA: usize = INV_VIEW_PROJ + 16;
    pub const RELATIVE_VIEW_PROJ: usize = CAMERA + 4;
    pub const COUNTS: usize = RELATIVE_VIEW_PROJ + 16;
    pub const FINISH: usize = COUNTS + 4;
    pub const FOG_COLOR: usize = FINISH + 4;
    pub const MODES: usize = FOG_COLOR + 4;
    pub const TIME: usize = MODES + 4;
    pub const BALANCE: usize = TIME + 4;
    pub const GRADING: usize = BALANCE + 4;
    pub const SUN: usize = GRADING + 4;
    pub const SUN_COLOR: usize = SUN + 4;
    pub const ATMOSPHERE: usize = SUN_COLOR + 4;
    pub const HAZE: usize = ATMOSPHERE + 4;
    pub const MOONS: usize = HAZE + 4;
    pub const MOON_LIGHT: usize = MOONS + render_model::MOON_SLOTS * MOON;
    pub const MOON_LIGHT_COLOR: usize = MOON_LIGHT + 4;
    pub const SKY_LIGHT: usize = MOON_LIGHT_COLOR + 4;
    pub const PROBES: usize = SKY_LIGHT + 4;
    pub const PROBE_GRID: usize = PROBES + 4;
    pub const WIND: usize = PROBE_GRID + 4;
    pub const CLOUDS: usize = WIND + 4;
    pub const CLOUD_DRIFT: usize = CLOUDS + 4;
    pub const CLOUD_SHAPE: usize = CLOUD_DRIFT + 4;
    pub const CLOUD_DRIFTED: usize = CLOUD_SHAPE + 4;
    pub const WEATHER: usize = CLOUD_DRIFTED + 4;
    pub const SNOW_COLOR: usize = WEATHER + 4;
    pub const WATER: usize = SNOW_COLOR + 4;
    pub const BACKDROP: usize = WATER + 4;
    pub const HELD_TURN: usize = BACKDROP + 4;
    pub const SEA: usize = HELD_TURN + 4;
    pub const VOLUMETRIC_FOG: usize = SEA + 4;
    pub const MIST: usize = VOLUMETRIC_FOG + 4;
    pub const MIST_ALBEDO: usize = MIST + 4;
    pub const VIEWPORT: usize = MIST_ALBEDO + 4;
    pub const WEATHER_MAP: usize = VIEWPORT + 4;
    pub const WEATHER_LEVELS: usize = WEATHER_MAP + 4;
    pub const CLUSTER_GRID: usize = WEATHER_LEVELS + 8;
    pub const CLUSTER_DEPTH: usize = CLUSTER_GRID + 4;
    pub const GROUND_MARKS: usize = CLUSTER_DEPTH + 4;
    pub const GROUND_GRID: usize = GROUND_MARKS + 4;
    pub const GROUND_LEVEL: usize = GROUND_GRID + 4;
    pub const EYE_WATER: usize = GROUND_LEVEL + 4;
    /// Written on the GPU.
    pub const EYE_LIGHT: usize = EYE_WATER + 4 * crate::eye_water::ROWS;
    pub const END: usize = EYE_LIGHT + 4 * crate::eye_water::PLACES;
}
pub(crate) const FRAME_UNIFORM_BYTES: u64 = 4 * frame_float::END as u64;
pub(crate) const FRAME_EYE_LIGHT_BYTES: u64 = 16 * crate::eye_water::PLACES as u64;
/// The backdrop camera's depth range reaches this much past what it shows,
/// either way.
const BACKDROP_DEPTH_MARGIN: f32 = 1.01;
/// Its near plane is at least this share of its far plane, for depth
/// precision: nearer backdrop is clipped (the world covers it).
const BACKDROP_NEAR_SHARE: f32 = 1e-4;
/// Instance regions before the shadow casters: a list and a visible region
/// for each of the world, viewmodel and backdrop layers
/// (`update_view_list`).
const VIEW_REGIONS: u32 = 6;
/// Below everything: a view that meets no fog on the land.
pub(crate) const NO_GROUND_FOG: f32 = -1e30;

/// Per-frame counts for diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Draw calls: instanced batches and blended parts, across view passes.
    pub draws: u32,
    /// Parts those draws cover, after culling.
    pub instances: u32,
    pub parts_uploaded: u32,
    /// Part ids written to the instance buffer (0 when every pass's drawn
    /// set was unchanged).
    pub instances_uploaded: u32,
    pub lights: u32,
    /// Caster draw calls across shadow layers; 0 when the maps were current.
    pub shadow_draws: u32,
    /// Shadow layers rendered, and the casters drawn into them.
    pub shadow_layers: u32,
    pub shadow_casters: u32,
    /// Offscreen composition views drawn this frame; a target that is not
    /// stale is presented as it is.
    pub offscreen_views: u32,
    /// Sprite nodes sprite preparation examined, across view passes. It
    /// follows the sprite count, not the scene's node count.
    pub sprite_candidates: u32,
    /// Sprites drawn by sprite batches across view passes; each batch is one
    /// draw.
    pub sprite_batch_instances: u32,
    /// A playing video clip covered the primary target.
    pub video: bool,
    /// Pipelines bound for part draws across view passes and shadow layers:
    /// one per run of draws sharing a pass and material features.
    pub pipeline_binds: u32,
    /// The calls those passes' and layers' part batches took: a multi-draw
    /// of batches sharing a pipeline, material and buffer (`draw_args.rs`),
    /// or of GPU-culled batches, is one.
    pub draw_calls: u32,
    /// World, caster and pre-pass pipelines compiled while rendering: the
    /// feature sets in use, made for a target the world first draws into
    /// and when shadows or ambient occlusion first draw; 0 otherwise.
    pub pipelines_created: u32,
    /// CPU microseconds spent building draw lists this frame: view lists
    /// (frustum tests and grouping) and shadow caster lists; 0 when every
    /// list was current.
    pub cpu_batch_us: u32,
    /// Overlay lines drawn across view passes; 0 while inspection shows
    /// nothing (`overlays.rs`).
    pub overlay_lines: u32,
    /// The output's size and the render resolution the primary views drew
    /// at (`upscale.rs`).
    pub resolution: crate::upscale::FrameResolution,
    /// What the frame drew for a temporal stage, while it drew motion
    /// (`motion.rs`).
    pub motion: Option<crate::motion::MotionFrame>,
    /// The upscale stage that brought the picture to the output, if one
    /// ran (`upscale.rs`).
    pub upscale: Option<crate::upscale::UpscaleMethod>,
}

/// What one view pass drew.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ViewStats {
    pub draws: u32,
    pub instances: u32,
    pub instances_uploaded: u32,
    pub shadow_draws: u32,
    pub shadow_layers: u32,
    pub shadow_casters: u32,
    pub sprite_candidates: u32,
    pub sprite_batch_instances: u32,
    pub pipeline_binds: u32,
    pub draw_calls: u32,
    pub pipelines_created: u32,
    pub overlay_lines: u32,
}

impl Add for ViewStats {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            draws: self.draws + other.draws,
            instances: self.instances + other.instances,
            instances_uploaded: self.instances_uploaded + other.instances_uploaded,
            shadow_draws: self.shadow_draws + other.shadow_draws,
            shadow_layers: self.shadow_layers + other.shadow_layers,
            shadow_casters: self.shadow_casters + other.shadow_casters,
            sprite_candidates: self.sprite_candidates + other.sprite_candidates,
            sprite_batch_instances: self.sprite_batch_instances + other.sprite_batch_instances,
            pipeline_binds: self.pipeline_binds + other.pipeline_binds,
            draw_calls: self.draw_calls + other.draw_calls,
            pipelines_created: self.pipelines_created + other.pipelines_created,
            overlay_lines: self.overlay_lines + other.overlay_lines,
        }
    }
}

impl AddAssign<ViewStats> for FrameStats {
    fn add_assign(&mut self, view: ViewStats) {
        self.draws += view.draws;
        self.instances += view.instances;
        self.instances_uploaded += view.instances_uploaded;
        self.shadow_draws += view.shadow_draws;
        self.shadow_layers += view.shadow_layers;
        self.shadow_casters += view.shadow_casters;
        self.sprite_candidates += view.sprite_candidates;
        self.sprite_batch_instances += view.sprite_batch_instances;
        self.pipeline_binds += view.pipeline_binds;
        self.draw_calls += view.draw_calls;
        self.pipelines_created += view.pipelines_created;
        self.overlay_lines += view.overlay_lines;
    }
}

/// What a run of batches encoded.
#[derive(Clone, Copy, Default)]
pub(crate) struct Encoded {
    /// Batches drawn.
    pub draws: u32,
    /// The calls that drew them: a multi-draw is one.
    pub draw_calls: u32,
    pub pipeline_binds: u32,
}

impl AddAssign for Encoded {
    fn add_assign(&mut self, other: Self) {
        self.draws += other.draws;
        self.draw_calls += other.draw_calls;
        self.pipeline_binds += other.pipeline_binds;
    }
}

/// A draw list's runs of batches in one shared buffer (`arena.rs`): the
/// arguments of the run being gathered, after those of the runs drawn
/// before it, and the list's region of the frame's arguments
/// (`draw_args.rs`), taken at its first multi-draw.
#[derive(Default)]
struct Runs {
    args: Vec<wgpu::util::DrawIndexedIndirectArgs>,
    /// Where the gathering run starts in `args`.
    start: usize,
    region: Option<crate::draw_args::Region>,
}

impl Runs {
    fn add(&mut self, args: wgpu::util::DrawIndexedIndirectArgs) {
        self.args.push(args);
    }

    /// Draw the gathered run: one batch directly, more as one multi-draw
    /// from the list's region, which holds at most `batches` arguments.
    fn end(
        &mut self,
        renderer: &Renderer,
        pass: &mut wgpu::RenderPass<'_>,
        batches: usize,
        encoded: &mut Encoded,
    ) {
        let count = self.args.len() - self.start;
        match count {
            0 => return,
            1 => {
                let args = self.args.pop().expect("one gathered batch");
                pass.draw_indexed(
                    args.first_index..args.first_index + args.index_count,
                    args.base_vertex,
                    args.first_instance..args.first_instance + args.instance_count,
                );
            }
            _ => {
                let region = self.region.get_or_insert_with(|| {
                    renderer
                        .draw_args
                        .as_ref()
                        .expect("runs gather only with indirect arguments")
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .reserve(&renderer.gpu, batches as u64)
                });
                let offset = region.offset + self.start as u64 * crate::draw_args::ARGS_BYTES;
                pass.multi_draw_indexed_indirect(&region.buffer, offset, count as u32);
                self.start = self.args.len();
            }
        }
        encoded.draw_calls += 1;
    }

    /// Write the list's multi-draws' arguments, before its encoder is
    /// submitted.
    fn write(&self, renderer: &Renderer) {
        if let Some(region) = &self.region {
            renderer.gpu.queue.write_buffer(
                &region.buffer,
                region.offset,
                bytemuck::cast_slice(&self.args),
            );
        }
    }
}

/// What a pass draws a list for (`Renderer::draw_list_from`).
#[derive(Clone, Copy, PartialEq)]
enum Drawing {
    /// A view, lit.
    Lit,
    /// A view's depth alone.
    Depth,
    /// A shadow map's, which has ground with no marks.
    Casters,
    /// A cascade sun-tint pass: always reads each batch's material.
    TintedCasters,
}

/// What a part's material binds.
#[derive(Clone, Copy)]
enum Paint<'a> {
    /// What the row does, as it is bound.
    Row(&'a crate::tables::MaterialRow),
    Of(&'a wgpu::BindGroup),
}

impl PartialEq for Paint<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Row(row), Self::Row(other)) => std::ptr::eq(*row, *other),
            (Self::Of(own), Self::Of(other)) => own == other,
            _ => false,
        }
    }
}

impl Paint<'_> {
    fn bind(self, pass: &mut wgpu::RenderPass<'_>) {
        match self {
            Self::Row(row) => pass.set_bind_group(1, &*row.bind_group(), &[]),
            Self::Of(own) => pass.set_bind_group(1, own, &[]),
        }
    }
}

/// What a draw list left bound in its pass: its pipeline, material and
/// which of the mesh arena's buffers (`Renderer::draw_list_from`).
#[derive(Clone, Copy, Default)]
struct Bound<'a> {
    pipeline: Option<&'a wgpu::RenderPipeline>,
    material: Option<Paint<'a>>,
    /// The mesh arena's buffers that are bound (`Place::buffers`), if they
    /// are.
    buffers: Option<crate::arena::Buffers>,
}

/// What of the shadow layers a frame draws again, and how
/// (`Renderer::shadow_time`).
#[derive(Clone, Copy)]
struct ShadowTime {
    backdrop: bool,
    /// Selected scatter copies cast, and time moves some.
    selected: bool,
    selected_timed: bool,
    /// Time moved on since the layers drew, and moves what some of them hold.
    retimed: bool,
}

impl ShadowTime {
    /// It is one of the layers these passes draw, and something reads it. The
    /// horizon maps draw themselves (`follow_horizon`).
    fn draws(&self, layer: &shadows::ShadowLayer) -> bool {
        layer.is_backdrop() == self.backdrop && !layer.is_horizon() && !layer.readers.is_empty()
    }

    /// What of a layer is drawn again. As time moves, a layer with timed
    /// casters or the timed selected copies all is: the wind bends them
    /// past their bounds.
    fn stale(&self, layer: &shadows::ShadowLayer) -> Stale {
        let sways = self.selected_timed && layer.follows_copies();
        match self.draws(layer) {
            false => Stale::No,
            true if self.retimed && (layer.timed || sways) => Stale::Whole,
            true => layer.stale,
        }
    }

    /// A layer with dynamic casters (timed or moved) keeps its static
    /// casters' depth in the static cache; so does a layer the selected
    /// copies cast into, which redraws as the eye moves (their levels,
    /// thinning and fades go by its distance), and a layer sprites or rigs
    /// cast into: they redraw as they move and pose, over the static
    /// depth. A cascade whose view moved since it last drew renders
    /// directly: it refits with the camera, so the cache would hold its
    /// depth for one frame only. A sun's square keeps its view for many
    /// frames, and so the copies too, but for a near one's in the wind.
    fn cached(&self, layer: &shadows::ShadowLayer) -> bool {
        (layer.dynamic.batches().next().is_some()
            || !layer.sprites.is_empty()
            || layer.splat_casters
            || (self.selected && layer.takes_copies() && !layer.keeps_copies(self.selected_timed)))
            && (!layer.is_cascade() || layer.is_square() || layer.view_proj == layer.drawn_view)
    }
}

/// What the shadow layers rendered this frame.
#[derive(Clone, Copy, Default)]
struct ShadowsEncoded {
    encoded: Encoded,
    layers: u32,
    casters: u32,
    /// Caster pipelines compiled for them.
    pipelines_created: u32,
}

impl AddAssign<(Encoded, u32)> for ShadowsEncoded {
    fn add_assign(&mut self, (encoded, casters): (Encoded, u32)) {
        self.encoded += encoded;
        self.casters += casters;
    }
}

/// The draw list a view layer last used, kept while nothing changed. Each
/// layer owns two regions of the instance buffer after the caster list: its
/// list (or, with GPU culling, its opaque candidates) and, with GPU culling,
/// the visible runs the cull writes.
pub(crate) struct ViewCache {
    view_proj: Mat4,
    /// The CPU list; with GPU culling, only the blended parts.
    pub list: DrawList,
    /// With GPU culling: the opaque candidates and their indirect arguments.
    pub candidates: Option<CandidateList>,
    /// With occlusion culling alone: the frustum list the candidates and
    /// `list` were split from, to compare the next one with.
    frustum: Option<DrawList>,
    /// A part moved or regrouped: re-cull, but keep the list to compare.
    stale: bool,
    /// A part regrouped: the candidates must be rebuilt.
    regrouped: bool,
}

/// One of a view's blended draws (`Renderer::blended_order`).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Blended {
    /// The `n`th blended part batch.
    Part(usize),
    /// The `n`th blended sprite (`EffectsPass::blended_key`).
    Sprite(usize),
    /// The `n`th splat run's layer.
    Splats(usize),
}

pub(crate) struct BlendedOrder {
    pub order: Vec<Blended>,
    /// Each run's splat instances, by their index in the view's list.
    pub runs: Vec<Vec<usize>>,
    /// Splat instances no run had room for.
    pub refused: u32,
}

/// A world view's backdrop camera (`Renderer::backdrop_camera`).
pub(crate) struct BackdropCamera {
    pub camera: CameraMatrices,
    /// The pass's `Frame.backdrop` row: where its points stand in the world.
    pub link: [f32; 4],
    /// The diagonal of the box around everything the backdrop shows.
    pub extent: f32,
}

/// Which retained layers a view pass draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ViewLayer {
    /// Every layer but the viewmodel and the backdrop.
    World,
    /// Camera-relative content, after a depth break, with its own lights.
    Viewmodel,
    /// The backdrop, behind the world, by the backdrop camera.
    Backdrop,
}

impl ViewLayer {
    pub(crate) const ALL: [Self; 3] = [Self::World, Self::Viewmodel, Self::Backdrop];

    /// Its bit in a set of view layers (`Pipelines::layers`).
    pub(crate) fn bit(self) -> u8 {
        1 << self as u8
    }

    /// The view layer that draws a retained layer.
    pub(crate) fn of(layer: RenderLayer) -> Self {
        match layer {
            RenderLayer::Viewmodel => Self::Viewmodel,
            RenderLayer::Backdrop => Self::Backdrop,
            RenderLayer::Scene | RenderLayer::Debug | RenderLayer::Ui => Self::World,
        }
    }
}

/// Rows `first..first + count` of the lights buffer.
#[derive(Clone, Copy, Default)]
pub(crate) struct LightRange {
    pub first: u32,
    pub count: u32,
}

/// World lights, then viewmodel lights, then backdrop lights, in one
/// buffer.
#[derive(Clone, Copy, Default)]
pub(crate) struct LightRanges {
    pub world: LightRange,
    pub viewmodel: LightRange,
    pub backdrop: LightRange,
}

/// A pixel rectangle with its origin at the top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub fn whole(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width: width.max(1),
            height: height.max(1),
        }
    }

    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height as f32
    }

    pub fn origin(&self) -> Vec2 {
        Vec2::new(self.x as f32, self.y as f32)
    }

    pub fn size(&self) -> Vec2 {
        Vec2::new(self.width as f32, self.height as f32)
    }

    /// Keep `pass` within it: its viewport and scissor.
    pub fn set_on(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_viewport(
            self.x as f32,
            self.y as f32,
            self.width as f32,
            self.height as f32,
            0.0,
            1.0,
        );
        pass.set_scissor_rect(self.x, self.y, self.width, self.height);
    }
}

/// How a view pass begins on its target.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PassStart {
    /// Clear the whole target: colour and depth for a world pass, depth only
    /// for a viewmodel pass.
    Target,
    /// Clear only the viewport, keeping what earlier passes drew elsewhere.
    Viewport,
    /// Clear only the viewport's colour and keep the depth the view's world
    /// pass drew: an inspection view's viewmodel, placed in the world.
    KeepDepth,
}

pub(crate) struct ViewPass<'a> {
    pub target: TargetView<'a>,
    pub viewport: PixelRect,
    pub camera: CameraMatrices,
    pub layer: ViewLayer,
    pub start: PassStart,
    /// Linear background colour a world pass clears to.
    pub clear: [f32; 4],
    /// Draw the retained sky (and the backdrop) behind a world pass.
    pub sky: bool,
    /// A backdrop pass's `Frame.backdrop` row: where its points stand in
    /// the world.
    pub backdrop: Option<[f32; 4]>,
    /// The world camera a viewmodel pass's points are seen from: the light of
    /// its place falls on them (`Frame.held_turn`).
    pub held: Option<crate::camera::CameraPose>,
    /// The composition camera drawing the view, whose backdrop link it
    /// takes before every view's.
    pub camera_id: Option<&'a str>,
    /// Draw the frame's overlay lines for this pass's layer, as this view
    /// (`PLAYER_VIEW` or an inspection view's id) shows them.
    pub overlays: Option<&'a str>,
    /// The primary frame's jitter in render pixels, which the projection
    /// the pass draws with takes (`motion.rs`), and what its occlusion tests
    /// look through; `camera` stays unjittered for the frustum, draw lists
    /// and shadow fitting.
    pub jitter: Option<glam::Vec2>,
    /// The motion target a primary view's world or viewmodel pass writes.
    pub motion: Option<crate::motion::MotionPass>,
    /// Ray Reconstruction takes this world view (`dlss.rs`).
    pub reconstruct: Option<Reconstruct<'a>>,
    /// This view's render pixels per output pixel: `picture_scale` for a
    /// view drawn into the frame's picture, 1 for one with a target of its
    /// own, which no stage scales.
    pub render_scale: f32,
}

/// Where a world view Ray Reconstruction takes goes on from: `target` at
/// output resolution, over `area`. The pass's own target holds the world at
/// render resolution; the background, RR's result and everything after it
/// draw here.
#[derive(Clone, Copy)]
pub(crate) struct Reconstruct<'a> {
    pub target: TargetView<'a>,
    pub area: PixelRect,
}

impl ViewPass<'_> {
    /// The camera the pass draws with: `camera`, jittered.
    pub fn drawn_camera(&self) -> CameraMatrices {
        let Some(jitter) = self.jitter else {
            return self.camera;
        };
        let size = glam::Vec2::new(self.viewport.width as f32, self.viewport.height as f32);
        let projection = crate::motion::jittered(self.camera.projection, jitter, size);
        CameraMatrices {
            view_proj: projection * self.camera.view,
            projection,
            ..self.camera
        }
    }
}

impl Renderer {
    /// Render the retained scene from `camera` into the whole offscreen
    /// target: the world, then the viewmodel layer. A composition renders
    /// through [`Renderer::render_view_composition`] instead.
    pub fn render_offscreen(
        &mut self,
        camera: &RendererCompositionCamera,
        target: &OffscreenTarget,
    ) -> FrameStats {
        self.composition.cut |= camera.motion.as_ref().is_some_and(|motion| motion.cut);
        let uploaded = self.prepare();
        let mut stats = self.draw_primary(target.view(), PrimaryDraw::Output, |renderer, view| {
            renderer.render_camera(camera, view)
        });
        stats.parts_uploaded = uploaded;
        stats
    }

    /// Render the retained scene from `camera` into the window and present it.
    pub fn render_to_surface(
        &mut self,
        camera: &RendererCompositionCamera,
        surface: &mut WindowSurface,
    ) -> Result<FrameStats, PresentSkip> {
        self.composition.cut |= camera.motion.as_ref().is_some_and(|motion| motion.cut);
        let uploaded = self.prepare();
        let gpu = self.gpu.clone();
        let mut stats = FrameStats::default();
        surface.present_with(&gpu, |view| {
            stats = self.draw_primary(view, PrimaryDraw::Output, |renderer, view| {
                renderer.render_camera(camera, view)
            });
        })?;
        stats.parts_uploaded = uploaded;
        Ok(stats)
    }

    /// Advance what Engine time changes, without drawing: bounds
    /// inspections and the end of a playing video clip. A stream renderer
    /// that nobody watches calls this, so the Engine still learns of them;
    /// the next draw catches the picture up.
    pub fn advance_undrawn(&mut self) {
        self.propagate_transforms();
        self.end_finished_video();
        self.report_pending_bounds();
        // A bounds inspection skins its instance's pose. Submit so those
        // staged writes do not pile up while nothing draws.
        self.gpu.queue.submit(std::iter::empty());
    }

    /// The sky's light follows the background while it is on, or its capture
    /// while the clouds or a backdrop draw (`capture_sky`).
    pub(crate) fn progress_sky_light(&mut self) {
        let wanted = self.sky_light_source();
        let environment = &self.tables.environment;
        let intensity = environment.sky_light.map_or(0.0, |light| light.intensity);
        let clouded = drawn_clouds(environment).is_some();
        let textures = &self.tables.textures;
        if self.sky_light.progress(
            &self.gpu,
            &mut self.layouts.shaders,
            wanted,
            (self.scene_generation, intensity),
            |id| textures.get(id).map(|texture| &texture.view),
        ) {
            self.rebind_frame();
        }
        if intensity > 0.0 {
            (self.sky_light).follow_intensity(intensity, clouded, self.sky_viewed);
        }
        // A bake took the sky's last change with the light from before it.
        if self.sky_light.caught_up() {
            self.touch_indirect_light();
        }
    }

    /// The sky a frame builds the light of, while the sky's light is on.
    fn sky_light_source(&self) -> Option<crate::sky_light::SkySource> {
        let sky_light = self.tables.environment.sky_light.as_ref();
        sky_light
            .filter(|sky_light| sky_light.intensity > 0.0)
            .map(|_| {
                self.sky_light
                    .captured()
                    .unwrap_or_else(|| self.sky_source())
            })
    }

    /// Whether later frames change the sky's light of an unchanged scene. One
    /// of a panorama whose texture is not there is not built.
    pub(crate) fn sky_light_unfinished(&self) -> bool {
        use crate::sky_light::SkySource;
        let there = |id: &String| self.tables.textures.contains_key(id);
        let wanted = self.sky_light_source().filter(|source| match source {
            SkySource::Panorama { first, second, .. } => there(first) && there(second),
            _ => true,
        });
        self.sky_light.unfinished(wanted.as_ref())
    }

    /// The spaces the sea stays out of, with their nodes' places.
    pub(crate) fn ocean_dry_volumes(&self) -> Vec<(Mat4, OceanDryVolumeDescriptor)> {
        let nodes = &self.tables.nodes;
        self.tables
            .environment
            .ocean_dry_volumes
            .values()
            .filter_map(|volume| {
                let node = match volume.node {
                    Some(node) => nodes.get(&node)?.world,
                    None => Mat4::IDENTITY,
                };
                Some((node, *volume))
            })
            .collect()
    }

    /// Take in the scene's sea, coast and time.
    /// The sea's own, from the first word of one on.
    pub(crate) fn make_ocean(&mut self) {
        let wanted = self.tables.environment.ocean.is_some();
        if wanted && self.ocean.is_none() && self.ocean_refused.is_none() {
            self.ocean_refused = crate::ocean::Ocean::refusal(&self.gpu);
            if self.ocean_refused.is_some() {
                return;
            }
            self.ocean = Some(crate::ocean::Ocean::new(
                &self.gpu,
                &mut self.layouts,
                self.effects.scene_depth_layouts(),
            ));
            // The sea's layer is a target too, and traced light waits for
            // every one (`traced_world_ready`).
            if self.names_targets {
                self.name_world_targets();
            }
        }
    }

    fn prepare_ocean(&mut self) {
        self.make_ocean();
        let environment = &self.tables.environment;
        if let Some(ocean) = &mut self.ocean {
            ocean.prepare(
                &self.gpu,
                environment.ocean.as_ref(),
                environment.ocean_coast.as_ref(),
                environment.ocean_outer_coast.as_ref(),
                self.presentation_time,
                self.reading,
            );
        }
    }

    /// Bring GPU rows up to date with the tables. Returns rows uploaded.
    pub(crate) fn prepare(&mut self) -> u32 {
        self.gpu.begin_frame();
        self.look_for_open_air();
        self.advance_impostors(false);
        if let Some(args) = &mut self.draw_args {
            args.get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .begin_frame();
        }
        self.propagate_transforms();
        self.realize_poses();
        self.advance_video();
        self.report_pending_bounds();
        self.shadows_chosen = false;
        self.horizon_followed = false;
        self.squares_wait = None;
        self.sky_viewed = std::mem::take(&mut self.sky_captured);
        self.clouds_prepared = false;
        self.shadows_rendered = (0, 0);
        for layer in &mut self.shadows.layers {
            layer.read = Default::default();
        }
        self.finish.begin_frame(&self.gpu);
        self.water.begin_frame(&self.gpu);
        self.prepare_ocean();
        self.effects.begin_frame(&self.gpu);
        if let Some(card) = &mut self.particles.card {
            card.begin_frame(&self.gpu);
        }
        if let Some(card) = &mut self.debris.card {
            card.begin_frame(&self.gpu);
        }
        let shift = std::mem::take(&mut self.particles.unseen_shift);
        if !self.particles.is_empty() || !self.debris.is_empty() {
            let environment = &self.tables.environment;
            // As the last frame drew them.
            let mut shadows = self.shadows.surfaces();
            for map in &mut shadows {
                map.shift(shift);
            }
            self.particles.air = crate::particles::Air {
                wind: wind_uniform(environment.wind),
                seconds: self.presentation_time as f32,
                stirrers: environment.fog_stirrers.values().copied().collect(),
                shadows,
                pages: Some(self.shadows.array_view.clone()),
            };
        }
        self.particles.flush(&self.gpu);
        self.splats.begin_frame(&self.gpu);
        for timer in [&mut self.shadow_timer, &mut self.backdrop_shadow_timer]
            .into_iter()
            .flatten()
        {
            timer.collect(&self.gpu);
        }
        self.exposure_adapted = false;
        self.batch_time = std::time::Duration::ZERO;
        let mut layers_changed = false;
        // Probes baked, or the weather turned: a sky casts, or no longer.
        self.tables.lights_dirty |=
            (self.skies.iter()).any(|(light, shaded)| self.probes_shade_sky(*light) != *shaded);
        let lights_changed = self.tables.lights_dirty;
        let changed_lights = std::mem::take(&mut self.tables.changed_lights);
        if self.tables.lights_dirty {
            layers_changed = self.upload_lights();
            self.tables.lights_dirty = false;
        }
        if self.tables.environment_dirty {
            self.rebuild_sky();
            self.rebuild_moons();
            self.tables.environment_dirty = false;
        }
        self.progress_sky_light();
        self.probes.begin_frame();
        if self.probes.poll(&self.gpu) {
            self.rebind_frame();
        }
        self.change_pieces();
        for range in std::mem::take(&mut self.tables.parts.freed_copies) {
            self.scatter_copies.remove(range);
        }
        if self.scatter_copies.upload(&self.gpu) {
            self.rebind_frame();
        }
        self.decals.prepare(
            &self.gpu,
            &self.layouts.decals,
            &self.tables.textures,
            &self.white,
        );
        self.volumes
            .prepare(&self.gpu, &self.layer_builder, &self.tables);
        self.terrain_pages.prepare(&self.gpu);
        self.cube_pages.prepare(&self.gpu);
        let terrain_left = self.terrain_pages.runs.moved();
        let cube_left = self.cube_pages.moved();
        if !terrain_left.is_empty() || !cube_left.is_empty() {
            self.follow_pages(&terrain_left, &cube_left);
        }
        self.ground_marks.prepare(
            &self.gpu,
            &self.terrain_pages,
            &self.tables.environment,
            &mut self.tables.parts,
        );
        let runs = [&mut self.terrain_pages.runs, &mut self.ground_marks.runs];
        let cubes_renewed = self.cube_pages.renewed();
        if runs.map(TexelRuns::renewed).contains(&true) || cubes_renewed {
            self.rebind_frame();
        }
        // After the pages, since a row says where its page is: marks are told
        // to it where it is now.
        let uploaded = self.upload_parts();
        self.flush_debris();
        let regrouped = std::mem::take(&mut self.tables.parts.regrouped);
        let relisted = std::mem::take(&mut self.tables.parts.relisted);
        let moved = std::mem::take(&mut self.tables.parts.moved);
        let created = std::mem::take(&mut self.tables.parts.created);
        let morphed = std::mem::take(&mut self.tables.parts.morphed);
        let resurfaced = std::mem::take(&mut self.tables.parts.resurfaced);
        self.temporal.note_parts(&moved, &created);
        self.temporal.note_parts(&morphed, &[]);
        let runs_changed = std::mem::take(&mut self.tables.scatter_runs_changed);
        for select in [&mut self.scatter_select, &mut self.backdrop_select] {
            select.note_written(&moved);
            select.note_written(&relisted);
        }
        if self.tables.parts.selecting {
            // The selection gathers its runs again when they or their parts
            // change; the world's shadow layers that take its copies redraw
            // when it changes while it casts or did, and when a selected run
            // moves.
            let rebuilt = regrouped || runs_changed;
            let mut recast = false;
            if rebuilt {
                recast = self.scatter_select.casts();
                self.select_runs();
                recast |= self.scatter_select.casts();
            }
            let state = &self.tables.parts.state;
            let moved = (moved.iter()).any(|id| state[id as usize].scatter_level.is_some());
            if moved && !rebuilt {
                self.scatter_select.place_casts(&self.tables);
            }
            if recast || moved || layers_changed {
                (self.shadows).meet_copies(self.scatter_select.cast_boxes(), recast || moved);
            }
            if recast || moved {
                self.shadows.recast_scatter();
            }
        }
        if self.tables.environment.indirect_light.is_some() {
            // A change marks the bricks it reaches; they bake at once if the
            // scene was still, and else once it is.
            let now = crate::Instant::now();
            let mut changed = lights_changed && self.mark_light_changes(&changed_lights);
            changed |= self.take_in_rested(now, self.still);
            changed |= self.mark_part_changes();
            if changed {
                self.probes.begin_again(&self.gpu, now);
                self.probes.touch(now);
            }
            self.settle_sky(now, crate::probes::DRIFT_OVER);
            let waits = self.probes.opening(now) && self.sky_light_unfinished();
            if self.probes.due(now) && !waits {
                self.probes.bakes_here(false);
                if let Poll::Ready(Some(batch)) = self.probe_batch(now) {
                    self.probes.start(batch);
                }
            } else {
                self.sky_light.forget_reading();
            }
        }
        // A hidden part is in no list, and showing or hiding one regroups,
        // so only a shown part's move changes what a view layer draws: a
        // hidden viewmodel kept posed every call leaves the world's list
        // alone.
        let mut moved_layers = [false; 3];
        for id in moved.iter() {
            let state = &self.tables.parts.state[id as usize];
            if state.shown && !state.shadow_only {
                moved_layers[ViewLayer::of(state.layer) as usize] = true;
            }
        }
        if regrouped || moved_layers[ViewLayer::World as usize] || !morphed.is_empty() {
            self.culling.world_stale();
        }
        // Each layer a part moved in re-culls on its next pass and uploads
        // only a different list.
        for (view, moved) in self.views.iter_mut().zip(moved_layers) {
            if let Some(view) = view.as_mut().filter(|_| regrouped || moved) {
                view.stale = true;
                view.regrouped |= regrouped;
            }
        }
        // Only a caster's move changes what a shadow layer draws: a moving
        // part that casts nowhere (a first-person view's, one whose node
        // casts no shadow) culls nothing. A part that stops casting is
        // relisted.
        self.shadow_frame += 1;
        let written: Vec<PartId> = match self.ray_scene {
            Some(_) => moved.union(&relisted).collect(),
            None => Vec::new(),
        };
        let changes = Changes::new(&self.tables.parts, moved, &created, relisted);
        let rest = self.rest();
        let rested = |layer: &shadows::ShadowLayer| layer.has_rested(rest);
        if layers_changed || !changes.is_empty() || self.shadows.layers.iter().any(rested) {
            self.cull_casters(&changes);
        }
        self.tables.parts.note_listed(changes.iter());
        self.shadows.recast(&self.tables.parts, &resurfaced);
        self.tables.parts.reshaped.clear();
        self.prepare_ray_scene(written, runs_changed);
        uploaded
    }

    /// Gather the world's and the backdrop's selections within the instance
    /// buffer's room (the world's first).
    fn select_runs(&mut self) {
        let budget = self.selection_budget();
        let (tables, builtins) = (&self.tables, &self.builtins);
        let mesh_of = |part: PartId| {
            let part = tables.parts.meta[part as usize].as_ref()?;
            match part.mesh {
                MeshRef::Builtin(kind) => builtins.get(&kind),
                _ => part.held.as_deref(),
            }
        };
        self.scatter_select
            .build(&self.gpu, tables, mesh_of, budget);
        let left = budget.saturating_sub(u64::from(self.scatter_select.entries));
        self.backdrop_select.build(&self.gpu, tables, mesh_of, left);
    }

    /// The selection of the scatter runs a view layer draws: the
    /// backdrop's, or the world's.
    fn selection(&self, layer: ViewLayer) -> &crate::scatter_select::ScatterSelect {
        match layer {
            ViewLayer::Backdrop => &self.backdrop_select,
            _ => &self.scatter_select,
        }
    }

    /// The most bytes the instance buffer may take: one storage binding's,
    /// on a word.
    fn instance_bytes_limit(&self) -> u64 {
        self.gpu.storage_binding_bytes() & !3
    }

    /// The entries the selection's region may take: the instance buffer's
    /// room past the view and caster regions.
    fn selection_budget(&self) -> u64 {
        (self.instance_bytes_limit() / 8).saturating_sub(u64::from(self.selection_base()))
    }

    /// Bring the ground's shadow past the sun's cascades toward the frame's
    /// first world view (`terrain_horizon.rs`), and tell the cascades how
    /// many maps stand.
    pub(crate) fn follow_horizon(&mut self, eye: Vec3) {
        if std::mem::replace(&mut self.horizon_followed, true) {
            return;
        }
        let Some((first, source)) = self
            .shadows
            .layers
            .iter()
            .enumerate()
            .find_map(|(index, layer)| layer.is_horizon().then_some((index, layer.source)))
        else {
            self.terrain_horizon.rest();
            return;
        };
        let shadows::LayerSource::Horizon {
            direction,
            distance,
            row,
            ..
        } = source
        else {
            unreachable!("found as a horizon map");
        };
        // Taken out while the scene is read beside it.
        let mut horizon = std::mem::take(&mut self.terrain_horizon);
        let parts = &self.tables.parts;
        let ground = horizon.ground(parts.terrain_revision, &parts.rows, || self.shown_ground());
        let maps = horizon.draw(
            &self.gpu,
            || {
                crate::pipelines::standard(self.layouts.shaders.module(
                    &self.gpu.device,
                    crate::shaders::Entry::TerrainHorizon,
                    crate::shaders::Features::default(),
                ))
            },
            self.terrain_pages.runs.views(),
            &mut self.shadows,
            first,
            ground,
            crate::terrain_horizon::Sun {
                toward: -direction,
                distance,
            },
            eye,
        );
        self.terrain_horizon = horizon;
        let told = [first as u32, maps as u32];
        for index in 0..self.shadows.layers.len() {
            let layer = &mut self.shadows.layers[index];
            let sun = match layer.source {
                shadows::LayerSource::Cascade {
                    index,
                    row: of,
                    fit,
                    ..
                } => {
                    let last = match fit {
                        shadows::Fit::View => Some(shadows::CASCADES - 1),
                        shadows::Fit::World { count } => Some(count - 1),
                        shadows::Fit::Backdrop => None,
                    };
                    last == Some(index) && of == row
                }
                _ => false,
            };
            if sun && layer.horizon != told {
                layer.horizon = told;
                self.shadows.write_view(&self.gpu.queue, index);
            }
        }
    }

    /// Say again where the pages are that parts draw from, of which some moved
    /// from the places in `terrain_left` (`texel_runs.rs`) or `cube_left`
    /// (`cube_pages.rs`).
    fn follow_pages(&mut self, terrain_left: &IdSet<u32>, cube_left: &IdSet<u32>) {
        let parts = &self.tables.parts;
        let mut cubes = Vec::new();
        if !cube_left.is_empty() {
            // A look at each part's mesh would take longer than all the rest: a
            // place of cubes may be a hundred thousand parts.
            for (id, row) in parts.rows.iter().enumerate() {
                if !cube_left.contains(&CubePage::first_of(row.palette)) {
                    continue;
                }
                if let Some(part) = &parts.meta[id] {
                    if let Some(mesh) = self.part_mesh(part).filter(|mesh| mesh.cubes.is_some()) {
                        cubes.push((id as PartId, mesh.palette(part.first_index)));
                    }
                }
            }
        }
        let mut tiles = Vec::new();
        if !terrain_left.is_empty() {
            for &id in &parts.terrain {
                let [x, y, base, owner] = parts.rows[id as usize].instance;
                let mesh = (parts.meta[id as usize].as_ref()).and_then(|part| self.part_mesh(part));
                let page = mesh.and_then(|mesh| mesh.terrain.as_ref());
                let now = page.map_or(base, |page| crate::tables::row_word(page.base()));
                if now.to_bits() != base.to_bits() {
                    tiles.push((id, [x, y, now, owner]));
                }
            }
        }
        let parts = &mut self.tables.parts;
        parts.terrain_revision += u64::from(!tiles.is_empty());
        for (id, palette) in cubes {
            parts.set_palette(id, palette);
        }
        for (id, instance) in tiles {
            parts.set_instance(id, instance);
        }
    }

    /// The heightfield tiles the world shows that cast, by their pages. A
    /// tile of several materials is several parts of one page.
    fn shown_ground(&self) -> crate::terrain_horizon::Ground {
        let parts = &self.tables.parts;
        let mut ground = crate::terrain_horizon::Ground {
            min: Vec3::INFINITY,
            max: Vec3::NEG_INFINITY,
            ..Default::default()
        };
        let mut seen = HashSet::new();
        for &id in &parts.terrain {
            let state = &parts.state[id as usize];
            if !state.shown || !state.casts_shadows || state.layer != RenderLayer::Scene {
                continue;
            }
            let Some(page) = parts.meta[id as usize]
                .as_ref()
                .and_then(|part| self.part_mesh(part)?.terrain.clone())
            else {
                continue;
            };
            if page.is_water() || !seen.insert(page.base()) {
                continue;
            }
            let start = id as usize * crate::tables::PART_ROW_FLOATS;
            let model = &parts.gpu[start..start + 16];
            let row = &parts.rows[id as usize];
            ground.min = ground.min.min(state.world_bounds.min);
            ground.max = ground.max.max(state.world_bounds.max);
            ground.tiles.push(crate::terrain_horizon::GroundTile {
                place: [model[12], model[13], model[14], model[0]],
                fade: row.fade,
                floors: [row.instance[0], row.instance[1]],
                base: page.base(),
                unused: 0,
            });
            ground.pages.push(page);
            ground.parts.push(id);
        }
        ground
    }

    /// Fit each directional light's cascades to a world view's camera, or
    /// with `backdrop` (the extent of what it shows) the backdrop cascades
    /// to a backdrop camera, and give the light row the split depths and the
    /// view axis receivers pick a cascade by. A cascade whose view changed
    /// is culled again and re-renders. A sun held to the world has its
    /// squares brought along instead (`fit_squares`).
    fn fit_cascades(&mut self, camera: &CameraMatrices, backdrop: Option<f32>) {
        let (near, far, _) = depth::near_far(&camera.projection);
        let forward = -camera.view.row(2).truncate();
        if backdrop.is_none() {
            self.fit_squares(camera.eye);
        }
        let mut fitted = false;
        let slices = match backdrop {
            Some(_) => shadows::Fit::Backdrop,
            None => shadows::Fit::View,
        };
        for index in 0..self.shadows.layers.len() {
            let shadows::LayerSource::Cascade {
                direction,
                distance,
                index: cascade,
                row,
                settings,
                fit,
            } = self.shadows.layers[index].source
            else {
                continue;
            };
            if fit != slices {
                continue;
            }
            // A backdrop cascade reaches across everything the backdrop
            // shows toward the light.
            let toward_light = backdrop.unwrap_or(shadows::SHADOW_FAR);
            let splits = shadows::cascade_splits(near, far.min(distance));
            let cascade = cascade as usize;
            let from = if cascade == 0 {
                near
            } else {
                splits[cascade - 1]
            };
            let view_proj = shadows::cascade_view(
                direction,
                camera,
                from,
                splits[cascade],
                settings.size,
                toward_light,
            );
            let layer = &mut self.shadows.layers[index];
            layer.end = splits[cascade];
            if layer.view_proj != view_proj {
                layer.view_proj = view_proj;
                layer.stale = Stale::Whole;
                layer.refit = true;
                self.shadows.write_view(&self.gpu.queue, index);
                fitted = true;
            }
            if cascade == 0 {
                self.write_sun_row(row, splits, forward.to_array());
            }
        }
        if fitted {
            self.cull_casters(&Changes::default());
        }
    }

    /// What receivers pick a sun's cascade or square by: a directional light
    /// row's `position_range` and `extra.xyz` (`rusty::types::Light`).
    pub(crate) fn write_sun_row(&self, row: u32, ends: [f32; 4], extra: [f32; 3]) {
        let at = u64::from(row) * LIGHT_ROW_FLOATS as u64 * 4;
        for (offset, values) in [(16, &ends[..]), (48, &extra[..])] {
            (self.gpu.queue).write_buffer(
                &self.lights_buffer,
                at + offset,
                bytemuck::cast_slice(values),
            );
        }
    }

    /// Grow the instance buffer to hold the view regions (each sized for
    /// every part slot) and the shadow layers' casters. A new buffer starts
    /// empty, so everything uploads again.
    /// The first entry of the scatter selection's region: past the view and
    /// caster regions, on an even word (an entry is two words).
    fn selection_base(&self) -> u32 {
        let slots = self.tables.parts.meta.len() as u32;
        (VIEW_REGIONS * slots + self.shadows.caster_instances()).div_ceil(2)
    }

    fn reserve_instances(&mut self) {
        let words = 2
            * (self.selection_base() + self.scatter_select.entries + self.backdrop_select.entries);
        let limit = self.instance_bytes_limit();
        let needed = (u64::from(words).max(1) * 4).min(limit);
        if needed > self.instances_buffer.size() {
            self.instances_buffer = storage_buffer(
                &self.gpu.device,
                "render-wgpu instances",
                needed.next_power_of_two().min(limit),
            );
            self.rebind_frame();
            self.culling.invalidate();
            self.views = Default::default();
            self.casters_uploaded = false;
        }
    }

    /// Recompute world transform, visibility and layer for each dirty subtree.
    pub(crate) fn propagate_transforms(&mut self) {
        let dirty: Vec<RenderHandle> = self.tables.dirty_nodes.drain().collect();
        let dirty_set: crate::ids::IdSet<RenderHandle> = dirty.iter().copied().collect();
        for root in dirty {
            // An ancestor that is also dirty recomputes this subtree anyway.
            let mut ancestor = self.tables.nodes.get(&root).and_then(|node| node.parent);
            let mut covered = false;
            while let Some(handle) = ancestor {
                if dirty_set.contains(&handle) {
                    covered = true;
                    break;
                }
                ancestor = self.tables.nodes.get(&handle).and_then(|node| node.parent);
            }
            if !covered {
                self.update_subtree(root);
            }
        }
    }

    fn update_subtree(&mut self, root: RenderHandle) {
        let mut stack = vec![root];
        while let Some(handle) = stack.pop() {
            // A joint-attached child hangs from its parent's posed joint.
            let parent_state = self.tables.nodes.get(&handle).and_then(|node| {
                let parent_handle = node.parent?;
                let parent = self.tables.nodes.get(&parent_handle)?;
                let joint = node
                    .parent_joint_node
                    .and_then(|joint| self.joint_pose_at(parent_handle, joint))
                    .unwrap_or(glam::Mat4::IDENTITY);
                Some((
                    parent.world * joint,
                    parent.world_visible,
                    parent.world_layer,
                    parent.carried || node.parent_joint_node.is_some(),
                ))
            });
            let Some(node) = self.tables.nodes.get_mut(&handle) else {
                continue;
            };
            let (world, visible, layer, carried) = match parent_state {
                Some((world, visible, layer, carried)) => {
                    (world * node.local, visible && node.visible, layer, carried)
                }
                None => (node.local, node.visible, node.layer, false),
            };
            node.world = world;
            node.world_visible = visible;
            node.world_layer = layer;
            node.carried = carried;
            if matches!(node.kind, NodeKind::Light(_)) {
                self.tables.lights_dirty = true;
                self.tables.changed_lights.insert(handle);
            }
            let casts = node.shadow_casting.casts();
            let parts = node.parts.clone();
            stack.extend(node.children.iter().copied());
            for part in parts {
                (self.tables.parts).write(part, &world, visible, layer, casts, carried);
            }
        }
    }

    /// World lights (the world rig and retained lights outside the viewmodel
    /// layer), then viewmodel lights (the viewmodel rig and retained lights in
    /// the viewmodel layer, in camera-local coordinates). Returns whether a
    /// shadow layer's view changed.
    fn upload_lights(&mut self) -> bool {
        let mut rows: Vec<f32> = Vec::new();
        if self.options.default_world_lights {
            neutral_rig(&mut rows, NEUTRAL_KEY_POSITION);
        }
        // Only world lights cast: viewmodel lights are camera-local.
        let mut candidates = Vec::new();
        self.retained_light_rows(&mut rows, ViewLayer::World, Some(&mut candidates));
        self.skies.clear();
        candidates.retain(|candidate: &shadows::ShadowCandidate| {
            let ambient = matches!(
                self.tables
                    .nodes
                    .get(&candidate.light)
                    .map(|node| &node.kind),
                Some(NodeKind::Light(LightDescriptor::Ambient { .. }))
            );
            let shaded = ambient && self.probes_shade_sky(candidate.light);
            if ambient {
                self.skies.push((candidate.light, shaded));
            }
            !shaded
        });
        let world_count = (rows.len() / LIGHT_ROW_FLOATS) as u32;
        // The lights every fragment sees (`light_clusters.wgsl` is_global):
        // ambient, hemisphere and directional rows, and point or spot rows
        // without a range. The clustered path names at most
        // `CLUSTER_CAPACITY` of them, so a pass with more loops.
        self.global_lights = rows
            .as_chunks::<LIGHT_ROW_FLOATS>()
            .0
            .iter()
            .filter(|row| row[3] < 3.0 || row[7] <= 0.0)
            .count() as u32;
        if self.options.default_viewmodel_lights {
            neutral_rig(&mut rows, NEUTRAL_VIEWMODEL_KEY_POSITION);
        }
        self.retained_light_rows(&mut rows, ViewLayer::Viewmodel, None);
        let viewmodel_end = (rows.len() / LIGHT_ROW_FLOATS) as u32;
        // The backdrop sees copies of the world's ambient, hemisphere and
        // directional lights (they hold at any distance), and the lights
        // placed in it. The copies cast no shadow but the brightest casting
        // sun's (`backdrop_shadows`), through cascades of its own.
        let world_rows = rows[..world_count as usize * LIGHT_ROW_FLOATS]
            .as_chunks::<LIGHT_ROW_FLOATS>()
            .0;
        let copied: Vec<u32> = (0..world_count)
            .filter(|&row| world_rows[row as usize][3] < 3.0)
            .collect();
        let backdrop_rows: Vec<[f32; LIGHT_ROW_FLOATS]> = copied
            .iter()
            .map(|&row| {
                let mut row = world_rows[row as usize];
                row[15] = 0.0;
                row
            })
            .collect();
        if self.options.settings.shadows
            && self.options.settings.backdrop_shadows
            && !self.tables.environment.backdrops.is_empty()
        {
            let brightness = |candidate: &shadows::ShadowCandidate| {
                world_rows[candidate.row as usize][..3]
                    .iter()
                    .copied()
                    .fold(0.0, f32::max)
            };
            let mut sun: Option<(f32, usize)> = None;
            for (index, candidate) in candidates.iter().enumerate() {
                let directional = candidate
                    .layers
                    .first()
                    .is_some_and(|source| matches!(source, shadows::LayerSource::Cascade { .. }));
                if directional && sun.is_none_or(|(best, _)| brightness(candidate) > best) {
                    sun = Some((brightness(candidate), index));
                }
            }
            if let Some((_, index)) = sun {
                let candidate = &mut candidates[index];
                let copy = viewmodel_end
                    + copied
                        .iter()
                        .position(|&row| row == candidate.row)
                        .expect("a directional row is copied") as u32;
                let cascades = shadows::backdrop_cascades(&candidate.layers, copy);
                candidate.layers.extend(cascades);
                candidate.backdrop_row = Some(copy);
            }
        }
        // Until the world's traced target holds its parts' variants, the
        // sun's shadows draw as cascades (`traced_world_ready`).
        self.traced_waits = false;
        let (traces_sun, traces) = match self.ray_shadows_drawn()
            || self.ray_direct_drawn()
            || self.ray_reflections_drawn()
        {
            true => self.traced_world_ready(),
            false => (false, false),
        };
        // What traces them is made beside the frames too (`slow_passes.rs`).
        let lamps = self.ray_direct_drawn();
        let lamps_ready = traces && lamps && self.sun_pass_ready(SlowPass::Lamps);
        self.traces_direct = lamps_ready;
        self.traces_reflections = traces && self.ray_reflections_drawn();
        // Nothing drawn without what is outdoors traces a sun (`open_air.rs`).
        let outdoors = self.open_air == crate::open_air::OpenAir::Drawn;
        let traces_sun = traces_sun
            && self.ray_shadows_drawn()
            && outdoors
            && (lamps_ready || !lamps && self.sun_pass_ready(SlowPass::SunMask));
        self.traced_waits |= traces && lamps && !lamps_ready || traces && outdoors && !traces_sun;
        if traces_sun {
            // Rays trace the brightest casting sun's shadows in the world
            // in place of its cascades; its backdrop cascades stay.
            let brightness = |candidate: &shadows::ShadowCandidate| {
                world_rows[candidate.row as usize][..3]
                    .iter()
                    .copied()
                    .fold(0.0, f32::max)
            };
            let sun = candidates
                .iter_mut()
                .filter(|candidate| (candidate.layers.iter()).any(|of| of.world_sun().is_some()))
                .reduce(|best, candidate| {
                    if brightness(candidate) > brightness(best) {
                        candidate
                    } else {
                        best
                    }
                });
            self.ray_sun_toward = None;
            if let Some(sun) = sun {
                let cast = sun.layers.iter().find_map(shadows::LayerSource::world_sun);
                sun.ray_reach = cast.map(|(_, distance)| distance);
                self.ray_sun_toward = cast.map(|(direction, _)| -direction);
                sun.layers.retain(|source| source.world_sun().is_none());
            }
        } else {
            self.ray_sun_toward = None;
        }
        self.traces_sun =
            traces_sun && (self.ray_sun_toward.is_some() || self.names_targets && self.sun_seen);
        if self.options.settings.shadows && self.options.settings.heightfield_shadows {
            // The brightest sun whose cascades the world draws; traced, its
            // rays cross the whole scene.
            let sun = candidates
                .iter_mut()
                .filter_map(|candidate| {
                    let cascade =
                        (candidate.layers.iter()).find_map(shadows::LayerSource::world_sun)?;
                    let bright = world_rows[candidate.row as usize][..3]
                        .iter()
                        .copied()
                        .fold(0.0, f32::max);
                    Some((bright, cascade, candidate))
                })
                .reduce(|best, next| if next.0 > best.0 { next } else { best });
            if let Some((_, (direction, distance), candidate)) = sun {
                candidate.layers.extend(crate::terrain_horizon::layers(
                    direction,
                    distance,
                    candidate.row,
                ));
            }
        }
        rows.extend(backdrop_rows.iter().flatten());
        self.retained_light_rows(&mut rows, ViewLayer::Backdrop, None);
        self.shadow_candidates = candidates;
        let sun = self.brightest_sun();
        if self.sun != sun {
            self.sun = sun;
            self.sky_light.look(self.scene_generation);
        }
        let layers_changed = self.choose_shadows(Some(&mut rows));
        let total = (rows.len() / LIGHT_ROW_FLOATS) as u32;
        self.lights = LightRanges {
            world: LightRange {
                first: 0,
                count: world_count,
            },
            viewmodel: LightRange {
                first: world_count,
                count: viewmodel_end - world_count,
            },
            backdrop: LightRange {
                first: viewmodel_end,
                count: total - viewmodel_end,
            },
        };
        let needed = rows.len().max(LIGHT_ROW_FLOATS) * 4;
        if needed as u64 > self.lights_buffer.size() {
            self.lights_buffer = storage_buffer(
                &self.gpu.device,
                "render-wgpu lights",
                (needed as u64).next_power_of_two(),
            );
            self.light_clusters.invalidate();
            self.rebind_frame();
        }
        if !rows.is_empty() {
            self.gpu
                .queue
                .write_buffer(&self.lights_buffer, 0, bytemuck::cast_slice(&rows));
        }
        layers_changed
    }

    /// The world's light rows, as `upload_lights` builds them, for the ray
    /// trace.
    pub(crate) fn world_light_rows(&self, rows: &mut Vec<f32>) {
        rows.extend(self.world_rig_rows());
        self.retained_light_rows(rows, ViewLayer::World, None);
    }

    /// The neutral rig's rows when the world has it.
    pub(crate) fn world_rig_rows(&self) -> Vec<f32> {
        let mut rows = Vec::new();
        if self.options.default_world_lights {
            neutral_rig(&mut rows, NEUTRAL_KEY_POSITION);
        }
        rows
    }

    /// A retained light's world row, if it lights the world now: shown and
    /// outside the viewmodel and backdrop layers.
    pub(crate) fn world_light_row(&self, handle: RenderHandle) -> Option<[f32; LIGHT_ROW_FLOATS]> {
        let node = self.tables.nodes.get(&handle)?;
        let NodeKind::Light(light) = &node.kind else {
            return None;
        };
        if !node.world_visible || ViewLayer::of(node.world_layer) != ViewLayer::World {
            return None;
        }
        light_row(light, &node.world)
    }

    /// Mark the indirect light's bricks within reach of each changed light,
    /// where it was and where it is, and of the neutral rig if it changed.
    fn mark_light_changes(&mut self, changed: &crate::ids::IdSet<RenderHandle>) -> bool {
        let mut marked = self.probes.mark_rig(self.world_rig_rows());
        for &handle in changed {
            let row = self.world_light_row(handle);
            marked |= self.probes.mark_light(handle, row, self.still);
        }
        marked
    }

    /// Choose which shadow candidates cast (`shadows::choose`, from the
    /// last world view's eye) and give the casting lights' layers to the
    /// atlas. Each candidate's light row gets its first layer + 1 in
    /// `extra.w`, or `shadows::CASTS_UNMAPPED`: in `rows` while they are
    /// being built, else written to the lights buffer, only when the choice
    /// changed. Returns whether a layer changed.
    fn choose_shadows(&mut self, rows: Option<&mut Vec<f32>>) -> bool {
        // The atlas's pages are one texture array's layers.
        let chosen = shadows::choose(
            &self.shadow_candidates,
            self.options.settings.shadow_budget,
            self.gpu.device.limits().max_texture_array_layers,
            self.shadow_eye,
            &self.casting,
        );
        self.shadows_limited = chosen.iter().any(|casts| *casts != Casts::Full);
        let [casting, casting_small] = [Casts::Full, Casts::Small].map(|casts| {
            (self.shadow_candidates.iter().zip(&chosen))
                .filter(|(_, chosen)| **chosen == casts)
                .map(|(candidate, _)| candidate.light)
                .collect::<HashSet<_>>()
        });
        if rows.is_none() && casting == self.casting && casting_small == self.casting_small {
            return false;
        }
        let mut sources = Vec::new();
        let mut firsts = Vec::with_capacity(chosen.len());
        for (candidate, &casts) in self.shadow_candidates.iter().zip(&chosen) {
            firsts.push(match casts {
                Casts::Nothing => 0.0,
                Casts::Full | Casts::Small => (sources.len() + 1) as f32,
            });
            sources.extend(candidate.sources(casts));
        }
        match rows {
            Some(rows) => {
                for (row, first) in Self::shadow_firsts(&self.shadow_candidates, &firsts) {
                    rows[row as usize * LIGHT_ROW_FLOATS + 15] = first;
                }
            }
            None => {
                for (row, first) in Self::shadow_firsts(&self.shadow_candidates, &firsts) {
                    let at = (row as usize * LIGHT_ROW_FLOATS + 15) * 4;
                    self.gpu.queue.write_buffer(
                        &self.lights_buffer,
                        at as u64,
                        bytemuck::cast_slice(&[first]),
                    );
                }
            }
        }
        self.casting = casting;
        self.casting_small = casting_small;
        let (replaced, changed) = self.shadows.set_layers(
            &self.gpu.device,
            &self.gpu.queue,
            &self.layouts.shadow_layer,
            &sources,
        );
        if replaced {
            self.rebind_frame();
        }
        changed
    }

    /// Each candidate's light row with its first layer + 1
    /// (`shadows::CASTS_UNMAPPED` when no layer holds it), and its backdrop
    /// copy's row with the first backdrop cascade + 1: they follow its world
    /// cascades.
    fn shadow_firsts<'a>(
        candidates: &'a [shadows::ShadowCandidate],
        firsts: &'a [f32],
    ) -> impl Iterator<Item = (u32, f32)> + 'a {
        candidates
            .iter()
            .zip(firsts)
            .flat_map(|(candidate, &first)| {
                // A sun whose world shadows rays trace has only its
                // backdrop cascades.
                let cascades = (candidate.layers.iter())
                    .filter(|source| source.world_sun().is_some())
                    .count();
                let (world, cascade) = match (first > 0.0, candidate.ray_reach) {
                    (false, _) => (shadows::CASTS_UNMAPPED, 0.0),
                    (true, Some(_)) => (crate::ray_shadows::RAY_SUN, first),
                    (true, None) => (first, first + cascades as f32),
                };
                let backdrop = candidate.backdrop_row.map(|row| (row, cascade));
                std::iter::once((candidate.row, world)).chain(backdrop)
            })
    }

    /// Bring `field_entries` to the scene generation: the resident distance
    /// fields of the shown scene-layer payload meshes, in world space, for
    /// the world views' cone traces. The meshes, their fields and their
    /// nodes' placements change only with the generation; the occlusion
    /// path taking or giving up the bricks clears the list.
    fn gather_field_entries(&mut self) {
        if self
            .field_entries
            .as_ref()
            .is_some_and(|(generation, _)| *generation == self.scene_generation)
        {
            return;
        }
        let mut entries = Vec::new();
        for (handle, row) in &self.tables.payload_meshes {
            let Some((field, slot)) = (row.distance_field.as_ref())
                .and_then(|field| Some((&field.field_box, field.slot?)))
            else {
                continue;
            };
            let Some(node) = self.tables.nodes.get(handle) else {
                continue;
            };
            if !node.world_visible || node.world_layer != RenderLayer::Scene {
                continue;
            }
            let (min, max) = world_box(&node.world, field);
            entries.push(FieldEntry { min, max, slot });
        }
        self.field_entries = Some((self.scene_generation, entries));
    }

    /// Retained light rows in `layer`. With `candidates`, a light whose
    /// shadow is requested (and enabled by the host) becomes a candidate to
    /// cast; `choose_shadows` sets its row's `extra.w`.
    fn retained_light_rows(
        &self,
        rows: &mut Vec<f32>,
        layer: ViewLayer,
        mut candidates: Option<&mut Vec<shadows::ShadowCandidate>>,
    ) {
        let mut handles: Vec<&RenderHandle> = self.tables.lights.iter().collect();
        handles.sort();
        for handle in handles {
            if let Some(node) = self.tables.nodes.get(handle) {
                let in_layer = ViewLayer::of(node.world_layer) == layer;
                if let (NodeKind::Light(light), true, true) =
                    (&node.kind, node.world_visible, in_layer)
                {
                    if let Some(row) = light_row(light, &node.world) {
                        if let (true, Some(candidates)) =
                            (self.options.settings.shadows, candidates.as_mut())
                        {
                            let index = (rows.len() / LIGHT_ROW_FLOATS) as u32;
                            let layers = shadows::light_layers(
                                light,
                                &node.world,
                                index,
                                self.options.settings.steady_sun_shadows,
                            );
                            if !layers.is_empty() {
                                candidates.push(shadows::ShadowCandidate {
                                    light: *handle,
                                    row: index,
                                    layers,
                                    priority: light.shadow_settings().priority,
                                    backdrop_row: None,
                                    ray_reach: None,
                                    position: match light {
                                        LightDescriptor::Point { position, .. }
                                        | LightDescriptor::Spot { position, .. } => Some(
                                            node.world
                                                .transform_point3(crate::convert::vec3(*position)),
                                        ),
                                        _ => None,
                                    },
                                });
                            }
                        }
                        rows.extend_from_slice(&row);
                    }
                }
            }
        }
    }

    /// Whether the indirect light volume keeps an ambient light's sky out of
    /// every sheltered place its square looks down over, and nothing else
    /// asks what stands in the open there: then the square is not drawn.
    fn probes_shade_sky(&self, light: RenderHandle) -> bool {
        let Some(node) = self.tables.nodes.get(&light) else {
            return false;
        };
        let NodeKind::Light(LightDescriptor::Ambient {
            color,
            intensity,
            range,
            shadow,
            ..
        }) = &node.kind
        else {
            return false;
        };
        let environment = &self.tables.environment;
        let weather = environment.wetness.is_some()
            || environment.weather_map.is_some()
            || environment.snow.is_some()
            || environment.precipitation.is_some()
            || self.has_volumetric_fog();
        let dark = *intensity <= 0.0 || color.iter().all(|channel| *channel <= 0.0);
        let (centre, half_extent) = shadows::sky_square(*range, shadow, &node.world);
        !weather && self.probes.shades_sky(centre, half_extent, dark)
    }

    /// Whether a directional light of the world layer casts: one whose
    /// shadows rays trace, where they do (`upload_lights`). Read from the
    /// committed tree, as the next frame will propagate it: targets are
    /// named before the frame does (`Renderer::name_world_targets`).
    pub(crate) fn world_sun_casts(&self) -> bool {
        self.tables.lights.iter().any(|handle| {
            let Some(node) = self.tables.nodes.get(handle) else {
                return false;
            };
            let NodeKind::Light(light @ LightDescriptor::Directional { .. }) = &node.kind else {
                return false;
            };
            let Some((world, visible, layer)) = self.committed_placement(*handle) else {
                return false;
            };
            visible
                && ViewLayer::of(layer) == ViewLayer::World
                && light_row(light, &world).is_some()
                && !shadows::light_layers(light, &world, 0, false).is_empty()
        })
    }

    /// A node's world transform, visibility and layer as the next
    /// `propagate_transforms` will make them (`update_subtree`), without
    /// writing them.
    fn committed_placement(&self, handle: RenderHandle) -> Option<(glam::Mat4, bool, RenderLayer)> {
        let node = self.tables.nodes.get(&handle)?;
        let parent = node.parent.and_then(|parent| {
            self.committed_placement(parent)
                .map(|placement| (parent, placement))
        });
        let Some((parent_handle, (parent_world, parent_visible, parent_layer))) = parent else {
            return Some((node.local, node.visible, node.layer));
        };
        let joint = node
            .parent_joint_node
            .and_then(|joint| self.joint_pose_at(parent_handle, joint))
            .unwrap_or(glam::Mat4::IDENTITY);
        Some((
            parent_world * joint * node.local,
            parent_visible && node.visible,
            parent_layer,
        ))
    }

    /// The brightest enabled directional light of the world layer (by
    /// intensity times its brightest channel; the lowest handle on a tie).
    fn brightest_sun(&self) -> Option<Sun> {
        let mut handles: Vec<&RenderHandle> = self.tables.lights.iter().collect();
        handles.sort();
        let mut sun: Option<(f32, Sun)> = None;
        for handle in handles {
            let Some(node) = self.tables.nodes.get(handle) else {
                continue;
            };
            let NodeKind::Light(LightDescriptor::Directional {
                color,
                intensity,
                direction,
                enabled: true,
                ..
            }) = &node.kind
            else {
                continue;
            };
            if !node.world_visible || ViewLayer::of(node.world_layer) != ViewLayer::World {
                continue;
            }
            let toward = -node
                .world
                .transform_vector3(crate::convert::vec3(*direction))
                .normalize_or_zero();
            let brightness = intensity * color.iter().copied().fold(0.0, f32::max);
            if toward == Vec3::ZERO || brightness <= 0.0 {
                continue;
            }
            if sun.is_none_or(|(best, _)| brightness > best) {
                sun = Some((
                    brightness,
                    Sun {
                        toward,
                        color: *color,
                        intensity: *intensity,
                    },
                ));
            }
        }
        sun.map(|(_, sun)| sun)
    }

    /// The sky's sun: the atmosphere's when it places one, or the brightest
    /// directional light.
    fn sky_sun(&self) -> Option<Sun> {
        match self.tables.environment.atmosphere {
            Some(atmosphere) if atmosphere.sky_sun_direction != [0.0; 3] => {
                let toward = crate::convert::vec3(atmosphere.sky_sun_direction).normalize_or_zero();
                (toward != Vec3::ZERO).then_some(Sun {
                    toward,
                    color: atmosphere.sky_sun_color,
                    intensity: atmosphere.sky_sun_intensity,
                })
            }
            _ => self.sun,
        }
    }

    /// Whether a view adds the sun's and the moon's glow for bloom: bloom is
    /// on, and the atmosphere gives the sky's sun a radiance or the moon
    /// has one.
    fn sun_glow_wanted(&self) -> bool {
        let sun = self
            .tables
            .environment
            .atmosphere
            .is_some_and(|atmosphere| atmosphere.sun_radiance > 0.0)
            && self.sky_sun().is_some();
        let moon = self
            .tables
            .environment
            .moons
            .iter()
            .flatten()
            .any(|moon| moon.radiance > 0.0);
        self.tables
            .environment
            .bloom
            .is_some_and(|bloom| bloom.intensity > 0.0)
            && (sun || moon)
    }

    /// Draw the sun's glow (`sky.wgsl` `fs_sun_glow`), through the clouds
    /// the view's background drew, into `glow`, a bloom chain's
    /// (`post.rs` `Chain::glow`).
    /// A world view's pass opens its `bloom-exposure` time when `timed`.
    fn draw_sun_glow(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        glow: &wgpu::TextureView,
        timed: bool,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu sun glow"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: glow,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: timed.then(|| self.finish.glow_writes()).flatten(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.layouts.sun_glow[self.sky_clouds.index()]);
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        if let (SkyClouds::Flat | SkyClouds::Marched(_), Some(sky)) =
            (self.sky_clouds, &self.sky_bind_group)
        {
            pass.set_bind_group(1, sky, &[]);
        }
        if let SkyClouds::Marched(index) = self.sky_clouds {
            let frame = crate::clouds::CloudFrame { index };
            pass.set_bind_group(3, self.cloud_views.composite_group(&frame), &[]);
        }
        pass.draw(0..3, 0..1);
    }

    fn upload_parts(&mut self) -> u32 {
        let parts = &mut self.tables.parts;
        let row_bytes = (PART_ROW_FLOATS * 4) as u64;
        let needed = (parts.meta.len().max(1) as u64) * row_bytes;
        if parts.grown && needed > self.parts_buffer.size() {
            self.parts_buffer = storage_buffer(
                &self.gpu.device,
                "render-wgpu parts",
                needed.next_power_of_two(),
            );
            // A new buffer starts empty: upload every row once.
            parts.dirty.extend(0..parts.meta.len() as u32);
            parts.grown = false;
            self.rebind_frame();
        }
        let bounds_on_gpu = self.options.settings.gpu_culling || self.occludes_parts();
        let parts = &mut self.tables.parts;
        parts.grown = false;
        let dirty: Vec<u32> = parts.dirty.iter().collect();
        parts.dirty.clear();
        let uploaded = dirty.len() as u32;
        let runs = upload_runs(&dirty);
        // The GPU cull reads world bounds beside the rows; a replaced bounds
        // buffer, or one that fell behind while the CPU culled, takes every
        // slot again.
        if !bounds_on_gpu {
            self.culling.bounds_stale();
        } else {
            let slots = parts.meta.len() as u32;
            let whole = 0..slots;
            let behind = self.culling.reserve_bounds(&self.gpu.device, slots);
            let runs = if behind {
                std::slice::from_ref(&whole)
            } else {
                &runs[..]
            };
            for run in runs {
                let states = &parts.state[run.start as usize..run.end as usize];
                let bounds = states.iter().map(|state| &state.world_bounds);
                (self.culling).write_bounds(&self.gpu.queue, run.start, bounds);
            }
        }
        for run in runs {
            let [start, end] = [run.start, run.end].map(|row| row as usize * PART_ROW_FLOATS);
            self.gpu.queue.write_buffer(
                &self.parts_buffer,
                u64::from(run.start) * row_bytes,
                bytemuck::cast_slice(&parts.gpu[start..end]),
            );
        }
        uploaded
    }

    pub(crate) fn rebind_frame(&mut self) {
        if let Some(shadows) = &mut self.ray_shadows {
            shadows.rebind();
        }
        [
            self.frame_bind_group,
            self.marks_bind_group,
            self.ground_fog_bind_group,
        ] = frame_bind_groups(&self.gpu.device, &self.layouts, self.frame_bindings());
        self.caster_bind_group = caster_bind_group(
            &self.gpu.device,
            &self.layouts.casters,
            &self.frame_buffer,
            &self.parts_buffer,
            &self.instances_buffer,
            &self.shadows,
            self.scatter_copies.buffer(),
            [&self.terrain_pages.runs, &self.ground_marks.runs],
            self.cube_pages.buffer(),
        );
        self.bind_cast_copies();
        self.bind_debris();
    }

    pub(crate) fn frame_bindings(&self) -> FrameBindings<'_> {
        FrameBindings {
            frame: &self.frame_buffer,
            parts: &self.parts_buffer,
            previous: self.temporal.previous_models(),
            lights: &self.lights_buffer,
            instances: &self.instances_buffer,
            shadows: &self.shadows,
            sky_light: &self.sky_light,
            clusters: &self.light_clusters.clusters,
            probes: &self.probes,
            cloud_regions: &self.cloud_regions_buffer,
            copies: self.scatter_copies.buffer(),
            temporal: &self.temporal,
            texels: [&self.terrain_pages.runs, &self.ground_marks.runs],
            cube_pages: self.cube_pages.buffer(),
            fog: self.volumetric_fog.frame_view(),
        }
    }

    /// What the shadow maps draw the selected scatter copies with: the
    /// casters' bindings, but for the copies' own entries.
    pub(crate) fn bind_cast_copies(&mut self) {
        self.cast_copies_bind_group = caster_bind_group(
            &self.gpu.device,
            &self.layouts.casters,
            &self.frame_buffer,
            &self.parts_buffer,
            &self.scatter_select.cast_entries,
            &self.shadows,
            self.scatter_copies.buffer(),
            [&self.terrain_pages.runs, &self.ground_marks.runs],
            self.cube_pages.buffer(),
        );
    }

    /// The world layer's opaque parts are GPU-cull candidates tested against
    /// the occlusion pyramid (`occlusion.rs`).
    pub(crate) fn occludes_parts(&self) -> bool {
        self.draws_occluders() && self.culling.available()
    }

    /// World views draw an occluder depth, for the opaque parts it hides or
    /// for scatter copies alone (`plan_occluders`).
    pub(crate) fn draws_occluders(&self) -> bool {
        self.options.settings.occlusion_culling && self.occlusion.available()
    }

    /// The layer's draw list for this camera, rebuilt when the camera or any
    /// part changed and uploaded only when the drawn set differs. Returns the
    /// part ids uploaded.
    fn update_view_list(&mut self, view_proj: &Mat4, eye: Vec3, layer: ViewLayer) -> u32 {
        let slot = layer as usize;
        // Instance regions: per layer (world, viewmodel, backdrop) a list region and a
        // visible region, each sized for every part slot, then each shadow
        // layer's casters. The CPU list uses the list region; GPU culling
        // puts the opaque candidates there, the blended parts after them, and
        // their visible runs in the visible region.
        let slots = self.tables.parts.meta.len() as u32;
        self.reserve_instances();
        let mut uploaded = 0;
        if !self.casters_uploaded {
            // In the order `cull_casters` placed them.
            let ids: Vec<u32> = [false, true]
                .iter()
                .flat_map(|&cascades| {
                    self.shadows
                        .layers
                        .iter()
                        .filter(move |layer| layer.is_cascade() == cascades)
                })
                .flat_map(shadows::ShadowLayer::listed)
                .collect();
            uploaded += self.upload_instances(VIEW_REGIONS * slots, &ids);
            self.casters_uploaded = true;
        }
        // The backdrop's few large parts list on the CPU. Occlusion tests the
        // world's opaque parts on the GPU: with GPU culling every one of the
        // layer, else those in the frustum, from the CPU's list.
        let gpu_culled = match layer {
            ViewLayer::Backdrop => false,
            ViewLayer::World if self.occludes_parts() => true,
            _ => self.options.settings.gpu_culling && self.culling.available(),
        };
        let from_frustum = gpu_culled && !self.options.settings.gpu_culling;
        if self.views[slot].as_ref().is_some_and(|view| {
            view.view_proj == *view_proj
                && !view.stale
                && view.candidates.is_some() == gpu_culled
                && view.frustum.is_some() == from_frustum
        }) {
            return uploaded;
        }
        let base = 2 * slot as u32 * slots;
        let visible_base = base + slots;
        let frustum = Frustum::new(view_proj);
        let previous = self.views[slot].take();
        let (list, candidates, frustum_list) = if from_frustum {
            let started = crate::Instant::now();
            let full = batch::view_list(&self.tables.parts, layer, &frustum, eye, base);
            self.batch_time += started.elapsed();
            match previous {
                // The same frustum set keeps its candidates.
                Some(ViewCache {
                    list,
                    candidates: Some(candidates),
                    frustum: Some(previous),
                    regrouped: false,
                    ..
                }) if previous == full => (list, Some(candidates), Some(previous)),
                _ => {
                    uploaded += self.upload_instances(base, &full.ids);
                    let (opaque, rest) = batch::split_opaque(&self.tables.parts, full.clone());
                    let candidates = self.candidate_list(opaque, visible_base, Vec::new());
                    self.culling
                        .upload_candidates(&self.gpu, layer, &candidates);
                    (rest, Some(candidates), Some(full))
                }
            }
        } else if gpu_culled {
            // The candidates survive a camera move and a part move, but for
            // the volumes' order; they follow a regroup.
            let mut candidates = match previous {
                Some(ViewCache {
                    candidates: Some(candidates),
                    frustum: None,
                    regrouped: false,
                    ..
                }) => candidates,
                _ => {
                    let started = crate::Instant::now();
                    let (list, cpu_parts) =
                        batch::gpu_view_candidates(&self.tables.parts, layer, base);
                    self.batch_time += started.elapsed();
                    uploaded += self.upload_instances(base, &list.ids);
                    let candidates = self.candidate_list(list, visible_base, cpu_parts);
                    self.culling
                        .upload_candidates(&self.gpu, layer, &candidates);
                    candidates
                }
            };
            let started = crate::Instant::now();
            let ordered = batch::order_volume_batches(
                &self.tables.parts,
                &mut candidates.list,
                &candidates.volume_batches,
                eye,
            );
            self.batch_time += started.elapsed();
            for range in ordered {
                let ids = &candidates.list.ids[range.clone()];
                uploaded += self.upload_instances(base + range.start as u32, ids);
                self.culling
                    .upload_ids(&self.gpu, layer, range.start as u64, ids);
            }
            // Scatter runs and blended parts follow the candidates in the list
            // region.
            let blended_base = base + candidates.list.instances();
            let started = crate::Instant::now();
            let list = batch::cpu_list_from(
                &self.tables.parts,
                &candidates.cpu_parts,
                &frustum,
                eye,
                blended_base,
            );
            self.batch_time += started.elapsed();
            uploaded += self.upload_instances(blended_base, &list.ids);
            (list, Some(candidates), None)
        } else {
            let started = crate::Instant::now();
            let list = batch::view_list(&self.tables.parts, layer, &frustum, eye, base);
            self.batch_time += started.elapsed();
            // Lists carry their instance offsets, so a moved base compares
            // different and uploads.
            let unchanged = previous.as_ref().is_some_and(|view| view.list == list);
            if !unchanged {
                uploaded += self.upload_instances(base, &list.ids);
            }
            (list, None, None)
        };
        self.views[slot] = Some(ViewCache {
            view_proj: *view_proj,
            list,
            candidates,
            frustum: frustum_list,
            stale: false,
            regrouped: false,
        });
        uploaded
    }

    /// `list`'s opaque batches as GPU-cull candidates (`culling.rs`), whose
    /// visible runs start at `visible_base`.
    fn candidate_list(
        &self,
        list: DrawList,
        visible_base: u32,
        cpu_parts: Vec<PartId>,
    ) -> CandidateList {
        CandidateList::new(list, visible_base, cpu_parts, |batch| {
            let (part, _, features) = self.drawn_part(batch.part);
            let place = self.tables.parts.state[batch.part as usize].place;
            let range = match place {
                Some(place) => (
                    place.first_index + part.first_index,
                    part.index_count,
                    place.base_vertex as i32,
                ),
                None if part.wireframe => (part.first_index * 2, part.index_count * 2, 0),
                None => (part.first_index, part.index_count, 0),
            };
            let occludes = batch.pass < batch::Pass::Lines && !part.wireframe && occludes(features);
            // A run shares a pipeline, a material and the buffers it draws
            // from: one mesh's own, or one of the mesh arena's.
            let buffers = (place.map(|place| place.buffers())).ok_or_else(|| part.batch_mesh());
            let key = (
                batch.pass,
                features,
                &part.material,
                part.wireframe,
                buffers,
            );
            (range, occludes, features, key)
        })
    }

    /// Draw a candidate list's batches from the GPU cull's arguments: one
    /// multi-draw per run of batches sharing a pipeline, material and
    /// buffers (`CandidateList::runs`): one mesh's own, or one of the mesh
    /// arena's (`arena.rs`), the places in which the arguments hold.
    /// Neighbouring runs
    /// a pass draws alike join: a `depth_only` pass keeps the bound material
    /// where the caster shader reads none (`draw_depth`). An `occluders`
    /// pass draws only the runs that occlude (`CandidateList::occludes`),
    /// and every pass only the runs whose features it `keep`s.
    /// Without multi-draw each batch is an indirect draw of its own. Returns
    /// what was encoded and the multi-draws issued.
    #[allow(
        clippy::too_many_arguments,
        reason = "one draw of the candidates, as each pass selects them"
    )]
    fn draw_batches_indirect<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        layer: ViewLayer,
        candidates: &CandidateList,
        depth_only: bool,
        occluders: bool,
        keep: impl Fn(Features) -> bool,
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features),
    ) -> (Encoded, u32) {
        let args = self.culling.args(layer);
        let batches = &candidates.list.batches;
        let mut current: Option<&wgpu::RenderPipeline> = None;
        let mut material_bound: Option<Paint<'_>> = None;
        let mut buffers_bound: Option<crate::arena::Buffers> = None;
        let mut encoded = Encoded::default();
        let mut multi_draws = 0;
        let mut marks = ReadsMarks::None;
        // The run being gathered: its batches, and how it binds.
        let mut gathered: Option<Range<usize>> = None;
        let mut flush = |pass: &mut wgpu::RenderPass<'_>,
                         gathered: &mut Option<Range<usize>>,
                         encoded: &mut Encoded| {
            let Some(range) = gathered.take() else {
                return;
            };
            let count = range.len() as u32;
            if !self.culling.multi_draw() {
                for index in range {
                    pass.draw_indexed_indirect(args, index as u64 * 20);
                }
                encoded.draw_calls += count;
            } else if count > 1 {
                pass.multi_draw_indexed_indirect(args, range.start as u64 * 20, count);
                multi_draws += 1;
                encoded.draw_calls += 1;
            } else {
                pass.draw_indexed_indirect(args, range.start as u64 * 20);
                encoded.draw_calls += 1;
            }
            encoded.draws += count;
        };
        for run in &candidates.runs {
            if occluders && !candidates.occludes[run.start] {
                continue;
            }
            let draw = &batches[run.start];
            let (part, material, features) = self.drawn_part(draw.part);
            if !keep(features) {
                continue;
            }
            let selected = pipeline(draw.pass, features);
            let reads_material = !depth_only || features.caster_reads_material();
            let shared = self.tables.parts.state[draw.part as usize].place;
            // A run drawing alike continues the gathered one.
            let joins = current.is_some_and(|current| current == selected)
                && material_bound.is_some_and(|bound| !reads_material || bound == material)
                && shared.is_some_and(|place| buffers_bound == Some(place.buffers()))
                && gathered
                    .as_ref()
                    .is_some_and(|range| range.end == run.start);
            if joins {
                if let Some(range) = gathered.as_mut() {
                    range.end = run.end;
                }
                continue;
            }
            flush(pass, &mut gathered, &mut encoded);
            if current.is_none_or(|current| current != selected) {
                pass.set_pipeline(selected);
                current = Some(selected);
                if !depth_only {
                    self.bind_marks(pass, &mut marks, reads_marks(draw.pass, features));
                }
                bind(pass, features);
                material_bound = None;
                encoded.pipeline_binds += 1;
            }
            if material_bound.is_none_or(|bound| reads_material && bound != material) {
                material.bind(pass);
                material_bound = Some(material);
            }
            if let Some(place) = shared {
                if buffers_bound != Some(place.buffers()) {
                    self.drawn_mesh(part)
                        .bind_shared(pass, self.cube_pages.indices());
                }
            } else {
                let mesh = self.drawn_mesh(part);
                let indices = if part.wireframe {
                    mesh.edges
                        .get()
                        .expect("a wireframe part's edges")
                        .slice(..)
                } else {
                    mesh.indices.slice()
                };
                mesh.bind_streams(pass);
                pass.set_index_buffer(indices, wgpu::IndexFormat::Uint32);
            }
            buffers_bound = shared.map(|place| place.buffers());
            gathered = Some(run.clone());
        }
        flush(pass, &mut gathered, &mut encoded);
        self.bind_marks(pass, &mut marks, ReadsMarks::None);
        (encoded, multi_draws)
    }

    fn upload_instances(&self, first: u32, ids: &[u32]) -> u32 {
        if !ids.is_empty() {
            self.gpu.queue.write_buffer(
                &self.instances_buffer,
                u64::from(first) * 4,
                bytemuck::cast_slice(ids),
            );
        }
        ids.len() as u32
    }

    /// Sprites and rigs that cast turn to the light as it fits: a layer whose
    /// casters changed is stale. So is one whose splat casters moved or posed,
    /// and a light's own that takes selected scatter copies as the `eye` moves
    /// (their levels, thinning and fades go by its distance); the cascades
    /// refit with the camera anyway.
    fn ready_casters(&mut self, eye: Vec3) {
        self.prepare_sprite_casters();
        self.prepare_splat_casters();
        if self.scatter_select.see_from(eye) && self.scatter_select.casts() {
            for layer in &mut self.shadows.layers {
                if !layer.is_cascade() && layer.takes_copies() {
                    layer.stale = Stale::Whole;
                }
            }
        }
    }

    /// The shadow layers this pass draws the selected scatter copies into, as
    /// `encode_shadows` will.
    fn copy_maps(&self, camera: &CameraMatrices) -> Vec<(usize, shadows::CopyView)> {
        let time = self.shadow_time(false);
        if !time.selected || !self.options.settings.shadows {
            return Vec::new();
        }
        let draws = |layer: &shadows::ShadowLayer| {
            // A square's static cache may hold them.
            let held = time.cached(layer)
                && layer.keeps_copies(time.selected_timed)
                && !layer.recast().any()
                && self.shadows.cache_page(layer.tile.page).is_some();
            time.stale(layer).any() && !held
        };
        (self.shadows.layers.iter().enumerate())
            .filter(|(_, layer)| draws(layer))
            .filter_map(|(index, layer)| Some((index, layer.copy_view(camera)?)))
            .collect()
    }

    /// How time moves the shadows of the world, or of the backdrop.
    fn shadow_time(&self, backdrop: bool) -> ShadowTime {
        let selected = !backdrop && self.tables.parts.selecting && self.scatter_select.casts();
        // Selected copies that move with time are timed casters too; the
        // wind moves nothing in still air.
        let wind_blows = self
            .tables
            .environment
            .wind
            .is_some_and(|wind| wind.strength > 0.0);
        let selected_timed = selected && self.scatter_select.casts_moving(wind_blows);
        let kind = usize::from(backdrop);
        ShadowTime {
            backdrop,
            selected,
            selected_timed,
            retimed: (self.shadows.timed[kind] || selected_timed)
                && self.shadows.time[kind] != self.presentation_time,
        }
    }

    /// Render the casters of each stale shadow layer the view reads
    /// (`shadow_readers.rs`), or every one it reads when presentation time
    /// moved and a product's caster stage (which may read it) draws: the
    /// world's layers, or with `backdrop` the backdrop's, each timed as a
    /// pass of its own.
    fn encode_shadows(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: bool,
    ) -> ShadowsEncoded {
        let kind = usize::from(backdrop);
        let time = self.shadow_time(backdrop);
        let ours = |layer: &shadows::ShadowLayer| time.draws(layer);
        // Without layers read the pass is skipped: its readout starts again
        // rather than keep the times of shadows no longer drawn.
        if !self.shadows.layers.iter().any(ours) {
            let timer = if backdrop {
                &mut self.backdrop_shadow_timer
            } else {
                &mut self.shadow_timer
            };
            if let Some(timer) = timer {
                timer.restart();
            }
            return Default::default();
        }
        if !time.retimed
            && self
                .shadows
                .layers
                .iter()
                .all(|layer| !ours(layer) || !layer.stale.any())
        {
            return Default::default();
        }
        self.shadows.time[kind] = self.presentation_time;
        self.shadows.timed[kind] = time.selected_timed
            || self
                .shadows
                .layers
                .iter()
                .any(|layer| ours(layer) && layer.timed);
        let mut drawn = ShadowsEncoded {
            pipelines_created: self.layouts.start_casters(&self.gpu.device),
            ..ShadowsEncoded::default()
        };
        // The first of the cache's pages that is wanted and missing, one a
        // frame: a page is quickly made, but video memory comes in blocks,
        // and all of them at once took 9 ms to get on an RTX 3080. Until a
        // layer's page is there it draws all its casters.
        let missing = (self.shadows.layers.iter())
            .filter(|layer| time.stale(layer).any() && time.cached(layer))
            .map(|layer| layer.tile.page)
            .find(|&page| self.shadows.cache_page(page).is_none());
        if let Some(page) = missing {
            let layout = &self.layouts.shadow_restore_layout;
            self.shadows.add_cache_page(&self.gpu.device, layout, page);
        }
        // The frame's first pass and last pass carry the shadows timer's
        // stamps.
        let rendered: Vec<usize> = (0..self.shadows.layers.len())
            .filter(|&index| time.stale(&self.shadows.layers[index]).any())
            .collect();
        for &index in &rendered {
            let layer = &self.shadows.layers[index];
            if layer.is_cascade() && self.shadows.sun_tint_page(layer.tile.page).is_some() {
                for batch in &layer.tinted.batches {
                    let features = self.tables.parts.state[batch.part as usize].class.features;
                    drawn.pipelines_created +=
                        self.layouts
                            .prepare_tint_caster(&self.gpu.device, features, batch.pass);
                }
            }
        }
        let last = rendered.last().copied();
        let mut begun = false;
        let mut cached = Vec::new();
        for index in rendered {
            let layer = &self.shadows.layers[index];
            drawn.layers += 1;
            let tile = layer.tile;
            let faces = if layer.is_sky() {
                CastFaces::Back
            } else {
                CastFaces::Both
            };
            let layer_index = index as u32;
            let cache = (self.shadows.cache_page(tile.page)).filter(|_| time.cached(layer));
            let stale = time.stale(layer);
            // One pass into a tile of the atlas or of the static cache.
            let timer = if backdrop {
                self.backdrop_shadow_timer.as_ref()
            } else {
                self.shadow_timer.as_ref()
            };
            let mut stamps = |end: bool| {
                let begin = !std::mem::replace(&mut begun, true);
                timer.and_then(|timer| timer.render_writes_between(begin, end))
            };
            let list_into =
                |pass: &mut wgpu::RenderPass<'_>, batches: &[batch::Batch], slot: u32, faces| {
                    pass.set_bind_group(0, &self.caster_bind_group, &[]);
                    pass.set_bind_group(
                        2,
                        &self.shadows.layer_bind_group,
                        &[ShadowMaps::layer_offset(slot)],
                    );
                    self.draw_casters(pass, batches, |pass, features, closed| {
                        let faces = if faces == CastFaces::Both && closed {
                            CastFaces::Toward
                        } else {
                            faces
                        };
                        self.layouts.shadow.get(pass, features, faces)
                    })
                };
            // Of the lists `casters`, all that writes its depth goes first
            // (`batch::depth_writers`): drawn after what does not, some
            // 4x4 blocks of a tile keep the depth of a volume's box and not
            // of its cells (RADV on a Radeon 8060S). Then what stands right
            // by a lamp, at the map's nearest depth. Where only an area is
            // drawn, those that shade there.
            let casters_into =
                |pass: &mut wgpu::RenderPass<'_>, casters: &[&batch::Casters], stale: Stale| {
                    let parts = &self.tables.parts;
                    let within = |list, view| {
                        let batches = list_within(parts, list, view, tile.size, stale);
                        (batch::depth_writers(parts, &batches), batches)
                    };
                    let lists: Vec<_> = (casters.iter())
                        .map(|casters| {
                            let near = within(&casters.near, layer.near_view());
                            (near, within(&casters.own, Some(layer.view_proj)))
                        })
                        .collect();
                    let mut encoded = Encoded::default();
                    let mut instances = 0;
                    for writers in [true, false] {
                        let of = |(first, batches): &'_ (usize, Cow<'_, [batch::Batch]>)| {
                            if writers {
                                0..*first
                            } else {
                                *first..batches.len()
                            }
                        };
                        for (near, own) in &lists {
                            let near = &near.1[of(near)];
                            let own = &own.1[of(own)];
                            if !near.is_empty() {
                                let (x, y) = (tile.x as f32, tile.y as f32);
                                let size = tile.size as f32;
                                pass.set_viewport(x, y, size, size, depth::NEAR, depth::NEAR);
                                let slot = self.shadows.near_slot(layer_index);
                                encoded += list_into(pass, near, slot, CastFaces::Toward);
                                pass.set_viewport(x, y, size, size, 0.0, 1.0);
                            }
                            if !own.is_empty() {
                                encoded += list_into(pass, own, layer_index, faces);
                            }
                            let batches = near.iter().chain(own);
                            instances += batches.map(|batch| batch.instances).sum::<u32>();
                        }
                    }
                    (encoded, instances)
                };
            // Every world layer that sees any takes the selected scatter
            // copies that cast there; they follow the camera, so into a
            // square's static cache alone.
            let selected_into = |pass: &mut wgpu::RenderPass<'_>| {
                let map = (self.scatter_select.cast_map(index))
                    .filter(|_| time.selected && layer.takes_copies());
                if map.is_none() {
                    return Encoded::default();
                }
                pass.set_bind_group(0, &self.cast_copies_bind_group, &[]);
                pass.set_bind_group(
                    2,
                    &self.shadows.layer_bind_group,
                    &[ShadowMaps::layer_offset(layer_index)],
                );
                self.draw_selected(pass, map, ViewLayer::World, |pass, features, closed| {
                    let faces = if faces == CastFaces::Both && closed {
                        CastFaces::Toward
                    } else {
                        faces
                    };
                    Some(self.layouts.shadow.get(pass, features, faces))
                })
            };
            // Then the sprites and rigs that cast, and the splat instances,
            // with the same bindings.
            let splats = !backdrop && self.splats.casts_into(index);
            let sprites_into = |pass: &mut wgpu::RenderPass<'_>| {
                if layer.sprites.is_empty() && !splats {
                    return 0;
                }
                pass.set_bind_group(0, &self.caster_bind_group, &[]);
                pass.set_bind_group(
                    2,
                    &self.shadows.layer_bind_group,
                    &[ShadowMaps::layer_offset(layer_index)],
                );
                let mut draws = self.effects.draw_casters(pass, &layer.sprites);
                if splats {
                    draws +=
                        self.splats
                            .draw_casters(pass, index, self.builtins.get(&Builtin::Sphere));
                }
                draws
            };
            let ends_frame = last == Some(index);
            let tint_view = layer
                .is_cascade()
                .then(|| self.shadows.sun_tint_page(tile.page))
                .flatten();
            let depth_ends = ends_frame && tint_view.is_none();
            let keeps_copies = layer.keeps_copies(time.selected_timed);
            let tile_view = self.shadows.page_view(tile.page);
            if let Some(cache) = cache {
                let recast = layer.recast();
                if recast.any() {
                    // The static casters alone, into the layer's cache tile.
                    let mut pass = tile_pass(encoder, &cache.view, tile, recast, stamps(false));
                    self.clear_tile(&mut pass, tile, recast);
                    drawn += casters_into(&mut pass, &[&layer.casters], recast);
                    if keeps_copies {
                        drawn.encoded += selected_into(&mut pass);
                    }
                    cached.push(index);
                }
                // The tile: the static depth restored, the dynamic casters
                // over it.
                if splats {
                    self.splats.project_casters(encoder, index);
                }
                let mut pass = tile_pass(encoder, tile_view, tile, stale, stamps(depth_ends));
                pass.set_pipeline(&self.layouts.shadow_restore);
                pass.set_bind_group(0, &cache.bind_group, &[]);
                pass.draw(0..3, 0..1);
                drawn += casters_into(&mut pass, &[&layer.dynamic], stale);
                if !keeps_copies {
                    drawn.encoded += selected_into(&mut pass);
                }
                drawn.casters += sprites_into(&mut pass);
            } else {
                if splats {
                    self.splats.project_casters(encoder, index);
                }
                let mut pass = tile_pass(encoder, tile_view, tile, stale, stamps(depth_ends));
                self.clear_tile(&mut pass, tile, stale);
                drawn += casters_into(&mut pass, &[&layer.casters, &layer.dynamic], stale);
                drawn.encoded += selected_into(&mut pass);
                drawn.casters += sprites_into(&mut pass);
            }
            if let Some(tint_view) = tint_view {
                let mut pass = tint_tile_pass(
                    encoder,
                    tint_view,
                    tile_view,
                    tile,
                    stale,
                    stamps(ends_frame),
                );
                if !tile.is_page() || stale != Stale::Whole {
                    pass.set_pipeline(&self.layouts.tint_clear);
                    pass.draw(0..3, 0..1);
                }
                let tinted_batches = list_within(
                    &self.tables.parts,
                    &layer.tinted,
                    Some(layer.view_proj),
                    tile.size,
                    stale,
                );
                if !tinted_batches.is_empty() {
                    pass.set_bind_group(0, &self.caster_bind_group, &[]);
                    pass.set_bind_group(
                        2,
                        &self.shadows.layer_bind_group,
                        &[ShadowMaps::layer_offset(layer_index)],
                    );
                    drawn.encoded +=
                        self.draw_tinted_casters(&mut pass, &tinted_batches, |pass, features| {
                            self.layouts.shadow_tint.get(pass, features)
                        });
                    drawn.casters += tinted_batches
                        .iter()
                        .map(|batch| batch.instances)
                        .sum::<u32>();
                }
            }
        }
        for (index, layer) in self.shadows.layers.iter_mut().enumerate() {
            if layer.is_backdrop() != backdrop {
                continue;
            }
            if layer.readers.is_empty() {
                // Time moved on past what it holds.
                let sways = time.selected_timed && layer.follows_copies();
                if time.retimed && (layer.timed || sways) {
                    layer.stale = Stale::Whole;
                }
                continue;
            }
            layer.stale = Stale::No;
            layer.drawn_view = layer.view_proj;
            if cached.contains(&index) {
                layer.cached = Some(layer.held());
                layer.recast = Stale::No;
            }
        }
        if drawn.layers > 0 {
            let timer = if backdrop {
                &mut self.backdrop_shadow_timer
            } else {
                &mut self.shadow_timer
            };
            if let Some(timer) = timer {
                timer.resolve(encoder);
            }
        }
        self.shadows_rendered.0 += drawn.layers;
        self.shadows_rendered.1 += drawn.casters;
        drawn
    }

    /// Clear what of a shadow tile is `drawn` again, unless its pass did.
    fn clear_tile(&self, pass: &mut wgpu::RenderPass<'_>, tile: shadows::Tile, drawn: Stale) {
        if !tile.is_page() || drawn != Stale::Whole {
            pass.set_pipeline(&self.layouts.shadow_clear);
            pass.draw(0..3, 0..1);
        }
    }

    /// A listed part, its mesh, what its material binds and the features
    /// it draws with. A listed part is live, and holds what it draws, or an
    /// animated one's asset or instance does while it draws.
    fn drawn_part(&self, part: PartId) -> (&Part, Paint<'_>, Features) {
        let meta = self.tables.parts.meta[part as usize]
            .as_ref()
            .expect("a listed part is live");
        let material = match &meta.material {
            MaterialRef::Retained(_, row) | MaterialRef::Cells(_, row) => Paint::Row(row),
            MaterialRef::Unlit => Paint::Of(&self.unlit_material),
            MaterialRef::LitFallback => Paint::Of(&self.lit_fallback_material),
            MaterialRef::Volume(_) => Paint::Of(self.volumes.bind_group()),
        };
        let features = self.tables.parts.state[part as usize].class.features;
        (meta, material, features)
    }

    /// The mesh a drawn part draws.
    fn drawn_mesh<'a>(&'a self, part: &'a Part) -> &'a GpuMesh {
        self.part_mesh(part)
            .expect("a part's mesh is defined while it draws")
    }

    /// Draw the scatter selection from the camera's lists or those of a
    /// `shadow` map (`ScatterSelect::cast_map`). A run of draws sharing pass,
    /// features, material and a buffer of the mesh arena
    /// (`SelectedDraw::run`), their arguments side by side, is one multi-draw.
    /// What `pipeline` gives no pipeline is not drawn.
    fn draw_selected<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        shadow: Option<u32>,
        layer: ViewLayer,
        pipeline: impl Fn(batch::Pass, Features, bool) -> Option<&'a wgpu::RenderPipeline>,
    ) -> Encoded {
        let selection = self.selection(layer);
        let draws = &selection.draws;
        let mut current: Option<(batch::Pass, Features, bool)> = None;
        let mut buffers_bound: Option<crate::arena::Buffers> = None;
        let mut encoded = Encoded::default();
        let mut index = 0;
        while index < draws.len() {
            let selected = &draws[index];
            // Its arguments, if it draws.
            let slot = |draw: &crate::scatter_select::SelectedDraw| match shadow {
                Some(map) => selection.cast_slot(map, draw),
                None => draw.shows.then_some(draw.camera),
            };
            let Some(first) = slot(selected) else {
                index += 1;
                continue;
            };
            let mut end = index + 1;
            while selected.place.is_some()
                && end < draws.len()
                && draws[end].run == selected.run
                && slot(&draws[end]) == Some(first + (end - index) as u32)
            {
                end += 1;
            }
            let state = &self.tables.parts.state[selected.part as usize];
            let (part, material, features) = self.drawn_part(selected.part);
            let draw_pass = batch::Pass::of(state.class, state.mirrored);
            let features = features | Features::SCATTER_SELECTED;
            let closed = state.class.closed_caster;
            if current != Some((draw_pass, features, closed)) {
                let Some(pipeline) = pipeline(draw_pass, features, closed) else {
                    index = end;
                    continue;
                };
                pass.set_pipeline(pipeline);
                current = Some((draw_pass, features, closed));
                encoded.pipeline_binds += 1;
            }
            material.bind(pass);
            if let Some(place) = selected.place {
                if buffers_bound != Some(place.buffers()) {
                    self.drawn_mesh(part)
                        .bind_shared(pass, self.cube_pages.indices());
                }
            } else {
                let mesh = self.drawn_mesh(part);
                mesh.bind_streams(pass);
                pass.set_index_buffer(mesh.indices.slice(), wgpu::IndexFormat::Uint32);
            }
            buffers_bound = selected.place.map(|place| place.buffers());
            let offset = crate::scatter_select::ScatterSelect::args_offset(first);
            let count = (end - index) as u32;
            let args = selection.args(shadow.is_some());
            if count > 1 {
                pass.multi_draw_indexed_indirect(args, offset, count);
            } else {
                pass.draw_indexed_indirect(args, offset);
            }
            encoded.draws += 1;
            encoded.draw_calls += 1;
            index = end;
        }
        encoded
    }

    /// Draw the patches of the marked ground the view last listed
    /// (`ground_marks.rs`). What `pipeline` gives no pipeline is not drawn.
    fn draw_ground_patches<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: impl Fn(batch::Pass, Features) -> Option<&'a wgpu::RenderPipeline>,
    ) -> Encoded {
        let mut encoded = Encoded::default();
        let Some(grids) = self.ground_marks.grids() else {
            return encoded;
        };
        let mut last = None;
        for draw in self.ground_marks.draws() {
            if last != Some(draw.part) {
                last = None;
                let (_, material, _) = self.drawn_part(draw.part);
                let (draw_pass, features) =
                    (self.ground_marks).patch_pass(&self.tables.parts, draw.part);
                let Some(pipeline) = pipeline(draw_pass, features) else {
                    continue;
                };
                pass.set_pipeline(pipeline);
                material.bind(pass);
                pass.set_index_buffer(grids.slice(..), wgpu::IndexFormat::Uint32);
                encoded.pipeline_binds += 1;
                last = Some(draw.part);
            }
            let (first, end) = draw.indices;
            pass.draw_indexed(first..end, 0, draw.first..draw.first + draw.count);
            encoded.draws += 1;
            encoded.draw_calls += 1;
        }
        encoded
    }

    /// `draw_ground_patches` in a pass that shades them.
    fn draw_lit_patches<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: impl Fn(batch::Pass, Features) -> Option<&'a wgpu::RenderPipeline>,
    ) -> Encoded {
        let mut marks = ReadsMarks::None;
        if self.ground_marks.grids().is_some() {
            self.bind_marks(pass, &mut marks, ReadsMarks::Opaque);
        }
        let encoded = self.draw_ground_patches(pass, pipeline);
        self.bind_marks(pass, &mut marks, ReadsMarks::None);
        encoded
    }

    /// Bind the frame, and the decals or the fog, for a pipeline that reads
    /// the marks in the ground as `reads`, when the pass has another's
    /// (`bound`).
    fn bind_marks(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        bound: &mut ReadsMarks,
        reads: ReadsMarks,
    ) {
        if *bound == reads {
            return;
        }
        let frame = match reads {
            ReadsMarks::None => &self.frame_bind_group,
            ReadsMarks::Opaque | ReadsMarks::Blended => &self.marks_bind_group,
        };
        pass.set_bind_group(0, frame, &[]);
        if reads == ReadsMarks::Blended {
            pass.set_bind_group(3, &self.ground_fog_bind_group, &[]);
        } else if *bound == ReadsMarks::Blended {
            // Only what blends follows it in a pass, and lays none.
            pass.set_bind_group(3, self.decals.bind_group(false), &[]);
        }
        *bound = reads;
    }

    /// Encode a draw list's batches with the pipeline each pass and material
    /// feature set selects.
    fn draw_batches<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
    ) -> Encoded {
        self.draw_list(pass, batches, Drawing::Lit, pipeline, |_, _| {})
    }

    /// `draw_batches` for a view's depth-only pass (the pre-pass, occluders),
    /// whose caster shaders read no material for parts with no caster
    /// features: those keep whatever material is bound.
    fn draw_depth<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
    ) -> Encoded {
        self.draw_list(pass, batches, Drawing::Depth, pipeline, |_, _| {})
    }

    /// `draw_depth` for a shadow map.
    fn draw_casters<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        pipeline: impl Fn(batch::Pass, Features, bool) -> &'a wgpu::RenderPipeline,
    ) -> Encoded {
        self.draw_list_casters(pass, batches, Drawing::Casters, pipeline, |_, _| {})
    }

    /// `draw_casters` for a cascade sun-tint pass, which always binds each
    /// batch's material.
    fn draw_tinted_casters<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
    ) -> Encoded {
        self.draw_list(pass, batches, Drawing::TintedCasters, pipeline, |_, _| {})
    }

    /// `draw_batches`, with `bind` called after each pipeline change to
    /// bind what that feature set's pipeline layout takes, from what
    /// `bound` says is bound and leaving it as bound after.
    fn draw_batches_bound<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features),
        bound: &mut Bound<'a>,
    ) -> Encoded {
        self.draw_list_from(
            pass,
            batches,
            Drawing::Lit,
            |pass, features, _| pipeline(pass, features),
            bind,
            bound,
        )
    }

    /// Draw batches, binding only what changes between them: a batch whose
    /// mesh is in the mesh arena (`arena.rs`) draws from the arena's buffer
    /// at its place there, so a run of one pipeline and material binds
    /// nothing between its batches, whatever their meshes, and draws as one
    /// multi-draw over arguments the list writes (`draw_args.rs`). Opaque
    /// lists order batches by material within a pipeline (`batch.rs`).
    fn draw_list<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        drawing: Drawing,
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features),
    ) -> Encoded {
        self.draw_list_from(
            pass,
            batches,
            drawing,
            |pass, features, _| pipeline(pass, features),
            bind,
            &mut Bound::default(),
        )
    }

    fn draw_list_casters<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        drawing: Drawing,
        pipeline: impl Fn(batch::Pass, Features, bool) -> &'a wgpu::RenderPipeline,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features),
    ) -> Encoded {
        self.draw_list_from(
            pass,
            batches,
            drawing,
            pipeline,
            bind,
            &mut Bound::default(),
        )
    }

    /// `draw_list` from what `bound` says the pass has bound, leaving it
    /// as the list left the pass.
    fn draw_list_from<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        drawing: Drawing,
        pipeline: impl Fn(batch::Pass, Features, bool) -> &'a wgpu::RenderPipeline,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features),
        bound: &mut Bound<'a>,
    ) -> Encoded {
        let depth_only = drawing != Drawing::Lit;
        // The most arguments it draws with.
        let most = batches.len() + self.ground_marks.cut_runs();
        let Bound {
            pipeline: mut current,
            material: mut material_bound,
            buffers: mut buffers_bound,
        } = *bound;
        let mut encoded = Encoded::default();
        let mut marks = ReadsMarks::None;
        let mut runs = Runs::default();
        // The last batch's kind and its pipeline: most of a level's chunks are
        // of one kind, and a pipeline is looked up by hash.
        let mut kind: Option<((batch::Pass, Features, bool), &wgpu::RenderPipeline)> = None;
        for draw in batches {
            let (part, material, features) = self.drawn_part(draw.part);
            let state = &self.tables.parts.state[draw.part as usize];
            let closed = drawing == Drawing::Casters && state.class.closed_caster;
            let selected = match kind {
                Some((last, selected)) if last == (draw.pass, features, closed) => selected,
                _ => pipeline(draw.pass, features, closed),
            };
            kind = Some(((draw.pass, features, closed), selected));
            if current.is_none_or(|current| current != selected) {
                runs.end(self, pass, most, &mut encoded);
                pass.set_pipeline(selected);
                current = Some(selected);
                if !depth_only {
                    self.bind_marks(pass, &mut marks, reads_marks(draw.pass, features));
                }
                bind(pass, features);
                material_bound = None;
                encoded.pipeline_binds += 1;
            }
            let reads_material = match drawing {
                Drawing::Lit | Drawing::TintedCasters => true,
                Drawing::Depth => features.caster_reads_material(),
                Drawing::Casters => features.map_caster().caster_reads_material(),
            };
            if material_bound.is_none_or(|bound| reads_material && bound != material) {
                runs.end(self, pass, most, &mut encoded);
                material.bind(pass);
                material_bound = Some(material);
            }
            encoded.draws += 1;
            // What the patches of its marked ground leave of it
            // (`ground_marks/meshes.rs`).
            let cut =
                (state.cut && drawing != Drawing::Casters && drawing != Drawing::TintedCasters)
                    .then(|| self.ground_marks.cut(draw.part))
                    .flatten();
            let whole = part.first_index..part.first_index + part.index_count;
            let ranges = cut.unwrap_or(std::slice::from_ref(&whole));
            if let Some(place) = state.place {
                if buffers_bound != Some(place.buffers()) {
                    runs.end(self, pass, most, &mut encoded);
                    self.drawn_mesh(part)
                        .bind_shared(pass, self.cube_pages.indices());
                    buffers_bound = Some(place.buffers());
                }
                for range in ranges {
                    runs.add(wgpu::util::DrawIndexedIndirectArgs {
                        index_count: range.len() as u32,
                        instance_count: draw.instances,
                        first_index: place.first_index + range.start,
                        base_vertex: place.base_vertex as i32,
                        first_instance: draw.first_instance,
                    });
                    if self.draw_args.is_none() {
                        runs.end(self, pass, most, &mut encoded);
                    }
                }
                continue;
            }
            runs.end(self, pass, most, &mut encoded);
            let mesh = self.drawn_mesh(part);
            // A wireframe part draws its triangles' edges: two edge indices
            // per triangle index.
            let (indices, scale) = if part.wireframe {
                let edges = mesh.edges.get().expect("a wireframe part's edges");
                (edges.slice(..), 2)
            } else {
                (mesh.indices.slice(), 1)
            };
            mesh.bind_streams(pass);
            pass.set_index_buffer(indices, wgpu::IndexFormat::Uint32);
            buffers_bound = None;
            for range in ranges {
                pass.draw_indexed(
                    range.start * scale..range.end * scale,
                    0,
                    draw.first_instance..draw.first_instance + draw.instances,
                );
            }
            encoded.draw_calls += ranges.len() as u32;
        }
        runs.end(self, pass, most, &mut encoded);
        runs.write(self);
        if marks != ReadsMarks::None {
            self.bind_marks(pass, &mut marks, ReadsMarks::None);
            // The next list binds them again with its pipeline.
            current = None;
        }
        *bound = Bound {
            pipeline: current,
            material: material_bound,
            buffers: buffers_bound,
        };
        encoded
    }

    /// Blended parts, blended sprites and splat runs in one order (`order`,
    /// [`Self::blended_order`]). A blended surface writes no depth, so
    /// drawing any family as a block would let whatever draws second cover
    /// the others. Parts that follow each other keep the pipeline and
    /// material bound between them: a heightfield's water draws a part per
    /// tile with one of each.
    #[allow(clippy::too_many_arguments, reason = "one blended pass")]
    fn draw_blended<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        parts: &[batch::Batch],
        effects: &EffectsPass,
        order: &[Blended],
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline + Copy,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features) + Copy,
    ) -> Encoded {
        let mut encoded = Encoded::default();
        let mut bound = Bound::default();
        for item in order {
            match *item {
                Blended::Part(part) => {
                    encoded += self.draw_batches_bound(
                        pass,
                        &parts[part..part + 1],
                        pipeline,
                        bind,
                        &mut bound,
                    );
                }
                Blended::Sprite(sprite) => {
                    self.effects
                        .draw_blended_sprite(pass, format, effects, sprite);
                    bound = Bound::default();
                }
                Blended::Splats(run) => {
                    self.splats.draw_composite(pass, format, run);
                    encoded.draws += 1;
                    bound = Bound::default();
                }
            }
        }
        encoded
    }

    /// The blended draws' order: render order (parts and splat instances
    /// are 0), then back to front, each part by its bounds' centre, each
    /// sprite by its origin and each splat instance by its bounds' centre.
    /// Splat instances that follow each other are one run, drawn into one
    /// layer; an instance a run has no room for draws nothing.
    fn blended_order(
        &self,
        parts: &[batch::Batch],
        effects: &EffectsPass,
        eye: Vec3,
        splats: &[crate::splats::SplatInstance],
    ) -> BlendedOrder {
        let part_depth = |batch: &batch::Batch| {
            let bounds = &self.tables.parts.state[batch.part as usize].world_bounds;
            ((bounds.min + bounds.max) * 0.5).distance_squared(eye)
        };
        // Farther first within a render order; a lower order first.
        let before = |a: (i32, f32), b: (i32, f32)| a.0 < b.0 || (a.0 == b.0 && a.1 >= b.1);
        let splat_gaussians = |instance: &crate::splats::SplatInstance| -> u32 {
            instance
                .sets
                .iter()
                .filter_map(|draw| crate::animated::splat_set(&self.tables, draw.set))
                .map(|set| set.count)
                .sum()
        };
        let mut order = Vec::with_capacity(parts.len() + splats.len());
        let mut runs: Vec<Vec<usize>> = Vec::new();
        let mut run_gaussians = 0u32;
        let mut run_gridded = false;
        let mut run_light: Option<(f32, f32)> = None;
        let mut run_cards: Option<u32> = None;
        let mut run_opacity = 1.0f32;
        let mut refused = 0u32;
        // A run's room: its sort's, and its projected records' within the
        // device's storage binding.
        let binding = self.gpu.storage_binding_bytes();
        let room =
            |cards: bool| crate::splats::run_room(binding, crate::splats::projected_bytes(cards));
        let (mut part, mut sprite, mut splat) = (0, 0, 0);
        loop {
            let part_key = parts.get(part).map(|batch| (0, part_depth(batch)));
            let sprite_key = effects.blended_key(sprite);
            let splat_key = splats.get(splat).map(|instance| (0, instance.depth));
            let next = [
                part_key.map(|key| (key, 0)),
                splat_key.map(|key| (key, 1)),
                sprite_key.map(|key| (key, 2)),
            ]
            .into_iter()
            .flatten()
            .reduce(|best, candidate| {
                if before(best.0, candidate.0) {
                    best
                } else {
                    candidate
                }
            });
            match next.map(|(_, family)| family) {
                None => break,
                Some(0) => {
                    order.push(Blended::Part(part));
                    part += 1;
                }
                Some(1) => {
                    let gaussians = splat_gaussians(&splats[splat]);
                    // An instance on a pixel grid draws in a run of its own:
                    // its composite averages its layer by blocks. Lit and
                    // unlit instances, and lit ones of different floors,
                    // draw in runs apart: a run's composite is lit or not.
                    // So do see-through instances of different opacities: a
                    // run's layer is composited at one. Cards draw in runs
                    // of their asset's instances, which share its atlas,
                    // apart from Gaussians.
                    let gridded = splats[splat].grid.is_some();
                    let light = splats[splat].light;
                    let cards = splats[splat].cards;
                    let opacity = splats[splat].opacity;
                    let continues = matches!(order.last(), Some(Blended::Splats(_)))
                        && !run_gridded
                        && !gridded
                        && run_light == light
                        && run_cards == cards
                        && run_opacity == opacity;
                    let room = room(cards.is_some());
                    if continues && run_gaussians.saturating_add(gaussians) <= room {
                        run_gaussians += gaussians;
                        runs.last_mut().expect("a run continues").push(splat);
                    } else if gaussians <= room {
                        // A new run: none to continue, or no room in it.
                        run_gaussians = gaussians;
                        order.push(Blended::Splats(runs.len()));
                        runs.push(vec![splat]);
                        (run_gridded, run_light, run_cards, run_opacity) =
                            (gridded, light, cards, opacity);
                    } else {
                        // Refused: the run it would have joined stays as it
                        // was for the next instance.
                        refused += 1;
                    }
                    splat += 1;
                }
                Some(_) => {
                    order.push(Blended::Sprite(sprite));
                    sprite += 1;
                }
            }
        }
        BlendedOrder {
            order,
            runs,
            refused,
        }
    }

    /// Bind each moon's texture, or white, with the filter it was opened
    /// with: at a moon's change and a texture's.
    pub(crate) fn rebuild_moons(&mut self) {
        for (slot, moon) in self.tables.environment.moons.iter().enumerate() {
            self.moon_bind_groups[slot] = moon.as_ref().map(|moon| {
                let texture = moon
                    .texture
                    .as_ref()
                    .and_then(|texture| self.tables.textures.get(texture))
                    .unwrap_or(&self.white);
                self.gpu
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("render-wgpu moon"),
                        layout: &self.layouts.moon,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 10,
                                resource: wgpu::BindingResource::TextureView(&texture.view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 11,
                                resource: wgpu::BindingResource::Sampler(&texture.sampler),
                            },
                        ],
                    })
            });
        }
    }

    /// The sky's bind group, for the panorama or, under the clouds alone,
    /// for white panoramas tinted the clear colour (`sky.wgsl` `sky_behind`).
    fn rebuild_sky(&mut self) {
        self.sky_bind_group = None;
        self.sky_panorama = false;
        let clouds = drawn_clouds(&self.tables.environment);
        let panorama = match &self.tables.environment.background {
            SceneBackground::Sky(sky) => self
                .tables
                .textures
                .get(&sky.texture)
                .map(|first| (sky, first)),
            _ => None,
        };
        let (first, second, amount, behind) = match panorama {
            Some((sky, first)) => {
                let (second, amount) = match &sky.blend {
                    Some(blend) => match self.tables.textures.get(&blend.texture) {
                        Some(second) => (second, blend.amount),
                        None => (first, 0.0),
                    },
                    None => (first, 0.0),
                };
                (first, second, amount, [1.0; 3])
            }
            None if clouds.is_some() => {
                let [r, g, b, _] = self.environment_clear();
                (&self.white, &self.white, 0.0, [r, g, b])
            }
            None => return,
        };
        let panorama = panorama.is_some();
        // The blend amount, then the cloud layer's coverage, altitude and
        // size, drift, cells and shades, tint and the volumetric clouds'
        // detail erosion, and what the panoramas are tinted (`sky.wgsl`
        // SkyUniform).
        let mut values = [0.0f32; 20];
        values[0] = amount;
        if let Some(clouds) = clouds {
            values[4..7].copy_from_slice(&[clouds.coverage, clouds.altitude, clouds.scale]);
            values[8..12].copy_from_slice(&[
                clouds.drift[0],
                clouds.drift[1],
                clouds.pixel_metres,
                clouds.shade_steps as f32,
            ]);
            values[12..15].copy_from_slice(&clouds.color);
            values[15] = clouds.detail_erosion;
        }
        values[16..19].copy_from_slice(&behind);
        let uniform: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let buffer = crate::gpu::buffer_init(
            &self.gpu.device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("render-wgpu sky"),
                contents: &uniform,
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        self.sky_bind_group = Some(
            self.gpu
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu sky"),
                    layout: &self.layouts.sky,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&first.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&second.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&first.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&second.sampler),
                        },
                    ],
                }),
        );
        self.sky_panorama = panorama;
    }

    /// What the sky's light is built from: the sky panorama (or the two it
    /// blends), or the background colour.
    pub(crate) fn sky_source(&self) -> crate::sky_light::SkySource {
        use crate::sky_light::SkySource;
        match &self.tables.environment.background {
            SceneBackground::Sky(sky) => {
                let (second, amount) = sky.blend.as_ref().map_or_else(
                    || (sky.texture.clone(), 0.0),
                    |blend| (blend.texture.clone(), blend.amount),
                );
                SkySource::Panorama {
                    first: sky.texture.clone(),
                    second,
                    amount,
                }
            }
            _ => {
                let [r, g, b, _] = self.environment_clear();
                SkySource::Color([r, g, b])
            }
        }
    }

    /// The linear colour a world pass clears to: the retained background
    /// colour, or the Engine default behind a sky or with nothing selected.
    pub(crate) fn environment_clear(&self) -> [f32; 4] {
        match &self.tables.environment.background {
            SceneBackground::Color(color) => *color,
            _ => {
                let rgb = DEFAULT_CLEAR_SRGB.map(srgb_to_linear);
                [rgb[0], rgb[1], rgb[2], 1.0]
            }
        }
    }

    /// How far the volumetric fog a world view draws reaches, when it draws
    /// some.
    pub(crate) fn volumetric_fog_reach(&self) -> Option<f32> {
        self.volumetric_fog
            .would_draw(
                self.options.settings.volumetric_fog,
                &crate::volumetric_fog::FogScene::of(&self.tables.environment),
            )
            .then_some(self.tables.environment.volumetric_fog.distance)
    }

    /// The backdrop camera for a world view (`SetBackdrop`): the view's
    /// rotation and field of view at the link's place for its eye, its
    /// depth range fitted around what the backdrop shows, and the pass's
    /// `Frame.backdrop` row. None without a link, for an orthographic view,
    /// or with nothing shown in the backdrop.
    pub(crate) fn backdrop_camera(
        &self,
        world: &CameraMatrices,
        camera_id: Option<&str>,
    ) -> Option<BackdropCamera> {
        let link = *camera_id
            .and_then(|id| self.tables.environment.backdrops.get(&Some(id.to_owned())))
            .or_else(|| self.tables.environment.backdrops.get(&None))?;
        // Perspective only: an orthographic view has no eye to scale about.
        if world.projection.w_axis.w != 0.0 {
            return None;
        }
        let eye = Vec3::from_array(
            link.eye([world.eye.x, world.eye.y, world.eye.z].map(f64::from))
                .map(|value| value as f32),
        );
        // The world view's rotation, which holds no position, about the
        // backdrop's eye.
        let view =
            Mat4::from_mat3(glam::Mat3::from_mat4(world.view)) * Mat4::from_translation(-eye);
        // What the backdrop shows, its parts' and splats' bounds and its
        // sprites' and particles' places, by view depth: a box's nearest and
        // farthest depths lie at its corners.
        let mut extent: Option<(f32, f32)> = None;
        let mut bounds = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let mut reach = |min: Vec3, max: Vec3| {
            bounds = (bounds.0.min(min), bounds.1.max(max));
            for corner in 0..8 {
                let point = Vec3::select(
                    glam::BVec3::new(corner & 1 != 0, corner & 2 != 0, corner & 4 != 0),
                    max,
                    min,
                );
                let depth = -view.transform_point3(point).z;
                extent = Some(extent.map_or((depth, depth), |(near, far)| {
                    (near.min(depth), far.max(depth))
                }));
            }
        };
        let parts = &self.tables.parts;
        for (id, state) in parts.state.iter().enumerate() {
            if state.shown && ViewLayer::of(state.layer) == ViewLayer::Backdrop {
                let bounds = parts.cull_bounds(id as PartId);
                reach(bounds.min, bounds.max);
            }
        }
        for handle in &self.tables.sprites {
            let Some(node) = self.tables.nodes.get(handle) else {
                continue;
            };
            if let (NodeKind::PartsRig(rig), true, ViewLayer::Backdrop) = (
                &node.kind,
                node.world_visible,
                ViewLayer::of(node.world_layer),
            ) {
                let scale = node.world.x_axis.length().max(node.world.y_axis.length());
                let radius = Vec3::splat(rig.reach() * rig.descriptor.scale * scale);
                let center = node.world.w_axis.truncate();
                reach(center - radius, center + radius);
            }
            if let (NodeKind::Sprite(resolved), true, ViewLayer::Backdrop) = (
                &node.kind,
                node.world_visible,
                ViewLayer::of(node.world_layer),
            ) {
                let scale = node.world.x_axis.length().max(node.world.y_axis.length());
                let (center, radius) = match &resolved.batch {
                    Some(rows) => (node.world.transform_point3(rows.center), rows.radius),
                    None => {
                        let [width, height] = resolved.descriptor.size;
                        (node.world.w_axis.truncate(), width.max(height))
                    }
                };
                let radius = Vec3::splat(radius * scale);
                reach(center - radius, center + radius);
            }
        }
        for figure in self.backdrop_splats() {
            let bounds = self.splat_bounds(figure);
            if !bounds.is_empty() {
                reach(bounds.min, bounds.max);
            }
        }
        // Backdrop particles, anywhere they may have come from where they
        // were born.
        for particles in self.particles.drawables() {
            if particles.descriptor.backdrop {
                reach(particles.low, particles.high);
            }
        }
        let (nearest, farthest) = extent?;
        if farthest <= 0.0 {
            // All of it behind the eye.
            return None;
        }
        let far = farthest * BACKDROP_DEPTH_MARGIN;
        let near = (nearest / BACKDROP_DEPTH_MARGIN).max(far * BACKDROP_NEAR_SHARE);
        let projection = depth::with_planes(world.projection, near, far);
        let scale = link.scale as f32;
        let offset = world.eye - eye * scale;
        Some(BackdropCamera {
            camera: CameraMatrices {
                view_proj: projection * view,
                view,
                projection,
                eye,
            },
            link: [offset.x, offset.y, offset.z, scale],
            extent: (bounds.1 - bounds.0).length(),
        })
    }

    /// Whether a perspective view by `camera_id` has a backdrop link and
    /// something is shown in the backdrop, wherever the view looks (a
    /// backdrop wholly behind it still stands around its eye).
    fn backdrop_shown(&self, world: &CameraMatrices, camera_id: Option<&str>) -> bool {
        let linked = camera_id.is_some_and(|id| {
            self.tables
                .environment
                .backdrops
                .contains_key(&Some(id.to_owned()))
        }) || self.tables.environment.backdrops.contains_key(&None);
        if !linked || world.projection.w_axis.w != 0.0 {
            return false;
        }
        let parts = &self.tables.parts;
        let part = (parts.state.iter())
            .any(|state| state.shown && ViewLayer::of(state.layer) == ViewLayer::Backdrop);
        let sprite = || {
            self.tables.sprites.iter().any(|handle| {
                self.tables.nodes.get(handle).is_some_and(|node| {
                    matches!(node.kind, NodeKind::Sprite(_) | NodeKind::PartsRig(_))
                        && node.world_visible
                        && ViewLayer::of(node.world_layer) == ViewLayer::Backdrop
                })
            })
        };
        let splats = || self.backdrop_splats().next().is_some();
        part || sprite() || splats() || self.particles.backdrop()
    }

    /// A world view's backdrop (`RenderLayer::Backdrop`), when it has a
    /// link and shows something: the view's background by the world's
    /// camera, then the backdrop by its own (`backdrop_camera`), finished
    /// over it at its world-equivalent distance. Each is submitted before
    /// the next frame uniform replaces its own. The world draws over it,
    /// clearing depth first. None draws nothing: the world draws its own
    /// background.
    fn encode_backdrop(&mut self, view: &ViewPass<'_>) -> Option<ViewStats> {
        self.backdrop = None;
        self.glow_kept = false;
        if !view.sky {
            return None;
        }
        let backdrop = self.backdrop_camera(&view.camera, view.camera_id)?;
        let (near, far, _) = depth::near_far(&backdrop.camera.projection);
        self.backdrop = Some(crate::BackdropReadout {
            eye: backdrop.camera.eye.to_array(),
            near,
            far,
        });
        self.submit_background(view);
        self.fit_cascades(&backdrop.camera, Some(backdrop.extent));
        Some(self.encode_backdrop_view(view, backdrop))
    }

    /// The index in `pipelines` of the set for `target`, made if new.
    pub(crate) fn pipeline_set(&mut self, target: ColorTarget) -> usize {
        match self.pipelines.iter().position(|set| set.target == target) {
            Some(index) => index,
            None => {
                self.pipelines.push(Pipelines::new(target));
                self.pipelines.len() - 1
            }
        }
    }

    /// A world view's background by its own camera, submitted before the
    /// next frame uniform replaces its own.
    fn submit_background(&mut self, view: &ViewPass<'_>) {
        let sky_index = self.pipeline_set(view.target.key());
        let bytes = self.frame_uniform(
            &view.drawn_camera(),
            self.lights.world,
            view.target.samples,
            view.viewport.height,
            None,
            None,
        );
        self.gpu.queue.write_buffer(&self.frame_buffer, 0, &bytes);
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu background"),
            });
        self.encode_background(&mut encoder, view, sky_index);
        self.gpu.queue.submit([encoder.finish()]);
        self.finish.submitted();
    }

    /// A world view's backdrop pass by its backdrop camera, finished over
    /// the view's background.
    fn encode_backdrop_view(&mut self, view: &ViewPass<'_>, backdrop: BackdropCamera) -> ViewStats {
        self.encode_view(ViewPass {
            target: view.target,
            viewport: view.viewport,
            camera: backdrop.camera,
            layer: ViewLayer::Backdrop,
            start: view.start,
            clear: view.clear,
            sky: false,
            backdrop: Some(backdrop.link),
            held: None,
            camera_id: view.camera_id,
            overlays: None,
            jitter: view.jitter,
            motion: None,
            reconstruct: None,
            render_scale: 1.0,
        })
    }

    /// For the sky's light, after the frame's first primary world view
    /// (`camera`, drawn by `camera_id`'s link): while the light is on and
    /// the cloud layer draws or that view has a backdrop showing anything
    /// (`backdrop_shown`, in view or not), the capture faces due
    /// this frame (`SkyLight::capture_faces`), each a 90° view from its eye
    /// of its background and its backdrop without the world. After the
    /// view's own passes, so their timers keep the view's cost; the
    /// capture's is timed as `sky-light`.
    pub(crate) fn capture_sky(
        &mut self,
        camera: &CameraMatrices,
        camera_id: Option<&str>,
        clear: [f32; 4],
    ) -> bool {
        if std::mem::replace(&mut self.sky_captured, true) {
            return false;
        }
        use crate::sky_light::{
            CaptureState, Moment, CAPTURE_FACES, CAPTURE_FORMAT, CAPTURE_SIZE, CAPTURE_VIEWS,
        };
        let intensity = (self.tables.environment.sky_light).map_or(0.0, |light| light.intensity);
        let on = intensity > 0.0;
        let clouds = drawn_clouds(&self.tables.environment).is_some();
        let wanted = on && (clouds || self.backdrop_shown(camera, camera_id));
        if wanted && !self.sky_capture_ready() {
            return false;
        }
        let moving = clouds || self.particles.backdrop();
        let eye = camera.eye;
        let state = CaptureState {
            eye: eye.to_array(),
            scene: self.scene_generation,
            time: moving.then_some(self.presentation_time),
        };
        let of = Moment {
            background: self.sky_source(),
            scene: self.scene_generation,
            intensity,
        };
        let faces = self.sky_light.capture_faces(&self.gpu, wanted, state, of);
        if faces.is_empty() {
            return false;
        }
        self.sky_light.begin_capture(&self.gpu);
        let (near, far, _) = depth::near_far(&camera.projection);
        let projection = depth::perspective(std::f32::consts::FRAC_PI_2, 1.0, near, far);
        self.capturing_sky = true;
        for face in faces.clone() {
            let (forward, up) = CAPTURE_FACES[face as usize];
            let look = look_to_mat4(eye, forward, up);
            let face_camera = CameraMatrices {
                view_proj: projection * look,
                view: look,
                projection,
                eye,
            };
            let (color, depth) = self.sky_light.capture_target(face);
            let face_view = ViewPass {
                target: TargetView {
                    color: &color,
                    depth: &depth,
                    format: CAPTURE_FORMAT,
                    samples: 1,
                    width: CAPTURE_SIZE,
                    height: CAPTURE_SIZE,
                },
                viewport: PixelRect::whole(CAPTURE_SIZE, CAPTURE_SIZE),
                camera: face_camera,
                layer: ViewLayer::World,
                start: PassStart::Target,
                clear,
                sky: true,
                backdrop: None,
                held: None,
                camera_id: Some(CAPTURE_VIEWS[face as usize]),
                overlays: None,
                jitter: None,
                motion: None,
                reconstruct: None,
                render_scale: 1.0,
            };
            self.submit_background(&face_view);
            if let Some(backdrop) = self.backdrop_camera(&face_camera, camera_id) {
                self.encode_backdrop_view(&face_view, backdrop);
            }
        }
        self.capturing_sky = false;
        self.sky_light
            .captured_faces(&self.gpu, &mut self.layouts.shaders, faces.end);
        true
    }

    /// Ray Reconstruction over a world view's `hdr` (`dlss.rs`), through
    /// `encoder`, into the HDR target at output size, then what reads that:
    /// the world's depth carried across and the overlay lines. Refused as it
    /// runs, the frame scales the world bilinearly instead. Returns the
    /// lines drawn and the encoder to go on with.
    fn reconstruct_view(
        &mut self,
        view: &ViewPass<'_>,
        reconstruct: &Reconstruct<'_>,
        hdr: &crate::finish::HdrViews,
        (width, height, _): (u32, u32, u32),
        encoder: wgpu::CommandEncoder,
    ) -> (u32, wgpu::CommandEncoder) {
        let output = (reconstruct.target.width, reconstruct.target.height);
        let resolved = self
            .finish
            .target(&self.gpu, (output.0, output.1, 1), true, false);
        let ran = match self.temporal.inputs() {
            Some(inputs) => self.upscale.reconstruct(
                &self.gpu,
                encoder,
                &crate::dlss::Reconstruction {
                    color: &hdr.color,
                    depth: view.target.depth,
                    render: (width, height),
                    inputs: &inputs,
                    rays: self.ray_gi.as_ref().and_then(crate::ray_gi::RayGi::guides),
                    output: &resolved.color,
                    output_size: output,
                    render_scale: self.options.settings.render_scale,
                },
            ),
            None => Err(encoder),
        };
        self.reconstructed = ran.is_ok();
        let mut encoder = match ran {
            Ok(()) => self
                .gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render-wgpu view after ray reconstruction"),
                }),
            Err(mut encoder) => {
                // At render scale 1 the targets are one, and the world is
                // there.
                if (width, height) != output {
                    self.scale_hdr(&mut encoder, &hdr.color, &resolved.color);
                }
                encoder
            }
        };
        self.compose.carry_depth(
            &self.gpu.device,
            &mut encoder,
            view.target.depth,
            reconstruct.target.depth,
        );
        let mut lines = 0;
        if let Some(key) = view.overlays {
            if self.overlays.lines(view.layer, key) > 0 {
                let target = ColorTarget::new(HDR_FORMAT, 1);
                self.overlays.ensure_pipelines(&self.gpu.device, target);
                self.overlays
                    .write_camera(&self.gpu.queue, &view.camera.view_proj);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("render-wgpu overlay lines after ray reconstruction"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &resolved.color,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: reconstruct.target.depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                lines = self.overlays.draw(&mut pass, view.layer, target, key);
            }
        }
        (lines, encoder)
    }

    /// `source`, the world's HDR, over all of `output`: a refused Ray
    /// Reconstruction's frame.
    fn scale_hdr(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        output: &wgpu::TextureView,
    ) {
        self.compose.prepare_blit(&self.gpu.device, HDR_FORMAT);
        let group = self
            .compose
            .blit_bind_group(&self.gpu.device, source, self.upscale.sampler());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu refused ray reconstruction"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.compose.blit(&mut pass, HDR_FORMAT, &group);
    }

    /// A world view's background into its own image: the clear colour, the
    /// sky and the sun, then the cloud layer in a pass of its own.
    fn encode_background(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        sky_index: usize,
    ) {
        let whole = view.start == PassStart::Target;
        let target = view.target.key();
        if !whole {
            self.compose
                .prepare_clear(&self.gpu, target.format, view.clear);
        }
        self.sky_clouds = SkyClouds::None;
        // The background: the clear colour, then the sky, single-sample
        // (they have no edges). It is never finished; the world pass
        // clears the depth.
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu background"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: view.target.color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if whole {
                        let [r, g, b, a] = view.clear.map(f64::from);
                        wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a })
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        view.viewport.set_on(&mut pass);
        if !whole {
            self.compose.clear_viewport(&mut pass, target.format);
        }
        if let (true, true, Some(sky)) = (view.sky, self.sky_panorama, &self.sky_bind_group) {
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_pipeline(self.layouts.background(
                &self.gpu.device,
                &mut self.pipelines[sky_index],
                Background::Sky,
            ));
            pass.set_bind_group(1, sky, &[]);
            pass.draw(0..3, 0..1);
        }
        // The star field over the panorama: its band, then its stars.
        if let (true, Some(field)) = (view.sky, &self.tables.environment.stars) {
            if let Some((stars, count)) = self.star_field.stars(field) {
                let band = field
                    .band
                    .as_ref()
                    .and_then(|band| self.tables.textures.get(band));
                let group = self.star_field.bind(
                    &self.gpu,
                    &self.layouts.stars,
                    field,
                    band,
                    [view.viewport.width, view.viewport.height],
                );
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
                pass.set_bind_group(1, &group, &[]);
                if band.is_some() && field.band_strength > 0.0 {
                    pass.set_pipeline(self.layouts.background(
                        &self.gpu.device,
                        &mut self.pipelines[sky_index],
                        Background::StarBand,
                    ));
                    pass.draw(0..3, 0..1);
                }
                pass.set_pipeline(self.layouts.background(
                    &self.gpu.device,
                    &mut self.pipelines[sky_index],
                    Background::Stars,
                ));
                pass.set_vertex_buffer(0, stars.slice(..));
                pass.draw(0..6, 0..count);
            }
        }
        // The sun over the sky or clear colour, when the atmosphere
        // draws a disc or halo and there is a sun.
        let sun_shown = self
            .tables
            .environment
            .atmosphere
            .is_some_and(|atmosphere| {
                atmosphere.sun_radius_degrees > 0.0 || atmosphere.sun_halo > 0.0
            });
        if view.sky && sun_shown && self.sky_sun().is_some() {
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_pipeline(self.layouts.background(
                &self.gpu.device,
                &mut self.pipelines[sky_index],
                Background::Sun,
            ));
            pass.draw(0..3, 0..1);
        }
        // The moons over them, under the clouds, each drawn as the instance
        // of its slot.
        if view.sky && self.moon_bind_groups.iter().any(Option::is_some) {
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_pipeline(self.layouts.background(
                &self.gpu.device,
                &mut self.pipelines[sky_index],
                Background::Moon,
            ));
            for (slot, moon) in self.moon_bind_groups.iter().enumerate() {
                if let Some(moon) = moon {
                    let slot = slot as u32;
                    pass.set_bind_group(1, moon, &[]);
                    pass.draw(0..3, slot..slot + 1);
                }
            }
        }
        drop(pass);
        // The cloud layer over the sky or clear colour and the sun, in a
        // pass of its own so `gpu.passes` times it. Without cover there is no
        // pass and the sky is drawn as before.
        let layer = drawn_clouds(&self.tables.environment);
        let volumetric = self.volumetric_clouds_drawn();
        if let (true, Some(layer), Some(sky)) = (view.sky, layer, &self.sky_bind_group) {
            let drifted = crate::clouds::drifted(&layer, self.presentation_time);
            let lit = !self.cloud_lamps().is_empty();
            // Volumetric clouds march into the view's reduced target first,
            // against its history, which keeps the result.
            let marched = (volumetric.then(|| self.cloudscape.drawn(lit))).flatten();
            let reduced = marched.map(|clouds| {
                let frame = self.cloud_views.prepare(
                    &self.gpu,
                    &self.layouts.cloud_views,
                    view.camera_id,
                    view.viewport,
                    &view.camera,
                    self.options.settings.volumetric_clouds,
                    self.presentation_time,
                    drifted,
                    self.reading,
                    self.still,
                );
                self.cloud_views.encode(
                    &self.gpu,
                    &self.layouts.cloud_views,
                    encoder,
                    &clouds,
                    &frame,
                    [&self.frame_bind_group, sky],
                    crate::clouds::LampFrames {
                        reading: self.reading,
                        compared: view.motion.is_some(),
                    },
                    self.finish.clouds_writes_between(true, false),
                );
                if !self.reading {
                    self.cloud_views
                        .keep(&frame, &view.camera, self.presentation_time, drifted);
                }
                frame
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu clouds"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: view.target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: self.finish.clouds_writes_between(reduced.is_none(), true),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            view.viewport.set_on(&mut pass);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(1, sky, &[]);
            match &reduced {
                Some(frame) => {
                    pass.set_pipeline(self.layouts.background(
                        &self.gpu.device,
                        &mut self.pipelines[sky_index],
                        Background::MarchedClouds,
                    ));
                    pass.set_bind_group(3, self.cloud_views.composite_group(frame), &[]);
                }
                None => pass.set_pipeline(self.layouts.background(
                    &self.gpu.device,
                    &mut self.pipelines[sky_index],
                    Background::Clouds,
                )),
            }
            pass.draw(0..3, 0..1);
            drop(pass);
            self.sky_clouds = match &reduced {
                Some(frame) => SkyClouds::Marched(frame.index),
                None => SkyClouds::Flat,
            };
            self.finish.resolve_clouds(encoder);
        }
    }

    /// The weather over the land, where the device holds it.
    pub(crate) fn land_weather(&self) -> Option<&render_model::WeatherMapDescriptor> {
        (self.tables.environment.weather_map.as_ref())
            .filter(|_| crate::clouds::land_refusal(&self.gpu).is_none())
    }

    /// Its rows (`rusty::types` `Frame`): how far it has gone over, the
    /// highest ground fog and the world's zero, then its two levels.
    fn land_rows(&self) -> [[f32; 4]; 3] {
        let Some(map) = self.land_weather() else {
            return [[0.0, NO_GROUND_FOG, 0.0, 0.0], [0.0; 4], [0.0; 4]];
        };
        let fog = (map.cells.reach.fog_top).map_or(NO_GROUND_FOG, |top| top + map.ground);
        let level = |index: usize| {
            let render_model::WeatherLevel {
                corner: [x, z],
                cell,
            } = map.levels[index];
            let words = render_model::WeatherCells::WORDS / render_model::WeatherCells::LEVELS;
            [
                x,
                z,
                cell,
                (crate::clouds::GROUND_LAND as usize + index * words) as f32,
            ]
        };
        let over = map.gone_over(self.presentation_time);
        [[over, fog, map.ground, 0.0], level(0), level(1)]
    }

    /// The buffer of what the sky lays on the ground, with room for its maps.
    fn grow_cloud_ground(&mut self) {
        if self.cloud_regions_buffer.size() < crate::clouds::GROUND_BYTES {
            self.cloud_regions_buffer = storage_buffer(
                &self.gpu.device,
                "render-wgpu cloud regions",
                crate::clouds::GROUND_BYTES,
            );
            self.rebind_frame();
        }
    }

    /// Hand the GPU the weather over the land, once for each that comes.
    pub(crate) fn prepare_land_weather(&mut self) {
        let Some(cells) = self.land_weather().map(|map| map.cells.clone()) else {
            self.land_uploaded = None;
            return;
        };
        let same = |held: &Arc<render_model::WeatherCells>| Arc::ptr_eq(held, &cells);
        if self.land_uploaded.as_ref().is_some_and(same) {
            return;
        }
        self.grow_cloud_ground();
        self.gpu.queue.write_buffer(
            &self.cloud_regions_buffer,
            crate::clouds::GROUND_LAND_AT,
            bytemuck::cast_slice(&cells.words),
        );
        self.land_uploaded = Some(cells);
    }

    /// Make this frame's share of the volumetric clouds (`clouds.rs`) about
    /// `eye`, before the frame's first world view and anything they shade.
    pub(crate) fn prepare_clouds(&mut self, eye: Vec3) {
        if std::mem::replace(&mut self.clouds_prepared, true) || !self.volumetric_clouds_drawn() {
            return;
        }
        let environment = &self.tables.environment;
        let regions: Vec<_> = (environment.cloud_regions.iter())
            .take(render_model::CloudRegionDescriptor::MAX_REGIONS)
            .map(|(id, region)| {
                // Its glow is none of what is made over frames.
                let glow = [0.0; 3];
                (*id, render_model::CloudRegionDescriptor { glow, ..*region })
            })
            .collect();
        let Some(layer) = drawn_clouds(environment) else {
            return;
        };
        let (_, [moon, moon_color]) = moon_uniform(&environment.moons);
        let mut lights: Vec<(f32, Vec3)> = (self.tables.lights.iter())
            .filter_map(|handle| self.tables.nodes.get(handle))
            .filter(|node| node.world_visible)
            .filter_map(|node| match &node.kind {
                NodeKind::Light(LightDescriptor::Directional {
                    direction,
                    enabled: true,
                    intensity,
                    ..
                }) => {
                    let toward = -node
                        .world
                        .transform_vector3(crate::convert::vec3(*direction))
                        .normalize_or_zero();
                    (toward.y > 0.0).then_some((*intensity, toward))
                }
                _ => None,
            })
            .collect();
        lights.sort_by(|a, b| b.0.total_cmp(&a.0));
        let wind = Vec2::from(layer.drift)
            .try_normalize()
            .or_else(|| (environment.wind).map(|wind| Vec2::from(wind.unit_direction())));
        let sky = crate::clouds::Sky {
            layer,
            regions,
            quality: self.options.settings.volumetric_clouds,
            time: self.presentation_time,
            sun: (self.sky_sun())
                .filter(|sun| sun.intensity > 0.0)
                .map(|sun| sun.toward),
            moon: (moon_color[..3].iter().any(|part| *part > 0.0))
                .then(|| Vec3::new(moon[0], moon[1], moon[2])),
            lights: [0, 1].map(|index| lights.get(index).map(|light| light.1)),
            wind: wind.unwrap_or(Vec2::X),
            land: (self.land_weather()).map(|map| (self.land_rows(), map.cells.reach)),
        };
        self.grow_cloud_ground();
        self.cloudscape.prepare(
            &self.gpu,
            &mut self.layouts,
            &self.cloud_regions_buffer,
            &sky,
            eye,
            self.reading,
            self.still,
        );
        let lit = !self.cloud_lamps().is_empty();
        let ahead = (self.cloudscape).ready_lamps(&self.gpu, &mut self.layouts, lit);
        self.preparation
            .compile_in_spare_time(ahead.into_iter().collect());
    }

    /// Whether the lights within the clouds are the output's last frame's: a
    /// temporal stage starts anew where they changed.
    pub(crate) fn look_for_changed_lamps(&mut self) {
        let lit = crate::clouds::lit(&self.tables.environment);
        let (before, changed) = &mut self.lamps_lit;
        *changed = *before != lit;
        *before = lit;
    }

    /// The lights within the clouds this view draws (`clouds/lamps.rs`). The
    /// sky's light takes none of the product's: a flash would be gone by the
    /// time its capture is built.
    fn cloud_lamps(&self) -> Vec<[f32; 8]> {
        let environment = &self.tables.environment;
        let Some(layer) = drawn_clouds(environment) else {
            return Vec::new();
        };
        let volumetric = self.volumetric_clouds_drawn();
        let flashes = !self.capturing_sky;
        crate::clouds::lamp_rows(
            environment,
            &layer,
            self.presentation_time,
            volumetric,
            flashes,
        )
    }

    /// The cloud regions a view by `camera` can meet in the flat layer, of
    /// those drawn (the lowest ids): in its sky, or between what it draws
    /// and a directional light. Every sample of the clouds reads each region
    /// passed on. A backdrop pass draws ground far past the view's reach and
    /// takes them all.
    fn cloud_regions_met(
        &self,
        camera: &CameraMatrices,
        layer: Option<render_model::CloudsDescriptor>,
        backdrop: bool,
    ) -> Vec<render_model::CloudRegionDescriptor> {
        let drawn = (self.tables.environment.cloud_regions.values())
            .take(render_model::CloudRegionDescriptor::MAX_REGIONS)
            .copied();
        let (Some(layer), false) = (layer, backdrop) else {
            return drawn.collect();
        };
        let above = (layer.altitude - camera.eye.y).max(0.0);
        let (_, far, _) = crate::depth::near_far(&camera.projection);
        // The least rise either follows to the layer; the ground from the
        // world's zero or the eye's height, the lower.
        let sky = above / FLAT_CLOUD_RISE;
        let shade = far + above.max(layer.altitude - layer.ground) / CLOUD_LIGHT_RISE;
        let eye = Vec2::new(camera.eye.x, camera.eye.z);
        drawn
            .filter(|region| {
                let centre = crate::clouds::centre(region, self.presentation_time);
                centre.distance(eye) - region.radius.abs() <= sky.max(shade)
            })
            .collect()
    }

    /// A view pass's frame uniform (`rusty::types` `Frame`) up to its
    /// cluster fields, with the cloud regions' rows written. A backdrop
    /// pass passes its `Frame.backdrop` row and sees no light probes.
    fn frame_uniform(
        &self,
        camera: &CameraMatrices,
        lights: LightRange,
        samples: u32,
        height: u32,
        backdrop: Option<[f32; 4]>,
        held: Option<crate::camera::CameraPose>,
    ) -> Vec<u8> {
        use frame_float as at;
        let mut bytes = vec![0; 4 * at::CLUSTER_GRID];
        let mut put = |at: usize, row: &[f32]| {
            bytes[4 * at..][..4 * row.len()].copy_from_slice(bytemuck::cast_slice(row));
        };
        let (view_proj, eye) = (camera.view_proj, camera.eye);
        put(at::VIEW_PROJ, &view_proj.to_cols_array());
        put(at::INV_VIEW_PROJ, &view_proj.inverse().to_cols_array());
        put(at::CAMERA, &[eye.x, eye.y, eye.z, 1.0]);
        // The world shader projects a vertex's offset from the camera
        // (`rusty::view::projected`).
        put(
            at::RELATIVE_VIEW_PROJ,
            &camera.relative_view_proj().to_cols_array(),
        );
        put(
            at::COUNTS,
            &[lights.count, lights.first, samples, 0].map(f32::from_bits),
        );
        let [finish, fog_color, modes] = finish_uniform(
            self.tables.environment.tone_mapping,
            self.tables.environment.fog,
            self.land_weather().map(|map| map.fog_color),
            self.tables.environment.color_grading.is_some(),
            self.options.settings.specular_antialiasing,
        );
        put(at::FINISH, &finish);
        put(at::FOG_COLOR, &fog_color);
        put(at::MODES, &modes);
        // The presentation time (`set_presentation_time`): it holds while
        // the simulation does, so a held frame draws the same. Then the
        // angle a pixel spans at the view's centre, from its projection.
        let pixel_angle = 2.0 / (camera.projection.y_axis.y.abs() * height.max(1) as f32);
        put(at::TIME, &[self.presentation_time as f32, pixel_angle]);
        let [balance, grading] =
            grading_uniform(self.tables.environment.color_grading.unwrap_or_default());
        put(at::BALANCE, &balance);
        put(at::GRADING, &grading);
        let atmosphere = self.tables.environment.atmosphere.unwrap_or_default();
        let [sun, sun_color, air, haze] = atmosphere_uniform(atmosphere, self.sky_sun());
        put(at::SUN, &sun);
        put(at::SUN_COLOR, &sun_color);
        put(at::ATMOSPHERE, &air);
        put(at::HAZE, &haze);
        let (moons, [moon_light, moon_light_color]) = moon_uniform(&self.tables.environment.moons);
        put(at::MOONS, moons.as_flattened());
        put(at::MOON_LIGHT, &moon_light);
        put(at::MOON_LIGHT_COLOR, &moon_light_color);
        // The sky's light, once its first build is in, as bright as it is of
        // its own sky.
        let sky_intensity = match self.tables.environment.sky_light {
            Some(light) if light.intensity > 0.0 && self.sky_light.built() => {
                self.sky_light.intensity()
            }
            _ => 0.0,
        };
        let roughest = (crate::sky_light::SKY_LEVELS - 1) as f32;
        // The least light bloom spreads (its threshold less its knee): the
        // sun's glow below it is left out.
        let glow_floor = self.tables.environment.bloom.map_or(0.0, |bloom| {
            bloom.threshold * (1.0 - crate::post::BLOOM_KNEE)
        });
        put(
            at::SKY_LIGHT,
            &[sky_intensity, roughest, atmosphere.sun_radiance, glow_floor],
        );
        // The light probes stand in the world, not the backdrop.
        if backdrop.is_none() {
            let [probes, mut probe_grid] = self.probes.uniform();
            if let Some(held) = held {
                // The first probe's place from the camera, the origin of
                // what it holds.
                for (place, eye) in probe_grid.iter_mut().zip(held.position.to_array()) {
                    *place -= eye;
                }
            }
            put(at::PROBES, &probes);
            put(at::PROBE_GRID, &probe_grid);
        }
        put(at::WIND, &wind_uniform(self.tables.environment.wind));
        // The cloud layer shades the directional lights (`clouds.wgsl`), and
        // its regions (binding 13).
        let layer = drawn_clouds(&self.tables.environment);
        // The volumetric clouds hold their own (`clouds.rs`).
        let volumetric = self.volumetric_clouds_drawn();
        let regions = if volumetric {
            Vec::new()
        } else {
            self.cloud_regions_met(camera, layer, backdrop.is_some())
        };
        let lamps = self.cloud_lamps();
        let [clouds, cloud_drift, cloud_shape] =
            clouds_uniform(layer, &regions, volumetric, lamps.len());
        if !lamps.is_empty() {
            self.gpu.queue.write_buffer(
                &self.cloud_regions_buffer,
                crate::clouds::GROUND_LAMPS,
                bytemuck::cast_slice(&lamps),
            );
        }
        put(at::CLOUDS, &clouds);
        put(at::CLOUD_DRIFT, &cloud_drift);
        put(at::CLOUD_SHAPE, &cloud_shape);
        if let Some(layer) = layer {
            let [x, z] = layer.drifted_at(self.presentation_time);
            put(at::CLOUD_DRIFTED, &[x as f32, z as f32, layer.ground]);
        }
        if !regions.is_empty() {
            let rows: Vec<[f32; 8]> = regions
                .iter()
                .map(|region| {
                    let centre = crate::clouds::centre(region, self.presentation_time);
                    [
                        centre.x,
                        centre.y,
                        region.radius,
                        region.coverage,
                        region_thickness(region, layer),
                        region.kind.profile(),
                        region.darkness,
                        0.0,
                    ]
                })
                .collect();
            self.gpu
                .queue
                .write_buffer(&self.cloud_regions_buffer, 0, bytemuck::cast_slice(&rows));
        }
        // How wet the surfaces are (`lighting.wgsl` `wetted`), and the snow
        // lying on them (`snowed`).
        let wetness = self
            .tables
            .environment
            .wetness
            .unwrap_or(render_model::WetnessDescriptor {
                wetness: 0.0,
                puddles: 0.0,
                frozen: 0.0,
            });
        let snow = self
            .tables
            .environment
            .snow
            .unwrap_or(render_model::SnowDescriptor {
                amount: 0.0,
                color: [0.0; 3],
                texels_per_metre: 0.0,
            });
        let wettest = (self.land_weather()).map_or(wetness.wetness, |map| map.cells.reach.wet);
        put(
            at::WEATHER,
            &[wettest, wetness.puddles, snow.amount, snow.texels_per_metre],
        );
        put(at::SNOW_COLOR, &snow.color);
        // The puddles' ice, and the screen reflection's march
        // (`rusty::scene_reflection`).
        let (steps, reach) = self.screen_reflection_march().unwrap_or((0, 0.0));
        put(at::WATER, &[wetness.frozen, steps as f32, reach]);
        put(at::BACKDROP, &backdrop.unwrap_or_default());
        put(
            at::HELD_TURN,
            &held.map_or([0.0; 4], |held| held.orientation.to_array()),
        );
        put(at::WEATHER_MAP, self.land_rows().as_flattened());
        bytes
    }
}

/// How many rows that did not change a write takes along on its way to the next
/// that did. A write of its own costs the CPU as much as copying them.
const UPLOAD_GAP: u32 = 32;

/// The writes that take every row of `dirty`, which is sorted, to the GPU.
pub(crate) fn upload_runs(dirty: &[u32]) -> Vec<Range<u32>> {
    let near = dirty.chunk_by(|row, next| next - row <= UPLOAD_GAP);
    near.map(|rows| rows[0]..rows[rows.len() - 1] + 1).collect()
}

pub(crate) fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(crate) fn frame_uniform_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu frame"),
        size: FRAME_UNIFORM_BYTES,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(crate) struct FrameBindings<'a> {
    pub frame: &'a wgpu::Buffer,
    pub parts: &'a wgpu::Buffer,
    /// Where the parts stood in the frame before.
    pub previous: &'a wgpu::Buffer,
    pub lights: &'a wgpu::Buffer,
    pub instances: &'a wgpu::Buffer,
    pub shadows: &'a ShadowMaps,
    pub sky_light: &'a crate::sky_light::SkyLight,
    pub clusters: &'a wgpu::Buffer,
    pub probes: &'a crate::probes::ProbeVolume,
    pub cloud_regions: &'a wgpu::Buffer,
    pub copies: &'a wgpu::Buffer,
    pub temporal: &'a crate::motion::Temporal,
    /// The heightfield pages (`terrain_pages.rs`), and the marks in the
    /// ground (`ground_marks.rs`).
    pub texels: [&'a TexelRuns; 2],
    /// Dedicated cube-face storage buffer (`cube_pages.rs`).
    pub cube_pages: &'a wgpu::Buffer,
    /// The volumetric fog's integrated grid (`volumetric_fog.rs`).
    pub fog: &'a wgpu::TextureView,
}

/// The frame's bindings for `Layouts::frame`, for `Layouts::frame_marks`,
/// which has all but the fog's grid, and for `Layouts::ground_fog`, which has
/// that alone.
pub(crate) fn frame_bind_groups(
    device: &wgpu::Device,
    layouts: &crate::pipelines::Layouts,
    bindings: FrameBindings<'_>,
) -> [wgpu::BindGroup; 3] {
    let entries = [
        wgpu::BindGroupEntry {
            binding: 0,
            resource: bindings.frame.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: bindings.parts.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 2,
            resource: bindings.lights.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: bindings.instances.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::TextureView(&bindings.shadows.array_view),
        },
        wgpu::BindGroupEntry {
            binding: 5,
            resource: wgpu::BindingResource::Sampler(&bindings.shadows.sampler),
        },
        wgpu::BindGroupEntry {
            binding: 6,
            resource: bindings.shadows.views_buffer.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 7,
            resource: bindings.clusters.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 8,
            resource: wgpu::BindingResource::TextureView(bindings.sky_light.cube()),
        },
        wgpu::BindGroupEntry {
            binding: 9,
            resource: wgpu::BindingResource::Sampler(&bindings.sky_light.sampler),
        },
        wgpu::BindGroupEntry {
            binding: 10,
            resource: bindings.sky_light.irradiance().as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 11,
            resource: wgpu::BindingResource::TextureView(bindings.probes.view()),
        },
        wgpu::BindGroupEntry {
            binding: 12,
            resource: wgpu::BindingResource::Sampler(&bindings.probes.sampler),
        },
        wgpu::BindGroupEntry {
            binding: 13,
            resource: bindings.cloud_regions.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 14,
            resource: bindings.copies.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 15,
            resource: bindings.temporal.uniform().as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 16,
            resource: bindings.previous.as_entire_binding(),
        },
    ];
    let mut entries: Vec<_> = (entries.into_iter())
        .chain(texel_runs(bindings.texels))
        .chain(std::iter::once(wgpu::BindGroupEntry {
            binding: crate::pipelines::CUBE_PAGES_BINDING,
            resource: bindings.cube_pages.as_entire_binding(),
        }))
        .collect();
    if layouts.tinted_shadows {
        entries.push(wgpu::BindGroupEntry {
            binding: crate::pipelines::SUN_TINT_BINDING,
            resource: wgpu::BindingResource::TextureView(bindings.shadows.sun_tint_view()),
        });
    }
    entries.push(wgpu::BindGroupEntry {
        binding: crate::pipelines::FOG_GRID_BINDING,
        resource: wgpu::BindingResource::TextureView(bindings.fog),
    });
    let group = |layout, entries| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu frame"),
            layout,
            entries,
        })
    };
    [
        group(&layouts.frame, &entries),
        group(&layouts.frame_marks, &entries[..entries.len() - 1]),
        group(&layouts.ground_fog, &entries[entries.len() - 1..]),
    ]
}

/// The bindings of `pipelines::texel_runs`.
fn texel_runs([pages, marks]: [&TexelRuns; 2]) -> impl Iterator<Item = wgpu::BindGroupEntry<'_>> {
    group_entries(&crate::terrain_pages::BINDINGS, pages.views())
        .chain(group_entries(&crate::ground_marks::BINDINGS, marks.views()))
}

#[allow(clippy::too_many_arguments, reason = "one bind group's resources")]
pub(crate) fn caster_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    parts: &wgpu::Buffer,
    instances: &wgpu::Buffer,
    shadows: &ShadowMaps,
    copies: &wgpu::Buffer,
    texels: [&TexelRuns; 2],
    cube_pages: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let entries = [
        (0, frame),
        (1, parts),
        (3, instances),
        (6, &shadows.views_buffer),
        (14, copies),
        (crate::pipelines::CUBE_PAGES_BINDING, cube_pages),
    ];
    let entries: Vec<_> = (entries.into_iter())
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        })
        .chain(texel_runs(texels))
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render-wgpu casters"),
        layout,
        entries: &entries,
    })
}

/// The neutral rig: a hemisphere light and a key light shining from
/// `key_position` toward the origin.
fn neutral_rig(rows: &mut Vec<f32>, key_position: [f32; 3]) {
    let sky = [NEUTRAL_HEMISPHERE_INTENSITY; 3];
    let ground = NEUTRAL_GROUND_SRGB.map(|c| srgb_to_linear(c) * NEUTRAL_HEMISPHERE_INTENSITY);
    rows.extend_from_slice(&[
        sky[0], sky[1], sky[2], 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, ground[0], ground[1],
        ground[2], 0.0,
    ]);
    let travel = -crate::convert::vec3(key_position).normalize();
    rows.extend_from_slice(&[
        NEUTRAL_KEY_INTENSITY,
        NEUTRAL_KEY_INTENSITY,
        NEUTRAL_KEY_INTENSITY,
        2.0,
        0.0,
        0.0,
        0.0,
        0.0,
        travel.x,
        travel.y,
        travel.z,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ]);
}

/// The frame uniform's finish rows: exposure and fog distances, fog colour,
/// then the tone mapping, fog and grading modes (`rusty::finish`) and
/// whether the standard shade stage filters its specular roughness
/// (`rusty::lighting::filtered_roughness`).
fn finish_uniform(
    tone_mapping: ToneMappingDescriptor,
    fog: Option<FogDescriptor>,
    ground_fog: Option<[f32; 3]>,
    graded: bool,
    specular_antialiasing: bool,
) -> [[f32; 4]; 3] {
    let operator: u32 = match tone_mapping.operator {
        ToneMappingOperator::None => 0,
        ToneMappingOperator::Neutral => 1,
        ToneMappingOperator::AcesFilmic => 2,
        ToneMappingOperator::Rolloff => 3,
    };
    let (mode, start, end, density): (u32, f32, f32, f32) = match fog {
        None => (if ground_fog.is_some() { 4 } else { 0 }, 0.0, 0.0, 0.0),
        Some(FogDescriptor::Linear { start, end, .. }) => (1, start, end, 0.0),
        Some(FogDescriptor::Exponential { density, .. }) => (2, 0.0, 0.0, density),
        Some(FogDescriptor::ExponentialSquared { density, .. }) => (3, 0.0, 0.0, density),
    };
    let [r, g, b] = fog.map_or(ground_fog.unwrap_or_default(), |fog| fog.color());
    [
        [tone_mapping.exposure, start, end, density],
        [r, g, b, 0.0],
        [
            operator,
            mode,
            u32::from(graded),
            u32::from(specular_antialiasing),
        ]
        .map(f32::from_bits),
    ]
}

/// Sun shafts fade out this far beyond a view's edge (in view widths and
/// heights) and draw nothing past it.
const SHAFT_MARGIN: f32 = 0.5;
/// Sun shafts fade in as the sun climbs this far above the horizon (the y
/// of the direction toward it).
const SHAFT_HORIZON: f32 = 0.1;

/// Where the sun shows in a view (its uv) and how strongly its shafts draw
/// there: not at all below the horizon, behind the camera or a margin
/// beyond the view's edge, fading in across the margin and above the
/// horizon.
fn sun_in_view(toward: Vec3, view_proj: &Mat4) -> Option<([f32; 2], f32)> {
    if toward.y <= 0.0 {
        return None;
    }
    let clip = *view_proj * toward.extend(0.0);
    if clip.w <= 0.0 {
        return None;
    }
    let uv = [clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5];
    let outside = [-uv[0], uv[0] - 1.0, -uv[1], uv[1] - 1.0]
        .into_iter()
        .fold(0.0, f32::max);
    if outside >= SHAFT_MARGIN {
        return None;
    }
    let fade = (1.0 - outside / SHAFT_MARGIN) * (toward.y / SHAFT_HORIZON).min(1.0);
    Some((uv, fade))
}

/// The clouds a view's background drew over its sky: none, the flat layer,
/// or the raymarched clouds in a reduced target (`CloudFrame::index`).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum SkyClouds {
    #[default]
    None,
    Flat,
    Marched(usize),
}

impl SkyClouds {
    /// The sun glow pipeline that sees through them (`Pipelines::sun_glow`).
    fn index(self) -> usize {
        match self {
            Self::None => 0,
            Self::Flat => 1,
            Self::Marched(_) => 2,
        }
    }
}

/// The world's sun: the direction toward it, its colour and intensity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sun {
    toward: Vec3,
    color: [f32; 3],
    intensity: f32,
}

/// The frame uniform's sun and atmosphere rows (`rusty::types::Frame`): the
/// sun (toward it, present), its colour and intensity, the fog's base and
/// falloff heights, the haze exponent and sun disc radius, then the haze
/// colour and sun halo.
fn atmosphere_uniform(atmosphere: AtmosphereDescriptor, sun: Option<Sun>) -> [[f32; 4]; 4] {
    let (toward, present, [r, g, b], intensity) = match sun {
        Some(sun) => (sun.toward, 1.0, sun.color, sun.intensity),
        None => (Vec3::ZERO, 0.0, [0.0; 3], 0.0),
    };
    let [haze_r, haze_g, haze_b] = atmosphere.haze_color;
    [
        [toward.x, toward.y, toward.z, present],
        [r, g, b, intensity],
        [
            atmosphere.fog_base_height,
            atmosphere.fog_falloff_height,
            atmosphere.haze_exponent,
            atmosphere.sun_radius_degrees.to_radians(),
        ],
        [haze_r, haze_g, haze_b, atmosphere.sun_halo],
    ]
}

/// The frame uniform's moon rows (`rusty::types::Frame`), by slot: toward it
/// (unit) and its angular radius in radians (0: no moon); its colour and
/// radiance; its phase, earthshine and halo; its texture's region (zero
/// without one). Then their light on the clouds as one light: their
/// directions weighted by how much each gives, and the sum of what they give.
/// A moon's light fades out as it nears the horizon.
fn moon_uniform(
    moons: &[Option<render_model::MoonDescriptor>; render_model::MOON_SLOTS],
) -> (
    [[f32; frame_float::MOON]; render_model::MOON_SLOTS],
    [[f32; 4]; 2],
) {
    let mut rows = [[0.0; frame_float::MOON]; render_model::MOON_SLOTS];
    let (mut toward_light, mut light) = (Vec3::ZERO, Vec3::ZERO);
    for (slot, moon) in moons.iter().enumerate() {
        let Some(moon) = moon else {
            continue;
        };
        let toward = crate::convert::vec3(moon.direction).normalize_or_zero();
        let [r, g, b] = moon.color;
        let [u0, v0] = moon.uv_min;
        let [u1, v1] = moon.uv_max;
        let art = match (&moon.texture, moon.uv_min == moon.uv_max) {
            (None, _) => [0.0; 4],
            (Some(_), true) => [0.0, 0.0, 1.0, 1.0],
            (Some(_), false) => [u0, v0, u1, v1],
        };
        rows[slot] = [
            toward.x,
            toward.y,
            toward.z,
            moon.radius_degrees.to_radians(),
            r,
            g,
            b,
            moon.radiance,
            moon.phase,
            moon.earthshine,
            moon.halo,
            0.0,
            art[0],
            art[1],
            art[2],
            art[3],
        ];
        let rise = ((toward.y + 0.05) / 0.2).clamp(0.0, 1.0);
        let given = Vec3::new(r, g, b) * moon.light_intensity * (rise * rise * (3.0 - 2.0 * rise));
        toward_light += toward * given.element_sum();
        light += given;
    }
    let toward_light = toward_light.normalize_or_zero();
    (
        rows,
        [
            [toward_light.x, toward_light.y, toward_light.z, 0.0],
            [light.x, light.y, light.z, 0.0],
        ],
    )
}

/// A part of these features may draw into the occlusion depth
/// (`occlusion.rs`): its material keeps every sample it covers (none
/// masked, no product shade stage that may discard), and it is not a
/// scatter copy. A voxel volume, holes and all, draws the depth its world
/// pass does: each pixel's ray decides for all the samples it covers. That is
/// the depth of all its cells, those a product's shader draws too.
pub(crate) fn occludes(features: Features) -> bool {
    let keeps = features.contains(Features::VOLUME) || !features.caster_fragment();
    keeps
        && !features.product_discards()
        && !features.contains(Features::SCATTER)
        && !features.is_material_cells()
}

/// The frame uniform's wind row (`rusty::wind`): the unit direction over
/// the ground, the strength and the gust share; all zero when still.
pub(crate) fn wind_uniform(wind: Option<WindDescriptor>) -> [f32; 4] {
    match wind {
        Some(wind) if wind.strength > 0.0 => {
            let [x, z] = wind.unit_direction();
            [x, z, wind.strength, wind.gust]
        }
        _ => [0.0; 4],
    }
}

/// Bytes of one cloud region row (`rusty::types::CloudRegion`).
pub(crate) const CLOUD_REGION_BYTES: u64 = 32;

/// The least rise of a ray the flat layer (`sky.wgsl` `flat_layer`) and its
/// shade on the ground (`clouds.wgsl` `cloud_light`) follow to the clouds.
const FLAT_CLOUD_RISE: f32 = 0.02;
const CLOUD_LIGHT_RISE: f32 = 0.05;

/// The volumetric slab's thickness as a share of the layer's altitude.
const CLOUD_THICKNESS_SHARE: f32 = 0.6;

/// The layer the sky draws: the product's, or a default one when only
/// regions are placed; `None` draws no clouds.
pub(crate) fn drawn_clouds(
    environment: &render_model::SceneEnvironment,
) -> Option<render_model::CloudsDescriptor> {
    let region = environment.cloud_regions.values().next();
    match environment.clouds {
        Some(clouds) => {
            let land = environment.weather_map.is_some();
            (clouds.coverage > 0.0 || region.is_some() || land).then_some(clouds)
        }
        None => region.map(|region| {
            let layer = render_model::CloudsDescriptor::default();
            render_model::CloudsDescriptor {
                altitude: layer.altitude + region.ground,
                ground: region.ground,
                ..layer
            }
        }),
    }
}

/// The volumetric thickness of a layer: its own, or six tenths of its
/// altitude.
pub(crate) fn layer_thickness(clouds: &render_model::CloudsDescriptor) -> f32 {
    if clouds.thickness > 0.0 {
        clouds.thickness
    } else {
        (clouds.altitude - clouds.ground) * CLOUD_THICKNESS_SHARE
    }
}

/// A region's volumetric thickness: its own, or the layer's.
pub(crate) fn region_thickness(
    region: &render_model::CloudRegionDescriptor,
    layer: Option<render_model::CloudsDescriptor>,
) -> f32 {
    if region.thickness > 0.0 {
        region.thickness
    } else {
        layer.map_or(0.0, |layer| layer_thickness(&layer))
    }
}

/// The frame uniform's cloud rows (`rusty::clouds`): coverage, altitude,
/// cloud size and the tallest clouds' thickness (the volumetric slab the
/// raymarch spans); then the drift, the number of cloud regions and the
/// volumetric raymarch's steps (0: the flat layer); then the layer's own
/// thickness and kind, its twilight (radians) and the number of lights within
/// the clouds. All zero without a layer or regions.
fn clouds_uniform(
    layer: Option<render_model::CloudsDescriptor>,
    regions: &[render_model::CloudRegionDescriptor],
    volumetric: bool,
    lamps: usize,
) -> [[f32; 4]; 3] {
    match layer {
        Some(layer) => {
            let own = layer_thickness(&layer);
            let tallest = regions
                .iter()
                .map(|region| region_thickness(region, Some(layer)))
                .fold(own, f32::max);
            [
                [layer.coverage, layer.altitude, layer.scale, tallest],
                [
                    layer.drift[0],
                    layer.drift[1],
                    regions.len() as f32,
                    f32::from(u8::from(volumetric)),
                ],
                [
                    own,
                    layer.kind.profile(),
                    layer.twilight_degrees.to_radians(),
                    lamps as f32,
                ],
            ]
        }
        None => [[0.0; 4]; 3],
    }
}

/// The frame uniform's grading rows (`rusty::finish::graded`): the white
/// point's LMS scales, then the contrast exponent about middle grey and the
/// saturation factor.
fn grading_uniform(grading: ColorGradingDescriptor) -> [[f32; 4]; 2] {
    let [l, m, s] = white_balance(grading.temperature, grading.tint);
    [
        [l, m, s, 0.0],
        [1.0 + grading.contrast, 1.0 + grading.saturation, 0.0, 0.0],
    ]
}

/// The LMS scales that move the D65 white point by `temperature` and
/// `tint` (each -1 to 1), as Unity's colour balance does: a warmer
/// temperature takes a bluer reference white, a positive tint a greener
/// one.
fn white_balance(temperature: f32, tint: f32) -> [f32; 3] {
    // CIE xy to LMS (CAT02), for a white of luminance 1.
    let lms = |x: f32, y: f32| {
        let (big_x, big_z) = (x / y, (1.0 - x - y) / y);
        [
            0.7328 * big_x + 0.4296 - 0.1624 * big_z,
            -0.7036 * big_x + 1.6975 + 0.0061 * big_z,
            0.0030 * big_x + 0.0136 + 0.9834 * big_z,
        ]
    };
    let (t1, t2) = (temperature * 100.0 / 65.0, tint * 100.0 / 65.0);
    // D65's x, moved along the daylight locus, and its y off it by the tint.
    let x = 0.31271 - t1 * if t1 < 0.0 { 0.1 } else { 0.05 };
    let y = 2.87 * x - 3.0 * x * x - 0.275_095_07 + t2 * 0.05;
    let reference = lms(x, y);
    let d65 = [0.949_237, 1.035_42, 1.087_28];
    [0, 1, 2].map(|i| d65[i] / reference[i])
}

/// A pass into one shadow tile of the atlas or the static cache. A tile shares
/// its page with others' maps: it clears only its own square, and a whole
/// page clears its attachment.
pub(crate) fn tile_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    tile: shadows::Tile,
    drawn: Stale,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("render-wgpu shadow"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: if tile.is_page() && drawn == Stale::Whole {
                    depth::CLEAR
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    let size = tile.size as f32;
    pass.set_viewport(tile.x as f32, tile.y as f32, size, size, 0.0, 1.0);
    match drawn {
        Stale::Within(area) => {
            let [across, down] = area.size();
            pass.set_scissor_rect(tile.x + area.min[0], tile.y + area.min[1], across, down);
        }
        Stale::Whole | Stale::No => {
            pass.set_scissor_rect(tile.x, tile.y, tile.size, tile.size);
        }
    }
    pass
}

/// A render pass into one cascade tile's sun-tint attachment with read-only
/// testing against the cascade's opaque depth.
pub(crate) fn tint_tile_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    tint_view: &wgpu::TextureView,
    depth_view: &wgpu::TextureView,
    tile: shadows::Tile,
    drawn: Stale,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("render-wgpu shadow tint"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: tint_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: if tile.is_page() && drawn == Stale::Whole {
                    wgpu::LoadOp::Clear(wgpu::Color::WHITE)
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth_view,
            depth_ops: None,
            stencil_ops: None,
        }),
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    let size = tile.size as f32;
    pass.set_viewport(tile.x as f32, tile.y as f32, size, size, 0.0, 1.0);
    match drawn {
        Stale::Within(area) => {
            let [across, down] = area.size();
            pass.set_scissor_rect(tile.x + area.min[0], tile.y + area.min[1], across, down);
        }
        Stale::Whole | Stale::No => {
            pass.set_scissor_rect(tile.x, tile.y, tile.size, tile.size);
        }
    }
    pass
}

/// The batches of a layer's list drawn with `view_proj` that shade what of it
/// is `drawn`.
fn list_within<'a>(
    parts: &Parts,
    list: &'a batch::DrawList,
    view_proj: Option<Mat4>,
    side: u32,
    drawn: Stale,
) -> Cow<'a, [batch::Batch]> {
    match (drawn, view_proj) {
        (Stale::Within(area), Some(view_proj)) if !list.batches.is_empty() => {
            Cow::Owned(list.batches_within(parts, &area.frustum(&view_proj, side)))
        }
        _ => Cow::Borrowed(&list.batches),
    }
}

#[cfg(test)]
mod tests {
    use super::{upload_runs, white_balance};

    #[test]
    fn rows_that_lie_near_each_other_are_one_write() {
        assert_eq!(upload_runs(&[]), []);
        assert_eq!(upload_runs(&[3, 4, 9, 41, 200]), [3..42, 200..201]);
        // Every other row, as a crowd that changed its drawing leaves them.
        let scattered: Vec<u32> = (0..768).map(|body| 2 * body).chain([2000]).collect();
        assert_eq!(upload_runs(&scattered), [0..1535, 2000..2001]);
    }

    #[test]
    fn a_neutral_white_balance_leaves_white_alone_and_warmth_raises_long_over_short() {
        for scale in white_balance(0.0, 0.0) {
            assert!((scale - 1.0).abs() < 2e-3, "{scale}");
        }
        let [long, _, short] = white_balance(0.5, 0.0);
        assert!(long > 1.0 && short < 1.0, "{long} {short}");
        let [long, _, short] = white_balance(-0.5, 0.0);
        assert!(long < 1.0 && short > 1.0, "{long} {short}");
    }
}
