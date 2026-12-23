//! A picture on a voxel face reads the right way round to someone facing it
//! (`svc_mesh::texture_mapping::VoxelSurfaceTextureBasis`), on each of the
//! six faces and however the voxels are drawn.

mod support;

use std::collections::BTreeMap;

use core_space::{ChunkDims, WorldPos};
use core_voxel::{VoxelState, VoxelValue};
use engine_spatial::{
    MaterialVoxel, SurfaceMeshOptions, SurfaceMode, VoxelBodies, VoxelBody, VoxelBodyPose,
    VoxelCollisionScene,
};
use glam::Vec3;
use render_host_contracts::{RendererCameraBasis, RendererCompositionCamera};
use render_model::*;
use render_projection::{
    voxel_material_id, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook, VoxelProjectionInstance,
    VoxelRenderProjector,
};
use render_wgpu::RendererOptions;
use support::*;

/// A block's edge, in cells: one picture covers each of its faces.
const EDGE: u32 = 4;
const CELL: f64 = 0.125;
const SLOT: u16 = 1;

/// The ways a block of voxels is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// Chunks of merged cube faces.
    Cubes,
    /// The same, its material projected from three planes.
    TriplanarCubes,
    /// Chunks of a surface reconstructed by dual contouring.
    Contoured,
    /// A voxel body's blocks of cells as meshes.
    BodyMeshes,
    /// A voxel body walked cell by cell.
    Volume,
}

const WAYS: [Way; 5] = [
    Way::Cubes,
    Way::TriplanarCubes,
    Way::Contoured,
    Way::BodyMeshes,
    Way::Volume,
];

/// A face by the way it looks, and the way its picture's top points.
const FACES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::Y),
    (Vec3::NEG_X, Vec3::Y),
    (Vec3::Z, Vec3::Y),
    (Vec3::NEG_Z, Vec3::Y),
    (Vec3::Y, Vec3::NEG_X),
    (Vec3::NEG_Y, Vec3::X),
];

/// A picture's quarters, clockwise from its top left.
const QUARTERS: [[u8; 4]; 4] = [
    [230, 30, 30, 255],
    [30, 230, 30, 255],
    [230, 230, 30, 255],
    [30, 30, 230, 255],
];

/// A 32 × 32 picture of four colours, clockwise from its top left.
fn quartered(colours: [[u8; 4]; 4]) -> Vec<u8> {
    let half = |at: usize| at >= 16;
    (0..32 * 32)
        .flat_map(|texel| match (half(texel % 32), half(texel / 32)) {
            (false, false) => colours[0],
            (true, false) => colours[1],
            (true, true) => colours[2],
            (false, true) => colours[3],
        })
        .collect()
}

/// `right` of someone facing along `forward` with `up` up.
fn right_of(forward: Vec3, up: Vec3) -> Vec3 {
    forward.cross(up)
}

/// Someone a metre before the face that looks along `normal`, `up` up.
fn facing(normal: Vec3, up: Vec3) -> RendererCompositionCamera {
    let [forward, right, up] =
        [-normal, right_of(-normal, up), up].map(|axis| axis.as_dvec3().to_array());
    let mut camera = camera((normal * 1.25).as_dvec3().to_array(), 0.0, 0.0);
    camera.basis = Some(RendererCameraBasis { forward, right, up });
    camera
}

/// The block's quarters as `frame` shows them, clockwise from its top left.
fn quarters(frame: &[u8]) -> [[i32; 3]; 4] {
    let (x, y, by) = (WIDTH / 2, HEIGHT / 2, 16);
    [
        (x - by, y - by),
        (x + by, y - by),
        (x + by, y + by),
        (x - by, y + by),
    ]
    .map(|at| rgb(frame, at))
}

