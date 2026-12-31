//! Scattered copies (#9546): a scatter patch draws its copies where a static
//! instance each would draw, as one instanced draw per mesh group culled by
//! the patch's bounds; copies take their tint, shrink away over the fade
//! distance, follow their parent and cast shadows only when asked. A
//! billboard mesh's copies stand upright and face the camera.

mod support;

use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

const POST: &str = "post";
const SPOTS: [[f32; 3]; 3] = [[-1.5, 0.0, 0.0], [0.0, 0.0, 0.0], [1.5, 0.0, 0.0]];
/// The patch's parent: the copies stand around (0, -1, -4).
const GROUND_AT: [f32; 3] = [0.0, -1.0, -4.0];

fn copy(at: [f32; 3], tint: [f32; 3]) -> ScatterInstance {
    ScatterInstance {
        translation: at,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: 1.0,
        tint,
        rank: 0.5,
    }
}

fn patch(
    handle: u64,
    parent: u64,
    copies: Vec<ScatterInstance>,
    fade: ScatterFade,
    casts: bool,
) -> RenderDiff {
    RenderDiff::CreateScatterPatch {
        handle: RenderHandle::new(handle),
        parent: Some(RenderHandle::new(parent)),
        patch: ScatterPatchDescriptor {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            instances: copies,
            fade,
            shadow_casting: if casts {
                ShadowCasting::Cast
            } else {
                ShadowCasting::None
            },
            lods: Vec::new(),
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
        },
    }
}

fn ground_node(handle: u64) -> RenderDiff {
    RenderDiff::Create {
        handle: RenderHandle::new(handle),
        parent: None,
        node: RenderNode {
            transform: transform(GROUND_AT, 0.0, [1.0; 3]),
            ..RenderNode::new(Geometry::Group)
        },
    }
}

/// The floor and the post mesh; the light casts when `shadow`.
fn stage(shadow: bool) -> Vec<RenderDiff> {
    let mut ops = vec![RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [0.0, 0.0, 0.0, 1.0],
    })];
    ops.extend(coloured_mesh(POST, post(), [0.9, 0.9, 0.9, 1.0]));
    ops.extend(coloured_mesh("ground", floor(12.0), [0.3, 0.3, 0.3, 1.0]));
    ops.push(instance(
        2,
        None,
        "mesh/ground",
        transform(GROUND_AT, 0.0, [1.0; 3]),
    ));
    ops.push(ground_node(5));
    ops.push(directional([0.4, -0.6, -0.7], shadow));
    ops
}

fn harness(shadows: bool) -> Harness {
    Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    })
}

fn eye() -> render_host_contracts::RendererCompositionCamera {
    named_camera("eye", [0.0, 0.0, 0.0], 0.0, 0.0)
}

fn render(harness: &mut Harness) -> (render_wgpu::FrameStats, Vec<u8>) {
    let stats = harness.renderer.render_offscreen(&eye(), &harness.target);
    (stats, harness.target.read_rgba(&harness.gpu))
}

/// Pixels as bright as a lit post.
fn bright(frame: &[u8]) -> usize {
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[1] > 150)
        .count()
}

fn whole() -> Vec<ScatterInstance> {
    SPOTS.iter().map(|at| copy(*at, [1.0; 3])).collect()
}

#[test]
fn a_patch_draws_its_copies_as_one_draw_where_instances_would_stand() {
    let mut separate = harness(false);
    let mut ops = stage(false);
    for (index, at) in SPOTS.iter().enumerate() {
        ops.push(instance(
            10 + index as u64,
            Some(5),
            &format!("mesh/{POST}"),
            transform(*at, 0.0, [1.0; 3]),
        ));
    }
    separate.apply(ops);
    let (_, expected) = render(&mut separate);

    let mut scattered = harness(false);
    let mut ops = stage(false);
    ops.push(patch(20, 5, whole(), ScatterFade::default(), true));
    scattered.apply(ops);
    let (stats, drawn) = render(&mut scattered);
    assert!(bright(&drawn) > 300, "the posts are in view");
    assert_eq!(drawn, expected, "copies draw where instances would");
    // The floor and one draw of every copy: from the CPU list, or from the
    // per-copy selection, whose counts read back a frame later.
    assert_eq!(stats.draws, 2);
    let selection = selection_counts(&mut scattered);
    if selection.enabled {
        let copies = SPOTS.len() as u32;
        assert_eq!((selection.tested, selection.drawn), (copies, copies));
    } else {
        assert_eq!(stats.instances, 4);
    }

    // A patch out of view costs no draw.
    scattered.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(20),
        },
        RenderDiff::Create {
            handle: RenderHandle::new(6),
            parent: None,
            node: RenderNode {
                transform: transform([0.0, -1.0, 6.0], 0.0, [1.0; 3]),
                ..RenderNode::new(Geometry::Group)
            },
        },
        patch(21, 6, whole(), ScatterFade::default(), true),
    ]);
    let (stats, _) = render(&mut scattered);
    let selection = selection_counts(&mut scattered);
    if selection.enabled {
        // Its copies are tested and none drawn.
        assert_eq!(
            (selection.drawn, selection.outside),
            (0, SPOTS.len() as u32)
        );
    } else {
        assert_eq!(
            (stats.draws, stats.instances),
            (1, 1),
            "only the floor draws"
        );
    }
}

#[test]
fn a_tall_copy_standing_below_the_view_shows_its_top() {
    let tall = [0.0, -4.5, 0.0];
    // The floor would hide it.
    let stage = || {
        let mut ops = stage(false);
        ops.push(RenderDiff::Destroy {
            handle: RenderHandle::new(2),
        });
        ops
    };
    let mut separate = harness(false);
    let mut ops = stage();
    ops.push(instance(
        10,
        Some(5),
        &format!("mesh/{POST}"),
        transform(tall, 0.0, [4.0; 3]),
    ));
    separate.apply(ops);
    let (_, expected) = render(&mut separate);
    assert!(bright(&expected) > 100, "the post's top is in view");

    let mut scattered = harness(false);
    let mut ops = stage();
    let post = ScatterInstance {
        scale: 4.0,
        ..copy(tall, [1.0; 3])
    };
    ops.push(patch(20, 5, vec![post], ScatterFade::default(), true));
    scattered.apply(ops);
    let (_, drawn) = render(&mut scattered);
    assert_eq!(drawn, expected, "the copy draws where the instance would");
}

/// The selection's counts once they have read back.
fn selection_counts(harness: &mut Harness) -> render_wgpu::ScatterSelectionReadout {
    for _ in 0..3 {
        render(harness);
    }
    harness.renderer.gpu_readout().scatter_selection
}

#[test]
fn copies_take_their_tint_and_follow_their_parent_until_it_goes() {
    let mut harness = harness(false);
    let mut ops = stage(false);
    let mut copies = whole();
    copies[0].tint = [1.0, 0.1, 0.1];
    ops.push(patch(20, 5, copies, ScatterFade::default(), true));
    harness.apply(ops);
    let (_, frame) = render(&mut harness);
    // The left post (left third of the image) is red; the others are white.
    let reds = |frame: &[u8], from: u32, to: u32| {
        (0..HEIGHT)
            .flat_map(|y| (from..to).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = pixel(frame, WIDTH, x, y);
                p[0] > 150 && p[1] < p[0] / 2
            })
            .count()
    };
    assert!(reds(&frame, 0, WIDTH / 3) > 50, "the tinted copy is red");
    assert_eq!(
        reds(&frame, WIDTH / 3, WIDTH),
        0,
        "the others keep the material's colour"
    );

    // Moving the parent moves every copy with it.
    let before = bright(&frame);
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(5),
        transform: Some(transform([0.0, -1.0, -8.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    let (_, farther) = render(&mut harness);
    let after = bright(&farther);
    assert!(
        after > 0 && after * 2 < before,
        "farther copies are smaller: {before} then {after}"
    );

    // Destroying the parent destroys the patch.
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(5),
    }]);
    let (stats, frame) = render(&mut harness);
    assert_eq!(bright(&frame), 0);
    assert_eq!(stats.instances, 1);
}

#[test]
fn copies_shrink_away_over_the_fade_distance() {
    let mut harness = harness(false);
    let mut count = |fade: ScatterFade| {
        harness.clear();
        let mut ops = stage(false);
        ops.push(patch(20, 5, whole(), fade, true));
        harness.apply(ops);
        bright(&render(&mut harness).1)
    };
    // The copies stand 4 to 4.5 m from the eye.
    let unfaded = count(ScatterFade::default());
    let near = count(ScatterFade {
        start: 10.0,
        end: 20.0,
        ..ScatterFade::default()
    });
    let fading = count(ScatterFade {
        start: 3.0,
        end: 5.5,
        ..ScatterFade::default()
    });
    let gone = count(ScatterFade {
        start: 1.0,
        end: 2.0,
        ..ScatterFade::default()
    });
    assert_eq!(near, unfaded, "within the fade's start a copy is whole");
    assert!(
        fading > 0 && fading < unfaded * 3 / 4,
        "{fading} of {unfaded} pixels while fading"
    );
    assert_eq!(gone, 0, "beyond the fade's end a copy is gone");
}

#[test]
fn copies_grow_in_past_the_near_band() {
    let mut harness = harness(false);
    let mut count = |fade: ScatterFade| {
        harness.clear();
        let mut ops = stage(false);
        ops.push(patch(20, 5, whole(), fade, true));
        harness.apply(ops);
        bright(&render(&mut harness).1)
    };
    // The copies stand 4 to 4.5 m from the eye.
    let whole_copies = count(ScatterFade::default());
    let past = count(ScatterFade {
        near_start: 1.0,
        near_end: 2.0,
        ..ScatterFade::default()
    });
    let growing = count(ScatterFade {
        near_start: 3.0,
        near_end: 5.5,
        ..ScatterFade::default()
    });
    let cut = count(ScatterFade {
        near_start: 6.0,
        near_end: 6.0,
        ..ScatterFade::default()
    });
    assert_eq!(past, whole_copies, "past the near band a copy is whole");
    assert!(
        growing > 0 && growing < whole_copies * 3 / 4,
        "{growing} of {whole_copies} pixels while growing in"
    );
    assert_eq!(cut, 0, "within a hard near cut a copy is gone");
}

#[test]
fn copies_cast_shadows_only_when_asked() {
    let mut harness = harness(true);
    let mut shadowed = |casts: bool| {
        harness.clear();
        let mut ops = stage(true);
        ops.push(patch(20, 5, whole(), ScatterFade::default(), casts));
        harness.apply(ops);
        let (_, frame) = render(&mut harness);
        // Dark floor pixels in the lower half.
        (WIDTH * HEIGHT / 2..WIDTH * HEIGHT)
            .filter(|index| {
                let p = &frame[*index as usize * 4..*index as usize * 4 + 4];
                p[0] < 25 && p[1] < 25
            })
            .count()
    };
    let casting = shadowed(true);
    let clear = shadowed(false);
    assert!(
        casting > clear + 100,
        "{casting} shadowed pixels casting, {clear} not"
    );
}

#[test]
fn gpu_culling_draws_the_cpu_picture_of_a_patch() {
    let mut harness = harness(false);
    let mut ops = stage(false);
    let many: Vec<ScatterInstance> = (0..200)
        .map(|index| {
            let (x, z) = ((index % 20) as f32 * 0.6 - 6.0, (index / 20) as f32 * -0.6);
            copy([x, 0.0, z], [1.0, 0.8 + 0.001 * index as f32, 1.0])
        })
        .collect();
    ops.push(patch(
        20,
        5,
        many,
        ScatterFade {
            start: 6.0,
            end: 9.0,
            ..ScatterFade::default()
        },
        true,
    ));
    harness.apply(ops);
    let (_, cpu) = render(&mut harness);
    harness.renderer.set_options(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            gpu_culling: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let (_, gpu) = render(&mut harness);
    if let Some(reason) = harness.renderer.gpu_readout().gpu_culling.refused {
        eprintln!("GPU culling refused on this device: {reason}");
        return;
    }
    assert!(bright(&cpu) > 1000);
    let differing = cpu
        .as_chunks::<4>()
        .0
        .iter()
        .zip(gpu.as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differing * 500 < cpu.len() / 4,
        "{differing} pixels differ between CPU and GPU culling"
    );
}

/// Pixels as red as a lit red post.
fn red(frame: &[u8]) -> usize {
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 150 && pixel[1] < 75)
        .count()
}

const RED_POST: &str = "red-post";

/// Pixels where a red and a white post share the samples.
fn mixed(frame: &[u8]) -> usize {
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 150 && (75..=150).contains(&pixel[1]))
        .count()
}

/// Pixels a post covers, white, red or both.
fn covered(frame: &[u8]) -> usize {
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 150)
        .count()
}

/// The posts with a red level of detail from `start`, crossfading over
/// `band`; the frame and the selection's counts.
fn levels(
    harness: &mut Harness,
    start: f32,
    band: f32,
) -> (Vec<u8>, render_wgpu::ScatterSelectionReadout) {
    harness.clear();
    let mut ops = stage(false);
    ops.extend(coloured_mesh(RED_POST, post(), [0.9, 0.05, 0.05, 1.0]));
    let mut created = patch(20, 5, whole(), ScatterFade::default(), true);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{RED_POST}"),
            material_overrides: Vec::new(),
            start,
            size: 0.0,
            impostor: None,
        }];
        patch.lod_band = band;
    }
    ops.push(created);
    harness.apply(ops);
    let (_, frame) = render(harness);
    let selection = selection_counts(harness);
    (frame, selection)
}

