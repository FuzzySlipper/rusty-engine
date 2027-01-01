//! Generated safe C# declarations for Engine-owned animated GLB presentation.
//!
//! Products select immutable admitted GLB content and presentation facts.  The
//! Engine retains resource, instance, graph and controller lifetime; the
//! renderer stays an implementation detail behind the generated API.

use crate::{
    NativeAppearanceHandle, NativeColor, NativeMeshMaterialBinding, NativeQuat,
    NativeRenderResourceHandle, NativeTransform, NativeUtf8Slice, NativeVec3,
};

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeAnimationInstanceHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeAnimationGraphHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeAnimationTransitionHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeAnimationControllerHandle {
    pub value: u64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAnimationLoopMode {
    Once = 0,
    Repeat = 1,
    PingPong = 2,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAnimationPlaybackKind {
    Play = 0,
    Stop = 1,
    Sample = 2,
    Pause = 3,
    Resume = 4,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAnimationParameterKind {
    Float = 0,
    Bool = 1,
    Trigger = 2,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAnimationMotionKind {
    Clip = 0,
    LinearBlend = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAnimationConditionKind {
    FloatGreaterThan = 0,
    FloatLessThanOrEqual = 1,
    BoolEquals = 2,
    TriggerSet = 3,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeAnimationTransitionMoment {
    #[default]
    None = 0,
    Started = 1,
    Completed = 2,
}

/// Inline copied UTF-8 text of an animation readout, cut at a character
/// boundary to its 96 bytes. It never borrows Rust storage.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeAnimationFeedbackText {
    pub len: u32,
    pub bytes: [u8; 96],
}

impl Default for NativeAnimationFeedbackText {
    fn default() -> Self {
        Self {
            len: 0,
            bytes: [0; 96],
        }
    }
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeAnimationRealizationFactKind {
    #[default]
    None = 0,
    /// An instance's clip played to its end.
    NaturalCompletion = 1,
    /// A mesh inspection's displayed-pose bounds.
    MeshInspection = 2,
}

/// Borrowed realization feedback: every retained fact. `facts` points into
/// Animation bridge storage and stays valid until the next call on the same
/// context; the generated managed binding copies it before returning.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationRealizationResult {
    pub facts: *const NativeAnimationRealizationFact,
    pub facts_len: usize,
    pub evicted_fact_count: u64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeAnimationRealizationFact {
    pub kind: NativeAnimationRealizationFactKind,
    pub fact_id: u64,
    pub object_id: u64,
    pub generation: u64,
    /// `NaturalCompletion`: the clip's id, cut to 96 bytes.
    pub clip: NativeAnimationFeedbackText,
    /// `MeshInspection`: the inspection's request.
    pub bounds_request: u32,
    /// Whether the mesh drew anything to measure.
    pub has_bounds: bool,
    pub bounds_min: crate::NativeVec3,
    pub bounds_max: crate::NativeVec3,
}

/// Immutable GLB selected from admitted product content during Create. The
/// Engine copies and validates its bytes before this direct call returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimatedMeshResourceRequest {
    pub path: NativeUtf8Slice,
    /// The renderer decodes and uploads the mesh off the update, and its
    /// instances draw once it is ready: it joins this call's preparation
    /// batch (`NativeResourcePreparationReadout`). The Engine still
    /// imports it in the call, so it is read, animated and posed at once.
    pub deferred: bool,
}

/// A separately-addressed immutable GLB containing animation clips. The
/// Engine copies, imports, and retains its rig metadata before this direct
/// call returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationClipPackResourceRequest {
    pub path: NativeUtf8Slice,
}

/// Attaches one admitted clip-pack GLB to an admitted primary animated mesh.
/// The Engine derives clips from the admitted pack bytes, validates the exact
/// assembled `AnimatedMeshAsset`, and only then retains the association.
///
/// Resource handles name Engine-imported rig metadata. Products retain only
/// their producer/license provenance policy; source and target hashes are
/// derived from the immutable admitted resources.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationClipPackAssociationRequest {
    pub primary_mesh: NativeRenderResourceHandle,
    pub clip_pack: NativeRenderResourceHandle,
    pub producer: NativeUtf8Slice,
    pub license: NativeUtf8Slice,
}

/// Fits one joint's translation in one clip of a pack associated with a
/// primary: each key `t` becomes `scale * t + offset`, per axis, as the
/// clip binds (a pelvis height and stride fitted to the primary's legs).
/// Made before an appearance or graph holds the primary, like the
/// association; a later fit of the same clip and joint replaces it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationClipTranslationFitRequest {
    pub primary_mesh: NativeRenderResourceHandle,
    pub clip_pack: NativeRenderResourceHandle,
    /// The clip's id in the pack.
    pub clip: NativeUtf8Slice,
    /// The joint's name.
    pub joint: NativeUtf8Slice,
    pub scale: NativeVec3,
    pub offset: NativeVec3,
}

/// How an animated appearance's Gaussian splats draw
/// (`docs/splat-characters.md`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSplatAppearanceRequest {
    pub appearance: NativeAppearanceHandle,
    /// Scales their colour in linear light: (1, 1, 1) draws them as baked;
    /// lower for a figure in shade.
    pub multiplier: NativeVec3,
    /// Draws the figure on a screen-pixel grid: drawn smooth, then cut into
    /// square blocks of this many output pixels on a grid anchored at the
    /// projection of the instance's origin, so the blocks hold their place
    /// on the figure as it or the camera moves. Each block is the
    /// coverage-weighted average of the figure under it, in display space.
    /// 0 draws it as it is; at most 16.
    pub pixel_grid: u32,
    /// The share of a block the figure must cover for the block to draw,
    /// above 0 and at most 1 (one half is a hard pixel-art edge); unread
    /// without a pixel grid.
    pub pixel_coverage: f32,
    /// Borrowed for this call: linear colours each block takes the nearest
    /// of by their sRGB values (alpha unread). None keeps the blocks' own
    /// colours; at most 256; needs a pixel grid.
    pub palette: *const NativeColor,
    pub palette_len: usize,
    /// Poses a second the instance's clips are posed at, their time stepping
    /// by whole steps of Engine time, so every figure at one rate steps on
    /// one beat; 0 poses at every call that moves time.
    pub pose_rate: f32,
    /// Lit by the world's lights per pixel where the Gaussians blend (the
    /// sun through its cascades, clustered lights, ambient light, the
    /// sky), the baked colour taken as the albedo; or unlit, as baked.
    pub lighting: NativeSplatLighting,
    /// Lit: the share of the baked colour kept however dark the light, 0
    /// to 1 (0: the scene's own ambient light is the floor).
    pub light_floor: f32,
    /// How it casts into shadow maps while its instance casts: not at all,
    /// as its own Gaussians (its silhouette), or as an ellipsoid per joint.
    pub shadow_caster: NativeSplatShadowCaster,
    /// Camera distance in metres where the splat layer begins fading out over
    /// a co-located base mesh (0, 0 disables distance fade).
    pub fade_near: f32,
    /// Camera distance in metres where the splat layer finishes fading out and
    /// is skipped completely (0 disables distance fade).
    pub fade_far: f32,
    /// Metres to pull splat depth testing and Hi-Z occlusion forward toward
    /// the camera in view space so surface splats sit cleanly over a
    /// full-surface base mesh without Z-fighting; 0 disables the bias. At
    /// most 0.5.
    pub surface_bias: f32,
    /// Close up: within `close_near` metres of the camera the surface bias
    /// is `close_bias` (at most 0.5), easing back to `surface_bias` by
    /// `close_far`, so near the camera the splats draw over their own base
    /// mesh, which only fills what they leave open. `close_far` 0 is off.
    pub close_near: f32,
    pub close_far: f32,
    pub close_bias: f32,
    /// Lit: each Gaussian's occlusion, roughness and metalness come from its
    /// `_ALBEDO` alpha byte (the high nibble occlusion, bits 3..1 roughness,
    /// bit 0 metal); otherwise occlusion 1, roughness 1, no metal.
    pub material: bool,
    /// Lit: how far each light's diffuse reaches past the terminator, 0 to
    /// 1, falling off smoothly as light reaches into skin and cloth; 0 is
    /// the plain cosine.
    pub diffuse_wrap: f32,
    /// How see-through the finished figure is, 0 to 1: 0 draws it as it is,
    /// 1 not at all. Above 0 the figure draws as it would opaque, its base
    /// mesh in its layer (lit as its splats are) and without its core, then
    /// is blended over the world at `1 - transparency`, writing no depth or
    /// motion.
    pub transparency: f32,
}

/// Tints one Gaussian group of an animation instance's splats
/// (`docs/splat-characters.md`): each Gaussian whose `_GROUP` is `group`
/// draws `lerp(baked, target, weight)`, before lighting, the pixel grid and
/// its palette, at its baked opacity. Other instances of the resource and
/// the instance's other Gaussians draw as they did. The tint holds until
/// changed; an instance tints at most 8 groups at once.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSplatGroupTintRequest {
    pub instance: NativeAnimationInstanceHandle,
    /// The `_GROUP` value of the Gaussians it tints, 1 to 255.
    pub group: u8,
    /// sRGB-encoded display colour, as `_COLOR`, 0 to 1 (alpha unread).
    pub target: NativeColor,
    /// 0 to 1; 0 clears the group's tint.
    pub weight: f32,
}

