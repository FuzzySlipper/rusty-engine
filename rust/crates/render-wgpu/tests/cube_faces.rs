//! A mesh of cubes is sent and kept as its faces (`MeshPayloadSource::CubeFaces`),
//! draws from them, and is met by rays in them, as the streams they stand for
//! are.

mod support;

use std::collections::{BTreeMap, HashSet};

use core_space::{ChunkDims, WorldPos};
use core_voxel::{VoxelShape, VoxelState, VoxelValue};
use engine_spatial::{MaterialVoxel, SurfaceMeshOptions, VoxelCollisionScene};
use render_model::*;
use render_projection::{
    cube_mesh, voxel_material_id, CubeMeshCells, VoxelBodyDrawing, VoxelBodyDrawings,
    VoxelBodyLook, VoxelLevelOfDetail, VoxelProjectionInstance, VoxelRenderProjector,
};
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions};
use support::*;
use svc_volume::{VoxelBodies, VoxelBody, VoxelBodyPose};

const CORNER: [i64; 3] = [110_248, 0, -36_920];
const CHUNKS: usize = 9;

/// The binary's tests share one `gpu.meshes` arena (`CHUNK_BYTES = 4 MiB`).
/// `cube_meshes_stay_batched_after_index_buffer_grows` uploads a ~3.8 MiB
/// inline mesh (`> FIRST_FACES`) when comparing against streams; if that
/// overlaps a multi-chunk inline upload on another thread, the chunks can
/// split across two arena buffers, changing `batch::by_material` draw order
/// and flipping 1 LSB on a 4x MSAA chunk-seam pixel under reverse-Z
/// `GreaterEqual`. Hold a read guard around ordinary inline uploads and a
/// write guard around the oversized inline upload so they never collide.
static INLINE_ARENA: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn inline_arena_shared() -> std::sync::RwLockReadGuard<'static, ()> {
    INLINE_ARENA
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn inline_arena_exclusive() -> std::sync::RwLockWriteGuard<'static, ()> {
    INLINE_ARENA
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Hills of cubes over nine chunks, their tiles turned and their corners
/// shaded, 110 km from the grid's origin; with a shaft dug in two of them, one
/// near and one drawn from wider cubes where there are levels.
fn hills(dug: bool) -> VoxelCollisionScene {
    cut_hills(dug, false)
}

