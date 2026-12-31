//! The sea as a scene shows it (`ocean.rs`): what lies in it, what stays
//! out of it, and that every reading of one moment shows one sea. The waves
//! themselves are held to `svc-ocean`'s in `ocean/waves.rs`.

mod support;

use std::sync::Arc;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::{Renderer, RendererOptions};
use support::*;
use svc_ocean::{Coast, CoastBeyond, Sea, SeaConditions, SeaState};

const HULL: u64 = 5;
const DEPTH: f64 = 40.0;

fn environment(op: EnvironmentOp) -> RenderDiff {
    RenderDiff::Environment(op)
}

fn sea_at(anchor: [f64; 3], conditions: SeaConditions) -> RenderDiff {
    environment(EnvironmentOp::SetOcean {
        ocean: Some(OceanDescriptor {
            sea: SeaState::new(
                Sea {
                    seed: 11,
                    depth: DEPTH,
                },
                conditions,
            ),
            coming: Vec::new(),
            epoch: 0.0,
            anchor,
            look: OceanLook::default(),
        }),
    })
}

/// A sun, a pale sky and the sea.
fn voyage(conditions: SeaConditions) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.apply(vec![
        environment(EnvironmentOp::SetBackgroundColor {
            color: [0.55, 0.65, 0.8, 1.0],
        }),
        environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
        directional([-0.4, -0.8, 0.3], false),
        sea_at([0.0; 3], conditions),
    ]);
    harness
}

/// How far two pictures lie apart: the mean over their channels, of 255.
fn apart(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    sum as f64 / a.len() as f64
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let at = 4 * (y * WIDTH + x) as usize;
    [pixels[at], pixels[at + 1], pixels[at + 2]]
}

/// An open box whose floor lies 2 m under the sea, with its space kept dry to
/// within a hair of its planks.
fn hull(harness: &mut Harness, dry: bool) {
    let wall = |name: &str, min, max| {
        [static_mesh(
            &format!("mesh/{name}"),
            box_mesh(min, max, |_| 0),
            "material/hull",
        )]
    };
    let mut ops = vec![RenderDiff::DefineMaterial {
        material: material("material/hull", [0.7, 0.2, 0.1, 1.0], None),
    }];
    let walls = [
        ("floor", [-3.0, -2.2, -3.0], [3.0, -2.0, 3.0]),
        ("left", [-3.2, -2.2, -3.2], [-3.0, 3.0, 3.2]),
        ("right", [3.0, -2.2, -3.2], [3.2, 3.0, 3.2]),
        ("ahead", [-3.2, -2.2, -3.2], [3.2, 3.0, -3.0]),
        ("astern", [-3.2, -2.2, 3.0], [3.2, 3.0, 3.2]),
    ];
    for (at, (name, min, max)) in walls.into_iter().enumerate() {
        ops.extend(wall(name, min, max));
        ops.push(instance(
            HULL + at as u64,
            None,
            &format!("mesh/{name}"),
            Transform::IDENTITY,
        ));
    }
    if dry {
        ops.push(environment(EnvironmentOp::PlaceOceanDryVolume {
            id: 1,
            volume: OceanDryVolumeDescriptor {
                node: Some(RenderHandle::new(HULL)),
                center: [0.0, 0.5, 0.0],
                half_extents: [2.98, 2.48, 2.98],
                ..OceanDryVolumeDescriptor::default()
            },
        }));
    }
    harness.apply(ops);
}

fn deck() -> RendererCompositionCamera {
    camera([0.0, 5.0, 0.0], 0.0, -8.0)
}

