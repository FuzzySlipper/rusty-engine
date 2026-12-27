//! Choosing where to go next among those who go somewhere themselves.

/// Seconds looked ahead.
const HORIZON: f32 = 2.5;
/// The most gone round at once.
pub const HEEDS: usize = 14;
const RINGS: usize = 2;
const AROUND: usize = 8;
/// Times the best is looked about more closely.
const CLOSER: usize = 3;

/// What each fault of a way costs, against the others.
const OFF_WANTED: f32 = 2.0;
const OFF_CURRENT: f32 = 0.75;
const WRONG_SIDE: f32 = 0.75;
const MEETS: f32 = 2.5;

/// One to go round.
#[derive(Debug, Clone, Copy, Default)]
pub struct Near {
    /// Where it stands, from here.
    pub away: [f32; 2],
    pub velocity: [f32; 2],
    /// How near the two middles may come.
    pub reach: f32,
    /// The part of going round that is done here, the rest is done there.
    pub share: f32,
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// Who and what is in the way of one body, for any velocity.
struct Ways<'a> {
    wanted: [f32; 2],
    current: [f32; 2],
    faster: f32,
    top: f32,
    near: &'a [Near],
    /// Toward each of them.
    sides: [[f32; 2]; HEEDS],
    walls: Walls,
    /// Whether it creeps, and is free to go from one it touches: else it stands
    /// for good with one who touches it from behind.
    creeps: bool,
}

/// Metres that are open around a body.
#[derive(Debug, Clone, Copy)]
pub struct Walls {
    /// In each eighth of a turn, from +x towards +z.
    pub open: [f32; 8],
    /// A heading that is clear, and those close to it.
    pub clear: [f32; 2],
}

impl Walls {
    #[cfg(test)]
    const NONE: Self = Self {
        open: [f32::INFINITY; 8],
        clear: [0.0; 2],
    };

    /// Seconds to the wall the way a velocity goes.
    fn seconds(&self, v: [f32; 2], speed: f32) -> f32 {
        if speed <= 0.05 || dot(v.map(|along| along / speed), self.clear) > 0.95 {
            return f32::INFINITY;
        }
        // Nearer to an axis than the tangent of a sixteenth of a turn.
        const NARROW: f32 = 0.414_213_57;
        let (x, z) = (v[0].abs(), v[1].abs());
        let eighth = if z <= x * NARROW {
            if v[0] > 0.0 {
                0
            } else {
                4
            }
        } else if x <= z * NARROW {
            if v[1] > 0.0 {
                2
            } else {
                6
            }
        } else {
            match (v[0] > 0.0, v[1] > 0.0) {
                (true, true) => 1,
                (false, true) => 3,
                (false, false) => 5,
                (true, false) => 7,
            }
        };
        self.open[eighth] / speed * 2.0
    }
}

impl Ways<'_> {
    /// The first of some velocities that has less fault than the best so far,
    /// and the least of them. They are weighed side by side, without a branch,
    /// so that the compiler does it with vectors.
    fn best<const N: usize>(&self, x: [f32; N], z: [f32; N], best: &mut (f32, [f32; 2])) {
        let (mut fault, mut speed) = ([0.0f32; N], [0.0f32; N]);
        let mut least = f32::INFINITY;
        for i in 0..N {
            let off = |to: [f32; 2]| {
                let (x, z) = (f64::from(x[i] - to[0]), f64::from(z[i] - to[1]));
                (x * x + z * z).sqrt() as f32 * self.faster
            };
            let square = x[i] * x[i] + z[i] * z[i];
            speed[i] = square.sqrt();
            let own = OFF_WANTED * off(self.wanted) + OFF_CURRENT * off(self.current);
            fault[i] = if square <= self.top * self.top * 1.001 {
                own
            } else {
                f32::INFINITY
            };
            least = if fault[i] < least { fault[i] } else { least };
        }
        if least >= best.0 {
            return;
        }
        let (mut soonest, mut side) = ([HORIZON; N], [0.0f32; N]);
        for (near, to) in self.near.iter().zip(&self.sides) {
            let one = 1.0 / near.share.max(0.15);
            let (current, velocity) = (self.current, near.velocity);
            let gap = dot(near.away, near.away) - near.reach * near.reach;
            for i in 0..N {
                let mx = (x[i] - current[0]) * one + current[0] - velocity[0];
                let mz = (z[i] - current[1]) * one + current[1] - velocity[1];
                let toward = mx * to[0] + mz * to[1];
                let across = mx * to[1] - mz * to[0];
                side[i] += (toward * 0.5 + 0.5).min(across * 2.0).clamp(0.0, 1.0);
                // When the two circles touch.
                let fast = mx * mx + mz * mz;
                let along = mx * near.away[0] + mz * near.away[1];
                let under = along * along - fast * gap;
                let root = under.max(0.0).sqrt();
                let part = fast.max(1e-6);
                let (enter, leave) = ((along - root) / part, (along + root) / part);
                // Within one another: what comes out the soonest.
                let parts = self.creeps & (along <= 0.0);
                let within = if (leave > 0.0) & !parts {
                    enter * -0.5
                } else {
                    HORIZON
                };
                let touch = if enter >= 0.0 { enter } else { within };
                let meets = (under >= 0.0) & (fast >= 1e-6);
                let touch = if meets { touch } else { HORIZON };
                soonest[i] = if touch < soonest[i] {
                    touch
                } else {
                    soonest[i]
                };
            }
        }
        let all = self.near.len().max(1) as f32;
        for i in 0..N {
            if fault[i] >= best.0 {
                continue;
            }
            let v = [x[i], z[i]];
            let soonest = soonest[i].min(self.walls.seconds(v, speed[i]));
            let fault = fault[i] + WRONG_SIDE * side[i] / all;
            let fault = fault + MEETS / (0.1 + soonest / HORIZON);
            if fault < best.0 {
                *best = (fault, v);
            }
        }
    }
}

