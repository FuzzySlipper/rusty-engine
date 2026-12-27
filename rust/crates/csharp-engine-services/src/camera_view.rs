use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::Arc,
};

use crate::composition::borrowed_utf8;
use crate::operation_diagnostics::serve;
use csharp_engine_abi::*;
use render_host_contracts::{
    RendererCameraBasis, RendererCameraInterpolation, RendererCameraMotion, RendererCameraPose,
    RendererCameraProjection, RendererCompositionCamera, RendererCompositionPresentation,
    RendererCompositionTarget, RendererCompositionView, RendererViewComposition,
    RendererViewTarget, RendererViewport,
};
use render_model::{
    AtmosphereDescriptor, AutoExposureDescriptor, BloomDescriptor, CloudsDescriptor,
    ColorGradingDescriptor, EnvironmentOp, FogDescriptor, IndirectAmbient, IndirectLightDescriptor,
    PrecipitationDescriptor, PrecipitationShape, RenderDiff, SkyBackgroundDescriptor,
    SkyLightDescriptor, SnowDescriptor, SunShaftsDescriptor, ToneMappingDescriptor,
    ToneMappingOperator, WetnessDescriptor, WindDescriptor,
};

use render_projection::Zoom;

use crate::voxel_scene_presentation::Sight;
use crate::{
    appearance::RuntimeAppearanceCall, composition::borrowed_slice, CsharpEngineServicesError,
};

/// The snow's colour when a request gives none: a slightly blue white,
/// linear.
pub(crate) const SNOW_WHITE: [f32; 3] = [0.82, 0.86, 0.92];

#[derive(Default)]
struct CameraState {
    cameras: BTreeMap<u64, CameraEntry>,
    targets: BTreeMap<u64, CameraTargetState>,
    views: Vec<NativeCameraCompositionView>,
    presentations: Vec<NativeCameraCompositionPresentation>,
    /// `SetActiveCamera` keeps this convenience selection live. Explicit
    /// compositions clear it and own their copied viewports independently.
    active_camera: Option<u64>,
    /// The settings that draw with the product's textures or shaders, as the
    /// product asked for them. Release, shutdown and restaging all go by
    /// this one table.
    textured: BTreeMap<Textured, TexturedSetting>,
    /// The wetness and snow in force (`ReadWetness`, `ReadSnow`), as the
    /// last `SetWetness` and `SetSnow` left them.
    wetness: Option<WetnessDescriptor>,
    snow: Option<SnowDescriptor>,
    next_camera: u64,
    next_target: u64,
    /// The renderer composition `views` and `presentations` describe.
    composition: RetainedComposition,
}

/// A renderer composition kept current by each camera change: a camera's
/// or target's value change patches its own entries, and a change to which
/// cameras and targets the views name builds it again. Every view and
/// presentation names a live camera and target: `set_composition` admits
/// only live ones, and removal drops or remaps the views that named them.
#[derive(Default)]
struct RetainedComposition {
    /// The cameras and targets the views and presentations name, by handle.
    cameras: BTreeMap<u64, RendererCompositionCamera>,
    targets: BTreeMap<u64, RendererCompositionTarget>,
    /// In the order of `CameraState::views` and `::presentations`.
    views: Vec<RendererCompositionView>,
    presentations: Vec<RendererCompositionPresentation>,
}

/// The height a view is taken to have while no page reports its surface, as
/// headless.
const UNREPORTED_HEIGHT: f64 = 1080.0;
const UNREPORTED_WIDTH: f64 = 1920.0;

/// The vertical field of view a view narrower than is zoomed in, in degrees.
const ZOOMED_BELOW: f64 = 50.0;

struct CameraEntry {
    descriptor: NativeCameraDescriptor,
    motion: Option<RendererCameraMotion>,
    /// Starts at one because zero is never a renderer sample identity. This
    /// identity is retained per live camera, not supplied by the product.
    next_sample_id: u64,
    /// The product UI element its primary views follow, if any.
    viewport_anchor: Option<String>,
}

#[derive(Clone, Copy)]
struct CameraTargetState {
    descriptor: NativeCameraTargetDescriptor,
    revision: u64,
}

/// What an environment value's check found
/// (`render_model::EnvironmentCheck`): a refusal with its setter's code, or
/// what it perceived and draws as given.
fn environment_checked(
    code: &'static str,
    check: render_model::EnvironmentCheck,
) -> Result<Option<&'static str>, CsharpEngineServicesError> {
    check.map_err(|what| CsharpEngineServicesError::new(code, what))
}

/// The moon a request draws, without its texture, which resolves when the
/// call finishes.
fn moon_descriptor(request: &NativeMoonRequest) -> render_model::MoonDescriptor {
    render_model::MoonDescriptor {
        direction: [
            request.direction.x,
            request.direction.y,
            request.direction.z,
        ],
        radius_degrees: request.radius_degrees,
        color: [request.color.x, request.color.y, request.color.z],
        radiance: request.radiance,
        phase: request.phase.clamp(0.0, 1.0),
        earthshine: request.earthshine.clamp(0.0, 1.0),
        halo: request.halo,
        light_intensity: request.light_intensity,
        texture: None,
        uv_min: [request.uv_min.x, request.uv_min.y],
        uv_max: [request.uv_max.x, request.uv_max.y],
    }
}

/// A setting that may draw with the product's textures or a shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Textured {
    Moon(usize),
    Stars,
    DecalAtlas,
    ImageEffect,
    Background,
    /// The last, so that decals follow every other key (`decal_count`).
    Decal(u64),
}

impl Textured {
    /// The change that takes the setting away.
    fn removal(self) -> EnvironmentOp {
        match self {
            Textured::Moon(slot) => EnvironmentOp::SetMoon {
                slot: slot as u32,
                moon: None,
            },
            Textured::Stars => EnvironmentOp::SetStars { stars: None },
            Textured::DecalAtlas => EnvironmentOp::SetDecalAtlas { atlas: None },
            Textured::ImageEffect => EnvironmentOp::SetImageEffect { effect: None },
            Textured::Background => EnvironmentOp::SetSkyBackground { background: None },
            Textured::Decal(id) => EnvironmentOp::RemoveDecal { id },
        }
    }
}

/// A [`Textured`] setting as the product asked for it, by handle. Its
/// descriptor is resolved as a call finishes, once for all the call did to
/// it: a texture released by then resolves to none.
#[derive(Debug, Clone)]
enum TexturedSetting {
    Color([f32; 4]),
    Sky(u64),
    SkyBlend {
        first: u64,
        second: u64,
        amount: f32,
    },
    Moon(NativeMoonRequest),
    Stars(NativeStarsRequest),
    DecalAtlas(NativeDecalAtlasRequest),
    ImageEffect(NativeImageEffectRequest),
    Decal(PlacedDecal),
}

impl TexturedSetting {
    /// The product's resources it draws with, 0 for none.
    fn resources(&self) -> [u64; 3] {
        let atlas = |atlas: &NativeDecalAtlasRequest| {
            [atlas.color, atlas.normals, atlas.emission].map(|texture| texture.value)
        };
        match self {
            Self::Color(_) => [0; 3],
            Self::Sky(texture) => [*texture, 0, 0],
            Self::SkyBlend { first, second, .. } => [*first, *second, 0],
            Self::Moon(moon) => [moon.texture.value, 0, 0],
            Self::Stars(stars) => [stars.catalogue.value, stars.band.value, 0],
            Self::DecalAtlas(request) => atlas(request),
            Self::ImageEffect(effect) => {
                [effect.shader, effect.texture_a, effect.texture_b].map(|resource| resource.value)
            }
            Self::Decal(placed) => placed.atlas.as_ref().map_or([0; 3], atlas),
        }
    }
}

/// What the open call changed, for its frame.
#[derive(Default)]
struct CameraChanges {
    /// Whether a camera change this call publishes the composition.
    composition: bool,
    environment: Vec<EnvironmentOp>,
    textured: BTreeSet<Textured>,
    /// Backdrop links set (Some) or cleared (None) this call, by camera
    /// handle (0: every view's).
    backdrops: Vec<(u64, Option<BackdropLink>)>,
    /// How long each decal placed this call shows and fades, stamped when
    /// the call is published.
    decal_lives: BTreeMap<u64, DecalLife>,
}

/// Engine-owned typed camera/view projection. Product facts are copied at the
/// ABI edge; this owner derives private renderer identifiers and publishes the
/// complete active view against the current host surface.
/// A backdrop link as the product gave it: an exact world anchor, resolved
/// into the local frame of `session` (0: none, the anchor is local) each
/// time that session's origin moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BackdropLink {
    session: u64,
    anchor: core_space::GlobalPosition,
    origin: [f64; 3],
    scale: f64,
}

/// The local frame a thing is placed in: a spatial session's (0: none), by
/// the cell of its world origin.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct SkyFrame {
    session: u64,
    origin: [i64; 3],
}

impl SkyFrame {
    /// Goes to where its session's origin is now, metres from where it was;
    /// None when it has not moved.
    fn follow(&mut self, origin: impl Fn(u64) -> Option<[i64; 3]>) -> Option<[f64; 3]> {
        if self.session == 0 {
            return None;
        }
        let before = std::mem::replace(&mut self.origin, origin(self.session)?);
        let moved = [0, 1, 2].map(|axis| (self.origin[axis] - before[axis]) as f64);
        (moved != [0.0; 3]).then_some(moved)
    }
}

/// The clouds as last emitted, each in the frame it was placed in: a layer
/// whose drift changes goes on from where it is, and so does a region placed
/// again with the same centre; both follow their session's world origin.
#[derive(Default)]
struct PlacedClouds {
    /// The frame of the layer the open call sets.
    frame: SkyFrame,
    layer: Option<(SkyFrame, CloudsDescriptor)>,
    /// The frames of the regions the open call places.
    region_frames: BTreeMap<u32, SkyFrame>,
    regions: BTreeMap<u32, PlacedRegion>,
    /// The frames of the lights the open call places, and the lights.
    light_frames: BTreeMap<u32, SkyFrame>,
    lights: BTreeMap<u32, (SkyFrame, render_model::CloudLightDescriptor)>,
}

/// A cloud region as last emitted.
struct PlacedRegion {
    frame: SkyFrame,
    /// The centre the product gave, and where that place is in the frame now.
    given: [f32; 2],
    start: [f64; 2],
    region: render_model::CloudRegionDescriptor,
}

impl PlacedRegion {
    /// Its session's origin moved so many metres.
    fn shift(&mut self, [x, y, z]: [f64; 3]) {
        self.start = [self.start[0] - x, self.start[1] - z];
        let [east, south] = self.region.center;
        self.region.center = [east - x as f32, south - z as f32];
        self.region.ground -= y as f32;
    }

    /// Whether a product that gives this centre leaves it where it is: the
    /// one it gave before, or the same place from the origin as it is now.
    fn placed_at(&self, center: [f32; 2]) -> bool {
        const SAME_PLACE: f64 = 0.1;
        center == self.given
            || [0, 1].iter().all(|&axis: &usize| {
                (f64::from(center[axis]) - self.start[axis]).abs() < SAME_PLACE
            })
    }
}

impl PlacedClouds {
    /// Places what `change` sets at presentation second `now`.
    fn place(&mut self, change: &mut EnvironmentOp, now: f64) {
        match change {
            EnvironmentOp::SetClouds {
                clouds: Some(clouds),
            } => {
                let frame = self.frame;
                clouds.ground = -frame.origin[1] as f32;
                clouds.altitude += clouds.ground;
                if let Some((last_frame, last)) = &self.layer {
                    (clouds.drifted, clouds.since) = if last.drift == clouds.drift {
                        (last.drifted, last.since)
                    } else {
                        (last.drifted_at(now), now)
                    };
                    if last_frame.session == frame.session {
                        clouds.drifted = [0, 1].map(|axis| {
                            let cell = 2 * axis;
                            clouds.drifted[axis]
                                - (frame.origin[cell] - last_frame.origin[cell]) as f64
                        });
                    }
                }
                self.layer = Some((frame, *clouds));
            }
            EnvironmentOp::SetCloudRegion { id, region } => {
                let frame = self.region_frames.get(id).copied().unwrap_or_default();
                let given = region.center;
                let mut start = given.map(f64::from);
                region.ground = -frame.origin[1] as f32;
                region.since = now;
                if let Some(last) =
                    (self.regions.get_mut(id)).filter(|last| last.frame.session == frame.session)
                {
                    if let Some(moved) = last.frame.follow(|_| Some(frame.origin)) {
                        last.shift(moved);
                    }
                    if last.placed_at(given) {
                        start = last.start;
                        (region.center, region.since) = if last.region.drift == region.drift {
                            (last.region.center, last.region.since)
                        } else {
                            (last.region.center_at(now).map(|metres| metres as f32), now)
                        };
                    }
                }
                let placed = PlacedRegion {
                    frame,
                    given,
                    start,
                    region: *region,
                };
                self.regions.insert(*id, placed);
            }
            EnvironmentOp::RemoveCloudRegion { id } => {
                self.regions.remove(id);
            }
            EnvironmentOp::SetCloudLight { id, light } => {
                let frame = self.light_frames.get(id).copied().unwrap_or_default();
                light.ground = -frame.origin[1] as f32;
                self.lights.insert(*id, (frame, *light));
            }
            EnvironmentOp::RemoveCloudLight { id } => {
                self.lights.remove(id);
            }
            _ => {}
        }
    }

    /// What stands in a session whose world origin moved, again.
    fn followed(&mut self, origin: impl Fn(u64) -> Option<[i64; 3]>) -> Vec<EnvironmentOp> {
        let mut changes = Vec::new();
        if let Some((frame, layer)) = &mut self.layer {
            if let Some([x, y, z]) = frame.follow(&origin) {
                layer.drifted = [layer.drifted[0] - x, layer.drifted[1] - z];
                layer.altitude -= y as f32;
                layer.ground -= y as f32;
                changes.push(EnvironmentOp::SetClouds {
                    clouds: Some(*layer),
                });
            }
        }
        for (id, placed) in &mut self.regions {
            if let Some(moved) = placed.frame.follow(&origin) {
                placed.shift(moved);
                changes.push(EnvironmentOp::SetCloudRegion {
                    id: *id,
                    region: placed.region,
                });
            }
        }
        for (id, (frame, light)) in &mut self.lights {
            if let Some([x, y, z]) = frame.follow(&origin) {
                let [east, south] = light.center;
                light.center = [east - x as f32, south - z as f32];
                light.ground -= y as f32;
                changes.push(EnvironmentOp::SetCloudLight {
                    id: *id,
                    light: *light,
                });
            }
        }
        changes
    }
}

pub(crate) struct RuntimeCameraViewBridge {
    state: CameraState,
    /// Every live backdrop link by camera handle (0: every view's), and the
    /// renderer descriptors last emitted for them.
    backdrop_links: BTreeMap<u64, BackdropLink>,
    backdrop_emitted: BTreeMap<u64, render_model::BackdropDescriptor>,
    /// The indirect light volume as last emitted, with the session whose
    /// world origin it follows (0: none).
    indirect_light: Option<(u64, IndirectLightDescriptor)>,
    /// The clouds as last emitted.
    clouds: PlacedClouds,
    /// The spatial sessions' world origins, which world anchors resolve in.
    spatial: Option<crate::spatial::SpatialCollisionSource>,
    surface: NativeCameraSurfaceReadout,
    /// The anchored UI rects of the same report as `surface`.
    viewport_anchors: render_host_contracts::RendererViewportAnchors,
    /// What the open call changed.
    changes: CameraChanges,
    warnings: crate::diagnostics::RequestWarnings,
}

impl RuntimeCameraViewBridge {
    pub(crate) fn new() -> Self {
        Self {
            state: CameraState {
                cameras: BTreeMap::new(),
                targets: BTreeMap::new(),
                views: Vec::new(),
                presentations: Vec::new(),
                active_camera: None,
                textured: BTreeMap::new(),
                wetness: None,
                snow: None,
                next_camera: 1,
                next_target: 1,
                composition: RetainedComposition::default(),
            },
            // Until the runtime reports otherwise, assume someone watches.
            surface: NativeCameraSurfaceReadout {
                watching: true,
                ..Default::default()
            },
            viewport_anchors: BTreeMap::new(),
            changes: CameraChanges::default(),
            warnings: Default::default(),
            backdrop_links: BTreeMap::new(),
            backdrop_emitted: BTreeMap::new(),
            indirect_light: None,
            clouds: PlacedClouds::default(),
            spatial: None,
        }
    }

    pub(crate) fn bind_spatial(&mut self, spatial: crate::spatial::SpatialCollisionSource) {
        self.spatial = Some(spatial);
    }

    pub(crate) fn bind_diagnostics_sink(
        &mut self,
        sink: runtime_diagnostics::RuntimeDiagnosticsSink,
    ) {
        self.warnings.bind(sink);
    }

    /// Makes one change to the environment.
    fn change(&mut self, change: EnvironmentOp) {
        self.changes.environment.push(change);
    }

    /// Warns of what a change's checks perceived, once that change is
    /// applied: a refused change warns of nothing.
    fn warn_perceived(&mut self, perceived: Perceived) {
        for (code, message) in perceived {
            self.warnings.warn(code, || message);
        }
    }

    /// Warns of what an environment setter perceived and drew as given,
    /// once its change is applied.
    fn warn_drawn(&mut self, code: &'static str, perceived: Option<&'static str>) {
        if let Some(what) = perceived {
            self.warnings.warn(code, || what.to_owned());
        }
    }

