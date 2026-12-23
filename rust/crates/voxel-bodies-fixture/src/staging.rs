//! How the corridor is lit, seen and dressed: the same for every method.
//! World metres, Y up, linear colours.

use crate::{
    shots::{DOOR_TICK, HERO_TICKS},
    Pose, STEPS_PER_SECOND, VOXEL_SIZE,
};

const fn cells(at: [f64; 3]) -> [f64; 3] {
    [at[0] * VOXEL_SIZE, at[1] * VOXEL_SIZE, at[2] * VOXEL_SIZE]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightKind {
    /// Light from above and below everywhere, without shadow.
    Hemisphere {
        ground: [f32; 3],
    },
    /// The sun, travelling along `direction`.
    Directional {
        direction: [f64; 3],
        range: f64,
    },
    Point {
        position: [f64; 3],
        range: f64,
    },
    Spot {
        position: [f64; 3],
        direction: [f64; 3],
        range: f64,
        outer_angle_radians: f64,
        penumbra: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub name: &'static str,
    pub kind: LightKind,
    pub color: [f32; 3],
    pub intensity: f32,
    pub shadow: bool,
}

const WARM: [f32; 3] = [1.0, 0.74, 0.47];

const fn bar(name: &'static str, z: f64, intensity: f32) -> Light {
    Light {
        name,
        kind: LightKind::Spot {
            position: cells([24.0, 24.6, z]),
            direction: [0.0, -1.0, 0.0],
            range: 6.0,
            outer_angle_radians: 1.35,
            penumbra: 0.6,
        },
        color: WARM,
        intensity,
        shadow: true,
    }
}

/// Which way the sun's light goes; [`paint::sky`](crate::paint::sky) shows it
/// where it comes from.
pub const SUN: [f64; 3] = [0.10, -0.33, -1.0];

/// Point and spot intensities fall with the square of the distance.
pub const LIGHTS: [Light; 8] = [
    Light {
        name: "fill",
        kind: LightKind::Hemisphere {
            ground: [0.26, 0.30, 0.44],
        },
        color: [0.62, 0.60, 0.66],
        intensity: 1.25,
        shadow: false,
    },
    // Low through the window, so the door's fall lays daylight up the hall.
    Light {
        name: "sun",
        kind: LightKind::Directional {
            direction: SUN,
            range: 14.0,
        },
        color: [1.0, 0.72, 0.50],
        intensity: 3.4,
        shadow: true,
    },
    bar("entrance bar", 12.0, 11.0),
    bar("middle bar", 28.0, 13.0),
    bar("door bar", 44.0, 11.0),
    bar("bay bar", 58.0, 4.0),
    Light {
        name: "left lock lamp",
        kind: LightKind::Point {
            position: cells([13.5, 14.5, 46.5]),
            range: 2.2,
        },
        color: [1.0, 0.42, 0.06],
        intensity: 0.7,
        shadow: false,
    },
    Light {
        name: "right lock lamp",
        kind: LightKind::Point {
            position: cells([34.5, 14.5, 46.5]),
            range: 2.2,
        },
        color: [1.0, 0.42, 0.06],
        intensity: 0.7,
        shadow: false,
    },
];

/// Exposure under the ACES filmic operator.
pub const EXPOSURE: f32 = 1.0;
/// How strongly the corners between cells darken, however they are drawn.
pub const CORNER_OCCLUSION: f32 = 0.6;
/// Bloom: the threshold and the intensity.
pub const BLOOM: [f32; 2] = [1.6, 0.22];

/// A camera at `eye` turned to `target`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub name: &'static str,
    pub eye: [f64; 3],
    pub target: [f64; 3],
    pub fov_y_degrees: f64,
}

impl Camera {
    /// Degrees about +Y, 0 looking along −z and 90 along +x.
    pub fn yaw_degrees(&self) -> f64 {
        let [x, _, z] = self.along();
        x.atan2(-z).to_degrees()
    }

    /// Degrees above the horizon.
    pub fn pitch_degrees(&self) -> f64 {
        let [x, y, z] = self.along();
        y.atan2(x.hypot(z)).to_degrees()
    }

    fn along(&self) -> [f64; 3] {
        std::array::from_fn(|axis| self.target[axis] - self.eye[axis])
    }
}

const fn camera(name: &'static str, eye: [f64; 3], target: [f64; 3], fov_y_degrees: f64) -> Camera {
    Camera {
        name,
        eye: cells(eye),
        target: cells(target),
        fov_y_degrees,
    }
}

/// Eye height just inside the entrance: the before and after view.
pub const WIDE: Camera = camera("wide", [35.0, 15.0, 2.6], [21.5, 11.0, 40.0], 66.0);
/// The severed pillar's crater, from the door's side of its fallen top.
pub const CRATER: Camera = camera("crater", [19.0, 21.5, 43.5], [11.5, 11.0, 27.0], 54.0);
/// The fallen door before the breach.
pub const FALLEN_DOOR: Camera = camera("fallen-door", [30.5, 19.5, 28.5], [22.5, 5.0, 46.0], 58.0);
/// The raked wall and bulkhead, square enough on to read the stencils.
pub const WALL: Camera = camera("wall", [30.0, 15.0, 30.0], [5.0, 13.0, 43.0], 56.0);
/// Fixed views, in the order they are shown.
pub const CAMERAS: [Camera; 4] = [WIDE, CRATER, FALLEN_DOOR, WALL];

/// The walk from the wide view through the doorway, in seconds.
pub const WALK_SECONDS: f64 = 6.0;

const WALK: [(f64, [f64; 3], [f64; 3]); 5] = [
    (0.0, [35.0, 15.0, 2.6], [21.5, 11.0, 40.0]),
    (1.8, [32.0, 15.0, 21.0], [23.0, 10.0, 48.0]),
    (3.4, [25.0, 15.4, 38.0], [24.0, 11.0, 60.0]),
    (4.6, [24.0, 15.2, 46.0], [24.0, 12.0, 66.0]),
    (6.0, [24.0, 15.0, 51.5], [23.5, 14.0, 72.0]),
];

/// The walk's camera `seconds` in, held at its ends.
pub fn walk(seconds: f64) -> Camera {
    let next = WALK
        .iter()
        .position(|key| key.0 > seconds)
        .unwrap_or(WALK.len() - 1)
        .max(1);
    let ((from, eye, target), (to, next_eye, next_target)) = (WALK[next - 1], WALK[next]);
    let share = ((seconds - from) / (to - from)).clamp(0.0, 1.0);
    let share = share * share * (3.0 - 2.0 * share);
    let mix = |a: [f64; 3], b: [f64; 3]| {
        std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * share)
    };
    camera("walk", mix(eye, next_eye), mix(target, next_target), 66.0)
}

