use std::ffi::c_void;

use crate::*;

/// An open sea: spectral waves the Engine evaluates for gameplay and draws,
/// from one description, at the world's own time.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NativeOceanHandle {
    pub value: u64,
}

/// Starting conditions to use as they are or to change.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOceanPreset {
    /// Small waves behind a headland, with a trace of swell.
    ShelteredBay = 0,
    /// Long swell under a light breeze.
    OpenSwell = 1,
    /// A gale over a long fetch with an older swell across it.
    RoughSea = 2,
}

/// What raises the waves, in metres and seconds. Directions are x and z.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeOceanConditions {
    /// The mean surface's height above the ocean's anchor.
    pub level: f32,
    /// The wind's velocity 10 m up: it blows toward this direction, and the
    /// wind's own waves follow it. A zero wind raises none.
    pub wind: NativeVec2,
    /// How far the wind has blown over open water. A sea stops growing with
    /// fetch once it is fully developed (about 170 km for a 10 m/s wind).
    pub fetch: f32,
    /// The significant height of a swell from elsewhere (0: none).
    pub swell_height: f32,
    /// The swell's peak period, 1 second or more.
    pub swell_period: f32,
    /// The direction the swell travels toward, of any length.
    pub swell_direction: NativeVec2,
    /// How far waves carry their water sideways: 1 for the motion of real
    /// waves, 0 for rounded crests, more for sharper ones.
    pub chop: f32,
}

/// A new ocean. Its seed and depth hold for its life; `depth` is the open
/// sea's, which sets how fast long waves travel. Its anchor stands at
/// `origin` in the scene, or with a `session` at the world point `anchor`
/// resolved into that session's frame, again after every world-origin
/// rebase; heights and a coast's coordinates are measured from it.
/// `start_seconds` is the sea time the ocean starts at: an ocean created with
/// the seed, depth, conditions and sea time of another has the same waves.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanCreateRequest {
    pub seed: u64,
    pub depth: f32,
    pub conditions: NativeOceanConditions,
    pub start_seconds: f64,
    pub session: NativeOptionalSpatialSession,
    pub anchor: NativeWorldOriginGlobalPosition,
    pub origin: NativeVec3,
}

/// Moves an ocean to new conditions over `seconds` (0: at once). Every wave
/// keeps its place and its timing; only its height changes. A change over a
/// time begins about half a second after this call, past the instants already
/// evaluated, so that nothing waits for its waves. One made while another
/// runs starts from the sea as it is then. The last one asked for waits while
/// the one before it has not begun, and while the sea is in the middle of
/// four already.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanConditionsRequest {
    pub ocean: NativeOceanHandle,
    pub conditions: NativeOceanConditions,
    pub seconds: f32,
}

/// What lies beyond a coast grid's outermost samples.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeOceanCoastBeyond {
    /// Over one spacing past the outermost samples the map gives way to an
    /// outer coast if set, otherwise open water of the ocean's depth.
    #[default]
    OpenSea = 0,
    /// Past the outermost samples, coordinates clamp to the nearest border
    /// sample, extending the edge's bed, shelter and share outward.
    ClampEdge = 1,
}

/// Gives an ocean the ground under it and the shelter around it: a grid of
/// `width` by `length` samples, `spacing` metres apart, x fastest, the first
/// at `corner` (x and z from the ocean's anchor). `bed` is each sample's
/// ground height above the anchor. `shelter` is 0 in the open to 1 behind
/// complete shelter (empty: open everywhere). Waves shrink over shallow
/// ground and behind shelter, long ones first. Low ground behind higher
/// ground stays dry until the mean level rises over the lowest way in from
/// the grid's edge. Past the samples, `beyond` decides whether the coast gives
/// way over one spacing (to the outer coast if set, else open sea) or clamps
/// to its border samples. A width or length of 0 takes the coast away.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanCoastRequest {
    pub ocean: NativeOceanHandle,
    pub corner: NativeVec2,
    pub spacing: f32,
    pub width: u32,
    pub length: u32,
    pub bed: *const f32,
    pub bed_len: usize,
    pub shelter: *const f32,
    pub shelter_len: usize,
    /// The sea's share of the water at each sample: 1 where it is the sea's,
    /// 0 where a river above its mouth or a lake has the surface, or dry
    /// inland where no sea is drawn (such as under a backdrop), and between
    /// them where the two mingle. The sea's waves die out toward 0, so it
    /// meets the other water level, and there is no sea at 0. Empty gives the
    /// sea all of it.
    pub share: *const f32,
    pub share_len: usize,
    /// What lies past the grid's outermost samples (`OpenSea` by default).
    pub beyond: NativeOceanCoastBeyond,
}

/// Asks for the water at scene points, at the time this call commits, or
/// `ahead` seconds after it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanSampleRequest {
    pub ocean: NativeOceanHandle,
    pub points: *const NativeVec3,
    pub points_len: usize,
    pub ahead: f32,
}

/// The water over or under one point. Heights are in the scene.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeOceanSample {
    /// Whether the point is in the water: under the surface, over the bed.
    pub submerged: bool,
    /// Whether there is water here at all: the surface stands over the bed.
    pub wet: bool,
    /// Whether the point is inside a dry space, such as a ship's hold. It is
    /// neither submerged nor wet then, and the other values are the sea's
    /// outside.
    pub dry: bool,
    /// Whether a coast gives this place's bed. Without one, `bed` is the open
    /// sea's.
    pub bed_known: bool,
    /// The sea's share of the water here (`OceanCoastRequest.Share`): 1 away
    /// from a coast.
    pub share: f32,
    pub surface: f32,
    pub bed: f32,
    /// Water between the surface and the bed (not negative).
    pub depth: f32,
    /// The surface's unit normal.
    pub normal: NativeVec3,
    /// The water's velocity at the point, or at the surface when the point is
    /// above it. Deep water moves less.
    pub velocity: NativeVec3,
    /// How squeezed the surface is: 1 at rest, near 0 in a breaking crest,
    /// below 0 where it folds over.
    pub compression: f32,
    /// How far, in metres, the water found lies from the point asked for:
    /// under a millimetre except in a fold.
    pub residual: f32,
    /// The sea time sampled.
    pub time: f64,
}

