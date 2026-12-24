//! What the hills do to a front, against what is known of it by hand.

mod land;

use svc_weather::{Air, Brings, Fair, Front, Ground, Land, Map, Point, Weather, Window};

const CELL: f64 = 512.0;

fn ground() -> Ground {
    Ground::new(&land::land(200, CELL))
}

/// A front that stands over everything for days.
fn standing(brings: Brings, way: [f64; 2]) -> Front {
    let point = |hour: f64| Point {
        at: way.map(|along| along * hour),
        strength: 1.0,
    };
    Front {
        brings,
        radius: 1e7,
        core: 0.9,
        born: -48.0,
        step: 96.0,
        points: vec![point(-48.0), point(48.0)],
    }
}

fn raining(way: [f64; 2]) -> Front {
    let brings = Brings {
        rain: 4.0,
        cover: 1.0,
        gust: 7.0,
        ..Brings::default()
    };
    standing(brings, way)
}

/// The mean over a stretch of the ridge, away from its pass.
fn mean(weather: &Weather<'_>, x: f64, hours: f64, of: impl Fn(&Air) -> f64) -> f64 {
    let places: Vec<_> = (0..40)
        .map(|at| -12_000.0 + f64::from(at) * 300.0)
        .map(|z| [land::ridge(z) + x, z])
        .collect();
    let airs = weather.airs(&places, hours);
    airs.iter().map(of).sum::<f64>() / airs.len() as f64
}

#[test]
fn over_flat_land_the_fronts_are_as_the_game_gave_them() {
    let front = land::rain_front();
    let (fair, fronts) = (Fair::default(), [front.clone()]);
    let weather = Weather {
        fair: &fair,
        fronts: &fronts,
        ground: None,
    };
    let point = front.points[18];
    let air = weather.air(point.at, front.born + 18.0);
    assert_eq!(point.strength, 1.0);
    assert!((air.rain - 5.0).abs() < 1e-9 && air.rain_share == 1.0);
    assert!((air.cover - (1.0 - 0.78 * 0.05)).abs() < 1e-9);
    assert!((air.temperature - 8.0).abs() < 1e-9 && air.snow == 0.0);
    // 3 metres a second of fair wind and 7 of its own along its way.
    assert!((air.wind[0].hypot(air.wind[1]) - 10.0).abs() < 0.01);
    // Half way out of the outer part a front is at half its strength.
    let edge = weather.air([point.at[0], point.at[1] + 9600.0], front.born + 18.0);
    assert!((edge.rain - 2.5).abs() < 0.01, "{}", edge.rain);
    // Before and after its life there is nothing of it.
    for hours in [front.born - 0.1, front.born + 36.1] {
        assert!((weather.air(point.at, hours).cover - fair.cover).abs() < 1e-9);
    }
}

#[test]
fn it_rains_more_on_the_slope_that_faces_the_wind_and_less_behind_it() {
    let (fair, ground) = (Fair::default(), ground());
    let east = [raining([1.0, 0.0])];
    let weather = Weather {
        fair: &fair,
        fronts: &east,
        ground: Some(&ground),
    };
    let rain = |weather: &Weather<'_>, x| mean(weather, x, 12.0, |air| air.rain);
    let (before, up, down, far) = (
        rain(&weather, -12_000.0),
        rain(&weather, -3500.0),
        rain(&weather, 2500.0),
        rain(&weather, 12_000.0),
    );
    assert!((before / 4.0 - 1.0).abs() < 0.1, "{before} on the plain");
    assert!(up > before * 1.25, "{up} on the slope, {before} before it");
    assert!(down < before * 0.5, "{down} behind the ridge");
    assert!(down >= 4.0 * 0.35 - 1e-6, "what is said to come does come");
    assert!(
        far > down * 1.3,
        "{far} farther on, {down} behind the ridge"
    );
    // What rose is cloudier, what sank clearer and warmer.
    let sky = |x| mean(&weather, x, 12.0, |air| air.darkness + air.cover);
    assert!(sky(-3500.0) > sky(2500.0));
    assert!(mean(&weather, 2500.0, 12.0, |air| air.warmth) > 1.0);

    // A front from the other side has its shadow on the other side.
    let west = [raining([-1.0, 0.0])];
    let calm = Fair {
        wind: [-3.0, 0.0],
        ..fair
    };
    let back = Weather {
        fair: &calm,
        fronts: &west,
        ground: Some(&ground),
    };
    assert!(rain(&back, 2500.0) > 2.0 * rain(&back, -2500.0));
}

#[test]
fn the_wind_goes_over_and_round_and_none_of_it_is_lost() {
    let ground = ground();
    let fair = Fair {
        wind: [10.0, 0.0],
        ..Fair::default()
    };
    let weather = Weather {
        fair: &fair,
        fronts: &[],
        ground: Some(&ground),
    };
    // What comes in on one side, under a lid at 1900 metres, goes out by the
    // others.
    let land = land::land(200, CELL);
    let air = |column: usize, row: usize, axis: usize| -> f64 {
        let at = [column, row].map(|own| land.corner[0] + (own as f64 + 0.5) * CELL);
        let height = f64::from(land.height[column + row * 200]);
        weather.air(at, 12.0).wind[axis] * (1900.0 - height)
    };
    let (from, to) = (40, 108);
    let through = |column| (2..198).map(|row| air(column, row, 0)).sum::<f64>();
    let aside = (from..to).map(|column| air(column, 197, 1) - air(column, 2, 1));
    let (comes, goes) = (through(from), through(to) + aside.sum::<f64>());
    // All of it but what the highest crests hold back, where the wind is kept
    // to twice its speed.
    assert!((0.95..1.01).contains(&(goes / comes)), "{goes} of {comes}");
    let speed = |air: &Air| air.wind[0].hypot(air.wind[1]);
    let over = mean(&weather, 0.0, 12.0, speed);
    assert!(over > 12.0, "{over} over the crest");
}

