//! One view pass (`Renderer::encode_view`): [`ViewPlan`] decides what the
//! view draws and what its later passes read, then each stage encodes from
//! the plan in a function of its own, in the order `encode_view` calls them.

use render_model::{AutoExposureDescriptor, BloomDescriptor, PrecipitationDescriptor};

use super::*;
use crate::ambient_occlusion::ViewOcclusion;
use crate::effects::SeaOver;
use crate::finish::HdrViews;
use crate::pipelines::{edges_apart, is_volume, keeps_faces, reads_faces, reflects};
use crate::precipitation::{Drawn, DropView, Precipitation};
use crate::shadow_readers::ViewReaders;
use crate::slow_passes::SlowPass;
use crate::splats::{RunSet, SplatInstance, SplatMotion, SplatRun, SplatTarget};
use crate::target::depth_attachment;
use crate::volume_faces::{FacesLayouts, Keeping};
use crate::volumes::Volumes;
use crate::volumetric_fog::{FogView, LaidView, VolumetricFog};

/// Water whose surface's box is no higher is flat, metres.
const FLAT_WATER: f32 = 0.6;

/// What a view pass draws, and what each of its stages reads of the others,
/// decided before any of it is encoded.
struct ViewPlan<'a> {
    /// The view's layer is the world.
    world: bool,
    /// Every layer's lights are in one buffer; the view's.
    lights: LightRange,
    /// What every stage up to the finish draws into, over the view's
    /// viewport: its size and samples, and the format its pipelines are made
    /// for.
    size: (u32, u32, u32),
    hdr_format: ColorTarget,
    /// What blends over the opaque draws draws into: `hdr_format`, or in a
    /// view with distance fog that `fog_apart`.
    over_format: ColorTarget,
    over_pipelines: usize,
    /// Its colour attachments: the HDR colour, then the motion target and
    /// the guide targets when the view has them.
    attached: usize,
    /// The pipeline sets (`Renderer::pipelines`) for `hdr_format` and for
    /// the view's own image.
    pipelines: usize,
    background_pipelines: usize,
    /// What the finish and everything after it draw into: the view's own
    /// image, or Ray Reconstruction's at output size.
    output: ViewOutput<'a>,
    effects: EffectsPass,
    /// Overlay lines the view's own passes draw.
    overlay_lines: u32,

    /// The list's opaque parts are GPU-cull candidates.
    culled: bool,
    /// The layer draws scatter copies the GPU selects.
    selected: bool,
    occluding: Occluding,
    /// `occlusion-depth` draws directly into `view.target.depth` as a Z-prepass.
    shared_occlusion_depth: bool,
    /// `occlusion-depth` for this view is guaranteed to already contain every
    /// visible occluder (captured before `encode_culling` updates `culling`).
    occlusion_depth_complete: bool,
    /// The CPU list's opaque batches, for the passes that draw the view's
    /// opaque depth: the occlusion's pre-pass and the ray mask's.
    prepass: Vec<batch::Batch>,
    /// The view keeps the faces of its voxel volumes before it lights them
    /// (`volume_faces.rs`).
    volume_faces: bool,
    /// Some of them have a draw of their own, by a product shader.
    material_cells: bool,
    /// The draws of their edges, in a view of several samples a pixel
    /// (`volume_edges.rs`).
    volume_edges: Vec<EdgeDraw>,
    occlusion: Option<ViewOcclusion>,
    rays: ViewRays,
    /// The background draws in the view's own encoder.
    background: bool,
    lighting: Lighting,

    /// Where the list's blended batches start.
    blend_start: usize,
    /// The opaque batches in two, when some reflect the scene: those drawn
    /// before the copy the reflecting ones read, then the reflecting ones.
    reflecting: Option<(Vec<batch::Batch>, Vec<batch::Batch>)>,
    /// A blended water surface reads a copy of the opaque depth, and with
    /// `water_color` of the opaque colour.
    water: bool,
    water_color: bool,
    /// Whether something else that blends reflects the opaque scene.
    panes: bool,
    /// Debris flies in it (`debris/`).
    debris: bool,
    /// The scene has a sea (`ocean.rs`).
    ocean: bool,
    /// The view's eye is in the sea, whose light and haze stand in for the
    /// air's.
    wet: bool,
    /// What may lie under a sea the view looks down on.
    submerged: Option<SubmergedPlan>,
    splats: Vec<SplatInstance>,
    /// The blended draws and the splat runs among them; `splats_read` says
    /// of each run whether anything after it reads its depth and motion.
    blended: BlendedOrder,
    splats_read: Vec<bool>,

    /// Volumetric fog lies over the view's solid surfaces, and before what
    /// blends over them.
    fog: bool,
    /// The water (not the sea) that the view's eye is in or at, which is
    /// before all else there (`eye_water.rs`).
    eye_water: Option<crate::eye_water::EyeWaterSeen>,
    /// Rain or snow draws over the world.
    precipitation: Option<PrecipitationDescriptor>,
    /// What reads the finished HDR colour, single-sample.
    post: ViewPost,

    /// Parts uploaded and pipelines compiled while deciding.
    instances_uploaded: u32,
    pipelines_created: u32,
}

/// A draw of the edges of a view's voxel volumes: of all that `part` is one of.
struct EdgeDraw {
    /// What the `y` of their rows' `instance` has: their kind, or for one
    /// material's faces (`Features::is_material_cells`) the place of that,
    /// which may be the number of a kind too.
    number: u32,
    part: PartId,
    pass: batch::Pass,
    features: Features,
}

/// Group 2 of what reads the faces a view kept, in one of its passes: a
/// voxel volume's own draws, and those of one material's faces.
#[derive(Default)]
struct FacesGroups {
    volumes: Option<wgpu::BindGroup>,
    cells: Option<wgpu::BindGroup>,
}

impl FacesGroups {
    /// What a draw of `features` into `target` binds of them.
    fn of(&self, target: ColorTarget, features: Features) -> Option<&wgpu::BindGroup> {
        if !reads_faces(target, features) {
            None
        } else if features.is_material_cells() {
            self.cells.as_ref()
        } else {
            self.volumes.as_ref()
        }
    }
}

impl ViewPlan<'_> {
    /// Something draws or reads between the opaque draws and the blended
    /// ones, which then take a pass each.
    fn split(&self) -> bool {
        self.water
            || self.debris
            || self.ocean
            || self.rays.gi
            || !self.blended.runs.is_empty()
            || self.reflecting.is_some()
            || self.fog
            || self.eye_water.is_some()
            || (self.over_format.fog_apart && self.draws_over())
    }

    /// The world's own pass of what blends has something to draw
    /// (`draw_over`).
    fn draws_over(&self) -> bool {
        !self.blended.order.is_empty()
            || self.effects.hard()
            || self.overlay_lines > 0
            || self.debris
    }

    /// A stage reads the camera's row of the shadow matrices: the depth-only
    /// passes from the view's own camera.
    fn draws_depth(&self) -> bool {
        self.occlusion.is_some()
            || self.rays.mask
            || self.rays.direct
            || !matches!(self.occluding, Occluding::Nothing)
    }

    fn target_size(&self) -> (u32, u32) {
        (self.size.0, self.size.1)
    }
}

/// What the sea's submerged layer draws (`ocean/submerged.rs`), beside the
/// view's particles and soft sprites that `EffectsPass` lists for it.
struct SubmergedPlan {
    format: ColorTarget,
    /// Into `Renderer::pipelines`.
    pipelines: usize,
    /// Of the view's blended draws, in their order.
    order: Vec<Blended>,
    /// Some are splat runs, which all draw their layers before the sea then.
    splats: bool,
}

/// See [`ViewPlan::output`].
struct ViewOutput<'a> {
    target: TargetView<'a>,
    area: PixelRect,
    size: (u32, u32, u32),
    /// Rigs placed in the viewport draw after the finish, into the image it
    /// finished, one sample a pixel; a primary pass's beside the frame's
    /// motion target when a temporal stage reads that image, marking its
    /// reactive mask as labels do (`labels.rs`).
    rig_motion: Option<wgpu::TextureView>,
    rig_format: ColorTarget,
}

impl ViewOutput<'_> {
    fn viewport(&self) -> [u32; 4] {
        [self.area.x, self.area.y, self.area.width, self.area.height]
    }
}

/// What the GPU cull tests of `layer`, which it culls.
fn candidates_of(views: &[Option<ViewCache>; 3], layer: ViewLayer) -> &CandidateList {
    (views[layer as usize].as_ref())
        .and_then(|cache| cache.candidates.as_ref())
        .expect("a culled view has candidates")
}

/// The camera a view's depth-only pass draws with.
#[derive(Clone, Copy)]
enum DepthCamera {
    /// The view's own, a pixel to each two by two of the view's.
    Halved,
    /// The view's own.
    Steady,
    /// As its world pass jitters it.
    Drawn,
}

/// What rays trace for a world view.
#[derive(Default)]
struct ViewRays {
    /// The sun's shadows, into a mask, from the view's opaque depth drawn
    /// again at full size (`ray_shadows.rs`).
    mask: bool,
    /// The direct light of its opaque surfaces, from their depth drawn as
    /// the view draws them (`ray_direct.rs`).
    direct: bool,
    /// What reflects the scene traces rays of its own.
    reflections: bool,
    /// The ray scene and what was traced, which the world pipelines read.
    group: Option<wgpu::BindGroup>,
    /// The view's global illumination: its pass draws direct light alone,
    /// and what the rays bring joins between the pass's halves.
    gi: bool,
}

/// What a world view draws depth-only first, from its own camera, to drop
/// what is hidden behind it (`occlusion.rs`).
enum Occluding {
    Nothing,
    /// The culled parts are tested against those last found visible, which
    /// the cull selects.
    Parts,
    /// The selected copies are tested against these batches of the CPU's
    /// list.
    Copies(Vec<batch::Batch>),
}

/// How a view's fragments find their lights.
enum Lighting {
    /// In the clusters the lights are binned into.
    Clustered,
    /// By looping over them all, though the host asks for clusters: more
    /// unbounded lights than the clusters' global list holds, or no light
    /// with a range to bin.
    Overfull,
    Unranged,
    /// By looping over them all.
    Looped,
}

/// The sun's glow for bloom.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Glow {
    None,
    /// The view draws it. A backdrop pass keeps its own for the world's
    /// bloom, where the backdrop leaves the sky open.
    Drawn,
    /// The world view's backdrop pass kept it.
    Kept,
}

/// What reads the HDR colour resolved, after everything drew into it.
struct ViewPost {
    /// Bloom spreads the world's light.
    bloom: Option<BloomDescriptor>,
    /// Auto exposure adapts at the first world view of a frame. A reading
    /// takes the exposure the output adapted to, and moves it on no further.
    adapting: Option<AutoExposureDescriptor>,
    /// Sun shafts stream from the sun's place in the view: its uv, how far
    /// the rays reach and their strength.
    shafts: Option<([f32; 2], f32, f32)>,
    glow: Glow,
}

impl ViewPost {
    fn encodes(&self) -> bool {
        self.bloom.is_some() || self.adapting.is_some() || self.shafts.is_some()
    }

    fn reads_resolved(&self) -> bool {
        self.encodes() || self.glow != Glow::None
    }
}

/// What a view's render passes drew.
#[derive(Clone, Copy, Default)]
struct PartsDrawn {
    encoded: Encoded,
    /// The multi-draws of culled batches among them.
    multi_draws: u32,
}

impl AddAssign for PartsDrawn {
    fn add_assign(&mut self, other: Self) {
        self.encoded += other.encoded;
        self.multi_draws += other.multi_draws;
    }
}

/// What the stages found as they encoded, for the timers and counters they
/// left to read back once the encoder is submitted.
struct ViewEncoded {
    shadow_layers: u32,
    clustered: bool,
    powder: bool,
    ray_particles: bool,
    multi_draws: u32,
}