/// One sample per point, in order; borrowed until the next Ocean call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanSamplesResult {
    pub samples: *const NativeOceanSample,
    pub samples_len: usize,
}

/// Asks where a line from `origin` along `direction` (of any length) first
/// crosses the surface within `distance` metres, from above or below.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanRayRequest {
    pub ocean: NativeOceanHandle,
    pub origin: NativeVec3,
    pub direction: NativeVec3,
    pub distance: f32,
    pub ahead: f32,
}

/// Where a ray met the water; zeros when it met none.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeOceanRayHit {
    pub hit: bool,
    /// Whether the ray came up from under the surface.
    pub from_below: bool,
    pub distance: f32,
    pub point: NativeVec3,
    pub normal: NativeVec3,
    /// The water's velocity at the surface there.
    pub velocity: NativeVec3,
}

/// An ocean's state and what its evaluation has cost.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeOceanReadout {
    /// Where the anchor stands in the scene now.
    pub origin: NativeVec3,
    /// The sea time this call commits.
    pub time: f64,
    /// Raised by every change of conditions, as the sea takes it up.
    pub revision: u64,
    /// How far the latest change of conditions has come, 0 to 1.
    pub change: f32,
    /// The mean surface in the scene.
    pub level: f32,
    /// The open sea's significant wave height (0 until its waves are made).
    pub significant_height: f32,
    /// Instants of the sea evaluated so far, and the last one's cost.
    pub keyframes: u64,
    pub keyframe_microseconds: u64,
    /// Instants a call needed before the worker had them ready, and the time
    /// those calls spent waiting or evaluating.
    pub waited_keyframes: u64,
    pub waited_microseconds: u64,
    /// Memory the ocean's waves, instants and coast hold for gameplay.
    pub resident_bytes: u64,
}

pub type NativeOceanPresetConditions = unsafe extern "C" fn(
    context: *mut c_void,
    preset: NativeOceanPreset,
    result: *mut NativeOceanConditions,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeCreateOcean = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeOceanCreateRequest,
    result: *mut NativeOceanHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyOcean = unsafe extern "C" fn(
    context: *mut c_void,
    ocean: NativeOceanHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetOceanConditions = unsafe extern "C" fn(
    context: *mut c_void,
    request: NativeOceanConditionsRequest,
    readout: *mut NativeOceanReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetOceanCoast = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeOceanCoastRequest,
    readout: *mut NativeOceanReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetOceanOuterCoast = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeOceanCoastRequest,
    readout: *mut NativeOceanReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSampleOcean = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeOceanSampleRequest,
    result: *mut NativeOceanSamplesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeCastOceanRay = unsafe extern "C" fn(
    context: *mut c_void,
    request: NativeOceanRayRequest,
    result: *mut NativeOceanRayHit,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetOceanDryVolumes = unsafe extern "C" fn(
    *mut c_void,
    *const NativeOceanDryVolumesRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadOcean = unsafe extern "C" fn(
    context: *mut c_void,
    ocean: NativeOceanHandle,
    readout: *mut NativeOceanReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Oceans: the product sets the wind, the swell and the coast; the Engine
/// evaluates one sea at the world's time for samples, rays, floating bodies
/// and the renderer.
/// A space the sea stays out of: a box that may narrow toward its ends and
/// its floor, so it fits inside a hull's planking.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanDryVolume {
    pub center: NativeVec3,
    /// The box's own z runs along the hull, y up and x across.
    pub rotation: NativeQuat,
    pub half_extents: NativeVec3,
    /// The share of the width left at the -z end and at the +z end. Between
    /// them it follows a parabola from the whole width at the middle.
    pub ends: NativeVec2,
    /// The share of the width left at the floor, straight from the top.
    pub floor: f32,
}

/// Replaces the dry spaces that move with one published appearance object: the
/// inside of the hull it draws. Oceans have no water there, neither to
/// gameplay nor to the eye, however high the waves stand outside. Without an
/// object the volumes stand in the scene, as a dry dock does. No volumes takes
/// them away.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanDryVolumesRequest {
    pub has_object: bool,
    pub object_id: u64,
    pub volumes: *const NativeOceanDryVolume,
    pub volumes_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanApi {
    pub context: *mut c_void,
    pub preset_conditions: NativeOceanPresetConditions,
    pub create: NativeCreateOcean,
    pub destroy: NativeDestroyOcean,
    pub set_conditions: NativeSetOceanConditions,
    pub set_coast: NativeSetOceanCoast,
    /// Sets a coarse outer coast used beyond the fine `set_coast` grid's
    /// margin (or everywhere when no fine coast is set). Blended smoothly over
    /// one fine cell at the fine grid's edge. A width or length of 0 takes the
    /// outer coast away.
    pub set_outer_coast: NativeSetOceanOuterCoast,
    pub sample: NativeSampleOcean,
    pub cast_ray: NativeCastOceanRay,
    pub set_dry_volumes: NativeSetOceanDryVolumes,
    pub read: NativeReadOcean,
    pub preset_look: NativeOceanPresetLook,
    pub show: NativeShowOcean,
    pub hide: NativeHideOcean,
}
