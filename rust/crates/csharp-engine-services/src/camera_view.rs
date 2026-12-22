use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
};

use csharp_engine_abi::*;
use render_host_contracts::{
    RendererCameraBasis, RendererCameraInterpolation, RendererCameraMotion, RendererCameraPose,
    RendererCameraProjection, RendererCompositionCamera, RendererCompositionPresentation,
    RendererCompositionTarget, RendererCompositionView, RendererViewComposition,
    RendererViewTarget, RendererViewport,
};
use render_model::{
    AtmosphereDescriptor, AutoExposureDescriptor, BloomDescriptor, CloudsDescriptor,
    ColorGradingDescriptor, FogDescriptor, IndirectAmbient, IndirectLightDescriptor,
    PrecipitationDescriptor, PrecipitationShape, RenderDiff, RenderFrameDiff,
    SkyBackgroundDescriptor, SkyLightDescriptor, SnowDescriptor, SunShaftsDescriptor,
    ToneMappingDescriptor, ToneMappingOperator, WetnessDescriptor, WindDescriptor,
};

use crate::{
    appearance::RuntimeAppearanceCall,
    composition::{borrowed_slice, ABI_OK},
    CsharpEngineServicesError,
};

/// The snow's colour when a request gives none: a slightly blue white,
/// linear.
pub(crate) const SNOW_WHITE: [f32; 3] = [0.82, 0.86, 0.92];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum CameraBackground {
    #[default]
    Default,
    Sky(u64),
    Blend {
        first: u64,
        second: u64,
        amount: f32,
    },
    Color([f32; 4]),
}

#[derive(Default)]
struct CameraState {
    cameras: BTreeMap<u64, CameraEntry>,
    targets: BTreeMap<u64, CameraTargetState>,
    views: Vec<NativeCameraCompositionView>,
    presentations: Vec<NativeCameraCompositionPresentation>,
    /// `SetActiveCamera` keeps this convenience selection live. Explicit
    /// compositions clear it and own their copied viewports independently.
    active_camera: Option<u64>,
    background: CameraBackground,
    /// The star field's catalogue and band, which may not be released while
    /// it draws them.
    stars: Option<NativeStarsRequest>,
    /// The moons by slot, whose textures may not be released while they draw.
    moons: [Option<NativeMoonRequest>; render_model::MOON_SLOTS],
    /// The wetness and snow in force (`ReadWetness`, `ReadSnow`), as the
    /// last `SetWetness` and `SetSnow` left them.
    wetness: Option<WetnessDescriptor>,
    snow: Option<SnowDescriptor>,
    /// The decals placed, by id.
    decals: BTreeMap<u64, PlacedDecal>,
    /// The decal atlas's textures, which may not be released while decals
    /// sample them.
    decal_atlas: Option<NativeDecalAtlasRequest>,
    /// The image effect, whose textures resolve to none once released.
    image_effect: Option<NativeImageEffectRequest>,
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

/// The last moon set in a slot this call: its texture resolves when the call
/// finishes. An earlier request's texture may be released by then, so only
/// the last is kept.
pub(crate) struct StagedMoon {
    slot: u32,
    moon: Option<render_model::MoonDescriptor>,
    texture: NativeRenderResourceReference,
}

impl StagedMoon {
    fn off(slot: u32) -> Self {
        Self {
            slot,
            moon: None,
            texture: NativeRenderResourceReference::default(),
        }
    }

    /// Stage `moon` in place of any earlier request for its slot.
    fn stage(moons: &mut Vec<Self>, moon: Self) {
        match moons.iter_mut().find(|staged| staged.slot == moon.slot) {
            Some(staged) => *staged = moon,
            None => moons.push(moon),
        }
    }
}

impl RuntimeCameraViewCall {
    /// Republishes, as they are, the sky background, moons, star field,
    /// decal atlas and image effect that name a caller handle released this
    /// call; an image effect whose shader was released is turned off. Each
    /// resolves the released texture to none, so the committed sky never
    /// names a texture the Engine let go.
    pub(crate) fn restage_released_textures(&mut self, released: &[u64]) {
        if released.is_empty() {
            return;
        }
        let names = |handle: u64| released.contains(&handle);
        let state = &self.state;
        let background = match state.background {
            CameraBackground::Sky(id) => names(id),
            CameraBackground::Blend { first, second, .. } => names(first) || names(second),
            _ => false,
        };
        if background && self.background.is_none() {
            self.background = Some(state.background);
        }
        if let Some(stars) = state.stars {
            if (names(stars.catalogue.value) || names(stars.band.value)) && self.stars.is_none() {
                self.stars = Some(Some(stars));
            }
        }
        if let Some(atlas) = state.decal_atlas {
            if decal_atlas_names(&atlas, names) && self.decal_atlas.is_none() {
                self.decal_atlas = Some(Some(atlas));
            }
        }
        // A decal naming a released texture goes out again as it was
        // published, its fade kept; its atlas resolves without the texture.
        for (id, placed) in &state.decals {
            let named = placed
                .atlas
                .is_some_and(|atlas| decal_atlas_names(&atlas, names));
            if named && !self.decals.iter().any(|(pending, _)| pending == id) {
                self.decals.push((
                    *id,
                    Some(PendingDecal {
                        decal: placed.decal.clone(),
                        atlas: placed.atlas,
                        life: 0.0,
                        fade: 0.0,
                    }),
                ));
            }
        }
        for (slot, moon) in state.moons.iter().enumerate() {
            let Some(request) = moon else {
                continue;
            };
            if names(request.texture.value)
                && !self.moons.iter().any(|staged| staged.slot as usize == slot)
            {
                self.moons.push(StagedMoon {
                    slot: request.slot,
                    moon: Some(moon_descriptor(request)),
                    texture: request.texture,
                });
            }
        }
        // An effect whose shader was released goes, so no later republish
        // names that shader; one that only lost a texture is republished.
        if let Some(effect) = self.state.image_effect {
            if names(effect.shader.value) {
                self.state.image_effect = None;
                self.image_effect = Some(None);
            } else if (names(effect.texture_a.value) || names(effect.texture_b.value))
                && self.image_effect.is_none()
            {
                self.image_effect = Some(Some(effect));
            }
        }
    }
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

pub(crate) struct RuntimeCameraViewCall {
    state: CameraState,
    /// Whether a camera change this call publishes the composition.
    composition_changed: bool,
    pub(crate) background: Option<CameraBackground>,
    /// Fog selected during the call (`Some(None)` turns it off). The
    /// presentation world retains the selection.
    pub(crate) fog: Option<Option<FogDescriptor>>,
    pub(crate) tone_mapping: Option<ToneMappingDescriptor>,
    /// Bloom, auto exposure, colour grading, the atmosphere, sun shafts and
    /// the sky's light selected during the call, as fog is.
    pub(crate) bloom: Option<Option<BloomDescriptor>>,
    pub(crate) auto_exposure: Option<Option<AutoExposureDescriptor>>,
    pub(crate) color_grading: Option<Option<ColorGradingDescriptor>>,
    pub(crate) atmosphere: Option<Option<AtmosphereDescriptor>>,
    pub(crate) sun_shafts: Option<Option<SunShaftsDescriptor>>,
    pub(crate) moons: Vec<StagedMoon>,
    /// The star field as the product asked for it; its resources are
    /// resolved when the frame is built.
    pub(crate) stars: Option<Option<NativeStarsRequest>>,
    pub(crate) wind: Option<Option<WindDescriptor>>,
    pub(crate) clouds: Option<Option<CloudsDescriptor>>,
    pub(crate) wetness: Option<Option<WetnessDescriptor>>,
    pub(crate) snow: Option<Option<SnowDescriptor>>,
    /// Backdrop links set (Some) or cleared (None) this call, by camera
    /// handle (0: every view's).
    pub(crate) backdrops: Vec<(u64, Option<BackdropLink>)>,
    /// The volumetric fog medium, and fog volumes placed (`Some`) or removed
    /// (`None`) in call order.
    pub(crate) volumetric_fog: Option<render_model::VolumetricFogDescriptor>,
    /// Cloud regions placed (`Some`) or removed (`None`) in call order.
    pub(crate) cloud_regions: Vec<(u32, Option<render_model::CloudRegionDescriptor>)>,
    pub(crate) fog_volumes: Vec<(u32, Option<render_model::FogVolumeDescriptor>)>,
    /// Fog regions and stirrers placed (`Some`) or removed (`None`) in call
    /// order.
    pub(crate) fog_regions: Vec<(u32, Option<render_model::FogRegionDescriptor>)>,
    pub(crate) fog_stirrers: Vec<(u32, Option<render_model::FogStirrerDescriptor>)>,
    pub(crate) precipitation: Option<Option<PrecipitationDescriptor>>,
    /// The image effect as the product asked for it; its resources are
    /// resolved when the frame is built.
    pub(crate) image_effect: Option<Option<NativeImageEffectRequest>>,
    /// The shader handle of an effect the frame turned off because the
    /// product holds no resource under it, to warn of.
    pub(crate) unresolved_effect_shader: Option<u64>,
    /// Decals placed (`Some`) or removed (`None`) in call order; their fade
    /// is stamped when the call is published.
    pub(crate) decals: Vec<(u64, Option<PendingDecal>)>,
    pub(crate) decal_atlas: Option<Option<NativeDecalAtlasRequest>>,
    pub(crate) indirect_light: Option<Option<IndirectLightDescriptor>>,
    pub(crate) sky_light: Option<Option<SkyLightDescriptor>>,
}

impl RuntimeCameraViewCall {
    /// The composition the call leaves, when a camera change published it.
    pub(crate) fn take_composition(&mut self) -> Option<RendererViewComposition> {
        std::mem::take(&mut self.composition_changed).then(|| self.state.composition.renderer())
    }

