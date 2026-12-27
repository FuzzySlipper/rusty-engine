use crate::*;

/// Opaque Engine-owned camera identity. A product may select, update, replace,
/// and dispose a camera, but never receives a renderer or backend object.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeCameraHandle {
    pub value: u64,
}

/// Opaque Engine-owned offscreen target identity. The renderer owns the GPU
/// target; products only select typed dimensions and sampling facts.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeCameraTargetHandle {
    pub value: u64,
}

/// Copied target reference used by a composition view. Zero names the Engine
/// primary surface; nonzero values refer to one live Engine-owned target.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeCameraTargetReference {
    pub value: u64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeCameraBasisMode {
    Derived = 0,
    Explicit = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeCameraProjectionKind {
    Perspective = 0,
    Orthographic = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeCameraTargetColor {
    Rgba8Srgb = 0,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeCameraTargetDepth {
    Depth24 = 0,
    None = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeCameraTargetSampling {
    Linear = 0,
    Nearest = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCameraPose {
    pub position: NativeVec3,
    pub pitch_degrees: f64,
    pub yaw_degrees: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCameraBasis {
    pub forward: NativeVec3,
    pub right: NativeVec3,
    pub up: NativeVec3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraProjection {
    pub kind: NativeCameraProjectionKind,
    pub fov_y_degrees: f64,
    pub vertical_size: f64,
    pub near: f64,
    pub far: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCameraViewport {
    /// Normalized to the current Engine-owned presentation surface.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One retained offscreen target. Its revision is Engine-owned and changes
/// only when a live target is updated or replaced.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraTargetDescriptor {
    pub width: u32,
    pub height: u32,
    pub color: NativeCameraTargetColor,
    pub depth: NativeCameraTargetDepth,
    pub sampling: NativeCameraTargetSampling,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraTargetUpdateRequest {
    pub target: NativeCameraTargetHandle,
    pub descriptor: NativeCameraTargetDescriptor,
}

/// A target reference of zero selects the Engine primary surface. Nonzero
/// references select retained Engine-owned offscreen targets.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraCompositionView {
    pub camera: NativeCameraHandle,
    pub target: NativeCameraTargetReference,
    pub viewport: NativeCameraViewport,
    pub order: u64,
}

/// Presents one retained offscreen target to the Engine primary surface.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraCompositionPresentation {
    pub source_target: NativeCameraTargetHandle,
    pub destination: NativeCameraViewport,
    pub order: u64,
}

/// Borrowed composition slices are copied before the direct call returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraCompositionRequest {
    pub views: *const NativeCameraCompositionView,
    pub views_len: usize,
    pub presentations: *const NativeCameraCompositionPresentation,
    pub presentations_len: usize,
}

/// Typed product facts for one Engine-owned view. The viewport is normalized,
/// so the Engine host realizes it against current resize observations.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraDescriptor {
    pub pose: NativeCameraPose,
    pub basis_mode: NativeCameraBasisMode,
    pub basis: NativeCameraBasis,
    pub projection: NativeCameraProjection,
    pub viewport: NativeCameraViewport,
    /// The viewmodel layer's vertical field of view in degrees, for a
    /// perspective camera; 0 draws it with the camera's own projection.
    pub viewmodel_fov_y_degrees: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraUpdateRequest {
    pub camera: NativeCameraHandle,
    pub descriptor: NativeCameraDescriptor,
}

/// Selects the opt-in renderer presentation sampling applied to a camera
/// update. `Latest` publishes the descriptor immediately; the interpolation
/// variants retain the supplied product timeline facts for the renderer.
/// The generated safe C# API exposes only these values; raw table consumers
/// must likewise pass one of these declared discriminants.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeCameraInterpolation {
    Latest = 0,
    Position = 1,
    Pose = 2,
}

/// The presentation surface camera viewports are normalized to, as the
/// page showing the product last reported it, in stream and window output
/// alike. `reported` is false until a page reports. `revision` changes with
/// every change, so a product notices a resize by comparing it.
///
/// `watching` is false only in stream output while no page pulls frames: it
/// turns false within 1.25 seconds of the last watching page leaving and true
/// as soon as one asks for a frame. In window output, and with no render
/// output, it is always true. It is not part of `revision`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeCameraSurfaceReadout {
    pub reported: bool,
    pub watching: bool,
    pub css_width: f64,
    pub css_height: f64,
    /// The surface in device pixels: its CSS size times the pixel ratio.
    pub device_width: f64,
    pub device_height: f64,
    pub device_pixel_ratio: f64,
    /// The scale the product UI applies to itself (`ui.setScale`).
    pub ui_scale: f64,
    pub revision: u64,
}

/// Makes a camera's primary views follow the product UI element the UI
/// anchors under `anchor` (`viewport.anchor(name, element)` in the UI
/// context): while the page reports that element's rect, the views draw there
/// instead of at their viewports, on resize and layout change with no product
/// call. An empty `anchor` removes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraViewportAnchorRequest {
    pub camera: NativeCameraHandle,
    pub anchor: crate::NativeUtf8Slice,
}

/// Names the product UI anchor (`viewport.anchor(name, element)`) to read.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraViewportAnchorReadRequest {
    pub anchor: crate::NativeUtf8Slice,
}

/// The rect of the UI element anchored under a name, as the page last
/// reported it: normalized to the presentation surface with a bottom-left
/// origin, like a camera viewport, and clipped to the surface. `reported` is
/// false, and the rect zero, while the page reports no element under the name
/// or one wholly outside the surface. `revision` is the surface revision of
/// the report it comes from ([`NativeCameraSurfaceReadout::revision`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeCameraViewportAnchorReadout {
    pub reported: bool,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub revision: u64,
}

/// One camera descriptor update with an optional renderer sampling contract.
/// The product supplies its admitted timeline and explicit cuts; the Engine
/// owns retained metadata and the opaque sample identity.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraSampleRequest {
    pub camera: NativeCameraHandle,
    pub descriptor: NativeCameraDescriptor,
    pub sample_time_seconds: f64,
    pub delay_seconds: f64,
    pub interpolation: NativeCameraInterpolation,
    pub cut: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCameraReplaceRequest {
    /// This handle becomes a tombstone if replacement succeeds.
    pub camera: NativeCameraHandle,
    pub replacement: NativeCameraDescriptor,
}

/// Explicit empty requests keep the generated direct API uniformly typed.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeClearActiveCameraRequest {
    pub reserved: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeClearSkyBackgroundRequest {
    pub reserved: u32,
}

/// Selects one opaque renderer-owned viewport clear color. Selecting a sky later
/// replaces this color, and clearing the sky returns to the Engine default.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSetBackgroundColorRequest {
    /// Linear RGBA.
    pub color: NativeColor,
}

