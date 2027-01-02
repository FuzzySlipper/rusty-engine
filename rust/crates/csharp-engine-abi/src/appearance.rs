use crate::*;
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeAppearanceHandle {
    pub value: u64,
}

/// An Engine-owned retained light definition. The generated C# owner must be
/// disposed; a successful replacement intentionally leaves the prior owner a
/// safe tombstone.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeLightHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeRenderResourceHandle {
    pub value: u64,
}

/// A copied optional resource selector. Unlike `NativeRenderResourceHandle`,
/// this never transfers or disposes the caller's resource owner.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeRenderResourceReference {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeRngHandle {
    pub value: u64,
}

/// An Engine-owned retained material definition. Its generated C# owner must
/// be disposed; disposing an already-replaced definition is intentionally safe.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeMaterialHandle {
    pub value: u64,
}

/// A material, or none (a zero handle; `default` in C#).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeOptionalMaterial {
    pub material: NativeMaterialHandle,
}

/// RGBA. Colours are linear, drawn as given, unless a field says otherwise:
/// billboard and label colours are sRGB, as in CSS, each 0 to 1. A linear
/// colour's channels are not negative and may exceed 1 (an HDR tint);
/// alpha is 0 to 1. Decode an
/// sRGB colour (a palette, a picker, a hex code) with `Color.FromSrgb`.
/// Alpha is coverage and never encoded.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// Closed tagged representation of an Engine `LightDescriptor`. Fields not
/// used by a kind are ignored; Rust validates the selected descriptor before
/// it becomes retained renderer state.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeLightKind {
    Ambient = 0,
    Directional = 1,
    Point = 2,
    Spot = 3,
    /// Sky light from above and ground light from below, blended by how far
    /// a surface faces up: `color` is the sky's, `ground_color` the
    /// ground's. It casts no shadow.
    Hemisphere = 4,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeLightShadowIntent {
    Disabled = 0,
    Requested = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLightDescriptor {
    pub kind: NativeLightKind,
    /// Linear RGB, times `intensity`; a hemisphere light's sky colour.
    pub color: NativeVec3,
    pub intensity: f32,
    pub enabled: bool,
    pub position: NativeVec3,
    pub direction: NativeVec3,
    pub has_range: bool,
    pub range: f32,
    pub decay: f32,
    pub outer_angle_radians: f32,
    pub penumbra: f32,
    pub shadow_intent: NativeLightShadowIntent,
    /// Texels on a side of each of the light's shadow layers (256 to 2048,
    /// rounded up to a power of two); 0 for the Engine's default for its
    /// kind.
    pub shadow_resolution: u32,
    /// Which requested shadows the product's shadow budget keeps: higher
    /// first, then nearer the camera.
    pub shadow_priority: i32,
    /// A wider, softer shadow filter.
    pub shadow_soft: bool,
    /// A hemisphere light's ground colour (`color` is its sky's); unused by
    /// the other kinds. An ambient light with a requested shadow uses
    /// `has_range`/`range` as half the side of the square of sky it looks
    /// down over (32 m without).
    /// Linear RGB.
    pub ground_color: NativeVec3,
}

/// One requested runtime light fact. `logical_id` and `parent_object_id`
/// identify product facts only; renderer handles never cross this boundary.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLightRequest {
    pub logical_id: u64,
    pub has_parent_object: bool,
    pub parent_object_id: u64,
    pub descriptor: NativeLightDescriptor,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLightUpdateRequest {
    pub light: NativeLightHandle,
    pub replacement: NativeLightRequest,
}

/// Requested facts retained by the Engine for one live light owner. This is
/// deliberately not renderer or shadow realization feedback.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLightReadout {
    pub logical_id: u64,
    pub has_parent_object: bool,
    pub parent_object_id: u64,
    pub descriptor: NativeLightDescriptor,
}

/// Product-selected presentation layer. `Viewmodel` is renderer-relative;
/// `Backdrop` is drawn behind the world by the backdrop camera
/// (`CameraView.SetBackdrop`), in backdrop units, lit by the world's
/// ambient, hemisphere and directional lights without their shadows. Engine
/// still owns the retained node and render pass realization.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeRenderLayer {
    #[default]
    Scene = 0,
    Debug = 1,
    Ui = 2,
    Viewmodel = 3,
    Backdrop = 4,
}

/// Whether an object's parts cast shadows. Receiving is unchanged.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeShadowCasting {
    #[default]
    Cast = 0,
    None = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeRenderResourceKind {
    #[default]
    Texture = 1,
    StaticMesh = 2,
    Font = 3,
    /// A product shader (`.wgsl`) materials may name.
    Shader = 4,
    /// A star catalogue (`.stars.json`) a star field draws
    /// (`CameraView.SetStars`).
    StarCatalogue = 5,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePrimitiveGeometry {
    Cube = 0,
    Sphere = 1,
    Quad = 2,
    Point = 3,
    /// Transform-only retained node; no geometry is drawn. Children form a subtree.
    Group = 4,
    /// Retained line from local (0, 0, 0) to (0, 1, 0); place through its appearance transform.
    Line = 5,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeBillboardMode {
    None = 0,
    Spherical = 1,
    /// Upright, turned about world up toward the camera's position.
    Cylindrical = 2,
    /// Upright, turned about world up against the camera's heading (its
    /// forward without the vertical part), the same for every sprite in the
    /// view: walking past it does not turn it, turning the view does.
    CylindricalView = 3,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSpriteSizeMode {
    World = 0,
    Pixel = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSpriteDepthPolicy {
    Default = 0,
    DepthTestOff = 1,
    DepthWriteOff = 2,
}

/// Fitting policy for a renderer-neutral sprite viewport placement.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSpriteViewportFit {
    Stretch = 0,
    Contain = 1,
}

/// Updates the optional CSS-viewport-relative placement retained by a sprite
/// appearance. A disabled request clears placement; enabled values describe a
/// lower-left normalized rectangle and alignment inside it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteViewportUpdateRequest {
    pub appearance: NativeAppearanceHandle,
    pub enabled: bool,
    pub minimum: NativeVec2,
    pub size: NativeVec2,
    pub alignment: NativeVec2,
    pub fit: NativeSpriteViewportFit,
}

/// Changes the emission intensity of a retained sprite or sprite batch,
/// leaving its playback, frame and everything else as they are: a lamp going
/// out at dawn. Shown at the next publish.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteEmissionUpdateRequest {
    pub appearance: NativeAppearanceHandle,
    pub intensity: f32,
}

/// Explicit renderer material alpha semantics. Opaque is the stable ordinary
/// default; a cutoff is used only for Mask.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeMaterialAlphaMode {
    #[default]
    Opaque = 0,
    Mask = 1,
    Blend = 2,
}

/// Lighting inputs admitted for an ordinary sprite. Texture handles remain
/// Engine-owned render resources and are copied into retained facts.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeSpriteLightingMode {
    #[default]
    Unlit = 0,
    AuthoredNormal = 1,
    AuthoredDepth = 2,
    DerivedGradient = 3,
    Synthetic = 4,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeSpriteAlphaMode {
    Opaque = 0,
    Mask = 1,
    #[default]
    Blend = 2,
}

