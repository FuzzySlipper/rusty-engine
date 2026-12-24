//! The opaque world's direct light traced as rays
//! (`RendererSettingsDescriptor::ray_traced_direct_light`, `ray_direct.rs`)
//! against the offline reference's light rows, and, where more lights reach
//! a surface than a pixel traces, against each light traced alone. No shadow
//! map is drawn for an opaque scene meanwhile, and turning it off draws the
//! picture a renderer that never had it does.

mod support;

use render_model::*;
use render_presentation::*;
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions, SettingRefusal, ShadowReader};
use support::*;

const GROUND: u64 = 1;
const LIGHTS: u64 = 1000;
const GLOWING: u64 = 70;

fn settings(traced: bool) -> RendererSettingsDescriptor {
    RendererSettingsDescriptor {
        shadows: true,
        ray_traced_direct_light: traced,
        volumetric_fog: VolumetricFogQuality::High,
        screen_reflections: ScreenReflectionsQuality::Off,
        specular_antialiasing: false,
        antialiasing: Antialiasing::Off,
        ..RendererSettingsDescriptor::DEFAULT
    }
}

/// A harness on `gpu` that draws a single-sample picture with `settings`.
fn harness(gpu: &Gpu, settings: RendererSettingsDescriptor) -> Harness {
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            settings,
            ..RendererOptions::default()
        },
    );
    harness.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, harness.renderer.samples());
    harness
}

/// A matt ground and a glossy wall, with posts between them.
fn hall() -> Vec<RenderDiff> {
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/matt", [0.7, 0.7, 0.7, 1.0], None),
        },
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                roughness: 0.4,
                ..material("material/glossy", [0.6, 0.5, 0.4, 1.0], None)
            },
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-12.0, -0.2, -16.0], [12.0, 0.0, 4.0], |_| 0),
            "material/matt",
        ),
        static_mesh(
            "mesh/wall",
            box_mesh([-12.0, 0.0, -13.0], [12.0, 6.0, -12.0], |_| 0),
            "material/glossy",
        ),
        static_mesh(
            "mesh/post",
            box_mesh([-0.25, 0.0, -0.25], [0.25, 2.0, 0.25], |_| 0),
            "material/glossy",
        ),
        instance(
            GROUND,
            None,
            "mesh/ground",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
        instance(
            GROUND + 1,
            None,
            "mesh/wall",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
    ];
    for post in 0..5 {
        ops.push(instance(
            GROUND + 2 + post,
            None,
            "mesh/post",
            transform([post as f32 * 2.5 - 5.0, 0.0, -7.0], 20.0, [1.0; 3]),
        ));
    }
    ops
}

fn lamp(position: [f32; 3], color: [f32; 3], range: Option<f32>, casts: bool) -> LightDescriptor {
    LightDescriptor::Point {
        color,
        intensity: 6.0,
        enabled: true,
        position,
        range,
        decay: 2.0,
        shadow_intent: intent(casts),
        shadow: Default::default(),
    }
}

fn intent(casts: bool) -> LightShadowIntent {
    if casts {
        LightShadowIntent::Requested
    } else {
        LightShadowIntent::Disabled
    }
}

fn sun() -> LightDescriptor {
    LightDescriptor::Directional {
        color: [1.0, 0.9, 0.8],
        intensity: 1.0,
        enabled: true,
        direction: [0.6, -1.0, -0.4],
        range: None,
        shadow_intent: LightShadowIntent::Requested,
        shadow: Default::default(),
    }
}

fn lights(lights: &[LightDescriptor]) -> Vec<RenderDiff> {
    (LIGHTS..)
        .zip(lights)
        .map(|(handle, light)| RenderDiff::CreateLight {
            handle: RenderHandle::new(handle),
            parent: None,
            light: light.clone(),
        })
        .collect()
}

fn view() -> render_host_contracts::RendererCompositionCamera {
    camera([0.0, 3.0, 2.0], 0.0, -18.0)
}

/// The mean light of `frames` pictures of `scene`, once its rays trace.
fn traced_light(gpu: &Gpu, scene: Vec<RenderDiff>, frames: usize) -> Vec<[f32; 3]> {
    traced_light_of(gpu, scene, frames, true).0
}