/// From inside the hull a metre under the sea, and from above looking into
/// it, the picture is the one without a sea; without the dry volume the
/// water fills it.
#[test]
fn a_hold_under_the_sea_stays_dry() {
    let inside = camera([0.0, -1.0, 2.0], 0.0, -10.0);
    let above = camera([0.0, 6.0, 0.0], 0.0, -80.0);
    let mut harness = voyage(SeaConditions::open_swell());
    hull(&mut harness, true);
    harness.at(20.0);
    let dry = [&inside, &above].map(|view| harness.render(view).1);
    harness.apply(vec![environment(EnvironmentOp::RemoveOceanDryVolume {
        id: 1,
    })]);
    let flooded = [&inside, &above].map(|view| harness.render(view).1);
    harness.apply(vec![environment(EnvironmentOp::SetOcean { ocean: None })]);
    let without = [&inside, &above].map(|view| harness.render(view).1);
    let middle = |pixels: &[u8]| pixel(pixels, WIDTH / 2, HEIGHT / 2);
    for view in 0..2 {
        let [dry, flooded, without] = [&dry, &flooded, &without].map(|set| middle(&set[view]));
        let far = |a: [u8; 3], b: [u8; 3]| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
        assert!(
            far(dry, without) <= 1,
            "view {view}: {dry:?} is {without:?}"
        );
        assert!(far(flooded, without) > 20, "view {view}: {flooded:?}");
    }
    // Wholly: nothing of the sea shows inside.
    assert_eq!(apart(&dry[0], &without[0]), 0.0);
}

/// An eye low in an open boat sees the sea around it to the horizon, as if
/// the boat were not dry.
#[test]
fn a_dry_boat_leaves_the_sea_around_it() {
    let mut harness = voyage(SeaConditions::sheltered_bay());
    harness.at(20.0);
    let mut eye = camera([0.0, 0.7, 0.0], 0.0, -4.0);
    eye.projection = RendererCameraProjection::Perspective {
        fov_y_degrees: 60.0,
        near: 0.1,
        far: 50_000.0,
    };
    let open = harness.render(&eye).1;
    harness.apply(vec![environment(EnvironmentOp::PlaceOceanDryVolume {
        id: 1,
        volume: OceanDryVolumeDescriptor {
            center: [0.0, 0.5, 0.0],
            half_extents: [0.8, 1.0, 1.2],
            ..OceanDryVolumeDescriptor::default()
        },
    })]);
    let boat = harness.render(&eye).1;
    // The bottom of the view is inside the boat.
    let rows = (HEIGHT * WIDTH * 4 * 3 / 4) as usize;
    assert_eq!(apart(&boat[..rows], &open[..rows]), 0.0);
}

/// From a trough, the next crest hides a wall far behind it: the ray through
/// the wave rises, and still goes through water.
#[test]
fn a_wave_above_the_eye_hides_what_stands_behind_it() {
    let mut eye = camera([0.0, -1.0, 0.0], 0.0, 0.0);
    eye.projection = RendererCameraProjection::Perspective {
        fov_y_degrees: 60.0,
        near: 0.1,
        far: 2000.0,
    };
    // Seconds at which the eye is out of the water, with the sea near it
    // higher than the eye.
    let seconds = [5.0, 6.0, 7.0];
    let seen = |walled: bool| {
        let mut harness = voyage(SeaConditions::rough_sea());
        if walled {
            harness.apply(vec![
                RenderDiff::DefineMaterial {
                    material: material("material/wall", [1.0, 0.0, 0.0, 1.0], None),
                },
                static_mesh(
                    "mesh/wall",
                    box_mesh([-900.0, -30.0, -602.0], [900.0, 500.0, -600.0], |_| 0),
                    "material/wall",
                ),
                instance(HULL, None, "mesh/wall", Transform::IDENTITY),
            ]);
        }
        seconds.map(|second| {
            harness.at(second);
            harness.render(&eye).1
        })
    };
    let red = |[red, green, blue]: [u8; 3]| red > 40 && red / 2 > green.max(blue);
    let (mut waves, mut wall) = (0, 0);
    for ((second, open), walled) in seconds.into_iter().zip(seen(false)).zip(seen(true)) {
        let sky = pixel(&open, 0, 0);
        let is_sea = |x, y| (0..3).any(|c| pixel(&open, x, y)[c].abs_diff(sky[c]) >= 12);
        // Over the horizon by more than the farthest waves stand.
        for (x, y) in (2..HEIGHT / 2 - 3).flat_map(|y| (0..WIDTH).map(move |x| (x, y))) {
            let shows = red(pixel(&walled, x, y));
            if !is_sea(x, y) {
                wall += usize::from(shows);
            } else if is_sea(x, y - 2) {
                // Inside the wave's outline.
                waves += 1;
                assert!(!shows, "second {second}: the wall shows at {x} {y}");
            }
        }
    }
    assert!(
        waves > 300 && wall > 10_000,
        "{waves} pixels of waves over the eye, {wall} of wall over them"
    );
}

