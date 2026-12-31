//! Small places full of people.

use crate::ground::plans::{drawn, leaping, plan, planned, storeys};
use crate::*;
use crate::{field::Field, passage::Passages};

const DT: f32 = 1.0 / 60.0;

/// The deepest two walkers stand in one another, by their full width.
fn deepest(crowd: &Crowd, radius: f32) -> f32 {
    let all: Vec<_> = crowd.read().collect();
    let mut deepest = 0.0f32;
    for (index, one) in all.iter().enumerate() {
        for other in &all[index + 1..] {
            let far = (one.at[0] - other.at[0]).hypot(one.at[2] - other.at[2]);
            deepest = deepest.max(radius * 2.0 - far);
        }
    }
    deepest
}

fn go(x: f32, z: f32) -> Goal {
    Goal::Go {
        to: [x, 0.0, z],
        within: 0.3,
        yaw: None,
        whom: None,
        at_full_speed: false,
    }
}

/// `count` in rows of ten from a corner, half a metre and more apart.
fn block(crowd: &mut Crowd, first: u64, count: u64, x: f32, z: f32) {
    for index in 0..count {
        let at = [
            x + (index % 10) as f32 * 0.8,
            0.0,
            z + (index / 10) as f32 * 0.8,
        ];
        crowd.set(first + index, Body::default(), at, 0.0);
    }
}

/// Two rooms of 15 m with a door of `cells` quarter metres for the middles.
fn rooms(cells: i32) -> Plan {
    Plan::new(plan(0.25, 122, 60, move |x, z| {
        (60..62).contains(&x) && !(28..28 + cells).contains(&z)
    }))
}

#[test]
fn a_hundred_come_through_one_door() {
    // Four cells for the middles: a door 1.4 m wide.
    let mut crowd = Crowd::new();
    crowd.set_ground(0, rooms(4));
    block(&mut crowd, 0, 100, 2.0, 3.0);
    for id in 0..100 {
        let row = [20.0 + (id % 10) as f32, 2.0 + (id / 10) as f32 * 1.2];
        crowd.set_goal(id, go(row[0], row[1]));
    }
    let (mut half, mut worst) = (0, 0.0f32);
    for step in 0..60 * 60 {
        crowd.step(DT, &Alone);
        worst = worst.max(deepest(&crowd, 0.3));
        if step == 30 * 60 {
            half = crowd.read().filter(|walker| walker.at[0] > 15.5).count();
        }
    }
    let through = crowd.read().filter(|walker| walker.at[0] > 15.5).count();
    println!("through in 30 s {half}, in 60 s {through}, deepest {worst:.2}");
    assert!(half >= 60, "{half}");
    assert_eq!(through, 100);
    assert!(worst < 0.3, "{worst}");
    let there = crowd.read().filter(|walker| walker.state == State::Stands);
    assert_eq!(there.count(), 100);
}

/// A pack with a radius of 0.6 m on its way through a door, each gone when it
/// is two metres past it: how deep any ever stand in one another, and after how
/// many seconds all are through.
struct Pack {
    narrows: f32,
    cells: i32,
    count: u64,
    speed: f32,
    shift: f32,
}

impl Pack {
    fn goes(&self, longest: u32) -> (f32, Option<f32>) {
        const RADIUS: f32 = 0.6;
        let mut crowd = Crowd::new();
        crowd.set_ground(0, rooms(self.cells));
        for id in 0..self.count {
            let (row, file) = ((id / 3) as f32, (id % 3) as f32);
            let at = [11.0 - row * 1.3, 0.0, 5.0 + self.shift + file * 1.4];
            let rat = Body {
                radius: RADIUS,
                height: 0.6,
                speed: self.speed,
                narrows: self.narrows,
                ..Body::default()
            };
            crowd.set(id, rat, at, 0.0);
            let to = [27.0 - row * 1.4, 4.0 + file * 1.4];
            crowd.set_goal(id, go(to[0], to[1]));
        }
        let mut worst = 0.0f32;
        for step in 0..longest * 60 {
            crowd.step(DT, &Alone);
            worst = worst.max(deepest(&crowd, RADIUS));
            assert!(self.narrows < 1.0 || crowd.read().all(|rat| rat.sideways == 0.0));
            let gone: Vec<_> = (crowd.read().filter(|rat| rat.at[0] > 17.5))
                .map(|rat| rat.id)
                .collect();
            for id in gone {
                crowd.remove(id);
            }
            if crowd.read().all(|rat| rat.at[0] > 15.5) {
                return (worst, Some(step as f32 * DT));
            }
        }
        (worst, None)
    }
}

#[test]
fn who_cannot_turn_keeps_its_width_in_a_press_and_comes_through() {
    let pack = |narrows, cells, count, speed, shift| Pack {
        narrows,
        cells,
        count,
        speed,
        shift,
    };
    let (worst, _) = pack(0.6, 1, 6, 4.0, 0.0).goes(60);
    assert!(worst > 0.3, "one that turns saves two fifths: {worst}");
    // Each of these locked for good before the door, or stood up to ten
    // centimetres in one another, before those who cannot turn had rules of
    // their own.
    for (cells, count, speed, turn) in [
        (1, 6, 4.0, 5),
        (3, 6, 1.4, 1),
        (1, 12, 4.0, 2),
        (2, 12, 2.5, 9),
        (1, 24, 6.0, 0),
        (2, 24, 6.0, 2),
        (2, 24, 6.0, 21),
        (3, 24, 6.0, 19),
        (3, 24, 6.0, 21),
        (5, 24, 1.4, 8),
        (5, 24, 4.0, 0),
    ] {
        let (worst, done) = pack(1.0, cells, count, speed, turn as f32 * 0.37 - 2.0).goes(200);
        println!(
            "door {cells}, {count} at {speed} m/s: through after {done:?} s, {worst:.4} m deep"
        );
        assert!(worst < 0.01, "{worst}");
        assert!(done.is_some());
    }
}

#[test]
fn speed_comes_and_goes_as_the_body_says_however_long_the_steps_are() {
    // The speed each tenth of a second, a second towards a goal and then a
    // second told to stand, and the metres it went on in that.
    let run = |acceleration: f32, steps: u32| {
        let mut crowd = Crowd::new();
        crowd.set_ground(0, rooms(4));
        let body = Body {
            speed: 3.0,
            acceleration,
            ..Body::default()
        };
        crowd.set(1, body, [2.0, 0.0, 7.0], 0.0);
        crowd.set_goal(1, go(13.0, 7.0));
        let (mut speeds, mut stood) = (Vec::new(), 0.0);
        for tenth in 0..20 {
            if tenth == 10 {
                crowd.set_goal(1, Goal::Stand);
                stood = crowd.read().next().unwrap().at[0];
            }
            for _ in 0..steps {
                crowd.step(0.1 / steps as f32, &Alone);
            }
            let walker = crowd.read().next().unwrap();
            speeds.push(walker.velocity[0].hypot(walker.velocity[1]));
        }
        let on = crowd.read().next().unwrap().at[0] - stood;
        (speeds, on)
    };
    for acceleration in [2.0, 6.0, 30.0] {
        let (fine, on) = run(acceleration, 6);
        println!("{acceleration} m/s2: {fine:.2?}, {on:.2} m on");
        for steps in [3, 12] {
            let (other, far) = run(acceleration, steps);
            println!("  {steps} steps: {other:.2?}, {far:.2} m on");
            let same = fine.iter().zip(&other).all(|(a, b)| (a - b).abs() < 0.12);
            assert!(same && (on - far).abs() < 0.1);
        }
    }
    let (strolls, _) = run(2.0, 6);
    assert!((strolls[4] - 1.0).abs() < 0.1, "2 m/s2: {strolls:?}");
    let (fights, on) = run(30.0, 6);
    assert!(
        fights[1] > 2.7 && fights[11] < 0.3 && on < 0.15,
        "{fights:?} {on}"
    );
}

/// How many of sixty come through a door of so many cells in thirty seconds.
fn flow(cells: i32) -> usize {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, rooms(cells));
    block(&mut crowd, 0, 60, 5.0, 5.0);
    for id in 0..60 {
        crowd.set_goal(id, go(20.0 + (id % 8) as f32, 3.0 + (id / 8) as f32));
    }
    for _ in 0..30 * 60 {
        crowd.step(DT, &Alone);
    }
    crowd.read().filter(|walker| walker.at[0] > 15.5).count()
}

#[test]
fn a_wider_door_lets_more_through() {
    let through = [1, 2, 3, 4].map(flow);
    println!("through in 30 s by width {through:?}");
    assert!(through[0] >= 20 && through[3] >= 50, "{through:?}");
}

#[test]
fn two_sides_take_turns_at_a_narrow_door() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, rooms(2));
    block(&mut crowd, 0, 30, 4.0, 6.0);
    block(&mut crowd, 100, 30, 18.0, 6.0);
    for id in 0..30 {
        crowd.set_goal(id, go(20.0 + (id % 6) as f32, 3.0 + (id / 6) as f32 * 2.0));
        crowd.set_goal(
            100 + id,
            go(4.0 + (id % 6) as f32, 3.0 + (id / 6) as f32 * 2.0),
        );
    }
    let mut done = None;
    for step in 0..60 * 120 {
        crowd.step(DT, &Alone);
        let through = crowd
            .read()
            .filter(|walker| (walker.at[0] > 15.5) == (walker.id < 100))
            .count();
        if step % 300 == 0 {
            let door = &crowd.passages().all[0];
            println!(
                "{:3.0} s: {through} through, {:?} inside, {:?}",
                step as f32 * DT,
                door.inside,
                door.want
            );
        }
        if through == 60 {
            done = Some(step as f32 * DT);
            break;
        }
    }
    println!("all 60 through after {done:?} s");
    assert!(done.is_some_and(|seconds| seconds < 115.0), "{done:?}");
}

#[test]
fn a_full_hall_empties_while_others_come_in() {
    // Halls of 24 m; the wall and the bodies' radii make the door five cells
    // deep and three wide.
    let mut crowd = Crowd::new();
    crowd.set_ground(
        0,
        Plan::new(plan(0.25, 200, 100, |x, z| {
            (96..101).contains(&x) && !(48..51).contains(&z)
        })),
    );
    let spread = |id: u64, of: f32| 2.0 + (id as f32 * of).fract() * 20.0;
    for id in 0..120u64 {
        let inside = id % 4 != 3;
        let [here, there] = [0.0, 26.0].map(|x| x + spread(id, 0.618));
        let (from, to) = if inside { (here, there) } else { (there, here) };
        let body = Body {
            radius: 0.28,
            speed: 1.05 + spread(id, 0.377) * 0.025,
            ..Body::default()
        };
        crowd.set(id, body, [from, 0.0, spread(id, 0.755)], 0.0);
        crowd.set_goal(id, go(to, spread(id, 0.291)));
    }
    let (mut last, mut worst) = (None, 0.0f32);
    let mut seen = Vec::new();
    for step in 0..60 * 120 {
        crowd.step(DT, &Alone);
        worst = worst.max(deepest(&crowd, 0.28));
        let side = |out: bool| {
            let through = crowd.read().filter(|walker| {
                (walker.id % 4 != 3) == out
                    && (walker.at[0] > 25.2) == out
                    && !(24.0..25.2).contains(&walker.at[0])
            });
            through.count()
        };
        if step % 300 == 299 {
            seen.push((side(true), side(false)));
        }
        if side(true) == 90 && side(false) == 30 {
            last = Some(step as f32 * DT);
            break;
        }
    }
    println!("out and in, each 5 s: {seen:?}; all through after {last:?} s, deepest {worst:.2}");
    assert!(last.is_some_and(|seconds| seconds < 100.0), "{last:?}");
    assert!(worst < 0.35, "{worst}");
}