/// The same with the lights binned to clusters or not, and how many clusters
/// more lights reach than they name.
fn traced_light_of(
    gpu: &Gpu,
    scene: Vec<RenderDiff>,
    frames: usize,
    clustered_lighting: bool,
) -> (Vec<[f32; 3]>, u32) {
    let antialiasing = if frames > 1 {
        Antialiasing::Temporal
    } else {
        Antialiasing::Off
    };
    let mut harness = harness(
        gpu,
        RendererSettingsDescriptor {
            antialiasing,
            clustered_lighting,
            ..settings(true)
        },
    );
    harness.apply(scene);
    // The first frame builds the ray scene, the next traces it.
    harness.render(&view());
    let mut sum = vec![[0.0f32; 3]; (WIDTH * HEIGHT) as usize];
    for _ in 0..frames {
        for (sum, light) in sum.iter_mut().zip(harness.world_light(&view())) {
            for channel in 0..3 {
                sum[channel] += light[channel] / frames as f32;
            }
        }
    }
    let clusters = harness.renderer.gpu_readout().light_clusters;
    (sum, clusters.overflowed_clusters)
}

/// The share of the picture's light by which `light` strays from `wanted`,
/// pixel by pixel, the brightest hundredth of the differences left out: a
/// shadow's edge falls a pixel to either side.
fn apart(light: &[[f32; 3]], wanted: &[[f32; 3]]) -> f64 {
    let luminance = |[r, g, b]: [f32; 3]| f64::from(0.2126 * r + 0.7152 * g + 0.0722 * b);
    let mut off: Vec<f64> = light
        .iter()
        .zip(wanted)
        .map(|(light, wanted)| (luminance(*light) - luminance(*wanted)).abs())
        .collect();
    off.sort_by(f64::total_cmp);
    let kept = off.len() * 99 / 100;
    off[..kept].iter().sum::<f64>() / wanted.iter().map(|light| luminance(*light)).sum::<f64>()
}

/// The largest difference between the means of 20×20 blocks of the two, as
/// a share of the block's light, or of the picture's mean where that is more.
fn blocks_apart(light: &[[f32; 3]], wanted: &[[f32; 3]]) -> f64 {
    const BLOCK: u32 = 20;
    let whole = wanted.iter().map(|light| f64::from(light[1])).sum::<f64>() / wanted.len() as f64;
    let mean = |light: &[[f32; 3]], left: u32, top: u32| {
        (top..top + BLOCK)
            .flat_map(|y| (left..left + BLOCK).map(move |x| (y * WIDTH + x) as usize))
            .map(|at| f64::from(light[at][1]))
            .sum::<f64>()
            / f64::from(BLOCK * BLOCK)
    };
    (0..HEIGHT / BLOCK)
        .flat_map(|y| (0..WIDTH / BLOCK).map(move |x| (x * BLOCK, y * BLOCK)))
        .map(|(x, y)| {
            let wanted = mean(wanted, x, y);
            (mean(light, x, y) - wanted).abs() / wanted.max(whole)
        })
        .fold(0.0, f64::max)
}

/// The sun, a lamp with a range and one without, and a spot, all casting,
/// and a lamp that casts nothing.
fn few() -> Vec<LightDescriptor> {
    vec![
        sun(),
        lamp([-3.0, 2.5, -4.5], [1.0, 0.6, 0.3], Some(12.0), true),
        lamp([4.0, 3.0, -9.0], [0.3, 0.5, 1.0], None, true),
        LightDescriptor::Spot {
            color: [0.4, 1.0, 0.4],
            intensity: 30.0,
            enabled: true,
            position: [0.0, 5.0, -3.0],
            direction: [0.0, -1.0, -0.8],
            range: Some(20.0),
            decay: 2.0,
            outer_angle_radians: 0.6,
            penumbra: 0.3,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
        lamp([1.0, 1.0, -3.0], [0.8, 0.2, 0.5], Some(6.0), false),
    ]
}

#[test]
fn rays_bring_every_lights_direct_light() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        let mut harness = harness(&gpu, settings(true));
        harness.apply(hall());
        assert_eq!(
            harness.renderer.settings_readout().ray_traced_direct_light,
            Some(SettingRefusal::SoftwareAdapter)
        );
        return;
    }
    a_few_lights_are_the_references(&gpu);
    far_steps_keep_their_light(&gpu);
    a_mixed_view_draws_the_maps_something_reads(&gpu);
    an_ambient_sky_is_drawn_for_what_looks_at_it(&gpu);
    many_lights_are_the_sum_of_each(&gpu);
    what_glows_lights_what_is_around_it(&gpu);
    what_stands_by_a_lamp_hides_it_from_outside_alone(&gpu);
    wires_thinner_than_a_pixel_are_lit(&gpu);
}