/// Chooses the colour set an animation instance's Gaussian splats draw
/// (`docs/splat-characters.md`): 0, the default, their `_COLOR` and
/// `_ALBEDO`; n the asset's `_COLOR_n` and `_ALBEDO_n`. Every instance of a
/// resource chooses its own, and shares everything else. A set the asset
/// does not have draws the base colours, with a warning. The choice holds
/// until changed.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSplatColorSetRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub set: u32,
}

/// Sets an animation instance's own value for a product shader: its
/// animated mesh's parts read it as `Surface.instance_parameter`, whatever
/// material each slot draws with, while other instances of the appearance
/// and the material read their own. Zero until set; it holds until set
/// again. Meant to change every update (a face's expression, a fade):
/// a changed value rewrites the instance's GPU part rows in place, and an
/// unchanged one sends nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeInstanceParameterRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub value: crate::NativeVec4,
}

/// How a splat appearance casts shadows.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSplatShadowCaster {
    /// It casts nothing.
    None = 0,
    /// Its Gaussians, cut where their alpha falls under 0.3: its own
    /// silhouette.
    Splats = 1,
    /// An ellipsoid around the Gaussians each joint carries: a smooth
    /// stand-in, cheap at any count.
    Ellipsoids = 2,
    /// Its matte inset core, the figure's own shape at a mesh's cost; a
    /// figure without a core casts nothing.
    Core = 3,
}