/// A second view of a frame and a rebased world leave the sea as it is.
#[test]
fn another_view_or_origin_moves_nothing() {
    let run = |twice: bool, rebase: bool| {
        let mut harness = voyage(SeaConditions::rough_sea());
        let mut last = Vec::new();
        let mut view = deck();
        for frame in 0..4 {
            harness.at(50.0 + f64::from(frame) / 30.0);
            if rebase && frame == 2 {
                // 2 km, whole in f32.
                harness.apply(vec![sea_at(
                    [-2048.0, 0.0, 0.0],
                    SeaConditions::rough_sea(),
                )]);
                view.pose.position[0] = -2048.0;
            }
            last = harness.render(&view).1;
            if twice {
                last = harness.render(&view).1;
            }
        }
        last
    };
    let plain = run(false, false);
    assert_eq!(apart(&plain, &run(true, false)), 0.0, "a second view");
    let moved = apart(&plain, &run(false, true));
    assert!(moved < 0.4, "a rebase moved the picture by {moved}");
}

/// A renderer made mid-voyage from the retained scene shows the sea the
/// running one does, foam included.
#[test]
fn a_renderer_that_joins_shows_the_current_sea() {
    let mut harness = voyage(SeaConditions::rough_sea());
    let mut shown = Vec::new();
    // The foam gathers whether the sea is in view or not.
    let overhead = camera([0.0, 5.0, 0.0], 0.0, 85.0);
    for frame in 0..60 {
        harness.at(300.0 + f64::from(frame) / 12.0);
        let view = if frame < 58 { &overhead } else { &deck() };
        shown = harness.render(view).1;
    }
    let mut renderer = Renderer::new(&harness.gpu, harness.renderer.options());
    renderer.apply(&harness.world.snapshot().frame, &harness.resources);
    renderer.set_animation_time(harness.world.elapsed_seconds());
    renderer.render_offscreen(&deck(), &harness.target);
    let joined = harness.target.read_rgba(&harness.gpu);
    let off = apart(&shown, &joined);
    harness.at(309.0);
    let later = apart(&shown, &harness.render(&deck()).1);
    assert!(
        off < 0.25 * later,
        "the joiner's sea lies {off} off, four seconds of waves {later}"
    );
}

/// The scene is told of a change of conditions before it starts. Up to then
/// the sea is the one it was, and from then on the one that changes, also
/// for a renderer that first hears of it between the two.
#[test]
fn a_change_of_conditions_shows_from_its_start() {
    let sea = |state: &SeaState, coming: &[SeaState]| {
        environment(EnvironmentOp::SetOcean {
            ocean: Some(OceanDescriptor {
                sea: state.clone(),
                coming: coming.to_vec(),
                epoch: 0.0,
                anchor: [0.0; 3],
                look: OceanLook::default(),
            }),
        })
    };
    let id = Sea {
        seed: 11,
        depth: DEPTH,
    };
    let mut before = SeaState::new(id, SeaConditions::sheltered_bay());
    assert!(before.change(SeaConditions::open_swell(), 296.0, 6.0));
    let mut after = before.clone();
    assert!(after.change(SeaConditions::rough_sea(), 300.5, 2.0));
    // What a renderer draws at `time` that was told `early` before, one after
    // the other, and `late` at that moment.
    let picture = |early: &[RenderDiff], late: Option<RenderDiff>, time: f64| {
        let mut harness = voyage(SeaConditions::sheltered_bay());
        harness.apply(vec![environment(EnvironmentOp::SetOcean { ocean: None })]);
        harness.at(290.0);
        harness.render(&deck());
        for told in early {
            harness.apply(vec![told.clone()]);
            harness.render(&deck());
        }
        // The foam is found again for this one moment, whatever went before.
        harness.at(time);
        harness.apply(late.into_iter().collect());
        harness.render(&deck()).1
    };
    let changing = sea(&before, std::slice::from_ref(&after));
    for (time, now, other) in [(300.25, &before, &after), (301.5, &after, &before)] {
        let alone = picture(&[sea(now, &[])], None, time);
        let on = picture(&[sea(&before, &[]), changing.clone()], None, time);
        assert_eq!(apart(&on, &alone), 0.0, "going on, at {time}");
        let first = picture(&[], Some(changing.clone()), time);
        assert_eq!(apart(&first, &alone), 0.0, "first shown at {time}");
        // The other one would be seen, also in a software GPU's coarser waves.
        let other = apart(&picture(&[sea(other, &[])], None, time), &alone);
        assert!(other > 0.1, "at {time}: {other}");
    }
}

