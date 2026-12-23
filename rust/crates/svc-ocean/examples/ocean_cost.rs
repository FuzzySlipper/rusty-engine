//! What the sea costs on this machine:
//! `cargo run --release -p svc-ocean --example ocean_cost`.

use std::{hint::black_box, sync::Arc, time::Instant};

use svc_ocean::{
    reference, surface::first_keyframe, waves::Workspace, Moment, SeaState, SeaWaves, BANDS,
};

fn timed(name: &str, times: u32, mut run: impl FnMut()) {
    let mut all: Vec<f64> = (0..times)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    all.sort_by(f64::total_cmp);
    println!(
        "{name}: median {:.1} µs, worst {:.1} µs",
        all[all.len() / 2],
        all[all.len() - 1]
    );
}

fn main() {
    let state = SeaState::new(reference::SHARED_SEA, reference::shared_conditions());
    timed("change of conditions", 20, || {
        black_box(SeaWaves::new(&state));
    });
    let waves = SeaWaves::new(&state);
    let mut work = Workspace::default();
    let mut index = 0;
    timed("keyframe", 400, || {
        index += 1;
        black_box(waves.keyframe(index, &mut work));
    });
    let t = 100.03;
    let first = first_keyframe(t);
    let frames = std::array::from_fn(|i| Arc::new(waves.keyframe(first + i as i64, &mut work)));
    let moment = Moment::new(&state, None, t, frames);
    timed("1000 samples, scattered over 2 km", 200, || {
        for i in 0..1000 {
            let i = f64::from(i);
            black_box(moment.sample([(i * 77.7) % 2000.0, 0.0, (i * 191.3) % 2000.0]));
        }
    });
    for bands in 2..=BANDS {
        timed(
            &format!("1000 samples over a deck, {bands} bands"),
            200,
            || {
                for i in 0..1000 {
                    let point = [f64::from(i % 40) * 0.75, 0.0, f64::from(i / 40) * 0.4];
                    black_box(moment.sample_near(point, [point[0], point[2]], bands));
                }
            },
        );
    }
    timed("100 rays, 500 m", 100, || {
        for i in 0..100 {
            let (sin, cos) = (f64::from(i) * 0.1).sin_cos();
            black_box(moment.ray([0.0, 10.0, 0.0], [cos * 0.99, -0.14, sin * 0.99], 500.0));
        }
    });
}
