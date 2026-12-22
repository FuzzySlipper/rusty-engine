//! The fixed pass pipeline, in order: propagate dirty transforms, prepare GPU
//! rows (lights and their shadow views, parts) and cull each shadow layer's
//! casters when a part or layer changed, then per view pass: take the layer's
//! draw list (culled and batched, reused while neither the camera nor any
//! part changed), render stale shadow layers before the first world pass, and
//! encode sky and world (or viewmodel) draws. `composition.rs` orders the
//! view passes.
//! A world view pass with ambient occlusion first draws its opaque batches
//! depth-only and computes the occlusion (`ambient_occlusion.rs`), in the
//! same encoder before its render pass.

use std::collections::HashSet;
use std::ops::{Add, AddAssign};
use std::task::Poll;

use glam::camera::rh::{proj::directx, view::look_to_mat4};
use glam::{DMat4, Mat4, Vec3};
use render_host_contracts::RendererCompositionCamera;
use render_model::{
    AmbientOcclusionMode, AtmosphereDescriptor, ColorGradingDescriptor, FogDescriptor,
    LightDescriptor, RenderHandle, RenderLayer, SceneBackground, ToneMappingDescriptor,
    ToneMappingOperator, WindDescriptor,
};

use crate::apply::light_row;
use crate::batch::{self, DrawList, Frustum};
use crate::camera::CameraMatrices;
use crate::composition::PrimaryDraw;
use crate::culling::CandidateList;
use crate::distance_fields::{world_box, FieldEntry};
use crate::effects::EffectsPass;
use crate::finish::{FinishPost, HDR_FORMAT};
use crate::light_clusters::{ClusterUniform, CLUSTER_CAPACITY};
use crate::pipelines::{Layouts, Pipelines};
use crate::shaders::Features;
use crate::shadows::{self, ShadowMaps};
use crate::tables::{
    Builtin, GpuMesh, MaterialRef, MeshRef, NodeKind, Part, PartId, PART_ROW_FLOATS,
};
use crate::target::{ColorTarget, TargetView};
use crate::water;
use crate::{
    srgb_to_linear, AmbientOcclusionPath, OffscreenTarget, PresentSkip, Renderer, WindowSurface,
    DEFAULT_CLEAR_SRGB, NEUTRAL_GROUND_SRGB, NEUTRAL_HEMISPHERE_INTENSITY, NEUTRAL_KEY_INTENSITY,
    NEUTRAL_KEY_POSITION, NEUTRAL_VIEWMODEL_KEY_POSITION,
};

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
    pub const WEATHER: usize = CLOUD_SHAPE + 4;
    pub const SNOW_COLOR: usize = WEATHER + 4;
    pub const WATER: usize = SNOW_COLOR + 4;
    pub const BACKDROP: usize = WATER + 4;
    pub const CLUSTER_GRID: usize = BACKDROP + 4;
    pub const CLUSTER_DEPTH: usize = CLUSTER_GRID + 4;
    pub const END: usize = CLUSTER_DEPTH + 4;
}
pub(crate) const FRAME_UNIFORM_BYTES: u64 = 4 * frame_float::END as u64;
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
    /// of pooled batches sharing a pipeline and material (`draw_args.rs`),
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
struct Encoded {
    /// Batches drawn.
    draws: u32,
    /// The calls that drew them: a multi-draw is one.
    draw_calls: u32,
    pipeline_binds: u32,
}

impl AddAssign for Encoded {
    fn add_assign(&mut self, other: Self) {
        self.draws += other.draws;
        self.draw_calls += other.draw_calls;
        self.pipeline_binds += other.pipeline_binds;
    }
}

/// A draw list's runs of pooled batches (`Renderer::draw_list`): the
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

/// What a draw list left bound in its pass: its pipeline, material and
/// whether the static pool's buffers (`Renderer::draw_list_from`).
#[derive(Clone, Copy, Default)]
struct Bound<'a> {
    pipeline: Option<&'a wgpu::RenderPipeline>,
    material: Option<&'a wgpu::BindGroup>,
    pool: bool,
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

