//! The sound model playback and `Audio.QueryArrival` share: how loud and how
//! bright a sound arrives through a spatial session's collision.
//!
//! A sound reaches a point the louder of two ways. Straight through, it falls
//! off with distance and loses level and treble to the solid it crosses.
//! Through open air (a route over the session's air graph round the
//! solid), it falls off with the path's length, unfiltered. The listener's
//! space adds reverb by how enclosed it is. Solid are the session's collision
//! and the boxes its product made solid for sound; entity boxes take no part.

use std::sync::Arc;

use engine_spatial::{AirGraph, AirRoute, Enclosure, SoundSolids, SoundWalls, ENCLOSURE_METRES};
use render_presentation::AudioRolloff;
pub use render_presentation::OPEN_CUTOFF_HZ;

/// The collision a sound travels through.
pub use engine_spatial::VoxelCollisionScene as Scene;

/// What sound meets in a session as it stands: its collision, and the boxes its
/// product made solid for sound.
#[derive(Clone)]
pub struct Walls {
    pub scene: Arc<Scene>,
    pub solids: Arc<SoundSolids>,
}

impl Walls {
    pub fn read(&self) -> SoundWalls<'_> {
        SoundWalls {
            scene: &self.scene,
            solids: &self.solids,
        }
    }
}

/// The acoustic space playback hears through: what sound meets in a session,
/// its air graph, and how much reverb its spaces add.
#[derive(Clone)]
pub struct AcousticWorld {
    pub walls: Walls,
    pub air: crate::air::AirReader,
    pub reverb_level: f32,
}

/// Crossing any solid costs this much level.
pub const OCCLUSION_DECIBELS: f32 = 6.0;
/// And each metre of it this much more.
pub const OCCLUSION_DECIBELS_PER_METRE: f32 = 10.0;
/// The cutoff halves for each this many metres of solid crossed...
pub const CUTOFF_HALVING_METRES: f32 = 0.25;
/// ...down to this.
pub const FLOOR_CUTOFF_HZ: f32 = 250.0;
/// What a bang keeps of its treble falls as this many times the metres that a
/// corner takes it out of its way.
const CORNER_DULLS: f32 = 2.0;
/// A bang is far louder than it can be played, so solid and corners take only
/// this share of the decibels they would...
const QUIETS_BANG: f32 = 0.6;
/// ...and solid leaves it this many times the cutoff.
const SOLID_LEAVES_BANG: f32 = 2.0;
/// The most listener points one query answers.
pub const QUERY_POINTS: usize = 64;
/// How far either side of the straight line the two side rays of an
/// occluded measurement run, in metres.
const SIDE_RAY_METRES: f64 = 0.3;
/// Reverb feedback in the smallest and the largest enclosed spaces.
const SMALL_SPACE_FEEDBACK: f64 = 0.55;
const LARGE_SPACE_FEEDBACK: f64 = 0.92;

/// The way a sound reaches a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrivalPath {
    /// Beyond its range.
    Silent,
    /// Straight, through nothing.
    Open,
    /// Straight, through solid.
    Occluded,
    /// By an open path round the solid.
    Around,
}

/// The straight line from a source to a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Direct {
    pub distance: f64,
    /// The amplitude left after the solid crossed: one when nothing is.
    pub transmission: f32,
    /// The cutoff the solid leaves; `None` when nothing is crossed.
    pub low_pass_hz: Option<f32>,
    /// Rays cast to measure it.
    pub rays: u32,
}

/// How a sound arrives at one point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrival {
    pub path: ArrivalPath,
    /// The amplitude it arrives at, as playback plays it, before the
    /// source's own volume and its bus.
    pub gain: f32,
    /// What solid or corners left of that.
    pub transmission: f32,
    pub low_pass_hz: Option<f32>,
    /// The length of the path it takes.
    pub metres: f64,
    /// The open path, when it takes one.
    pub around: Option<AroundPath>,
}

/// An open path round solid, as an arrival reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AroundPath {
    pub metres: f64,
    /// A point about three metres along it from the sound.
    pub near_source: [f64; 3],
    /// A point about three metres back along it from where it is heard:
    /// the way it arrives.
    pub near_point: [f64; 3],
}

