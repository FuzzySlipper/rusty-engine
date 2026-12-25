//! Precipitation around the camera (`precipitation.wgsl`): drops 0 draws
//! nothing, more drops cover more of the view, the drops fall with time and
//! hold with it, the pass is timed, and no rain falls under a roof (the sky
//! occlusion layer). With a pixel size they are whole blocks on a screen grid.
//! Same harness as `tests/screenshots.rs`.

mod support;

use render_host_contracts::*;
use render_model::*;
use render_wgpu::{InspectionView, OffscreenTarget, RendererOptions};
use support::*;

/// A dark ground lit by a hemisphere fill, so pale drops stand out, with
/// the sky's occlusion layer (an ambient light whose shadow is the open sky).
fn scene() -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.05, 0.05, 0.07, 1.0],
        }),
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.2, 0.2, 0.2, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-80.0, -1.0, -80.0], [80.0, 0.0, 80.0], |_| 0),
            "material/ground",
        ),
        instance(20, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Hemisphere {
                color: [0.6, 0.6, 0.7],
                ground_color: [0.3, 0.3, 0.3],
                intensity: 0.5,
                enabled: true,
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(11),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.6, 0.7, 0.9],
                intensity: 0.1,
                enabled: true,
                range: Some(40.0),
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ]);
    harness
}

fn rain(drops: u32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetPrecipitation {
        precipitation: Some(PrecipitationDescriptor {
            drops,
            shape: PrecipitationShape::Streak,
            velocity: [1.0, -14.0, 0.5],
            size: 0.03,
            streak_seconds: 0.05,
            color: [2.0, 2.0, 2.2, 0.8],
            additive: false,
            radius: 15.0,
            height: 10.0,
            pixel_size: 0.0,
        }),
    })
}

/// From head height, looking out across the ground, at time `time`.
fn look(harness: &mut Harness, time: f64) -> Vec<u8> {
    harness.renderer.set_animation_time(time);
    harness.render(&camera([0.0, 1.7, 0.0], 0.0, -10.0)).1
}

/// How many pixels differ from `bare`.
fn changed(bare: &[u8], with: &[u8]) -> usize {
    bare.as_chunks::<4>()
        .0
        .iter()
        .zip(with.as_chunks::<4>().0)
        .filter(|(a, b)| {
            (0..3)
                .map(|channel| (i32::from(a[channel]) - i32::from(b[channel])).abs())
                .sum::<i32>()
                > 6
        })
        .count()
}

#[test]
fn no_drops_draw_as_without_precipitation() {
    let mut harness = scene();
    let bare = look(&mut harness, 3.0);
    harness.apply(vec![rain(0)]);
    assert_eq!(look(&mut harness, 3.0), bare);
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetPrecipitation {
            precipitation: None,
        },
    )]);
    assert_eq!(look(&mut harness, 3.0), bare);
}

#[test]
fn more_drops_fall_thicker_and_fall_with_time() {
    let mut harness = scene();
    let bare = look(&mut harness, 3.0);
    harness.apply(vec![rain(4_000)]);
    let light = changed(&bare, &look(&mut harness, 3.0));
    harness.apply(vec![rain(40_000)]);
    let heavy_frame = look(&mut harness, 3.0);
    let heavy = changed(&bare, &heavy_frame);
    let total = (WIDTH * HEIGHT) as usize;
    assert!(light > total / 400, "light rain shows: {light} of {total}");
    assert!(
        heavy > light * 3,
        "heavy rain covers more: {light} then {heavy}"
    );
    assert_eq!(
        look(&mut harness, 3.0),
        heavy_frame,
        "a held time draws the same"
    );
    assert_ne!(
        look(&mut harness, 3.4),
        heavy_frame,
        "the drops fall with time"
    );
    let passes = harness.renderer.gpu_readout().passes;
    assert!(passes.iter().any(|timing| timing.pass == "precipitation"));
}

