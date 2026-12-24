//! A mesh of cubes is sent and kept as its faces (`MeshPayloadSource::CubeFaces`),
//! draws from them, and is met by rays in them, as the streams they stand for
//! are.

mod support;

use std::collections::BTreeMap;

use engine_spatial::{MaterialVoxel, SurfaceMeshOptions, VoxelCollisionScene};
use render_model::*;
use render_projection::{voxel_material_id, VoxelProjectionInstance, VoxelRenderProjector};
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions};
use support::*;

const CORNER: [i64; 3] = [110_248, 0, -36_920];
const CHUNKS: usize = 9;

/// Hills of cubes over nine chunks, their tiles turned and their corners
/// shaded, 110 km from the grid's origin; with a shaft dug in one of them.
fn hills(dug: bool) -> VoxelCollisionScene {
    let voxels = (0..32).flat_map(|x: i64| {
        (0..32).flat_map(move |z: i64| {
            let height = 3 + (x * 5 + z * 3) % 7 / 2 + (x / 9 + z / 7) % 3;
            let floor = dug && (13..19).contains(&x) && (19..23).contains(&z);
            let height = if floor { 1 } else { height };
            (0..height).map(move |y| MaterialVoxel {
                address: [CORNER[0] + x, CORNER[1] + y, CORNER[2] + z],
                material_slot: 1 + (x / 5 + y) as u16 % 2,
                state: ((x + z) / 6 % 4) as u16,
            })
        })
    });
    let options = SurfaceMeshOptions {
        vertex_occlusion: 0.8,
        ..SurfaceMeshOptions::default()
    };
    VoxelCollisionScene::from_material_voxels_with_mesh_options(1.0, 16, voxels, options)
        .expect("voxel scene")
}

/// How the hills are drawn: the first is the way they are, the others what it
/// is compared with.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Drawn {
    Faces,
    /// The faces, which the renderer makes streams of.
    Triangles,
    /// Streams from the start.
    Streams,
}

struct Case {
    name: &'static str,
    settings: RendererSettingsDescriptor,
    /// What the second of the two materials is, the first being plain.
    second: fn(&mut RenderMaterialDescriptor),
    /// Faces are split between their brighter corners, as a body's are.
    brighter: bool,
    /// The cells of its pictures a cell covers along a side.
    tile_scale: u32,
    wireframe: bool,
    /// Frames before the picture.
    frames: u32,
}

const CASE: Case = Case {
    name: "plain",
    settings: RendererSettingsDescriptor::DEFAULT,
    second: |_| {},
    brighter: false,
    tile_scale: 1,
    wireframe: false,
    frames: 0,
};