/// Distance fog mode. `Off` clears the fog.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeFogMode {
    Off = 0,
    /// No fog before `start`, full fog at `end` and beyond (metres).
    Linear = 1,
    /// Visibility `exp(-density × distance)`.
    Exponential = 2,
    /// Visibility `exp(-(density × distance)²)`: clearer near, denser far.
    ExponentialSquared = 3,
}

/// Distance fog over everything drawn in the world, by distance from the
/// camera, toward `color` (linear RGB; alpha is ignored). It blends after
/// exposure and tone mapping and never touches the background, so a fog
/// colour equal to the background colour fades geometry exactly into it.
/// Linear fog reads `start` and `end`; the exponential modes read `density`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogRequest {
    pub mode: NativeFogMode,
    /// Linear RGB; alpha ignored.
    pub color: NativeColor,
    pub start: f32,
    pub end: f32,
    pub density: f32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeToneMappingOperator {
    /// Colour clamps at the target's range (the default).
    None = 0,
    /// Khronos PBR Neutral: base colours stay true, highlights compress.
    Neutral = 1,
    /// ACES filmic: film-like contrast, highlights roll toward white.
    AcesFilmic = 2,
    /// Exact below a linear value of 0.9, with no toe, so a painted palette
    /// reaches the screen as painted. Above it a colour rolls off toward 1
    /// with its channels' shares kept, so a saturated light keeps its hue.
    Rolloff = 3,
}

/// How lit colour reaches the output: a linear exposure multiplier (1 by
/// default), then the operator. Applies to everything drawn in the world, not
/// the background. Image captures use their own exposure and tone mapping.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeToneMappingRequest {
    pub operator: NativeToneMappingOperator,
    pub exposure: f32,
}

/// Bloom: the world's light above `threshold` (with a soft knee below it)
/// spreads into a glow added at `intensity` before exposure and tone
/// mapping. Intensity 0 (the default) turns it off.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBloomRequest {
    pub threshold: f32,
    pub intensity: f32,
}

/// Auto exposure, when `enabled`: the exposure moves toward the one that
/// brings the world's average luminance to `target_luminance` (0.18 is middle
/// grey), kept between
/// `min_exposure` and `max_exposure`, closing `1 - e^(-speed·t)` of the gap
/// in `t` seconds of Engine presentation time (none while it is held). The
/// tone mapping exposure multiplies it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAutoExposureRequest {
    pub enabled: bool,
    pub speed: f32,
    pub min_exposure: f32,
    pub max_exposure: f32,
    pub target_luminance: f32,
}