#[test]
fn no_rain_falls_under_a_roof() {
    let open = {
        let mut harness = scene();
        let bare = look(&mut harness, 3.0);
        harness.apply(vec![rain(40_000)]);
        changed(&bare, &look(&mut harness, 3.0))
    };
    let roofed = {
        let mut harness = scene();
        // A wide low roof over the camera and the ground it looks at.
        harness.apply(vec![
            static_mesh(
                "mesh/roof",
                box_mesh([-40.0, 3.0, -40.0], [40.0, 3.5, 10.0], |_| 0),
                "material/ground",
            ),
            instance(21, None, "mesh/roof", transform([0.0; 3], 0.0, [1.0; 3])),
        ]);
        let bare = look(&mut harness, 3.0);
        harness.apply(vec![rain(40_000)]);
        changed(&bare, &look(&mut harness, 3.0))
    };
    assert!(
        roofed * 10 < open,
        "under a roof almost no rain shows: open {open}, roofed {roofed}"
    );
}

/// The side of a block in the block tests, in pixels.
const BLOCK: usize = 4;

/// Pale opaque drops over a flat clear colour, with nothing else in the view.
fn block_scene(options: RendererOptions) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..options
    });
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        },
    )]);
    harness
}

fn blocks(
    drops: u32,
    shape: PrecipitationShape,
    velocity: [f32; 3],
    pixel_size: f32,
) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetPrecipitation {
        precipitation: Some(PrecipitationDescriptor {
            drops,
            shape,
            velocity,
            size: 0.06,
            streak_seconds: 0.08,
            color: [1.0, 1.0, 1.0, 1.0],
            additive: false,
            radius: 12.0,
            height: 8.0,
            pixel_size,
        }),
    })
}

fn pixel(frame: &[u8], x: usize, y: usize) -> [u8; 4] {
    let at = (y * WIDTH as usize + x) * 4;
    [frame[at], frame[at + 1], frame[at + 2], frame[at + 3]]
}

/// The grid cells whose pixels are not all one colour, and those with any
/// drop in them.
fn broken_and_lit_cells(frame: &[u8]) -> (usize, usize) {
    let (mut broken, mut lit) = (0, 0);
    for cell_y in 0..HEIGHT as usize / BLOCK {
        for cell_x in 0..WIDTH as usize / BLOCK {
            let first = pixel(frame, cell_x * BLOCK, cell_y * BLOCK);
            let whole = (0..BLOCK * BLOCK).all(|at| {
                pixel(
                    frame,
                    cell_x * BLOCK + at % BLOCK,
                    cell_y * BLOCK + at / BLOCK,
                ) == first
            });
            broken += usize::from(!whole);
            lit += usize::from(!whole || first[..3] != [0, 0, 0]);
        }
    }
    (broken, lit)
}

/// The lit grid cells, as a set of (x, y).
fn lit_cells(frame: &[u8]) -> std::collections::BTreeSet<(i32, i32)> {
    let mut cells = std::collections::BTreeSet::new();
    for y in 0..HEIGHT as usize / BLOCK {
        for x in 0..WIDTH as usize / BLOCK {
            if pixel(frame, x * BLOCK, y * BLOCK)[..3] != [0, 0, 0] {
                cells.insert((x as i32, y as i32));
            }
        }
    }
    cells
}

/// The groups of lit cells touching at a side or corner.
fn clumps(mut cells: std::collections::BTreeSet<(i32, i32)>) -> Vec<Vec<(i32, i32)>> {
    let mut clumps = Vec::new();
    while let Some(first) = cells.pop_first() {
        let (mut clump, mut open) = (vec![first], vec![first]);
        while let Some((x, y)) = open.pop() {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if cells.remove(&(x + dx, y + dy)) {
                        clump.push((x + dx, y + dy));
                        open.push((x + dx, y + dy));
                    }
                }
            }
        }
        clumps.push(clump);
    }
    clumps
}

fn spans(clump: &[(i32, i32)]) -> (i32, i32) {
    let span = |value: fn(&(i32, i32)) -> i32| {
        let values = clump.iter().map(value);
        values.clone().max().unwrap() - values.min().unwrap() + 1
    };
    (span(|cell| cell.0), span(|cell| cell.1))
}

