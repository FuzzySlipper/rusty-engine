//! The weather over the land (`Weather.Show`, `land_weather.wgsl`): the ground
//! is wet where the map says it rained, fog lies as high over the land as the
//! map says, and the first weather goes over into the second. Same harness as
//! `tests/wetness.rs`.

mod support;

use std::sync::Arc;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;
use svc_weather::{Brings, Fair, Front, Map, Point, Weather, Window};

const CELLS: [f64; 2] = [512.0, 2048.0];
/// Metres of the weather `raining` and `foggy` bring about the world's zero.
const RADIUS: f64 = 10_000.0;

/// A sunlit ground with a wall far off on it.
fn scene() -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/sand", [0.8, 0.7, 0.5, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-90.0, -1.0, -90.0], [90.0, 0.0, 90.0], |_| 0),
            "material/sand",
        ),
        static_mesh(
            "mesh/wall",
            box_mesh([-60.0, 0.0, -61.0], [60.0, 90.0, -60.0], |_| 0),
            "material/sand",
        ),
        instance(20, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        instance(21, None, "mesh/wall", transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.97, 0.9],
                intensity: 2.0,
                enabled: true,
                direction: [-0.3, -0.8, -0.5],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ]);
    harness
}

fn raining() -> Brings {
    Brings {
        cover: 0.9,
        base: 900.0,
        top: 3000.0,
        rain: 5.0,
        ..Brings::default()
    }
}

/// Fog 20 metres deep through which a hundred metres can be seen.
fn foggy() -> Brings {
    Brings {
        fog: 0.04,
        fog_height: 20.0,
        ..Brings::default()
    }
}

/// The weather about the world's zero as nothing, and as `brings` has been
/// there for hours, `off` metres along x from the scene's zero.
fn map(brings: Brings, off: f64) -> WeatherMapDescriptor {
    let fair = Fair {
        cover: 0.0,
        high: 0.0,
        valley_fog: 0.0,
        ..Fair::default()
    };
    let points = [0.0; 2].map(|_| Point {
        at: [0.0; 2],
        strength: 1.0,
    });
    let fronts = [Front {
        brings,
        radius: RADIUS,
        core: 0.9,
        born: 10.0,
        step: 10.0,
        points: points.into(),
    }];
    let weather = Weather {
        fair: &fair,
        fronts: &fronts,
        ground: None,
    };
    let windows = CELLS.map(|cell| Window::about([0.0; 2], WeatherCells::SIDE, cell, 16));
    let maps = windows.map(|window| [9.0, 15.0].map(|hour| Map::new(&weather, window, hour, None)));
    WeatherMapDescriptor {
        levels: windows.map(|window| WeatherLevel::new(&window, [off, 0.0])),
        cells: Arc::new(WeatherCells::new([
            [&maps[0][0], &maps[0][1]],
            [&maps[1][0], &maps[1][1]],
        ])),
        ground: 0.0,
        from: 0.0,
        to: 10.0,
        fog_color: [0.5; 3],
    }
}

fn set(map: WeatherMapDescriptor) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetWeatherMap { map: Some(map) })
}

fn seen(harness: &mut Harness, time: f64) -> Vec<u8> {
    harness.at(time);
    harness.render(&camera([0.0, 3.0, 6.0], 0.0, 0.0)).1
}

/// Mean of the first three bytes over the rows, of the middle of the picture.
fn mean(rgba: &[u8], rows: std::ops::Range<u32>) -> f64 {
    let mut light = Vec::new();
    for row in rows {
        for column in WIDTH / 2 - 40..WIDTH / 2 + 40 {
            let pixel = &rgba[4 * (row * WIDTH + column) as usize..][..3];
            light.extend(pixel.iter().map(|&byte| f64::from(byte)));
        }
    }
    light.iter().sum::<f64>() / light.len() as f64
}

/// The ground before the camera.
fn ground(rgba: &[u8]) -> f64 {
    mean(rgba, HEIGHT - 30..HEIGHT - 4)
}

/// The far wall's foot, and 25 metres up it.
fn wall(rgba: &[u8]) -> [f64; 2] {
    [
        mean(rgba, HEIGHT / 2 - 6..HEIGHT / 2),
        mean(rgba, 0..HEIGHT / 2 - 60),
    ]
}