/// Whether a world-sized sprite or parts rig casts into the lights' shadow
/// maps (`Cast`, `CastAndReceive`): its texels that reach the alpha cutoff,
/// its plane turned to each light. A lit sprite receives shadows whatever
/// this says.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeSpriteShadowPolicy {
    #[default]
    None = 0,
    Cast = 1,
    Receive = 2,
    CastAndReceive = 3,
}

/// Renderer-neutral sprite material inputs. A zero normal/depth texture handle
/// omits that input. Default values preserve the existing unlit blended sprite.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteMaterialDescriptor {
    pub lighting: NativeSpriteLightingMode,
    pub normal_texture: NativeRenderResourceReference,
    pub depth_texture: NativeRenderResourceReference,
    pub normal_strength: f32,
    pub normal_bias: f32,
    pub alpha_mode: NativeSpriteAlphaMode,
    pub alpha_cutoff: f32,
    pub shadow: NativeSpriteShadowPolicy,
    /// How a blended sprite's colour reaches the frame: over what is behind
    /// it by its alpha (the zero default), or added to it.
    pub blend: NativeSpriteBlendMode,
    /// Metres over which a blended sprite fades out as it nears the opaque
    /// world behind it; 0 (the default) keeps the hard depth edge. A soft
    /// sprite draws after the world's blended parts rather than among them.
    pub softness_metres: f32,
    /// A texture whose alpha says where the tint's colour applies, sampled at
    /// the colour texture's uv: `rgb * mix(1, tint.rgb, mask.a)`. The tint's
    /// alpha applies everywhere. A zero handle (the default) tints the whole
    /// sprite.
    pub tint_mask: NativeRenderResourceReference,
    /// Light the sprite gives off, linear RGB, times `emission_intensity` and
    /// the map: added after its lighting in every mode, untouched by the
    /// tint's colour and masked by its alpha. Zero (the default) emits
    /// nothing.
    pub emission_color: NativeVec3,
    /// May exceed 1, so the sprite blooms. `set_sprite_emission` changes it
    /// on a retained sprite.
    pub emission_intensity: f32,
    /// A texture saying where and in what colour the sprite emits, by colour
    /// times alpha, sampled at the colour texture's uv, so it has the layout
    /// and size of the sprite's texture or atlas. A zero handle (the default)
    /// emits over the whole sprite.
    pub emission_map: NativeRenderResourceReference,
    /// How far the sprite's top leans per metre of its height at unit wind,
    /// as a material's bend does: its bottom row stays planted. 0 (the
    /// default) keeps it out of the wind.
    pub wind_bend: f32,
    /// Lean in whole texels, row by row, along the sprite's own width, for
    /// nearest-filtered pixel art.
    pub wind_whole_texels: bool,
    /// The share of its own facing an upright sprite (`Cylindrical`,
    /// `CylindricalView`) keeps, 0 to 1: 0 (the default) turns it all the way
    /// to the view, 1 keeps its node's facing, between turns it that share of
    /// the way short. Taken the short way round the quad's plane, so the
    /// sprite shows its front and stays within this times 90 degrees of the
    /// full turn. A vegetation sprite keeps its copy's yaw by it.
    pub authored_facing: f32,
}

/// How a blended sprite's colour reaches the frame.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeSpriteBlendMode {
    #[default]
    Alpha = 0,
    Additive = 1,
}

impl Default for NativeSpriteMaterialDescriptor {
    fn default() -> Self {
        Self {
            lighting: NativeSpriteLightingMode::Unlit,
            normal_texture: NativeRenderResourceReference::default(),
            depth_texture: NativeRenderResourceReference::default(),
            normal_strength: 1.0,
            normal_bias: 0.0,
            alpha_mode: NativeSpriteAlphaMode::Blend,
            alpha_cutoff: 0.5,
            shadow: NativeSpriteShadowPolicy::None,
            blend: NativeSpriteBlendMode::Alpha,
            softness_metres: 0.0,
            tint_mask: NativeRenderResourceReference::default(),
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            emission_map: NativeRenderResourceReference::default(),
            wind_bend: 0.0,
            wind_whole_texels: false,
            authored_facing: 0.0,
        }
    }
}

/// Sampling of an ordinary PNG renderer resource.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum NativeTextureFilter {
    /// Nearest texels at every distance, without mipmaps: crisp up close,
    /// aliasing where a texel is smaller than a pixel.
    #[default]
    Nearest = 0,
    /// Linear texels up close; mipmaps blended trilinearly and anisotropically
    /// at a distance.
    Linear = 1,
    /// Nearest texels up close; mipmaps blended trilinearly at a distance.
    /// Anisotropic filtering needs linear magnification, so surfaces at a
    /// grazing angle blur sooner than with `Linear`.
    NearestMipmapped = 2,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum NativeTextureWrap {
    #[default]
    Clamp = 0,
    Repeat = 1,
}

/// How a PNG texture's values are read: as sRGB colour (the default) or as
/// linear data, such as a normal map.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum NativeTextureColorSpace {
    #[default]
    Srgb = 0,
    Linear = 1,
}

/// One admitted immutable renderer resource selected by its product content
/// path. A shader (`.wgsl`) is read when it is opened, not compiled: opening one
/// checks only that it is UTF-8 and its keywords. The renderer compiles it on
/// its workers once a material uses it, from when the call creating that
/// material ends, and what draws with the material draws nothing until the
/// compiled shader is taken in, a few frames later. The preparation batch
/// (`NativeResourcePreparationReadout`) of the call that makes something draw
/// with it says when. A material that nothing draws yet has its shader
/// compiled ahead, after all that is drawn, and no batch waits for that. A
/// shader that does not compose counts as failed there, its materials draw
/// with the standard shade stage, and the renderer's skipped ops name its file
/// and line.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeRenderResourceRequest {
    pub path: NativeUtf8Slice,
    pub filter: NativeTextureFilter,
    pub wrap: NativeTextureWrap,
    pub color_space: NativeTextureColorSpace,
    /// A shader's keywords, space separated: its own shader defs this
    /// variant compiles with. Each keyword set opens its own resource.
    pub shader_keywords: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeRenderResourceInfo {
    pub handle: NativeRenderResourceHandle,
    pub kind: NativeRenderResourceKind,
    pub byte_length: u32,
}

/// Dimensions of an already admitted texture; no downstream image parsing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeTextureResourceInfo {
    pub width: u32,
    pub height: u32,
}
pub type NativeReadTextureResourceInfo = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeRenderResourceHandle,
    *mut NativeTextureResourceInfo,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

/// A retained immutable sprite atlas assembled from one already-admitted
/// texture. The atlas owns frame metadata; texture bytes remain owned by the
/// RenderResource admission path.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSpriteAtlasHandle {
    pub value: u64,
}

/// A copied atlas identity returned by a sprite readout. This is deliberately
/// not an owning handle and cannot dispose the retained atlas.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSpriteAtlasReference {
    pub value: u64,
}