/// The nearest and farthest view depth of `bounds` from the camera
/// `view`: what a splat run's sort keys span.
fn splat_depth_range<'a>(
    view: &Mat4,
    bounds: impl Iterator<Item = &'a crate::tables::Aabb>,
) -> (f32, f32) {
    let (mut near, mut far) = (f32::MAX, 0.0f32);
    for bounds in bounds {
        for corner in 0..8 {
            let point = Vec3::new(
                if corner & 1 == 0 {
                    bounds.min.x
                } else {
                    bounds.max.x
                },
                if corner & 2 == 0 {
                    bounds.min.y
                } else {
                    bounds.max.y
                },
                if corner & 4 == 0 {
                    bounds.min.z
                } else {
                    bounds.max.z
                },
            );
            let depth = -view.transform_point3(point).z;
            near = near.min(depth);
            far = far.max(depth);
        }
    }
    (near.max(0.0).min(far), far)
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
    /// The composition camera drawing the view, whose backdrop link it
    /// takes before every view's.
    pub camera_id: Option<&'a str>,
    /// Draw the frame's overlay lines for this pass's layer, as this view
    /// (`PLAYER_VIEW` or an inspection view's id) shows them.
    pub overlays: Option<&'a str>,
    /// The primary frame's jitter in render pixels, which the projection
    /// the pass draws with takes (`motion.rs`); `camera` stays unjittered
    /// for culling, draw lists and shadow fitting.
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
        let wanted = self
            .tables
            .environment
            .sky_light
            .filter(|sky_light| sky_light.intensity > 0.0)
            .map(|_| {
                self.sky_light
                    .captured()
                    .unwrap_or_else(|| self.sky_source())
            });
        let textures = &self.tables.textures;
        if self.sky_light.progress(
            &self.gpu,
            &mut self.layouts.shaders,
            wanted,
            self.scene_generation,
            |id| textures.get(id).map(|texture| &texture.view),
        ) {
            self.rebind_frame();
        }
        // A bake took the sky's last change with the light from before it.
        if self.sky_light.caught_up() {
            self.touch_indirect_light();
        }
    }

    /// Bring GPU rows up to date with the tables. Returns rows uploaded.
    pub(crate) fn prepare(&mut self) -> u32 {
        self.gpu.begin_frame();
        if let Some(args) = &mut self.draw_args {
            args.get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .begin_frame();
        }
        self.place_static_meshes();
        self.propagate_transforms();
        self.realize_poses();
        self.advance_video();
        self.report_pending_bounds();
        self.shadows_chosen = false;
        self.sky_captured = false;
        self.shadows_rendered = (0, 0);
        self.finish.begin_frame(&self.gpu);
        self.water.begin_frame(&self.gpu);
        self.effects.begin_frame(&self.gpu);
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
        self.probes.poll(&self.gpu);
        let uploaded = self.upload_parts();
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
        let regrouped = std::mem::take(&mut self.tables.parts.regrouped);
        let moved = std::mem::take(&mut self.tables.parts.moved);
        let created = std::mem::take(&mut self.tables.parts.created);
        self.temporal.note_parts(&moved, &created);
        let runs_changed = std::mem::take(&mut self.tables.scatter_runs_changed);
        if self.tables.parts.selecting {
            // The selection gathers its runs again when they or their parts
            // change; the world's shadow layers draw its shadow list, so they
            // redraw when it changes while it casts or did, and when a
            // selected run moves.
            let rebuilt = regrouped || runs_changed;
            let mut recast = false;
            if rebuilt {
                recast = self.scatter_select.casts();
                self.select_runs();
                recast |= self.scatter_select.casts();
            }
            let state = &self.tables.parts.state;
            if recast
                || moved
                    .iter()
                    .any(|id| state[*id as usize].scatter_level.is_some())
            {
                for layer in &mut self.shadows.layers {
                    if !layer.is_backdrop() {
                        layer.stale = true;
                    }
                }
            }
        }
        if self.tables.environment.indirect_light.is_some() {
            // A change inside the volume marks the bricks it reaches; they
            // bake once the scene is still.
            let now = crate::Instant::now();
            let mut marked = self.mark_part_changes();
            if lights_changed {
                marked |= self.mark_light_changes(&changed_lights);
            }
            if marked {
                self.probes.touch(now);
            }
            self.settle_sky(now, crate::probes::DRIFT_OVER);
            if self.probes.due(now) {
                match self.probe_batch() {
                    Poll::Ready(Some(batch)) => self.probes.start(batch),
                    Poll::Ready(None) => self.probes.settle(),
                    Poll::Pending => {}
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
        for &id in &moved {
            let state = &self.tables.parts.state[id as usize];
            if state.shown {
                moved_layers[ViewLayer::of(state.layer) as usize] = true;
            }
        }
        let shown_moved = moved_layers.contains(&true);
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
        // casts no shadow) culls nothing. A part that stops casting regroups.
        let parts = &self.tables.parts;
        let caster_moved = !self.shadows.layers.is_empty()
            && moved.iter().any(|&id| {
                batch::casts(parts, id, RenderLayer::Scene)
                    || batch::casts(parts, id, RenderLayer::Backdrop)
            });
        if regrouped || caster_moved || layers_changed {
            self.cull_casters(&moved, false);
        }
        self.prepare_ray_scene(regrouped || runs_changed || shown_moved);
        uploaded
    }

    /// Copy the static meshes defined since the last frame into the static
    /// pool, before anything lists their parts; once released meshes hold
    /// most of it, lay every static mesh out anew.
    fn place_static_meshes(&mut self) {
        if std::mem::take(&mut self.static_pool_released) && self.static_pool.wasteful() {
            self.static_pool.clear();
            self.static_pool_pending = self.tables.static_meshes.ids().collect();
            // The GPU cull's arguments hold the old places: every list is
            // built again.
            self.views = Default::default();
            self.culling.invalidate();
        }
        if self.static_pool_pending.is_empty() {
            return;
        }
        // A device whose draws may ignore their base vertex (OpenGL ES
        // before 3.2) keeps every mesh in its own buffers.
        if !self
            .gpu
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::BASE_VERTEX)
        {
            self.static_pool_pending.clear();
            return;
        }
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu static mesh pool"),
            });
        for id in std::mem::take(&mut self.static_pool_pending) {
            let at = MeshRef::Static(id);
            let Some(mesh) = self.tables.static_meshes.get(id) else {
                continue;
            };
            let place = self.static_pool.place(&self.gpu, &mut encoder, &at, mesh);
            let index = id as usize;
            if self.static_pool_places.len() <= index {
                self.static_pool_places.resize(index + 1, None);
            }
            self.static_pool_places[index] = place;
        }
        self.gpu.queue.submit([encoder.finish()]);
    }

    /// Cull shadow layers' casters to their views and their lights' reach:
    /// every layer, or after a fit only the cascades it moved (`refit`) and
    /// those whose place in the instance buffer that changed. A layer whose
    /// casters differ, or hold a moved part, is stale; the others keep their
    /// maps.
    fn cull_casters(&mut self, moved: &HashSet<PartId>, cascades_only: bool) {
        if self.shadows.layers.is_empty() {
            return;
        }
        let started = crate::Instant::now();
        let parts = &self.tables.parts;
        // Gathered by the first layer culled from them.
        let candidates = std::cell::OnceCell::new();
        let candidates =
            || candidates.get_or_init(|| batch::caster_candidates(parts, RenderLayer::Scene));
        let backdrop_candidates = std::cell::OnceCell::new();
        let backdrop_candidates = || {
            backdrop_candidates
                .get_or_init(|| batch::caster_candidates(parts, RenderLayer::Backdrop))
        };
        // A point light's six faces share one reach.
        let mut reached: Option<((Vec3, f32), Vec<PartId>)> = None;
        // Casters follow the world and viewmodel lists in the instance
        // buffer: fixed layers' first, then cascades', so a fit moves no
        // fixed layer's list.
        let mut base = VIEW_REGIONS * parts.meta.len() as u32;
        let mut changed = false;
        for cascades in [false, true] {
            for layer in &mut self.shadows.layers {
                if layer.is_cascade() != cascades {
                    continue;
                }
                if cascades_only && (!cascades || (!layer.refit && layer.casters_base == base)) {
                    base += layer.casters.instances() + layer.dynamic.instances();
                    continue;
                }
                layer.refit = false;
                layer.casters_base = base;
                let inside = match layer.reach() {
                    _ if !layer.has_view() => &Vec::new(),
                    None if layer.is_backdrop() => backdrop_candidates(),
                    None => candidates(),
                    Some(reach) => {
                        if reached.as_ref().is_none_or(|(at, _)| *at != reach) {
                            reached =
                                Some((reach, batch::within_reach(parts, candidates(), reach)));
                        }
                        &reached.as_ref().expect("reach culled").1
                    }
                };
                // A light's caster that moves turns dynamic for the layer: its
                // moves then redraw only the dynamic casters over the cached
                // static ones. Cascades re-fit with the camera and keep one
                // list. In every layer, a caster whose stage reads time is
                // dynamic, so time moving redraws it alone.
                let moves = |id: &PartId| moved.contains(id);
                if !cascades {
                    layer.dynamic_parts.retain(|id| inside.contains(id));
                    // Only a caster the layer already drew: a part arriving
                    // (or every part, at the first upload) is not moving.
                    let drew = |id: &PartId| {
                        let [casters, dynamic] = [&layer.casters, &layer.dynamic];
                        casters.ids.contains(id)
                            || dynamic.ids.contains(id)
                            || casters.runs.contains(id)
                            || dynamic.runs.contains(id)
                    };
                    let moving: Vec<PartId> = inside
                        .iter()
                        .filter(|id| moves(id) && drew(id))
                        .copied()
                        .collect();
                    for id in &moving {
                        if !layer.dynamic_parts.contains(id) {
                            layer.dynamic_parts.push(*id);
                        }
                    }
                }
                let timed = |id: PartId| {
                    let caster = parts.state[id as usize].class.features.caster();
                    caster.product() != 0 || caster.moves_with_time()
                };
                let (dynamic_ids, static_ids): (Vec<PartId>, Vec<PartId>) = inside
                    .iter()
                    .partition(|&&id| timed(id) || layer.dynamic_parts.contains(&id));
                let frustum = Frustum::new(&layer.view_proj);
                let list = batch::caster_list(parts, &static_ids, &frustum, base);
                base += list.instances();
                let dynamic = batch::caster_list(parts, &dynamic_ids, &frustum, base);
                base += dynamic.instances();
                if list.ids != layer.casters.ids
                    || dynamic.ids != layer.dynamic.ids
                    || list.runs != layer.casters.runs
                    || dynamic.runs != layer.dynamic.runs
                    || list
                        .ids
                        .iter()
                        .chain(&dynamic.ids)
                        .chain(&list.runs)
                        .chain(&dynamic.runs)
                        .any(|id| moved.contains(id))
                {
                    layer.stale = true;
                }
                // A caster whose stage reads time redraws as time moves.
                layer.timed = dynamic.batches.iter().any(|draw| timed(draw.part));
                if list != layer.casters
                    || list
                        .ids
                        .iter()
                        .chain(&list.runs)
                        .any(|id| moved.contains(id))
                {
                    layer.casters_revision += 1;
                }
                if list != layer.casters || dynamic != layer.dynamic {
                    layer.casters = list;
                    layer.dynamic = dynamic;
                    changed = true;
                }
            }
        }
        self.batch_time += started.elapsed();
        if changed {
            self.casters_uploaded = false;
        }
        // More casters leave the selection less room: gather it again within
        // what is left.
        if self.tables.parts.selecting
            && u64::from(self.scatter_select.entries + self.backdrop_select.entries)
                > self.selection_budget()
        {
            self.select_runs();
            for layer in &mut self.shadows.layers {
                if !layer.is_backdrop() {
                    layer.stale = true;
                }
            }
        }
        self.reserve_instances();
    }

    /// Gather the world's and the backdrop's selections within the instance
    /// buffer's room (the world's first), and place their meshes in the
    /// pool.
    fn select_runs(&mut self) {
        let budget = self.selection_budget();
        self.scatter_select.build(&self.gpu, &self.tables, budget);
        let left = budget.saturating_sub(u64::from(self.scatter_select.entries));
        self.backdrop_select.build(&self.gpu, &self.tables, left);
        let (tables, builtins) = (&self.tables, &self.builtins);
        let mesh_of = |mesh: &MeshRef| match mesh {
            MeshRef::Static(asset) => tables.static_meshes.get(*asset),
            MeshRef::Builtin(kind) => builtins.get(kind),
            _ => None,
        };
        self.mesh_pool.begin();
        self.scatter_select
            .pool_meshes(&self.gpu, &mut self.mesh_pool, mesh_of);
        self.backdrop_select
            .pool_meshes(&self.gpu, &mut self.mesh_pool, mesh_of);
        self.mesh_pool.finish();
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

    /// Fit each directional light's cascades to a world view's camera, or
    /// with `backdrop` (the extent of what it shows) the backdrop cascades
    /// to a backdrop camera, and give the light row the split depths and the
    /// view axis receivers pick a cascade by. A cascade whose view changed
    /// is culled again and re-renders.
    fn fit_cascades(&mut self, camera: &CameraMatrices, backdrop: Option<f32>) {
        let (near, far) = shadows::view_depths(&camera.projection);
        let forward = -camera.view.row(2).truncate();
        let mut fitted = false;
        for index in 0..self.shadows.layers.len() {
            let shadows::LayerSource::Cascade {
                direction,
                distance,
                index: cascade,
                row,
                settings,
                backdrop: in_backdrop,
            } = self.shadows.layers[index].source
            else {
                continue;
            };
            if in_backdrop != backdrop.is_some() {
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
            if layer.view_proj != view_proj {
                layer.view_proj = view_proj;
                layer.stale = true;
                layer.refit = true;
                self.shadows.write_view(&self.gpu.queue, index);
                fitted = true;
            }
            if cascade == 0 {
                // A directional row's position_range and extra.xyz
                // (`rusty::types::Light`).
                let at = u64::from(row) * LIGHT_ROW_FLOATS as u64 * 4;
                self.gpu.queue.write_buffer(
                    &self.lights_buffer,
                    at + 16,
                    bytemuck::cast_slice(&splits),
                );
                self.gpu.queue.write_buffer(
                    &self.lights_buffer,
                    at + 48,
                    bytemuck::cast_slice(&forward.to_array()),
                );
            }
        }
        if fitted {
            self.cull_casters(&HashSet::new(), true);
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
        let dirty_set: std::collections::HashSet<RenderHandle> = dirty.iter().copied().collect();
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
                ))
            });
            let Some(node) = self.tables.nodes.get_mut(&handle) else {
                continue;
            };
            let (world, visible, layer) = match parent_state {
                Some((world, visible, layer)) => {
                    (world * node.local, visible && node.visible, layer)
                }
                None => (node.local, node.visible, node.layer),
            };
            node.world = world;
            node.world_visible = visible;
            node.world_layer = layer;
            if matches!(node.kind, NodeKind::Light(_)) {
                self.tables.lights_dirty = true;
                self.tables.changed_lights.insert(handle);
            }
            let casts = node.shadow_casting.is_cast();
            let parts = node.parts.clone();
            stack.extend(node.children.iter().copied());
            for part in parts {
                self.tables.parts.write(part, &world, visible, layer, casts);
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
        if self.ray_shadows_drawn() && self.traced_world_ready() {
            // Rays trace the brightest casting sun's shadows in the world
            // in place of its cascades; its backdrop cascades stay.
            let brightness = |candidate: &shadows::ShadowCandidate| {
                world_rows[candidate.row as usize][..3]
                    .iter()
                    .copied()
                    .fold(0.0, f32::max)
            };
            let world_cascade = |source: &shadows::LayerSource| match source {
                shadows::LayerSource::Cascade {
                    distance,
                    backdrop: false,
                    ..
                } => Some(*distance),
                _ => None,
            };
            let sun = candidates
                .iter_mut()
                .filter(|candidate| {
                    candidate
                        .layers
                        .iter()
                        .any(|source| world_cascade(source).is_some())
                })
                .reduce(|best, candidate| {
                    if brightness(candidate) > brightness(best) {
                        candidate
                    } else {
                        best
                    }
                });
            self.ray_sun_toward = None;
            if let Some(sun) = sun {
                sun.ray_reach = sun.layers.iter().filter_map(world_cascade).reduce(f32::max);
                self.ray_sun_toward = sun.layers.iter().find_map(|source| match source {
                    shadows::LayerSource::Cascade {
                        direction,
                        backdrop: false,
                        ..
                    } => Some(-*direction),
                    _ => None,
                });
                sun.layers.retain(|source| world_cascade(source).is_none());
            }
        } else {
            self.ray_sun_toward = None;
        }
        rows.extend(backdrop_rows.iter().flatten());
        self.retained_light_rows(&mut rows, ViewLayer::Backdrop, None);
        self.shadow_candidates = candidates;
        self.sun = self.brightest_sun();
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
    fn mark_light_changes(&mut self, changed: &HashSet<RenderHandle>) -> bool {
        let mut marked = self.probes.mark_rig(self.world_rig_rows());
        for &handle in changed {
            let row = self.world_light_row(handle);
            marked |= self.probes.mark_light(handle, row);
        }
        marked
    }

    /// Choose which shadow candidates cast (`shadows::choose`, from the
    /// last world view's eye) and give the casting lights' layers to the
    /// atlas. Each candidate's light row gets its first layer + 1 in
    /// `extra.w`, or 0: in `rows` while they are being built, else written
    /// to the lights buffer, only when the choice changed. Returns whether
    /// a layer changed.
    fn choose_shadows(&mut self, rows: Option<&mut Vec<f32>>) -> bool {
        // The atlas's pages are one texture array's layers.
        let chosen = shadows::choose(
            &self.shadow_candidates,
            self.options.settings.shadow_budget,
            self.gpu.device.limits().max_texture_array_layers,
            self.shadow_eye,
            &self.casting,
        );
        self.shadows_limited = chosen.contains(&false);
        let casting: HashSet<RenderHandle> = self
            .shadow_candidates
            .iter()
            .zip(&chosen)
            .filter(|(_, chosen)| **chosen)
            .map(|(candidate, _)| candidate.light)
            .collect();
        if rows.is_none() && casting == self.casting {
            return false;
        }
        let mut sources = Vec::new();
        let mut firsts = Vec::with_capacity(chosen.len());
        for (candidate, chosen) in self.shadow_candidates.iter().zip(&chosen) {
            firsts.push(if *chosen {
                sources.extend(candidate.layers.iter().copied());
                (sources.len() - candidate.layers.len() + 1) as f32
            } else {
                0.0
            });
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

    /// Each candidate's light row with its first layer + 1 (0 when it does
    /// not cast), and its backdrop copy's row with the first backdrop
    /// cascade + 1: they follow its world cascades.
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
                let (world, cascade) = match (first > 0.0, candidate.ray_reach) {
                    (false, _) => (0.0, 0.0),
                    (true, Some(_)) => (crate::ray_shadows::RAY_SUN, first),
                    (true, None) => (first, first + shadows::CASCADES as f32),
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
        for (handle, mesh) in &self.tables.payload_meshes {
            let Some(slot) = mesh.distance_field.as_ref().and_then(|field| field.slot) else {
                continue;
            };
            let Some(node) = self.tables.nodes.get(handle) else {
                continue;
            };
            if !node.world_visible || node.world_layer != RenderLayer::Scene {
                continue;
            }
            let field = &mesh
                .distance_field
                .as_ref()
                .expect("checked above")
                .field_box;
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
                            let layers = shadows::light_layers(light, &node.world, index);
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
                && !shadows::light_layers(light, &world, 0).is_empty()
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
            let frame = crate::cloud_march::CloudFrame { index };
            pass.set_bind_group(2, self.cloud_march.composite_group(&frame), &[]);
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
        let mut dirty: Vec<u32> = parts.dirty.drain().collect();
        dirty.sort_unstable();
        let uploaded = dirty.len() as u32;
        // The GPU cull reads world bounds beside the rows; a replaced bounds
        // buffer, or one that fell behind while the CPU culled, takes every
        // slot again.
        if !bounds_on_gpu {
            self.culling.bounds_stale();
        } else {
            let slots = parts.meta.len() as u32;
            if self.culling.reserve_bounds(&self.gpu.device, slots) {
                for slot in 0..slots {
                    self.culling.write_bounds(
                        &self.gpu.queue,
                        slot,
                        &parts.state[slot as usize].world_bounds,
                    );
                }
            } else {
                for slot in &dirty {
                    self.culling.write_bounds(
                        &self.gpu.queue,
                        *slot,
                        &parts.state[*slot as usize].world_bounds,
                    );
                }
            }
        }
        // Coalesce consecutive rows into one write each.
        let mut index = 0;
        while index < dirty.len() {
            let start = dirty[index];
            let mut end = start;
            while index + 1 < dirty.len() && dirty[index + 1] == end + 1 {
                index += 1;
                end += 1;
            }
            let floats =
                &parts.gpu[start as usize * PART_ROW_FLOATS..(end as usize + 1) * PART_ROW_FLOATS];
            self.gpu.queue.write_buffer(
                &self.parts_buffer,
                u64::from(start) * row_bytes,
                bytemuck::cast_slice(floats),
            );
            index += 1;
        }
        uploaded
    }

    pub(crate) fn rebind_frame(&mut self) {
        self.frame_bind_group = frame_bind_group(
            &self.gpu.device,
            &self.layouts.frame,
            FrameBindings {
                frame: &self.frame_buffer,
                parts: &self.parts_buffer,
                lights: &self.lights_buffer,
                instances: &self.instances_buffer,
                shadows: &self.shadows,
                sky_light: &self.sky_light,
                clusters: &self.light_clusters.clusters,
                probes: &self.probes,
                cloud_regions: &self.cloud_regions_buffer,
                copies: self.scatter_copies.buffer(),
                temporal: &self.temporal,
            },
        );
        self.caster_bind_group = caster_bind_group(
            &self.gpu.device,
            &self.layouts.casters,
            &self.frame_buffer,
            &self.parts_buffer,
            &self.instances_buffer,
            &self.shadows,
            self.scatter_copies.buffer(),
        );
    }

    /// The world layer's opaque parts are GPU-cull candidates tested against
    /// the occlusion pyramid (`occlusion.rs`).
    fn occludes_parts(&self) -> bool {
        self.options.settings.occlusion_culling
            && self.occlusion.available()
            && self.culling.available()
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
                .flat_map(|layer| layer.casters.ids.iter().chain(&layer.dynamic.ids).copied())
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
                    let candidates = self.candidate_list(opaque, visible_base);
                    self.culling
                        .upload_candidates(&self.gpu, layer, &candidates);
                    (rest, Some(candidates), Some(full))
                }
            }
        } else if gpu_culled {
            // The candidates survive a camera move and a part move; they
            // follow a regroup.
            let candidates = match previous {
                Some(ViewCache {
                    candidates: Some(candidates),
                    frustum: None,
                    regrouped: false,
                    ..
                }) => candidates,
                _ => {
                    let started = crate::Instant::now();
                    let list = batch::opaque_candidates(&self.tables.parts, layer, base);
                    self.batch_time += started.elapsed();
                    uploaded += self.upload_instances(base, &list.ids);
                    let candidates = self.candidate_list(list, visible_base);
                    self.culling
                        .upload_candidates(&self.gpu, layer, &candidates);
                    candidates
                }
            };
            // Scatter runs and blended parts follow the candidates in the list
            // region.
            let blended_base = base + candidates.list.instances();
            let started = crate::Instant::now();
            let list = batch::cpu_list(&self.tables.parts, layer, &frustum, eye, blended_base);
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
    fn candidate_list(&self, list: DrawList, visible_base: u32) -> CandidateList {
        CandidateList::new(
            list,
            visible_base,
            |batch| {
                let (part, ..) = self.drawn_part(batch.part);
                match (part.wireframe, self.pooled(&part.mesh)) {
                    (true, _) => (part.first_index * 2, part.index_count * 2, 0),
                    (false, Some((base_vertex, first_index))) => (
                        first_index + part.first_index,
                        part.index_count,
                        base_vertex as i32,
                    ),
                    (false, None) => (part.first_index, part.index_count, 0),
                }
            },
            |batch| {
                let (part, _, _, features) = self.drawn_part(batch.part);
                batch.pass < batch::Pass::Lines && !part.wireframe && occludes(features)
            },
            // A run shares a pipeline, a material and the buffers it draws
            // from: one mesh, or the static pool.
            |batch| {
                let (part, _, _, features) = self.drawn_part(batch.part);
                (
                    batch.pass,
                    features,
                    part.material.clone(),
                    part.wireframe,
                    (part.wireframe || self.pooled(&part.mesh).is_none())
                        .then(|| part.mesh.clone()),
                )
            },
        )
    }

    /// Draw a candidate list's batches from the GPU cull's arguments: one
    /// multi-draw per run of batches sharing a pipeline, material and
    /// buffers (`CandidateList::runs`): one mesh, or the static pool
    /// (`mesh_pool.rs`), whose places the arguments hold. Neighbouring runs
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
    ) -> (Encoded, u32) {
        let args = self.culling.args(layer);
        let batches = &candidates.list.batches;
        let mut current: Option<&wgpu::RenderPipeline> = None;
        let mut material_bound: Option<&wgpu::BindGroup> = None;
        let mut pool_bound = false;
        let mut encoded = Encoded::default();
        let mut multi_draws = 0;
        // The run being gathered: its batches, and how it binds.
        let mut gathered: Option<std::ops::Range<usize>> = None;
        let mut flush = |pass: &mut wgpu::RenderPass<'_>,
                         gathered: &mut Option<std::ops::Range<usize>>,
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
        let mut gathered_from: Option<Option<MeshRef>> = None;
        for run in &candidates.runs {
            if occluders && !candidates.occludes[run.start] {
                continue;
            }
            let draw = &batches[run.start];
            let (part, mesh, material, features) = self.drawn_part(draw.part);
            if !keep(features) {
                continue;
            }
            let selected = pipeline(draw.pass, features);
            let reads_material = !depth_only || features.caster() != Features::default();
            let drawn_from =
                (part.wireframe || self.pooled(&part.mesh).is_none()).then(|| part.mesh.clone());
            // A run drawing alike continues the gathered one.
            let joins = current.is_some_and(|current| current == selected)
                && material_bound.is_some_and(|bound| !reads_material || bound == material)
                && drawn_from.is_none()
                && gathered_from == Some(None)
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
                material_bound = None;
                encoded.pipeline_binds += 1;
            }
            if material_bound.is_none_or(|bound| reads_material && bound != material) {
                pass.set_bind_group(1, material, &[]);
                material_bound = Some(material);
            }
            if drawn_from.is_none() {
                if !pool_bound {
                    pass.set_vertex_buffer(0, self.static_pool.vertices.slice(..));
                    pass.set_index_buffer(
                        self.static_pool.indices.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pool_bound = true;
                }
            } else {
                let indices = if part.wireframe {
                    mesh.edges.get().expect("a wireframe part's edges")
                } else {
                    &mesh.indices
                };
                mesh.bind_streams(pass);
                pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                pool_bound = false;
            }
            gathered = Some(run.clone());
            gathered_from = Some(drawn_from);
        }
        flush(pass, &mut gathered, &mut encoded);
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

    /// Render each stale shadow layer's casters, or every layer when
    /// presentation time moved and a product's caster stage (which may read
    /// it) draws: the world's layers, or with `backdrop` the backdrop's,
    /// each timed as a pass of its own.
    fn encode_shadows(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: bool,
    ) -> ShadowsEncoded {
        let kind = usize::from(backdrop);
        if !backdrop {
            // Sprites and rigs that cast turn to the light as it fits: a
            // layer whose casters changed is stale. So is one whose splat
            // casters moved or posed.
            self.prepare_sprite_casters();
            self.prepare_splat_casters();
        }
        let ours = |layer: &shadows::ShadowLayer| layer.is_backdrop() == backdrop;
        // Without layers the pass is skipped: its readout starts again
        // rather than keep the times of shadows since turned off.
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
        let selected_shadows =
            !backdrop && self.tables.parts.selecting && self.scatter_select.casts();
        // Selected copies that move with time are timed casters too; the
        // wind moves nothing in still air.
        let wind_blows = self
            .tables
            .environment
            .wind
            .is_some_and(|wind| wind.strength > 0.0);
        let selected_timed = selected_shadows && self.scatter_select.casts_moving(wind_blows);
        let retimed = (self.shadows.timed[kind] || selected_timed)
            && self.shadows.time[kind] != self.presentation_time;
        if !retimed
            && self
                .shadows
                .layers
                .iter()
                .all(|layer| !ours(layer) || !layer.stale)
        {
            return Default::default();
        }
        self.shadows.time[kind] = self.presentation_time;
        self.shadows.timed[kind] = selected_timed
            || self
                .shadows
                .layers
                .iter()
                .any(|layer| ours(layer) && layer.timed);
        let mut drawn = ShadowsEncoded {
            pipelines_created: self.layouts.start_casters(&self.gpu.device),
            ..ShadowsEncoded::default()
        };
        // As time moves, only a layer with timed casters (or the timed
        // selected copies) redraws.
        let redraws = |layer: &shadows::ShadowLayer| {
            ours(layer) && (layer.stale || (retimed && (layer.timed || selected_timed)))
        };
        // A layer with dynamic casters (timed or moved) keeps its static
        // casters' depth in the static cache; so does a layer the selected
        // copies cast into, which redraws as the eye moves (their levels,
        // thinning and fades go by its distance), and a layer sprites or rigs
        // cast into: they redraw as they move and pose, over the static
        // depth. A cascade whose view moved since it last drew renders
        // directly: it refits with the camera, so the cache would hold its
        // depth for one frame only.
        let cached_path = |layer: &shadows::ShadowLayer| {
            (!layer.dynamic.batches.is_empty()
                || !layer.sprites.is_empty()
                || layer.splat_casters
                || selected_shadows)
                && (!layer.is_cascade() || layer.view_proj == layer.drawn_view)
        };
        let generation = if self
            .shadows
            .layers
            .iter()
            .any(|layer| redraws(layer) && cached_path(layer))
        {
            self.shadows
                .ensure_cache(&self.gpu.device, &self.layouts.shadow_restore_layout)
        } else {
            self.shadows.cache_generation
        };
        // The frame's first pass and last pass carry the shadows timer's
        // stamps.
        let rendered: Vec<usize> = (0..self.shadows.layers.len())
            .filter(|&index| redraws(&self.shadows.layers[index]))
            .collect();
        let last = rendered.last().copied();
        let mut begun = false;
        let mut cached = Vec::new();
        for index in rendered {
            let layer = &self.shadows.layers[index];
            drawn.layers += 1;
            let tile = layer.tile;
            let layer_index = index as u32;
            let use_cache = cached_path(layer);
            let token = shadows::CachedStatic {
                tile,
                view_proj: layer.view_proj,
                casters: layer.casters_revision,
                generation,
            };
            let rebuild = use_cache && layer.cached != Some(token);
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
            let casters_into = |pass: &mut wgpu::RenderPass<'_>, list: &batch::DrawList| {
                pass.set_bind_group(0, &self.caster_bind_group, &[]);
                pass.set_bind_group(
                    2,
                    &self.shadows.layer_bind_group,
                    &[ShadowMaps::layer_offset(layer_index)],
                );
                self.draw_depth(pass, &list.batches, |pass, features| {
                    self.layouts.shadow.get(pass, features)
                })
            };
            // Every world layer takes the selected scatter copies that cast,
            // after `casters_into` (whose bindings they draw with); they
            // follow the camera, so never into a static cache.
            let selected_into = |pass: &mut wgpu::RenderPass<'_>| {
                if selected_shadows {
                    self.draw_selected(pass, true, ViewLayer::World, |pass, features| {
                        self.layouts.shadow.get(pass, features)
                    })
                } else {
                    Encoded::default()
                }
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
            if use_cache {
                if rebuild {
                    // The static casters alone, into the layer's cache tile.
                    let mut pass = tile_pass(
                        encoder,
                        self.shadows.cache_page_view(tile.page),
                        tile,
                        stamps(false),
                    );
                    if !tile.is_page() {
                        pass.set_pipeline(&self.layouts.shadow_clear);
                        pass.draw(0..3, 0..1);
                    }
                    drawn.encoded += casters_into(&mut pass, &layer.casters);
                    drawn.casters += layer.casters.drawn();
                    cached.push((index, token));
                }
                // The tile: the static depth restored, the dynamic casters
                // over it.
                if splats {
                    self.splats.project_casters(encoder, index);
                }
                let mut pass = tile_pass(
                    encoder,
                    self.shadows.page_view(tile.page),
                    tile,
                    stamps(ends_frame),
                );
                pass.set_pipeline(&self.layouts.shadow_restore);
                pass.set_bind_group(
                    0,
                    &self
                        .shadows
                        .cache
                        .as_ref()
                        .expect("a static cache")
                        .bind_group,
                    &[],
                );
                pass.draw(0..3, tile.page..tile.page + 1);
                drawn.encoded += casters_into(&mut pass, &layer.dynamic);
                drawn.encoded += selected_into(&mut pass);
                drawn.casters += layer.dynamic.drawn() + sprites_into(&mut pass);
            } else {
                if splats {
                    self.splats.project_casters(encoder, index);
                }
                let mut pass = tile_pass(
                    encoder,
                    self.shadows.page_view(tile.page),
                    tile,
                    stamps(ends_frame),
                );
                if !tile.is_page() {
                    pass.set_pipeline(&self.layouts.shadow_clear);
                    pass.draw(0..3, 0..1);
                }
                drawn.encoded += casters_into(&mut pass, &layer.casters);
                drawn.encoded += casters_into(&mut pass, &layer.dynamic);
                drawn.casters += layer.casters.drawn() + layer.dynamic.drawn();
                drawn.encoded += selected_into(&mut pass);
                drawn.casters += sprites_into(&mut pass);
            }
        }
        for (index, layer) in self.shadows.layers.iter_mut().enumerate() {
            if layer.is_backdrop() != backdrop {
                continue;
            }
            layer.stale = false;
            layer.drawn_view = layer.view_proj;
            if let Some((_, token)) = cached.iter().find(|(at, _)| *at == index) {
                layer.cached = Some(*token);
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

    /// Where a mesh is in the static pool (`mesh_pool.rs`): its base vertex
    /// and first index there.
    fn pooled(&self, mesh: &MeshRef) -> Option<(u32, u32)> {
        match mesh {
            MeshRef::Static(id) => self.static_pool_places.get(*id as usize).copied().flatten(),
            _ => None,
        }
    }

    /// A listed part, its mesh, its material's bind group and the features
    /// it draws with. A listed part is live, and its mesh and material are
    /// defined: their release re-derives the part (`Tables::users`).
    fn drawn_part(&self, part: PartId) -> (&Part, &GpuMesh, &wgpu::BindGroup, Features) {
        let meta = self.tables.parts.meta[part as usize]
            .as_ref()
            .expect("a listed part is live");
        let mesh = self
            .mesh(&meta.mesh)
            .expect("a part's mesh is defined while it draws");
        let material = match &meta.material {
            MaterialRef::Retained(id) => {
                &self
                    .tables
                    .materials
                    .get(*id)
                    .expect("a part's material is defined while it draws")
                    .bind_group
            }
            MaterialRef::Unlit => &self.unlit_material,
            MaterialRef::LitFallback => &self.lit_fallback_material,
        };
        let features = self.tables.parts.state[part as usize].class.features;
        (meta, mesh, material, features)
    }

    /// Draw the scatter selection from the camera's list or the shadows'
    /// (only draws that cast). A run of pooled draws sharing pass, features
    /// and material (`ScatterSelect::pool_meshes`), their arguments side by
    /// side, is one multi-draw from the mesh pool.
    fn draw_selected<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        shadow: bool,
        layer: ViewLayer,
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
    ) -> Encoded {
        let selection = self.selection(layer);
        let draws = &selection.draws;
        let mut current: Option<(batch::Pass, Features)> = None;
        let mut pool_bound = false;
        let mut encoded = Encoded::default();
        let mut index = 0;
        while index < draws.len() {
            let selected = &draws[index];
            if shadow && !selected.casts {
                index += 1;
                continue;
            }
            let mut end = index + 1;
            while selected.pooled
                && end < draws.len()
                && draws[end].run == selected.run
                && (!shadow || draws[end].casts)
            {
                end += 1;
            }
            let state = &self.tables.parts.state[selected.part as usize];
            let (_, mesh, material, features) = self.drawn_part(selected.part);
            let draw_pass = batch::Pass::of(state.class, state.mirrored);
            let features = features | Features::SCATTER_SELECTED;
            if current != Some((draw_pass, features)) {
                pass.set_pipeline(pipeline(draw_pass, features));
                current = Some((draw_pass, features));
                encoded.pipeline_binds += 1;
            }
            pass.set_bind_group(1, material, &[]);
            if selected.pooled {
                if !pool_bound {
                    pass.set_vertex_buffer(0, self.mesh_pool.vertices.slice(..));
                    pass.set_index_buffer(
                        self.mesh_pool.indices.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pool_bound = true;
                }
            } else {
                mesh.bind_streams(pass);
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pool_bound = false;
            }
            let first = if shadow {
                selected.shadow
            } else {
                selected.camera
            };
            let offset = crate::scatter_select::ScatterSelect::args_offset(first);
            let count = (end - index) as u32;
            if count > 1 {
                pass.multi_draw_indexed_indirect(&selection.args, offset, count);
            } else {
                pass.draw_indexed_indirect(&selection.args, offset);
            }
            encoded.draws += 1;
            encoded.draw_calls += 1;
            index = end;
        }
        encoded
    }

    /// Encode a draw list's batches with the pipeline each pass and material
    /// feature set selects.
    fn draw_batches<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
    ) -> Encoded {
        self.draw_list(pass, batches, false, pipeline, |_, _| {})
    }

    /// `draw_batches` for a depth-only pass (shadow casters, the pre-pass,
    /// occluders), whose caster shaders read no material for parts with no
    /// caster features: those keep whatever material is bound.
    fn draw_depth<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
    ) -> Encoded {
        self.draw_list(pass, batches, true, pipeline, |_, _| {})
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
        self.draw_list_from(pass, batches, false, pipeline, bind, bound)
    }

    /// Draw batches, binding only what changes between them: a batch of a
    /// pooled mesh (`mesh_pool.rs`) draws from the static pool's buffers at
    /// its place there, so a run of one pipeline and material binds nothing
    /// between its batches, whatever their meshes, and draws as one
    /// multi-draw over arguments the list writes (`draw_args.rs`). Opaque
    /// lists order batches by material within a pipeline (`batch.rs`).
    fn draw_list<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[batch::Batch],
        depth_only: bool,
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features),
    ) -> Encoded {
        self.draw_list_from(
            pass,
            batches,
            depth_only,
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
        depth_only: bool,
        pipeline: impl Fn(batch::Pass, Features) -> &'a wgpu::RenderPipeline,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features),
        bound: &mut Bound<'a>,
    ) -> Encoded {
        let Bound {
            pipeline: mut current,
            material: mut material_bound,
            pool: mut pool_bound,
        } = *bound;
        let mut encoded = Encoded::default();
        let mut runs = Runs::default();
        for draw in batches {
            let (part, mesh, material, features) = self.drawn_part(draw.part);
            let selected = pipeline(draw.pass, features);
            if current.is_none_or(|current| current != selected) {
                runs.end(self, pass, batches.len(), &mut encoded);
                pass.set_pipeline(selected);
                current = Some(selected);
                bind(pass, features);
                material_bound = None;
                encoded.pipeline_binds += 1;
            }
            let reads_material = !depth_only || features.caster() != Features::default();
            if material_bound.is_none_or(|bound| reads_material && bound != material) {
                runs.end(self, pass, batches.len(), &mut encoded);
                pass.set_bind_group(1, material, &[]);
                material_bound = Some(material);
            }
            encoded.draws += 1;
            let pooled = if part.wireframe {
                None
            } else {
                self.pooled(&part.mesh)
            };
            if let Some((base_vertex, first_index)) = pooled {
                if !pool_bound {
                    pass.set_vertex_buffer(0, self.static_pool.vertices.slice(..));
                    pass.set_index_buffer(
                        self.static_pool.indices.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pool_bound = true;
                }
                runs.add(wgpu::util::DrawIndexedIndirectArgs {
                    index_count: part.index_count,
                    instance_count: draw.instances,
                    first_index: first_index + part.first_index,
                    base_vertex: base_vertex as i32,
                    first_instance: draw.first_instance,
                });
                if self.draw_args.is_none() {
                    runs.end(self, pass, batches.len(), &mut encoded);
                }
                continue;
            }
            runs.end(self, pass, batches.len(), &mut encoded);
            // A wireframe part draws its triangles' edges: two edge indices
            // per triangle index.
            let (indices, range) = if part.wireframe {
                let edges = mesh.edges.get().expect("a wireframe part's edges");
                let (first, count) = (part.first_index * 2, part.index_count * 2);
                (edges, first..first + count)
            } else {
                let (first, count) = (part.first_index, part.index_count);
                (&mesh.indices, first..first + count)
            };
            mesh.bind_streams(pass);
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            pool_bound = false;
            pass.draw_indexed(
                range,
                0,
                draw.first_instance..draw.first_instance + draw.instances,
            );
            encoded.draw_calls += 1;
        }
        runs.end(self, pass, batches.len(), &mut encoded);
        runs.write(self);
        *bound = Bound {
            pipeline: current,
            material: material_bound,
            pool: pool_bound,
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
        let clouds = drawn_clouds(
            self.tables.environment.clouds,
            self.tables.environment.cloud_regions.len(),
        );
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

    /// The scene's fog, as the volumetric fog lights it.
    fn fog_scene(&self) -> crate::volumetric_fog::FogScene<'_> {
        crate::volumetric_fog::FogScene {
            medium: &self.tables.environment.volumetric_fog,
            volumes: &self.tables.environment.fog_volumes,
            regions: &self.tables.environment.fog_regions,
            stirrers: &self.tables.environment.fog_stirrers,
        }
    }

    /// How far the volumetric fog a world view draws reaches, when it draws
    /// some.
    fn volumetric_fog_reach(&self) -> Option<f32> {
        self.volumetric_fog
            .would_draw(self.options.settings.volumetric_fog, &self.fog_scene())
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
        // What the backdrop shows, its parts' bounds and its sprites' and
        // particles' places, by view depth: a box's nearest and farthest depths lie at
        // its corners.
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
            if parts.meta[id].is_some()
                && state.shown
                && ViewLayer::of(state.layer) == ViewLayer::Backdrop
            {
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
        // Backdrop particles, each a point grown by its size (sizes are at
        // most a few times their curve's largest key; double it to be safe).
        for particle in &self.particles.particles {
            if particle.descriptor.backdrop {
                let size = particle
                    .descriptor
                    .size_curve
                    .iter()
                    .fold(0.0f32, |largest, key| largest.max(key.value));
                let radius = Vec3::splat(size.max(0.0) * 2.0);
                reach(particle.position - radius, particle.position + radius);
            }
        }
        let (nearest, farthest) = extent?;
        if farthest <= 0.0 {
            // All of it behind the eye.
            return None;
        }
        let far = farthest * BACKDROP_DEPTH_MARGIN;
        let near = (nearest / BACKDROP_DEPTH_MARGIN).max(far * BACKDROP_NEAR_SHARE);
        let mut projection = world.projection;
        let ratio = far / (near - far);
        projection.z_axis.z = ratio;
        projection.w_axis.z = ratio * near;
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
        let part = parts.state.iter().enumerate().any(|(id, state)| {
            parts.meta[id].is_some()
                && state.shown
                && ViewLayer::of(state.layer) == ViewLayer::Backdrop
        });
        let sprite = || {
            self.tables.sprites.iter().any(|handle| {
                self.tables.nodes.get(handle).is_some_and(|node| {
                    matches!(node.kind, NodeKind::Sprite(_) | NodeKind::PartsRig(_))
                        && node.world_visible
                        && ViewLayer::of(node.world_layer) == ViewLayer::Backdrop
                })
            })
        };
        let particle = || {
            self.particles
                .particles
                .iter()
                .any(|particle| particle.descriptor.backdrop)
        };
        part || sprite() || particle()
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
        // The planes from the projection: z_axis.z is far / (near - far)
        // and w_axis.z that times near.
        let projection = backdrop.camera.projection;
        let (ratio, offset) = (projection.z_axis.z, projection.w_axis.z);
        self.backdrop = Some(crate::BackdropReadout {
            eye: backdrop.camera.eye.to_array(),
            near: offset / ratio,
            far: offset / (ratio + 1.0),
        });
        self.submit_background(view);
        self.fit_cascades(&backdrop.camera, Some(backdrop.extent));
        Some(self.encode_backdrop_view(view, backdrop))
    }

    /// A world view's background by its own camera, submitted before the
    /// next frame uniform replaces its own.
    fn submit_background(&mut self, view: &ViewPass<'_>) {
        let target = view.target.key();
        let sky_index = match self.pipelines.iter().position(|set| set.target == target) {
            Some(index) => index,
            None => {
                self.pipelines
                    .push(self.layouts.pipelines(&self.gpu.device, target));
                self.pipelines.len() - 1
            }
        };
        let bytes = self.frame_uniform(
            &view.drawn_camera(),
            self.lights.world,
            view.target.samples,
            view.viewport.height,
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
    ) {
        if std::mem::replace(&mut self.sky_captured, true) {
            return;
        }
        use crate::sky_light::{
            CaptureState, CAPTURE_FACES, CAPTURE_FORMAT, CAPTURE_SIZE, CAPTURE_VIEWS,
        };
        let on = self
            .tables
            .environment
            .sky_light
            .is_some_and(|sky_light| sky_light.intensity > 0.0);
        let clouds = drawn_clouds(
            self.tables.environment.clouds,
            self.tables.environment.cloud_regions.len(),
        )
        .is_some();
        let wanted = on && (clouds || self.backdrop_shown(camera, camera_id));
        if wanted && !self.sky_capture_ready() {
            return;
        }
        let moving = clouds
            || self
                .particles
                .particles
                .iter()
                .any(|particle| particle.descriptor.backdrop);
        let eye = camera.eye;
        let state = CaptureState {
            eye: eye.to_array(),
            scene: self.scene_generation,
            time: moving.then_some(self.presentation_time),
        };
        let faces = self
            .sky_light
            .capture_faces(&self.gpu, wanted, state, self.sky_source());
        if faces.is_empty() {
            return;
        }
        self.sky_light.begin_capture(&self.gpu);
        let (near, far) = shadows::view_depths(&camera.projection);
        let projection = directx::perspective(std::f32::consts::FRAC_PI_2, 1.0, near, far);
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
        self.sky_light
            .captured_faces(&self.gpu, &mut self.layouts.shaders, faces.end);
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
        let resolved = self.finish.target(&self.gpu, output.0, output.1, 1, true);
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
                let target = ColorTarget {
                    format: HDR_FORMAT,
                    samples: 1,
                    motion: false,
                    guides: false,
                    ray_shadows: false,
                    ray_gi: false,
                    screen_reflections: false,
                };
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
        let area = view.viewport;
        let in_viewport = |pass: &mut wgpu::RenderPass<'_>| {
            pass.set_viewport(
                area.x as f32,
                area.y as f32,
                area.width as f32,
                area.height as f32,
                0.0,
                1.0,
            );
            pass.set_scissor_rect(area.x, area.y, area.width, area.height);
        };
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
        in_viewport(&mut pass);
        if !whole {
            self.compose.clear_viewport(&mut pass, target.format);
        }
        if let (true, true, Some(sky)) = (view.sky, self.sky_panorama, &self.sky_bind_group) {
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_pipeline(&self.pipelines[sky_index].sky);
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
                    pass.set_pipeline(&self.pipelines[sky_index].star_band);
                    pass.draw(0..3, 0..1);
                }
                pass.set_pipeline(&self.pipelines[sky_index].stars);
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
            pass.set_pipeline(&self.pipelines[sky_index].sun);
            pass.draw(0..3, 0..1);
        }
        // The moons over them, under the clouds, each drawn as the instance
        // of its slot.
        if view.sky && self.moon_bind_groups.iter().any(Option::is_some) {
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_pipeline(&self.pipelines[sky_index].moon);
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
        let covered = drawn_clouds(
            self.tables.environment.clouds,
            self.tables.environment.cloud_regions.len(),
        )
        .is_some();
        let volumetric = self.volumetric_clouds_drawn();
        if let (true, true, Some(sky)) = (view.sky, covered, &self.sky_bind_group) {
            // Volumetric clouds march into the view's reduced target first,
            // against its history, which keeps the result.
            let reduced = volumetric.then(|| {
                self.cloud_march.prepare(
                    &self.gpu,
                    &self.layouts.cloud_march,
                    &self.layouts.cloud_composite,
                    view.camera_id,
                    view.viewport,
                    &view.camera,
                    self.options.settings.volumetric_clouds,
                    self.presentation_time,
                    self.reading,
                )
            });
            if let Some(frame) = &reduced {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("render-wgpu clouds march"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: self.cloud_march.target_view(frame),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: self.finish.clouds_writes_between(true, false),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.layouts.cloud_march_pipeline);
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
                pass.set_bind_group(1, sky, &[]);
                pass.set_bind_group(2, self.cloud_march.march_group(frame), &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                if !self.reading {
                    self.cloud_march
                        .keep(encoder, frame, &view.camera, self.presentation_time);
                }
            }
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
            in_viewport(&mut pass);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(1, sky, &[]);
            match &reduced {
                Some(frame) => {
                    pass.set_pipeline(&self.pipelines[sky_index].clouds_composite);
                    pass.set_bind_group(2, self.cloud_march.composite_group(frame), &[]);
                }
                None => pass.set_pipeline(&self.pipelines[sky_index].clouds),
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
        // `view_proj` after a move by the eye, so the world shader projects
        // a vertex's offset from the camera (`rusty::view::projected`);
        // in f64, so the eye's own large coordinates cancel.
        let relative = view_proj.as_dmat4() * DMat4::from_translation(eye.as_dvec3());
        put(at::RELATIVE_VIEW_PROJ, &relative.as_mat4().to_cols_array());
        put(
            at::COUNTS,
            &[lights.count, lights.first, samples, 0].map(f32::from_bits),
        );
        let [finish, fog_color, modes] = finish_uniform(
            self.tables.environment.tone_mapping,
            self.tables.environment.fog,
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
        // The sky's light, once its first build is in.
        let sky_intensity = match self.tables.environment.sky_light {
            Some(sky_light) if self.sky_light.built() => sky_light.intensity,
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
            let [probes, probe_grid] = self.probes.uniform();
            put(at::PROBES, &probes);
            put(at::PROBE_GRID, &probe_grid);
        }
        put(at::WIND, &wind_uniform(self.tables.environment.wind));
        // The cloud layer shades the directional lights (`clouds.wgsl`), and
        // its regions (binding 13).
        let steps = if self.volumetric_clouds_drawn() {
            match self.options.settings.volumetric_clouds {
                render_model::VolumetricCloudsQuality::High => VOLUMETRIC_CLOUD_STEPS[1],
                _ => VOLUMETRIC_CLOUD_STEPS[0],
            }
        } else {
            0.0
        };
        let regions: Vec<render_model::CloudRegionDescriptor> = self
            .tables
            .environment
            .cloud_regions
            .values()
            .take(render_model::CloudRegionDescriptor::MAX_REGIONS)
            .copied()
            .collect();
        let [clouds, cloud_drift, cloud_shape] =
            clouds_uniform(self.tables.environment.clouds, &regions, steps);
        put(at::CLOUDS, &clouds);
        put(at::CLOUD_DRIFT, &cloud_drift);
        put(at::CLOUD_SHAPE, &cloud_shape);
        if !regions.is_empty() {
            let layer = drawn_clouds(self.tables.environment.clouds, regions.len());
            let rows: Vec<[f32; 12]> = regions
                .iter()
                .map(|region| {
                    [
                        region.center[0],
                        region.center[1],
                        region.radius,
                        region.coverage,
                        region.drift[0],
                        region.drift[1],
                        region.darkness,
                        0.0,
                        region_thickness(region, layer),
                        region.kind.profile(),
                        0.0,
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
        put(
            at::WEATHER,
            &[
                wetness.wetness,
                wetness.puddles,
                snow.amount,
                snow.texels_per_metre,
            ],
        );
        put(at::SNOW_COLOR, &snow.color);
        // The puddles' ice, and the screen reflection's march
        // (`rusty::scene_reflection`).
        let (steps, reach) = self.screen_reflection_march().unwrap_or((0, 0.0));
        put(at::WATER, &[wetness.frozen, steps as f32, reach]);
        put(at::BACKDROP, &backdrop.unwrap_or_default());
        bytes
    }

    /// Encode and submit one view pass. Each pass writes the frame uniform
    /// and submits on its own, so passes with different cameras never share
    /// one uniform write.
    pub(crate) fn encode_view(&mut self, view: ViewPass<'_>) -> ViewStats {
        let world_layer = view.layer == ViewLayer::World;
        let lights = match view.layer {
            ViewLayer::World => self.lights.world,
            ViewLayer::Viewmodel => self.lights.viewmodel,
            ViewLayer::Backdrop => self.lights.backdrop,
        };
        // Under Ray Reconstruction the background draws at output size, by
        // the unjittered camera: RR takes only what the world drew.
        let background = view.reconstruct.map(|reconstruct| ViewPass {
            target: reconstruct.target,
            viewport: reconstruct.area,
            camera: view.camera,
            layer: view.layer,
            start: view.start,
            clear: view.clear,
            sky: view.sky,
            backdrop: view.backdrop,
            camera_id: view.camera_id,
            overlays: None,
            jitter: None,
            motion: None,
            reconstruct: None,
            render_scale: 1.0,
        });
        // A budget, or the device's atlas pages where they left a light out,
        // chooses casting lights near the first world view of each frame,
        // before its backdrop's shadows draw with them.
        if world_layer
            && (self.options.settings.shadow_budget.is_some() || self.shadows_limited)
            && !self.shadows_chosen
        {
            self.shadows_chosen = true;
            self.shadow_eye = view.camera.eye;
            if self.choose_shadows(None) {
                self.cull_casters(&HashSet::new(), false);
            }
        }
        // A world view's backdrop draws first, with the background, in
        // submissions of its own.
        let backdrop = if world_layer {
            self.encode_backdrop(background.as_ref().unwrap_or(&view))
        } else {
            None
        };
        if let Some(background) = background.as_ref().filter(|_| backdrop.is_none()) {
            self.submit_background(background);
        }
        let view_proj = view.camera.view_proj;
        let eye = view.camera.eye;
        if world_layer {
            self.fit_cascades(&view.camera, None);
            // The ray scene's TLAS, from the frame's first world view, and
            // what the traced shadows bind beside it.
            self.build_ray_tlas(eye);
            self.bind_ray_shadows(view.jitter.is_some());
        }
        // A world view whose sun's shadows rays trace draws its opaque
        // depth again at full size, traces a mask from it, and binds both
        // (`ray_shadows.rs`).
        let size = (view.target.width, view.target.height);
        let ray_mask = match self.ray_sun_toward {
            Some(toward) if world_layer => {
                self.prepare_ray_mask(size, &view_proj, eye, toward, view.viewport)
            }
            _ => false,
        };
        let ray_shadows = self
            .ray_shadows
            .as_ref()
            .and_then(|shadows| shadows.world_group(size))
            .filter(|_| ray_mask)
            .cloned();
        // A world view under global illumination draws direct light alone
        // while rays trace, and its light joins between the pass's halves.
        let ray_gi = match view
            .motion
            .as_ref()
            .and_then(crate::motion::MotionPass::guides)
        {
            Some(guides) if world_layer && self.ray_gi_draws(view.target.samples) => self
                .prepare_ray_gi(
                    size,
                    &view.drawn_camera().view_proj,
                    eye,
                    view.viewport,
                    crate::ray_gi::ViewSurfaces {
                        depth: view.target.depth,
                        guides,
                        motion: view
                            .motion
                            .as_ref()
                            .map(crate::motion::MotionPass::resolved)
                            .expect("guides draw beside motion"),
                    },
                ),
            _ => false,
        };
        if let Some(gi) = self.ray_gi.as_mut().filter(|_| world_layer && !ray_gi) {
            gi.skipped();
        }
        let instances_uploaded = self.update_view_list(&view_proj, eye, view.layer);
        // The world, sprites and particles draw into the view's HDR target,
        // with the view's depth and its samples; the background and the
        // finished world into the view's own image, single-sample.
        let target = view.target.key();
        let hdr_format = ColorTarget {
            format: HDR_FORMAT,
            samples: view.target.samples,
            motion: view.motion.is_some(),
            guides: view
                .motion
                .as_ref()
                .is_some_and(|motion| motion.guides.is_some()),
            ray_shadows: ray_shadows.is_some(),
            ray_gi,
            // Reflecting materials march the view's copy of the opaque
            // scene (`water.rs`) where the device binds it.
            screen_reflections: self.screen_reflection_march().is_some()
                && self.layouts.reflect.is_some(),
        };
        // Rigs placed in the viewport draw after the finish, into the image
        // it finished, one sample a pixel; a primary pass's beside the
        // frame's motion target when a temporal stage reads that image,
        // marking its reactive mask as labels do (`labels.rs`).
        let finished_motion = self
            .temporal
            .single_sample_target()
            .filter(|_| view.motion.is_some() && view.reconstruct.is_none())
            .cloned();
        let finished_format = ColorTarget {
            motion: finished_motion.is_some(),
            ..view.reconstruct.map_or(view.target, |r| r.target).key()
        };
        let effects = self.prepare_effects(&view, hdr_format, finished_format);
        let slot = view.layer as usize;
        // Ray Reconstruction would take lines for its picture: they draw
        // after it.
        let overlay_lines = view
            .overlays
            .filter(|_| view.reconstruct.is_none())
            .map_or(0, |key| self.overlays.lines(view.layer, key));
        if overlay_lines > 0 {
            self.overlays.ensure_pipelines(&self.gpu.device, hdr_format);
            // Lines draw with the unjittered camera (`motion.rs`).
            self.overlays
                .write_camera(&self.gpu.queue, &view.camera.view_proj);
        }
        // With GPU culling the opaque parts are candidates, not in the list;
        // a backdrop's selected copies are in neither.
        let backdrop_copies = view.layer == ViewLayer::Backdrop
            && self.tables.parts.selecting
            && !self.backdrop_select.draws.is_empty();
        if !world_layer
            && !backdrop_copies
            && overlay_lines == 0
            && effects.draws() == 0
            && self.views[slot].as_ref().is_none_or(|cache| {
                cache.list.batches.is_empty()
                    && cache
                        .candidates
                        .as_ref()
                        .is_none_or(|candidates| candidates.list.batches.is_empty())
            })
        {
            return ViewStats {
                instances_uploaded,
                sprite_candidates: effects.sprite_candidates,
                ..ViewStats::default()
            };
        }
        let bytes = self.frame_uniform(
            &view.drawn_camera(),
            lights,
            view.target.samples,
            view.viewport.height,
            view.backdrop,
        );
        // The cluster fields follow once the view's clusters are encoded.
        self.gpu.queue.write_buffer(&self.frame_buffer, 0, &bytes);
        if let Some(motion) = &view.motion {
            self.temporal.write(&self.gpu, motion);
        }

        // Format and sample count: every pipeline drawing here must match.
        let pipeline_set = |pipelines: &mut Vec<Pipelines>, layouts: &Layouts, key| match pipelines
            .iter()
            .position(|set| set.target == key)
        {
            Some(index) => index,
            None => {
                pipelines.push(layouts.pipelines(&self.gpu.device, key));
                pipelines.len() - 1
            }
        };
        let format_index = pipeline_set(&mut self.pipelines, &self.layouts, hdr_format);
        let sky_index = pipeline_set(&mut self.pipelines, &self.layouts, target);
        // A target a layer first draws into, not named before
        // (`name_world_targets`), makes every known variant of the layer.
        let mut pipelines_created = self.layouts.draw_world_on(
            &self.gpu.device,
            &mut self.pipelines[format_index],
            view.layer,
        );
        // A world view's occlusion: its depth pre-pass draws the opaque
        // batches with the pre-pass pipelines, which compile like the
        // caster pipelines.
        let occlusion = if world_layer {
            // Rays occlude once a TLAS is built; the raster path until then
            // and on a device that refuses them.
            let mut options = self.options;
            let traceable = self
                .ray_shadows
                .as_ref()
                .is_some_and(crate::ray_shadows::RayShadows::traceable);
            if !traceable && options.ambient_occlusion_path() == AmbientOcclusionPath::RayTraced {
                options.settings.ambient_occlusion = AmbientOcclusionMode::ScreenSpace;
            }
            self.ambient_occlusion.begin_view(
                &self.gpu,
                &options,
                (view.target.width, view.target.height),
                view.viewport,
                &view.camera,
                &self.distance_fields,
            )
        } else {
            None
        };
        let culled = self.views[slot]
            .as_ref()
            .expect("view list is current")
            .candidates
            .is_some();
        // The world's or the backdrop's selected scatter copies, and whether
        // a world view first draws its opaque depth to drop what is hidden
        // behind it (`occlusion.rs`): its culled parts, drawing the occluders
        // the cull selects, or else its selected copies, drawing the CPU
        // list's opaque parts.
        let selected = matches!(view.layer, ViewLayer::World | ViewLayer::Backdrop)
            && self.tables.parts.selecting
            && !self.selection(view.layer).draws.is_empty();
        let occluding_parts = culled && world_layer && self.occludes_parts();
        let occluding = !occluding_parts
            && selected
            && world_layer
            && self.options.settings.occlusion_culling
            && self.occlusion.available();
        let prepass_batches: Vec<batch::Batch> = if occlusion.is_some() || occluding || ray_mask {
            pipelines_created += self.layouts.start_prepass(&self.gpu.device);
            // The CPU list's opaque batches: every one, or with GPU culling
            // its scatter runs beside the culled candidates.
            let cache = self.views[slot].as_ref().expect("view list is current");
            cache
                .list
                .batches
                .iter()
                .copied()
                .filter(|draw| draw.pass < batch::Pass::Lines)
                .collect()
        } else {
            Vec::new()
        };
        // The occluders (`occlusion.rs`): the opaque batches other than
        // scatter copies whose materials keep every sample they cover, at the
        // world pass's samples per pixel. A product shader's shade stage may
        // discard, so its materials never occlude.
        let occluders: Vec<batch::Batch> = if occluding {
            let samples = view.target.samples;
            let occluders: Vec<batch::Batch> = prepass_batches
                .iter()
                .copied()
                .filter(|draw| occludes(self.tables.parts.state[draw.part as usize].class.features))
                .collect();
            // The list groups batches by pass and features: each set once.
            let mut prepared = None;
            for draw in &occluders {
                let features = self.tables.parts.state[draw.part as usize].class.features;
                if prepared == Some((features, draw.pass)) {
                    continue;
                }
                prepared = Some((features, draw.pass));
                pipelines_created += u32::from(self.layouts.prepare_occluder(
                    &self.gpu.device,
                    features,
                    draw.pass,
                    samples,
                ));
            }
            occluders
        } else {
            Vec::new()
        };
        if occluding_parts {
            let samples = view.target.samples;
            let candidates = self.views[slot]
                .as_ref()
                .and_then(|cache| cache.candidates.as_ref())
                .expect("culled view has candidates");
            let mut prepared = None;
            for draw in candidates
                .runs
                .iter()
                .filter(|run| candidates.occludes[run.start])
                .map(|run| &candidates.list.batches[run.start])
            {
                let features = self.tables.parts.state[draw.part as usize].class.features;
                if prepared == Some((features, draw.pass)) {
                    continue;
                }
                prepared = Some((features, draw.pass));
                pipelines_created += u32::from(self.layouts.prepare_occluder(
                    &self.gpu.device,
                    features,
                    draw.pass,
                    samples,
                ));
            }
        }
        let whole = view.start == PassStart::Target;
        if world_layer {
            // Ghost plates snap per view; a view is known by its viewport.
            let area = view.viewport;
            let key = (u64::from(area.x) << 48)
                ^ (u64::from(area.y) << 32)
                ^ (u64::from(area.width) << 16)
                ^ u64::from(area.height);
            self.select_ghost_sectors(eye, key, hdr_format);
        }
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu view"),
            });
        if occlusion.is_some() || occluding || occluding_parts || ray_mask {
            self.shadows.write_camera(&self.gpu.queue, &view_proj);
        }
        // The GPU cull writes the opaque visible runs and indirect arguments
        // every pass, before anything draws them. With occlusion, it first
        // selects the parts it last found visible, which the view draws
        // depth-only at this camera and reduces to the pyramid the cull then
        // tests against (`occlusion.rs`).
        if culled {
            let candidates = self.views[slot]
                .as_ref()
                .and_then(|cache| cache.candidates.as_ref())
                .expect("culled view has candidates");
            if occluding_parts {
                let samples = view.target.samples;
                self.occlusion.prepare_depth(
                    &self.gpu,
                    (view.target.width, view.target.height),
                    samples,
                );
                self.culling.encode_occluders(
                    &self.gpu,
                    &mut encoder,
                    &self.instances_buffer,
                    view.layer,
                    candidates,
                    &view_proj,
                );
                self.occlusion
                    .encode_depth(&mut encoder, view.viewport, |pass| {
                        let camera_offset = ShadowMaps::layer_offset(self.shadows.camera_slot());
                        pass.set_bind_group(0, &self.caster_bind_group, &[]);
                        pass.set_bind_group(2, &self.shadows.layer_bind_group, &[camera_offset]);
                        self.draw_batches_indirect(
                            pass,
                            view.layer,
                            candidates,
                            true,
                            true,
                            |_| true,
                            |pass, features| self.layouts.prepass.sampled(pass, features, samples),
                        );
                    });
                self.occlusion
                    .build(&self.gpu, &mut encoder, view.viewport, true);
            }
            self.culling.encode(
                &self.gpu,
                &mut encoder,
                &self.instances_buffer,
                view.layer,
                candidates,
                &view_proj,
                if occluding_parts {
                    self.occlusion.occluders()
                } else {
                    None
                },
            );
        } else {
            self.culling.skipped(view.layer);
        }
        // The opaque non-scatter batches depth-only, with the pre-pass
        // pipelines and the camera in the shadow matrices' camera slot.
        let draw_opaque = |this: &Self, pass: &mut wgpu::RenderPass<'_>| {
            let camera_offset = ShadowMaps::layer_offset(this.shadows.camera_slot());
            pass.set_bind_group(0, &this.caster_bind_group, &[]);
            pass.set_bind_group(2, &this.shadows.layer_bind_group, &[camera_offset]);
            if let Some(candidates) = this.views[slot]
                .as_ref()
                .and_then(|cache| cache.candidates.as_ref())
            {
                this.draw_batches_indirect(
                    pass,
                    view.layer,
                    candidates,
                    true,
                    false,
                    |_| true,
                    |pass, features| this.layouts.prepass.get(pass, features),
                );
            }
            this.draw_depth(pass, &prepass_batches, |pass, features| {
                this.layouts.prepass.get(pass, features)
            });
        };
        if occluding {
            let samples = view.target.samples;
            self.occlusion.prepare_depth(
                &self.gpu,
                (view.target.width, view.target.height),
                samples,
            );
            self.occlusion
                .encode_depth(&mut encoder, view.viewport, |pass| {
                    let camera_offset = ShadowMaps::layer_offset(self.shadows.camera_slot());
                    pass.set_bind_group(0, &self.caster_bind_group, &[]);
                    pass.set_bind_group(2, &self.shadows.layer_bind_group, &[camera_offset]);
                    self.draw_depth(pass, &occluders, |pass, features| {
                        self.layouts.prepass.sampled(pass, features, samples)
                    });
                });
            self.occlusion
                .build(&self.gpu, &mut encoder, view.viewport, false);
        } else if world_layer && !occluding_parts {
            self.occlusion.skipped();
        }
        // The world's scatter runs, copy by copy, before anything draws them
        // (`scatter_select.rs`).
        if selected && world_layer {
            // `update_view_list` reserved the selection's region.
            let base = self.selection_base();
            self.scatter_select.encode(
                &self.gpu,
                &mut encoder,
                [
                    &self.parts_buffer,
                    self.scatter_copies.buffer(),
                    &self.instances_buffer,
                ],
                base,
                &view_proj,
                eye,
                // Copies cast only where a world shadow layer reaches.
                if self.options.settings.shadows {
                    self.shadows
                        .layers
                        .iter()
                        .filter_map(shadows::ShadowLayer::copy_reach)
                        .collect()
                } else {
                    Vec::new()
                },
                if occluding || occluding_parts {
                    self.occlusion.occluders()
                } else {
                    None
                },
            );
            // A fixed layer the copies cast into follows the shadows' list
            // as the eye moves; the cascades refit with the camera anyway.
            if self.scatter_select.eye_moved() && self.scatter_select.casts() {
                for layer in &mut self.shadows.layers {
                    if !layer.is_cascade() {
                        layer.stale = true;
                    }
                }
            }
        }
        // The backdrop's, from its camera, after the world's entries; they
        // cast into no shadow layer and are tested against no occluders.
        if selected && view.layer == ViewLayer::Backdrop {
            let base = self.selection_base() + self.scatter_select.entries;
            self.backdrop_select.encode(
                &self.gpu,
                &mut encoder,
                [
                    &self.parts_buffer,
                    self.scatter_copies.buffer(),
                    &self.instances_buffer,
                ],
                base,
                &view_proj,
                eye,
                Vec::new(),
                None,
            );
        }
        let shadows = match view.layer {
            ViewLayer::World => self.encode_shadows(&mut encoder, false),
            ViewLayer::Backdrop => self.encode_shadows(&mut encoder, true),
            ViewLayer::Viewmodel => Default::default(),
        };
        if let Some(occlusion) = &occlusion {
            self.ambient_occlusion
                .encode_prepass(&mut encoder, occlusion, |pass| {
                    draw_opaque(self, pass);
                    if selected {
                        self.draw_selected(pass, false, view.layer, |pass, features| {
                            self.layouts.prepass.get(pass, features)
                        });
                    }
                });
            if occlusion.path() == AmbientOcclusionPath::DistanceField {
                self.gather_field_entries();
                let (_, entries) = self.field_entries.as_ref().expect("gathered above");
                self.distance_fields.begin_view(
                    &self.gpu,
                    &view.camera,
                    occlusion.region(),
                    entries,
                );
            }
            if occlusion.path() == AmbientOcclusionPath::RayTraced {
                let (depth, raw) = self.ambient_occlusion.view_textures(occlusion);
                let (depth, raw) = (depth.clone(), raw.clone());
                self.prepare_ray_occlusion(
                    &view_proj,
                    eye,
                    self.options.settings.ambient_occlusion_radius,
                    occlusion.region(),
                    &depth,
                    &raw,
                );
            }
            let (rays, region) = (&self.ray_shadows, occlusion.region());
            self.ambient_occlusion.encode(
                &self.gpu,
                &mut encoder,
                occlusion,
                &self.distance_fields,
                |encoder, writes| {
                    rays.as_ref()
                        .map_or(0, |rays| rays.encode_occlusion(encoder, region, writes))
                },
            );
        }
        if ray_mask {
            let shadows = self.ray_shadows.as_ref().expect("prepared above");
            let depth = shadows.mask_depth(size).expect("prepared above");
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("render-wgpu ray mask depth"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: shadows
                        .timer()
                        .and_then(|timer| timer.render_writes_between(true, false)),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let area = view.viewport;
                pass.set_viewport(
                    area.x as f32,
                    area.y as f32,
                    area.width as f32,
                    area.height as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(area.x, area.y, area.width, area.height);
                draw_opaque(self, &mut pass);
                if selected {
                    self.draw_selected(&mut pass, false, view.layer, |pass, features| {
                        self.layouts.prepass.get(pass, features)
                    });
                }
            }
            self.encode_ray_mask(&mut encoder, size, view.viewport);
        }
        let area = view.viewport;
        let in_viewport = |pass: &mut wgpu::RenderPass<'_>| {
            pass.set_viewport(
                area.x as f32,
                area.y as f32,
                area.width as f32,
                area.height as f32,
                0.0,
                1.0,
            );
            pass.set_scissor_rect(area.x, area.y, area.width, area.height);
        };
        if world_layer && backdrop.is_none() && view.reconstruct.is_none() {
            self.encode_background(&mut encoder, &view, sky_index);
        }
        // Under a motion target the world pass writes the sky's motion
        // where it leaves the sky (or its backdrop) open (`motion.rs`).
        // The clouds the view's background drew, by the world's camera
        // with or without a backdrop.
        let sky_clouds = self.sky_clouds;
        let sky_motion = world_layer && view.sky && view.motion.is_some();
        if sky_motion {
            pipelines_created += u32::from(self.layouts.prepare_sky_motion(
                &self.gpu.device,
                &mut self.pipelines[format_index],
                sky_clouds.index(),
            ));
        }
        // Bloom spreads the world's light; auto exposure adapts at the first
        // world view of a frame. Both read the world resolved.
        let bloom = self
            .tables
            .environment
            .bloom
            .filter(|bloom| world_layer && bloom.intensity > 0.0);
        let auto_exposure = self.tables.environment.auto_exposure;
        if auto_exposure.is_none() {
            self.finish.post.reset_exposure();
        }
        // A reading takes the exposure the output adapted to, and moves it
        // on no further.
        let adapting =
            auto_exposure.filter(|_| world_layer && !self.exposure_adapted && !self.reading);
        // Sun shafts stream from the sun's place in the view: its uv, how
        // far the rays reach and their strength.
        let shafts = self
            .tables
            .environment
            .sun_shafts
            .filter(|shafts| world_layer && shafts.intensity > 0.0)
            .and_then(|shafts| {
                let (uv, fade) = sun_in_view(self.sky_sun()?.toward, &view_proj)?;
                let length = if shafts.length > 0.0 {
                    shafts.length
                } else {
                    crate::post::DEFAULT_SHAFT_LENGTH
                };
                Some((uv, length, shafts.intensity * fade))
            });
        // The sun's glow for bloom: drawn for a world view, or for its
        // backdrop, which then covers it (resolved to be read).
        let glow = self.sun_glow_wanted()
            && match view.layer {
                ViewLayer::World => view.sky,
                ViewLayer::Backdrop => true,
                ViewLayer::Viewmodel => false,
            };
        let size = (view.target.width, view.target.height, view.target.samples);
        let hdr = self.finish.target(
            &self.gpu,
            size.0,
            size.1,
            size.2,
            bloom.is_some() || adapting.is_some() || shafts.is_some() || glow,
        );
        // A world pass's lights are binned into clusters when the host asks
        // and the device can; the viewmodel's few lights loop. So does a
        // world pass with no ranged light to bin: every fragment sees every
        // light anyway, and the loop reads no cluster.
        let clusters = if world_layer && self.options.settings.clustered_lighting {
            if self.global_lights > CLUSTER_CAPACITY {
                self.light_clusters.looped(self.global_lights);
                ClusterUniform::LOOP
            } else if lights.count <= self.global_lights {
                self.light_clusters.unranged(lights.count);
                ClusterUniform::LOOP
            } else {
                self.light_clusters.encode(
                    &self.gpu,
                    &mut encoder,
                    &self.lights_buffer,
                    &view.camera,
                    lights,
                )
            }
        } else {
            if world_layer {
                self.light_clusters.skipped();
            }
            ClusterUniform::LOOP
        };
        let mut cluster_bytes = Vec::with_capacity(32);
        for value in clusters.grid {
            cluster_bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in clusters.depth {
            cluster_bytes.extend_from_slice(&value.to_le_bytes());
        }
        self.gpu.queue.write_buffer(
            &self.frame_buffer,
            4 * frame_float::CLUSTER_GRID as u64,
            &cluster_bytes,
        );
        // Grid rigs draw smooth into their scratch regions, lit as the
        // world pass lights them, before it cuts them into blocks.
        self.effects.encode_grid(
            &mut encoder,
            &self.frame_bind_group,
            &effects,
            view.viewport,
        );
        // Splat instances take their places among the blended draws; their
        // runs draw into layers between the opaque and blended passes.
        let splat_instances = if self.splats.draws() {
            self.splat_instances(view.layer, &view_proj, eye, true)
        } else {
            Vec::new()
        };
        if !splat_instances.is_empty() {
            let lit = splat_instances
                .iter()
                .any(|instance| instance.light.is_some());
            self.splats
                .prepare_target(&self.gpu.device, hdr_format, lit);
        }
        let pipelines = &self.pipelines[format_index];
        let cache = self.views[slot].as_ref().expect("view list is current");
        let list = &cache.list;
        let candidates = cache.candidates.as_ref();
        let mut multi_draws = 0;
        let parts;
        // Solid sprites draw between the world's opaque and blended parts.
        let batches = &list.batches;
        let blend_start = batches
            .iter()
            .position(|batch| batch.pass >= batch::Pass::Blend)
            .unwrap_or(batches.len());
        // A water surface among the blended parts reads the opaque depth:
        // the pass splits there, the depth copied between its halves.
        let (water, reads_scene) = water::WaterScene::wanted(
            batches[blend_start..]
                .iter()
                .map(|batch| self.tables.parts.state[batch.part as usize].class.features),
        );
        // The opaque colour too where a water reads it or the view reflects
        // in its water.
        let scene_color = water && (reads_scene || self.screen_reflection_march().is_some());
        // Reflecting opaque parts draw after a copy of the rest of the
        // opaque pass, which they read (`water.rs`, `rusty::scene_reflection`).
        let reflects = |features: Features| {
            crate::pipelines::compiled(hdr_format, features, batch::Pass::Opaque)
                .contains(Features::SCREEN_REFLECTION)
        };
        let part_reflects = |part: crate::tables::PartId| {
            reflects(self.tables.parts.state[part as usize].class.features)
        };
        let reflecting = hdr_format.screen_reflections
            && (batches[..blend_start]
                .iter()
                .any(|batch| part_reflects(batch.part))
                || candidates.is_some_and(|candidates| {
                    candidates
                        .list
                        .batches
                        .iter()
                        .any(|batch| part_reflects(batch.part))
                }));
        let (opaque_batches, reflecting_batches): (Vec<batch::Batch>, Vec<batch::Batch>) =
            if reflecting {
                batches[..blend_start]
                    .iter()
                    .cloned()
                    .partition(|batch| !part_reflects(batch.part))
            } else {
                (Vec::new(), Vec::new())
            };
        let opaque_batches = if reflecting {
            &opaque_batches[..]
        } else {
            &batches[..blend_start]
        };
        let blended = self.blended_order(&batches[blend_start..], &effects, eye, &splat_instances);
        self.splats.refused_instances(blended.refused);
        let split = water || ray_gi || !blended.runs.is_empty() || reflecting;
        // The HDR colour, and the motion target beside it when there is one,
        // and the guide targets after it.
        let attached = 1 + view
            .motion
            .as_ref()
            .map_or(0, crate::motion::MotionPass::attached);
        {
            let [diffuse, specular, normal] = view
                .motion
                .as_ref()
                .map_or([None, None, None], |motion| motion.guide_attachments(whole));
            let attachments = [
                Some(wgpu::RenderPassColorAttachment {
                    view: &hdr.color,
                    depth_slice: None,
                    resolve_target: hdr.resolve.as_ref(),
                    ops: wgpu::Operations {
                        load: if whole {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                }),
                view.motion.as_ref().map(|motion| motion.attachment(whole)),
                diffuse,
                specular,
                normal,
            ];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(match view.layer {
                    ViewLayer::World => "render-wgpu world",
                    ViewLayer::Viewmodel => "render-wgpu viewmodel",
                    ViewLayer::Backdrop => "render-wgpu backdrop",
                }),
                color_attachments: &attachments[..attached],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: view.target.depth,
                    depth_ops: Some(wgpu::Operations {
                        // A viewmodel pass breaks depth here, and a world
                        // pass clears its backdrop's.
                        load: if whole {
                            wgpu::LoadOp::Clear(1.0)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: self.finish.layer_writes_between(view.layer, true, !split),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            in_viewport(&mut pass);
            if !whole {
                // A viewport of a shared HDR target clears with a triangle,
                // depth included unless the pass keeps it.
                self.finish.clear_viewport(
                    &self.gpu.device,
                    &mut pass,
                    view.target.samples,
                    view.start != PassStart::KeepDepth,
                    view.motion.as_ref().map(|motion| motion.clear),
                    hdr_format.guides,
                );
            }
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            let occlusion_bind_group = self.ambient_occlusion.apply_bind_group(occlusion.as_ref());
            pass.set_bind_group(2, occlusion_bind_group, &[]);
            // World views lay the decals; nothing else binds group 3.
            pass.set_bind_group(3, self.decals.bind_group(world_layer), &[]);
            // A world view whose sun's shadows rays trace binds them in 4.
            if let Some(ray_shadows) = &ray_shadows {
                pass.set_bind_group(4, ray_shadows, &[]);
            }
            let mut encoded = match candidates {
                Some(candidates) => {
                    let (encoded, runs) = self.draw_batches_indirect(
                        &mut pass,
                        view.layer,
                        candidates,
                        false,
                        false,
                        |features| !reflecting || !reflects(features),
                        |pass, features| pipelines.get(pass, features),
                    );
                    multi_draws = runs;
                    // The scatter runs the CPU lists beside the candidates.
                    let mut encoded = encoded;
                    encoded += self.draw_batches(&mut pass, opaque_batches, |pass, features| {
                        pipelines.get(pass, features)
                    });
                    encoded
                }
                None => self.draw_batches(&mut pass, opaque_batches, |pass, features| {
                    pipelines.get(pass, features)
                }),
            };
            if selected {
                encoded += self.draw_selected(&mut pass, false, view.layer, |pass, features| {
                    pipelines.get(pass, features)
                });
            }
            if world_layer {
                encoded.draws += self.draw_ghost_plates(&mut pass, hdr_format);
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
            }
            // The sky's motion at the far plane, after the opaque world and
            // before what blends over it.
            if let Some(pipeline) = pipelines
                .sky_motion(sky_clouds.index())
                .filter(|_| sky_motion)
            {
                pass.set_pipeline(pipeline);
                if let (SkyClouds::Flat | SkyClouds::Marched(_), Some(sky)) =
                    (sky_clouds, &self.sky_bind_group)
                {
                    pass.set_bind_group(1, sky, &[]);
                }
                if let SkyClouds::Marched(index) = sky_clouds {
                    let frame = crate::cloud_march::CloudFrame { index };
                    pass.set_bind_group(2, self.cloud_march.composite_group(&frame), &[]);
                }
                pass.draw(0..3, 0..1);
                pass.set_bind_group(2, self.ambient_occlusion.apply_bind_group(None), &[]);
            }
            // Blended parts are not in the pre-pass's depth, so the occlusion
            // under them belongs to what they cover: they draw without it.
            if occlusion.is_some() {
                pass.set_bind_group(2, self.ambient_occlusion.apply_bind_group(None), &[]);
            }
            self.effects
                .draw_solid_sprites(&mut pass, hdr_format, &effects);
            if split {
                drop(pass);
                if reflecting {
                    // The opaque scene so far, which the reflecting parts
                    // march, then those parts over it in a pass of their own.
                    self.water
                        .capture(&self.gpu, &mut encoder, &view.target, Some(&hdr.color));
                    let reflect_group = self.water.reflect_bind_group(
                        &self.gpu,
                        self.layouts
                            .reflect
                            .as_ref()
                            .expect("a reflecting device's layout"),
                        self.ambient_occlusion.apply_entries(occlusion.as_ref()),
                    );
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("render-wgpu world reflecting"),
                        color_attachments: &kept(&hdr, view.motion.as_ref())[..attached],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: view.target.depth,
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
                    in_viewport(&mut pass);
                    pass.set_bind_group(0, &self.frame_bind_group, &[]);
                    pass.set_bind_group(2, &reflect_group, &[]);
                    pass.set_bind_group(3, self.decals.bind_group(world_layer), &[]);
                    if let Some(ray_shadows) = &ray_shadows {
                        pass.set_bind_group(4, ray_shadows, &[]);
                    }
                    if let Some(candidates) = candidates {
                        let (reflected, runs) = self.draw_batches_indirect(
                            &mut pass,
                            view.layer,
                            candidates,
                            false,
                            false,
                            reflects,
                            |pass, features| pipelines.get(pass, features),
                        );
                        multi_draws += runs;
                        encoded += reflected;
                    }
                    encoded +=
                        self.draw_batches(&mut pass, &reflecting_batches, |pass, features| {
                            pipelines.get(pass, features)
                        });
                }
                if ray_gi {
                    let rays = self
                        .ray_shadows
                        .as_ref()
                        .and_then(crate::ray_shadows::RayShadows::trace_group);
                    if let (Some(gi), Some(rays)) = (self.ray_gi.as_mut(), rays) {
                        gi.encode(&mut encoder, &self.frame_bind_group, rays);
                        gi.composite(&mut encoder, &hdr.color);
                    }
                }
                if water {
                    self.water.capture(
                        &self.gpu,
                        &mut encoder,
                        &view.target,
                        scene_color.then_some(&hdr.color),
                    );
                }
                if !blended.runs.is_empty() {
                    // A run keeps its depth and motion only for something
                    // after it that reads them: the finish's fog, a temporal
                    // stage or Ray Reconstruction (both draw motion), an
                    // image effect, or a draw that tests against the depth.
                    let read_after = view.motion.is_some()
                        || view.reconstruct.is_some()
                        || self.tables.environment.fog.is_some()
                        || (world_layer && self.volumetric_fog_reach().is_some())
                        || self.image_effect.active()
                        || effects.particles()
                        || overlay_lines > 0
                        || self
                            .tables
                            .environment
                            .precipitation
                            .is_some_and(|precipitation| precipitation.drops > 0 && world_layer);
                    let mut drawn_after = false;
                    let mut followed = vec![false; blended.runs.len()];
                    for item in blended.order.iter().rev() {
                        if let Blended::Splats(run) = *item {
                            followed[run] = drawn_after;
                        }
                        drawn_after = true;
                    }
                    let runs: Vec<crate::splats::SplatRun<'_>> = blended
                        .runs
                        .iter()
                        .zip(followed)
                        .map(|(run, followed)| {
                            let sets = run
                                .iter()
                                .flat_map(|&instance| {
                                    let instance = &splat_instances[instance];
                                    instance
                                        .sets
                                        .iter()
                                        .enumerate()
                                        .map(|(index, draw)| (instance.handle, index, draw))
                                })
                                .filter_map(|(handle, index, draw)| {
                                    Some(crate::splats::RunSet {
                                        set: crate::animated::splat_set(&self.tables, draw.set)?,
                                        draw,
                                        key: (handle, index),
                                    })
                                })
                                .collect();
                            // A gridded instance is alone in its run; the
                            // instances of a run share its lighting and
                            // opacity, and those see-through draw their base
                            // meshes in its layer.
                            let first = &splat_instances[run[0]];
                            crate::splats::SplatRun {
                                sets,
                                depth_range: splat_depth_range(
                                    &view.camera.view,
                                    run.iter()
                                        .map(|&instance| &splat_instances[instance].bounds),
                                ),
                                read_after: read_after || followed,
                                grid: first.grid.as_ref().map(|grid| (grid, first.bounds)),
                                light: first.light,
                                base: run
                                    .iter()
                                    .flat_map(|&instance| {
                                        let instance = &splat_instances[instance];
                                        crate::animated::base_draws(
                                            &self.tables,
                                            instance.handle,
                                            &instance.base,
                                        )
                                    })
                                    .collect(),
                                opacity: first.opacity,
                            }
                        })
                        .collect();
                    self.splats.encode_runs(
                        &self.gpu,
                        &mut encoder,
                        &runs,
                        &crate::splats::SplatTarget {
                            depth: view.target.depth,
                            width: view.target.width,
                            height: view.target.height,
                            samples: view.target.samples,
                            viewport: view.viewport,
                            camera: view.drawn_camera(),
                            render_scale: view.render_scale,
                            motion: view.motion.as_ref().map(|motion| {
                                let (previous_view_proj, to_pixels, previous_eye) =
                                    motion.previous_projection();
                                crate::splats::SplatMotion {
                                    frame: self.temporal.motion_frames(),
                                    previous_view_proj,
                                    to_pixels,
                                    previous_eye,
                                }
                            }),
                            occlusion: self
                                .options
                                .settings
                                .occlusion_culling
                                .then(|| self.occlusion.pipelines())
                                .flatten(),
                            card_level_bias: self.options.settings.splat_card_level_bias,
                        },
                    );
                    self.splats
                        .drew_instances(blended.runs.iter().map(Vec::len).sum::<usize>() as u32);
                }
                pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("render-wgpu world blended"),
                    color_attachments: &kept(&hdr, view.motion.as_ref())[..attached],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: view.target.depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: self.finish.layer_writes_between(view.layer, false, true),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                in_viewport(&mut pass);
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
                pass.set_bind_group(2, self.ambient_occlusion.apply_bind_group(None), &[]);
                pass.set_bind_group(3, self.decals.bind_group(world_layer), &[]);
                if let Some(ray_shadows) = &ray_shadows {
                    pass.set_bind_group(4, ray_shadows, &[]);
                }
            }
            // A water batch takes the depth copy in group 2; the others the
            // occlusion off.
            let occlusion_off = self.ambient_occlusion.apply_bind_group(None);
            encoded += self.draw_blended(
                &mut pass,
                hdr_format,
                &batches[blend_start..],
                &effects,
                &blended.order,
                |pass, features| pipelines.get(pass, features),
                |pass, features| {
                    if water {
                        pass.set_bind_group(
                            2,
                            if features.contains(Features::WATER) {
                                self.water.bind_group()
                            } else {
                                occlusion_off
                            },
                            &[],
                        );
                    }
                },
            );
            self.effects.draw_particles(
                &mut pass,
                hdr_format,
                &effects,
                self.builtins.get(&Builtin::Cube),
            );
            if overlay_lines > 0 {
                encoded.draws += self.overlays.draw(
                    &mut pass,
                    view.layer,
                    hdr_format,
                    view.overlays.unwrap_or_default(),
                );
            }
            parts = encoded;
        }
        self.finish.resolve_layer(view.layer, &mut encoder);
        if effects.soft() {
            // Soft billboards fade against the world's depth, which the world
            // pass was drawing into, so they draw over its HDR target in a
            // pass of their own with that depth bound as a texture.
            let scene_depth = self.effects.scene_depth_bind_group(
                &self.gpu.device,
                view.target.samples,
                view.target.depth,
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu particles"),
                color_attachments: &kept(&hdr, view.motion.as_ref())[..attached],
                depth_stencil_attachment: None,
                timestamp_writes: self.finish.particles_writes(world_layer),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            in_viewport(&mut pass);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(2, &scene_depth, &[]);
            self.effects
                .draw_soft_sprites(&mut pass, hdr_format, &effects);
            self.effects
                .draw_soft_particles(&mut pass, hdr_format, &effects);
            drop(pass);
            if world_layer {
                self.finish.resolve_particles(&mut encoder);
            }
        }
        // Rain or snow around the camera, over the world and its particles,
        // with the world's depth bound to hide and fade the drops.
        let raining = self
            .tables
            .environment
            .precipitation
            .filter(|precipitation| precipitation.drops > 0 && world_layer);
        if let Some(precipitation) = raining {
            let drop_view = crate::precipitation::DropView {
                scale: view.render_scale,
                size: [view.viewport.width as f32, view.viewport.height as f32],
                jitter: view.jitter.unwrap_or_default().to_array(),
            };
            self.precipitation
                .write(&self.gpu, &precipitation, self.presentation_time, drop_view);
            if view.motion.is_some() {
                self.precipitation
                    .prepare_motion(&self.gpu.device, &mut self.layouts.shaders);
            }
            let scene_depth = self.effects.scene_depth_bind_group(
                &self.gpu.device,
                view.target.samples,
                view.target.depth,
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu precipitation"),
                color_attachments: &kept(&hdr, view.motion.as_ref())[..attached],
                depth_stencil_attachment: None,
                timestamp_writes: self.finish.precipitation_writes(),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            in_viewport(&mut pass);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(2, &scene_depth, &[]);
            self.precipitation
                .draw(&self.gpu.device, &mut pass, hdr_format, &precipitation);
            drop(pass);
            self.finish.resolve_precipitation(&mut encoder);
        }
        let draws = parts.draws + effects.draws();
        // Volumetric fog: the view's froxel grid lit through its shadows and
        // integrated, for the finish pass to read.
        let fog = if world_layer {
            self.volumetric_fog.encode(
                &self.gpu,
                &mut encoder,
                &self.frame_bind_group,
                crate::volumetric_fog::FogView {
                    camera: view.camera_id,
                    viewport: [area.x, area.y, area.width, area.height],
                    matrices: &view.camera,
                    reading: self.reading,
                },
                self.options.settings.volumetric_fog,
                crate::volumetric_fog::FogScene {
                    medium: &self.tables.environment.volumetric_fog,
                    volumes: &self.tables.environment.fog_volumes,
                    regions: &self.tables.environment.fog_regions,
                    stirrers: &self.tables.environment.fog_stirrers,
                },
                self.presentation_time,
                world_layer,
            )
        } else {
            None
        };
        let instances =
            list.drawn() + candidates.map_or(0, |candidates| candidates.list.instances());
        if let Some(gi) = self.ray_gi.as_ref().filter(|_| ray_gi) {
            gi.resolve(&mut encoder);
        }
        // Ray Reconstruction takes the world's HDR here. Everything after
        // goes on at output size, from its result.
        let (finish_target, area, size, reconstructed_lines) = match view.reconstruct {
            Some(reconstruct) => {
                let (lines, next) = self.reconstruct_view(&view, &reconstruct, &hdr, size, encoder);
                encoder = next;
                let output = (reconstruct.target.width, reconstruct.target.height, 1);
                (reconstruct.target, reconstruct.area, output, lines)
            }
            None => (view.target, area, size, 0),
        };
        // The sun's glow for bloom, which adds it where the world leaves the
        // sky open. A world view with a backdrop drew it in the backdrop's
        // pass, kept where the backdrop leaves the sky open.
        let viewport = [area.x, area.y, area.width, area.height];
        let mut glow_drawn = false;
        if glow {
            if let Some(target) = self.finish.glow_target(&self.gpu, size, viewport) {
                if !(world_layer && std::mem::take(&mut self.glow_kept)) {
                    glow_drawn = world_layer;
                    self.draw_sun_glow(&mut encoder, &target, world_layer);
                }
                if view.layer == ViewLayer::Backdrop {
                    self.finish
                        .uncover_glow(&self.gpu, &mut encoder, size, viewport);
                    self.glow_kept = true;
                }
            }
        }
        if bloom.is_some() || adapting.is_some() || shafts.is_some() {
            self.exposure_adapted |= adapting.is_some();
            self.finish.encode_post(
                &self.gpu,
                &mut encoder,
                size,
                viewport,
                bloom,
                (glow && world_layer, glow_drawn),
                adapting,
                shafts.map(|(uv, length, _)| (uv, length)),
                self.presentation_time,
                world_layer,
            );
        }
        self.finish.encode(
            &self.gpu,
            &mut encoder,
            &finish_target,
            [area.x, area.y, area.width, area.height],
            &self.frame_buffer,
            FinishPost {
                bloom: bloom.map_or(0.0, |bloom| bloom.intensity),
                shafts: shafts.map_or(0.0, |(_, _, strength)| strength),
                auto_exposure: auto_exposure.is_some(),
                fog,
                // Volumetric fog replaces the analytic fog as far as it
                // reaches: a world view's own, and for the backdrop the
                // world's, which covers it there.
                analytic_start: match view.layer {
                    ViewLayer::World => fog.map_or(0.0, |fog| fog.distance),
                    ViewLayer::Backdrop => self.volumetric_fog_reach().unwrap_or(0.0),
                    ViewLayer::Viewmodel => 0.0,
                },
            },
            self.volumetric_fog.lookup_view(fog.is_some()),
            &self.volumetric_fog.sampler,
            world_layer,
        );
        if effects.finishes() {
            let kept = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let attachments = [
                kept(finish_target.color),
                finished_motion.as_ref().and_then(kept),
            ];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu finished parts rigs"),
                color_attachments: &attachments[..1 + usize::from(finished_motion.is_some())],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(
                area.x as f32,
                area.y as f32,
                area.width as f32,
                area.height as f32,
                0.0,
                1.0,
            );
            pass.set_scissor_rect(area.x, area.y, area.width, area.height);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            self.effects
                .draw_finished(&mut pass, finished_format, &effects);
        }
        self.gpu.queue.submit([encoder.finish()]);
        self.effects.grid_submitted();
        self.splats.submitted();
        if fog.is_some() {
            self.volumetric_fog.submitted();
        }
        if let Some(shadows) = self.ray_shadows.as_mut().filter(|_| ray_mask) {
            shadows.submitted();
        }
        if let Some(gi) = self.ray_gi.as_mut().filter(|_| ray_gi) {
            gi.submitted();
        }
        if water || reflecting {
            self.water.submitted();
        }
        if occlusion.is_some() {
            self.ambient_occlusion.submitted();
        }
        if shadows.layers > 0 {
            let timer = match view.layer {
                ViewLayer::Backdrop => &mut self.backdrop_shadow_timer,
                _ => &mut self.shadow_timer,
            };
            if let Some(timer) = timer {
                timer.submitted();
            }
        }
        self.finish.submitted();
        if clusters.grid[3] == 1 {
            self.light_clusters.submitted();
        }
        if world_layer {
            self.occlusion.submitted();
        }
        if selected && world_layer {
            self.scatter_select.submitted();
        } else if selected {
            self.backdrop_select.submitted();
        }
        if culled {
            self.culling.drew(multi_draws);
            self.culling.submitted();
        }
        ViewStats {
            draws,
            instances,
            instances_uploaded,
            shadow_draws: shadows.encoded.draws,
            shadow_layers: shadows.layers,
            shadow_casters: shadows.casters,
            sprite_candidates: effects.sprite_candidates,
            sprite_batch_instances: effects.batch_instances,
            pipeline_binds: parts.pipeline_binds + shadows.encoded.pipeline_binds,
            draw_calls: parts.draw_calls + shadows.encoded.draw_calls,
            pipelines_created: pipelines_created + shadows.pipelines_created,
            overlay_lines: overlay_lines + reconstructed_lines,
        }
    }
}

/// The attachments of a later pass of a view: its HDR colour kept, and its
/// motion target beside it when it has one, and its guide targets.
fn kept<'a>(
    hdr: &'a crate::finish::HdrViews,
    motion: Option<&'a crate::motion::MotionPass>,
) -> [Option<wgpu::RenderPassColorAttachment<'a>>; 5] {
    let [diffuse, specular, normal] =
        motion.map_or([None, None, None], |motion| motion.guide_attachments(false));
    [
        Some(wgpu::RenderPassColorAttachment {
            view: &hdr.color,
            depth_slice: None,
            resolve_target: hdr.resolve.as_ref(),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        }),
        motion.map(crate::motion::MotionPass::kept),
        diffuse,
        specular,
        normal,
    ]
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
    pub lights: &'a wgpu::Buffer,
    pub instances: &'a wgpu::Buffer,
    pub shadows: &'a ShadowMaps,
    pub sky_light: &'a crate::sky_light::SkyLight,
    pub clusters: &'a wgpu::Buffer,
    pub probes: &'a crate::probes::ProbeVolume,
    pub cloud_regions: &'a wgpu::Buffer,
    pub copies: &'a wgpu::Buffer,
    pub temporal: &'a crate::motion::Temporal,
}

pub(crate) fn frame_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    bindings: FrameBindings<'_>,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render-wgpu frame"),
        layout,
        entries: &[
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
                resource: wgpu::BindingResource::TextureView(&bindings.probes.view),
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
                resource: bindings.temporal.previous_models().as_entire_binding(),
            },
        ],
    })
}

pub(crate) fn caster_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    parts: &wgpu::Buffer,
    instances: &wgpu::Buffer,
    shadows: &ShadowMaps,
    copies: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render-wgpu casters"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: parts.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: instances.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: shadows.views_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 14,
                resource: copies.as_entire_binding(),
            },
        ],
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
        None => (0, 0.0, 0.0, 0.0),
        Some(FogDescriptor::Linear { start, end, .. }) => (1, start, end, 0.0),
        Some(FogDescriptor::Exponential { density, .. }) => (2, 0.0, 0.0, density),
        Some(FogDescriptor::ExponentialSquared { density, .. }) => (3, 0.0, 0.0, density),
    };
    let [r, g, b] = fog.map_or([0.0; 3], |fog| fog.color());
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
#[derive(Debug, Clone, Copy)]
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
/// scatter copy.
pub(crate) fn occludes(features: Features) -> bool {
    !features.caster_fragment() && features.product() == 0 && !features.contains(Features::SCATTER)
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
pub(crate) const CLOUD_REGION_BYTES: u64 = 48;

/// Raymarch steps through the volumetric cloud slab: low, high.
const VOLUMETRIC_CLOUD_STEPS: [f32; 2] = [12.0, 24.0];

/// A cloud layer for regions placed without one: its altitude and cloud
/// size, metres.
const DEFAULT_CLOUD_ALTITUDE: f32 = 1500.0;
const DEFAULT_CLOUD_SCALE: f32 = 600.0;

/// The volumetric slab's thickness as a share of the layer's altitude.
const CLOUD_THICKNESS_SHARE: f32 = 0.6;

/// The volumetric clouds' edge sharpness for a layer that leaves it 0.
const DEFAULT_CLOUD_EDGE_SHARPNESS: f32 = 3.0;

/// The layer the sky draws: the product's, or a default one when only
/// regions are placed; `None` draws no clouds.
pub(crate) fn drawn_clouds(
    clouds: Option<render_model::CloudsDescriptor>,
    regions: usize,
) -> Option<render_model::CloudsDescriptor> {
    match clouds {
        Some(clouds) if clouds.coverage > 0.0 || regions > 0 => Some(clouds),
        None if regions > 0 => Some(render_model::CloudsDescriptor {
            coverage: 0.0,
            drift: [0.0, 0.0],
            altitude: DEFAULT_CLOUD_ALTITUDE,
            scale: DEFAULT_CLOUD_SCALE,
            color: [1.0, 1.0, 1.0],
            thickness: 0.0,
            kind: render_model::CloudKind::Cumulus,
            twilight_degrees: 0.0,
            pixel_metres: 0.0,
            shade_steps: 0,
            edge_sharpness: 0.0,
            detail_erosion: 0.0,
        }),
        _ => None,
    }
}

/// The volumetric thickness of a layer: its own, or six tenths of its
/// altitude.
fn layer_thickness(clouds: &render_model::CloudsDescriptor) -> f32 {
    if clouds.thickness > 0.0 {
        clouds.thickness
    } else {
        clouds.altitude * CLOUD_THICKNESS_SHARE
    }
}

/// A region's volumetric thickness: its own, or the layer's.
fn region_thickness(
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
/// thickness and kind, its twilight (radians) and its volumetric edge
/// sharpness. All zero without a layer or regions.
fn clouds_uniform(
    clouds: Option<render_model::CloudsDescriptor>,
    regions: &[render_model::CloudRegionDescriptor],
    steps: f32,
) -> [[f32; 4]; 3] {
    match drawn_clouds(clouds, regions.len()) {
        Some(layer) => {
            let own = layer_thickness(&layer);
            let tallest = regions
                .iter()
                .map(|region| region_thickness(region, Some(layer)))
                .fold(own, f32::max);
            [
                [layer.coverage, layer.altitude, layer.scale, tallest],
                [layer.drift[0], layer.drift[1], regions.len() as f32, steps],
                [
                    own,
                    layer.kind.profile(),
                    layer.twilight_degrees.to_radians(),
                    if layer.edge_sharpness > 0.0 {
                        layer.edge_sharpness
                    } else {
                        DEFAULT_CLOUD_EDGE_SHARPNESS
                    },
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
fn tile_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    tile: shadows::Tile,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("render-wgpu shadow"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: if tile.is_page() {
                    wgpu::LoadOp::Clear(1.0)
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
    pass.set_scissor_rect(tile.x, tile.y, tile.size, tile.size);
    pass
}

#[cfg(test)]
mod tests {
    use super::white_balance;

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
