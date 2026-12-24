//! Who walks here, and where their feet are: a man, and a horse that draws a
//! cart, along a path. A foot stands still while the body goes over it.

use std::sync::Arc;

use glam::{Quat, Vec3};
use svc_ground_marks::{GroundMarks, Press, Shape, Stamp};

use crate::scene::{self, SOFT};

/// How far a foot sinks into snow, mud and sand, metres.
type Sinks = [f32; 3];
const MAN: Sinks = [0.16, 0.055, 0.03];
const HORSE: Sinks = [0.21, 0.085, 0.045];
const WHEEL: Sinks = [0.17, 0.07, 0.04];

const MAN_STRIDE: f32 = 1.42;
const HORSE_STRIDE: f32 = 1.75;
/// How long a foot takes to sink all the way, seconds.
const SETTLES: f32 = 0.12;
pub const WHEEL_RADIUS: f32 = 0.62;
const WHEEL_WIDTH: f32 = 0.08;
/// How far behind the horse's middle the cart's axle is, and its wheels
/// beside it.
const AXLE: f32 = 3.1;
const TRACK: f32 = 0.72;

/// A walker's way: down the field, `aside` of its middle, winding a little.
#[derive(Clone, Copy)]
pub struct Path {
    pub aside: f32,
    pub from: f32,
    pub winds: f32,
}

impl Path {
    pub fn at(&self, along: f32) -> Vec3 {
        let z = self.from - along;
        let x = self.aside + self.winds * (z * 0.11).sin();
        Vec3::new(x, scene::height(x, z), z)
    }

    /// Which way it goes there, over the ground.
    pub fn toward(&self, along: f32) -> Vec3 {
        let step = self.at(along + 0.2) - self.at(along - 0.2);
        Vec3::new(step.x, 0.0, step.z).normalize()
    }
}

fn right(toward: Vec3) -> Vec3 {
    toward.cross(Vec3::Y)
}

/// The turn that takes −z to `toward`.
pub fn facing(toward: Vec3) -> Quat {
    Quat::from_rotation_y((-toward.x).atan2(-toward.z))
}

/// Where the ground a walker stands on is, over the bare ground: what of the
/// soft layer its feet leave, and how far they go into it.
fn footing(at: Vec3, sinks: Sinks) -> (f32, f32) {
    let weights = scene::softness(at.x, at.z);
    let of = |values: [f32; 3]| (0..3).map(|id| weights[id] * values[id]).sum::<f32>();
    let depth = of(SOFT.map(|ground| ground.depth));
    let room = of(SOFT.map(|ground| ground.depth * (1.0 - ground.firm)));
    let sink = of(sinks).min(room);
    (depth - sink, sink)
}

/// The soft ground there is most of, and its share.
fn softest(at: Vec3) -> Option<u8> {
    let weights = scene::softness(at.x, at.z);
    let most = (0..3).max_by(|a, b| weights[*a].total_cmp(&weights[*b]))?;
    (weights[most] > 0.08).then_some(most as u8 + 1)
}

/// One foot: where it stands or swings, and how far it has gone in.
#[derive(Clone, Copy)]
pub struct Foot {
    pub at: Vec3,
    pub toward: Vec3,
    /// 0 flat, 1 with its heel all the way up.
    pub rolls: f32,
    /// How far into the soft ground it stands, 0 to 1, when it stands.
    pub stands: Option<f32>,
}