/// Under the sea the view takes the water's light, not the air's fog, and
/// the surface overhead lets the sky in.
#[test]
fn an_eye_in_the_sea_sees_water_and_the_sky_overhead() {
    let mut harness = voyage(SeaConditions::sheltered_bay());
    harness.apply(vec![environment(EnvironmentOp::SetFog {
        fog: Some(FogDescriptor::Exponential {
            color: [1.0, 0.0, 0.0],
            density: 0.5,
        }),
    })]);
    harness.at(5.0);
    let across = harness.render(&camera([0.0, -6.0, 0.0], 0.0, -20.0)).1;
    let [red, green, blue] = pixel(&across, WIDTH / 2, HEIGHT / 2);
    assert!(
        red < green && red < blue,
        "water, not red fog: {red} {green} {blue}"
    );
    let up = harness.render(&camera([0.0, -6.0, 0.0], 0.0, 85.0)).1;
    let sum = |[r, g, b]: [u8; 3]| u32::from(r) + u32::from(g) + u32::from(b);
    assert!(
        sum(pixel(&up, WIDTH / 2, HEIGHT / 2)) > sum(pixel(&across, WIDTH / 2, HEIGHT / 2)),
        "brighter toward the surface"
    );
    // Above it the fog is back.
    let above = harness.render(&camera([0.0, 4.0, 0.0], 0.0, -40.0)).1;
    let [red, green, _] = pixel(&above, WIDTH / 2, HEIGHT / 2);
    assert!(red > 2 * green, "fog over the sea: {red} {green}");
}

/// No drop falls under the sea, though the box they fall in reaches there.
#[test]
fn it_does_not_rain_under_the_sea() {
    let mut harness = voyage(SeaConditions::sheltered_bay());
    let rain = environment(EnvironmentOp::SetPrecipitation {
        precipitation: Some(PrecipitationDescriptor {
            drops: 40_000,
            shape: PrecipitationShape::Streak,
            velocity: [0.0, -14.0, 0.0],
            size: 0.03,
            streak_seconds: 0.05,
            color: [2.0, 2.0, 2.2, 0.8],
            additive: false,
            radius: 15.0,
            height: 10.0,
            pixel_size: 0.0,
        }),
    });
    let mut wetter = |height: f64| {
        harness.at(5.0);
        let eye = camera([0.0, height, 0.0], 0.0, -10.0);
        harness.apply(vec![environment(EnvironmentOp::SetPrecipitation {
            precipitation: None,
        })]);
        let dry = harness.render(&eye).1;
        harness.apply(vec![rain.clone()]);
        apart(&dry, &harness.render(&eye).1)
    };
    let (over, under) = (wetter(4.0), wetter(-8.0));
    assert!(over > 1.0, "it rains over the sea: {over}");
    assert_eq!(under, 0.0, "and not under it");
}