#[test]
fn ground_is_wet_where_it_rained_and_dries() {
    let fair = Fair::default();
    let mut front = raining([1.0, 0.0]);
    // It stops at noon.
    front.points[1].strength = 1.0;
    front.step = 60.0;
    let fronts = [front];
    let weather = Weather {
        fair: &fair,
        fronts: &fronts,
        ground: None,
    };
    let wet = |hours| weather.air([0.0; 2], hours).wet;
    // Rain at 4 mm an hour fills 3.6 an hour; at noon, in 10 metres a
    // second of wind, 0.46 * 1.3 dries.
    assert!(
        (wet(11.9) - 3.6 / (3.6 + 0.6)).abs() < 0.02,
        "{}",
        wet(11.9)
    );
    // Then an hour takes a share of 1 - exp(-0.46 * 0.88) of it.
    let hour = wet(14.0) / wet(13.0);
    assert!((hour - (-0.44f64 * 0.88).exp()).abs() < 0.03, "{hour}");
    assert!(wet(12.0 + 16.0) < 0.1);
}

#[test]
fn fog_lies_in_a_valley_at_dawn_after_a_clear_still_night() {
    let ground = ground();
    let clear = Fair::default();
    let at = |fair: &Fair, fronts: &[Front], x: f64, hours: f64| {
        let weather = Weather {
            fair,
            fronts,
            ground: Some(&ground),
        };
        let river: Vec<_> = (-10..10)
            .map(|z| f64::from(z) * 500.0)
            .map(|z| [land::river(z) + x, z])
            .collect();
        let airs = weather.airs(&river, hours);
        airs.iter().map(|air| air.fog).sum::<f64>() / airs.len() as f64
    };
    let dawn = at(&clear, &[], 0.0, 29.5);
    assert!(dawn > 0.002, "{dawn} a metre by the river");
    assert!(at(&clear, &[], -35_000.0, 29.5) < dawn / 10.0, "open plain");
    assert_eq!(at(&clear, &[], 0.0, 36.0), 0.0, "gone by noon");
    assert_eq!(at(&clear, &[], 0.0, 18.0), 0.0, "none at dusk");
    assert_eq!(at(&clear, &[raining([1.0, 0.0])], 0.0, 29.5), 0.0);
    let off = Fair {
        valley_fog: 0.0,
        ..clear
    };
    assert_eq!(at(&off, &[], 0.0, 29.5), 0.0);
}

#[test]
fn a_map_says_what_a_question_does_and_stays_so_as_it_moves() {
    let (fair, ground) = (Fair::default(), ground());
    let fronts = [land::rain_front()];
    let weather = Weather {
        fair: &fair,
        fronts: &fronts,
        ground: Some(&ground),
    };
    let window = Window::about([3000.0, -900.0], 64, CELL, 16);
    let map = Map::new(&weather, window, 14.0, None);
    for own in [[0, 0], [30, 31], [40, 20], [63, 63]] {
        let asked = weather.air(window.centre(own), 14.0);
        assert_eq!(map.cells[own[0] + own[1] * 64], asked.into());
    }
    let on = Window::about([12_000.0, 9000.0], 64, CELL, 16);
    assert_ne!(on.corner, window.corner);
    let moved = Map::new(&weather, on, 14.0, Some(&map));
    assert_eq!(moved, Map::new(&weather, on, 14.0, None));
}

#[test]
fn a_front_turns_and_wanes_from_point_to_point() {
    let brings = Brings {
        rain: 10.0,
        ..Brings::default()
    };
    let point = |x, z, strength| Point {
        at: [x, z],
        strength,
    };
    let fronts = [Front {
        brings,
        radius: 1000.0,
        core: 0.5,
        born: 2.0,
        step: 0.5,
        points: vec![
            point(0.0, 0.0, 1.0),
            point(10_000.0, 0.0, 1.0),
            point(10_000.0, 10_000.0, 0.5),
        ],
    }];
    let fair = Fair::default();
    let weather = Weather {
        fair: &fair,
        fronts: &fronts,
        ground: None,
    };
    let rain = |at, hours| weather.air(at, hours).rain;
    assert!((rain([5000.0, 0.0], 2.25) - 10.0).abs() < 1e-9);
    assert!((rain([10_000.0, 5000.0], 2.75) - 7.5).abs() < 1e-9);
    assert_eq!(rain([5000.0, 0.0], 2.75), 0.0);
}

#[test]
fn past_the_land_is_a_flat_sea() {
    let ground = ground();
    let fair = Fair::default();
    let fronts = [raining([1.0, 0.0])];
    let weather = |ground| Weather {
        fair: &fair,
        fronts: &fronts,
        ground,
    };
    let far = [90_000.0, 0.0];
    assert_eq!(
        weather(Some(&ground)).air(far, 12.0),
        weather(None).air(far, 12.0)
    );
    let strip = Ground::new(&Land {
        corner: [0.0; 2],
        cell: CELL,
        size: [40, 1],
        height: vec![100.0; 40],
    });
    assert!(weather(Some(&strip)).air([900.0, 200.0], 12.0).rain > 0.0);
}
