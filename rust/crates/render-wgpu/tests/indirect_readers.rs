//! What has no ray-traced indirect light of its own reads the indirect light
//! volume: a lit splat figure, a blended part, a particle and mist beside a panel that
//! glows take on its colour, and lose it when it goes out, with ray-traced
//! global illumination for the rest of the world and without.

mod support;

use render_model::*;
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions};
use support::splat_glb::{splat_glb, Gaussian};
use support::*;

const FIGURE: u64 = 1;
const PANE: u64 = 2;
const MIST: u32 = 1;
const PANEL: u64 = 3;
const PARTICLE: u64 = 5;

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
/// panel behind it.
fn scene(harness: &mut Harness) {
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
    let (texture, _) = harness.resources.define_texture(
        "texture/dot",
        1,
        1,
        &[230, 230, 230, 255],
        TextureFilter::Nearest,
    );
    let mut ops = vec![
        texture,
        RenderDiff::DefineSpriteAtlas {
            atlas: SpriteAtlasDescriptor {
                id: "sprite/dot".to_owned(),
                texture: "texture/dot".to_owned(),
                frames: vec![SpriteFrameRect {
                    frame: 0,
                    uv_min: [0.0; 2],
                    uv_max: [1.0; 2],
                    size: None,
                }],
            },
        },
        // Lit as every particle is that is not unlit.
        RenderDiff::CreateSprite {
            handle: RenderHandle::new(PARTICLE),
            parent: None,
            sprite: SpriteInstanceDescriptor {
                asset: "sprite/dot".to_owned(),
                frame: 0,
                pivot: [0.5; 2],
                size: [0.6; 2],
                size_mode: SpriteSizeMode::World,
                billboard: BillboardMode::Spherical,
                tint: [1.0; 4],
                render_order: 0,
                depth: SpriteDepthPolicy::Default,
                layer: RenderLayer::Scene,
                viewport_placement: None,
                shading: SpriteShading::Lit,
                material: SpriteMaterialDescriptor {
                    lighting: SpriteLightingMode::Synthetic,
                    ..SpriteMaterialDescriptor::default()
                },
                visible: true,
                transform: transform([PLACES[2].1, 0.0, -3.0], 0.0, [1.0; 3]),
                attachment: SpriteAttachment::default(),
                metadata: RenderMetadata::default(),
            },
        },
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
    scene(&mut harness);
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