/// The foot whose steps are `phase` of a stride on, `aside` of the path and
/// `ahead` of the body, once the body is `along` it.
fn foot(
    path: &Path,
    along: f32,
    speed: f32,
    stride: f32,
    phase: f32,
    [aside, ahead]: [f32; 2],
    sinks: Sinks,
) -> Foot {
    const STANCE: f32 = 0.3;
    let place = |step: f32| {
        let along = (step + phase) * stride + ahead;
        let toward = path.toward(along);
        let mut at = path.at(along) + right(toward) * aside;
        at.y = scene::height(at.x, at.z) + footing(at, sinks).0;
        (at, toward)
    };
    let step = along / stride - phase;
    let near = step.round();
    let off = step - near;
    if off.abs() <= STANCE {
        let (at, toward) = place(near);
        let since = (off + STANCE) * stride / speed;
        let landing = (since / SETTLES).min(1.0);
        let sink = footing(at, sinks).1;
        let rolls = ((off - 0.12) / (STANCE - 0.12)).max(0.0);
        return Foot {
            at: at + Vec3::Y * sink * (1.0 - landing),
            toward,
            rolls,
            stands: Some(landing),
        };
    }
    let from = if off > 0.0 { near } else { near - 1.0 };
    let share = (step - from - STANCE) / (1.0 - 2.0 * STANCE);
    let ((a, _), (b, toward)) = (place(from), place(from + 1.0));
    let eased = share * share * (3.0 - 2.0 * share);
    let sink = footing(b, sinks).1;
    let lift = 0.09 + sink * 1.3;
    Foot {
        at: a.lerp(b + Vec3::Y * sink, eased)
            + Vec3::Y * lift * (share * std::f32::consts::PI).sin(),
        toward,
        rolls: 1.0 - share,
        stands: None,
    }
}

/// A walker as it is now: what is drawn of it hangs on these.
pub struct Man {
    pub hips: Vec3,
    pub toward: Vec3,
    pub feet: [Foot; 2],
    /// How far each arm swings ahead, −1 to 1.
    pub arms: [f32; 2],
}

pub struct Horse {
    pub middle: Vec3,
    pub toward: Vec3,
    pub feet: [Foot; 4],
    pub axle: Vec3,
    /// Which way the cart goes, over the ground.
    pub cart_toward: Vec3,
    pub wheels: [Vec3; 2],
    /// How far its wheels have turned, radians.
    pub turned: f32,
}

pub fn man(path: &Path, along: f32, speed: f32) -> Man {
    let toward = path.toward(along);
    let feet = [(0.0, -0.1), (0.5, 0.1)]
        .map(|(phase, aside)| foot(path, along, speed, MAN_STRIDE, phase, [aside, 0.0], MAN));
    let middle = path.at(along);
    let mut hips = middle;
    let bob = (along / MAN_STRIDE * 2.0 * std::f32::consts::TAU).cos() * 0.022;
    hips.y = scene::height(middle.x, middle.z) + footing(middle, MAN).0 + 0.93 - bob;
    let swing = (along / MAN_STRIDE * std::f32::consts::TAU).sin();
    Man {
        hips,
        toward,
        feet,
        arms: [swing, -swing],
    }
}

pub fn horse(path: &Path, along: f32, speed: f32) -> Horse {
    let toward = path.toward(along);
    let feet = [
        (0.0, [-0.2, -0.72]),
        (0.25, [-0.2, 0.62]),
        (0.5, [0.2, -0.72]),
        (0.75, [0.2, 0.62]),
    ]
    .map(|(phase, place)| foot(path, along, speed, HORSE_STRIDE, phase, place, HORSE));
    let mut middle = path.at(along);
    middle.y += footing(middle, HORSE).0 + 1.18;
    let behind = along - AXLE;
    let cart_toward = path.toward(behind);
    let center = path.at(behind);
    let wheels = [-TRACK, TRACK].map(|aside| {
        let mut wheel = center + right(cart_toward) * aside;
        wheel.y = scene::height(wheel.x, wheel.z);
        wheel.y += footing(wheel, WHEEL).0 + WHEEL_RADIUS;
        wheel
    });
    Horse {
        middle,
        toward,
        feet,
        axle: (wheels[0] + wheels[1]) * 0.5,
        cart_toward,
        wheels,
        turned: along / WHEEL_RADIUS,
    }
}