#[test]
fn two_streams_cross() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(plan(0.5, 60, 60, |_, _| false)));
    block(&mut crowd, 0, 50, 2.0, 13.0);
    block(&mut crowd, 100, 50, 11.0, 2.0);
    for id in 0..50 {
        crowd.set_goal(
            id,
            go(20.0 + (id % 10) as f32 * 0.8, 13.0 + (id / 10) as f32 * 0.8),
        );
        crowd.set_goal(
            100 + id,
            go(11.0 + (id % 10) as f32 * 0.8, 24.0 + (id / 10) as f32 * 0.8),
        );
    }
    let (mut worst, mut last) = (0.0f32, 0);
    for step in 0..60 * 40 {
        crowd.step(DT, &Alone);
        worst = worst.max(deepest(&crowd, 0.3));
        if crowd.tally().walking > 0 {
            last = step;
        }
    }
    println!("crossed in {:.1} s, deepest {worst:.2}", last as f32 * DT);
    for walker in crowd.read().filter(|walker| walker.state != State::Stands) {
        println!("{walker:?}");
    }
    assert_eq!(crowd.tally().walking, 0);
    assert!(last < 60 * 36 && worst < 0.25, "{last} {worst}");
}

#[test]
fn a_company_keeps_its_ranks_round_a_corner() {
    let mut crowd = Crowd::new();
    crowd.set_ground(
        0,
        Plan::new(plan(0.5, 80, 80, |x, z| {
            x > 20 && z > 20 && x < 60 && z < 60
        })),
    );
    crowd.set(
        0,
        Body {
            speed: 1.2,
            ..Body::default()
        },
        [5.0, 0.0, 14.0],
        0.0,
    );
    for index in 0..40u64 {
        let (back, right) = (
            (index / 4 + 1) as f32 * 1.1,
            (index % 4) as f32 * 0.9 - 1.35,
        );
        let body = Body {
            speed: 1.4,
            room: 0.0,
            ..Body::default()
        };
        crowd.set(1 + index, body, [5.0 + right, 0.0, 14.0 + back], 0.0);
        crowd.set_goal(
            1 + index,
            Goal::Follow {
                whom: 0,
                back,
                right,
            },
        );
    }
    crowd.set_goal(0, go(35.0, 5.0));
    let mut off = 0.0f32;
    for step in 0..60 * 60 {
        crowd.step(DT, &Alone);
        if step > 60 {
            off = crowd
                .read()
                .skip(1)
                .map(|walker| walker.left)
                .fold(off, f32::max);
        }
    }
    println!("furthest from a place {off:.2}");
    for walker in crowd.read().filter(|walker| walker.state != State::Stands) {
        println!("{walker:?}");
    }
    assert!(off < 3.0, "{off}");
    assert_eq!(crowd.tally().walking, 0);
    // Along +x now, the ranks behind to the west.
    let last = crowd.read().last().unwrap();
    assert!(
        (last.yaw - std::f32::consts::FRAC_PI_2).abs() < 0.2,
        "{last:?}"
    );
    assert!(last.at[0] < 26.0, "{last:?}");
}

#[test]
fn a_panic_empties_the_square_through_its_lanes() {
    // A square walled in, with two lanes out.
    let mut crowd = Crowd::new();
    crowd.set_ground(
        0,
        Plan::new(plan(0.5, 100, 40, |x, z| {
            (x == 30 || x == 70) && !(17..23).contains(&z)
        })),
    );
    block(&mut crowd, 0, 200, 20.0, 2.0);
    crowd.set(
        1000,
        Body {
            mover: Mover::Product,
            ..Body::default()
        },
        [25.0, 0.0, 10.0],
        0.0,
    );
    for id in 0..200 {
        crowd.set(
            id,
            Body {
                speed: 4.0,
                ..Body::default()
            },
            [0.0; 3],
            0.0,
        );
        crowd.set_goal(
            id,
            Goal::Flee {
                from: Danger::One(1000),
                distance: 16.0,
            },
        );
    }
    for _ in 0..60 * 40 {
        crowd.step(DT, &Alone);
    }
    let near = crowd
        .read()
        .filter(|walker| walker.id < 1000 && (walker.at[0] - 25.0).abs() < 10.0)
        .count();
    println!("still in the square {near}");
    assert!(near <= 10, "{near}");
}

#[test]
fn everybody_goes_round_the_player_and_nobody_through_a_shut_door() {
    let mut crowd = Crowd::new();
    let open = rooms(4);
    crowd.set_ground(0, open.clone());
    block(&mut crowd, 0, 20, 2.0, 6.0);
    crowd.set(
        500,
        Body {
            mover: Mover::Product,
            ..Body::default()
        },
        [12.0, 0.0, 7.3],
        0.0,
    );
    for id in 0..20 {
        crowd.set_goal(id, go(20.0 + (id % 5) as f32, 5.0 + (id / 5) as f32));
    }
    let mut closest = f32::INFINITY;
    for step in 0..60 * 60 {
        crowd.step(DT, &Alone);
        for walker in crowd.read().filter(|walker| walker.id < 500) {
            closest = closest.min((walker.at[0] - 12.0).hypot(walker.at[2] - 7.3));
        }
        if step == 60 * 9 {
            // The door shuts for those who are still here.
            let mut shut = open.ground().clone();
            let costs = shut.cells().iter().map(|cell| {
                if (60..62).contains(&cell[0]) {
                    f32::INFINITY
                } else {
                    1.0
                }
            });
            shut.set_costs(costs.collect(), Shut::default());
            crowd.set_ground(0, Plan::new(shut));
        }
    }
    println!("closest to the player {closest:.2}, {:?}", crowd.tally());
    // Turned sideways one takes 0.18 m, and the player 0.3 m.
    assert!(closest > 0.479, "{closest}");
    let here = crowd
        .read()
        .filter(|walker| walker.id < 500 && walker.at[0] < 15.0);
    let here: Vec<_> = here.collect();
    assert!(!here.is_empty() && here.iter().all(|walker| walker.state == State::NoWay));
}

#[test]
fn stairs_are_climbed_and_the_floor_below_is_another_place() {
    let mut crowd = Crowd::new();
    crowd.set_ground(
        0,
        Plan::new(drawn(
            0.5,
            &[
                "....#99999",
                "....#9####",
                "....#8####",
                "....#7####",
                "....#6####",
                "....#5####",
                "....#4####",
                "....#3####",
                "....#2####",
                "....#1####",
                "..........",
            ],
        )),
    );
    crowd.set(1, Body::default(), [1.0, 0.0, 1.0], 0.0);
    crowd.set_goal(
        1,
        Goal::Go {
            to: [4.6, 2.25, 0.25],
            within: 0.3,
            yaw: None,
            whom: None,
            at_full_speed: false,
        },
    );
    for _ in 0..60 * 15 {
        crowd.step(DT, &Alone);
    }
    let walker = crowd.read().next().unwrap();
    assert_eq!(walker.state, State::Stands, "{walker:?}");
    assert!((walker.at[1] - 2.25).abs() < 0.01, "{walker:?}");
}

/// A terrace two metres up over a square, both 12 m wide, with stairs far off
/// at one end and, where a body has no room, a row of no cells under its edge.
fn terrace() -> Ground {
    let mut rows = vec!["8".repeat(48); 16];
    rows.push(format!("{}7", "#".repeat(47)));
    rows.push(format!("{}6", "#".repeat(47)));
    rows.extend(
        (1..6)
            .rev()
            .map(|level| format!("{}#{level}", "0".repeat(46))),
    );
    rows.extend(vec!["0".repeat(48); 24]);
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    leaping(drawn(0.25, &rows), 3, true)
}

#[test]
fn a_panic_drops_off_the_terrace_and_the_calm_take_the_stairs() {
    let calm = Body::default();
    let leaps = Body {
        leaps: true,
        speed: 3.0,
        ..calm
    };
    let run = |body: Body| {
        let mut crowd = Crowd::new();
        crowd.set_ground(0, Plan::new(terrace()));
        for id in 0..40 {
            let at = [
                1.0 + (id % 10) as f32 * 0.7,
                2.0,
                0.6 + (id / 10) as f32 * 0.7,
            ];
            crowd.set(id, body, at, 0.0);
            let x = 0.6 + (id % 10) as f32 * 1.1;
            crowd.set_goal(id, go(x, 7.5 + (id / 10) as f32 * 0.9));
        }
        let (mut flew, mut lands, mut worst) = (0.0f32, 0, 0.0f32);
        let mut in_air = [false; 40];
        let mut down = None;
        for step in 0..60 * 100 {
            crowd.step(DT, &Alone);
            for (walker, was) in crowd.read().zip(&mut in_air) {
                let now = walker.state == State::Leaps;
                if now {
                    flew = flew.max(walker.rise.abs());
                }
                lands += u32::from(*was && !now);
                *was = now;
            }
            if crowd.read().all(|walker| walker.state != State::Leaps) {
                worst = worst.max(deepest(&crowd, 0.3));
            }
            if down.is_none() && crowd.read().all(|walker| walker.at[1] < 0.1) {
                down = Some(step as f32 * DT);
            }
        }
        let there = crowd.read().filter(|walker| walker.state == State::Stands);
        (lands, flew, worst, down, there.count())
    };
    let (lands, flew, worst, down, there) = run(leaps);
    println!("{lands} dropped at up to {flew:.1} m/s, all down after {down:?}, deepest {worst:.2}");
    // Those by the stairs take them.
    assert!(lands >= 30, "{lands}");
    assert_eq!(there, 40);
    // Two metres down.
    assert!((5.5..6.6).contains(&flew), "{flew}");
    assert!(worst < 0.35, "{worst}");
    assert!(down.unwrap() < 12.0);
    let (lands, _, _, down, there) = run(calm);
    println!("calm: {there} there, all down after {down:?}");
    assert_eq!((lands, there), (0, 40));
}

#[test]
fn who_flees_drops_to_where_a_bull_has_to_go_round() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(terrace()));
    let bull = Body {
        radius: 0.6,
        speed: 3.0,
        ..Body::default()
    };
    crowd.set(0, bull, [0.8, 2.0, 2.0], 0.0);
    crowd.set_goal(0, go(9.0, 2.0));
    let body = Body {
        leaps: true,
        speed: 3.0,
        ..Body::default()
    };
    for id in 1..31 {
        let at = [
            2.5 + (id % 8) as f32 * 0.8,
            2.0,
            0.5 + (id / 8) as f32 * 0.8,
        ];
        crowd.set(id, body, at, 0.0);
        let flee = Goal::Flee {
            from: Danger::One(0),
            distance: 9.0,
        };
        crowd.set_goal(id, flee);
    }
    let mut dropped = [false; 31];
    let mut down = None;
    for step in 0..60 * 12 {
        crowd.step(DT, &Alone);
        for walker in crowd.read() {
            dropped[walker.id as usize] |= walker.state == State::Leaps;
        }
        if down.is_none() && crowd.read().skip(1).all(|walker| walker.at[1] < 0.1) {
            down = Some(step as f32 * DT);
        }
    }
    let dropped = dropped.iter().filter(|dropped| **dropped).count();
    println!("{dropped} of 30 dropped, all down after {down:?}");
    // From 23 up, as they happen to stand to begin with. The others take the
    // stairs.
    assert!(dropped >= 20, "{dropped}");
    assert!(down.is_some());
}

#[test]
fn a_backed_up_ledge_lets_one_land_at_a_time() {
    // A gangway one cell wide that ends over a floor, where a post stands
    // that nobody moves.
    let ground = leaping(drawn(0.5, &["888888880000000000"]), 1, false);
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(ground));
    let post = Body {
        mover: Mover::Product,
        ..Body::default()
    };
    crowd.set(0, post, [4.25, 0.0, 0.25], 0.0);
    let body = Body {
        leaps: true,
        ..Body::default()
    };
    for id in 1..6 {
        crowd.set(id, body, [3.7 - id as f32 * 0.65, 2.0, 0.25], 0.0);
        crowd.set_goal(id, go(8.5, 0.25));
    }
    let (mut most, mut leaps, mut first) = (0, 0, None);
    let mut was = 0;
    for step in 0..60 * 20 {
        crowd.step(DT, &Alone);
        let now = crowd.tally().leaping;
        leaps += now.saturating_sub(was);
        if now > 0 {
            first.get_or_insert(step as f32 * DT);
        }
        most = most.max(now);
        was = now;
    }
    // They wait for the post, and then not for it, but for one another.
    assert!(first.is_some_and(|seconds| seconds > 2.0), "{first:?}");
    assert!(leaps >= 3, "{leaps}");
    assert_eq!(most, 1);
}