/// How a splat appearance's colour meets the world's light.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeSplatLighting {
    /// As baked, scaled by the multiplier.
    Unlit = 0,
    /// Lit per pixel by the world's lights.
    Lit = 1,
}

/// Adds an animated appearance to the ordinary Engine-owned appearance
/// snapshot. Its associated render resource must have been opened through
/// `OpenAnimatedMesh` during product Create.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimatedMeshAppearanceRequest {
    pub resource: NativeRenderResourceHandle,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimatedMeshInspectionRequest {
    pub appearance: NativeAppearanceHandle,
    pub wireframe: bool,
    pub matte: bool,
    pub bounds_request: u32,
}

/// Replaces the complete Engine-owned material selection for one animated
/// appearance. Bindings name importer-derived embedded GLB slots and retain
/// the selected Engine material handles for ordinary lifetime checks.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimatedMeshMaterialUpdateRequest {
    pub appearance: NativeAppearanceHandle,
    pub bindings: *const NativeMeshMaterialBinding,
    pub bindings_len: usize,
}

/// New factors for one embedded GLB material slot of one appearance. The
/// slot keeps its textures, maps and texture transforms: its base-colour
/// texture multiplies `base_color`, and its emissive texture multiplies the
/// emission.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMeshMaterialFactors {
    pub material_slot: u32,
    /// Replace the slot's `baseColorFactor` with `base_color` (linear RGBA,
    /// not negative; alpha 0 to 1).
    pub override_base_color: bool,
    /// Linear RGBA, not negative; alpha 0 to 1.
    pub base_color: NativeColor,
    /// Replace the slot's `emissiveFactor` (not negative) and emissive
    /// strength (finite, not negative).
    pub override_emission: bool,
    /// Linear RGB, not negative.
    pub emissive_factor: NativeVec3,
    pub emissive_strength: f32,
    /// Replace the slot's texture tint (the material's own without; a GLB
    /// slot's is 1) with `texture_tint`, which multiplies the colour.
    pub override_texture_tint: bool,
    /// Linear RGBA.
    pub texture_tint: NativeColor,
}

