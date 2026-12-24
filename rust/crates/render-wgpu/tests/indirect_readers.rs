//! What has no ray-traced indirect light of its own reads the indirect light
//! volume: a lit splat figure, a blended part, a particle and mist beside a panel that
//! glows take on its colour, and lose it when it goes out, with ray-traced
//! global illumination for the rest of the world and without.

mod support;

use render_model::*;
use render_presentation::*;
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions};
use support::splat_glb::{splat_glb, Gaussian};
use support::*;

const FIGURE: u64 = 1;
const PANE: u64 = 2;
const MIST: u32 = 1;
const PANEL: u64 = 3;

/// The middles of what stands before the eye, left to right.
const PLACES: [(&str, f32); 4] = [
    ("the figure", -1.7),
    ("the pane", -0.6),
    ("the particle", 0.5),
    ("the mist", 1.6),
];

fn panel(glow: f32) -> RenderDiff {
    RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            emission_color: [0.1, 1.0, 0.2],
            emission_intensity: glow,
            ..material("material/panel", [0.0, 0.0, 0.0, 1.0], None)
        },
    }
}

/// White things in a dark room without a light, 3 m before the eye, and a
/// panel behind it. Returns the particle's emitter.
fn scene(harness: &mut Harness) -> ParticleEmitterDescriptor {
    let disc = Gaussian {
        scale: [0.3, 0.3, 0.005],
        ..Gaussian::round([0.0; 3], 0.3, [230, 230, 230, 255])
    };
    let bytes = splat_glb(&[disc], [0.0; 3]);
    let asset = open_glb(&bytes);
    let identity = asset.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            identity.trim_start_matches("sha256:")
        ),
        bytes,
    );
    let (texture, dot) = harness.resources.define_texture(
        "texture/dot",
        1,
        1,
        &[230, 230, 230, 255],
        TextureFilter::Nearest,
    );
    let mut ops = vec![
        texture,
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        RenderDiff::CreateAnimatedMeshInstance {
            handle: RenderHandle::new(FIGURE),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                splat: SplatAppearance {
                    lighting: SplatLighting::Lit,
                    light_floor: 0.0,
                    ..SplatAppearance::default()
                },
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                inspection: AnimatedMeshInspection::default(),
                asset: asset.asset,
                transform: transform([PLACES[0].1, 0.0, -3.0], 0.0, [1.0; 3]),
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        },
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Blend,
                ..material("material/pane", [0.9, 0.9, 0.9, 0.8], None)
            },
        },
        static_mesh(
            "mesh/pane",
            box_mesh([-0.3, -0.3, -0.02], [0.3, 0.3, 0.02], |_| 0),
            "material/pane",
        ),
        instance(
            PANE,
            None,
            "mesh/pane",
            transform([PLACES[1].1, 0.0, -3.0], 0.0, [1.0; 3]),
        ),
        RenderDiff::Environment(EnvironmentOp::SetFogVolume {
            id: MIST,
            volume: FogVolumeDescriptor {
                shape: FogVolumeShape::Ellipsoid,
                center: [PLACES[3].1, 0.0, -3.0],
                half_extents: [0.5; 3],
                yaw_degrees: 0.0,
                density: 6.0,
                albedo: [0.9; 3],
                emission: [0.0; 3],
                edge: 0.2,
                noise_scale: 0.0,
                noise_strength: 0.0,
                noise_velocity: [0.0; 3],
            },
        }),
        RenderDiff::Environment(EnvironmentOp::SetVolumetricFog {
            fog: VolumetricFogDescriptor {
                density: 0.0,
                albedo: [0.9; 3],
                anisotropy: 0.3,
                base_height: 0.0,
                falloff_height: 0.0,
                distance: 12.0,
                ambient: 1.0,
            },
        }),
        panel(6.0),
        static_mesh(
            "mesh/panel",
            box_mesh([-2.5, -1.5, 1.0], [2.5, 1.5, 1.2], |_| 0),
            "material/panel",
        ),
        instance(
            PANEL,
            None,
            "mesh/panel",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
    ];
    ops.extend(coloured_mesh(
        "room",
        box_mesh([-4.0, -2.2, -5.0], [4.0, -2.0, 3.0], |_| 0),
        [0.3, 0.3, 0.3, 1.0],
    ));
    ops.push(instance(
        4,
        None,
        "mesh/room",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    harness.apply(ops);
    let puff = ParticleEmitterDescriptor {
        burst_count: 1,
        max_particles: 1,
        size_curve: vec![ParticleScalarKey {
            age: 0.0,
            value: 0.6,
        }],
        ..smoke(dot, [PLACES[2].1, 0.0, -3.0])
    };
    particles(
        harness,
        vec![ParticleProjectionOp::Create {
            handle: SMOKE,
            descriptor: puff.clone(),
        }],
    );
    puff
}

const SMOKE: ParticleEmitterHandle = ParticleEmitterHandle::new(1);

/// An emitter of still, grey billboards the scene lights.
fn smoke(texture: String, position: [f32; 3]) -> ParticleEmitterDescriptor {
    ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World { position },
        visual: ParticleVisual::Billboard {
            sprite: ParticleSpriteRef {
                asset: "texture/dot".to_owned(),
                identity: texture,
                frame_count: 1,
            },
        },
        size_mode: ParticleSizeMode::World,
        blend: ParticleBlendMode::Alpha,
        softness_metres: 0.0,
        lit: true,
        rate_per_second: 0.0,
        burst_count: 0,
        lifetime_seconds: [1000.0; 2],
        velocity_min: [0.0; 3],
        velocity_max: [0.0; 3],
        acceleration: [0.0; 3],
        size_curve: Vec::new(),
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: [1.0; 4],
        }],
        flipbook_frames_per_second: 0.0,
        seed: 5,
        max_particles: 64,
        visible: true,
        collision: None,
        backdrop: false,
        motion: Default::default(),
    }
}