/// The clumps that are one streak: a block per step of their longer side,
/// running one way. Streaks that touch make a clump that is neither.
fn lines_of(clumps: &[Vec<(i32, i32)>]) -> Vec<&Vec<(i32, i32)>> {
    clumps
        .iter()
        .filter(|clump| {
            let (across, down) = spans(clump);
            let mut cells = (*clump).clone();
            cells.sort_by_key(|cell| cell.1);
            let turns = |sign: i32| {
                cells
                    .windows(2)
                    .any(|pair| (pair[1].0 - pair[0].0) * sign > 0)
            };
            clump.len() as i32 == across.max(down) && !(turns(1) && turns(-1))
        })
        .collect()
}

fn level(harness: &mut Harness, time: f64) -> Vec<u8> {
    harness.renderer.set_animation_time(time);
    harness.render(&camera([0.0, 1.7, 0.0], 0.0, 0.0)).1
}

#[test]
fn pixel_drops_are_whole_blocks_where_smooth_ones_are_not() {
    for shape in [PrecipitationShape::Streak, PrecipitationShape::Flake] {
        let velocity = [3.0, -9.0, 0.5];
        let mut harness = block_scene(RendererOptions {
            settings: RendererSettingsDescriptor {
                antialiasing: render_model::Antialiasing::Off,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        harness.apply(vec![blocks(6_000, shape, velocity, BLOCK as f32)]);
        let (broken, lit) = broken_and_lit_cells(&level(&mut harness, 3.0));
        assert!(lit > 100, "{shape:?} draws: {lit} cells");
        assert_eq!(
            broken, 0,
            "{shape:?}: {broken} of {lit} cells are not whole"
        );

        harness.apply(vec![blocks(6_000, shape, velocity, 0.0)]);
        let (broken, _) = broken_and_lit_cells(&level(&mut harness, 3.0));
        assert!(
            broken > 100,
            "{shape:?} smooth: {broken} cells are not whole"
        );
    }
}

#[test]
fn a_pixel_flake_stays_a_few_blocks_near_the_eye() {
    let mut harness = block_scene(RendererOptions::default());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetPrecipitation {
            precipitation: Some(PrecipitationDescriptor {
                drops: 40,
                shape: PrecipitationShape::Flake,
                velocity: [0.0, -1.0, 0.0],
                // Tens of pixels across at a metre, as a smooth flake.
                size: 0.3,
                streak_seconds: 0.0,
                color: [1.0, 1.0, 1.0, 1.0],
                additive: false,
                radius: 4.0,
                height: 3.0,
                pixel_size: BLOCK as f32,
            }),
        },
    )]);
    let clumps = clumps(lit_cells(&level(&mut harness, 3.0)));
    assert!(clumps.len() > 3, "flakes show: {}", clumps.len());
    let widest = clumps.iter().map(|clump| spans(clump).0).min();
    assert!(widest <= Some(3), "the smallest clump: {widest:?}");
    assert!(
        clumps.iter().filter(|clump| spans(clump).0 <= 3).count() * 10 >= clumps.len() * 8,
        "flakes stay within three blocks, unless they touch"
    );
}

#[test]
fn a_pixel_streak_is_a_stepped_line_one_block_wide() {
    let mut harness = block_scene(RendererOptions::default());
    harness.apply(vec![blocks(
        120,
        PrecipitationShape::Streak,
        [5.0, -10.0, 0.0],
        BLOCK as f32,
    )]);
    let clumps = clumps(lit_cells(&level(&mut harness, 3.0)));
    let lines = lines_of(&clumps);
    assert!(clumps.len() > 10, "streaks show: {}", clumps.len());
    assert!(
        lines.len() * 4 >= clumps.len() * 3,
        "{} of {} are one block wide",
        lines.len(),
        clumps.len()
    );
    assert!(
        lines
            .iter()
            .any(|clump| spans(clump).1 >= 3 && spans(clump).0 >= 2),
        "a streak runs at its slant"
    );
}