/// Where a coast gives the water to another, and in a hollow the level has
/// not reached over its bank, the sea is not drawn.
#[test]
fn the_sea_gives_way_to_a_river_and_a_dry_hollow() {
    const SIDE: usize = 121;
    let coast = |bed: Vec<f32>| Coast::new([-60.0; 2], 1.0, [SIDE; 2], bed, vec![0.0; SIDE * SIDE]);
    let samples = || (0..SIDE * SIDE).map(|at| (at % SIDE, at / SIDE));
    // The sea's to the left, a river's to the right.
    let river = Coast {
        share: samples()
            .map(|(i, _)| if i < SIDE / 2 { 1.0 } else { 0.0 })
            .collect(),
        ..coast(vec![-4.0; SIDE * SIDE])
    };
    // A bank a metre high round the ground to the right.
    let ringed = |(i, j): (usize, usize)| {
        let within =
            |by: usize| (SIDE / 2 + by..SIDE - by).contains(&i) && (by..SIDE - by).contains(&j);
        within(1) && !within(3)
    };
    let hollow = coast(
        samples()
            .map(|at| if ringed(at) { 1.0 } else { -4.0 })
            .collect(),
    );
    let mut harness = voyage(SeaConditions::sheltered_bay());
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/bed", [0.9, 0.1, 0.1, 1.0], None),
        },
        static_mesh(
            "mesh/bed",
            box_mesh([-60.0, -5.0, -60.0], [60.0, -4.0, 60.0], |_| 0),
            "material/bed",
        ),
        instance(2, None, "mesh/bed", Transform::IDENTITY),
    ]);
    harness.at(3.0);
    for (name, coast) in [("river", river), ("hollow", hollow)] {
        harness.apply(vec![environment(EnvironmentOp::SetOceanCoast {
            coast: Some(Arc::new(coast)),
        })]);
        let shown = harness.render(&camera([0.0, 12.0, 0.0], 0.0, -90.0)).1;
        let [red, green, _] = pixel(&shown, WIDTH / 4, HEIGHT / 2);
        assert!(green > red, "{name}: the sea over a red bed: {red} {green}");
        let [red, green, _] = pixel(&shown, 3 * WIDTH / 4, HEIGHT / 2);
        assert!(red > 2 * green, "{name}: the bare bed: {red} {green}");
    }
}