#[test]
fn a_walker_goes_on_when_its_grid_changes_behind_a_door() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, rooms(2));
    crowd.set_ground(1, Plan::new(plan(0.25, 122, 60, |_, _| false)));
    crowd.set(1, Body::default(), [13.5, 0.0, 7.4], 0.0);
    crowd.set_goal(1, go(25.0, 7.4));
    let mut through = false;
    for _ in 0..60 * 20 {
        crowd.step(DT, &Alone);
        let at = crowd.read().next().unwrap().at;
        if !through && at[0] > 15.6 {
            through = true;
            let open = Body {
                ground: 1,
                ..Body::default()
            };
            crowd.set(1, open, at, 0.0);
        }
    }
    assert!(through);
    let walker = crowd.read().next().unwrap();
    assert_eq!(walker.state, State::Stands, "{walker:?}");
    assert!(walker.at[0] > 24.0, "{walker:?}");
}

/// A barrel as two boxes make one, eight walls about its middle, or none.
struct Barrel(Option<[f32; 2]>);

impl Barrel {
    const HALF: f32 = 0.375;

    /// Level ground of `size` cells, those the ground's own body has no room in
    /// closed.
    fn ground(&self, size: f32) -> Ground {
        let [wide, deep] = [10.0, 5.0].map(|metres: f32| (metres / size) as i32);
        let mut ground = plan(size, wide, deep, |_, _| false);
        let near = |at: [f32; 3], to: [f32; 2]| (at[0] - to[0]).hypot(at[2] - to[1]);
        let cost = (0..ground.len() as u32).map(|cell| match self.0 {
            Some(at) if near(ground.middle(cell), at) < Self::HALF + 0.3 => f32::INFINITY,
            _ => 1.0,
        });
        let cost = cost.collect();
        ground.set_costs(cost, Shut::default());
        ground
    }
}

impl Collision for Barrel {
    fn side(&mut self, _: u64, _: [f32; 3], _: f32, _: &[u64]) -> Side {
        Side::Here
    }

    fn faces(
        &mut self,
        _: u64,
        [x, _, z]: [i32; 3],
        open: &[[i32; 3]],
        faces: &mut Vec<Face>,
    ) -> [f32; 2] {
        let size = 0.25;
        let Some(at) = self.0 else { return [0.0; 2] };
        let off = [
            at[0] - (x as f32 + 0.5) * size,
            at[1] - (z as f32 + 0.5) * size,
        ];
        let to =
            |[tx, _, tz]: &[i32; 3]| [[0.0; 2], [(tx - x) as f32 * size, (tz - z) as f32 * size]];
        let ways: Vec<_> = open.iter().map(to).collect();
        let corner = |turn: i32| {
            let round = (turn as f32 + 0.5) * std::f32::consts::FRAC_PI_4;
            let far = Self::HALF / (std::f32::consts::PI / 8.0).cos();
            [off[0] + far * round.cos(), off[1] + far * round.sin()]
        };
        for turn in 0..8 {
            let ends = [corner(turn), corner(turn + 1)];
            if ends.iter().any(|end| end[0].hypot(end[1]) < 0.8) {
                faces.push(Face::new(ends, &ways));
            }
        }
        [0.0; 2]
    }
}

#[test]
fn nobody_is_held_off_a_wall_that_is_gone() {
    let body = Body {
        speed: 1.2,
        acceleration: 1.6,
        narrows: 1.0,
        ..Body::default()
    };
    // Off the grid: some of its walls reach into cells all of whose ways are open.
    let middle = [5.12, 2.5];
    let mut others = Vec::new();
    for lane in 0..12 {
        let z = 1.6 + lane as f32 * 0.15;
        let mut barrel = Barrel(Some(middle));
        let mut crowd = Crowd::default();
        crowd.set_ground(0, Plan::new(barrel.ground(0.25)));
        // Some stand close about it.
        for id in 1..=32 {
            let round = id as f32 * std::f32::consts::FRAC_PI_8;
            let off = if id > 16 { 1.0 } else { 0.75 };
            let at = [
                middle[0] + off * round.cos(),
                0.0,
                middle[1] + off * round.sin(),
            ];
            crowd.set(id, body, at, 0.0);
        }
        let run = |crowd: &mut Crowd, barrel: &mut Barrel, steps: usize| {
            let mut most = 0.0f32;
            for _ in 0..steps {
                let was: Vec<_> = crowd.read().map(|one| one.at).collect();
                crowd.mind_walls(&[], barrel);
                crowd.step(DT, &Alone);
                for (one, was) in crowd.read().zip(was) {
                    most = most.max((one.at[0] - was[0]).hypot(one.at[2] - was[2]) / DT);
                }
            }
            most
        };
        run(&mut crowd, &mut barrel, 10);
        barrel.0 = None;
        crowd.set_ground(0, Plan::new(barrel.ground(0.25)));
        for id in 1..=32 {
            crowd.remove(id);
        }
        crowd.set(40, body, [3.5, 0.0, z], 0.0);
        crowd.set_goal(40, go(6.5, 4.8 - z));
        let most = run(&mut crowd, &mut barrel, 300);
        let comes = first(&crowd).state == State::Stands;
        if !comes || most > body.speed * 1.05 {
            others.push((z, most, comes));
        }
    }
    assert!(
        others.is_empty(),
        "from z at up to m/s, and whether it came: {others:?}"
    );
}

#[test]
fn walkers_find_their_ways_on_grids_of_different_sizes() {
    let wall = |x: i32, z: i32| x == 10 && z != 1;
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(plan(0.5, 100, 100, wall)));
    crowd.set_ground(1, Plan::new(plan(0.5, 20, 20, wall)));
    crowd.set(1, Body::default(), [2.0, 0.0, 9.0], 0.0);
    crowd.set_goal(1, go(48.0, 48.0));
    let small = Body {
        ground: 1,
        ..Body::default()
    };
    // The way over the large one is there before the small one asks.
    for step in 0..60 * 40 {
        if step == 30 {
            crowd.set(2, small, [2.0, 0.0, 8.0], 0.0);
            crowd.set_goal(2, go(8.0, 8.0));
        }
        crowd.step(DT, &Alone);
    }
    let small = crowd.read().nth(1).unwrap();
    assert_eq!(small.state, State::Stands, "{small:?}");
    assert!(small.at[0] > 7.0, "{small:?}");
}

#[test]
fn a_stair_that_turns_back_under_its_own_floor_is_walked_round_to() {
    // Two storeys two metres apart. The stair goes down through the upper one
    // along a wall, from the far end of its hole to the near one.
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(storeys(12, 14, 4, 3)));
    crowd.set(1, Body::default(), [1.4, 2.0, 1.4], 0.0);
    crowd.set_goal(1, go(2.4, 1.2));
    crowd.set(2, Body::default(), [2.4, 0.0, 2.4], 0.0);
    let up = Goal::Go {
        to: [1.4, 2.0, 1.4],
        within: 0.3,
        yaw: None,
        whom: None,
        at_full_speed: false,
    };
    for _ in 0..20 * 60 {
        crowd.step(DT, &Alone);
    }
    let one = crowd.read().find(|walker| walker.id == 1).unwrap();
    assert!(one.at[1] < 0.1 && one.state == State::Stands, "{one:?}");
    crowd.set_goal(2, up);
    for _ in 0..20 * 60 {
        crowd.step(DT, &Alone);
    }
    let two = crowd.read().find(|walker| walker.id == 2).unwrap();
    assert!(two.at[1] > 1.9 && two.state == State::Stands, "{two:?}");
}

#[test]
fn a_jump_goes_up_a_ledge_and_over_a_gap() {
    // Up half a metre on the right, and a ditch two cells wide on the left.
    let row = "00000000##000000002222222222";
    let ground = leaping(drawn(0.5, &[row, row, row]), 3, true);
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(ground));
    let body = Body {
        leaps: true,
        ..Body::default()
    };
    crowd.set(1, body, [1.0, 0.0, 0.7], 0.0);
    crowd.set(2, Body::default(), [1.0, 0.0, 1.2], 0.0);
    for id in [1, 2] {
        crowd.set_goal(id, go(13.0, 0.7));
    }
    let mut highest = 0.0f32;
    let mut leaps = 0;
    let mut was = State::Walks;
    for _ in 0..60 * 20 {
        crowd.step(DT, &Alone);
        let walker = crowd.read().next().unwrap();
        leaps += u32::from(walker.state == State::Leaps && was != State::Leaps);
        was = walker.state;
        highest = highest.max(walker.at[1]);
    }
    let all: Vec<_> = crowd.read().collect();
    assert_eq!((all[0].state, leaps), (State::Stands, 2), "{all:?}");
    assert!((all[0].at[1] - 0.5).abs() < 0.01, "{:?}", all[0].at);
    assert!(highest > 0.7, "{highest}");
    // Who does not leap has no way.
    assert_eq!(all[1].state, State::NoWay);
}

#[test]
fn a_shut_step_or_leap_is_closed_one_way_and_opens_again() {
    let row = "00000000##0000";
    let mut ground = leaping(drawn(0.5, &[row, row]), 3, true);
    let costs = |ground: &Ground| vec![1.0; ground.len()];
    let bare = ground.clone();
    let [a, b] = [[3, 0, 0], [4, 0, 0]].map(|[x, y, z]| ground.cell_at(x, y, z));
    let from = ground.cell_at(7, 0, 0);
    let leap = bare.leaps_from(from).next().expect("over the gap").1;
    let over = [from, leap.to].map(|cell| ground.cells()[cell as usize]);
    // What is no step is left out.
    let shut = ground.shut([[[3, 0, 0], [4, 0, 0]], over, [[0, 0, 0], [5, 0, 1]]]);
    assert!(ground.set_costs(costs(&bare), shut.clone()));
    assert_eq!((ground.step(a, 0), ground.back(b, 2)), (NONE, NONE));
    assert_eq!((ground.step(b, 2), ground.back(a, 0)), (a, b));
    let onto = |ground: &Ground| ground.leaps_to(leap.to).any(|leap| leap.from == from);
    assert!(ground
        .leaps_from(from)
        .all(|(_, other)| other.to != leap.to));
    assert!(!onto(&ground) && onto(&bare));
    // The same once more is nothing new.
    let again = ground.shut([[[3, 0, 0], [4, 0, 0]], over]);
    assert!(again == shut && !ground.set_costs(costs(&bare), again));
    assert!(ground.set_costs(costs(&bare), Shut::default()));
    assert_eq!((ground.step(a, 0), ground.back(b, 2)), (b, a));
    assert!(onto(&ground));
}

#[test]
fn a_long_cart_parts_the_crowd_along_its_whole_length() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(plan(0.25, 160, 60, |_, _| false)));
    // Many who stand about, and many who cross.
    for id in 0..60 {
        let at = [
            8.0 + (id % 15) as f32 * 1.6,
            0.0,
            5.2 + (id / 15) as f32 * 1.5,
        ];
        crowd.set(id, Body::default(), at, 0.0);
    }
    for id in 60..90 {
        let x = 8.0 + (id - 60) as f32 * 0.8;
        crowd.set(id, Body::default(), [x, 0.0, 1.0], 0.0);
        crowd.set_goal(id, go(x, 13.5));
    }
    let cart = Body {
        radius: 0.7,
        length: 4.4,
        weight: 20.0,
        mover: Mover::Product,
        ..Body::default()
    };
    let yaw = std::f32::consts::FRAC_PI_2;
    crowd.set(1000, cart, [3.0, 0.0, 7.5], yaw);
    let (mut worst, mut x) = (0.0f32, 3.0);
    while x < 36.0 {
        x += 1.1 * DT;
        crowd.place(1000, [x, 0.0, 7.5], [1.1, 0.0], yaw);
        crowd.step(DT, &Alone);
        for walker in crowd.read().filter(|walker| walker.id < 1000) {
            let near = (walker.at[0] - x).clamp(-1.5, 1.5);
            let far = (walker.at[0] - x - near).hypot(walker.at[2] - 7.5);
            worst = worst.max(1.0 - far);
        }
    }
    println!("deepest in the cart {worst:.2}");
    assert!(worst < 0.2, "{worst}");
    for _ in 0..60 * 15 {
        crowd.step(DT, &Alone);
    }
    let there = crowd
        .read()
        .filter(|walker| walker.id < 1000 && walker.state == State::Stands);
    assert_eq!(there.count(), 90);
}

