//! Scatter copies in the ray scene (`ray_scene.rs`, `ray_instances.wgsl`):
//! the copies within the ray reach of the eye are TLAS instances written on
//! the GPU, leaning in the wind as the world pass leans them; copies beyond
//! the reach are not, until the reach takes them in.

mod support;

use render_model::*;
use render_wgpu::{ProbeHit, ProbeRay, RendererOptions};
use support::*;

const POST: &str = "post";
const PATCH: u64 = 10;
/// Copies along x, 2 m apart, 6 m ahead; and one 300 m ahead.
const NEAR: [f32; 3] = [-2.0, 0.0, 2.0];
const FAR_Z: f32 = -300.0;
const ROW_Z: f32 = -6.0;
/// The wind blows along +x without gusts, the posts bend this much: at
/// height h above its origin a post leans `STRENGTH * BEND * h` along x.
const STRENGTH: f32 = 0.5;
const BEND: f32 = 1.0;
/// The fixture camera's focal length in pixels: 90 / tan(30°).
const FOCAL_PIXELS: f32 = 155.884_57;

fn copy(x: f32, z: f32) -> ScatterInstance {
    ScatterInstance {
        translation: [x, 0.0, z],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: 1.0,
        tint: [1.0; 3],
        rank: 0.5,
    }
}

fn scene(harness: &mut Harness, wind: bool) {
    scene_in(harness, wind.then_some(STRENGTH), BEND);
}

/// `scene` in a wind of `strength` (none without), the posts bending `bend`.
fn scene_in(harness: &mut Harness, strength: Option<f32>, bend: f32) {
    let mut ops = coloured_mesh(POST, post(), [0.9, 0.9, 0.9, 1.0]);
    ops.push(RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [0.0, 0.0, 0.0, 1.0],
    }));
    if let Some(RenderDiff::DefineMaterial { material }) = ops.first_mut() {
        material.wind = Some(MaterialWindDescriptor {
            bend,
            flutter: 0.0,
            bow: 0.0,
        });
    }
    ops.push(RenderDiff::Environment(EnvironmentOp::SetWind {
        wind: strength.map(|strength| WindDescriptor {
            direction: [1.0, 0.0],
            strength,
            gust: 0.0,
        }),
    }));
    let mut copies: Vec<ScatterInstance> = NEAR.iter().map(|x| copy(*x, ROW_Z)).collect();
    copies.push(copy(0.0, FAR_Z));
    ops.push(RenderDiff::CreateScatterPatch {
        handle: RenderHandle::new(PATCH),
        parent: None,
        patch: ScatterPatchDescriptor {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            instances: copies,
            fade: ScatterFade::default(),
            shadow_casting: ShadowCasting::Cast,
            lods: Vec::new(),
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
        },
    });
    harness.apply(ops);
}

fn frame(harness: &mut Harness) {
    harness.renderer.set_animation_time(3.0);
    harness.render(&named_camera("eye", [0.0, 0.5, 0.0], 0.0, 0.0));
}

/// A ray along -z at height `y` and across offset `x`, from the eye's side
/// of the row.
fn along(x: f32, y: f32, z: f32) -> ProbeRay {
    ProbeRay {
        origin: [x, y, z],
        direction: [0.0, 0.0, -1.0],
        reach: 1000.0,
        mask: 0xff,
    }
}

fn hit_patch(hit: Option<ProbeHit>, what: &str) -> f32 {
    let hit = hit.unwrap_or_else(|| panic!("{what}: no hit"));
    assert_eq!(hit.node, Some(RenderHandle::new(PATCH)), "{what}");
    hit.distance
}

