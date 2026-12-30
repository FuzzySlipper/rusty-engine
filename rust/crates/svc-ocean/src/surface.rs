//! Reading the sea at a time: heights, normals and velocities at places in the
//! world, and rays against the surface.
//!
//! A place in the world has water that came there from somewhere else, because
//! waves carry it sideways. Reading the surface over `x` means finding the
//! resting coordinate `q` with `q + χ D(q) = x`. Newton's steps find it to
//! [`TOLERANCE`]. Where the surface folds over itself there are several
//! answers; the steps are damped there, the best place found is used, and
//! [`Sample::residual`] says how far off it is.

use std::sync::Arc;

use crate::{
    coast,
    waves::{texel_at, Keyframe, GRID, KEYFRAMES_READ, KEYFRAME_SECONDS},
    Coast, Motion, SeaState, BANDS, PATCH,
};

/// How far, in metres, the water found may lie from the place asked for.
pub const TOLERANCE: f64 = 5.0e-4;

/// How far off it may lie for something that floats, as a share of its span,
/// and at most. The surface there is read off the plane that touches the water
/// found: over so short a way they part by a millimetre or two.
const NEAR_SPAN: f64 = 0.05;
const NEAR: f64 = 0.1;

/// Newton steps a sample may take.
const STEPS: usize = 8;

/// The least the surface may appear squeezed along a direction while looking
/// for a place: folded water would send the steps the wrong way.
const LEAST_STRETCH: f64 = 0.25;

/// The upright share of the normal under which a surface's plane is no guide to
/// the height beside it.
const STEEP: f64 = 0.5;

/// Wavenumber in the middle of what a band carries, for how its motion fades
/// with depth.
fn middle(band: usize) -> f64 {
    std::f64::consts::TAU * 14.0 / PATCH[band]
}

/// The sea at one time, for any number of samples.
#[derive(Debug, Clone)]
pub struct Moment {
    /// Sea time.
    pub time: f64,
    /// The mean surface above the anchor.
    pub level: f64,
    chop: f64,
    depth: f64,
    coast: Option<Arc<Coast>>,
    outer_coast: Option<Arc<Coast>>,
    frames: [Arc<Keyframe>; KEYFRAMES_READ as usize],
    /// How far `time` lies between the middle two keyframes.
    between: f32,
}

/// What a sample says about the water at one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// The surface's height above the anchor.
    pub surface: f64,
    /// The surface's unit normal.
    pub normal: [f64; 3],
    /// The water's velocity: at the point asked for when it is under the
    /// surface, else at the surface.
    pub velocity: [f64; 3],
    /// How fast the surface moves along its normal there.
    pub surface_speed: f64,
    /// The sea's water over the bed; the open sea's depth plus the wave where
    /// no bed is mapped. At or below 0 the place is dry, or another water's.
    pub depth: f64,
    /// The sea's share of the water ([`crate::Coast::share`]): 1 off a coast.
    pub share: f64,
    /// The bed's height above the anchor, where a coast maps one.
    pub bed: Option<f64>,
    /// The Jacobian of the sideways motion: 1 at rest, below 0 in a fold.
    pub compression: f64,
    /// How far the water found lies from the place asked for, metres.
    pub residual: f64,
    /// The resting coordinate of the water found, a good start for the next
    /// sample nearby.
    pub rest: [f64; 2],
}

/// Where a ray met the water.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub distance: f64,
    pub point: [f64; 3],
    /// Whether the ray started under the surface.
    pub from_below: bool,
    pub sample: Sample,
}

/// The index of the first of the four keyframes a time is read from.
pub fn first_keyframe(time: f64) -> i64 {
    (time / KEYFRAME_SECONDS).floor() as i64 - 1
}

/// A cubic B-spline's weights at `u` between its middle two knots, and their
/// derivatives.
fn spline(u: f32) -> ([f32; 4], [f32; 4]) {
    let v = 1.0 - u;
    let (u2, v2) = (u * u, v * v);
    (
        [
            v2 * v / 6.0,
            2.0 / 3.0 - u2 + 0.5 * u2 * u,
            2.0 / 3.0 - v2 + 0.5 * v2 * v,
            u2 * u / 6.0,
        ],
        [-0.5 * v2, -2.0 * u + 1.5 * u2, 2.0 * v - 1.5 * v2, 0.5 * u2],
    )
}