fn particles(harness: &mut Harness, ops: Vec<ParticleProjectionOp>) {
    let ops = (0..).zip(ops).map(|(at, op)| PresentationOp::Particle {
        meta: PresentationOpMeta::new(at),
        op,
    });
    let frame = PresentationFrameDiff::from_ops(ops.collect());
    let issues = harness.apply_presentation(frame);
    assert!(issues.is_empty(), "{issues:?}");
    harness.renderer.advance_effects(0.01, NO_ENTITIES);
}

/// The green light at each of `PLACES`.
fn green(light: &[u8]) -> [f32; PLACES.len()] {
    let half = HEIGHT as f32 / 2.0;
    PLACES.map(|(_, x)| {
        let column = (WIDTH as f32 / 2.0 + half * x / 3.0 / 30f32.to_radians().tan()) as u32;
        mean(
            light,
            column - 4..column + 4,
            HEIGHT / 2 - 4..HEIGHT / 2 + 4,
        )[1]
    })
}

#[test]
fn a_figure_a_pane_a_particle_and_mist_take_a_panels_colour_and_lose_it_when_it_goes_out() {
    take_and_lose_a_panels_colour(gpu(), GlobalIllumination::Off);
    let (_turn, rays) = ray_gpu();
    if !rays.is_software() {
        take_and_lose_a_panels_colour(rays, GlobalIllumination::RayTraced);
    }
}