/// Where a river runs out under the sea, its foam stays at its own shores,
/// and it does not show through the troughs of a sea that holds the place.
#[test]
fn a_river_meets_the_sea_without_a_shore() {
    const SIDE: usize = 121;
    // The sea's to the left of −20 m, the river's to the right of 20 m.
    let coast = Coast {
        share: (0..SIDE * SIDE)
            .map(|at| (1.0 - ((at % SIDE) as f32 - 40.0) / 40.0).clamp(0.0, 1.0))
            .collect(),
        ..Coast::new(
            [-60.0; 2],
            1.0,
            [SIDE; 2],
            vec![-4.0; SIDE * SIDE],
            vec![0.0; SIDE * SIDE],
        )
    };
    // The river's foam: its shoreline width and threshold.
    let shown = |foam: Option<(f32, f32)>| {
        let mut harness = voyage(SeaConditions::sheltered_bay());
        harness.apply(vec![
            environment(EnvironmentOp::SetOceanCoast {
                coast: Some(Arc::new(coast.clone())),
            }),
            RenderDiff::DefineMaterial {
                material: material("material/bed", [0.5, 0.4, 0.3, 1.0], None),
            },
            static_mesh(
                "mesh/bed",
                box_mesh([-60.0, -5.0, -60.0], [60.0, -4.0, 60.0], |_| 0),
                "material/bed",
            ),
            instance(2, None, "mesh/bed", Transform::IDENTITY),
        ]);
        if let Some((shoreline_width, foam_threshold)) = foam {
            harness.apply(vec![
                RenderDiff::DefineMaterial {
                    material: RenderMaterialDescriptor {
                        alpha_mode: MaterialAlphaModeDescriptor::Blend,
                        water: Some(MaterialWaterDescriptor {
                            shallow_color: [0.3, 0.1, 0.0],
                            deep_color: [0.3, 0.1, 0.0],
                            depth_scale: 1.0,
                            shoreline_width,
                            foam_threshold,
                            foam_scroll: [0.0; 2],
                            normal_scroll_a: [0.0; 2],
                            normal_scroll_b: [0.0; 2],
                            wave_scale: 4.0,
                            foam_texture: None,
                            ripple_texture: None,
                            ripple_scale: 1.0,
                            absorption_color: [1.0; 3],
                            absorption_distance: 0.0,
                            refraction: 0.0,
                        }),
                        ..material("material/river", [1.0; 4], None)
                    },
                },
                static_mesh(
                    "mesh/river",
                    box_mesh([-19.0, -0.12, -60.0], [60.0, -0.02, 60.0], |_| 0),
                    "material/river",
                ),
                instance(3, None, "mesh/river", Transform::IDENTITY),
            ]);
        }
        harness.at(3.0);
        harness.render(&camera([-14.0, 12.0, 0.0], 0.0, -90.0)).1
    };
    const NO_FOAM: f32 = 2.0;
    let alone = shown(None);
    let (met, foamed) = (shown(Some((1e-4, 0.0))), shown(Some((0.5, 0.0))));
    let foamless = shown(Some((0.5, NO_FOAM)));
    assert_eq!(apart(&met, &foamless), 0.0, "thin foam where they meet");
    assert_eq!(apart(&foamed, &foamless), 0.0, "foam where the waters meet");
    assert!(apart(&met, &alone) > 1.0, "the river is not in view");
    // The picture's left third is the sea's.
    let differs = (0..HEIGHT)
        .flat_map(|y| (0..WIDTH / 3).map(move |x| (x, y)))
        .filter(|&(x, y)| pixel(&met, x, y) != pixel(&alone, x, y))
        .count();
    assert_eq!(differs, 0, "the river shows through the sea");
}