fn add(into: &mut [f32; 4], value: &[f32; 4], weight: f32) {
    for lane in 0..4 {
        into[lane] += value[lane] * weight;
    }
}

impl Moment {
    /// The sea at `time`, from the four keyframes starting at
    /// [`first_keyframe`].
    pub fn new(
        state: &SeaState,
        coast: Option<Arc<Coast>>,
        time: f64,
        frames: [Arc<Keyframe>; KEYFRAMES_READ as usize],
    ) -> Self {
        debug_assert_eq!(frames[0].index, first_keyframe(time));
        let at = time / KEYFRAME_SECONDS;
        Self {
            time,
            level: state.level(time),
            chop: state.chop(time),
            depth: state.sea.depth,
            coast,
            outer_coast: None,
            frames,
            between: (at - at.floor()) as f32,
        }
    }

    /// Attaches a coarse outer coast used beyond the fine coast's margin.
    pub fn with_outer_coast(mut self, outer_coast: Option<Arc<Coast>>) -> Self {
        self.outer_coast = outer_coast;
        self
    }

    /// One band's motion at `q`, before the shore calms it.
    pub fn band(&self, band: usize, q: [f64; 2]) -> Motion {
        let (x0, u) = texel_at(band, q[0]);
        let (z0, v) = texel_at(band, q[1]);
        let ((wx, dx), (wz, dz), (wt, dt)) = (spline(u), spline(v), spline(self.between));
        let column = |i: usize| (x0 + GRID - 1 + i) % GRID;
        let columns = [column(0), column(1), column(2), column(3)];
        let ([mut value, mut along_x], [mut along_z, mut rate]) =
            ([[0.0f32; 4]; 2], [[0.0f32; 4]; 2]);
        for (frame, (wt, dt)) in self.frames.iter().zip(wt.into_iter().zip(dt)) {
            let texels = &frame.bands[band][..GRID * GRID];
            let (mut plane, mut plane_x, mut plane_z) = ([0.0f32; 4], [0.0f32; 4], [0.0f32; 4]);
            for (j, (wz, dz)) in wz.into_iter().zip(dz).enumerate() {
                let row = ((z0 + GRID - 1 + j) % GRID) * GRID;
                let (mut line, mut line_x) = ([0.0f32; 4], [0.0f32; 4]);
                for (i, column) in columns.into_iter().enumerate() {
                    let texel = &texels[row + column];
                    add(&mut line, texel, wx[i]);
                    add(&mut line_x, texel, dx[i]);
                }
                add(&mut plane, &line, wz);
                add(&mut plane_x, &line_x, wz);
                add(&mut plane_z, &line, dz);
            }
            add(&mut value, &plane, wt);
            add(&mut along_x, &plane_x, wt);
            add(&mut along_z, &plane_z, wt);
            add(&mut rate, &plane, dt);
        }
        let texel = GRID as f64 / PATCH[band];
        let second = 1.0 / KEYFRAME_SECONDS;
        let chop = self.chop;
        let wide = f64::from;
        Motion {
            displacement: [wide(value[1]) * chop, wide(value[0]), wide(value[2]) * chop],
            velocity: [
                wide(rate[1]) * chop * second,
                wide(rate[0]) * second,
                wide(rate[2]) * chop * second,
            ],
            slope: [wide(along_x[0]) * texel, wide(along_z[0]) * texel],
            squeeze: [
                wide(along_x[1]) * chop * texel,
                wide(along_z[2]) * chop * texel,
                // The two agree but for the spline's own error.
                0.5 * (wide(along_x[2]) + wide(along_z[1])) * chop * texel,
            ],
        }
    }

    /// Water over the bed at `q` with no waves, and what the shore leaves of
    /// each band there.
    fn calm(&self, q: [f64; 2]) -> (f64, [f64; BANDS]) {
        let shore = coast::resolve(
            self.coast.as_deref(),
            self.outer_coast.as_deref(),
            q,
            self.level,
            self.depth,
        );
        (shore.water, shore.calm)
    }

    /// The motion of the water that rests at `q`, from every band.
    pub fn motion(&self, q: [f64; 2]) -> Motion {
        self.motion_of(BANDS, q).0
    }