fn take_and_lose_a_panels_colour(gpu: Gpu, global_illumination: GlobalIllumination) {
    let options = RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            volumetric_fog: VolumetricFogQuality::High,
            antialiasing: Antialiasing::Temporal,
            render_scale: 1.0,
            global_illumination,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    let mut harness = Harness::on(gpu, options);
    harness.renderer.set_ray_gi_without_denoiser(true);
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
    let puff = scene(&mut harness);
    let eye = camera([0.0; 3], 0.0, 0.0);
    let look = |harness: &mut Harness| {
        // The fog gathers over some frames.
        (0..24)
            .map(|_| harness.render(&eye).1)
            .last()
            .expect("a frame")
    };
    let before = look(&mut harness);
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center: [0.0, 0.0, -1.0],
                extent: [3.5, 1.5, 3.5],
                spacing: 1.0,
                bounces: 2,
                ambient: IndirectAmbient::Sky,
                origin: [0; 3],
            }),
        },
    )]);
    let bake = |harness: &mut Harness| {
        harness.render(&eye);
        (harness.renderer.bake_indirect_light_now()).expect("a volume is requested");
    };
    bake(&mut harness);
    let lit = look(&mut harness);
    keep(&format!("indirect-readers-{global_illumination:?}"), &lit);
    harness.apply(vec![panel(0.0)]);
    bake(&mut harness);
    let out = look(&mut harness);
    // One the scene does not light draws its colour as it is.
    particles(
        &mut harness,
        vec![ParticleProjectionOp::Create {
            handle: SMOKE,
            descriptor: ParticleEmitterDescriptor {
                lit: false,
                ..puff.clone()
            },
        }],
    );
    let unlit = green(&look(&mut harness))[2];
    assert!(unlit > 200.0, "an unlit particle in the dark: {unlit}");
    let [before, shown, out] = [before, lit, out].map(|frame| green(&frame));
    for (at, (what, _)) in PLACES.into_iter().enumerate() {
        if what == "the mist" && harness.gpu.is_software() {
            continue;
        }
        assert!(
            before[at] < 2.0,
            "{global_illumination:?}: {what} is dark: {}",
            before[at]
        );
        assert!(
            shown[at] > 40.0,
            "{global_illumination:?}: {what} takes the glow: {}",
            shown[at]
        );
        assert!(
            out[at] < 2.0,
            "{global_illumination:?}: {what} loses it: {}",
            out[at]
        );
    }
}

const SPOT: u64 = 10;
/// The size of the walk's pictures.
const WALK: [u32; 2] = [1920, 1080];
/// Steps of the walk, a sixtieth of a second each, and the one its lamp goes
/// out at.
const STEPS: u32 = 240;
const OUT: u32 = 165;
/// How far off the figure and the smoke pass, how fast, and their heights.
const DEPTH: f32 = -4.0;
const SPEED: f32 = 1.4;
const START: f32 = 3.2;
const HEIGHTS: [f32; 2] = [-0.4, 0.9];

/// A lamp that lights the green wall and nothing else.
fn spot(intensity: f32) -> LightDescriptor {
    LightDescriptor::Spot {
        color: [1.0; 3],
        intensity,
        enabled: true,
        position: [-0.5, 2.4, DEPTH],
        direction: [-1.0, -0.5, 0.0],
        range: None,
        decay: 2.0,
        outer_angle_radians: 0.8,
        penumbra: 0.6,
        shadow_intent: LightShadowIntent::Disabled,
        shadow: Default::default(),
    }
}