    /// Where a live camera stands, as the call leaves it.
    pub(crate) fn camera_position(&self, camera: u64) -> Option<[f64; 3]> {
        let position = self.state.cameras.get(&camera)?.descriptor.pose.position;
        Some([position.x, position.y, position.z].map(f64::from))
    }

    /// The camera of the lowest-ordered primary view and where it stands,
    /// as the call leaves it.
    pub(crate) fn primary_camera(&self) -> Option<(u64, [f64; 3])> {
        let (_, view) = self
            .state
            .views
            .iter()
            .enumerate()
            .filter(|(_, view)| view.target.value == 0)
            .min_by_key(|(index, view)| (view.order, *index))?;
        let position = self
            .state
            .cameras
            .get(&view.camera.value)?
            .descriptor
            .pose
            .position;
        Some((
            view.camera.value,
            [position.x, position.y, position.z].map(f64::from),
        ))
    }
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

pub(crate) struct RuntimeCameraViewBridge {
    state: CameraState,
    /// Every live backdrop link by camera handle (0: every view's), and the
    /// renderer descriptors last emitted for them.
    backdrop_links: BTreeMap<u64, BackdropLink>,
    backdrop_emitted: BTreeMap<u64, render_model::BackdropDescriptor>,
    /// The spatial sessions' world origins, which world anchors resolve in.
    spatial: Option<crate::spatial::SpatialCollisionSource>,
    surface: NativeCameraSurfaceReadout,
    /// The anchored UI rects of the same report as `surface`.
    viewport_anchors: render_host_contracts::RendererViewportAnchors,
    staged: Option<RuntimeCameraViewCall>,
    operation_diagnostics: crate::operation_diagnostics::OperationDiagnostics,
    warnings: crate::diagnostics::RequestWarnings,
    /// The ids live among the scene's items the renderer draws a limited
    /// number of, by the code that warns of more.
    limited: BTreeMap<&'static str, BTreeSet<u32>>,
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
                background: CameraBackground::Default,
                stars: None,
                moons: Default::default(),
                wetness: None,
                snow: None,
                decals: BTreeMap::new(),
                decal_atlas: None,
                image_effect: None,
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
            staged: None,
            operation_diagnostics: Default::default(),
            warnings: Default::default(),
            limited: BTreeMap::new(),
            backdrop_links: BTreeMap::new(),
            backdrop_emitted: BTreeMap::new(),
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

    /// Warns, once per handle, that an image effect was turned off because
    /// the product holds no resource under its shader handle.
    pub(crate) fn warn_unresolved_effect_shader(&mut self, handle: u64) {
        self.warnings.warn_for("CSHARP_IMAGE_EFFECT", handle, || {
            format!(
                "image effect shader handle {handle} names no resource the product holds \
                 (released or never opened); the effect is off"
            )
        });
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

    /// Counts item `id` as live, and warns once when more than `limit` are:
    /// the renderer keeps them all and draws those with the lowest ids.
    fn hold_limited(&mut self, code: &'static str, what: &str, limit: usize, id: u32) {
        let live = self.limited.entry(code).or_default();
        live.insert(id);
        let count = live.len();
        if count > limit {
            self.warnings.warn(code, || {
                format!("{count} {what} are set and {limit} draw: the ones with the lowest ids")
            });
        }
    }

    fn release_limited(&mut self, code: &'static str, id: u32) {
        if let Some(live) = self.limited.get_mut(code) {
            live.remove(&id);
        }
    }

    /// The backdrop links this call set or cleared, applied, then every
    /// link resolved into its session's current frame: a `SetBackdrop` for
    /// each whose descriptor changed (a new link, or its session's origin
    /// moved) and a removal for each that went. A link whose session ended
    /// is dropped.
    pub(crate) fn backdrop_operations(&mut self, call: &RuntimeCameraViewCall) -> Vec<RenderDiff> {
        for (camera, link) in &call.backdrops {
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
                operations.push(RenderDiff::SetBackdrop {
                    camera: camera_id(*camera),
                    backdrop: Some(*backdrop),
                });
            }
        }
        for camera in self.backdrop_emitted.keys() {
            if !desired.contains_key(camera) {
                operations.push(RenderDiff::SetBackdrop {
                    camera: camera_id(*camera),
                    backdrop: None,
                });
            }
        }
        self.backdrop_emitted = desired;
        operations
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
        // The call owns the state until it finishes; nothing is copied.
        self.staged = Some(RuntimeCameraViewCall {
            state: std::mem::take(&mut self.state),
            composition_changed: false,
            background: None,
            fog: None,
            tone_mapping: None,
            bloom: None,
            auto_exposure: None,
            color_grading: None,
            atmosphere: None,
            sun_shafts: None,
            moons: Vec::new(),
            stars: None,
            wind: None,
            clouds: None,
            wetness: None,
            snow: None,
            backdrops: Vec::new(),
            volumetric_fog: None,
            cloud_regions: Vec::new(),
            fog_volumes: Vec::new(),
            fog_regions: Vec::new(),
            fog_stirrers: Vec::new(),
            precipitation: None,
            image_effect: None,
            unresolved_effect_shader: None,
            decals: Vec::new(),
            decal_atlas: None,
            indirect_light: None,
            sky_light: None,
        });
    }

    pub(crate) fn take_staged_call(
        &mut self,
    ) -> Result<RuntimeCameraViewCall, CsharpEngineServicesError> {
        self.staged.take().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_CAMERA_VIEW_CALL",
                "camera/view service was called outside a product call",
            )
        })
    }