/// Replaces the complete set of factor overrides for one animated (GLB)
/// appearance; an empty set restores the GLB's own factors. Appearances of
/// one resource each carry their own set.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimatedMeshMaterialFactorsRequest {
    pub appearance: NativeAppearanceHandle,
    pub factors: *const NativeMeshMaterialFactors,
    pub factors_len: usize,
}

/// Retained instance identity tied to one product object and one animated
/// appearance. The object becomes renderer-visible only through the regular
/// complete appearance snapshot.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationInstanceRequest {
    pub appearance: NativeAppearanceHandle,
    pub object_id: u64,
}

/// Direct playback command for one retained animation instance. `Sample`
/// holds a normalized point in a clip; `Pause` and `Resume` retain the current
/// backend sample. `fade_seconds` is ignored for commands without a fade.
/// `Play` starts its clip at `normalized_time`, a fraction of the clip's
/// length (0 or more) that a looping clip wraps, also when it cross-fades in;
/// 0 starts at the beginning. Playing the clip already playing without
/// `restart` continues it where it is. A `normalized_time` that is not finite
/// is refused; one below 0 wraps, with a warning.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationPlaybackRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub kind: NativeAnimationPlaybackKind,
    pub clip: NativeUtf8Slice,
    pub loop_mode: NativeAnimationLoopMode,
    pub speed: f32,
    pub weight: f32,
    pub restart: bool,
    pub fade_seconds: f32,
    pub has_fade: bool,
    pub normalized_time: f32,
}

/// The space a pose value is given in: a joint's parent (`Local`), the
/// animated instance's own space (`Model`), or the scene (`World`).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePoseSpace {
    Local = 0,
    Model = 1,
    World = 2,
}

/// One joint's rotation, translation and/or scale over the evaluated pose,
/// mixed in by `weight` (0 to 1). `joint` indexes `ReadJoints`. A `Local`
/// value replaces the joint's local value, or with `additive` composes onto
/// it. A `Model` or `World` value places the joint there and its descendants
/// follow; the joint keeps its evaluated scale. `scale` (uniform, 0 or more)
/// is the joint's local scale in every space, applied after layers about the
/// joint as drawn, its descendants following: 0 collapses them into it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeJointOverride {
    pub joint: u32,
    pub space: NativePoseSpace,
    pub additive: bool,
    pub override_rotation: bool,
    pub rotation: NativeQuat,
    pub override_translation: bool,
    pub translation: NativeVec3,
    pub override_scale: bool,
    pub scale: f32,
    pub weight: f32,
}