impl AroundPath {
    /// A route from the sound to the point.
    fn from_sound(route: &AirRoute) -> Self {
        Self {
            metres: route.metres,
            near_source: route.near_start(),
            near_point: route.near_end(),
        }
    }

    /// A route from the point to the sound.
    fn to_sound(route: &AirRoute) -> Self {
        Self {
            metres: route.metres,
            near_source: route.near_end(),
            near_point: route.near_start(),
        }
    }
}

/// The level and cutoff left after crossing `solid_metres` of solid.
pub fn transmission(solid_metres: f64) -> (f32, Option<f32>) {
    if solid_metres <= 0.0 {
        return (1.0, None);
    }
    let solid = solid_metres as f32;
    let decibels = OCCLUSION_DECIBELS + OCCLUSION_DECIBELS_PER_METRE * solid;
    let cutoff =
        (OPEN_CUTOFF_HZ * 0.5_f32.powf(solid / CUTOFF_HALVING_METRES)).max(FLOOR_CUTOFF_HZ);
    (10.0_f32.powf(-decibels / 20.0), Some(cutoff))
}

/// The level and cutoff left of a bang that goes `detour` metres out of its
/// way. Most sounds are lost over the length of a way round; one heard for
/// hundreds of metres is not, but a corner turns its bass better than its
/// treble, and none of it whole.
fn round_corners(detour: f64) -> (f32, Option<f32>) {
    let detour = detour.max(0.0) as f32;
    let cutoff = (OPEN_CUTOFF_HZ / (1.0 + CORNER_DULLS * detour)).max(FLOOR_CUTOFF_HZ);
    ((1.0 + detour).powf(-0.5 * QUIETS_BANG), Some(cutoff))
}

/// Measures the straight line from `source` to `point`. A clear centre ray
/// is the whole measurement; through solid, two side rays
/// [`SIDE_RAY_METRES`] either side join it and the three are averaged, so
/// a sound at a wall's edge is muffled by part rather than all at once.
pub fn direct(walls: SoundWalls<'_>, source: [f64; 3], point: [f64; 3]) -> Direct {
    let distance = length(sub(point, source));
    let centre = walls.solid_metres(source, point);
    if centre <= 0.0 {
        return Direct {
            distance,
            transmission: 1.0,
            low_pass_hz: None,
            rays: 1,
        };
    }
    let side = side(sub(point, source));
    let mut gains = 0.0;
    let mut log_cutoffs = 0.0;
    for solid in [
        centre,
        walls.solid_metres(add(source, side), add(point, side)),
        walls.solid_metres(sub(source, side), sub(point, side)),
    ] {
        let (gain, cutoff) = transmission(solid);
        gains += gain;
        log_cutoffs += cutoff.unwrap_or(OPEN_CUTOFF_HZ).ln();
    }
    let cutoff = (log_cutoffs / 3.0).exp();
    Direct {
        distance,
        transmission: gains / 3.0,
        low_pass_hz: (cutoff < OPEN_CUTOFF_HZ * 0.999).then_some(cutoff),
        rays: 3,
    }
}

/// How a sound with this range and rolloff arrives, from its straight line
/// and the open path to the point, if any. A `bang` loses by the corners it
/// goes round, too, and less in solid.
pub fn arrival(
    direct: &Direct,
    around: Option<AroundPath>,
    max_distance: f32,
    rolloff: AudioRolloff,
    bang: bool,
) -> Arrival {
    if direct.distance >= f64::from(max_distance) {
        return Arrival {
            path: ArrivalPath::Silent,
            gain: 0.0,
            transmission: 1.0,
            low_pass_hz: None,
            metres: direct.distance,
            around: None,
        };
    }
    let (transmission, low_pass_hz) = if bang {
        let cutoff = direct.low_pass_hz.map(|hertz| hertz * SOLID_LEAVES_BANG);
        (direct.transmission.powf(QUIETS_BANG), cutoff)
    } else {
        (direct.transmission, direct.low_pass_hz)
    };
    let straight = rolloff.gain(max_distance, direct.distance as f32) * transmission;
    if direct.low_pass_hz.is_none() && direct.transmission >= 1.0 {
        return Arrival {
            path: ArrivalPath::Open,
            gain: straight,
            transmission: 1.0,
            low_pass_hz: None,
            metres: direct.distance,
            around: None,
        };
    }
    if let Some(reach) = around {
        let (transmission, low_pass_hz) = if bang {
            round_corners(reach.metres - direct.distance)
        } else {
            (1.0, None)
        };
        let gain = rolloff.gain(max_distance, reach.metres as f32) * transmission;
        if gain > straight {
            return Arrival {
                path: ArrivalPath::Around,
                gain,
                transmission,
                low_pass_hz,
                metres: reach.metres,
                around: Some(reach),
            };
        }
    }
    Arrival {
        path: ArrivalPath::Occluded,
        gain: straight,
        transmission,
        low_pass_hz,
        metres: direct.distance,
        around: None,
    }
}