    /// Warns once for each kind of item `scene`, the committed environment,
    /// holds more of than the renderer draws: it keeps them all and draws
    /// those with the lowest ids.
    pub(crate) fn warn_past_limits(&mut self, scene: &render_model::SceneEnvironment) {
        for (code, what, held, limit) in [
            (
                "CSHARP_CLOUD_REGION_LIMIT",
                "cloud regions",
                scene.cloud_regions.len(),
                render_model::CloudRegionDescriptor::MAX_REGIONS,
            ),
            (
                "CSHARP_CLOUD_LIGHT_LIMIT",
                "cloud lights",
                (scene.cloud_lights.values())
                    .filter(|light| light.is_lit())
                    .count(),
                render_model::CloudLightDescriptor::MAX_LIGHTS,
            ),
            (
                "CSHARP_FOG_VOLUME_LIMIT",
                "fog volumes",
                scene.fog_volumes.len(),
                render_model::FogVolumeDescriptor::MAX_VOLUMES,
            ),
            (
                "CSHARP_FOG_REGION_LIMIT",
                "fog regions",
                scene.fog_regions.len(),
                render_model::FogRegionDescriptor::MAX_REGIONS,
            ),
            (
                "CSHARP_FOG_STIRRER_LIMIT",
                "fog stirrers",
                scene.fog_stirrers.len(),
                render_model::FogStirrerDescriptor::MAX_STIRRERS,
            ),
        ] {
            if held > limit {
                self.warnings.warn(code, || {
                    format!("{held} {what} are set and {limit} draw: the ones with the lowest ids")
                });
            }
        }
        for (id, field) in &scene.fog_fields {
            let Some(region) = scene.fog_regions.get(id) else {
                continue;
            };
            if field.cells != region.cells() {
                self.warnings.warn("CSHARP_FOG_FIELD", || {
                    format!(
                        "fog region {id} has {:?} cells and its field {:?}: it draws without it",
                        region.cells(),
                        field.cells
                    )
                });
            }
        }
    }

    /// The backdrop links this call set or cleared, applied, then every
    /// link resolved into its session's current frame: a `SetBackdrop` for
    /// each whose descriptor changed (a new link, or its session's origin
    /// moved) and a removal for each that went. A link whose session ended
    /// is dropped.
    fn backdrop_operations(&mut self) -> Vec<RenderDiff> {
        for (camera, link) in &std::mem::take(&mut self.changes.backdrops) {
            match link {
                Some(link) => {
                    self.backdrop_links.insert(*camera, *link);
                }
                None => {
                    self.backdrop_links.remove(camera);
                }
            }
        }
        let spatial = self.spatial.as_ref();
        let desired: BTreeMap<u64, render_model::BackdropDescriptor> = self
            .backdrop_links
            .iter()
            .filter_map(|(camera, link)| {
                let origin = if link.session == 0 {
                    core_space::WorldOrigin::ZERO
                } else {
                    spatial?.world_origin(NativeSpatialSessionHandle {
                        value: link.session,
                    })?
                };
                let cell = origin.cell();
                let anchor: [f64; 3] = std::array::from_fn(|axis| {
                    (i128::from(link.anchor.cell()[axis]) - i128::from(cell[axis])) as f64
                        + link.anchor.offset()[axis]
                });
                Some((
                    *camera,
                    render_model::BackdropDescriptor {
                        anchor,
                        origin: link.origin,
                        scale: link.scale,
                    },
                ))
            })
            .collect();
        let camera_id = |camera: u64| (camera != 0).then(|| format!("csharp-camera-{camera}"));
        let mut operations = Vec::new();
        for (camera, backdrop) in &desired {
            if self.backdrop_emitted.get(camera) != Some(backdrop) {
                operations.push(RenderDiff::Environment(EnvironmentOp::SetBackdrop {
                    camera: camera_id(*camera),
                    backdrop: Some(*backdrop),
                }));
            }
        }
        for camera in self.backdrop_emitted.keys() {
            if !desired.contains_key(camera) {
                operations.push(RenderDiff::Environment(EnvironmentOp::SetBackdrop {
                    camera: camera_id(*camera),
                    backdrop: None,
                }));
            }
        }
        self.backdrop_emitted = desired;
        operations
    }

    /// The indirect light volume again if its session's origin moved: the
    /// same box of the world, seen from the new origin.
    fn indirect_light_operation(&mut self) -> Option<RenderDiff> {
        let (session, light) = self.indirect_light.as_mut()?;
        let session = NativeSpatialSessionHandle { value: *session };
        let origin = self.spatial.as_ref()?.world_origin(session)?.cell();
        if light.origin == origin {
            return None;
        }
        for axis in 0..3 {
            light.center[axis] -= (origin[axis] - light.origin[axis]) as f32;
        }
        light.origin = origin;
        Some(RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: Some(*light),
        }))
    }

    /// Where a camera at world `position` stands in the backdrop under
    /// the link its views take (its own, else every view's) as last
    /// resolved by `backdrop_operations`; None without one.
    pub(crate) fn backdrop_eye(&self, camera: u64, position: [f64; 3]) -> Option<[f64; 3]> {
        self.backdrop_emitted
            .get(&camera)
            .or_else(|| self.backdrop_emitted.get(&0))
            .map(|backdrop| backdrop.eye(position))
    }

    pub(crate) fn begin_call(&mut self) {
        self.changes = CameraChanges::default();
        self.clouds.region_frames.clear();
        self.clouds.light_frames.clear();
    }

    /// The composition the call leaves, when a camera change published it.
    pub(crate) fn take_composition(&mut self) -> Option<RendererViewComposition> {
        std::mem::take(&mut self.changes.composition).then(|| self.state.composition.renderer())
    }

    /// Where a live camera stands.
    pub(crate) fn camera_position(&self, camera: u64) -> Option<[f64; 3]> {
        let position = self.state.cameras.get(&camera)?.descriptor.pose.position;
        Some([position.x, position.y, position.z].map(f64::from))
    }

    /// The tangent of half a live camera's vertical angle; None for an
    /// orthographic one.
    pub(crate) fn half_height(&self, camera: u64) -> Option<f64> {
        let projection = &self.state.cameras.get(&camera)?.descriptor.projection;
        let perspective = projection.kind == NativeCameraProjectionKind::Perspective;
        perspective.then(|| (0.5 * projection.fov_y_degrees.to_radians()).tan())
    }

    /// The lowest-ordered primary view.
    fn primary_view(&self) -> Option<&NativeCameraCompositionView> {
        (self.state.views.iter().enumerate())
            .filter(|(_, view)| view.target.value == 0)
            .min_by_key(|(index, view)| (view.order, *index))
            .map(|(_, view)| view)
    }

    /// The camera of the lowest-ordered primary view and where it stands.
    pub(crate) fn primary_camera(&self) -> Option<(u64, [f64; 3])> {
        let camera = self.primary_view()?.camera.value;
        Some((camera, self.camera_position(camera)?))
    }

    /// How large that view draws things, at `render_scale`.
    pub(crate) fn primary_sight(&self, render_scale: f64) -> Option<Sight> {
        let view = self.primary_view()?;
        let entry = self.state.cameras.get(&view.camera.value)?;
        let projection = entry.descriptor.projection;
        let camera = composition_camera(String::new(), entry);
        let [wide, high] = if self.surface.reported {
            [self.surface.device_width, self.surface.device_height]
        } else {
            [UNREPORTED_WIDTH, UNREPORTED_HEIGHT]
        };
        let [wide, high] = [wide * view.viewport.width, high * view.viewport.height];
        let half_height = self.half_height(view.camera.value);
        let ordinary = (0.5 * ZOOMED_BELOW.to_radians()).tan();
        let zoom = half_height
            .filter(|half| *half < ordinary)
            .map(|half| Zoom {
                toward: camera.axes()[2],
                half_angle: (half * (wide / high).hypot(1.0)).atan(),
                times: ordinary / half,
            });
        let seen = half_height.map_or(projection.vertical_size, |half| 2.0 * half.max(ordinary));
        Some(Sight {
            pixels_a_metre: high / seen,
            orthographic: half_height.is_none(),
            drawn_pixel: 1.0 / render_scale,
            zoom,
        })
    }

    /// Sets one of the settings that draw with textures, or takes it away.
    fn set_textured(&mut self, textured: Textured, setting: Option<TexturedSetting>) {
        match setting {
            Some(setting) => {
                self.state.textured.insert(textured, setting);
            }
            None => {
                self.state.textured.remove(&textured);
            }
        }
        self.changes.textured.insert(textured);
    }

    /// Takes away every setting that draws with textures, so product
    /// shutdown can release them in any order.
    pub(crate) fn retire_textures(&mut self) {
        self.changes
            .textured
            .extend(std::mem::take(&mut self.state.textured).into_keys());
    }

    /// A live camera, as realizers are given it.
    pub(crate) fn renderer_camera(&self, camera: u64) -> Option<RendererCompositionCamera> {
        let entry = self.state.cameras.get(&camera)?;
        Some(composition_camera(String::new(), entry))
    }

    /// The product released `resource`: what of the environment names it is
    /// drawn without it from this call on. Whether anything does.
    pub(crate) fn resource_released(&mut self, resource: u64) -> bool {
        let named: Vec<Textured> = self
            .state
            .textured
            .iter()
            .filter(|(_, setting)| setting.resources().contains(&resource))
            .map(|(textured, _)| *textured)
            .collect();
        // An effect whose shader went goes with it.
        if let Some(TexturedSetting::ImageEffect(effect)) =
            self.state.textured.get(&Textured::ImageEffect)
        {
            if effect.shader.value == resource {
                self.state.textured.remove(&Textured::ImageEffect);
            }
        }
        let any = !named.is_empty();
        self.changes.textured.extend(named);
        any
    }

    /// The committed camera composition, without entering a product
    /// callback. Sky is retained by the presentation world alongside
    /// graphics resources.
    pub(crate) fn snapshot_composition(&self) -> RendererViewComposition {
        self.state.composition.renderer()
    }

    fn create(
        &mut self,
        descriptor: NativeCameraDescriptor,
    ) -> Result<NativeCameraHandle, CsharpEngineServicesError> {
        let perceived = validate_descriptor(&descriptor)?;
        let handle = self.state.next_camera;
        self.state.next_camera = handle + 1;
        self.state.cameras.insert(
            handle,
            CameraEntry {
                descriptor,
                motion: None,
                next_sample_id: 1,
                viewport_anchor: None,
            },
        );
        // No view names the new camera yet, so the composition is unchanged.
        self.warn_perceived(perceived);
        Ok(NativeCameraHandle { value: handle })
    }

    fn update(
        &mut self,
        request: NativeCameraUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let perceived = validate_descriptor(&request.descriptor)?;
        let camera = self
            .state
            .cameras
            .get_mut(&request.camera.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_CAMERA_HANDLE", "camera handle is not live")
            })?;
        camera.descriptor = request.descriptor;
        // The established immediate update path explicitly drops retained
        // sampling state, so it cannot accidentally keep smoothing a new pose.
        camera.motion = None;
        self.state.patch_camera(request.camera.value);
        self.changes.composition = true;
        self.warn_perceived(perceived);
        Ok(())
    }

    fn update_sample(
        &mut self,
        request: NativeCameraSampleRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let mut perceived = validate_descriptor(&request.descriptor)?;
        let motion = sample_motion(request, &mut perceived)?;
        let camera = self
            .state
            .cameras
            .get_mut(&request.camera.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_CAMERA_HANDLE", "camera handle is not live")
            })?;
        if let Some(mut motion) = motion {
            let next_sample_id = camera.next_sample_id + 1;
            motion.sample_id = camera.next_sample_id.to_string();
            camera.next_sample_id = next_sample_id;
            camera.motion = Some(motion);
        } else {
            camera.motion = None;
        }
        camera.descriptor = request.descriptor;
        self.state.patch_camera(request.camera.value);
        self.changes.composition = true;
        self.warn_perceived(perceived);
        Ok(())
    }

    fn replace(
        &mut self,
        request: NativeCameraReplaceRequest,
    ) -> Result<NativeCameraHandle, CsharpEngineServicesError> {
        let perceived = validate_descriptor(&request.replacement)?;
        let state = &mut self.state;
        if !state.cameras.contains_key(&request.camera.value) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_CAMERA_HANDLE",
                "camera handle is not live",
            ));
        }
        let replacement = state.next_camera;
        state.next_camera = replacement + 1;
        state.cameras.remove(&request.camera.value);
        state.cameras.insert(
            replacement,
            CameraEntry {
                descriptor: request.replacement,
                motion: None,
                next_sample_id: 1,
                viewport_anchor: None,
            },
        );
        for view in &mut state.views {
            if view.camera == request.camera {
                view.camera = NativeCameraHandle { value: replacement };
            }
        }
        if state.active_camera == Some(request.camera.value) {
            state.active_camera = Some(replacement);
            if let Some(view) = state.views.first_mut() {
                view.viewport = request.replacement.viewport;
            }
        }
        state.rebuild_composition();
        self.changes.composition = true;
        self.warn_perceived(perceived);
        Ok(NativeCameraHandle { value: replacement })
    }

    fn create_target(
        &mut self,
        descriptor: NativeCameraTargetDescriptor,
    ) -> Result<NativeCameraTargetHandle, CsharpEngineServicesError> {
        let handle = self.state.next_target;
        let next_target = handle + 1;
        let target = CameraTargetState {
            descriptor,
            revision: 1,
        };
        // No view names the new target yet, so it takes none of the budget.
        composition_target(handle, target)
            .validate()
            .map_err(target_descriptor_error)?;
        self.state.next_target = next_target;
        // Nor does any view name the new target.
        self.state.targets.insert(handle, target);
        Ok(NativeCameraTargetHandle { value: handle })
    }

    fn update_target(
        &mut self,
        request: NativeCameraTargetUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let state = &mut self.state;
        let handle = request.target.value;
        let current = state.targets.get(&handle).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_CAMERA_TARGET_HANDLE",
                "target handle is not live",
            )
        })?;
        let target = CameraTargetState {
            descriptor: request.descriptor,
            revision: current.revision + 1,
        };
        let rendered = composition_target(handle, target);
        rendered.validate().map_err(target_descriptor_error)?;
        let over_budget = state.composition.over_target_budget(handle, &rendered);
        state.targets.insert(handle, target);
        state.patch_target(handle, rendered);
        self.changes.composition = true;
        if let Some(error) = over_budget {
            self.warnings
                .warn("CSHARP_CAMERA_COMPOSITION", || composition_warning(error));
        }
        Ok(())
    }

    fn destroy_target(
        &mut self,
        target: NativeCameraTargetHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        if target.value == 0 {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_CAMERA_TARGET_HANDLE",
                "the primary surface is not an owned camera target",
            ));
        }
        let state = &mut self.state;
        state.targets.remove(&target.value);
        state.views.retain(|view| view.target.value != target.value);
        state
            .presentations
            .retain(|presentation| presentation.source_target != target);
        state.rebuild_composition();
        self.changes.composition = true;
        Ok(())
    }

    unsafe fn set_composition(
        &mut self,
        request: &NativeCameraCompositionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let views = borrowed_slice(request.views, request.views_len, "camera composition views")?;
        let presentations = borrowed_slice(
            request.presentations,
            request.presentations_len,
            "camera composition presentations",
        )?;
        let state = &mut self.state;
        let target_refused = |detail: &str| {
            CsharpEngineServicesError::new("CSHARP_CAMERA_COMPOSITION_TARGET", detail)
        };
        for view in views {
            if !state.cameras.contains_key(&view.camera.value) {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_CAMERA_COMPOSITION_CAMERA",
                    "composition view names a camera that is not live",
                ));
            }
            if view.target.value != 0 && !state.targets.contains_key(&view.target.value) {
                return Err(target_refused(
                    "composition view names a target that is not live",
                ));
            }
        }
        for presentation in presentations {
            if !state
                .targets
                .contains_key(&presentation.source_target.value)
            {
                return Err(target_refused(
                    "composition presentation names a target that is not live",
                ));
            }
        }
        // The cameras and targets were checked when they entered. A
        // non-finite viewport is refused, as it escapes the renderer's clamp
        // to its surface; any other viewport outside its range, and the
        // targets' budget together, are perceived here, and the renderer
        // draws them clamped or allocates them anyway.
        let composition =
            RetainedComposition::build(&state.cameras, &state.targets, views, presentations);
        let mut perceived = None;
        for viewport in composition.views.iter().map(|view| &view.viewport).chain(
            composition
                .presentations
                .iter()
                .map(|presentation| &presentation.destination.viewport),
        ) {
            match viewport.validate() {
                Ok(()) => {}
                Err(error) if error.refuses() => {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_CAMERA_COMPOSITION",
                        format!("a composition viewport must be finite: {error:?}"),
                    ));
                }
                Err(error) => {
                    perceived.get_or_insert(error);
                }
            }
        }
        let perceived = perceived.or_else(|| {
            render_host_contracts::validate_target_pixels(composition.targets.values()).err()
        });
        state.views = views.to_vec();
        state.presentations = presentations.to_vec();
        state.active_camera = None;
        state.composition = composition;
        self.changes.composition = true;
        if let Some(error) = perceived {
            self.warnings
                .warn("CSHARP_CAMERA_COMPOSITION", || composition_warning(error));
        }
        Ok(())
    }

    fn destroy(&mut self, camera: NativeCameraHandle) -> Result<(), CsharpEngineServicesError> {
        let state = &mut self.state;
        // Replacement turns the prior owner into a tombstone. Its generated
        // IDisposable must remain safe to release in normal owner-first or
        // replacement-first teardown order.
        state.cameras.remove(&camera.value);
        state.views.retain(|view| view.camera != camera);
        if state.active_camera == Some(camera.value) {
            state.active_camera = None;
        }
        state.rebuild_composition();
        self.changes.composition = true;
        Ok(())
    }

    fn set_active(&mut self, camera: NativeCameraHandle) -> Result<(), CsharpEngineServicesError> {
        let state = &mut self.state;
        let entry = state.cameras.get(&camera.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_CAMERA_HANDLE", "camera handle is not live")
        })?;
        state.views = vec![NativeCameraCompositionView {
            camera,
            target: NativeCameraTargetReference::default(),
            viewport: entry.descriptor.viewport,
            order: 0,
        }];
        state.presentations.clear();
        state.active_camera = Some(camera.value);
        state.rebuild_composition();
        self.changes.composition = true;
        Ok(())
    }

    fn clear_active(&mut self) -> Result<(), CsharpEngineServicesError> {
        let state = &mut self.state;
        state.views.clear();
        state.presentations.clear();
        state.active_camera = None;
        state.composition = RetainedComposition::default();
        self.changes.composition = true;
        Ok(())
    }

    fn set_sky(
        &mut self,
        texture: NativeRenderResourceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        if texture.value == 0 {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SKY_TEXTURE",
                "sky texture handle must be non-zero",
            ));
        }
        self.set_textured(
            Textured::Background,
            Some(TexturedSetting::Sky(texture.value)),
        );
        Ok(())
    }

    fn clear_sky(&mut self) {
        self.set_textured(Textured::Background, None);
    }

    fn set_background_color(
        &mut self,
        request: NativeSetBackgroundColorRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let color = [
            request.color.r,
            request.color.g,
            request.color.b,
            request.color.a,
        ];
        // A colour that is not finite is refused: the retained description
        // keeps it, and the clear colour lights the world through the sky's
        // light, which the probe bake and the ray-traced light cache keep. A
        // negative colour is drawn as given and the alpha is not drawn.
        if !color.iter().all(|component| component.is_finite()) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_BACKGROUND_COLOR",
                "background color must be finite",
            ));
        }
        self.set_textured(Textured::Background, Some(TexturedSetting::Color(color)));
        let perceived = (color[..3].iter().any(|component| *component < 0.0)
            || request.color.a != 1.0)
            .then_some("the background colour is negative or not opaque");
        self.warn_drawn("CSHARP_BACKGROUND_COLOR", perceived);
        Ok(())
    }

    fn set_fog(&mut self, request: NativeFogRequest) -> Result<(), CsharpEngineServicesError> {
        let color = [request.color.r, request.color.g, request.color.b];
        let fog = match request.mode {
            NativeFogMode::Off => None,
            NativeFogMode::Linear => Some(FogDescriptor::Linear {
                color,
                start: request.start,
                end: request.end,
            }),
            NativeFogMode::Exponential => Some(FogDescriptor::Exponential {
                color,
                density: request.density,
            }),
            NativeFogMode::ExponentialSquared => Some(FogDescriptor::ExponentialSquared {
                color,
                density: request.density,
            }),
        };
        let perceived = match fog {
            Some(fog) => environment_checked("CSHARP_FOG", fog.check())?,
            None => None,
        };
        self.change(EnvironmentOp::SetFog { fog });
        self.warn_drawn("CSHARP_FOG", perceived);
        Ok(())
    }

    pub(crate) fn set_surface(
        &mut self,
        surface: NativeCameraSurfaceReadout,
        viewport_anchors: render_host_contracts::RendererViewportAnchors,
    ) {
        self.surface = surface;
        self.viewport_anchors = viewport_anchors;
    }

    fn viewport_anchor(&self, anchor: &str) -> NativeCameraViewportAnchorReadout {
        self.viewport_anchors.get(anchor).map_or_else(
            NativeCameraViewportAnchorReadout::default,
            |rect| NativeCameraViewportAnchorReadout {
                reported: true,
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                revision: self.surface.revision,
            },
        )
    }

    /// Makes `camera`'s primary views follow the product UI element anchored
    /// under `anchor`, or their own viewports again with an empty name.
    fn set_viewport_anchor(
        &mut self,
        camera: NativeCameraHandle,
        anchor: &str,
    ) -> Result<(), CsharpEngineServicesError> {
        let entry = self.state.cameras.get_mut(&camera.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_CAMERA_HANDLE", "camera handle is not live")
        })?;
        entry.viewport_anchor = (!anchor.is_empty()).then(|| anchor.to_owned());
        self.state.rebuild_composition();
        self.changes.composition = true;
        Ok(())
    }

    fn set_tone_mapping(
        &mut self,
        request: NativeToneMappingRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        // The exposure reaches only each frame's finish: a negative one is
        // drawn as given.
        if !request.exposure.is_finite() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_TONE_MAPPING",
                "tone mapping exposure must be finite",
            ));
        }
        let perceived = request.exposure < 0.0;
        self.change(EnvironmentOp::SetToneMapping {
            tone_mapping: ToneMappingDescriptor {
                operator: match request.operator {
                    NativeToneMappingOperator::None => ToneMappingOperator::None,
                    NativeToneMappingOperator::Neutral => ToneMappingOperator::Neutral,
                    NativeToneMappingOperator::AcesFilmic => ToneMappingOperator::AcesFilmic,
                    NativeToneMappingOperator::Rolloff => ToneMappingOperator::Rolloff,
                },
                exposure: request.exposure,
            },
        });
        self.warn_drawn(
            "CSHARP_TONE_MAPPING",
            perceived.then_some("the tone mapping exposure is negative"),
        );
        Ok(())
    }
}