/// Wires against an empty sky, each thinner than a pixel, so that no pixel's
/// middle need meet one: with several samples a pixel they are as bright by
/// rays as by maps.
fn wires_thinner_than_a_pixel_are_lit(gpu: &Gpu) {
    let bright = |traced: bool| {
        let mut harness = harness(
            gpu,
            RendererSettingsDescriptor {
                antialiasing: Antialiasing::Msaa4,
                ..settings(traced)
            },
        );
        let mut scene = vec![
            RenderDiff::DefineMaterial {
                material: material("material/matt", [0.7, 0.7, 0.7, 1.0], None),
            },
            static_mesh(
                "mesh/wire",
                box_mesh([-6.0, -0.004, -0.004], [6.0, 0.004, 0.004], |_| 0),
                "material/matt",
            ),
        ];
        for wire in 0..8 {
            scene.push(instance(
                GROUND + wire,
                None,
                "mesh/wire",
                transform([0.0, 0.6 + 0.503 * wire as f32, -8.0], 0.0, [1.0; 3]),
            ));
        }
        scene.extend(lights(&[lamp([0.0, 3.0, 0.0], [1.0; 3], Some(30.0), true)]));
        harness.apply(scene);
        harness.render(&view());
        let light = harness.world_light(&view());
        light.iter().map(|light| f64::from(light[1])).sum::<f64>()
    };
    let (mapped, traced) = (bright(false), bright(true));
    println!("wires: {traced} by rays, {mapped} by maps");
    assert!(mapped > 0.0);
    assert!(
        (traced / mapped - 1.0).abs() < 0.05,
        "wires bring {traced} by rays, {mapped} by maps"
    );
}

/// Steps of voxel cells, whose edges cross the pixels of their faces.
fn steps(at: [f32; 3]) -> [RenderDiff; 3] {
    const DIMS: [u32; 3] = [12, 8, 12];
    [
        RenderDiff::DefineMaterial {
            material: material(VOLUME_MATERIAL, [0.6, 0.7, 0.5, 1.0], None),
        },
        volume("volume/steps", DIMS, |[x, y, z]| {
            y <= 7u32.saturating_sub(x.max(z) / 2)
        }),
        volume_instance(60, "volume/steps", at, None),
    ]
}

fn a_few_lights_are_the_references(gpu: &Gpu) {
    let scene = || {
        let mut scene = hall();
        scene.extend(steps([0.6, 0.0, -6.0]));
        scene.extend(lights(&few()));
        scene
    };
    let mut harness = harness(gpu, settings(true));
    harness.apply(scene());
    harness.render(&view());
    let (stats, traced) = harness.render(&view());
    let light = harness.world_light(&view());
    let report = harness.renderer.shadow_report();
    assert_eq!(
        harness.renderer.settings_readout().ray_traced_direct_light,
        None
    );
    keep("ray-direct-few", &traced);
    let reference = harness.rows_reference(&view()).expect("rays trace here");
    let near = |light: &[[f32; 3]], what: &str| {
        let (off, blocks) = (apart(light, &reference), blocks_apart(light, &reference));
        println!("few lights, {what}: {off:.4} by pixels, {blocks:.4} by blocks");
        assert!(off < 0.02, "{what}: {off} from the reference");
        assert!(
            blocks < 0.05,
            "{what}: a block is {blocks} from the reference"
        );
    };
    near(&light, "one sample");
    let mut multisampled = self::harness(
        gpu,
        RendererSettingsDescriptor {
            antialiasing: Antialiasing::Msaa4,
            ..settings(true)
        },
    );
    multisampled.apply(scene());
    multisampled.render(&view());
    near(&multisampled.world_light(&view()), "four samples");
    assert_eq!(stats.shadow_draws, 0, "no shadow map is read");
    assert_eq!(report.rendered_layers, 0);

    // Off again: the picture of a renderer that never traced.
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: settings(false),
        },
    )]);
    harness.render(&view());
    let (_, off) = harness.render(&view());
    let mut never = self::harness(gpu, settings(false));
    never.apply(scene());
    never.render(&view());
    let (_, never) = never.render(&view());
    keep("ray-direct-off", &off);
    assert_eq!(differing_pixels(&off, &never), 0, "ordinary light returns");
    assert!(differing_pixels(&off, &traced) > 0);
}