#[test]
fn an_ox_turns_before_it_goes() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(plan(0.25, 80, 80, |_, _| false)));
    let ox = Body {
        radius: 0.5,
        length: 2.6,
        ..Body::default()
    };
    // It looks along −z and goes along +x.
    crowd.set(1, ox, [4.0, 0.0, 10.0], 0.0);
    crowd.set_goal(1, go(16.0, 10.0));
    let mut sideways = 0.0f32;
    for _ in 0..60 * 14 {
        crowd.step(DT, &Alone);
        let ox = crowd.read().next().unwrap();
        let side = ox.velocity[0] * ox.yaw.cos() + ox.velocity[1] * ox.yaw.sin();
        sideways = sideways.max(side.abs());
    }
    assert!(sideways < 0.35, "{sideways}");
    let ox = crowd.read().next().unwrap();
    assert_eq!(ox.state, State::Stands, "{ox:?}");
}

#[test]
fn moving_the_origin_moves_everything() {
    let run = |shift: bool| {
        let mut crowd = Crowd::new();
        crowd.set_ground(0, rooms(2));
        block(&mut crowd, 0, 20, 4.0, 6.0);
        for id in 0..20 {
            crowd.set_goal(id, go(20.0 + (id % 5) as f32, 5.0 + (id / 5) as f32));
        }
        for step in 0..60 * 40 {
            if shift && step == 240 {
                crowd.shift([-16.0, 0.0, 8.0]);
            }
            crowd.step(DT, &Alone);
        }
        let by = if shift { 16.0 } else { 0.0 };
        let sum: f32 = crowd.read().map(|walker| walker.at[0] + by).sum();
        (crowd.tally().walkers - crowd.tally().walking, sum / 20.0)
    };
    let ((here, x), (there, moved)) = (run(false), run(true));
    assert_eq!((here, there), (20, 20));
    // Who stands where among the others differs a little.
    assert!((x - moved).abs() < 0.5, "{x} {moved}");
}

struct Scoped(usize);

impl Threads for Scoped {
    fn each(&self, count: usize, work: &(dyn Fn(usize) + Sync)) {
        std::thread::scope(|scope| {
            for thread in 0..self.0 {
                scope.spawn(move || (thread..count).step_by(self.0).for_each(work));
            }
        });
    }
}

#[test]
fn threads_change_nothing() {
    let run = |threads: &dyn Threads| {
        let mut crowd = Crowd::new();
        crowd.set_ground(0, rooms(2));
        block(&mut crowd, 0, 100, 2.0, 3.0);
        for id in 0..100 {
            crowd.set_goal(id, go(18.0 + (id % 10) as f32, 2.0 + (id / 10) as f32));
        }
        for _ in 0..600 {
            crowd.step(DT, threads);
        }
        crowd.read().collect::<Vec<_>>()
    };
    assert_eq!(run(&Alone), run(&Scoped(3)));
}

/// Each step of a ground: from, the way, and to.
fn steps_of(ground: &Ground) -> Vec<(u32, usize, u32)> {
    (0..ground.len() as u32)
        .flat_map(|cell| (0..8).map(move |way| (cell, way, ground.step(cell, way))))
        .filter(|(_, _, to)| *to != NONE)
        .collect()
}

#[test]
fn a_grid_without_steps_over_corners_is_walked_as_one_with_them() {
    let solid = |x: i32, z: i32| (x, z) == (20, 7) || x == 30 && z % 9 != 4;
    let [with, without] = [true, false].map(|corners| planned(0.5, [40; 2], corners, solid));
    assert!(steps_of(&with) == steps_of(&without));

    // On open floor each way takes about what its length does.
    let floor = Plan::new(planned(1.0, [40; 2], false, |_, _| false));
    let mut worst = 0.0f32;
    for eighth in 0..32 {
        let (sin, cos) = (eighth as f32 * std::f32::consts::TAU / 32.0).sin_cos();
        let mut crowd = Crowd::new();
        crowd.set_ground(0, floor.clone());
        crowd.set(1, Body::default(), [19.5, 0.0, 19.5], 0.0);
        crowd.set_goal(1, go(19.5 + cos * 14.0, 19.5 + sin * 14.0));
        let mut steps = 0;
        while crowd.tally().walking > 0 || steps == 0 {
            crowd.step(DT, &Alone);
            steps += 1;
            assert!(steps < 60 * 30, "{eighth} {:?}", crowd.read().next());
        }
        worst = worst.max(steps as f32 * DT / (14.0 / 1.4));
    }
    println!("at the worst {worst:.2} of the time its length takes");
    assert!(worst < 1.15, "{worst}");
}

#[test]
fn a_shut_way_has_no_step_over_its_corners() {
    let mut ground = planned(0.5, [12; 2], false, |_, _| false);
    let bare = steps_of(&ground);
    let count = ground.len();
    let cost = |closed: [i32; 3]| -> Vec<f32> {
        let cost = |cell: &[i32; 3]| if *cell == closed { f32::INFINITY } else { 1.0 };
        ground.cells().iter().map(cost).collect()
    };
    let one_closed = cost([5, 0, 8]);
    // A leaf between the rows 5 and 6, from wall to wall.
    let leaf = ground.shut((0..12).flat_map(|x| {
        let (near, far) = ([x, 0, 5], [x, 0, 6]);
        [[near, far], [far, near]]
    }));
    ground.set_costs(vec![1.0; count], leaf);
    let row = |cell: u32| ground.cells()[cell as usize][2];
    let through = |&&(from, _, to): &&(u32, usize, u32)| (row(from) < 6) != (row(to) < 6);
    assert_eq!(steps_of(&ground).iter().filter(through).count(), 0);
    let [near, far] = [5, 6].map(|z| ground.cell_at(3, 0, z));
    assert!(!ground.joined(near, far, false));

    ground.set_costs(one_closed, Shut::default());
    let beside = [ground.cell_at(5, 0, 7), ground.cell_at(4, 0, 8)];
    let steps = steps_of(&ground);
    let over = |(from, _, to): &(u32, usize, u32)| [*from, *to] == beside;
    assert!(!steps.iter().any(over));

    ground.set_costs(vec![1.0; count], Shut::default());
    assert_eq!(steps_of(&ground), bare);
}

#[test]
fn two_cells_of_a_column_that_lead_to_one_both_lead_to_a_goal() {
    // A stair along x whose fourth column has a cell on two levels: the way up
    // leads through the lower.
    let cell = |x: i32, y: i32, on: Option<i8>, down: Option<i8>| CellIn {
        at: [x, y, 0],
        floor: y as f32 * 0.25,
        stand: [0.0; 2],
        cost: 1.0,
        rises: [on, None, down, None, None, None, None, None],
    };
    let ground = Ground::new(
        0.25,
        vec![
            cell(0, 0, Some(0), None),
            cell(1, 0, Some(0), Some(0)),
            cell(2, 0, Some(1), Some(0)),
            cell(2, 1, Some(0), Some(-1)),
            cell(3, 1, None, Some(0)),
        ],
    );
    let top = ground.cell_at(3, 1, 0);
    let other: Vec<_> = ground.besides(top).collect();
    assert_eq!(ground.back(top, 2), ground.cell_at(2, 0, 0));
    assert_eq!(other, [(2, ground.cell_at(2, 1, 0))]);
    let mut field = Field::new(&ground, &[(top, 0.0)], false);
    let passages = Passages::none(&ground);
    field.grow(&ground, &passages, &[], f32::INFINITY, usize::MAX);
    assert_eq!(field.at(ground.cell_at(0, 0, 0), &ground), Some(0.75));
}

#[test]
fn who_stands_beyond_a_leaf_on_another_ground_is_no_queue() {
    // A leaf at z = 3 up to x = 5, on two grounds.
    let mut ground = planned(0.5, [14; 2], true, |_, _| false);
    let leaf = ground.shut((0..10).flat_map(|x| {
        (-1..=1).flat_map(move |by| {
            let (near, far) = ([x, 0, 5], [x + by, 0, 6]);
            [[near, far], [far, near]]
        })
    }));
    ground.set_costs(vec![1.0; ground.len()], leaf);
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(ground.clone()));
    crowd.set_ground(1, Plan::new(ground));
    let on = |ground: u64| Body {
        ground,
        ..Body::default()
    };
    crowd.set(1, on(1), [2.0, 0.0, 3.3], 0.0);
    crowd.set_goal(1, go(2.0, 3.4));
    (0..60).for_each(|_| crowd.step(DT, &Alone));
    crowd.set(2, on(0), [2.0, 0.0, 2.7], 0.0);
    crowd.set_goal(2, go(2.0, 3.4));
    (0..30).for_each(|_| crowd.step(DT, &Alone));
    let second = |crowd: &Crowd| crowd.read().find(|one| one.id == 2).unwrap();
    assert_eq!(second(&crowd).state, State::Walks, "{:?}", second(&crowd));
    (0..60 * 15).for_each(|_| crowd.step(DT, &Alone));
    let there = second(&crowd);
    assert!(
        there.state == State::Stands && there.at[2] > 3.0,
        "{there:?}"
    );
}

/// What a step costs in a town of 64 by 64 m, with walls every 16 m that have
/// gaps of 2 m, and stalls between.
#[test]
#[ignore = "a measurement"]
fn measure_steps() {
    let town = Plan::new(plan(0.5, 128, 128, |x, z| {
        x % 32 == 0 && !(14..18).contains(&(z % 32))
            || z % 32 == 0 && !(14..18).contains(&(x % 32))
            || (6..10).contains(&(x % 16)) && (6..8).contains(&(z % 16))
    }));
    let cores = std::thread::available_parallelism().map_or(1, |count| count.get());
    for count in [100u64, 200, 400, 800, 1600, 3200] {
        for far in [false, true] {
            let mut crowd = Crowd::new();
            crowd.set_ground(0, town.clone());
            let mut random = 1u64;
            let mut next = |below: u64| {
                random = random
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (random >> 33) % below
            };
            let spot = |next: &mut dyn FnMut(u64) -> u64| {
                [
                    next(630) as f32 * 0.1 + 0.5,
                    0.0,
                    next(630) as f32 * 0.1 + 0.5,
                ]
            };
            for id in 0..count {
                crowd.set(id, Body::default(), spot(&mut next), 0.0);
            }
            if far {
                crowd.set_focus(Focus {
                    points: vec![[32.0, 0.0, 32.0]],
                    near: 12.0,
                    far: 30.0,
                });
            }
            // Forty places that people go between.
            let places: Vec<[f32; 3]> = (0..40).map(|_| spot(&mut next)).collect();
            let (mut times, mut cells) = (Vec::new(), 0);
            for step in 0..240 {
                let there: Vec<u64> = crowd
                    .read()
                    .filter(|walker| matches!(walker.state, State::Stands | State::NoWay))
                    .map(|walker| walker.id)
                    .collect();
                for id in there {
                    if next(60) == 0 || step == 0 {
                        let to = places[next(40) as usize];
                        crowd.set_goal(
                            id,
                            Goal::Go {
                                to,
                                within: 1.0,
                                yaw: None,
                                whom: None,
                                at_full_speed: false,
                            },
                        );
                    }
                }
                let start = std::time::Instant::now();
                crowd.step(DT, &Alone);
                times.push(start.elapsed().as_secs_f64() * 1e3);
                cells += crowd.tally().cells;
            }
            times.drain(..60);
            times.sort_by(f64::total_cmp);
            let tally = crowd.tally();
            println!(
                "{count:5} walkers{}: {:.3} ms a step on one core, {:.3} at the worst; {} walk, {} fields, {} cells grown a step, {} narrow places, deepest {:.2} ({cores} cores)",
                if far { ", near 12 m, far 30 m" } else { "" },
                times[times.len() / 2],
                times[times.len() - 1],
                tally.walking,
                tally.fields,
                cells / 240,
                tally.passages,
                deepest(&crowd, 0.3),
            );
        }
    }
}