impl RuntimeCameraViewBridge {
    fn set_bloom(&mut self, request: NativeBloomRequest) -> Result<(), CsharpEngineServicesError> {
        let bloom = BloomDescriptor {
            threshold: request.threshold,
            intensity: request.intensity,
        };
        let perceived = environment_checked("CSHARP_BLOOM", bloom.check())?;
        self.change(EnvironmentOp::SetBloom {
            bloom: (request.intensity > 0.0).then_some(bloom),
        });
        self.warn_drawn("CSHARP_BLOOM", perceived);
        Ok(())
    }

    fn set_auto_exposure(
        &mut self,
        request: NativeAutoExposureRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let auto_exposure = AutoExposureDescriptor {
            speed: request.speed,
            min_exposure: request.min_exposure,
            max_exposure: request.max_exposure,
            target_luminance: request.target_luminance,
        };
        let perceived = if request.enabled {
            environment_checked("CSHARP_AUTO_EXPOSURE", auto_exposure.check())?
        } else {
            None
        };
        self.change(EnvironmentOp::SetAutoExposure {
            auto_exposure: request.enabled.then_some(auto_exposure),
        });
        self.warn_drawn("CSHARP_AUTO_EXPOSURE", perceived);
        Ok(())
    }

    fn set_color_grading(
        &mut self,
        request: NativeColorGradingRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let grading = ColorGradingDescriptor {
            temperature: request.temperature,
            tint: request.tint,
            contrast: request.contrast,
            saturation: request.saturation,
        };
        let perceived = environment_checked("CSHARP_COLOR_GRADING", grading.check())?;
        // All zero grades nothing: the finish skips grading.
        let graded = grading != ColorGradingDescriptor::default();
        self.change(EnvironmentOp::SetColorGrading {
            color_grading: graded.then_some(grading),
        });
        self.warn_drawn("CSHARP_COLOR_GRADING", perceived);
        Ok(())
    }

    fn set_atmosphere(
        &mut self,
        request: NativeAtmosphereRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let atmosphere = AtmosphereDescriptor {
            fog_base_height: request.fog_base_height,
            fog_falloff_height: request.fog_falloff_height,
            haze_color: [
                request.haze_color.r,
                request.haze_color.g,
                request.haze_color.b,
            ],
            haze_exponent: request.haze_exponent,
            sun_radius_degrees: request.sun_radius_degrees,
            sun_halo: request.sun_halo,
            sun_radiance: request.sun_radiance,
            sky_sun_direction: [
                request.sky_sun_direction.x,
                request.sky_sun_direction.y,
                request.sky_sun_direction.z,
            ],
            sky_sun_color: [
                request.sky_sun_color.r,
                request.sky_sun_color.g,
                request.sky_sun_color.b,
            ],
            sky_sun_intensity: request.sky_sun_intensity,
        };
        let perceived = environment_checked("CSHARP_ATMOSPHERE", atmosphere.check())?;
        // All zero is no atmosphere.
        let set = atmosphere != AtmosphereDescriptor::default();
        self.change(EnvironmentOp::SetAtmosphere {
            atmosphere: set.then_some(atmosphere),
        });
        self.warn_drawn("CSHARP_ATMOSPHERE", perceived);
        Ok(())
    }

    fn set_sun_shafts(
        &mut self,
        request: NativeSunShaftsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let shafts = SunShaftsDescriptor {
            intensity: request.intensity,
            length: request.length.clamp(0.0, 1.0),
        };
        environment_checked("CSHARP_SUN_SHAFTS", shafts.check())?;
        self.change(EnvironmentOp::SetSunShafts {
            sun_shafts: (request.intensity > 0.0).then_some(shafts),
        });
        Ok(())
    }