/// A floor, a back wall and a green wall to the left, in a little blue
/// ambient light: a round figure and a puff of smoke stand at the right, past
/// the indirect light volume's edge.
fn walk(harness: &mut Harness) {
    let around = (0..14).map(|step| step as f32 / 14.0 * std::f32::consts::TAU);
    let body: Vec<Gaussian> = around
        .flat_map(|yaw| {
            (0..7).map(move |row| Gaussian {
                rotation: [0.0, (yaw * 0.5).sin(), 0.0, (yaw * 0.5).cos()],
                scale: [0.08, 0.1, 0.01],
                ..Gaussian::round(
                    [0.25 * yaw.sin(), row as f32 * 0.15 - 0.45, 0.25 * yaw.cos()],
                    0.1,
                    [230, 230, 230, 255],
                )
            })
        })
        .collect();
    let bytes = splat_glb(&body, [0.0; 3]);
    let asset = open_glb(&bytes);
    let identity = asset.identity.clone().expect("identity");
    let resource = identity.trim_start_matches("sha256:");
    harness
        .resources
        .insert(&format!("animated-mesh-resource/{resource}"), bytes);
    // A round, soft puff.
    let puff: Vec<u8> = (0..32 * 32)
        .flat_map(|at| {
            let [x, y] = [at % 32, at / 32].map(|v| (v as f32 - 15.5) / 16.0);
            let cover = (1.0 - (x * x + y * y)).clamp(0.0, 1.0);
            [230, 230, 230, (cover * 255.0) as u8]
        })
        .collect();
    let (texture, dot) =
        harness
            .resources
            .define_texture("texture/dot", 32, 32, &puff, TextureFilter::Linear);
    let mut ops = vec![
        texture,
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        RenderDiff::CreateAnimatedMeshInstance {
            handle: RenderHandle::new(FIGURE),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                splat: SplatAppearance {
                    lighting: SplatLighting::Lit,
                    light_floor: 0.0,
                    ..SplatAppearance::default()
                },
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                inspection: AnimatedMeshInspection::default(),
                asset: asset.asset,
                transform: transform([START, HEIGHTS[0], DEPTH], 0.0, [1.0; 3]),
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(SPOT),
            parent: None,
            light: spot(50.0),
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(SPOT + 1),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.3, 0.4, 1.0],
                intensity: 0.05,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center: [-2.0, 0.5, DEPTH],
                extent: [1.9, 1.5, 1.9],
                spacing: 0.25,
                bounces: 2,
                ambient: IndirectAmbient::Sky,
                origin: [0; 3],
            }),
        }),
    ];
    for (at, (name, low, high, color)) in (20..).zip([
        ("ground", [-9.0, -1.2, -8.0], [9.0, -1.0, 0.0], [0.3; 3]),
        ("back", [-9.0, -1.0, -6.2], [9.0, 5.0, -6.0], [0.3; 3]),
        (
            "green",
            [-3.2, -1.0, -6.0],
            [-3.0, 3.0, -1.0],
            [0.1, 0.8, 0.2],
        ),
    ]) {
        let [r, g, b] = color;
        ops.extend(coloured_mesh(
            name,
            box_mesh(low, high, |_| 0),
            [r, g, b, 1.0],
        ));
        ops.push(instance(
            at,
            None,
            &format!("mesh/{name}"),
            transform([0.0; 3], 0.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
    particles(
        harness,
        vec![ParticleProjectionOp::Create {
            handle: SMOKE,
            descriptor: ParticleEmitterDescriptor {
                burst_count: 40,
                size_curve: vec![ParticleScalarKey {
                    age: 0.0,
                    value: 0.8,
                }],
                velocity_min: [-SPEED, -0.12, -0.12],
                velocity_max: [-SPEED, 0.12, 0.12],
                color_curve: vec![ParticleColorKey {
                    age: 0.0,
                    color: [1.0, 1.0, 1.0, 0.3],
                }],
                softness_metres: 0.2,
                ..smoke(dot, [START, HEIGHTS[1], DEPTH])
            },
        }],
    );
}

/// A figure and smoke walk from the ambient light into the indirect light
/// volume beside a wall a lamp lights, and the lamp goes out while they walk.
/// Every frame is drawn at its time, the volume baking beside them as it does
/// in a game: their light comes over the volume's last cell on the way in, a
/// dozen frames at this pace, and goes without a flash.
#[test]
fn a_figure_and_smoke_that_move_take_the_light_of_where_they_are() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    for global_illumination in [GlobalIllumination::Off, GlobalIllumination::RayTraced] {
        let light = walk_past(gpu.clone(), global_illumination);
        for (what, at) in [("the figure", 0), ("the smoke", 1)] {
            let green: Vec<f32> = light.iter().map(|step| step[at][1]).collect();
            let case = format!("{global_illumination:?}, {what}");
            let (start, most) = (
                green[0],
                green[..OUT as usize]
                    .iter()
                    .fold(0.0, |a: f32, b| a.max(*b)),
            );
            assert!(
                most > 4.0 * start,
                "{case}: takes the wall's light: {start} to {most}"
            );
            let step =
                |range: std::ops::Range<usize>, sign: f32| {
                    (range.map(|at| (at, sign * (green[at] - green[at - 1]))))
                        .fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a })
                };
            // They walk on in the lamp's light until the volume is baked
            // without it, the longer the slower the machine bakes.
            let out = OUT as usize;
            let dark = (out..green.len()).find(|at| green[*at] < 0.1 * most);
            let Some(dark) = dark else {
                panic!("{case}: keeps the light: {:?} of {most}", green.last());
            };
            for (way, sign, walked) in [("up", 1.0, 1..dark), ("down", -1.0, 1..out)] {
                let (at, by) = step(walked, sign);
                assert!(
                    by < 0.12 * most,
                    "{case}: a step {way} of {by} of {most} at {at}"
                );
            }
            let (at, by) = step(dark + 1..green.len(), 1.0);
            assert!(
                by < 0.01 * most,
                "{case}: a flash of {by} of {most} at {at}"
            );
        }
    }
}

