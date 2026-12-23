//! Rays against heightfield tiles in their pages (`rusty::terrain_ray`,
//! #12193): they meet the ground the CPU picks and the picture draws, morph,
//! holes and materials included, let nothing through between cells, blocks
//! and tiles, and light a scene as the same ground's triangles do.

mod support;
mod terrain;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::{ProbeRay, RendererOptions};
use support::*;
use terrain::{Paint, Terrain};

const ALL: u8 = 0xff;

fn harness(gpu: render_wgpu::Gpu, settings: RendererSettingsDescriptor) -> Harness {
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings,
            ..RendererOptions::default()
        },
    );
    harness.renderer.set_ray_scene(true);
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.3, 0.4, 0.6, 1.0],
        }),
        directional([-0.8, -0.35, 0.3], true),
    ];
    for (name, color) in [
        ("material/ground", [0.8, 0.8, 0.8, 1.0]),
        ("material/rock", [0.7, 0.3, 0.2, 1.0]),
        ("material/moss", [0.2, 0.6, 0.2, 1.0]),
    ] {
        ops.push(RenderDiff::DefineMaterial {
            material: material(name, color, None),
        });
    }
    harness.apply(ops);
    harness
}

/// Render from `camera` until rays meet every tile: a frame builds only so
/// many of them.
fn build(harness: &mut Harness, camera: &RendererCompositionCamera) {
    for _ in 0..30 {
        harness.render(camera);
        let readout = harness.renderer.gpu_readout();
        if readout.ray_scene.is_some_and(|scene| scene.waiting == 0) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the ray scene does not settle");
}

fn rough(x: f64, z: f64) -> f32 {
    (0.9 * (x * 1.1).sin() * (z * 0.8).cos() + 1.4 * (x / 7.0).sin() + 1.1 * (z / 5.0).cos()) as f32
}

fn holed(x: f64, z: f64) -> f32 {
    if (x - 9.0).hypot(z + 2.0) < 2.2 || (x + 17.0).hypot(z - 11.0) < 5.0 {
        f32::NAN
    } else {
        rough(x, z)
    }
}

fn painted(terrain: Terrain) -> Terrain {
    terrain.painted(
        Paint {
            tint: |x, z| {
                let wave = |v: f64| 0.6 + 0.4 * v.sin() as f32;
                [wave(x * 0.7), wave(z * 0.9), wave(x + z), 1.0]
            },
            material: |x, z| {
                if x + 2.0 * (z * 0.8).sin() < 2.0 {
                    0
                } else {
                    1 + u32::from(z > (x * 1.1).sin())
                }
            },
        },
        &["material/ground", "material/rock", "material/moss"],
    )
}

/// A number in 0 to 1 for `index`, evenly spread.
fn spread(index: u32, step: f64) -> f32 {
    (f64::from(index) * step).fract() as f32
}

/// Rays from over the ground, steep to grazing, `count` of them.
fn rays(count: u32) -> Vec<ProbeRay> {
    (0..count)
        .map(|index| {
            let turn = spread(index, 0.618_033_988_7) * std::f32::consts::TAU;
            let fall = 0.01 + 3.0 * spread(index, 0.754_877_666_2).powi(3);
            let length = (1.0 + fall * fall).sqrt();
            ProbeRay {
                origin: [
                    60.0 * (spread(index, 0.569_840_290_9) - 0.5),
                    5.0 + 3.0 * spread(index, 0.324_717_957_2),
                    60.0 * (spread(index, 0.445_041_867_9) - 0.5),
                ],
                direction: [turn.cos() / length, -fall / length, turn.sin() / length],
                reach: 90.0,
                mask: ALL,
            }
        })
        .collect()
}

/// Whether a ray is under the ground `distance` along.
fn under(terrain: &Terrain, ray: &ProbeRay, distance: f32) -> bool {
    let at: [f32; 3] =
        std::array::from_fn(|axis| ray.origin[axis] + ray.direction[axis] * distance);
    terrain
        .pick([at[0], 50.0, at[2]], [0.0, -1.0, 0.0])
        .is_some_and(|down| 50.0 - down > f64::from(at[1]))
}

#[test]
fn rays_meet_the_ground_the_picker_finds() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    for (name, terrain) in [
        ("rough", Terrain::new(rough)),
        ("painted", painted(Terrain::new(rough))),
        ("holed", painted(Terrain::new(holed))),
        (
            "uneven",
            Terrain::rings(rough, 12, &[(0.25, 9.0), (0.75, 30.0), (2.25, 100.0)]),
        ),
    ] {
        let mut harness = harness(gpu.clone(), RendererSettingsDescriptor::DEFAULT);
        let mut terrain = terrain;
        // Near a tile's edge the finer ring is part way to the coarser.
        for focus in [[0.0, 0.0], [5.3, -2.1], [7.9, 3.0]] {
            harness.apply(terrain.settle(focus));
            build(&mut harness, &camera([0.0, 9.0, 11.0], 0.0, -38.0));
            let rays = rays(20_000);
            let hits = harness.renderer.trace_rays(&rays);
            let (mut met, mut apart, mut below, mut worst) = (0, 0, 0, 0.0f64);
            for (ray, hit) in rays.iter().zip(&hits) {
                // Through a hole a ray may come up under the ground, where
                // it meets the underside. The picker takes the upper face.
                if hit
                    .as_ref()
                    .is_some_and(|hit| under(&terrain, ray, hit.distance - 0.02))
                {
                    below += 1;
                    continue;
                }
                let picked = terrain
                    .pick(ray.origin, ray.direction)
                    .filter(|distance| *distance < f64::from(ray.reach));
                match (picked, hit) {
                    (Some(picked), Some(hit)) => {
                        met += 1;
                        let step = (picked - f64::from(hit.distance)).abs();
                        // A ray that grazes a crest may meet it or the next.
                        if step > 1e-3 {
                            apart += 1;
                        } else {
                            worst = worst.max(step);
                        }
                    }
                    (None, None) => {}
                    _ => apart += 1,
                }
            }
            eprintln!(
                "{name} {focus:?}: {met} met, {apart} apart, {below} from below, worst {worst:.5}"
            );
            assert!(met > 8_000, "{name}: {met}");
            assert!(
                below == 0 || name == "holed" && below < 100,
                "{name}: {below}"
            );
            assert!(apart <= 2, "{name} {focus:?}: {apart} of {met}");
        }
        let readout = harness.renderer.gpu_readout();
        assert_eq!(readout.terrain_pages.expanded, 0, "{name}");
        let scene = readout.ray_scene.expect("a ray scene");
        assert!(scene.terrain_blases > 0 && scene.triangles == 0, "{name}");
    }
}