/// One bounded frame supplied while creating a retained sprite atlas.
/// `frame_id` is the stable selector used by sprite operations.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteAtlasFrame {
    pub frame_id: u32,
    pub uv_min: NativeVec2,
    pub uv_max: NativeVec2,
    pub has_size: bool,
    pub size: NativeVec2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteAtlasCreateRequest {
    pub texture: NativeRenderResourceHandle,
    /// Borrowed only for this direct call. Rust copies every frame before
    /// retaining the atlas.
    pub frames: *const NativeSpriteAtlasFrame,
    pub frames_len: usize,
}

/// A sprite appearance request that selects a frame from a retained atlas.
/// Other presentation fields intentionally mirror the existing low-level
/// sprite request so both paths use the same renderer projection.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteFromAtlasRequest {
    pub atlas: NativeSpriteAtlasHandle,
    pub frame_id: u32,
    pub pivot: NativeVec2,
    pub size: NativeVec2,
    pub billboard: NativeBillboardMode,
    pub size_mode: NativeSpriteSizeMode,
    pub render_order: i32,
    pub depth: NativeSpriteDepthPolicy,
    /// Linear RGBA multiplying the sprite's texture.
    pub tint: NativeColor,
    pub material: NativeSpriteMaterialDescriptor,
}

/// One sprite of a batch, in the batch object's space.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteBatchInstance {
    pub position: NativeVec3,
    /// Multiplies the frame's size; positive.
    pub scale: f32,
    pub frame_id: u32,
}

/// One appearance that draws many camera-facing sprites from a retained
/// atlas in one draw, created and disposed as a unit: vegetation, scatter or
/// a distant crowd. Every instance shares the presentation fields, which
/// mirror the atlas sprite request; sizes are in world units.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteBatchRequest {
    pub atlas: NativeSpriteAtlasHandle,
    /// Borrowed only for this direct call; Rust copies the instances.
    pub instances: *const NativeSpriteBatchInstance,
    pub instances_len: usize,
    pub pivot: NativeVec2,
    /// The size of a frame that has none of its own, before each instance's
    /// scale.
    pub size: NativeVec2,
    pub billboard: NativeBillboardMode,
    pub render_order: i32,
    pub depth: NativeSpriteDepthPolicy,
    /// Linear RGBA multiplying the sprites' texture.
    pub tint: NativeColor,
    pub material: NativeSpriteMaterialDescriptor,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteFrameUpdateRequest {
    pub appearance: NativeAppearanceHandle,
    pub frame_id: u32,
}

/// Renderer-neutral readout for an atlas-backed sprite appearance. UV and
/// optional presentation size are copied facts; backend resources remain
/// private to Engine.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpriteReadout {
    pub atlas: NativeSpriteAtlasReference,
    pub frame_id: u32,
    pub uv_min: NativeVec2,
    pub uv_max: NativeVec2,
    pub has_size: bool,
    pub size: NativeVec2,
}

/// Engine-owned playback identity for one atlas-backed appearance. The
/// generated C# owner must be disposed before either dependent appearance or
/// atlas is released.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSpritePlaybackHandle {
    pub value: u64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSpritePlaybackLoopMode {
    OneShot = 0,
    Loop = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSpritePlaybackState {
    Stopped = 0,
    Playing = 1,
    Paused = 2,
    Completed = 3,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSpritePlaybackControl {
    Start = 0,
    Pause = 1,
    Resume = 2,
    Stop = 3,
    Restart = 4,
}

/// One sequence entry. Repeated frame IDs are intentional and allow a caller
/// to express holds and non-linear layouts without changing atlas ownership.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackFrame {
    pub frame_id: u32,
    pub duration_seconds: f64,
}

/// A caller-defined marker crossed when playback enters `frame_index`.
/// Marker IDs are unique within one playback definition.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackMarker {
    pub marker_id: u64,
    pub frame_index: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackCreateRequest {
    pub appearance: NativeAppearanceHandle,
    pub atlas: NativeSpriteAtlasHandle,
    pub frames: *const NativeSpritePlaybackFrame,
    pub frames_len: usize,
    pub markers: *const NativeSpritePlaybackMarker,
    pub markers_len: usize,
    pub loop_mode: NativeSpritePlaybackLoopMode,
    pub playback_rate: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackControlRequest {
    pub playback: NativeSpritePlaybackHandle,
    pub control: NativeSpritePlaybackControl,
}

/// Selects the start of one admitted sequence entry without traversing time.
/// The index is never wrapped, and selection does not report marker crossings.
/// Stopped, playing, and paused state are preserved; selecting from completed
/// playback leaves it paused so an ordinary Resume can continue from the new
/// cursor.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackFrameSelectionRequest {
    pub playback: NativeSpritePlaybackHandle,
    pub frame_index: u32,
}

/// Advances through the exact Rust-admitted facts bound to the active
/// Product.Update callback. The product cannot supply or replace those facts;
/// replaying the operation in one admitted update is a no-op.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackAdvanceRequest {
    pub playback: NativeSpritePlaybackHandle,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackSampleRequest {
    pub playback: NativeSpritePlaybackHandle,
    pub elapsed_seconds: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpritePlaybackSample {
    pub frame_id: u32,
    pub frame_index: u32,
    pub elapsed_in_frame_seconds: f64,
    pub cycle: u64,
    pub completed: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackReadout {
    pub frame_id: u32,
    pub frame_index: u32,
    pub state: NativeSpritePlaybackState,
    pub elapsed_in_frame_seconds: f64,
    pub cycle: u64,
    pub revision: u64,
    pub completed: bool,
}

/// One immutable marker crossing, borrowed until the next Appearance call and
/// copied by generated C# before it returns.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpritePlaybackMarkerCrossing {
    pub marker_id: u64,
    pub frame_id: u32,
    pub frame_index: u32,
    pub cycle: u64,
    pub crossing_sequence: u64,
}

/// Copied advance result. `advanced` is false for paused/stopped/completed or
/// duplicate admitted updates. Marker storage remains valid until released.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpritePlaybackAdvanceResult {
    pub crossings: *const NativeSpritePlaybackMarkerCrossing,
    pub crossings_len: usize,
    pub readout: NativeSpritePlaybackReadout,
    pub advanced: bool,
}

/// A water surface on a blended material (the standard shader's `WATER`):
/// the view through it turns from `shallow_color` to `deep_color` (linear
/// RGB, times the material's colour and texture) by `e` every `depth_scale`
/// metres of water along the view ray, and turns opaque with it; foam
/// (white) covers the surface where the scene lies within `shoreline_width`
/// metres below it and the foam texture (the material shader's `TextureA`,
/// scrolled by `foam_scroll` repeats per second; rolling bands without one)
/// exceeds `foam_threshold` (0 to 1); steep sides and undersides do not
/// foam. The material's normal map, scrolled
/// by `normal_scroll_a`, and `ripple_texture` as a second normal map
/// (opened with a linear colour space) scrolled by `normal_scroll_b`,
/// ripple the surface (procedural ripples without either), read over the
/// ground every `wave_scale` metres (along the face of a steep side, the
/// second axis up) and scaled by the material's
/// `normal_scale`, with or without a normal map (0: a flat surface).
/// With `absorption_distance` or `refraction` above 0 the water reads a copy
/// of the opaque scene behind it: what shows through keeps
/// `absorption_color` of its light every `absorption_distance` metres of
/// water along the view ray, and shifts along the ripples' tilt by
/// `refraction` metres per metre of water. `depth_scale` 0 (the default) is
/// no water surface; the textures are 0 for none.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeMaterialWater {
    /// Linear RGBA: the water over shallow ground.
    pub shallow_color: NativeColor,
    /// Linear RGBA: the water over deep ground.
    pub deep_color: NativeColor,
    pub depth_scale: f32,
    pub shoreline_width: f32,
    pub foam_threshold: f32,
    pub foam_scroll: NativeVec2,
    pub normal_scroll_a: NativeVec2,
    pub normal_scroll_b: NativeVec2,
    pub wave_scale: f32,
    pub foam_texture: NativeRenderResourceReference,
    pub ripple_texture: NativeRenderResourceReference,
    /// Linear RGB, 0 to 1 (alpha unused): the share of each channel of the
    /// scene behind that survives `absorption_distance` metres of water.
    pub absorption_color: NativeColor,
    /// Metres; 0 (the default) absorbs nothing.
    pub absorption_distance: f32,
    /// 0 to 1; 0 (the default) does not refract.
    pub refraction: f32,
}

