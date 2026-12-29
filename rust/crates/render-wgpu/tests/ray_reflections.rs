//! Reflections traced as rays (`RendererSettingsDescriptor::
//! ray_traced_reflections`, `rusty::lighting::scene_along`) where the march of
//! the view finds nothing: water, a glossy floor and a pane keep what they
//! mirror when it leaves the frame, thinned by Fresnel once, and a mirror
//! shows a lit scene as an eye at the mirror's other side sees it.

mod support;

use render_model::*;
use render_wgpu::{Gpu, OffscreenTarget, ReferencePart, RendererOptions, SettingRefusal};
use support::*;
use svc_ocean::{Sea, SeaConditions, SeaState};

const SURFACE: u64 = 1;
const TOWER: u64 = 2;
const LIGHTS: u64 = 1000;
/// What the tower sends out, seen by nothing but its glow.
const GLOW: [f32; 3] = [3.0, 0.3, 0.3];
/// As smooth as the standard shader draws (`world.wgsl`).
const SMOOTH: f32 = 0.0525;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Surface {
    Water,
    Glossy,
    Pane,
    VolumePane,
}

fn harness(gpu: &Gpu, settings: RendererSettingsDescriptor) -> Harness {
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                antialiasing: Antialiasing::Off,
                specular_antialiasing: false,
                ..settings
            },
            ..RendererOptions::default()
        },
    );
    harness.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, harness.renderer.samples());
    harness
}

/// A black, smooth sheet at the eye's feet and a tower that glows beyond it,
/// in a scene with no other light.
fn tower_over(surface: Surface) -> Vec<RenderDiff> {
    let mut ops = coloured_mesh("sheet", floor(12.0), [0.0, 0.0, 0.0, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut ops[0] {
        material.roughness = SMOOTH;
        match surface {
            Surface::Water => {
                material.alpha_mode = MaterialAlphaModeDescriptor::Blend;
                material.water = Some(MaterialWaterDescriptor {
                    shallow_color: [0.0; 3],
                    deep_color: [0.0; 3],
                    depth_scale: 2.0,
                    shoreline_width: 0.01,
                    foam_texture: None,
                    foam_scroll: [0.0; 2],
                    foam_threshold: 2.0,
                    ripple_texture: None,
                    normal_scroll_a: [0.0; 2],
                    normal_scroll_b: [0.0; 2],
                    ripple_scale: 0.0,
                    wave_scale: 1.0,
                    absorption_color: [1.0; 3],
                    absorption_distance: 0.0,
                    refraction: 0.0,
                });
            }
            Surface::Glossy => material.screen_reflection = 0.4,
            Surface::Pane | Surface::VolumePane => {
                material.alpha_mode = MaterialAlphaModeDescriptor::Blend;
                material.color[3] = 0.1;
                material.screen_reflection = 0.4;
            }
        }
    }
    ops.extend(coloured_mesh(
        "tower",
        box_mesh([-2.0, 0.0, -0.5], [2.0, 8.0, 0.5], |_| 0),
        [0.0, 0.0, 0.0, 1.0],
    ));
    ops.push(glow(GLOW));
    if surface == Surface::VolumePane {
        const DIMS: [u32; 3] = [12, 1, 12];
        let palette = [None, Some(1)].map(|see_through| VolumePaletteEntry {
            see_through,
            ..Default::default()
        });
        ops.push(RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: "volume/sheet".to_owned(),
                cell_size: 1.0,
                texture_origin: [0; 3],
                half_cells: false,
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: DIMS,
                }),
                corner_occlusion: 0.0,
                palette: palette.into(),
                materials: vec!["material/sheet".to_owned()],
                cells: VolumeCells::from_fn(DIMS, |_| 1),
            },
        });
        ops.push(RenderDiff::CreateVoxelVolumeInstance {
            handle: RenderHandle::new(SURFACE),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: "volume/sheet".to_owned(),
                transform: transform([-6.0, -1.0, -10.0], 0.0, [1.0; 3]),
                visible: true,
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
                in_place_of: None,
            },
        });
    } else {
        ops.push(instance(
            SURFACE,
            None,
            "mesh/sheet",
            transform([0.0, 0.0, -4.0], 0.0, [1.0; 3]),
        ));
    }
    ops.push(instance(
        TOWER,
        None,
        "mesh/tower",
        transform([0.0, 0.0, -9.0], 0.0, [1.0; 3]),
    ));
    ops
}