/// The air and the sun in the sky. The sky's sun is the brightest enabled
/// directional world light, unless `sky_sun_direction` places it. Fog thins
/// with height: it has its `SetFog` density at `fog_base_height` (render
/// world y) and falls by `e` every `fog_falloff_height` up (0: one density
/// at every height). Looking toward the sun the fog turns toward
/// `haze_color` (linear RGB, alpha ignored) by the cosine between the view
/// and the sun raised to `haze_exponent` (0: no haze). The sky (panorama or
/// clear colour) shows a disc of `sun_radius_degrees` (0: none)
/// and a halo of strength `sun_halo` (0: none), in the sun's colour.
///
/// `sun_radiance` (0 or more) gives the disc a linear HDR radiance of its
/// own, whatever the light's intensity, and the halo its strength as one:
/// the sky shows them at up to full brightness, and with bloom on they bloom
/// where nothing in the world or the clouds covers them. 0 draws them at the
/// light's intensity (at most 1), without bloom.
///
/// `sky_sun_direction` (world space, toward the sun, any length) places the
/// sky's sun apart from the ground's light, in `sky_sun_color` (linear RGB,
/// alpha ignored) at `sky_sun_intensity`: its
/// disc and halo, the haze, sun shafts and the clouds' light take it, while
/// the world stays lit by its lights. A twilight sun may be below the
/// horizon while the ground's light stays above it. Zero takes the brightest
/// directional light. All zero (the default) turns the atmosphere off.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAtmosphereRequest {
    pub fog_base_height: f32,
    pub fog_falloff_height: f32,
    /// Linear RGB; alpha ignored.
    pub haze_color: NativeColor,
    pub haze_exponent: f32,
    pub sun_radius_degrees: f32,
    pub sun_halo: f32,
    pub sun_radiance: f32,
    pub sky_sun_direction: NativeVec3,
    /// Linear RGB; alpha ignored.
    pub sky_sun_color: NativeColor,
    pub sky_sun_intensity: f32,
}

/// A moon in the sky, apart from the sun, when `radiance` is above 0 (0,
/// the default, takes it away). `slot` (0 to 3; 0 the default) names which: a
/// sky holds four, each set on its own, and a higher slot stands in front of
/// a lower one, its whole disc hiding what lies behind it. A disc of
/// `radius_degrees` toward
/// `direction` (world space, toward the moon, any length), its lit part
/// `radiance` (linear HDR) times `color` (linear). The sky shows it at up
/// to full brightness, added over the sky so it reads as a pale disc by
/// day, under the clouds and behind the world and the backdrop; with bloom
/// on, a radiance above bloom's threshold blooms as the sun's does. `phase`
/// is the lit fraction, 0 (new) to 1 (full; clamped), with its lit limb
/// toward the sky's sun (`SetAtmosphere`'s, or the brightest directional
/// light; up without one). `earthshine` (0 to 1, clamped) lights the dark
/// part by that share of the radiance, and `halo` adds a glow a few degrees
/// wide. `light_intensity` (0 for none) lights the cloud layer and regions
/// from the moon in its colour, a second light beside the sky's sun with
/// the same self-shadowing (a full moon's is about 0.2 to 0.3 against a
/// sun's 1.5; a product scales it with the phase). Several moons light the
/// clouds as one light: the sum of what each gives, from their directions
/// weighted by it. The moon lights nothing
/// else: the haze keeps the sky's sun, and a product lights the world with
/// its own moonlight. `texture` (a zero handle for none) draws an image on
/// the disc, upright, sampled with the filter it was opened with; its colour
/// and alpha multiply the disc, which `phase` still shades, and bloom still
/// reads the plain disc. `uv_min` and `uv_max` pick its region, equal for the
/// whole image, so a product with art per phase picks the frame and passes
/// `phase` 1 to draw it as it is.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMoonRequest {
    pub direction: NativeVec3,
    pub radius_degrees: f32,
    /// Linear RGB.
    pub color: NativeVec3,
    pub radiance: f32,
    pub phase: f32,
    pub earthshine: f32,
    pub halo: f32,
    pub light_intensity: f32,
    pub slot: u32,
    pub texture: NativeRenderResourceReference,
    pub uv_min: NativeVec2,
    pub uv_max: NativeVec2,
}

/// Sun shafts: the sky around the sun (the brightest enabled directional
/// world light) blurred along rays from it, so light streams past whatever
/// stands in front of it. `intensity` scales the light added; 0 (the
/// default) turns them off. `length` (0 to 1, clamped) is how far the rays
/// reach, as a fraction of the way from each pixel to the sun; 0 takes the
/// Engine's default.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSunShaftsRequest {
    pub intensity: f32,
    pub length: f32,
}

/// The scene's wind: what materials with a wind bend or flutter
/// (`NativeMaterialRequest`) and product displace stages sway in.
/// `direction` is over the ground (world x, z; any length); `strength`
/// scales every material's bend and flutter, and 0 (the default) stills the
/// scene; `gust` (0 to 1, clamped) is the share of the lean that rises and
/// falls in gusts rather than holding steady.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWindRequest {
    pub direction: NativeVec2,
    pub strength: f32,
    pub gust: f32,
}

/// What clouds a layer or region holds, shaping the volumetric clouds by
/// height: a thin flat sheet, heaped clouds with flat bottoms (the
/// default), or towering storm cells.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCloudKind {
    #[default]
    Cumulus = 0,
    Stratus = 1,
    Cumulonimbus = 2,
}