    pub(crate) fn commit(&mut self, staged: RuntimeCameraViewCall) {
        self.state = staged.state;
    }

    /// Clears the sky, star field, decal atlas and image effect, the camera
    /// view's uses of renderer resources, so product shutdown can release
    /// them in any order.
    pub(crate) fn retire_textures(&mut self) -> Result<(), CsharpEngineServicesError> {
        self.clear_sky()?;
        let staged = self.staged_mut()?;
        staged.stars = Some(None);
        staged.state.stars = None;
        for slot in 0..render_model::MOON_SLOTS {
            if staged.state.moons[slot].take().is_some() {
                StagedMoon::stage(&mut staged.moons, StagedMoon::off(slot as u32));
            }
        }
        staged.decal_atlas = Some(None);
        staged.state.decal_atlas = None;
        if staged.state.image_effect.take().is_some() {
            staged.image_effect = Some(None);
        }
        Ok(())
    }

    /// A live camera as the call leaves it, as realizers are given it.
    pub(crate) fn renderer_camera(&self, camera: u64) -> Option<RendererCompositionCamera> {
        let state = self
            .staged
            .as_ref()
            .map(|staged| &staged.state)
            .unwrap_or(&self.state);
        let entry = state.cameras.get(&camera)?;
        Some(composition_camera(String::new(), entry))
    }

    /// Whether the sky, a moon, the star field, a decal atlas or the image
    /// effect, as staged in this call or retained, names `resource`, so its
    /// release warns and republishes what named it.
    pub(crate) fn uses_sky_texture(&self, resource: u64) -> bool {
        let state = self
            .staged
            .as_ref()
            .map(|staged| &staged.state)
            .unwrap_or(&self.state);
        let stars = state
            .stars
            .is_some_and(|stars| stars.catalogue.value == resource || stars.band.value == resource);
        let moons = state
            .moons
            .iter()
            .flatten()
            .any(|moon| moon.texture.value == resource);
        let names = |texture: u64| texture == resource;
        let decals = state
            .decal_atlas
            .iter()
            .chain(
                state
                    .decals
                    .values()
                    .filter_map(|placed| placed.atlas.as_ref()),
            )
            .any(|atlas| decal_atlas_names(atlas, names));
        let effect = state.image_effect.is_some_and(|effect| {
            [effect.shader, effect.texture_a, effect.texture_b]
                .iter()
                .any(|used| used.value == resource)
        });
        stars
            || moons
            || decals
            || effect
            || match state.background {
                CameraBackground::Sky(id) => id == resource,
                CameraBackground::Blend { first, second, .. } => {
                    first == resource || second == resource
                }
                _ => false,
            }
    }

    /// The committed camera composition, without entering a product
    /// callback. Sky is retained by the presentation world alongside
    /// graphics resources.
    pub(crate) fn snapshot_composition(&self) -> RendererViewComposition {
        self.state.composition.renderer()
    }

