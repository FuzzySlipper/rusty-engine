use std::ffi::c_void;

use crate::*;

/// What a front brings where it is at full strength.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherBrings {
    /// Share of the sky its cloud covers.
    pub cover: f32,
    /// 0 a sheet, 1 heaped, 2 towering.
    pub kind: f32,
    /// Metres above the world's zero.
    pub base: f32,
    pub top: f32,
    /// How dark the cloud is underneath, 0 to 1.
    pub darkness: f32,
    /// Cover of high ice, 0 to 1.
    pub high: f32,
    /// Millimetres an hour over flat land: 1 is light rain, 5 heavy.
    pub rain: f32,
    /// How much a metre of its fog takes of the light (0.02: 150 metres can
    /// be seen through), and how high over the ground it stands. It thins out
    /// over the last 30 metres of that.
    pub fog: f32,
    pub fog_height: f32,
    /// Metres a second on top of the fair wind, the way the front goes. Below
    /// 0 it stills the air.
    pub gust: f32,
    /// Kelvin.
    pub warmth: f32,
}

/// A disc of weather on its way. Its points are the next `points` of the
/// request's: where its centre is at `born_hours` and every `step_hours`
/// after.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherFront {
    pub brings: NativeWeatherBrings,
    /// Metres.
    pub radius: f32,
    /// The share of the radius it is at full strength in.
    pub core: f32,
    pub born_hours: f64,
    pub step_hours: f64,
    pub points: u32,
}

/// Where a front's centre is (world x, z), and how strong it is there, 0 to
/// 1.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherPoint {
    pub x: f64,
    pub z: f64,
    pub strength: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWeatherFrontsRequest {
    pub fronts: *const NativeWeatherFront,
    pub fronts_len: usize,
    pub points: *const NativeWeatherPoint,
    pub points_len: usize,
}

/// The sky and air between the fronts.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherFair {
    pub cover: f32,
    pub kind: f32,
    /// Metres above the world's zero.
    pub base: f32,
    pub top: f32,
    pub high: f32,
    /// Metres a second over flat land (world x, z).
    pub wind: NativeVec2,
    /// Degrees Celsius at the world's zero; it is cooler higher up.
    pub temperature: f32,
    /// How thick the fog of a clear, still night grows in the valleys: 1 as
    /// it does, 0 none.
    pub valley_fog: f32,
}

/// The land the weather goes over: the mean height of each cell in metres
/// above the world's zero, along x and then along z. Past its edges, and
/// without any, the world is a flat sea.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWeatherLandRequest {
    /// The low corner of the first cell (world x, z).
    pub corner_x: f64,
    pub corner_z: f64,
    /// Metres; 512 to 1000 do.
    pub cell: f64,
    pub width: u32,
    pub depth: u32,
    pub heights: *const f32,
    pub heights_len: usize,
}

/// The hour it is, on the clock the fronts are laid down by (24 a day, the
/// sun highest at 12, any number of days on), and how many pass in a second
/// of presentation time.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherClock {
    pub hours: f64,
    pub hours_per_second: f64,
}

/// How the scene shows the weather.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherDrawing {
    /// Not drawn, the scene has its own cloud layer and wetness.
    pub drawn: bool,
    /// The spatial session whose world the weather is over: it stays in place
    /// as the session's origin moves. Without one the scene's zero is the
    /// world's.
    pub session: NativeOptionalSpatialSession,
    /// The linear colour of the fog on the land while the scene has no
    /// distance fog, whose colour it takes otherwise.
    pub fog_color: NativeVec3,
}

/// A place (world x, z).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherPlace {
    pub x: f64,
    pub z: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWeatherAskRequest {
    pub places: *const NativeWeatherPlace,
    pub places_len: usize,
    pub hours: f64,
}

