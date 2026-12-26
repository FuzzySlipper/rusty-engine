//! A sun's shadows held to the world (`RendererSettingsDescriptor::
//! steady_sun_shadows`): where they fall, and what walking, turning and a
//! turning sun draw again, for one view and for two.

mod support;

use std::time::Duration;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::{
    LightDescriptor, LightShadowIntent, LightShadowSettings, RenderDiff, RenderFrameDiff,
    RenderHandle, RendererSettingsDescriptor, ScatterFade, ScatterInstance, ScatterPatchDescriptor,
    ShadowCasting,
};
use render_wgpu::{
    NoResources, OffscreenTarget, RendererOptions, SceneCall, SceneChange, SceneDriver, SceneState,
};
use support::{
    box_mesh, coloured_mesh, composition, differing_pixels, instance, primary_view, transform,
    viewport, Harness,
};

const SIZE: (u32, u32) = (1920, 1080);
const SUN: u64 = 90;
const RANGE: f32 = 1000.0;
/// The sun falls one across, one along for each it falls down.
const FALL: [f32; 3] = [1.0, -1.0, 0.0];
/// How far apart the posts along -z stand, and their height.
const APART: f32 = 40.0;
const POST: f32 = 12.0;

fn options() -> RendererOptions {
    RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            steady_sun_shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    }
}

fn harness() -> Harness {
    let mut harness = Harness::new(options());
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, SIZE.0, SIZE.1, samples);
    harness
}

fn sun(direction: [f32; 3]) -> LightDescriptor {
    LightDescriptor::Directional {
        color: [1.0; 3],
        intensity: 2.0,
        enabled: true,
        direction,
        range: Some(RANGE),
        shadow_intent: LightShadowIntent::Requested,
        shadow: LightShadowSettings {
            resolution: 2048,
            ..Default::default()
        },
    }
}

/// A camera that sees as far as the sun's shadows go.
fn view(position: [f64; 3], yaw: f64, pitch: f64) -> RendererCompositionCamera {
    let mut camera = support::camera(position, yaw, pitch);
    camera.projection = RendererCameraProjection::Perspective {
        fov_y_degrees: 60.0,
        near: 0.1,
        far: 2000.0,
    };
    camera
}

/// Ground 2 km across, posts every `APART` along -z, and a sun.
fn scene() -> Vec<RenderDiff> {
    let mut ops = Vec::new();
    let grey = [0.5, 0.5, 0.5, 1.0];
    for (name, low, high) in [
        ("ground", [-1000.0, -0.5, -1000.0], [1000.0, 0.0, 1000.0]),
        ("post", [-3.0, 0.0, -3.0], [3.0, POST, 3.0]),
    ] {
        ops.extend(coloured_mesh(name, box_mesh(low, high, |_| 0), grey));
    }
    let along = |z| transform([0.0, 0.0, z], 0.0, [1.0; 3]);
    ops.push(instance(1, None, "mesh/ground", along(0.0)));
    for post in 1..20 {
        let z = -APART * post as f32;
        ops.push(instance(1 + post, None, "mesh/post", along(z)));
    }
    ops.push(RenderDiff::CreateLight {
        handle: RenderHandle::new(SUN),
        parent: None,
        light: sun(FALL),
    });
    ops
}

/// Draws from `at` until nothing waits to be drawn again.
fn settled(harness: &mut Harness, at: [f64; 3]) -> Vec<u8> {
    loop {
        let (stats, picture) = harness.render(&view(at, 0.0, -10.0));
        if stats.shadow_layers == 0 {
            return picture;
        }
    }
}

/// Pixels that differ from what a new renderer draws of the scene.
fn off_anew(harness: &Harness, picture: &[u8], at: [f64; 3]) -> usize {
    let (_, anew) = harness.render_fresh(&view(at, 0.0, -10.0));
    differing_pixels(picture, &anew)
}

/// Every post's shadow falls where the sun throws it, from the nearest
/// square's to the widest's, and the ground beside it is lit.
#[test]
fn a_shadow_falls_where_the_sun_throws_it_at_any_distance() {
    let mut harness = harness();
    harness.apply(scene());
    for post in [1, 3, 8, 14] {
        let z = f64::from(APART) * f64::from(post);
        // From straight over it, as far up as it is along.
        let (_, picture) = harness.render(&view([0.0, z, -z], 0.0, -89.99));
        let across = z * 2.0 * 30.0f64.to_radians().tan() / f64::from(SIZE.1);
        let ground = |x: f64| {
            let column = f64::from(SIZE.0) / 2.0 + x / across;
            picture[((SIZE.1 / 2 * SIZE.0 + column as u32) * 4 + 1) as usize]
        };
        // The post's top is 12 up, so its shadow reaches 15 across.
        let (shade, lit) = (ground(9.0), ground(-9.0));
        assert!(
            u32::from(shade) * 2 < u32::from(lit),
            "from {z} m: {shade} in the shadow, {lit} beside it"
        );
    }
}