/// Beyond a local fine coast window, an outer coast (or `ClampEdge`) keeps open
/// sea from drawing over distant inland backdrop/background while distant sea
/// still draws, and omitting both preserves the open-sea default.
#[test]
fn outer_coast_and_clamp_edge_keep_sea_off_distant_inland_beyond_the_local_window() {
    // Local fine coast [-40, 40] x [-40, 40] at 4 m: sea on x <= 0, inland (share = 0) on x > 0.
    const FINE: usize = 21;
    let fine = Coast {
        share: (0..FINE * FINE)
            .map(|at| if at % FINE <= FINE / 2 { 1.0 } else { 0.0 })
            .collect(),
        ..Coast::new(
            [-40.0; 2],
            4.0,
            [FINE; 2],
            vec![-10.0; FINE * FINE],
            vec![0.0; FINE * FINE],
        )
    };
    // Coarse outer coast [-2000, 2000] x [-2000, 2000] at 200 m:
    // sea on x <= 0, inland (share = 0) on x > 0 (clamped at outer border so horizon stays dry).
    const OUTER: usize = 21;
    let outer = Coast {
        share: (0..OUTER * OUTER)
            .map(|at| if at % OUTER <= OUTER / 2 { 1.0 } else { 0.0 })
            .collect(),
        beyond: CoastBeyond::ClampEdge,
        ..Coast::new(
            [-2000.0; 2],
            200.0,
            [OUTER; 2],
            vec![-20.0; OUTER * OUTER],
            vec![0.0; OUTER * OUTER],
        )
    };

    let mut harness = voyage(SeaConditions::sheltered_bay());
    // Distinct red background with no world depth (like a backdrop layer).
    harness.apply(vec![
        environment(EnvironmentOp::SetBackgroundColor {
            color: [0.9, 0.08, 0.08, 1.0],
        }),
        environment(EnvironmentOp::SetOceanCoast {
            coast: Some(Arc::new(fine.clone())),
        }),
    ]);
    harness.at(3.0);

    // Camera over x = 150 (past fine's x = 40 inland edge) looking straight down at y = 0,
    // and camera over x = -150 (past fine's x = -40 seaward edge) looking straight down.
    let inland_view = camera([150.0, 20.0, 0.0], 0.0, -90.0);
    let sea_view = camera([-150.0, 20.0, 0.0], 0.0, -90.0);
    let is_red = |[r, g, b]: [u8; 3]| r > 2 * g && r > 2 * b;

    // Default (no outer coast, OpenSea): past x = 40 reverts to open sea, covering the red background.
    let default_inland = pixel(&harness.render(&inland_view).1, WIDTH / 2, HEIGHT / 2);
    assert!(
        !is_red(default_inland),
        "default OpenSea draws open ocean past fine inland edge: {default_inland:?}"
    );

    // With outer coast: x = 150 stays dry (red background shows), while x = -150 still draws sea.
    harness.apply(vec![environment(EnvironmentOp::SetOceanOuterCoast {
        coast: Some(Arc::new(outer)),
    })]);
    let outer_inland = pixel(&harness.render(&inland_view).1, WIDTH / 2, HEIGHT / 2);
    let outer_sea = pixel(&harness.render(&sea_view).1, WIDTH / 2, HEIGHT / 2);
    assert!(
        is_red(outer_inland),
        "outer coast keeps sea off distant inland: {outer_inland:?}"
    );
    assert!(
        !is_red(outer_sea),
        "outer coast draws sea past seaward edge: {outer_sea:?}"
    );
    // From a high coastal hill toward the horizon: inland the backdrop shows as
    // it does above the horizon, and out to sea it does not.
    let mut from_hill = |yaw: f64| {
        let view = harness.render(&camera([20.0, 80.0, 0.0], yaw, -8.0)).1;
        [HEIGHT / 2, 0].map(|y| pixel(&view, WIDTH / 2, y))
    };
    let [far_inland, above_land] = from_hill(90.0);
    assert_eq!(far_inland, above_land, "no sea far inland");
    let [far_out, above_sea] = from_hill(-90.0);
    assert_eq!(above_sea, above_land, "the backdrop above both horizons");
    assert_ne!(far_out, above_sea, "sea out from the coast");
    // Underwater pass (`Ocean::wets` / `ocean_under`): eye below sea level at x = 150 is dry.
    let under_inland = camera([150.0, -2.0, 0.0], 0.0, 0.0);
    let under_mid = pixel(&harness.render(&under_inland).1, WIDTH / 2, HEIGHT / 2);
    assert!(
        is_red(under_mid),
        "underwater pass stays dry under inland outer coast: {under_mid:?}"
    );

    // Clear outer coast and switch fine coast itself to ClampEdge: same protection without outer map.
    harness.apply(vec![
        environment(EnvironmentOp::SetOceanOuterCoast { coast: None }),
        environment(EnvironmentOp::SetOceanCoast {
            coast: Some(Arc::new(Coast {
                beyond: CoastBeyond::ClampEdge,
                ..fine
            })),
        }),
    ]);
    let clamped_inland = pixel(&harness.render(&inland_view).1, WIDTH / 2, HEIGHT / 2);
    let clamped_sea = pixel(&harness.render(&sea_view).1, WIDTH / 2, HEIGHT / 2);
    assert!(
        is_red(clamped_inland),
        "ClampEdge keeps sea off distant inland: {clamped_inland:?}"
    );
    assert!(
        !is_red(clamped_sea),
        "ClampEdge keeps sea past seaward edge: {clamped_sea:?}"
    );
}

