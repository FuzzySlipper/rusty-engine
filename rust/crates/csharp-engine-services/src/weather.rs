//! The weather a product's fronts bring, as the hills shape it (#12356):
//! `svc_weather` asked at the places a product names, and drawn as a map
//! about the camera that a worker makes anew every few seconds.
//!
//! The scene has two weathers at a time and goes over from one to the next, so
//! the next pair begins with what the last one ends with. Nothing is kept
//! between them but cells already worked out.

use std::{
    ffi::c_void,
    sync::{mpsc, Arc, OnceLock},
    time::Instant,
};

use csharp_engine_abi::*;
use render_model::{EnvironmentOp, RenderDiff, WeatherCells, WeatherLevel, WeatherMapDescriptor};
use svc_weather::{Brings, Fair, Front, Ground, Land, Map, Point, Weather, Window};

use crate::{
    composition::borrowed_slice,
    operation_diagnostics::{serve, BorrowedResult},
    CsharpEngineServicesError,
};

/// Metres a cell of the map's levels, and the cells its windows move by.
const CELLS: [f64; WeatherCells::LEVELS] = [512.0, 2048.0];
const WINDOW_STEP: i64 = 16;
/// The seconds a pair is gone over in, less where so many hours would pass.
const PAIR_SECONDS: f64 = 4.0;
const LEAST_SECONDS: f64 = 0.5;
/// The milliseconds after which a call that works on a pair itself leaves the
/// rest to the next. Some rows are always made, about 2 ms of them.
const CALL_MS: f32 = 2.0;
const PAIR_HOURS: f64 = 0.25;
/// A clock this far, in hours, from what is drawn was set, not gone there.
const CLOCK_JUMP: f64 = 0.15;
/// A clock told again is the one it was within so many seconds.
const SAME_SECONDS: f64 = 0.1;
/// An eye this share of the finer level from its middle has jumped there.
const EYE_JUMP: f64 = 0.35;

/// A product's land, and what it does to the air. The maps and the answers
/// read the same.
struct Grounds {
    land: Option<Land>,
    ground: OnceLock<Option<Ground>>,
    took_ms: OnceLock<f32>,
}

impl Grounds {
    fn new(land: Option<Land>) -> Self {
        Self {
            land,
            ground: OnceLock::new(),
            took_ms: OnceLock::new(),
        }
    }

    /// Works it out, or waits for whoever does.
    fn ground(&self) -> Option<&Ground> {
        self.ground
            .get_or_init(|| self.land.as_ref().map(Ground::new))
            .as_ref()
    }

    fn work_out(&self) {
        let started = Instant::now();
        self.ground();
        let _ = self.took_ms.set(milliseconds(started));
    }
}

fn milliseconds(since: Instant) -> f32 {
    since.elapsed().as_secs_f32() * 1e3
}

/// What a product said of its weather.
#[derive(Clone)]
struct Told {
    fair: Fair,
    fronts: Arc<Vec<Front>>,
    grounds: Arc<Grounds>,
}

impl Default for Told {
    fn default() -> Self {
        Self {
            fair: Fair::default(),
            fronts: Arc::default(),
            grounds: Arc::new(Grounds::new(None)),
        }
    }
}

impl Told {
    fn weather(&self) -> Weather<'_> {
        Weather {
            fair: &self.fair,
            fronts: &self.fronts,
            ground: self.grounds.ground(),
        }
    }
}

type Maps = Arc<[Map; WeatherCells::LEVELS]>;

/// A pair to make, about a place in the world.
struct Ask {
    turn: u64,
    told: Told,
    eye: [f64; 2],
    /// What it begins with; without, the weather at its first hour.
    before: Option<Maps>,
    hours: [f64; 2],
    from: f64,
    to: f64,
}

/// Two weathers of the map, and when the first goes over into the second.
struct Pair {
    turn: u64,
    cells: Arc<WeatherCells>,
    windows: [Window; WeatherCells::LEVELS],
    last: Maps,
    hours: [f64; 2],
    from: f64,
    to: f64,
}

/// A pair being made, some rows of a map at a time.
struct Making {
    ask: Ask,
    windows: [Window; WeatherCells::LEVELS],
    /// Those of the first weather, then of the second if it is another.
    maps: Vec<Map>,
    worked_ms: f32,
}

impl Making {
    fn new(ask: Ask) -> Self {
        Self {
            windows: CELLS
                .map(|cell| Window::about(ask.eye, WeatherCells::SIDE, cell, WINDOW_STEP)),
            ask,
            maps: Vec::new(),
            worked_ms: 0.0,
        }
    }

    /// The next rows, and the pair with the last of them.
    fn go_on(&mut self) -> Option<Pair> {
        const LEVELS: usize = WeatherCells::LEVELS;
        let started = Instant::now();
        let ask = &self.ask;
        if self.maps.last().is_none_or(Map::is_whole) {
            let (weather, level) = (self.maps.len() / LEVELS, self.maps.len() % LEVELS);
            let map = Map::begin(self.windows[level], ask.hours[weather]);
            self.maps.push(map);
        }
        let at = self.maps.len() - 1;
        let before = ask.before.as_ref().filter(|_| at < LEVELS);
        let map = &mut self.maps[at];
        map.go_on(&ask.told.weather(), before.map(|maps| &maps[at]));
        let alike = ask.hours[0] == ask.hours[1] && ask.before.is_none();
        let maps = if alike { LEVELS } else { 2 * LEVELS };
        let whole = map.is_whole() && self.maps.len() == maps;
        self.worked_ms += milliseconds(started);
        whole.then(|| self.pair())
    }

