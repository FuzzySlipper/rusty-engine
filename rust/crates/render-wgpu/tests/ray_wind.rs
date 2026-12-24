//! A trunk that bows in the wind under rays (`ray.wgsl` `ray_drawn_at`): the
//! ray scene leans it straight, so the side it bows away from is drawn inside
//! it, and rays that start there start from where the scene has it.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

const TRUNK: u64 = 1;
const WOOD: u64 = 2;
/// Frames that fill the world cache and let the temporal stage gather them.
const SETTLING_FRAMES: u32 = 48;

/// The mean light of a trunk's leeward side that fills the picture, one of a
/// part of its own or a scatter copy, in a wind along +x or none.
fn leeward(settings: RendererSettingsDescriptor, scattered: bool, wind: bool) -> Option<f32> {
    let (_turn, gpu) = ray_gpu();
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings,
            ..RendererOptions::default()
        },
    );
    harness.renderer.set_ray_gi_without_denoiser(true);
    let mut ops = coloured_mesh("trunk", ringed_post(), [0.6, 0.6, 0.6, 1.0]);
    if let Some(RenderDiff::DefineMaterial { material }) = ops.first_mut() {
        material.wind = Some(MaterialWindDescriptor {
            bend: 0.6,
            flutter: 0.0,
            bow: 2.0,
        });
    }
    ops.extend([
        RenderDiff::Environment(EnvironmentOp::SetWind {
            wind: wind.then_some(WindDescriptor {
                direction: [1.0, 0.0],
                strength: 1.0,
                gust: 0.0,
            }),
        }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(92),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.5,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
    // It would drown what becomes of the sky's light.
    if settings.ray_traced_shadows {
        ops.push(directional([-1.0, -0.3, -0.2], true));
    }
    ops.push(if scattered {
        RenderDiff::CreateScatterPatch {
            handle: RenderHandle::new(WOOD),
            parent: None,
            patch: ScatterPatchDescriptor {
                asset: "mesh/trunk".into(),
                material_overrides: Vec::new(),
                instances: vec![ScatterInstance {
                    translation: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                    tint: [1.0; 3],
                    rank: 0.5,
                }],
                fade: ScatterFade::default(),
                shadow_casting: ShadowCasting::Cast,
                lods: Vec::new(),
                lod_band: 0.0,
                lod_size_band: 0.0,
                casters: Vec::new(),
                thinning: Default::default(),
            },
        }
    } else {
        instance(
            TRUNK,
            None,
            "mesh/trunk",
            transform([0.0; 3], 0.0, [1.0; 3]),
        )
    });
    harness.apply(ops);
    // Looking along -x, against the leeward side.
    let view = camera([1.6, 0.6, 0.0], -90.0, 0.0);
    for _ in 0..SETTLING_FRAMES {
        harness.render(&view);
    }
    let light = harness.world_light(&view);
    let across = WIDTH * 7 / 16..WIDTH * 9 / 16;
    let trunk: Vec<f32> = (HEIGHT / 4..HEIGHT * 3 / 4)
        .flat_map(|y| across.clone().map(move |x| (y * WIDTH + x) as usize))
        .map(|at| light[at][1])
        .collect();
    let effective = harness.renderer.settings_readout().effective;
    let traced = effective.ray_traced_shadows == settings.ray_traced_shadows
        && effective.ambient_occlusion == settings.ambient_occlusion
        && effective.global_illumination == settings.global_illumination;
    traced.then(|| trunk.iter().sum::<f32>() / trunk.len() as f32)
}

#[test]
fn a_trunk_that_bows_is_as_light_to_leeward_as_one_in_calm_air() {
    let plain = RendererSettingsDescriptor {
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let mut unlike = Vec::new();
    for (what, settings) in [
        (
            "the sun's shadows",
            RendererSettingsDescriptor {
                ray_traced_shadows: true,
                ..plain
            },
        ),
        (
            "ambient occlusion",
            RendererSettingsDescriptor {
                ambient_occlusion: AmbientOcclusionMode::RayTraced,
                // Its rays start a fifth of this off the surface.
                ambient_occlusion_radius: 0.3,
                ..plain
            },
        ),
        (
            "global illumination",
            RendererSettingsDescriptor {
                antialiasing: Antialiasing::Temporal,
                global_illumination: GlobalIllumination::RayTraced,
                ..plain
            },
        ),
    ] {
        for scattered in [false, true] {
            let Some(calm) = leeward(settings, scattered, false) else {
                eprintln!("skipped: no {what} here");
                continue;
            };
            let windy = leeward(settings, scattered, true).expect("traced as in calm air");
            // Its bow brings it nearer the camera, in another gloss.
            if (windy / calm - 1.0).abs() > 0.12 {
                unlike.push(format!(
                    "{what}, scattered {scattered}: calm {calm:.3}, in the wind {windy:.3}"
                ));
            }
        }
    }
    assert!(unlike.is_empty(), "{unlike:#?}");
}