/// Pictures of the hills, and of them dug into.
fn pictures(gpu: &Gpu, case: &Case, drawn: Drawn) -> [Vec<u8>; 2] {
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            settings: case.settings,
            cube_triangles: drawn == Drawn::Triangles,
            ..RendererOptions::default()
        },
    );
    harness.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, harness.renderer.samples());
    harness.renderer.set_ray_gi_without_denoiser(true);
    let checks = (0..64 * 64).flat_map(|at| match (at % 64 / 8 + at / 64 / 16) % 2 {
        0 => [230, 220, 200, 255],
        _ => [40, 50, 70, 60],
    });
    let checks: Vec<u8> = checks.collect();
    let texture =
        (harness.resources).texture("texture/checks", 64, 64, &checks, TextureWrap::Repeat);
    let ground = |slot: u16, tint| {
        let mut ground = material(&voxel_material_id(slot), tint, Some(&texture.id));
        // Tiles four cells wide.
        ground.voxel_surface = Some(VoxelSurfaceDescriptor {
            schema_version: 1,
            filter: TextureFilter::Nearest,
            wrap: TextureWrap::Repeat,
            alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
            mapping: VoxelSurfaceMappingDescriptor::Repeat {
                texture: texture.id.clone(),
                texture_version: texture.version,
                texture_identity: texture.identity.clone().unwrap(),
                tile_scale_cells: [4.0; 2],
                tile_origin_cells: [0.0; 2],
            },
        });
        ground
    };
    let mut second = ground(2, [0.9, 0.6, 0.4, 1.0]);
    (case.second)(&mut second);
    let materials = BTreeMap::from([(1, ground(1, [1.0; 4])), (2, second)]);
    harness.apply(vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.3, 0.4, 0.6, 1.0],
        }),
        directional([-0.6, -0.7, -0.35], true),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(78),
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
    let mut projector = VoxelRenderProjector::new();
    [false, true].map(|dug| {
        let mut frame = projector.project(
            &[VoxelProjectionInstance {
                instance_id: "hills".to_owned(),
                asset_id: "hills".to_owned(),
                transform: transform([-110_264.0, -14.0, 36_880.0], 0.0, [1.0; 3]),
                scene: &hills(dug),
            }],
            &materials,
        );
        let mut meshes = 0;
        for payload in frame.frame.mesh_payloads_mut() {
            let MeshPayloadSource::CubeFaces(cubes) = &mut payload.source else {
                panic!("a chunk of cubes is sent as its faces");
            };
            meshes += 1;
            cubes.shape.brighter_diagonal = case.brighter;
            cubes.shape.tile_scale = case.tile_scale;
            if drawn == Drawn::Streams {
                payload.source = cubes.inline();
            }
            payload.validate().expect("either form of it is whole");
        }
        assert!(if dug {
            (1..CHUNKS).contains(&meshes)
        } else {
            meshes == CHUNKS
        });
        for op in &mut frame.frame.ops {
            if let RenderDiff::Create { node, .. } = op {
                node.material.wireframe = case.wireframe;
            }
        }
        harness.apply(frame.frame.ops);
        let view = camera([0.0, 0.0, 0.0], 0.0, -30.0);
        for _ in 0..case.frames {
            harness.render(&view);
        }
        let picture = harness.render(&view).1;
        // The settings asked for are the ones in force.
        let readout = harness.renderer.gpu_readout();
        let traced = case.settings.ray_traced_shadows
            || case.settings.ambient_occlusion == AmbientOcclusionMode::RayTraced
            || case.settings.global_illumination == GlobalIllumination::RayTraced;
        assert_eq!(readout.ray_scene.is_some(), traced, "{}", case.name);
        // A megabyte as streams, 216 bytes a face where the face is eight.
        let held = harness.renderer.mesh_memory().gpu_bytes;
        assert_eq!(held < 1_000_000 / 20, drawn == Drawn::Faces, "{held}");
        let when = if dug { "dug" } else { "whole" };
        keep(&format!("cubes-{}-{drawn:?}-{when}", case.name), &picture);
        picture
    })
}

/// The pictures of `case` drawn each of `ways`: none of one colour, and the
/// hills not as they are dug into.
fn drawn_each_way<const N: usize>(gpu: &Gpu, case: &Case, ways: [Drawn; N]) -> [[Vec<u8>; 2]; N] {
    let drawn = ways.map(|way| pictures(gpu, case, way));
    let [whole, dug] = &drawn[0];
    let pixels = whole.as_chunks::<4>().0;
    assert!(pixels.iter().any(|pixel| *pixel != pixels[0]));
    assert_ne!(whole, dug, "{}: the shaft shows", case.name);
    drawn
}

fn masked(material: &mut RenderMaterialDescriptor) {
    material.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
    material.double_sided = true;
    let surface = material.voxel_surface.as_mut().expect("tiles");
    surface.alpha_mode = VoxelSurfaceAlphaModeDescriptor::Mask { cutoff: 0.5 };
}

fn glass(material: &mut RenderMaterialDescriptor) {
    material.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    material.color[3] = 0.6;
}

