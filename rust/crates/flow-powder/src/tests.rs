use super::*;

const MUSKET: Shot = Shot {
    at: [0.0, 1.5, 0.0],
    direction: [0.0, 0.0, -2.0],
    grams: 10.0,
    height: 1.5,
};

fn after(shots: &[Shot], seconds: f32, wind: [f32; 2]) -> Bank {
    let mut bank = Bank::default();
    for shot in shots {
        bank.discharge(*shot);
    }
    for _ in 0..(seconds * 60.0).round() as u32 {
        bank.step(1.0 / 60.0, wind);
    }
    bank
}

/// As far as the smoke's middle has got from the muzzle, and its hidden area.
fn middle(bank: &Bank) -> ([f32; 3], f32) {
    let hides: f32 = bank.clouds.iter().map(|cloud| cloud.hides).sum();
    let at = [0, 1, 2].map(|axis| {
        (bank.clouds.iter())
            .map(|cloud| cloud.at[axis] * cloud.hides)
            .sum::<f32>()
            / hides
    });
    (at, hides)
}

#[test]
fn a_musket_throws_its_smoke_some_metres_and_a_cannon_farther() {
    let head = |bank: &Bank| bank.clouds.iter().fold(0.0f32, |far, of| far.min(of.at[2]));
    let (early, late) = (
        head(&after(&[MUSKET], 0.1, [0.0; 2])),
        head(&after(&[MUSKET], 2.0, [0.0; 2])),
    );
    assert!((-3.5..-1.5).contains(&early), "{early}");
    assert!((-7.0..-3.5).contains(&late), "{late}");
    let gun = Shot {
        grams: 1000.0,
        ..MUSKET
    };
    let far = head(&after(&[gun], 2.0, [0.0; 2]));
    assert!((-24.0..-12.0).contains(&far), "{far}");
}

#[test]
fn a_shot_hides_who_fired_it_and_a_line_hides_itself_for_minutes() {
    // Seen from in front, a second after.
    let alone = after(&[MUSKET], 1.0, [0.0; 2]);
    let (eye, target) = ([0.0, 1.5, -30.0], [0.0, 1.5, 1.0]);
    let seen = alone.seen(eye, target);
    assert!(seen < 0.1, "{seen}");
    let beside = alone.seen([6.0, 1.5, -30.0], [6.0, 1.5, 1.0]);
    assert!(beside > 0.9, "{beside}");
    // A hundred at arm's length fire at once.
    let line: Vec<Shot> = (0..100)
        .map(|man| Shot {
            at: [man as f32 * 0.6 - 30.0, 1.5, 0.0],
            ..MUSKET
        })
        .collect();
    let bank = after(&line, 45.0, [0.0; 2]);
    let seen = bank.seen(eye, target);
    assert!(seen < 0.12, "{seen}");
    let bank = after(&line, 600.0, [0.0; 2]);
    let seen = bank.seen(eye, target);
    assert!((0.15..0.95).contains(&seen), "{seen}");
}

#[test]
fn the_wind_takes_smoke_along_and_leans_it() {
    let bank = after(&[MUSKET], 10.0, [3.0, 0.0]);
    let ([x, _, _], _) = middle(&bank);
    assert!((22.0..40.0).contains(&x), "{x}");
    // What is higher is farther on.
    assert!(bank.clouds.iter().all(|cloud| cloud.spread[3] > 0.0));
}

#[test]
fn joining_clouds_keeps_the_smoke_and_what_is_seen_through_it() {
    let line: Vec<Shot> = (0..150)
        .map(|man| Shot {
            at: [man as f32 * 0.6 - 45.0, 1.5, 0.0],
            ..MUSKET
        })
        .collect();
    let volleys = |most: u32| {
        let mut bank = Bank {
            policy: Policy {
                most,
                ..Default::default()
            },
            ..Default::default()
        };
        for volley in 0..4 {
            line.iter().for_each(|shot| bank.discharge(*shot));
            for _ in 0..if volley == 3 { 40 * 20 } else { 15 * 20 } {
                bank.step(0.05, [0.5, 0.3]);
            }
        }
        bank
    };
    let (whole, joined) = (volleys(u32::MAX), volleys(384));
    assert_eq!(whole.clouds.len(), 2400);
    assert!(joined.clouds.len() <= 384, "{}", joined.clouds.len());
    let ((_, one), (_, other)) = (middle(&whole), middle(&joined));
    assert!((one - other).abs() < 0.01 * one, "{one} {other}");
    for step in 0..12 {
        let x = step as f32 * 9.0 - 40.0;
        for (from, to) in [
            ([x, 1.6, -40.0], [x, 1.6, 40.0]),
            ([x, 1.6, 0.0], [x + 30.0, 4.0, 25.0]),
        ] {
            let (one, other) = (whole.seen(from, to), joined.seen(from, to));
            println!("at {x}: {one:.3} {other:.3}");
            assert!((one - other).abs() < 0.06, "at {x}: {one} {other}");
        }
    }
}

#[test]
fn what_a_line_takes_is_what_lies_along_it() {
    let cloud = Cloud {
        at: [1.0, 5.0, -2.0],
        hides: 30.0,
        spread: [2.0, 1.0, 3.0, 0.6, -0.4, 0.3],
        direction: [0.0; 3],
        age: 9.0,
        ground: -100.0,
        rise: 0.0,
        jet: 0.0,
    };
    let (from, to) = ([-3.0f32, 4.0, -1.0], [3.0f32, 5.5, -2.5]);
    let ([xx, yy, zz, xy, xz, yz], whole) = Spread(cloud.spread).inverse();
    let steps = 4000;
    let mut sum = 0.0f64;
    for step in 0..steps {
        let share = (step as f32 + 0.5) / steps as f32;
        let [x, y, z] =
            [0, 1, 2].map(|axis| from[axis] + (to[axis] - from[axis]) * share - cloud.at[axis]);
        let off =
            xx * x * x + yy * y * y + zz * z * z + 2.0 * (xy * x * y + xz * x * z + yz * y * z);
        sum += f64::from((-0.5 * off).exp());
    }
    let far = shape::length([0, 1, 2].map(|axis| to[axis] - from[axis]));
    let norm = std::f32::consts::TAU.powf(1.5) * whole.sqrt();
    let taken = 30.0 * sum as f32 / steps as f32 * far / norm;
    let told = cloud.along(from, to);
    assert!((taken - told).abs() < 0.002 * taken, "{taken} {told}");
}