#[test]
fn copies_draw_the_level_their_distance_reaches_and_crossfade_between_levels() {
    let mut harness = harness(false);
    // The copies stand 4 to 4.5 m from the eye.
    let (near_frame, near) = levels(&mut harness, 10.0, 0.0);
    let posts = covered(&near_frame);
    assert!(bright(&near_frame) > 300 && red(&near_frame) == 0);
    if !near.enabled {
        // Without the per-copy selection, copies draw their own mesh only.
        return;
    }
    assert_eq!(near.levels, [0, 0, 0]);
    let (far_frame, far) = levels(&mut harness, 2.0, 0.0);
    assert!(red(&far_frame) > 300 && bright(&far_frame) == 0);
    assert_eq!(far.levels[0], SPOTS.len() as u32);
    // Within the band both levels draw, sharing each pixel's samples: the
    // posts cover what they did, mixed white and red.
    let (mid_frame, mid) = levels(&mut harness, 5.0, 2.0);
    let shared = mixed(&mid_frame);
    assert!(shared > posts / 2, "{shared} of {posts}");
    assert!(
        covered(&mid_frame).abs_diff(posts) < posts / 10,
        "{} against {posts}",
        covered(&mid_frame)
    );
    assert_eq!(mid.drawn, 2 * SPOTS.len() as u32);
}

#[test]
fn a_crossfade_settles_to_one_colour_under_a_temporal_stage() {
    // One sample a pixel is one level or the other: which one turns from
    // frame to frame, so the frames averaged come to the share itself, not
    // to a pattern of dots.
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            antialiasing: Antialiasing::Temporal,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let (_, selection) = levels(&mut harness, 5.0, 2.0);
    if harness.gpu.is_software() {
        // It refuses the stage, so no frames are averaged.
        assert_eq!(
            harness.renderer.settings_readout().antialiasing,
            Some(render_wgpu::SettingRefusal::SoftwareAdapter)
        );
        not_run::not_run("no temporal antialiasing on this adapter");
        return;
    }
    if !selection.enabled {
        return;
    }
    let mut frame = Vec::new();
    for _ in 0..32 {
        frame = render(&mut harness).1;
    }
    // Along each row, pixels with a post on both sides against those beside
    // them. Green tells the levels apart: about 230 against 60.
    let apart: Vec<i32> = (frame.as_chunks::<4>().0.windows(5))
        .filter(|row| row.iter().all(|pixel| pixel[0] > 150))
        .map(|row| i32::from(row[2][1]) - (i32::from(row[1][1]) + i32::from(row[3][1])) / 2)
        .collect();
    assert!(apart.len() > 200, "{} pixels", apart.len());
    let mean = apart.iter().map(|apart| apart.abs()).sum::<i32>() as f32 / apart.len() as f32;
    assert!(mean < 12.0, "neighbours lie {mean:.1} apart");
}

#[test]
fn a_crossfade_takes_its_share_of_the_references_samples_by_chance() {
    let (_turn, gpu) = ray_gpu();
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    if harness.renderer.ray_reference_refusal().is_some() {
        return;
    }
    let mut light = |start, band, seed| {
        levels(&mut harness, start, band);
        (harness.renderer).set_view_composition(&composition_of(eye()), 0.0);
        let request = render_wgpu::ReferenceRequest {
            width: WIDTH,
            height: HEIGHT,
            samples: 32,
            batches: 8,
            surfaces: 1,
            seed,
            ..Default::default()
        };
        (harness.renderer)
            .render_reference(request, 0.0, |_| {})
            .expect("the reference renders")
    };
    let total = render_wgpu::ReferencePart::Total;
    let [near, far] = [10.0, 2.0].map(|start| light(start, 0.0, 1).light(total));
    let [one, other] = [1, 2].map(|seed| light(5.0, 2.0, seed));
    let (mixed, again) = (one.light(total), other.light(total));
    // The middle post stands this far, in a band from 3 m to 5 m.
    let share = (f64::sqrt(17.0) - 3.0) / 2.0;
    let (mut pixels, mut shares, mut apart, mut reported) = (0, 0.0, 0.0, 0.0);
    for at in 0..near.len() {
        let column = at % WIDTH as usize;
        let between = f64::from(near[at][1] - far[at][1]);
        if column.abs_diff(WIDTH as usize / 2) > WIDTH as usize / 16 || between < 0.1 {
            continue;
        }
        pixels += 1;
        shares += f64::from(near[at][1] - mixed[at][1]) / between;
        apart += f64::from(mixed[at][1] - again[at][1]).powi(2);
        reported +=
            f64::from(one.total_error[at][1]).powi(2) + f64::from(other.total_error[at][1]).powi(2);
    }
    assert!(pixels > 100, "{pixels} pixels");
    let (taken, ratio) = (shares / f64::from(pixels), f64::sqrt(apart / reported));
    println!(
        "{pixels} pixels: {taken:.3} of {share:.3}; seeds {ratio:.2} of what they report apart"
    );
    assert!((taken - share).abs() < 0.02, "{taken} of {share}");
    assert!((0.8..1.25).contains(&ratio), "{ratio}");
}

/// The posts ranked 0.1, 0.4 and 0.8, thinned to a share of a half past a
/// metre, growing at most `max_scale`; their bright pixels and the counts.
fn thinned(harness: &mut Harness, max_scale: f32) -> (usize, render_wgpu::ScatterSelectionReadout) {
    harness.clear();
    let mut ops = stage(false);
    let mut copies = whole();
    for (copy, rank) in copies.iter_mut().zip([0.1, 0.4, 0.8]) {
        copy.rank = rank;
    }
    let mut created = patch(20, 5, copies, ScatterFade::default(), true);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.thinning = ScatterThinning {
            points: vec![[1.0, 0.5]],
            max_scale,
        };
    }
    ops.push(created);
    harness.apply(ops);
    let (_, frame) = render(harness);
    (bright(&frame), selection_counts(harness))
}

#[test]
fn thinning_keeps_the_copies_ranked_below_its_share_and_grows_them() {
    let mut harness = harness(false);
    let whole_posts = bright(&levels(&mut harness, 10.0, 0.0).0);
    let (kept, selection) = thinned(&mut harness, 1.0);
    if !selection.enabled {
        return;
    }
    assert_eq!((selection.drawn, selection.thinned), (2, 1));
    assert!(
        kept < whole_posts && kept > whole_posts / 2,
        "{kept} of {whole_posts}"
    );
    // Grown by the inverse square root of the share, the two cover more.
    let (grown, _) = thinned(&mut harness, 2.0);
    assert!(grown > kept * 3 / 2, "{grown} against {kept}");
}

#[test]
fn a_thinner_level_shows_inside_the_one_it_replaces_within_the_band() {
    let mut harness = harness(false);
    let mut ops = stage(false);
    let mut thin = post();
    let MeshPayloadSource::Inline { positions, .. } = &mut thin.source else {
        unreachable!()
    };
    for point in positions.as_chunks_mut::<3>().0 {
        point[0] *= 0.5;
        point[2] *= 0.5;
    }
    ops.extend(coloured_mesh(RED_POST, thin, [0.9, 0.05, 0.05, 1.0]));
    let mut created = patch(20, 5, whole(), ScatterFade::default(), true);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{RED_POST}"),
            material_overrides: Vec::new(),
            start: 5.0,
            size: 0.0,
            impostor: None,
        }];
        patch.lod_band = 2.0;
    }
    ops.push(created);
    harness.apply(ops);
    let (_, frame) = render(&mut harness);
    if !selection_counts(&mut harness).enabled {
        return;
    }
    let reddish = frame
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 120 && pixel[1] + 40 < pixel[0])
        .count();
    assert!(reddish > 100, "{reddish} pixels show the incoming level");
}

#[test]
fn copies_meeting_at_one_depth_resolve_to_the_last_copy_every_frame() {
    // Copies standing in one place, across forty of the selection's
    // workgroups, all white but the last, red. The draw holds them in their
    // patch's order and the opaque pass keeps the later of equal depths, so
    // the red copy covers every sample, frame after frame.
    const COPIES: usize = 64 * 40;
    let mut harness = harness(false);
    let mut ops = stage(false);
    let mut copies: Vec<_> = (0..COPIES).map(|_| copy([0.0; 3], [1.0; 3])).collect();
    copies[COPIES - 1].tint = [1.0, 0.0, 0.0];
    ops.push(patch(20, 5, copies, ScatterFade::default(), false));
    harness.apply(ops);
    for frame in 0..4 {
        let pixels = render(&mut harness).1;
        let (red, white) = (red(&pixels), bright(&pixels));
        assert!(
            red > 100 && white == 0,
            "frame {frame}: {red} red pixels, {white} white"
        );
    }
}

#[test]
fn patches_of_one_mesh_share_one_draw_and_draw_what_one_patch_would() {
    let mut harness = harness(false);
    let mut scene = |split: bool| {
        harness.clear();
        let mut ops = stage(false);
        if split {
            for (index, at) in SPOTS.iter().enumerate() {
                ops.push(patch(
                    20 + index as u64,
                    5,
                    vec![copy(*at, [1.0; 3])],
                    ScatterFade::default(),
                    false,
                ));
            }
        } else {
            ops.push(patch(20, 5, whole(), ScatterFade::default(), false));
        }
        harness.apply(ops);
        let selection = selection_counts(&mut harness);
        (render(&mut harness).1, selection)
    };
    let (whole_frame, _) = scene(false);
    let (split_frame, selection) = scene(true);
    assert_eq!(
        (
            selection.runs,
            selection.parts,
            selection.draws,
            selection.drawn
        ),
        (3, 3, 1, 3)
    );
    assert_eq!(split_frame, whole_frame);
}

#[test]
fn shadows_take_copies_only_within_the_cascades_reach() {
    let mut harness = harness(true);
    let mut shadowed = |range: Option<f32>| {
        harness.clear();
        let mut ops = stage(true);
        for op in &mut ops {
            if let RenderDiff::CreateLight {
                light: LightDescriptor::Directional { range: reach, .. },
                ..
            } = op
            {
                *reach = range;
            }
        }
        ops.push(patch(20, 5, whole(), ScatterFade::default(), true));
        harness.apply(ops);
        let counts = selection_counts(&mut harness);
        let maps: Vec<u32> = counts.shadow_maps.iter().map(|map| map.copies).collect();
        assert_eq!(counts.shadow, maps.iter().sum::<u32>());
        maps
    };
    // The copies stand about 4 m off, in every cascade.
    assert_eq!(shadowed(None), [SPOTS.len() as u32; 4]);
    assert_eq!(shadowed(Some(2.0)), [0; 4]);
}

#[test]
fn a_copy_past_the_suns_reach_casts_back_within_it() {
    // The sun's shadows reach 5 m, and a post 3 m tall stands 9 m off before a
    // low sun: its shadow comes to 3 m off, and shows on the ground within the
    // 5 as the same post's does placed as an instance.
    const TALL: f32 = 3.0;
    const BEYOND: [f32; 3] = [0.0, 0.0, -5.0];
    for steady_sun_shadows in [false, true] {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                steady_sun_shadows,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        let mut scene = |scattered: bool, casts: bool| {
            harness.clear();
            let mut ops = stage(casts);
            for op in &mut ops {
                if let RenderDiff::CreateLight {
                    light:
                        LightDescriptor::Directional {
                            direction, range, ..
                        },
                    ..
                } = op
                {
                    *direction = [0.0, -0.5, 1.0];
                    *range = Some(5.0);
                }
            }
            if scattered {
                let mut post = copy(BEYOND, [1.0; 3]);
                post.scale = TALL;
                ops.push(patch(20, 5, vec![post], ScatterFade::default(), true));
            } else {
                ops.push(instance(
                    20,
                    Some(5),
                    &format!("mesh/{POST}"),
                    transform(BEYOND, 0.0, [TALL; 3]),
                ));
            }
            harness.apply(ops);
            render(&mut harness).1
        };
        let differing = |a: &[u8], b: &[u8]| {
            let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
            pixels
                .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
                .count()
        };
        let placed = scene(false, true);
        assert!(
            differing(&placed, &scene(false, false)) > 200,
            "its shadow shows"
        );
        assert_eq!(differing(&placed, &scene(true, true)), 0);
    }
}

#[test]
fn each_cascade_draws_the_copies_that_stand_in_it_alone() {
    // Three posts 4 m off and five 40 m off, in one patch.
    let mut harness = harness(true);
    let mut ops = stage(true);
    let far = [-4.0, -2.0, 0.0, 2.0, 4.0].map(|x| copy([x, 0.0, -36.0], [1.0; 3]));
    let posts = [whole(), far.to_vec()].concat();
    let all = posts.len() as u32;
    ops.push(patch(20, 5, posts, ScatterFade::default(), true));
    harness.apply(ops);
    let counts = selection_counts(&mut harness);
    if !counts.enabled {
        return;
    }
    let cascades: Vec<_> = (counts.shadow_maps.iter())
        .map(|map| (map.cascade, map.maps, map.copies))
        .collect();
    assert_eq!(cascades.len(), 4, "{counts:?}");
    assert_eq!(cascades[0], (Some(0), 1, 3), "{counts:?}");
    assert_eq!(cascades[3], (Some(3), 1, all), "{counts:?}");
}