/// An ordinary mesh among the voxel bodies, made of coloured boxes. What it
/// collides with is the one box of `half_extents`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prop {
    pub name: &'static str,
    pub half_extents: [f64; 3],
    pub parts: &'static [Part],
    pub roughness: f32,
    pub density: f64,
    /// Its centre at the start.
    pub position: [f64; 3],
}

/// One box of a prop, in metres about the prop's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub centre: [f64; 3],
    pub half_extents: [f64; 3],
    pub color: [f32; 3],
}

const fn part(centre: [f64; 3], half_extents: [f64; 3], color: [f32; 3]) -> Part {
    Part {
        centre,
        half_extents,
        color,
    }
}

const TEAL: [f32; 3] = [0.04, 0.36, 0.34];
const DARK_TEAL: [f32; 3] = [0.02, 0.13, 0.13];
const BONE: [f32; 3] = [0.74, 0.70, 0.58];
const GRAPHITE: [f32; 3] = [0.05, 0.055, 0.07];
const SIGNAL: [f32; 3] = [0.95, 0.30, 0.03];

/// A supply crate where the pillar's top comes down.
pub const CRATE: Prop = Prop {
    name: "supply crate",
    half_extents: [0.25, 0.25, 0.25],
    parts: &[
        part([0.0, 0.0, 0.0], [0.228, 0.228, 0.228], TEAL),
        part([0.0, 0.215, 0.0], [0.25, 0.035, 0.25], DARK_TEAL),
        part([0.0, -0.215, 0.0], [0.25, 0.035, 0.25], DARK_TEAL),
        part([0.22, 0.0, 0.22], [0.03, 0.18, 0.03], DARK_TEAL),
        part([-0.22, 0.0, 0.22], [0.03, 0.18, 0.03], DARK_TEAL),
        part([0.22, 0.0, -0.22], [0.03, 0.18, 0.03], DARK_TEAL),
        part([-0.22, 0.0, -0.22], [0.03, 0.18, 0.03], DARK_TEAL),
        part([0.0, 0.02, 0.0], [0.09, 0.055, 0.236], BONE),
        part([0.0, 0.02, 0.0], [0.236, 0.055, 0.09], BONE),
        part([0.0, 0.25, 0.0], [0.12, 0.006, 0.12], TEAL),
    ],
    roughness: 0.6,
    density: 400.0,
    position: cells([26.0, 4.0, 26.0]),
};

