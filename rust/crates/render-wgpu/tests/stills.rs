//! Stills (`still.rs`): a tool's capture of a scene that nobody watches, or
//! whose time is held, shows what an output's frames would have settled to,
//! from the first one on: whatever the renderer spreads over frames is
//! finished, and nothing is left in it of the scene as it was last watched.
//! A capture beside an output that is watched as time runs shows what the
//! output shows.

mod support;
mod terrain;

use std::time::{Duration, Instant};

use render_model::*;
use render_wgpu::{
    Gpu, NoResources, OffscreenTarget, RendererOptions, SceneCall, SceneChange, SceneDriver,
    SceneState,
};
use support::*;
use terrain::Terrain;

const BLUE: [f32; 4] = [0.2, 0.4, 0.8, 1.0];
const RED: [f32; 4] = [0.5, 0.1, 0.05, 1.0];
const SUN: RenderHandle = RenderHandle::new(10);

fn environment(op: EnvironmentOp) -> RenderDiff {
    RenderDiff::Environment(op)
}

fn sky(color: [f32; 4]) -> RenderDiff {
    environment(EnvironmentOp::SetBackgroundColor { color })
}

fn sun(intensity: f32) -> LightDescriptor {
    LightDescriptor::Directional {
        color: [1.0, 0.95, 0.85],
        intensity,
        enabled: true,
        direction: [0.0, -0.35, 1.0],
        range: None,
        shadow_intent: LightShadowIntent::Disabled,
        shadow: Default::default(),
    }
}

/// A sun, half a sky of clouds, and a grey wall on a grey ground.
fn scene() -> Vec<RenderDiff> {
    vec![
        RenderDiff::DefineMaterial {
            material: material("material/grey", [0.5, 0.5, 0.5, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-60.0, -1.0, -60.0], [60.0, 0.0, 60.0], |_| 0),
            "material/grey",
        ),
        instance(1, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        static_mesh(
            "mesh/wall",
            box_mesh([-4.0, 0.0, -6.0], [4.0, 3.0, -5.8], |_| 0),
            "material/grey",
        ),
        instance(2, None, "mesh/wall", transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: SUN,
            parent: None,
            light: sun(1.0),
        },
        sky(BLUE),
        environment(EnvironmentOp::SetClouds {
            clouds: Some(CloudsDescriptor {
                coverage: 0.5,
                drift: [0.0; 2],
                altitude: 1500.0,
                scale: 600.0,
                color: [1.0; 3],
                thickness: 0.0,
                kind: CloudKind::Cumulus,
                twilight_degrees: 0.0,
                pixel_metres: 0.0,
                shade_steps: 0,
                edge_sharpness: 0.0,
                detail_erosion: 0.0,
                ..Default::default()
            }),
        }),
    ]
}

fn sky_light() -> RenderDiff {
    environment(EnvironmentOp::SetSkyLight {
        sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
    })
}

fn no_clouds() -> RenderDiff {
    environment(EnvironmentOp::SetClouds { clouds: None })
}

fn volume() -> RenderDiff {
    environment(EnvironmentOp::SetIndirectLight {
        indirect_light: Some(IndirectLightDescriptor {
            center: [0.0, 2.0, -3.0],
            extent: [5.0, 2.0, 5.0],
            spacing: 1.0,
            bounces: 1,
            ambient: IndirectAmbient::Sky,
            origin: [0; 3],
        }),
    })
}

/// A driver, and an output's target that a test draws or leaves.
struct Stage {
    gpu: Gpu,
    driver: std::sync::Arc<SceneDriver>,
    target: OffscreenTarget,
    step: u64,
    seconds: f64,
    held: bool,
}

impl Stage {
    fn new(settings: RendererSettingsDescriptor, added: Vec<RenderDiff>) -> Self {
        let gpu = gpu();
        let driver = SceneDriver::new(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings,
                ..RendererOptions::default()
            },
        );
        let target = OffscreenTarget::new(&gpu, WIDTH, HEIGHT, driver.primary_samples());
        let mut stage = Self {
            gpu,
            driver,
            target,
            step: 0,
            seconds: 0.0,
            held: false,
        };
        let looking = composition_of(camera([0.0, 1.7, 0.0], 0.0, 5.0));
        stage.call(vec![
            SceneChange::ViewComposition(looking),
            SceneChange::Frame(RenderFrameDiff {
                ops: [scene(), added].concat(),
            }),
        ]);
        stage.driver.settle_prepared();
        stage
    }

    fn call(&mut self, changes: Vec<SceneChange>) {
        self.step += 1;
        let state = SceneState {
            elapsed_seconds: self.seconds,
            world_revision: self.step,
            step: self.step,
            held: self.held,
            lead: None,
            preparation_batch: 0,
            update: 0,
        };
        self.driver.apply(
            SceneCall {
                changes,
                entities: Default::default(),
                state,
            },
            NoResources,
        );
    }

    fn change(&mut self, ops: Vec<RenderDiff>) {
        self.call(vec![SceneChange::Frame(RenderFrameDiff { ops })]);
    }

    /// The output draws a frame.
    fn output(&self) -> Vec<u8> {
        self.driver.draw(|renderer, now| {
            renderer.render_view_composition(&self.target, now);
        });
        self.target.read_rgba(&self.gpu)
    }

    /// The output's frames until nothing they are drawn from changes: the
    /// filters forget a scene over some fifty, and a volume bakes on a
    /// thread once the scene has kept still.
    fn settled(&self) -> Vec<u8> {
        let started = Instant::now();
        let mut still = 0;
        while still < 60 {
            self.output();
            let pending = (self.driver)
                .draw(|renderer, _| renderer.indirect_light_readout().pending)
                .0;
            still = if pending { 0 } else { still + 1 };
            assert!(started.elapsed() < Duration::from_secs(60), "it settles");
        }
        self.output()
    }

    /// The frames an output that draws only what changed draws until it rests,
    /// and the last of them.
    fn streamed(&self) -> (u32, Vec<u8>) {
        let started = Instant::now();
        let (mut frames, mut last) = (0, Vec::new());
        while (self.driver)
            .wait_for_change(Duration::from_millis(600), |shown| shown.then_some(()))
            .is_some()
        {
            last = self.output();
            frames += 1;
            assert!(started.elapsed() < Duration::from_secs(60), "it rests");
        }
        (frames, last)
    }

    fn capture(&self) -> Vec<u8> {
        self.driver
            .capture(Some((WIDTH, HEIGHT)), false)
            .unwrap()
            .rgba
    }
}