/// One clip laid over an instance's playback at a time the product gives
/// (`SetLayers`), by `weight` (0 to 1). `clip` indexes `ReadClips`. A layer
/// changes only the joints and properties its clip has channels for:
/// `additive` false moves them toward the clip's values, true adds the
/// clip's change from its pose at `reference_time`. `time` and
/// `reference_time` are fractions of the clip when `normalized`, otherwise
/// seconds. `joint_weights_len` zero gives every joint the layer's weight;
/// otherwise the request's `joint_weights[joint_weights_start..]` name the
/// joints it changes (`ReadJoints` indices), each by its own weight.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationClipLayer {
    pub clip: u32,
    pub time: f32,
    pub normalized: bool,
    pub weight: f32,
    pub additive: bool,
    pub reference_time: f32,
    pub joint_weights_start: u32,
    pub joint_weights_len: u32,
}

/// One joint's weight in a clip layer, 0 to 1.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeAnimationJointWeight {
    pub joint: u32,
    pub weight: f32,
}

/// Replaces one instance's clip layers: laid in order over what it plays
/// (its playback or controller), before pose controls. An empty list clears
/// them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationLayersRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub layers: *const NativeAnimationClipLayer,
    pub layers_len: usize,
    pub joint_weights: *const NativeAnimationJointWeight,
    pub joint_weights_len: usize,
}

/// Rotates `root` and `mid` so `end` reaches `target`, bending toward
/// `pole`, mixed in by `weight`. `mid` descends from `root` and `end` from
/// `mid`. `space` is `Model` or `World`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeTwoBoneIk {
    pub root: u32,
    pub mid: u32,
    pub end: u32,
    pub space: NativePoseSpace,
    pub target: NativeVec3,
    pub pole: NativeVec3,
    pub weight: f32,
}

/// Whose roll a joint twist takes a share of: `to`'s relative to `from`
/// (`Follow`, a forearm twist joint taking part of the hand's roll), or
/// `from`'s own relative to its parent (`Counter`, an upper arm's twist joint
/// turned back against the arm that carries it, by a negative share).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeJointTwistKind {
    Follow = 0,
    Counter = 1,
}

/// Turns `joint` until it has rolled `share` of a roll since the clip pose,
/// about the line from `from` to `to`, after IK and overrides; `kind` says
/// whose roll. A turn inherited from a twist joint above it counts. The
/// joint's descendants follow it, except `to` and its own, which keep where
/// IK and overrides put them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeJointTwist {
    pub joint: u32,
    pub from: u32,
    pub to: u32,
    pub share: f32,
    pub kind: NativeJointTwistKind,
}

/// Replaces one instance's pose controls: two-bone IK, then joint overrides,
/// then twists, applied after its clips and before skinning. Empty lists
/// clear them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationPoseRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub two_bone_ik: *const NativeTwoBoneIk,
    pub two_bone_ik_len: usize,
    pub overrides: *const NativeJointOverride,
    pub overrides_len: usize,
    pub twists: *const NativeJointTwist,
    pub twists_len: usize,
}

/// One rig joint. Its position in `ReadJoints` is the index pose controls
/// use; `parent` is the parent joint's index, `u32::MAX` for a root. The
/// strings borrow the joint-info result; the safe SDK copies them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationJointInfo {
    pub id: NativeUtf8Slice,
    pub parent: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationJointInfoResult {
    pub joints: *const NativeAnimationJointInfo,
    pub joints_len: usize,
}

/// One evaluated joint, in the instance's space and in the scene.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeJointPose {
    pub model: NativeTransform,
    pub world: NativeTransform,
}

/// One two-bone IK chain of an evaluated pose, from the solve that ran: its
/// target and the end joint as drawn (after overrides and layers), in the
/// instance's space and in the scene. `shortfall` is the scene distance from
/// the end joint to the target; `straightened` is true when the target lay
/// beyond the chain's reach and the solve straightened the chain toward it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeIkChainReach {
    pub target_model: NativeVec3,
    pub target_world: NativeVec3,
    pub end_model: NativeVec3,
    pub end_world: NativeVec3,
    pub shortfall: f32,
    pub straightened: bool,
}