#[test]
fn each_lights_maps_draw_the_copies_it_reaches_alone() {
    // One patch: two posts under one lamp and three under another 40 m along.
    // Each lamp draws its own, and what it lights looks as it does without the
    // other.
    const APART: f32 = 40.0;
    let lamp = |handle, x| RenderDiff::CreateLight {
        handle: RenderHandle::new(handle),
        parent: None,
        light: LightDescriptor::Spot {
            color: [1.0; 3],
            intensity: 30.0,
            enabled: true,
            position: [x, 3.0, -3.0],
            direction: [0.0, -1.0, -0.3],
            range: Some(8.0),
            decay: 2.0,
            outer_angle_radians: 0.7,
            penumbra: 0.2,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    };
    let mut harness = harness(true);
    let mut scene = |lamps: &[f32], casts: bool, eye_x: f32| {
        harness.clear();
        let mut ops = stage(false);
        ops.extend((78..).zip(lamps).map(|(handle, x)| lamp(handle, *x)));
        let posts = [-0.6, 0.6, APART - 0.5, APART, APART + 0.5]
            .map(|x| copy([x, 0.0, 0.0], [1.0; 3]))
            .to_vec();
        let there = [APART, GROUND_AT[1], GROUND_AT[2]];
        ops.push(instance(
            3,
            None,
            "mesh/ground",
            transform(there, 0.0, [1.0; 3]),
        ));
        ops.push(patch(20, 5, posts, ScatterFade::default(), casts));
        harness.apply(ops);
        let eye = named_camera("eye", [f64::from(eye_x), 0.0, 0.0], 0.0, 0.0);
        let mut frame = Vec::new();
        for _ in 0..3 {
            harness.renderer.render_offscreen(&eye, &harness.target);
            // Waits for the frame, and so for its counts.
            frame = harness.target.read_rgba(&harness.gpu);
        }
        (harness.renderer.gpu_readout().scatter_selection, frame)
    };
    let (counts, here) = scene(&[0.0, APART], true, 0.0);
    if !counts.enabled {
        return;
    }
    let lamps: Vec<_> = (counts.shadow_maps.iter())
        .map(|map| (map.at[0], map.maps, map.copies))
        .collect();
    assert_eq!(lamps, [(0.0, 1, 2), (APART, 1, 3)], "{counts:?}");
    assert_eq!(here, scene(&[0.0], true, 0.0).1);
    let there = scene(&[0.0, APART], true, APART).1;
    assert_eq!(there, scene(&[APART], true, APART).1);
    assert_ne!(here, scene(&[0.0], false, 0.0).1, "two posts' shadows show");
    assert_ne!(there, scene(&[APART], false, APART).1, "three posts' do");
}

/// A tree: a 0.2 m trunk to 1 m under a crown 1.6 m across.
fn tree() -> MeshPayloadDescriptor {
    let block = |half: [f32; 3], low: f32| {
        let mut payload = cube();
        let MeshPayloadSource::Inline { positions, .. } = &mut payload.source else {
            unreachable!()
        };
        // The unit cube, to `half` either side and from `low` up.
        for point in positions.as_chunks_mut::<3>().0 {
            point[0] *= 2.0 * half[0];
            point[1] = (point[1] + 0.5) * 2.0 * half[1] + low;
            point[2] *= 2.0 * half[2];
        }
        payload
    };
    let (trunk, crown) = (block([0.1, 0.5, 0.1], 0.0), block([0.8, 0.2, 0.8], 1.0));
    let unpack = |payload: MeshPayloadDescriptor| {
        let MeshPayloadSource::Inline {
            positions,
            normals,
            indices,
            ..
        } = payload.source
        else {
            unreachable!()
        };
        (positions.into_vec(), normals.into_vec(), indices.into_vec())
    };
    let (mut positions, mut normals, mut indices) = unpack(trunk);
    let (crown_positions, crown_normals, crown_indices) = unpack(crown);
    let base = (positions.len() / 3) as u32;
    positions.extend(crown_positions);
    normals.extend(crown_normals);
    indices.extend(crown_indices.iter().map(|index| index + base));
    plain_payload(positions, normals, indices)
}

/// The light a tree stands under.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Under {
    /// The sun, high: its cascades.
    Sun,
    /// An ambient light's sky, which casts through one fixed layer looking
    /// down.
    Sky,
    /// A spot light above, with a caster moving beside the tree, so its
    /// layer redraws the moving casters over its cached static ones.
    Spot,
}

#[test]
fn a_copy_shades_and_shadows_as_an_instance_standing_there_would() {
    // Turned and scaled, under each kind of shadow layer, near and in a far
    // cascade, opaque, masked and in the wind: its crown shades its trunk
    // and the ground as the same tree placed as an instance does.
    const TREE: &str = "tree";
    // A turn a copy's row holds as it is (`rusty::types::unpack_copy`), as it
    // does the scales below.
    const YAW: f32 = 34.94863;
    const FAR: u64 = 6;
    const MOVER: u64 = 8;
    let mut harness = harness(true);
    let mut scene =
        |scattered: bool, away: f32, scale: f32, masked: bool, windy: bool, under: Under| {
            harness.clear();
            let mut ops = stage(true);
            for op in &mut ops {
                if let RenderDiff::CreateLight {
                    light:
                        LightDescriptor::Directional {
                            direction,
                            shadow_intent,
                            ..
                        },
                    ..
                } = op
                {
                    *direction = [0.15, -1.0, 0.1];
                    if under != Under::Sun {
                        *shadow_intent = LightShadowIntent::Disabled;
                    }
                }
            }
            let at = [0.3 * scale, -1.0, -away];
            match under {
                Under::Sun => {}
                Under::Sky => ops.push(RenderDiff::CreateLight {
                    handle: RenderHandle::new(78),
                    parent: None,
                    light: LightDescriptor::Ambient {
                        color: [1.0; 3],
                        intensity: 1.0,
                        enabled: true,
                        range: Some(8.0),
                        shadow_intent: LightShadowIntent::Requested,
                        shadow: Default::default(),
                    },
                }),
                Under::Spot => {
                    ops.push(RenderDiff::CreateLight {
                        handle: RenderHandle::new(78),
                        parent: None,
                        light: LightDescriptor::Spot {
                            color: [1.0; 3],
                            intensity: 40.0,
                            enabled: true,
                            position: [at[0] + 0.5, 4.0, at[2] + 0.5],
                            direction: [-0.1, -1.0, -0.1],
                            range: Some(12.0),
                            decay: 2.0,
                            outer_angle_radians: 0.8,
                            penumbra: 0.2,
                            shadow_intent: LightShadowIntent::Requested,
                            shadow: Default::default(),
                        },
                    });
                    ops.push(instance(
                        MOVER,
                        None,
                        &format!("mesh/{POST}"),
                        transform([at[0] + 1.5, -1.0, at[2] - 1.0], 0.0, [1.0; 3]),
                    ));
                }
            }
            let mut tree_ops = coloured_mesh(TREE, tree(), [0.9, 0.9, 0.9, 1.0]);
            if let RenderDiff::DefineMaterial { material } = &mut tree_ops[0] {
                if masked {
                    material.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
                }
                if windy {
                    material.wind = Some(MaterialWindDescriptor {
                        bend: 0.0,
                        flutter: 0.0,
                        bow: 0.0,
                    });
                }
            }
            ops.extend(tree_ops);
            ops.push(RenderDiff::Create {
                handle: RenderHandle::new(FAR),
                parent: None,
                node: RenderNode {
                    transform: transform(at, 0.0, [1.0; 3]),
                    ..RenderNode::new(Geometry::Group)
                },
            });
            ops.push(instance(
                7,
                Some(FAR),
                "mesh/ground",
                transform([0.0; 3], 0.0, [scale * 2.0; 3]),
            ));
            if scattered {
                let half = YAW.to_radians() * 0.5;
                let mut copy = copy([0.0; 3], [1.0; 3]);
                copy.rotation = [0.0, half.sin(), 0.0, half.cos()];
                copy.scale = scale;
                let mut tree = patch(20, FAR, vec![copy], ScatterFade::default(), true);
                if let RenderDiff::CreateScatterPatch { patch, .. } = &mut tree {
                    patch.asset = format!("mesh/{TREE}");
                }
                ops.push(tree);
            } else {
                ops.push(instance(
                    20,
                    Some(FAR),
                    &format!("mesh/{TREE}"),
                    transform([0.0; 3], YAW, [scale; 3]),
                ));
            }
            harness.apply(ops);
            render(&mut harness);
            if under == Under::Spot {
                for step in 1..=2 {
                    harness.apply(vec![RenderDiff::Update {
                        handle: RenderHandle::new(MOVER),
                        transform: Some(transform(
                            [at[0] + 1.5, -1.0 + 0.01 * step as f32, at[2] - 1.0],
                            0.0,
                            [1.0; 3],
                        )),
                        material: None,
                        visible: None,
                        metadata: None,
                    }]);
                    render(&mut harness);
                }
            }
            render(&mut harness).1
        };
    for (away, scale, masked, windy, under) in [
        (4.5, 1.25, false, false, Under::Sun),
        (80.0, 10.0, false, false, Under::Sun),
        (4.5, 1.25, true, true, Under::Sun),
        (4.5, 1.25, true, true, Under::Sky),
        (4.5, 1.25, false, false, Under::Spot),
    ] {
        let expected = scene(false, away, scale, masked, windy, under);
        let scattered = scene(true, away, scale, masked, windy, under);
        let differing = expected
            .chunks(4)
            .zip(scattered.chunks(4))
            .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
            .count();
        assert_eq!(
            differing, 0,
            "{under:?}, {away} m away, masked {masked}, windy {windy}: {differing} pixels differ from the instance"
        );
    }
}

#[test]
fn each_run_draws_its_own_mesh_whatever_order_its_parts_draw_in() {
    // The square's run is made first (its batch key sorts first) but has
    // the higher handle (it is gathered second): each run still draws its
    // own mesh's indices, as instances standing there would.
    const SQUARE: &str = "square";
    let mut harness = harness(false);
    let mut scene = |scattered: bool| {
        harness.clear();
        let mut ops = stage(false);
        ops.extend(coloured_mesh(SQUARE, floor(0.8), [0.9, 0.05, 0.05, 1.0]));
        if scattered {
            let mut square = patch(
                30,
                5,
                vec![copy([-1.0, 0.0, 0.5], [1.0; 3])],
                ScatterFade::default(),
                true,
            );
            if let RenderDiff::CreateScatterPatch { patch, .. } = &mut square {
                patch.asset = format!("mesh/{SQUARE}");
            }
            ops.push(square);
            ops.push(patch(
                20,
                5,
                vec![copy([1.0, 0.0, 0.0], [1.0; 3])],
                ScatterFade::default(),
                true,
            ));
        } else {
            ops.push(instance(
                30,
                Some(5),
                &format!("mesh/{SQUARE}"),
                transform([-1.0, 0.0, 0.5], 0.0, [1.0; 3]),
            ));
            ops.push(instance(
                20,
                Some(5),
                &format!("mesh/{POST}"),
                transform([1.0, 0.0, 0.0], 0.0, [1.0; 3]),
            ));
        }
        harness.apply(ops);
        render(&mut harness).1
    };
    let expected = scene(false);
    assert_eq!(scene(true), expected);
}

#[test]
fn an_impostor_level_draws_the_posts_baked_views_as_cards() {
    // The posts as cards from 2 m (every copy): about where and as large as
    // the posts themselves, lit by their baked normals.
    let mut harness = harness(false);
    let mut draw = |impostor_from: Option<f32>| {
        harness.clear();
        let mut ops = stage(false);
        let mut created = patch(20, 5, whole(), ScatterFade::default(), true);
        if let (RenderDiff::CreateScatterPatch { patch, .. }, Some(start)) =
            (&mut created, impostor_from)
        {
            patch.lods = vec![ScatterLod {
                asset: format!("mesh/{POST}"),
                material_overrides: Vec::new(),
                start,
                size: 0.0,
                impostor: Some(ScatterImpostor::default()),
            }];
        }
        ops.push(created);
        harness.apply(ops);
        let (_, frame) = render(&mut harness);
        let readout = harness.renderer.gpu_readout();
        (frame, readout)
    };
    let (posts, _) = draw(None);
    let (cards, readout) = draw(Some(2.0));
    if !readout.scatter_selection.enabled {
        return;
    }
    assert_eq!(readout.impostors.impostors, 1);
    let (real, carded) = (bright(&posts), bright(&cards));
    assert!(carded > 0, "the cards draw");
    assert!(
        carded.abs_diff(real) < real / 3,
        "{carded} card pixels against {real} post pixels"
    );
    // Each card stands where its post does: the bright pixels' columns agree.
    let columns = |frame: &[u8]| -> Vec<bool> {
        (0..WIDTH)
            .map(|x| (0..HEIGHT).any(|y| pixel(frame, WIDTH, x, y)[1] > 150))
            .collect()
    };
    let (post_columns, card_columns) = (columns(&posts), columns(&cards));
    let agree = post_columns
        .iter()
        .zip(&card_columns)
        .filter(|(a, b)| a == b)
        .count();
    assert!(
        agree as u32 > WIDTH * 9 / 10,
        "{agree} of {WIDTH} columns agree"
    );
}