#[test]
fn copies_within_the_reach_lean_in_the_wind_and_the_reach_takes_in_more() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        // The software adapter refuses the ray scene (`ray_scene.rs`).
        return;
    }
    let mut harness = Harness::on(gpu, RendererOptions::default());
    harness.renderer.set_ray_scene(true);
    scene(&mut harness, true);
    // The counters read back a frame later.
    for _ in 0..3 {
        frame(&mut harness);
    }
    let near = ray_scene_readout(&harness.renderer);
    assert!(near.refused.is_none(), "{near:?}");
    assert_eq!(near.reach, 100.0, "the default reach");
    assert_eq!(near.copies_in_reach, NEAR.len() as u32, "{near:?}");
    assert_eq!(near.copy_instances, NEAR.len() as u32, "one part each");
    assert_eq!(near.dropped_instances, 0);

    // 0.9 m up, a post leans 0.45 m along +x: the ray at its leaning centre
    // hits its front face (the face at z + 0.15); the one at its standing
    // centre passes it.
    let lean = STRENGTH * BEND * 0.9;
    let hits = harness.renderer.trace_rays(&[
        along(NEAR[1] + lean, 0.9, 0.0),
        along(NEAR[1], 0.9, 0.0),
        // At its foot it stands where it was.
        along(NEAR[1], 0.05, 0.0),
        // The far copy is beyond the reach.
        along(0.0, 0.5, ROW_Z - 1.0),
    ]);
    let face = -(ROW_Z + 0.15);
    assert!((hit_patch(hits[0], "the leaning post") - face).abs() < 1e-3);
    assert_eq!(hits[1], None, "where the post stood");
    // The world pass draws it there: level with the eye at 0.9 m, the middle
    // row shows the post around x 0.45 at its face's depth, not around 0.
    let picture = harness
        .render(&named_camera("level", [0.0, 0.9, 0.0], 0.0, 0.0))
        .1;
    let column = |x: f32| (WIDTH as f32 / 2.0 + FOCAL_PIXELS * x / face).round() as u32;
    let lit = |x: f32| {
        pixel(&picture, WIDTH, column(x), HEIGHT / 2)[..3]
            .iter()
            .any(|c| *c > 40)
    };
    assert!(lit(NEAR[1] + lean), "the drawn post leans");
    assert!(!lit(NEAR[1]), "nothing drawn where it stood");
    assert!((hit_patch(hits[2], "the post's foot") - face).abs() < 1e-3);
    assert_eq!(hits[3], None, "beyond the reach");

    // A reach of 500 m takes the far copy in; its instance leans too.
    harness.renderer.set_ray_reach(Some(500.0));
    for _ in 0..3 {
        frame(&mut harness);
    }
    let far = ray_scene_readout(&harness.renderer);
    assert_eq!(far.reach, 500.0);
    assert_eq!(far.copies_in_reach, NEAR.len() as u32 + 1, "{far:?}");
    let hits = harness
        .renderer
        .trace_rays(&[along(lean, 0.9, ROW_Z - 1.0), along(0.0, 0.9, ROW_Z - 1.0)]);
    let far_face = -(FAR_Z + 0.15) + (ROW_Z - 1.0);
    assert!((hit_patch(hits[0], "the far post") - far_face).abs() < 1e-2);
    assert_eq!(hits[1], None, "where the far post stood");

    // Without wind the posts stand.
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetWind {
        wind: None,
    })]);
    frame(&mut harness);
    let hits = harness.renderer.trace_rays(&[along(NEAR[1], 0.9, 0.0)]);
    assert!((hit_patch(hits[0], "the standing post") - face).abs() < 1e-3);
}

#[test]
fn a_lean_past_f32_leaves_the_copies_standing() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let mut harness = Harness::on(gpu, RendererOptions::default());
    harness.renderer.set_ray_scene(true);
    // A finite wind of 1e38 bending 10 shears each copy's upright column
    // past f32: Inf in its TLAS row.
    scene_in(&mut harness, Some(1.0e38), 10.0);
    for _ in 0..3 {
        frame(&mut harness);
    }
    let readout = ray_scene_readout(&harness.renderer);
    assert_eq!(readout.copy_instances, NEAR.len() as u32, "{readout:?}");
    let hits = harness.renderer.trace_rays(&[along(NEAR[1], 0.9, 0.0)]);
    let face = -(ROW_Z + 0.15);
    assert!((hit_patch(hits[0], "the standing post") - face).abs() < 1e-3);
}