#[test]
fn a_pixel_streak_is_at_most_ten_blocks_however_fast_it_falls() {
    let mut harness = block_scene(RendererOptions::default());
    harness.apply(vec![blocks(
        60,
        PrecipitationShape::Streak,
        [10.0, -60.0, 0.0],
        BLOCK as f32,
    )]);
    let clumps = clumps(lit_cells(&level(&mut harness, 3.0)));
    // Two streaks can overlap along one line and read as a longer one, so
    // the cap shows in how many stop exactly at it.
    let lines = lines_of(&clumps);
    let length = |blocks: usize| lines.iter().filter(|line| line.len() == blocks).count();
    let longer = lines.iter().filter(|line| line.len() > 10).count();
    assert!(
        length(10) >= 2 && length(10) > longer,
        "streaks stop at ten blocks: {} do, {longer} run longer",
        length(10)
    );
}

#[test]
fn pixel_drops_move_in_whole_blocks() {
    let mut harness = block_scene(RendererOptions::default());
    harness.apply(vec![blocks(
        2_000,
        PrecipitationShape::Flake,
        [0.0, -0.5, 0.0],
        BLOCK as f32,
    )]);
    let first = level(&mut harness, 3.0);
    // A drop fades in and out by the same fades, in whole blocks.
    let next = level(&mut harness, 3.02);
    let (broken, _) = broken_and_lit_cells(&next);
    assert_eq!(broken, 0);
    assert_ne!(first, next, "the drops fall");
    let moved = lit_cells(&first)
        .symmetric_difference(&lit_cells(&next))
        .count();
    assert!(
        moved * 3 < lit_cells(&first).len(),
        "most hold their block between close frames: {moved} moved"
    );
}

/// The output at `render_scale`, showing `composition` of blocks 4 pixels wide.
fn scaled_frame(render_scale: f32, composition: &RendererViewComposition) -> Vec<u8> {
    let mut harness = block_scene(RendererOptions {
        settings: RendererSettingsDescriptor {
            antialiasing: render_model::Antialiasing::Off,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                render_scale,
                antialiasing: Antialiasing::Off,
                ..RendererSettingsDescriptor::DEFAULT
            },
        }),
        blocks(
            6_000,
            PrecipitationShape::Flake,
            [3.0, -9.0, 0.5],
            BLOCK as f32,
        ),
    ]);
    harness.renderer.set_animation_time(3.0);
    harness.renderer.set_view_composition(composition, 0.0);
    harness
        .renderer
        .render_view_composition(&harness.target, 0.0);
    harness.target.read_rgba(&harness.gpu)
}

const INSET: u32 = 128;

/// The primary view with an offscreen target shown beside it, pixel for
/// pixel, from the output's bottom left.
fn with_inset() -> RendererViewComposition {
    let eye = camera([0.0, 1.7, 0.0], 0.0, 0.0);
    let mut view = composition_of(eye.clone());
    view.views.push(RendererCompositionView {
        id: "inset".to_owned(),
        camera_id: eye.id.clone(),
        target: RendererViewTarget::Offscreen {
            target_id: "inset".to_owned(),
            target_revision: 1,
        },
        viewport: RendererViewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        order: 1,
        viewport_anchor: None,
    });
    view.targets.push(RendererCompositionTarget {
        id: "inset".to_owned(),
        revision: 1,
        width: INSET,
        height: INSET,
        color: RendererTargetColor::Rgba8Srgb,
        depth: RendererTargetDepth::Depth24,
        sampling: RendererTargetSampling::Nearest,
    });
    view.presentations.push(RendererCompositionPresentation {
        id: "inset".to_owned(),
        source_target_id: "inset".to_owned(),
        source_target_revision: 1,
        destination: RendererPrimaryDestination {
            kind: RendererPrimaryDestinationKind::Primary,
            viewport: RendererViewport {
                x: 0.0,
                y: 0.0,
                width: INSET as f64 / WIDTH as f64,
                height: INSET as f64 / HEIGHT as f64,
            },
        },
        order: 2,
    });
    view
}