fn glow(color: [f32; 3]) -> RenderDiff {
    RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            emission_color: color,
            emission_intensity: 1.0,
            roughness: 1.0,
            ..material("material/tower", [0.0, 0.0, 0.0, 1.0], None)
        },
    }
}

/// An eye a metre over the sheet, looking so far up or down.
fn eye(pitch: f64) -> render_host_contracts::RendererCompositionCamera {
    camera([0.0, 1.0, 0.0], 0.0, pitch)
}

/// The mean light of the pixels around the sheet's point `ahead` metres from
/// the eye's foot, as `light` was seen by `eye(pitch)`.
fn at(light: &[[f32; 3]], ahead: f64, pitch: f64) -> [f32; 3] {
    let up = (-1.0f64 / ahead).atan() - pitch.to_radians();
    let half = f64::from(HEIGHT) / 2.0;
    let row = half - half * up.tan() / 30.0f64.to_radians().tan();
    assert!(
        (2.0..f64::from(HEIGHT) - 2.0).contains(&row),
        "in the frame"
    );
    let mut sum = [0.0; 3];
    for y in row as u32 - 1..=row as u32 + 1 {
        for x in WIDTH / 2 - 4..WIDTH / 2 + 4 {
            for (sum, light) in sum.iter_mut().zip(light[(y * WIDTH + x) as usize]) {
                *sum += light / 24.0;
            }
        }
    }
    sum
}

/// `rusty::lighting::environment_brdf` of a dielectric.
fn fresnel(roughness: f32, n_dot_v: f32) -> f32 {
    let r = [-1.0, -0.0275, -0.572, 0.022]
        .into_iter()
        .zip([1.0, 0.0425, 1.04, -0.04])
        .map(|(a, b)| roughness * a + b)
        .collect::<Vec<f32>>();
    let a004 = (r[0] * r[0]).min((-9.28 * n_dot_v).exp2()) * r[0] + r[1];
    0.04 * (-1.04 * a004 + r[2]) + 1.04 * a004 + r[3]
}