    fn pair(&mut self) -> Pair {
        let started = Instant::now();
        let mut maps = std::mem::take(&mut self.maps).into_iter();
        let mut two = || {
            maps.next()
                .zip(maps.next())
                .map(|(fine, coarse)| [fine, coarse])
        };
        let first = Arc::new(two().expect("the first weather"));
        let last = two().map_or_else(|| first.clone(), Arc::new);
        let mut cells = WeatherCells::new([0, 1].map(|level: usize| [&first[level], &last[level]]));
        cells.worked_ms = self.worked_ms + milliseconds(started);
        let Ask {
            turn,
            hours,
            from,
            to,
            ..
        } = self.ask;
        Pair {
            turn,
            cells: Arc::new(cells),
            windows: self.windows,
            last,
            hours,
            from,
            to,
        }
    }
}

impl Pair {
    fn hours_at(&self, now: f64) -> f64 {
        let part = ((now - self.from) / (self.to - self.from)).clamp(0.0, 1.0);
        self.hours[0] + (self.hours[1] - self.hours[0]) * part
    }

    fn holds(&self, eye: [f64; 2]) -> bool {
        let window = &self.windows[0];
        let wide = window.side as f64 * window.cell;
        let from = window.from();
        (0..2).all(|axis| (eye[axis] - from[axis] - wide / 2.0).abs() < wide * EYE_JUMP)
    }
}

enum Job {
    Land(Arc<Grounds>),
    Pair(Box<Ask>),
}

/// Where the land and the maps are worked out.
enum Worker {
    /// A thread, which ends when this is dropped, after what it is at.
    Thread {
        jobs: mpsc::Sender<Job>,
        pairs: mpsc::Receiver<Pair>,
    },
    /// The product's calls, in a module without workers: the land in the one
    /// that sets it, and the pair on its way over those that follow.
    Calls(Option<Box<Making>>),
}

impl Worker {
    fn new(threads: bool) -> Result<Self, CsharpEngineServicesError> {
        if !threads {
            return Ok(Self::Calls(None));
        }
        let (jobs, asked) = mpsc::channel();
        let (made, pairs) = mpsc::channel();
        std::thread::Builder::new()
            .name("rusty-weather".to_owned())
            .spawn(move || {
                for job in asked {
                    match job {
                        Job::Land(grounds) => grounds.work_out(),
                        Job::Pair(ask) => {
                            let mut making = Making::new(*ask);
                            let pair = loop {
                                if let Some(pair) = making.go_on() {
                                    break pair;
                                }
                            };
                            if made.send(pair).is_err() {
                                return;
                            }
                        }
                    }
                }
            })
            .map_err(|error| {
                CsharpEngineServicesError::new(
                    "CSHARP_WEATHER",
                    format!("the weather's worker did not start: {error}"),
                )
            })?;
        Ok(Self::Thread { jobs, pairs })
    }

    fn take_on(&mut self, job: Job) {
        match (self, job) {
            // One that is gone has panicked, and said so.
            (Self::Thread { jobs, .. }, job) => drop(jobs.send(job)),
            (Self::Calls(_), Job::Land(grounds)) => grounds.work_out(),
            (Self::Calls(making), Job::Pair(ask)) => *making = Some(Box::new(Making::new(*ask))),
        }
    }

    /// The pair that has been made since the last call.
    fn made(&mut self) -> Option<Pair> {
        match self {
            Self::Thread { pairs, .. } => pairs.try_recv().ok(),
            Self::Calls(making) => {
                let started = Instant::now();
                while let Some(at) = making {
                    if let Some(pair) = at.go_on() {
                        *making = None;
                        return Some(pair);
                    }
                    if milliseconds(started) >= CALL_MS {
                        break;
                    }
                }
                None
            }
        }
    }
}

/// The hour it was at a presentation second.
#[derive(Clone, Copy, Default)]
struct Clock {
    hours: f64,
    per_second: f64,
    at: f64,
}

impl Clock {
    fn hours_at(&self, now: f64) -> f64 {
        self.hours + (now - self.at) * self.per_second
    }

    /// Whether it goes on as another does.
    fn goes_on(&self, other: &Self) -> bool {
        let off = (self.hours - other.hours_at(self.at)).abs();
        self.per_second == other.per_second && off <= SAME_SECONDS * self.per_second.abs()
    }

    fn pair_seconds(&self) -> f64 {
        (PAIR_HOURS / self.per_second.abs().max(1e-9)).clamp(LEAST_SECONDS, PAIR_SECONDS)
    }
}