/// The needles of a conifer are thinner than a pixel of their card's views,
/// and share a map with its bark.
#[test]
fn a_card_of_needles_takes_no_colour_from_what_is_beside_them_in_their_map() {
    const NEEDLES: usize = 1800;
    const ACROSS: usize = 300;
    const WIDE: f32 = 0.0002;
    let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for needle in 0..NEEDLES {
        // A tenth of a view's pixel wide, a layer's between those before it.
        let layer = needle / ACROSS;
        let x = (needle % ACROSS) as f32 * 0.001 + layer as f32 * 0.00017 - 0.15;
        let z = layer as f32 * 0.01;
        let first = positions.len() as u32 / 3;
        for (right, up) in [(0.0, 0.0), (WIDE, 0.0), (WIDE, 1.0), (0.0, 1.0)] {
            positions.extend([x + right, up, z]);
            uvs.extend([if right > 0.0 { 0.55 } else { 0.45 }, 0.5]);
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
    }
    let corners = positions.len() / 3;
    let groups = [(0, indices.len() as u32)];
    let normals = [0.0, 0.0, 1.0].repeat(corners);
    let needles = payload(positions, normals, uvs, indices, &groups);
    // A green needle down the middle of a red map.
    let map: Vec<u8> = (0..16 * 16)
        .flat_map(|texel| match texel % 16 {
            6..10 => [20, 200, 20, 255],
            _ => [220, 10, 10, 255],
        })
        .collect();

    let mut harness = harness(false);
    let id = "texture/needles";
    let (texture, _) = (harness.resources).define_texture(id, 16, 16, &map, TextureFilter::Linear);
    let mut ops = vec![texture];
    ops.extend(stage(false));
    ops.extend([
        RenderDiff::DefineMaterial {
            material: material("material/needles", [1.0; 4], Some(id)),
        },
        static_mesh("mesh/needles", needles, "material/needles"),
    ]);
    let mut created = patch(20, 5, whole(), ScatterFade::default(), false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.asset = "mesh/needles".to_owned();
        patch.lods = vec![ScatterLod {
            asset: "mesh/needles".to_owned(),
            material_overrides: Vec::new(),
            start: 2.0,
            size: 0.0,
            impostor: Some(ScatterImpostor::default()),
        }];
    }
    ops.push(created);
    harness.apply(ops);
    let (_, frame) = render(&mut harness);
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    let sum = |channel: usize| -> u32 {
        (frame.as_chunks::<4>().0.iter())
            .filter(|pixel| pixel[0].abs_diff(pixel[1]) > 20)
            .map(|pixel| u32::from(pixel[channel]))
            .sum()
    };
    let (red, green) = (sum(0), sum(1));
    assert!(
        green > 10_000 && red < green,
        "red {red} against green {green}"
    );
}

/// A bow holds a part stiff at its foot and bends it toward its top, by its
/// mesh's own height at any size, and its card shows the same curve.
#[test]
fn a_bowed_post_bends_toward_its_top_and_its_card_bends_alike() {
    // The post's left and right edges at each of `heights` metres up, in
    // metres. Its foot is where a card sheared alone stands off a bow most.
    let heights = [0.1f32, 0.3, 1.0, 1.8];
    let edges = |bow: f32, blows: bool, scale: f32, carded: bool| {
        let mut harness = harness(false);
        let mut ops = stage(false);
        let mut own = coloured_mesh(POST, ringed_post(), [0.9, 0.9, 0.9, 1.0]);
        if let RenderDiff::DefineMaterial { material } = &mut own[0] {
            material.double_sided = true;
            material.wind = Some(MaterialWindDescriptor {
                bend: 0.4,
                flutter: 0.0,
                bow,
            });
        }
        ops.extend(own);
        // The post alone against black.
        ops.push(RenderDiff::Destroy {
            handle: RenderHandle::new(2),
        });
        ops.push(RenderDiff::Environment(EnvironmentOp::SetWind {
            wind: blows.then_some(WindDescriptor {
                direction: [1.0, 0.0],
                strength: 1.0,
                gust: 0.0,
            }),
        }));
        let mut created = patch(
            20,
            5,
            vec![ScatterInstance {
                scale,
                ..copy([-0.3, 0.0, 0.0], [1.0; 3])
            }],
            ScatterFade::default(),
            true,
        );
        if let (RenderDiff::CreateScatterPatch { patch, .. }, true) = (&mut created, carded) {
            patch.lods = vec![ScatterLod {
                asset: format!("mesh/{POST}"),
                material_overrides: Vec::new(),
                start: 1.0,
                size: 0.0,
                impostor: Some(ScatterImpostor {
                    texels: 256,
                    ..ScatterImpostor::default()
                }),
            }];
        }
        ops.push(created);
        harness.apply(ops);
        let (_, frame) = render(&mut harness);
        let readout = harness.renderer.gpu_readout();
        assert_eq!(
            readout.impostors.impostors,
            u32::from(carded && readout.scatter_selection.enabled)
        );
        // The post's foot is 1 m below the eye and 4 m off.
        let metre = HEIGHT as f32 / (2.0 * 4.0 * 30.0f32.to_radians().tan());
        heights.map(|height| {
            let y = HEIGHT as f32 / 2.0 + (1.0 - height * scale) * metre;
            let lit: Vec<u32> = (0..WIDTH)
                .filter(|&x| pixel(&frame, WIDTH, x, y as u32)[1] > 60)
                .collect();
            assert!(!lit.is_empty(), "the post is in view at {height} m");
            [lit[0], lit[lit.len() - 1] + 1].map(|x| x as f32 / metre)
        })
    };
    let middles = |edges: [[f32; 2]; 4]| edges.map(|[left, right]| (left + right) / 2.0);
    let still = middles(edges(1.0, false, 1.0, false));
    let moved = |own: [[f32; 2]; 4]| {
        let own = middles(own);
        [0, 1, 2, 3].map(|at| own[at] - still[at])
    };
    let straight = moved(edges(0.0, true, 1.0, false));
    let mesh = edges(1.0, true, 1.0, false);
    let bowed = moved(mesh);
    for (height, (straight, bowed)) in heights.iter().zip(straight.iter().zip(&bowed)) {
        assert!(
            (straight - 0.4 * height).abs() < 0.03,
            "{straight} at {height}"
        );
        let curve = 0.4 * height * height / (height + 1.0);
        assert!(
            (bowed - curve).abs() < 0.03,
            "{bowed} for {curve} at {height}"
        );
    }
    let half = moved(edges(1.0, true, 0.5, false));
    for (whole, half) in bowed.iter().zip(&half) {
        assert!((whole * 0.5 - half).abs() < 0.03, "{half} is half {whole}");
    }
    for (height, (mesh, card)) in heights
        .iter()
        .zip(mesh.iter().zip(&edges(1.0, true, 1.0, true)))
    {
        for (mesh, card) in mesh.iter().zip(card) {
            assert!(
                (mesh - card).abs() < 0.04,
                "at {height} m the card's edge is at {card}, the mesh's at {mesh}"
            );
        }
    }
}

#[test]
fn a_bowed_posts_shadow_bends_as_it_does_cast_as_its_mesh_and_as_its_card() {
    // The sun lays the post's shadow away along the floor, 1.4 m for each
    // metre of its height; an eye 2.5 m over it looks straight down. The
    // shadow's left and right edges where each of `heights` falls, in metres
    // across.
    let heights = [0.2f32, 0.7, 1.2, 1.7];
    let over = 5.5;
    let edges = |bow: f32, carded: bool| {
        let mut harness = harness(true);
        let mut ops = stage(false);
        let mut own = coloured_mesh(POST, ringed_post(), [0.9, 0.9, 0.9, 1.0]);
        if let RenderDiff::DefineMaterial { material } = &mut own[0] {
            material.double_sided = true;
            material.wind = Some(MaterialWindDescriptor {
                bend: 0.4,
                flutter: 0.0,
                bow,
            });
        }
        ops.extend(own);
        ops.retain(|op| !matches!(op, RenderDiff::CreateLight { .. }));
        ops.push(directional([0.0, -0.5, -0.7], true));
        ops.push(RenderDiff::Environment(EnvironmentOp::SetWind {
            wind: Some(WindDescriptor {
                direction: [1.0, 0.0],
                strength: 1.0,
                gust: 0.0,
            }),
        }));
        let post = vec![copy([0.0; 3], [1.0; 3])];
        let mut created = patch(20, 5, post, ScatterFade::default(), true);
        if let (RenderDiff::CreateScatterPatch { patch, .. }, true) = (&mut created, carded) {
            patch.casters = vec![ScatterCaster {
                asset: format!("mesh/{POST}"),
                material_overrides: Vec::new(),
                texels: 0.0,
                impostor: Some(ScatterImpostor {
                    texels: 256,
                    ..ScatterImpostor::default()
                }),
            }];
        }
        ops.push(created);
        harness.apply(ops);
        let eye = named_camera("eye", [0.0, 1.5, -over], 0.0, -90.0);
        harness.renderer.render_offscreen(&eye, &harness.target);
        let readout = harness.renderer.gpu_readout();
        assert_eq!(
            readout.impostors.impostors,
            u32::from(carded && readout.scatter_selection.enabled)
        );
        let frame = harness.target.read_rgba(&harness.gpu);
        let metre = HEIGHT as f32 / (2.0 * 2.5 * 30.0f32.to_radians().tan());
        heights.map(|height| {
            let y = HEIGHT as f32 / 2.0 - (4.0 + 1.4 * height - over as f32) * metre;
            let row: Vec<u8> = (0..WIDTH)
                .map(|x| pixel(&frame, WIDTH, x, y as u32)[1])
                .collect();
            let (dark, light) = (*row.iter().min().unwrap(), *row.iter().max().unwrap());
            assert!(
                light > dark + 40,
                "a shadow at {height} m: {dark} to {light}"
            );
            let half = dark + (light - dark) / 2;
            let shadow: Vec<usize> = (0..row.len()).filter(|&x| row[x] < half).collect();
            [shadow[0], shadow[shadow.len() - 1] + 1]
                .map(|x| (x as f32 - WIDTH as f32 / 2.0) / metre)
        })
    };
    for bow in [0.0, 1.0] {
        let (mesh, card) = (edges(bow, false), edges(bow, true));
        for (height, (mesh, card)) in heights.iter().zip(mesh.iter().zip(&card)) {
            let (leans, middle) = (
                0.4 * height * height / (height + bow),
                (mesh[0] + mesh[1]) / 2.0,
            );
            assert!(
                (middle - leans).abs() < 0.04,
                "{middle} for {leans} at {height} m, bow {bow}"
            );
            for (mesh, card) in mesh.iter().zip(card) {
                assert!(
                    (mesh - card).abs() < 0.025,
                    "at {height} m, bow {bow}, the card's edge is at {card}, the mesh's at {mesh}"
                );
            }
        }
    }
}

/// An opaque wall 5 m wide and 2 m tall across the view, 3 m off.
fn wall() -> MeshPayloadDescriptor {
    let mut payload = cube();
    let MeshPayloadSource::Inline { positions, .. } = &mut payload.source else {
        unreachable!()
    };
    for point in positions.as_chunks_mut::<3>().0 {
        point[0] *= 5.0;
        point[1] *= 2.0;
        point[2] *= 0.2;
    }
    payload.bounds = MeshBoundsDescriptor {
        min: [-2.5, -1.0, -0.1],
        max: [2.5, 1.0, 0.1],
    };
    payload
}

/// The frame and the selection's counts of a scene with occlusion culling
/// as asked, through the view's own depth or the ambient occlusion
/// pre-pass's.
fn occluded_scene(
    harness: &mut Harness,
    occlusion_culling: bool,
    ambient_occlusion: bool,
    extra: Vec<RenderDiff>,
) -> (
    Vec<u8>,
    render_wgpu::ScatterSelectionReadout,
    render_wgpu::OcclusionReadout,
) {
    harness.clear();
    harness.renderer.set_options(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            occlusion_culling,
            ambient_occlusion: if ambient_occlusion {
                AmbientOcclusionMode::ScreenSpace
            } else {
                AmbientOcclusionMode::Disabled
            },
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut ops = stage(false);
    ops.extend(extra);
    harness.apply(ops);
    let selection = selection_counts(harness);
    let frame = render(harness).1;
    (frame, selection, harness.renderer.gpu_readout().occlusion)
}

#[test]
fn copies_wholly_behind_an_opaque_wall_are_dropped_and_the_picture_stays() {
    let mut harness = harness(false);
    // Three posts 2 m behind a wall 3 m off: hidden, bounds and all. One
    // beside the wall and one standing over its top edge: seen.
    let mut ops = coloured_mesh("wall", wall(), [0.4, 0.4, 0.45, 1.0]);
    ops.push(instance(
        30,
        None,
        "mesh/wall",
        transform([0.0, 0.0, -3.0], 0.0, [1.0; 3]),
    ));
    let mut copies: Vec<_> = [-0.6, 0.0, 0.6]
        .into_iter()
        .map(|x| copy([x, 0.0, -2.0], [1.0; 3]))
        .collect();
    copies.push(copy([4.0, 0.0, -2.0], [1.0; 3]));
    let mut tall = copy([0.5, 1.75, -2.0], [1.0; 3]);
    tall.tint = [1.0, 0.2, 0.2];
    copies.push(tall);
    ops.push(patch(20, 5, copies, ScatterFade::default(), false));
    for ambient_occlusion in [false, true] {
        let (expected, _, _) = occluded_scene(&mut harness, false, ambient_occlusion, ops.clone());
        let (frame, selection, occlusion) =
            occluded_scene(&mut harness, true, ambient_occlusion, ops.clone());
        assert!(occlusion.enabled);
        assert_eq!(
            (selection.drawn, selection.occluded),
            (2, 3),
            "AO {ambient_occlusion}: {selection:?}"
        );
        assert_eq!(
            frame, expected,
            "AO {ambient_occlusion}: the picture changed"
        );
    }
}

#[test]
fn copies_never_hide_copies() {
    let mut harness = harness(false);
    // A post ten times as large stands in front of three small ones: the
    // copies are not occluders, so all four draw.
    let mut big = copy([0.0, -0.5, 0.5], [1.0; 3]);
    big.scale = 10.0;
    let mut copies: Vec<_> = [-0.3, 0.0, 0.3]
        .into_iter()
        .map(|x| copy([x, 0.0, -3.0], [1.0; 3]))
        .collect();
    copies.push(big);
    let (_, selection, occlusion) = occluded_scene(
        &mut harness,
        true,
        false,
        vec![patch(20, 5, copies, ScatterFade::default(), false)],
    );
    assert!(occlusion.enabled);
    assert_eq!(
        (selection.drawn, selection.occluded),
        (4, 0),
        "{selection:?}"
    );
}

#[test]
fn a_patch_destroyed_before_its_first_draw_takes_its_pending_rows_with_it() {
    // More copies than the copy buffer first holds, made and destroyed
    // between draws: nothing of them is written, and the next patch draws.
    let mut harness = harness(false);
    let mut ops = stage(false);
    let many: Vec<_> = (0..5_000)
        .map(|index| {
            copy(
                [
                    (index % 100) as f32 * 0.05,
                    0.0,
                    -(index / 100) as f32 * 0.05,
                ],
                [1.0; 3],
            )
        })
        .collect();
    ops.push(patch(20, 5, many, ScatterFade::default(), false));
    ops.push(RenderDiff::Destroy {
        handle: RenderHandle::new(20),
    });
    harness.apply(ops);
    render(&mut harness);
    harness.apply(vec![patch(21, 5, whole(), ScatterFade::default(), false)]);
    let (_, frame) = render(&mut harness);
    assert!(bright(&frame) > 100, "the next patch draws");
}

#[test]
fn a_turned_copy_maps_its_triplanar_normals_as_an_instance_does() {
    // A tilted normal map through triplanar planes, under a raking sun: the
    // copy's own turn takes the mapped normal into the world.
    const YAW: f32 = 60.0;
    let mut harness = harness(false);
    let mut scene = |scattered: bool| {
        harness.clear();
        let mut ops = stage(false);
        let texel = [
            ((0.6_f32 * 0.5 + 0.5) * 255.0).round() as u8,
            128,
            ((0.8_f32 * 0.5 + 0.5) * 255.0).round() as u8,
            255,
        ];
        let (mut define_map, _) = harness.resources.define_texture(
            "texture/tilted",
            2,
            2,
            &texel.repeat(4),
            TextureFilter::Linear,
        );
        if let RenderDiff::DefineTexture { texture } = &mut define_map {
            texture.wrap = TextureWrap::Repeat;
            if let Some(payload) = texture.payload.as_mut() {
                payload.color_space = TextureColorSpace::Linear;
            }
        }
        let mut mapped = coloured_mesh("mapped", post(), [0.9, 0.9, 0.9, 1.0]);
        if let RenderDiff::DefineMaterial { material } = &mut mapped[0] {
            material.triplanar = Some(MaterialTriplanarDescriptor { sharpness: 4.0 });
            material.normal_map = Some(MaterialNormalMapDescriptor {
                texture: "texture/tilted".to_owned(),
                scale: 1.0,
            });
        }
        ops.push(define_map);
        ops.extend(mapped);
        let at = [0.0, 0.0, 0.0];
        if scattered {
            let half = YAW.to_radians() * 0.5;
            let mut turned = copy(at, [1.0; 3]);
            turned.rotation = [0.0, half.sin(), 0.0, half.cos()];
            turned.scale = 1.5;
            let mut created = patch(20, 5, vec![turned], ScatterFade::default(), false);
            if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
                patch.asset = "mesh/mapped".to_owned();
            }
            ops.push(created);
        } else {
            ops.push(instance(
                20,
                Some(5),
                "mesh/mapped",
                transform(at, YAW, [1.5; 3]),
            ));
        }
        harness.apply(ops);
        render(&mut harness).1
    };
    let expected = scene(false);
    let scattered = scene(true);
    let differing = expected
        .chunks(4)
        .zip(scattered.chunks(4))
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
        .count();
    assert_eq!(differing, 0, "{differing} pixels differ from the instance");
}

#[test]
fn an_impostor_bakes_again_when_its_material_is_defined_anew() {
    // The posts' material turns blue after the cards were baked white: the
    // cards follow it.
    let mut harness = harness(false);
    let mut ops = stage(false);
    let mut created = patch(20, 5, whole(), ScatterFade::default(), false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            start: 2.0,
            size: 0.0,
            impostor: Some(ScatterImpostor::default()),
        }];
    }
    ops.push(created);
    harness.apply(ops);
    let blue = |frame: &[u8]| {
        frame
            .chunks(4)
            .filter(|p| p[2] > 120 && u16::from(p[2]) > u16::from(p[0]) + 60)
            .count()
    };
    let (_, white) = render(&mut harness);
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    assert_eq!(blue(&white), 0);
    let recoloured = coloured_mesh(POST, post(), [0.1, 0.2, 0.9, 1.0]);
    harness.apply(vec![recoloured[0].clone()]);
    let (_, frame) = render(&mut harness);
    assert!(blue(&frame) > 100, "{} blue card pixels", blue(&frame));
    assert_eq!(harness.renderer.gpu_readout().impostors.impostors, 1);
}