/// Captures after `change` that no output frame drew, of a scene watched
/// until then and of one never watched, against the output frames of one
/// watched all along.
fn captures_alone_show_what_frames_settle_to(
    settings: RendererSettingsDescriptor,
    added: &[RenderDiff],
    change: &[RenderDiff],
) {
    let mut watched = Stage::new(settings, added.to_vec());
    let before = watched.settled();
    watched.seconds = 30.0;
    watched.change(change.to_vec());
    let expected = watched.settled();
    assert!(
        mean_difference(&before, &expected) > 10.0,
        "the change shows"
    );
    for seen in [true, false] {
        let mut alone = Stage::new(settings, added.to_vec());
        if seen {
            alone.settled();
        }
        alone.seconds = 30.0;
        alone.change(change.to_vec());
        // As an output does that nobody watches.
        alone.driver.advance_undrawn();
        for capture in 1..=2 {
            let off = mean_difference(&expected, &alone.capture());
            // A filter over frames smooths a little that one picture cannot.
            assert!(
                off < 0.2,
                "seen before {seen}: capture {capture} is {off:.2} levels off"
            );
        }
    }
}

#[test]
fn a_capture_nobody_watched_is_lit_by_the_sky_it_shows() {
    let plain = RendererSettingsDescriptor::DEFAULT;
    for added in [vec![sky_light()], vec![sky_light(), volume()]] {
        captures_alone_show_what_frames_settle_to(plain, &added, &[sky(RED)]);
        captures_alone_show_what_frames_settle_to(plain, &added, &[no_clouds(), sky(RED)]);
    }
}

/// The first light is built of the background, before the clouds are captured,
/// and the volume's first bake may take it.
#[test]
fn a_volume_baked_before_the_clouds_were_captured_follows_them() {
    let plain = RendererSettingsDescriptor::DEFAULT;
    let added = vec![sky_light(), volume()];
    let begun = Stage::new(plain, added.clone()).settled();
    let mut changed = Stage::new(plain, [added, vec![sky(RED)]].concat());
    changed.settled();
    changed.change(vec![sky(BLUE)]);
    let off = mean_difference(&changed.settled(), &begun);
    assert!(off < 0.2, "{off:.2} levels off");
}