/// A boot's sole: round at both ends, narrow at the arch, with a tread.
pub fn sole() -> Arc<Stamp> {
    const ACROSS: usize = 12;
    const ALONG: usize = 32;
    let relief = (0..ALONG)
        .flat_map(|row| {
            let t = (row as f32 + 0.5) / ALONG as f32;
            // Half its width there, of the whole.
            let round = |end: f32| (1.0 - (1.0 - (end / 0.16).min(1.0)).powi(2)).sqrt();
            let half = 0.5 * round(t).min(round(1.0 - t)) * (1.0 - 0.26 * bump(t, 0.6, 0.2));
            (0..ACROSS).map(move |column| {
                let u = (column as f32 + 0.5) / ACROSS as f32 - 0.5;
                if u.abs() > half {
                    return f32::NAN;
                }
                let arch = 0.012 * bump(t, 0.6, 0.12);
                let lug = if row % 4 == 0 { 0.008 } else { 0.0 };
                arch + lug
            })
        })
        .collect();
    Arc::new(Stamp {
        across: ACROSS,
        along: ALONG,
        relief,
    })
}

fn bump(t: f32, middle: f32, wide: f32) -> f32 {
    (-((t - middle) / wide).powi(2)).exp()
}

/// The marks these leave, kept as an engine keeps them.
pub struct Tracks {
    pub marks: GroundMarks,
    sole: Arc<Stamp>,
    /// Where each wheel was.
    wheels: Option<[Vec3; 2]>,
}

impl Tracks {
    pub fn new(marks: GroundMarks) -> Self {
        Self {
            marks,
            sole: sole(),
            wheels: None,
        }
    }

    fn press(&mut self, at: Vec3, sink: f32, press: impl FnOnce(&Arc<Stamp>) -> Press) {
        let Some(ground) = softest(at) else {
            return;
        };
        let press = Press {
            ground,
            normal: scene::normal(at.x, at.z).to_array(),
            sink,
            ..press(&self.sole)
        };
        self.marks.press(&press);
    }

    fn foot(&mut self, foot: &Foot, sinks: Sinks, shape: Option<Shape>, half: [f32; 3]) {
        let Some(landed) = foot.stands else {
            return;
        };
        let at = Vec3::new(foot.at.x, scene::height(foot.at.x, foot.at.z), foot.at.z);
        self.press(at, footing(at, sinks).1 * landed, |sole| Press {
            ground: 0,
            shape: shape.unwrap_or_else(|| Shape::Stamp(sole.clone())),
            at: at.as_dvec3().to_array(),
            from: None,
            turn: facing(foot.toward).to_array(),
            half,
            normal: [0.0; 3],
            sink: 0.0,
        });
    }

    pub fn man(&mut self, man: &Man) {
        for foot in &man.feet {
            self.foot(foot, MAN, None, [0.055, 0.02, 0.15]);
        }
    }

    pub fn horse(&mut self, horse: &Horse) {
        for foot in &horse.feet {
            self.foot(foot, HORSE, Some(Shape::Cylinder), [0.068, 0.05, 0.068]);
        }
        let last = self.wheels.replace(horse.wheels);
        let across = Quat::from_rotation_arc(Vec3::Y, right(horse.cart_toward));
        for (index, wheel) in horse.wheels.into_iter().enumerate() {
            let on_ground = |at: Vec3| {
                Vec3::new(at.x, scene::height(at.x, at.z), at.z)
                    .as_dvec3()
                    .to_array()
            };
            let at = Vec3::from_array(on_ground(wheel).map(|v| v as f32));
            self.press(at, footing(at, WHEEL).1, |_| Press {
                ground: 0,
                shape: Shape::Cylinder,
                at: on_ground(wheel),
                from: last.map(|last| on_ground(last[index])),
                turn: across.to_array(),
                half: [WHEEL_RADIUS, WHEEL_WIDTH * 0.5, WHEEL_RADIUS],
                normal: [0.0; 3],
                sink: 0.0,
            });
        }
    }
}