#[derive(Default)]
pub(crate) struct RuntimeWeatherBridge {
    told: Told,
    clock: Clock,
    /// The clock set in the open call, which it is at the call's end.
    clock_set: Option<NativeWeatherClock>,
    show: Option<NativeWeatherDrawing>,
    worker: Option<Worker>,
    /// Does without a thread where one could be had.
    #[cfg(test)]
    in_calls: bool,
    /// Pairs of an earlier turn are of weather that was hidden.
    turn: u64,
    /// The pair on its way, and whether it is a new one or goes on from the
    /// one drawn. There is one at a time, however often the clock is set.
    asked: Option<bool>,
    /// Whether the weather drawn, and what goes on from it, is of a clock or
    /// a place that is no more, or is not to be gone over from.
    anew: bool,
    next: Option<Pair>,
    /// The pair the scene has, and the world origin it was put there by.
    drawn: Option<(Pair, [i64; 3])>,
    /// Whether the scene is to be told of it again.
    changed: bool,
    now: f64,
    borrowed: BorrowedResult,
}

impl RuntimeWeatherBridge {
    fn send(&mut self, job: Job) -> Result<(), CsharpEngineServicesError> {
        let threads = crate::job::WORKERS;
        #[cfg(test)]
        let threads = threads && !self.in_calls;
        let worker = match self.worker.take() {
            Some(worker) => worker,
            None => Worker::new(threads)?,
        };
        self.worker.insert(worker).take_on(job);
        Ok(())
    }

    /// As a call finishes, at presentation second `now`, with the primary
    /// view's eye in the scene and where a session's world origin is.
    pub(crate) fn settle(
        &mut self,
        now: f64,
        eye: Option<[f64; 3]>,
        origin: impl Fn(NativeSpatialSessionHandle) -> Option<[i64; 3]>,
    ) -> Result<Option<RenderDiff>, CsharpEngineServicesError> {
        self.now = now;
        if let Some(NativeWeatherClock {
            hours,
            hours_per_second,
        }) = self.clock_set.take()
        {
            let clock = Clock {
                hours,
                per_second: hours_per_second,
                at: now,
            };
            if !clock.goes_on(&self.clock) {
                self.anew = true;
                self.next = None;
            }
            self.clock = clock;
        }
        let Some(show) = self.show else {
            self.next = None;
            return Ok((self.drawn.take()).map(|_| drawing(None)));
        };
        let origin = match show.session.session {
            NativeSpatialSessionHandle { value: 0 } => [0; 3],
            // A session that ended leaves its weather where it was.
            session => origin(session)
                .or_else(|| self.drawn.as_ref().map(|(_, origin)| *origin))
                .unwrap_or_default(),
        };
        self.take_pairs(now);
        if let Some(eye) = eye {
            let eye = [0, 2].map(|axis| eye[axis] + origin[axis] as f64);
            self.ask_ahead(now, eye)?;
        }
        let Some((pair, placed)) = &mut self.drawn else {
            return Ok(None);
        };
        if !std::mem::take(&mut self.changed) && *placed == origin {
            return Ok(None);
        }
        *placed = origin;
        let zero = [0, 2].map(|axis| -origin[axis] as f64);
        let NativeVec3 { x, y, z } = show.fog_color;
        Ok(Some(drawing(Some(WeatherMapDescriptor {
            levels: [0, 1].map(|level: usize| WeatherLevel::new(&pair.windows[level], zero)),
            cells: pair.cells.clone(),
            ground: -origin[1] as f32,
            from: pair.from,
            to: pair.to,
            fog_color: [x, y, z],
        }))))
    }

    /// Takes in what the worker made, and goes on to the next pair as the one
    /// drawn ends, or at once to a new one.
    fn take_pairs(&mut self, now: f64) {
        let mut new = self.drawn.is_none();
        if let Some(worker) = &mut self.worker {
            // There is one on its way at a time.
            if let Some(pair) = worker.made() {
                let fresh = self.asked.take() == Some(true);
                if pair.turn == self.turn && (fresh || !self.anew) {
                    new |= fresh;
                    self.next = Some(pair);
                }
            }
        }
        let due = new || (self.drawn.as_ref()).is_some_and(|(drawn, _)| now >= drawn.to);
        if let Some(mut pair) = self.next.take_if(|_| due) {
            // One that came late takes its time all the same.
            let late = (now - pair.from).max(0.0);
            pair.from += late;
            pair.to += late;
            let placed = self.drawn.take().map_or([0; 3], |(_, placed)| placed);
            self.drawn = Some((pair, placed));
            self.changed = true;
        }
    }