/// Renderer-neutral PBR-like material values. Texture handle zero means an
/// untextured material. The Engine resolves resource identity and validates
/// the resulting retained material descriptor.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMaterialRequest {
    /// The base colour, linear RGBA. The surface is it times `texture_tint` times the texture (an sRGB colour texture is decoded when opened), so one colour passed as both is squared.
    pub color: NativeColor,
    pub texture: NativeRenderResourceReference,
    pub roughness: f32,
    /// Linear RGBA multiplying `color` and the texture.
    pub texture_tint: NativeColor,
    /// Linear RGB, times `emission_intensity`.
    pub emission_color: NativeVec3,
    pub emission_intensity: f32,
    pub double_sided: bool,
    pub alpha_mode: NativeMaterialAlphaMode,
    pub alpha_cutoff: f32,
    /// 0 (dielectric) to 1 (metal).
    pub metalness: f32,
    /// A tangent-space normal map (x right, y up the image), opened with a
    /// linear colour space; 0 for none. Read through the base texture's uv.
    pub normal_map: NativeRenderResourceReference,
    /// Scales the normal map's x and y.
    pub normal_scale: f32,
    /// Blend the base texture and normal map from three axis planes by the
    /// surface normal, instead of reading the mesh uv; 0 for the mesh uv.
    /// Plane weights are |normal| to this power (1 or more): higher keeps
    /// each plane sharper, nearer box projection.
    pub triplanar_sharpness: f32,
    /// A product shader shading this material; a zero handle for the
    /// standard shade stage.
    pub shader: NativeMaterialShader,
    /// Repeats of the base texture and its normal, emission and occlusion
    /// maps per uv unit, or per mesh unit on the triplanar planes; a zero
    /// component repeats once.
    pub texture_scale: NativeVec2,
    /// Added to the scaled uv, in repeats.
    pub texture_offset: NativeVec2,
    /// Hide the texture's repetition by sampling it, and the normal map, as
    /// randomly offset and rotated hexagonal tiles blended together; 0 for
    /// ordinary repetition. Tile weights are raised to this power (1 or
    /// more): 1 blends widely and softens the texture, higher keeps each
    /// tile crisp with narrower transitions.
    pub stochastic_tiling: f32,
    /// Draw the base colour as it is: no lights, shadows or emission, and no
    /// map beyond the base texture (signage, UI in the world).
    pub unlit: bool,
    /// A texture multiplying the emission colour and intensity, opened as
    /// sRGB colour and read through the base texture's uv; 0 for none.
    pub emission_map: NativeRenderResourceReference,
    /// A texture whose red channel scales the ambient, hemisphere and sky
    /// light the surface takes (baked occlusion), opened with a linear
    /// colour space and read through the base texture's uv; 0 for none.
    pub occlusion_map: NativeRenderResourceReference,
    /// A packed occlusion, roughness, metalness texture (glTF's channels: R
    /// occlusion, G roughness, B metalness), opened with a linear colour
    /// space and read as the base texture is (mesh uv or triplanar, the same
    /// repeats and tiling). Its green multiplies `roughness` and its blue
    /// `metalness`; its red scales the ambient, hemisphere and sky light by
    /// `occlusion_strength`. 0 for none; a material takes this or
    /// `occlusion_map`, not both.
    pub orm_map: NativeRenderResourceReference,
    /// How far the occlusion of `occlusion_map` or `orm_map` darkens: 1
    /// applies it fully, 0.5 half way. 0 (the default) means 1.
    pub occlusion_strength: f32,
    /// Shade each triangle flat from its own plane, whatever normals the
    /// mesh carries, with no normal map: low-poly props read as faceted.
    pub flat_shading: bool,
    /// Stay dry under the scene's wetness (`CameraView.SetWetness`): shaded
    /// as on a dry day beside surfaces that wet, such as a sheltered sign or
    /// a waxed hull. False (the default) wets with the scene.
    pub keep_dry: bool,
    /// Sway in the scene's wind (`CameraView.SetWind`): how far each metre
    /// of a vertex's height above the part's origin leans with the wind at
    /// unit strength, in metres (a trunk, a stalk). 0 with `wind_flutter` 0
    /// (the default) stands still.
    pub wind_bend: f32,
    /// How far a vertex flutters at unit wind strength, in metres, times its
    /// colour's alpha (leaves, grass tips; the whole mesh without vertex
    /// colours).
    pub wind_flutter: f32,
    /// The height, in metres of the mesh's own, below which the part holds
    /// stiff: its lean grows with `height * height / (height + wind_bow)`, as
    /// a trunk bows. A tree's height suits it. 0 (the default) leans it
    /// straight, as a stalk of grass.
    pub wind_bow: f32,
    /// A water surface; needs `MaterialAlphaMode.Blend`.
    pub water: NativeMaterialWater,
    /// A blended material casts no shadow unless this is set: then its
    /// parts cast as opaque ones do.
    pub translucent_shadow: bool,
    /// Grass and flowers under snow (`CameraView.SetSnow`): scattered copies
    /// drawn with this material (vegetation fields, voxel scatter, scatter
    /// patches) sink toward their origin as deep as the snow lies, to a
    /// fifth of their height under a full cover, and pale toward the snow's
    /// colour; copies under a roof or a tree's crown (an ambient light's
    /// sky layer) keep their height and colour. Their shadows sink with
    /// the snow's amount. False (the default) stands as it is; other parts
    /// drawn with it are not moved.
    pub sinks_under_snow: bool,
    /// How copies of a billboard mesh drawn with it shade and sway as a
    /// sprite does; none (the default) for any other material.
    pub billboard: NativeMaterialBillboard,
    /// Reflect the scene: the roughness (0 to 1) up to which a surface
    /// mirrors the opaque scene by the renderer's screen-space march
    /// (`RendererSettings` `ScreenReflections`), fully below half of it and
    /// fading out toward it, so a roughness map limits it to the glossy
    /// texels. 0 (the default) reflects the sky and probes alone. A blended
    /// material with it is glass: its alpha does not thin what it reflects,
    /// on meshes and voxel volumes alike. Water reflects through its own
    /// stage. The march finds what the view shows; with `RayTracedReflections`
    /// a ray finds the rest, off-screen, behind the camera or on the far side
    /// of things.
    pub screen_reflection: f32,
    /// A leaf or needle surface; none (the default) for anything else.
    pub foliage: NativeMaterialFoliage,
    /// Thin glass refraction on a blended material (0 to 1; 0, the default,
    /// does not refract). Shifts the opaque scene behind the surface through
    /// its normal map and face angle as light passes through a thin pane
    /// (IOR `1 + 0.5 * refraction`, up to 1.5 at 1), rejecting foreground
    /// surfaces in front of the pane. Unused on opaque, masked or water
    /// materials.
    pub refraction: f32,
    /// Coloured sunlight let through a blended material's shadow (linear RGB,
    /// each 0 to 1): `(0, 0, 0)` (the default) lets `translucent_shadow`
    /// decide whether the material casts a dark shadow or none. A non-zero
    /// value casts a tinted sun shadow across shadow-map cascades, ray-traced
    /// shadows, ray-traced direct light, ray-traced global illumination and
    /// baked light probes (replacing opaque shadow casting on that material);
    /// on a textured material the base texture's RGB and alpha modulate the
    /// transmitted tint.
    pub shadow_transmission: NativeVec3,
}