/// The sky's cloud layer, drawn over the sky panorama or clear colour and lit
/// by the sun.
/// `coverage` (0 to 1, clamped) is how much of the sky it covers, and 0
/// (the default) draws no layer, though the layer still shapes and lights
/// the cloud regions under it (`SetCloudRegion`); `drift` is its velocity
/// over the ground (world x, z) in metres per second; `altitude` (above 0)
/// is the layer's height and `scale` (above 0) the size of one cloud, in
/// metres; `color` (linear) tints the light they take. The volumetric
/// clouds stand from `altitude` up by `thickness` metres (0: six tenths of
/// the altitude), shaped by `kind`. `twilight_degrees` is how far below the
/// horizon the sky's sun
/// (`SetAtmosphere`) still lights the clouds at the layer's altitude, from
/// below, reddening as it sinks and then fading; higher cloud keeps it a
/// little longer. 0 (the default) lights them only while the sun is up.
/// `pixel_metres` above 0 draws the flat layer in square cells of that side,
/// metres in the cloud plane, each one flat colour moving with the clouds, so
/// they sit with pixel art; toward the horizon, where a cell would shrink
/// past a few pixels, neighbours merge. `shade_steps` (0 for smooth) limits
/// the flat layer to that many shades between lit and shadowed cloud and that
/// many levels of cover, at least two. Both leave the volumetric clouds and
/// the shade on the ground as they are. `edge_sharpness` (0 for the default,
/// 3) is how sharply the volumetric clouds' density rises from their rims,
/// in their shade on the ground too: higher draws crisper rims, lower softer
/// ones. `detail_erosion` (0 for the default, 0.55; about 1 strong) wears the
/// volumetric clouds' rims into finer billows as the view sees them, leaving
/// their dense cores and their light and shade as they are.
/// `wisps` (0, the default, for none, to 1) is how much of the sky high
/// streaks of ice cover, far above the volumetric clouds, where they hold a
/// sunset longest; the flat layer draws none.
/// A changed `drift` turns the clouds from where they are. With `session`,
/// the clouds stay where they are in the world when that spatial session's
/// world origin moves, and `altitude` is above the world's zero, not the
/// origin's.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCloudsRequest {
    pub coverage: f32,
    pub drift: NativeVec2,
    pub altitude: f32,
    pub scale: f32,
    /// Linear RGB.
    pub color: NativeVec3,
    pub thickness: f32,
    pub kind: NativeCloudKind,
    pub twilight_degrees: f32,
    pub pixel_metres: f32,
    pub shade_steps: u32,
    pub edge_sharpness: f32,
    pub detail_erosion: f32,
    pub wisps: f32,
    pub session: NativeOptionalSpatialSession,
}

/// How wet the scene's lit surfaces are, after rain. `wetness` (0 to 1,
/// clamped; 0 the default) darkens their diffuse colour and smooths them,
/// most where they face up and only under the open sky; `puddles` (0 to 1,
/// clamped) gathers standing water in patches on flat ground as they wet.
/// `frozen` (0 to 1, clamped; 0 the default) turns the puddles to ice,
/// growing in from each puddle's edge until 1 freezes it whole, so lowering
/// it again reads as a thaw: the ice is pale and a little blue, flat, with
/// blurred reflections. Snow lies over the ice as over the ground.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWetnessRequest {
    pub wetness: f32,
    pub puddles: f32,
    pub frozen: f32,
}

/// The wetness in force from the end of this call: all zero when the
/// surfaces are dry.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWetnessReadout {
    pub wetness: f32,
    pub puddles: f32,
    pub frozen: f32,
}

/// Snow lying on the scene's lit surfaces. `amount` (0 to 1, clamped; 0 the
/// default) covers what faces up and stands under the open sky in `color`
/// (linear RGB; zero takes the Engine's snow white): all of flat ground at 1,
/// less as a face steepens and none on walls or undersides, its edge broken
/// by noise over the ground. Where an ambient light has a sky layer, the
/// ground under a roof or a tree stays clear. `texels_per_metre` above 0
/// decides the cover per texel of a world grid of that density over the
/// ground (x, z), so its edge steps as painted pixels; 0 blends it smoothly.
/// Snow lies over wetness: covered ground is the snow's colour.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSnowRequest {
    pub amount: f32,
    pub color: NativeVec3,
    pub texels_per_metre: f32,
}

/// The snow in force, as the renderer draws it from the end of this call:
/// `amount` 0 when there is none, its colour (the Engine's snow white when
/// the request gave none) and texel density.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSnowReadout {
    pub amount: f32,
    pub color: NativeVec3,
    pub texels_per_metre: f32,
}