/// A capture that stands alone (`still.rs`) has no frames after it to bake
/// the cards of a changed material over.
#[test]
fn a_still_bakes_the_cards_it_draws() {
    let mut harness = harness(false);
    let mut ops = stage(false);
    let mut created = patch(20, 5, whole(), ScatterFade::default(), false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            start: 0.5,
            size: 0.0,
            impostor: Some(ScatterImpostor {
                views: 16,
                texels: 16,
                ..Default::default()
            }),
        }];
    }
    ops.push(created);
    harness.apply(ops);
    harness
        .renderer
        .set_view_composition(&composition_of(eye()), 0.0);
    harness.composition(0.0);
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    harness.settle = false;
    harness.apply(vec![
        coloured_mesh(POST, post(), [0.1, 0.2, 0.9, 1.0])[0].clone()
    ]);
    (harness.renderer).capture_view_composition(&harness.target, 0.0, true);
    let still = harness.target.read_rgba(&harness.gpu);
    assert_eq!(harness.renderer.gpu_readout().impostors.pending, 0);
    let blue = (still.as_chunks::<4>().0.iter())
        .filter(|p| p[2] > 120 && u16::from(p[2]) > u16::from(p[0]) + 60)
        .count();
    assert!(blue > 100, "{blue} blue card pixels");
}

#[test]
fn copies_draw_the_level_before_until_their_cards_are_baked_over_frames() {
    // Nothing waits for a bake here, as the runtime does not: the posts draw
    // as meshes while their cards are baked a few views a frame, and as the
    // cards baked before while a new material's are.
    let mut harness = harness(false);
    let mut ops = stage(false);
    let mut created = patch(20, 5, whole(), ScatterFade::default(), false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            start: 0.5,
            size: 0.0,
            // More views than a frame bakes before one was timed.
            impostor: Some(ScatterImpostor {
                views: 16,
                texels: 16,
                ..Default::default()
            }),
        }];
    }
    ops.push(created);
    // The scene's variants are made; the bake is not waited for.
    harness.apply(stage(false));
    harness.settle = false;
    harness.apply(ops.split_off(ops.len() - 1));
    let (_, first) = render(&mut harness);
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    let pending = harness.renderer.gpu_readout().impostors;
    assert_eq!((pending.impostors, pending.pending), (0, 1), "{pending:?}");
    assert!(bright(&first) > 0, "the posts draw as their mesh meanwhile");
    let until_baked = |harness: &mut Harness| {
        for frame in 0..400 {
            let picture = render(harness).1;
            if harness.renderer.gpu_readout().impostors.pending == 0 {
                return (frame, picture);
            }
            assert!(bright(&picture) > 0, "frame {frame} draws the posts");
        }
        panic!("the cards were never baked");
    };
    until_baked(&mut harness);
    let baked = harness.renderer.gpu_readout().impostors;
    assert_eq!((baked.impostors, baked.bakes), (1, 1), "{baked:?}");
    assert!(baked.frames > 1, "spread over frames: {baked:?}");
    assert!(baked.peak_bytes > baked.bytes, "{baked:?}");
    // Its material turns blue: the white cards draw until the blue ones are
    // ready, never nothing.
    let blue = |frame: &[u8]| {
        frame
            .chunks(4)
            .filter(|p| p[2] > 120 && u16::from(p[2]) > u16::from(p[0]) + 60)
            .count()
    };
    harness.apply(vec![
        coloured_mesh(POST, post(), [0.1, 0.2, 0.9, 1.0])[0].clone()
    ]);
    let still = render(&mut harness).1;
    // A view that takes the GPU no time may let a frame bake them all.
    if harness.renderer.gpu_readout().impostors.pending == 1 {
        assert_eq!(blue(&still), 0, "the cards baked before draw meanwhile");
        assert!(bright(&still) > 0);
    }
    until_baked(&mut harness);
    // The first cards of a mesh that drew wait for their pipeline too.
    assert!(harness.renderer.settle_prepared().is_empty());
    let (_, after) = render(&mut harness);
    assert!(blue(&after) > 100, "{} blue card pixels", blue(&after));
}

#[test]
fn copies_too_heavy_to_draw_as_meshes_wait_for_their_cards_undrawn() {
    // A wood of heavy trees drawn whole while its cards bake outlasts the
    // driver's patience (#12374): six patches, each of a hundred copies of a
    // mesh of 200,000 triangles, all but a few of them empty, and room for
    // five of them. The sixth is the one in view.
    let mut heavy = post();
    if let MeshPayloadSource::Inline { indices, .. } = &mut heavy.source {
        let mut padded = indices.to_vec();
        padded.resize(600_000, 0);
        heavy.layout.index_count = padded.len() as u32;
        heavy.groups[0].count = padded.len() as u32;
        *indices = padded.into();
    }
    let mut harness = harness(false);
    let mut ops = stage(false);
    ops.extend(coloured_mesh(POST, heavy, [0.9, 0.9, 0.9, 1.0]));
    let mut created: Vec<RenderDiff> = (0..6)
        .map(|index| {
            let copies = if index == 5 {
                whole().into_iter().cycle().take(100).collect()
            } else {
                vec![copy([0.0, -1_000.0, 0.0], [1.0; 3]); 100]
            };
            patch(20 + index, 5, copies, ScatterFade::default(), false)
        })
        .collect();
    for diff in &mut created {
        let RenderDiff::CreateScatterPatch { patch, .. } = diff else {
            continue;
        };
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            start: 0.5,
            size: 0.0,
            impostor: Some(ScatterImpostor {
                views: 16,
                texels: 16,
                ..Default::default()
            }),
        }];
    }
    harness.apply(ops);
    harness.settle = false;
    harness.apply(created);
    let first = render(&mut harness).1;
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    assert_eq!(harness.renderer.gpu_readout().impostors.pending, 1);
    assert_eq!(bright(&first), 0, "no post draws as its mesh");
    for _ in 0..400 {
        if harness.renderer.gpu_readout().impostors.pending == 0 {
            break;
        }
        render(&mut harness);
    }
    assert!(harness.renderer.settle_prepared().is_empty());
    assert!(
        bright(&render(&mut harness).1) > 0,
        "the cards draw once baked and their pipeline is made"
    );
}

#[test]
fn a_released_meshs_impostor_releases_its_atlases_and_material() {
    // A town's scatter meshes are released when the player travels on: the
    // cards baked from one go with it, not only the record of the bake, or
    // every town visited keeps its impostors' atlases resident (#11245).
    let mut harness = harness(false);
    let mut ops = stage(false);
    let mut created = patch(20, 5, whole(), ScatterFade::default(), false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            start: 2.0,
            size: 0.0,
            impostor: Some(ScatterImpostor::default()),
        }];
    }
    ops.push(created);
    harness.apply(ops);
    render(&mut harness);
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    assert_eq!(harness.renderer.gpu_readout().impostors.impostors, 1);
    let baked = harness.renderer.table_counts();
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(20),
        },
        RenderDiff::ReleaseStaticMesh {
            asset: format!("mesh/{POST}"),
        },
    ]);
    render(&mut harness);
    let released = harness.renderer.table_counts();
    assert_eq!(
        released.textures,
        baked.textures - 4,
        "its atlases and outlines"
    );
    assert_eq!(released.materials, baked.materials - 1, "its material");
    assert_eq!(harness.renderer.gpu_readout().impostors.impostors, 0);
}

/// A patch of the posts, as cards from two metres seen from `views` a side,
/// or as posts at every distance.
fn carded(handle: u64, views: Option<u16>) -> RenderDiff {
    let mut created = patch(handle, 5, whole(), ScatterFade::default(), false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = (views.into_iter())
            .map(|views| ScatterLod {
                asset: format!("mesh/{POST}"),
                material_overrides: Vec::new(),
                start: 2.0,
                size: 0.0,
                impostor: Some(ScatterImpostor {
                    views,
                    texels: 16,
                    ..Default::default()
                }),
            })
            .collect();
    }
    created
}

