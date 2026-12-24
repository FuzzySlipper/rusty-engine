//! What the weather's parts take, and pictures of what they give.
//!
//! `cargo run --release -p svc-weather --example cost [FOLDER]`

#[path = "../tests/land/mod.rs"]
mod land;

use std::{io::Write as _, time::Instant};

use svc_weather::{Cell, Fair, Front, Ground, Map, Weather, Window};

fn timed<T>(what: &str, turns: usize, mut run: impl FnMut() -> T) -> T {
    let mut spent = Vec::new();
    let mut made = None;
    for _ in 0..turns {
        let started = Instant::now();
        made = Some(run());
        spent.push(started.elapsed().as_secs_f64() * 1e3);
    }
    spent.sort_by(f64::total_cmp);
    println!(
        "{what}: {:.2} ms, worst {:.2}",
        spent[turns / 2],
        spent[turns - 1]
    );
    made.expect("a turn")
}

/// As thick on the land as a game wants them: rain on about a tenth of it.
fn many() -> Vec<Front> {
    let mut draw = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        draw ^= draw << 13;
        draw ^= draw >> 7;
        draw ^= draw << 17;
        (draw >> 11) as f64 / (1u64 << 53) as f64
    };
    (0..90)
        .map(|_| {
            let from = [next(), next()].map(|along| (along - 0.5) * 400_000.0);
            let one = land::rain_front();
            land::passing(
                one.brings,
                one.radius,
                next() * 60.0 - 36.0,
                36,
                from,
                [1500.0, 200.0],
            )
        })
        .collect()
}

fn picture(path: &str, map: &Map, value: impl Fn(&Cell) -> f32) {
    let side = map.window.side;
    let mut file = std::fs::File::create(path).expect("a picture");
    writeln!(file, "P5 {side} {side} 255").expect("written");
    let bytes: Vec<u8> = (map.cells.iter())
        .map(|cell| (value(cell).clamp(0.0, 1.0) * 255.0) as u8)
        .collect();
    file.write_all(&bytes).expect("written");
}

fn main() {
    let fair = Fair::default();
    for (side, cell) in [(256, 512.0), (400, 1000.0), (800, 512.0)] {
        let land = land::land(side, cell);
        let ground = timed(
            &format!("ground, {side} cells of {cell} m a side"),
            1,
            || Ground::new(&land),
        );
        println!("  {} MB", ground.bytes() / 1_000_000);
        timed("  and for the far map", 1, || Ground::coarse(&land, 2048.0));
    }
    let land = land::land(800, 512.0);
    let (near, far) = (Ground::new(&land), Ground::coarse(&land, 2048.0));
    let fronts = many();
    let windows = [
        (Window::about([0.0; 2], 160, 512.0, 16), Some(&near)),
        (Window::about([0.0; 2], 160, 2048.0, 16), far.as_ref()),
    ];
    for (window, ground) in windows {
        let weather = Weather {
            fair: &fair,
            fronts: &fronts,
            ground,
        };
        let what = format!("a map of {} cells of {} m a side", window.side, window.cell);
        let map = timed(&what, 9, || Map::new(&weather, window, 15.0, None));
        let on = Window {
            corner: window.corner.map(|corner| corner + 16),
            ..window
        };
        timed("  moved on by 16 cells each way", 9, || {
            Map::new(&weather, on, 15.0, Some(&map))
        });
    }
    let weather = Weather {
        fair: &fair,
        fronts: &fronts,
        ground: Some(&near),
    };
    let places: Vec<_> = (0..1000)
        .map(|at| [at as f64 * 80.0 - 40_000.0, 900.0])
        .collect();
    timed("a thousand places at one hour", 9, || {
        weather.airs(&places, 15.0)
    });
    timed("one place", 99, || weather.air([900.0, 900.0], 15.0));

    let Some(folder) = std::env::args().nth(1) else {
        return;
    };
    let day = [land::rain_front()];
    let weather = Weather {
        fronts: &day,
        ..weather
    };
    for hours in [12.0, 15.0, 18.0, 21.0, 29.5] {
        let map = Map::new(&weather, windows[0].0, hours, None);
        let to = |what: &str| format!("{folder}/{what}-{hours:04.1}.pgm");
        picture(&to("cover"), &map, |cell| cell.cover);
        picture(&to("rain"), &map, |cell| cell.rain / 10.0);
        picture(&to("wet"), &map, |cell| cell.wet);
        picture(&to("fog"), &map, |cell| cell.fog / 0.004);
    }
}