/// Straight down and slanting onto cell edges, corners, diagonals, blocks'
/// and tiles' edges, every ray meets the ground.
#[test]
fn nothing_passes_between_cells() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    let mut harness = harness(gpu, RendererSettingsDescriptor::DEFAULT);
    let mut terrain = painted(Terrain::new(rough));
    harness.apply(terrain.settle([1.3, 0.4]));
    build(&mut harness, &camera([0.0, 9.0, 11.0], 0.0, -38.0));
    let mut rays = Vec::new();
    for row in 0..160 {
        for column in 0..160 {
            let at = [column, row].map(|step| f32::from(step as u8) * 0.25 - 20.0);
            for lean in [[0.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.7, 0.7]] {
                rays.push(ProbeRay {
                    origin: [at[0] - 6.0 * lean[0], 6.0, at[1] - 6.0 * lean[1]],
                    direction: [lean[0], -1.0, lean[1]],
                    reach: 20.0,
                    mask: ALL,
                });
            }
        }
    }
    let missed = harness
        .renderer
        .trace_rays(&rays)
        .iter()
        .filter(|hit| hit.is_none())
        .count();
    assert_eq!(missed, 0, "of {}", rays.len());
}

/// A hillside a few hundred metres off, kilometres from the world's origin,
/// does not shade itself: the rays start off the surface the picture drew, to
/// its last row and column.
#[test]
fn far_ground_does_not_shade_itself() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    // Nearly six kilometres from the world's origin.
    const EYE: [f64; 3] = [4418.4, 95.7, -3775.2];
    // It rises along the sun's way, so the sun meets all of it.
    let hill = |x: f64, z: f64| {
        let along = (x - EYE[0]) * -0.936 + (z - EYE[2]) * 0.351;
        (50.0 + 0.7 * (along - 60.0).max(0.0)) as f32
    };
    let cameras = [-135.0, -120.0, -110.0, -95.0, -80.0].map(|yaw| RendererCompositionCamera {
        projection: RendererCameraProjection::Perspective {
            fov_y_degrees: 60.0,
            near: 0.5,
            far: 6000.0,
        },
        ..camera(EYE, yaw, 4.0)
    });
    let pictures = [false, true].map(|traced| {
        let mut harness = harness(
            gpu.clone(),
            RendererSettingsDescriptor {
                shadows: traced,
                ray_traced_shadows: traced,
                ..RendererSettingsDescriptor::DEFAULT
            },
        );
        let terrain = Terrain::rings(hill, 8, &[(4.0, 96.0), (16.0, 700.0)]);
        harness.apply(painted(terrain).settle([EYE[0], EYE[2]]));
        build(&mut harness, &cameras[0]);
        cameras.clone().map(|camera| harness.render(&camera).1)
    });
    for (index, (lit, traced)) in pictures[0].iter().zip(&pictures[1]).enumerate() {
        keep(&format!("ray-far-{index}"), traced);
        keep(&format!("lit-far-{index}"), lit);
        let shaded = lit
            .as_chunks::<4>()
            .0
            .iter()
            .zip(traced.as_chunks::<4>().0)
            .filter(|(lit, traced)| lit[1].abs_diff(traced[1]) > 4)
            .count();
        let pixels = lit.len() / 4;
        eprintln!("view {index}: shaded {shaded} of {pixels}");
        assert!(
            shaded * 10_000 < pixels,
            "view {index}: {shaded} of {pixels}"
        );
    }
}