/// Marks a leaf or needle surface: `leaves` true, and `transmission` the
/// share of the light falling on its far side that comes through, a channel
/// each (0 to 1), times the base colour. Sun behind a crown then glows
/// through it. A masked leaf keeps the share of a pixel it covers as it
/// shrinks with distance, where another masked surface loses its thin parts
/// to the cutoff.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeMaterialFoliage {
    pub leaves: bool,
    pub transmission: NativeVec3,
}

/// How a billboard copy lights: none (the default) makes the material no
/// billboard's. `Flat` takes the material's own surface, `Dome` a synthetic
/// sprite's dome over its frame, `NormalMap` the material's normal map as a
/// sprite reads one, `Height` a height in the normal map's slot, and
/// `ColorHeight` a height in the base texture's red.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeBillboardLighting {
    #[default]
    None = 0,
    Flat = 1,
    Dome = 2,
    NormalMap = 3,
    Height = 4,
    ColorHeight = 5,
}

/// A billboard material's sprite shading: `normal_strength` and `normal_bias`
/// as a sprite material's; `size`, the quad's width and height in metres;
/// the atlas frame's uv; whether its wind bend leans in whole texels; whether
/// it turns against the camera's heading (`CylindricalView`) rather than
/// toward the eye; and the share of the copy's own yaw it keeps, as a sprite
/// material's `authored_facing`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeMaterialBillboard {
    pub lighting: NativeBillboardLighting,
    pub normal_strength: f32,
    pub normal_bias: f32,
    pub size: NativeVec2,
    pub frame_min: NativeVec2,
    pub frame_max: NativeVec2,
    pub whole_texels: bool,
    pub heading: bool,
    pub authored_facing: f32,
}

/// A product shader resource (`.wgsl`, `NativeRenderResourceKind::Shader`),
/// the values it reads as `material.parameters[0..8]`, and two textures of
/// its own (`product_map_a`, `product_map_b`; 0 binds white; a water
/// material's foam and ripple textures take these slots).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeMaterialShader {
    pub shader: NativeRenderResourceReference,
    pub parameter_0: NativeVec4,
    pub parameter_1: NativeVec4,
    pub parameter_2: NativeVec4,
    pub parameter_3: NativeVec4,
    pub parameter_4: NativeVec4,
    pub parameter_5: NativeVec4,
    pub parameter_6: NativeVec4,
    pub parameter_7: NativeVec4,
    pub texture_a: NativeRenderResourceReference,
    pub texture_b: NativeRenderResourceReference,
    /// How far, in metres, the shader's `displace` stage may move a vertex
    /// from where the part's transform puts it: the parts drawn with the
    /// material cull, in the view and the shadows, by their bounds grown
    /// this far. Finite and non-negative; 0 (the default) culls by the
    /// mesh's bounds alone.
    pub displacement_bound: f32,
    /// Skinned meshes draw the material: the renderer makes the variants a
    /// skinned mesh draws it with (with and without vertex tangents) in the
    /// preparation batch of the call that makes the material, so
    /// `ReadResourcePreparation` reports that done only once a skinned part
    /// would draw at once. Without it, those variants are made when a
    /// skinned part first draws the material, and it waits for them.
    pub skinned: bool,
}

/// Projects one admitted authored material through Engine-owned catalog and
/// renderer mechanisms. The selected texture remains an Appearance resource;
/// Rust verifies it against the resolved authored texture hash.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredMaterialAppearanceRequest {
    pub catalog: NativeAuthoredCatalogHandle,
    pub material_id: NativeUtf8Slice,
    pub texture: NativeRenderResourceReference,
    /// A tangent-space normal map opened with a linear colour space; 0 for
    /// none. On a voxel surface it repeats or follows the atlas regions with
    /// the selected texture, so an atlas normal map shares its layout.
    pub normal_map: NativeRenderResourceReference,
    pub normal_scale: f32,
    /// Triplanar sharpness as in `NativeMaterialRequest`; 0 for the surface's
    /// tile coordinates. On a voxel surface the planes repeat or follow the
    /// atlas regions in the faces' texture bases, so axis-aligned faces keep
    /// their tiles.
    pub triplanar_sharpness: f32,
    /// A product shader shading the material, as in `NativeMaterialRequest`.
    pub shader: NativeMaterialShader,
    /// A water surface, as in `NativeMaterialRequest`; the authored material
    /// must blend.
    pub water: NativeMaterialWater,
    /// Thin glass refraction strength (`0..1`; `0` off), as in
    /// `NativeMaterialRequest`; the authored material must blend and not be
    /// water.
    pub refraction: f32,
}

/// A material blending voxel surface materials by a voxel mesh's terrain
/// layer weights (`Voxel.ConfigureTerrainLayers`): `base` is layer 0 and
/// `layers` (1 to 31) the next ones. Each pixel draws the four layers it
/// weighs most. The layers' textures are drawn at the largest one's size.
/// Each layer takes its material's texture, tiling, normal map, colour and
/// roughness as they are now; the new material keeps them while it lives.
/// Every material must be a voxel surface material; `base` gives the rest,
/// triplanar sharpness and emission included. An instance's own colour takes
/// the base's place, and the other layers' colours change by as much.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeTerrainLayerMaterialRequest {
    pub base: NativeMaterialHandle,
    pub layers: *const NativeMaterialHandle,
    pub layers_len: usize,
    /// The weights are raised to this power (1 or more) before they are
    /// normalized: 1 blends them as they are, higher narrows each transition.
    pub contrast: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMaterialUpdateRequest {
    pub material: NativeMaterialHandle,
    pub replacement: NativeMaterialRequest,
}