    fn set_moon(&mut self, request: NativeMoonRequest) -> Result<(), CsharpEngineServicesError> {
        let moon = moon_descriptor(&request);
        let slot = request.slot as usize;
        if slot >= render_model::MOON_SLOTS {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_MOON",
                "a moon's slot is 0 to 3",
            ));
        }
        // Radiance 0 (the default request) takes the moon away, whatever else.
        if request.radiance == 0.0 {
            self.set_textured(Textured::Moon(slot), None);
            return Ok(());
        }
        let perceived = environment_checked("CSHARP_MOON", moon.check())?;
        self.set_textured(Textured::Moon(slot), Some(TexturedSetting::Moon(request)));
        self.warn_drawn("CSHARP_MOON", perceived);
        Ok(())
    }

    fn set_stars(&mut self, request: NativeStarsRequest) -> Result<(), CsharpEngineServicesError> {
        // Catalogue 0 (the default request) takes the field away.
        if request.catalogue.value == 0 {
            self.set_textured(Textured::Stars, None);
            return Ok(());
        }
        let [x, y, z, w] = [
            request.orientation.x,
            request.orientation.y,
            request.orientation.z,
            request.orientation.w,
        ];
        // The stars are drawn into the sky's light capture (Rgba16Float),
        // which the probe bake and the ray-traced light cache keep: values
        // that are not finite, an orientation without length (a NaN
        // rotation), and a brightness past `MAX_BRIGHTNESS` or a band
        // strength or twinkle past 1 that multiply it (a bright star
        // overflows the capture to infinity) are refused. A limiting
        // magnitude past 30 either side of 0 and negative values are drawn
        // as given.
        let finite = [
            x,
            y,
            z,
            w,
            request.limiting_magnitude,
            request.brightness,
            request.band_strength,
            request.twinkle,
        ]
        .iter()
        .all(|value| value.is_finite());
        if !finite
            || x * x + y * y + z * z + w * w == 0.0
            || request.brightness > render_model::StarsDescriptor::MAX_BRIGHTNESS
            || request.band_strength > 1.0
            || request.twinkle > 1.0
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_STARS",
                "a star field needs a finite orientation with some length, a finite limiting magnitude, a finite brightness of at most 1000, and a finite band strength and twinkle of at most 1",
            ));
        }
        let in_range = request.limiting_magnitude.abs() <= render_model::MAX_STAR_MAGNITUDE
            && request.brightness >= 0.0
            && request.band_strength >= 0.0
            && request.twinkle >= 0.0;
        self.set_textured(Textured::Stars, Some(TexturedSetting::Stars(request)));
        self.warn_drawn(
            "CSHARP_STARS",
            (!in_range).then_some("a star field's limiting magnitude is outside -30 to 30, or its brightness, band strength or twinkle negative"),
        );
        Ok(())
    }

    fn set_wind(&mut self, request: NativeWindRequest) -> Result<(), CsharpEngineServicesError> {
        let wind = WindDescriptor {
            direction: [request.direction.x, request.direction.y],
            strength: request.strength,
            gust: request.gust.clamp(0.0, 1.0),
        };
        environment_checked("CSHARP_WIND", wind.check())?;
        self.change(EnvironmentOp::SetWind {
            wind: (request.strength > 0.0).then_some(wind),
        });
        Ok(())
    }

    fn set_clouds(
        &mut self,
        request: NativeCloudsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let clouds = CloudsDescriptor {
            coverage: request.coverage.clamp(0.0, 1.0),
            drift: [request.drift.x, request.drift.y],
            altitude: request.altitude,
            scale: request.scale,
            color: [request.color.x, request.color.y, request.color.z],
            thickness: request.thickness,
            kind: cloud_kind(request.kind),
            twilight_degrees: request.twilight_degrees,
            pixel_metres: request.pixel_metres,
            shade_steps: request.shade_steps,
            edge_sharpness: request.edge_sharpness,
            detail_erosion: request.detail_erosion,
            wisps: request.wisps.clamp(0.0, 1.0),
            ..CloudsDescriptor::default()
        };
        let frame = self.sky_frame("CSHARP_CLOUDS", request.session)?;
        let perceived = environment_checked("CSHARP_CLOUDS", clouds.check())?;
        self.clouds.frame = frame;
        // Coverage 0 draws no layer, but its altitude, scale, drift, kind and
        // twilight still shape the cloud regions under it.
        self.change(EnvironmentOp::SetClouds {
            clouds: Some(clouds),
        });
        self.warn_drawn("CSHARP_CLOUDS", perceived);
        Ok(())
    }

    /// The frame of the session a part of the sky stands in, which must live.
    fn sky_frame(
        &self,
        code: &'static str,
        session: NativeOptionalSpatialSession,
    ) -> Result<SkyFrame, CsharpEngineServicesError> {
        let session = session.session;
        if session.value == 0 {
            return Ok(SkyFrame::default());
        }
        let origin = (self.spatial.as_ref()).and_then(|spatial| spatial.world_origin(session));
        let origin = origin.ok_or_else(|| {
            CsharpEngineServicesError::new(
                code,
                "the clouds name a spatial session that does not live",
            )
        })?;
        Ok(SkyFrame {
            session: session.value,
            origin: origin.cell(),
        })
    }

    fn set_wetness(
        &mut self,
        request: NativeWetnessRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let wetness = WetnessDescriptor {
            wetness: request.wetness.clamp(0.0, 1.0),
            puddles: request.puddles.clamp(0.0, 1.0),
            frozen: request.frozen.clamp(0.0, 1.0),
        };
        environment_checked("CSHARP_WETNESS", wetness.check())?;
        let wetness = (wetness.wetness > 0.0).then_some(wetness);
        self.state.wetness = wetness;
        self.change(EnvironmentOp::SetWetness { wetness });
        Ok(())
    }

    /// The wetness in force as this call leaves it.
    fn read_wetness(&self) -> NativeWetnessReadout {
        let state = &self.state;
        state
            .wetness
            .map_or_else(Default::default, |wetness| NativeWetnessReadout {
                wetness: wetness.wetness,
                puddles: wetness.puddles,
                frozen: wetness.frozen,
            })
    }

    fn set_snow(&mut self, request: NativeSnowRequest) -> Result<(), CsharpEngineServicesError> {
        let color = [request.color.x, request.color.y, request.color.z];
        let snow = SnowDescriptor {
            amount: request.amount.clamp(0.0, 1.0),
            color: if color == [0.0; 3] { SNOW_WHITE } else { color },
            texels_per_metre: request.texels_per_metre,
        };
        // Snow reaches only each frame's world pass, but the retained
        // description keeps it: a value that is not finite is refused. An
        // amount at or below 0 is no snow, texels at or below 0 a smooth
        // edge, and a negative colour is drawn as given.
        if !snow
            .color
            .iter()
            .chain([&snow.amount, &snow.texels_per_metre])
            .all(|value| value.is_finite())
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SNOW",
                "snow values must be finite",
            ));
        }
        let perceived = snow
            .color
            .iter()
            .any(|value| *value < 0.0)
            .then_some("the snow's colour is negative");
        let snow = (snow.amount > 0.0).then_some(snow);
        self.state.snow = snow;
        self.change(EnvironmentOp::SetSnow { snow });
        self.warn_drawn("CSHARP_SNOW", snow.and(perceived));
        Ok(())
    }

    /// The snow in force as this call leaves it.
    fn read_snow(&self) -> NativeSnowReadout {
        let state = &self.state;
        state
            .snow
            .map_or_else(Default::default, |snow| NativeSnowReadout {
                amount: snow.amount,
                color: NativeVec3 {
                    x: snow.color[0],
                    y: snow.color[1],
                    z: snow.color[2],
                },
                texels_per_metre: snow.texels_per_metre,
            })
    }

    fn set_backdrop(
        &mut self,
        request: NativeBackdropRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let refused = |message: &str| CsharpEngineServicesError::new("CSHARP_BACKDROP", message);
        let anchor = core_space::GlobalPosition::new(
            [
                request.anchor.cell_x,
                request.anchor.cell_y,
                request.anchor.cell_z,
            ],
            [
                request.anchor.offset_x,
                request.anchor.offset_y,
                request.anchor.offset_z,
            ],
        )
        .map_err(|_| refused("the backdrop's anchor must be a finite world position"))?;
        let origin = [request.origin.x, request.origin.y, request.origin.z].map(f64::from);
        let scale = f64::from(request.scale);
        if !origin.iter().all(|value| value.is_finite()) || !scale.is_finite() || scale <= 0.0 {
            return Err(refused(
                "the backdrop's origin must be finite and its scale above 0",
            ));
        }
        let session = request.session.session;
        if session.value != 0
            && self
                .spatial
                .as_ref()
                .and_then(|spatial| spatial.world_origin(session))
                .is_none()
        {
            return Err(refused(
                "the backdrop's anchor names a spatial session that does not live",
            ));
        }
        let camera = request.camera.camera.value;
        if camera != 0 && !self.state.cameras.contains_key(&camera) {
            return Err(refused("the backdrop names a camera that does not live"));
        }
        self.changes.backdrops.push((
            camera,
            Some(BackdropLink {
                session: session.value,
                anchor,
                origin,
                scale,
            }),
        ));
        Ok(())
    }

    fn clear_backdrop(
        &mut self,
        request: NativeClearBackdropRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.changes
            .backdrops
            .push((request.camera.camera.value, None));
        Ok(())
    }

    fn set_cloud_region(
        &mut self,
        request: NativeCloudRegionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let region = render_model::CloudRegionDescriptor {
            center: [request.center.x, request.center.y],
            radius: request.radius,
            coverage: request.coverage.clamp(0.0, 1.0),
            darkness: request.darkness.clamp(0.0, 1.0),
            drift: [request.drift.x, request.drift.y],
            kind: cloud_kind(request.kind),
            thickness: request.thickness,
            rain: request.rain.clamp(0.0, 1.0),
            glow: [request.glow.x, request.glow.y, request.glow.z],
            ..Default::default()
        };
        let frame = self.sky_frame("CSHARP_CLOUD_REGION", request.session)?;
        let perceived = environment_checked("CSHARP_CLOUD_REGION", region.check())?;
        self.clouds.region_frames.insert(request.id, frame);
        self.change(EnvironmentOp::SetCloudRegion {
            id: request.id,
            region,
        });
        self.warn_drawn("CSHARP_CLOUD_REGION", perceived);
        Ok(())
    }

    fn remove_cloud_region(
        &mut self,
        request: NativeCloudRegionRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.change(EnvironmentOp::RemoveCloudRegion { id: request.id });
        Ok(())
    }

    fn set_cloud_light(
        &mut self,
        request: NativeCloudLightRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let light = render_model::CloudLightDescriptor {
            center: [request.center.x, request.center.y],
            height: request.height,
            reach: request.reach,
            color: [request.color.x, request.color.y, request.color.z],
            ground: 0.0,
        };
        let frame = self.sky_frame("CSHARP_CLOUD_LIGHT", request.session)?;
        let perceived = environment_checked("CSHARP_CLOUD_LIGHT", light.check())?;
        self.clouds.light_frames.insert(request.id, frame);
        self.change(EnvironmentOp::SetCloudLight {
            id: request.id,
            light,
        });
        self.warn_drawn("CSHARP_CLOUD_LIGHT", perceived);
        Ok(())
    }

    fn remove_cloud_light(
        &mut self,
        request: NativeCloudLightRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.change(EnvironmentOp::RemoveCloudLight { id: request.id });
        Ok(())
    }

    fn set_volumetric_fog(
        &mut self,
        request: NativeVolumetricFogRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let mut fog = render_model::VolumetricFogDescriptor {
            density: request.density,
            albedo: [request.albedo.x, request.albedo.y, request.albedo.z],
            anisotropy: request.anisotropy,
            base_height: request.base_height,
            falloff_height: request.falloff_height,
            distance: request.distance,
            ambient: request.ambient,
        };
        let perceived = environment_checked("CSHARP_VOLUMETRIC_FOG", fog.check())?;
        // Past ±1 the Henyey–Greenstein phase is negative, and its square
        // overflows for a huge anisotropy.
        fog.anisotropy = fog.anisotropy.clamp(-1.0, 1.0);
        self.change(EnvironmentOp::SetVolumetricFog { fog });
        self.warn_drawn("CSHARP_VOLUMETRIC_FOG", perceived);
        Ok(())
    }

    fn set_fog_volume(
        &mut self,
        request: NativeFogVolumeRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let vec3 = |value: NativeVec3| [value.x, value.y, value.z];
        let volume = render_model::FogVolumeDescriptor {
            shape: match request.shape {
                NativeFogVolumeShape::Box => render_model::FogVolumeShape::Box,
                NativeFogVolumeShape::Ellipsoid => render_model::FogVolumeShape::Ellipsoid,
            },
            center: vec3(request.center),
            half_extents: vec3(request.half_extents),
            yaw_degrees: request.yaw_degrees,
            density: request.density,
            albedo: vec3(request.albedo),
            emission: vec3(request.emission),
            edge: request.edge.clamp(0.0, 1.0),
            noise_scale: request.noise_scale,
            noise_strength: request.noise_strength.clamp(0.0, 1.0),
            noise_velocity: vec3(request.noise_velocity),
        };
        let perceived = environment_checked("CSHARP_FOG_VOLUME", volume.check())?;
        self.change(EnvironmentOp::SetFogVolume {
            id: request.id,
            volume,
        });
        self.warn_drawn("CSHARP_FOG_VOLUME", perceived);
        Ok(())
    }

    fn set_decal(&mut self, request: NativeDecalRequest) -> Result<(), CsharpEngineServicesError> {
        let refused =
            |message: &'static str| CsharpEngineServicesError::new("CSHARP_DECAL", message);
        let vec3 = |value: NativeVec3| [value.x, value.y, value.z];
        let mut rotation = [
            request.rotation.x,
            request.rotation.y,
            request.rotation.z,
            request.rotation.w,
        ];
        if rotation == [0.0; 4] {
            rotation = [0.0, 0.0, 0.0, 1.0];
        }
        let mut uv_rect = [
            request.region.x,
            request.region.y,
            request.region.z,
            request.region.w,
        ];
        if uv_rect == [0.0; 4] {
            uv_rect = [0.0, 0.0, 1.0, 1.0];
        }
        let color = [
            request.color.r,
            request.color.g,
            request.color.b,
            request.color.a.clamp(0.0, 1.0),
        ];
        let center = vec3(request.center);
        let size = vec3(request.size);
        // A value that is not finite is refused: the retained description
        // keeps it, and a decal's fade times follow its life. The rest
        // reaches only each frame's world pass: a size that is not above 0
        // and a negative emission are drawn as given, and a life or fade that
        // is not above 0 is a decal that stays or the shortest fade.
        let emission = vec3(request.emission);
        let finite = rotation
            .iter()
            .chain(&uv_rect)
            .chain(&color)
            .chain(&center)
            .chain(&size)
            .chain(&emission)
            .chain([
                &request.roughness,
                &request.normal_strength,
                &request.life_seconds,
                &request.fade_seconds,
            ])
            .all(|value| value.is_finite());
        if !finite {
            return Err(refused("a decal's values must be finite"));
        }
        let in_range =
            size.iter().all(|value| *value > 0.0) && emission.iter().all(|value| *value >= 0.0);
        if !self
            .state
            .textured
            .contains_key(&Textured::Decal(request.id))
            && self.state.decal_count() >= render_model::DecalDescriptor::MAX_DECALS
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_DECAL_BUDGET",
                "a scene holds at most 4096 decals; remove one before placing another",
            ));
        }
        let atlas = (request.atlas.color.value != 0).then_some(request.atlas);
        let decal = render_model::DecalDescriptor {
            center,
            rotation,
            size,
            uv_rect,
            color,
            roughness: request.roughness.clamp(0.0, 1.0),
            normal_strength: request.normal_strength.max(0.0),
            emission,
            angle_falloff: request.angle_falloff,
            on_vegetation: request.on_vegetation,
            on_animated: request.on_animated_meshes,
            fade_start: 0.0,
            fade_end: 0.0,
            atlas: None,
        };
        self.set_textured(
            Textured::Decal(request.id),
            Some(TexturedSetting::Decal(PlacedDecal {
                emissive: emission != [0.0; 3],
                atlas,
                decal,
            })),
        );
        self.changes.decal_lives.insert(
            request.id,
            DecalLife {
                shown: f64::from(request.life_seconds),
                fade: f64::from(request.fade_seconds),
            },
        );
        self.warn_drawn(
            "CSHARP_DECAL",
            (!in_range).then_some("a decal's size is not above 0, or its emission negative"),
        );
        Ok(())
    }

    fn remove_decal(
        &mut self,
        request: NativeDecalRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        let decal = Textured::Decal(request.id);
        if self.state.textured.contains_key(&decal) {
            self.set_textured(decal, None);
        }
        Ok(())
    }

    fn set_decal_atlas(
        &mut self,
        request: NativeDecalAtlasRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let atlas = (request.color.value != 0).then_some(TexturedSetting::DecalAtlas(request));
        self.set_textured(Textured::DecalAtlas, atlas);
        Ok(())
    }

    /// The decals placed as this call leaves them.
    fn read_decals(&self) -> NativeDecalReadout {
        let state = &self.state;
        NativeDecalReadout {
            decals: state.decal_count() as u32,
            budget: render_model::DecalDescriptor::MAX_DECALS as u32,
            emissive: state
                .textured
                .values()
                .filter(
                    |setting| matches!(setting, TexturedSetting::Decal(decal) if decal.emissive),
                )
                .count() as u32,
        }
    }

    fn remove_fog_volume(
        &mut self,
        request: NativeFogVolumeRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.change(EnvironmentOp::RemoveFogVolume { id: request.id });
        Ok(())
    }

    fn set_fog_region(
        &mut self,
        request: NativeFogRegionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let vec3 = |value: NativeVec3| [value.x, value.y, value.z];
        let region = render_model::FogRegionDescriptor {
            center: vec3(request.center),
            half_extents: vec3(request.half_extents),
            yaw_degrees: request.yaw_degrees,
            cell_size: request.cell_size,
            density: request.density,
            albedo: vec3(request.albedo),
            emission: vec3(request.emission),
            edge: request.edge.clamp(0.0, 1.0),
            noise_scale: request.noise_scale,
            noise_strength: request.noise_strength.clamp(0.0, 1.0),
            current: vec3(request.current),
            settle_seconds: request.settle_seconds,
        };
        let perceived = environment_checked("CSHARP_FOG_REGION", region.check())?;
        self.change(EnvironmentOp::SetFogRegion {
            id: request.id,
            region,
        });
        self.warn_drawn("CSHARP_FOG_REGION", perceived);
        Ok(())
    }

    fn remove_fog_region(
        &mut self,
        request: NativeFogRegionRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.change(EnvironmentOp::RemoveFogRegion { id: request.id });
        Ok(())
    }

    fn set_fog_field(
        &mut self,
        request: &NativeFogFieldRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let cells = unsafe { borrowed_slice(request.cells, request.cells_len, "fog field cells")? };
        let along = [request.cells_x, request.cells_y, request.cells_z];
        if along.iter().map(|&count| count as usize).product::<usize>() != cells.len() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_FOG_FIELD",
                format!("a fog field of {along:?} cells was given {}", cells.len()),
            ));
        }
        let rest = (cells.iter())
            .map(|cell| [cell.flow.x, cell.flow.y, cell.flow.z, cell.density])
            .collect();
        self.change(EnvironmentOp::SetFogField {
            id: request.id,
            field: render_model::FogFieldDescriptor {
                cells: along,
                ease_seconds: request.ease_seconds,
                rest: Arc::new(render_model::FogCells(rest)),
            },
        });
        Ok(())
    }

    fn remove_fog_field(
        &mut self,
        request: NativeFogFieldRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.change(EnvironmentOp::RemoveFogField { id: request.id });
        Ok(())
    }

    fn set_fog_stirrer(
        &mut self,
        request: NativeFogStirrerRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let vec3 = |value: NativeVec3| [value.x, value.y, value.z];
        let stirrer = render_model::FogStirrerDescriptor {
            position: vec3(request.position),
            velocity: vec3(request.velocity),
            radius: request.radius,
            push: request.push.clamp(0.0, 1.0),
            clear: request.clear.clamp(0.0, 1.0),
            outward: request.outward.max(0.0),
        };
        environment_checked("CSHARP_FOG_STIRRER", stirrer.check())?;
        self.change(EnvironmentOp::SetFogStirrer {
            id: request.id,
            stirrer,
        });
        Ok(())
    }

    fn remove_fog_stirrer(
        &mut self,
        request: NativeFogStirrerRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.change(EnvironmentOp::RemoveFogStirrer { id: request.id });
        Ok(())
    }

    fn set_image_effect(
        &mut self,
        request: NativeImageEffectRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let finite = [
            request.parameter_0,
            request.parameter_1,
            request.parameter_2,
            request.parameter_3,
        ]
        .iter()
        .all(|row| {
            [row.x, row.y, row.z, row.w]
                .iter()
                .all(|value| value.is_finite())
        });
        let effect = (request.shader.value != 0).then_some(TexturedSetting::ImageEffect(request));
        // The retained description keeps an effect's parameters.
        if effect.is_some() && !finite {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_IMAGE_EFFECT",
                "image effect parameters must be finite",
            ));
        }
        self.set_textured(Textured::ImageEffect, effect);
        Ok(())
    }

    fn set_precipitation(
        &mut self,
        request: NativePrecipitationRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let precipitation = PrecipitationDescriptor {
            drops: request.drops,
            shape: match request.shape {
                NativePrecipitationShape::Streak => PrecipitationShape::Streak,
                NativePrecipitationShape::Flake => PrecipitationShape::Flake,
            },
            velocity: [request.velocity.x, request.velocity.y, request.velocity.z],
            size: request.size,
            streak_seconds: request.streak_seconds,
            color: [
                request.color.r,
                request.color.g,
                request.color.b,
                request.color.a,
            ],
            additive: request.additive,
            radius: request.radius,
            height: request.height,
            pixel_size: request.pixel_size,
        };
        let perceived = environment_checked("CSHARP_PRECIPITATION", precipitation.check())?;
        let precipitation = (request.drops > 0).then_some(precipitation);
        self.change(EnvironmentOp::SetPrecipitation { precipitation });
        self.warn_drawn("CSHARP_PRECIPITATION", precipitation.and(perceived));
        Ok(())
    }

    fn set_indirect_light(
        &mut self,
        request: NativeIndirectLightRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let session = request.session.session;
        let origin = if session.value == 0 {
            [0; 3]
        } else {
            (self.spatial.as_ref())
                .and_then(|spatial| spatial.world_origin(session))
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_INDIRECT_LIGHT",
                        "the indirect light names a spatial session that does not live",
                    )
                })?
                .cell()
        };
        let descriptor = IndirectLightDescriptor {
            center: [request.center.x, request.center.y, request.center.z],
            extent: [request.extent.x, request.extent.y, request.extent.z],
            spacing: request.spacing,
            bounces: request.bounces,
            ambient: match request.ambient {
                NativeIndirectAmbient::Sky => IndirectAmbient::Sky,
                NativeIndirectAmbient::Floor => IndirectAmbient::Floor,
            },
            origin,
        };
        let off = descriptor.extent.iter().all(|value| *value == 0.0);
        let perceived = if off {
            None
        } else {
            environment_checked("CSHARP_INDIRECT_LIGHT", descriptor.check())?
        };
        let indirect_light = (!off).then_some(descriptor);
        self.indirect_light = indirect_light.map(|light| (session.value, light));
        self.change(EnvironmentOp::SetIndirectLight { indirect_light });
        self.warn_drawn("CSHARP_INDIRECT_LIGHT", perceived);
        Ok(())
    }

    fn set_sky_light(
        &mut self,
        request: NativeSkyLightRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let sky_light = SkyLightDescriptor {
            intensity: request.intensity,
        };
        environment_checked("CSHARP_SKY_LIGHT", sky_light.check())?;
        self.change(EnvironmentOp::SetSkyLight {
            sky_light: (request.intensity > 0.0).then_some(sky_light),
        });
        Ok(())
    }
}

impl CameraState {
    /// The decals placed.
    fn decal_count(&self) -> usize {
        // Decals are the last keys, after at most a handful of others.
        let others = self.textured.range(..Textured::Decal(0)).count();
        self.textured.len() - others
    }

    /// Builds the composition again after a change to which cameras and
    /// targets the views and presentations name.
    fn rebuild_composition(&mut self) {
        self.composition = RetainedComposition::build(
            &self.cameras,
            &self.targets,
            &self.views,
            &self.presentations,
        );
    }

    /// Brings the composition up to a live camera's changed descriptor or
    /// motion: its own renderer camera, and the active camera's view.
    fn patch_camera(&mut self, handle: u64) {
        let entry = &self.cameras[&handle];
        if let Some(camera) = self.composition.cameras.get_mut(&handle) {
            *camera = composition_camera(std::mem::take(&mut camera.id), entry);
        }
        if self.active_camera == Some(handle) {
            if let (Some(view), Some(rendered)) =
                (self.views.first_mut(), self.composition.views.first_mut())
            {
                view.viewport = entry.descriptor.viewport;
                rendered.viewport = viewport(entry.descriptor.viewport);
            }
        }
    }

    /// Brings the composition up to a live target's changed descriptor:
    /// the target and the revision every view and presentation of it names.
    fn patch_target(&mut self, handle: u64, rendered: RendererCompositionTarget) {
        let Some(target) = self.composition.targets.get_mut(&handle) else {
            return;
        };
        let revision = rendered.revision;
        *target = rendered;
        for (view, rendered) in self.views.iter().zip(&mut self.composition.views) {
            if view.target.value != handle {
                continue;
            }
            if let RendererViewTarget::Offscreen {
                target_revision, ..
            } = &mut rendered.target
            {
                *target_revision = revision;
            }
        }
        for (presentation, rendered) in self
            .presentations
            .iter()
            .zip(&mut self.composition.presentations)
        {
            if presentation.source_target.value == handle {
                rendered.source_target_revision = revision;
            }
        }
    }
}

impl RetainedComposition {
    /// Every view and presentation must name a live camera and target.
    fn build(
        cameras: &BTreeMap<u64, CameraEntry>,
        targets: &BTreeMap<u64, CameraTargetState>,
        views: &[NativeCameraCompositionView],
        presentations: &[NativeCameraCompositionPresentation],
    ) -> Self {
        let mut composition = Self::default();
        for (index, view) in views.iter().enumerate() {
            let camera = &cameras[&view.camera.value];
            let camera_id = composition
                .cameras
                .entry(view.camera.value)
                .or_insert_with(|| {
                    composition_camera(format!("csharp-camera-{}", view.camera.value), camera)
                })
                .id
                .clone();
            let target = if view.target.value == 0 {
                RendererViewTarget::Primary
            } else {
                let target = composition.target(targets, view.target.value);
                RendererViewTarget::Offscreen {
                    target_id: target.id.clone(),
                    target_revision: target.revision,
                }
            };
            composition.views.push(RendererCompositionView {
                id: format!("csharp-view-{index}"),
                camera_id,
                target,
                viewport: viewport(view.viewport),
                order: view.order,
                viewport_anchor: (view.target.value == 0)
                    .then(|| camera.viewport_anchor.clone())
                    .flatten(),
            });
        }
        for (index, presentation) in presentations.iter().enumerate() {
            let target = composition.target(targets, presentation.source_target.value);
            let (source_target_id, source_target_revision) = (target.id.clone(), target.revision);
            composition.presentations.push(
                render_host_contracts::RendererCompositionPresentation {
                    id: format!("csharp-presentation-{index}"),
                    source_target_id,
                    source_target_revision,
                    destination: render_host_contracts::RendererPrimaryDestination {
                        kind: render_host_contracts::RendererPrimaryDestinationKind::Primary,
                        viewport: viewport(presentation.destination),
                    },
                    order: presentation.order,
                },
            );
        }
        composition
    }

    fn target(
        &mut self,
        targets: &BTreeMap<u64, CameraTargetState>,
        handle: u64,
    ) -> &RendererCompositionTarget {
        self.targets
            .entry(handle)
            .or_insert_with(|| composition_target(handle, targets[&handle]))
    }