/// On a software adapter, which refuses both filters, the same holds of the
/// plain clouds and fog.
#[test]
fn a_capture_nobody_watched_keeps_no_fog_or_cloud_of_the_scene_before() {
    let fog = environment(EnvironmentOp::SetVolumetricFog {
        fog: VolumetricFogDescriptor {
            density: 0.02,
            albedo: [0.9; 3],
            anisotropy: 0.6,
            base_height: 0.0,
            falloff_height: 0.0,
            distance: 60.0,
            ambient: 1.0,
        },
    });
    captures_alone_show_what_frames_settle_to(
        RendererSettingsDescriptor {
            volumetric_fog: VolumetricFogQuality::High,
            volumetric_clouds: VolumetricCloudsQuality::High,
            ..RendererSettingsDescriptor::DEFAULT
        },
        &[fog],
        &[
            RenderDiff::UpdateLight {
                handle: SUN,
                light: sun(0.2),
            },
            sky(RED),
        ],
    );
}

#[test]
fn a_capture_nobody_watched_is_exposed_for_what_it_shows() {
    let exposure = environment(EnvironmentOp::SetAutoExposure {
        auto_exposure: Some(AutoExposureDescriptor {
            speed: 1.5,
            min_exposure: 0.1,
            max_exposure: 8.0,
            target_luminance: AutoExposureDescriptor::MIDDLE_GREY,
        }),
    });
    captures_alone_show_what_frames_settle_to(
        RendererSettingsDescriptor::DEFAULT,
        &[exposure],
        &[
            RenderDiff::UpdateLight {
                handle: SUN,
                light: sun(8.0),
            },
            sky([0.9, 0.9, 0.9, 1.0]),
        ],
    );
}

/// The output draws the frame after a change, then another tool captures.
/// Held, the capture shows the light the change settles to. As time runs, it
/// shows what the output's frame did, whose light is still on its way, and
/// takes that no further.
#[test]
fn a_capture_beside_a_watched_output_settles_only_a_held_scene() {
    let settled = {
        let mut stage = Stage::new(RendererSettingsDescriptor::DEFAULT, vec![sky_light()]);
        stage.settled();
        stage.change(vec![sky(RED)]);
        stage.settled()
    };
    for held in [true, false] {
        let mut stage = Stage::new(RendererSettingsDescriptor::DEFAULT, vec![sky_light()]);
        stage.settled();
        stage.held = held;
        stage.change(vec![sky(RED)]);
        let output = stage.output();
        assert!(
            mean_difference(&settled, &output) > 5.0,
            "spread over frames"
        );
        let captured = stage.capture();
        let expected = if held { &settled } else { &output };
        assert!(
            &captured == expected,
            "held {held}: {:.2} levels off",
            mean_difference(expected, &captured)
        );
    }
}

/// The output that draws only what changed, as the stream does, of a held
/// scene: its last frame after `change` is the one it settles to, and then it
/// draws no more.
fn a_watched_output_settles_to_a_held_change(
    settings: RendererSettingsDescriptor,
    added: &[RenderDiff],
    change: &[RenderDiff],
) {
    a_watched_output_settles_to_the_last_held_change(settings, added, &[change]);
}

/// The same of the last of `changes`, one frame drawn after each before it.
fn a_watched_output_settles_to_the_last_held_change(
    settings: RendererSettingsDescriptor,
    added: &[RenderDiff],
    changes: &[&[RenderDiff]],
) {
    let mut stage = Stage::new(settings, added.to_vec());
    stage.held = true;
    stage.settled();
    for (index, change) in changes.iter().enumerate() {
        if index > 0 {
            stage.output();
        }
        stage.change(change.to_vec());
    }
    let (frames, last) = stage.streamed();
    let off = mean_difference(&stage.settled(), &last);
    assert!(off < 0.3, "{off:.2} levels off after {frames} frames");
}

#[test]
fn a_watched_output_settles_to_what_a_held_change_leaves() {
    let plain = RendererSettingsDescriptor::DEFAULT;
    a_watched_output_settles_to_a_held_change(plain, &[], &[sky(RED)]);
    a_watched_output_settles_to_a_held_change(plain, &[sky_light()], &[sky(RED)]);
    a_watched_output_settles_to_a_held_change(plain, &[sky_light(), volume()], &[sky(RED)]);
    // The light goes from the captured sky back to the plain one.
    let clear = [no_clouds(), sky(RED)];
    a_watched_output_settles_to_a_held_change(plain, &[sky_light()], &clear);
    let marched = RendererSettingsDescriptor {
        volumetric_clouds: VolumetricCloudsQuality::High,
        ..plain
    };
    a_watched_output_settles_to_a_held_change(marched, &[sky_light()], &[sky(RED)]);
    let temporal = RendererSettingsDescriptor {
        antialiasing: Antialiasing::Temporal,
        ..plain
    };
    a_watched_output_settles_to_a_held_change(temporal, &[sky_light()], &[sky(RED)]);
}

