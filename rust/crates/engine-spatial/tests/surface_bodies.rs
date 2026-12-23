//! A body broken out of a reconstructed surface keeps it, and so does what it
//! left.

use std::collections::{BTreeMap, BTreeSet};

use core_space::{LocalVoxelCoord, LocalVoxelRegion};
use engine_spatial::*;
use svc_mesh::{mesh_chunk_in_world_with_options, mesh_surface_region, MeshPayload};

const VOXEL: f64 = 0.1;
/// The voxel at the middle of what these tests break: the whole rock is in one
/// chunk, whose vertices are each at one place.
const MIDDLE: i64 = 32;
type Address = [i64; 3];

/// A rolling rock face looking along +z, its foot and top in the air: the
/// distance in voxels, negative inside.
fn face(at: Address) -> f32 {
    let [x, y, z] = at.map(|at| (at - MIDDLE) as f32 + 0.5);
    let front = z - 1.4 * (x * 0.23).sin() - 1.1 * (y * 0.31 + 0.4).sin();
    front.max(-14.0 - z)
}

fn ball(at: Address, radius: f32) -> bool {
    let [x, y, z] = at.map(|at| (at - MIDDLE) as f32 + 0.5);
    x * x + y * y + z * z < radius * radius
}

fn options() -> SurfaceMeshOptions {
    let surface = MaterialSurface {
        mode: SurfaceMode::DualContouring,
        character: SurfaceCharacter {
            placement: VertexPlacement::Sharp,
            crease_angle_degrees: 40.0,
            roughness: 0.0,
        },
    };
    SurfaceMeshOptions {
        materials: SurfaceMaterials::new([(1, surface)]).unwrap(),
        ..SurfaceMeshOptions::default()
    }
}

fn rock() -> VoxelCollisionScene {
    let (min, size) = ([MIDDLE - 20, MIDDLE - 20, MIDDLE - 18], [40, 40, 26]);
    let cells = |at: usize| {
        let [x, y] = [size[0] as usize, size[1] as usize];
        let at = [at % x, at / x % y, at / (x * y)];
        std::array::from_fn(|axis| min[axis] + at[axis] as i64)
    };
    let count = size.iter().product::<u32>() as usize;
    let densities: Vec<_> = (0..count).map(|at| face(cells(at))).collect();
    let mut scene =
        VoxelCollisionScene::from_material_voxels_with_mesh_options(VOXEL, 64, [], options())
            .unwrap();
    let region = VoxelDensityEdit::Region {
        min,
        size,
        densities,
        materials: vec![1; count],
    };
    VoxelDensityEditService::apply(&mut scene, &[region]).unwrap();
    scene
}

/// Take a ball out of the rock.
fn broken(radius: f32) -> (VoxelCollisionScene, VoxelBody) {
    let mut scene = rock();
    let taken: Vec<_> = (scene.solid_voxels().into_iter())
        .filter(|at| ball(*at, radius))
        .collect();
    let detached = scene.detach_voxels(taken).unwrap();
    VoxelDensityEditService::apply(&mut scene, &[detached.broken.unwrap()]).unwrap();
    (scene, detached.body)
}

type Point = [f64; 3];
type Triangle = [Point; 3];

fn triangles(mesh: &MeshPayload, origin: Point) -> Vec<Triangle> {
    let point = |at: u32| {
        std::array::from_fn(|axis| f64::from(mesh.positions[3 * at as usize + axis]) + origin[axis])
    };
    let corners = mesh.indices.chunks(3);
    corners
        .map(|corners| std::array::from_fn(|at| point(corners[at])))
        .collect()
}

fn scene_triangles(scene: &VoxelCollisionScene) -> Vec<Triangle> {
    let world = scene.voxel_world();
    let mut drawn = Vec::new();
    for (chunk, _) in world.resident_chunks() {
        let mesh = mesh_chunk_in_world_with_options(world, chunk, &options())
            .unwrap()
            .unwrap();
        assert_eq!(world.grid().chunk_origin_voxel(chunk).to_array(), [0; 3]);
        drawn.extend(triangles(&mesh, [0.0; 3]));
    }
    drawn
}

/// Places, and whether one is among them to a hundredth of a millimetre.
struct Places(BTreeSet<[i64; 3]>);

impl Places {
    const STEP: f64 = 1e-4;

    fn new(points: impl Iterator<Item = Point>) -> Self {
        Self(
            points
                .map(|at| at.map(|at| (at / Self::STEP).round() as i64))
                .collect(),
        )
    }

    fn has(&self, at: Point) -> bool {
        (0..8).any(|corner| {
            let near = |axis: usize| if corner >> axis & 1 == 0 { -0.1 } else { 0.1 };
            let at =
                std::array::from_fn(|axis| (at[axis] / Self::STEP + near(axis)).round() as i64);
            self.0.contains(&at)
        })
    }
}

fn middle([a, b, c]: &Triangle) -> Point {
    std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.0)
}

fn body_mesh(body: &VoxelBody) -> MeshPayload {
    let [x, y, z] = body.dims().to_array();
    let whole = LocalVoxelRegion::new(LocalVoxelCoord::new(0, 0, 0), LocalVoxelCoord::new(x, y, z));
    mesh_surface_region(body.cells(), whole, body.cell_size(), &options())
        .unwrap()
        .unwrap()
}

fn body_triangles(body: &VoxelBody) -> Vec<Triangle> {
    let at = body.pose().translation;
    triangles(&body_mesh(body), [at.x, at.y, at.z])
}

/// Every edge of a closed surface is walked once each way.
fn assert_closed(drawn: &[Triangle], what: &str) {
    let mut edges = BTreeMap::<[[u64; 3]; 2], i32>::new();
    for corners in drawn {
        let corners = corners.map(|at| at.map(f64::to_bits));
        for at in 0..3 {
            let (from, to) = (corners[at], corners[(at + 1) % 3]);
            let way = i32::from(from < to) - i32::from(from > to);
            *edges.entry([from.min(to), from.max(to)]).or_default() += way;
        }
    }
    let loose = edges.values().filter(|count| **count != 0);
    assert_eq!(loose.count(), 0, "{what} is open");
}

#[test]
fn a_piece_keeps_the_scenes_outside_and_both_sides_have_one_break() {
    let before = scene_triangles(&rock());
    assert_closed(&before, "the rock");
    let (scene, body) = broken(7.0);
    assert!(body.has_surface());
    let (hole, piece) = (scene_triangles(&scene), body_triangles(&body));
    assert_closed(&hole, "the hole");
    assert_closed(&piece, "the piece");

    // Every triangle of the old outside is drawn by one of the two, but for
    // the ring where the break comes out.
    let after = Places::new(hole.iter().chain(&piece).map(middle));
    let cells = |at: Point| at.map(|at| at / VOXEL - MIDDLE as f64);
    let mut lost = 0;
    for triangle in before
        .iter()
        .filter(|triangle| !after.has(middle(triangle)))
    {
        let [x, y, z] = cells(middle(triangle));
        let away = (x * x + y * y + z * z).sqrt();
        assert!((5.0..9.0).contains(&away), "{away} voxels from the middle");
        lost += 1;
    }
    assert!(
        (1..before.len() / 10).contains(&lost),
        "{lost} of {}",
        before.len()
    );

    // The two fit: a vertex deep in the break is in both.
    let there = Places::new(hole.iter().flatten().copied());
    let deep = || piece.iter().flatten().filter(|at| cells(**at)[2] < -3.0);
    assert!(deep().count() > 50);
    assert!(deep().all(|at| there.has(*at)));
}
