//! Casters that move, come, go and hide while a sun and a lamp cast: every
//! frame shows what a new renderer draws of the scene, from the same shadow
//! maps texel by texel, and a layer nothing changed in keeps its map
//! (`frame/casters.rs`, `shadow_area.rs`).

mod support;

use render_host_contracts::RendererCompositionCamera;
use render_model::{
    LightDescriptor, LightShadowIntent, LightShadowSettings, RenderDiff, RenderHandle,
    RendererSettingsDescriptor, VolumeBox, VolumeEdit, VolumePatch,
};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::{
    box_mesh, coloured_mesh, instance, material, transform, volume, volume_instance, Harness,
    VOLUME_MATERIAL,
};

const SIZE: (u32, u32) = (1920, 1080);
const SUN: u64 = 90;
const LAMP: u64 = 91;
const CRATE: u64 = 50;
/// The sun's cascades and the lamp's faces.
const SUN_LAYERS: u32 = 4;
const LAMP_LAYERS: u32 = 6;
/// Where the lamp hangs and how far it reaches: along the casters' path, at
/// z = -12, from x = -15.6 to 7.6.
const LAMP_AT: [f32; 3] = [-4.0, 3.0, -12.0];
const LAMP_RANGE: f32 = 12.0;

fn harness(steady_sun_shadows: bool, shadow_budget: Option<u32>) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            steady_sun_shadows,
            shadow_budget,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, SIZE.0, SIZE.1, samples);
    harness
}

fn view(x: f64) -> RendererCompositionCamera {
    support::camera([x, 5.0, 0.0], 0.0, -10.0)
}

/// Something that stands on the path, `x` along it.
fn stands(handle: u64, mesh: &str, x: f32) -> RenderDiff {
    let height = if mesh == "mesh/crate" { 0.4 } else { 0.0 };
    instance(
        handle,
        None,
        mesh,
        transform([x, height, -12.0], 0.0, [1.0; 3]),
    )
}

fn update(handle: u64, x: Option<f32>, visible: Option<bool>) -> RenderDiff {
    RenderDiff::Update {
        handle: RenderHandle::new(handle),
        transform: x.map(|x| transform([x, 0.4, -12.0], 0.0, [1.0; 3])),
        material: None,
        visible,
        metadata: None,
    }
}

fn gone(handle: u64) -> RenderDiff {
    RenderDiff::Destroy {
        handle: RenderHandle::new(handle),
    }
}

/// Ground, a row of posts behind the path, a sun and the lamp, and a crate
/// `x` along the path.
fn scene(x: f32) -> Vec<RenderDiff> {
    let mut ops = Vec::new();
    for (name, low, high) in [
        ("ground", [-80.0, -0.5, -80.0], [80.0, 0.0, 80.0]),
        ("post", [-0.3, 0.0, -0.3], [0.3, 4.0, 0.3]),
        ("crate", [-0.4; 3], [0.4; 3]),
    ] {
        let mesh = box_mesh(low, high, |_| 0);
        ops.extend(coloured_mesh(name, mesh, [0.5, 0.5, 0.5, 1.0]));
    }
    let place = |x, z| transform([x, 0.0, z], 0.0, [1.0; 3]);
    ops.push(instance(1, None, "mesh/ground", place(0.0, 0.0)));
    for post in 0..12 {
        let at = place(-24.0 + 4.0 * post as f32, -16.0);
        ops.push(instance(2 + post, None, "mesh/post", at));
    }
    ops.push(stands(CRATE, "mesh/crate", x));
    let shadow_intent = LightShadowIntent::Requested;
    let shadow = LightShadowSettings::default();
    for (handle, light) in [
        (
            SUN,
            LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 2.0,
                enabled: true,
                direction: [1.0, -1.0, 0.2],
                range: None,
                shadow_intent,
                shadow,
            },
        ),
        (
            LAMP,
            LightDescriptor::Point {
                color: [1.0, 0.6, 0.3],
                intensity: 30.0,
                enabled: true,
                position: LAMP_AT,
                range: Some(LAMP_RANGE),
                decay: 2.0,
                shadow_intent,
                shadow,
            },
        ),
    ] {
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(handle),
            parent: None,
            light,
        });
    }
    ops
}