    fn ask_ahead(&mut self, now: f64, eye: [f64; 2]) -> Result<(), CsharpEngineServicesError> {
        // A new one is on its way, and is judged when it is here.
        if self.asked == Some(true) {
            return Ok(());
        }
        let seconds = self.clock.pair_seconds();
        let drawn = self.drawn.as_ref().map(|(pair, _)| pair);
        let goes_on = drawn.filter(|pair| {
            let off = (self.clock.hours_at(now) - pair.hours_at(now)).abs();
            let may = CLOCK_JUMP + 2.0 * seconds * self.clock.per_second.abs();
            !self.anew && pair.holds(eye) && off < may
        });
        let (from, first, before) = match goes_on {
            Some(_) if self.asked.is_some() || self.next.is_some() => return Ok(()),
            Some(pair) => (pair.to.max(now), pair.hours[1], Some(pair.last.clone())),
            None => {
                self.anew = true;
                self.next = None;
                if self.asked.is_some() {
                    return Ok(());
                }
                self.anew = false;
                (now, self.clock.hours_at(now), None)
            }
        };
        self.asked = Some(before.is_none());
        let to = from + seconds;
        self.send(Job::Pair(Box::new(Ask {
            turn: self.turn,
            told: self.told.clone(),
            eye,
            before,
            hours: [first, self.clock.hours_at(to)],
            from,
            to,
        })))
    }

    fn set_fronts(
        &mut self,
        request: &NativeWeatherFrontsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let fronts =
            unsafe { borrowed_slice(request.fronts, request.fronts_len, "weather fronts")? };
        let mut points =
            unsafe { borrowed_slice(request.points, request.points_len, "weather points")? }.iter();
        let front = |front: &NativeWeatherFront| Front {
            brings: brings(&front.brings),
            radius: f64::from(front.radius),
            core: f64::from(front.core),
            born: front.born_hours,
            step: front.step_hours,
            points: (points.by_ref().take(front.points as usize))
                .map(|point| Point {
                    at: [point.x, point.z],
                    strength: f64::from(point.strength),
                })
                .collect(),
        };
        self.told.fronts = Arc::new(fronts.iter().map(front).collect());
        Ok(())
    }

    fn set_fair(&mut self, fair: &NativeWeatherFair) -> Result<(), CsharpEngineServicesError> {
        self.told.fair = Fair {
            cover: fair.cover.into(),
            kind: fair.kind.into(),
            base: fair.base.into(),
            top: fair.top.into(),
            high: fair.high.into(),
            wind: [fair.wind.x.into(), fair.wind.y.into()],
            temperature: fair.temperature.into(),
            valley_fog: fair.valley_fog.into(),
        };
        Ok(())
    }

    fn set_land(
        &mut self,
        request: &NativeWeatherLandRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let heights =
            unsafe { borrowed_slice(request.heights, request.heights_len, "weather land")? };
        let size = [request.width as usize, request.depth as usize];
        if size[0].checked_mul(size[1]) != Some(heights.len()) || request.cell <= 0.0 {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_WEATHER_LAND",
                format!(
                    "a land of {} by {} cells of {} m came with {} heights",
                    size[0],
                    size[1],
                    request.cell,
                    heights.len()
                ),
            ));
        }
        let land = (!heights.is_empty()).then(|| Land {
            corner: [request.corner_x, request.corner_z],
            cell: request.cell,
            size,
            height: heights.to_vec(),
        });
        let grounds = Arc::new(Grounds::new(land));
        self.told.grounds = grounds.clone();
        self.send(Job::Land(grounds))
    }

    fn set_clock(&mut self, clock: &NativeWeatherClock) -> Result<(), CsharpEngineServicesError> {
        self.clock_set = Some(*clock);
        Ok(())
    }

    /// The next pair asked for, once this call ends, is a new one.
    fn draw_at_once(&mut self) -> Result<(), CsharpEngineServicesError> {
        self.anew = true;
        self.next = None;
        Ok(())
    }

    fn set_drawing(
        &mut self,
        drawing: &NativeWeatherDrawing,
    ) -> Result<(), CsharpEngineServicesError> {
        self.show = drawing.drawn.then_some(*drawing);
        self.changed = true;
        if !drawing.drawn {
            self.turn += 1;
        }
        Ok(())
    }

    fn ask(
        &mut self,
        request: &NativeWeatherAskRequest,
    ) -> Result<NativeWeatherAskResult, CsharpEngineServicesError> {
        let places =
            unsafe { borrowed_slice(request.places, request.places_len, "weather places")? };
        let places: Vec<[f64; 2]> = places.iter().map(|place| [place.x, place.z]).collect();
        let airs = self.told.weather().airs(&places, request.hours);
        let air: Vec<NativeWeatherAir> = airs.iter().map(answered).collect();
        let result = NativeWeatherAskResult {
            air: air.as_ptr(),
            air_len: air.len(),
        };
        self.borrowed.hold(air);
        Ok(result)
    }

    fn read(&mut self) -> Result<NativeWeatherReadout, CsharpEngineServicesError> {
        let grounds = &self.told.grounds;
        let ground = grounds.ground.get().and_then(Option::as_ref);
        let drawn = self.drawn.as_ref().map(|(pair, _)| pair);
        Ok(NativeWeatherReadout {
            land_ready: grounds.land.is_none() || grounds.took_ms.get().is_some(),
            drawn: drawn.is_some(),
            drawn_hours: drawn.map_or(0.0, |pair| pair.hours_at(self.now)),
            land_ms: grounds.took_ms.get().copied().unwrap_or_default(),
            maps_ms: drawn.map_or(0.0, |pair| pair.cells.worked_ms),
            land_bytes: ground.map_or(0, |ground| ground.bytes() as u64),
        })
    }
}