/// A cloud region, placed or replaced by `id`: where the sky holds more
/// cloud than the layer's coverage, such as a weather front's storm.
/// `coverage` (0 to 1, clamped) fills a disc `radius` metres across around
/// `center` (world x, z), fading over its outer third and drifting from
/// there at `drift` metres per second. Placed again with the same `center`,
/// it goes on from where it has drifted to, whatever else changes; another
/// `center` moves it there. `darkness` (0 to 1, clamped) darkens its
/// clouds' undersides. The cloud layer, flat or volumetric, and its shade
/// on the ground take the most cloud of the layer and every region. At most
/// 32 regions. Its volumetric clouds are of `kind` and stand `thickness`
/// metres tall from the layer's altitude (0: the layer's thickness),
/// blending into the layer's over its outer third: a towering storm front
/// beside a thin overcast at one base. A cumulonimbus region is one storm,
/// with its own shape, which it keeps while its id is placed: towers, an
/// anvil when it is tall, and a dark base.
/// `rain` (0, the default, for none, to 1) hangs rain or snow under its
/// volumetric clouds down to the ground, seen from far off and dimming what
/// stands behind it; what falls about the camera is `SetPrecipitation`'s.
/// `glow` (linear; black, the default, for none) is light a storm holds within
/// itself, which lights the cloud about it too. For lightning see
/// `SetCloudLight`.
/// With `session`, it stays where it is in the world when that spatial
/// session's world origin moves.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCloudRegionRequest {
    pub id: u32,
    pub center: NativeVec2,
    pub radius: f32,
    pub coverage: f32,
    pub darkness: f32,
    pub drift: NativeVec2,
    pub kind: NativeCloudKind,
    pub thickness: f32,
    pub rain: f32,
    /// Linear RGB.
    pub glow: NativeVec3,
    pub session: NativeOptionalSpatialSession,
}

/// Links the backdrop layer (`RenderLayer.Backdrop`) to a camera's world
/// views. Each such view draws what is placed in it behind the world, after
/// the sky and clouds, from `origin + (eye - anchor) / scale` with the
/// view's own rotation and field of view; the world then draws over it.
///
/// `camera` is the camera whose views take this link; none links every view
/// without a link of its own. `anchor` is a world point, exact (integer
/// metres and a fraction). With `session`, it is resolved into that spatial
/// session's local frame at its current world origin, again after every
/// rebase, so the backdrop stays put with no product call; without one, it
/// is in the cameras' local frame as given. `origin` is the
/// backdrop point the anchor maps to; `scale` (above 0) is world metres per
/// backdrop unit: 1 for a backdrop at world scale, 1000 for a 1:1000
/// miniature. Fog and the cloud layer's shade reach the backdrop at its
/// world-equivalent distance and place.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBackdropRequest {
    pub camera: NativeOptionalCamera,
    pub session: NativeOptionalSpatialSession,
    pub anchor: crate::NativeWorldOriginGlobalPosition,
    pub origin: NativeVec3,
    pub scale: f32,
}

/// Unlinks a camera's views from the backdrop (none: the link every view
/// without its own takes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeClearBackdropRequest {
    pub camera: NativeOptionalCamera,
}

/// A camera, or none (a zero handle; `default` in C#).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeOptionalCamera {
    pub camera: NativeCameraHandle,
}

/// A spatial session, or none (a zero handle; `default` in C#).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeOptionalSpatialSession {
    pub session: crate::NativeSpatialSessionHandle,
}

/// Removes cloud region `id`; removing one not placed does nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCloudRegionRemoval {
    pub id: u32,
}

/// Lights the clouds from within about a place, for as long as it stands:
/// a flash of lightning for a few frames. It lights whatever cloud is there,
/// of the layer, of a region or of the weather over the land, and the rain
/// under it, and nothing else: the ground and what stands on it are lit by the
/// product's own lights. A light placed again with the same `id` is replaced;
/// black ends it, as removing it does. Of those that are not black the 8 with
/// the lowest ids draw. None of what the clouds are made from is made again
/// for it, and no frame after it shows any of it.
///
/// `center` is its place over the ground (world x, z) and `height` how high
/// it is above the world's zero, metres: 0 for the middle of the cloud there.
/// `reach` (above 0, metres) is how far from it a tenth of its light is left.
/// `color` is linear: 1 lights a cloud about as a high sun does, and more runs
/// out softly into white.
/// With `session`, it stays where it is in the world when that spatial
/// session's world origin moves.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCloudLightRequest {
    pub id: u32,
    pub center: NativeVec2,
    pub reach: f32,
    /// Linear RGB.
    pub color: NativeVec3,
    pub height: f32,
    pub session: NativeOptionalSpatialSession,
}

/// Removes cloud light `id`; removing one not placed does nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCloudLightRemoval {
    pub id: u32,
}

/// The medium volumetric fog lights, while the renderer's `VolumetricFog`
/// setting is on. `density` (extinction per metre at `base_height`; 0 fills
/// no air, so only fog volumes draw) falls by e every `falloff_height`
/// metres up (0: one density everywhere); `albedo` is the colour it
/// scatters; `anisotropy` (-1 to 1) scatters forward when positive, so
/// it glows toward the sun; `distance` (above 0, in metres) is how far the
/// fog grid reaches; `ambient` scales the ambient, sky and
/// indirect light it scatters.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVolumetricFogRequest {
    pub density: f32,
    /// Linear RGB.
    pub albedo: NativeVec3,
    pub anisotropy: f32,
    pub base_height: f32,
    pub falloff_height: f32,
    pub distance: f32,
    pub ambient: f32,
}