/// Apply each step's changes and draw it from where the camera then is. What
/// it shows is what a new renderer shows, to the last bit, and it draws the
/// lamp's layers only where the step `reaches` them.
fn follow(harness: &mut Harness, steps: Vec<(Vec<RenderDiff>, bool)>, eye: impl Fn(usize) -> f64) {
    let last = steps.len();
    for (step, (ops, reaches)) in steps.into_iter().enumerate() {
        harness.apply(ops);
        let view = view(eye(step + 1));
        let (drawn, picture) = harness.render(&view);
        let (fresh, _) = harness.fresh(&view);
        let anew = harness.target.read_rgba(&harness.gpu);
        assert!(picture == anew, "step {step}: another picture");
        harness.assert_shadow_maps(&fresh, &format!("step {step}"));
        let most = SUN_LAYERS + if reaches { LAMP_LAYERS } else { 0 };
        assert!(drawn.shadow_layers <= most, "step {step}: {drawn:?}");
    }
    let (still, _) = harness.render(&view(eye(last)));
    assert_eq!(still.shadow_layers, 0, "nothing changed");
}

/// A crate slides into the lamp's reach, through it and out; another jumps
/// clear of it and back. So also while the camera walks along.
#[test]
fn a_moving_caster_draws_as_a_scene_drawn_anew() {
    let slide = [-24.0, -20.0, -14.0, -9.0, -6.5, -5.0, -1.5, 2.0, 7.0, 12.0];
    let jumps = [-6.0, 20.0, -6.0, 21.0];
    for (path, pace, steady) in [
        (&slide[..], 0.0, false),
        (&jumps, 0.0, false),
        (&slide, 0.7, false),
        (&slide, 0.0, true),
        (&jumps, 0.0, true),
    ] {
        let mut harness = harness(steady, None);
        harness.apply(scene(path[0]));
        harness.render(&view(-4.0));
        let near = |x: f32| (-16.5..8.5).contains(&x);
        let steps = (path.windows(2))
            .map(|step| {
                let move_crate = update(CRATE, Some(step[1]), None);
                (vec![move_crate], near(step[0]) || near(step[1]))
            })
            .collect();
        follow(&mut harness, steps, |step| -4.0 + pace * step as f64);
    }
}

/// Parts that come, go, hide and take a gone part's place, beside one that
/// moves.
#[test]
fn parts_that_come_and_go_draw_as_a_scene_drawn_anew() {
    for steady in [false, true] {
        let mut harness = harness(steady, None);
        harness.apply(scene(-6.0));
        harness.render(&view(-4.0));
        let (post, crate_) = ("mesh/post", "mesh/crate");
        let to = |x| update(CRATE, Some(x), None);
        let show = |handle, visible| update(handle, None, Some(visible));
        let steps = vec![
            (vec![stands(60, crate_, -2.0)], true),
            (vec![stands(61, post, 20.0)], false),
            (vec![to(-5.5), show(60, false)], true),
            (vec![show(60, true), gone(61)], true),
            (vec![gone(60), stands(62, post, -1.0)], true),
            (vec![gone(62), stands(63, crate_, 21.0)], true),
            (vec![gone(63), stands(64, post, 22.0)], false),
            (vec![gone(CRATE), stands(CRATE, crate_, -5.0)], true),
            (vec![to(-4.6), gone(64)], true),
        ];
        follow(&mut harness, steps, |_| -4.0);
    }
}