    /// The motion from the `bands` longest bands, and what each adds to its
    /// velocity.
    fn motion_of(&self, bands: usize, q: [f64; 2]) -> (Motion, [[f64; 3]; BANDS]) {
        let (_, left) = self.calm(q);
        let mut sum = Motion::default();
        let mut velocities = [[0.0; 3]; BANDS];
        for (band, left) in left.into_iter().enumerate().take(bands) {
            if left <= 0.0 {
                continue;
            }
            let motion = self.band(band, q);
            velocities[band] = motion.velocity.map(|v| v * left);
            sum.add(&motion, left);
        }
        (sum, velocities)
    }

    /// How many bands matter to something that spans `span` metres: a band with
    /// no waves longer than twice that is left out.
    fn bands_for(span: f64) -> usize {
        (1..BANDS)
            .find(|&band| PATCH[band] / 4.5 <= 2.0 * span)
            .unwrap_or(BANDS)
    }

    /// The water at the world place `[x, y, z]`, measured from the anchor.
    pub fn sample(&self, point: [f64; 3]) -> Sample {
        self.sample_near(point, [point[0], point[2]], 0.0)
    }

    /// [`Moment::sample`] as something that spans `span` metres feels it,
    /// starting to look at the resting coordinate `start`. It evens out waves
    /// shorter than twice its span, and a small part of its span off the place
    /// is near enough. A span of 0 takes every wave.
    pub fn sample_near(&self, point: [f64; 3], start: [f64; 2], span: f64) -> Sample {
        let bands = Self::bands_for(span);
        let near = (NEAR_SPAN * span).clamp(TOLERANCE, NEAR);
        let place = [point[0], point[2]];
        let mut rest = start;
        let mut best = (f64::INFINITY, rest, Motion::default(), [[0.0; 3]; BANDS]);
        for _ in 0..STEPS {
            let (motion, velocities) = self.motion_of(bands, rest);
            let off = [
                rest[0] + motion.displacement[0] - place[0],
                rest[1] + motion.displacement[2] - place[1],
            ];
            let residual = off[0].hypot(off[1]);
            if residual < best.0 {
                best = (residual, rest, motion, velocities);
            }
            if residual <= near {
                break;
            }
            let step = unstretch(motion.squeeze, off);
            rest = [rest[0] - step[0], rest[1] - step[1]];
        }
        let (residual, mut rest, motion, velocities) = best;
        let normal = motion.normal();
        let mut surface = self.level + motion.displacement[1];
        if residual > TOLERANCE && residual <= near {
            let off = [
                rest[0] + motion.displacement[0] - place[0],
                rest[1] + motion.displacement[2] - place[1],
            ];
            surface += (normal[0] * off[0] + normal[2] * off[1]) / normal[1].max(STEEP);
            let step = unstretch(motion.squeeze, off);
            rest = [rest[0] - step[0], rest[1] - step[1]];
        }
        let surface_speed = (0..3).map(|i| normal[i] * motion.velocity[i]).sum();
        let under = surface - point[1];
        let velocity = if under > 0.0 {
            // Each band's motion fades with depth at its own rate.
            let mut faded = [0.0; 3];
            for (band, velocity) in velocities.iter().enumerate().take(bands) {
                let fade = (-middle(band) * under).exp();
                for (sum, v) in faded.iter_mut().zip(velocity) {
                    *sum += v * fade;
                }
            }
            faded
        } else {
            motion.velocity
        };
        let shore = coast::resolve(
            self.coast.as_deref(),
            self.outer_coast.as_deref(),
            place,
            self.level,
            self.depth,
        );
        Sample {
            surface,
            normal,
            velocity,
            surface_speed,
            depth: if shore.sea <= 0.0 {
                0.0
            } else if let Some(bed) = shore.bed {
                if shore.reached {
                    surface - bed
                } else {
                    shore.water + surface - self.level
                }
            } else {
                shore.water + surface - self.level
            },
            share: shore.share,
            bed: shore.bed,
            compression: motion.compression(),
            residual,
            rest,
        }
    }

    /// The highest the surface can stand above, or below, its mean level.
    pub fn reach(&self) -> f64 {
        (0..BANDS)
            .map(|band| {
                self.frames
                    .iter()
                    .map(|frame| f64::from(frame.highest[band][0]))
                    .fold(0.0, f64::max)
            })
            .sum()
    }