fn glowing(material: &mut RenderMaterialDescriptor) {
    material.emission_color = [1.0, 0.5, 0.2];
    material.emission_intensity = 3.0;
}

#[test]
fn a_mesh_of_cubes_draws_from_its_faces_as_from_its_streams() {
    let shadows = RendererSettingsDescriptor {
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let cases = [
        CASE,
        Case {
            name: "brighter",
            brighter: true,
            ..CASE
        },
        Case {
            name: "wide",
            tile_scale: 8,
            ..CASE
        },
        Case {
            name: "wireframe",
            wireframe: true,
            ..CASE
        },
        Case {
            name: "shadows",
            settings: shadows,
            ..CASE
        },
        Case {
            name: "masked",
            settings: shadows,
            second: masked,
            ..CASE
        },
        Case {
            name: "glass",
            settings: shadows,
            second: glass,
            brighter: true,
            ..CASE
        },
        Case {
            name: "occlusion",
            settings: RendererSettingsDescriptor {
                ambient_occlusion: AmbientOcclusionMode::ScreenSpace,
                antialiasing: Antialiasing::Temporal,
                gpu_culling: true,
                occlusion_culling: true,
                ..shadows
            },
            frames: 4,
            ..CASE
        },
    ];
    let gpu = gpu();
    for case in cases {
        let ways = [Drawn::Faces, Drawn::Triangles, Drawn::Streams];
        let [faces, triangles, streams] = drawn_each_way(&gpu, &case, ways);
        assert!(faces == triangles, "{}: from triangles", case.name);
        assert!(faces == streams, "{}: from streams", case.name);
    }
}

/// The ray scene is built of the faces' corners, and what a ray hits is read
/// from the face.
#[test]
fn rays_meet_a_mesh_of_cubes_in_its_faces_as_in_its_streams() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    let still = RendererSettingsDescriptor {
        antialiasing: Antialiasing::Off,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let sun = RendererSettingsDescriptor {
        shadows: true,
        ray_traced_shadows: true,
        ..still
    };
    let occlusion = RendererSettingsDescriptor {
        ambient_occlusion: AmbientOcclusionMode::RayTraced,
        ..still
    };
    let paths = RendererSettingsDescriptor {
        antialiasing: Antialiasing::Temporal,
        global_illumination: GlobalIllumination::RayTraced,
        ray_traced_direct_light: true,
        ray_traced_reflections: true,
        ..sun
    };
    let cases = [
        Case {
            name: "ray-sun",
            settings: sun,
            frames: 3,
            ..CASE
        },
        Case {
            name: "ray-masked",
            settings: sun,
            second: masked,
            frames: 3,
            ..CASE
        },
        Case {
            name: "ray-split",
            settings: sun,
            second: masked,
            brighter: true,
            tile_scale: 2,
            frames: 3,
            ..CASE
        },
        Case {
            name: "ray-occlusion",
            settings: occlusion,
            frames: 3,
            ..CASE
        },
        Case {
            name: "ray-paths",
            settings: paths,
            frames: 12,
            ..CASE
        },
        Case {
            name: "ray-glow",
            settings: paths,
            second: glowing,
            brighter: true,
            frames: 12,
            ..CASE
        },
    ];
    for case in cases {
        let ways = [Drawn::Faces, Drawn::Triangles];
        let [faces, triangles] = drawn_each_way(&gpu, &case, ways);
        // Two runs of the same paths are as far apart as that.
        let (some, all) = match case.settings.global_illumination {
            GlobalIllumination::RayTraced => (0.015, 0.6),
            _ => (0.0005, 0.02),
        };
        for (faces, triangles) in faces.iter().zip(&triangles) {
            let differing = differing_fraction(faces, triangles);
            let apart = mean_byte_difference(faces, triangles);
            eprintln!("{}: {differing:.5} differ, by {apart:.5}", case.name);
            assert!(differing < some && apart < all, "{}", case.name);
        }
    }
}