/// What moved up to where time was held is out of the volume's light until it
/// has stood for a while: the output goes on until it is in it again, and a
/// capture has it so from the first.
#[test]
fn what_moved_is_in_the_light_before_a_held_output_rests() {
    let mut stage = Stage::new(RendererSettingsDescriptor::DEFAULT, vec![volume()]);
    stage.settled();
    let light = |stage: &Stage| {
        (stage.driver)
            .draw(|renderer, _| renderer.indirect_light_readout())
            .0
    };
    let walls = |stage: &mut Stage| {
        for x in [0.2, 0.4, 0.6] {
            stage.change(vec![RenderDiff::Update {
                handle: RenderHandle::new(2),
                transform: Some(transform([x, 0.0, 0.0], 0.0, [1.0; 3])),
                material: None,
                visible: None,
                metadata: None,
            }]);
            stage.output();
        }
        assert_eq!(light(stage).moving, 1);
    };
    walls(&mut stage);
    stage.held = true;
    stage.change(Vec::new());
    let (_, rested) = stage.streamed();
    let readout = light(&stage);
    assert_eq!((readout.moving, readout.pending), (0, false), "{readout:?}");

    let mut alone = Stage::new(RendererSettingsDescriptor::DEFAULT, vec![volume()]);
    alone.settled();
    walls(&mut alone);
    alone.held = true;
    alone.change(Vec::new());
    let captured = alone.capture();
    assert!(mean_difference(&rested, &captured) < 0.2);
    assert_eq!(light(&alone).moving, 0);
}

/// A light that changes too little to bake at once is baked once it has kept
/// still for ten seconds, by the output that rested meanwhile too.
#[test]
fn a_watched_output_shows_what_a_held_light_drifted_to() {
    let settings = RendererSettingsDescriptor::DEFAULT;
    let drift = RenderDiff::UpdateLight {
        handle: SUN,
        light: sun(1.04),
    };
    let added = [sky_light(), volume()];
    let mut stage = Stage::new(settings, added.to_vec());
    stage.held = true;
    stage.settled();
    let bakes = |stage: &Stage| {
        (stage.driver)
            .draw(|renderer, _| renderer.indirect_light_readout().bakes)
            .0
    };
    let before = bakes(&stage);
    stage.change(vec![drift]);
    stage.streamed();
    assert_eq!(bakes(&stage), before, "it rests before the bake");
    std::thread::sleep(Duration::from_secs(10));
    stage.streamed();
    assert_eq!(bakes(&stage), before + 1);
}

const LONG_SHADOWS: RendererSettingsDescriptor = RendererSettingsDescriptor {
    shadows: true,
    heightfield_shadows: true,
    ..RendererSettingsDescriptor::DEFAULT
};

/// Hills in place of the scene's ground and wall, and a sun behind a ridge
/// across the way ahead whose shadow ends behind the camera.
fn hills() -> Vec<RenderDiff> {
    let ridge = |_: f64, z: f64| (65.0 * (-((z + 600.0) / 60.0).powi(2)).exp()) as f32;
    let mut terrain = Terrain::rings(ridge, 32, &[(2.0, 200.0), (8.0, 1500.0)]);
    let mut ops = vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(1),
        },
        RenderDiff::Destroy {
            handle: RenderHandle::new(2),
        },
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.8, 0.8, 0.8, 1.0], None),
        },
        low_sun(0.1),
    ];
    ops.extend(terrain.settle([0.0, 0.0]));
    ops
}

/// The sun ahead, whose rays rise `rise` over a unit's way.
fn low_sun(rise: f32) -> RenderDiff {
    RenderDiff::UpdateLight {
        handle: SUN,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 20.0,
            enabled: true,
            direction: [0.0, -rise, 1.0],
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    }
}

/// A sun that turns a little has the ground's long shadows drawn again a map
/// a frame. Here the shadow's end comes out ahead of the camera.
#[test]
fn long_shadows_settle_to_a_sun_that_turned() {
    captures_alone_show_what_frames_settle_to(LONG_SHADOWS, &hills(), &[low_sun(0.115)]);
    a_watched_output_settles_to_a_held_change(LONG_SHADOWS, &hills(), &[low_sun(0.115)]);
}