/// A wide flight of steps so far away that each of their faces is a pixel or
/// two high, where the depth beside a pixel is of another face. Nothing
/// shades their treads, so the sun reaches them as without shadows, by the
/// direct light's rays and by the sun's own.
fn far_steps_keep_their_light(gpu: &Gpu) {
    const DIMS: [u32; 3] = [96, 32, 32];
    let view = camera([0.0, 9.0, 2.0], 180.0, -14.0);
    let brought = |settings: RendererSettingsDescriptor| {
        let mut harness = harness(gpu, settings);
        harness.apply(vec![
            RenderDiff::DefineMaterial {
                material: material(VOLUME_MATERIAL, [0.6, 0.7, 0.5, 1.0], None),
            },
            volume("volume/steps", DIMS, |[_, y, z]| y <= z),
            volume_instance(60, "volume/steps", [-6.0, 0.0, 30.0], None),
        ]);
        harness.apply(lights(&[sun()]));
        harness.render(&view);
        harness.render(&view);
        let light = harness.world_light(&view);
        light.iter().map(|light| f64::from(light[1])).sum::<f64>()
    };
    for antialiasing in [Antialiasing::Off, Antialiasing::Msaa4] {
        let with = |shadows, sun, direct| {
            brought(RendererSettingsDescriptor {
                antialiasing,
                shadows,
                ray_traced_shadows: sun,
                ..settings(direct)
            })
        };
        let open = with(false, false, false);
        assert!(open > 0.0);
        for (what, traced) in [
            ("the sun's rays", with(true, true, false)),
            ("the direct light's", with(true, false, true)),
        ] {
            println!("far steps, {antialiasing:?}, {what}: {:.4}", traced / open);
            assert!(
                (traced / open - 1.0).abs() < 0.02,
                "{antialiasing:?}: {what} bring {traced} of {open}"
            );
        }
    }
}

fn glass() -> RenderDiff {
    let mut glass = material("material/glass", [0.6, 0.8, 0.9, 0.5], None);
    glass.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    RenderDiff::DefineMaterial { material: glass }
}

/// A pane of glass in the hall.
fn pane() -> Vec<RenderDiff> {
    vec![
        static_mesh(
            "mesh/pane",
            box_mesh([-0.5, 0.0, -0.05], [0.5, 1.0, 0.05], |_| 0),
            "material/glass",
        ),
        instance(
            60,
            None,
            "mesh/pane",
            transform([-3.0, 0.0, -5.5], 0.0, [1.0; 3]),
        ),
    ]
}

/// A bank of fog by the hall's far lamp.
fn fog_bank() -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetFogVolume {
        id: 1,
        volume: FogVolumeDescriptor {
            shape: FogVolumeShape::Box,
            center: [4.0, 1.0, -9.0],
            half_extents: [1.0, 1.0, 1.0],
            yaw_degrees: 0.0,
            density: 0.5,
            albedo: [0.8; 3],
            emission: [0.0; 3],
            edge: 0.3,
            noise_scale: 0.0,
            noise_strength: 0.0,
            noise_velocity: [0.0; 3],
        },
    })
}

/// A cloud of powder smoke in the hall.
fn powder() -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetPowderSmoke {
        smoke: Some(PowderSmokeDescriptor {
            clouds: std::sync::Arc::new(SmokeClouds(vec![SmokeCloud {
                at: [0.0, 1.0, -5.0],
                hides: 2.0,
                spread: [0.1, 0.1, 0.1, 0.0, 0.0, 0.0],
                ground: 0.0,
            }])),
            ..PowderSmokeDescriptor::default()
        }),
    })
}

/// A lit cube of a particle at `position`.
fn cinder(position: [f32; 3]) -> PresentationFrameDiff {
    let descriptor = ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World { position },
        visual: ParticleVisual::Cube,
        size_mode: ParticleSizeMode::World,
        blend: ParticleBlendMode::Alpha,
        softness_metres: 0.0,
        lit: true,
        rate_per_second: 0.0,
        burst_count: 1,
        lifetime_seconds: [1000.0; 2],
        velocity_min: [0.0; 3],
        velocity_max: [0.0; 3],
        acceleration: [0.0; 3],
        size_curve: vec![ParticleScalarKey {
            age: 0.0,
            value: 0.2,
        }],
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: [1.0; 4],
        }],
        flipbook_frames_per_second: 0.0,
        seed: 5,
        max_particles: 1,
        visible: true,
        collision: None,
        backdrop: false,
        motion: Default::default(),
    };
    PresentationFrameDiff::from_ops(vec![PresentationOp::Particle {
        meta: PresentationOpMeta::new(1),
        op: ParticleProjectionOp::Create {
            handle: ParticleEmitterHandle::new(1),
            descriptor,
        },
    }])
}