/// Depth for the cubes of a material: near the viewer the sides that show are
/// cut, one half cube deep, as `picture` says. A wall of 6.25 cm cubes has
/// rivets, planks and seams of 3 cm then. Only what is drawn is cut: what
/// stands, collides, breaks, is picked and is saved is the whole cubes.
///
/// `picture` is rows of text, the top one first, a character for a half cube:
/// `.` is cut and anything else (`#`, say) stays. It is laid on each flat
/// patch of cubes with the picture as a frame on a window: `border` of its
/// half cubes at each side, at most 8, keep to the patch's edges, and what is
/// between them is repeated. On walls it stands upright. So it follows what is
/// built, and a hole that is shot has the frame around it too. Materials with
/// equal requests share patches. `wear` is the share of the outer edges, 0 to
/// 1, that is chipped.
///
/// Materials drawn as cubes show it, in voxel scenes without terrain layers and
/// on voxel bodies, from when a presentation of them next takes its materials;
/// meshes the Engine makes of cubes (`NativeCubeMeshRequest`) do not. It is drawn as far away as
/// a half cube is two pixels wide or as wide as
/// `NativeRendererSettingsRequest::smallest_cube`, and the player can switch it
/// off (`surface_relief`). An empty picture takes it away.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCubeReliefRequest {
    pub material: NativeMaterialHandle,
    pub picture: NativeUtf8Slice,
    pub border: u32,
    pub wear: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePrimitiveAppearanceRequest {
    pub geometry: NativePrimitiveGeometry,
    pub wireframe: bool,
    /// Linear RGBA.
    pub color: NativeColor,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMeshGroup {
    pub material_slot: u32,
    pub start: u32,
    pub count: u32,
}

/// One Engine-owned material selected for a static mesh material slot.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMeshMaterialBinding {
    pub material_slot: u32,
    pub material: NativeMaterialHandle,
}

/// Immutable copied geometry with Engine-owned identity and explicit lifetime.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeMeshResourceHandle {
    pub value: u64,
}

/// Prepared Engine-owned spatial partition of one admitted mesh resource.
/// The source resource remains independently owned; each part is transferred
/// into a new mesh resource through the named take operation.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeMeshPartitionHandle {
    pub value: u64,
}

/// Selects a spatial partitioning operation over one retained mesh resource.
/// `origin` is the cell-grid origin and `cell_size` gives the positive cell
/// dimensions in source-mesh coordinates.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMeshPartitionRequest {
    pub source: NativeMeshResourceHandle,
    pub origin: NativeVec3,
    pub cell_size: NativeVec3,
    /// The mesh is cut off the update, on a worker that keeps its own
    /// reference to the source, so the source may be destroyed in the same
    /// call. The cut joins this call's preparation batch
    /// (`NativeResourcePreparationReadout`), and the partition's readout says
    /// `ready` once it is taken in, at the start of a later call. Parts taken
    /// from it are uploaded off the update too, joining the batch of the call
    /// that takes them.
    pub deferred: bool,
}

/// Copied count of parts currently represented by a prepared mesh partition.
/// Taking a part consumes that slot, but the count remains the stable number
/// of prepared slots for the partition.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeMeshPartitionReadout {
    pub part_count: u32,
    /// The parts can be taken: always for a partition cut in its call; for a
    /// deferred one once its cut is taken in. 0 parts until then.
    pub ready: bool,
}

/// A lighter mesh of a plant's `source`, for a middle level of detail or to
/// cast its shadow. The groups on `leaf_slots` keep the `leaves` share of
/// their cards (a card: triangles that share vertices), each grown to cover
/// for those dropped around it, and at least one wherever the plant has any;
/// the other groups are simplified to the `branches` share of their
/// triangles, as near as their shape allows. Shares are 0 to 1.
///
/// `cover` 0 keeps the leaves cut out by their texture. Above 0 it is the
/// share of a card that its leaves cover: the cards shrink to it, so a mesh
/// drawn with an opaque material shades as much, and it comes out as one
/// group on the source's first slot that is no leaf's, one draw.
///
/// The new mesh binds the source's materials and is independent of it. It is
/// made within the call, for tools and small plants. `deferred` makes and
/// uploads it on workers instead: the source may be destroyed in the same
/// call, what draws the mesh draws once it is ready, and it joins this call's
/// preparation batch (`NativeResourcePreparationReadout`). One that cannot be
/// made is a warning, and draws nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFoliageMeshRequest {
    pub source: NativeMeshResourceHandle,
    pub leaf_slots: *const u32,
    pub leaf_slots_len: usize,
    pub leaves: f32,
    pub branches: f32,
    pub cover: f32,
    pub deferred: bool,
}

/// A mesh made of cubes, for something that stands in many places: a tree, a
/// bush, a rock. `material_slots` has a slot for each cell of a grid of
/// `size`, x fastest, then y, then z, 0 for an empty one, and `states` a
/// state for each or nothing. An edge is 1 to 256 cells, or that many times
/// `step`.
///
/// It looks as a voxel body of the same cells does that is shown with the
/// same `materials`, `face_materials`, `see_through_slots`,
/// `corner_occlusion` and `texture_origin`, so a copy that breaks can become
/// that body where it stands. Every slot a visible cell has needs a binding.
/// A group's material slot in the mesh is its cells' own, but those of face
/// materials, which follow after the last bound one.
///
/// `foot` is the point of the grid that is the mesh's origin, which copies
/// stand on and turn about, in cells from its first corner. The body of a
/// copy stands `foot` times `cell_size` back from it, turned as the copy is.
///
/// `step` 2, 4 or 8 makes cubes of that many cells along each side, for the
/// meshes a field draws farther away: they stand where the finer cubes mostly
/// do, in the material that shows the most, and pictures keep their size.
/// 1 (or 0) is the cells as they are.
///
/// `relief` cuts the relief of its materials in, as a body near the viewer has
/// it: for the nearest of a field's meshes, or a copy that is about to become a
/// body. It is several times the triangles. Meshes of a wider `step`, and those
/// of more than 128 cells along an edge, have none.
///
/// It is made within the call, for tools and small things. `deferred` copies
/// the cells and makes the mesh on a worker, as
/// `NativeFoliageMeshRequest::deferred` does: no solid cell, or one that shows
/// without a live material, is a warning then and no error.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCubeMeshRequest {
    pub size: crate::NativeVoxelBodyCell,
    pub cell_size: f64,
    pub foot: crate::NativeVoxelBodyCell,
    pub material_slots: *const u32,
    pub material_slots_len: usize,
    pub states: *const u32,
    pub states_len: usize,
    pub materials: *const crate::NativeVoxelSceneMaterialBinding,
    pub materials_len: usize,
    pub face_materials: *const crate::NativeVoxelSceneFaceMaterialBinding,
    pub face_materials_len: usize,
    pub see_through_slots: *const u32,
    pub see_through_slots_len: usize,
    pub corner_occlusion: f32,
    pub texture_origin: crate::NativeVoxelAddress,
    pub step: u32,
    pub deferred: bool,
    pub relief: bool,
}

/// Selects one not-yet-consumed part from a prepared mesh partition.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMeshPartitionPartRequest {
    pub partition: NativeMeshPartitionHandle,
    pub index: u32,
}