/// Turning about draws no map again. Walking draws one square at a time, few
/// in all, and arrives at what a scene drawn there from nothing shows.
#[test]
fn walking_draws_a_square_now_and_then() {
    let mut harness = harness();
    harness.apply(scene());
    let (first, _) = harness.render(&view([0.0, 1.7, 0.0], 0.0, 0.0));
    assert_eq!(first.shadow_layers, 5);
    for turn in 1..24 {
        let (stats, _) = harness.render(&view([0.0, 1.7, 0.0], 15.0 * f64::from(turn), 0.0));
        assert_eq!(stats.shadow_layers, 0, "turned {turn}");
    }
    // 60 m at a run, 60 frames a second.
    let walk = |frame: u32| [0.0, 1.7, -0.1 * f64::from(frame)];
    let mut drawn = 0;
    for frame in 1..=600 {
        let (stats, _) = harness.render(&view(walk(frame), 0.0, -10.0));
        assert!(stats.shadow_layers <= 1, "frame {frame}: {stats:?}");
        drawn += stats.shadow_layers;
    }
    // The first square steps every 2 m on two of its axes.
    assert!((20..120).contains(&drawn), "{drawn} squares drawn");
    let walked = settled(&mut harness, walk(600));
    assert_eq!(off_anew(&harness, &walked, walk(600)), 0);
}

/// A step of the sun draws one square a frame until all have it; a sun set
/// elsewhere has them all at once.
#[test]
fn a_step_of_the_sun_takes_a_frame_a_square() {
    let turned = |degrees: f32| {
        let (sine, cosine) = degrees.to_radians().sin_cos();
        [cosine - sine, -cosine - sine, 0.0]
    };
    let at = [0.0, 1.7, 0.0];
    let mut harness = harness();
    harness.apply(scene());
    settled(&mut harness, at);
    let layers = |harness: &mut Harness, degrees: f32| {
        harness.apply(vec![RenderDiff::UpdateLight {
            handle: RenderHandle::new(SUN),
            light: sun(turned(degrees)),
        }]);
        [(); 7].map(|()| harness.render(&view(at, 0.0, -10.0)).0.shadow_layers)
    };
    assert_eq!(layers(&mut harness, 0.5), [1, 1, 1, 1, 1, 0, 0]);
    let picture = settled(&mut harness, at);
    assert_eq!(off_anew(&harness, &picture, at), 0);
    assert_eq!(layers(&mut harness, 20.0), [5, 0, 0, 0, 0, 0, 0]);
}

/// A flight that outruns the first square again and again keeps no other from
/// the sun's step.
#[test]
fn a_step_of_the_sun_arrives_in_a_fast_flight() {
    let mut harness = harness();
    harness.apply(scene());
    let along = |frame: u32| [6.0 * f64::from(frame), 1.7, 0.0];
    settled(&mut harness, along(0));
    let sine = 0.5f32.to_radians().sin();
    harness.apply(vec![RenderDiff::UpdateLight {
        handle: RenderHandle::new(SUN),
        light: sun([FALL[0], FALL[1], sine]),
    }]);
    let mut drawn = Vec::new();
    for frame in 1..=5 {
        let (stats, _) = harness.render(&view(along(frame), 0.0, -10.0));
        drawn.push(stats.shadow_layers);
    }
    // The two widest stand where they stood, and show the sun as it is.
    let (anew, _) = harness.fresh(&view(along(5), 0.0, -10.0));
    let (maps, others) = (harness.renderer.read_shadow_maps(), anew.read_shadow_maps());
    for square in 3..5 {
        assert!(
            maps[square].depths == others[square].depths,
            "square {square} has the old sun, {drawn:?}"
        );
    }
}