/// An ambient light's sky keeps its map for the surfaces that take ambient
/// light by it, for the weather, and for what else of the view draws with
/// maps where it falls; and for nothing where paths bring the indirect light
/// of a dry, opaque scene.
fn an_ambient_sky_is_drawn_for_what_looks_at_it(gpu: &Gpu) {
    let sky = LightDescriptor::Ambient {
        color: [0.6, 0.7, 0.9],
        intensity: 0.4,
        enabled: true,
        range: None,
        shadow_intent: LightShadowIntent::Requested,
        shadow: Default::default(),
    };
    let environment = |op| vec![RenderDiff::Environment(op)];
    let wet = |wetness| {
        environment(EnvironmentOp::SetWetness {
            wetness: Some(WetnessDescriptor {
                wetness,
                puddles: 0.0,
                frozen: 0.0,
            }),
        })
    };
    let snow = environment(EnvironmentOp::SetSnow {
        snow: Some(SnowDescriptor {
            amount: 0.5,
            color: [0.9; 3],
            texels_per_metre: 0.0,
        }),
    });
    let rain = environment(EnvironmentOp::SetPrecipitation {
        precipitation: Some(PrecipitationDescriptor {
            drops: 1000,
            shape: PrecipitationShape::Streak,
            velocity: [0.0, -4.0, 0.0],
            size: 0.03,
            streak_seconds: 0.05,
            color: [1.0; 4],
            additive: false,
            radius: 10.0,
            height: 8.0,
            pixel_size: 0.0,
        }),
    });
    let behind_glass = [vec![glass()], pane()].concat();
    use ShadowReader::{Blended, Fog, Smoke, Surfaces, Weather};
    let cases = [
        ("dry", true, true, Vec::new(), None),
        ("wet by nothing", true, true, wet(0.0), None),
        ("wet", true, true, wet(0.5), Some(Weather)),
        ("under snow", true, true, snow, Some(Weather)),
        ("in the rain", true, true, rain, Some(Weather)),
        ("with glass", true, true, behind_glass, Some(Blended)),
        ("in fog", true, true, vec![fog_bank()], Some(Fog)),
        ("in smoke", true, true, vec![powder()], Some(Smoke)),
        ("without paths", true, false, Vec::new(), Some(Surfaces)),
        ("with paths alone", false, true, Vec::new(), None),
        ("with maps", false, false, Vec::new(), Some(Surfaces)),
    ];
    for (name, direct, indirect, more, reader) in cases {
        let mut harness = harness(
            gpu,
            RendererSettingsDescriptor {
                antialiasing: Antialiasing::Temporal,
                global_illumination: match indirect {
                    true => GlobalIllumination::RayTraced,
                    false => GlobalIllumination::Off,
                },
                ..settings(direct)
            },
        );
        harness.renderer.set_ray_gi_without_denoiser(true);
        let mut scene = hall();
        scene.extend(lights(std::slice::from_ref(&sky)));
        scene.extend(more);
        harness.apply(scene);
        // The first frame builds the ray scene, and draws with maps.
        for _ in 0..3 {
            harness.render(&view());
        }
        let readout = harness.renderer.gpu_readout();
        assert_eq!(readout.ray_gi.is_some(), indirect, "{name}");
        // A post comes, which casts from the sky.
        harness.apply(vec![instance(
            61,
            None,
            "mesh/ground",
            transform([2.0, 2.0, -4.0], 0.0, [0.05, 1.0, 0.05]),
        )]);
        let (stats, _) = harness.render(&view());
        let report = harness.renderer.shadow_report();
        println!("{name}: {stats:?} {report:?}");
        assert_eq!(report.layers, 1, "{name}");
        let reads: Vec<ShadowReader> = report.reads.iter().map(|reads| reads.reader).collect();
        assert_eq!(reads, Vec::from_iter(reader), "{name}");
        let drawn = u32::from(reader.is_some());
        assert_eq!(report.rendered_layers, drawn, "{name}");
        assert_eq!(report.pages, drawn as usize, "{name}");
        assert_eq!(stats.shadow_draws > 0, reader.is_some(), "{name}");
    }
}

/// Glass by one lamp keeps that lamp's maps and no other's; fog by another
/// keeps that one's while it is there. The glass is lit as it always was.
fn a_mixed_view_draws_the_maps_something_reads(gpu: &Gpu) {
    // A pane of glass, as a mesh or as the cells of a voxel volume.
    let cells = || {
        let mut pane = volume("volume/pane", [8, 8, 1], |_| true);
        if let RenderDiff::DefineVoxelVolume { volume } = &mut pane {
            volume.materials = vec!["material/glass".to_owned()];
        }
        vec![
            pane,
            volume_instance(60, "volume/pane", [-3.5, 0.0, -5.5], None),
        ]
    };
    glass_reads_maps(gpu, "glass", &pane);
    glass_reads_maps(gpu, "glass cells", &cells);
}