/// The shape of a fog volume.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeFogVolumeShape {
    Box = 0,
    Ellipsoid = 1,
}

/// A fog volume, placed or replaced by `id`: a box or ellipsoid of fog the
/// volumetric fog adds to its medium, in the renderer's world space (as an
/// indirect light volume's centre). `half_extents` (above 0), turned
/// `yaw_degrees` about the vertical; `density` at its heart, fading to
/// nothing over `edge` (0 to 1, clamped) of its half extent; `albedo` and
/// `emission` (light per unit of density); 3D noise cells `noise_scale`
/// metres across (0: none) thin it by `noise_strength` (0 to 1, clamped) as
/// they drift at `noise_velocity` metres per second. At most 64 volumes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogVolumeRequest {
    pub id: u32,
    pub shape: NativeFogVolumeShape,
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    pub yaw_degrees: f32,
    pub density: f32,
    /// Linear RGB.
    pub albedo: NativeVec3,
    /// Linear RGB light per unit of density.
    pub emission: NativeVec3,
    pub edge: f32,
    pub noise_scale: f32,
    pub noise_strength: f32,
    pub noise_velocity: NativeVec3,
}

/// Removes fog volume `id`; removing one not placed does nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogVolumeRemoval {
    pub id: u32,
}

/// A fog region, placed or replaced by `id`: a box of mist the Engine moves,
/// in the renderer's world space (as a fog volume's centre). `half_extents`
/// (above 0), turned `yaw_degrees` about the vertical, is covered by cells
/// `cell_size` metres across (above 0; at most 128 along an axis and
/// 131,072 in all), each holding a flow and a density factor resting at 1.
/// The flow carries both, so a fog stirrer passing through parts and
/// clears the mist and leaves a wake the flow carries off; over
/// `settle_seconds` (above 0) the density refills and the flow returns to
/// `current` (metres per second). `density` at rest, `albedo`, `emission`,
/// `edge` (0 to 1, clamped) and noise as a fog volume's; the noise drifts
/// with the current and bends where the flow strays from it. At most 8
/// regions, and 262,144 cells together: regions past that, in id order,
/// are not drawn.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogRegionRequest {
    pub id: u32,
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    pub yaw_degrees: f32,
    pub cell_size: f32,
    pub density: f32,
    /// Linear RGB.
    pub albedo: NativeVec3,
    /// Linear RGB light per unit of density.
    pub emission: NativeVec3,
    pub edge: f32,
    pub noise_scale: f32,
    pub noise_strength: f32,
    pub current: NativeVec3,
    pub settle_seconds: f32,
}

/// What one cell of a fog region rests at: its flow along the world's axes,
/// metres per second, and its density in the region's `density`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFogCell {
    pub flow: NativeVec3,
    pub density: f32,
}

/// Gives every cell of fog region `id` a rest state of its own, in place of
/// the region's `current` and a density of 1: a product's own smoke or mist.
/// The cells are the region's (`FogRegionRequest.Cells` counts them), x
/// fastest, then y, then z, along its sides. Setting it again, a few times a
/// second, goes over from the last over `ease_seconds`. The region's current
/// still drifts its noise. Stirrers and settling act on top.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogFieldRequest {
    pub id: u32,
    pub cells_x: u32,
    pub cells_y: u32,
    pub cells_z: u32,
    pub ease_seconds: f32,
    pub cells: *const NativeFogCell,
    pub cells_len: usize,
}

/// Removes the field of fog region `id`, whose mist settles back to an even
/// one; removing one not set does nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogFieldRemoval {
    pub id: u32,
}

/// Removes fog region `id`; removing one not placed does nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogRegionRemoval {
    pub id: u32,
}

/// A fog stirrer, placed or moved by `id`: a body moving through the fog
/// regions it overlaps, a sphere of `radius` metres (above 0) at
/// `position`, moving at `velocity` metres per second. `push` (0 to 1,
/// clamped) drags the flow along and around it, so the mist parts ahead and
/// swirls into its wake; `clear` (0 to 1, clamped) empties the mist inside
/// it. `outward` blows the mist, the smoke and the particles near it away
/// from its middle at so many metres per second (0: not at all): a blast is
/// a stirrer as wide as it, left there for a tenth of a second. A product
/// moves it each step its body moves. At most 32 stirrers.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogStirrerRequest {
    pub id: u32,
    pub position: NativeVec3,
    pub velocity: NativeVec3,
    pub radius: f32,
    pub push: f32,
    pub clear: f32,
    pub outward: f32,
}

/// Removes fog stirrer `id`; removing one not placed does nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFogStirrerRemoval {
    pub id: u32,
}