#[test]
fn cards_no_patch_asks_for_any_more_are_let_go_of() {
    // A wood's quality changes from one grid of views to another it has
    // baked already: no bake runs, and the first grid's cards go all the
    // same (#12192).
    let mut harness = harness(false);
    let mut ops = stage(false);
    ops.extend([carded(20, Some(4)), carded(21, Some(6))]);
    harness.apply(ops);
    render(&mut harness);
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    let change = |harness: &mut Harness, handle, views: Option<u16>| {
        let gone = RenderDiff::Destroy {
            handle: RenderHandle::new(handle),
        };
        harness.apply(vec![gone, carded(handle, views)]);
        render(harness);
        harness.renderer.gpu_readout().impostors
    };
    let both = harness.renderer.gpu_readout().impostors;
    assert_eq!((both.impostors, both.bakes), (2, 2), "{both:?}");
    let counts = harness.renderer.table_counts();
    let one = change(&mut harness, 21, Some(4));
    assert_eq!((one.impostors, one.bakes), (1, 2), "{one:?}");
    let after = harness.renderer.table_counts();
    assert_eq!(
        after.textures,
        counts.textures - 4,
        "its atlases and outlines"
    );
    assert_eq!(after.materials, counts.materials - 1, "its material");

    // To another grid and back while that is baked: the bake stops, and the
    // grid the other patch still draws was never given up.
    harness.settle = false;
    let begun = change(&mut harness, 21, Some(32));
    assert_eq!((begun.impostors, begun.pending), (1, 1), "{begun:?}");
    let back = change(&mut harness, 21, Some(4));
    assert_eq!((back.impostors, back.pending), (1, 0), "{back:?}");
    assert_eq!(back.bakes, 2, "{back:?}");

    // A wood gone altogether may come back, and finds its cards; one that
    // draws its posts at every distance has no use for them.
    let gone = |handle| RenderDiff::Destroy {
        handle: RenderHandle::new(handle),
    };
    harness.apply(vec![gone(20), gone(21)]);
    render(&mut harness);
    assert_eq!(harness.renderer.gpu_readout().impostors.impostors, 1);
    harness.apply(vec![carded(20, None)]);
    render(&mut harness);
    let none = harness.renderer.gpu_readout().impostors;
    assert_eq!((none.impostors, none.bytes), (0, 0), "{none:?}");
}

#[test]
fn copies_shadows_move_with_the_wind_as_an_instances_do() {
    // A tree bending in a gusting wind under the sun, the camera and light
    // still: as time moves, its shadow moves as the same tree placed as an
    // instance moves its own.
    let mut harness = harness(true);
    let mut scene = |scattered: bool| {
        harness.clear();
        let mut ops = stage(true);
        for op in &mut ops {
            if let RenderDiff::CreateLight {
                light: LightDescriptor::Directional { direction, .. },
                ..
            } = op
            {
                *direction = [0.5, -0.8, 0.1];
            }
        }
        let mut tree_ops = coloured_mesh("windy", tree(), [0.9, 0.9, 0.9, 1.0]);
        if let RenderDiff::DefineMaterial { material } = &mut tree_ops[0] {
            material.wind = Some(MaterialWindDescriptor {
                bend: 0.3,
                flutter: 0.0,
                bow: 0.0,
            });
        }
        ops.extend(tree_ops);
        ops.push(RenderDiff::Environment(EnvironmentOp::SetWind {
            wind: Some(WindDescriptor {
                direction: [1.0, 0.0],
                strength: 3.0,
                gust: 1.0,
            }),
        }));
        let at = [0.0, 0.0, 0.0];
        if scattered {
            let mut created = patch(
                20,
                5,
                vec![copy(at, [1.0; 3])],
                ScatterFade::default(),
                true,
            );
            if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
                patch.asset = "mesh/windy".to_owned();
            }
            ops.push(created);
        } else {
            ops.push(instance(
                20,
                Some(5),
                "mesh/windy",
                transform(at, 0.0, [1.0; 3]),
            ));
        }
        harness.apply(ops);
        harness.renderer.set_animation_time(0.0);
        render(&mut harness);
        render(&mut harness);
        harness.renderer.set_animation_time(5.3);
        render(&mut harness).1
    };
    let expected = scene(false);
    let scattered = scene(true);
    let differing = expected
        .chunks(4)
        .zip(scattered.chunks(4))
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
        .count();
    assert_eq!(differing, 0, "{differing} pixels differ from the instance");
}

#[test]
fn copies_whose_caster_stage_reads_time_cast_as_an_instance_does_as_time_moves() {
    // A tree whose product caster stage casts only in the first half of
    // each second, under the sun, the camera and light still and nothing
    // else timed: at 10.6 its shadow is gone, for the copy as for the same
    // tree placed as an instance.
    const BLINKING: &str = "#import rusty::types::{Surface, Caster}
#import rusty::view::frame
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface);
}

fn cast_shadow(caster: Caster) {
    if fract(frame.time.x) > 0.5 {
        discard;
    }
}
";
    let scene = |scattered: bool| {
        let mut harness = harness(true);
        let mut ops = stage(true);
        ops.push(RenderDiff::DefineShader {
            shader: ShaderDescriptor {
                id: "shader/blinking".into(),
                path: "shaders/blinking.wgsl".into(),
                keywords: Vec::new(),
                source: BLINKING.into(),
            },
        });
        let mut tree_ops = coloured_mesh("blinking", tree(), [0.9, 0.9, 0.9, 1.0]);
        if let RenderDiff::DefineMaterial { material } = &mut tree_ops[0] {
            material.shader = Some(MaterialShaderDescriptor {
                shader: "shader/blinking".into(),
                parameters: Default::default(),
                textures: [None, None],
                displacement_bound: 0.0,
                skinned: false,
            });
        }
        ops.extend(tree_ops);
        let at = [0.0, 0.0, 0.0];
        if scattered {
            let mut created = patch(
                20,
                5,
                vec![copy(at, [1.0; 3])],
                ScatterFade::default(),
                true,
            );
            if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
                patch.asset = "mesh/blinking".to_owned();
            }
            ops.push(created);
        } else {
            ops.push(instance(
                20,
                Some(5),
                "mesh/blinking",
                transform(at, 0.0, [1.0; 3]),
            ));
        }
        harness.apply(ops);
        let mut at = |time: f64| {
            harness.renderer.set_animation_time(time);
            render(&mut harness).1
        };
        at(10.0);
        let cast = at(10.0);
        let gone = at(10.6);
        let held = at(10.6);
        (cast, gone, held)
    };
    let (cast, gone, held) = scene(false);
    assert!(cast != gone, "the instance's shadow follows time");
    assert!(held == gone);
    let (copy_cast, copy_gone, copy_held) = scene(true);
    for (name, expected, scattered) in [
        ("cast", &cast, &copy_cast),
        ("gone", &gone, &copy_gone),
        ("held", &held, &copy_held),
    ] {
        let differing = expected
            .chunks(4)
            .zip(scattered.chunks(4))
            .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
            .count();
        assert_eq!(
            differing, 0,
            "{name}: {differing} pixels differ from the instance"
        );
    }
}

#[test]
fn a_fixed_lights_shadow_follows_the_copies_level_as_the_eye_moves() {
    // Under an ambient light's sky, a copy draws as a wide slab from 7 m and
    // as a post nearer. The eye walks in across 7 m with nothing else
    // moving: the sky's shadow follows the copy's level, as a renderer that
    // starts at the near eye draws it.
    const SLAB: &str = "slab";
    let near = named_camera("eye", [0.0, 0.0, 0.0], 0.0, 0.0);
    let far = named_camera("eye", [0.0, 0.0, 5.0], 0.0, 0.0);
    let mut harness = harness(true);
    let mut scene = |eyes: &[&render_host_contracts::RendererCompositionCamera]| {
        harness.clear();
        let mut ops = stage(true);
        for op in &mut ops {
            if let RenderDiff::CreateLight {
                light: LightDescriptor::Directional { shadow_intent, .. },
                ..
            } = op
            {
                *shadow_intent = LightShadowIntent::Disabled;
            }
        }
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(78),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 1.0,
                enabled: true,
                range: Some(8.0),
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        });
        let mut slab = cube();
        if let MeshPayloadSource::Inline { positions, .. } = &mut slab.source {
            for point in positions.as_chunks_mut::<3>().0 {
                point[0] *= 2.5;
                point[1] = point[1] * 0.2 + 1.2;
                point[2] *= 2.5;
            }
        }
        slab.bounds = MeshBoundsDescriptor {
            min: [-1.25, 1.1, -1.25],
            max: [1.25, 1.3, 1.25],
        };
        ops.extend(coloured_mesh(SLAB, slab, [0.9, 0.9, 0.9, 1.0]));
        let mut created = patch(
            20,
            5,
            vec![copy([0.0; 3], [1.0; 3])],
            ScatterFade::default(),
            true,
        );
        if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
            patch.lods = vec![ScatterLod {
                asset: format!("mesh/{SLAB}"),
                material_overrides: Vec::new(),
                start: 7.0,
                size: 0.0,
                impostor: None,
            }];
        }
        ops.push(created);
        harness.apply(ops);
        let mut frame = Vec::new();
        for eye in eyes {
            for _ in 0..2 {
                harness.renderer.render_offscreen(eye, &harness.target);
            }
            frame = harness.target.read_rgba(&harness.gpu);
        }
        frame
    };
    let expected = scene(&[&near]);
    let walked = scene(&[&far, &near]);
    let differing = expected
        .chunks(4)
        .zip(walked.chunks(4))
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
        .count();
    assert_eq!(
        differing, 0,
        "{differing} pixels differ from a renderer that started near"
    );
}

/// Two wall halves 3 m off with a vertical slit `gap` metres wide between
/// them, centred on x = `at`.
fn slit_wall(gap: f32, at: f32) -> Vec<RenderDiff> {
    let half = |x: f32| {
        let mut payload = cube();
        if let MeshPayloadSource::Inline { positions, .. } = &mut payload.source {
            for point in positions.as_chunks_mut::<3>().0 {
                point[0] *= 3.0;
                point[1] *= 2.0;
                point[2] *= 0.2;
            }
        }
        payload.bounds = MeshBoundsDescriptor {
            min: [-1.5, -1.0, -0.1],
            max: [1.5, 1.0, 0.1],
        };
        (payload, x)
    };
    let mut ops = Vec::new();
    for (index, (payload, x)) in [half(at - gap / 2.0 - 1.5), half(at + gap / 2.0 + 1.5)]
        .into_iter()
        .enumerate()
    {
        let name = format!("wall-{index}");
        ops.extend(coloured_mesh(&name, payload, [0.4, 0.4, 0.45, 1.0]));
        ops.push(instance(
            30 + index as u64,
            None,
            &format!("mesh/{name}"),
            transform([x, 0.0, -3.0], 0.0, [1.0; 3]),
        ));
    }
    ops
}