/// The reverb send and feedback a listener's space gives, `level` scaling
/// the send: none in the open, rising with how enclosed it is, ringing
/// longer as its walls are further off.
pub fn space_reverb(enclosure: Enclosure, level: f32) -> (f32, f64) {
    let size = (enclosure.mean_free_metres / ENCLOSURE_METRES).clamp(0.0, 1.0);
    (
        level * enclosure.closed as f32,
        SMALL_SPACE_FEEDBACK + (LARGE_SPACE_FEEDBACK - SMALL_SPACE_FEEDBACK) * size,
    )
}

/// What one query found.
pub struct QueryOutcome {
    pub arrivals: Vec<(Arrival, [f64; 3])>,
    pub cells_searched: u32,
    pub rays_cast: u32,
    /// The route met air not built, or not again since a change.
    pub truncated: bool,
}

/// How a sound made at `source` arrives at each of `points`, with the way
/// it arrives from at each. A route over `air` runs only when a point within
/// range is occluded. `bang` as for [`arrival`].
pub fn query(
    walls: SoundWalls<'_>,
    air: &AirGraph,
    source: [f64; 3],
    range: f32,
    rolloff: AudioRolloff,
    bang: bool,
    points: &[[f64; 3]],
) -> QueryOutcome {
    let directs: Vec<Direct> = points
        .iter()
        .map(|point| {
            if length(sub(*point, source)) >= f64::from(range) {
                // Out of range is silent however it would go.
                Direct {
                    distance: length(sub(*point, source)),
                    transmission: 1.0,
                    low_pass_hz: None,
                    rays: 0,
                }
            } else {
                direct(walls, source, *point)
            }
        })
        .collect();
    let rays: u32 = directs.iter().map(|direct| direct.rays).sum();
    let occluded: Vec<usize> = directs
        .iter()
        .enumerate()
        .filter(|(_, direct)| direct.distance < f64::from(range) && direct.transmission < 1.0)
        .map(|(index, _)| index)
        .collect();
    let targets: Vec<[f64; 3]> = occluded.iter().map(|index| points[*index]).collect();
    let routes =
        (!targets.is_empty()).then(|| air.route(walls, source, &targets, f64::from(range)));
    let mut around = vec![None; points.len()];
    if let Some(routes) = &routes {
        for (index, route) in occluded.iter().zip(&routes.routes) {
            around[*index] = route.as_ref().ok().map(AroundPath::from_sound);
        }
    }
    let arrivals = directs
        .iter()
        .zip(around)
        .map(|(direct, around)| {
            let arrival = arrival(direct, around, range, rolloff, bang);
            let from = arrival.around.map_or(source, |path| path.near_point);
            (arrival, from)
        })
        .collect();
    QueryOutcome {
        arrivals,
        cells_searched: routes
            .as_ref()
            .map_or(0, |routes| routes.ports_settled + routes.cells_marched),
        rays_cast: rays,
        truncated: routes.as_ref().is_some_and(|routes| {
            routes.incomplete
                || routes
                    .routes
                    .iter()
                    .any(|route| route == &Err(engine_spatial::AirRouteFailure::NotBuilt))
        }),
    }
}

/// How one playing sound is heard: where from, and what is left of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heard {
    /// Where an open path makes it heard from: the listener moved along the
    /// way the path leaves it by the path's length. `None` hears it at its
    /// emitter.
    pub heard_at: Option<[f32; 3]>,
    pub transmission: f32,
    pub low_pass_hz: Option<f32>,
    pub path: ArrivalPath,
}

/// One playing spatial sound to hear.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sounding {
    pub position: [f32; 3],
    pub max_distance: f32,
    pub rolloff: AudioRolloff,
    /// It is a charge that went off ([`arrival`]).
    pub bang: bool,
}

