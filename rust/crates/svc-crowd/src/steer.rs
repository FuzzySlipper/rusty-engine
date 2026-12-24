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

/// The velocity up to `top` that is nearest the wanted one without meeting
/// anybody soon. `wall` says how many metres are open along a heading.
pub fn choose(
    wanted: [f32; 2],
    current: [f32; 2],
    top: f32,
    near: &[Near],
    wall: impl Fn([f32; 2]) -> f32,
) -> [f32; 2] {
    let faster = 1.0 / top.max(1e-3);
    // Which side to pass: everybody keeps to the same.
    let sides: [[f32; 2]; HEEDS] = std::array::from_fn(|index| {
        let away = near.get(index).map_or([0.0; 2], |near| near.away);
        let long = dot(away, away).sqrt().max(1e-4);
        [away[0] / long, away[1] / long]
    });
    let fault = |v: [f32; 2], best: f32| -> f32 {
        let off = |to: [f32; 2]| (v[0] - to[0]).hypot(v[1] - to[1]) * faster;
        let mut fault = OFF_WANTED * off(wanted) + OFF_CURRENT * off(current);
        if fault >= best {
            return fault;
        }
        let (mut soonest, mut side) = (HORIZON, 0.0);
        for (near, to) in near.iter().zip(&sides) {
            let one = 1.0 / near.share.max(0.15);
            let meeting = [0, 1]
                .map(|axis| (v[axis] - current[axis]) * one + current[axis] - near.velocity[axis]);
            let toward = dot(meeting, *to);
            let across = meeting[0] * to[1] - meeting[1] * to[0];
            side += (toward * 0.5 + 0.5).min(across * 2.0).clamp(0.0, 1.0);
            // When the two circles touch.
            let speed = dot(meeting, meeting);
            if speed < 1e-6 {
                continue;
            }
            let along = dot(meeting, near.away);
            let gap = dot(near.away, near.away) - near.reach * near.reach;
            let under = along * along - speed * gap;
            if under < 0.0 {
                continue;
            }
            let root = under.sqrt();
            let (enter, leave) = ((along - root) / speed, (along + root) / speed);
            if enter < 0.0 && leave > 0.0 {
                // Within one another: what comes out the soonest.
                soonest = soonest.min(-enter * 0.5);
            } else if enter >= 0.0 {
                soonest = soonest.min(enter);
            }
        }
        let speed = dot(v, v).sqrt();
        if speed > 0.05 {
            soonest = soonest.min(wall([v[0] / speed, v[1] / speed]) / speed * 2.0);
        }
        fault += WRONG_SIDE * side / near.len().max(1) as f32;
        fault + MEETS / (0.1 + soonest / HORIZON)
    };
    let long = dot(wanted, wanted).sqrt();
    let ahead = if long > 1e-3 {
        [wanted[0] / long, wanted[1] / long]
    } else {
        [1.0, 0.0]
    };
    let mut best = (f32::INFINITY, wanted);
    let attempt = |v: [f32; 2], best: &mut (f32, [f32; 2])| {
        if dot(v, v) <= (top * top) * 1.001 {
            let fault = fault(v, best.0);
            if fault < best.0 {
                *best = (fault, v);
            }
        }
    };
    attempt(wanted, &mut best);
    attempt([0.0; 2], &mut best);
    attempt(current, &mut best);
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
        for ring in 1..=RINGS {
            let far = wide * ring as f32 / RINGS as f32;
            for [c, s] in EIGHTHS {
                // The inner ring stands between the outer one's.
                let (c, s) = if ring == 1 && round > 0 {
                    (c * TURN - s * TURN, s * TURN + c * TURN)
                } else {
                    (c, s)
                };
                let heading = [ahead[0] * c - ahead[1] * s, ahead[1] * c + ahead[0] * s];
                attempt(
                    [middle[0] + heading[0] * far, middle[1] + heading[1] * far],
                    &mut best,
                );
            }
        }
        middle = best.1;
        wide *= 0.45;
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
            choose(wanted, wanted, 1.4, &[near], |_| f32::INFINITY)
        };
        let (one, other) = (meet([1.3, 0.0]), meet([-1.3, 0.0]));
        assert!(one[1] * other[1] < 0.0, "{one:?} {other:?}");
        assert!(one[1].abs() > 0.1 && one[0] > 0.8, "{one:?}");
    }

    #[test]
    fn nobody_in_the_way_changes_nothing() {
        assert_eq!(
            choose([1.0, 0.4], [0.0, 0.0], 1.4, &[], |_| f32::INFINITY),
            [1.0, 0.4]
        );
    }
}
