//! Renderer-neutral billboard and particle facts for trusted NativeAOT products.
//!
//! Products name their own live facts. The Engine validates and projects them
//! through its retained presentation projectors; neither renderer handles nor
//! presentation frames cross the ABI.

use crate::{NativeColor, NativeRenderResourceReference, NativeUtf8Slice, NativeVec2, NativeVec3};

use serde::{Deserialize, Serialize};

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativePresentationBillboardHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativePresentationEmitterHandle {
    pub value: u64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationAnchorKind {
    World = 0,
    EntityAttached = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationAnchor {
    pub kind: NativePresentationAnchorKind,
    pub position: NativeVec3,
    pub entity: u64,
    pub offset: NativeVec3,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeBillboardContentKind {
    Text = 0,
    Value = 1,
    Icon = 2,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationBillboardMeterFillDirection {
    LeftToRight = 0,
    RightToLeft = 1,
    BottomToTop = 2,
    TopToBottom = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationBillboardMeter {
    pub id: NativeUtf8Slice,
    pub accessible_label_key: NativeUtf8Slice,
    pub accessible_fallback_text: NativeUtf8Slice,
    pub current: f32,
    pub minimum: f32,
    pub maximum: f32,
    pub has_preview: bool,
    pub preview: f32,
    pub fill_direction: NativePresentationBillboardMeterFillDirection,
    pub segments: u8,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub fill: NativeColor,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub preview_fill: NativeColor,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub back: NativeColor,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub border: NativeColor,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationBillboardStatusCue {
    pub id: NativeUtf8Slice,
    pub label_key: NativeUtf8Slice,
    pub label_fallback_text: NativeUtf8Slice,
    pub has_icon: bool,
    pub icon: NativeRenderResourceReference,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationBillboardStyle {
    pub opacity: f32,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub backing: NativeColor,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub border: NativeColor,
    pub radius_pixels: f32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationBillboardAlignment {
    Start = 0,
    Center = 1,
    End = 2,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationBillboardLayoutSizing {
    ConstantPixels = 0,
    DistanceScaled = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationBillboardSafeArea {
    pub top_pixels: f32,
    pub right_pixels: f32,
    pub bottom_pixels: f32,
    pub left_pixels: f32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationBillboardEdgeBehavior {
    Clamp = 0,
    Cull = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationBillboardOverlapBehavior {
    Stack = 0,
    Suppress = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationBillboardLayout {
    pub priority: i32,
    pub sizing: NativePresentationBillboardLayoutSizing,
    pub reference_distance: f32,
    pub minimum_scale: f32,
    pub maximum_scale: f32,
    pub safe_area: NativePresentationBillboardSafeArea,
    pub edge_behavior: NativePresentationBillboardEdgeBehavior,
    pub overlap_behavior: NativePresentationBillboardOverlapBehavior,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationBillboardLayer {
    /// Over everything, and through any fog.
    AlwaysOnTop = 0,
    /// In the world: hidden pixel by pixel where the scene is nearer than its
    /// anchor, and by volumetric fog as far off as that is.
    DepthTested = 1,
    /// In the world, and in its fog: hidden whole when the scene covers its
    /// anchor.
    Occluded = 2,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationFontKind {
    System = 0,
    Asset = 1,
}

/// A complete replacement descriptor for one ordinary world indicator. Asset
/// fonts name an already admitted Engine resource; raw asset paths and hashes
/// never cross the product ABI.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationBillboardDescriptor {
    pub logical_id: u64,
    pub anchor: NativePresentationAnchor,
    pub content_kind: NativeBillboardContentKind,
    pub localization_key: NativeUtf8Slice,
    pub fallback_text: NativeUtf8Slice,
    pub value: NativeUtf8Slice,
    pub unit_key: NativeUtf8Slice,
    pub fallback_unit: NativeUtf8Slice,
    pub texture: NativeRenderResourceReference,
    pub font_kind: NativePresentationFontKind,
    pub font_asset: NativeRenderResourceReference,
    pub font_family: NativeUtf8Slice,
    pub height_pixels: f32,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub color: NativeColor,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub background: NativeColor,
    pub max_distance: f32,
    pub layer: NativePresentationBillboardLayer,
    pub visible: bool,
}

/// A complete replacement descriptor for one structured world indicator. It
/// has a named presentation operation so ordinary billboards stay compact.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationStructuredBillboardDescriptor {
    pub logical_id: u64,
    pub anchor: NativePresentationAnchor,
    pub has_label: bool,
    pub label_key: NativeUtf8Slice,
    pub label_fallback_text: NativeUtf8Slice,
    pub has_icon: bool,
    pub icon: NativeRenderResourceReference,
    pub accessible_label_key: NativeUtf8Slice,
    pub accessible_fallback_text: NativeUtf8Slice,
    pub meters: *const NativePresentationBillboardMeter,
    pub meters_len: usize,
    pub status_cues: *const NativePresentationBillboardStatusCue,
    pub status_cues_len: usize,
    pub width_pixels: f32,
    pub spacing_pixels: f32,
    pub alignment: NativePresentationBillboardAlignment,
    pub style: NativePresentationBillboardStyle,
    pub layout: NativePresentationBillboardLayout,
    pub font_kind: NativePresentationFontKind,
    pub font_asset: NativeRenderResourceReference,
    pub font_family: NativeUtf8Slice,
    pub height_pixels: f32,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub color: NativeColor,
    /// sRGB RGBA, as in CSS: labels draw into an sRGB canvas.
    pub background: NativeColor,
    pub max_distance: f32,
    pub layer: NativePresentationBillboardLayer,
    pub visible: bool,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationParticleVisual {
    /// A flat picture, the sprite.
    Billboard = 0,
    Cube = 1,
    /// Billboards of the Engine's own pictures, white, which need no sprite.
    /// Each particle shows one of four. A puff of smoke or dust.
    Puff = 2,
    /// A round soft light: an ember, a spark, a drop.
    Glow = 3,
    /// Burning gas thrown out, as at a muzzle.
    Flash = 4,
    /// A leaf.
    Leaf = 5,
    /// A flame that licks upward: its eight pictures play at the flipbook's
    /// rate, one after another.
    Flame = 6,
}

/// What a billboard particle's size curve measures: a fixed screen size
/// (24 CSS pixels per unit, the zero default) or a world edge length in
/// metres that shrinks with distance. Cubes always take a world edge length.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativePresentationParticleSizeMode {
    #[default]
    Screen = 0,
    World = 1,
}

/// How a billboard particle's colour reaches the frame: over what is behind
/// it by its alpha (the zero default), or added to it, for flames and glows.
/// Cubes always blend by alpha.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativePresentationParticleBlendMode {
    #[default]
    Alpha = 0,
    Additive = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationParticleScalarKey {
    pub age: f32,
    pub value: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationParticleColorKey {
    pub age: f32,
    /// Linear RGBA, as every world colour is; keys interpolate in linear space.
    pub color: NativeColor,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationParticleCollisionLimitBehavior {
    Sleep = 0,
    Kill = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationParticleCollisionVolumeKind {
    Plane = 0,
    Aabb = 1,
}

/// A closed spawn-relative presentation collision volume. Plane values use
/// `normal` and `offset`; AABB values use `minimum` and `maximum`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationParticleCollisionVolume {
    pub kind: NativePresentationParticleCollisionVolumeKind,
    pub normal: NativeVec3,
    pub offset: f32,
    pub minimum: NativeVec3,
    pub maximum: NativeVec3,
}

/// Scalar collision settings for presentation particles. Volumes remain a
/// top-level bounded borrowed slice on the enclosing particle descriptor so
/// generated C# can pin and copy them synchronously.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationParticleCollision {
    pub radius: f32,
    pub restitution: f32,
    pub friction: f32,
    pub maximum_impacts: u16,
    pub sleep_speed: f32,
    pub limit_behavior: NativePresentationParticleCollisionLimitBehavior,
}

/// How a flat particle stands: toward the eye (the zero default), spinning
/// about the line of sight; toward the eye with its top the way it flies, for
/// sparks and drops; or as a thing in the world that tumbles as it spins and
/// lies flat where it comes to rest, for leaves and paper.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativePresentationParticleFacing {
    #[default]
    Eye = 0,
    Velocity = 1,
    World = 2,
}

/// Where particles are born about their anchor, how the air has them, and how
/// they turn. All zero (the default) is a point, no air, and no turning.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePresentationParticleMotion {
    /// Half the size, in metres, of the box about the anchor they are born
    /// in, or with `spawn_ball` of the ball that fills it.
    pub spawn_half_extents: NativeVec3,
    pub spawn_ball: bool,
    /// The middle of a cone they fly out in, added to their velocity range.
    /// Any length; zero is up.
    pub cone_direction: NativeVec3,
    /// From the cone's middle to its side; 180 is every way.
    pub cone_degrees: f32,
    /// Metres per second along the cone.
    pub cone_speed_min: f32,
    pub cone_speed_max: f32,
    /// The share of the anchor's own velocity they set out with: 1 for what
    /// is shaken off a thing that moves.
    pub anchor_velocity: f32,
    /// How fast the air takes them along, per second. At 0 no air moves them;
    /// a spark has about 0.5, a leaf 3, smoke 5. With an acceleration it sets
    /// how fast they fall: acceleration over drag.
    pub drag: f32,
    /// The share of the scene's wind (`CameraView.SetWind`) the air about
    /// them has; a strength of 1 blows 3 metres per second, in the gusts the
    /// trees lean in.
    pub wind: f32,
    /// How fast the air about them eddies, in metres per second.
    pub turbulence: f32,
    /// How wide the eddies are, in metres.
    pub turbulence_metres: f32,
    pub facing: NativePresentationParticleFacing,
    /// With `Velocity` facing, how long a streak they draw: as far as they
    /// fly in this many seconds, over their size.
    pub stretch_seconds: f32,
    pub spin_min_degrees_per_second: f32,
    pub spin_max_degrees_per_second: f32,
    /// Born turned any way.
    pub turned: bool,
    /// How much smaller than its size curve a particle may be, 0 to 1.
    pub size_spread: f32,
    /// How much darker than its colour curve a particle may be, 0 to 1.
    pub shade_spread: f32,
    /// Each particle shows one frame of its sprite, drawn by itself, instead
    /// of playing them.
    pub any_frame: bool,
}

/// A full replacement descriptor for a retained particle emitter. Curves use
/// borrowed typed slices copied by Engine before the call returns. Optional
/// presentation-only collision is spawn-relative and never uses Spatial or
/// Dynamics state.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationParticleDescriptor {
    pub logical_id: u64,
    /// Retained emitter calls require this stable nonzero product identity and
    /// return it as their owner. Direct one-shot Emit ignores it; its separate
    /// `signal_id` field supplies idempotency instead.
    pub signal_id: NativeUtf8Slice,
    pub anchor: NativePresentationAnchor,
    pub visual: NativePresentationParticleVisual,
    pub sprite: NativeRenderResourceReference,
    pub sprite_frame_count: u16,
    pub rate_per_second: f32,
    pub burst_count: u32,
    pub lifetime_min_seconds: f32,
    pub lifetime_max_seconds: f32,
    pub velocity_min: NativeVec3,
    pub velocity_max: NativeVec3,
    pub acceleration: NativeVec3,
    pub size_curve: *const NativePresentationParticleScalarKey,
    pub size_curve_len: usize,
    pub color_curve: *const NativePresentationParticleColorKey,
    pub color_curve_len: usize,
    pub flipbook_frames_per_second: f32,
    pub seed: u64,
    pub max_particles: u32,
    pub visible: bool,
    pub has_collision: bool,
    pub collision: NativePresentationParticleCollision,
    pub collision_volumes: *const NativePresentationParticleCollisionVolume,
    pub collision_volumes_len: usize,
    pub size_mode: NativePresentationParticleSizeMode,
    pub blend: NativePresentationParticleBlendMode,
    /// Over how many metres a billboard fades out as it nears the opaque
    /// scene behind it, so a flame or smoke sheet meets a wall or floor
    /// without a hard edge. 0 (the default) draws it as before.
    pub softness_metres: f32,
    /// Draw the particles in the backdrop (`CameraView.SetBackdrop`) by the
    /// backdrop camera instead of in the world: the anchor, velocities,
    /// acceleration and sizes are in backdrop units, and collision is not
    /// taken.
    pub backdrop: bool,
    /// The scene lights it: its colours are what it reflects of the lights
    /// with their shadows, the indirect light volume, and the ambient and sky
    /// light where that does not reach; a billboard takes them from all round,
    /// a cube on its faces. False (the default) draws its
    /// colours as they are, as a flame or spark is drawn.
    pub lit: bool,
    pub motion: NativePresentationParticleMotion,
    /// They meet what the scene draws, by the values of `collision`, with or
    /// without volumes of their own (`has_collision`).
    pub meets_world: bool,
    /// A list of places (`SetParticlePlaces`) they are born at in place of
    /// the anchor, whose `offset` is from each place; 0 (the default) for the
    /// anchor. `rate_per_second` and `burst_count` are of the whole list, and
    /// none are born while there is no such list.
    pub places: u64,
    /// Each is as large as its place's `scale` says; false (the default)
    /// leaves them all as they are here.
    pub scaled_by_places: bool,
}

/// One of a list's places, that particles are born at.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePresentationParticlePlace {
    pub position: NativeVec3,
    /// They are born up to this far to either side along x and z, beside the
    /// emitter's `spawn_half_extents`.
    pub half_width: f32,
    /// Its share of all that are born, beside the other places' weights.
    pub weight: f32,
    /// How large what is born there is, for emitters with
    /// `scaled_by_places`: every length times this (0: 1). Speeds and
    /// lifetimes go with its root, as they do in a flame twice as tall.
    pub scale: f32,
    /// How the air there moves along x and z beside the scene's wind, in
    /// metres per second; they have the emitter's share of it (`wind`).
    pub wind: NativeVec2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationParticlePlacesRequest {
    /// The product's own number for the list, not 0.
    pub list: u64,
    pub places: *const NativePresentationParticlePlace,
    pub places_len: usize,
}

/// Direct particle emissions are cosmetic. Valid one-shots return an
/// admission fact instead of turning ordinary bounded-pressure into a product
/// callback failure. Invalid descriptors and duplicate signal identities
/// remain strict ABI errors.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationParticleEmissionOutcome {
    Admitted = 1,
    Dropped = 2,
    Clamped = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationParticleEmissionReceipt {
    pub outcome: NativePresentationParticleEmissionOutcome,
    pub requested_particles: u32,
    pub admitted_particles: u32,
    /// Retained-emitter reservation at the time of this direct emission.
    pub reserved_particles: u32,
    pub max_reserved_particles: u32,
}

/// Borrowed presentation facts. Both diagnostic lists point into Graphics
/// bridge storage and stay valid until the next call on the same context; the
/// generated managed binding copies them before returning.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationFactsResult {
    pub billboard_diagnostics: *const NativePresentationDiagnostic,
    pub billboard_diagnostics_len: usize,
    pub particle_diagnostics: *const NativePresentationDiagnostic,
    pub particle_diagnostics_len: usize,
    pub active_billboards: u32,
    pub active_emitters: u32,
    pub reserved_particles: u32,
    pub emitted_bursts: u64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresentationDiagnosticCode {
    None = 0,
    InvalidDescriptor = 1,
    AssetMissing = 2,
    AssetKindMismatch = 3,
    UnknownHandle = 6,
    DuplicateSignal = 7,
    BudgetExceeded = 8,
    AnchorMissing = 9,
    UnavailableHost = 10,
    FontLoadFailed = 11,
    IconOrSpriteLoadFailed = 12,
    HostFailure = 13,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePresentationDiagnostic {
    pub code: NativePresentationDiagnosticCode,
    pub sequence: u32,
    pub logical_id: u64,
}

/// Opaque retained ghost-plate owner. The generated C# facade owns the
/// matching destroy call; products never receive a renderer target handle.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeGhostPlatePresentationHandle {
    pub value: u64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeGhostPlateCaptureLightingMode {
    Scene = 0,
    Isolated = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGhostPlateCaptureLighting {
    pub mode: NativeGhostPlateCaptureLightingMode,
    /// Linear RGB.
    pub ambient_color: NativeVec3,
    pub ambient_intensity: f32,
    pub key_direction: NativeVec3,
    /// Linear RGB.
    pub key_color: NativeVec3,
    pub key_intensity: f32,
    pub fill_direction: NativeVec3,
    /// Linear RGB.
    pub fill_color: NativeVec3,
    pub fill_intensity: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGhostPlateCaptureSettings {
    pub resolution: u16,
    pub azimuth_degrees: f32,
    pub elevation_degrees: f32,
    pub near: f32,
    pub far: f32,
    pub field_of_view_degrees: f32,
    pub lighting: NativeGhostPlateCaptureLighting,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeGhostPlateAnchorPolicy {
    BoundsCenter = 0,
    BoundsNormalized = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeGhostPlateMapping {
    PlateLocked = 0,
    ProjectiveSurface = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeGhostPlateShellMode {
    WholeMesh = 0,
    StrictSource = 1,
    RepairedSource = 2,
}

/// Product-owned placement facts for one retained ghost plate.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGhostPlatePlacement {
    pub transform: crate::NativeTransform,
    pub width: f32,
    pub height: f32,
}

/// Direction selection is always a hard snap. Transition mode and duration
/// deliberately do not cross the product ABI.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGhostPlateConfig {
    pub depth_retention: f32,
    pub anchor_policy: NativeGhostPlateAnchorPolicy,
    pub anchor_value: f32,
    pub plate_mapping: NativeGhostPlateMapping,
    pub shell_mode: NativeGhostPlateShellMode,
    pub shell_depth_epsilon: f32,
    pub sector_count: u8,
    pub sector_hysteresis_degrees: f32,
}

/// Creates a retained ghost plate from the current complete Appearance
/// snapshot entry named by stable product object ID. The Engine resolves that
/// ID to its renderer target internally.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCreateGhostPlatePresentationRequest {
    pub source_object_id: u64,
    pub placement: NativeGhostPlatePlacement,
    pub capture: NativeGhostPlateCaptureSettings,
    pub config: NativeGhostPlateConfig,
}

/// A complete placement/configuration replacement. The host realizes it as an
/// atomic replacement, so capture-bank identity changes preserve the prior
/// live presentation when preparation fails.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeUpdateGhostPlatePresentationRequest {
    pub presentation: NativeGhostPlatePresentationHandle,
    pub placement: NativeGhostPlatePlacement,
    pub config: NativeGhostPlateConfig,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeRecaptureGhostPlatePresentationRequest {
    pub presentation: NativeGhostPlatePresentationHandle,
    pub capture: NativeGhostPlateCaptureSettings,
}

/// Compact closed summary of the retained ghost realization limits. The two
/// profiles are the only backend states currently emitted: a single capture
/// or a hard-snapped directional capture bank. Individual bit values remain
/// named so product code can inspect the closed mask without renderer strings.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeGhostPlateLimitationMask {
    #[default]
    None = 0,
    RetainedSourceOnly = 1,
    SingleCaptureView = 2,
    FrozenAppearancePose = 4,
    WholeHierarchyRelief = 8,
    Rgba8ShellDepth = 16,
    FragmentRatiosUnavailableWithoutReadback = 32,
    GpuTimeNotMeasured = 64,
    SingleCaptureViewProfile = 127,
    DirectionalCaptureBankProfile = 125,
}

/// Copied latest renderer observation plus Engine-owned source/retention
/// facts. Renderer observation is explicitly marked absent until the bound
/// host reports its first snapshot; no backend object crosses into C#.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGhostPlatePresentationReadout {
    pub source_object_id: u64,
    pub source_present: bool,
    pub has_renderer_observation: bool,
    pub source_matches: bool,
    pub current_sector: u32,
    pub has_local_angular_offset: bool,
    pub local_angular_offset_degrees: f32,
    pub limitation_mask: NativeGhostPlateLimitationMask,
    pub has_preparation_cpu_milliseconds: bool,
    pub preparation_cpu_milliseconds: f64,
    pub has_capture_cpu_submission_milliseconds: bool,
    pub capture_cpu_submission_milliseconds: f64,
    pub retained_sector_count: u32,
    pub retained_mesh_count: u32,
    pub retained_material_count: u32,
    pub retained_borrowed_texture_count: u32,
    pub capture: NativeGhostPlateCaptureSettings,
    pub config: NativeGhostPlateConfig,
}

pub type NativeCreateGhostPlatePresentation = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeCreateGhostPlatePresentationRequest,
    *mut NativeGhostPlatePresentationHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeUpdateGhostPlatePresentation = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeUpdateGhostPlatePresentationRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeRecaptureGhostPlatePresentation = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeRecaptureGhostPlatePresentationRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadGhostPlatePresentation = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeGhostPlatePresentationHandle,
    *mut NativeGhostPlatePresentationReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyGhostPlatePresentation = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeGhostPlatePresentationHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

impl Default for NativePresentationDiagnostic {
    fn default() -> Self {
        Self {
            code: NativePresentationDiagnosticCode::None,
            sequence: 0,
            logical_id: 0,
        }
    }
}