/// Triangle streams are copied during this call. Groups must tile the indices;
/// bindings supply every used material slot. Empty UV/color streams omit those
/// attributes. The Engine bounds a fully attributed inline mesh to its named
/// admission budget before copying.
///
/// Vertex colours are linear RGBA, multiplying the slots' materials.
/// `layer_weights` gives each vertex the weights, 0 to 1, of four layers of
/// a terrain layer material (`create_terrain_layer_material`), which slots
/// bound to such a material blend by; the uvs are then the layers' tile
/// coordinates, and colours still tint. `layer_palette` names the layers
/// the four weights stand for, one to four of the material's 32 in the
/// order of the weights, so one mesh picks the layers it touches; empty
/// means layers 0 to 3. A layer the material lacks draws as its layer 0.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMeshResourceCreateRequest {
    pub positions: *const NativeVec3,
    pub positions_len: usize,
    pub normals: *const NativeVec3,
    pub normals_len: usize,
    pub uvs: *const NativeVec2,
    pub uvs_len: usize,
    /// Linear RGBA vertex colours, multiplying the slots' materials.
    pub colors: *const NativeColor,
    pub colors_len: usize,
    pub indices: *const u32,
    pub indices_len: usize,
    pub groups: *const NativeMeshGroup,
    pub groups_len: usize,
    pub bindings: *const NativeMeshMaterialBinding,
    pub bindings_len: usize,
    pub layer_weights: *const NativeVec4,
    pub layer_weights_len: usize,
    pub layer_palette: *const u32,
    pub layer_palette_len: usize,
    /// Copies of it in a vegetation layer stand upright and turn about the
    /// vertical to face the camera: `positions` are a quad, x across and y up
    /// from a copy's origin, and its material's `billboard` shades it. They
    /// cast no shadow.
    pub billboard: bool,
    /// The streams are still copied in this call, but the mesh is uploaded
    /// off the update, and what draws it draws once it is ready: it joins
    /// this call's preparation batch (`NativeResourcePreparationReadout`).
    pub deferred: bool,
    /// Four values per vertex that the Engine never reads, for a product
    /// shader: its shade stage reads them interpolated as
    /// `Surface.product_data`, zero for a mesh without. Empty or one per
    /// vertex; partitions carry them. Slots without a product shader ignore
    /// them.
    pub product_data: *const NativeVec4,
    pub product_data_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeStaticMeshAppearanceRequest {
    pub resource: NativeRenderResourceHandle,
    /// 1 packed streams LE v1, 2 v2, 3 v3.
    pub encoding: u32,
    pub vertex_count: u32,
    pub index_count: u32,
    pub positions_byte_offset: u32,
    pub normals_byte_offset: u32,
    pub uvs_byte_offset: u32,
    pub colors_byte_offset: u32,
    pub indices_byte_offset: u32,
    pub bounds_min: NativeVec3,
    pub bounds_max: NativeVec3,
    /// Linear RGBA: the plain material the mesh's slots draw with.
    pub color: NativeColor,
    pub groups: *const NativeMeshGroup,
    pub groups_len: usize,
}

/// Creates a retained visual-only static mesh from an inline `StaticMeshAsset`
/// JSON document already collected from product content.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeStaticMeshContentAppearanceRequest {
    pub path: NativeUtf8Slice,
    /// Linear RGBA: the plain material the mesh's slots draw with.
    pub color: NativeColor,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeStaticMeshMaterialUpdateRequest {
    pub appearance: NativeAppearanceHandle,
    pub bindings: *const NativeMeshMaterialBinding,
    pub bindings_len: usize,
}

/// Replaces the complete set of per-slot factors of one static mesh
/// appearance (base colour, texture tint, emission over the slot's material);
/// an empty set restores the materials' own. Appearances of one mesh each
/// carry their own set, so instances of one mesh tint apart with one material.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeStaticMeshMaterialFactorsRequest {
    pub appearance: NativeAppearanceHandle,
    pub factors: *const NativeMeshMaterialFactors,
    pub factors_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpriteAppearanceRequest {
    pub texture: NativeRenderResourceHandle,
    pub uv_min: NativeVec2,
    pub uv_max: NativeVec2,
    pub pivot: NativeVec2,
    pub size: NativeVec2,
    pub billboard: NativeBillboardMode,
    pub size_mode: NativeSpriteSizeMode,
    pub render_order: i32,
    pub depth: NativeSpriteDepthPolicy,
    /// Linear RGBA multiplying the sprite's texture.
    pub tint: NativeColor,
    pub material: NativeSpriteMaterialDescriptor,
}

/// One complete renderer-neutral product appearance fact.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAppearanceFact {
    pub object_id: u64,
    /// Optional parent object, retained or in the same batch. Both values
    /// identify product facts; renderer handles remain Engine-owned.
    pub has_parent_object: bool,
    pub parent_object_id: u64,
    pub transform: NativeTransform,
    pub appearance: NativeAppearanceHandle,
    pub visible: bool,
    pub layer: NativeRenderLayer,
    pub shadow_casting: NativeShadowCasting,
}

/// Bounded Engine-generated presentation facts. These are not renderer frame
/// data and do not reveal backend resources or canvas state.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePresentationReadout {
    pub retained_object_count: u32,
    pub appearance_count: u32,
    pub material_count: u32,
    pub resource_count: u32,
}

/// Renderer admission from an independently retained product content reference.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeRenderResourceContentRequest {
    pub content: NativeContentReferenceHandle,
    pub filter: NativeTextureFilter,
    pub wrap: NativeTextureWrap,
    pub color_space: NativeTextureColorSpace,
    /// As in `NativeRenderResourceRequest`.
    pub shader_keywords: NativeUtf8Slice,
    /// A texture is decoded and uploaded off the update, and what samples
    /// it draws once it is ready: it joins this call's preparation batch
    /// (`NativeResourcePreparationReadout`). Ignored for other resources; a
    /// shader is always compiled off the update
    /// (`NativeRenderResourceRequest`).
    pub deferred: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationContentRequest {
    pub content: NativeContentReferenceHandle,
    /// As in `NativeAnimatedMeshResourceRequest`. Ignored for clip packs,
    /// which draw nothing.
    pub deferred: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeStaticMeshContentReferenceRequest {
    pub content: NativeContentReferenceHandle,
    /// Linear RGBA: the plain material the mesh's slots draw with.
    pub color: NativeColor,
    /// The mesh is uploaded off the update, and its appearance draws once
    /// it is ready: it joins this call's preparation batch
    /// (`NativeResourcePreparationReadout`).
    pub deferred: bool,
}

/// How far the textures and meshes opened `deferred`, and the product
/// shaders of the materials made, are. Each product call that opens or makes
/// any is a batch, numbered in order; a batch is drawn once every texture,
/// mesh and shader in it is prepared and taken in, which happens at the
/// start of a later call, so every reading of the scene shows it from then
/// on. Until then what draws them draws nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeResourcePreparationReadout {
    /// Every batch numbered up to this one is drawn, or failed.
    pub completed_batch: u64,
    /// The latest batch: this call's, once it has opened a deferred
    /// resource. 0 before any.
    pub last_batch: u64,
    /// Deferred textures and meshes, and shader compiles, the renderer has
    /// not yet taken in, as of this call's start. A shader compiled ahead for
    /// a material that nothing draws yet counts here, and in no batch.
    pub pending_resources: u32,
    /// Deferred textures and meshes that could not be prepared, and shader
    /// compiles that did not compose; the renderer's skipped ops say why.
    /// What draws them draws as for a resource the renderer could not
    /// realize, and a material whose shader did not compose with the
    /// standard shade stage.
    pub failed_resources: u64,
}