fn drawing(map: Option<WeatherMapDescriptor>) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetWeatherMap { map })
}

fn brings(of: &NativeWeatherBrings) -> Brings {
    Brings {
        cover: of.cover.into(),
        kind: of.kind.into(),
        base: of.base.into(),
        top: of.top.into(),
        darkness: of.darkness.into(),
        high: of.high.into(),
        rain: of.rain.into(),
        fog: of.fog.into(),
        fog_height: of.fog_height.into(),
        gust: of.gust.into(),
        warmth: of.warmth.into(),
    }
}

fn answered(air: &svc_weather::Air) -> NativeWeatherAir {
    NativeWeatherAir {
        cover: air.cover as f32,
        kind: air.kind as f32,
        base: air.base as f32,
        top: air.top as f32,
        darkness: air.darkness as f32,
        high: air.high as f32,
        rain: air.rain as f32,
        snow: air.snow as f32,
        rain_share: air.rain_share as f32,
        fog: air.fog as f32,
        fog_top: air.fog_top as f32,
        wind: NativeVec2 {
            x: air.wind[0] as f32,
            y: air.wind[1] as f32,
        },
        warmth: air.warmth as f32,
        temperature: air.temperature as f32,
        wet: air.wet as f32,
    }
}

pub(crate) fn api(bridge: &mut RuntimeWeatherBridge) -> NativeWeatherApi {
    NativeWeatherApi {
        context: (bridge as *mut RuntimeWeatherBridge).cast(),
        set_fronts,
        set_fair,
        set_land,
        set_clock,
        draw_at_once,
        set_drawing,
        ask,
        read,
    }
}

unsafe extern "C" fn set_fronts(
    context: *mut c_void,
    request: *const NativeWeatherFrontsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeWeatherBridge| bridge.set_fronts(&*request),
    )
}

unsafe extern "C" fn set_fair(
    context: *mut c_void,
    request: *const NativeWeatherFair,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeWeatherBridge| bridge.set_fair(&*request),
    )
}

unsafe extern "C" fn set_land(
    context: *mut c_void,
    request: *const NativeWeatherLandRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeWeatherBridge| bridge.set_land(&*request),
    )
}

unsafe extern "C" fn set_clock(
    context: *mut c_void,
    request: *const NativeWeatherClock,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeWeatherBridge| bridge.set_clock(&*request),
    )
}

unsafe extern "C" fn draw_at_once(
    context: *mut c_void,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, &mut (), error, RuntimeWeatherBridge::draw_at_once)
}

unsafe extern "C" fn set_drawing(
    context: *mut c_void,
    request: *const NativeWeatherDrawing,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeWeatherBridge| bridge.set_drawing(&*request),
    )
}