/// A yard of 20 by 20 m with a wall across that has a gate at either end.
fn two_gates() -> Plan {
    Plan::new(plan(0.25, 80, 80, |x, z| x == 40 && (6..74).contains(&z)))
}

/// What a metre costs everywhere, dearer where a point is.
fn dear(ground: &Ground, cost: impl Fn([f32; 3]) -> f32) -> Vec<f32> {
    let cells = 0..ground.len() as u32;
    cells.map(|cell| cost(ground.middle(cell))).collect()
}

#[test]
fn ways_are_found_though_costs_change_faster_than_they_grow() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, two_gates());
    crowd.set(1, Body::default(), [5.0, 0.0, 5.0], 0.0);
    crowd.set_goal(1, go(15.0, 5.0));
    let mut furthest = 0.0f32;
    for step in 0..60 * 40 {
        // The near gate is dear, now a little more and now a little less.
        if step % 3 == 0 {
            let ground = (**crowd.ground(0).unwrap()).clone();
            let more = 20.0 + (step % 2) as f32;
            let cost = dear(&ground, |[_, _, z]| if z < 3.0 { more } else { 1.0 });
            crowd.set_ground(0, Plan::with_costs(ground, cost, Shut::default()));
        }
        crowd.step(DT, &Alone);
        furthest = furthest.max(crowd.read().next().unwrap().at[2]);
    }
    let end = crowd.read().next().unwrap();
    assert!(furthest > 17.0, "went by the near gate, to {furthest}");
    assert_eq!(end.state, State::Stands);
    assert!((end.at[0] - 15.0).abs() < 0.6, "{end:?}");
}

/// New costs do not make one step find every way anew, and all find theirs.
#[test]
fn ways_are_renewed_in_turns_as_costs_change() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, two_gates());
    for id in 0..12 {
        let z = 1.0 + id as f32;
        crowd.set(id, Body::default(), [5.0, 0.0, z], 0.0);
        crowd.set_goal(id, go(15.0, z));
    }
    for _ in 0..30 {
        crowd.step(DT, &Alone);
    }
    let ground = (**crowd.ground(0).unwrap()).clone();
    let cost = dear(&ground, |[_, _, z]| if z < 3.0 { 40.0 } else { 1.0 });
    crowd.set_ground(0, Plan::with_costs(ground, cost, Shut::default()));
    let mut most = 0;
    let mut all = 0;
    for _ in 0..60 {
        crowd.step(DT, &Alone);
        most = most.max(crowd.tally().cells);
        all += crowd.tally().cells;
    }
    // A step goes over all that is as far off as the last it comes to.
    assert!(most < 9_000 && all > 4 * most, "{most} of {all}");
    for _ in 0..60 * 40 {
        crowd.step(DT, &Alone);
    }
    assert!(crowd.read().all(|one| one.state == State::Stands));
}

#[test]
fn who_wants_any_of_several_points_goes_where_the_way_costs_least() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, two_gates());
    crowd.set_points(7, vec![[15.0, 0.0, 2.0], [15.0, 0.0, 18.0]]);
    for (id, z) in [(1, 4.0), (2, 16.0)] {
        crowd.set(id, Body::default(), [5.0, 0.0, z], 0.0);
        crowd.set_goal(id, Goal::Nearest { of: 7, within: 0.5 });
    }
    let run = |crowd: &mut Crowd| {
        for _ in 0..60 * 30 {
            crowd.step(DT, &Alone);
        }
        let all: Vec<_> = crowd.read().collect();
        assert!(all.iter().all(|one| one.state == State::Stands), "{all:?}");
        all.iter().map(|one| one.at[2]).collect::<Vec<_>>()
    };
    let ends = run(&mut crowd);
    assert!(
        (ends[0] - 2.0).abs() < 1.2 && (ends[1] - 18.0).abs() < 1.2,
        "{ends:?}"
    );
    // The first gate becomes dear: both take the other one.
    let ground = (**crowd.ground(0).unwrap()).clone();
    let cost = dear(&ground, |[_, _, z]| if z < 3.0 { 40.0 } else { 1.0 });
    crowd.set_ground(0, Plan::with_costs(ground, cost, Shut::default()));
    for (id, z) in [(1, 6.0), (2, 16.0)] {
        crowd.place(id, [5.0, 0.0, z], [0.0; 2], 0.0);
    }
    let ends = run(&mut crowd);
    assert!(ends.iter().all(|z| *z > 16.0), "{ends:?}");
    // Without points there is no way.
    crowd.set_points(7, Vec::new());
    crowd.step(DT, &Alone);
    assert!(crowd.read().all(|one| one.state == State::NoWay));
}

#[test]
fn who_is_almost_at_a_burning_exit_takes_the_clear_one() {
    for (exits, ends) in [
        (vec![[10.0, 0.0, 1.0], [5.9, 0.0, 1.0]], 5.9),
        // With no other it goes through the fire.
        (vec![[10.0, 0.0, 1.0]], 10.0),
        // Or one that burns as much, and is further.
        (vec![[10.0, 0.0, 1.0], [2.0, 0.0, 1.0]], 10.0),
    ] {
        let mut crowd = Crowd::new();
        let ground = plan(0.25, 60, 8, |_, _| false);
        let burns = |[x, _, _]: [f32; 3]| if !(3.0..9.25).contains(&x) { 40.0 } else { 1.0 };
        let cost = dear(&ground, burns);
        crowd.set_ground(0, Plan::new(ground.clone()));
        crowd.set_ground(0, Plan::with_costs(ground, cost, Shut::default()));
        crowd.set_points(7, exits);
        crowd.set(1, Body::default(), [8.9, 0.0, 1.0], 0.0);
        crowd.set_goal(1, Goal::Nearest { of: 7, within: 0.3 });
        for _ in 0..60 * 12 {
            crowd.step(DT, &Alone);
        }
        let end = crowd.read().next().unwrap();
        assert_eq!(end.state, State::Stands, "{end:?}");
        assert!((end.at[0] - ends).abs() <= 0.31, "{ends}: {end:?}");
    }
}

#[test]
fn who_stands_too_deep_is_afloat_until_it_is_put_ashore() {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, Plan::new(plan(0.25, 80, 40, |_, _| false)));
    crowd.set(1, Body::default(), [2.0, 0.0, 5.0], 0.0);
    crowd.set_goal(1, go(18.0, 5.0));
    // A ford of half a metre from 5 m on, and a pit from 10 m on.
    let water = |[x, y, _]: [f32; 3], _: f32| Feeling {
        water: match x {
            x if x < 5.0 || x > 12.0 => 0.0,
            x if x < 10.0 => 0.5 - y,
            _ => 2.0 - y,
        },
        ..Feeling::default()
    };
    let run = |crowd: &mut Crowd, seconds: f32| {
        for _ in 0..(seconds / DT) as u32 {
            crowd.feel(1.2, &Alone, &water);
            crowd.step(DT, &Alone);
        }
        crowd.read().next().unwrap()
    };
    let wades = run(&mut crowd, 5.0);
    assert_eq!(wades.state, State::Walks);
    let slow = wades.velocity[0];
    assert!(wades.feels.water > 0.4 && slow < 1.25, "{wades:?}");
    let sinks = run(&mut crowd, 5.0);
    assert_eq!(sinks.state, State::Afloat);
    assert!((9.9..10.4).contains(&sinks.at[0]), "{sinks:?}");
    assert_eq!(run(&mut crowd, 1.0).at, sinks.at);
    // It swims where the product puts it, over the ground.
    crowd.place(1, [11.0, 0.6, 5.0], [0.9, 0.0], 0.0);
    let swims = run(&mut crowd, 0.1);
    assert_eq!((swims.state, swims.at), (State::Afloat, [11.0, 0.6, 5.0]));
    // Ashore it goes on to where it wanted to go.
    crowd.place(1, [12.5, 0.4, 5.0], [0.0; 2], 0.0);
    let there = run(&mut crowd, 8.0);
    assert_eq!(there.state, State::Stands);
    assert!(
        (there.at[0] - 18.0).abs() < 0.6 && there.at[1] == 0.0,
        "{there:?}"
    );
}

/// What making a ground of 256 by 256 m takes, and a field over all of it: a
/// plain, and storeys with stairs.
#[test]
#[ignore = "a measurement"]
fn measure_making_a_ground() {
    let plain = || plan(0.5, 512, 512, |x, z| x % 16 == 0 && z % 16 > 3);
    let stairs = || storeys(512, 256, 256, 40);
    let grounds: [(&str, &dyn Fn() -> Ground); 2] = [("plain", &plain), ("stairs", &stairs)];
    for (name, make) in grounds {
        let (mut made, mut grown) = (f64::INFINITY, f64::INFINITY);
        for _ in 0..10 {
            let mut ground = make();
            let costs = vec![1.0; ground.len()];
            let mut shut = costs.clone();
            shut[0] = f32::INFINITY;
            ground.set_costs(shut, Shut::default());
            let before = std::time::Instant::now();
            ground.set_costs(costs, Shut::default());
            made = made.min(before.elapsed().as_secs_f64() * 1e3);
            let passages = Passages::new(&ground);
            let mut field = Field::new(&ground, &[(5, 0.0)], false);
            let before = std::time::Instant::now();
            field.grow(&ground, &passages, &[], f32::INFINITY, usize::MAX);
            grown = grown.min(before.elapsed().as_secs_f64() * 1e3);
        }
        eprintln!("GROUND {name}: settled in {made:.2} ms, a field in {grown:.2} ms");
    }
}
/// Steps from 120 to 20 a second.
const STEPS: [f32; 4] = [1.0 / 120.0, 1.0 / 60.0, 1.0 / 30.0, 1.0 / 20.0];
const PLAYER: u64 = 9;

/// A player who stands in a room, and somebody 7 m away who walks at 3 m/s.
fn attack(body: Body, player: [f32; 2]) -> Crowd {
    let mut crowd = Crowd::new();
    crowd.set_ground(0, rooms(4));
    let stands = Body {
        mover: Mover::Product,
        ..Body::default()
    };
    crowd.set(PLAYER, stands, [player[0], 0.0, player[1]], 0.0);
    let body = Body { speed: 3.0, ..body };
    crowd.set(1, body, [player[0] - 7.0, 0.0, player[1]], 0.0);
    crowd
}

fn fighter() -> Body {
    Body {
        acceleration: 30.0,
        ..Body::default()
    }
}

/// A goal for the player.
fn at_player(x: f32, z: f32, at_full_speed: bool) -> Goal {
    Goal::Go {
        to: [x, 0.0, z],
        within: 0.3,
        yaw: None,
        whom: Some(PLAYER),
        at_full_speed,
    }
}

fn first(crowd: &Crowd) -> Reading {
    crowd.read().next().unwrap()
}

fn off(one: &Reading, x: f32, z: f32) -> f32 {
    (one.at[0] - x).hypot(one.at[2] - z)
}