#[test]
fn rays_reflect_what_the_view_does_not_show() {
    let (_turn, gpu) = ray_gpu();
    let traced = RendererSettingsDescriptor {
        ray_traced_reflections: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    if gpu.is_software() {
        let mut harness = harness(&gpu, traced);
        harness.apply(tower_over(Surface::Water));
        harness.render(&eye(-8.0));
        assert_eq!(
            harness.renderer.settings_readout().ray_traced_reflections,
            Some(SettingRefusal::SoftwareAdapter)
        );
        return;
    }
    for screen_reflections in [ScreenReflectionsQuality::Low, ScreenReflectionsQuality::Off] {
        for surface in [
            Surface::Water,
            Surface::Glossy,
            Surface::Pane,
            Surface::VolumePane,
        ] {
            a_tower_stays_when_it_leaves_the_frame(
                &gpu,
                surface,
                RendererSettingsDescriptor {
                    screen_reflections,
                    ..traced
                },
            );
        }
    }
    the_sea_keeps_a_tower_that_leaves_the_frame(&gpu, traced);
    a_part_that_fades_takes_its_reflection_with_it(&gpu, traced);
    for direct_light in [true, false] {
        a_mirror_shows_what_is_lit_as_it_is_lit(&gpu, traced, direct_light);
    }
    for screen_reflections in [
        ScreenReflectionsQuality::High,
        ScreenReflectionsQuality::Off,
    ] {
        a_mirror_shows_the_fog_before_what_it_shows(
            &gpu,
            RendererSettingsDescriptor {
                screen_reflections,
                volumetric_fog: VolumetricFogQuality::High,
                ..traced
            },
        );
    }
    // The paths of global illumination mirror for opaque materials.
    a_mirror_shows_the_fog_before_what_it_shows(
        &gpu,
        RendererSettingsDescriptor {
            global_illumination: GlobalIllumination::RayTraced,
            screen_reflections: ScreenReflectionsQuality::Off,
            volumetric_fog: VolumetricFogQuality::High,
            ..RendererSettingsDescriptor::DEFAULT
        },
    );
}

fn a_tower_stays_when_it_leaves_the_frame(
    gpu: &Gpu,
    surface: Surface,
    settings: RendererSettingsDescriptor,
) {
    /// The tower stands in the first view and is above the second.
    const VIEWS: [f64; 2] = [-8.0, -50.0];
    const AHEAD: f64 = 2.0;
    let case = format!("{surface:?}, {:?} march", settings.screen_reflections);
    let mut on = harness(gpu, settings);
    let mut off = harness(
        gpu,
        RendererSettingsDescriptor {
            ray_traced_reflections: false,
            ..settings
        },
    );
    for harness in [&mut on, &mut off] {
        harness.apply(tower_over(surface));
        // The first frame builds the ray scene.
        harness.render(&eye(VIEWS[0]));
    }
    let [seen, gone] = VIEWS.map(|pitch| at(&on.world_light(&eye(pitch)), AHEAD, pitch));
    let without = at(&off.world_light(&eye(VIEWS[1])), AHEAD, VIEWS[1]);
    assert!(
        without[0] < 0.1 * gone[0],
        "{case}: the march alone loses it, {without:?} against {gone:?}"
    );
    assert!(
        (seen[0] / gone[0] - 1.0).abs() < 0.05,
        "{case}: it is as bright in the frame as out of it, {seen:?} and {gone:?}"
    );
    if surface != Surface::Water {
        let wanted = GLOW[0] * fresnel(SMOOTH, (1.0 / (1.0 + AHEAD * AHEAD).sqrt()) as f32);
        assert!(
            (gone[0] / wanted - 1.0).abs() < 0.05,
            "{case}: its light by Fresnel, once: {gone:?} against {wanted}"
        );
    }
    // As the reference has it, whose lobe is a little wider than a mirror.
    let reference = on
        .parts_reference(&eye(VIEWS[1]), 256, &[ReferencePart::Area])
        .expect("a device with rays");
    let wanted = at(&reference, AHEAD, VIEWS[1])[0];
    println!("{case}: {} of the reference's light", gone[0] / wanted);
    assert!(
        (gone[0] / wanted - 1.0).abs() < 0.12,
        "{case}: {gone:?} where the reference has {wanted}"
    );
    // The light goes out, in the frame or not.
    on.apply(vec![glow([0.0; 3])]);
    let dark = at(&on.world_light(&eye(VIEWS[1])), AHEAD, VIEWS[1]);
    assert!(dark[0] < 0.01 * gone[0], "{case}: out, {dark:?}");
}

/// The sea sends its rays in a pass after its surface (`ocean_mirror.wgsl`),
/// which knows a pixel by what the surface left there, with as many samples as
/// a player picks while it runs.
fn the_sea_keeps_a_tower_that_leaves_the_frame(gpu: &Gpu, settings: RendererSettingsDescriptor) {
    const PITCH: f64 = -50.0;
    const AHEAD: f64 = 2.0;
    let mut on = harness(gpu, settings);
    let mut ops = tower_over(Surface::Water);
    // The sea lies where the sheet was.
    ops.retain(|op| !matches!(op, RenderDiff::CreateStaticMeshInstance { handle, .. } if handle.raw() == SURFACE));
    ops.push(RenderDiff::Environment(EnvironmentOp::SetOcean {
        ocean: Some(OceanDescriptor {
            sea: SeaState::new(
                Sea {
                    seed: 11,
                    depth: 200.0,
                },
                SeaConditions::default(),
            ),
            coming: Vec::new(),
            epoch: 0.0,
            anchor: [0.0; 3],
            look: OceanLook {
                foam: 0.0,
                ..OceanLook::default()
            },
        }),
    }));
    on.apply(ops);
    // Schlick, at the angle it is seen from.
    let facing = (1.0 / (1.0 + AHEAD * AHEAD).sqrt()) as f32;
    let share = 0.02 + 0.98 * (1.0 - facing).powi(5);
    for antialiasing in [
        Antialiasing::Off,
        Antialiasing::Msaa4,
        Antialiasing::Msaa2,
        Antialiasing::Msaa4,
    ] {
        on.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing,
                    specular_antialiasing: false,
                    ..settings
                },
            }),
            glow(GLOW),
        ]);
        let samples = on.renderer.samples();
        on.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, samples);
        on.render(&eye(PITCH));
        let gone = at(&on.world_light(&eye(PITCH)), AHEAD, PITCH);
        let case = format!("{antialiasing:?}, {samples} samples: {gone:?}");
        println!("the sea, {case}");
        for (seen, glow) in gone.into_iter().zip(GLOW) {
            assert!((seen / (glow * share) - 1.0).abs() < 0.1, "{case}");
        }
        on.apply(vec![glow([0.0; 3])]);
        let dark = at(&on.world_light(&eye(PITCH)), AHEAD, PITCH);
        assert!(dark[0] < 0.01 * gone[0], "{case}: out, {dark:?}");
    }
}

