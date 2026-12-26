//! Particles that meet what the scene draws (`particles.wgsl` "What the scene
//! draws"): in view by the view's own depth, out of it by the sun's shadow
//! maps, and through the floor where neither sees it. Light ones float on its water
//! and heavy ones go under.

mod support;

use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_presentation::{
    ParticleAnchor, ParticleCollisionDescriptor, ParticleCollisionLimitBehavior, ParticleColorKey,
    ParticleEmitterDescriptor, ParticleEmitterHandle, ParticleMotion, ParticleProjectionOp,
    ParticleScalarKey, ParticleVisual, PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_wgpu::{
    NoResources, OffscreenTarget, RendererOptions, SceneCall, SceneChange, SceneDriver, SceneState,
};
use support::*;
use svc_ocean::{Sea, SeaConditions, SeaState};

const NO_ENTITIES: &dyn Fn(u64) -> Option<[f32; 3]> = &|_| None;

/// A floor at y = 0, a crate a metre high on it at z = -6, and a sun.
fn yard(shadows: bool, samples: u32) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, 640, 360, samples);
    let mut ops = coloured_mesh("floor", floor(60.0), [0.5, 0.5, 0.5, 1.0]);
    ops.push(instance(
        1,
        None,
        "mesh/floor",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    ops.extend(coloured_mesh("crate", cube(), [0.5, 0.4, 0.3, 1.0]));
    ops.push(instance(
        2,
        None,
        "mesh/crate",
        transform([0.0, 0.5, -6.0], 0.0, [2.0, 1.0, 2.0]),
    ));
    ops.push(directional([-0.4, -1.0, -0.3], true));
    harness.apply(ops);
    harness
}

/// Leaves let go over `at`, a second and a half later: where each is.
fn dropped(harness: &mut Harness, at: [f32; 3]) -> Vec<[f32; 3]> {
    let_go(harness, at, 1.0);
    later(harness, 0.0, 1.5)
}

/// A hundred leaves, that the air holds back by `drag`.
fn leaves(anchor: ParticleAnchor, drag: f32) -> ParticleEmitterDescriptor {
    ParticleEmitterDescriptor {
        anchor,
        visual: ParticleVisual::Cube,
        size_mode: Default::default(),
        blend: Default::default(),
        softness_metres: 0.0,
        lit: false,
        rate_per_second: 0.0,
        burst_count: 100,
        lifetime_seconds: [20.0, 20.0],
        velocity_min: [-0.2, -1.0, -0.2],
        velocity_max: [0.2, 0.0, 0.2],
        acceleration: [0.0, -9.8, 0.0],
        size_curve: vec![ParticleScalarKey {
            age: 0.0,
            value: 0.02,
        }],
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: [1.0; 4],
        }],
        flipbook_frames_per_second: 0.0,
        seed: 3,
        max_particles: 100,
        visible: true,
        collision: Some(ParticleCollisionDescriptor {
            radius: 0.01,
            restitution: 0.2,
            friction: 0.5,
            maximum_impacts: 8,
            sleep_speed: 0.3,
            limit_behavior: ParticleCollisionLimitBehavior::Sleep,
            volumes: Vec::new(),
            world: true,
        }),
        motion: ParticleMotion {
            spawn_half_extents: [0.4, 0.2, 0.4],
            drag,
            ..Default::default()
        },
        backdrop: false,
    }
}

fn emit(descriptor: ParticleEmitterDescriptor) -> ParticleProjectionOp {
    ParticleProjectionOp::Emit {
        signal_id: "leaves".to_owned(),
        descriptor,
    }
}

fn presentation(ops: Vec<ParticleProjectionOp>) -> PresentationFrameDiff {
    let meta = PresentationOpMeta::new(0);
    let ops = ops.into_iter();
    PresentationFrameDiff::from_ops(
        ops.map(|op| PresentationOp::Particle { meta, op })
            .collect(),
    )
}

/// A hundred let go over `at`, that the air holds back by `drag`.
fn let_go(harness: &mut Harness, at: [f32; 3], drag: f32) {
    harness.render(&eye());
    let anchor = ParticleAnchor::World { position: at };
    let frame = presentation(vec![emit(leaves(anchor, drag))]);
    let issues = (harness.renderer).apply_presentation(&frame, &harness.resources, NO_ENTITIES);
    assert!(issues.is_empty(), "{issues:?}");
}

fn eye() -> RendererCompositionCamera {
    named_camera("eye", [0.0, 1.6, 0.0], 0.0, -10.0)
}

/// Where each is `seconds` after `from`.
fn later(harness: &mut Harness, from: f64, seconds: f64) -> Vec<[f32; 3]> {
    later_by(harness, &eye(), from, seconds)
}

fn later_by(
    harness: &mut Harness,
    camera: &RendererCompositionCamera,
    from: f64,
    seconds: f64,
) -> Vec<[f32; 3]> {
    for frame in 1..=(seconds * 60.0) as u32 {
        harness.at(from + f64::from(frame) / 60.0);
        harness.renderer.advance_effects(1.0 / 60.0, NO_ENTITIES);
        harness.render(camera);
    }
    places(harness)
}