unsafe extern "C" fn ask(
    context: *mut c_void,
    request: *const NativeWeatherAskRequest,
    result: *mut NativeWeatherAskResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeWeatherBridge| bridge.ask(&*request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    result: *mut NativeWeatherReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeWeatherBridge| bridge.read(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const EYE: Option<[f64; 3]> = Some([100.0, 2.0, -300.0]);

    fn over(value: u64) -> NativeWeatherDrawing {
        NativeWeatherDrawing {
            drawn: true,
            session: NativeOptionalSpatialSession {
                session: NativeSpatialSessionHandle { value },
            },
            ..Default::default()
        }
    }

    /// A ridge along z, and a day of rain that stands over it.
    fn raining() -> RuntimeWeatherBridge {
        let mut bridge = RuntimeWeatherBridge::default();
        let heights: Vec<f32> = (0..64 * 64)
            .map(|cell| 900.0 * (-(((cell % 64) as f32 - 32.0) / 5.0).powi(2)).exp())
            .collect();
        let land = NativeWeatherLandRequest {
            corner_x: -16_384.0,
            corner_z: -16_384.0,
            cell: 512.0,
            width: 64,
            depth: 64,
            heights: heights.as_ptr(),
            heights_len: heights.len(),
        };
        bridge.set_land(&land).expect("a land");
        let front = NativeWeatherFront {
            brings: NativeWeatherBrings {
                cover: 0.9,
                base: 900.0,
                top: 4000.0,
                rain: 4.0,
                ..Default::default()
            },
            radius: 1e6,
            core: 0.9,
            born_hours: 0.0,
            step_hours: 24.0,
            points: 2,
        };
        let points = [0.0, 100.0].map(|x| NativeWeatherPoint {
            x,
            z: 0.0,
            strength: 1.0,
        });
        let fronts = NativeWeatherFrontsRequest {
            fronts: &front,
            fronts_len: 1,
            points: points.as_ptr(),
            points_len: points.len(),
        };
        bridge.set_fronts(&fronts).expect("fronts");
        clock(&mut bridge, 12.0, 0.01);
        bridge
    }

    fn clock(bridge: &mut RuntimeWeatherBridge, hours: f64, hours_per_second: f64) {
        let clock = NativeWeatherClock {
            hours,
            hours_per_second,
        };
        bridge.set_clock(&clock).expect("a clock");
    }

    fn map(drawing: Option<RenderDiff>) -> Option<Option<WeatherMapDescriptor>> {
        match drawing {
            Some(RenderDiff::Environment(EnvironmentOp::SetWeatherMap { map })) => Some(map),
            _ => None,
        }
    }

    /// Calls at one presentation second until the worker has made what the
    /// scene is told of next.
    fn told(bridge: &mut RuntimeWeatherBridge, now: f64, origin: [i64; 3]) -> WeatherMapDescriptor {
        for _ in 0..30_000 {
            let drawing = bridge.settle(now, EYE, |_| Some(origin)).expect("settled");
            if let Some(map) = map(drawing) {
                return map.expect("a map");
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the worker made no map");
    }

    /// One field of the finer level, at the first weather and at the second.
    fn field(map: &WeatherMapDescriptor, field: render_model::WeatherField) -> [Vec<u32>; 2] {
        const LEVEL: usize = WeatherCells::SIDE * WeatherCells::SIDE;
        let words = &map.cells.words[field as usize * LEVEL..][..LEVEL];
        [0, 16].map(|half| words.iter().map(|word| word >> half & 0xffff).collect())
    }

    #[test]
    fn a_pair_begins_as_the_one_before_it_ended() {
        let mut bridge = raining();
        bridge.set_drawing(&over(0)).expect("shown");
        let first = told(&mut bridge, 10.0, [0; 3]);
        assert_eq!((first.from, first.to), (10.0, 14.0));
        // It stands until it is gone over.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let quiet = bridge.settle(13.9, EYE, |_| None).expect("settled");
        assert!(quiet.is_none());
        let second = told(&mut bridge, 14.0, [0; 3]);
        assert_eq!((second.from, second.to), (14.0, 18.0));
        for of in [
            render_model::WeatherField::Wet,
            render_model::WeatherField::Rain,
        ] {
            let [_, ended] = field(&first, of);
            let [begins, _] = field(&second, of);
            assert_eq!(ended, begins);
        }
        let read = bridge.read().expect("read");
        assert!(read.land_ready && read.drawn);
        assert!((read.drawn_hours - 12.04).abs() < 1e-6, "{read:?}");
    }

    #[test]
    fn without_a_thread_the_calls_make_the_same_maps_some_rows_at_a_time() {
        let maps = |in_calls: bool| {
            let mut bridge = RuntimeWeatherBridge {
                in_calls,
                ..raining()
            };
            // The land was given to a thread of its own.
            bridge.worker = None;
            bridge.set_drawing(&over(0)).expect("shown");
            let mut calls = 0;
            let first = loop {
                calls += 1;
                let drawing = bridge.settle(0.0, EYE, |_| None).expect("settled");
                if let Some(map) = map(drawing) {
                    break map.expect("a map");
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            };
            queued(&mut bridge, 0.5);
            let second = told(&mut bridge, 4.0, [0; 3]);
            (calls, [first, second].map(|map| map.cells.words.clone()))
        };
        let (calls, made) = maps(true);
        assert!(calls > 1, "one call made all of it");
        assert!(made == maps(false).1);
    }

    #[test]
    fn a_clock_that_is_set_is_drawn_at_once() {
        let mut bridge = raining();
        bridge.set_drawing(&over(0)).expect("shown");
        told(&mut bridge, 0.0, [0; 3]);
        clock(&mut bridge, 20.0, 0.0);
        let map = told(&mut bridge, 1.0, [0; 3]);
        assert_eq!(map.from, 1.0);
        assert_eq!(bridge.read().expect("read").drawn_hours, 20.0);
    }

    /// The fronts gone, over fair weather as good as without cloud.
    fn clears_up(bridge: &mut RuntimeWeatherBridge) {
        let none = NativeWeatherFrontsRequest {
            fronts: std::ptr::null(),
            fronts_len: 0,
            points: std::ptr::null(),
            points_len: 0,
        };
        bridge.set_fronts(&none).expect("no fronts");
        bridge
            .set_fair(&NativeWeatherFair::default())
            .expect("fair weather");
    }

    /// The most of a field at the first weather of a map and at the second.
    fn most(map: &WeatherMapDescriptor, of: render_model::WeatherField) -> [f32; 2] {
        field(map, of).map(|cells| cells.into_iter().max().unwrap_or(0) as f32 / 65_535.0)
    }

    #[test]
    fn weather_set_to_be_drawn_at_once_is() {
        use render_model::WeatherField::{Cover, Wet};
        // The clock standing and running, with the next pair on its way and
        // with it here, and told before the weather is set and after.
        for (pace, ahead, before) in [
            (0.0, false, false),
            (0.0, true, true),
            (0.01, false, true),
            (0.01, true, false),
        ] {
            let mut bridge = raining();
            clock(&mut bridge, 12.0, pace);
            bridge.set_drawing(&over(0)).expect("shown");
            let rain = told(&mut bridge, 0.0, [0; 3]);
            assert!(most(&rain, Cover)[1] > 0.5 && most(&rain, Wet)[1] > 0.5);
            if ahead {
                queued(&mut bridge, 0.5);
            } else {
                bridge.settle(0.5, EYE, |_| None).expect("settled");
            }
            if before {
                bridge.draw_at_once().expect("at once");
            }
            clears_up(&mut bridge);
            if !before {
                bridge.draw_at_once().expect("at once");
            }
            let clear = told(&mut bridge, 1.0, [0; 3]);
            assert_eq!(clear.from, 1.0);
            for of in [Cover, Wet] {
                assert_eq!(most(&clear, of), [0.0; 2], "{of:?}, {pace} hours a second");
            }
            // Once: what follows goes on from it.
            let next = told(&mut bridge, clear.to, [0; 3]);
            assert_eq!(next.from, clear.to);
        }
    }

    #[test]
    fn weather_set_with_each_call_is_drawn_all_the_same_and_the_last_soon_after() {
        use render_model::WeatherField::Cover;
        let mut bridge = raining();
        bridge.set_drawing(&over(0)).expect("shown");
        told(&mut bridge, 0.0, [0; 3]);
        let (mut call, mut maps) = (0, 0);
        while maps < 3 {
            call += 1;
            assert!(call < 30_000, "{maps} maps");
            bridge.draw_at_once().expect("at once");
            let drawing = (bridge.settle(f64::from(call) * 1e-3, EYE, |_| None)).expect("settled");
            maps += usize::from(drawing.is_some());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // A new pair of the rain is on its way as the sky clears.
        assert_eq!(bridge.asked, Some(true));
        clears_up(&mut bridge);
        bridge.draw_at_once().expect("at once");
        let now = f64::from(call) * 1e-3;
        let rain = told(&mut bridge, now, [0; 3]);
        assert!(most(&rain, Cover)[0] > 0.5);
        let clear = told(&mut bridge, now, [0; 3]);
        assert_eq!((clear.from, most(&clear, Cover)), (now, [0.0; 2]));
    }

    #[test]
    fn weather_that_is_only_set_is_gone_over_to() {
        use render_model::WeatherField::Cover;
        let mut bridge = raining();
        bridge.set_drawing(&over(0)).expect("shown");
        told(&mut bridge, 0.0, [0; 3]);
        queued(&mut bridge, 0.5);
        clears_up(&mut bridge);
        let still = told(&mut bridge, 4.0, [0; 3]);
        assert!(most(&still, Cover)[1] > 0.5);
        let over = told(&mut bridge, 8.0, [0; 3]);
        let [begins, ends] = most(&over, Cover);
        assert!(begins > 0.5 && ends == 0.0, "{begins} to {ends}");
    }

    /// Calls until the worker's next pair is here, and nothing is to be drawn
    /// yet.
    fn queued(bridge: &mut RuntimeWeatherBridge, now: f64) {
        for _ in 0..30_000 {
            let drawing = bridge.settle(now, EYE, |_| None).expect("settled");
            assert!(drawing.is_none());
            if bridge.next.is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the worker made no pair");
    }

    fn drawn_hours(bridge: &mut RuntimeWeatherBridge) -> f64 {
        bridge.read().expect("read").drawn_hours
    }

    #[test]
    fn a_clock_that_stops_or_goes_at_another_pace_is_drawn_so_at_once() {
        for ahead in [false, true] {
            let mut bridge = raining();
            bridge.set_drawing(&over(0)).expect("shown");
            told(&mut bridge, 0.0, [0; 3]);
            if ahead {
                queued(&mut bridge, 0.5);
            }
            clock(&mut bridge, 12.01, 0.0);
            let stopped = told(&mut bridge, 1.0, [0; 3]);
            assert_eq!(stopped.from, 1.0);
            for now in [1.0, 4.0, 5.0, 8.0, 9.0, 12.5] {
                bridge.settle(now, EYE, |_| None).expect("settled");
                assert_eq!(drawn_hours(&mut bridge), 12.01, "at {now} s");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            // On again, ten times as fast.
            clock(&mut bridge, 12.01, 0.1);
            let on = told(&mut bridge, 13.0, [0; 3]);
            assert_eq!((on.from, on.to), (13.0, 15.5));
            bridge.settle(14.0, EYE, |_| None).expect("settled");
            assert!((drawn_hours(&mut bridge) - 12.11).abs() < 1e-9);
            // A few minutes of the game's back.
            clock(&mut bridge, 12.05, 0.1);
            told(&mut bridge, 14.0, [0; 3]);
            assert!((drawn_hours(&mut bridge) - 12.05).abs() < 1e-9);
        }
    }

    #[test]
    fn a_clock_told_again_as_it_goes_changes_nothing() {
        let mut bridge = raining();
        bridge.set_drawing(&over(0)).expect("shown");
        told(&mut bridge, 0.0, [0; 3]);
        queued(&mut bridge, 0.5);
        for call in 1..100 {
            let now = 0.5 + f64::from(call) / 60.0;
            // As it was a frame ago.
            clock(&mut bridge, 12.0 + 0.01 * (now - 1.0 / 60.0), 0.01);
            let quiet = bridge.settle(now, EYE, |_| None).expect("settled");
            assert!(quiet.is_none() && bridge.next.is_some());
        }
    }

    #[test]
    fn a_clock_that_changes_with_each_call_is_drawn_all_the_same() {
        let mut bridge = raining();
        bridge.set_drawing(&over(0)).expect("shown");
        told(&mut bridge, 0.0, [0; 3]);
        let (mut call, mut maps) = (0, 0);
        while maps < 3 {
            call += 1;
            assert!(call < 30_000, "{maps} maps");
            let now = f64::from(call) * 1e-3;
            clock(&mut bridge, 12.0 + now, 0.0);
            let drawing = bridge.settle(now, EYE, |_| None).expect("settled");
            maps += usize::from(drawing.is_some());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn far_cells_are_what_a_question_there_is_answered() {
        let mut bridge = raining();
        // A narrow valley between two ridges, all in one cell of the far map.
        let heights: Vec<f32> = (0..64 * 64)
            .map(|cell| {
                if matches!(cell % 64, 32 | 35) {
                    1000.0
                } else {
                    0.0
                }
            })
            .collect();
        let land = NativeWeatherLandRequest {
            corner_x: 0.0,
            corner_z: 0.0,
            cell: 512.0,
            width: 64,
            depth: 64,
            heights: heights.as_ptr(),
            heights_len: heights.len(),
        };
        bridge.set_land(&land).expect("a land");
        let cold = NativeWeatherFair {
            temperature: 3.0,
            ..Default::default()
        };
        bridge.set_fair(&cold).expect("fair weather");
        clock(&mut bridge, 12.0, 0.0);
        bridge.set_drawing(&over(0)).expect("shown");
        let map = told(&mut bridge, 0.0, [0; 3]);
        const SIDE: usize = WeatherCells::SIDE;
        let window = Window::about([100.0, -300.0], SIDE, CELLS[1], WINDOW_STEP);
        let own = |at: [f64; 2]| {
            let [x, z] = [0, 1].map(|axis| (at[axis] / CELLS[1]) as i64 - window.corner[axis]);
            x as usize + z as usize * SIDE
        };
        for x in [8.5, 6.5, 9.5].map(|cell| cell * CELLS[1]) {
            let place = NativeWeatherPlace { x, z: 17_408.0 };
            let asked = bridge
                .ask(&NativeWeatherAskRequest {
                    places: &place,
                    places_len: 1,
                    hours: 12.0,
                })
                .expect("asked");
            let air = unsafe { *asked.air };
            let hard = 1.0 - (-air.rain / 5.0).exp();
            for (of, answer) in [
                (render_model::WeatherField::Wet, air.wet),
                (render_model::WeatherField::Rain, hard),
                (render_model::WeatherField::Cover, air.cover),
            ] {
                let field = (render_model::WeatherField::COUNT + of as usize) * SIDE * SIDE;
                let word = map.cells.words[field + own([x, place.z])];
                let drawn = (word & 0xffff) as f32 / 65_535.0;
                assert!(
                    (drawn - answer).abs() < 1e-4,
                    "{of:?} at {x}: {drawn}, {answer}"
                );
            }
        }
    }

    #[test]
    fn the_map_stays_over_its_land_as_the_origin_moves() {
        let mut bridge = raining();
        bridge.set_drawing(&over(7)).expect("shown");
        let first = told(&mut bridge, 0.0, [0; 3]);
        let moved = told(&mut bridge, 0.5, [1024, -256, 0]);
        assert!(Arc::ptr_eq(&first.cells, &moved.cells));
        let [x, z] = first.levels[0].corner;
        assert_eq!(moved.levels[0].corner, [x - 1024.0, z]);
        assert_eq!(moved.ground, 256.0);
    }

    #[test]
    fn hidden_weather_gives_the_scene_its_own_back_and_still_answers() {
        let mut bridge = raining();
        bridge.set_drawing(&over(0)).expect("shown");
        told(&mut bridge, 0.0, [0; 3]);
        (bridge.set_drawing(&NativeWeatherDrawing::default())).expect("hidden");
        let gone = bridge.settle(1.0, EYE, |_| None).expect("settled");
        assert_eq!(map(gone), Some(None));
        assert!(bridge
            .settle(2.0, EYE, |_| None)
            .expect("settled")
            .is_none());
        let places = [-2500.0, 4000.0].map(|x| NativeWeatherPlace { x, z: 0.0 });
        let asked = bridge
            .ask(&NativeWeatherAskRequest {
                places: places.as_ptr(),
                places_len: places.len(),
                hours: 12.0,
            })
            .expect("asked");
        let air = unsafe { std::slice::from_raw_parts(asked.air, asked.air_len) };
        assert!(air[0].rain > 1.5 * air[1].rain, "{air:?}");
    }

    #[test]
    fn a_land_short_of_heights_is_refused() {
        let heights = [0.0; 5];
        let land = NativeWeatherLandRequest {
            corner_x: 0.0,
            corner_z: 0.0,
            cell: 512.0,
            width: 2,
            depth: 3,
            heights: heights.as_ptr(),
            heights_len: heights.len(),
        };
        assert!(RuntimeWeatherBridge::default().set_land(&land).is_err());
    }
}