/// The pose the Engine evaluated and drew for the previous call, per joint
/// in `ReadJoints` order and per two-bone IK chain in the order the pose gave
/// them, with the instance's world placement and the Engine time it was
/// evaluated at. `reported` is false until the instance was first posed in
/// the published scene (the call after it was published). `joints` and
/// `ik_chains` point into Animation bridge storage until the next call on
/// the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationJointPoseResult {
    pub joints: *const NativeJointPose,
    pub joints_len: usize,
    pub ik_chains: *const NativeIkChainReach,
    pub ik_chains_len: usize,
    pub world: NativeTransform,
    pub seconds: f64,
    pub reported: bool,
}

/// Samples an animation instance's joints now, at simulation time and
/// without a renderer, through the evaluator the drawn pose comes from: `clip`
/// at `time`, blended toward `blend_clip` at `blend_time` by `blend_weight`
/// (0 to 1; ignored without a `blend_clip`), over the rest pose. Clips are
/// descriptor ids as playback names them; an empty `clip` with no
/// `blend_clip` samples the rest pose. `normalized` reads both times as
/// fractions of their clip's duration (as `Sample` playback does), otherwise
/// as seconds, clamped to the clip. With `apply_pose_controls` the
/// instance's `SetPose` controls (IK, overrides) and ragdoll layer apply
/// after the clips. `placement` places the instance in the scene for `World`
/// controls and the world joints. With `use_current_playback` the clip
/// fields are ignored: the instance samples what it plays, its direct
/// playback (under any fade) or the first controller driving it, at the time
/// this call advances to, which the renderer draws this call at. It must be
/// in the published scene. Nothing is retained or drawn.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationPoseSampleRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub clip: NativeUtf8Slice,
    pub time: f32,
    pub blend_clip: NativeUtf8Slice,
    pub blend_time: f32,
    pub blend_weight: f32,
    pub normalized: bool,
    pub placement: NativeTransform,
    pub apply_pose_controls: bool,
    pub use_current_playback: bool,
}

/// Samples an animated mesh resource's joints (an `OpenAnimatedMesh`
/// resource) as `NativeAnimationPoseSampleRequest` samples an instance's,
/// without an instance or pose controls.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationModelPoseSampleRequest {
    pub resource: NativeRenderResourceHandle,
    pub clip: NativeUtf8Slice,
    pub time: f32,
    pub blend_clip: NativeUtf8Slice,
    pub blend_time: f32,
    pub blend_weight: f32,
    pub normalized: bool,
    pub placement: NativeTransform,
}

/// The sampled joints in `ReadJoints` order, in the instance's space and in
/// the scene, as `ReadJointPose` reads a drawn pose. `joints` points into
/// Animation bridge storage until the next call on the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationPoseSampleResult {
    pub joints: *const NativeJointPose,
    pub joints_len: usize,
}

/// Starts a retained, explicitly assembled non-legacy animation graph.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationGraphCreateRequest {
    pub resource: NativeRenderResourceHandle,
    pub graph_id: NativeUtf8Slice,
    pub version: u32,
    pub initial_state_id: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationParameterDefinitionRequest {
    pub graph: NativeAnimationGraphHandle,
    pub parameter_id: NativeUtf8Slice,
    pub kind: NativeAnimationParameterKind,
    pub float_default_milli: i32,
    pub bool_default: bool,
}