fn places(harness: &mut Harness) -> Vec<[f32; 3]> {
    // As `Particle` in `particles.wgsl`: 20 words, the place first.
    let living = harness.renderer.read_living_particles();
    (living.particles.as_chunks::<20>().0.iter())
        .map(|words| [words[0], words[1], words[2]].map(f32::from_bits))
        .collect()
}

fn lie_at(places: &[[f32; 3]], height: f32) {
    assert_eq!(places.len(), 100);
    let off = (places.iter()).filter(|at| (at[1] - height).abs() > 0.05);
    let off: Vec<_> = off.collect();
    // A few slip by where the view sees a surface edge-on.
    assert!(off.len() <= 5, "{} are not at {height}: {off:?}", off.len());
}

#[test]
fn particles_land_on_what_the_view_shows() {
    for samples in [1, 4] {
        let mut harness = yard(false, samples);
        lie_at(&dropped(&mut harness, [2.5, 2.0, -5.0]), 0.0);
        let mut harness = yard(false, samples);
        lie_at(&dropped(&mut harness, [0.0, 2.0, -6.0]), 1.0);
    }
}

#[test]
fn particles_land_behind_the_eye_where_the_sun_sees() {
    let mut harness = yard(true, 1);
    lie_at(&dropped(&mut harness, [0.5, 2.0, 3.0]), 0.0);
    // Nothing sees that floor without the maps.
    let mut harness = yard(false, 1);
    assert!(dropped(&mut harness, [0.5, 2.0, 3.0])
        .iter()
        .all(|at| at[1] < -1.0));
}

#[test]
fn light_ones_float_on_a_pond_and_heavy_ones_go_under() {
    let pond = || {
        let mut harness = yard(false, 1);
        let mut water = material("material/pond", [0.2, 0.5, 0.6, 0.35], None);
        water.alpha_mode = MaterialAlphaModeDescriptor::Blend;
        water.water = Some(MaterialWaterDescriptor {
            shallow_color: [0.18, 0.55, 0.5],
            deep_color: [0.01, 0.08, 0.2],
            depth_scale: 1.8,
            shoreline_width: 0.01,
            foam_threshold: 1.0,
            foam_scroll: [0.0; 2],
            normal_scroll_a: [0.0; 2],
            normal_scroll_b: [0.0; 2],
            wave_scale: 200.0,
            foam_texture: None,
            ripple_texture: None,
            ripple_scale: 1.0,
            absorption_color: [1.0; 3],
            absorption_distance: 0.0,
            refraction: 0.0,
        });
        harness.apply(vec![
            RenderDiff::DefineMaterial { material: water },
            static_mesh("mesh/pond", floor(2.0), "material/pond"),
            instance(
                3,
                None,
                "mesh/pond",
                transform([4.0, 0.5, -6.0], 0.0, [1.0; 3]),
            ),
        ]);
        harness
    };
    let mut harness = pond();
    // At 3.3 m/s, as a leaf or a twig falls.
    let_go(&mut harness, [4.0, 2.0, -6.0], 3.0);
    lie_at(&later(&mut harness, 0.0, 3.0), 0.51);
    // Nothing of the pond is beside it.
    let mut harness = pond();
    let_go(&mut harness, [-3.0, 2.0, -6.0], 3.0);
    lie_at(&later(&mut harness, 0.0, 3.0), 0.0);
    let mut harness = pond();
    let_go(&mut harness, [4.0, 2.0, -6.0], 0.2);
    let left = later(&mut harness, 0.0, 1.5);
    assert!(left.is_empty(), "{} lie on the water", left.len());
}

#[test]
fn light_ones_ride_the_sea() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetOcean {
        ocean: Some(OceanDescriptor {
            sea: SeaState::new(
                Sea {
                    seed: 11,
                    depth: 40.0,
                },
                SeaConditions::sheltered_bay(),
            ),
            coming: Vec::new(),
            epoch: 0.0,
            anchor: [0.0, -0.5, 0.0],
            look: OceanLook::default(),
        }),
    })]);
    let_go(&mut harness, [0.0, 1.0, -6.0], 3.0);
    let first = later(&mut harness, 0.0, 3.0);
    let next = later(&mut harness, 3.0, 1.0);
    let low = |places: &[[f32; 3]]| places.iter().map(|at| at[1]).fold(f32::MAX, f32::min);
    assert_eq!((first.len(), next.len()), (100, 100));
    assert!(low(&first) > -1.5 && low(&next) > -1.5, "{next:?}");
    let moved = first.iter().zip(&next);
    let moved = moved.filter(|(a, b)| (a[1] - b[1]).abs() > 0.004).count();
    assert!(moved > 50, "{moved} rose or fell with the waves");
}