/// The star field in the sky: the stars of `catalogue`, a resource opened
/// from a `.stars.json` file (`{"format": "rusty.stars.v1", "stars": [[x,
/// y, z, magnitude, r, g, b], ...]}`: toward each star in the catalogue's
/// frame, its astronomical magnitude and linear colour; at most 65536;
/// handle 0, the default, takes the field away). `orientation` turns the
/// catalogue's frame into the world (a product turns it about its pole with
/// sidereal time). Stars brighter than `limiting_magnitude` show, rolling
/// off over half a magnitude, so they appear brightest first as it rises;
/// each magnitude dims a star by about 1.6 times (half the eye's ratio, so
/// a sky to magnitude 6 stays readable), and `brightness` (0 to 1000)
/// scales them all. `twinkle` (0 to 1) flickers each star on its own. Each
/// star covers about a pixel at any resolution and keeps its light as the
/// field turns. `band` (0 for none) is a texture resource, 2:1
/// equirectangular in the catalogue's frame (the Milky Way), added at
/// `band_strength` (0 to 1). The field is drawn over the sky panorama,
/// under the sun, the moon and the clouds, behind the world and the
/// backdrop, and not fogged: a product dims it for twilight, moonlight and
/// murk.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeStarsRequest {
    pub catalogue: crate::NativeRenderResourceReference,
    pub band: crate::NativeRenderResourceReference,
    pub orientation: crate::NativeQuat,
    pub limiting_magnitude: f32,
    pub brightness: f32,
    pub band_strength: f32,
    pub twinkle: f32,
}

/// A product image effect over each primary view's finished picture.
/// `shader` is a resource opened from a `.wgsl` file defining
/// `fn image_effect(pixel: ImagePixel) -> vec4<f32>` (handle 0 removes the
/// effect); `parameter_0` to `parameter_3` are its own values
/// (`effect_parameter(0..3)` in WGSL); `texture_a` and `texture_b` are its
/// own textures (`effect_texture_a`, `effect_texture_b`; white when 0).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeImageEffectRequest {
    pub shader: crate::NativeRenderResourceReference,
    pub parameter_0: crate::NativeVec4,
    pub parameter_1: crate::NativeVec4,
    pub parameter_2: crate::NativeVec4,
    pub parameter_3: crate::NativeVec4,
    pub texture_a: crate::NativeRenderResourceReference,
    pub texture_b: crate::NativeRenderResourceReference,
}

/// What falls in the precipitation around the camera: thin streaks
/// stretched along their velocity (rain; the zero default), or round flakes
/// facing the camera (snow, ash, glitter).
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativePrecipitationShape {
    #[default]
    Streak = 0,
    Flake = 1,
}

/// Rain or snow around the camera, drawn by the Engine with no simulation:
/// `drops` (at most 200,000; 0 the default draws none) fall at `velocity`
/// (world metres per second, wind included) through a box `radius` metres
/// to each side of the camera and `height` metres above and below it (each
/// at least 1), which wraps as the camera moves so the drops stay put in
/// the world. Each drop is `size` metres across (above 0); a streak is as
/// long as it travels in `streak_seconds`. `color` is linear radiance and
/// alpha (0 to 1), added to
/// the frame when `additive`, else blended over it. No drop falls where an
/// ambient light's sky layer says the sky is closed overhead.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePrecipitationRequest {
    pub drops: u32,
    pub shape: NativePrecipitationShape,
    pub velocity: NativeVec3,
    pub size: f32,
    pub streak_seconds: f32,
    /// Linear RGBA.
    pub color: crate::NativeColor,
    pub additive: bool,
    pub radius: f32,
    pub height: f32,
    /// Above 0, the drops draw as hard blocks of this many output pixels on a
    /// screen grid; 0 (the default) draws them smooth.
    pub pixel_size: f32,
}

/// Which light the ambient rows give inside an indirect light volume.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeIndirectAmbient {
    /// The ambient light is the sky's: the probes see it where the world
    /// opens to it, and it reaches nothing enclosed.
    #[default]
    Sky = 0,
    /// The ambient light is a flat floor that stays everywhere; the probes
    /// add the hemisphere, bounce and emission over it.
    Floor = 1,
}

/// Indirect light: one irradiance probe volume the Engine bakes from the
/// scene's own geometry and lights, over the box `center ± extent`, with
/// probes `spacing` apart (0.5 to 8 m) and `bounces` passes of light (1 to
/// 4). An extent of zero on every axis turns it off. The bake runs on
/// worker threads and the volume follows retained changes inside the box.
/// The box is in the scene's local frame; with `session`, that spatial
/// session's: the volume then stays where it is in the world, with the light
/// it has, when the session's world origin moves, with no product call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeIndirectLightRequest {
    pub center: NativeVec3,
    pub extent: NativeVec3,
    pub spacing: f32,
    pub bounces: u32,
    pub ambient: NativeIndirectAmbient,
    pub session: NativeOptionalSpatialSession,
}