/// A courier drone that crosses the doorway once it is open. It faces −z.
pub const DRONE: Prop = Prop {
    name: "courier drone",
    half_extents: [0.2, 0.14, 0.2],
    parts: &[
        part([0.0, 0.03, 0.0], [0.08, 0.05, 0.15], BONE),
        part([0.0, 0.085, 0.02], [0.045, 0.012, 0.09], SIGNAL),
        part([0.0, 0.03, -0.155], [0.055, 0.03, 0.012], SIGNAL),
        part([0.0, 0.04, 0.0], [0.17, 0.014, 0.022], GRAPHITE),
        part([0.155, 0.04, 0.0], [0.016, 0.014, 0.15], GRAPHITE),
        part([-0.155, 0.04, 0.0], [0.016, 0.014, 0.15], GRAPHITE),
        part([0.15, 0.065, 0.14], [0.05, 0.012, 0.05], GRAPHITE),
        part([-0.15, 0.065, 0.14], [0.05, 0.012, 0.05], GRAPHITE),
        part([0.15, 0.065, -0.14], [0.05, 0.012, 0.05], GRAPHITE),
        part([-0.15, 0.065, -0.14], [0.05, 0.012, 0.05], GRAPHITE),
        part([0.0, -0.075, 0.0], [0.065, 0.055, 0.085], TEAL),
    ],
    roughness: 0.4,
    density: 400.0,
    position: cells([24.0, 13.0, 59.0]),
};

pub const PROPS: [Prop; 2] = [CRATE, DRONE];

/// The drone's way out through the open doorway and over the fallen door: a
/// tick, a place in room cells and its turn about +Y in degrees.
const DRONE_WAY: [(u32, [f64; 3], f64); 4] = [
    (DOOR_TICK + 60, [24.0, 13.0, 59.0], 0.0),
    (DOOR_TICK + 90, [24.2, 14.2, 55.5], -6.0),
    (DOOR_TICK + 120, [25.6, 16.6, 50.5], -18.0),
    (HERO_TICKS - 1, [27.0, 18.6, 47.0], -24.0),
];

/// Where the drone's centre is at `tick`, held at the ends of its way.
pub fn drone_pose(tick: u32) -> Pose {
    let next = DRONE_WAY.iter().position(|key| key.0 > tick);
    let next = next.unwrap_or(DRONE_WAY.len() - 1).max(1);
    let ((from, start, turn), (to, end, next_turn)) = (DRONE_WAY[next - 1], DRONE_WAY[next]);
    let share = f64::from(tick.saturating_sub(from)) / f64::from(to - from);
    let share = share.min(1.0);
    let mix = |a: f64, b: f64| a + (b - a) * share;
    Pose::about_centre(
        cells(std::array::from_fn(|axis| mix(start[axis], end[axis]))),
        [0.0; 3],
        [0.0, 1.0, 0.0],
        mix(turn, next_turn).to_radians(),
    )
}

/// Seconds for the service panel to slide out and back.
pub const PANEL_SECONDS: f64 = 4.0;

/// Where the service panel's minimum corner is at `tick`: it slides along
/// the wall and swings about its middle, so a picture that is fixed to the
/// body turns with it.
pub fn panel_pose(tick: u32) -> Pose {
    let turn =
        f64::from(tick) / f64::from(STEPS_PER_SECOND) / PANEL_SECONDS * std::f64::consts::TAU;
    let slide = 2.5 * (1.0 - turn.cos());
    let tilt = 0.24 * turn.sin();
    Pose::about_centre(
        cells([41.0, 14.0, 22.0 + slide]),
        [1.0, 5.0, 5.0].map(|half| half * VOXEL_SIZE),
        [1.0, 0.0, 0.0],
        tilt,
    )
}