    /// Where the ray from `origin` along the unit vector `direction` first
    /// crosses the surface within `length` metres. A crossing over dry ground
    /// does not count.
    pub fn ray(&self, origin: [f64; 3], direction: [f64; 3], length: f64) -> Option<Hit> {
        let at = |s: f64| -> [f64; 3] { std::array::from_fn(|i| origin[i] + direction[i] * s) };
        // The stretch of the ray between the highest and the lowest water.
        let reach = self.reach() + 1.0e-3;
        let (mut near, mut far) = (0.0f64, length);
        if direction[1].abs() > 1.0e-9 {
            let cross = |y: f64| (y - origin[1]) / direction[1];
            let (a, b) = (cross(self.level - reach), cross(self.level + reach));
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        } else if (origin[1] - self.level).abs() > reach {
            return None;
        }
        if near > far {
            return None;
        }
        // Step by how soon a surface no steeper than STEEPEST could meet the
        // ray, and by a part of the shortest shared wave at least.
        let sideways = direction[0].hypot(direction[2]);
        let closing = direction[1].abs() + STEEPEST * sideways;
        let mut rest = None;
        let mut read = |s: f64| {
            let point = at(s);
            let start = rest.unwrap_or([point[0], point[2]]);
            let near_start = (start[0] - point[0]).hypot(start[1] - point[2]) < 20.0;
            let start = if near_start {
                start
            } else {
                [point[0], point[2]]
            };
            let sample = self.sample_near(point, start, 0.0);
            rest = Some(sample.rest);
            (point[1] - sample.surface, sample)
        };
        let (mut s, (mut gap, _)) = (near, read(near));
        let from_below = gap < 0.0;
        while s < far {
            let next = (s + (gap.abs() / closing).max(SHORTEST_STEP)).min(far);
            let (next_gap, _) = read(next);
            if (next_gap < 0.0) != (gap < 0.0) {
                let (distance, sample) = refine((s, gap), (next, next_gap), &mut read);
                if sample.depth > 0.0 {
                    return Some(Hit {
                        distance,
                        point: at(distance),
                        from_below,
                        sample,
                    });
                }
            }
            s = next;
            gap = next_gap;
        }
        None
    }
}

/// The steepest the surface is taken to be while a ray looks for it, and the
/// shortest step it takes, metres.
const STEEPEST: f64 = 0.8;
const SHORTEST_STEP: f64 = 0.08;

/// Closes in on a crossing between two distances along a ray.
fn refine(
    mut a: (f64, f64),
    mut b: (f64, f64),
    read: &mut impl FnMut(f64) -> (f64, Sample),
) -> (f64, Sample) {
    let mut s = 0.5 * (a.0 + b.0);
    let mut found = read(s);
    for _ in 0..20 {
        if found.0.abs() < TOLERANCE {
            break;
        }
        if (found.0 < 0.0) == (a.1 < 0.0) {
            a = (s, found.0);
        } else {
            b = (s, found.0);
        }
        // A secant, kept off the ends so that it always closes in.
        let secant = a.0 + (b.0 - a.0) * (a.1 / (a.1 - b.1));
        let margin = 0.1 * (b.0 - a.0);
        s = secant.clamp(a.0 + margin, b.0 - margin);
        found = read(s);
    }
    (s, found.1)
}

/// Solves `(I + squeeze) step = off`, with the matrix's stretch along each of
/// its own axes kept at [`LEAST_STRETCH`] or more.
fn unstretch(squeeze: [f64; 3], off: [f64; 2]) -> [f64; 2] {
    let (a, b, c) = (1.0 + squeeze[0], 1.0 + squeeze[1], squeeze[2]);
    let middle = 0.5 * (a + b);
    let half = (0.25 * (a - b) * (a - b) + c * c).sqrt();
    let least = middle - half;
    // Raising both stretches alike keeps the axes where they are.
    let lift = (LEAST_STRETCH - least).max(0.0);
    let (a, b) = (a + lift, b + lift);
    let determinant = a * b - c * c;
    [
        (b * off[0] - c * off[1]) / determinant,
        (a * off[1] - c * off[0]) / determinant,
    ]
}