#[test]
fn who_goes_for_somebody_comes_to_a_point_before_them_at_full_speed() {
    // Two metres short of the player, as one who stops there strikes.
    let (player, point) = ([10.0, 7.0], 10.0 - 2.1);
    for dt in STEPS {
        let mut crowd = attack(fighter(), player);
        crowd.set_goal(1, at_player(point, 7.0, true));
        let (mut slowest, mut last, mut took) = (f32::INFINITY, 0.0, 0.0);
        let mut furthest = 0.0f32;
        for step in 0..(4.0 / dt) as u32 {
            let was = first(&crowd);
            crowd.step(dt, &Alone);
            let one = first(&crowd);
            // How far it came in the step, for as long as it is not there.
            last = (one.at[0] - was.at[0]) / dt;
            if one.state == State::Walks {
                if off(&was, 3.0, 7.0) > 1.0 {
                    slowest = slowest.min(last);
                }
                took = (step + 1) as f32 * dt;
            }
            furthest = furthest.max(one.at[0]);
        }
        let end = first(&crowd);
        let far = off(&end, point, 7.0);
        println!(
            "1/{:.0} s: no slower than {slowest:.2} m/s, there after {took:.2} s, \
             {far:.3} m from the point, {:.3} m at most past it",
            1.0 / dt,
            furthest - point
        );
        assert_eq!((end.state, last), (State::Stands, 0.0), "{end:?}");
        assert!(slowest > 2.95 && far <= 0.3 && furthest <= point, "{end:?}");
        assert!((took - 1.6).abs() < 0.1, "{took}");
    }
}

#[test]
fn who_comes_at_full_speed_brakes_as_late_as_it_can_and_stops_at_the_point() {
    // Nobody else is there. The point is to be met within a hand's breadth.
    for acceleration in [2.0, 6.0, 30.0] {
        let mut tracks = Vec::new();
        for dt in STEPS {
            let body = Body {
                acceleration,
                ..fighter()
            };
            let mut crowd = attack(body, [10.0, 7.0]);
            crowd.remove(PLAYER);
            let goal = Goal::Go {
                to: [10.0, 0.0, 7.0],
                within: 0.05,
                yaw: None,
                whom: None,
                at_full_speed: true,
            };
            crowd.set_goal(1, goal);
            let (mut brakes, mut furthest) = (None, 0.0f32);
            let mut track = Vec::new();
            for step in 1..=(8.0 / dt).round() as u32 {
                let was = first(&crowd).at[0];
                crowd.step(dt, &Alone);
                let at = first(&crowd).at[0];
                if at > 6.0 && at - was < 2.95 * dt {
                    brakes = brakes.or(Some(10.0 - was));
                }
                furthest = furthest.max(at);
                if step % (0.1 / dt).round() as u32 == 0 {
                    track.push(at);
                }
            }
            let (end, brakes) = (first(&crowd), brakes.unwrap());
            println!(
                "{acceleration} m/s2, 1/{:.0} s: brakes {brakes:.2} m before it, ends {:.3} m short, \
                 {:.3} m at most past it",
                1.0 / dt,
                10.0 - end.at[0],
                furthest - 10.0
            );
            assert_eq!(end.state, State::Stands, "{end:?}");
            assert!(off(&end, 10.0, 7.0) <= 0.05 && furthest < 10.05, "{end:?}");
            // What it needs, and the way of a step.
            let needs = 9.0 / (2.0 * acceleration);
            assert!(brakes < needs + 3.0 * dt + 0.05, "{brakes} of {needs}");
            tracks.push(track);
        }
        let worst = (tracks.iter())
            .flat_map(|track| track.iter().zip(&tracks[1]))
            .fold(0.0f32, |worst, (a, b)| worst.max((a - b).abs()));
        println!("  {worst:.3} m apart at most");
        assert!(worst < 0.1);
    }
}

#[test]
fn everybody_else_goes_round_the_one_somebody_goes_for() {
    for dt in STEPS {
        let mut crowd = attack(fighter(), [10.0, 7.0]);
        crowd.set_goal(1, at_player(7.9, 7.0, true));
        // One whose way leads through the player, and through the first.
        let passes = Body {
            speed: 1.4,
            ..Body::default()
        };
        crowd.set(2, passes, [13.5, 0.0, 7.0], 0.0);
        crowd.set_goal(2, go(2.0, 7.0));
        let (mut nearest, mut aside) = (f32::INFINITY, 0.0f32);
        let mut others = f32::INFINITY;
        for _ in 0..(12.0 / dt) as u32 {
            crowd.step(dt, &Alone);
            let all: Vec<_> = crowd.read().collect();
            nearest = nearest.min(off(&all[1], 10.0, 7.0));
            others = others.min(off(&all[1], all[0].at[0], all[0].at[2]));
            aside = aside.max((all[1].at[2] - 7.0).abs());
        }
        let all: Vec<_> = crowd.read().collect();
        println!(
            "1/{:.0} s: {nearest:.2} m from the player, {others:.2} m from the first, \
             {aside:.2} m aside, ends {:?}",
            1.0 / dt,
            all[1].at
        );
        assert!(nearest > 0.6 && others > 0.55 && aside > 0.5);
        assert!(off(&all[1], 2.0, 7.0) < 0.6 && all[1].state == State::Stands);
        assert!(off(&all[0], 7.9, 7.0) <= 0.31, "{:?}", all[0]);
    }
}

#[test]
fn who_goes_for_somebody_never_walks_into_them() {
    // Its point is in the player, in the middle or beside it, or beyond.
    for (narrows, to) in [
        (1.0, [10.0, 7.0]),
        (1.0, [9.8, 7.1]),
        (1.0, [12.0, 7.05]),
        (0.6, [10.0, 7.0]),
        (0.6, [9.8, 7.1]),
        (0.6, [12.0, 7.05]),
    ] {
        let mut deepest = 0.0f32;
        for (dt, speed) in STEPS.into_iter().flat_map(|dt| [(dt, 3.0), (dt, 6.0)]) {
            let body = Body {
                narrows,
                ..fighter()
            };
            let mut crowd = attack(body, [10.0, 7.0]);
            crowd.set(1, Body { speed, ..body }, [3.0, 0.0, 7.0], 0.0);
            crowd.set_goal(1, at_player(to[0], to[1], true));
            let mut nearest = f32::INFINITY;
            for _ in 0..(12.0 / dt) as u32 {
                crowd.step(dt, &Alone);
                let one = first(&crowd);
                // One that turns sideways takes that much less.
                let width = 0.3 * (1.0 - (1.0 - narrows) * one.sideways);
                nearest = nearest.min(off(&one, 10.0, 7.0));
                deepest = deepest.max(0.3 + width - off(&one, 10.0, 7.0));
            }
            let end = first(&crowd);
            assert_eq!(end.state, State::Stands, "{end:?}");
            assert!(nearest < 0.63, "{nearest}");
            // Beyond the player it came by sliding past.
            assert!(to[0] < 11.0 || off(&end, to[0], to[1]) < 0.31, "{end:?}");
        }
        println!("keeps {narrows}, to {to:?}: {deepest:.4} m in the player at most");
        assert!(deepest < 0.005, "{deepest}");
    }
}

#[test]
fn a_goal_for_nobody_who_is_there_is_one_for_nobody() {
    // Somebody else stands in the way, who is gone round either way.
    let track = |whom: Option<u64>, dt: f32, at_full_speed: bool| {
        let mut crowd = attack(fighter(), [10.0, 7.0]);
        crowd.set(5, Body::default(), [6.0, 0.0, 12.0], 0.0);
        if whom == Some(5) {
            crowd.remove(5);
        }
        let goal = Goal::Go {
            to: [12.0, 0.0, 7.0],
            within: 0.3,
            yaw: None,
            whom,
            at_full_speed,
        };
        crowd.set_goal(1, goal);
        let mut track = Vec::new();
        for _ in 0..(5.0 / dt) as u32 {
            crowd.step(dt, &Alone);
            track.push(first(&crowd));
        }
        track
    };
    for (dt, fast) in STEPS.into_iter().flat_map(|dt| [(dt, false), (dt, true)]) {
        let nobody = track(None, dt, fast);
        // One who was removed, and one who never was there.
        assert_eq!(nobody, track(Some(5), dt, fast));
        assert_eq!(nobody, track(Some(77), dt, fast));
        assert!(nobody != track(Some(PLAYER), dt, fast));
    }
}

#[test]
fn who_goes_for_somebody_slows_down_as_people_do_unless_told_otherwise() {
    for dt in STEPS {
        // To the player's side, and to the same place with no player there.
        let walk = |with: bool| {
            let mut crowd = attack(fighter(), [10.0, 7.0]);
            if !with {
                crowd.remove(PLAYER);
            }
            crowd.set_goal(1, at_player(7.9, 7.0, false));
            let mut track = Vec::new();
            for _ in 0..(5.0 / dt) as u32 {
                crowd.step(dt, &Alone);
                track.push(first(&crowd));
            }
            track
        };
        let (with, alone) = (walk(true), walk(false));
        assert_eq!(with, alone);
        let near = with.iter().find(|one| off(one, 7.9, 7.0) < 0.6).unwrap();
        assert!(near.velocity[0] < 2.0, "{near:?}");
        assert_eq!(with.last().unwrap().state, State::Stands);
    }
}

#[test]
fn who_comes_at_full_speed_stops_there_round_a_corner_and_however_seldom_it_thinks() {
    // In its own room, and beside the door in the other one.
    for (to, within) in [([10.0, 7.0], 0.3), ([16.5, 6.0], 0.3), ([16.5, 6.0], 0.1)] {
        // Metres from there to where somebody looks.
        for (looks, acceleration) in [(0.0, 30.0), (0.0, 4.0), (9.0, 30.0), (50.0, 30.0)] {
            for dt in STEPS {
                let body = Body {
                    acceleration,
                    ..fighter()
                };
                let mut crowd = attack(body, [10.0, 7.0]);
                crowd.remove(PLAYER);
                crowd.set_focus(Focus {
                    points: vec![[to[0] + looks, 0.0, to[1]]],
                    near: if looks > 0.0 { 1.0 } else { 100.0 },
                    far: 12.0,
                });
                let goal = Goal::Go {
                    to: [to[0], 0.0, to[1]],
                    within,
                    yaw: None,
                    whom: None,
                    at_full_speed: true,
                };
                crowd.set_goal(1, goal);
                let (mut came, mut furthest) = (false, 0.0f32);
                for _ in 0..(10.0 / dt) as u32 {
                    crowd.step(dt, &Alone);
                    let far = off(&first(&crowd), to[0], to[1]);
                    came |= far <= within;
                    if came {
                        furthest = furthest.max(far);
                    }
                }
                let end = first(&crowd);
                assert_eq!(end.state, State::Stands, "{end:?}");
                assert!(came && furthest <= within + 1e-3, "{furthest}: {end:?}");
            }
        }
    }
}

#[test]
#[ignore = "a measurement"]
fn measure_packs() {
    for cells in [1, 2, 3, 5] {
        for count in [3, 6, 12, 24] {
            let mut all = Vec::new();
            let mut worst = 0.0f32;
            for speed in [1.4, 2.5, 4.0, 6.0] {
                for turn in 0..10 {
                    let pack = Pack {
                        narrows: 1.0,
                        cells,
                        count,
                        speed,
                        shift: turn as f32 * 0.37 - 2.0,
                    };
                    let (deep, done) = pack.goes(400);
                    worst = worst.max(deep);
                    all.push(done.unwrap_or(9999.0));
                }
            }
            all.sort_by(f32::total_cmp);
            println!(
                "door {cells} pack {count}: median {:.0} s, tenth worst {:.0}, worst {:.0}, {worst:.4} m deep",
                all[20], all[36], all[39]
            );
        }
    }
}

/// After how many seconds two groups of those who cannot turn, one on each side
/// of a door for `cells` middles, have changed sides.
fn change_sides(cells: i32, count: u64, speed: f32, shift: f32) -> Option<f32> {
    const WALL: f32 = 15.25;
    let side = |id: u64| if id.is_multiple_of(2) { -1.0 } else { 1.0 };
    let mut crowd = Crowd::new();
    crowd.set_ground(0, rooms(cells));
    for id in 0..count * 2 {
        let side = side(id);
        let (row, file) = ((id / 2 / 3) as f32, (id / 2 % 3) as f32);
        let rat = Body {
            radius: 0.58,
            height: 0.6,
            speed,
            narrows: 1.0,
            acceleration: 30.0,
            ..Body::default()
        };
        let x = WALL + side * (3.0 + row * 1.4);
        crowd.set(id, rat, [x, 0.0, 4.4 + shift + file * 1.4], 0.0);
        let to = WALL - side * (10.75 + row * 1.4);
        crowd.set_goal(id, go(to, 4.0 + file * 2.0));
    }
    for step in 0..200 * 60 {
        crowd.step(DT, &Alone);
        let there = |one: Reading| (WALL - one.at[0]) * side(one.id);
        if crowd.read().all(|one| there(one) > 0.55) {
            return Some(step as f32 * DT);
        }
    }
    None
}