    fn staged_mut(&mut self) -> Result<&mut RuntimeCameraViewCall, CsharpEngineServicesError> {
        self.staged.as_mut().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_CAMERA_VIEW_CALL",
                "camera/view service was called outside a product call",
            )
        })
    }

    // Each change below checks everything that can refuse it before it
    // changes anything, so a refused change leaves the call's cameras,
    // targets and composition as they were.

    fn create(
        &mut self,
        descriptor: NativeCameraDescriptor,
    ) -> Result<NativeCameraHandle, CsharpEngineServicesError> {
        let perceived = validate_descriptor(&descriptor)?;
        let staged = self.staged_mut()?;
        let handle = staged.state.next_camera;
        staged.state.next_camera = handle + 1;
        staged.state.cameras.insert(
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
        let staged = self.staged_mut()?;
        let camera = staged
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
        staged.state.patch_camera(request.camera.value);
        staged.composition_changed = true;
        self.warn_perceived(perceived);
        Ok(())
    }

    fn update_sample(
        &mut self,
        request: NativeCameraSampleRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let mut perceived = validate_descriptor(&request.descriptor)?;
        let motion = sample_motion(request, &mut perceived)?;
        let staged = self.staged_mut()?;
        let camera = staged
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
        staged.state.patch_camera(request.camera.value);
        staged.composition_changed = true;
        self.warn_perceived(perceived);
        Ok(())
    }

    fn replace(
        &mut self,
        request: NativeCameraReplaceRequest,
    ) -> Result<NativeCameraHandle, CsharpEngineServicesError> {
        let perceived = validate_descriptor(&request.replacement)?;
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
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
        staged.composition_changed = true;
        self.warn_perceived(perceived);
        Ok(NativeCameraHandle { value: replacement })
    }

    fn create_target(
        &mut self,
        descriptor: NativeCameraTargetDescriptor,
    ) -> Result<NativeCameraTargetHandle, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let handle = staged.state.next_target;
        let next_target = handle + 1;
        let target = CameraTargetState {
            descriptor,
            revision: 1,
        };
        // No view names the new target yet, so it takes none of the budget.
        composition_target(handle, target)
            .validate()
            .map_err(target_descriptor_error)?;
        staged.state.next_target = next_target;
        // Nor does any view name the new target.
        staged.state.targets.insert(handle, target);
        Ok(NativeCameraTargetHandle { value: handle })
    }

    fn update_target(
        &mut self,
        request: NativeCameraTargetUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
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
        staged.composition_changed = true;
        if let Some(error) = over_budget {
            self.warnings
                .warn("CSHARP_CAMERA_COMPOSITION", || composition_warning(error));
        }
        Ok(())
    }

    fn replace_target(
        &mut self,
        request: NativeCameraTargetReplaceRequest,
    ) -> Result<NativeCameraTargetHandle, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        if !state.targets.contains_key(&request.target.value) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_CAMERA_TARGET_HANDLE",
                "target handle is not live",
            ));
        }
        let handle = state.next_target;
        let next_target = handle + 1;
        let target = CameraTargetState {
            descriptor: request.replacement,
            revision: 1,
        };
        let rendered = composition_target(handle, target);
        rendered.validate().map_err(target_descriptor_error)?;
        // The replacement takes the old target's place in every view.
        let over_budget = state
            .composition
            .over_target_budget(request.target.value, &rendered);
        state.next_target = next_target;
        state.targets.remove(&request.target.value);
        state.targets.insert(handle, target);
        let replacement = NativeCameraTargetHandle { value: handle };
        for view in &mut state.views {
            if view.target.value == request.target.value {
                view.target = NativeCameraTargetReference { value: handle };
            }
        }
        for presentation in &mut state.presentations {
            if presentation.source_target == request.target {
                presentation.source_target = replacement;
            }
        }
        state.rebuild_composition();
        staged.composition_changed = true;
        if let Some(error) = over_budget {
            self.warnings
                .warn("CSHARP_CAMERA_COMPOSITION", || composition_warning(error));
        }
        Ok(replacement)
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
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        state.targets.remove(&target.value);
        state.views.retain(|view| view.target.value != target.value);
        state
            .presentations
            .retain(|presentation| presentation.source_target != target);
        state.rebuild_composition();
        staged.composition_changed = true;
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
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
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
        staged.composition_changed = true;
        if let Some(error) = perceived {
            self.warnings
                .warn("CSHARP_CAMERA_COMPOSITION", || composition_warning(error));
        }
        Ok(())
    }

    fn destroy(&mut self, camera: NativeCameraHandle) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        // Replacement turns the prior owner into a tombstone. Its generated
        // IDisposable must remain safe to release in normal owner-first or
        // replacement-first teardown order.
        state.cameras.remove(&camera.value);
        state.views.retain(|view| view.camera != camera);
        if state.active_camera == Some(camera.value) {
            state.active_camera = None;
        }
        state.rebuild_composition();
        staged.composition_changed = true;
        Ok(())
    }

    fn set_active(&mut self, camera: NativeCameraHandle) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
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
        staged.composition_changed = true;
        Ok(())
    }

    fn clear_active(&mut self) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state = &mut staged.state;
        state.views.clear();
        state.presentations.clear();
        state.active_camera = None;
        state.composition = RetainedComposition::default();
        staged.composition_changed = true;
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
        let staged = self.staged_mut()?;
        staged.state.background = CameraBackground::Sky(texture.value);
        staged.background = Some(staged.state.background);
        Ok(())
    }

    fn clear_sky(&mut self) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        staged.state.background = CameraBackground::Default;
        staged.background = Some(staged.state.background);
        Ok(())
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
        let staged = self.staged_mut()?;
        staged.state.background = CameraBackground::Color(color);
        staged.background = Some(staged.state.background);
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
        self.staged_mut()?.fog = Some(fog);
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
        let staged = self.staged_mut()?;
        let entry = staged.state.cameras.get_mut(&camera.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_CAMERA_HANDLE", "camera handle is not live")
        })?;
        entry.viewport_anchor = (!anchor.is_empty()).then(|| anchor.to_owned());
        staged.state.rebuild_composition();
        staged.composition_changed = true;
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
        self.staged_mut()?.tone_mapping = Some(ToneMappingDescriptor {
            operator: match request.operator {
                NativeToneMappingOperator::None => ToneMappingOperator::None,
                NativeToneMappingOperator::Neutral => ToneMappingOperator::Neutral,
                NativeToneMappingOperator::AcesFilmic => ToneMappingOperator::AcesFilmic,
                NativeToneMappingOperator::Rolloff => ToneMappingOperator::Rolloff,
            },
            exposure: request.exposure,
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
        self.staged_mut()?.bloom = Some((request.intensity > 0.0).then_some(bloom));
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
        self.staged_mut()?.auto_exposure = Some(request.enabled.then_some(auto_exposure));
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
        self.staged_mut()?.color_grading = Some(graded.then_some(grading));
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
        self.staged_mut()?.atmosphere = Some(set.then_some(atmosphere));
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
        self.staged_mut()?.sun_shafts = Some((request.intensity > 0.0).then_some(shafts));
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
            let staged = self.staged_mut()?;
            staged.state.moons[slot] = None;
            StagedMoon::stage(&mut staged.moons, StagedMoon::off(request.slot));
            return Ok(());
        }
        let perceived = environment_checked("CSHARP_MOON", moon.check())?;
        let staged = self.staged_mut()?;
        staged.state.moons[slot] = Some(request);
        StagedMoon::stage(
            &mut staged.moons,
            StagedMoon {
                slot: request.slot,
                moon: Some(moon),
                texture: request.texture,
            },
        );
        self.warn_drawn("CSHARP_MOON", perceived);
        Ok(())
    }

    fn set_stars(&mut self, request: NativeStarsRequest) -> Result<(), CsharpEngineServicesError> {
        // Catalogue 0 (the default request) takes the field away.
        if request.catalogue.value == 0 {
            let staged = self.staged_mut()?;
            staged.stars = Some(None);
            staged.state.stars = None;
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
        let staged = self.staged_mut()?;
        staged.stars = Some(Some(request));
        staged.state.stars = Some(request);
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
        self.staged_mut()?.wind = Some((request.strength > 0.0).then_some(wind));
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
        };
        let perceived = environment_checked("CSHARP_CLOUDS", clouds.check())?;
        // Coverage 0 draws no layer, but its altitude, scale, drift, kind and
        // twilight still shape the cloud regions under it.
        self.staged_mut()?.clouds = Some(Some(clouds));
        self.warn_drawn("CSHARP_CLOUDS", perceived);
        Ok(())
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
        let staged = self.staged_mut()?;
        staged.state.wetness = wetness;
        staged.wetness = Some(wetness);
        Ok(())
    }

    /// The wetness in force as this call leaves it.
    fn read_wetness(&self) -> NativeWetnessReadout {
        let state = self
            .staged
            .as_ref()
            .map(|staged| &staged.state)
            .unwrap_or(&self.state);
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
        let staged = self.staged_mut()?;
        staged.state.snow = snow;
        staged.snow = Some(snow);
        self.warn_drawn("CSHARP_SNOW", snow.and(perceived));
        Ok(())
    }

    /// The snow in force as this call leaves it.
    fn read_snow(&self) -> NativeSnowReadout {
        let state = self
            .staged
            .as_ref()
            .map(|staged| &staged.state)
            .unwrap_or(&self.state);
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
        let staged = self.staged_mut()?;
        if camera != 0 && !staged.state.cameras.contains_key(&camera) {
            return Err(refused("the backdrop names a camera that does not live"));
        }
        staged.backdrops.push((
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
        self.staged_mut()?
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
        };
        let perceived = environment_checked("CSHARP_CLOUD_REGION", region.check())?;
        self.staged_mut()?
            .cloud_regions
            .push((request.id, Some(region)));
        self.hold_limited(
            "CSHARP_CLOUD_REGION_LIMIT",
            "cloud regions",
            render_model::CloudRegionDescriptor::MAX_REGIONS,
            request.id,
        );
        self.warn_drawn("CSHARP_CLOUD_REGION", perceived);
        Ok(())
    }

    fn remove_cloud_region(
        &mut self,
        request: NativeCloudRegionRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.staged_mut()?.cloud_regions.push((request.id, None));
        self.release_limited("CSHARP_CLOUD_REGION_LIMIT", request.id);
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
        self.staged_mut()?.volumetric_fog = Some(fog);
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
        self.staged_mut()?
            .fog_volumes
            .push((request.id, Some(volume)));
        self.hold_limited(
            "CSHARP_FOG_VOLUME_LIMIT",
            "fog volumes",
            render_model::FogVolumeDescriptor::MAX_VOLUMES,
            request.id,
        );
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
        let staged = self.staged_mut()?;
        if !staged.state.decals.contains_key(&request.id)
            && staged.state.decals.len() >= render_model::DecalDescriptor::MAX_DECALS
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
        staged.state.decals.insert(
            request.id,
            PlacedDecal {
                end: 0.0,
                emissive: emission != [0.0; 3],
                atlas,
                decal: decal.clone(),
            },
        );
        staged.decals.push((
            request.id,
            Some(PendingDecal {
                decal,
                atlas,
                life: f64::from(request.life_seconds),
                fade: f64::from(request.fade_seconds),
            }),
        ));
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
        let staged = self.staged_mut()?;
        if staged.state.decals.remove(&request.id).is_some() {
            staged.decals.push((request.id, None));
        }
        Ok(())
    }

    fn set_decal_atlas(
        &mut self,
        request: NativeDecalAtlasRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let atlas = (request.color.value != 0).then_some(request);
        let staged = self.staged_mut()?;
        staged.decal_atlas = Some(atlas);
        staged.state.decal_atlas = atlas;
        Ok(())
    }

    /// The decals placed as this call leaves them.
    fn read_decals(&self) -> NativeDecalReadout {
        let state = self
            .staged
            .as_ref()
            .map(|staged| &staged.state)
            .unwrap_or(&self.state);
        NativeDecalReadout {
            decals: state.decals.len() as u32,
            budget: render_model::DecalDescriptor::MAX_DECALS as u32,
            emissive: state
                .decals
                .values()
                .filter(|placed| placed.emissive)
                .count() as u32,
        }
    }

    fn remove_fog_volume(
        &mut self,
        request: NativeFogVolumeRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.staged_mut()?.fog_volumes.push((request.id, None));
        self.release_limited("CSHARP_FOG_VOLUME_LIMIT", request.id);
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
        self.staged_mut()?
            .fog_regions
            .push((request.id, Some(region)));
        self.hold_limited(
            "CSHARP_FOG_REGION_LIMIT",
            "fog regions",
            render_model::FogRegionDescriptor::MAX_REGIONS,
            request.id,
        );
        self.warn_drawn("CSHARP_FOG_REGION", perceived);
        Ok(())
    }

    fn remove_fog_region(
        &mut self,
        request: NativeFogRegionRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.staged_mut()?.fog_regions.push((request.id, None));
        self.release_limited("CSHARP_FOG_REGION_LIMIT", request.id);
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
        };
        environment_checked("CSHARP_FOG_STIRRER", stirrer.check())?;
        self.staged_mut()?
            .fog_stirrers
            .push((request.id, Some(stirrer)));
        self.hold_limited(
            "CSHARP_FOG_STIRRER_LIMIT",
            "fog stirrers",
            render_model::FogStirrerDescriptor::MAX_STIRRERS,
            request.id,
        );
        Ok(())
    }

    fn remove_fog_stirrer(
        &mut self,
        request: NativeFogStirrerRemoval,
    ) -> Result<(), CsharpEngineServicesError> {
        self.staged_mut()?.fog_stirrers.push((request.id, None));
        self.release_limited("CSHARP_FOG_STIRRER_LIMIT", request.id);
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
        let effect = (request.shader.value != 0).then_some(request);
        // The retained description keeps an effect's parameters.
        if effect.is_some() && !finite {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_IMAGE_EFFECT",
                "image effect parameters must be finite",
            ));
        }
        let staged = self.staged_mut()?;
        staged.image_effect = Some(effect);
        staged.state.image_effect = effect;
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
        self.staged_mut()?.precipitation = Some(precipitation);
        self.warn_drawn("CSHARP_PRECIPITATION", precipitation.and(perceived));
        Ok(())
    }

    fn set_indirect_light(
        &mut self,
        request: NativeIndirectLightRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let descriptor = IndirectLightDescriptor {
            center: [request.center.x, request.center.y, request.center.z],
            extent: [request.extent.x, request.extent.y, request.extent.z],
            spacing: request.spacing,
            bounces: request.bounces,
            ambient: match request.ambient {
                NativeIndirectAmbient::Sky => IndirectAmbient::Sky,
                NativeIndirectAmbient::Floor => IndirectAmbient::Floor,
            },
        };
        let off = descriptor.extent.iter().all(|value| *value == 0.0);
        let perceived = if off {
            None
        } else {
            environment_checked("CSHARP_INDIRECT_LIGHT", descriptor.check())?
        };
        self.staged_mut()?.indirect_light = Some((!off).then_some(descriptor));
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
        self.staged_mut()?.sky_light = Some((request.intensity > 0.0).then_some(sky_light));
        Ok(())
    }
}