/// The inset's pixels, from the output's bottom left.
fn inset_of(frame: &[u8]) -> Vec<[u8; 4]> {
    let top = (HEIGHT - INSET) as usize;
    (0..(INSET * INSET) as usize)
        .map(|at| pixel(frame, at % INSET as usize, top + at / INSET as usize))
        .collect()
}

/// The mean width of a run of lit pixels along rows `width` wide.
fn mean_run(pixels: &[[u8; 4]], width: usize) -> f64 {
    let (mut runs, mut lit) = (0, 0);
    for row in pixels.chunks_exact(width) {
        let mut inside = false;
        for pixel in row {
            let now = pixel[1] > 60;
            runs += usize::from(now && !inside);
            lit += usize::from(now);
            inside = now;
        }
    }
    lit as f64 / runs.max(1) as f64
}

#[test]
fn an_offscreen_view_keeps_its_block_size_whatever_the_primary_scale() {
    let view = with_inset();
    let full = inset_of(&scaled_frame(1.0, &view));
    let side = INSET as usize;
    assert!(
        full.iter().any(|pixel| pixel[..3] != [0, 0, 0]),
        "drops show in the inset"
    );
    for cell_y in 0..side / BLOCK {
        for cell_x in 0..side / BLOCK {
            let first = full[cell_y * BLOCK * side + cell_x * BLOCK];
            for at in 0..BLOCK * BLOCK {
                let (x, y) = (cell_x * BLOCK + at % BLOCK, cell_y * BLOCK + at / BLOCK);
                assert_eq!(full[y * side + x], first, "a whole block at {x}, {y}");
            }
        }
    }
    // A presentation joins the primary picture, so a scaled primary resamples
    // the inset; its blocks stay as wide, where half-size ones would halve.
    let half = inset_of(&scaled_frame(0.5, &view));
    let (full, half) = (mean_run(&full, side), mean_run(&half, side));
    assert!(
        half > full * 0.8,
        "the primary's scale leaves the inset's blocks: {full} then {half}"
    );
}

#[test]
fn a_scaled_primary_view_keeps_its_blocks_in_output_pixels() {
    let view = composition_of(camera([0.0, 1.7, 0.0], 0.0, 0.0));
    let run = |frame: Vec<u8>| {
        let pixels: Vec<[u8; 4]> = frame.as_chunks::<4>().0.to_vec();
        mean_run(&pixels, WIDTH as usize)
    };
    let (full, half) = (run(scaled_frame(1.0, &view)), run(scaled_frame(0.5, &view)));
    // Upscaling spreads a block's edges a pixel or two; a block of this size
    // in render pixels would double.
    assert!(
        half < full * 1.7,
        "as wide on the output at half scale: {full} then {half}"
    );
}

/// An anchored inspection view over the output's left half, with the same
/// eye as the primary, at `render_scale`.
fn anchored_frame(render_scale: f32) -> Vec<[u8; 4]> {
    let mut harness = block_scene(RendererOptions {
        settings: RendererSettingsDescriptor {
            antialiasing: render_model::Antialiasing::Off,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                render_scale,
                antialiasing: Antialiasing::Off,
                ..RendererSettingsDescriptor::DEFAULT
            },
        }),
        blocks(
            6_000,
            PrecipitationShape::Flake,
            [3.0, -9.0, 0.5],
            BLOCK as f32,
        ),
    ]);
    let eye = camera([0.0, 1.7, 0.0], 0.0, 0.0);
    harness.renderer.set_animation_time(3.0);
    harness
        .renderer
        .set_view_composition(&composition_of(eye.clone()), 0.0);
    harness.renderer.set_inspection_views(vec![InspectionView {
        id: "pane".to_owned(),
        pose: eye.pose,
        projection: eye.projection,
        anchor: Some("pane".to_owned()),
        focus: [0.0, 1.7, -1.0],
    }]);
    harness.renderer.set_viewport_anchors(
        [(
            "pane".to_owned(),
            RendererViewport {
                x: 0.0,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            },
        )]
        .into(),
    );
    harness
        .renderer
        .render_view_composition(&harness.target, 0.0);
    let frame = harness.target.read_rgba(&harness.gpu);
    (0..(WIDTH / 2 * HEIGHT) as usize)
        .map(|at| {
            let half = WIDTH as usize / 2;
            pixel(&frame, at % half, at / half)
        })
        .collect()
}