#[test]
fn two_groups_who_cannot_turn_change_sides_through_a_door() {
    // Each of these locked there for good: one pushed out of the door again
    // waited for itself, or those who wait stood in the way of who came out.
    for (cells, count, speed, turn) in [
        (3, 3, 1.4, 4),
        (4, 3, 1.4, 4),
        (4, 3, 1.4, 5),
        (4, 3, 1.4, 7),
        (2, 6, 6.0, 13),
        (3, 6, 3.0, 12),
        (4, 6, 3.0, 9),
    ] {
        let took = change_sides(cells, count, speed, turn as f32 * 0.21);
        println!("door {cells}, {count} a side at {speed} m/s: {took:?} s");
        assert!(took.is_some(), "{cells} {count} {speed} {turn}");
    }
}

#[test]
#[ignore = "a measurement"]
fn measure_changing_sides() {
    std::thread::scope(|scope| {
        for cells in 2..=6 {
            for count in [3, 6] {
                scope.spawn(move || {
                    let speeds = [1.4, 3.0, 6.0].into_iter();
                    let all = speeds.flat_map(|speed| {
                        (0..160).map(move |turn| {
                            change_sides(cells, count, speed, turn as f32 * 0.021)
                        })
                    });
                    let mut all: Vec<f32> =
                        all.map(|took| took.unwrap_or(f32::INFINITY)).collect();
                    all.sort_by(f32::total_cmp);
                    let never = all.iter().filter(|took| took.is_infinite()).count();
                    println!(
                        "door {cells}, {count} a side: median {:.0} s, tenth worst {:.0}, {never} of {} never",
                        all[all.len() / 2],
                        all[all.len() * 9 / 10],
                        all.len()
                    );
                });
            }
        }
    });
}

#[test]
fn bodies_can_leave_out_dear_and_closed_areas_and_still_make_way() {
    // 16 m × 10 m floor (0.5 m cells): straight top lane (z = 6..10 m), longer
    // bottom detour (z = 0..3 m), divided by a wall at x = 3..13 m, z = 3..6 m.
    let base_ground = plan(0.5, 32, 20, |x, z| {
        (6..26).contains(&x) && (6..12).contains(&z)
    });
    let area_cells: Vec<u32> = (0..base_ground.len() as u32)
        .filter(|&cell| {
            let [x, _, z] = base_ground.cells()[cell as usize];
            (12..20).contains(&x) && z >= 12
        })
        .collect();
    assert!(!area_cells.is_empty());

    const AREA: u64 = 11;
    const OTHER: u64 = 12;

    for (label, area_cost) in [("dear", 20.0f32), ("closed", f32::INFINITY)] {
        let base_cost = vec![1.0f32; base_ground.len()];
        let mut combined = base_cost.clone();
        for &cell in &area_cells {
            combined[cell as usize] = area_cost;
        }
        let mut ground = base_ground.clone();
        ground.set_costs(combined, Shut::default());
        let plan = Plan::new(ground).with_areas(
            base_cost,
            vec![Area {
                id: AREA,
                cost: area_cost,
                cells: area_cells.clone(),
            }],
        );

        let mut crowd = Crowd::new();
        crowd.set_ground(0, plan);
        crowd.set(1, Body::default(), [1.5, 0.0, 8.0], 0.0);
        crowd.set(2, Body::default(), [1.5, 0.0, 7.2], 0.0);
        crowd.set_ignored_areas(1, &[AREA]);
        crowd.set_goal(1, go(14.5, 8.0));
        crowd.set_goal(2, go(14.5, 8.0));

        let (mut min_z_1, mut min_z_2, mut worst_deep) = (f32::INFINITY, f32::INFINITY, 0.0f32);
        for _ in 0..30 * 60 {
            crowd.step(DT, &Alone);
            worst_deep = worst_deep.max(deepest(&crowd, 0.3));
            let all: Vec<_> = crowd.read().collect();
            min_z_1 = min_z_1.min(all[0].at[2]);
            min_z_2 = min_z_2.min(all[1].at[2]);
        }
        let all: Vec<_> = crowd.read().collect();
        assert_eq!(all[0].state, State::Stands, "{label}: {:?}", all[0]);
        assert_eq!(all[1].state, State::Stands, "{label}: {:?}", all[1]);
        assert!(off(&all[0], 14.5, 8.0) < 1.0, "{label}: {:?}", all[0]);
        assert!(off(&all[1], 14.5, 8.0) < 1.0, "{label}: {:?}", all[1]);
        assert!(
            min_z_1 > 5.5,
            "{label}: walker ignoring area detoured to z={min_z_1}"
        );
        assert!(
            min_z_2 < 3.5,
            "{label}: default walker did not detour (min z={min_z_2})"
        );
        assert!(
            worst_deep < 0.12,
            "{label}: walkers did not make way for each other (deepest={worst_deep})"
        );

        // Two walkers meeting head-on on the shared corridor make way for each other.
        let mut head_on = Crowd::new();
        let base_cost = vec![1.0f32; base_ground.len()];
        let mut combined = base_cost.clone();
        for &cell in &area_cells {
            combined[cell as usize] = area_cost;
        }
        let mut ground = base_ground.clone();
        ground.set_costs(combined, Shut::default());
        head_on.set_ground(
            0,
            Plan::new(ground).with_areas(
                base_cost,
                vec![Area {
                    id: AREA,
                    cost: area_cost,
                    cells: area_cells.clone(),
                }],
            ),
        );
        head_on.set(1, Body::default(), [1.5, 0.0, 8.0], 0.0);
        head_on.set(2, Body::default(), [5.0, 0.0, 8.0], 0.0);
        head_on.set_ignored_areas(1, &[AREA]);
        head_on.set_goal(1, go(14.5, 8.0));
        head_on.set_goal(2, go(1.5, 8.0));
        let (mut min_gap, mut max_lateral) = (f32::INFINITY, 0.0f32);
        for _ in 0..20 * 60 {
            head_on.step(DT, &Alone);
            let all: Vec<_> = head_on.read().collect();
            let gap = (all[0].at[0] - all[1].at[0]).hypot(all[0].at[2] - all[1].at[2]);
            min_gap = min_gap.min(gap);
            max_lateral = max_lateral
                .max((all[0].at[2] - 8.0).abs())
                .max((all[1].at[2] - 8.0).abs());
        }
        let all: Vec<_> = head_on.read().collect();
        assert_eq!(all[0].state, State::Stands, "{label} head-on: {:?}", all[0]);
        assert_eq!(all[1].state, State::Stands, "{label} head-on: {:?}", all[1]);
        assert!(
            min_gap > 0.55 && max_lateral > 0.25,
            "{label} head-on: min_gap={min_gap}, max_lateral={max_lateral}"
        );
    }

    // Overlapping areas: leaving out only one leaves the second counting.
    let base_cost = vec![1.0f32; base_ground.len()];
    let mut combined = base_cost.clone();
    for &cell in &area_cells {
        combined[cell as usize] = f32::INFINITY;
    }
    let mut ground = base_ground.clone();
    ground.set_costs(combined, Shut::default());
    let mut overlap = Crowd::new();
    overlap.set_ground(
        0,
        Plan::new(ground).with_areas(
            base_cost,
            vec![
                Area {
                    id: AREA,
                    cost: f32::INFINITY,
                    cells: area_cells.clone(),
                },
                Area {
                    id: OTHER,
                    cost: 20.0,
                    cells: area_cells.clone(),
                },
            ],
        ),
    );
    overlap.set(1, Body::default(), [1.5, 0.0, 8.0], 0.0);
    overlap.set(2, Body::default(), [1.5, 0.0, 7.2], 0.0);
    overlap.set_ignored_areas(1, &[AREA]);
    overlap.set_ignored_areas(2, &[AREA, OTHER]);
    overlap.set_goal(1, go(14.5, 8.0));
    overlap.set_goal(2, go(14.5, 8.0));
    let (mut min_z_1, mut min_z_2) = (f32::INFINITY, f32::INFINITY);
    for _ in 0..30 * 60 {
        overlap.step(DT, &Alone);
        let all: Vec<_> = overlap.read().collect();
        min_z_1 = min_z_1.min(all[0].at[2]);
        min_z_2 = min_z_2.min(all[1].at[2]);
    }
    assert!(
        min_z_1 < 3.5,
        "leaving out only AREA should still detour around OTHER (min_z={min_z_1})"
    );
    assert!(
        min_z_2 > 5.5,
        "leaving out both AREA and OTHER should go straight (min_z={min_z_2})"
    );
}

#[test]
fn a_body_waiting_before_a_closed_area_walks_through_once_it_leaves_it_out() {
    // Single corridor (16 m × 4 m) with no detour, sealed in the middle by a Closed area.
    let base_ground = plan(0.5, 32, 8, |_, _| false);
    let area_cells: Vec<u32> = (0..base_ground.len() as u32)
        .filter(|&cell| (12..20).contains(&base_ground.cells()[cell as usize][0]))
        .collect();
    const AREA: u64 = 7;

    let base_cost = vec![1.0f32; base_ground.len()];
    let mut combined = base_cost.clone();
    for &cell in &area_cells {
        combined[cell as usize] = f32::INFINITY;
    }
    let mut ground = base_ground.clone();
    ground.set_costs(combined, Shut::default());

    let mut crowd = Crowd::new();
    crowd.set_ground(
        0,
        Plan::new(ground).with_areas(
            base_cost,
            vec![Area {
                id: AREA,
                cost: f32::INFINITY,
                cells: area_cells,
            }],
        ),
    );
    // Body 1 wants the far side (NoWay); body 2 wants inside the closed area
    // (walks up to the border and enters Stands).
    crowd.set(1, Body::default(), [2.0, 0.0, 1.5], 0.0);
    crowd.set(2, Body::default(), [5.2, 0.0, 2.5], 0.0);
    crowd.set_goal(1, go(14.0, 1.5));
    crowd.set_goal(2, go(6.5, 2.5));

    for _ in 0..3 * 60 {
        crowd.step(DT, &Alone);
    }
    let waiting: Vec<_> = crowd.read().collect();
    assert_eq!(waiting[0].state, State::NoWay, "{:?}", waiting[0]);
    assert!(waiting[0].at[0] < 6.0, "{:?}", waiting[0]);
    assert_eq!(waiting[1].state, State::Stands, "{:?}", waiting[1]);
    assert!(waiting[1].at[0] < 6.0, "{:?}", waiting[1]);

    // Both begin leaving the closed area out while waiting before it.
    crowd.set_ignored_areas(1, &[AREA]);
    crowd.set_ignored_areas(2, &[AREA]);

    for _ in 0..15 * 60 {
        crowd.step(DT, &Alone);
    }
    let through: Vec<_> = crowd.read().collect();
    assert_eq!(through[0].state, State::Stands, "{:?}", through[0]);
    assert!(off(&through[0], 14.0, 1.5) < 0.5, "{:?}", through[0]);
    assert_eq!(through[1].state, State::Stands, "{:?}", through[1]);
    assert!(off(&through[1], 6.5, 2.5) < 0.5, "{:?}", through[1]);
}