/// The hall with `pane` in it, whose glass alone keeps some of the lamps' maps,
/// and then a bank of fog.
fn glass_reads_maps(gpu: &Gpu, name: &str, pane: &dyn Fn() -> Vec<RenderDiff>) {
    let scene = || {
        let mut scene = hall();
        scene.push(glass());
        scene.extend(pane());
        scene.extend(lights(&[
            lamp([-3.0, 2.5, -4.5], [1.0, 0.6, 0.3], Some(4.0), true),
            lamp([4.0, 3.0, -9.0], [0.3, 0.5, 1.0], Some(5.0), true),
        ]));
        scene
    };
    let mut traced = harness(gpu, settings(true));
    traced.apply(scene());
    traced.render(&view());
    let (stats, _) = traced.render(&view());
    let report = traced.renderer.shadow_report();
    println!("{name}: {stats:?} {report:?}");
    let reads = |reader| {
        report
            .reads
            .iter()
            .find(|reads| reads.reader == reader)
            .map_or(0, |reads| reads.layers)
    };
    assert_eq!(report.layers, 12, "two lamps' faces");
    assert!((1..6).contains(&reads(ShadowReader::Blended)), "{report:?}");
    assert_eq!(reads(ShadowReader::Surfaces), 0);
    assert_eq!(report.unread_layers, 12 - reads(ShadowReader::Blended));
    let light = traced.world_light(&view());

    let mut ordinary = harness(gpu, settings(false));
    ordinary.apply(scene());
    ordinary.render(&view());
    let mapped = ordinary.world_light(&view());
    let report = ordinary.renderer.shadow_report();
    assert_eq!(report.unread_layers, 0, "{report:?}");
    let off = apart(&light, &mapped);
    let blocks = blocks_apart(&light, &mapped);
    println!("{name}: {off:e} by pixels, {blocks:e} by blocks from the mapped picture");
    assert!(
        off < 0.03,
        "the {name} scene is {off} from its maps' picture"
    );

    traced.apply(vec![fog_bank()]);
    traced.render(&view());
    let foggy = traced.renderer.shadow_report();
    println!("fog: {foggy:?}");
    assert!(foggy
        .reads
        .iter()
        .any(|reads| reads.reader == ShadowReader::Fog && reads.alone > 0));
    assert!(
        foggy.rendered_layers > 0,
        "the fog's maps draw when it comes"
    );

    let issues = traced.apply_presentation(cinder([-3.0, 1.0, -4.5]));
    assert!(issues.is_empty(), "{issues:?}");
    traced.renderer.advance_effects(0.01, NO_ENTITIES);
    traced.render(&view());
    let report = traced.renderer.shadow_report();
    let read = (report.reads.iter()).any(|reads| reads.reader == ShadowReader::Particles);
    assert!(read, "a lit particle reads its lamp's map: {report:?}");
}

/// More lamps than a pixel traces rays: over many frames their light is the
/// sum of what each brings alone, whether or not a cluster names them all.
fn many_lights_are_the_sum_of_each(gpu: &Gpu) {
    let lamps: Vec<LightDescriptor> = (0..12)
        .map(|index| {
            let (x, z) = (
                (index % 4) as f32 * 3.0 - 4.5,
                (index / 4) as f32 * -3.0 - 4.0,
            );
            let color = [
                0.3 + 0.7 * ((index * 5) % 7) as f32 / 6.0,
                0.3 + 0.7 * ((index * 3) % 5) as f32 / 4.0,
                0.3 + 0.7 * ((index * 2) % 3) as f32 / 2.0,
            ];
            lamp(
                [x, 1.2 + (index % 3) as f32, z],
                color,
                (index % 5 != 0).then_some(14.0),
                true,
            )
        })
        .collect();
    let mut sum = vec![[0.0f32; 3]; (WIDTH * HEIGHT) as usize];
    for lamp in &lamps {
        let mut scene = hall();
        scene.extend(lights(std::slice::from_ref(lamp)));
        for (sum, light) in sum.iter_mut().zip(traced_light(gpu, scene, 8)) {
            for channel in 0..3 {
                sum[channel] += light[channel];
            }
        }
    }
    // Nine lamps in the place of each, more than a cluster names.
    const CROWD: usize = 9;
    let crowd: Vec<LightDescriptor> = (lamps.iter())
        .flat_map(|lamp| {
            let mut lamp = lamp.clone();
            if let LightDescriptor::Point { intensity, .. } = &mut lamp {
                *intensity /= CROWD as f32;
            }
            std::iter::repeat_n(lamp, CROWD)
        })
        .collect();
    for (name, lamps, clustered) in [
        ("clustered", &lamps, true),
        ("in no clusters", &lamps, false),
        ("too many for a cluster", &crowd, true),
    ] {
        let mut scene = hall();
        scene.extend(lights(lamps));
        let (all, overflowed) = traced_light_of(gpu, scene, 256, clustered);
        let (off, blocks) = (apart(&all, &sum), blocks_apart(&all, &sum));
        println!("lights {name}: {off:.4} by pixels, {blocks:.4} by blocks");
        assert_eq!(overflowed > 0, lamps.len() > 63, "{name}: {overflowed}");
        assert!(blocks < 0.03, "{name}: a block is {blocks} from their sum");
        assert!(off < 0.04, "{name}: {off} from their sum");
    }
}