/// A change that comes while the maps are drawn again is not lost when they
/// are done: here the sun turns on.
#[test]
fn long_shadows_settle_to_a_sun_that_turned_on_as_they_were_drawn() {
    a_watched_output_settles_to_the_last_held_change(
        LONG_SHADOWS,
        &hills(),
        &[&[low_sun(0.101)], &[low_sun(0.115)]],
    );
}

/// The same of a crest that melts into the coarser ring as the focus goes.
#[test]
fn long_shadows_settle_to_a_crest_that_melted_on_as_they_were_drawn() {
    let crest = |_: f64, z: f64| (65.0 * (1.0 - ((z + 592.0) / 8.0).abs()).max(0.0)) as f32;
    let mut terrain = Terrain::rings(crest, 32, &[(2.0, 200.0), (8.0, 1000.0), (32.0, 4000.0)]);
    let mut scene = hills();
    // All but its ground.
    scene.truncate(4);
    scene.extend(terrain.settle([0.0, -50.0]));
    let melted = terrain.settle([0.0, -40.0]);
    let further = terrain.settle([0.0, -20.0]);
    a_watched_output_settles_to_the_last_held_change(LONG_SHADOWS, &scene, &[&melted, &further]);
}

/// A sun held to the world by squares, turned a little, has one drawn anew a
/// frame. A held output goes on until it has them all, and a capture that
/// nobody watched has them at once. A second wall stands past the first
/// square, which is drawn first.
#[test]
fn a_still_has_every_square_of_a_sun_that_turned() {
    let settings = RendererSettingsDescriptor {
        shadows: true,
        steady_sun_shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let stands = |across: f32| {
        let mut light = sun(2.0);
        if let LightDescriptor::Directional {
            direction,
            shadow_intent,
            ..
        } = &mut light
        {
            direction[0] = across;
            *shadow_intent = LightShadowIntent::Requested;
        }
        RenderDiff::UpdateLight { handle: SUN, light }
    };
    let far = || {
        instance(
            3,
            None,
            "mesh/wall",
            transform([23.0, 0.0, -20.0], 0.0, [1.0; 3]),
        )
    };
    let expected = Stage::new(settings, vec![far(), stands(0.06)]).settled();
    let mut watched = Stage::new(settings, vec![far(), stands(0.0)]);
    watched.held = true;
    watched.settled();
    watched.change(vec![stands(0.06)]);
    assert!(watched.output() != expected, "spread over frames");
    let (frames, last) = watched.streamed();
    assert!(last == expected, "{frames} frames more");
    let mut alone = Stage::new(settings, vec![far(), stands(0.0)]);
    alone.settled();
    alone.change(vec![stands(0.06)]);
    alone.driver.advance_undrawn();
    assert!(alone.capture() == expected, "a still has them all");
}

/// A lamp past the shadow budget takes a wall that moved into its small shadow
/// once the wall rests: a held output goes on until then, and a capture that
/// nobody watched has it at once.
#[test]
fn a_still_has_what_moved_in_a_small_shadow() {
    let settings = RendererSettingsDescriptor {
        shadows: true,
        shadow_budget: Some(1),
        ..RendererSettingsDescriptor::DEFAULT
    };
    let lamp = RenderDiff::CreateLight {
        handle: RenderHandle::new(11),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0, 0.8, 0.6],
            intensity: 80.0,
            enabled: true,
            position: [0.0, 2.0, -9.0],
            range: Some(20.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    };
    let aside = RenderDiff::Update {
        handle: RenderHandle::new(2),
        transform: Some(transform([5.0, 0.0, 0.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    };
    let moved = vec![lamp.clone(), aside.clone()];
    let expected = Stage::new(settings, moved).settled();
    let mut watched = Stage::new(settings, vec![lamp.clone()]);
    watched.held = true;
    watched.settled();
    watched.change(vec![aside.clone()]);
    assert!(watched.output() != expected, "it has yet to rest");
    let (frames, last) = watched.streamed();
    assert!(last == expected, "{frames} frames more");
    let mut alone = Stage::new(settings, vec![lamp]);
    alone.settled();
    alone.change(vec![aside]);
    alone.driver.advance_undrawn();
    assert!(alone.capture() == expected, "a still has it");
}