#[test]
fn an_anchored_inspection_view_keeps_its_blocks_in_output_pixels() {
    let half_width = WIDTH as usize / 2;
    let (full, half) = (
        mean_run(&anchored_frame(1.0), half_width),
        mean_run(&anchored_frame(0.5), half_width),
    );
    // As in the primary: upscaling spreads an edge, a doubled block doubles.
    assert!(
        half < full * 1.7,
        "as wide on the output at half scale: {full} then {half}"
    );
}

#[test]
fn pixel_drops_are_whole_blocks_when_multisampled() {
    let mut harness = block_scene(RendererOptions {
        settings: RendererSettingsDescriptor {
            antialiasing: render_model::Antialiasing::Msaa4,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.apply(vec![blocks(
        6_000,
        PrecipitationShape::Streak,
        [3.0, -9.0, 0.5],
        BLOCK as f32,
    )]);
    let (broken, lit) = broken_and_lit_cells(&level(&mut harness, 3.0));
    assert!(lit > 100, "the drops draw: {lit} cells");
    assert_eq!(broken, 0, "{broken} of {lit} cells are not whole");
}

/// In distance fog, what blends leaves the finish three textures of the
/// picture's size. Rain is fogged as it is drawn, and brings none.
#[test]
fn rain_alone_takes_no_textures_for_its_fog() {
    let mut harness = scene();
    let bare = look(&mut harness, 3.0);
    let fog = |density| {
        RenderDiff::Environment(EnvironmentOp::SetFog {
            fog: Some(FogDescriptor::Exponential {
                color: [0.05, 0.05, 0.07],
                density,
            }),
        })
    };
    harness.apply(vec![fog(0.001), rain(40_000)]);
    let thin = look(&mut harness, 3.0);
    assert!(
        changed(&bare, &thin) > (WIDTH * HEIGHT) as usize / 20,
        "it rains"
    );
    // Deep fog of the background's colour hides ground and rain alike.
    harness.apply(vec![fog(4.0)]);
    let deep = look(&mut harness, 3.0);
    harness.apply(vec![rain(0)]);
    let dry = look(&mut harness, 3.0);
    let left = changed(&dry, &deep);
    assert!(
        left < changed(&bare, &thin) / 10,
        "the fog hides the rain: {left} pixels show"
    );

    let fogged_apart = |harness: &Harness| {
        let memory = harness.gpu.memory()?;
        let label = |label: &render_wgpu::GpuMemoryLabel| label.label.contains("fogged apart");
        Some(memory.labels.iter().any(label))
    };
    if let Some(made) = fogged_apart(&harness) {
        assert!(!made, "rain made textures for its fog");
        harness.apply(vec![
            fog(0.001),
            RenderDiff::DefineMaterial {
                material: material("material/glass", [0.9, 0.2, 0.2, 0.5], None),
            },
            static_mesh(
                "mesh/pane",
                box_mesh([-1.0, 0.0, -4.1], [1.0, 2.0, -4.0], |_| 0),
                "material/glass",
            ),
            instance(21, None, "mesh/pane", transform([0.0; 3], 0.0, [1.0; 3])),
        ]);
        look(&mut harness, 3.0);
        assert_eq!(fogged_apart(&harness), Some(true), "a pane of glass does");
    }
}

/// A drop brighter than white hides as much of the ground behind it as its
/// opacity says, though it draws over the finished picture.
#[test]
fn bright_drops_hide_the_ground_by_their_opacity() {
    const LIGHT: f32 = 2.0;
    const GROUNDS: [f32; 2] = [0.1, 0.4];
    let [dark, pale] = GROUNDS.map(|ground| {
        let mut options = RendererOptions::default();
        options.settings.antialiasing = Antialiasing::Off;
        let mut harness = Harness::new(options);
        harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, 1);
        harness.apply(vec![
            RenderDiff::DefineMaterial {
                material: RenderMaterialDescriptor {
                    unlit: true,
                    ..material("material/ground", [ground, ground, ground, 1.0], None)
                },
            },
            static_mesh(
                "mesh/ground",
                box_mesh([-90.0, -90.0, -21.0], [90.0, 90.0, -20.0], |_| 0),
                "material/ground",
            ),
            instance(1, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
            RenderDiff::Environment(EnvironmentOp::SetPrecipitation {
                precipitation: Some(PrecipitationDescriptor {
                    drops: 1_000,
                    shape: PrecipitationShape::Flake,
                    velocity: [0.0, -1.0, 0.0],
                    size: 0.12,
                    streak_seconds: 0.0,
                    color: [LIGHT, LIGHT, LIGHT, 0.4],
                    additive: false,
                    radius: 8.0,
                    height: 8.0,
                    pixel_size: 0.0,
                }),
            }),
        ]);
        harness.renderer.set_animation_time(3.0);
        harness.render(&camera([0.0; 3], 0.0, 0.0)).1
    });
    let linear = |value: u8| (f32::from(value) / 255.0 + 0.055).powf(2.4) / 1.055_f32.powf(2.4);
    // All drops together: the target's 8 bits, which each drop over another
    // rounds to again, tell too little of one faint pixel, and a software
    // adapter rounds otherwise on another make of CPU.
    let (mut met, mut added, mut hid) = (0, 0.0, 0.0);
    for (dark, pale) in dark.as_chunks::<4>().0.iter().zip(pale.as_chunks::<4>().0) {
        let (dark, pale) = (linear(dark[0]), linear(pale[0]));
        let hidden = 1.0 - (pale - dark) / (GROUNDS[1] - GROUNDS[0]);
        // Drops, and none that the picture shows as white.
        if hidden > 0.1 && pale < 0.95 {
            added += dark - (1.0 - hidden) * GROUNDS[0];
            hid += hidden;
            met += 1;
        }
    }
    assert!(met > 500, "{met} pixels of drops");
    // One that hides twice its opacity would show as light 1.
    let light = added / hid;
    assert!(
        (light - LIGHT).abs() < 0.3,
        "what the drops hide and add is that of light {light:.2}"
    );
}

/// Bloom takes of drops as bright as it asks for, though they come after it.
#[test]
fn bright_flakes_bloom_and_dim_ones_do_not() {
    for (light, pixel_size, glows) in [(6.0, 0.0, true), (6.0, 4.0, true), (0.4, 0.0, false)] {
        let mut harness = scene();
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetPrecipitation {
                precipitation: Some(PrecipitationDescriptor {
                    drops: 2_000,
                    shape: PrecipitationShape::Flake,
                    velocity: [0.0, -1.0, 0.0],
                    size: 0.1,
                    streak_seconds: 0.0,
                    color: [light, light, light, 0.9],
                    additive: true,
                    radius: 15.0,
                    height: 10.0,
                    pixel_size,
                }),
            },
        )]);
        let sharp = look(&mut harness, 3.0);
        harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetBloom {
            bloom: Some(BloomDescriptor {
                threshold: 1.0,
                intensity: 0.5,
            }),
        })]);
        let around = changed(&sharp, &look(&mut harness, 3.0));
        if glows {
            assert!(
                around > (WIDTH * HEIGHT) as usize / 50,
                "a glow around flakes of {pixel_size}: {around} pixels"
            );
        } else {
            assert_eq!(around, 0, "none around dim ones");
        }
    }
}