/// Two boxes that start to glow while the hall is drawn, a slab of a voxel
/// volume's glowing cells half of which is carved away meanwhile, and a dim
/// shell around it all with a small bright lamp inside light it as the
/// reference says.
fn what_glows_lights_what_is_around_it(gpu: &Gpu) {
    let glowing = |id: &str, emission: [f32; 3]| RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            emission_color: emission,
            emission_intensity: 6.0,
            ..material(id, [0.0, 0.0, 0.0, 1.0], None)
        },
    };
    let mut boxes = Vec::new();
    for (at, (id, place)) in [
        ("material/coal", [-3.0, 0.4, -4.5]),
        ("material/tube", [3.0, 2.4, -10.0]),
    ]
    .into_iter()
    .enumerate()
    {
        let mesh = format!("mesh/{}", &id[9..]);
        boxes.push(glowing(id, [0.0; 3]));
        boxes.push(static_mesh(
            &mesh,
            box_mesh([-0.4, -0.2, -0.2], [0.4, 0.2, 0.2], |_| 0),
            id,
        ));
        boxes.push(instance(
            GLOWING + at as u64,
            None,
            &mesh,
            transform(place, 30.0, [1.0; 3]),
        ));
    }
    let lit = vec![
        glowing("material/coal", [1.0, 0.4, 0.1]),
        glowing("material/tube", [0.2, 0.6, 1.0]),
    ];
    glow_is_the_references(gpu, "glow", boxes, lit, 1024, 0.1);

    const DIMS: [u32; 3] = [16, 2, 8];
    const LOST: VolumeBox = VolumeBox {
        min: [8, 0, 0],
        max: DIMS,
    };
    let cells = vec![
        glowing(VOLUME_MATERIAL, [1.0, 0.5, 0.2]),
        volume("volume/slab", DIMS, |_| true),
        volume_instance(GLOWING, "volume/slab", [-1.0, 1.8, -7.0], None),
    ];
    let [across, up, deep] = LOST.size();
    let carved = vec![RenderDiff::UpdateVoxelVolume {
        volume: "volume/slab".to_owned(),
        edit: VolumeEdit {
            patches: [VolumePatch {
                region: LOST,
                cells: vec![0; (across * up * deep) as usize],
            }]
            .into(),
            occupied: Some(VolumeBox {
                min: [0; 3],
                max: [LOST.min[0], DIMS[1], DIMS[2]],
            }),
            palette: Vec::new(),
            materials: Vec::new(),
        },
    }];
    // The reference's paths only happen on a volume's cells, so it takes many.
    glow_is_the_references(gpu, "cells", cells, carved, 4096, 0.2);

    // The shell closes on itself, as the lamp does, and is seen from inside.
    let mut inside = box_mesh([-14.0, -1.0, -18.0], [14.0, 9.0, 6.0], |_| 0);
    let MeshPayloadSource::Inline { indices, .. } = &mut inside.source else {
        unreachable!("a box carries its triangles");
    };
    *indices = (indices.as_chunks::<3>().0.iter())
        .flat_map(|[a, b, c]| [*a, *c, *b])
        .collect();
    let shell = vec![
        glowing("material/shell", [0.0; 3]),
        glowing("material/lamp", [1.0, 0.7, 0.3]),
        static_mesh("mesh/shell", inside, "material/shell"),
        static_mesh(
            "mesh/lamp",
            box_mesh([-0.2, -0.02, -0.2], [0.2, 0.02, 0.2], |_| 0),
            "material/lamp",
        ),
        instance(
            GLOWING,
            None,
            "mesh/shell",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
        instance(
            GLOWING + 1,
            None,
            "mesh/lamp",
            transform([-2.0, 2.5, -5.0], 10.0, [1.0; 3]),
        ),
    ];
    let lit = vec![glowing("material/shell", [0.01, 0.015, 0.02])];
    // Its light and the lamp's come from two sides of what stands in it, and a
    // picture has one ray for both.
    glow_is_the_references(gpu, "shell", shell, lit, 1024, 0.45);
}