/// The listener's side of playback acoustics: routes from the listener to
/// its occluded sounds over the session's air graph, found on a worker
/// thread off the update and kept while nothing they were found from
/// changes, and the listener's space. Sounds are heard by the latest routes
/// found.
#[derive(Default)]
pub struct ListenerAcoustics {
    routes: Option<Routes>,
    worker: Option<RouteWorker>,
    /// Routes were asked of the worker and have not come back.
    routing: bool,
    space: Option<(WallsKey, [i64; 3], Enclosure)>,
}

/// A sound by its air cell and the bits of its range.
type RouteSound = ([i64; 3], u32);

/// Routes from the listener, by each occluded sound's air cell and range.
struct Routes {
    key: RouteKey,
    around: std::collections::HashMap<RouteSound, Option<AroundPath>>,
}

/// What a set of listener routes was found from: the walls and graph, and
/// the air cells of the listener and of each occluded sound.
#[derive(Debug, Clone, PartialEq)]
struct RouteKey {
    walls: WallsKey,
    air: u64,
    listener: [i64; 3],
    sounds: Vec<RouteSound>,
}

struct RouteJob {
    key: RouteKey,
    walls: Walls,
    air: Arc<AirGraph>,
    listener: [f64; 3],
    targets: Vec<[f64; 3]>,
}

impl RouteJob {
    fn run(self) -> Routes {
        let range = self
            .key
            .sounds
            .iter()
            .map(|(_, range)| f64::from(f32::from_bits(*range)))
            .fold(0.0, f64::max);
        let routes = self
            .air
            .route(self.walls.read(), self.listener, &self.targets, range);
        Routes {
            around: self
                .key
                .sounds
                .iter()
                .copied()
                .zip(
                    routes
                        .routes
                        .iter()
                        .map(|route| route.as_ref().ok().map(AroundPath::to_sound)),
                )
                .collect(),
            key: self.key,
        }
    }
}