#[test]
fn the_ground_is_wet_where_it_rained_and_as_the_rain_comes() {
    let mut harness = scene();
    let dry = seen(&mut harness, 0.0);
    // The map's word stands in place of the scene's.
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetWetness {
        wetness: Some(WetnessDescriptor {
            wetness: 0.7,
            puddles: 0.0,
            frozen: 0.0,
        }),
    })]);
    harness.apply(vec![set(WeatherMapDescriptor {
        to: 0.0,
        ..map(raining(), 4.0 * RADIUS)
    })]);
    assert_eq!(seen(&mut harness, 0.0), dry, "forty kilometres off");
    harness.apply(vec![set(map(raining(), 0.0))]);
    let [before, half, after] = [0.0, 5.0, 10.0].map(|time| ground(&seen(&mut harness, time)));
    assert_eq!(before, ground(&dry));
    assert!(after < 0.9 * before, "{before:.1} dry, {after:.1} wet");
    assert!(
        half < before - 1.0 && half > after + 1.0,
        "{before:.1}, {half:.1}, {after:.1}"
    );
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetWetness { wetness: None }),
        RenderDiff::Environment(EnvironmentOp::SetWeatherMap { map: None }),
    ]);
    assert_eq!(seen(&mut harness, 10.0), dry);
}

#[test]
fn fog_lies_on_the_land_as_deep_as_the_map_says() {
    let mut harness = scene();
    let clear = wall(&seen(&mut harness, 0.0));
    let foggy = map(foggy(), 0.0);
    harness.apply(vec![set(foggy.clone())]);
    let fogged = wall(&seen(&mut harness, 10.0));
    let changed = [0, 1].map(|at: usize| (fogged[at] - clear[at]).abs());
    assert!(changed[0] > 15.0, "{clear:.1?} went to {fogged:.1?}");
    assert!(
        changed[1] < 0.6 * changed[0],
        "{clear:.1?} went to {fogged:.1?}"
    );
    // With the world's zero so far under the scene's, the fog is under it too.
    harness.apply(vec![set(WeatherMapDescriptor {
        ground: -40.0,
        ..foggy
    })]);
    assert_eq!(wall(&seen(&mut harness, 10.0)), clear);
}

/// A cloud layer without cover of its own leaves it to the land's weather, and
/// comes and goes with it, whichever was there first.
#[test]
fn clouds_wait_for_the_weather_and_go_with_it() {
    let sky = |harness: &mut Harness| {
        harness.at(10.0);
        harness.render(&camera([0.0, 1.0, 70.0], 180.0, 30.0)).1
    };
    let mut harness = scene();
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                volumetric_clouds: VolumetricCloudsQuality::High,
                ..Default::default()
            },
        },
    )]);
    let bare = sky(&mut harness);
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetClouds {
        clouds: Some(CloudsDescriptor {
            coverage: 0.0,
            ..Default::default()
        }),
    })]);
    assert_eq!(sky(&mut harness), bare, "no weather yet");
    harness.apply(vec![set(map(raining(), 0.0))]);
    let changed = (sky(&mut harness).iter().zip(&bare))
        .filter(|(with, without)| with.abs_diff(**without) > 8)
        .count();
    assert!(changed > bare.len() / 4, "{changed} of {}", bare.len());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetWeatherMap { map: None },
    )]);
    assert_eq!(sky(&mut harness), bare, "the weather is gone");
}

#[test]
fn the_readout_says_what_the_map_costs() {
    let mut harness = scene();
    let read = |harness: &Harness| harness.renderer.gpu_readout().weather_map;
    assert_eq!(read(&harness), None);
    harness.apply(vec![set(map(raining(), 0.0))]);
    seen(&mut harness, 2.5);
    let map = read(&harness).expect("a map");
    assert_eq!(map.refused, None);
    assert_eq!(map.gone_over, 0.25);
    assert_eq!(map.bytes, 4 * WeatherCells::WORDS as u64);
}

#[test]
fn the_map_says_between_which_heights_the_cloud_stands() {
    let up = WeatherMapDescriptor {
        ground: 40.0,
        ..map(raining(), 0.0)
    };
    // The rain is there from the map's second hour on.
    let [_, before] = up.cloud_over([0.0; 2], 0.0);
    let [_, half] = up.cloud_over([0.0; 2], 5.0);
    let [base, top] = up.cloud_over([0.0; 2], 10.0);
    assert!((base - 940.0).abs() < 5.0, "its base at {base}");
    assert!((top - 3040.0).abs() < 100.0, "its top at {top}");
    assert!(
        before < half && half < top,
        "it grows: {before}, {half}, {top}"
    );
    // The wider level's cells, and no farther than its last.
    let [_, beside] = up.cloud_over([4.0 * RADIUS as f32, 0.0], 10.0);
    assert!(beside < top, "no cloud there: {beside}");
    assert_eq!(
        up.cloud_over([1e7, 0.0], 10.0),
        up.cloud_over([2e7, 0.0], 10.0)
    );
}