/// The hall with `parts` in it is lit as the reference says once `change` is
/// made, and by that light mostly, one picture no more than `noise` from it.
fn glow_is_the_references(
    gpu: &Gpu,
    name: &str,
    parts: Vec<RenderDiff>,
    change: Vec<RenderDiff>,
    samples: u32,
    noise: f64,
) {
    use render_wgpu::ReferencePart::{Area, Emission, LightRows};
    let mut harness = harness(
        gpu,
        RendererSettingsDescriptor {
            antialiasing: Antialiasing::Temporal,
            ..settings(true)
        },
    );
    harness.apply(hall());
    harness.apply(lights(&[lamp(
        [1.0, 2.0, -5.0],
        [0.2; 3],
        Some(12.0),
        true,
    )]));
    harness.render(&view());
    let dark = harness.world_light(&view());
    harness.apply(parts);
    harness.render(&view());
    harness.apply(change);
    harness.render(&view());
    const FRAMES: usize = 256;
    let mut light = vec![[0.0f32; 3]; (WIDTH * HEIGHT) as usize];
    for _ in 0..FRAMES {
        for (sum, light) in light.iter_mut().zip(harness.world_light(&view())) {
            for channel in 0..3 {
                sum[channel] += light[channel] / FRAMES as f32;
            }
        }
    }
    let (_, shown) = harness.render(&view());
    keep(&format!("ray-direct-{name}"), &shown);
    let reference = harness
        .parts_reference(&view(), samples, &[Emission, LightRows, Area])
        .expect("rays trace here");
    let (off, blocks) = (apart(&light, &reference), blocks_apart(&light, &reference));
    let was = blocks_apart(&dark, &reference);
    let one = apart(&harness.world_light(&view()), &reference);
    println!(
        "{name}: {off:.4} by pixels, {blocks:.4} by blocks, {was:.4} before it, {one:.4} in one"
    );
    assert!(was > 0.5, "the {name} is most of the light: {was}");
    assert!(blocks < 0.05, "a block is {blocks} from the reference");
    assert!(off < 0.04, "the {name} is {off} from the reference");
    assert!(one < noise, "a picture of the {name} is {one} from it");
}

/// A lamp in the closed box that shows it lights the ground around, and a
/// block under it throws its shadow there, each a mesh or a voxel volume's
/// cells: what is nearer a lamp than half a metre hides it by its faces
/// toward it alone.
fn what_stands_by_a_lamp_hides_it_from_outside_alone(gpu: &Gpu) {
    const LAMP: [f32; 3] = [1.0, 2.0, -5.0];
    const HALF: f32 = 0.125;
    // A box of `HALF` about the point `below` the lamp.
    let mesh = |below: f32| {
        vec![
            static_mesh(
                "mesh/block",
                box_mesh([-HALF; 3], [HALF; 3], |_| 0),
                "material/matt",
            ),
            instance(
                50,
                None,
                "mesh/block",
                transform([LAMP[0], LAMP[1] - below, LAMP[2]], 0.0, [1.0; 3]),
            ),
        ]
    };
    let cells = |below: f32| {
        let mut block = volume("volume/block", [2; 3], |_| true);
        if let RenderDiff::DefineVoxelVolume { volume } = &mut block {
            volume.materials = vec!["material/matt".to_owned()];
        }
        let low = [LAMP[0] - HALF, LAMP[1] - below - HALF, LAMP[2] - HALF];
        vec![block, volume_instance(50, "volume/block", low, None)]
    };
    let scene = |by: Vec<RenderDiff>| {
        let mut scene = hall();
        scene.extend(by);
        scene.extend(lights(&[lamp(LAMP, [1.0; 3], Some(12.0), true)]));
        scene
    };
    let bare = traced_light(gpu, scene(Vec::new()), 1);
    type Block<'a> = &'a dyn Fn(f32) -> Vec<RenderDiff>;
    for (name, block) in [("mesh", &mesh as Block), ("cells", &cells)] {
        let lit = traced_light(gpu, scene(block(0.0)), 1);
        // The ground near the camera, clear of the lantern itself.
        let off = light_apart(&lit, &bare, 0..WIDTH, HEIGHT * 3 / 4..HEIGHT);
        assert!(
            off.abs() < 0.01,
            "the {name} lantern takes {off} of its lamp's light"
        );

        // Frames enough that a pixel's rays cover it, as the reference's do:
        // the block's top, a hand from the lamp, is a thousand times as
        // bright as what is seen past its edge.
        let light = traced_light(gpu, scene(block(0.3)), 32);
        let mut torch = harness(gpu, settings(true));
        torch.apply(scene(block(0.3)));
        torch.render(&view());
        let reference = torch.rows_reference(&view()).expect("rays trace here");
        let (off, blocks) = (apart(&light, &reference), blocks_apart(&light, &reference));
        let without = blocks_apart(&bare, &reference);
        println!("torch of {name}: {off:.4} by pixels, {blocks:.4} by blocks, {without:.4} bare");
        assert!(without > 0.5, "the {name} torch's shadow is in view");
        assert!(off < 0.02, "the {name} torch: {off} from the reference");
        assert!(
            blocks < 0.1,
            "the {name} torch: a block is {blocks} from the reference"
        );
    }
}