#[test]
fn danger_surcharges_and_water_hysteresis_follow_each_views_applicable_areas() {
    const AREA: u64 = 31;

    // Part A: Dear(8) + smoke surcharge 7 rounds to 16 on the default view (so
    // the 3 m straight lane costs ~58 m and detours round the ~41 m lower loop),
    // while leaving out Dear(8) pays dearer_by(1, 7, 1) = 8 (~34 m < 41 m) and
    // goes straight, matching an area-free ground with the same danger.
    let base_ground = plan(0.5, 32, 36, |x, z| {
        (6..26).contains(&x) && (6..28).contains(&z)
    });
    let zone_cells: Vec<u32> = (0..base_ground.len() as u32)
        .filter(|&cell| {
            let [x, _, z] = base_ground.cells()[cell as usize];
            (12..18).contains(&x) && z >= 28
        })
        .collect();
    let smoke = DangerCosts {
        wades: 1.2,
        cells: zone_cells
            .iter()
            .map(|&cell| DangerCell {
                cell,
                water: 0.0,
                more: 7.0,
            })
            .collect(),
    };

    // Build default costs exactly as Making::make does: areas first, then danger.
    let base_cost = vec![1.0f32; base_ground.len()];
    let mut default_cost = base_cost.clone();
    for &cell in &zone_cells {
        default_cost[cell as usize] = 8.0;
    }
    let dearer = smoke.apply(&mut default_cost, |_| (1.0, false));
    assert_eq!(dearer as usize, zone_cells.len());
    assert_eq!(default_cost[zone_cells[0] as usize], 16.0);

    let mut ground = base_ground.clone();
    ground.set_costs(default_cost.clone(), Shut::default());
    let mut crowd = Crowd::new();
    crowd.set_ground(
        0,
        Plan::new(ground)
            .with_areas(
                base_cost.clone(),
                vec![Area {
                    id: AREA,
                    cost: 8.0,
                    cells: zone_cells.clone(),
                }],
            )
            .with_dangers(smoke.clone()),
    );
    crowd.set(1, Body::default(), [1.5, 0.0, 16.0], 0.0);
    crowd.set(2, Body::default(), [1.5, 0.0, 15.2], 0.0);
    crowd.set_ignored_areas(1, &[AREA]);
    crowd.set_goal(1, go(14.5, 16.0));
    crowd.set_goal(2, go(14.5, 16.0));

    // Area-free reference crowd with the exact same smoke surcharge.
    let mut area_free_cost = base_cost.clone();
    smoke.apply(&mut area_free_cost, |_| (1.0, false));
    assert_eq!(area_free_cost[zone_cells[0] as usize], 8.0);
    let mut area_free_ground = base_ground.clone();
    area_free_ground.set_costs(area_free_cost, Shut::default());
    let mut reference = Crowd::new();
    reference.set_ground(0, Plan::new(area_free_ground));
    reference.set(1, Body::default(), [1.5, 0.0, 16.0], 0.0);
    reference.set_goal(1, go(14.5, 16.0));

    let (mut min_z_ignored, mut min_z_default, mut min_z_ref) =
        (f32::INFINITY, f32::INFINITY, f32::INFINITY);
    for _ in 0..45 * 60 {
        crowd.step(DT, &Alone);
        reference.step(DT, &Alone);
        let all: Vec<_> = crowd.read().collect();
        min_z_ignored = min_z_ignored.min(all[0].at[2]);
        min_z_default = min_z_default.min(all[1].at[2]);
        min_z_ref = min_z_ref.min(first(&reference).at[2]);
    }
    let all: Vec<_> = crowd.read().collect();
    assert_eq!(all[0].state, State::Stands, "{:?}", all[0]);
    assert_eq!(all[1].state, State::Stands, "{:?}", all[1]);
    assert_eq!(first(&reference).state, State::Stands);
    assert!(
        min_z_default < 3.5,
        "default walker with Dear(8) + smoke 7 (cost 16) must detour (min_z={min_z_default})"
    );
    assert!(
        min_z_ignored > 13.5 && min_z_ref > 13.5,
        "ignoring walker (min_z={min_z_ignored}) must match area-free route (min_z={min_z_ref})"
    );

    // Part B: Closed area + water in the (0.85 * wades, wades] band (1.1 m with
    // wades = 1.2 m). Default ground is Closed (INFINITY), but the ignoring view
    // must NOT inherit default's INFINITY for the 0.85 reopening threshold.
    let corridor = plan(0.5, 32, 8, |_, _| false);
    let mid_cells: Vec<u32> = (0..corridor.len() as u32)
        .filter(|&cell| (12..20).contains(&corridor.cells()[cell as usize][0]))
        .collect();
    let corridor_base = vec![1.0f32; corridor.len()];
    let mut corridor_closed = corridor_base.clone();
    for &cell in &mid_cells {
        corridor_closed[cell as usize] = f32::INFINITY;
    }
    let water_dangers = |depth: f32| DangerCosts {
        wades: 1.2,
        cells: mid_cells
            .iter()
            .map(|&cell| DangerCell {
                cell,
                water: depth,
                more: depth * 20.0,
            })
            .collect(),
    };
    let area = Area {
        id: AREA,
        cost: f32::INFINITY,
        cells: mid_cells.clone(),
    };

    let mut ground = corridor.clone();
    ground.set_costs(corridor_closed.clone(), Shut::default());
    let mut water_crowd = Crowd::new();
    water_crowd.set_ground(
        0,
        Plan::new(ground.clone())
            .with_areas(corridor_base.clone(), vec![area.clone()])
            .with_dangers(water_dangers(1.1)),
    );
    water_crowd.set(1, Body::default(), [2.0, 0.0, 1.5], 0.0);
    water_crowd.set(2, Body::default(), [2.0, 0.0, 2.5], 0.0);
    water_crowd.set_ignored_areas(1, &[AREA]);
    water_crowd.set_goal(1, go(14.0, 1.5));
    water_crowd.set_goal(2, go(14.0, 2.5));

    // Area-free reference at 1.1 m water: open (1.1 <= 1.2).
    let mut ref_cost = corridor_base.clone();
    water_dangers(1.1).apply(&mut ref_cost, |_| (1.0, false));
    assert!(ref_cost[mid_cells[0] as usize].is_finite());
    let mut ref_ground = corridor.clone();
    ref_ground.set_costs(ref_cost, Shut::default());
    let mut water_ref = Crowd::new();
    water_ref.set_ground(0, Plan::new(ref_ground));
    water_ref.set(1, Body::default(), [2.0, 0.0, 1.5], 0.0);
    water_ref.set_goal(1, go(14.0, 1.5));

    for _ in 0..15 * 60 {
        water_crowd.step(DT, &Alone);
        water_ref.step(DT, &Alone);
    }
    let all: Vec<_> = water_crowd.read().collect();
    assert_eq!(all[0].state, State::Stands, "{:?}", all[0]);
    assert!(
        off(&all[0], 14.0, 1.5) < 0.5 && off(&first(&water_ref), 14.0, 1.5) < 0.5,
        "ignoring walker must cross 1.1 m water like area-free route: {:?} vs {:?}",
        all[0],
        first(&water_ref)
    );
    assert_eq!(all[1].state, State::NoWay, "{:?}", all[1]);

    // Raise water above wades (1.3 m): ignoring walker's own view closes.
    water_crowd.place(1, [2.0, 0.0, 1.5], [0.0; 2], 0.0);
    let reprice_water = |crowd: &mut Crowd, depth: f32| {
        let current = (**crowd.ground(0).unwrap()).clone();
        let plan = Plan::with_costs(current, corridor_closed.clone(), Shut::default())
            .with_areas(corridor_base.clone(), vec![area.clone()])
            .with_dangers(water_dangers(depth));
        crowd.set_ground(0, plan);
    };
    reprice_water(&mut water_crowd, 1.3);
    for _ in 0..3 * 60 {
        water_crowd.step(DT, &Alone);
    }
    assert_eq!(first(&water_crowd).state, State::NoWay);

    // Recede back into the 0.85 hysteresis band (1.1 m > 1.02 m): now the
    // ignoring walker's own previous view WAS closed, so it stays closed.
    reprice_water(&mut water_crowd, 1.1);
    for _ in 0..3 * 60 {
        water_crowd.step(DT, &Alone);
    }
    assert_eq!(first(&water_crowd).state, State::NoWay);

    // Recede below 0.85 * wades (0.9 m < 1.02 m): reopens and crosses.
    reprice_water(&mut water_crowd, 0.9);
    for _ in 0..15 * 60 {
        water_crowd.step(DT, &Alone);
    }
    let all: Vec<_> = water_crowd.read().collect();
    assert_eq!(all[0].state, State::Stands, "{:?}", all[0]);
    assert!(off(&all[0], 14.0, 1.5) < 0.5, "{:?}", all[0]);
    assert_eq!(all[1].state, State::NoWay, "{:?}", all[1]);

    // Part C (R13088-3): Flood an open crossing to 1.3 m, then recede to 1.1 m
    // (stays closed until <= 1.02 m). Have the waiting walker ignore a Dear area
    // elsewhere on the grid for the first time: creating that new view must keep
    // the unrelated crossing closed at 1.1 m, and open it once water drops to 0.9 m.
    const ELSEWHERE: u64 = 32;
    let dear_elsewhere_cells: Vec<u32> = (0..corridor.len() as u32)
        .filter(|&cell| corridor.cells()[cell as usize][0] < 4)
        .collect();
    let dear_elsewhere = Area {
        id: ELSEWHERE,
        cost: 8.0,
        cells: dear_elsewhere_cells.clone(),
    };
    let default_cost_at = |depth: f32, was_flooded: bool| {
        let mut cost = corridor_base.clone();
        for &cell in &dear_elsewhere_cells {
            cost[cell as usize] = 8.0;
        }
        water_dangers(depth).apply(&mut cost, |_| (1.0, was_flooded));
        cost
    };
    let mut flooded_ground = corridor.clone();
    flooded_ground.set_costs(default_cost_at(1.3, false), Shut::default());
    let mut switch_crowd = Crowd::new();
    switch_crowd.set_ground(
        0,
        Plan::new(flooded_ground)
            .with_areas(corridor_base.clone(), vec![dear_elsewhere.clone()])
            .with_dangers(water_dangers(1.3)),
    );
    switch_crowd.set(1, Body::default(), [2.0, 0.0, 1.5], 0.0);
    switch_crowd.set_goal(1, go(14.0, 1.5));
    for _ in 0..2 * 60 {
        switch_crowd.step(DT, &Alone);
    }
    assert_eq!(first(&switch_crowd).state, State::NoWay);

    // Recede to 1.1 m (> 1.02 m): crossing stays closed.
    let current = (**switch_crowd.ground(0).unwrap()).clone();
    switch_crowd.set_ground(
        0,
        Plan::with_costs(current, default_cost_at(1.1, true), Shut::default())
            .with_areas(corridor_base.clone(), vec![dear_elsewhere.clone()])
            .with_dangers(water_dangers(1.1)),
    );
    for _ in 0..2 * 60 {
        switch_crowd.step(DT, &Alone);
    }
    assert_eq!(first(&switch_crowd).state, State::NoWay);

    // Ignore the unrelated Dear area for the first time while water is 1.1 m:
    // the flooded crossing must remain closed.
    switch_crowd.set_ignored_areas(1, &[ELSEWHERE]);
    for _ in 0..5 * 60 {
        switch_crowd.step(DT, &Alone);
    }
    let waiting = first(&switch_crowd);
    assert_eq!(waiting.state, State::NoWay, "{waiting:?}");
    assert!(waiting.at[0] < 6.0, "{waiting:?}");

    // Drop water below 1.02 m (0.9 m): now the walker crosses to its goal.
    let current = (**switch_crowd.ground(0).unwrap()).clone();
    switch_crowd.set_ground(
        0,
        Plan::with_costs(current, default_cost_at(0.9, true), Shut::default())
            .with_areas(corridor_base, vec![dear_elsewhere])
            .with_dangers(water_dangers(0.9)),
    );
    for _ in 0..15 * 60 {
        switch_crowd.step(DT, &Alone);
    }
    let crossed = first(&switch_crowd);
    assert_eq!(crossed.state, State::Stands, "{crossed:?}");
    assert!(off(&crossed, 14.0, 1.5) < 0.5, "{crossed:?}");
}