/// Ground cut out by its tint's alpha and by its material's texture, over a
/// floor that shows what comes through.
fn cut(harness: &mut Harness) -> Terrain {
    let texture = harness.resources.texture(
        "texture/lattice",
        8,
        8,
        &checker(8, [255; 4], [255, 255, 255, 60]),
        TextureWrap::Repeat,
    );
    let cut = |id, texture| RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            double_sided: true,
            ..material(id, [0.8, 0.8, 0.8, 1.0], texture)
        },
    };
    harness.apply(vec![
        RenderDiff::DefineTexture { texture },
        cut("material/lattice", Some("texture/lattice")),
        cut("material/torn", None),
        static_mesh("mesh/under", floor(80.0), "material/ground"),
        instance(
            500,
            None,
            "mesh/under",
            transform([0.0, -7.0, 0.0], 0.0, [1.0; 3]),
        ),
    ]);
    // One tile fills the view: rays meet no skirts, which the triangles have
    // below their tiles' edges, in the way of light that comes through.
    let terrain = Terrain::rings(rough, 128, &[(0.5, 32.0)]).placed([-32.0, 0.0, -48.0]);
    terrain.painted(
        Paint {
            tint: |x, z| {
                let alpha = 0.5 + 0.5 * (x * 1.3).sin() * (z * 1.1).cos();
                [1.0, 1.0, 1.0, if x < 32.0 { alpha as f32 } else { 1.0 }]
            },
            material: |x, _| u32::from(x < 32.0),
        },
        &["material/lattice", "material/torn"],
    )
}