/// The linear light of the figure and of the smoke at every step of the walk,
/// and where it ends once the volume is baked.
fn walk_past(gpu: Gpu, global_illumination: GlobalIllumination) -> Vec<[[f32; 3]; 2]> {
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                antialiasing: Antialiasing::Temporal,
                render_scale: 1.0,
                global_illumination,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    harness.renderer.set_ray_gi_without_denoiser(true);
    let [width, height] = WALK;
    harness.target = OffscreenTarget::new(&harness.gpu, width, height, harness.renderer.samples());
    walk(&mut harness);
    let eye = camera([0.0; 3], 0.0, 0.0);
    // Draws until the volume is baked; the last frame.
    let settled = |harness: &mut Harness| {
        let started = std::time::Instant::now();
        loop {
            let (_, frame) = harness.render(&eye);
            if !harness.renderer.indirect_light_readout().pending
                || started.elapsed().as_secs() >= 30
            {
                return frame;
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    };
    let place = |step: u32| START - SPEED * step as f32 / 60.0;
    // The light of both in a frame that has them at `x`.
    let light_at = |frame: &[u8], x: f32| {
        HEIGHTS.map(|y| {
            let scale = height as f32 / 2.0 / -DEPTH / 30f32.to_radians().tan();
            let column = (width as f32 / 2.0 + scale * x) as i64;
            let row = (height as f32 / 2.0 - scale * y) as i64;
            let mut sum = [0.0; 3];
            for (dx, dy) in (-12..12).flat_map(|dx| (-12..12).map(move |dy| (dx, dy))) {
                let [r, g, b, _] = pixel(
                    frame,
                    width,
                    (column + dx).clamp(0, i64::from(width) - 1) as u32,
                    (row + dy) as u32,
                );
                for (sum, value) in sum.iter_mut().zip([r, g, b]) {
                    *sum += srgb_linear(value) / 576.0;
                }
            }
            sum
        })
    };
    settled(&mut harness);
    let started = std::time::Instant::now();
    let mut baked = None;
    let bakes = harness.renderer.indirect_light_readout().bakes;
    let mut light = (0..STEPS)
        .map(|step| {
            let seconds = step as f32 / 60.0;
            let due = std::time::Duration::from_secs_f32(seconds);
            std::thread::sleep(due.saturating_sub(started.elapsed()));
            let x = place(step);
            let mut ops = vec![RenderDiff::Update {
                handle: RenderHandle::new(FIGURE),
                transform: Some(transform([x, HEIGHTS[0], DEPTH], 0.0, [1.0; 3])),
                material: None,
                visible: None,
                metadata: None,
            }];
            if step == OUT {
                ops.push(RenderDiff::UpdateLight {
                    handle: RenderHandle::new(SPOT),
                    light: spot(0.0),
                });
            }
            harness.apply(ops);
            if step > 0 {
                harness.renderer.advance_effects(1.0 / 60.0, NO_ENTITIES);
            }
            let (_, frame) = harness.render(&eye);
            let readout = harness.renderer.indirect_light_readout();
            if step > OUT && baked.is_none() && readout.bakes > bakes && !readout.pending {
                baked = Some(step - OUT);
            }
            if step % 15 == 0 {
                keep_sized(
                    &format!("walk-{global_illumination:?}-{step:03}"),
                    width,
                    height,
                    &frame,
                );
            }
            light_at(&frame, x)
        })
        .collect::<Vec<_>>();
    let frame = settled(&mut harness);
    light.push(light_at(&frame, place(STEPS - 1)));
    println!(
        "{global_illumination:?}: the volume is baked {baked:?} steps after the lamp goes out"
    );
    println!("step, the figure's red, green, blue, the smoke's");
    for (step, [figure, smoke]) in light.iter().enumerate() {
        println!("walk {global_illumination:?} {step} {figure:?} {smoke:?}");
    }
    light
}