/// A state either plays `clip_a` or linearly blends it with `clip_b` according
/// to `parameter_id`. All clip and parameter names are validated against the
/// admitted GLB and this graph when the controller is created.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationStateDefinitionRequest {
    pub graph: NativeAnimationGraphHandle,
    pub state_id: NativeUtf8Slice,
    pub motion_kind: NativeAnimationMotionKind,
    pub clip_a: NativeUtf8Slice,
    pub clip_b: NativeUtf8Slice,
    pub parameter_id: NativeUtf8Slice,
    pub minimum_milli: i32,
    pub maximum_milli: i32,
    pub speed_milli: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationTransitionDefinitionRequest {
    pub graph: NativeAnimationGraphHandle,
    pub transition_id: NativeUtf8Slice,
    pub from_state_id: NativeUtf8Slice,
    pub to_state_id: NativeUtf8Slice,
    pub priority: u32,
    pub duration_ticks: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationConditionDefinitionRequest {
    pub transition: NativeAnimationTransitionHandle,
    pub kind: NativeAnimationConditionKind,
    pub parameter_id: NativeUtf8Slice,
    pub threshold_milli: i32,
    pub bool_value: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationControllerCreateRequest {
    pub graph: NativeAnimationGraphHandle,
    pub instance: NativeAnimationInstanceHandle,
    pub tick_duration_millis: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationSetFloatRequest {
    pub controller: NativeAnimationControllerHandle,
    pub parameter_id: NativeUtf8Slice,
    pub value_milli: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationSetBoolRequest {
    pub controller: NativeAnimationControllerHandle,
    pub parameter_id: NativeUtf8Slice,
    pub value: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationFireTriggerRequest {
    pub controller: NativeAnimationControllerHandle,
    pub parameter_id: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationTickRequest {
    pub controller: NativeAnimationControllerHandle,
    pub tick: u64,
}

/// Bounded controller observation. State and clip indexes refer to the exact
/// insertion order supplied to this graph and to the admitted GLB's clip list;
/// `u32::MAX` denotes no secondary clip or no active transition.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeAnimationControllerReadout {
    pub state_index: u32,
    pub clip_a_index: u32,
    pub clip_b_index: u32,
    pub blend_weight_milli: i32,
    pub speed_milli: i32,
    pub revision: u64,
    pub controller_tick: u64,
    pub transition_from_state_index: u32,
    pub transition_to_state_index: u32,
    pub transition_elapsed_ticks: u32,
    pub transition_duration_ticks: u32,
    pub transition_moment: NativeAnimationTransitionMoment,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeAnimationReadout {
    pub admitted_meshes: u32,
    pub admitted_clip_packs: u32,
    pub retained_clip_pack_associations: u32,
    pub retained_instances: u32,
    pub retained_graphs: u32,
    pub retained_controllers: u32,
    pub pending_playback_commands: u32,
}

/// Copied facts from the Engine-admitted GLB, for editor framing and controls.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimatedMeshInfo {
    pub bounds_min: crate::NativeVec3,
    pub bounds_max: crate::NativeVec3,
    pub clip_count: u32,
    pub material_count: u32,
    pub joint_count: u32,
}

/// One clip a mesh plays: its own clips first, then each associated clip
/// pack's in association order. `clip_pack` is 0 for the mesh's own clips
/// and otherwise the pack's position in that order, from 1. A clip's
/// position in the list is the index clip layers name it by. Strings borrow
/// the clip-info result; the safe SDK copies them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationClipInfo {
    pub id: NativeUtf8Slice,
    pub name: NativeUtf8Slice,
    pub duration_seconds: f32,
    pub has_duration: bool,
    pub clip_pack: u32,
}

pub type NativeReadAnimatedMeshInfo = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeRenderResourceHandle,
    *mut NativeAnimatedMeshInfo,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationClipInfoResult {
    pub clips: *const NativeAnimationClipInfo,
    pub clips_len: usize,
}
pub type NativeReadAnimationClips = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeRenderResourceHandle,
    *mut NativeAnimationClipInfoResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
/// A mesh's or clip pack's `asset.extras` as its GLB has it: UTF-8 JSON,
/// empty when the file carries none. What an authoring tool wrote there is
/// its own; the Engine reads none of it.
pub type NativeReadAssetExtras = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeRenderResourceHandle,
    *mut crate::NativeByteResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAnimationJoints = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeRenderResourceHandle,
    *mut NativeAnimationJointInfoResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetAnimationPose = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeAnimationPoseRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
/// Points to find a model's nearest surface to: a GLB model resource
/// (`OpenAnimatedMesh`; its mesh nodes at rest, under their node
/// transforms), where it stands in the caller's space, and points in that
/// space. A point with no surface within `max_distance` finds none.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeModelSurfaceRequest {
    pub model: NativeRenderResourceHandle,
    pub placement: crate::NativeTransform,
    pub points: *const crate::NativeVec3,
    pub points_len: usize,
    pub max_distance: f32,
}

/// The model's surface nearest one point, in the caller's space.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeModelSurfacePoint {
    pub found: bool,
    pub point: crate::NativeVec3,
    /// The outward normal (by winding) of the triangle the point lies on.
    pub normal: crate::NativeVec3,
    pub distance: f32,
    /// The query point lies behind the surface there: inside a closed mesh.
    pub inside: bool,
}

/// One per point, in order; borrowed until the next Animation call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeModelSurfacePointsResult {
    pub points: *const NativeModelSurfacePoint,
    pub points_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeModelRay {
    pub origin: crate::NativeVec3,
    /// Any length but zero.
    pub direction: crate::NativeVec3,
}

/// Rays to meet a model's surface with: the model and its placement as a
/// surface request gives them, and rays in the caller's space, each reaching
/// `max_distance`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeModelRayRequest {
    pub model: NativeRenderResourceHandle,
    pub placement: crate::NativeTransform,
    pub rays: *const NativeModelRay,
    pub rays_len: usize,
    pub max_distance: f32,
}

/// Where one ray first meets the model's surface, in the caller's space.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeModelRayHit {
    pub hit: bool,
    pub point: crate::NativeVec3,
    /// The outward normal (by winding) of the triangle hit.
    pub normal: crate::NativeVec3,
    pub distance: f32,
    /// The ray met the triangle from behind: from inside a closed mesh.
    pub back_face: bool,
}