fn a_part_that_fades_takes_its_reflection_with_it(gpu: &Gpu, settings: RendererSettingsDescriptor) {
    for surface in [Surface::Glossy, Surface::Pane] {
        let mut harness = harness(gpu, settings);
        harness.apply(tower_over(surface));
        harness.render(&eye(-50.0));
        let whole = at(&harness.world_light(&eye(-50.0)), 2.0, -50.0)[0];
        let own = if surface == Surface::Pane { 0.1 } else { 1.0 };
        for shown in [0.5, 0.01] {
            harness.apply(vec![RenderDiff::SetMaterialInstanceParameters {
                handle: RenderHandle::new(SURFACE),
                slot: 0,
                parameters: Some(MaterialInstanceParameters {
                    base_color: Some([0.0, 0.0, 0.0, own * shown]),
                    texture_tint: [1.0; 4],
                    emission: None,
                }),
            }]);
            let faded = at(&harness.world_light(&eye(-50.0)), 2.0, -50.0)[0];
            assert!(
                (faded / whole - shown).abs() < 0.05,
                "{surface:?} shown {shown}: {faded} of {whole}"
            );
        }
    }
}

/// A coloured wall with posts before it, lit by the sun and lamps, all
/// casting.
fn lit_scene() -> Vec<RenderDiff> {
    let mut ops = coloured_mesh(
        "wall",
        box_mesh([-12.0, 0.0, -13.0], [12.0, 6.0, -12.0], |_| 0),
        [0.7, 0.5, 0.3, 1.0],
    );
    ops.extend(coloured_mesh(
        "post",
        box_mesh([-0.3, 0.0, -0.3], [0.3, 2.5, 0.3], |_| 0),
        [0.3, 0.5, 0.7, 1.0],
    ));
    for op in &mut ops {
        if let RenderDiff::DefineMaterial { material } = op {
            material.roughness = 1.0;
        }
    }
    ops.push(instance(
        TOWER,
        None,
        "mesh/wall",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    for post in 0..5 {
        ops.push(instance(
            TOWER + 1 + post,
            None,
            "mesh/post",
            transform([post as f32 * 2.5 - 5.0, 0.0, -10.0], 20.0, [1.0; 3]),
        ));
    }
    let lamp = |position, color, range, casts| LightDescriptor::Point {
        color,
        intensity: 8.0,
        enabled: true,
        position,
        range,
        decay: 2.0,
        shadow_intent: if casts {
            LightShadowIntent::Requested
        } else {
            LightShadowIntent::Disabled
        },
        shadow: Default::default(),
    };
    let lights = [
        LightDescriptor::Directional {
            color: [1.0, 0.9, 0.8],
            intensity: 1.5,
            enabled: true,
            direction: [0.6, -1.0, -0.8],
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
        LightDescriptor::Ambient {
            color: [0.2, 0.3, 0.4],
            intensity: 0.5,
            enabled: true,
            range: None,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
        lamp([-3.0, 2.0, -8.0], [1.0, 0.5, 0.2], Some(12.0), true),
        lamp([4.0, 3.0, -8.0], [0.2, 0.5, 1.0], None, true),
        lamp([0.0, 1.0, -9.0], [0.5, 1.0, 0.5], Some(6.0), false),
    ];
    ops.extend(
        (LIGHTS..)
            .zip(lights)
            .map(|(handle, light)| RenderDiff::CreateLight {
                handle: RenderHandle::new(handle),
                parent: None,
                light,
            }),
    );
    ops
}

/// The lit scene in a mirror at the eye's feet, and seen from under it, the
/// mirror gone. By rays, and by the sun's cascades where the view has them.
fn a_mirror_shows_what_is_lit_as_it_is_lit(
    gpu: &Gpu,
    settings: RendererSettingsDescriptor,
    direct_light: bool,
) {
    let settings = RendererSettingsDescriptor {
        shadows: true,
        ray_traced_direct_light: direct_light,
        // Rays alone, for every pixel of the mirror.
        screen_reflections: ScreenReflectionsQuality::Off,
        ..settings
    };
    let picture = |mirror: bool| {
        let mut harness = harness(gpu, settings);
        harness.apply(lit_scene());
        if mirror {
            let mut ops = coloured_mesh("mirror", floor(12.0), [1.0, 1.0, 1.0, 1.0]);
            if let RenderDiff::DefineMaterial { material } = &mut ops[0] {
                material.roughness = SMOOTH;
                material.metalness = 1.0;
                material.screen_reflection = 0.4;
            }
            ops.push(instance(
                SURFACE,
                None,
                "mesh/mirror",
                transform([0.0, 0.0, -3.5], 0.0, [1.0; 3]),
            ));
            harness.apply(ops);
        }
        let eye = if mirror {
            camera([0.0, 1.5, 0.0], 0.0, -20.0)
        } else {
            camera([0.0, -1.5, 0.0], 0.0, 20.0)
        };
        harness.render(&eye);
        harness.world_light(&eye)
    };
    let (mirrored, direct) = (picture(true), picture(false));
    for (name, light) in [("mirrored", &mirrored), ("direct", &direct)] {
        let picture: Vec<u8> = (light.iter())
            .flat_map(|[r, g, b]| [linear_srgb(*r), linear_srgb(*g), linear_srgb(*b), 255])
            .collect();
        keep(&format!("ray-reflections-{name}"), &picture);
    }
    /// The share of light a white metal as smooth sends on.
    const WHITE_METAL: f32 = 1.0 - 0.55 * SMOOTH;
    // Where the scene stands in the mirror; past it the ambient light does.
    let (mut off, mut whole) = (Vec::new(), 0.0);
    for y in 60..HEIGHT {
        for x in 60..WIDTH - 60 {
            let seen = mirrored[(y * WIDTH + x) as usize];
            let wanted = direct[((HEIGHT - 1 - y) * WIDTH + x) as usize].map(|c| c * WHITE_METAL);
            if wanted[0] > 0.0 {
                off.push((0..3).map(|c| (seen[c] - wanted[c]).abs()).sum::<f32>());
                whole += wanted.iter().sum::<f32>();
            }
        }
    }
    assert!(
        off.len() > 3000,
        "the scene is in the mirror: {}",
        off.len()
    );
    // A shadow's edge falls a pixel to either side, and the mirror has the
    // lamps' own highlights too.
    off.sort_by(f32::total_cmp);
    let kept = off.len() * 97 / 100;
    let apart = off[..kept].iter().sum::<f32>() / whole;
    assert!(whole / off.len() as f32 > 0.1, "something is lit: {whole}");
    assert!(
        apart < 0.03,
        "the mirror's picture is {apart} from the scene's (direct light by rays: {direct_light})"
    );
}

/// What a mirror shows stands behind as much fog as the eye would see before
/// it from as far off: a tower in a mirror at the eye's feet, and seen from
/// under it, the mirror gone.
fn a_mirror_shows_the_fog_before_what_it_shows(gpu: &Gpu, settings: RendererSettingsDescriptor) {
    const AHEAD: f64 = 3.0;
    const TOWER_LIGHT: [f32; 3] = [0.5, 0.1, 0.1];
    /// Past white, by any operator.
    const LAMP: [f32; 3] = [6.0, 3.0, 3.0];
    const RED_LAMP: [f32; 3] = [6.0, 0.0, 0.0];
    const WHITE: [f32; 3] = [1.0; 3];
    /// How far apart the two may show a channel, of 1.
    const APART: f32 = 0.03;
    const FOG: [f32; 3] = [0.2, 0.4, 0.6];
    let environment = |op| vec![RenderDiff::Environment(op)];
    let fog = |fog| environment(EnvironmentOp::SetFog { fog: Some(fog) });
    let height = |falloff_height| {
        environment(EnvironmentOp::SetAtmosphere {
            atmosphere: Some(AtmosphereDescriptor {
                fog_base_height: 0.0,
                fog_falloff_height: falloff_height,
                ..AtmosphereDescriptor::default()
            }),
        })
    };
    let mist = |density, falloff_height, distance| {
        vec![
            RenderDiff::Environment(EnvironmentOp::SetVolumetricFog {
                fog: VolumetricFogDescriptor {
                    density,
                    albedo: [0.9, 0.8, 0.7],
                    anisotropy: 0.4,
                    base_height: 0.0,
                    falloff_height,
                    distance,
                    ambient: 1.0,
                },
            }),
            RenderDiff::CreateLight {
                handle: RenderHandle::new(LIGHTS),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0, 0.9, 0.8],
                    intensity: 4.0,
                    enabled: true,
                    // Level, so that it meets both ways alike.
                    direction: [1.0, 0.0, -0.3],
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            },
            RenderDiff::CreateLight {
                handle: RenderHandle::new(LIGHTS + 1),
                parent: None,
                light: LightDescriptor::Ambient {
                    color: [0.6, 0.8, 1.0],
                    intensity: 0.8,
                    enabled: true,
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            },
        ]
    };
    let thin = FogDescriptor::Exponential {
        color: FOG,
        density: 0.08,
    };
    // Clear as far as the mirror and nothing left at the tower.
    let wall = FogDescriptor::Linear {
        color: FOG,
        start: 4.0,
        end: 8.8,
    };
    let toned_in = |fog: Vec<RenderDiff>, operator| {
        let mut ops = fog;
        ops.extend(environment(EnvironmentOp::SetToneMapping {
            tone_mapping: ToneMappingDescriptor {
                operator,
                exposure: 1.7,
            },
        }));
        ops.extend(environment(EnvironmentOp::SetColorGrading {
            color_grading: Some(ColorGradingDescriptor {
                temperature: 0.2,
                tint: -0.1,
                contrast: 0.2,
                saturation: -0.2,
            }),
        }));
        ops
    };
    let toned = |operator| toned_in(fog(wall), operator);
    let cases = vec![
        ("exponential", fog(thin)),
        (
            "squared",
            fog(FogDescriptor::ExponentialSquared {
                color: FOG,
                density: 0.08,
            }),
        ),
        (
            "linear",
            fog(FogDescriptor::Linear {
                color: FOG,
                start: 2.0,
                end: 20.0,
            }),
        ),
        ("thinning upward", [fog(thin), height(20.0)].concat()),
        ("no operator", toned(ToneMappingOperator::None)),
        ("neutral", toned(ToneMappingOperator::Neutral)),
        ("filmic", toned(ToneMappingOperator::AcesFilmic)),
        ("rolloff", toned(ToneMappingOperator::Rolloff)),
        ("adapted", {
            let mut ops = toned(ToneMappingOperator::Neutral);
            ops.extend(environment(EnvironmentOp::SetAutoExposure {
                auto_exposure: Some(AutoExposureDescriptor {
                    speed: 5.0,
                    min_exposure: 0.2,
                    max_exposure: 4.0,
                    target_luminance: AutoExposureDescriptor::MIDDLE_GREY,
                }),
            }));
            ops
        }),
    ];
    let mut cases: Vec<_> = cases
        .into_iter()
        .chain([
            ("mist", mist(0.08, 0.0, 40.0)),
            ("mist lying low", mist(0.08, 20.0, 40.0)),
            ("mist, then fog", [mist(0.08, 0.0, 6.0), fog(thin)].concat()),
        ])
        .map(|(name, ops)| (name, TOWER_LIGHT, ops, APART))
        .collect();
    // The finish lays distance fog over the finished picture, so it dims what
    // is brighter than white by its share.
    let half = |color| {
        let density = 0.08;
        FogDescriptor::Exponential { color, density }
    };
    let (neutral, filmic, rolloff) = (
        ToneMappingOperator::Neutral,
        ToneMappingOperator::AcesFilmic,
        ToneMappingOperator::Rolloff,
    );
    cases.extend(
        [
            ("a lamp, neutral", LAMP, FOG, neutral),
            ("a lamp, filmic", LAMP, FOG, filmic),
            ("a lamp, rolloff", LAMP, FOG, rolloff),
            ("a red lamp in white, neutral", RED_LAMP, WHITE, neutral),
            ("a red lamp in white, filmic", RED_LAMP, WHITE, filmic),
            ("a red lamp in white, rolloff", RED_LAMP, WHITE, rolloff),
        ]
        .map(|(name, light, color, operator)| {
            let ops = toned_in(fog(half(color)), operator);
            (name, light, ops, APART)
        }),
    );
    // No light shows a colour so bright and so strong under this operator:
    // the mirror shows the nearest one that does.
    let deep = FogDescriptor::Linear {
        color: [0.0, 0.2, 1.0],
        start: 4.0,
        end: 8.8,
    };
    cases.push((
        "deep blue, neutral",
        TOWER_LIGHT,
        toned_in(fog(deep), neutral),
        0.1,
    ));
    // One that gives off nothing and sends on the sun's light.
    let mut matte = vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                roughness: 1.0,
                ..material("material/tower", [0.6, 0.3, 0.1, 1.0], None)
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(LIGHTS),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 0.8,
                enabled: true,
                // Level, so that it meets both ways alike.
                direction: [0.0, 0.0, -1.0],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ];
    matte.extend(toned_in(fog(half(WHITE)), rolloff));
    cases.push(("matte in white, rolloff", [0.0; 3], matte, APART));
    let paths = settings.global_illumination == GlobalIllumination::RayTraced;
    let seen = |mirror: bool, light: [f32; 3], ops: Vec<RenderDiff>| {
        let mut harness = harness(gpu, settings);
        if paths {
            harness.renderer.set_ray_gi_without_denoiser(true);
        }
        let mut scene = tower_over(Surface::Glossy);
        if let RenderDiff::DefineMaterial { material } = &mut scene[0] {
            material.color = [1.0; 4];
            material.metalness = 1.0;
        }
        if !mirror {
            scene.retain(|op| !matches!(op, RenderDiff::CreateStaticMeshInstance { handle, .. } if handle.raw() == SURFACE));
        }
        scene.push(glow(light));
        // It hangs down past the mirror's face, where the other eye is.
        scene.push(RenderDiff::Update {
            handle: RenderHandle::new(TOWER),
            transform: Some(transform(
                [0.0, if mirror { 0.0 } else { -0.5 }, -9.0],
                0.0,
                [1.0; 3],
            )),
            material: None,
            visible: None,
            metadata: None,
        });
        harness.apply(scene);
        harness.apply(ops);
        let eye = if mirror {
            camera([0.0, 1.0, 0.0], 0.0, -20.0)
        } else {
            camera([0.0, -1.0, 0.0], 0.0, 20.0)
        };
        // The first frame builds the ray scene, and mist gathers over a few.
        let mut image = Vec::new();
        for _ in 0..6 {
            image = harness.render(&eye).1;
        }
        let light: Vec<[f32; 3]> = (image.as_chunks::<4>().0.iter())
            .map(|p| [p[0], p[1], p[2]].map(srgb_linear))
            .collect();
        if mirror {
            at(&light, AHEAD, -20.0)
        } else {
            let flipped: Vec<[f32; 3]> = (light.as_chunks::<{ WIDTH as usize }>().0.iter().rev())
                .flatten()
                .copied()
                .collect();
            at(&flipped, AHEAD, -20.0)
        }
    };
    let march = settings.screen_reflections;
    if paths || march != ScreenReflectionsQuality::Off {
        // They take the fog as a ray does, once for each kind.
        let kinds = [
            "exponential",
            "mist",
            "a lamp, neutral",
            "a red lamp in white, rolloff",
            "matte in white, rolloff",
        ];
        cases.retain(|(name, ..)| kinds.contains(name));
    }
    for (name, light, ops, most) in cases {
        let (mirrored, direct) = (seen(true, light, ops.clone()), seen(false, light, ops));
        println!("{name}, {march:?} march, paths {paths}: {mirrored:?} mirrored, {direct:?} seen");
        let apart = (0..3).map(|c| (mirrored[c] - direct[c]).abs());
        assert!(
            apart.fold(0.0, f32::max) < most,
            "{name}, {march:?} march, paths {paths}: {mirrored:?} mirrored, {direct:?} seen"
        );
        assert!(direct[2] > 0.15, "{name}: the fog shows, {direct:?}");
    }
}

/// A pane and a glossy floor of black that mirror nothing of the scene mirror
/// what lies past it: the ambient light, and in an indirect light volume the
/// probes' light, thinned by Fresnel, with rays and without.
#[test]
fn what_reflects_nothing_of_the_scene_reflects_its_ambient_and_probe_light() {
    const AMBIENT: f32 = 2.0;
    const AHEAD: f64 = 2.0;
    const PITCH: f64 = -30.0;
    let (_turn, gpu) = ray_gpu();
    // A software adapter refuses the reflection itself.
    if gpu.is_software() {
        return;
    }
    let fresnel = fresnel(SMOOTH, (1.0 / (1.0 + AHEAD * AHEAD).sqrt()) as f32);
    // The sheet alone but for walls that glow beside it, which no reflected
    // ray meets and the probes see; and, to read what the probes hold there, a
    // small plate of white metal on it, where the eye looks.
    let scene = |surface: Surface, metal: bool, probes: bool| {
        let mut ops: Vec<RenderDiff> = tower_over(surface)
            .into_iter()
            .filter(|op| !matches!(op, RenderDiff::CreateStaticMeshInstance { handle, .. } if handle.raw() == TOWER))
            .collect();
        if metal {
            let mut plate = coloured_mesh(
                "plate",
                box_mesh([-0.12, 0.0, -0.2], [0.12, 0.002, 0.2], |_| 0),
                [1.0; 4],
            );
            if let RenderDiff::DefineMaterial { material } = &mut plate[0] {
                material.roughness = SMOOTH;
                material.metalness = 1.0;
            }
            ops.extend(plate);
            ops.push(instance(
                TOWER + 2,
                None,
                "mesh/plate",
                transform([0.0, 0.0, -AHEAD as f32], 0.0, [1.0; 3]),
            ));
        }
        if probes {
            for (at, side) in [(TOWER, -3.0), (TOWER + 1, 3.0)] {
                ops.push(instance(
                    at,
                    None,
                    "mesh/tower",
                    transform([side, 0.0, -2.0], 90.0, [1.0; 3]),
                ));
            }
            ops.push(RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
                indirect_light: Some(IndirectLightDescriptor {
                    center: [0.0, 1.0, -1.0],
                    extent: [4.0, 3.0, 4.0],
                    spacing: 1.0,
                    bounces: 2,
                    ambient: IndirectAmbient::Sky,
                    origin: [0; 3],
                }),
            }));
        } else {
            ops.push(RenderDiff::CreateLight {
                handle: RenderHandle::new(LIGHTS),
                parent: None,
                light: LightDescriptor::Ambient {
                    color: [1.0; 3],
                    intensity: AMBIENT,
                    enabled: true,
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            });
        }
        ops
    };
    for ray_traced_reflections in [false, true] {
        let settings = RendererSettingsDescriptor {
            ray_traced_reflections,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let seen = |surface, metal, probes| {
            let mut harness = harness(&gpu, settings);
            harness.apply(scene(surface, metal, probes));
            harness.render(&eye(PITCH));
            if probes {
                (harness.renderer.bake_indirect_light_now()).expect("a volume is requested");
            }
            at(&harness.world_light(&eye(PITCH)), AHEAD, PITCH)
        };
        for surface in [Surface::Glossy, Surface::Pane] {
            for probes in [false, true] {
                let shown = seen(surface, false, probes);
                // A white metal takes the same light as a uniform
                // environment of its irradiance.
                let round = if probes {
                    seen(surface, true, true)[0] / (1.0 - 0.55 * SMOOTH)
                } else {
                    AMBIENT
                };
                let wanted = round / std::f32::consts::PI * fresnel;
                let case = format!(
                    "{surface:?}, rays {ray_traced_reflections}, probes {probes}: {shown:?}"
                );
                println!("{case}, {wanted} wanted");
                assert!(round > 0.05, "{case}: there is light to mirror: {round}");
                assert!(
                    (shown[0] / wanted - 1.0).abs() < 0.06,
                    "{case}, not {wanted}"
                );
            }
        }
    }
}