    /// Whether the targets the composition names would no longer fit the
    /// pixel budget together with `rendered` in place of target `handle`.
    fn over_target_budget(
        &self,
        handle: u64,
        rendered: &RendererCompositionTarget,
    ) -> Option<render_host_contracts::RendererHostContractError> {
        if !self.targets.contains_key(&handle) {
            return None;
        }
        render_host_contracts::validate_target_pixels(self.targets.iter().map(|(named, target)| {
            if *named == handle {
                rendered
            } else {
                target
            }
        }))
        .err()
    }

    fn renderer(&self) -> RendererViewComposition {
        RendererViewComposition {
            cameras: self.cameras.values().cloned().collect(),
            targets: self.targets.values().cloned().collect(),
            views: self.views.clone(),
            presentations: self.presentations.clone(),
        }
    }
}

fn composition_target(
    handle: u64,
    state: CameraTargetState,
) -> render_host_contracts::RendererCompositionTarget {
    render_host_contracts::RendererCompositionTarget {
        id: format!("csharp-target-{handle}"),
        revision: state.revision,
        width: state.descriptor.width,
        height: state.descriptor.height,
        color: match state.descriptor.color {
            NativeCameraTargetColor::Rgba8Srgb => {
                render_host_contracts::RendererTargetColor::Rgba8Srgb
            }
        },
        depth: match state.descriptor.depth {
            NativeCameraTargetDepth::Depth24 => render_host_contracts::RendererTargetDepth::Depth24,
            NativeCameraTargetDepth::None => render_host_contracts::RendererTargetDepth::None,
        },
        sampling: match state.descriptor.sampling {
            NativeCameraTargetSampling::Linear => {
                render_host_contracts::RendererTargetSampling::Linear
            }
            NativeCameraTargetSampling::Nearest => {
                render_host_contracts::RendererTargetSampling::Nearest
            }
        },
    }
}

/// A product camera's renderer facts.
fn camera_facts(
    descriptor: &NativeCameraDescriptor,
) -> (
    RendererCameraPose,
    Option<RendererCameraBasis>,
    RendererCameraProjection,
) {
    let projection = match descriptor.projection.kind {
        NativeCameraProjectionKind::Perspective => RendererCameraProjection::Perspective {
            fov_y_degrees: descriptor.projection.fov_y_degrees,
            near: descriptor.projection.near,
            far: descriptor.projection.far,
        },
        NativeCameraProjectionKind::Orthographic => RendererCameraProjection::Orthographic {
            vertical_size: descriptor.projection.vertical_size,
            near: descriptor.projection.near,
            far: descriptor.projection.far,
        },
    };
    let pose = RendererCameraPose {
        position: native_vec3(descriptor.pose.position),
        pitch_degrees: descriptor.pose.pitch_degrees,
        yaw_degrees: descriptor.pose.yaw_degrees,
    };
    let basis = match descriptor.basis_mode {
        NativeCameraBasisMode::Derived => None,
        NativeCameraBasisMode::Explicit => Some(RendererCameraBasis {
            forward: native_vec3(descriptor.basis.forward),
            right: native_vec3(descriptor.basis.right),
            up: native_vec3(descriptor.basis.up),
        }),
    };
    (pose, basis, projection)
}

fn composition_camera(id: String, camera: &CameraEntry) -> RendererCompositionCamera {
    let (pose, basis, projection) = camera_facts(&camera.descriptor);
    RendererCompositionCamera {
        id,
        pose,
        basis,
        projection,
        motion: camera.motion.clone(),
        viewmodel_fov_y_degrees: camera.descriptor.viewmodel_fov_y_degrees,
    }
}

fn native_vec3(value: NativeVec3) -> [f64; 3] {
    [f64::from(value.x), f64::from(value.y), f64::from(value.z)]
}

fn viewport(value: NativeCameraViewport) -> RendererViewport {
    RendererViewport {
        x: value.x,
        y: value.y,
        width: value.width,
        height: value.height,
    }
}

/// The motion a camera sample asks for. A non-finite time is refused: the
/// motion history interpolates between sample times, and an infinite one
/// makes the presented pose NaN, which persists in temporal history and auto
/// exposure. A negative time and a delay that is not finite and positive
/// are taken as given, to warn of: the history then holds an earlier pose
/// (an infinite or NaN delay holds the first) rather than drawing a wrong
/// one.
fn sample_motion(
    request: NativeCameraSampleRequest,
    perceived: &mut Perceived,
) -> Result<Option<RendererCameraMotion>, CsharpEngineServicesError> {
    if !request.sample_time_seconds.is_finite() {
        return Err(CsharpEngineServicesError::new(
            "CSHARP_CAMERA_SAMPLE_TIME",
            "camera sample time must be finite",
        ));
    }
    if request.sample_time_seconds < 0.0 {
        perceived.push((
            "CSHARP_CAMERA_SAMPLE_TIME",
            format!(
                "camera sample time {} is negative",
                request.sample_time_seconds
            ),
        ));
    }
    let interpolation = match request.interpolation {
        NativeCameraInterpolation::Latest => return Ok(None),
        NativeCameraInterpolation::Position => RendererCameraInterpolation::Position,
        NativeCameraInterpolation::Pose => RendererCameraInterpolation::Pose,
    };
    if !request.delay_seconds.is_finite() || request.delay_seconds <= 0.0 {
        perceived.push((
            "CSHARP_CAMERA_SAMPLE_DELAY",
            format!(
                "interpolated camera delay {} is not finite and positive",
                request.delay_seconds
            ),
        ));
    }
    Ok(Some(RendererCameraMotion {
        // `update_sample` installs the checked, per-camera Engine identity.
        sample_id: String::new(),
        sample_time_seconds: request.sample_time_seconds,
        delay_seconds: request.delay_seconds,
        interpolation,
        cut: request.cut != 0,
    }))
}

/// What a change's checks perceived and went on past, each with the code
/// its one warning carries.
type Perceived = Vec<(&'static str, String)>;

/// Checks a product camera where it enters, by the renderer's rules for the
/// composition camera and the active view it may become: refused where the
/// renderer would break on it, otherwise what was perceived, to warn of.
fn validate_descriptor(
    descriptor: &NativeCameraDescriptor,
) -> Result<Perceived, CsharpEngineServicesError> {
    let viewmodel_fov = descriptor.viewmodel_fov_y_degrees;
    // A viewmodel field of view infinite once the renderer narrows it to
    // `f32` makes a NaN viewmodel projection; a NaN or one at or below 0
    // keeps the camera's own.
    if (viewmodel_fov as f32).is_infinite() {
        return Err(CsharpEngineServicesError::new(
            "CSHARP_CAMERA_DESCRIPTOR",
            "the viewmodel field of view must be finite",
        ));
    }
    let (pose, basis, projection) = camera_facts(descriptor);
    let mut perceived = None;
    for check in [
        pose.validate(),
        basis.map_or(Ok(()), |basis| basis.validate()),
        projection.validate(),
        viewport(descriptor.viewport).validate(),
    ] {
        match check {
            Ok(()) => {}
            Err(error) if error.refuses() => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_CAMERA_DESCRIPTOR",
                    format!("camera descriptor is invalid: {error:?}"),
                ));
            }
            Err(error) => {
                perceived.get_or_insert_with(|| {
                    format!("camera descriptor is drawn clamped: {error:?}")
                });
            }
        }
    }
    if !(0.0..180.0).contains(&viewmodel_fov) {
        perceived.get_or_insert_with(|| {
            format!("the viewmodel field of view {viewmodel_fov} is outside 0 (the camera's own) to 180 degrees")
        });
    }
    Ok(perceived
        .map(|message| ("CSHARP_CAMERA_DESCRIPTOR", message))
        .into_iter()
        .collect())
}

fn target_descriptor_error(
    error: render_host_contracts::RendererHostContractError,
) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(
        "CSHARP_CAMERA_TARGET_DESCRIPTOR",
        format!("camera target descriptor is invalid: {error:?}"),
    )
}

fn composition_warning(error: render_host_contracts::RendererHostContractError) -> String {
    format!("camera composition is drawn clamped or over budget: {error:?}")
}

/// A placed decal: whether it emits light (`ReadDecals`), its own atlas as
/// the product asked for it, and the decal as last published. Its fade is
/// stamped when the call that placed it is published.
#[derive(Debug, Clone)]
struct PlacedDecal {
    emissive: bool,
    atlas: Option<NativeDecalAtlasRequest>,
    decal: render_model::DecalDescriptor,
}

/// How long a decal shows, 0 for good, and then fades, seconds.
#[derive(Debug, Clone, Copy)]
struct DecalLife {
    shown: f64,
    fade: f64,
}

/// The shortest fade, presentation seconds: a decal with a life and no fade
/// goes at once, not by a division by zero.
const DECAL_SHORTEST_FADE: f64 = 1e-3;

impl RuntimeCameraViewBridge {
    /// The environment as the call changed it, at presentation second `now`
    /// (the call's published time). Each texture and shader it names is
    /// defined through the projector, so it is released with its resource.
    pub(crate) fn environment_operations(
        &mut self,
        appearance: &mut RuntimeAppearanceCall,
        now: f64,
    ) -> Result<Vec<RenderDiff>, CsharpEngineServicesError> {
        let mut operations = Vec::with_capacity(self.changes.environment.len());
        for mut change in std::mem::take(&mut self.changes.environment) {
            self.clouds.place(&mut change, now);
            operations.push(RenderDiff::Environment(change));
        }
        // Each decal's atlas resolves once a call, however many name it.
        let mut atlases = Vec::new();
        for textured in std::mem::take(&mut self.changes.textured) {
            let life = match textured {
                Textured::Decal(id) => self.changes.decal_lives.remove(&id),
                _ => None,
            };
            let change = match self.state.textured.get_mut(&textured) {
                None => None,
                Some(TexturedSetting::Color(color)) => {
                    Some(EnvironmentOp::SetBackgroundColor { color: *color })
                }
                Some(TexturedSetting::Sky(texture)) => {
                    sky_operation(&[*texture], 0.0, appearance, &mut operations)?
                }
                Some(TexturedSetting::SkyBlend {
                    first,
                    second,
                    amount,
                }) => sky_operation(&[*first, *second], *amount, appearance, &mut operations)?,
                Some(TexturedSetting::Moon(request)) => {
                    let mut moon = moon_descriptor(request);
                    if let Some(texture) = appearance.moon_texture(request.texture)? {
                        moon.texture = Some(texture.id.clone());
                        appearance.define_view_texture(texture, &mut operations);
                    }
                    Some(EnvironmentOp::SetMoon {
                        slot: request.slot,
                        moon: Some(moon),
                    })
                }
                Some(TexturedSetting::Stars(request)) => {
                    appearance.star_field(*request)?.map(|(band, stars)| {
                        if let Some(texture) = band {
                            appearance.define_view_texture(texture, &mut operations);
                        }
                        EnvironmentOp::SetStars { stars: Some(stars) }
                    })
                }
                Some(TexturedSetting::DecalAtlas(request)) => {
                    // Without its colour texture the atlas goes.
                    let (textures, atlas) = appearance.decal_atlas(*request)?;
                    atlas.color.is_some().then(|| {
                        for texture in textures {
                            appearance.define_view_texture(texture, &mut operations);
                        }
                        EnvironmentOp::SetDecalAtlas { atlas: Some(atlas) }
                    })
                }
                Some(TexturedSetting::ImageEffect(request)) => {
                    let handle = request.shader.value;
                    let resolved = appearance.image_effect(*request)?;
                    if resolved.is_none() {
                        // No later change names the shader again.
                        self.state.textured.remove(&textured);
                        self.warnings.warn_for("CSHARP_IMAGE_EFFECT", handle, || {
                            format!(
                                "image effect shader handle {handle} names no resource the \
                                 product holds (released or never opened); the effect is off"
                            )
                        });
                    }
                    resolved.map(|(shader, textures, effect)| {
                        appearance.define_view_shader(shader, &mut operations);
                        for texture in textures {
                            appearance.define_view_texture(texture, &mut operations);
                        }
                        EnvironmentOp::SetImageEffect {
                            effect: Some(effect),
                        }
                    })
                }
                Some(TexturedSetting::Decal(placed)) => {
                    placed.stamp(life, now);
                    placed.resolve_atlas(appearance, &mut atlases, &mut operations)?;
                    let Textured::Decal(id) = textured else {
                        continue;
                    };
                    Some(EnvironmentOp::SetDecal {
                        id,
                        decal: placed.decal.clone(),
                    })
                }
            };
            operations.push(RenderDiff::Environment(
                change.unwrap_or_else(|| textured.removal()),
            ));
        }
        // Backdrop links resolve into their sessions' current frames every
        // call, so a world-origin rebase re-anchors them with no product call.
        operations.extend(self.backdrop_operations());
        operations.extend(self.indirect_light_operation());
        if let Some(spatial) = &self.spatial {
            let origin = |session| {
                Some(
                    spatial
                        .world_origin(NativeSpatialSessionHandle { value: session })?
                        .cell(),
                )
            };
            operations
                .extend((self.clouds.followed(origin).into_iter()).map(RenderDiff::Environment));
        }
        // Decals whose fade has ended go.
        self.state.textured.retain(|textured, setting| {
            let gone = matches!(setting, TexturedSetting::Decal(placed)
                if placed.decal.fade_end > 0.0 && placed.decal.fade_end <= now);
            if gone {
                operations.push(RenderDiff::Environment(textured.removal()));
            }
            !gone
        });
        Ok(operations)
    }
}

impl PlacedDecal {
    /// One placed this call shows from `now` for its life, then fades out;
    /// another (`life` is None) keeps its fade.
    fn stamp(&mut self, life: Option<DecalLife>, now: f64) {
        if let Some(life) = life.filter(|life| life.shown > 0.0) {
            self.decal.fade_start = now + life.shown;
            self.decal.fade_end = self.decal.fade_start + life.fade.max(DECAL_SHORTEST_FADE);
        }
    }

    /// Names its own atlas's textures, which `atlases` keeps for the call's
    /// other decals. A decal keeps its own atlas when a texture in it is
    /// released, drawing without that texture rather than with the camera's
    /// atlas.
    fn resolve_atlas(
        &mut self,
        appearance: &mut RuntimeAppearanceCall,
        atlases: &mut Vec<([u64; 3], render_model::DecalAtlasDescriptor)>,
        operations: &mut Vec<RenderDiff>,
    ) -> Result<(), CsharpEngineServicesError> {
        self.decal.atlas = None;
        let Some(request) = self.atlas else {
            return Ok(());
        };
        let named = [request.color, request.normals, request.emission].map(|texture| texture.value);
        let atlas = match atlases.iter().find(|(known, _)| *known == named) {
            Some((_, atlas)) => atlas.clone(),
            None => {
                let (textures, atlas) = appearance.decal_atlas(request)?;
                for texture in textures {
                    appearance.define_view_texture(texture, operations);
                }
                atlases.push((named, atlas.clone()));
                atlas
            }
        };
        self.decal.atlas = Some(atlas);
        Ok(())
    }
}

/// The sky that shows the panorama `handles` name, or blends two by
/// `amount`. One released under the sky resolves to none: a blend shows the
/// one left, and without any there is no sky.
fn sky_operation(
    handles: &[u64],
    amount: f32,
    appearance: &mut RuntimeAppearanceCall,
    operations: &mut Vec<RenderDiff>,
) -> Result<Option<EnvironmentOp>, CsharpEngineServicesError> {
    let mut panoramas = Vec::with_capacity(handles.len());
    for handle in handles {
        if let Some(texture) = appearance.texture_descriptor(*handle)? {
            panoramas.push(texture.id.clone());
            appearance.define_view_texture(texture, operations);
        }
    }
    let mut panoramas = panoramas.into_iter();
    Ok(panoramas
        .next()
        .map(|texture| EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                texture,
                blend: panoramas
                    .next()
                    .map(|texture| render_model::SkyBackgroundBlend { texture, amount }),
            }),
        }))
}

pub(crate) unsafe extern "C" fn create_camera(
    context: *mut c_void,
    request: *const NativeCameraDescriptor,
    result: *mut NativeCameraHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.create(*request),
    )
}

pub(crate) unsafe extern "C" fn update_camera(
    context: *mut c_void,
    request: *const NativeCameraUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.update(*request),
    )
}

pub(crate) unsafe extern "C" fn update_camera_sample(
    context: *mut c_void,
    request: *const NativeCameraSampleRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.update_sample(*request),
    )
}

pub(crate) unsafe extern "C" fn replace_camera(
    context: *mut c_void,
    request: *const NativeCameraReplaceRequest,
    result: *mut NativeCameraHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.replace(*request),
    )
}

pub(crate) unsafe extern "C" fn destroy_camera(
    context: *mut c_void,
    camera: NativeCameraHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.destroy(camera),
    )
}

pub(crate) unsafe extern "C" fn create_camera_target(
    context: *mut c_void,
    request: *const NativeCameraTargetDescriptor,
    result: *mut NativeCameraTargetHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.create_target(*request),
    )
}

pub(crate) unsafe extern "C" fn update_camera_target(
    context: *mut c_void,
    request: *const NativeCameraTargetUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.update_target(*request),
    )
}

pub(crate) unsafe extern "C" fn destroy_camera_target(
    context: *mut c_void,
    target: NativeCameraTargetHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.destroy_target(target),
    )
}

pub(crate) unsafe extern "C" fn set_camera_composition(
    context: *mut c_void,
    request: *const NativeCameraCompositionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_composition(&*request),
    )
}

pub(crate) unsafe extern "C" fn set_active_camera(
    context: *mut c_void,
    camera: NativeCameraHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_active(camera),
    )
}

pub(crate) unsafe extern "C" fn clear_active_camera(
    context: *mut c_void,
    _request: *const NativeClearActiveCameraRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.clear_active(),
    )
}

pub(crate) unsafe extern "C" fn set_sky_background(
    context: *mut c_void,
    texture: NativeRenderResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_sky(texture),
    )
}