/// The sky's light: the background (a sky panorama, two blended, or the
/// clear colour) lights the world as an environment, prefiltered for each
/// surface's roughness, its radiance scaled by `intensity`. 0 (the default)
/// turns it off.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSkyLightRequest {
    pub intensity: f32,
}

/// Colour grading of the world with the tone mapping, after exposure and
/// before the operator. Each control runs from -1 to 1, and 0 (the default)
/// leaves the colour as it is: `temperature` cools toward blue or warms
/// toward yellow, `tint` shifts toward green or magenta, `contrast` scales
/// the distance from middle grey (flat at -1, doubled at 1) and
/// `saturation` the distance from grey (none at -1, doubled at 1).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeColorGradingRequest {
    pub temperature: f32,
    pub tint: f32,
    pub contrast: f32,
    pub saturation: f32,
}

/// Blends two retained equirectangular panoramas. Amount is in [0,1]; the
/// product supplies its clock-derived value. Neither texture is recreated.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSkyBackgroundBlendRequest {
    pub first: NativeRenderResourceHandle,
    pub second: NativeRenderResourceHandle,
    pub amount: f32,
}

/// A projected decal, placed or replaced by `id`: a mark laid over the
/// opaque world inside a box, such as a footprint, a scorch, blood, an ash
/// ring, a wet patch or a worn path. The box stands at `center` (world
/// space, as a fog volume's), turned by `rotation` (zero: unturned), `size`
/// metres along its own x, y and z (each above 0), and projects down its own
/// -y: every opaque, lit surface inside it takes the decal, wrapping slopes,
/// steps and curved meshes. Its x and z span `region` of the decal atlas
/// (`SetDecalAtlas`; u0, v0, u1, v1, v growing toward the box's +z; zero:
/// the whole atlas). The atlas texel times `color` (linear RGB) blends over
/// the surface's colour by the texel's alpha times `color`'s alpha (its
/// opacity); without an atlas the decal is its colour. `roughness` above 0
/// is the roughness where it covers (0 keeps the surface's), and
/// `normal_strength` how strongly the normal atlas bends the surface.
/// `emission` (linear RGB, each 0 or more, may exceed 1 so it blooms) is
/// light the decal emits where it covers: times the emission atlas's texel,
/// or the colour atlas's without one, by the same cover as its colour,
/// added after the surface is lit, so shadows and night leave it glowing; it
/// lights nothing else. Zero emits none. Placing the decal again by `id`
/// changes it, so coals can cool. `angle_falloff` fades it on faces turning away from the box's +y (whole
/// to about 60 degrees, none from about 80), so a step's riser or a wall
/// does not show the projection smeared. Vegetation copies and animated
/// meshes are passed by unless `on_vegetation` or `on_animated_meshes`.
/// `life_seconds` above 0 shows it that many seconds of Engine presentation
/// time from this call, then fades it out over `fade_seconds`, after which
/// the Engine removes it; 0 keeps it until it is removed or replaced. At
/// most 4096 decals; the texture's own filter samples it
/// (`NearestMipmapped` keeps texels crisp). `atlas` is the decal's own atlas
/// (colour, normals, emission), whose `region` it draws; none (a colour of
/// 0) draws the camera's (`SetDecalAtlas`). Decals in one view may each
/// name a different atlas: the Engine binds one atlas directly and copies
/// several into shared texture pages.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeDecalRequest {
    pub id: u64,
    pub center: NativeVec3,
    pub rotation: NativeQuat,
    pub size: NativeVec3,
    pub region: NativeVec4,
    /// Linear RGB, and the opacity in alpha.
    pub color: NativeColor,
    pub roughness: f32,
    pub normal_strength: f32,
    /// Linear RGB light it emits where it covers (0: none).
    pub emission: NativeVec3,
    pub angle_falloff: bool,
    pub on_vegetation: bool,
    pub on_animated_meshes: bool,
    pub life_seconds: f32,
    pub fade_seconds: f32,
    pub atlas: NativeDecalAtlasRequest,
}

/// Removes decal `id`; one that is not placed is left as it is.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeDecalRemoval {
    pub id: u64,
}

/// The textures decals sample: `color` the atlas their regions come from
/// (0 removes it, and each decal without its own draws in its colour),
/// `normals` a tangent-space normal atlas laid out the same (0: none), its
/// red along the box's +x and green up the region, and `emission` an atlas
/// laid out the same whose linear RGB times a decal's `emission` is the
/// light it emits (0: the colour atlas gives it). Each is sampled with its
/// own texture's filter. A decal names one as its own (`NativeDecalRequest`
/// `atlas`) the same way.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeDecalAtlasRequest {
    pub color: NativeRenderResourceReference,
    pub normals: NativeRenderResourceReference,
    pub emission: NativeRenderResourceReference,
}

/// The decals placed as this call leaves them, the most a scene holds, and
/// how many of them emit light. Their GPU cost is `engine.renderer`'s
/// `gpu.decals`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeDecalReadout {
    pub decals: u32,
    pub budget: u32,
    pub emissive: u32,
}