/// Every kind of ray over pages, as over the triangles they are expanded to: whole ground with holes, and ground with cut-outs.
#[test]
fn a_page_lights_a_scene_as_its_triangles_do() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    let still = RendererSettingsDescriptor {
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    for (name, settings, frames, limit) in [
        (
            "shadows",
            RendererSettingsDescriptor {
                ray_traced_shadows: true,
                ..still
            },
            2,
            0.3,
        ),
        (
            "occlusion",
            RendererSettingsDescriptor {
                ambient_occlusion: AmbientOcclusionMode::RayTraced,
                // As far as the hills are apart.
                ambient_occlusion_radius: 6.0,
                ..still
            },
            2,
            0.3,
        ),
        (
            "direct",
            RendererSettingsDescriptor {
                ray_traced_direct_light: true,
                ..still
            },
            2,
            0.3,
        ),
        (
            "reflections",
            RendererSettingsDescriptor {
                ray_traced_reflections: true,
                screen_reflections: ScreenReflectionsQuality::Off,
                ..still
            },
            2,
            0.3,
        ),
        (
            "light",
            RendererSettingsDescriptor {
                global_illumination: GlobalIllumination::RayTraced,
                antialiasing: Antialiasing::Temporal,
                ..still
            },
            40,
            1.5,
        ),
    ] {
        for ground in ["holed", "cut"] {
            let name = format!("{ground}-{name}");
            let draw = |settings, triangles| {
                let mut harness = harness(gpu.clone(), settings);
                harness.renderer.set_ray_gi_without_denoiser(true);
                harness.renderer.set_ray_terrain_triangles(triangles);
                harness.apply(vec![RenderDiff::CreateLight {
                    handle: RenderHandle::new(501),
                    parent: None,
                    light: LightDescriptor::Ambient {
                        color: [1.0; 3],
                        intensity: 0.6,
                        enabled: true,
                        shadow_intent: LightShadowIntent::Disabled,
                        shadow: Default::default(),
                        range: None,
                    },
                }]);
                // One ring, whose ground never morphs: the triangles are the
                // tiles' unmorphed ones.
                let mut terrain = match ground {
                    "cut" => cut(&mut harness),
                    _ => painted(Terrain::rings(holed, 8, &[(0.5, 32.0)])),
                };
                harness.apply(terrain.settle([0.0, 0.0]));
                // A mirror that has the ground before it in it.
                harness.apply(vec![
                    RenderDiff::DefineMaterial {
                        material: RenderMaterialDescriptor {
                            metalness: 1.0,
                            roughness: 0.05,
                            screen_reflection: 0.4,
                            ..material("material/mirror", [1.0; 4], None)
                        },
                    },
                    static_mesh(
                        "mesh/mirror",
                        box_mesh([-8.0, -4.0, -12.2], [8.0, 6.0, -12.0], |_| 0),
                        "material/mirror",
                    ),
                    instance(502, None, "mesh/mirror", transform([0.0; 3], 0.0, [1.0; 3])),
                ]);
                let camera = camera([0.0, 7.0, 13.0], 0.0, -28.0);
                build(&mut harness, &camera);
                for _ in 0..frames {
                    harness.render(&camera);
                }
                let picture = harness.render(&camera).1;
                let readout = harness.renderer.gpu_readout();
                assert_eq!(readout.terrain_pages.expanded > 0, triangles, "{name}");
                keep(
                    &format!(
                        "ray-{name}-{}",
                        if triangles { "triangles" } else { "pages" }
                    ),
                    &picture,
                );
                picture
            };
            let [pages, expanded] = [false, true].map(|triangles| draw(settings, triangles));
            let without = RendererSettingsDescriptor {
                antialiasing: settings.antialiasing,
                screen_reflections: settings.screen_reflections,
                ..still
            };
            let apart = mean_byte_difference(&pages, &expanded);
            let brought = mean_byte_difference(&pages, &draw(without, false));
            eprintln!("{name}: {apart:.3} apart, {brought:.3} from the picture without rays");
            assert!(
                brought > 0.1 && apart < limit && apart < brought * 0.5,
                "{name}: {apart} apart, where the rays change {brought}"
            );
        }
    }
}

/// Solid ground casts whole beside a cut-out. Without global illumination
/// its tiles have no material row, and theirs lie past the last cut-out's.
#[test]
fn solid_ground_casts_whole_beside_a_cut_out() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    let draw = |traced, clear_card| {
        let mut harness = harness(
            gpu.clone(),
            RendererSettingsDescriptor {
                shadows: traced,
                ray_traced_shadows: traced,
                ..RendererSettingsDescriptor::DEFAULT
            },
        );
        if clear_card {
            // The first part of the scene, so the only row.
            harness.apply(vec![
                RenderDiff::DefineMaterial {
                    material: RenderMaterialDescriptor {
                        alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
                        double_sided: true,
                        ..material("material/clear", [1.0, 1.0, 1.0, 0.0], None)
                    },
                },
                static_mesh("mesh/clear", floor(1.0), "material/clear"),
                instance(
                    500,
                    None,
                    "mesh/clear",
                    transform([0.0, 6.0, 0.0], 0.0, [1.0; 3]),
                ),
            ]);
        }
        harness.apply(painted(Terrain::rings(rough, 8, &[(0.5, 32.0)])).settle([0.0, 0.0]));
        let camera = camera([0.0, 7.0, 13.0], 0.0, -28.0);
        build(&mut harness, &camera);
        harness.render(&camera);
        harness.render(&camera).1
    };
    let (alone, beside, lit) = (draw(true, false), draw(true, true), draw(false, false));
    let shaded = mean_byte_difference(&alone, &lit);
    let apart = mean_byte_difference(&alone, &beside);
    eprintln!("the hills' shadows change {shaded:.3}, a clear card {apart:.3}");
    assert!(shaded > 1.0, "{shaded}");
    assert!(apart < 0.01, "{apart} of {shaded}");
}