pub(crate) unsafe extern "C" fn clear_sky_background(
    context: *mut c_void,
    _request: *const NativeClearSkyBackgroundRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| {
            bridge.clear_sky();
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

pub(crate) unsafe extern "C" fn set_background_color(
    context: *mut c_void,
    request: *const NativeSetBackgroundColorRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_background_color(*request),
    )
}

pub(crate) unsafe extern "C" fn set_fog(
    context: *mut c_void,
    request: *const NativeFogRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_fog(*request),
    )
}

pub(crate) unsafe extern "C" fn read_surface(
    context: *mut c_void,
    output: *mut NativeCameraSurfaceReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| Ok::<_, CsharpEngineServicesError>(bridge.surface),
    )
}

pub(crate) unsafe extern "C" fn read_viewport_anchor(
    context: *mut c_void,
    request: *const NativeCameraViewportAnchorReadRequest,
    output: *mut NativeCameraViewportAnchorReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| {
            let anchor = (*request).anchor;
            borrowed_utf8(anchor.bytes, anchor.len, "anchor")
                .map(|anchor| bridge.viewport_anchor(anchor))
        },
    )
}

pub(crate) unsafe extern "C" fn set_viewport_anchor(
    context: *mut c_void,
    request: *const NativeCameraViewportAnchorRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| {
            let request = *request;
            borrowed_utf8(request.anchor.bytes, request.anchor.len, "anchor")
                .and_then(|anchor| bridge.set_viewport_anchor(request.camera, anchor))
        },
    )
}

pub(crate) unsafe extern "C" fn set_tone_mapping(
    context: *mut c_void,
    request: *const NativeToneMappingRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_tone_mapping(*request),
    )
}

pub(crate) unsafe extern "C" fn set_bloom(
    context: *mut c_void,
    request: *const NativeBloomRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_bloom(*request),
    )
}

pub(crate) unsafe extern "C" fn set_auto_exposure(
    context: *mut c_void,
    request: *const NativeAutoExposureRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_auto_exposure(*request),
    )
}

pub(crate) unsafe extern "C" fn set_sky_light(
    context: *mut c_void,
    request: *const NativeSkyLightRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_sky_light(*request),
    )
}

pub(crate) unsafe extern "C" fn set_sun_shafts(
    context: *mut c_void,
    request: *const NativeSunShaftsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_sun_shafts(*request),
    )
}

pub(crate) unsafe extern "C" fn set_moon(
    context: *mut c_void,
    request: *const NativeMoonRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_moon(*request),
    )
}

pub(crate) unsafe extern "C" fn set_stars(
    context: *mut c_void,
    request: *const NativeStarsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_stars(*request),
    )
}

pub(crate) unsafe extern "C" fn set_wind(
    context: *mut c_void,
    request: *const NativeWindRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_wind(*request),
    )
}

pub(crate) unsafe extern "C" fn set_image_effect(
    context: *mut c_void,
    request: *const NativeImageEffectRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_image_effect(*request),
    )
}

pub(crate) unsafe extern "C" fn set_precipitation(
    context: *mut c_void,
    request: *const NativePrecipitationRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_precipitation(*request),
    )
}

pub(crate) unsafe extern "C" fn set_wetness(
    context: *mut c_void,
    request: *const NativeWetnessRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_wetness(*request),
    )
}

pub(crate) unsafe extern "C" fn read_wetness(
    context: *mut c_void,
    output: *mut NativeWetnessReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| {
            Ok::<_, CsharpEngineServicesError>(bridge.read_wetness())
        },
    )
}

pub(crate) unsafe extern "C" fn set_snow(
    context: *mut c_void,
    request: *const NativeSnowRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_snow(*request),
    )
}

pub(crate) unsafe extern "C" fn read_snow(
    context: *mut c_void,
    output: *mut NativeSnowReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| {
            Ok::<_, CsharpEngineServicesError>(bridge.read_snow())
        },
    )
}

pub(crate) unsafe extern "C" fn set_backdrop(
    context: *mut c_void,
    request: *const NativeBackdropRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_backdrop(*request),
    )
}

pub(crate) unsafe extern "C" fn clear_backdrop(
    context: *mut c_void,
    request: *const NativeClearBackdropRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.clear_backdrop(*request),
    )
}

pub(crate) unsafe extern "C" fn set_cloud_region(
    context: *mut c_void,
    request: *const NativeCloudRegionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_cloud_region(*request),
    )
}

pub(crate) unsafe extern "C" fn remove_cloud_region(
    context: *mut c_void,
    request: *const NativeCloudRegionRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.remove_cloud_region(*request),
    )
}

pub(crate) unsafe extern "C" fn set_cloud_light(
    context: *mut c_void,
    request: *const NativeCloudLightRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_cloud_light(*request),
    )
}

pub(crate) unsafe extern "C" fn remove_cloud_light(
    context: *mut c_void,
    request: *const NativeCloudLightRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.remove_cloud_light(*request),
    )
}

pub(crate) unsafe extern "C" fn set_volumetric_fog(
    context: *mut c_void,
    request: *const NativeVolumetricFogRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_volumetric_fog(*request),
    )
}

pub(crate) unsafe extern "C" fn set_decal(
    context: *mut c_void,
    request: *const NativeDecalRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_decal(*request),
    )
}

pub(crate) unsafe extern "C" fn remove_decal(
    context: *mut c_void,
    request: *const NativeDecalRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.remove_decal(*request),
    )
}

pub(crate) unsafe extern "C" fn set_decal_atlas(
    context: *mut c_void,
    request: *const NativeDecalAtlasRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_decal_atlas(*request),
    )
}

pub(crate) unsafe extern "C" fn read_decals(
    context: *mut c_void,
    output: *mut NativeDecalReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| {
            Ok::<_, CsharpEngineServicesError>(bridge.read_decals())
        },
    )
}

pub(crate) unsafe extern "C" fn set_fog_volume(
    context: *mut c_void,
    request: *const NativeFogVolumeRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_fog_volume(*request),
    )
}

pub(crate) unsafe extern "C" fn remove_fog_volume(
    context: *mut c_void,
    request: *const NativeFogVolumeRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.remove_fog_volume(*request),
    )
}

pub(crate) unsafe extern "C" fn set_fog_region(
    context: *mut c_void,
    request: *const NativeFogRegionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_fog_region(*request),
    )
}

pub(crate) unsafe extern "C" fn remove_fog_region(
    context: *mut c_void,
    request: *const NativeFogRegionRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.remove_fog_region(*request),
    )
}

pub(crate) unsafe extern "C" fn set_fog_field(
    context: *mut c_void,
    request: *const NativeFogFieldRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_fog_field(&*request),
    )
}

pub(crate) unsafe extern "C" fn remove_fog_field(
    context: *mut c_void,
    request: *const NativeFogFieldRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.remove_fog_field(*request),
    )
}

pub(crate) unsafe extern "C" fn set_fog_stirrer(
    context: *mut c_void,
    request: *const NativeFogStirrerRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_fog_stirrer(*request),
    )
}

pub(crate) unsafe extern "C" fn remove_fog_stirrer(
    context: *mut c_void,
    request: *const NativeFogStirrerRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.remove_fog_stirrer(*request),
    )
}

fn cloud_kind(kind: NativeCloudKind) -> render_model::CloudKind {
    match kind {
        NativeCloudKind::Cumulus => render_model::CloudKind::Cumulus,
        NativeCloudKind::Stratus => render_model::CloudKind::Stratus,
        NativeCloudKind::Cumulonimbus => render_model::CloudKind::Cumulonimbus,
    }
}

pub(crate) unsafe extern "C" fn set_clouds(
    context: *mut c_void,
    request: *const NativeCloudsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_clouds(*request),
    )
}

pub(crate) unsafe extern "C" fn set_indirect_light(
    context: *mut c_void,
    request: *const NativeIndirectLightRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_indirect_light(*request),
    )
}

pub(crate) unsafe extern "C" fn set_atmosphere(
    context: *mut c_void,
    request: *const NativeAtmosphereRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_atmosphere(*request),
    )
}

pub(crate) unsafe extern "C" fn set_color_grading(
    context: *mut c_void,
    request: *const NativeColorGradingRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| bridge.set_color_grading(*request),
    )
}

impl RuntimeCameraViewBridge {
    pub(crate) fn output_camera(
        &self,
        id: u64,
    ) -> Result<RendererCompositionCamera, CsharpEngineServicesError> {
        let camera = self.state.cameras.get(&id).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_RENDER_OUTPUT_CAMERA", "unknown capture camera")
        })?;
        let mut camera = composition_camera(format!("capture-{id}"), camera);
        camera.motion = None;
        Ok(camera)
    }
}