/// Joint binding for one changed child object. The child's parent_object_id
/// selects the animated body. Its local transform uses glTF right-handed +Y-up
/// meters, relative to the named joint.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMeshJointAttachment {
    pub child_object_id: u64,
    pub joint: NativeUtf8Slice,
}

/// A batch of retained object changes. Each upsert is that object's complete
/// current fact, including its joint attachment if listed; objects not named
/// keep their retained values. Removing an absent object does nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAppearanceChangesRequest {
    pub upserts: *const NativeAppearanceFact,
    pub upserts_len: usize,
    pub removals: *const u64,
    pub removals_len: usize,
    pub attachments: *const NativeMeshJointAttachment,
    pub attachments_len: usize,
}
/// What an overlay item draws.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOverlayShape {
    /// From `a` to `b`.
    Segment = 0,
    /// Three short crossed lines `size` long at `a`.
    Marker = 1,
    /// The x, y and z axes, `size` long, of the frame at `a` turned by
    /// `rotation`, in red, green and blue.
    Axes = 2,
    /// A box at `a` with half extents `b`, turned by `rotation`.
    WireBox = 3,
    /// Three great circles about `a`, radius `size`.
    WireSphere = 4,
    /// A perspective frustum from `a` looking down its -z turned by
    /// `rotation`; `lens` is (vertical fov degrees, aspect, near, far).
    Frustum = 5,
    /// `text` facing the viewer, anchored at `a`.
    Label = 6,
}

/// The space an overlay item's values are in. `Model` and `Joint` name the
/// node published for `entity` (and for `Joint` its rig joint `joint`, as
/// drawn); `Camera` is the primary camera's space, where a viewmodel's
/// parts are placed.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOverlaySpace {
    World = 0,
    Model = 1,
    Joint = 2,
    Camera = 3,
}

/// One overlay item; `shape` says which values it reads. `on_top` draws it
/// over the scene instead of depth-tested against it. `color` is linear
/// RGBA.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOverlayItem {
    pub shape: NativeOverlayShape,
    pub space: NativeOverlaySpace,
    pub entity: u64,
    pub joint: u32,
    pub a: NativeVec3,
    pub b: NativeVec3,
    pub rotation: NativeQuat,
    pub size: f32,
    pub lens: NativeVec4,
    pub color: NativeColor,
    pub on_top: bool,
    pub text: NativeUtf8Slice,
}

/// How a landmark is found as drawn; `kind` says which values it reads.
/// Joints are rig joints of `entity`'s animated mesh (`ReadJoints` order).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeLandmarkKind {
    /// `point` in `space` (with `entity` and `joint` as an overlay item
    /// has them); `axis` (zero for none) and the pair's offset frame are the
    /// space's frame turned by `rotation`.
    At = 0,
    /// `amount` of the way from joint `joint` to joint `joint_b`.
    Between = 1,
    /// Past joint `joint_b` along its own bone, `amount` of the length from
    /// joint `joint` to it: a fingertip's pad.
    Beyond = 2,
    /// A palm's centre, `amount` of the way from the wrist `joint` to the
    /// middle finger's base `joint_c` and `depth` metres out, with the
    /// palm's normal across the index base `joint_b` and the pinky base
    /// `joint_d` as its axis, turned for a `left` hand.
    Palm = 3,
}

/// What a landmark pair's `from` axis is measured against.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeLandmarkAim {
    None = 0,
    /// The `to` landmark's axis.
    Axis = 1,
    /// The way from `from` to `to`.
    Point = 2,
    /// The way to the nearest point of the line through `to` along its
    /// axis.
    Line = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLandmark {
    pub kind: NativeLandmarkKind,
    pub space: NativeOverlaySpace,
    pub entity: u64,
    pub joint: u32,
    pub joint_b: u32,
    pub joint_c: u32,
    pub joint_d: u32,
    pub point: NativeVec3,
    pub rotation: NativeQuat,
    pub axis: NativeVec3,
    pub amount: f32,
    pub depth: f32,
    pub left: bool,
}

/// Two landmarks the renderer measures as drawn: their distance against
/// `tolerance` metres (0 leaves it unjudged) and, with an `aim`, the angle
/// of `from`'s axis against `angle_tolerance` degrees.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLandmarkPair {
    pub name: NativeUtf8Slice,
    pub from: NativeLandmark,
    pub to: NativeLandmark,
    pub tolerance: f32,
    pub aim: NativeLandmarkAim,
    pub angle_tolerance: f32,
}

/// Replaces the named overlay set: inspection drawing on the Debug layer,
/// drawn only while it is shown, and landmark pairs the renderer
/// measures as drawn. An empty set removes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOverlaySetRequest {
    pub name: NativeUtf8Slice,
    pub items: *const NativeOverlayItem,
    pub items_len: usize,
    pub pairs: *const NativeLandmarkPair,
    pub pairs_len: usize,
}
/// Shows or hides the product's overlay set of this name in a host started
/// with `--live-debug`, as `engine.inspect.overlay show|hide set NAME` does;
/// nothing in any other. The later of the two holds. The set may be
/// published before or after.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOverlaySetShowRequest {
    pub name: NativeUtf8Slice,
    pub shown: bool,
}

/// Which overlay set's landmark pairs to read.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLandmarkReadRequest {
    pub set: NativeUtf8Slice,
}

/// One landmark pair as the renderer last measured it: its judging and,
/// when `drawn` (both landmarks on something drawn), the distance in
/// metres, the angle in degrees when `has_angle`, whether it is `within`
/// tolerance, both ends in the world, and where `from` is from `to` along
/// `to`'s frame (x right, y up, z back). `name` borrows the result.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLandmarkMeasure {
    pub name: NativeUtf8Slice,
    pub tolerance: f32,
    pub aim: NativeLandmarkAim,
    pub angle_tolerance: f32,
    pub drawn: bool,
    pub within: bool,
    pub distance: f32,
    pub has_angle: bool,
    pub angle: f32,
    pub from: NativeVec3,
    pub to: NativeVec3,
    pub offset: NativeVec3,
}

/// A set's landmark pairs as the renderer last measured them, reported
/// before each product call: `measured` is false until the renderer has
/// measured a set of that name, `step` is the simulation step the measured
/// scene showed and `revision` the set's renderer revision. `pairs` points
/// into Graphics bridge storage until the next call on the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLandmarkReadResult {
    pub pairs: *const NativeLandmarkMeasure,
    pub pairs_len: usize,
    pub step: u64,
    pub revision: u64,
    pub measured: bool,
}

pub type NativeReadLandmarks = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeLandmarkReadRequest,
    *mut NativeLandmarkReadResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

pub type NativePublishOverlaySet = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeOverlaySetRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

pub type NativeShowOverlaySet = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeOverlaySetShowRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

pub type NativePublishAppearanceChanges = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeAppearanceChangesRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