/// The listener routes' worker thread: it takes a job, routes it and hands
/// the routes back, and ends when its owner drops.
struct RouteWorker {
    jobs: Option<std::sync::mpsc::Sender<RouteJob>>,
    done: std::sync::mpsc::Receiver<Routes>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RouteWorker {
    fn start() -> Option<Self> {
        let (jobs, inbox) = std::sync::mpsc::channel::<RouteJob>();
        let (outbox, done) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("rusty-audio-acoustics".to_owned())
            .spawn(move || {
                while let Ok(job) = inbox.recv() {
                    if outbox.send(job.run()).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
        })
    }
}

impl Drop for RouteWorker {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What sound meets as it stands: replaced scenes, edits and other boxes differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WallsKey(usize, u64, u64, u64);

impl WallsKey {
    fn of(walls: &Walls) -> Self {
        Self(
            Arc::as_ptr(&walls.scene) as usize,
            walls.scene.projection_version(),
            walls.scene.static_mesh_collision_revision(),
            walls.solids.revision(),
        )
    }
}

impl ListenerAcoustics {
    /// Whether routes are being found on the worker.
    pub fn routing(&mut self) -> bool {
        self.collect_routes();
        self.routing
    }

    fn collect_routes(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        // One thread answers in the order it was asked. No door: which sounds
        // still play is the sound device's to say, so a replay, which plays
        // them at another rate, asks for other routes than the recording. The
        // product hears nothing of them.
        for routes in worker.done.try_iter() {
            self.routes = Some(routes);
            self.routing = false;
        }
    }

    fn start_routes(&mut self, job: RouteJob) {
        if self.worker.is_none() {
            self.worker = RouteWorker::start();
        }
        match self.worker.as_ref().and_then(|worker| worker.jobs.as_ref()) {
            Some(jobs) => match jobs.send(job) {
                Ok(()) => self.routing = true,
                Err(std::sync::mpsc::SendError(job)) => self.routes = Some(job.run()),
            },
            // No worker thread: route here.
            None => self.routes = Some(job.run()),
        }
    }
}

impl ListenerAcoustics {
    /// The listener's space reverb (send, feedback), sampled again when the
    /// listener changes cell or what is solid changes.
    pub fn space(&mut self, walls: &Walls, listener: [f32; 3], level: f32) -> (f32, f64) {
        let key = WallsKey::of(walls);
        let at = widen(listener);
        let cell = air_cell(at);
        let enclosure = match self.space {
            Some((held, held_cell, enclosure)) if held == key && held_cell == cell => enclosure,
            _ => {
                let enclosure = walls.read().enclosure(at);
                self.space = Some((key, cell, enclosure));
                enclosure
            }
        };
        space_reverb(enclosure, level)
    }

    /// How each of `sounds` is heard at `listener`: straight, or round
    /// solid by the latest routes found over `air`.
    pub fn hear(
        &mut self,
        walls: &Walls,
        air: &Arc<AirGraph>,
        listener: [f32; 3],
        sounds: &[Sounding],
    ) -> Vec<Heard> {
        let at = widen(listener);
        let directs: Vec<Direct> = sounds
            .iter()
            .map(|sound| direct(walls.read(), widen(sound.position), at))
            .collect();
        let occluded: Vec<usize> = directs
            .iter()
            .enumerate()
            .filter(|(_, direct)| direct.transmission < 1.0)
            .map(|(index, _)| index)
            .collect();
        self.collect_routes();
        let mut around_by_sound = vec![None; sounds.len()];
        if !occluded.is_empty() {
            let sound_keys: Vec<RouteSound> = occluded
                .iter()
                .map(|index| {
                    (
                        air_cell(widen(sounds[*index].position)),
                        sounds[*index].max_distance.to_bits(),
                    )
                })
                .collect();
            let key = RouteKey {
                walls: WallsKey::of(walls),
                air: air.revision(),
                listener: air_cell(at),
                sounds: sound_keys.clone(),
            };
            let current = self.routes.as_ref().is_some_and(|routes| routes.key == key);
            if !current && !self.routing {
                self.start_routes(RouteJob {
                    key,
                    walls: walls.clone(),
                    air: Arc::clone(air),
                    listener: at,
                    targets: occluded
                        .iter()
                        .map(|index| widen(sounds[*index].position))
                        .collect(),
                });
            }
            if let Some(routes) = &self.routes {
                for (index, sound_key) in occluded.iter().zip(sound_keys) {
                    around_by_sound[*index] = routes.around.get(&sound_key).copied().flatten();
                }
            }
        }
        sounds
            .iter()
            .zip(&directs)
            .zip(around_by_sound)
            .map(|((sound, direct), around)| {
                let arrival = arrival(
                    direct,
                    around,
                    sound.max_distance,
                    sound.rolloff,
                    sound.bang,
                );
                // Round solid it is heard from where the way round leaves.
                let heard_at = match (arrival.path, arrival.around) {
                    (ArrivalPath::Around, Some(path)) => {
                        let leaves = sub(path.near_point, at);
                        let leaves = if length(leaves) > 1e-6 {
                            leaves
                        } else {
                            sub(widen(sound.position), at)
                        };
                        let size = length(leaves).max(1e-9);
                        let heard_at = add(at, leaves.map(|value| value / size * path.metres));
                        Some(heard_at.map(|value| value as f32))
                    }
                    _ => None,
                };
                Heard {
                    heard_at,
                    transmission: arrival.transmission,
                    low_pass_hz: arrival.low_pass_hz,
                    path: arrival.path,
                }
            })
            .collect()
    }
}

fn widen(value: [f32; 3]) -> [f64; 3] {
    value.map(f64::from)
}

fn air_cell(point: [f64; 3]) -> [i64; 3] {
    point.map(|value| (value / engine_spatial::AIR_CELL_METRES).floor() as i64)
}

/// A unit vector across the line `along`, level where it can be, scaled to
/// [`SIDE_RAY_METRES`].
fn side(along: [f64; 3]) -> [f64; 3] {
    let across = [-along[2], 0.0, along[0]];
    let across = if length(across) > 1e-9 {
        across
    } else {
        [1.0, 0.0, 0.0]
    };
    let size = length(across);
    across.map(|value| value / size * SIDE_RAY_METRES)
}

fn sub(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [left[0] - right[0], left[1] - right[1], left[2] - right[2]]
}

fn add(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [left[0] + right[0], left[1] + right[1], left[2] + right[2]]
}

fn length(value: [f64; 3]) -> f64 {
    (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt()
}

#[cfg(test)]
mod tests;