pub(crate) unsafe extern "C" fn set_sky_background_blend(
    context: *mut c_void,
    request: *const NativeSkyBackgroundBlendRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeCameraViewBridge| {
            let request = *request;
            if request.first.value == 0 || request.second.value == 0 || !request.amount.is_finite()
            {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SKY_BLEND",
                    "sky blend requires two live textures and a finite amount",
                ));
            }
            bridge.set_textured(
                Textured::Background,
                Some(TexturedSetting::SkyBlend {
                    first: request.first.value,
                    second: request.second.value,
                    amount: request.amount.clamp(0.0, 1.0),
                }),
            );
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;

    fn camera_descriptor(viewport: NativeCameraViewport) -> NativeCameraDescriptor {
        NativeCameraDescriptor {
            pose: NativeCameraPose {
                position: NativeVec3 {
                    x: 1.0,
                    y: 2.0,
                    z: 3.0,
                },
                pitch_degrees: 0.0,
                yaw_degrees: 0.0,
            },
            basis_mode: NativeCameraBasisMode::Derived,
            basis: NativeCameraBasis::default(),
            projection: NativeCameraProjection {
                kind: NativeCameraProjectionKind::Perspective,
                fov_y_degrees: 70.0,
                vertical_size: 1.0,
                near: 0.1,
                far: 1_000.0,
            },
            viewport,
            viewmodel_fov_y_degrees: 0.0,
        }
    }

    #[test]
    fn a_narrow_view_is_an_ordinary_one_that_sees_its_middle_larger() {
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.begin_call();
        let mut looking = camera_descriptor(FULL);
        looking.pose.yaw_degrees = 90.0;
        looking.projection.fov_y_degrees = 60.0;
        let camera = bridge.create(looking).unwrap();
        bridge.set_active(camera).unwrap();
        let ordinary = bridge.primary_sight(1.0).unwrap();
        assert_eq!(ordinary.zoom, None);
        looking.projection.fov_y_degrees = 10.0;
        bridge
            .update(NativeCameraUpdateRequest {
                camera,
                descriptor: looking,
            })
            .unwrap();
        let narrow = bridge.primary_sight(1.0).unwrap();
        let zoom = narrow.zoom.unwrap();
        // Together they are as large as the view draws.
        let drawn = UNREPORTED_HEIGHT / (2.0 * 5.0_f64.to_radians().tan());
        assert!((narrow.pixels_a_metre * zoom.times - drawn).abs() < 1e-6 * drawn);
        assert!(zoom.toward[0] > 0.999, "{:?}", zoom.toward);
        assert!((zoom.half_angle.to_degrees() - 10.1).abs() < 0.1);
    }

    fn target_descriptor() -> NativeCameraTargetDescriptor {
        NativeCameraTargetDescriptor {
            width: 320,
            height: 180,
            color: NativeCameraTargetColor::Rgba8Srgb,
            depth: NativeCameraTargetDepth::Depth24,
            sampling: NativeCameraTargetSampling::Linear,
        }
    }

    fn sample_request(
        camera: NativeCameraHandle,
        descriptor: NativeCameraDescriptor,
        interpolation: NativeCameraInterpolation,
        cut: bool,
    ) -> NativeCameraSampleRequest {
        NativeCameraSampleRequest {
            camera,
            descriptor,
            sample_time_seconds: 42.0,
            delay_seconds: 1.0 / 60.0,
            interpolation,
            cut: u8::from(cut),
        }
    }

    const FULL: NativeCameraViewport = NativeCameraViewport {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };

    /// Four cameras: one on the primary surface, two drawing into targets
    /// shown as insets, and a fourth inset on the primary surface.
    fn split_scene(
        bridge: &mut RuntimeCameraViewBridge,
        first_target: NativeCameraTargetDescriptor,
    ) -> (Vec<NativeCameraHandle>, Vec<NativeCameraTargetHandle>) {
        bridge.begin_call();
        let cameras: Vec<_> = (0..4)
            .map(|_| bridge.create(camera_descriptor(FULL)).expect("camera"))
            .collect();
        let targets: Vec<_> = [first_target, target_descriptor(), target_descriptor()]
            .into_iter()
            .map(|descriptor| bridge.create_target(descriptor).expect("target"))
            .collect();
        let inset = NativeCameraViewport {
            x: 0.75,
            y: 0.75,
            width: 0.25,
            height: 0.25,
        };
        let view = |camera: NativeCameraHandle, target: u64, viewport, order| {
            NativeCameraCompositionView {
                camera,
                target: NativeCameraTargetReference { value: target },
                viewport,
                order,
            }
        };
        let views = [
            view(cameras[0], 0, FULL, 0),
            view(cameras[1], targets[0].value, FULL, 1),
            view(cameras[2], targets[1].value, FULL, 2),
            view(cameras[2], targets[2].value, FULL, 3),
            view(cameras[3], 0, inset, 4),
        ];
        let presentations =
            targets
                .iter()
                .enumerate()
                .map(|(index, target)| NativeCameraCompositionPresentation {
                    source_target: *target,
                    destination: inset,
                    order: 10 + index as u64,
                });
        let presentations: Vec<_> = presentations.collect();
        unsafe {
            bridge
                .set_composition(&NativeCameraCompositionRequest {
                    views: views.as_ptr(),
                    views_len: views.len(),
                    presentations: presentations.as_ptr(),
                    presentations_len: presentations.len(),
                })
                .expect("split composition");
        }
        (cameras, targets)
    }

    /// The composition built from nothing but the retained cameras, targets,
    /// views and presentations.
    fn rebuilt(state: &CameraState) -> RendererViewComposition {
        RetainedComposition::build(
            &state.cameras,
            &state.targets,
            &state.views,
            &state.presentations,
        )
        .renderer()
    }

    /// What the open call's changes make of a default environment.
    pub(super) fn environment(bridge: &RuntimeCameraViewBridge) -> render_model::SceneEnvironment {
        let mut environment = render_model::SceneEnvironment::default();
        for change in &bridge.changes.environment {
            environment.apply(change);
        }
        environment
    }

    /// Environment values that reach only one frame, or that the renderer
    /// draws past their documented range without breaking, are staged as
    /// given (the fog anisotropy clamped to -1..=1) and warned of once per
    /// code; a value that is not finite, what a history would divide by,
    /// or a count past its storage, is refused and warns of nothing.
    #[test]
    fn environment_values_past_their_ranges_are_staged_and_warned_of_once_per_code() {
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.begin_call();
        let codes = |sink: &runtime_diagnostics::RuntimeDiagnosticsSink| {
            sink.snapshot()
                .events
                .iter()
                .map(|event| event.code().to_owned())
                .collect::<Vec<_>>()
        };
        let vec2 = |x, y| NativeVec2 { x, y };
        let vec3 = |x, y, z| NativeVec3 { x, y, z };
        let background = |r, a| NativeSetBackgroundColorRequest {
            color: NativeColor {
                r,
                g: 0.2,
                b: 0.3,
                a,
            },
        };
        let fog = |anisotropy, distance| NativeVolumetricFogRequest {
            density: 0.01,
            albedo: vec3(1.0, 1.0, 1.0),
            anisotropy,
            base_height: 0.0,
            falloff_height: 0.0,
            distance,
            ambient: 1.0,
        };
        let cloud_region = |radius| NativeCloudRegionRequest {
            id: 1,
            center: vec2(0.0, 0.0),
            radius,
            coverage: 0.8,
            darkness: 0.5,
            drift: vec2(0.0, 0.0),
            kind: NativeCloudKind::Cumulonimbus,
            thickness: 0.0,
            rain: 0.0,
            glow: vec3(0.0, 0.0, 0.0),
            session: Default::default(),
        };
        let fog_region = |half_x, cell_size| NativeFogRegionRequest {
            id: 2,
            center: vec3(0.0, 0.0, 0.0),
            half_extents: vec3(half_x, 2.0, 2.0),
            yaw_degrees: 0.0,
            cell_size,
            density: 0.5,
            albedo: vec3(1.0, 1.0, 1.0),
            emission: vec3(0.0, 0.0, 0.0),
            edge: 0.2,
            noise_scale: 0.0,
            noise_strength: 0.0,
            current: vec3(0.0, 0.0, 0.0),
            settle_seconds: 2.0,
        };
        let decal = NativeDecalRequest {
            id: 3,
            center: vec3(0.0, 0.0, 0.0),
            rotation: NativeQuat::default(),
            size: vec3(0.0, 1.0, 1.0),
            region: NativeVec4::default(),
            color: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            roughness: 0.0,
            normal_strength: 0.0,
            emission: vec3(-1.0, 0.0, 0.0),
            angle_falloff: false,
            on_vegetation: false,
            on_animated_meshes: false,
            life_seconds: 0.0,
            fade_seconds: -1.0,
            atlas: NativeDecalAtlasRequest::default(),
        };

        // Refused: a non-finite clear colour (the sky's light keeps it), a
        // zero fog distance (the history divides by it), a zero cloud region
        // radius (its fade is 0/0), a zero half extent (the region's flow
        // divides by it) and more cells along an axis than the region holds.
        assert!(bridge
            .set_background_color(background(f32::NAN, 1.0))
            .is_err());
        assert!(bridge.set_volumetric_fog(fog(0.5, 0.0)).is_err());
        assert!(bridge.set_cloud_region(cloud_region(0.0)).is_err());
        let cloud_light = |reach| NativeCloudLightRequest {
            id: 1,
            center: vec2(0.0, 0.0),
            reach,
            color: vec3(1.0, 1.0, 1.0),
            height: 0.0,
            session: Default::default(),
        };
        assert!(bridge.set_cloud_light(cloud_light(0.0)).is_err());
        assert!(bridge.set_fog_region(fog_region(0.0, 0.5)).is_err());
        assert!(bridge.set_fog_region(fog_region(100.0, 0.5)).is_err());
        // Values that are not finite are refused everywhere: the retained
        // description keeps them. So is a half extent whose double is not.
        assert!(bridge.set_volumetric_fog(fog(f32::INFINITY, 50.0)).is_err());
        assert!(bridge.set_fog_region(fog_region(4.0, f32::NAN)).is_err());
        assert!(bridge.set_fog_region(fog_region(-2e38, 0.5)).is_err());
        assert!(bridge
            .set_decal(NativeDecalRequest {
                life_seconds: f32::INFINITY,
                ..decal
            })
            .is_err());
        assert!(codes(&sink).is_empty(), "a refusal warns of nothing");

        bridge
            .set_background_color(background(-1.0, 0.5))
            .expect("a negative, translucent clear colour is drawn as given");
        bridge
            .set_volumetric_fog(fog(1.5, -50.0))
            .expect("an anisotropy past 1 is drawn clamped");
        let anisotropy =
            |bridge: &RuntimeCameraViewBridge| environment(bridge).volumetric_fog.anisotropy;
        assert_eq!(anisotropy(&bridge), 1.0);
        bridge
            .set_volumetric_fog(fog(-1e20, 50.0))
            .expect("one past -1 too");
        bridge
            .set_cloud_region(cloud_region(-300.0))
            .expect("a negative radius inverts the fade");
        bridge
            .set_fog_region(fog_region(-4.0, -1.0))
            .expect("negative half extents and cell size are drawn as given");
        bridge
            .set_decal(decal)
            .expect("a flat decal with a negative emission is placed");
        bridge
            .set_decal(NativeDecalRequest { id: 4, ..decal })
            .expect("warned once");
        assert_eq!(anisotropy(&bridge), -1.0);
        assert_eq!(bridge.state.decal_count(), 2);
        assert_eq!(
            codes(&sink),
            [
                "CSHARP_BACKGROUND_COLOR",
                "CSHARP_VOLUMETRIC_FOG",
                "CSHARP_CLOUD_REGION",
                "CSHARP_FOG_REGION",
                "CSHARP_DECAL",
            ]
        );
    }

    /// Where the composition's identifiers live: a patch keeps them, a
    /// rebuild makes new ones.
    fn identifier_addresses(composition: &RetainedComposition) -> Vec<*const u8> {
        let cameras = composition
            .cameras
            .values()
            .map(|camera| camera.id.as_ptr());
        let targets = composition
            .targets
            .values()
            .map(|target| target.id.as_ptr());
        let views = composition.views.iter().map(|view| view.id.as_ptr());
        cameras.chain(targets).chain(views).collect()
    }

    #[test]
    fn samples_patch_their_own_camera_and_a_target_change_its_own_target() {
        let mut bridge = RuntimeCameraViewBridge::new();
        let (cameras, targets) = split_scene(&mut bridge, target_descriptor());
        let addresses = identifier_addresses(&bridge.state.composition);
        let untouched = |composition: &RendererViewComposition| {
            (
                composition.cameras[1..].to_vec(),
                composition.targets.clone(),
            )
        };
        let unchanged = untouched(&bridge.snapshot_composition());

        for frame in 0..8 {
            bridge.begin_call();
            for camera in [cameras[0], cameras[0]] {
                let mut descriptor = camera_descriptor(FULL);
                descriptor.pose.position.x = frame as f32;
                bridge
                    .update_sample(NativeCameraSampleRequest {
                        sample_time_seconds: f64::from(frame) / 60.0,
                        ..sample_request(
                            camera,
                            descriptor,
                            NativeCameraInterpolation::Position,
                            false,
                        )
                    })
                    .expect("sample");
            }
            let published = bridge.take_composition().expect("a sample publishes");
            assert_eq!(published, rebuilt(&bridge.state));
            assert_eq!(published.cameras[0].pose.position[0], f64::from(frame));
            assert_eq!(untouched(&published), unchanged);
            assert_eq!(
                identifier_addresses(&bridge.state.composition),
                addresses,
                "a sample rebuilds nothing"
            );
        }

        bridge.begin_call();
        let mut resized = target_descriptor();
        resized.width = 640;
        bridge
            .update_target(NativeCameraTargetUpdateRequest {
                target: targets[1],
                descriptor: resized,
            })
            .expect("target update");
        let published = bridge
            .take_composition()
            .expect("a target change publishes");
        assert_eq!(published, rebuilt(&bridge.state));
        assert_eq!(published.targets[1].width, 640);
        assert_eq!(published.targets[1].revision, 2);
        assert_eq!(published.presentations[1].source_target_revision, 2);
        assert_eq!(published.targets[0], unchanged.1[0]);
        // Only the changed target is made again.
        let mut kept = addresses.clone();
        kept[cameras.len() + 1] = bridge.state.composition.targets[&targets[1].value]
            .id
            .as_ptr();
        assert_eq!(
            identifier_addresses(&bridge.state.composition),
            kept,
            "a target change rebuilds nothing else"
        );

        bridge.begin_call();
        bridge.destroy(cameras[2]).expect("composition change");
        let published = bridge.take_composition().expect("a removal publishes");
        assert_eq!(published, rebuilt(&bridge.state));
        assert_eq!(published.cameras.len(), 3);
        assert_eq!(published.views.len(), 3);
    }

    #[test]
    fn creating_a_camera_or_target_no_view_names_publishes_no_composition() {
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.begin_call();
        bridge.create(camera_descriptor(FULL)).expect("camera");
        bridge.create_target(target_descriptor()).expect("target");
        assert_eq!(bridge.take_composition(), None);
        let composition = bridge.snapshot_composition();
        assert!(composition.cameras.is_empty() && composition.targets.is_empty());
    }

    #[test]
    fn a_refused_change_leaves_the_cameras_and_the_published_composition_as_they_were() {
        let mut bridge = RuntimeCameraViewBridge::new();
        let (cameras, _) = split_scene(&mut bridge, target_descriptor());

        bridge.begin_call();
        bridge
            .update_sample(sample_request(
                cameras[0],
                camera_descriptor(FULL),
                NativeCameraInterpolation::Position,
                false,
            ))
            .expect("accepted sample");
        let facts = |bridge: &RuntimeCameraViewBridge| {
            let state = &bridge.state;
            format!(
                "{:?}",
                (
                    state
                        .cameras
                        .iter()
                        .map(|(handle, camera)| (
                            handle,
                            camera.descriptor,
                            &camera.motion,
                            camera.next_sample_id,
                            &camera.viewport_anchor
                        ))
                        .collect::<Vec<_>>(),
                    state
                        .targets
                        .iter()
                        .map(|(handle, target)| (handle, target.descriptor, target.revision))
                        .collect::<Vec<_>>(),
                    &state.views,
                    &state.presentations,
                    state.active_camera,
                    state.next_camera,
                    state.next_target,
                )
            )
        };
        let before = (facts(&bridge), bridge.state.composition.renderer());
        let unchanged = |bridge: &RuntimeCameraViewBridge, refused: &str| {
            assert_eq!(
                (facts(bridge), bridge.state.composition.renderer()),
                before,
                "{refused}"
            );
        };

        let mut invalid = camera_descriptor(FULL);
        invalid.pose.position.x = f32::NAN;
        let mut infinite_far = camera_descriptor(FULL);
        infinite_far.projection.far = f64::INFINITY;
        let mut planes_met = camera_descriptor(FULL);
        planes_met.projection.far = planes_met.projection.near * (1.0 + 1e-12);
        for (refused, descriptor) in [
            ("a non-finite pose", invalid),
            ("an infinite far plane", infinite_far),
            ("planes that meet as f32", planes_met),
            (
                "a NaN viewport",
                camera_descriptor(NativeCameraViewport {
                    x: f64::NAN,
                    ..FULL
                }),
            ),
        ] {
            assert_eq!(
                bridge
                    .update(NativeCameraUpdateRequest {
                        camera: cameras[0],
                        descriptor,
                    })
                    .expect_err(refused)
                    .code(),
                "CSHARP_CAMERA_DESCRIPTOR",
                "{refused}"
            );
            unchanged(&bridge, refused);
        }
        assert_eq!(
            bridge
                .create_target(NativeCameraTargetDescriptor {
                    width: 0,
                    ..target_descriptor()
                })
                .expect_err("empty target")
                .code(),
            "CSHARP_CAMERA_TARGET_DESCRIPTOR"
        );
        unchanged(&bridge, "an empty target");
        let views = [NativeCameraCompositionView {
            camera: cameras[0],
            target: NativeCameraTargetReference { value: 99 },
            viewport: FULL,
            order: 0,
        }];
        unsafe {
            bridge
                .set_composition(&NativeCameraCompositionRequest {
                    views: views.as_ptr(),
                    views_len: views.len(),
                    presentations: std::ptr::null(),
                    presentations_len: 0,
                })
                .expect_err("a view of a dead target");
        }
        unchanged(&bridge, "a view of a dead target");
        let views = [NativeCameraCompositionView {
            camera: cameras[0],
            target: NativeCameraTargetReference::default(),
            viewport: NativeCameraViewport {
                width: f64::INFINITY,
                ..FULL
            },
            order: 0,
        }];
        unsafe {
            assert_eq!(
                bridge
                    .set_composition(&NativeCameraCompositionRequest {
                        views: views.as_ptr(),
                        views_len: views.len(),
                        presentations: std::ptr::null(),
                        presentations_len: 0,
                    })
                    .expect_err("an infinite view")
                    .code(),
                "CSHARP_CAMERA_COMPOSITION"
            );
        }
        unchanged(&bridge, "an infinite view");
        bridge
            .set_active(NativeCameraHandle { value: 99 })
            .expect_err("a dead camera");
        unchanged(&bridge, "a dead active camera");
        assert_eq!(
            bridge.take_composition(),
            Some(before.1.clone()),
            "the call publishes what its accepted sample left"
        );
        assert_eq!(bridge.snapshot_composition(), before.1);

        bridge.begin_call();
        bridge
            .update(NativeCameraUpdateRequest {
                camera: cameras[0],
                descriptor: invalid,
            })
            .expect_err("refused");
        assert_eq!(
            bridge.take_composition(),
            None,
            "a refusal publishes nothing"
        );
    }

    #[test]
    fn a_perceived_camera_request_is_drawn_as_given_and_warned_of_once_per_code() {
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.bind_diagnostics_sink(sink.clone());
        // Half the composition's pixel budget, wider than it is tall.
        let largest = NativeCameraTargetDescriptor {
            width: 4_096,
            height: 1_024,
            ..target_descriptor()
        };
        let (cameras, targets) = split_scene(&mut bridge, largest);
        bridge.begin_call();
        let off_surface = NativeCameraViewport { x: 0.5, ..FULL };
        for _ in 0..2 {
            bridge
                .update_sample(sample_request(
                    cameras[1],
                    camera_descriptor(off_surface),
                    NativeCameraInterpolation::Pose,
                    false,
                ))
                .expect("a viewport off the surface is drawn clamped");
        }
        assert_eq!(
            bridge.state.cameras[&cameras[1].value]
                .descriptor
                .viewport
                .x,
            0.5
        );
        bridge
            .update_target(NativeCameraTargetUpdateRequest {
                target: targets[1],
                descriptor: largest,
            })
            .expect("a second target at the largest size is allocated over the budget");
        assert_eq!(
            bridge.state.composition.renderer().targets[1].width,
            largest.width
        );
        bridge
            .update_target(NativeCameraTargetUpdateRequest {
                target: targets[2],
                descriptor: largest,
            })
            .expect("and a third");
        let state = &bridge.state;
        assert_eq!(
            state
                .targets
                .values()
                .filter(|target| target.descriptor.width == largest.width)
                .count(),
            3,
            "the first and the two updates"
        );
        let views = [NativeCameraCompositionView {
            camera: cameras[0],
            target: NativeCameraTargetReference::default(),
            viewport: NativeCameraViewport { width: 0.0, ..FULL },
            order: 0,
        }];
        unsafe {
            bridge
                .set_composition(&NativeCameraCompositionRequest {
                    views: views.as_ptr(),
                    views_len: views.len(),
                    presentations: std::ptr::null(),
                    presentations_len: 0,
                })
                .expect("an empty view is drawn a pixel wide");
        }
        assert_eq!(bridge.state.views[0].viewport.width, 0.0);
        let codes = sink
            .snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            codes,
            ["CSHARP_CAMERA_DESCRIPTOR", "CSHARP_CAMERA_COMPOSITION"],
            "one warning per code"
        );
    }

    #[test]
    fn sampled_camera_metadata_survives_snapshots_and_immediate_updates_clear_it() {
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.begin_call();
        let camera = bridge
            .create(camera_descriptor(NativeCameraViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }))
            .expect("camera");
        bridge.set_active(camera).expect("active camera");

        bridge.begin_call();
        bridge
            .update_sample(sample_request(
                camera,
                camera_descriptor(NativeCameraViewport {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                }),
                NativeCameraInterpolation::Position,
                false,
            ))
            .expect("position sample");
        let first_motion = bridge.take_composition().unwrap().cameras[0]
            .motion
            .as_ref()
            .expect("position metadata")
            .clone();
        assert_eq!(first_motion.sample_id, "1");
        assert_eq!(
            first_motion.interpolation,
            RendererCameraInterpolation::Position
        );
        assert!(!first_motion.cut);

        let snapshot = bridge.snapshot_composition();
        assert_eq!(snapshot.cameras[0].motion.as_ref(), Some(&first_motion));

        bridge.begin_call();
        bridge
            .update_sample(sample_request(
                camera,
                camera_descriptor(NativeCameraViewport {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                }),
                NativeCameraInterpolation::Pose,
                true,
            ))
            .expect("pose sample");
        let second_motion = bridge.take_composition().unwrap().cameras[0]
            .motion
            .clone()
            .expect("pose metadata");
        assert_eq!(second_motion.sample_id, "2");
        assert_eq!(
            second_motion.interpolation,
            RendererCameraInterpolation::Pose
        );
        assert!(second_motion.cut);

        bridge.begin_call();
        bridge
            .update(NativeCameraUpdateRequest {
                camera,
                descriptor: camera_descriptor(NativeCameraViewport {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                }),
            })
            .expect("immediate update");
        assert!(bridge.take_composition().unwrap().cameras[0]
            .motion
            .is_none());
    }

    #[test]
    fn sampled_camera_takes_invalid_timeline_math_as_given_and_warns() {
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.begin_call();
        let descriptor = camera_descriptor(NativeCameraViewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        });
        let camera = bridge.create(descriptor).expect("camera");
        let mut invalid_time = sample_request(
            camera,
            descriptor,
            NativeCameraInterpolation::Position,
            false,
        );
        // A refused sample changes nothing and warns of nothing: neither an
        // infinite time, which would make the presented pose NaN, nor a
        // dead camera, whatever else it perceived.
        for time in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            invalid_time.sample_time_seconds = time;
            assert_eq!(
                bridge
                    .update_sample(invalid_time)
                    .expect_err("non-finite time")
                    .code(),
                "CSHARP_CAMERA_SAMPLE_TIME"
            );
        }
        let mut dead = sample_request(
            NativeCameraHandle { value: 99 },
            camera_descriptor(NativeCameraViewport { x: 0.5, ..FULL }),
            NativeCameraInterpolation::Pose,
            false,
        );
        dead.sample_time_seconds = -1.0;
        dead.delay_seconds = 0.0;
        assert_eq!(
            bridge.update_sample(dead).expect_err("dead camera").code(),
            "CSHARP_CAMERA_HANDLE"
        );
        assert!(bridge.state.cameras[&camera.value].motion.is_none());
        assert!(
            sink.snapshot().events.is_empty(),
            "a refusal warns of nothing"
        );
        invalid_time.sample_time_seconds = -1.0;
        bridge.update_sample(invalid_time).expect("negative time");
        let mut invalid_delay =
            sample_request(camera, descriptor, NativeCameraInterpolation::Pose, false);
        invalid_delay.delay_seconds = 0.0;
        bridge.update_sample(invalid_delay).expect("zero delay");
        let motion = bridge.state.cameras[&camera.value]
            .motion
            .clone()
            .expect("motion");
        assert_eq!(motion.delay_seconds, 0.0);
        let codes = sink
            .snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            codes,
            ["CSHARP_CAMERA_SAMPLE_TIME", "CSHARP_CAMERA_SAMPLE_DELAY"]
        );
    }

    #[test]
    fn a_viewport_anchor_names_the_cameras_primary_views_and_reads_back_the_surface() {
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.begin_call();
        let quarter = NativeCameraViewport {
            x: 0.0,
            y: 0.0,
            width: 0.25,
            height: 0.25,
        };
        let camera = bridge.create(camera_descriptor(quarter)).expect("camera");
        bridge.set_active(camera).expect("active");
        let anchors = |bridge: &RuntimeCameraViewBridge| {
            bridge
                .state
                .composition
                .views
                .iter()
                .map(|view| (view.viewport_anchor.clone(), view.viewport.width))
                .collect::<Vec<_>>()
        };
        bridge.set_viewport_anchor(camera, "hero").expect("anchor");
        // The committed viewport stays; the renderer substitutes the rect.
        assert_eq!(anchors(&bridge), [(Some("hero".to_owned()), 0.25)]);
        bridge.set_viewport_anchor(camera, "").expect("no anchor");
        assert_eq!(anchors(&bridge), [(None, 0.25)]);
        assert!(bridge
            .set_viewport_anchor(NativeCameraHandle { value: 99 }, "hero")
            .is_err());

        let surface = NativeCameraSurfaceReadout {
            reported: true,
            watching: true,
            css_width: 800.0,
            css_height: 600.0,
            device_width: 1600.0,
            device_height: 1200.0,
            device_pixel_ratio: 2.0,
            ui_scale: 1.25,
            revision: 3,
        };
        let hero = render_host_contracts::RendererViewport {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.6,
        };
        bridge.set_surface(surface, BTreeMap::from([("hero".to_owned(), hero)]));
        let mut read = NativeCameraSurfaceReadout::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                read_surface(
                    (&mut bridge as *mut RuntimeCameraViewBridge).cast(),
                    &mut read,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(read, surface);

        let read_anchor = |bridge: &mut RuntimeCameraViewBridge, name: &str| {
            let mut read = NativeCameraViewportAnchorReadout::default();
            let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
            let request = NativeCameraViewportAnchorReadRequest {
                anchor: NativeUtf8Slice {
                    bytes: name.as_ptr(),
                    len: name.len(),
                },
            };
            let status = unsafe {
                read_viewport_anchor(
                    (bridge as *mut RuntimeCameraViewBridge).cast(),
                    &request,
                    &mut read,
                    &mut error,
                )
            };
            assert_eq!(status, ABI_OK);
            read
        };
        assert_eq!(
            read_anchor(&mut bridge, "hero"),
            NativeCameraViewportAnchorReadout {
                reported: true,
                x: 0.1,
                y: 0.2,
                width: 0.5,
                height: 0.6,
                revision: 3,
            }
        );
        assert_eq!(
            read_anchor(&mut bridge, "minimap"),
            NativeCameraViewportAnchorReadout::default()
        );
    }

    #[test]
    fn invalid_composition_is_fail_atomic_and_active_camera_uses_it_as_convenience() {
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.begin_call();
        let camera = bridge
            .create(camera_descriptor(NativeCameraViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }))
            .expect("camera");
        bridge.set_active(camera).expect("active convenience");
        assert_eq!(bridge.state.views.len(), 1);
        let mut updated_camera = camera_descriptor(NativeCameraViewport {
            x: 0.0,
            y: 0.0,
            width: 0.75,
            height: 1.0,
        });
        updated_camera.viewport.x = 0.25;
        bridge
            .update(NativeCameraUpdateRequest {
                camera,
                descriptor: updated_camera,
            })
            .expect("active camera update");
        assert_eq!(bridge.state.views[0].viewport.x, 0.25);
        assert_eq!(
            bridge.state.composition.renderer(),
            rebuilt(&bridge.state),
            "the active view follows its camera's viewport"
        );
        let explicit = [NativeCameraCompositionView {
            camera,
            target: NativeCameraTargetReference::default(),
            viewport: NativeCameraViewport {
                x: 0.1,
                y: 0.2,
                width: 0.3,
                height: 0.4,
            },
            order: 0,
        }];
        unsafe {
            bridge
                .set_composition(&NativeCameraCompositionRequest {
                    views: explicit.as_ptr(),
                    views_len: explicit.len(),
                    presentations: std::ptr::null(),
                    presentations_len: 0,
                })
                .expect("explicit composition");
        }
        updated_camera.viewport = NativeCameraViewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        bridge
            .update(NativeCameraUpdateRequest {
                camera,
                descriptor: updated_camera,
            })
            .expect("explicit camera update");
        assert_eq!(bridge.state.views[0].viewport.x, 0.1);
        assert_eq!(
            bridge
                .destroy_target(NativeCameraTargetHandle::default())
                .expect_err("primary is not an owned target")
                .code(),
            "CSHARP_CAMERA_TARGET_HANDLE"
        );
        let invalid = [NativeCameraCompositionView {
            camera: NativeCameraHandle { value: 99 },
            target: NativeCameraTargetReference::default(),
            viewport: NativeCameraViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            order: 0,
        }];
        assert_eq!(
            unsafe {
                bridge.set_composition(&NativeCameraCompositionRequest {
                    views: invalid.as_ptr(),
                    views_len: invalid.len(),
                    presentations: std::ptr::null(),
                    presentations_len: 0,
                })
            }
            .expect_err("missing camera")
            .code(),
            "CSHARP_CAMERA_COMPOSITION_CAMERA"
        );
        // The failed staging attempt must not overwrite the active-camera view.
        assert_eq!(bridge.state.views[0].camera, camera);
    }

    #[test]
    fn retained_multi_view_target_composition_rebuilds_and_reconciles_owners() {
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.begin_call();
        let front = bridge
            .create(camera_descriptor(NativeCameraViewport {
                x: 0.0,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            }))
            .expect("front camera");
        let rear = bridge
            .create(camera_descriptor(NativeCameraViewport {
                x: 0.5,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            }))
            .expect("rear camera");
        let target = bridge
            .create_target(target_descriptor())
            .expect("offscreen target");
        let views = [
            NativeCameraCompositionView {
                camera: front,
                target: NativeCameraTargetReference::default(),
                viewport: NativeCameraViewport {
                    x: 0.0,
                    y: 0.0,
                    width: 0.5,
                    height: 1.0,
                },
                order: 0,
            },
            NativeCameraCompositionView {
                camera: rear,
                target: NativeCameraTargetReference {
                    value: target.value,
                },
                viewport: NativeCameraViewport {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                },
                order: 1,
            },
        ];
        let presentations = [NativeCameraCompositionPresentation {
            source_target: target,
            destination: NativeCameraViewport {
                x: 0.7,
                y: 0.7,
                width: 0.25,
                height: 0.25,
            },
            order: 2,
        }];
        unsafe {
            bridge
                .set_composition(&NativeCameraCompositionRequest {
                    views: views.as_ptr(),
                    views_len: views.len(),
                    presentations: presentations.as_ptr(),
                    presentations_len: presentations.len(),
                })
                .expect("split and inset composition");
        }
        let composition = bridge.take_composition().expect("composition output");
        assert_eq!(composition.cameras.len(), 2);
        assert_eq!(composition.targets.len(), 1);
        assert_eq!(composition.views.len(), 2);
        assert_eq!(composition.presentations.len(), 1);
        assert_eq!(composition.targets[0].revision, 1);
        assert!(serde_json::to_string(&composition)
            .expect("serializable composition")
            .contains("csharp-target-1"));

        assert_eq!(bridge.snapshot_composition(), composition);

        bridge.begin_call();
        let mut updated = target_descriptor();
        updated.sampling = NativeCameraTargetSampling::Nearest;
        bridge
            .update_target(NativeCameraTargetUpdateRequest {
                target,
                descriptor: updated,
            })
            .expect("target update");
        let composition = bridge.take_composition().unwrap();
        assert_eq!(composition.targets[0].revision, 2);
        assert_eq!(
            composition.views[1].target,
            RendererViewTarget::Offscreen {
                target_id: "csharp-target-1".to_owned(),
                target_revision: 2,
            }
        );
        assert_eq!(composition.presentations[0].source_target_revision, 2);

        bridge.begin_call();
        let replacement_camera = bridge
            .replace(NativeCameraReplaceRequest {
                camera: rear,
                replacement: camera_descriptor(NativeCameraViewport {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                }),
            })
            .expect("camera replacement");
        let composition = bridge.take_composition().unwrap();
        assert!(composition
            .views
            .iter()
            .any(|view| view.camera_id == format!("csharp-camera-{}", replacement_camera.value)));
        assert_eq!(
            composition.targets[0].id,
            format!("csharp-target-{}", target.value)
        );

        bridge.begin_call();
        bridge
            .destroy_target(target)
            .expect("target destroys dependent composition facts");
        let composition = bridge.take_composition().unwrap();
        assert_eq!(composition.targets.len(), 0);
        assert_eq!(composition.presentations.len(), 0);
        assert_eq!(composition.views.len(), 1);
        assert_eq!(
            composition.views[0].camera_id,
            format!("csharp-camera-{}", front.value)
        );
    }
}