/// The weather at a place and an hour.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherAir {
    /// Share of the sky low cloud covers.
    pub cover: f32,
    /// 0 a sheet, 1 heaped, 2 towering.
    pub kind: f32,
    /// Metres above the world's zero.
    pub base: f32,
    pub top: f32,
    pub darkness: f32,
    pub high: f32,
    /// Millimetres an hour of water, and the share of it that falls as snow:
    /// a millimetre of water is about a centimetre of snow.
    pub rain: f32,
    pub snow: f32,
    /// What falls here for 1 of the fronts' own over flat land.
    pub rain_share: f32,
    /// How much a metre of fog at the ground takes of the light, and the
    /// height above the world's zero it reaches.
    pub fog: f32,
    pub fog_top: f32,
    /// Metres a second near the ground (world x, z).
    pub wind: NativeVec2,
    /// Kelvin over the fair air at this height.
    pub warmth: f32,
    /// Degrees Celsius at the ground.
    pub temperature: f32,
    /// How wet the ground is, 0 to 1.
    pub wet: f32,
}

/// Borrowed until the next Weather call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWeatherAskResult {
    pub air: *const NativeWeatherAir,
    pub air_len: usize,
}

/// How the weather is getting on.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeWeatherReadout {
    /// Whether what the land does is worked out. `Ask` waits for it.
    pub land_ready: bool,
    /// Whether the scene draws the weather, and the hour it draws.
    pub drawn: bool,
    pub drawn_hours: f64,
    /// Milliseconds a worker took over the land, and over the maps drawn now.
    pub land_ms: f32,
    pub maps_ms: f32,
    /// Bytes kept of the land.
    pub land_bytes: u64,
}

pub type NativeSetWeatherFronts = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeWeatherFrontsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetWeatherFair = unsafe extern "C" fn(
    context: *mut c_void,
    fair: *const NativeWeatherFair,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetWeatherLand = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeWeatherLandRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetWeatherClock = unsafe extern "C" fn(
    context: *mut c_void,
    clock: *const NativeWeatherClock,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDrawWeatherAtOnce = unsafe extern "C" fn(
    context: *mut c_void,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetWeatherDrawing = unsafe extern "C" fn(
    context: *mut c_void,
    drawing: *const NativeWeatherDrawing,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeAskWeather = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeWeatherAskRequest,
    result: *mut NativeWeatherAskResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadWeather = unsafe extern "C" fn(
    context: *mut c_void,
    result: *mut NativeWeatherReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// The weather a product's fronts bring, as the hills shape it: more rain on
/// the slope that faces the wind and less behind the ridge, cloud over the
/// climb, fog in the valleys after a clear night, wet ground where it rained.
/// It follows from the fronts, the land and the hour alone, so any place can
/// be asked about at any hour, and nothing of it needs saving. Shown, the
/// scene's clouds, its wet ground and the fog on its land are drawn from it.
/// Places are in the world, not in a session's scene.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWeatherApi {
    pub context: *mut c_void,
    /// All the fronts there are, in place of those before: each that touches
    /// the parts of the world drawn or asked about at the hour of interest or
    /// in the 16 hours before it, which the ground is still wet from.
    pub set_fronts: NativeSetWeatherFronts,
    pub set_fair: NativeSetWeatherFair,
    /// A worker works out what the land does to the air, a second or more
    /// for a wide one. The weather is not drawn until then.
    pub set_land: NativeSetWeatherLand,
    /// Once, and again when the clock is set or runs at another pace.
    pub set_clock: NativeSetWeatherClock,
    /// Draws the weather as it is set by the end of this update as soon as a
    /// worker has made its maps, in place of going over to it in the 8 to 12
    /// seconds that new fronts, fair weather or land otherwise take to be
    /// seen: for weather that is set outright, as from a menu.
    pub draw_at_once: NativeDrawWeatherAtOnce,
    pub set_drawing: NativeSetWeatherDrawing,
    /// The weather at places, at one hour of the past, now, or to come. A
    /// thousand places take some milliseconds.
    pub ask: NativeAskWeather,
    pub read: NativeReadWeather,
}