/// One per ray, in order; borrowed until the next Animation call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeModelRayHitsResult {
    pub hits: *const NativeModelRayHit,
    pub hits_len: usize,
}

pub type NativeQueryModelSurface = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeModelSurfaceRequest,
    *mut NativeModelSurfacePointsResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeCastModelRays = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeModelRayRequest,
    *mut NativeModelRayHitsResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAnimationJointPose = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeAnimationInstanceHandle,
    *mut NativeAnimationJointPoseResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSampleAnimationJointPose = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeAnimationPoseSampleRequest,
    *mut NativeAnimationPoseSampleResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSampleAnimationModelJointPose = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeAnimationModelPoseSampleRequest,
    *mut NativeAnimationPoseSampleResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
/// One morph target of an animated mesh: its name (the mesh's
/// `extras.targetNames`, or its position in its mesh). Its position in
/// `ReadMorphTargets` is its place in `SetMorphWeights`'s weights; that
/// weight goes to the target of this name in every mesh. The name borrows the
/// morph-target result; the safe SDK copies it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationMorphTarget {
    pub name: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationMorphTargetsResult {
    pub targets: *const NativeAnimationMorphTarget,
    pub targets_len: usize,
}

pub type NativeReadAnimationMorphTargets = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    NativeRenderResourceHandle,
    *mut NativeAnimationMorphTargetsResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

/// An instance's own morph target weights, in `ReadMorphTargets` order, over
/// what its clips and clip layers give: 0 is the mesh as modelled and 1 the
/// target's whole delta, and any finite weight is taken as given, negative or
/// past 1 as glTF allows. A target past the end keeps the clips' weight, or
/// without one the weight the mesh was authored at. `shares` is how much of
/// each target the weight takes: the target is drawn at
/// `clip + (weight - clip) * share`, so 0 leaves it to the clips and 1, which
/// a target past the end of `shares` has, takes it whole. A NaN or infinite
/// weight or share is refused. They replace the instance's last ones and move
/// its vertices before they are skinned. Both lists are borrowed for the call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAnimationMorphWeightsRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub weights: *const f32,
    pub weights_len: usize,
    pub shares: *const f32,
    pub shares_len: usize,
}

pub type NativeSetAnimationMorphWeights = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeAnimationMorphWeightsRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetAnimationLayers = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const NativeAnimationLayersRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