/// The world's origin moves under leaves in the air: the picture is as if it
/// had not, and they land on the yard where it now is.
#[test]
fn a_moved_origin_takes_the_living_along() {
    let offset = [64.0, 8.0, -128.0];
    let moved = |at: [f32; 3]| std::array::from_fn(|axis| at[axis] + offset[axis]);
    let fall = |at: [f32; 3], moves: bool| {
        let mut harness = yard(true, 1);
        let_go(&mut harness, at, 3.0);
        let before = later(&mut harness, 0.0, 0.25);
        let mut camera = eye();
        if moves {
            let stand = |node, at, size| RenderDiff::Update {
                handle: RenderHandle::new(node),
                transform: Some(transform(moved(at), 0.0, size)),
                material: None,
                visible: None,
                metadata: None,
            };
            harness.apply(vec![
                stand(1, [0.0; 3], [1.0; 3]),
                stand(2, [0.0, 0.5, -6.0], [2.0, 1.0, 2.0]),
            ]);
            camera = named_camera("eye", moved([0.0, 1.6, 0.0]).map(f64::from), 0.0, -10.0);
            let shift = presentation(vec![ParticleProjectionOp::Shift { offset }]);
            (harness.renderer).apply_presentation(&shift, &harness.resources, NO_ENTITIES);
        }
        let (_, picture) = harness.render(&camera);
        let at_once = places(&mut harness);
        let after = later_by(&mut harness, &camera, 0.25, 3.0);
        (before, picture, at_once, after)
    };
    let near = |a: &[[f32; 3]], b: &[[f32; 3]]| {
        for (a, b) in a.iter().zip(b) {
            let off = [0, 1, 2].map(|axis| (a[axis] + offset[axis] - b[axis]).abs());
            assert!(off.iter().all(|off| *off < 1e-3), "{a:?} came to {b:?}");
        }
    };
    // In view, and behind the eye, where the sun's map sees.
    for at in [[2.5, 2.0, -5.0], [0.5, 2.0, 3.0]] {
        let (stood, moves) = (fall(at, false), fall(at, true));
        assert_eq!(stood.0, moves.0);
        near(&stood.2, &moves.2);
        // The half the leaves are in: the crate's shadow, in the other, lies
        // a part of a texel off.
        let differ = (stood.1.iter().zip(&moves.1).enumerate())
            .filter(|(byte, (a, b))| byte / 4 % 640 >= 320 && a.abs_diff(**b) > 8)
            .count();
        assert!(differ < 20, "{differ} bytes differ");
        lie_at(&stood.3, 0.0);
        lie_at(&moves.3, offset[1]);
    }
}

/// What one call emits at an entity is where the entity is after it, whether
/// the call moved the world's origin before that, after it, or twice; what it
/// emits at a place in the world before the move goes along.
#[test]
fn a_burst_at_an_entity_is_moved_once_by_the_call_that_moves_the_origin() {
    let shift = |by| ParticleProjectionOp::Shift {
        offset: [by, 0.0, 0.0],
    };
    let at_entity = || ParticleAnchor::EntityAttached {
        entity: 5,
        offset: [0.0; 3],
    };
    let at_world = || ParticleAnchor::World {
        position: [10.0, 0.0, 0.0],
    };
    let created = || ParticleProjectionOp::Create {
        handle: ParticleEmitterHandle::new(1),
        descriptor: leaves(at_entity(), 0.0),
    };
    let burst = |anchor| emit(leaves(anchor, 0.0));
    let calls = [
        vec![burst(at_entity()), burst(at_world()), shift(64.0)],
        vec![created(), burst(at_world()), shift(64.0)],
        vec![burst(at_world()), shift(64.0), burst(at_entity())],
        vec![
            burst(at_world()),
            shift(40.0),
            burst(at_entity()),
            shift(24.0),
        ],
    ];
    for ops in calls {
        for apart in [false, true] {
            let changes = if apart {
                ops.iter().map(|op| vec![op.clone()]).collect()
            } else {
                vec![ops.clone()]
            };
            let driver = SceneDriver::new(gpu(), RendererOptions::default());
            driver.apply(
                SceneCall {
                    changes: (changes.into_iter())
                        .map(|ops| SceneChange::Presentation(presentation(ops)))
                        .collect(),
                    entities: [(5, [74.0, 0.0, 0.0])].into(),
                    state: SceneState {
                        elapsed_seconds: 1.0 / 60.0,
                        world_revision: 1,
                        step: 1,
                        held: false,
                        lead: None,
                        preparation_batch: 0,
                        update: 0,
                    },
                },
                NoResources,
            );
            let living = driver.living_particles();
            let along = (living.particles.as_chunks::<20>().0.iter())
                .map(|words| f32::from_bits(words[0]))
                .collect::<Vec<_>>();
            assert_eq!(along.len(), 200);
            // They are born up to 0.4 to either side.
            let off = along.iter().filter(|x| (**x - 74.0).abs() > 0.45).count();
            assert_eq!(off, 0, "apart: {apart}, {ops:?}: {along:?}");
        }
    }
}