/// The hills, with the cubes on top cut in every way there is.
fn cut_hills(dug: bool, cut: bool) -> VoxelCollisionScene {
    let shapes: Vec<_> = VoxelShape::all().collect();
    let shapes = &shapes;
    let voxels = (0..32).flat_map(|x: i64| {
        (0..32).flat_map(move |z: i64| {
            let height = 3 + (x * 5 + z * 3) % 7 / 2 + (x / 9 + z / 7) % 3;
            let floor = dug && (13..19).contains(&x) && (19..27).contains(&z);
            let height = if floor { 1 } else { height };
            (0..height).map(move |y| MaterialVoxel {
                address: [CORNER[0] + x, CORNER[1] + y, CORNER[2] + z],
                material_slot: 1 + (x / 5 + y) as u16 % 2,
                state: {
                    let turned = VoxelState::from_raw(((x + z) / 6 % 4) as u16).unwrap();
                    let shape = shapes[(x * 7 + z * 3) as usize % shapes.len()];
                    let top = cut && y + 1 == height;
                    if top {
                        turned.with_shape(shape)
                    } else {
                        turned
                    }
                    .raw()
                },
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

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    settings: RendererSettingsDescriptor,
    /// What the second of the two materials is, the first being plain.
    second: fn(&mut RenderMaterialDescriptor),
    /// Faces are split between their brighter corners, as a body's are.
    brighter: bool,
    /// The cells of its pictures a cell covers along a side.
    tile_scale: f64,
    wireframe: bool,
    /// The far ones are drawn from wider cubes.
    levels: bool,
    /// The cubes on top are cut.
    cut: bool,
    /// Frames before the picture.
    frames: u32,
}

const CASE: Case = Case {
    name: "plain",
    settings: RendererSettingsDescriptor::DEFAULT,
    second: |_| {},
    brighter: false,
    tile_scale: 1.0,
    wireframe: false,
    levels: false,
    cut: false,
    frames: 0,
};

/// The light and sky the hills are drawn in, and their materials.
fn stage(
    gpu: &Gpu,
    case: &Case,
    drawn: Drawn,
) -> (Harness, BTreeMap<u16, RenderMaterialDescriptor>) {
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
    (harness, materials)
}

/// Pictures of the hills, and of them dug into.
fn pictures(gpu: &Gpu, case: &Case, drawn: Drawn) -> [Vec<u8>; 2] {
    let _arena = (drawn != Drawn::Faces).then(inline_arena_shared);
    let (mut harness, materials) = stage(gpu, case, drawn);
    let mut projector = VoxelRenderProjector::new();
    if case.levels {
        let level = VoxelLevelOfDetail {
            viewer: [0, 1, 2].map(|axis| CORNER[axis] as f64),
            coarse_distance: 10.0,
            relief_distance: 0.0,
            zoom: None,
        };
        projector.set_level_of_detail("hills", Some(level));
    }
    [false, true].map(|dug| {
        let mut scene = cut_hills(dug, case.cut);
        scene.set_coarse_meshes(case.levels);
        let mut frame = projector.project(
            &[VoxelProjectionInstance {
                instance_id: "hills".to_owned(),
                asset_id: "hills".to_owned(),
                transform: transform([-110_264.0, -14.0, 36_880.0], 0.0, [1.0; 3]),
                scene: &scene,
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
            cubes.shape.tile_scale *= case.tile_scale;
            if drawn == Drawn::Streams {
                payload.source = cubes.inline();
            }
            payload.validate().expect("either form of it is whole");
        }
        assert_eq!(projector.coarse_chunk_count("hills") > 0, case.levels);
        assert!(if case.levels {
            meshes > 1
        } else if dug {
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
        let most = if case.cut { 100_000 } else { 1_000_000 / 20 };
        assert_eq!(held < most, drawn == Drawn::Faces, "{held}");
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
            tile_scale: 8.0,
            ..CASE
        },
        Case {
            name: "levels",
            settings: shadows,
            levels: true,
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
            name: "cut",
            settings: shadows,
            cut: true,
            ..CASE
        },
        Case {
            name: "cut-levels",
            settings: shadows,
            cut: true,
            levels: true,
            brighter: true,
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
/// Pieces that change to another level of detail come and go over a fifth of
/// a second, never leaving a hole, and leave nothing of what they were.
#[test]
fn pieces_change_their_level_of_detail_without_a_jump_or_a_hole() {
    let gpu = gpu();
    let (mut harness, materials) = stage(&gpu, &CASE, Drawn::Faces);
    let mut projector = VoxelRenderProjector::new();
    let mut scene = hills(false);
    scene.set_coarse_meshes(true);
    // Every level it goes through is applied before the next frame.
    let mut from_afar = |harness: &mut Harness, coarse_distance| {
        projector.set_level_of_detail(
            "hills",
            Some(VoxelLevelOfDetail {
                viewer: CORNER.map(|at| at as f64),
                coarse_distance,
                relief_distance: 0.0,
                zoom: None,
            }),
        );
        let mut came = HashSet::new();
        for _ in 0..12 {
            let instance = VoxelProjectionInstance {
                instance_id: "hills".to_owned(),
                asset_id: "hills".to_owned(),
                transform: transform([-110_264.0, -14.0, 36_880.0], 0.0, [1.0; 3]),
                scene: &scene,
            };
            let ops = projector.project(&[instance], &materials).frame.ops;
            for op in &ops {
                match op {
                    RenderDiff::Create { handle, .. } => _ = came.insert(*handle),
                    RenderDiff::Destroy { handle } => _ = came.remove(handle),
                    _ => {}
                }
            }
            harness.apply(ops);
        }
        came
    };
    let view = camera([0.0, 0.0, 0.0], 0.0, -30.0);
    from_afar(&mut harness, 1000.0);
    let fine = harness.render(&view).1;
    from_afar(&mut harness, 10.0);
    let at = |seconds: f64, harness: &mut Harness| {
        harness.renderer.set_presentation_time(seconds);
        let picture = harness.render(&view).1;
        keep(&format!("cubes-change-{seconds}"), &picture);
        picture
    };
    let [start, early, both, late, end] =
        [1.0, 1.05, 1.1, 1.15, 1.25].map(|seconds| at(seconds, &mut harness));
    let coarse = harness.render_fresh(&view).1;
    assert!(differing_fraction(&fine, &coarse) > 0.05);
    // A piece beside one that changed closes its side at once.
    assert!(differing_fraction(&fine, &start) < 0.01);
    assert_eq!(differing_fraction(&coarse, &end), 0.0);
    let sky = &fine[..4];
    let open = |picture: &[u8], at| picture[at..at + 4] == *sky;
    for (name, picture) in [("early", &early), ("both", &both), ("late", &late)] {
        assert!(differing_fraction(&fine, picture) > 0.01, "{name}");
        assert!(differing_fraction(&coarse, picture) > 0.01, "{name}");
        let holes = (0..picture.len())
            .step_by(4)
            .filter(|&at| open(picture, at) && !open(&fine, at) && !open(&coarse, at));
        assert_eq!(holes.count(), 0, "{name}");
    }
    // A game that is paused is drawn at one time, and the change ends all the same.
    from_afar(&mut harness, 1000.0);
    let paused = (0..60).map(|_| harness.render(&view).1).last().unwrap();
    assert_eq!(differing_fraction(&fine, &paused), 0.0);
    // What went is let go of.
    let mut fresh = harness.fresh(&view).0;
    let held = |renderer: &mut render_wgpu::Renderer| renderer.mesh_memory().gpu_bytes;
    assert_eq!(held(&mut harness.renderer), held(&mut fresh));

    // Pieces that move, as with a new world origin, leave none behind.
    at(2.0, &mut harness);
    let came = from_afar(&mut harness, 10.0);
    assert!(!came.is_empty());
    at(2.01, &mut harness);
    let away = came.into_iter().map(|handle| RenderDiff::Update {
        handle,
        transform: Some(transform([0.0, 500.0, 0.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    });
    harness.apply(away.collect());
    let moved = harness.render(&view).1;
    assert!(open(
        &moved,
        4 * (WIDTH * (HEIGHT - 1) + WIDTH / 2) as usize
    ));
    assert_eq!(
        differing_fraction(&moved, &harness.render_fresh(&view).1),
        0.0
    );
}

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
            name: "ray-cut",
            settings: sun,
            cut: true,
            frames: 3,
            ..CASE
        },
        Case {
            name: "ray-cut-paths",
            settings: paths,
            cut: true,
            frames: 12,
            ..CASE
        },
        Case {
            name: "ray-levels",
            settings: sun,
            levels: true,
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
            tile_scale: 2.0,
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

    // A tree of wider cubes: holes in its leaves let the sun through where
    // the picture has them.
    let case = Case {
        name: "ray-wide",
        settings: sun,
        second: masked,
        frames: 3,
        ..CASE
    };
    let [faces, triangles] = [Drawn::Faces, Drawn::Triangles]
        .map(|way| wood(&gpu, &case, way, Wood::Copies(&[(1, 0.0)], None), 5));
    let differing = differing_fraction(&faces, &triangles);
    assert_eq!(differing, 0.0, "{}", case.name);
}

const CELL: f64 = 0.125;
/// A tree's box of cells, and the corner of its trunk that stands on the
/// ground.
const BOX: [u32; 3] = [24, 40, 24];
const FOOT: [u32; 3] = [10, 0, 10];

/// A trunk four cells wide under a crown with holes in it.
fn tree() -> VoxelBody {
    let dims = ChunkDims::new(BOX[0], BOX[1], BOX[2]).unwrap();
    let mut cells = vec![VoxelValue::EMPTY; dims.volume() as usize];
    for (index, cell) in cells.iter_mut().enumerate() {
        let index = index as u32;
        let [x, y, z] = [
            index % BOX[0],
            index / BOX[0] % BOX[1],
            index / BOX[0] / BOX[1],
        ];
        let trunk = (10..14).contains(&x) && (10..14).contains(&z) && y < 26;
        let off = [x as f32 - 11.5, (y as f32 - 28.0) * 0.9, z as f32 - 11.5];
        let away = off.map(|off| off * off).iter().sum::<f32>().sqrt();
        let gone = (x / 3 * 7 + y / 2 * 5 + z / 3 * 11) % 5 == 0;
        if trunk {
            *cell = VoxelValue::solid_raw(1);
        } else if away < 10.5 && !gone {
            *cell = VoxelValue::solid_raw(2);
        }
    }
    VoxelBody::new(dims, CELL, &cells).unwrap()
}

/// What a wood's trees are drawn as.
#[derive(Clone, Copy, PartialEq)]
enum Wood {
    /// Copies of one mesh, or of its lighter ones, or of its cards.
    Copies(&'static [(u32, f32)], Option<f32>),
    /// The first copy's cells as a body in its place.
    Body,
}

const PLACES: [([f32; 3], f32); 5] = [
    ([-1.6, -2.0, -7.0], 0.4),
    ([2.6, -2.0, -8.5], 2.1),
    ([-5.5, -2.0, -13.0], 3.3),
    ([1.0, -2.0, -17.0], 5.0),
    ([7.5, -2.0, -19.0], 1.2),
];

fn wood(gpu: &Gpu, case: &Case, drawn: Drawn, wood: Wood, copies: usize) -> Vec<u8> {
    let _arena = (drawn != Drawn::Faces).then(inline_arena_shared);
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
    let bark: Vec<u8> = (0..32 * 32)
        .flat_map(|at| match (at % 32 / 8 + at / 32 / 8) % 2 {
            0 => [240, 200, 150, 255],
            _ => [130, 90, 60, 90],
        })
        .collect();
    let texture = (harness.resources).texture("texture/bark", 32, 32, &bark, TextureWrap::Repeat);
    let tiled = |slot: u16, tint| {
        let mut material = material(&voxel_material_id(slot), tint, Some(&texture.id));
        material.voxel_surface = Some(VoxelSurfaceDescriptor {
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
        material
    };
    let mut leaf = tiled(2, [0.4, 0.8, 0.3, 1.0]);
    (case.second)(&mut leaf);
    let materials = BTreeMap::from([
        (voxel_material_id(1), tiled(1, [1.0; 4])),
        (voxel_material_id(2), leaf),
    ]);
    let look = VoxelBodyLook {
        materials: [1, 2].map(|slot| (slot, voxel_material_id(slot))).into(),
        corner_occlusion: 0.7,
        ..VoxelBodyLook::default()
    };
    let tree = tree();
    let mut ops = vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.3, 0.4, 0.6, 1.0],
        }),
        RenderDiff::Environment(EnvironmentOp::SetWind {
            wind: Some(WindDescriptor {
                direction: [1.0, 0.0],
                strength: 0.6,
                gust: 0.0,
            }),
        }),
        directional([-0.6, -0.7, -0.35], true),
    ];
    ops.extend(
        (materials.values()).map(|material| RenderDiff::DefineMaterial {
            material: material.clone(),
        }),
    );
    ops.extend(coloured_mesh("floor", floor(60.0), [0.5, 0.5, 0.4, 1.0]));
    let down = transform([0.0, -2.0, 0.0], 0.0, [1.0; 3]);
    ops.push(instance(400, None, "mesh/floor", down));
    let turn = |yaw: f32| [0.0, (yaw * 0.5).sin(), 0.0, (yaw * 0.5).cos()];
    match wood {
        Wood::Copies(levels, cards) => {
            let mut named = Vec::new();
            for &(doublings, start) in levels {
                let cells = CubeMeshCells {
                    cells: tree.cells(),
                    cell_size: CELL,
                    foot: FOOT,
                    texture_origin: [0; 3],
                    doublings,
                };
                let mesh = cube_mesh(cells, &look, |id| materials.get(id)?.voxel_tile_period());
                let mesh = mesh.unwrap().unwrap();
                mesh.payload.validate().unwrap();
                let asset = format!("mesh/tree-{doublings}");
                ops.push(RenderDiff::DefineStaticMesh {
                    asset: StaticMeshAsset {
                        asset: asset.clone(),
                        payload: mesh.payload,
                        material_slots: mesh.materials,
                        collision: MeshCollisionPolicy::VisualOnly,
                        deferred: false,
                    },
                });
                named.push((asset, start, None));
            }
            named.extend(cards.map(|start| {
                let cards = ScatterImpostor::default();
                (named[0].0.clone(), start, Some(cards))
            }));
            let mut levels = named.into_iter();
            let (asset, ..) = levels.next().unwrap();
            ops.push(RenderDiff::CreateScatterPatch {
                handle: RenderHandle::new(500),
                parent: None,
                patch: ScatterPatchDescriptor {
                    asset,
                    material_overrides: Vec::new(),
                    instances: (PLACES[..copies].iter())
                        .map(|&(translation, yaw)| ScatterInstance {
                            translation,
                            rotation: turn(yaw),
                            scale: 1.0,
                            tint: [1.0; 3],
                            rank: 0.5,
                        })
                        .collect(),
                    fade: ScatterFade::default(),
                    shadow_casting: ShadowCasting::Cast,
                    lods: levels
                        .map(|(asset, start, impostor)| ScatterLod {
                            asset,
                            material_overrides: Vec::new(),
                            start,
                            size: 0.0,
                            impostor,
                        })
                        .collect(),
                    lod_band: 0.0,
                    lod_size_band: 0.0,
                    casters: Vec::new(),
                    thinning: Default::default(),
                },
            });
        }
        Wood::Body => {
            let (place, yaw) = PLACES[0];
            // Where the grid's corner is, for a foot where the copy's is.
            let foot = FOOT.map(|at| f64::from(at) * CELL);
            let (sin, cos) = f64::from(yaw).sin_cos();
            let place = place.map(f64::from);
            let pose = VoxelBodyPose {
                translation: WorldPos::new(
                    place[0] - foot[0] * cos - foot[2] * sin,
                    place[1],
                    place[2] + foot[0] * sin - foot[2] * cos,
                ),
                rotation: turn(yaw).map(f64::from),
            };
            let mut bodies = VoxelBodies::default();
            let id = bodies.insert(tree.with_pose(pose));
            let mut meshes = VoxelBodyDrawings::new("body", 16, SurfaceMeshOptions::default());
            let body = bodies.get(id).unwrap();
            let way = VoxelBodyDrawing::Meshes;
            ops.extend(meshes.show(id, body, look, way, None, |_| true));
            let drawn = meshes.draw(&bodies, |id| materials.get(id)).unwrap();
            ops.extend(drawn.0);
        }
    }
    harness.apply(ops);
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    harness.renderer.set_animation_time(3.0);
    for _ in 0..case.frames {
        harness.render(&view);
    }
    let picture = harness.render(&view).1;
    let held = harness.renderer.mesh_memory().gpu_bytes;
    let way = match wood {
        Wood::Copies(levels, cards) => format!("{}-{}", levels.len(), cards.is_some()),
        Wood::Body => "body".to_owned(),
    };
    eprintln!("{} {drawn:?} {way}: {held} bytes", case.name);
    keep(&format!("wood-{}-{drawn:?}-{way}", case.name), &picture);
    picture
}

fn swaying(material: &mut RenderMaterialDescriptor) {
    material.wind = Some(MaterialWindDescriptor {
        bend: 0.3,
        flutter: 0.1,
        bow: 1.5,
    });
}

/// Copies of a mesh asset draw from its faces too, in every pass.
#[test]
fn placed_copies_of_a_mesh_of_cubes_draw_from_its_faces() {
    let gpu = gpu();
    let sunny = RendererSettingsDescriptor {
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let chosen = RendererSettingsDescriptor {
        ambient_occlusion: AmbientOcclusionMode::ScreenSpace,
        antialiasing: Antialiasing::Temporal,
        gpu_culling: true,
        occlusion_culling: true,
        ..sunny
    };
    let plain = Case {
        name: "plain",
        settings: sunny,
        ..CASE
    };
    let one: &[(u32, f32)] = &[(0, 0.0)];
    let lighter: &[(u32, f32)] = &[(0, 0.0), (1, 10.0), (2, 16.0)];
    let cases = [
        (plain, Wood::Copies(one, None)),
        (
            Case {
                name: "swaying",
                second: swaying,
                ..plain
            },
            Wood::Copies(one, None),
        ),
        (
            Case {
                name: "masked",
                second: masked,
                ..plain
            },
            Wood::Copies(one, None),
        ),
        (
            Case {
                name: "chosen",
                settings: chosen,
                frames: 4,
                ..plain
            },
            Wood::Copies(lighter, None),
        ),
        (
            Case {
                name: "cards",
                frames: 40,
                ..plain
            },
            Wood::Copies(one, Some(10.0)),
        ),
    ];
    for (case, trees) in cases {
        let [faces, triangles] =
            [Drawn::Faces, Drawn::Triangles].map(|way| wood(&gpu, &case, way, trees, 5));
        let differing = differing_fraction(&faces, &triangles);
        assert_eq!(differing, 0.0, "{}", case.name);
    }
}

/// A copy that is hit becomes a voxel body of its cells: nothing shows.
#[test]
fn a_placed_tree_becomes_a_body_of_its_cells_unseen() {
    let gpu = gpu();
    let case = Case {
        name: "hit",
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..CASE
    };
    let copy = wood(
        &gpu,
        &case,
        Drawn::Faces,
        Wood::Copies(&[(0, 0.0)], None),
        1,
    );
    let body = wood(&gpu, &case, Drawn::Faces, Wood::Body, 1);
    let differing = differing_fraction(&copy, &body);
    let apart = mean_byte_difference(&copy, &body);
    eprintln!("{differing:.5} differ, by {apart:.5}");
    // A copy's turn is kept in fewer bits than a body's, so an edge between
    // two pixels falls to the other one here and there.
    assert!(differing < 0.004 && apart < 0.12);
}

/// Cube meshes uploaded before and after `CubePages` grows its shared index
/// buffer past `FIRST_FACES` (16,384 faces) still share one buffer identity
/// and batch into a single multi-draw call, drawing identically to streams.
#[test]
fn cube_meshes_stay_batched_after_index_buffer_grows() {
    let gpu = gpu();
    let make_chunk = |edge: u32, checker: bool| {
        let dims = ChunkDims::cubic(edge).unwrap();
        let mut cells = vec![VoxelValue::EMPTY; dims.volume() as usize];
        for z in 0..edge {
            for y in 0..edge {
                for x in 0..edge {
                    if !checker || (x + y + z) % 2 == 0 {
                        let idx = (x + edge * (y + edge * z)) as usize;
                        cells[idx] = VoxelValue::solid_raw(1);
                    }
                }
            }
        }
        let body = VoxelBody::new(dims, 0.125, &cells).unwrap();
        let look = VoxelBodyLook {
            materials: BTreeMap::from([(1, voxel_material_id(1))]),
            corner_occlusion: 0.4,
            ..VoxelBodyLook::default()
        };
        let mesh = cube_mesh(
            CubeMeshCells {
                cells: body.cells(),
                cell_size: 0.125,
                foot: [0; 3],
                texture_origin: [0; 3],
                doublings: 0,
            },
            &look,
            |_| None,
        )
        .unwrap()
        .unwrap();
        mesh
    };
    let small_before = make_chunk(4, false);
    let large = make_chunk(18, true); // ~17,496 faces > FIRST_FACES (16,384)
    let small_after = make_chunk(4, false);
    let MeshPayloadSource::CubeFaces(ref large_faces) = large.payload.source else {
        panic!("expected CubeFaces");
    };
    assert!(
        large_faces.faces.len() > 16_384,
        "large mesh must trigger CubePages::quads growth: {}",
        large_faces.faces.len()
    );

    let run = |cube_triangles: bool| {
        let _arena = cube_triangles.then(inline_arena_exclusive);
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                cube_triangles,
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        let mut ops = vec![
            RenderDiff::DefineMaterial {
                material: material(&voxel_material_id(1), [0.8, 0.7, 0.6, 1.0], None),
            },
            directional([-0.5, -0.8, -0.4], true),
        ];
        for (i, (mesh, x)) in [
            (&small_before, -3.5_f32),
            (&large, -1.0_f32),
            (&small_after, 2.5_f32),
        ]
        .into_iter()
        .enumerate()
        {
            let asset = format!("mesh/cube-batch-{i}");
            ops.push(RenderDiff::DefineStaticMesh {
                asset: StaticMeshAsset {
                    asset: asset.clone(),
                    payload: mesh.payload.clone(),
                    material_slots: mesh.materials.clone(),
                    collision: MeshCollisionPolicy::VisualOnly,
                    deferred: false,
                },
            });
            ops.push(instance(
                10 + i as u64,
                None,
                &asset,
                transform([x, 0.0, -7.0], 0.0, [1.0; 3]),
            ));
        }
        harness.apply(ops);
        let view = camera([0.0, 1.5, 1.0], 0.0, -10.0);
        let first = harness.render(&view);
        let second = harness.render(&view);
        (first, second)
    };

    let ((faces_stats, faces_img), (cached_stats, _)) = run(false);
    let ((_, tri_img), _) = run(true);
    assert_eq!(faces_img, tri_img, "batched faces must match streams");
    assert_eq!(
        faces_stats.draw_calls,
        1 + faces_stats.shadow_layers,
        "all three cube meshes should share one multi-draw call per pass after buffer growth (got {} calls for {} draws across {} shadow layers)",
        faces_stats.draw_calls,
        faces_stats.draws,
        faces_stats.shadow_layers,
    );
    assert_eq!(cached_stats.shadow_layers, 0);
    assert_eq!(
        cached_stats.draw_calls, 1,
        "world pass should issue one multi-draw call for all three cube meshes"
    );
}

/// Relief decoupling keeps indirect-light probe bakes (and ray-scene entries
/// where ray queries exist) pinned to the whole-cube `ShadowCasting::Only`
/// sibling across relief swaps in both packed `CUBE_FACES` and expanded
/// `cube_triangles: true` stream modes, while unrelated `ShadowCasting::None`
/// packed cubes still contribute to probes.
#[test]
fn relief_decoupling_holds_in_packed_and_stream_modes_and_preserves_none_gi() {
    let gpu = gpu();
    let mut base_voxels = Vec::new();
    for x in 0..8 {
        for y in 0..8 {
            for z in 0..8 {
                if y == 0 || x == 0 || z == 0 {
                    base_voxels.push(MaterialVoxel {
                        address: [x, y, z],
                        material_slot: 1,
                        state: 0,
                    });
                }
            }
        }
    }
    let cut: Vec<bool> = (0..16 * 16)
        .map(|at| (at % 16 / 2 + at / 16 / 2) % 2 == 0)
        .collect();
    let reliefs = std::sync::Arc::new(svc_mesh::Reliefs::of([(
        1,
        std::sync::Arc::new(svc_mesh::CubeRelief::new(16, cut, 2, 0.2).unwrap()),
    )]));

    let mut whole_tris = Vec::new();
    for cube_triangles in [false, true] {
        let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            0.25,
            8,
            base_voxels.iter().copied(),
            SurfaceMeshOptions::default(),
        )
        .unwrap();
        scene.set_coarse_meshes(true);
        scene.set_reliefs(reliefs.clone());
        let materials = BTreeMap::from([(
            1,
            material(&voxel_material_id(1), [0.8, 0.7, 0.6, 1.0], None),
        )]);
        let mut projector = VoxelRenderProjector::new();
        projector.set_level_of_detail(
            "hall",
            Some(VoxelLevelOfDetail {
                viewer: [100.0, 100.0, 100.0],
                coarse_distance: 200.0,
                relief_distance: 6.0,
                zoom: None,
            }),
        );
        let _arena = cube_triangles.then(inline_arena_shared);
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                cube_triangles,
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        harness.apply(vec![
            RenderDiff::DefineMaterial {
                material: materials[&1].clone(),
            },
            directional([-0.5, -0.8, -0.4], true),
            RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
                indirect_light: Some(IndirectLightDescriptor {
                    center: [1.0; 3],
                    extent: [8.0; 3],
                    spacing: 1.0,
                    bounces: 1,
                    ambient: IndirectAmbient::Sky,
                    origin: [0; 3],
                }),
            }),
        ]);
        let project = |projector: &mut VoxelRenderProjector, scene: &VoxelCollisionScene| {
            projector
                .project(
                    &[VoxelProjectionInstance {
                        instance_id: "hall".to_owned(),
                        asset_id: "hall".to_owned(),
                        transform: Transform::IDENTITY,
                        scene,
                    }],
                    &materials,
                )
                .frame
                .ops
        };
        let first_ops = project(&mut projector, &scene);
        harness.apply(first_ops);
        let view = camera([4.0, 2.0, 4.0], -135.0, -20.0);
        harness.renderer.bake_indirect_light_now();
        harness.render(&view);
        let before = harness.renderer.indirect_light_readout();
        assert!(before.triangles > 0, "sibling must contribute to probes");
        whole_tris.push(before.triangles);

        // Walk close to swap the view node to half-cube relief; neither
        // triangle count nor bake count may change in packed or stream mode.
        scene.keep_relief(&std::collections::BTreeSet::from([[0, 0, 0]]));
        let _ = scene.relief([0, 0, 0]);
        scene.await_relief(&[[0, 0, 0]], std::time::Duration::from_secs(5));
        scene.take_in_relief();
        projector.set_level_of_detail(
            "hall",
            Some(VoxelLevelOfDetail {
                viewer: [1.0, 1.0, 1.0],
                coarse_distance: 200.0,
                relief_distance: 6.0,
                zoom: None,
            }),
        );
        let swap_ops = project(&mut projector, &scene);
        assert!(
            swap_ops
                .iter()
                .any(|op| matches!(op, RenderDiff::ReplaceMeshPayload { .. })),
            "relief swap must replace view payload"
        );
        harness.apply(swap_ops);
        harness.renderer.bake_indirect_light_now();
        harness.render(&view);
        let after = harness.renderer.indirect_light_readout();
        assert_eq!(
            after.bakes, before.bakes,
            "cube_triangles={cube_triangles}: relief swap must not trigger probe rebake"
        );
        assert_eq!(
            after.triangles, before.triangles,
            "cube_triangles={cube_triangles}: only whole-cube sibling should enter probes"
        );
    }
    assert_eq!(
        whole_tris[0], whole_tris[1],
        "packed and stream modes must bake the exact same whole-cube sibling triangles"
    );

    // Where ray queries are supported, verify ray-scene BLAS/TLAS entries also
    // stay on the whole-cube sibling across relief swaps in both packed and
    // stream modes.
    let (_turn, rgpu) = ray_gpu();
    if !rgpu.is_software() {
        let mut ray_tris = Vec::new();
        for cube_triangles in [false, true] {
            let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
                0.25,
                8,
                base_voxels.iter().copied(),
                SurfaceMeshOptions::default(),
            )
            .unwrap();
            scene.set_coarse_meshes(true);
            scene.set_reliefs(reliefs.clone());
            let materials = BTreeMap::from([(
                1,
                material(&voxel_material_id(1), [0.8, 0.7, 0.6, 1.0], None),
            )]);
            let mut projector = VoxelRenderProjector::new();
            projector.set_level_of_detail(
                "hall",
                Some(VoxelLevelOfDetail {
                    viewer: [100.0, 100.0, 100.0],
                    coarse_distance: 200.0,
                    relief_distance: 6.0,
                    zoom: None,
                }),
            );
            let mut harness = Harness::on(
                rgpu.clone(),
                RendererOptions {
                    default_world_lights: false,
                    cube_triangles,
                    settings: RendererSettingsDescriptor {
                        shadows: true,
                        ray_traced_shadows: true,
                        ..RendererSettingsDescriptor::DEFAULT
                    },
                    ..RendererOptions::default()
                },
            );
            harness.apply(vec![
                RenderDiff::DefineMaterial {
                    material: materials[&1].clone(),
                },
                directional([-0.5, -0.8, -0.4], true),
            ]);
            let project = |projector: &mut VoxelRenderProjector, scene: &VoxelCollisionScene| {
                projector
                    .project(
                        &[VoxelProjectionInstance {
                            instance_id: "hall".to_owned(),
                            asset_id: "hall".to_owned(),
                            transform: Transform::IDENTITY,
                            scene,
                        }],
                        &materials,
                    )
                    .frame
                    .ops
            };
            let first_ops = project(&mut projector, &scene);
            harness.apply(first_ops);
            let view = camera([4.0, 2.0, 4.0], -135.0, -20.0);
            harness.render(&view);
            let before = harness
                .renderer
                .gpu_readout()
                .ray_scene
                .expect("ray scene active");
            assert_eq!(
                before.part_instances, 1,
                "cube_triangles={cube_triangles}: only the whole-cube sibling enters the ray scene"
            );
            ray_tris.push(before.triangles);

            scene.keep_relief(&std::collections::BTreeSet::from([[0, 0, 0]]));
            let _ = scene.relief([0, 0, 0]);
            scene.await_relief(&[[0, 0, 0]], std::time::Duration::from_secs(5));
            scene.take_in_relief();
            projector.set_level_of_detail(
                "hall",
                Some(VoxelLevelOfDetail {
                    viewer: [1.0, 1.0, 1.0],
                    coarse_distance: 200.0,
                    relief_distance: 6.0,
                    zoom: None,
                }),
            );
            let swap_ops = project(&mut projector, &scene);
            harness.apply(swap_ops);
            harness.render(&view);
            let after = harness
                .renderer
                .gpu_readout()
                .ray_scene
                .expect("ray scene active");
            assert_eq!(
                after.part_instances, before.part_instances,
                "cube_triangles={cube_triangles}: relief swap must not change ray-scene instances"
            );
            assert_eq!(
                after.triangles, before.triangles,
                "cube_triangles={cube_triangles}: relief swap must not change ray-scene triangles"
            );
        }
        assert_eq!(
            ray_tris[0], ray_tris[1],
            "packed and stream modes must place identical whole-cube sibling triangles in the ray scene"
        );
    }

    // Unrelated ShadowCasting::None packed cubes still contribute to probes (GI).
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            cube_triangles: false,
            ..RendererOptions::default()
        },
    );
    let dims = ChunkDims::cubic(4).unwrap();
    let cells = vec![VoxelValue::solid_raw(1); dims.volume() as usize];
    let body = VoxelBody::new(dims, 0.25, &cells).unwrap();
    let look = VoxelBodyLook {
        materials: BTreeMap::from([(1, voxel_material_id(1))]),
        ..VoxelBodyLook::default()
    };
    let mesh = cube_mesh(
        CubeMeshCells {
            cells: body.cells(),
            cell_size: 0.25,
            foot: [0; 3],
            texture_origin: [0; 3],
            doublings: 0,
        },
        &look,
        |_| None,
    )
    .unwrap()
    .unwrap();
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material(&voxel_material_id(1), [0.8, 0.4, 0.3, 1.0], None),
        },
        RenderDiff::DefineStaticMesh {
            asset: StaticMeshAsset {
                asset: "mesh/noncasting-cube".to_owned(),
                payload: mesh.payload,
                material_slots: mesh.materials,
                collision: MeshCollisionPolicy::VisualOnly,
                deferred: false,
            },
        },
        RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(50),
            parent: None,
            instance: StaticMeshInstanceDescriptor {
                asset: "mesh/noncasting-cube".to_owned(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: ShadowCasting::None,
            },
        },
        directional([-0.5, -0.8, -0.4], false),
        RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center: [0.5; 3],
                extent: [6.0; 3],
                spacing: 1.0,
                bounces: 1,
                ambient: IndirectAmbient::Sky,
                origin: [0; 3],
            }),
        }),
    ]);
    harness.renderer.bake_indirect_light_now();
    harness.render(&camera([3.0, 2.0, 3.0], -135.0, -20.0));
    let none_readout = harness.renderer.indirect_light_readout();
    assert!(
        none_readout.triangles > 0,
        "unrelated ShadowCasting::None packed cubes must still contribute to GI probes"
    );
}

/// Closed opaque cube casters (including mixed scenes whose masked slots are
/// marked `non_occluding`) enable safe back-face culling and stay bit-exact
/// with triangle streams, while open-boundary masked/swaying scenes fall back
/// to double-sided casting without light leaks.
#[test]
fn closed_opaque_cube_casters_cull_and_open_boundaries_fall_back() {
    let gpu = gpu();
    let materials = BTreeMap::from([
        (
            1,
            material(&voxel_material_id(1), [0.8, 0.7, 0.6, 1.0], None),
        ),
        (
            2,
            material(&voxel_material_id(2), [0.3, 0.7, 0.3, 1.0], None),
        ),
    ]);
    let mut open_materials = materials.clone();
    open_materials.get_mut(&2).unwrap().alpha_mode =
        MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
    open_materials.get_mut(&2).unwrap().double_sided = true;

    let voxels = [
        MaterialVoxel {
            address: [0, 0, 0],
            material_slot: 1,
            state: 0,
        },
        MaterialVoxel {
            address: [1, 0, 0],
            material_slot: 2,
            state: 0,
        },
    ];
    let inspect_closed = |scene: &VoxelCollisionScene,
                          mats: &BTreeMap<u16, RenderMaterialDescriptor>| {
        let mut projector = VoxelRenderProjector::new();
        let mut frame = projector.project(
            &[VoxelProjectionInstance {
                instance_id: "wall".to_owned(),
                asset_id: "wall".to_owned(),
                transform: Transform::IDENTITY,
                scene,
            }],
            mats,
        );
        frame
            .frame
            .mesh_payloads_mut()
            .map(|p| p.closed_solid.clone())
            .collect::<Vec<_>>()
    };

    let closed_scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        0.5,
        8,
        voxels,
        SurfaceMeshOptions::default(),
    )
    .unwrap();
    assert_eq!(
        inspect_closed(&closed_scene, &materials),
        vec![Some(vec![])]
    );
    assert_eq!(
        inspect_closed(&closed_scene, &open_materials),
        vec![None],
        "unmarked masked neighbor opens the opaque solid and must fall back"
    );

    let mut swaying_materials = materials.clone();
    swaying_materials.get_mut(&2).unwrap().wind = Some(MaterialWindDescriptor {
        bend: 0.4,
        flutter: 0.2,
        bow: 0.0,
    });
    assert_eq!(
        inspect_closed(&closed_scene, &swaying_materials),
        vec![None],
        "unmarked swaying neighbor opens the opaque solid and must fall back"
    );

    let non_occluding_scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        0.5,
        8,
        voxels,
        SurfaceMeshOptions {
            non_occluding: std::collections::BTreeSet::from([2]),
            ..SurfaceMeshOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        inspect_closed(&non_occluding_scene, &open_materials),
        vec![Some(vec![2])],
        "masked slot in non_occluding keeps opaque faces sealed"
    );
    assert_eq!(
        inspect_closed(&non_occluding_scene, &swaying_materials),
        vec![Some(vec![2])],
        "swaying slot in non_occluding keeps opaque faces sealed"
    );

    // Visual shadow parity for mixed opaque + non_occluding masked scene across
    // Faces, Triangles, and Streams.
    let mixed_case = Case {
        name: "mixed-non-occluding",
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        second: masked,
        ..CASE
    };
    let render_mixed = |drawn: Drawn| {
        let _arena = (drawn != Drawn::Faces).then(inline_arena_shared);
        let (mut harness, mats) = stage(&gpu, &mixed_case, drawn);
        let mut projector = VoxelRenderProjector::new();
        let mut voxels = Vec::new();
        for x in 0..16 {
            for z in 0..16 {
                let height = 3 + (x * 5 + z * 3) % 5;
                for y in 0..height {
                    voxels.push(MaterialVoxel {
                        address: [CORNER[0] + x, CORNER[1] + y, CORNER[2] + z],
                        material_slot: 1 + ((x / 4 + y) as u16 % 2),
                        state: 0,
                    });
                }
            }
        }
        let scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            16,
            voxels,
            SurfaceMeshOptions {
                non_occluding: std::collections::BTreeSet::from([2]),
                ..SurfaceMeshOptions::default()
            },
        )
        .unwrap();
        let mut frame = projector.project(
            &[VoxelProjectionInstance {
                instance_id: "hills".to_owned(),
                asset_id: "hills".to_owned(),
                transform: transform([-110_264.0, -14.0, 36_880.0], 0.0, [1.0; 3]),
                scene: &scene,
            }],
            &mats,
        );
        for payload in frame.frame.mesh_payloads_mut() {
            assert!(payload.closed_solid.is_some());
            if drawn == Drawn::Streams {
                let MeshPayloadSource::CubeFaces(cubes) = &payload.source else {
                    panic!("expected CubeFaces");
                };
                payload.source = cubes.inline();
            }
        }
        harness.apply(frame.frame.ops);
        harness.render(&camera([0.0, 0.0, 0.0], 0.0, -30.0)).1
    };
    let faces = render_mixed(Drawn::Faces);
    let triangles = render_mixed(Drawn::Triangles);
    let streams = render_mixed(Drawn::Streams);
    assert_eq!(
        faces, triangles,
        "mixed closed-opaque faces must match triangles"
    );
    assert_eq!(
        faces, streams,
        "mixed closed-opaque faces must match streams"
    );

    // Renderer-side safety net: even if a cube mesh arrives marked closed_solid
    // without listing a masked or swaying neighbor slot in non_occluding_slots
    // (as in cube_mesh / wood tests), rebuild_parts falls back to CastFaces::Both
    // so shadows match an unmarked mesh bit-for-bit with no light leaks.
    for (label, modify) in [
        ("masked", masked as fn(&mut RenderMaterialDescriptor)),
        (
            "swaying",
            (|mat: &mut RenderMaterialDescriptor| {
                mat.wind = Some(MaterialWindDescriptor {
                    bend: 0.4,
                    flutter: 0.2,
                    bow: 0.0,
                });
            }) as fn(&mut RenderMaterialDescriptor),
        ),
    ] {
        let render_open = |force_closed: bool| {
            let open_case = Case {
                name: "open-fallback",
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                second: modify,
                ..CASE
            };
            let (mut harness, mats) = stage(&gpu, &open_case, Drawn::Faces);
            let mut projector = VoxelRenderProjector::new();
            let scene = hills(false);
            let mut frame = projector.project(
                &[VoxelProjectionInstance {
                    instance_id: "hills".to_owned(),
                    asset_id: "hills".to_owned(),
                    transform: transform([-110_264.0, -14.0, 36_880.0], 0.0, [1.0; 3]),
                    scene: &scene,
                }],
                &mats,
            );
            for payload in frame.frame.mesh_payloads_mut() {
                payload.closed_solid = force_closed.then(Vec::new);
            }
            harness.apply(frame.frame.ops);
            harness.render(&camera([0.0, 0.0, 0.0], 0.0, -30.0)).1
        };
        assert_eq!(
            render_open(true),
            render_open(false),
            "{label}: renderer open-boundary fallback must match double-sided casting bit-for-bit"
        );
    }
}