/// A lamp past the budget keeps a small shadow of what stands still: a crate
/// that sets off leaves it, moves without redrawing it, and is in it again
/// once it has rested.
#[test]
fn a_small_shadow_holds_what_stands_still() {
    let mut harness = harness(false, Some(SUN_LAYERS));
    let view = view(-4.0);
    let as_anew = |harness: &mut Harness, when: &str| {
        let (_, picture) = harness.render(&view);
        let (fresh, _) = harness.fresh(&view);
        let anew = harness.target.read_rgba(&harness.gpu);
        assert!(picture == anew, "another picture: {when}");
        harness.assert_shadow_maps(&fresh, when);
    };
    harness.apply(scene(-6.0));
    as_anew(&mut harness, "standing");
    assert_eq!(harness.renderer.shadow_report().casting_small, 1);
    for step in 0..5 {
        harness.apply(vec![update(CRATE, Some(-5.8 + 0.2 * step as f32), None)]);
        let (drawn, _) = harness.render(&view);
        let most = SUN_LAYERS + if step == 0 { LAMP_LAYERS } else { 0 };
        assert!(drawn.shadow_layers <= most, "step {step}: {drawn:?}");
    }
    for _ in 0..30 {
        harness.render(&view);
    }
    as_anew(&mut harness, "at rest");
}

/// A mesh made anew where another stood is no caster that moves, though it
/// may take the other's place among the parts: nothing is kept apart for it.
#[test]
fn a_mesh_edited_over_and_over_has_no_static_casters_kept() {
    let mut harness = harness(false, None);
    let mut ops = scene(-6.0);
    let cut = box_mesh([-0.4, -0.4, -0.4], [0.4, 0.1, 0.4], |_| 0);
    ops.extend(coloured_mesh("cut", cut, [0.5, 0.5, 0.5, 1.0]));
    let mut steps = vec![(ops, true)];
    for mesh in ["mesh/cut", "mesh/crate", "mesh/cut"] {
        let anew = transform([-6.0, 0.4, -12.0], 0.0, [1.0; 3]);
        steps.push((vec![gone(CRATE), instance(CRATE, None, mesh, anew)], true));
    }
    follow(&mut harness, steps, |_| -4.0);
    assert_eq!(harness.renderer.shadow_report().static_cache_bytes, 0);
}

/// Holes shot at once into two walls of a room redraw the lamp's faces toward
/// those walls, not the ones between.
#[test]
fn hits_on_two_walls_redraw_only_the_faces_toward_them() {
    const DIMS: [u32; 3] = [48, 32, 48];
    let mut harness = harness(false, None);
    let mut ops = scene(-30.0);
    ops.push(RenderDiff::DefineMaterial {
        material: material(VOLUME_MATERIAL, [0.5, 0.5, 0.5, 1.0], None),
    });
    // Open toward the camera, the lamp in its middle.
    let room = |[x, y, z]: [u32; 3]| x < 2 || x >= DIMS[0] - 2 || y < 2 || z < 2;
    ops.push(volume("room", DIMS, room));
    ops.push(volume_instance(60, "room", [-7.0, 1.0, -15.0], None));
    follow(&mut harness, vec![(ops, true)], |_| -4.0);

    let hole = |x: u32| VolumePatch {
        region: VolumeBox {
            min: [x, 8, 16],
            max: [x + 8, 16, 24],
        },
        cells: vec![0; 8 * 8 * 8],
    };
    harness.apply(vec![RenderDiff::UpdateVoxelVolume {
        volume: "room".to_owned(),
        edit: VolumeEdit {
            occupied: Some(VolumeBox {
                min: [0; 3],
                max: DIMS,
            }),
            patches: vec![hole(0), hole(DIMS[0] - 8)],
            palette: Vec::new(),
            materials: Vec::new(),
        },
    }]);
    let view = view(-4.0);
    let (drawn, picture) = harness.render(&view);
    let (fresh, _) = harness.fresh(&view);
    assert!(picture == harness.target.read_rgba(&harness.gpu));
    harness.assert_shadow_maps(&fresh, "two holes");
    assert!(drawn.shadow_layers <= SUN_LAYERS + 2, "{drawn:?}");
}