/// Ocean surface and underwater passes bind both fine and outer coasts within
/// WebGPU's guaranteed 16 sampled textures per shader stage.
#[test]
fn ocean_with_outer_coast_renders_on_a_sixteen_texture_device() {
    let gpu =
        render_wgpu::Gpu::headless_with_sampled_texture_limit(16).expect("a 16-texture device");
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    let fine = Arc::new(Coast::new(
        [-20.0; 2],
        10.0,
        [5; 2],
        vec![-10.0; 25],
        vec![0.0; 25],
    ));
    let outer = Arc::new(Coast {
        share: (0..25)
            .map(|at| if at % 5 <= 2 { 1.0 } else { 0.0 })
            .collect(),
        beyond: CoastBeyond::ClampEdge,
        ..Coast::new([-200.0; 2], 100.0, [5; 2], vec![-20.0; 25], vec![0.0; 25])
    });
    harness.apply(vec![
        environment(EnvironmentOp::SetBackgroundColor {
            color: [0.9, 0.08, 0.08, 1.0],
        }),
        environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
        directional([-0.4, -0.8, 0.3], false),
        sea_at([0.0; 3], SeaConditions::sheltered_bay()),
        environment(EnvironmentOp::SetOceanCoast { coast: Some(fine) }),
        environment(EnvironmentOp::SetOceanOuterCoast { coast: Some(outer) }),
    ]);
    harness.at(3.0);
    // Above water looking down past the fine inland edge (surface pass).
    let inland = pixel(
        &harness.render(&camera([120.0, 20.0, 0.0], 0.0, -90.0)).1,
        WIDTH / 2,
        HEIGHT / 2,
    );
    assert!(
        inland[0] > 2 * inland[1] && inland[0] > 2 * inland[2],
        "{inland:?}"
    );
    // Underwater in the sea (exercises `ocean_under` pass at 16 textures).
    let underwater = pixel(
        &harness.render(&camera([-120.0, -2.0, 0.0], 0.0, 0.0)).1,
        WIDTH / 2,
        HEIGHT / 2,
    );
    assert!(
        !(underwater[0] > 2 * underwater[1] && underwater[0] > 2 * underwater[2]),
        "{underwater:?}"
    );
}

/// Default single-grid callers (no outer coast, `OpenSea`) keep the prior
/// `Ocean::wets` decision across the partial margin of a `share = 0` border:
/// 6 m past an 8 m grid stays dry (`!plan.wet`, so distance fog still applies),
/// while far past the margin enters underwater rendering (`plan.wet`, suppressing
/// distance fog).
#[test]
fn single_grid_default_stays_dry_across_its_share_zero_edge_margin() {
    let mut harness = voyage(SeaConditions::sheltered_bay());
    let fine = Coast {
        share: vec![0.0; 25],
        ..Coast::new([-32.0, -32.0], 8.0, [5, 5], vec![-10.0; 25], vec![0.0; 25])
    };
    let fog = environment(EnvironmentOp::SetFog {
        fog: Some(FogDescriptor::Exponential {
            color: [1.0, 0.0, 0.0],
            density: 0.8,
        }),
    });
    harness.apply(vec![
        environment(EnvironmentOp::SetOceanCoast {
            coast: Some(Arc::new(fine)),
        }),
        RenderDiff::DefineMaterial {
            material: material("material/wall", [0.8, 0.8, 0.8, 1.0], None),
        },
        static_mesh(
            "mesh/wall",
            box_mesh([-50.0, -20.0, -24.0], [50.0, 0.0, -22.0], |_| 0),
            "material/wall",
        ),
        instance(2, None, "mesh/wall", Transform::IDENTITY),
    ]);
    let mut fog_delta = |x: f64| {
        harness.at(5.0);
        let eye = camera([x, -8.0, -16.0], 0.0, 0.0);
        harness.apply(vec![environment(EnvironmentOp::SetFog { fog: None })]);
        let clear = harness.render(&eye).1;
        harness.apply(vec![fog.clone()]);
        apart(&clear, &harness.render(&eye).1)
    };
    let partial_margin = fog_delta(6.0);
    let far_open = fog_delta(20.0);
    assert!(
        partial_margin > 5.0,
        "6 m past an 8 m share-0 border keeps single-grid dry decision (distance fog applies): {partial_margin}"
    );
    assert_eq!(
        far_open, 0.0,
        "far past the 8 m margin enters underwater open sea (distance fog suppressed): {far_open}"
    );
}