#[test]
fn copies_seen_through_an_opening_narrower_than_a_pixel_stay() {
    // A post behind a slit a fifth of a pixel wide, the eye stepping
    // sideways so the slit crosses the pixels' samples, with and without
    // ambient occlusion: every frame is the one without occlusion culling.
    let eyes: Vec<_> = (0..6)
        .map(|step| named_camera("eye", [f64::from(step) * 0.004, 0.0, 0.0], 0.0, 0.0))
        .collect();
    let mut harness = harness(false);
    let mut frames = |culling: bool, ambient_occlusion: bool| {
        harness.clear();
        harness.renderer.set_options(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                occlusion_culling: culling,
                ambient_occlusion: if ambient_occlusion {
                    AmbientOcclusionMode::ScreenSpace
                } else {
                    AmbientOcclusionMode::Disabled
                },
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        let mut ops = stage(false);
        ops.extend(slit_wall(0.004, 0.0));
        let post = copy([0.0, 0.0, -2.0], [1.0, 0.2, 0.2]);
        ops.push(patch(20, 5, vec![post], ScatterFade::default(), false));
        harness.apply(ops);
        eyes.iter()
            .map(|eye| {
                for _ in 0..2 {
                    harness.renderer.render_offscreen(eye, &harness.target);
                }
                harness.target.read_rgba(&harness.gpu)
            })
            .collect::<Vec<_>>()
    };
    for ambient_occlusion in [false, true] {
        let expected = frames(false, ambient_occlusion);
        let culled = frames(true, ambient_occlusion);
        let seen = expected
            .iter()
            .filter(|frame| {
                frame
                    .chunks(4)
                    .any(|p| u16::from(p[0]) > u16::from(p[1]) + 15)
            })
            .count();
        assert!(seen > 0, "the post shows through the slit");
        for (step, (a, b)) in expected.iter().zip(&culled).enumerate() {
            let differing = a
                .chunks(4)
                .zip(b.chunks(4))
                .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
                .count();
            assert_eq!(
                differing, 0,
                "AO {ambient_occlusion}, step {step}: {differing} pixels differ"
            );
        }
    }
}

#[test]
fn a_masked_wall_hides_no_copies() {
    let mut harness = harness(false);
    // A masked material keeps the samples its alpha covers, which the world
    // pass may share out differently from a depth pass: it never occludes.
    let mut ops = coloured_mesh("wall", wall(), [0.4, 0.4, 0.45, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut ops[0] {
        material.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
    }
    ops.push(instance(
        30,
        None,
        "mesh/wall",
        transform([0.0, 0.0, -3.0], 0.0, [1.0; 3]),
    ));
    let copies: Vec<_> = [-0.6, 0.0, 0.6]
        .into_iter()
        .map(|x| copy([x, 0.0, -2.0], [1.0; 3]))
        .collect();
    ops.push(patch(20, 5, copies, ScatterFade::default(), false));
    let (expected, _, _) = occluded_scene(&mut harness, false, false, ops.clone());
    let (frame, selection, occlusion) = occluded_scene(&mut harness, true, false, ops);
    assert!(occlusion.enabled);
    assert_eq!(selection.occluded, 0, "{selection:?}");
    assert_eq!(frame, expected);
}

#[test]
fn a_wall_whose_product_shader_discards_hides_no_copies() {
    // A product shader that discards a strip down the wall's middle in its
    // shade stage, with no caster stage: the posts behind show through, so
    // the wall never occludes.
    let mut ops = vec![RenderDiff::DefineShader {
        shader: ShaderDescriptor {
            id: "shader/slit".into(),
            path: "shaders/slit.wgsl".into(),
            keywords: Vec::new(),
            source: "#import rusty::types::Surface
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    if abs(surface.world_position.x) < 0.9 {
        discard;
    }
    return finish(surface.base, surface.world_position);
}
"
            .into(),
        },
    }];
    let mut wall_ops = coloured_mesh("wall", wall(), [0.4, 0.4, 0.45, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut wall_ops[0] {
        material.shader = Some(MaterialShaderDescriptor {
            shader: "shader/slit".into(),
            parameters: Default::default(),
            textures: [None, None],
            displacement_bound: 0.0,
            skinned: false,
        });
    }
    ops.extend(wall_ops);
    ops.push(instance(
        30,
        None,
        "mesh/wall",
        transform([0.0, 0.0, -3.0], 0.0, [1.0; 3]),
    ));
    let copies: Vec<_> = [-0.6, 0.0, 0.6]
        .into_iter()
        .map(|x| copy([x, 0.0, -2.0], [1.0; 3]))
        .collect();
    ops.push(patch(20, 5, copies, ScatterFade::default(), false));
    let mut harness = harness(false);
    let (expected, _, _) = occluded_scene(&mut harness, false, false, ops.clone());
    let (frame, selection, occlusion) = occluded_scene(&mut harness, true, false, ops);
    assert!(occlusion.enabled);
    assert_eq!(selection.occluded, 0, "{selection:?}");
    assert_eq!(frame, expected);
}

#[test]
fn wind_material_copies_in_still_air_leave_the_shadow_maps_alone() {
    // A tree whose material bends in the wind, under the sun, with no wind
    // blowing: as time moves with the camera still, no shadow layer draws
    // again.
    let mut harness = harness(true);
    let mut ops = stage(true);
    let mut tree_ops = coloured_mesh("windy", tree(), [0.9, 0.9, 0.9, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut tree_ops[0] {
        material.wind = Some(MaterialWindDescriptor {
            bend: 0.3,
            flutter: 0.1,
            bow: 0.0,
        });
    }
    ops.extend(tree_ops);
    let mut created = patch(
        20,
        5,
        vec![copy([0.0; 3], [1.0; 3])],
        ScatterFade::default(),
        true,
    );
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.asset = "mesh/windy".to_owned();
    }
    ops.push(created);
    harness.apply(ops);
    for step in 0..3 {
        harness.renderer.set_animation_time(f64::from(step));
        render(&mut harness);
    }
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    for step in 3..6 {
        harness.renderer.set_animation_time(f64::from(step));
        let (stats, _) = render(&mut harness);
        assert_eq!(stats.shadow_layers, 0, "step {step}: {stats:?}");
    }
}

#[test]
fn a_lamp_with_no_copy_in_reach_draws_its_shadows_once() {
    // A tree in a gusting wind, and a lamp 7 m from it that reaches 2 m: as
    // time and the eye move, the lamp's maps stand. Once the tree stands by
    // the lamp they show its shadow as it sways, and once it has gone again
    // they are as if it never came.
    const AWAY: [f32; 3] = [-9.0, -1.0, -6.0];
    const BESIDE: [f32; 3] = [-0.9, -1.0, -4.0];
    let node = |at| RenderNode {
        transform: transform(at, 0.0, [1.0; 3]),
        ..RenderNode::new(Geometry::Group)
    };
    let mut harness = harness(true);
    let mut scene = |places: &[[f32; 3]], frames: &mut Vec<(u32, Vec<u8>)>| {
        harness.clear();
        let mut ops = stage(false);
        let mut tree_ops = coloured_mesh("windy", tree(), [0.9, 0.9, 0.9, 1.0]);
        if let RenderDiff::DefineMaterial { material } = &mut tree_ops[0] {
            material.wind = Some(MaterialWindDescriptor {
                bend: 0.3,
                flutter: 0.0,
                bow: 0.0,
            });
        }
        ops.extend(tree_ops);
        ops.push(RenderDiff::Environment(EnvironmentOp::SetWind {
            wind: Some(WindDescriptor {
                direction: [1.0, 0.0],
                strength: 3.0,
                gust: 1.0,
            }),
        }));
        ops.push(RenderDiff::Create {
            handle: RenderHandle::new(6),
            parent: None,
            node: node(places[0]),
        });
        let mut created = patch(
            20,
            6,
            vec![copy([0.0; 3], [1.0; 3])],
            ScatterFade::default(),
            true,
        );
        if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
            patch.asset = "mesh/windy".to_owned();
        }
        ops.push(created);
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(78),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0; 3],
                intensity: 6.0,
                enabled: true,
                position: [0.6, 0.4, -4.0],
                range: Some(3.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        });
        harness.apply(ops);
        for (index, at) in places.iter().enumerate() {
            harness.apply(vec![RenderDiff::Update {
                handle: RenderHandle::new(6),
                transform: Some(transform(*at, 0.0, [1.0; 3])),
                material: None,
                visible: None,
                metadata: None,
            }]);
            for step in 0..4i32 {
                let time = f64::from(step) + 4.0 * index as f64;
                harness.renderer.set_animation_time(time.min(6.3));
                let x = 0.01 * f64::from(step % 2);
                let eye = named_camera("eye", [x, 0.0, 0.0], 0.0, 0.0);
                let stats = harness.renderer.render_offscreen(&eye, &harness.target);
                frames.push((stats.shadow_layers, harness.target.read_rgba(&harness.gpu)));
            }
        }
    };
    let (mut walked, mut away, mut beside) = (Vec::new(), Vec::new(), Vec::new());
    scene(&[AWAY, BESIDE, AWAY], &mut walked);
    scene(&[AWAY], &mut away);
    scene(&[BESIDE, BESIDE], &mut beside);
    if !harness.renderer.gpu_readout().scatter_selection.enabled {
        return;
    }
    let layers: Vec<u32> = walked.iter().map(|(layers, _)| *layers).collect();
    assert_eq!(layers[0], 6, "the lamp's faces");
    assert_eq!(layers[1..4], [0; 3], "away: {layers:?}");
    assert!(layers[4..8].iter().all(|&drawn| drawn > 0), "{layers:?}");
    assert_eq!(layers[9..12], [0; 3], "away again: {layers:?}");
    let differing = |a: &[u8], b: &[u8]| {
        (a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0))
            .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
            .count()
    };
    assert_eq!(differing(&walked[7].1, &beside[7].1), 0, "beside the lamp");
    assert_eq!(differing(&walked[11].1, &away[3].1), 0, "gone again");
    assert!(
        differing(&walked[7].1, &away[3].1) > 100,
        "the tree's shadow"
    );
}

#[test]
fn patches_of_two_meshes_with_one_material_draw_in_one_command() {
    // Posts and wide posts share a material: two draws, one multi-draw from
    // the mesh pool, and the picture of the same posts as instances.
    let wide = || {
        let mut payload = post();
        if let MeshPayloadSource::Inline { positions, .. } = &mut payload.source {
            for point in positions.as_chunks_mut::<3>().0 {
                point[0] *= 2.0;
            }
        }
        payload.bounds = MeshBoundsDescriptor {
            min: [-0.3, 0.0, -0.15],
            max: [0.3, 1.0, 0.15],
        };
        payload
    };
    let mut harness = harness(false);
    let mut scene = |scattered: bool| {
        harness.clear();
        let mut ops = stage(false);
        // The wide post binds the post's material.
        let mut defined = coloured_mesh("wide", wide(), [0.9, 0.9, 0.9, 1.0]);
        if let RenderDiff::DefineStaticMesh { asset } = &mut defined[1] {
            asset.material_slots[0].material = format!("material/{POST}");
        }
        ops.push(defined.remove(1));
        if scattered {
            ops.push(patch(
                20,
                5,
                vec![copy(SPOTS[0], [1.0; 3])],
                ScatterFade::default(),
                false,
            ));
            let mut wide_patch = patch(
                21,
                5,
                vec![copy(SPOTS[2], [1.0; 3])],
                ScatterFade::default(),
                false,
            );
            if let RenderDiff::CreateScatterPatch { patch, .. } = &mut wide_patch {
                patch.asset = "mesh/wide".to_owned();
            }
            ops.push(wide_patch);
        } else {
            ops.push(instance(
                20,
                Some(5),
                &format!("mesh/{POST}"),
                transform(SPOTS[0], 0.0, [1.0; 3]),
            ));
            ops.push(instance(
                21,
                Some(5),
                "mesh/wide",
                transform(SPOTS[2], 0.0, [1.0; 3]),
            ));
        }
        harness.apply(ops);
        let selection = selection_counts(&mut harness);
        (render(&mut harness).1, selection)
    };
    let (expected, _) = scene(false);
    let (frame, selection) = scene(true);
    if !selection.enabled {
        return;
    }
    assert_eq!(
        (selection.draws, selection.commands),
        (2, 1),
        "{selection:?}"
    );
    assert_eq!(frame, expected);
}

#[test]
fn a_mesh_defined_anew_draws_anew() {
    // The posts' mesh is defined again twice as wide after the copies drew:
    // they draw the new mesh, as a scene that had it from the start does.
    let wide = || {
        let mut payload = post();
        if let MeshPayloadSource::Inline { positions, .. } = &mut payload.source {
            for point in positions.as_chunks_mut::<3>().0 {
                point[0] *= 2.0;
            }
        }
        payload.bounds = MeshBoundsDescriptor {
            min: [-0.3, 0.0, -0.15],
            max: [0.3, 1.0, 0.15],
        };
        payload
    };
    let redefine = || coloured_mesh(POST, wide(), [0.9, 0.9, 0.9, 1.0]).remove(1);
    let mut changed = harness(false);
    let mut ops = stage(false);
    ops.push(patch(20, 5, whole(), ScatterFade::default(), false));
    changed.apply(ops);
    render(&mut changed);
    changed.apply(vec![redefine()]);
    render(&mut changed);
    let (_, frame) = render(&mut changed);
    let mut fresh = harness(false);
    let mut ops = stage(false);
    ops.push(redefine());
    ops.push(patch(20, 5, whole(), ScatterFade::default(), false));
    fresh.apply(ops);
    render(&mut fresh);
    let (_, expected) = render(&mut fresh);
    assert_eq!(frame, expected);
}

const FACING: &str = "facing";

/// A quad 1 m wide and 2 m tall from its foot, as billboards are made.
fn quad(billboard: bool) -> MeshPayloadDescriptor {
    let mut quad = plain_payload(
        vec![-0.5, 0.0, 0.0, 0.5, 0.0, 0.0, 0.5, 2.0, 0.0, -0.5, 2.0, 0.0],
        [0.0, 0.0, 1.0].repeat(4),
        vec![0, 1, 2, 0, 2, 3],
    );
    quad.billboard = billboard;
    quad
}

fn facing_patch(handle: u64, copies: Vec<ScatterInstance>, fade: ScatterFade) -> RenderDiff {
    let mut created = patch(handle, 5, copies, fade, false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.asset = format!("mesh/{FACING}");
    }
    created
}

/// A quad of `color` on black, in a world of ambient π.
fn facing_stage(billboard: bool, color: [f32; 4]) -> Vec<RenderDiff> {
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        ground_node(5),
    ];
    ops.extend(coloured_mesh(FACING, quad(billboard), color));
    ops.push(RenderDiff::CreateLight {
        handle: RenderHandle::new(30),
        parent: None,
        light: LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: std::f32::consts::PI,
            enabled: true,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
            range: None,
        },
    });
    ops
}

/// The eye `distance` metres from `at`, looking at it from `bearing` degrees.
fn looking_at(
    at: [f32; 3],
    bearing: f64,
    distance: f64,
) -> render_host_contracts::RendererCompositionCamera {
    let radians = bearing.to_radians();
    named_camera(
        "eye",
        [
            f64::from(at[0]) + distance * radians.sin(),
            f64::from(at[1]) + 1.0,
            f64::from(at[2]) + distance * radians.cos(),
        ],
        -bearing,
        0.0,
    )
}

fn lit(frame: &[u8]) -> usize {
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[1] > 100)
        .count()
}

/// The quad's lit pixels at each bearing about it.
fn from_every_side(harness: &mut Harness, billboard: bool) -> Vec<usize> {
    harness.clear();
    let mut ops = facing_stage(billboard, [0.9, 0.9, 0.9, 1.0]);
    ops.push(facing_patch(
        20,
        vec![copy([0.0; 3], [1.0; 3])],
        ScatterFade::default(),
    ));
    harness.apply(ops);
    [0.0, 45.0, 90.0, 135.0, 200.0, 270.0]
        .into_iter()
        .map(|bearing| {
            let view = looking_at(GROUND_AT, bearing, 5.0);
            harness.renderer.render_offscreen(&view, &harness.target);
            lit(&harness.target.read_rgba(&harness.gpu))
        })
        .collect()
}