#[cfg(test)]
mod viewmodel_field_of_view {
    use super::*;

    fn entry(viewmodel_fov_y_degrees: f64) -> CameraEntry {
        CameraEntry {
            descriptor: descriptor(viewmodel_fov_y_degrees),
            motion: None,
            next_sample_id: 1,
            viewport_anchor: None,
        }
    }

    fn descriptor(viewmodel_fov_y_degrees: f64) -> NativeCameraDescriptor {
        NativeCameraDescriptor {
            pose: NativeCameraPose::default(),
            basis_mode: NativeCameraBasisMode::Derived,
            basis: NativeCameraBasis::default(),
            projection: NativeCameraProjection {
                kind: NativeCameraProjectionKind::Perspective,
                fov_y_degrees: 70.0,
                vertical_size: 1.0,
                near: 0.1,
                far: 500.0,
            },
            viewport: NativeCameraViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            viewmodel_fov_y_degrees,
        }
    }

    #[test]
    fn the_viewmodel_field_of_view_reaches_the_composition_camera_within_its_range() {
        assert!(validate_descriptor(&descriptor(0.0))
            .expect("0 keeps the camera's own")
            .is_empty());
        let camera = composition_camera("eye".to_owned(), &entry(0.0));
        assert_eq!(camera.viewmodel_fov_y_degrees, 0.0);
        assert!(validate_descriptor(&descriptor(35.0))
            .expect("within range")
            .is_empty());
        let camera = composition_camera("eye".to_owned(), &entry(35.0));
        assert_eq!(camera.viewmodel_fov_y_degrees, 35.0);
        for perceived in [180.0, -1.0, f64::NAN] {
            assert_eq!(
                validate_descriptor(&descriptor(perceived))
                    .expect("drawn with the camera's own or as given")
                    .len(),
                1,
                "{perceived}"
            );
        }
        // 1e39 is finite as an f64 and infinite as the f32 the renderer draws.
        for refused in [f64::INFINITY, 1e39] {
            let error = validate_descriptor(&descriptor(refused)).unwrap_err();
            assert_eq!(error.code(), "CSHARP_CAMERA_DESCRIPTOR", "{refused}");
        }
    }

    #[test]
    fn clouds_go_on_from_where_they_are_and_follow_their_sessions_origin() {
        let layer = |drift| EnvironmentOp::SetClouds {
            clouds: Some(CloudsDescriptor {
                drift,
                ..CloudsDescriptor::default()
            }),
        };
        let mut clouds = super::PlacedClouds::default();
        let mut placed = |drift, now, origin: [i64; 3]| {
            clouds.frame = super::SkyFrame { session: 4, origin };
            let mut change = layer(drift);
            clouds.place(&mut change, now);
            let EnvironmentOp::SetClouds { clouds: Some(sky) } = change else {
                unreachable!()
            };
            sky
        };
        placed([8.0, 0.0], 5.0, [0; 3]);
        // The wind turns at second 100, 800 m on: they go on from there.
        let turned = placed([0.0, 3.0], 100.0, [0; 3]);
        assert_eq!(turned.drifted_at(100.0), [800.0, 0.0]);
        assert_eq!(turned.drifted_at(110.0), [800.0, 30.0]);
        // Set again unchanged in a frame 1024 m east and 64 m up, at the
        // world's same height.
        let moved = placed([0.0, 3.0], 110.0, [1024, 64, 0]);
        assert_eq!(moved.drifted_at(110.0), [-224.0, 30.0]);
        assert_eq!((moved.altitude, moved.ground), (1500.0 - 64.0, -64.0));

        // A region drifts from the second it was placed.
        let mut change = EnvironmentOp::SetCloudRegion {
            id: 2,
            region: render_model::CloudRegionDescriptor {
                center: [500.0, 0.0],
                drift: [10.0, 0.0],
                ..Default::default()
            },
        };
        clouds.region_frames.insert(
            2,
            super::SkyFrame {
                session: 4,
                origin: [1024, 64, 0],
            },
        );
        clouds.place(&mut change, 120.0);
        let EnvironmentOp::SetCloudRegion { region, .. } = change else {
            unreachable!()
        };
        assert_eq!(region.center_at(121.0), [510.0, 0.0]);

        // The origin goes back with no product call; then nothing moves.
        let changes = clouds.followed(|_| Some([0; 3]));
        let [EnvironmentOp::SetClouds { clouds: Some(sky) }, EnvironmentOp::SetCloudRegion { id: 2, region }] =
            changes.as_slice()
        else {
            panic!("{changes:?}");
        };
        assert_eq!(sky.drifted_at(110.0), [800.0, 30.0]);
        assert_eq!((sky.altitude, sky.ground), (1500.0, 0.0));
        assert_eq!(region.center_at(121.0), [1534.0, 0.0]);
        assert_eq!(region.ground, 0.0);
        assert!(clouds.followed(|_| Some([0; 3])).is_empty());

        // So does a light within the clouds, until it is removed.
        let frame = super::SkyFrame {
            session: 4,
            origin: [0; 3],
        };
        clouds.light_frames.insert(7, frame);
        let light = render_model::CloudLightDescriptor {
            center: [500.0, 20.0],
            height: 3000.0,
            reach: 2000.0,
            color: [1.0; 3],
            ground: 0.0,
        };
        clouds.place(&mut EnvironmentOp::SetCloudLight { id: 7, light }, 130.0);
        let changes = clouds.followed(|_| Some([1024, 64, 0]));
        let followed = render_model::CloudLightDescriptor {
            center: [500.0 - 1024.0, 20.0],
            ground: -64.0,
            ..light
        };
        let followed = EnvironmentOp::SetCloudLight {
            id: 7,
            light: followed,
        };
        assert_eq!(changes.last(), Some(&followed));
        clouds.place(&mut EnvironmentOp::RemoveCloudLight { id: 7 }, 131.0);
        let after = clouds.followed(|_| Some([0; 3]));
        assert!(!(after.iter()).any(|op| matches!(op, EnvironmentOp::SetCloudLight { .. })));
    }

    #[test]
    fn a_region_placed_again_goes_on_from_where_it_has_drifted_to() {
        let mut clouds = super::PlacedClouds::default();
        let mut placed = |center, drift, rain, now, origin| {
            clouds
                .region_frames
                .insert(2, super::SkyFrame { session: 4, origin });
            let mut change = EnvironmentOp::SetCloudRegion {
                id: 2,
                region: render_model::CloudRegionDescriptor {
                    center,
                    drift,
                    rain,
                    ..Default::default()
                },
            };
            clouds.place(&mut change, now);
            let EnvironmentOp::SetCloudRegion { region, .. } = change else {
                unreachable!()
            };
            region
        };
        let start = [500.0, 0.0];
        placed(start, [10.0, 0.0], 0.0, 120.0, [0; 3]);
        // Only its rain changes, twice; then its wind.
        for rain in [0.4, 0.8] {
            let raining = placed(start, [10.0, 0.0], rain, 150.0, [0; 3]);
            assert_eq!(raining.rain, rain);
            assert_eq!(raining.center_at(150.0), [800.0, 0.0]);
            assert_eq!(raining.center_at(160.0), [900.0, 0.0]);
        }
        let turned = placed(start, [0.0, 5.0], 0.8, 160.0, [0; 3]);
        assert_eq!(turned.center_at(170.0), [900.0, 50.0]);
        // The origin moved 1024 m east and 64 m up: the centre as it was
        // given, and the same place from the new origin, both leave it.
        for center in [start, [500.0 - 1024.0, 0.0]] {
            let seen = placed(center, [0.0, 5.0], 0.8, 170.0, [1024, 64, 0]);
            assert_eq!(seen.center_at(170.0), [900.0 - 1024.0, 50.0]);
            assert_eq!(seen.ground, -64.0);
        }
        // Another centre is a move, and it drifts from there.
        let moved = placed([0.0, 0.0], [0.0, 5.0], 0.8, 200.0, [1024, 64, 0]);
        assert_eq!(moved.center_at(210.0), [0.0, 50.0]);
        // Removed, the same centre places a new one.
        clouds.place(&mut EnvironmentOp::RemoveCloudRegion { id: 2 }, 220.0);
        let mut again = EnvironmentOp::SetCloudRegion {
            id: 2,
            region: render_model::CloudRegionDescriptor {
                drift: [0.0, 5.0],
                ..Default::default()
            },
        };
        clouds.place(&mut again, 220.0);
        let EnvironmentOp::SetCloudRegion { region, .. } = again else {
            unreachable!()
        };
        assert_eq!(region.center_at(220.0), [0.0, 0.0]);
    }

    #[test]
    fn an_indirect_light_request_is_staged_whole_and_a_zero_extent_turns_it_off() {
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.bind_diagnostics_sink(sink.clone());
        let request = NativeIndirectLightRequest {
            center: NativeVec3 {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
            extent: NativeVec3 {
                x: 8.0,
                y: 4.0,
                z: 8.0,
            },
            spacing: 1.0,
            bounces: 2,
            ambient: NativeIndirectAmbient::Floor,
            session: Default::default(),
        };
        bridge.begin_call();
        bridge
            .set_indirect_light(request)
            .expect("a valid volume is staged");
        assert_eq!(
            super::tests::environment(&bridge).indirect_light,
            Some(IndirectLightDescriptor {
                center: [1.0, 2.0, 3.0],
                extent: [8.0, 4.0, 8.0],
                spacing: 1.0,
                bounces: 2,
                ambient: IndirectAmbient::Floor,
                origin: [0; 3],
            })
        );

        bridge.begin_call();
        for spacing in [0.0, -1.0, f32::NAN] {
            let refused = bridge
                .set_indirect_light(NativeIndirectLightRequest { spacing, ..request })
                .expect_err("the probe lattice divides by the spacing");
            assert_eq!(refused.code(), "CSHARP_INDIRECT_LIGHT");
        }
        let refused = bridge
            .set_indirect_light(NativeIndirectLightRequest {
                bounces: 5,
                ..request
            })
            .expect_err("each bounce is a bake pass over every brick");
        assert_eq!(refused.code(), "CSHARP_INDIRECT_LIGHT");
        assert!(
            sink.snapshot().events.is_empty(),
            "a refusal warns of nothing"
        );
        bridge
            .set_indirect_light(NativeIndirectLightRequest {
                spacing: 0.25,
                bounces: 0,
                ..request
            })
            .expect("a spacing under half a metre is drawn as given");
        let codes = sink
            .snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(codes, ["CSHARP_INDIRECT_LIGHT"]);
        let refused = bridge
            .set_indirect_light(NativeIndirectLightRequest {
                spacing: 0.5,
                extent: NativeVec3 {
                    x: 100.0,
                    y: 100.0,
                    z: 100.0,
                },
                ..request
            })
            .expect_err("more probes than the volume holds are refused");
        assert_eq!(refused.code(), "CSHARP_INDIRECT_LIGHT");
        bridge
            .set_indirect_light(NativeIndirectLightRequest {
                extent: NativeVec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                ..request
            })
            .expect("a zero extent turns the volume off");
        assert_eq!(super::tests::environment(&bridge).indirect_light, None);
    }
}