/// Which of [`QUARTERS`] `colour` is.
fn quarter(colour: [i32; 3]) -> usize {
    let high = colour.map(|channel| channel > 128);
    match high {
        [true, false, false] => 0,
        [false, true, false] => 1,
        [true, true, false] => 2,
        [false, false, true] => 3,
        _ => panic!("{colour:?} is in no quarter"),
    }
}

/// One block of cells in `state` around the origin, drawn `way`, its material
/// `picture` with `relief` as its normal map, or unlit without one.
fn drawn(way: Way, state: u16, picture: &[u8], relief: Option<&[u8]>) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut texture = |id: &str, rgba: &[u8]| {
        harness.resources.filtered_texture(
            id,
            [32, 32],
            rgba,
            TextureFilter::Linear,
            TextureWrap::Repeat,
        )
    };
    let base = texture("texture/picture", picture);
    let mut block = material(&voxel_material_id(SLOT), [1.0; 4], Some(base.id.as_str()));
    block.unlit = relief.is_none();
    block.voxel_surface = Some(VoxelSurfaceDescriptor {
        schema_version: 1,
        filter: TextureFilter::Linear,
        wrap: TextureWrap::Repeat,
        alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
        mapping: VoxelSurfaceMappingDescriptor::Repeat {
            texture: base.id.clone(),
            texture_version: base.version,
            texture_identity: base.identity.clone().expect("admitted"),
            tile_scale_cells: [EDGE as f32; 2],
            tile_origin_cells: [0.0; 2],
        },
    });
    if way == Way::TriplanarCubes {
        block.triplanar = Some(MaterialTriplanarDescriptor { sharpness: 4.0 });
    }
    let mut ops = vec![RenderDiff::DefineTexture { texture: base }];
    if let Some(relief) = relief {
        let mut map = texture("texture/relief", relief);
        map.payload.as_mut().expect("admitted").color_space = TextureColorSpace::Linear;
        block.normal_map = Some(MaterialNormalMapDescriptor {
            texture: map.id.clone(),
            scale: 1.0,
        });
        ops.push(RenderDiff::DefineTexture { texture: map });
    }
    ops.push(RenderDiff::DefineMaterial {
        material: block.clone(),
    });
    harness.apply(ops);

    let half = f64::from(EDGE) * CELL / 2.0;
    let pose = VoxelBodyPose {
        translation: WorldPos::new(-half, -half, -half),
        rotation: [0.0, 0.0, 0.0, 1.0],
    };
    let state = VoxelState::from_raw(state).expect("a state");
    let value = VoxelValue::solid_raw(SLOT).with_state(state);
    let body = VoxelBody::new(
        ChunkDims::new(EDGE, EDGE, EDGE).expect("a grid"),
        CELL,
        &[value; (EDGE * EDGE * EDGE) as usize],
    )
    .expect("a body")
    .with_pose(pose);

    let look = VoxelBodyLook {
        materials: BTreeMap::from([(SLOT, voxel_material_id(SLOT))]),
        ..VoxelBodyLook::default()
    };
    let ops = match way {
        Way::Cubes | Way::TriplanarCubes | Way::Contoured => {
            let solids = body.cells().iter().map(|(cell, value)| MaterialVoxel {
                address: cell.to_array().map(i64::from),
                material_slot: value.material().expect("solid").raw(),
                state: value.state().raw(),
            });
            let mode = if way == Way::Contoured {
                SurfaceMode::DualContouring
            } else {
                SurfaceMode::GreedyCubes
            };
            let options = SurfaceMeshOptions {
                mode,
                ..SurfaceMeshOptions::default()
            };
            let scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
                CELL, 32, solids, options,
            )
            .expect("a scene");
            let instance = VoxelProjectionInstance {
                instance_id: "block".to_owned(),
                asset_id: "block".to_owned(),
                transform: transform([-half as f32; 3], 0.0, [1.0; 3]),
                scene: &scene,
            };
            let projected = VoxelRenderProjector::default().project(&[instance], &BTreeMap::new());
            projected.frame.ops
        }
        Way::BodyMeshes | Way::Volume => {
            let drawing = if way == Way::Volume {
                VoxelBodyDrawing::Volume
            } else {
                VoxelBodyDrawing::Meshes
            };
            let materials = BTreeMap::from([(block.id.clone(), block)]);
            let material = |id: &str| materials.get(id);
            let mut bodies = VoxelBodies::default();
            let id = bodies.insert(body);
            let shown = bodies.get(id).expect("inserted");
            let mut drawings = VoxelBodyDrawings::new("block", 16, SurfaceMeshOptions::default());
            let mut ops = drawings.show(id, shown, look, drawing, None, |_| true);
            ops.extend(drawings.draw(&bodies, material).expect("meshes").0);
            ops
        }
    };
    harness.apply(ops);
    harness
}