impl Renderer {
    /// Encode and submit one view pass. Each pass writes the frame uniform
    /// and submits on its own, so passes with different cameras never share
    /// one uniform write.
    pub(crate) fn encode_view(&mut self, view: ViewPass<'_>) -> ViewStats {
        let view = &view;
        let backdrop = view.layer == ViewLayer::World && self.begin_world_view(view);
        let mut plan = match self.plan_view(view, backdrop) {
            Ok(plan) => plan,
            Err(nothing_drawn) => return nothing_drawn,
        };
        self.ready_shadows(view, &plan);
        self.write_view(view, &plan);
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu view"),
            });
        if plan.hdr_format.reference {
            return self.encode_reference(view, &plan, encoder);
        }

        let environment = &self.tables.environment;
        let finishes_early = environment.fog.is_some() || plan.precipitation.is_some();
        if plan.world && finishes_early && environment.auto_exposure.is_some() {
            // The fog's colour is one the finish shows, so what fogs light
            // before it has to know the exposure (`light_shown_as`), and so
            // do drops, which draw after it.
            (self.finish.post).copy_exposure(
                &mut encoder,
                &self.frame_buffer,
                4 * (frame_float::VOLUMETRIC_FOG + 2) as u64,
            );
        }
        self.encode_particle_lists(&mut encoder, &plan.effects, plan.world);
        if plan.world && !plan.fog {
            self.volumetric_fog.skipped();
        }
        let ray_particles =
            plan.world && self.encode_ray_particles(&mut encoder, &plan.effects.lit_runs());
        // What the view's pass reads: the visible parts and copies, the
        // shadows, the occlusion, the background and the light clusters.
        self.encode_culling(&mut encoder, view, &plan);
        self.encode_copy_occluders(&mut encoder, view, &plan);
        if view.layer == ViewLayer::World {
            self.ready_casters(view.camera.eye);
        }
        self.encode_selection(&mut encoder, view, &plan);
        self.encode_ocean(&mut encoder, view, &plan);
        let shadows = match view.layer {
            ViewLayer::World => self.encode_shadows(&mut encoder, false),
            ViewLayer::Backdrop => self.encode_shadows(&mut encoder, true),
            ViewLayer::Viewmodel => Default::default(),
        };
        self.encode_ambient_occlusion(&mut encoder, view, &plan);
        self.encode_ray_shadows(&mut encoder, view, &plan);
        let clustered = self.encode_light_clusters(&mut encoder, view, &plan);
        self.encode_ray_direct(&mut encoder, view, &plan);
        if plan.background {
            self.encode_background(&mut encoder, view, plan.background_pipelines);
        }
        plan.pipelines_created += self.prepare_sky_motion(view, &plan);
        // Made after the occlusion's own targets: where a driver places it
        // moves their passes' cost.
        let (width, height, samples) = plan.size;
        // The tap reads a frame's output, not the readings beside it.
        let tapped = plan.world && self.linear_tap.is_some() && !self.reading && !self.still;
        let resolved = plan.post.reads_resolved() || tapped;
        let hdr = &self.finish.target(
            &self.gpu,
            (width, height, samples),
            resolved,
            plan.over_format.fog_apart,
        );
        // Grid rigs draw smooth into their scratch regions, lit as the
        // world pass lights them, before it cuts them into blocks.
        self.effects.encode_grid(
            &mut encoder,
            (&self.frame_bind_group, plan.rays.group.as_ref()),
            &plan.effects,
            view.viewport,
        );

        // The view's pass, and what draws over it.
        let parts = self.encode_parts(&mut encoder, view, &plan, hdr);
        if !plan.debris && self.particles.meets_world() {
            self.keep_seen(&mut encoder, view, &plan);
        }
        let powder = self.encode_powder(&mut encoder, view, &plan, hdr);
        self.encode_soft_effects(&mut encoder, view, &plan, hdr, powder);
        self.encode_ocean_under(&mut encoder, view, &plan, hdr);
        let gi = self.ray_gi.as_ref().filter(|_| plan.rays.gi);
        let glass = self.glass_in_sun();
        if let Some((gi, pipelines)) = gi.zip(self.slow_passes.paths(glass)) {
            gi.resolve(&mut encoder, pipelines);
        }

        // Ray Reconstruction takes the world's HDR here. Everything after
        // goes on at output size, from its result.
        let mut overlay_lines = plan.overlay_lines;
        if let Some(reconstruct) = &view.reconstruct {
            let (lines, next) = self.reconstruct_view(view, reconstruct, hdr, plan.size, encoder);
            overlay_lines += lines;
            encoder = next;
        }
        if tapped {
            let (width, height, samples) = plan.output.size;
            let hdr = (self.finish).target(&self.gpu, (width, height, samples), true, false);
            let picture = hdr.resolve.as_ref().unwrap_or(&hdr.color);
            if let Some(tap) = &mut self.linear_tap {
                tap.encode(&self.gpu, &mut encoder, picture.texture(), plan.output.area);
            }
        }
        self.encode_view_post(&mut encoder, view, &plan);
        let apart = (hdr.apart.as_ref()).is_some_and(|apart| apart.drawn.get());
        self.encode_finish(&mut encoder, view, &plan, apart);
        self.encode_clouds_before(&mut encoder, view, &plan);
        self.encode_precipitation(&mut encoder, view, &plan);
        self.encode_finished_rigs(&mut encoder, &plan);

        self.gpu.queue.submit([encoder.finish()]);
        self.view_submitted(
            view,
            &plan,
            ViewEncoded {
                shadow_layers: shadows.layers,
                clustered,
                powder: powder.is_some(),
                ray_particles,
                multi_draws: parts.multi_draws,
            },
        );

        let cache = self.view_cache(view.layer);
        let candidates = cache.candidates.as_ref();
        ViewStats {
            draws: parts.encoded.draws + plan.effects.draws(),
            instances: cache.list.drawn()
                + candidates.map_or(0, |candidates| candidates.list.instances()),
            instances_uploaded: plan.instances_uploaded,
            shadow_draws: shadows.encoded.draws,
            shadow_layers: shadows.layers,
            shadow_casters: shadows.casters,
            sprite_candidates: plan.effects.sprite_candidates,
            sprite_batch_instances: plan.effects.batch_instances,
            pipeline_binds: parts.encoded.pipeline_binds + shadows.encoded.pipeline_binds,
            draw_calls: parts.encoded.draw_calls + shadows.encoded.draw_calls,
            pipelines_created: plan.pipelines_created + shadows.pipelines_created,
            overlay_lines,
        }
    }

    /// Keep the view's depth as it is now, for particles and debris to meet
    /// the scene by.
    fn keep_seen(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        if !plan.world || self.reading {
            return;
        }
        let waters = self.waters_seen(view.layer, plan);
        if let Some(card) = &mut self.particles.card {
            let area = view.viewport;
            let seen = crate::particles::SeenView {
                view_proj: view.camera.view_proj,
                depth: view.target.depth,
                samples: view.target.samples,
                first: [area.x, area.y],
                size: [area.width, area.height],
                waters,
            };
            card.encode_seen(&self.gpu, encoder, seen);
        }
    }

    /// The debris that does not blend, over the opaque scene, whose depth is
    /// kept without it.
    fn encode_debris(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) -> Encoded {
        if !plan.debris {
            return Encoded::default();
        }
        self.keep_seen(encoder, view, plan);
        let Some(card) = &self.debris.card else {
            return Encoded::default();
        };
        let timer = card.draw_timer.as_ref();
        let mut pass = later_pass(
            encoder,
            "render-wgpu debris",
            view,
            plan,
            hdr,
            Some(view.target.depth),
            timer.and_then(crate::timing::PassTimer::render_writes),
        );
        let occlusion = &self.ambient_occlusion;
        self.bind_parts(
            &mut pass,
            plan,
            occlusion.apply_bind_group(plan.occlusion.as_ref()),
        );
        pass.set_bind_group(0, &card.frame, &[]);
        let pipelines = &self.pipelines[plan.pipelines];
        let drawn = self.draw_debris(&mut pass, false, |pass, features| {
            pipelines.found(pass, features)
        });
        drop(pass);
        let card = self.debris.card.as_mut().expect("it was there");
        if let Some(timer) = &mut card.draw_timer {
            timer.resolve(encoder);
        }
        drawn
    }

    /// The water the view shows, for particles to float on.
    fn waters_seen(&self, layer: ViewLayer, plan: &ViewPlan<'_>) -> crate::particles::Waters {
        let list = &self.view_cache(layer).list;
        let parts = &self.tables.parts;
        let blended = list.parts_from(parts, plan.blend_start).iter();
        let sheets = blended
            .map(|&id| &parts.state[id as usize])
            .filter(|state| {
                let bounds = &state.world_bounds;
                state.class.features.contains(Features::WATER)
                    && bounds.max.y - bounds.min.y <= FLAT_WATER
            })
            .map(|state| state.world_bounds)
            .collect();
        let sea = self.ocean.as_ref().filter(|_| plan.ocean);
        let sea = sea.map(|sea| sea.between(sea.time(self.presentation_time)));
        crate::particles::Waters { sheets, sea }
    }

    /// Tell the shadow layers what of the view reads them, and hold those it
    /// does: their pages, and the ground's shadow past the sun's cascades.
    fn ready_shadows(&mut self, view: &ViewPass<'_>, plan: &ViewPlan<'_>) {
        let reference = plan.hdr_format.reference;
        let readers = ViewReaders {
            camera: &view.camera,
            direct: plan.rays.direct,
            indirect: plan.rays.gi,
            precipitation: plan.precipitation.is_some() && !reference,
            sprites: &plan.effects.lit,
            splats: &plan.splats,
            sea: plan.ocean.then_some(plan.wet),
        };
        self.mark_shadow_readers(view.layer, reference, &readers);
        let mut rebind = self.shadows.hold_read(
            &self.gpu.device,
            &self.gpu.queue,
            &self.layouts.shadow_layer,
        );
        if self.layouts.tinted_shadows {
            rebind |= self
                .shadows
                .ensure_sun_tint(&self.gpu.device, plan.hdr_format.tinted_shadows);
        }
        if rebind {
            self.rebind_frame();
        }
        let unread =
            |layer: &crate::shadows::ShadowLayer| layer.is_horizon() && layer.readers.is_empty();
        if plan.world && !reference && !self.shadows.layers.iter().any(unread) {
            self.follow_horizon(view.camera.eye);
        }
    }

    /// A sample of the offline reference (`ray_reference.rs`): the view's
    /// surfaces into its targets, the opaque ones and then the nearest
    /// blended ones chosen, and a path from each.
    fn encode_reference(
        &mut self,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        mut encoder: wgpu::CommandEncoder,
    ) -> ViewStats {
        self.encode_culling(&mut encoder, view, plan);
        self.ready_casters(view.camera.eye);
        self.encode_selection(&mut encoder, view, plan);
        // Rain wets what the sky's layers leave open.
        let shadows = self.encode_shadows(&mut encoder, false);
        let mut reference = self.ray_reference.take().expect("the plan's");
        // Its samples differ in the pixel alone: the first one's sea is all's.
        let sea = reference.first_sample();
        if sea {
            self.encode_ocean(&mut encoder, view, plan);
        }
        {
            let mut pass = reference.begin_surfaces(&mut encoder, false);
            self.draw_opaque(&mut pass, view, plan);
        }
        if plan.water {
            self.water
                .capture(&self.gpu, &mut encoder, &view.target, None);
        }
        {
            let mut pass = reference.begin_surfaces(&mut encoder, true);
            let occlusion_off = self.ambient_occlusion.apply_bind_group(None);
            self.bind_parts(&mut pass, plan, occlusion_off);
            let pipelines = &self.pipelines[plan.pipelines];
            self.draw_batches_bound(
                &mut pass,
                &self.view_cache(view.layer).list.batches[plan.blend_start..],
                |pass, features| pipelines.get(pass, features),
                |pass, features| {
                    if plan.water {
                        let group = if features.contains(Features::WATER) {
                            self.water.bind_group()
                        } else {
                            occlusion_off
                        };
                        pass.set_bind_group(2, group, &[]);
                    }
                },
                &mut Bound::default(),
            );
        }
        self.gpu.queue.submit([encoder.finish()]);
        self.trace_reference(&mut reference, view);
        self.ray_reference = Some(reference);
        if plan.water {
            self.water.submitted();
        }
        if let Some(ocean) = self.ocean.as_mut().filter(|ocean| sea && ocean.active()) {
            ocean.submitted();
        }
        if shadows.layers > 0 {
            if let Some(timer) = &mut self.shadow_timer {
                timer.submitted();
            }
        }
        if plan.selected {
            self.scatter_select.submitted();
        }
        if plan.culled {
            self.culling.drew(0);
            self.culling.submitted();
        }
        ViewStats {
            instances_uploaded: plan.instances_uploaded,
            shadow_layers: shadows.layers,
            pipelines_created: plan.pipelines_created + shadows.pipelines_created,
            ..ViewStats::default()
        }
    }

    /// What a world view needs before its own passes: the frame's shadowing
    /// lights chosen, its backdrop and, under Ray Reconstruction, its
    /// background drawn in submissions of their own, the cascades fitted and
    /// the ray scene built. Whether a backdrop drew, with the background
    /// behind it.
    fn begin_world_view(&mut self, view: &ViewPass<'_>) -> bool {
        self.prepare_land_weather();
        self.prepare_clouds(view.camera.eye);
        if self.volumetric_fog_reach().is_some()
            && (self.volumetric_fog).prepare(&self.gpu, self.options.settings.volumetric_fog)
        {
            self.rebind_frame();
        }
        // A budget, or the device's atlas pages where they left a light out,
        // chooses casting lights near the first world view of each frame,
        // before its backdrop's shadows draw with them.
        if (self.options.settings.shadow_budget.is_some() || self.shadows_limited)
            && !self.shadows_chosen
        {
            self.shadows_chosen = true;
            self.shadow_eye = view.camera.eye;
            if self.choose_shadows(None) {
                self.cull_casters(&Changes::default());
            }
        }
        if self.ray_reference.is_some() {
            // The offline reference draws surfaces alone (`encode_reference`).
            self.fit_cascades(&view.camera, None);
            self.build_ray_tlas(&view.camera);
            self.bind_ray_shadows(false);
            return false;
        }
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
            held: view.held,
            camera_id: view.camera_id,
            overlays: None,
            jitter: None,
            motion: None,
            reconstruct: None,
            render_scale: 1.0,
        });
        let backdrop = self
            .encode_backdrop(background.as_ref().unwrap_or(view))
            .is_some();
        if let Some(background) = background.as_ref().filter(|_| !backdrop) {
            self.submit_background(background);
        }
        self.fit_cascades(&view.camera, None);
        // The ray scene's TLAS, from the frame's first world view, and
        // what the traced shadows bind beside it.
        self.build_ray_tlas(&view.camera);
        self.bind_ray_shadows(view.jitter.is_some());
        backdrop
    }

    /// Decide what the view draws, making the targets, lists and pipelines
    /// it draws with; `backdrop` drew its background. A viewmodel or
    /// backdrop pass with nothing to draw has no plan, only its counts.
    fn plan_view<'a>(
        &mut self,
        view: &ViewPass<'a>,
        backdrop: bool,
    ) -> Result<ViewPlan<'a>, ViewStats> {
        let world = view.layer == ViewLayer::World;
        let lights = match view.layer {
            ViewLayer::World => self.lights.world,
            ViewLayer::Viewmodel => self.lights.viewmodel,
            ViewLayer::Backdrop => self.lights.backdrop,
        };
        let view_proj = view.camera.view_proj;
        let eye = view.camera.eye;
        let samples = view.target.samples;
        let size = (view.target.width, view.target.height);

        let reference = world && self.ray_reference.is_some();
        let rays = if reference {
            ViewRays::default()
        } else {
            self.plan_rays(view)
        };
        let instances_uploaded = self.update_view_list(&view_proj, eye, view.layer);
        // The world, sprites and particles draw into the view's HDR target,
        // with the view's depth and its samples; the background and the
        // finished world into the view's own image, single-sample.
        let hdr_format = if reference {
            ColorTarget::reference()
        } else {
            ColorTarget {
                format: HDR_FORMAT,
                samples,
                motion: view.motion.is_some(),
                guides: view
                    .motion
                    .as_ref()
                    .is_some_and(|motion| motion.guides.is_some()),
                ray_shadows: self.traces_sun
                    && (rays.mask
                        || rays.direct
                        || self.ray_sun_toward.is_none() && rays.group.is_some()),
                ray_direct: rays.direct,
                ray_reflections: rays.reflections,
                ray_gi: rays.gi,
                // Reflecting materials march the view's copy of the opaque
                // scene (`water.rs`) where the device binds it.
                screen_reflections: rays.reflections
                    || self.screen_reflection_march().is_some() && self.layouts.reflect.is_some(),
                reference: false,
                submerged: false,
                fog_apart: false,
                indoors: false,
                tinted_shadows: self.tinted_shadow_maps_active(),
            }
        };
        let output = self.view_output(view);
        let sea_time = self
            .ocean
            .as_ref()
            .map(|sea| sea.time(self.presentation_time));
        let ocean = world
            && !reference
            && (self.ocean.as_ref()).is_some_and(crate::ocean::Ocean::active)
            && self.slow_pass_ready(SlowPass::Sea(hdr_format.for_sea()));
        let sea = self.ocean.as_ref().filter(|_| ocean).zip(sea_time);
        let wet = sea.is_some_and(|(sea, time)| sea.wets(eye, time, &self.ocean_dry_volumes()));
        // What blends under a sea draws into the sea's layer first.
        let sea_over = sea.map(|(sea, time)| SeaOver {
            crest: sea.crest(time),
            layer: hdr_format.submerged(),
        });
        // Distance fog takes what blends apart from what it blends over, once
        // there is something to draw it with: an output's workers make that.
        let distance_fog = world && !reference && !wet && self.fogs_apart();
        let mut over_format = hdr_format;
        if distance_fog {
            let apart = hdr_format.fog_apart();
            let set = self.pipeline_set(self.world_target(apart));
            let waits = self.names_targets
                && !self.reading
                && !self.still
                && self.layouts.lacks(&self.pipelines[set], view.layer);
            if !waits {
                over_format = apart;
            }
        }
        // The reference draws parts alone, and its rays the sea:
        // `ReferenceGaps` names the rest.
        let effects = if reference {
            EffectsPass::default()
        } else {
            self.prepare_effects(view, [hdr_format, over_format], output.rig_format, sea_over)
        };
        // Ray Reconstruction would take lines for its picture: they draw
        // after it.
        let overlay_lines = view
            .overlays
            .filter(|_| view.reconstruct.is_none())
            .map_or(0, |key| self.overlays.lines(view.layer, key));
        let selected = matches!(view.layer, ViewLayer::World | ViewLayer::Backdrop)
            && self.tables.parts.selecting
            && !self.selection(view.layer).draws.is_empty();
        // Splat instances take their places among the blended draws; their
        // runs draw into layers between the opaque and blended passes.
        let splats = if self.splats.draws() && !reference {
            self.splat_instances(view.layer, &view_proj, eye, true)
        } else {
            Vec::new()
        };
        let apart = overlay_lines > 0 || effects.draws() > 0 || !splats.is_empty();
        if !world && !selected && !apart {
            let cache = self.view_cache(view.layer);
            let candidates = cache.candidates.as_ref();
            if cache.list.batches.is_empty()
                && candidates.is_none_or(|candidates| candidates.list.batches.is_empty())
            {
                return Err(ViewStats {
                    instances_uploaded,
                    sprite_candidates: effects.sprite_candidates,
                    ..ViewStats::default()
                });
            }
        }
        // Format and sample count: every pipeline drawing here must match.
        let pipelines = self.pipeline_set(self.world_target(hdr_format));
        let background_pipelines = self.pipeline_set(view.target.key());
        // A target a layer first draws into, not named before
        // (`name_world_targets`), makes every known variant of the layer.
        let mut pipelines_created = self.layouts.draw_world_on(
            &self.gpu.device,
            &mut self.pipelines[pipelines],
            view.layer,
        );

        let occlusion = if world && !reference {
            self.plan_occlusion(view)
        } else {
            None
        };
        let culled = self.view_cache(view.layer).candidates.is_some();
        let (occluding, occluder_pipelines) = if reference {
            (Occluding::Nothing, 0)
        } else {
            self.plan_occluders(view, culled, selected)
        };
        pipelines_created += occluder_pipelines;
        let draws_prepass = occlusion.is_some() || rays.mask;
        if draws_prepass || matches!(occluding, Occluding::Copies(_)) {
            pipelines_created += self.layouts.start_prepass(&self.gpu.device, 1);
        }
        if rays.direct {
            pipelines_created += self.layouts.start_prepass(&self.gpu.device, samples);
        }
        let prepass = if draws_prepass || rays.direct {
            self.opaque_batches(view.layer)
        } else {
            Vec::new()
        };
        let cache = self.view_cache(view.layer);
        let mut volume_faces = false;
        let mut material_cells = false;
        let mut volume_edges: Vec<EdgeDraw> = Vec::new();
        for draw in
            (cache.list.batches.iter()).chain((cache.candidates.iter()).flat_map(|candidates| {
                candidates
                    .face_batches
                    .iter()
                    .map(|&i| &candidates.list.batches[i])
            }))
        {
            let features = self.features_of(draw);
            if !reads_faces(hdr_format, features) {
                continue;
            }
            volume_faces = true;
            material_cells |= features.is_material_cells();
            let number = self.tables.parts.rows[draw.part as usize].instance[1] as u32;
            let is_known = |known: &EdgeDraw| {
                known.number == number
                    && known.features.is_material_cells() == features.is_material_cells()
            };
            if edges_apart(hdr_format, features, draw.pass) && !volume_edges.iter().any(is_known) {
                volume_edges.push(EdgeDraw {
                    number,
                    part: draw.part,
                    pass: draw.pass,
                    features,
                });
            }
        }
        if volume_faces {
            (self.volume_faces).prepare(&self.gpu, size, hdr_format.samples > 1);
        }
        // Multisampled volume pre-pass (`fs_depth_2`/`fs_depth_4`) computes its own
        // sample mask and can disagree with `fs_edges` at silhouette and hole edges.
        let shared_occlusion_depth = !matches!(occluding, Occluding::Nothing)
            && view.start == PassStart::Target
            && !(volume_faces && samples > 1);
        let occlusion_depth_complete = shared_occlusion_depth
            && matches!(occluding, Occluding::Parts)
            && self
                .culling
                .occlusion_depth_complete(&view.drawn_camera().view_proj);
        if !matches!(occluding, Occluding::Nothing) {
            self.occlusion.prepare_depth(
                &self.gpu,
                (view.target.width, view.target.height),
                view.target.samples,
                shared_occlusion_depth,
            );
        }

        let batches = &self.view_cache(view.layer).list.batches;
        let blend_start = batches
            .iter()
            .position(|batch| batch.pass >= batch::Pass::Blend)
            .unwrap_or(batches.len());
        let blended_batches = &batches[blend_start..];
        let (water, reads_scene) = water::WaterScene::wanted(
            blended_batches
                .iter()
                .map(|batch| self.tables.parts.state[batch.part as usize].class.features),
        );
        let panes = (blended_batches.iter())
            .any(|batch| reflects(hdr_format, self.features_of(batch), batch.pass));
        let water = water || panes;
        let mut blended = self.blended_order(blended_batches, &effects, eye, &splats);
        if reference {
            let set = &self.pipelines[pipelines];
            blended.order.retain(|draw| match *draw {
                Blended::Part(part) => {
                    let batch = &blended_batches[part];
                    set.takes(self.features_of(batch), batch.pass)
                }
                _ => true,
            });
        }
        let reflecting = self.reflecting_batches(view.layer, hdr_format, blend_start);
        self.splats.refused_instances(blended.refused);
        let submerged = sea_over.and_then(|sea| {
            self.plan_submerged(sea, view.layer, blend_start, &effects, &blended, &splats)
        });
        if !splats.is_empty() {
            let device = &self.gpu.device;
            let lit = splats.iter().any(|instance| instance.light.is_some());
            let under = submerged.as_ref().filter(|submerged| submerged.splats);
            let shaders = &mut self.layouts.shaders;
            if let Some(rays) =
                (self.layouts.ray.as_ref()).filter(|_| lit && hdr_format.ray_shadows)
            {
                self.splats.ready_traced(device, &self.layouts.frame, rays);
            }
            let held = view.held.is_some();
            (self.splats).prepare_target(
                (device, shaders),
                over_format,
                lit,
                under.is_some(),
                held,
            );
            if let Some(under) = under {
                self.splats
                    .prepare_target((device, shaders), under.format, lit, false, held);
            }
        }
        if let Some(submerged) = &submerged {
            if (submerged.order.iter()).any(|draw| matches!(draw, Blended::Part(_))) {
                pipelines_created += self.layouts.draw_world_on(
                    &self.gpu.device,
                    &mut self.pipelines[submerged.pipelines],
                    view.layer,
                );
            }
        }

        let precipitation = self
            .tables
            .environment
            .precipitation
            .filter(|precipitation| precipitation.drops > 0 && world);
        if over_format.fog_apart
            && blended.order.is_empty()
            && !effects.particles()
            && !effects.soft()
            && !self.tables.environment.has_powder_smoke()
        {
            over_format = hdr_format;
        }
        let mut over_pipelines = pipelines;
        if over_format.fog_apart {
            over_pipelines = self.pipeline_set(self.world_target(over_format));
            pipelines_created += self.layouts.draw_world_on(
                &self.gpu.device,
                &mut self.pipelines[over_pipelines],
                view.layer,
            );
        }
        if overlay_lines > 0 {
            self.overlays
                .ensure_pipelines(&self.gpu.device, over_format);
        }
        // A splat run's depth and motion are read by its own composite under
        // volumetric fog, by a draw blended after it, and once all are drawn
        // by the finish's analytic fog, a temporal stage or
        // Ray Reconstruction (both draw motion), an image effect, or a draw
        // that tests against the depth.
        let fog = world && !reference && !wet && self.volumetric_fog_reach().is_some();
        let eye_water = (world && !reference && !wet)
            .then(|| self.plan_eye_water(view))
            .flatten();
        let read_after = view.motion.is_some()
            || view.reconstruct.is_some()
            || self.tables.environment.has_distance_fog()
            || fog
            || eye_water.is_some()
            || self.image_effect.active()
            || effects.particles()
            || overlay_lines > 0
            || precipitation.is_some()
            || (world && self.tables.environment.has_powder_smoke());
        let mut splats_read = vec![true; blended.runs.len()];
        if let Some(Blended::Splats(last)) = blended.order.last() {
            splats_read[*last] = read_after;
        }

        Ok(ViewPlan {
            world,
            lights,
            size: (size.0, size.1, samples),
            hdr_format,
            over_format,
            over_pipelines,
            attached: 1 + view
                .motion
                .as_ref()
                .map_or(0, crate::motion::MotionPass::attached),
            pipelines,
            background_pipelines,
            output,
            effects,
            overlay_lines,
            culled,
            selected,
            occluding,
            shared_occlusion_depth,
            occlusion_depth_complete,
            prepass,
            volume_faces,
            material_cells,
            volume_edges,
            occlusion,
            rays,
            background: world && !backdrop && view.reconstruct.is_none(),
            lighting: self.plan_lighting(world, lights),
            blend_start,
            reflecting,
            water,
            // The opaque colour too where a water reads it or the view
            // reflects in what blends.
            water_color: water && (reads_scene || hdr_format.screen_reflections),
            panes,
            debris: world && !reference && !self.debris.is_empty(),
            ocean,
            wet,
            submerged,
            splats,
            blended,
            splats_read,
            fog,
            eye_water,
            precipitation,
            post: self.plan_post(view),
            instances_uploaded,
            pipelines_created,
        })
    }

    /// The view's blended draws that may lie under `sea`, whose waves come up
    /// to its crest; none when nothing does.
    fn plan_submerged(
        &mut self,
        sea: SeaOver,
        layer: ViewLayer,
        blend_start: usize,
        effects: &EffectsPass,
        blended: &BlendedOrder,
        splats: &[SplatInstance],
    ) -> Option<SubmergedPlan> {
        let parts = &self.view_cache(layer).list.batches[blend_start..];
        let under = |draw: &Blended| match *draw {
            Blended::Part(part) => {
                let state = &self.tables.parts.state[parts[part].part as usize];
                !state.class.features.contains(Features::WATER)
                    && state.world_bounds.min.y < sea.crest
            }
            Blended::Sprite(sprite) => effects.sprite_submerged(sprite),
            Blended::Splats(run) => blended.runs[run]
                .iter()
                .any(|&instance| splats[instance].bounds.min.y < sea.crest),
        };
        let order: Vec<Blended> = blended
            .order
            .iter()
            .filter(|draw| under(draw))
            .copied()
            .collect();
        if order.is_empty() && !effects.particles_submerged() {
            return None;
        }
        Some(SubmergedPlan {
            format: sea.layer,
            pipelines: self.pipeline_set(self.world_target(sea.layer)),
            splats: order.iter().any(|draw| matches!(draw, Blended::Splats(_))),
            order,
        })
    }

    /// Ready what rays trace for the view.
    fn plan_rays(&mut self, view: &ViewPass<'_>) -> ViewRays {
        if view.layer != ViewLayer::World {
            return ViewRays::default();
        }
        let size = (view.target.width, view.target.height);
        let eye = view.camera.eye;
        let drawn = view.drawn_camera().view_proj;
        let surfaces = view.motion.as_ref().and_then(|motion| {
            Some(crate::ray_gi::ViewSurfaces {
                depth: view.target.depth,
                guides: motion.guides()?,
                motion: motion.resolved(),
            })
        });
        let gi = match surfaces {
            Some(surfaces) if self.ray_gi_draws(view.target.samples) => {
                self.prepare_ray_gi(size, &drawn, eye, view.viewport, surfaces)
            }
            _ => false,
        };
        if let Some(skipped) = self.ray_gi.as_mut().filter(|_| !gi) {
            skipped.skipped();
        }
        // Global illumination's paths bring what glowing parts light.
        let samples = view.target.samples;
        let mut group = self.prepare_ray_direct(size, samples, &drawn, eye, view.viewport, !gi);
        let direct = group.is_some();
        // The sun is among the lights traced to an opaque surface.
        let mask = !direct
            && self.ray_sun_toward.is_some_and(|toward| {
                self.prepare_ray_mask(size, &view.camera.view_proj, eye, toward, view.viewport)
            });
        if mask {
            group = self
                .ray_shadows
                .as_ref()
                .and_then(|shadows| shadows.world_group(size))
                .cloned();
        }
        // Rays that a fragment sends itself need no pass before it, nor does
        // the target of a sun that has gone.
        let sunless = self.traces_sun && self.ray_sun_toward.is_none();
        if group.is_none() && (self.traces_reflections || sunless) && self.refresh_ray_trace_group()
        {
            group = (self.ray_shadows.as_ref())
                .and_then(crate::ray_shadows::RayShadows::trace_group)
                .cloned();
        }
        ViewRays {
            mask,
            direct,
            reflections: self.traces_reflections && group.is_some(),
            group,
            gi,
        }
    }

    /// A world view's ambient occlusion, readied. Rays occlude once a TLAS
    /// is built; the raster path until then and on a device that refuses
    /// them.
    fn plan_occlusion(&mut self, view: &ViewPass<'_>) -> Option<ViewOcclusion> {
        let mut options = self.options;
        let traced = options.ambient_occlusion_path() == AmbientOcclusionPath::RayTraced;
        let traceable = traced
            && (self.ray_shadows.as_ref()).is_some_and(crate::ray_shadows::RayShadows::traceable)
            && self.slow_pass_ready(SlowPass::Occlusion);
        if traced && !traceable {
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
    }

    /// A world view's lights are binned into clusters when the host asks;
    /// the viewmodel's few lights loop. So does a world view with no ranged
    /// light to bin: every fragment sees every light anyway, and the loop
    /// reads no cluster.
    fn plan_lighting(&self, world: bool, lights: LightRange) -> Lighting {
        if !world || !self.options.settings.clustered_lighting {
            Lighting::Looped
        } else if self.global_lights > CLUSTER_CAPACITY {
            Lighting::Overfull
        } else if lights.count <= self.global_lights {
            Lighting::Unranged
        } else {
            Lighting::Clustered
        }
    }

    fn view_output<'a>(&self, view: &ViewPass<'a>) -> ViewOutput<'a> {
        let rig_motion = self
            .temporal
            .single_sample_target()
            .filter(|_| view.motion.is_some() && view.reconstruct.is_none())
            .cloned();
        let (target, area, samples) = match view.reconstruct {
            Some(reconstruct) => (reconstruct.target, reconstruct.area, 1),
            None => (view.target, view.viewport, view.target.samples),
        };
        ViewOutput {
            target,
            area,
            size: (target.width, target.height, samples),
            rig_format: ColorTarget {
                motion: rig_motion.is_some(),
                ..target.key()
            },
            rig_motion,
        }
    }

    /// The occluders are the opaque parts other than scatter copies whose
    /// materials keep every sample they cover, at the view's samples per
    /// pixel. Makes their pipelines, returning how many it compiled, and the
    /// depth they draw into.
    fn plan_occluders(
        &mut self,
        view: &ViewPass<'_>,
        culled: bool,
        selected: bool,
    ) -> (Occluding, u32) {
        let features =
            |this: &Self, part: PartId| this.tables.parts.state[part as usize].class.features;
        let mut occluders: Vec<batch::Batch>;
        let occluding = if view.layer != ViewLayer::World {
            return (Occluding::Nothing, 0);
        } else if culled && self.occludes_parts() {
            let candidates = self.view_candidates(view.layer);
            occluders = candidates
                .runs
                .iter()
                .filter(|run| candidates.occludes[run.start])
                .map(|run| candidates.list.batches[run.start])
                .collect();
            Occluding::Parts
        } else if selected && self.draws_occluders() {
            occluders = self.opaque_batches(view.layer);
            occluders.retain(|draw| occludes(features(self, draw.part)));
            Occluding::Copies(occluders.clone())
        } else {
            return (Occluding::Nothing, 0);
        };
        // The list groups batches by pass and features: each set once.
        occluders.dedup_by_key(|draw| (features(self, draw.part), draw.pass));
        let mut created = 0;
        for draw in &occluders {
            created += u32::from(self.layouts.prepare_occluder(
                &self.gpu.device,
                features(self, draw.part),
                draw.pass,
                view.target.samples,
            ));
        }
        (occluding, created)
    }

    /// The opaque batches in two where some draw reflections of the opaque
    /// scene (`water.rs`, `rusty::scene_reflection`), the culled ones too:
    /// what draws before it is copied, then what reflects it. Voxel volumes
    /// that do are in both, for different faces of theirs (`is_volume`).
    fn reflecting_batches(
        &self,
        layer: ViewLayer,
        format: ColorTarget,
        blend_start: usize,
    ) -> Option<(Vec<batch::Batch>, Vec<batch::Batch>)> {
        if !format.screen_reflections {
            return None;
        }
        let cache = self.view_cache(layer);
        let opaque = &cache.list.batches[..blend_start];
        let part_reflects =
            |batch: &batch::Batch| reflects(format, self.features_of(batch), batch.pass);
        let any = opaque.iter().any(part_reflects)
            || (!format.ray_gi
                && cache
                    .candidates
                    .as_ref()
                    .is_some_and(|candidates| candidates.has_reflecting));
        any.then(|| {
            let opaque = || opaque.iter().copied();
            let first =
                |batch: &batch::Batch| !part_reflects(batch) || is_volume(self.features_of(batch));
            (
                opaque().filter(first).collect(),
                opaque().filter(part_reflects).collect(),
            )
        })
    }

    fn plan_post(&self, view: &ViewPass<'_>) -> ViewPost {
        let world = view.layer == ViewLayer::World;
        let environment = &self.tables.environment;
        ViewPost {
            bloom: environment
                .bloom
                .filter(|bloom| world && bloom.intensity > 0.0),
            adapting: environment
                .auto_exposure
                .filter(|_| world && !self.exposure_adapted && !self.reading),
            shafts: environment
                .sun_shafts
                .filter(|shafts| world && shafts.intensity > 0.0)
                .and_then(|shafts| {
                    let (uv, fade) = sun_in_view(self.sky_sun()?.toward, &view.camera.view_proj)?;
                    let length = if shafts.length > 0.0 {
                        shafts.length
                    } else {
                        crate::post::DEFAULT_SHAFT_LENGTH
                    };
                    Some((uv, length, shafts.intensity * fade))
                }),
            glow: match view.layer {
                _ if !self.sun_glow_wanted() => Glow::None,
                ViewLayer::World if !view.sky => Glow::None,
                ViewLayer::World if self.glow_kept => Glow::Kept,
                ViewLayer::World | ViewLayer::Backdrop => Glow::Drawn,
                ViewLayer::Viewmodel => Glow::None,
            },
        }
    }

    pub(crate) fn view_cache(&self, layer: ViewLayer) -> &ViewCache {
        self.views[layer as usize]
            .as_ref()
            .expect("the view's list is current")
    }

    fn view_candidates(&self, layer: ViewLayer) -> &CandidateList {
        candidates_of(&self.views, layer)
    }

    /// The CPU list's opaque batches: every one, or with GPU culling its
    /// scatter runs beside the culled candidates.
    fn opaque_batches(&self, layer: ViewLayer) -> Vec<batch::Batch> {
        self.view_cache(layer)
            .list
            .batches
            .iter()
            .copied()
            .filter(|draw| draw.pass < batch::Pass::Lines)
            // Whose depth the volume they are of has.
            .filter(|draw| !self.features_of(draw).is_material_cells())
            .collect()
    }

    fn features_of(&self, draw: &batch::Batch) -> Features {
        self.tables.parts.state[draw.part as usize].class.features
    }

    /// The uniforms the view's stages share.
    fn write_view(&mut self, view: &ViewPass<'_>, plan: &ViewPlan<'_>) {
        let mut bytes = self.frame_uniform(
            &view.drawn_camera(),
            plan.lights,
            view.target.samples,
            view.viewport.height,
            view.backdrop,
            view.held,
        );
        if plan.wet {
            // No distance fog in the water, which takes the light instead.
            bytes[4 * (frame_float::MODES + 1)..][..4].fill(0);
            let taken = self.ocean.as_ref().map_or([0.0; 3], |sea| sea.absorption());
            bytes[4 * frame_float::SEA..][..12].copy_from_slice(bytemuck::cast_slice(&taken));
        }
        if plan.wet || !plan.world {
            let none = NO_GROUND_FOG.to_ne_bytes();
            bytes[4 * (frame_float::WEATHER_MAP + 1)..][..4].copy_from_slice(&none);
        }
        // Direct light by rays leaves cascades undrawn (`shadow_readers.rs`).
        if plan.world && !plan.rays.direct && !plan.hdr_format.reference {
            bytes[4 * (frame_float::WATER + 3)..][..4].copy_from_slice(&1.0f32.to_ne_bytes());
        }
        let phase = (self.temporal.frame())
            .filter(|_| view.jitter.is_some())
            .and_then(|frame| frame.phase);
        let picture = (self.ray_reference.as_ref())
            .filter(|_| plan.hdr_format.reference)
            .map_or(phase, |reference| Some(reference.sample_word()));
        if let Some(word) = picture {
            let at = 4 * (frame_float::COUNTS + 3);
            bytes[at..at + 4].copy_from_slice(&word.to_ne_bytes());
        }
        let area = view.viewport;
        let mut rows = [[0.0, 0.0, 1.0, 0.0], [0.0; 4], [0.0; 4], [0.0; 4]];
        if plan.fog {
            let medium = &self.tables.environment.volumetric_fog;
            rows[0][0] = medium.distance;
            rows[0][1] = VolumetricFog::slices(self.options.settings.volumetric_fog) as f32;
            rows[1] = [
                medium.density,
                medium.base_height,
                medium.falloff_height,
                medium.anisotropy,
            ];
            let [red, green, blue] = medium.albedo;
            rows[2] = [red, green, blue, medium.ambient];
        }
        rows[3] = [area.x, area.y, area.width, area.height].map(|v| v as f32);
        bytes[4 * frame_float::VOLUMETRIC_FOG..][..64].copy_from_slice(bytemuck::cast_slice(&rows));
        // The cluster fields follow once the view's clusters are encoded.
        self.gpu.queue.write_buffer(&self.frame_buffer, 0, &bytes);
        // Marks lie in the world, and the reference's rays meet the ground
        // without them.
        self.ground_marks.list(
            &self.gpu,
            &self.tables.parts,
            &view.camera.view_proj,
            view.camera.eye,
            plan.world && !plan.hdr_format.reference,
        );
        let ground = if view.backdrop.is_none() {
            self.ground_marks.uniform()
        } else {
            [[0.0; 4]; 3]
        };
        self.gpu.queue.write_buffer(
            &self.frame_buffer,
            4 * frame_float::GROUND_MARKS as u64,
            bytemuck::cast_slice(&ground),
        );
        let none = [[0.0; 4]; crate::eye_water::ROWS];
        let water = (plan.eye_water.as_ref()).map_or(&none, |water| &water.rows);
        self.gpu.queue.write_buffer(
            &self.frame_buffer,
            4 * frame_float::EYE_WATER as u64,
            bytemuck::cast_slice(water),
        );
        if let Some(motion) = &view.motion {
            self.temporal.write(&self.gpu, motion);
        }
        if plan.overlay_lines > 0 {
            // Lines draw with the unjittered camera (`motion.rs`).
            self.overlays
                .write_camera(&self.gpu.queue, &view.camera.view_proj);
        }
        if plan.draws_depth() {
            // The faces a view keeps are those its world pass sees, jittered.
            let jitter = view.jitter.unwrap_or_default();
            let area = view.viewport;
            let halved = (plan.occlusion.as_ref()).map_or(area, ViewOcclusion::region);
            let scale = area.size() / halved.size();
            let from_halved = area.origin() - halved.origin() * scale + jitter;
            for (camera, matrices, scale, offset) in [
                (DepthCamera::Halved, &view.camera, scale, from_halved),
                (DepthCamera::Steady, &view.camera, Vec2::ONE, jitter),
                (
                    DepthCamera::Drawn,
                    &view.drawn_camera(),
                    Vec2::ONE,
                    Vec2::ZERO,
                ),
            ] {
                let slot = self.shadows.camera_slot(camera as u32);
                let to_kept = if plan.volume_faces {
                    glam::vec4(scale.x, scale.y, offset.x, offset.y)
                } else {
                    glam::Vec4::ZERO
                };
                (self.shadows).write_camera(&self.gpu.queue, slot, matrices, to_kept);
            }
        }
    }

    /// The GPU cull writes the opaque visible runs and indirect arguments
    /// every pass, before anything draws them. With occlusion, it first
    /// selects the parts it last found visible, which the view draws
    /// depth-only and reduces to the pyramid the cull then tests against
    /// (`occlusion.rs`).
    fn encode_culling(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        if !plan.culled {
            self.culling.skipped(view.layer);
            return;
        }
        let occluding = matches!(plan.occluding, Occluding::Parts);
        // What is hidden is hidden from the world pass's own samples.
        let camera = view.drawn_camera();
        let view_proj = &camera.view_proj;
        if occluding {
            let samples = view.target.samples;
            self.culling.encode_occluders(
                &self.gpu,
                encoder,
                &self.instances_buffer,
                view.layer,
                candidates_of(&self.views, view.layer),
                view_proj,
            );
            self.encode_volume_faces(encoder, view, plan, Keeping::Occluders);
            let shared = plan.shared_occlusion_depth.then_some(view.target.depth);
            self.occlusion
                .encode_depth(encoder, view.viewport, shared, |pass| {
                    self.bind_view_depth(pass, DepthCamera::Drawn, plan);
                    self.draw_batches_indirect(
                        pass,
                        view.layer,
                        self.view_candidates(view.layer),
                        true,
                        true,
                        |_| true,
                        |pass, features| self.layouts.prepass.sampled(pass, features, samples),
                        |_, _| {},
                    );
                });
            self.occlusion.build(
                &self.gpu,
                encoder,
                view.viewport,
                shared.map(|depth| (depth, samples)),
                true,
            );
        }
        self.culling.encode(
            &self.gpu,
            encoder,
            &self.instances_buffer,
            view.layer,
            candidates_of(&self.views, view.layer),
            view_proj,
            if occluding {
                self.occlusion.occluders()
            } else {
                None
            },
        );
        if occluding {
            self.encode_volume_faces(encoder, view, plan, Keeping::Rest);
        }
    }

    /// The depth the selected copies are tested against, and its pyramid.
    fn encode_copy_occluders(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        match &plan.occluding {
            Occluding::Copies(occluders) => {
                let samples = view.target.samples;
                let shared = plan.shared_occlusion_depth.then_some(view.target.depth);
                self.encode_volume_faces(encoder, view, plan, Keeping::All);
                self.occlusion
                    .encode_depth(encoder, view.viewport, shared, |pass| {
                        self.bind_view_depth(pass, DepthCamera::Drawn, plan);
                        self.draw_depth(pass, occluders, |pass, features| {
                            self.layouts.prepass.sampled(pass, features, samples)
                        });
                    });
                self.occlusion.build(
                    &self.gpu,
                    encoder,
                    view.viewport,
                    shared.map(|depth| (depth, samples)),
                    false,
                );
            }
            Occluding::Nothing => {
                self.encode_volume_faces(encoder, view, plan, Keeping::All);
                if plan.world {
                    self.occlusion.skipped();
                }
            }
            Occluding::Parts => {}
        }
    }

    /// The layer's scatter runs, copy by copy, before anything draws them
    /// (`scatter_select.rs`).
    fn encode_selection(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        if !plan.selected {
            return;
        }
        if plan.world {
            let maps = self.copy_maps(&view.camera);
            let limit = self.instance_bytes_limit();
            if self.scatter_select.cast_into(&self.gpu, &maps, limit) {
                self.bind_cast_copies();
            }
        }
        // `update_view_list` reserved the selection's region.
        let base = self.selection_base();
        let buffers = [
            &self.parts_buffer,
            self.scatter_copies.buffer(),
            &self.instances_buffer,
        ];
        if !plan.world {
            // The backdrop's, from its camera, after the world's entries;
            // they cast into no shadow layer and are tested against no
            // occluders.
            self.backdrop_select.encode(
                &self.gpu,
                encoder,
                buffers,
                base + self.scatter_select.entries,
                &view.camera,
                None,
            );
            return;
        }
        self.scatter_select.encode(
            &self.gpu,
            encoder,
            buffers,
            base,
            &view.drawn_camera(),
            match plan.occluding {
                Occluding::Nothing => None,
                Occluding::Parts | Occluding::Copies(_) => self.occlusion.occluders(),
            },
        );
    }

    /// Bind what the pre-pass pipelines read beside a material, with the
    /// view's camera in the shadow matrices' camera slot (`write_view`).
    fn bind_view_depth(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        camera: DepthCamera,
        plan: &ViewPlan<'_>,
    ) {
        let camera_offset = ShadowMaps::layer_offset(self.shadows.camera_slot(camera as u32));
        pass.set_bind_group(0, &self.caster_bind_group, &[]);
        pass.set_bind_group(2, &self.shadows.layer_bind_group, &[camera_offset]);
        let layouts = &self.layouts.volume_keeping;
        let faces = (self.volume_faces).depth_group(&self.gpu, layouts, plan.volume_faces);
        pass.set_bind_group(3, &faces, &[]);
    }

    /// The view's opaque parts and selected copies, depth-only, at `samples`
    /// per pixel.
    fn draw_view_depth(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        layer: ViewLayer,
        plan: &ViewPlan<'_>,
        camera: DepthCamera,
        samples: u32,
    ) {
        self.bind_view_depth(pass, camera, plan);
        let pipeline = |pass, features| self.layouts.prepass.sampled(pass, features, samples);
        if plan.culled {
            self.draw_batches_indirect(
                pass,
                layer,
                self.view_candidates(layer),
                true,
                false,
                // Whose depth the volume they are of has (`opaque_batches`).
                |features| !features.is_material_cells(),
                pipeline,
                |_, _| {},
            );
        }
        self.draw_depth(pass, &plan.prepass, pipeline);
        self.draw_ground_patches(pass, |pass, features| Some(pipeline(pass, features)));
        if let Some(card) = self.debris.card.as_ref().filter(|_| plan.debris) {
            pass.set_bind_group(0, &card.caster, &[]);
            self.draw_debris(pass, false, |pass, features| {
                self.layouts.prepass.found(pass, features, samples)
            });
            pass.set_bind_group(0, &self.caster_bind_group, &[]);
        }
        if plan.selected {
            self.draw_selected(pass, None, layer, |pass, features, _| {
                Some(pipeline(pass, features))
            });
        }
    }

    /// The view's ambient occlusion from a depth pre-pass of its own.
    fn encode_ambient_occlusion(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        let Some(occlusion) = &plan.occlusion else {
            return;
        };
        self.ambient_occlusion
            .encode_prepass(encoder, occlusion, |pass| {
                self.draw_view_depth(pass, view.layer, plan, DepthCamera::Halved, 1);
            });
        let region = occlusion.region();
        match occlusion.path() {
            AmbientOcclusionPath::DistanceField => {
                self.gather_field_entries();
                let (_, entries) = self.field_entries.as_ref().expect("gathered above");
                self.distance_fields
                    .begin_view(&self.gpu, &view.camera, region, entries);
            }
            AmbientOcclusionPath::RayTraced => {
                let (depth, raw) = self.ambient_occlusion.view_textures(occlusion);
                let (depth, raw) = (depth.clone(), raw.clone());
                self.prepare_ray_occlusion(
                    &view.camera.view_proj,
                    view.camera.eye,
                    self.options.settings.ambient_occlusion_radius,
                    region,
                    &depth,
                    &raw,
                );
            }
            _ => {}
        }
        let rays = (self.ray_shadows.as_ref()).zip(self.slow_passes.compute(SlowPass::Occlusion));
        self.ambient_occlusion.encode(
            &self.gpu,
            encoder,
            occlusion,
            &self.distance_fields,
            |encoder, writes| {
                rays.map_or(0, |(rays, pipeline)| {
                    rays.encode_occlusion(encoder, pipeline, region, writes)
                })
            },
        );
    }

    /// The sun's shadow mask, traced from the view's opaque depth at full
    /// size.
    fn encode_ray_shadows(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        if !plan.rays.mask {
            return;
        }
        let size = plan.target_size();
        let shadows = self.ray_shadows.as_ref().expect("the plan prepared it");
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu ray mask depth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(depth_attachment(
                shadows.mask_depth(size).expect("the plan prepared it"),
                crate::depth::CLEAR,
            )),
            timestamp_writes: shadows
                .timer()
                .and_then(|timer| timer.render_writes_between(true, false)),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        view.viewport.set_on(&mut pass);
        self.draw_view_depth(&mut pass, view.layer, plan, DepthCamera::Steady, 1);
        drop(pass);
        self.encode_ray_mask(encoder, size, view.viewport);
    }

    /// Trace the view's direct light from the view's opaque depth, drawn as
    /// the view draws: reuses `shared_occlusion_depth` when every opaque part
    /// is already a solid occluder (skipping the depth prepass completely on
    /// steady frames, or loading into `view.target.depth` with early-Z on
    /// moving frames) instead of clearing and redrawing a second depth target.
    fn encode_ray_direct(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        if !plan.rays.direct {
            return;
        }
        let size = plan.target_size();
        let can_share = plan.shared_occlusion_depth
            && !plan.debris
            && !plan.selected
            && plan.prepass.is_empty()
            && self.ground_marks.draws().is_empty()
            && plan.culled
            && self.view_candidates(view.layer).all_occlude;
        let skip_depth = can_share && plan.occlusion_depth_complete;
        let shared_depth = can_share.then_some(view.target.depth);
        if !skip_depth {
            let direct = self.ray_direct.as_ref().expect("the plan prepared it");
            let (depth_view, load) = match shared_depth {
                Some(target_depth) => (target_depth, wgpu::LoadOp::Load),
                None => (
                    direct.depth(size).expect("the plan prepared it"),
                    crate::depth::CLEAR,
                ),
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu ray direct depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(depth_attachment(depth_view, load)),
                timestamp_writes: direct
                    .timer()
                    .and_then(|timer| timer.render_writes_between(true, false)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            view.viewport.set_on(&mut pass);
            let samples = view.target.samples;
            self.draw_view_depth(&mut pass, view.layer, plan, DepthCamera::Drawn, samples);
        }
        let Some(shadows) = &self.ray_shadows else {
            return;
        };
        let glass = self.glass_in_sun();
        if let (Some(direct), Some(rays), Some(pipeline)) = (
            self.ray_direct.as_mut(),
            shadows.trace_group(),
            self.slow_passes.by_sun(glass, SlowPass::Lamps),
        ) {
            let (frame, area) = (&self.frame_bind_group, view.viewport);
            direct.encode(
                &self.gpu.device,
                encoder,
                pipeline,
                size,
                area,
                frame,
                rays,
                &shadows.glow,
                shared_depth,
                !skip_depth,
            );
        }
    }

    /// The pipeline that writes the sky's motion through the clouds the
    /// view's background drew; how many it compiled.
    fn prepare_sky_motion(&mut self, view: &ViewPass<'_>, plan: &ViewPlan<'_>) -> u32 {
        if !writes_sky_motion(view) {
            return 0;
        }
        self.layouts.prepare_sky_motion(
            &self.gpu.device,
            &mut self.pipelines[plan.pipelines],
            self.sky_clouds.index(),
        )
    }

    /// Bin the view's lights into clusters as planned, and write what the
    /// frame uniform says of them. Whether they were binned: a device may
    /// not take the pass.
    fn encode_light_clusters(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) -> bool {
        let clusters = match plan.lighting {
            Lighting::Clustered => self.light_clusters.encode(
                &self.gpu,
                encoder,
                &self.lights_buffer,
                &view.camera,
                plan.lights,
            ),
            Lighting::Overfull => {
                self.light_clusters.looped(self.global_lights);
                ClusterUniform::LOOP
            }
            Lighting::Unranged => {
                self.light_clusters.unranged(plan.lights.count);
                ClusterUniform::LOOP
            }
            Lighting::Looped => {
                if plan.world {
                    self.light_clusters.skipped();
                }
                ClusterUniform::LOOP
            }
        };
        const FIRST: usize = frame_float::CLUSTER_GRID;
        let mut rows = [0.0; frame_float::CLUSTER_DEPTH + 4 - FIRST];
        for (at, row) in [
            (frame_float::CLUSTER_GRID, clusters.grid.map(f32::from_bits)),
            (frame_float::CLUSTER_DEPTH, clusters.depth),
        ] {
            rows[at - FIRST..][..row.len()].copy_from_slice(&row);
        }
        self.gpu.queue.write_buffer(
            &self.frame_buffer,
            4 * FIRST as u64,
            bytemuck::cast_slice(&rows),
        );
        clusters.grid[3] == 1
    }

    /// The view's parts: its opaque draws, what reads them, then its blended
    /// draws, in one pass where nothing comes between them.
    fn encode_parts(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) -> PartsDrawn {
        let mut drawn;
        self.encode_volume_edges(encoder, view, plan);
        if plan.split() {
            {
                let mut pass = self.begin_opaque(encoder, view, plan, hdr);
                drawn = self.draw_opaque(&mut pass, view, plan);
            }
            drawn.encoded += self.encode_debris(encoder, view, plan, hdr);
            self.encode_volumetric_fog(encoder, view, plan);
            drawn += self.encode_reflecting(encoder, view, plan, hdr);
            self.encode_ray_light(encoder, plan, hdr);
            self.encode_ocean_surface(encoder, view, plan, hdr);
            if plan.water {
                self.water.capture(
                    &self.gpu,
                    encoder,
                    &view.target,
                    plan.water_color.then_some(&hdr.color),
                );
            }
            if !plan.submerged.as_ref().is_some_and(|under| under.splats) {
                self.encode_splat_runs(encoder, view, plan);
            }
            self.lay_volumetric_fog(encoder, view, plan, hdr);
            self.lay_eye_water(encoder, view, plan, hdr);
            // With nothing to draw, only the end of the layer's timing.
            let begin = if plan.draws_over() {
                over_pass
            } else {
                later_pass
            };
            let mut pass = begin(
                encoder,
                "render-wgpu world blended",
                view,
                plan,
                hdr,
                Some(view.target.depth),
                self.finish.layer_writes_between(view.layer, false, true),
            );
            self.bind_parts(
                &mut pass,
                plan,
                self.ambient_occlusion.apply_bind_group(None),
            );
            drawn.encoded += self.draw_over(&mut pass, view, plan);
        } else {
            let mut pass = self.begin_opaque(encoder, view, plan, hdr);
            drawn = self.draw_opaque(&mut pass, view, plan);
            drawn.encoded += self.draw_over(&mut pass, view, plan);
        }
        self.finish.resolve_layer(view.layer, encoder);
        drawn
    }

    /// Bind what every part pipeline reads beside its material: the frame,
    /// `scene` (the occlusion, or what a reflecting material marches), the
    /// decals and the traced shadows.
    fn bind_parts(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        plan: &ViewPlan<'_>,
        scene: &wgpu::BindGroup,
    ) {
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(2, scene, &[]);
        // World views lay the decals; nothing else binds group 3.
        pass.set_bind_group(3, self.decals.bind_group(plan.world), &[]);
        // A world view that rays light or shade binds what they found in 4.
        if let Some(rays) = &plan.rays.group {
            pass.set_bind_group(4, rays, &[]);
        }
    }

    /// Begin the view's pass on its HDR target, cleared as the view starts.
    fn begin_opaque<'e>(
        &mut self,
        encoder: &'e mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) -> wgpu::RenderPass<'e> {
        let whole = view.start == PassStart::Target;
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
            color_attachments: &attachments[..plan.attached],
            // A viewmodel pass breaks depth here, and a world pass clears
            // its backdrop's.
            depth_stencil_attachment: Some(depth_attachment(
                view.target.depth,
                if whole && !plan.shared_occlusion_depth {
                    crate::depth::CLEAR
                } else {
                    wgpu::LoadOp::Load
                },
            )),
            timestamp_writes: self
                .finish
                .layer_writes_between(view.layer, true, !plan.split()),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        view.viewport.set_on(&mut pass);
        if !whole {
            // A viewport of a shared HDR target clears with a triangle,
            // depth included unless the pass keeps it.
            self.finish.clear_viewport(
                &self.gpu.device,
                &mut pass,
                view.target.samples,
                view.start != PassStart::KeepDepth,
                view.motion.as_ref().map(|motion| motion.clear),
                plan.hdr_format.guides,
            );
        }
        pass
    }

    /// Find what the samples of the view's pixels see of its voxel volumes
    /// besides the faces it kept (`volume_edges.rs`), which its opaque draws
    /// then light.
    fn encode_volume_edges(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        if plan.volume_edges.is_empty() {
            return;
        }
        let through = |draw: &EdgeDraw| draw.features.contains(Features::MASK);
        let seen_through = plan.volume_edges.iter().any(through);
        let (faces, covers, size) = self.volume_faces.sampled();
        self.volume_edges.encode(
            &self.gpu,
            encoder,
            (
                &self.layouts.variant_layouts.volume_edges,
                &self.layouts.volume_edges[&seen_through],
            ),
            &crate::volume_edges::Seen {
                frame: &self.frame_buffer,
                parts: &self.parts_buffer,
                volumes: self.volumes.bind_group(),
                faces,
                covers,
                size,
                region: view.viewport,
            },
            plan.volume_edges
                .iter()
                .map(|draw| (draw.number, draw.features.is_material_cells())),
        );
    }

    /// Light the edges of the view's voxel volumes that a pass draws: those of
    /// what is in it, `reflection` where that is what reflects the scene.
    fn draw_volume_edges(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        plan: &ViewPlan<'_>,
        reflection: bool,
        bind: impl Fn(&mut wgpu::RenderPass<'_>, Features),
    ) -> Encoded {
        let pipelines = &self.pipelines[plan.pipelines];
        let mut encoded = Encoded::default();
        for (index, draw) in plan.volume_edges.iter().enumerate() {
            let reflected = reflects(plan.hdr_format, draw.features, draw.pass);
            if reflected == reflection || (reflected && is_volume(draw.features)) {
                pass.set_pipeline(pipelines.edges(draw.pass, draw.features, reflection));
                bind(pass, draw.features);
                pass.set_bind_group(1, self.drawn_part(draw.part).1, &[]);
                self.volume_edges.draw(pass, index);
                encoded += Encoded {
                    draws: 1,
                    draw_calls: 1,
                    pipeline_binds: 1,
                };
            }
        }
        encoded
    }

    /// What the view sees of those of its voxel volumes that are `keeping`,
    /// for the occluder depth to start from and the world pass to light
    /// (`volume_faces.rs`).
    fn encode_volume_faces(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        keeping: Keeping,
    ) {
        if !plan.volume_faces {
            return;
        }
        let shown = (keeping == Keeping::Rest).then(|| self.culling.shown());
        let kept_group =
            (self.volume_faces).kept_group(&self.gpu, &self.layouts.volume_keeping, shown);
        self.volume_faces
            .encode(encoder, view.viewport, keeping, |pass| {
                pass.set_bind_group(0, &self.caster_bind_group, &[]);
                pass.set_bind_group(2, &kept_group, &[]);
                let pipelines = &self.pipelines[plan.pipelines].faces;
                let pipeline = |pass, features| &pipelines[&(features, pass)];
                let kept = |features: Features| keeps_faces(plan.hdr_format, features);
                if plan.culled {
                    let candidates = self.view_candidates(view.layer);
                    let bind = |_: &mut wgpu::RenderPass<'_>, _| {};
                    self.draw_batches_indirect(
                        pass,
                        view.layer,
                        candidates,
                        false,
                        keeping == Keeping::Occluders,
                        kept,
                        pipeline,
                        bind,
                    );
                }
                let mut volumes = self.opaque_batches(view.layer);
                volumes.retain(|draw| kept(self.features_of(draw)));
                self.draw_batches(pass, &volumes, pipeline);
            });
        self.volume_faces.resolve(encoder, keeping);
    }

    /// The opaque parts but the reflecting ones, the selected copies, the
    /// sky's motion and the solid sprites. Leaves the occlusion off.
    fn draw_opaque(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) -> PartsDrawn {
        let occlusion = &self.ambient_occlusion;
        let scene = occlusion.apply_bind_group(plan.occlusion.as_ref());
        self.bind_parts(pass, plan, scene);
        let pipelines = &self.pipelines[plan.pipelines];
        let pipeline = |pass, features| pipelines.get(pass, features);
        let faces = self.faces_groups(plan, |layouts, cells| {
            self.volume_faces.bind_group(
                &self.gpu,
                &layouts.opaque,
                occlusion.apply_entries(plan.occlusion.as_ref()),
                cells,
            )
        });
        let bind = |pass: &mut wgpu::RenderPass<'_>, features: Features| {
            if faces.volumes.is_some() {
                let faces = faces.of(plan.hdr_format, features);
                pass.set_bind_group(2, faces.unwrap_or(scene), &[]);
            }
        };
        let mut drawn = PartsDrawn::default();
        if plan.culled {
            (drawn.encoded, drawn.multi_draws) = self.draw_batches_indirect(
                pass,
                view.layer,
                self.view_candidates(view.layer),
                false,
                false,
                |features| {
                    (!reflects(plan.hdr_format, features, batch::Pass::Opaque)
                        || is_volume(features))
                        && pipelines.takes(features, batch::Pass::Opaque)
                },
                pipeline,
                bind,
            );
        }
        // With GPU culling, the scatter runs the CPU lists beside the
        // candidates.
        let opaque = match &plan.reflecting {
            Some((others, _)) => others,
            None => &self.view_cache(view.layer).list.batches[..plan.blend_start],
        };
        // The reference draws no part of a volume's but its own.
        let taken: Vec<batch::Batch>;
        let opaque = if plan.hdr_format.reference {
            let takes = |draw: &&batch::Batch| pipelines.takes(self.features_of(draw), draw.pass);
            taken = opaque.iter().filter(takes).copied().collect();
            &taken
        } else {
            opaque
        };
        drawn.encoded +=
            self.draw_batches_bound(pass, opaque, pipeline, bind, &mut Bound::default());
        drawn.encoded += self.draw_volume_edges(pass, plan, false, bind);
        if faces.volumes.is_some() {
            pass.set_bind_group(2, scene, &[]);
        }
        drawn.encoded += self.draw_lit_patches(pass, |pass, features| {
            (!reflects(plan.hdr_format, features, pass)).then(|| pipeline(pass, features))
        });
        if plan.selected {
            // Leaves lie many deep: the nearest is found before any is lit
            // (`pipelines::depth_first`).
            let depth = |pass, features, _| pipelines.cut_out.get(&(features, pass));
            let light = |pass, features, _| Some(pipeline(pass, features));
            drawn.encoded += self.draw_selected(pass, None, view.layer, depth);
            drawn.encoded += self.draw_selected(pass, None, view.layer, light);
        }
        // The sky's motion at the far plane, after the opaque world and
        // before what blends over it.
        let marched = match self.sky_clouds {
            SkyClouds::Marched(index) => Some(crate::clouds::CloudFrame { index }),
            _ => None,
        };
        let relit = marched
            .as_ref()
            .and_then(|frame| self.cloud_views.relit_group(frame));
        let changed = match self.sky_clouds {
            SkyClouds::None => false,
            SkyClouds::Flat => self.lamps_lit.1,
            SkyClouds::Marched(_) => self.lamps_lit.1 && relit.is_some(),
        };
        if let Some(pipeline) = pipelines
            .sky_motion(self.sky_clouds.index(), changed)
            .filter(|_| writes_sky_motion(view))
        {
            pass.set_pipeline(pipeline);
            if let (SkyClouds::Flat | SkyClouds::Marched(_), Some(sky)) =
                (self.sky_clouds, &self.sky_bind_group)
            {
                pass.set_bind_group(1, sky, &[]);
            }
            if let Some(frame) = &marched {
                let clouds = self.cloud_views.composite_group(frame);
                pass.set_bind_group(3, relit.filter(|_| changed).unwrap_or(clouds), &[]);
            }
            pass.draw(0..3, 0..1);
            pass.set_bind_group(2, occlusion.apply_bind_group(None), &[]);
        }
        // Blended parts are not in the pre-pass's depth, so the occlusion
        // under them belongs to what they cover: they draw without it.
        if plan.occlusion.is_some() {
            pass.set_bind_group(2, occlusion.apply_bind_group(None), &[]);
        }
        self.effects
            .draw_solid_sprites(pass, plan.hdr_format, &plan.effects);
        drawn
    }

    /// The opaque scene so far, which the reflecting parts march, then those
    /// parts over it in a pass of their own.
    fn encode_reflecting(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) -> PartsDrawn {
        let mut drawn = PartsDrawn::default();
        let Some((_, reflecting)) = &plan.reflecting else {
            return drawn;
        };
        self.water
            .capture(&self.gpu, encoder, &view.target, Some(&hdr.color));
        let occlusion = || (self.ambient_occlusion).apply_entries(plan.occlusion.as_ref());
        let layout = |layout: &'_ Option<wgpu::BindGroupLayout>| {
            layout.clone().expect("a reflecting device's layout")
        };
        let scene =
            self.water
                .reflect_bind_group(&self.gpu, &layout(&self.layouts.reflect), occlusion());
        let faces = self.faces_groups(plan, |layouts, cells| {
            self.volume_faces.bind_group(
                &self.gpu,
                &layout(&layouts.reflecting),
                self.water.reflect_entries(occlusion()),
                cells,
            )
        });
        let mut pass = later_pass(
            encoder,
            "render-wgpu world reflecting",
            view,
            plan,
            hdr,
            Some(view.target.depth),
            None,
        );
        self.bind_parts(&mut pass, plan, &scene);
        let pipelines = &self.pipelines[plan.pipelines];
        let pipeline = |pass, features| pipelines.reflection(pass, features);
        let bind = |pass: &mut wgpu::RenderPass<'_>, features: Features| {
            if faces.volumes.is_some() {
                let faces = faces.of(plan.hdr_format, features);
                pass.set_bind_group(2, faces.unwrap_or(&scene), &[]);
            }
        };
        if plan.culled {
            (drawn.encoded, drawn.multi_draws) = self.draw_batches_indirect(
                &mut pass,
                view.layer,
                self.view_candidates(view.layer),
                false,
                false,
                |features| reflects(plan.hdr_format, features, batch::Pass::Opaque),
                pipeline,
                bind,
            );
        }
        let bound = &mut Bound::default();
        drawn.encoded += self.draw_batches_bound(&mut pass, reflecting, pipeline, bind, bound);
        drawn.encoded += self.draw_volume_edges(&mut pass, plan, true, bind);
        if faces.volumes.is_some() {
            pass.set_bind_group(2, &scene, &[]);
        }
        drawn.encoded += self.draw_lit_patches(&mut pass, |pass, features| {
            reflects(plan.hdr_format, features, pass).then(|| pipeline(pass, features))
        });
        drawn
    }

    /// The light rays trace over the opaque world, added to it.
    fn encode_ray_light(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) {
        if !plan.rays.gi {
            return;
        }
        let Some(shadows) = &self.ray_shadows else {
            return;
        };
        let glass = self.glass_in_sun();
        if let (Some(gi), Some(rays), Some(pipelines)) = (
            self.ray_gi.as_mut(),
            shadows.trace_group(),
            self.slow_passes.paths(glass),
        ) {
            let bowed = self.slow_passes.by_sun(glass, SlowPass::BowedPaths);
            let frame = &self.frame_bind_group;
            gi.encode(encoder, frame, rays, &shadows.glow, pipelines, bowed);
            if !self.ray_gi_withheld {
                gi.composite(encoder, &hdr.color, pipelines);
            }
        }
    }

    /// The splat runs, each into the layer its blended draw composites. A
    /// run keeps its depth and motion only for something after it that reads
    /// them.
    fn encode_splat_runs(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        if plan.blended.runs.is_empty() {
            return;
        }
        let runs: Vec<SplatRun<'_>> = plan
            .blended
            .runs
            .iter()
            .zip(&plan.splats_read)
            .map(|(run, &read_after)| {
                let instances = || run.iter().map(|&instance| &plan.splats[instance]);
                let sets = instances()
                    .flat_map(|instance| {
                        instance
                            .sets
                            .iter()
                            .enumerate()
                            .map(|(index, draw)| (instance.handle, index, draw))
                    })
                    .filter_map(|(handle, index, draw)| {
                        Some(RunSet {
                            set: crate::animated::splat_set(&self.tables, draw.set)?,
                            draw,
                            key: (handle, index),
                        })
                    })
                    .collect();
                // A gridded instance is alone in its run; the instances of a
                // run share its lighting and opacity, and those see-through
                // draw their base meshes in its layer.
                let first = &plan.splats[run[0]];
                SplatRun {
                    sets,
                    depth_range: splat_depth_range(
                        &view.camera.view,
                        instances().map(|instance| &instance.bounds),
                    ),
                    read_after,
                    grid: first.grid.as_ref().map(|grid| (grid, first.bounds)),
                    light: first.light,
                    base: instances()
                        .flat_map(|instance| {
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
            encoder,
            &runs,
            &SplatTarget {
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
                    SplatMotion {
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
                before_sea: (plan.submerged.as_ref()).is_some_and(|under| under.splats),
            },
        );
        self.splats
            .drew_instances(plan.blended.runs.iter().map(Vec::len).sum::<usize>() as u32);
    }

    /// Group 2 of what draws in a pass with the faces the view kept, as
    /// `group` makes it with a pass's layout of one kind of them.
    fn faces_groups(
        &self,
        plan: &ViewPlan<'_>,
        group: impl Fn(&FacesLayouts, Option<&Volumes>) -> wgpu::BindGroup,
    ) -> FacesGroups {
        let cells = (self.layouts.material_cells.as_ref()).filter(|_| plan.material_cells);
        FacesGroups {
            volumes: (plan.volume_faces).then(|| group(&self.layouts.volume_faces, None)),
            cells: cells.map(|layouts| group(layouts, Some(&self.volumes))),
        }
    }

    /// Those of the view's blended faces, once the opaque scene's depth is
    /// copied. Rays find a volume's cells by what they bind.
    fn blended_cells(&self, plan: &ViewPlan<'_>) -> FacesGroups {
        if !plan.water {
            return FacesGroups::default();
        }
        let groups = self.faces_groups(plan, |layouts, cells| {
            self.volume_faces.bind_group(
                &self.gpu,
                &layouts.blended,
                self.water.scene_entries(),
                cells,
            )
        });
        match plan.hdr_format.ray_shadows {
            true => FacesGroups {
                cells: groups.volumes.clone(),
                ..groups
            },
            false => groups,
        }
    }

    /// Those of the view's blended faces that reflect the opaque scene, once
    /// the opaque scene's depth and colour are copied.
    fn blended_reflecting(&self, plan: &ViewPlan<'_>) -> FacesGroups {
        if !plan.panes || !plan.volume_faces {
            return FacesGroups::default();
        }
        self.faces_groups(plan, |layouts, cells| {
            self.volume_faces.bind_group(
                &self.gpu,
                layouts
                    .reflecting
                    .as_ref()
                    .expect("a reflecting device's layout"),
                self.water
                    .reflect_entries(self.ambient_occlusion.apply_entries(None)),
                cells,
            )
        })
    }

    /// Bind in group 2 what a blended draw of `features` reads of the opaque
    /// scene: a volume's faces their own of `faces` (or `reflecting_faces`
    /// when reflecting), water its copies, what reflects it `panes`, and the
    /// others the occlusion off, which stands unless one of those draws.
    fn bind_scene_of(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        plan: &ViewPlan<'_>,
        format: ColorTarget,
        faces: &FacesGroups,
        reflecting: Option<(&FacesGroups, Option<&wgpu::BindGroup>)>,
        features: Features,
    ) {
        if !plan.water {
            return;
        }
        let is_reflecting = reflects(format, features, batch::Pass::Blend);
        let is_refracting =
            features.contains(Features::GLASS_REFRACTION) && !format.submerged && !format.reference;
        let scene = if let Some(faces) = is_reflecting
            .then(|| reflecting.and_then(|(groups, _)| groups.of(format, features)))
            .flatten()
        {
            faces
        } else if let Some(faces) = faces.of(format, features) {
            faces
        } else if features.contains(Features::WATER) || (is_refracting && !is_reflecting) {
            self.water.bind_group()
        } else {
            reflecting
                .and_then(|(_, panes)| panes)
                .filter(|_| is_reflecting)
                .unwrap_or_else(|| self.ambient_occlusion.apply_bind_group(None))
        };
        pass.set_bind_group(2, scene, &[]);
    }

    /// The blended draws, the particles and the overlay lines, over the
    /// opaque ones.
    fn draw_over(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) -> Encoded {
        let pipelines = &self.pipelines[plan.over_pipelines];
        let faces = self.blended_cells(plan);
        let reflecting_faces = self.blended_reflecting(plan);
        let panes = plan.panes.then(|| {
            self.water.reflect_bind_group(
                &self.gpu,
                (self.layouts.reflect.as_ref()).expect("a reflecting device's layout"),
                self.ambient_occlusion.apply_entries(None),
            )
        });
        let mut encoded = self.draw_blended(
            pass,
            plan.over_format,
            &self.view_cache(view.layer).list.batches[plan.blend_start..],
            &plan.effects,
            &plan.blended.order,
            |pass, features| pipelines.get(pass, features),
            |pass, features| {
                self.bind_scene_of(
                    pass,
                    plan,
                    plan.over_format,
                    &faces,
                    Some((&reflecting_faces, panes.as_ref())),
                    features,
                );
            },
        );
        if let Some(card) = self.debris.card.as_ref().filter(|_| plan.debris) {
            pass.set_bind_group(0, &card.frame, &[]);
            if plan.water {
                // Whatever blended last may have left its own there.
                let occlusion = self.ambient_occlusion.apply_bind_group(None);
                pass.set_bind_group(2, occlusion, &[]);
            }
            encoded +=
                self.draw_debris(pass, true, |pass, features| pipelines.found(pass, features));
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
        }
        self.effects.draw_particles(
            pass,
            plan.over_format,
            &plan.effects,
            self.particles.card.as_ref(),
            self.builtins.get(&Builtin::Cube),
        );
        if plan.overlay_lines > 0 {
            encoded.draws += self.overlays.draw(
                pass,
                view.layer,
                plan.over_format,
                view.overlays.unwrap_or_default(),
            );
        }
        encoded
    }

    /// Powder smoke over a world view, before the soft particles, so that
    /// sparks and flame show in it: which view of its own it drew, if any.
    fn encode_powder(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) -> Option<usize> {
        let environment = &self.tables.environment;
        let Some(smoke) = &environment.powder_smoke else {
            return None;
        };
        if !plan.world || plan.wet || plan.hdr_format.reference || smoke.clouds.0.is_empty() {
            return None;
        }
        if self.powder.is_none() {
            // An output waits for the one being made (`prepare_powder`).
            let waits = self.names_targets && !self.reading && !self.still;
            if waits || crate::powder::Powder::refusal(&self.gpu).is_some() {
                return None;
            }
            let layouts = self.powder_layouts();
            self.powder = Some(crate::powder::Powder::new(
                &self.gpu,
                &mut self.layouts.shaders,
                &layouts,
                &[],
            ));
        }
        let rays = (plan.rays.group.as_ref()).filter(|_| plan.hdr_format.ray_shadows);
        if rays.is_some() {
            let layouts = self.powder_layouts();
            if let Some(powder) = &mut self.powder {
                powder.ready_traced(&self.gpu, &mut self.layouts.shaders, &layouts);
            }
        }
        let samples = view.target.samples;
        let depth =
            (self.effects).scene_depth_bind_group(&self.gpu.device, samples, view.target.depth);
        let [x, z, strength, _] = crate::frame::wind_uniform(environment.wind);
        let scene = crate::powder::SmokeScene {
            smoke,
            stirrers: environment.fog_stirrers.values().cloned().collect(),
            wind: glam::Vec3::new(x, 0.0, z) * strength * render_model::WIND_METRES_PER_SECOND,
            time: self.presentation_time,
        };
        let smoke_view = crate::powder::SmokeView {
            camera: view.camera_id,
            viewport: view.viewport,
            matrices: &view.camera,
            samples,
            depth: &depth,
            rays,
            reading: self.reading,
            still: self.still,
        };
        let Some(powder) = &mut self.powder else {
            return None;
        };
        let drawn = powder.encode(
            &self.gpu,
            encoder,
            &self.frame_bind_group,
            &smoke_view,
            &scene,
        )?;
        let mut pass = over_pass(
            encoder,
            "render-wgpu powder smoke",
            view,
            plan,
            hdr,
            None,
            powder.last_writes(),
        );
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(2, &depth, &[]);
        powder.draw(&self.gpu.device, &mut pass, plan.over_format, drawn);
        drop(pass);
        powder.resolve(encoder);
        Some(drawn)
    }

    /// Soft billboards fade against the world's depth, which the world pass
    /// was drawing into, so they draw over its HDR target in a pass of their
    /// own with that depth bound as a texture.
    fn encode_soft_effects(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
        powder: Option<usize>,
    ) {
        if !plan.effects.soft() {
            return;
        }
        let smoke = (powder.zip(self.powder.as_ref())).map(|(view, powder)| powder.seen(view));
        let scene = self.effects.soft_bind_group(
            &self.gpu,
            (view.viewport, view.target.samples),
            view.target.depth,
            smoke.as_ref(),
        );
        let broad = plan.effects.broad().then(|| {
            self.effects.encode_broad(
                &self.gpu.device,
                (
                    encoder,
                    self.finish.particles_writes(plan.world, true, false),
                ),
                (&self.frame_bind_group, &scene),
                (view.viewport, plan.over_format),
                &plan.effects,
                self.particles.card.as_ref(),
            )
        });
        let mut pass = over_pass(
            encoder,
            "render-wgpu particles",
            view,
            plan,
            hdr,
            None,
            (self.finish).particles_writes(plan.world, broad.is_none(), true),
        );
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(2, &scene, &[]);
        if let Some(rays) = &plan.rays.group {
            pass.set_bind_group(4, rays, &[]);
        }
        self.effects
            .draw_soft_sprites(&mut pass, plan.over_format, &plan.effects);
        self.effects.draw_soft_particles(
            &mut pass,
            plan.over_format,
            &plan.effects,
            self.particles.card.as_ref(),
        );
        if let Some(picture) = broad {
            self.effects.draw_broad_over(
                &mut pass,
                plan.over_format,
                &plan.effects,
                self.particles.card.as_ref(),
                picture,
            );
        }
        drop(pass);
        if plan.world {
            self.finish.resolve_particles(encoder);
        }
    }

    /// Rain or snow around the camera, over the finished picture, with the
    /// world's depth bound to hide and fade the drops.
    fn encode_precipitation(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        let Some(precipitation) = &plan.precipitation else {
            return;
        };
        let output = &plan.output;
        let drop_view = self.drop_view(view, plan, output.area);
        self.precipitation.write(
            &self.gpu,
            precipitation,
            self.presentation_time,
            drop_view,
            Drawn::Drops,
        );
        // One sample a pixel: the drops' shader takes the depth's samples.
        let format = ColorTarget {
            samples: 1,
            ..output.rig_format
        };
        self.precipitation
            .prepare_target(&self.gpu.device, &mut self.layouts.shaders, format);
        let mut pass = finished_pass(
            encoder,
            "render-wgpu precipitation",
            output,
            self.finish.precipitation_writes(),
        );
        self.bind_scene_depth(&mut pass, view);
        self.precipitation.draw(
            &self.gpu.device,
            &mut pass,
            (format, view.target.samples),
            precipitation,
        );
        drop(pass);
        self.finish.resolve_precipitation(encoder);
    }

    /// The view as its drops see it, drawn over `area` of a picture.
    fn drop_view(&self, view: &ViewPass<'_>, plan: &ViewPlan<'_>, area: PixelRect) -> DropView {
        let ocean = (self.ocean.as_ref()).filter(|ocean| plan.ocean && ocean.below());
        DropView {
            scale: view.render_scale,
            size: [view.viewport.width as f32, view.viewport.height as f32],
            jitter: view.jitter.unwrap_or_default().to_array(),
            corner: [area.x as f32, area.y as f32],
            drawn: view.viewport.width as f32 / area.width.max(1) as f32,
            ceiling: crate::finish::ceiling(plan.output.rig_format.format),
            sea: ocean.and_then(|ocean| ocean.level(self.presentation_time)),
        }
    }

    /// The sea's waves at the presentation time, and what the view's passes
    /// over it read.
    fn encode_ocean(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        let dry = self.ocean_dry_volumes();
        let reference = plan.hdr_format.reference;
        let drawn = |ocean: &&mut crate::ocean::Ocean| plan.ocean || reference && ocean.active();
        let Some(ocean) = self.ocean.as_mut().filter(drawn) else {
            return;
        };
        let (near, _, _) = crate::depth::near_far(&view.camera.projection);
        let time = ocean.time(self.presentation_time);
        let sea = crate::ocean::SeaView {
            eye: view.camera.eye,
            clip: view.camera.view_proj,
            near,
            time,
            reading: self.reading,
            dry: &dry,
        };
        ocean.encode_view(&self.gpu, encoder, &sea);
        if plan.rays.gi || plan.rays.reflections || reference {
            ocean.encode_rays(&self.gpu, encoder, &sea);
        }
    }

    /// What blends under the sea, into the layer its surface shows, over the
    /// copy of the opaque depth the surface reads too.
    fn encode_submerged(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        let Some(submerged) = &plan.submerged else {
            return;
        };
        if submerged.splats {
            self.encode_splat_runs(encoder, view, plan);
        }
        let Some(mut ocean) = self.ocean.take() else {
            return;
        };
        let depth = self.water.depth();
        let mut pass = ocean
            .submerged
            .begin(&self.gpu, encoder, plan.target_size(), depth);
        view.viewport.set_on(&mut pass);
        self.bind_parts(
            &mut pass,
            plan,
            self.ambient_occlusion.apply_bind_group(None),
        );
        let pipelines = &self.pipelines[submerged.pipelines];
        let faces = self.blended_cells(plan);
        self.draw_blended(
            &mut pass,
            submerged.format,
            &self.view_cache(view.layer).list.batches[plan.blend_start..],
            &plan.effects,
            &submerged.order,
            |pass, features| pipelines.get(pass, features),
            |pass, features| {
                self.bind_scene_of(pass, plan, submerged.format, &faces, None, features);
            },
        );
        self.effects.draw_particles(
            &mut pass,
            submerged.format,
            &plan.effects,
            self.particles.card.as_ref(),
            self.builtins.get(&Builtin::Cube),
        );
        let scene = self
            .effects
            .soft_bind_group(&self.gpu, (view.viewport, 1), depth, None);
        pass.set_bind_group(2, &scene, &[]);
        self.effects
            .draw_soft_sprites(&mut pass, submerged.format, &plan.effects);
        self.effects.draw_soft_particles(
            &mut pass,
            submerged.format,
            &plan.effects,
            self.particles.card.as_ref(),
        );
        drop(pass);
        ocean.submerged.end(encoder);
        self.ocean = Some(ocean);
    }

    /// The sea's surface over a copy of the opaque scene and what blends
    /// under it, with depth, so what blends after it lies over it.
    fn encode_ocean_surface(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) {
        if !plan.ocean {
            return;
        }
        self.water
            .capture(&self.gpu, encoder, &view.target, Some(&hdr.color));
        self.encode_submerged(encoder, view, plan);
        let made = self.slow_passes.sea(plan.hdr_format);
        let Some((ocean, pipelines)) = self.ocean.as_mut().zip(made) else {
            return;
        };
        let scene = self.water.sea_bind_group(
            &self.gpu,
            &ocean.scene_layout,
            ocean.submerged.views(plan.submerged.is_some()),
        );
        let mut mirror = (ocean.mirror).take_if(|_| plan.hdr_format.ray_reflections);
        let mirrored = mirror
            .as_mut()
            .map(|mirror| mirror.target(&self.gpu, plan.target_size(), view.target.samples));
        let mut pass = later_pass_beside(
            encoder,
            "render-wgpu ocean surface",
            view,
            plan,
            hdr,
            Some(view.target.depth),
            mirrored,
            ocean.surface_writes(),
        );
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(2, &scene, &[]);
        if let Some(rays) = &plan.rays.group {
            pass.set_bind_group(4, rays, &[]);
        }
        ocean.draw_surface(&mut pass, pipelines);
        drop(pass);
        ocean.resolve_surface(encoder);
        let rays = pipelines.mirror.as_ref().zip(plan.rays.group.as_ref());
        if let Some((mirror, (pipelines, rays))) = mirror.as_mut().zip(rays) {
            let color = kept_color(&hdr.color, hdr.resolve.as_ref());
            mirror.encode(encoder, pipelines, rays, color, view.viewport, |pass| {
                self.bind_scene_depth(pass, view)
            });
        }
        if let (Some(ocean), Some(mirror)) = (&mut self.ocean, mirror) {
            ocean.mirror = Some(mirror);
        }
    }

    /// The water between the eye and what it sees, where the eye may be in
    /// it.
    fn encode_ocean_under(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) {
        let Some(ocean) = self
            .ocean
            .as_mut()
            .filter(|ocean| plan.ocean && ocean.below())
        else {
            return;
        };
        let Some(water) = ocean.encode_shafts(
            &self.gpu,
            encoder,
            &self.frame_bind_group,
            plan.target_size(),
            &view.viewport,
            plan.submerged.is_some(),
        ) else {
            return;
        };
        let made = self.slow_passes.sea(plan.hdr_format);
        let Some((ocean, pipelines)) = self.ocean.as_ref().zip(made) else {
            return;
        };
        let mut pass = later_pass(
            encoder,
            "render-wgpu ocean under",
            view,
            plan,
            hdr,
            None,
            ocean.under_writes(),
        );
        self.bind_scene_depth(&mut pass, view);
        pass.set_bind_group(3, &water, &[]);
        ocean.draw_under(&mut pass, pipelines);
        drop(pass);
        if let Some(ocean) = &mut self.ocean {
            ocean.resolve_under(encoder);
        }
    }

    /// Bind the frame, and the view's depth as a texture.
    fn bind_scene_depth(&self, pass: &mut wgpu::RenderPass<'_>, view: &ViewPass<'_>) {
        let scene_depth = self.effects.scene_depth_bind_group(
            &self.gpu.device,
            view.target.samples,
            view.target.depth,
        );
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(2, &scene_depth, &[]);
    }

    /// Volumetric fog: a world view's froxel grid lit through its shadows and
    /// integrated, for what mirrors the view to read
    /// (`rusty::lighting::through_seen_fog`) and what blends over it.
    fn encode_volumetric_fog(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        if !plan.fog {
            return;
        }
        let area = view.viewport;
        let traced = self.ray_sun_toward.is_some()
            && self.refresh_ray_trace_group()
            && self.sun_pass_ready(SlowPass::FogLight);
        let glass = self.glass_in_sun();
        let rays = (self.slow_passes.by_sun(glass, SlowPass::FogLight))
            .filter(|_| traced)
            .zip((self.ray_shadows.as_ref()).and_then(crate::ray_shadows::RayShadows::trace_group));
        self.volumetric_fog.encode(
            &self.gpu,
            encoder,
            &self.frame_bind_group,
            rays,
            FogView {
                camera: view.camera_id,
                viewport: [area.x, area.y, area.width, area.height],
                matrices: &view.camera,
                reading: self.reading,
                still: self.still,
            },
            self.options.settings.volumetric_fog,
            crate::volumetric_fog::FogScene::of(&self.tables.environment),
            self.presentation_time,
        );
    }

    /// Lay that fog over what the view drew so far, once its solid surfaces
    /// and its seas have.
    fn lay_volumetric_fog(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) {
        if !plan.fog {
            return;
        }
        let area = view.viewport;
        let samples = view.target.samples;
        let depth =
            (self.effects).scene_depth_bind_group(&self.gpu.device, samples, view.target.depth);
        self.volumetric_fog.lay(
            &self.gpu,
            encoder,
            LaidView {
                color: &hdr.color,
                samples,
                area,
                frame: &self.frame_bind_group,
                frame_layout: &self.layouts.frame,
                depth: &depth,
                depth_layout: self.effects.scene_depth_layouts()[usize::from(samples > 1)],
            },
        );
    }

    /// The water (not the sea) that the view's eye is in or at, once there
    /// is something to draw it with: an output waits for the one being made
    /// (`prepare_eye_water`).
    fn plan_eye_water(&mut self, view: &ViewPass<'_>) -> Option<crate::eye_water::EyeWaterSeen> {
        let tables = &self.tables;
        let seen = crate::eye_water::seen(
            &tables.environment.water_bodies,
            &view.drawn_camera(),
            |id| {
                let row = tables.materials.get(tables.names.get(id)?)?;
                Some((row.descriptor.water.clone()?, row.descriptor.color))
            },
        )?;
        if self.eye_water.is_none() {
            let waits = self.names_targets && !self.reading && !self.still;
            if waits || crate::eye_water::EyeWater::refusal(&self.gpu).is_some() {
                return None;
            }
            let layouts = self.eye_water_layouts();
            self.eye_water = Some(crate::eye_water::EyeWater::new(
                &self.gpu,
                &mut self.layouts.shaders,
                &layouts,
                [],
            ));
        }
        Some(seen)
    }

    /// Lay that water over what the view drew so far, where its rays start in
    /// it, in place of the fog.
    fn lay_eye_water(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        hdr: &HdrViews,
    ) {
        let Some(seen) = &plan.eye_water else {
            return;
        };
        let traced = self.ray_sun_toward.is_some() && self.refresh_ray_trace_group();
        let rays = (self.ray_shadows.as_ref())
            .filter(|_| traced)
            .and_then(crate::ray_shadows::RayShadows::trace_group);
        let Some(water) = &mut self.eye_water else {
            return;
        };
        if let Some(layout) = self.layouts.ray.as_ref().filter(|_| rays.is_some()) {
            water.ready_traced(
                &self.gpu,
                &mut self.layouts.shaders,
                &self.layouts.frame,
                layout,
            );
        }
        let samples = view.target.samples;
        let depth =
            (self.effects).scene_depth_bind_group(&self.gpu.device, samples, view.target.depth);
        water.encode(
            &self.gpu,
            encoder,
            &self.frame_buffer,
            rays,
            seen,
            LaidView {
                color: &hdr.color,
                samples,
                area: view.viewport,
                frame: &self.frame_bind_group,
                frame_layout: &self.layouts.frame,
                depth: &depth,
                depth_layout: self.effects.scene_depth_layouts()[usize::from(samples > 1)],
            },
        );
    }

    /// The sun's glow, then the bloom, exposure and sun shafts read from the
    /// finished HDR colour.
    fn encode_view_post(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        let (post, output) = (&plan.post, &plan.output);
        let (size, viewport) = (output.size, output.viewport());
        // Bloom adds the glow where the world leaves the sky open. A world
        // view with a backdrop takes what the backdrop's pass kept.
        let mut glow_drawn = false;
        if post.glow == Glow::Drawn {
            if let Some(target) = self.finish.glow_target(&self.gpu, size, viewport) {
                glow_drawn = plan.world;
                self.draw_sun_glow(encoder, &target, plan.world);
                if view.layer == ViewLayer::Backdrop {
                    self.finish.uncover_glow(&self.gpu, encoder, size, viewport);
                    self.glow_kept = true;
                }
            }
        }
        if self.tables.environment.auto_exposure.is_none() {
            self.finish.post.reset_exposure();
        }
        if post.encodes() {
            self.exposure_adapted |= post.adapting.is_some();
            // Drops come over the finished picture, and bloom from before it:
            // bright ones draw their glow into that themselves.
            let glowing = plan.precipitation.as_ref().zip(post.bloom);
            let glowing = glowing.filter(|(drops, bloom)| Precipitation::glows(drops, *bloom));
            if let Some((precipitation, bloom)) = glowing {
                let area = PixelRect {
                    x: 0,
                    y: 0,
                    width: (output.area.width / 2).max(1),
                    height: (output.area.height / 2).max(1),
                };
                self.precipitation.write(
                    &self.gpu,
                    precipitation,
                    self.presentation_time,
                    self.drop_view(view, plan, area),
                    Drawn::Glow(bloom),
                );
            }
            let mut draw_glow = glowing.map(|(precipitation, _)| {
                let scene_depth = self.effects.scene_depth_bind_group(
                    &self.gpu.device,
                    view.target.samples,
                    view.target.depth,
                );
                let (gpu, frame, drops) =
                    (&self.gpu, &self.frame_bind_group, &mut self.precipitation);
                move |encoder: &mut wgpu::CommandEncoder, mip: &wgpu::TextureView| {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("render-wgpu glow of drops"),
                        color_attachments: &[Some(kept_color(mip, None))],
                        ..Default::default()
                    });
                    pass.set_bind_group(0, frame, &[]);
                    pass.set_bind_group(2, &scene_depth, &[]);
                    let samples = view.target.samples;
                    drops.draw_glow(&gpu.device, &mut pass, samples, precipitation.drops);
                }
            });
            self.finish.encode_post(
                &self.gpu,
                encoder,
                size,
                viewport,
                post.bloom,
                (plan.world && post.glow != Glow::None, glow_drawn),
                (draw_glow.as_mut()).map(|draw| draw as crate::post::DrawGlow<'_>),
                post.adapting,
                post.shafts.map(|(uv, length, _)| (uv, length)),
                self.presentation_time,
                plan.world,
            );
        }
    }

    /// The finished world into the view's image, over its background; `apart`
    /// when what blends has left what fogs it.
    fn encode_finish(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
        apart: bool,
    ) {
        let (post, output) = (&plan.post, &plan.output);
        let finish = FinishPost {
            bloom: post.bloom.map_or(0.0, |bloom| bloom.intensity),
            shafts: post.shafts.map_or(0.0, |(_, _, strength)| strength),
            auto_exposure: self.tables.environment.auto_exposure.is_some(),
            fog: plan.fog,
            // Volumetric fog replaces the analytic fog as far as it
            // reaches: a world view's own, and for the backdrop the
            // world's, which covers it there.
            analytic_start: match view.layer {
                ViewLayer::World if !plan.fog => 0.0,
                ViewLayer::World | ViewLayer::Backdrop => {
                    self.volumetric_fog_reach().unwrap_or(0.0)
                }
                ViewLayer::Viewmodel => 0.0,
            },
        };
        // What the view's blended draws left, at the size they drew at.
        let apart = apart.then(|| crate::finish::DrawnApart {
            size: plan.size,
            scale: view.viewport.width as f32 / output.area.width.max(1) as f32,
        });
        self.finish.encode(
            &self.gpu,
            encoder,
            &output.target,
            output.viewport(),
            [&self.frame_buffer, &self.cloud_regions_buffer],
            finish,
            apart,
            plan.world,
        );
    }

    /// The volumetric clouds and rain between the eye and what the view drew,
    /// over the finished image: the background's lie behind it all.
    fn encode_clouds_before(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &ViewPass<'_>,
        plan: &ViewPlan<'_>,
    ) {
        let SkyClouds::Marched(index) = self.sky_clouds else {
            return;
        };
        let lit = !self.cloud_lamps().is_empty();
        let (Some(clouds), Some(sky)) = (self.cloudscape.drawn(lit), &self.sky_bind_group) else {
            return;
        };
        if view.layer == ViewLayer::Viewmodel || plan.wet || !view.sky {
            return;
        }
        let samples = view.target.samples;
        let depth =
            (self.effects).scene_depth_bind_group(&self.gpu.device, samples, view.target.depth);
        let output = &plan.output;
        self.cloud_views.encode_front(
            &self.gpu,
            &mut self.layouts,
            encoder,
            &clouds,
            &crate::clouds::CloudFrame { index },
            &crate::clouds::FrontView {
                samples,
                depth: &depth,
                depth_layouts: self.effects.scene_depth_layouts(),
                depth_viewport: view.viewport,
                image: output.target.color,
                format: output.target.key().format,
                area: output.area,
                reading: self.reading,
            },
            [&self.frame_bind_group, sky],
            self.finish.clouds_before_writes(),
        );
        self.finish.resolve_clouds_before(encoder);
    }

    /// The rigs placed in the viewport, over the finished image.
    fn encode_finished_rigs(&mut self, encoder: &mut wgpu::CommandEncoder, plan: &ViewPlan<'_>) {
        if !plan.effects.finishes() {
            return;
        }
        let output = &plan.output;
        let mut pass = finished_pass(encoder, "render-wgpu finished parts rigs", output, None);
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        self.effects
            .draw_finished(&mut pass, output.rig_format, &plan.effects);
    }

    /// After the view's encoder was submitted: read back the timers and
    /// counters of the stages it holds.
    fn view_submitted(&mut self, view: &ViewPass<'_>, plan: &ViewPlan<'_>, encoded: ViewEncoded) {
        self.effects.grid_submitted();
        self.splats.submitted();
        if let Some(card) = &mut self.particles.card {
            card.submitted();
        }
        if let Some(card) = self.debris.card.as_mut().filter(|_| plan.debris) {
            card.submitted();
        }
        if plan.fog {
            self.volumetric_fog.submitted();
        }
        if let Some(water) = self.eye_water.as_mut().filter(|_| plan.eye_water.is_some()) {
            water.submitted();
        }
        if let Some(powder) = self.powder.as_mut().filter(|_| encoded.powder) {
            powder.submitted();
        }
        if let Some(shadows) = self.ray_shadows.as_mut().filter(|_| plan.rays.mask) {
            shadows.submitted();
        }
        if let Some(particles) = (self.ray_particles.as_mut()).filter(|_| encoded.ray_particles) {
            particles.submitted();
        }
        if let Some(direct) = self.ray_direct.as_mut().filter(|_| plan.rays.direct) {
            direct.submitted();
        }
        if let Some(gi) = self.ray_gi.as_mut().filter(|_| plan.rays.gi) {
            gi.submitted();
        }
        if let Some(ocean) = self.ocean.as_mut().filter(|_| plan.ocean) {
            ocean.submitted();
        }
        if plan.water || plan.ocean || plan.reflecting.is_some() {
            self.water.submitted();
        }
        if plan.occlusion.is_some() {
            self.ambient_occlusion.submitted();
        }
        if plan.volume_faces {
            self.volume_faces.submitted();
        }
        if !plan.volume_edges.is_empty() {
            self.volume_edges.submitted();
        }
        if encoded.shadow_layers > 0 {
            let timer = match view.layer {
                ViewLayer::Backdrop => &mut self.backdrop_shadow_timer,
                _ => &mut self.shadow_timer,
            };
            if let Some(timer) = timer {
                timer.submitted();
            }
        }
        self.finish.submitted();
        if encoded.clustered {
            self.light_clusters.submitted();
        }
        if plan.world {
            self.occlusion.submitted();
        }
        if plan.selected {
            if plan.world {
                self.scatter_select.submitted();
            } else {
                self.backdrop_select.submitted();
            }
        }
        if plan.culled {
            self.culling.drew(encoded.multi_draws);
            self.culling.submitted();
        }
    }
}

/// Under a motion target a world pass writes the sky's motion where it
/// leaves the sky (or its backdrop) open (`motion.rs`).
fn writes_sky_motion(view: &ViewPass<'_>) -> bool {
    view.layer == ViewLayer::World && view.sky && view.motion.is_some()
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

/// Begin a later pass over what the view drew, keeping it: its HDR colour,
/// its motion and guide targets when it has them, and `depth` to test
/// against.
fn later_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    view: &ViewPass<'_>,
    plan: &ViewPlan<'_>,
    hdr: &HdrViews,
    depth: Option<&wgpu::TextureView>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    later_pass_beside(
        encoder,
        label,
        view,
        plan,
        hdr,
        depth,
        None,
        timestamp_writes,
    )
}

/// The same, with a target of the pass's own, cleared, after the view's.
#[allow(clippy::too_many_arguments)]
fn later_pass_beside<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    view: &ViewPass<'_>,
    plan: &ViewPlan<'_>,
    hdr: &HdrViews,
    depth: Option<&wgpu::TextureView>,
    beside: Option<&wgpu::TextureView>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    let motion = view.motion.as_ref();
    let [diffuse, specular, normal] =
        motion.map_or([None, None, None], |motion| motion.guide_attachments(false));
    let mut attachments = vec![
        Some(kept_color(&hdr.color, hdr.resolve.as_ref())),
        motion.map(crate::motion::MotionPass::kept),
        diffuse,
        specular,
        normal,
    ];
    attachments.truncate(plan.attached);
    attachments.extend(beside.map(|view| {
        Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })
    }));
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &attachments,
        depth_stencil_attachment: depth.map(|depth| depth_attachment(depth, wgpu::LoadOp::Load)),
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    view.viewport.set_on(&mut pass);
    pass
}