impl CameraState {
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

/// The call's background, fog, tone mapping, bloom, auto exposure, colour
/// grading, atmosphere, sun shaft and sky light selections as one frame, or
/// None when the call selected none of them.
/// A placed decal: the presentation seconds it is gone at (0: it stays; a
/// decal placed this call has 0 until it is published, `decal_operations`),
/// and whether it emits light (`ReadDecals`); its own atlas, whose textures
/// may not be released while it samples them, and the decal as last
/// published, so a release republishes it unchanged but for the texture.
#[derive(Debug, Clone)]
pub(crate) struct PlacedDecal {
    end: f64,
    emissive: bool,
    atlas: Option<NativeDecalAtlasRequest>,
    decal: render_model::DecalDescriptor,
}

/// A decal as the product placed it: its fade is stamped on the
/// presentation timeline when the call is published, and its own atlas
/// resolved to the textures it names.
#[derive(Debug, Clone)]
pub(crate) struct PendingDecal {
    decal: render_model::DecalDescriptor,
    atlas: Option<NativeDecalAtlasRequest>,
    life: f64,
    fade: f64,
}

/// Whether a decal atlas names a texture `names` picks.
fn decal_atlas_names(atlas: &NativeDecalAtlasRequest, names: impl Fn(u64) -> bool) -> bool {
    [atlas.color, atlas.normals, atlas.emission]
        .iter()
        .any(|texture| names(texture.value))
}

/// The shortest fade, presentation seconds: a decal with a life and no fade
/// goes at once, not by a division by zero.
const DECAL_SHORTEST_FADE: f64 = 1e-3;

/// The decals this call placed and removed, stamped at presentation second
/// `now` (the call's published time): a decal with a life shows until `now`
/// plus it, then fades out. Then every decal whose fade has ended by `now`
/// is removed. A decal's own atlas names its textures by id, each defined
/// through the projector as the camera's atlas's are.
pub(crate) fn decal_operations(
    call: &mut RuntimeCameraViewCall,
    appearance: &mut RuntimeAppearanceCall,
    now: f64,
) -> Result<Vec<RenderDiff>, CsharpEngineServicesError> {
    let mut operations = Vec::new();
    // Each atlas resolves once a call, however many decals name it.
    let mut resolved: Vec<(
        NativeDecalAtlasRequest,
        Option<render_model::DecalAtlasDescriptor>,
    )> = Vec::new();
    for (id, change) in std::mem::take(&mut call.decals) {
        match change {
            Some(PendingDecal {
                mut decal,
                atlas,
                life,
                fade,
            }) => {
                if life > 0.0 {
                    decal.fade_start = now + life;
                    decal.fade_end = decal.fade_start + fade.max(DECAL_SHORTEST_FADE);
                }
                // A decal placed and removed in the call is not published.
                let Some(placed) = call.state.decals.get_mut(&id) else {
                    continue;
                };
                decal.atlas = match atlas {
                    Some(request) => {
                        let same = |known: &NativeDecalAtlasRequest| {
                            [known.color, known.normals, known.emission]
                                .map(|texture| texture.value)
                                == [request.color, request.normals, request.emission]
                                    .map(|texture| texture.value)
                        };
                        match resolved.iter().find(|(known, _)| same(known)) {
                            Some((_, atlas)) => atlas.clone(),
                            // The decal keeps its own atlas when a texture
                            // in it is released, drawing without it rather
                            // than the camera's.
                            None => {
                                let (textures, atlas) = appearance.decal_atlas(request)?;
                                for texture in textures {
                                    appearance.define_view_texture(texture, &mut operations);
                                }
                                resolved.push((request, Some(atlas.clone())));
                                Some(atlas)
                            }
                        }
                    }
                    None => None,
                };
                placed.end = decal.fade_end;
                placed.decal = decal.clone();
                operations.push(RenderDiff::SetDecal { id, decal });
            }
            None => operations.push(RenderDiff::RemoveDecal { id }),
        }
    }
    let gone: Vec<u64> = call
        .state
        .decals
        .iter()
        .filter(|(_, placed)| placed.end > 0.0 && placed.end <= now)
        .map(|(id, _)| *id)
        .collect();
    for id in gone {
        call.state.decals.remove(&id);
        operations.push(RenderDiff::RemoveDecal { id });
    }
    Ok(operations)
}

/// The camera view's environment as the call changed it. Each texture and
/// shader it names is defined through the projector, so it is released with
/// its resource.
pub(crate) fn environment_frame(
    call: &mut RuntimeCameraViewCall,
    appearance: &mut RuntimeAppearanceCall,
    renderer_settings: Option<render_model::RendererSettingsDescriptor>,
) -> Result<Option<RenderFrameDiff>, CsharpEngineServicesError> {
    let mut operations = Vec::with_capacity(4);
    if let Some(settings) = renderer_settings {
        operations.push(RenderDiff::SetRendererSettings { settings });
    }
    if let Some(fog) = call.fog {
        operations.push(RenderDiff::SetFog { fog });
    }
    if let Some(tone_mapping) = call.tone_mapping {
        operations.push(RenderDiff::SetToneMapping { tone_mapping });
    }
    if let Some(bloom) = call.bloom {
        operations.push(RenderDiff::SetBloom { bloom });
    }
    if let Some(auto_exposure) = call.auto_exposure {
        operations.push(RenderDiff::SetAutoExposure { auto_exposure });
    }
    if let Some(color_grading) = call.color_grading {
        operations.push(RenderDiff::SetColorGrading { color_grading });
    }
    if let Some(atmosphere) = call.atmosphere {
        operations.push(RenderDiff::SetAtmosphere { atmosphere });
    }
    if let Some(sun_shafts) = call.sun_shafts {
        operations.push(RenderDiff::SetSunShafts { sun_shafts });
    }
    for staged in &call.moons {
        let mut moon = staged.moon.clone();
        if let (Some(moon), Some(texture)) = (&mut moon, appearance.moon_texture(staged.texture)?) {
            moon.texture = Some(texture.id.clone());
            appearance.define_view_texture(texture, &mut operations);
        }
        operations.push(RenderDiff::SetMoon {
            slot: staged.slot,
            moon,
        });
    }
    if let Some(request) = call.stars {
        let stars = match request {
            Some(request) => match appearance.star_field(request)? {
                Some((band, stars)) => {
                    if let Some(texture) = band {
                        appearance.define_view_texture(texture, &mut operations);
                    }
                    Some(stars)
                }
                None => None,
            },
            None => None,
        };
        operations.push(RenderDiff::SetStars { stars });
    }
    if let Some(wind) = call.wind {
        operations.push(RenderDiff::SetWind { wind });
    }
    if let Some(clouds) = call.clouds {
        operations.push(RenderDiff::SetClouds { clouds });
    }
    if let Some(wetness) = call.wetness {
        operations.push(RenderDiff::SetWetness { wetness });
    }
    if let Some(snow) = call.snow {
        operations.push(RenderDiff::SetSnow { snow });
    }
    for (id, region) in &call.cloud_regions {
        operations.push(match region {
            Some(region) => RenderDiff::SetCloudRegion {
                id: *id,
                region: *region,
            },
            None => RenderDiff::RemoveCloudRegion { id: *id },
        });
    }
    if let Some(fog) = call.volumetric_fog {
        operations.push(RenderDiff::SetVolumetricFog { fog });
    }
    for (id, volume) in &call.fog_volumes {
        operations.push(match volume {
            Some(volume) => RenderDiff::SetFogVolume {
                id: *id,
                volume: *volume,
            },
            None => RenderDiff::RemoveFogVolume { id: *id },
        });
    }
    for (id, region) in &call.fog_regions {
        operations.push(match region {
            Some(region) => RenderDiff::SetFogRegion {
                id: *id,
                region: *region,
            },
            None => RenderDiff::RemoveFogRegion { id: *id },
        });
    }
    for (id, stirrer) in &call.fog_stirrers {
        operations.push(match stirrer {
            Some(stirrer) => RenderDiff::SetFogStirrer {
                id: *id,
                stirrer: *stirrer,
            },
            None => RenderDiff::RemoveFogStirrer { id: *id },
        });
    }
    if let Some(request) = call.decal_atlas {
        let atlas = match request {
            // Without its colour texture the camera's atlas goes, as it
            // always did.
            Some(request) => {
                let (textures, atlas) = appearance.decal_atlas(request)?;
                if atlas.color.is_some() {
                    for texture in textures {
                        appearance.define_view_texture(texture, &mut operations);
                    }
                }
                atlas.color.is_some().then_some(atlas)
            }
            None => None,
        };
        operations.push(RenderDiff::SetDecalAtlas { atlas });
    }
    if let Some(precipitation) = call.precipitation {
        operations.push(RenderDiff::SetPrecipitation { precipitation });
    }
    if let Some(request) = call.image_effect {
        let effect = match request {
            Some(request) => match appearance.image_effect(request)? {
                Some((shader, textures, effect)) => {
                    appearance.define_view_shader(shader, &mut operations);
                    for texture in textures {
                        appearance.define_view_texture(texture, &mut operations);
                    }
                    Some(effect)
                }
                // No shader the product holds: the effect is off, and no
                // later republish names the handle.
                None => {
                    call.state.image_effect = None;
                    call.unresolved_effect_shader = Some(request.shader.value);
                    None
                }
            },
            None => None,
        };
        operations.push(RenderDiff::SetImageEffect { effect });
    }
    if let Some(indirect_light) = call.indirect_light {
        operations.push(RenderDiff::SetIndirectLight { indirect_light });
    }
    if let Some(sky_light) = call.sky_light {
        operations.push(RenderDiff::SetSkyLight { sky_light });
    }
    if let Some(change) = call.background {
        background_operations(change, appearance, &mut operations)?;
    }
    if operations.is_empty() {
        return Ok(None);
    }
    Ok(Some(RenderFrameDiff::from_ops(operations)))
}

fn background_operations(
    change: CameraBackground,
    appearance: &mut RuntimeAppearanceCall,
    operations: &mut Vec<RenderDiff>,
) -> Result<(), CsharpEngineServicesError> {
    // A panorama released under the sky resolves to none: a blend shows
    // the one left, and with neither the default sky draws.
    let panorama = |texture: render_model::TextureDescriptor,
                    appearance: &mut RuntimeAppearanceCall,
                    operations: &mut Vec<RenderDiff>| {
        let identity = texture.id.clone();
        appearance.define_view_texture(texture, operations);
        identity
    };
    match change {
        CameraBackground::Sky(handle) => {
            let background =
                appearance
                    .texture_descriptor(handle)?
                    .map(|texture| SkyBackgroundDescriptor {
                        texture: panorama(texture, appearance, operations),
                        blend: None,
                    });
            operations.push(RenderDiff::SetSkyBackground { background });
        }
        CameraBackground::Blend {
            first,
            second,
            amount,
        } => {
            let first = appearance.texture_descriptor(first)?;
            let second = appearance.texture_descriptor(second)?;
            let background = match (first, second) {
                (Some(first), Some(second)) => Some(SkyBackgroundDescriptor {
                    texture: panorama(first, appearance, operations),
                    blend: Some(render_model::SkyBackgroundBlend {
                        texture: panorama(second, appearance, operations),
                        amount,
                    }),
                }),
                (Some(left), None) | (None, Some(left)) => Some(SkyBackgroundDescriptor {
                    texture: panorama(left, appearance, operations),
                    blend: None,
                }),
                (None, None) => None,
            };
            operations.push(RenderDiff::SetSkyBackground { background });
        }
        CameraBackground::Color(color) => operations.push(RenderDiff::SetBackgroundColor { color }),
        CameraBackground::Default => {
            operations.push(RenderDiff::SetSkyBackground { background: None })
        }
    }
    Ok(())
}

pub(crate) unsafe extern "C" fn create_camera(
    context: *mut c_void,
    request: *const NativeCameraDescriptor,
    result: *mut NativeCameraHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.create(unsafe { *request }) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn update_camera(
    context: *mut c_void,
    request: *const NativeCameraUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.update(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn update_camera_sample(
    context: *mut c_void,
    request: *const NativeCameraSampleRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.update_sample(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn replace_camera(
    context: *mut c_void,
    request: *const NativeCameraReplaceRequest,
    result: *mut NativeCameraHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.replace(unsafe { *request }) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn destroy_camera(
    context: *mut c_void,
    camera: NativeCameraHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.destroy(camera) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn create_camera_target(
    context: *mut c_void,
    request: *const NativeCameraTargetDescriptor,
    result: *mut NativeCameraTargetHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.create_target(unsafe { *request }) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn update_camera_target(
    context: *mut c_void,
    request: *const NativeCameraTargetUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.update_target(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn replace_camera_target(
    context: *mut c_void,
    request: *const NativeCameraTargetReplaceRequest,
    result: *mut NativeCameraTargetHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.replace_target(unsafe { *request }) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn destroy_camera_target(
    context: *mut c_void,
    target: NativeCameraTargetHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.destroy_target(target) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_camera_composition(
    context: *mut c_void,
    request: *const NativeCameraCompositionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match unsafe { bridge.set_composition(&*request) } {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_active_camera(
    context: *mut c_void,
    camera: NativeCameraHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_active(camera) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn clear_active_camera(
    context: *mut c_void,
    request: *const NativeClearActiveCameraRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.clear_active() {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_sky_background(
    context: *mut c_void,
    texture: NativeRenderResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_sky(texture) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn clear_sky_background(
    context: *mut c_void,
    request: *const NativeClearSkyBackgroundRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.clear_sky() {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_background_color(
    context: *mut c_void,
    request: *const NativeSetBackgroundColorRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_background_color(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_fog(
    context: *mut c_void,
    request: *const NativeFogRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_fog(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn read_surface(
    context: *mut c_void,
    output: *mut NativeCameraSurfaceReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &*context.cast::<RuntimeCameraViewBridge>() };
    unsafe { *output = bridge.surface };
    ABI_OK
}

pub(crate) unsafe extern "C" fn read_viewport_anchor(
    context: *mut c_void,
    request: *const NativeCameraViewportAnchorReadRequest,
    output: *mut NativeCameraViewportAnchorReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    let request = unsafe { *request };
    match unsafe {
        crate::composition::borrowed_utf8(request.anchor.bytes, request.anchor.len, "anchor")
    } {
        Ok(anchor) => {
            unsafe { *output = bridge.viewport_anchor(anchor) };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_viewport_anchor(
    context: *mut c_void,
    request: *const NativeCameraViewportAnchorRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    let request = unsafe { *request };
    let result = unsafe {
        crate::composition::borrowed_utf8(request.anchor.bytes, request.anchor.len, "anchor")
    }
    .and_then(|anchor| bridge.set_viewport_anchor(request.camera, anchor));
    match result {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_tone_mapping(
    context: *mut c_void,
    request: *const NativeToneMappingRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_tone_mapping(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_bloom(
    context: *mut c_void,
    request: *const NativeBloomRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_bloom(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_auto_exposure(
    context: *mut c_void,
    request: *const NativeAutoExposureRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_auto_exposure(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_sky_light(
    context: *mut c_void,
    request: *const NativeSkyLightRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_sky_light(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_sun_shafts(
    context: *mut c_void,
    request: *const NativeSunShaftsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_sun_shafts(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_moon(
    context: *mut c_void,
    request: *const NativeMoonRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_moon(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_stars(
    context: *mut c_void,
    request: *const NativeStarsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_stars(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_wind(
    context: *mut c_void,
    request: *const NativeWindRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_wind(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_image_effect(
    context: *mut c_void,
    request: *const NativeImageEffectRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_image_effect(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_precipitation(
    context: *mut c_void,
    request: *const NativePrecipitationRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_precipitation(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_wetness(
    context: *mut c_void,
    request: *const NativeWetnessRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_wetness(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn read_wetness(
    context: *mut c_void,
    output: *mut NativeWetnessReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &*context.cast::<RuntimeCameraViewBridge>() };
    unsafe { *output = bridge.read_wetness() };
    ABI_OK
}

pub(crate) unsafe extern "C" fn set_snow(
    context: *mut c_void,
    request: *const NativeSnowRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_snow(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn read_snow(
    context: *mut c_void,
    output: *mut NativeSnowReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &*context.cast::<RuntimeCameraViewBridge>() };
    unsafe { *output = bridge.read_snow() };
    ABI_OK
}

pub(crate) unsafe extern "C" fn set_backdrop(
    context: *mut c_void,
    request: *const NativeBackdropRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_backdrop(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn clear_backdrop(
    context: *mut c_void,
    request: *const NativeClearBackdropRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.clear_backdrop(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_cloud_region(
    context: *mut c_void,
    request: *const NativeCloudRegionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_cloud_region(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn remove_cloud_region(
    context: *mut c_void,
    request: *const NativeCloudRegionRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.remove_cloud_region(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_volumetric_fog(
    context: *mut c_void,
    request: *const NativeVolumetricFogRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_volumetric_fog(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_decal(
    context: *mut c_void,
    request: *const NativeDecalRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_decal(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn remove_decal(
    context: *mut c_void,
    request: *const NativeDecalRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.remove_decal(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_decal_atlas(
    context: *mut c_void,
    request: *const NativeDecalAtlasRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_decal_atlas(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn read_decals(
    context: *mut c_void,
    output: *mut NativeDecalReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &*context.cast::<RuntimeCameraViewBridge>() };
    unsafe { *output = bridge.read_decals() };
    ABI_OK
}

pub(crate) unsafe extern "C" fn set_fog_volume(
    context: *mut c_void,
    request: *const NativeFogVolumeRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_fog_volume(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn remove_fog_volume(
    context: *mut c_void,
    request: *const NativeFogVolumeRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.remove_fog_volume(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_fog_region(
    context: *mut c_void,
    request: *const NativeFogRegionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_fog_region(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn remove_fog_region(
    context: *mut c_void,
    request: *const NativeFogRegionRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.remove_fog_region(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_fog_stirrer(
    context: *mut c_void,
    request: *const NativeFogStirrerRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_fog_stirrer(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn remove_fog_stirrer(
    context: *mut c_void,
    request: *const NativeFogStirrerRemoval,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.remove_fog_stirrer(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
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
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_clouds(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_indirect_light(
    context: *mut c_void,
    request: *const NativeIndirectLightRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_indirect_light(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_atmosphere(
    context: *mut c_void,
    request: *const NativeAtmosphereRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_atmosphere(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_color_grading(
    context: *mut c_void,
    request: *const NativeColorGradingRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    match bridge.set_color_grading(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

impl RuntimeCameraViewCall {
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
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeCameraViewBridge>() };
    let request = unsafe { *request };
    let result = (|| {
        if request.first.value == 0 || request.second.value == 0 || !request.amount.is_finite() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SKY_BLEND",
                "sky blend requires two live textures and a finite amount",
            ));
        }
        let staged = bridge.staged_mut()?;
        staged.state.background = CameraBackground::Blend {
            first: request.first.value,
            second: request.second.value,
            amount: request.amount.clamp(0.0, 1.0),
        };
        staged.background = Some(staged.state.background);
        Ok(())
    })();
    match result {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let call = bridge.take_staged_call().expect("scene call");
        bridge.commit(call);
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

    fn staged_state(bridge: &RuntimeCameraViewBridge) -> &CameraState {
        &bridge.staged.as_ref().expect("inside a call").state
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
        let staged = |bridge: &RuntimeCameraViewBridge| {
            bridge
                .staged
                .as_ref()
                .expect("inside a call")
                .volumetric_fog
        };
        assert_eq!(staged(&bridge).map(|fog| fog.anisotropy), Some(1.0));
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
        let call = bridge.take_staged_call().expect("inside a call");
        assert_eq!(call.volumetric_fog.map(|fog| fog.anisotropy), Some(-1.0));
        assert_eq!(call.decals.len(), 2);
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
            let mut call = bridge.take_staged_call().expect("sample call");
            let published = call.take_composition().expect("a sample publishes");
            assert_eq!(published, rebuilt(&call.state));
            assert_eq!(published.cameras[0].pose.position[0], f64::from(frame));
            assert_eq!(untouched(&published), unchanged);
            bridge.commit(call);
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
        let mut call = bridge.take_staged_call().expect("target call");
        let published = call.take_composition().expect("a target change publishes");
        assert_eq!(published, rebuilt(&call.state));
        assert_eq!(published.targets[1].width, 640);
        assert_eq!(published.targets[1].revision, 2);
        assert_eq!(published.presentations[1].source_target_revision, 2);
        assert_eq!(published.targets[0], unchanged.1[0]);
        bridge.commit(call);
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
        let mut call = bridge.take_staged_call().expect("destroy call");
        let published = call.take_composition().expect("a removal publishes");
        assert_eq!(published, rebuilt(&call.state));
        assert_eq!(published.cameras.len(), 3);
        assert_eq!(published.views.len(), 3);
        bridge.commit(call);
    }

    #[test]
    fn creating_a_camera_or_target_no_view_names_publishes_no_composition() {
        let mut bridge = RuntimeCameraViewBridge::new();
        bridge.begin_call();
        bridge.create(camera_descriptor(FULL)).expect("camera");
        bridge.create_target(target_descriptor()).expect("target");
        let mut call = bridge.take_staged_call().expect("create call");
        assert_eq!(call.take_composition(), None);
        bridge.commit(call);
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
            let state = staged_state(bridge);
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
        let before = (facts(&bridge), staged_state(&bridge).composition.renderer());
        let unchanged = |bridge: &RuntimeCameraViewBridge, refused: &str| {
            assert_eq!(
                (facts(bridge), staged_state(bridge).composition.renderer()),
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

        let mut call = bridge.take_staged_call().expect("refusals keep the call");
        assert_eq!(
            call.take_composition(),
            Some(before.1.clone()),
            "the call publishes what its accepted sample left"
        );
        bridge.commit(call);
        assert_eq!(bridge.snapshot_composition(), before.1);

        bridge.begin_call();
        bridge
            .update(NativeCameraUpdateRequest {
                camera: cameras[0],
                descriptor: invalid,
            })
            .expect_err("refused");
        let mut call = bridge.take_staged_call().expect("refusal keeps the call");
        assert_eq!(call.take_composition(), None, "a refusal publishes nothing");
        bridge.commit(call);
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
            staged_state(&bridge).cameras[&cameras[1].value]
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
            staged_state(&bridge).composition.renderer().targets[1].width,
            largest.width
        );
        bridge
            .replace_target(NativeCameraTargetReplaceRequest {
                target: targets[2],
                replacement: largest,
            })
            .expect("a replacement over the budget");
        let state = staged_state(&bridge);
        assert!(!state.targets.contains_key(&targets[2].value));
        assert_eq!(
            state
                .targets
                .values()
                .filter(|target| target.descriptor.width == largest.width)
                .count(),
            3,
            "the first, the update and the replacement"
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
        assert_eq!(staged_state(&bridge).views[0].viewport.width, 0.0);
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
        let initial = bridge.take_staged_call().expect("initial camera");
        bridge.commit(initial);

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
        let mut first = bridge.take_staged_call().expect("first sample");
        let first_motion = first.take_composition().unwrap().cameras[0]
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
        bridge.commit(first);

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
        let mut second = bridge.take_staged_call().expect("second sample");
        let second_motion = second.take_composition().unwrap().cameras[0]
            .motion
            .clone()
            .expect("pose metadata");
        assert_eq!(second_motion.sample_id, "2");
        assert_eq!(
            second_motion.interpolation,
            RendererCameraInterpolation::Pose
        );
        assert!(second_motion.cut);
        bridge.commit(second);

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
        let mut immediate = bridge.take_staged_call().expect("immediate composition");
        assert!(immediate.take_composition().unwrap().cameras[0]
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
        assert!(staged_state(&bridge).cameras[&camera.value]
            .motion
            .is_none());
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
        let motion = staged_state(&bridge).cameras[&camera.value]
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
                .staged
                .as_ref()
                .unwrap()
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
        assert_eq!(bridge.staged.as_ref().unwrap().state.views.len(), 1);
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
        assert_eq!(
            bridge.staged.as_ref().unwrap().state.views[0].viewport.x,
            0.25
        );
        assert_eq!(
            staged_state(&bridge).composition.renderer(),
            rebuilt(staged_state(&bridge)),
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
        assert_eq!(
            bridge.staged.as_ref().unwrap().state.views[0].viewport.x,
            0.1
        );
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
        assert_eq!(
            bridge.staged.as_ref().unwrap().state.views[0].camera,
            camera
        );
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
        let mut staged = bridge.take_staged_call().expect("staged composition");
        let composition = staged.take_composition().expect("composition output");
        assert_eq!(composition.cameras.len(), 2);
        assert_eq!(composition.targets.len(), 1);
        assert_eq!(composition.views.len(), 2);
        assert_eq!(composition.presentations.len(), 1);
        assert_eq!(composition.targets[0].revision, 1);
        assert!(serde_json::to_string(&composition)
            .expect("serializable composition")
            .contains("csharp-target-1"));
        bridge.commit(staged);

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
        let mut update = bridge.take_staged_call().expect("updated composition");
        let composition = update.take_composition().unwrap();
        assert_eq!(composition.targets[0].revision, 2);
        assert_eq!(
            composition.views[1].target,
            RendererViewTarget::Offscreen {
                target_id: "csharp-target-1".to_owned(),
                target_revision: 2,
            }
        );
        assert_eq!(composition.presentations[0].source_target_revision, 2);
        bridge.commit(update);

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
        let replacement_target = bridge
            .replace_target(NativeCameraTargetReplaceRequest {
                target,
                replacement: target_descriptor(),
            })
            .expect("target replacement");
        let mut replacement = bridge.take_staged_call().expect("replacement composition");
        let composition = replacement.take_composition().unwrap();
        assert!(composition
            .views
            .iter()
            .any(|view| view.camera_id == format!("csharp-camera-{}", replacement_camera.value)));
        assert_eq!(
            composition.targets[0].id,
            format!("csharp-target-{}", replacement_target.value)
        );
        bridge.commit(replacement);

        bridge.begin_call();
        bridge
            .destroy_target(replacement_target)
            .expect("target destroys dependent composition facts");
        let mut removal = bridge.take_staged_call().expect("target removal");
        let composition = removal.take_composition().unwrap();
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
        };
        bridge.begin_call();
        bridge
            .set_indirect_light(request)
            .expect("a valid volume is staged");
        let call = bridge.take_staged_call().expect("inside a call");
        assert_eq!(
            call.indirect_light,
            Some(Some(IndirectLightDescriptor {
                center: [1.0, 2.0, 3.0],
                extent: [8.0, 4.0, 8.0],
                spacing: 1.0,
                bounces: 2,
                ambient: IndirectAmbient::Floor,
            }))
        );
        bridge.commit(call);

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
        let call = bridge.take_staged_call().expect("inside a call");
        assert_eq!(call.indirect_light, Some(None));
    }
}