#[test]
fn a_picture_reads_the_right_way_round_on_every_face() {
    let picture = quartered(QUARTERS);
    for way in WAYS {
        let mut harness = drawn(way, 0, &picture, None);
        for (normal, up) in FACES {
            let (_, frame) = harness.render(&facing(normal, up));
            keep(&format!("picture-{way:?}-{normal}"), &frame);
            let read = quarters(&frame).map(quarter);
            assert_eq!(read, [0, 1, 2, 3], "{way:?}, the face along {normal}");
        }
    }
}

/// Quarter turns of a cell carry its picture with them: still upright on the
/// sides, and turned on the top and bottom but not mirrored.
#[test]
fn a_turned_cells_pictures_are_not_mirrored() {
    let picture = quartered(QUARTERS);
    for way in [Way::Cubes, Way::BodyMeshes, Way::Volume] {
        for turns in 1..4 {
            let mut harness = drawn(way, turns, &picture, None);
            for (normal, up) in FACES {
                let (_, frame) = harness.render(&facing(normal, up));
                let read = quarters(&frame).map(quarter);
                let first = if normal.y == 0.0 { 0 } else { read[0] };
                let expected: [usize; 4] = std::array::from_fn(|index| (first + index) % 4);
                assert_eq!(read, expected, "{way:?}, {turns} turns, along {normal}");
                if normal.y != 0.0 {
                    assert_ne!(first, 0, "{way:?}, {turns} turns, along {normal}");
                }
            }
        }
    }
}

/// A normal map's bumps lean the way they do in its picture: with the light
/// at a face's top right, the quarter that leans there is the brightest and
/// the one that leans away the darkest.
#[test]
fn a_normal_map_leans_the_way_its_picture_shows() {
    // glTF: x right, y up the image.
    let lean = |x: f32, y: f32| {
        let normal = Vec3::new(x, y, 2.0).normalize();
        let [x, y, z] = normal
            .to_array()
            .map(|part| ((part * 0.5 + 0.5) * 255.0) as u8);
        [x, y, z, 255]
    };
    let relief = quartered([
        lean(-1.0, 1.0),
        lean(1.0, 1.0),
        lean(1.0, -1.0),
        lean(-1.0, -1.0),
    ]);
    let white = quartered([[200, 200, 200, 255]; 4]);
    for way in WAYS {
        for (normal, up) in FACES {
            let mut harness = drawn(way, 0, &white, Some(&relief));
            let toward_light = normal + up + right_of(-normal, up);
            harness.apply(vec![directional((-toward_light).to_array(), false)]);
            let (_, frame) = harness.render(&facing(normal, up));
            keep(&format!("relief-{way:?}-{normal}"), &frame);
            let [top_left, top_right, bottom_right, bottom_left] =
                quarters(&frame).map(|colour| colour[1]);
            for side in [top_left, bottom_right] {
                assert!(
                    top_right > side + 8 && side > bottom_left + 8,
                    "{way:?}, along {normal}: {:?}",
                    quarters(&frame)
                );
            }
        }
    }
}