/// Begin a pass over the view's finished picture, and its motion where a
/// temporal stage reads that next.
fn finished_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    output: &ViewOutput<'_>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    let motion = output.rig_motion.as_ref();
    let attachments = [
        Some(kept_color(output.target.color, None)),
        motion.map(|motion| kept_color(motion, None)),
    ];
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &attachments[..1 + usize::from(motion.is_some())],
        depth_stencil_attachment: None,
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    output.area.set_on(&mut pass);
    pass
}

/// Begin a pass of what blends over the view: beside the colour and the motion
/// it leaves the finish what distance fog takes apart, where the view has that
/// (`ColorTarget::fog_apart`).
fn over_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    view: &ViewPass<'_>,
    plan: &ViewPlan<'_>,
    hdr: &HdrViews,
    depth: Option<&wgpu::TextureView>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    let Some(apart) = &hdr.apart else {
        return later_pass(encoder, label, view, plan, hdr, depth, timestamp_writes);
    };
    let [light, hidden, covers] = &apart.views;
    let first = !apart.drawn.replace(true);
    let left = |view| {
        let mut attachment = kept_color(view, None);
        if first {
            attachment.ops.load = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        }
        Some(attachment)
    };
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[
            Some(kept_color(&hdr.color, hdr.resolve.as_ref())),
            (view.motion.as_ref()).map(crate::motion::MotionPass::kept),
            left(light),
            left(hidden),
            left(covers),
        ],
        depth_stencil_attachment: depth.map(|depth| depth_attachment(depth, wgpu::LoadOp::Load)),
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    view.viewport.set_on(&mut pass);
    pass
}

fn kept_color<'a>(
    view: &'a wgpu::TextureView,
    resolve_target: Option<&'a wgpu::TextureView>,
) -> wgpu::RenderPassColorAttachment<'a> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Load,
            store: wgpu::StoreOp::Store,
        },
    }
}