/// Metres a second at which one held in a press still gets on. The other
/// speeds looked at are parts of the top one, which for a fast one are all too
/// fast where a hand's breadth is free.
const CREEPS: [f32; 4] = [0.08, 0.16, 0.3, 0.6];

/// The velocity up to `top` that is nearest the wanted one without meeting
/// anybody soon; for one who `creeps` also a slow one.
pub fn choose(
    wanted: [f32; 2],
    current: [f32; 2],
    top: f32,
    near: &[Near],
    walls: Walls,
    creeps: bool,
) -> [f32; 2] {
    // Which side to pass: everybody keeps to the same.
    let mut sides = [[0.0f32; 2]; HEEDS];
    for (side, near) in sides.iter_mut().zip(near) {
        let long = dot(near.away, near.away).sqrt().max(1e-4);
        *side = near.away.map(|along| along / long);
    }
    let ways = Ways {
        wanted,
        current,
        faster: 1.0 / top.max(1e-3),
        top,
        near,
        sides,
        walls,
        creeps,
    };
    let long = dot(wanted, wanted).sqrt();
    let ahead = if long > 1e-3 {
        [wanted[0] / long, wanted[1] / long]
    } else {
        [1.0, 0.0]
    };
    let mut best = (f32::INFINITY, wanted);
    ways.best(
        [wanted[0], 0.0, current[0], 0.0],
        [wanted[1], 0.0, current[1], 0.0],
        &mut best,
    );
    const TURN: f32 = std::f32::consts::FRAC_1_SQRT_2;
    const EIGHTHS: [[f32; 2]; AROUND] = [
        [1.0, 0.0],
        [TURN, TURN],
        [0.0, 1.0],
        [-TURN, TURN],
        [-1.0, 0.0],
        [-TURN, -TURN],
        [0.0, -1.0],
        [TURN, -TURN],
    ];
    let mut middle = [0.0; 2];
    let mut wide = top;
    for round in 0..CLOSER {
        let (mut x, mut z) = ([0.0; RINGS * AROUND], [0.0; RINGS * AROUND]);
        for ring in 1..=RINGS {
            let far = wide * ring as f32 / RINGS as f32;
            for (at, [c, s]) in EIGHTHS.into_iter().enumerate() {
                // The inner ring stands between the outer one's.
                let (c, s) = if ring == 1 && round > 0 {
                    (c * TURN - s * TURN, s * TURN + c * TURN)
                } else {
                    (c, s)
                };
                let index = (ring - 1) * AROUND + at;
                x[index] = middle[0] + (ahead[0] * c - ahead[1] * s) * far;
                z[index] = middle[1] + (ahead[1] * c + ahead[0] * s) * far;
            }
        }
        ways.best(x, z, &mut best);
        middle = best.1;
        wide *= 0.45;
    }
    if creeps {
        let (mut x, mut z) = ([0.0; 3 * CREEPS.len()], [0.0; 3 * CREEPS.len()]);
        for (at, [c, s]) in [EIGHTHS[0], EIGHTHS[1], EIGHTHS[7]].into_iter().enumerate() {
            for (index, speed) in CREEPS.into_iter().enumerate() {
                let index = at * CREEPS.len() + index;
                x[index] = (ahead[0] * c - ahead[1] * s) * speed;
                z[index] = (ahead[1] * c + ahead[0] * s) * speed;
            }
        }
        ways.best(x, z, &mut best);
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_who_meet_head_on_pass_on_the_same_hand() {
        let meet = |wanted: [f32; 2]| {
            let near = Near {
                away: [wanted[0] * 2.0, 0.0],
                velocity: [-wanted[0], 0.0],
                reach: 0.6,
                share: 0.5,
            };
            choose(wanted, wanted, 1.4, &[near], Walls::NONE, false)
        };
        let (one, other) = (meet([1.3, 0.0]), meet([-1.3, 0.0]));
        assert!(one[1] * other[1] < 0.0, "{one:?} {other:?}");
        assert!(one[1].abs() > 0.1 && one[0] > 0.8, "{one:?}");
    }

    #[test]
    fn nobody_in_the_way_changes_nothing() {
        assert_eq!(
            choose([1.0, 0.4], [0.0, 0.0], 1.4, &[], Walls::NONE, false),
            [1.0, 0.4]
        );
    }
}