#[test]
fn moving_a_scatter_node_or_its_parent_updates_rays_then_resumes_skipping() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    const PARENT: u64 = 9;
    let mut harness = Harness::on(gpu, RendererOptions::default());
    harness.renderer.set_ray_scene(true);

    let mut ops = coloured_mesh(POST, post(), [0.9, 0.9, 0.9, 1.0]);
    ops.push(RenderDiff::Environment(EnvironmentOp::SetWind {
        wind: None,
    }));
    ops.push(RenderDiff::Create {
        handle: RenderHandle::new(PARENT),
        parent: None,
        node: RenderNode::new(Geometry::Group),
    });
    ops.push(RenderDiff::CreateScatterPatch {
        handle: RenderHandle::new(PATCH),
        parent: Some(RenderHandle::new(PARENT)),
        patch: ScatterPatchDescriptor {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            instances: vec![copy(0.0, ROW_Z)],
            fade: ScatterFade::default(),
            shadow_casting: ShadowCasting::Cast,
            lods: Vec::new(),
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
        },
    });
    harness.apply(ops);

    // Settle BLASes and readbacks with fixed camera and no wind.
    for _ in 0..3 {
        frame(&mut harness);
    }
    let face = -(ROW_Z + 0.15);
    let hits = harness.renderer.trace_rays(&[along(0.0, 0.5, 0.0)]);
    assert!((hit_patch(hits[0], "initial scatter post") - face).abs() < 1e-3);

    // Unchanged frame skips TLAS rebuild.
    let settled = ray_scene_readout(&harness.renderer).tlas_builds;
    frame(&mut harness);
    assert_eq!(
        ray_scene_readout(&harness.renderer).tlas_builds,
        settled,
        "unchanged scatter frame must skip TLAS rebuild"
    );

    // Translate the scatter node's parent by +3 m along x.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(PARENT),
        transform: Some(transform([3.0, 0.0, 0.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    frame(&mut harness);
    let after_parent_move = ray_scene_readout(&harness.renderer).tlas_builds;
    assert_eq!(
        after_parent_move,
        settled + 1,
        "translating scatter parent must rebuild TLAS"
    );
    let hits = harness
        .renderer
        .trace_rays(&[along(0.0, 0.5, 0.0), along(3.0, 0.5, 0.0)]);
    assert_eq!(hits[0], None, "old scatter location must no longer hit");
    assert!((hit_patch(hits[1], "parent-moved scatter post") - face).abs() < 1e-3);

    // Next unchanged frame resumes skipping.
    frame(&mut harness);
    assert_eq!(
        ray_scene_readout(&harness.renderer).tlas_builds,
        after_parent_move,
        "unchanged frame after parent move must resume skipping"
    );

    // Translate the scatter node itself directly on the renderer by +2 m along x
    // (net x = +5 m).
    let direct = RenderFrameDiff {
        ops: vec![RenderDiff::Update {
            handle: RenderHandle::new(PATCH),
            transform: Some(transform([2.0, 0.0, 0.0], 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }],
    };
    assert!(harness
        .renderer
        .apply(&direct, &render_wgpu::NoResources)
        .is_empty());
    frame(&mut harness);
    let after_node_move = ray_scene_readout(&harness.renderer).tlas_builds;
    assert_eq!(
        after_node_move,
        after_parent_move + 1,
        "translating scatter node directly must rebuild TLAS"
    );
    let hits = harness
        .renderer
        .trace_rays(&[along(3.0, 0.5, 0.0), along(5.0, 0.5, 0.0)]);
    assert_eq!(
        hits[0], None,
        "previous scatter location must no longer hit"
    );
    assert!((hit_patch(hits[1], "moved scatter post") - face).abs() < 1e-3);

    // Unchanged frame after direct scatter node move resumes skipping.
    frame(&mut harness);
    assert_eq!(
        ray_scene_readout(&harness.renderer).tlas_builds,
        after_node_move,
        "unchanged frame after scatter node move must resume skipping"
    );
}