#[test]
fn a_billboard_copy_faces_the_camera_from_every_side() {
    let mut harness = harness(false);
    let turned = from_every_side(&mut harness, true);
    let (least, most) = (*turned.iter().min().unwrap(), *turned.iter().max().unwrap());
    assert!(least > 500, "it shows: {turned:?}");
    assert!(most - least < most / 20, "it keeps its face: {turned:?}");
    let fixed = from_every_side(&mut harness, false);
    assert!(
        fixed[2] < fixed[0] / 10,
        "a mesh quad goes edge-on: {fixed:?}"
    );
}

#[test]
fn a_billboard_copy_writes_depth_and_fog_reaches_it() {
    let mut harness = harness(false);
    let mut ops = facing_stage(true, [0.9, 0.9, 0.9, 1.0]);
    ops.extend(coloured_mesh(RED_POST, quad(true), [0.9, 0.05, 0.05, 1.0]));
    let mut behind = patch(
        21,
        5,
        vec![copy([0.0, 0.0, -4.0], [1.0; 3])],
        ScatterFade::default(),
        false,
    );
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut behind {
        patch.asset = format!("mesh/{RED_POST}");
    }
    ops.push(behind);
    ops.push(facing_patch(
        20,
        vec![copy([0.0; 3], [1.0; 3])],
        ScatterFade::default(),
    ));
    harness.apply(ops);
    let (_, frame) = render(&mut harness);
    let centre = pixel(&frame, WIDTH, WIDTH / 2, HEIGHT / 2);
    assert!(centre[1] > 150, "the nearer copy hides it: {centre:?}");

    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetFog {
        fog: Some(FogDescriptor::Linear {
            color: [0.0, 0.0, 1.0],
            start: 0.0,
            end: 8.0,
        }),
    })]);
    let (_, fogged) = render(&mut harness);
    let centre = pixel(&fogged, WIDTH, WIDTH / 2, HEIGHT / 2);
    assert!(
        centre[2] > centre[1],
        "depth fogs it toward blue: {centre:?}"
    );
}

#[test]
fn billboard_copies_fade_at_reach_and_cast_no_shadow() {
    let mut unshadowed = harness(false);
    let mut count = |fade: ScatterFade| {
        let harness = &mut unshadowed;
        harness.clear();
        let mut ops = facing_stage(true, [0.9, 0.9, 0.9, 1.0]);
        ops.push(facing_patch(20, vec![copy([0.0; 3], [1.0; 3])], fade));
        harness.apply(ops);
        lit(&render(harness).1)
    };
    let whole = count(ScatterFade::default());
    let fading = count(ScatterFade {
        start: 3.0,
        end: 5.0,
        ..ScatterFade::default()
    });
    let gone = count(ScatterFade {
        start: 1.0,
        end: 2.0,
        ..ScatterFade::default()
    });
    assert!(whole > 500);
    assert!(fading > 0 && fading < whole * 3 / 4, "{fading} of {whole}");
    assert_eq!(gone, 0);

    let mut harness = harness(true);
    let mut frame = |billboard: bool, casts: bool| {
        harness.clear();
        let mut ops = stage(true);
        let mut facing = coloured_mesh(FACING, quad(billboard), [0.9, 0.9, 0.9, 1.0]);
        // Double-sided, as a sprite's material is: one side casts nothing.
        for op in &mut facing {
            if let RenderDiff::DefineMaterial { material } = op {
                material.double_sided = true;
            }
        }
        ops.extend(facing);
        let mut created = patch(
            20,
            5,
            vec![copy([0.0; 3], [1.0; 3])],
            ScatterFade::default(),
            casts,
        );
        if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
            patch.asset = format!("mesh/{FACING}");
        }
        ops.push(created);
        harness.apply(ops);
        render(&mut harness).1
    };
    assert_ne!(frame(false, true), frame(false, false), "a mesh quad casts");
    assert_eq!(
        frame(true, true),
        frame(true, false),
        "a billboard does not"
    );
}

#[test]
fn a_mesh_level_hands_over_to_a_billboard_level() {
    let mut harness = harness(false);
    let mut ops = stage(false);
    ops.extend(coloured_mesh(FACING, quad(true), [0.9, 0.05, 0.05, 1.0]));
    let mut created = patch(20, 5, whole(), ScatterFade::default(), false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{FACING}"),
            material_overrides: Vec::new(),
            start: 1.0,
            size: 0.0,
            impostor: None,
        }];
        patch.lod_band = 0.0;
    }
    ops.push(created);
    harness.apply(ops);
    let (_, frame) = render(&mut harness);
    assert!(red(&frame) > 200, "copies draw the facing level");
    let selection = selection_counts(&mut harness);
    assert_eq!(selection.drawn, 3);
}

#[test]
fn hundreds_of_thousands_of_billboards_draw_through_the_selection() {
    const SIDE: i32 = 600;
    let copies: Vec<ScatterInstance> = (0..SIDE * SIDE)
        .map(|index| {
            let (x, z) = (index % SIDE - SIDE / 2, index / SIDE - SIDE - 2);
            copy([x as f32 * 0.5, 0.0, z as f32 * 0.5], [1.0; 3])
        })
        .collect();
    let mut harness = harness(false);
    let mut ops = facing_stage(true, [0.9, 0.9, 0.9, 1.0]);
    ops.push(facing_patch(
        20,
        copies,
        ScatterFade {
            start: 60.0,
            end: 90.0,
            ..ScatterFade::default()
        },
    ));
    harness.apply(ops);
    let selection = selection_counts(&mut harness);
    assert_eq!(selection.tested, (SIDE * SIDE) as u32);
    assert!(selection.drawn > 10_000, "{selection:?}");
    assert!(
        selection.drawn < selection.tested,
        "copies past the fade and outside the view cost no vertex work: {selection:?}"
    );
}

#[test]
fn the_wind_leans_a_billboard_copy() {
    let mut harness = harness(false);
    let mut top_row = |wind: f32| {
        harness.clear();
        let mut ops = facing_stage(true, [0.9, 0.9, 0.9, 1.0]);
        for op in &mut ops {
            if let RenderDiff::DefineMaterial { material } = op {
                material.wind = Some(MaterialWindDescriptor {
                    bend: 0.2,
                    flutter: 0.0,
                    bow: 0.0,
                });
            }
        }
        ops.push(RenderDiff::Environment(EnvironmentOp::SetWind {
            wind: Some(WindDescriptor {
                direction: [1.0, 0.0],
                strength: wind,
                gust: 0.0,
            }),
        }));
        ops.push(facing_patch(
            20,
            vec![copy([0.0; 3], [1.0; 3])],
            ScatterFade::default(),
        ));
        harness.apply(ops);
        let (_, frame) = render(&mut harness);
        let row = (0..HEIGHT)
            .find(|&y| (0..WIDTH).any(|x| pixel(&frame, WIDTH, x, y)[1] > 100))
            .unwrap();
        (0..WIDTH)
            .find(|&x| pixel(&frame, WIDTH, x, row)[1] > 100)
            .unwrap()
    };
    assert!(
        top_row(2.0) > top_row(0.0) + 5,
        "the top leans along the wind"
    );
}

/// A mesh with nothing in it: no vertices, no indices and, unless `group`,
/// no groups. Admission takes it (the groups tile zero indices).
fn empty_mesh(group: bool) -> MeshPayloadDescriptor {
    let mut payload = plain_payload(Vec::new(), Vec::new(), Vec::new());
    if !group {
        payload.groups.clear();
    }
    payload.bounds = MeshBoundsDescriptor {
        min: [0.0; 3],
        max: [0.0; 3],
    };
    payload
}

/// #11577: a patch over a groupless empty mesh has no level-0 part and draws
/// nothing, with or without a farther level, instead of panicking when its
/// run is built; an empty mesh with an empty group draws nothing either.
#[test]
fn a_patch_over_an_empty_mesh_draws_nothing() {
    const EMPTY: &str = "empty";
    const EMPTY_GROUP: &str = "empty-group";
    let mut harness = harness(false);
    let mut ops = stage(false);
    ops.extend(coloured_mesh(EMPTY, empty_mesh(false), [0.9; 4]));
    ops.extend(coloured_mesh(EMPTY_GROUP, empty_mesh(true), [0.9; 4]));
    ops.extend(coloured_mesh(RED_POST, post(), [0.9, 0.05, 0.05, 1.0]));
    let over = |handle: u64, mesh: &str, lods: Vec<ScatterLod>| {
        let mut created = patch(handle, 5, whole(), ScatterFade::default(), true);
        if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
            patch.asset = format!("mesh/{mesh}");
            patch.lods = lods;
        }
        created
    };
    let farther = ScatterLod {
        asset: format!("mesh/{RED_POST}"),
        material_overrides: Vec::new(),
        start: 0.0,
        size: 0.0,
        impostor: None,
    };
    ops.push(over(20, EMPTY, Vec::new()));
    ops.push(over(21, EMPTY, vec![farther]));
    ops.push(over(22, EMPTY_GROUP, Vec::new()));
    ops.push(instance(
        23,
        Some(5),
        &format!("mesh/{EMPTY_GROUP}"),
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    harness.apply(ops);
    for _ in 0..3 {
        let (_, frame) = render(&mut harness);
        assert_eq!(bright(&frame), 0, "nothing stands on the floor");
        assert_eq!(red(&frame), 0, "the farther level draws no copies");
    }
}

#[test]
fn a_level_starts_where_a_copy_has_shrunk_to_its_size() {
    // Two posts as far from the eye, one half the other's height: at the
    // size the lower has shrunk to, it alone is at the level. A wider view
    // or a step back takes both there; a parallel view shows them at one
    // size however far they stand.
    let mut harness = harness(false);
    let mut ops = stage(false);
    let mut copies = vec![copy(SPOTS[0], [1.0; 3]), copy(SPOTS[2], [1.0; 3])];
    copies[1].scale = 0.5;
    let mut created = patch(20, 5, copies, ScatterFade::default(), false);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
        patch.lods = vec![ScatterLod {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            start: 0.0,
            size: 0.15,
            impostor: None,
        }];
    }
    ops.push(created);
    harness.apply(ops);
    let perspective =
        |fov_y_degrees: f64| render_host_contracts::RendererCameraProjection::Perspective {
            fov_y_degrees,
            near: 0.05,
            far: 200.0,
        };
    let parallel =
        |vertical_size: f64| render_host_contracts::RendererCameraProjection::Orthographic {
            vertical_size,
            near: 0.05,
            far: 200.0,
        };
    for (projection, back, expected) in [
        (perspective(60.0), 0.0, 1),
        (perspective(90.0), 0.0, 2),
        (perspective(60.0), 4.0, 2),
        (perspective(60.0), -2.0, 0),
        (parallel(5.0), 0.0, 1),
        (parallel(5.0), 40.0, 1),
        (parallel(8.0), 0.0, 2),
    ] {
        let mut camera = eye();
        camera.projection = projection;
        camera.pose.position[2] = back;
        // The counts of a pass are read back by the next.
        for _ in 0..3 {
            harness.renderer.render_offscreen(&camera, &harness.target);
            harness.target.read_rgba(&harness.gpu);
        }
        let readout = harness.renderer.gpu_readout().scatter_selection;
        if !readout.enabled {
            return;
        }
        assert_eq!(readout.levels[0], expected, "{projection:?} at {back}");
    }
}

#[test]
fn copies_cast_once_as_the_caster_their_shadow_texels_choose() {
    // The posts' shadows on the ground: darker pixels than without shadows.
    let shadowed = |casters: Vec<ScatterCaster>| {
        let picture = |casts: bool| {
            let mut harness = harness(true);
            let mut ops = stage(true);
            let mut created = patch(20, 5, whole(), ScatterFade::default(), casts);
            if let RenderDiff::CreateScatterPatch { patch, .. } = &mut created {
                patch.casters = casters.clone();
            }
            ops.push(created);
            harness.apply(ops);
            let frame = render(&mut harness).1;
            let enabled = harness.renderer.gpu_readout().scatter_selection.enabled;
            enabled.then_some(frame)
        };
        let (lit, cast) = (picture(false)?, picture(true)?);
        let darker = (lit.chunks(4).zip(cast.chunks(4)))
            .filter(|(lit, cast)| u16::from(cast[1]) + 12 < u16::from(lit[1]))
            .count();
        Some(darker)
    };
    let caster = |asset: &str, texels: f32, cards: bool| ScatterCaster {
        asset: format!("mesh/{asset}"),
        material_overrides: Vec::new(),
        texels,
        impostor: cards.then(ScatterImpostor::default),
    };
    let Some(own) = shadowed(Vec::new()) else {
        return;
    };
    assert!(own > 100, "{own} shadowed pixels");
    let close = |found: usize, as_what: &str| {
        assert!(
            found.abs_diff(own) * 4 < own,
            "{found} shadowed pixels as {as_what}, {own} as its level"
        );
    };
    close(
        shadowed(vec![caster(POST, 0.0, false)]).unwrap(),
        "the same mesh",
    );
    close(shadowed(vec![caster(POST, 0.0, true)]).unwrap(), "cards");
    // A flat caster on the ground shades nothing: whichever of the two a
    // copy's texels choose, it casts as that one alone.
    let flat = shadowed(vec![caster("ground", 0.0, false)]).unwrap();
    let chosen = |texels: f32| {
        shadowed(vec![
            caster(POST, 0.0, false),
            caster("ground", texels, false),
        ])
        .unwrap()
    };
    assert_eq!(chosen(1.0e6), flat);
    close(chosen(0.5), "a mesh whose shadow covers more texels");
}