/// Draws two views of a held scene until nothing waits to be drawn again.
fn two_settled_views(ops: Vec<RenderDiff>, eyes: [[f64; 3]; 2]) -> Vec<u8> {
    let harness = harness();
    let driver = SceneDriver::new(harness.gpu.clone(), options());
    let cameras = [("left", eyes[0]), ("right", eyes[1])].map(|(id, eye)| {
        let mut camera = view(eye, 0.0, -10.0);
        camera.id = id.to_owned();
        camera
    });
    let views = [("left", 0.0, 0), ("right", 0.5, 1)]
        .map(|(id, x, order)| primary_view(id, id, viewport(x, 0.0, 0.5, 1.0), order));
    let composition = composition(cameras.into(), views.into());
    driver.apply(
        SceneCall {
            changes: vec![
                SceneChange::Frame(RenderFrameDiff { ops }),
                SceneChange::ViewComposition(composition),
            ],
            entities: Default::default(),
            state: SceneState {
                elapsed_seconds: 1.0,
                world_revision: 1,
                step: 1,
                held: true,
                lead: None,
                preparation_batch: 0,
                update: 0,
            },
        },
        NoResources,
    );
    let shows = || driver.wait_for_change(Duration::from_millis(20), |change| change.then_some(()));
    // Until its pipelines are made, a scene draws without its posts.
    let (mut waits, mut frames) = (true, 0);
    while shows().is_some() || waits {
        assert!(frames < 30, "still drawing after {frames} frames");
        waits = driver
            .draw(|renderer, now| {
                renderer.render_view_composition(&harness.target, now);
                renderer.preparation_readout().pending > 0
            })
            .0;
        frames += u32::from(!waits);
    }
    harness.target.read_rgba(&harness.gpu)
}

/// Two views too far apart for the first square to serve both: each has what
/// reaches about it, and the scene comes to rest.
#[test]
fn a_held_scene_with_two_views_settles() {
    two_settled_views(scene(), [0.0, 10.0].map(|x| [x, 1.7, 0.0]));
}

/// The posts scattered as one patch's copies: each view's squares hold those
/// that stand in them, so both show the posts' shadows as placed ones cast.
#[test]
fn scattered_posts_cast_into_the_squares_of_two_views() {
    // Each view has a row of posts of its own, the first of them in the
    // smallest squares.
    const ROWS: f32 = 60.0;
    let eyes = [0.0, ROWS].map(|x| [f64::from(x) - 1.5, 1.7, f64::from(8.0 - APART)]);
    let posts = || {
        let mut ops = scene();
        ops.extend((1..20).map(|post| {
            let at = transform([ROWS, 0.0, -APART * post as f32], 0.0, [1.0; 3]);
            instance(100 + post, None, "mesh/post", at)
        }));
        ops
    };
    let scattered = |casts| {
        let mut ops = posts();
        let post = |op: &RenderDiff| match op {
            RenderDiff::CreateStaticMeshInstance { instance, .. }
                if instance.asset == "mesh/post" =>
            {
                Some(instance.transform)
            }
            _ => None,
        };
        let instances = (ops.iter().filter_map(post))
            .map(|at| ScatterInstance {
                translation: at.translation,
                rotation: at.rotation,
                scale: 1.0,
                tint: [1.0; 3],
                rank: 0.5,
            })
            .collect();
        ops.retain(|op| post(op).is_none());
        ops.push(RenderDiff::CreateScatterPatch {
            handle: RenderHandle::new(2),
            parent: None,
            patch: ScatterPatchDescriptor {
                asset: "mesh/post".to_owned(),
                material_overrides: Vec::new(),
                instances,
                fade: ScatterFade::default(),
                shadow_casting: casts,
                lods: Vec::new(),
                lod_band: 0.0,
                lod_size_band: 0.0,
                casters: Vec::new(),
                thinning: Default::default(),
            },
        });
        two_settled_views(ops, eyes)
    };
    let placed = two_settled_views(posts(), eyes);
    let differ = |other: &[u8]| {
        [0, SIZE.0 as usize / 2].map(|from| {
            let half = |picture: &[u8]| -> Vec<u8> {
                (picture.chunks(SIZE.0 as usize * 4))
                    .flat_map(|row| &row[from * 4..(from + SIZE.0 as usize / 2) * 4])
                    .copied()
                    .collect()
            };
            differing_pixels(&half(&placed), &half(other))
        })
    };
    let [left, right] = differ(&scattered(ShadowCasting::Cast));
    let [dark_left, dark_right] = differ(&scattered(ShadowCasting::None));
    assert!(
        left * 50 < dark_left && right * 50 < dark_right,
        "scattered {left} and {right}, without shadows {dark_left} and {dark_right}"
    );
}
