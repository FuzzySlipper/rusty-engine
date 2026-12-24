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

fn options(roughness: f32) -> SurfaceMeshOptions {
    let surface = MaterialSurface {
        mode: SurfaceMode::DualContouring,
        character: SurfaceCharacter {
            placement: VertexPlacement::Sharp,
            crease_angle_degrees: 40.0,
            roughness,
        },
    };
    SurfaceMeshOptions {
        materials: SurfaceMaterials::new([(1, surface)]).unwrap(),
        ..SurfaceMeshOptions::default()
    }
}

fn rock(roughness: f32) -> VoxelCollisionScene {
    let (min, size) = ([MIDDLE - 20, MIDDLE - 20, MIDDLE - 18], [40, 40, 26]);
    let cells = |at: usize| {
        let [x, y] = [size[0] as usize, size[1] as usize];
        let at = [at % x, at / x % y, at / (x * y)];
        std::array::from_fn(|axis| min[axis] + at[axis] as i64)
    };
    let count = size.iter().product::<u32>() as usize;
    let densities: Vec<_> = (0..count).map(|at| face(cells(at))).collect();
    let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        VOXEL,
        64,
        [],
        options(roughness),
    )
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
fn broken(radius: f32, roughness: f32) -> (VoxelCollisionScene, VoxelBody) {
    let mut scene = rock(roughness);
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
        let mesh = mesh_chunk_in_world_with_options(world, chunk, scene.mesh_options())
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

fn body_mesh(body: &VoxelBody, roughness: f32) -> MeshPayload {
    let [x, y, z] = body.dims().to_array();
    let whole = LocalVoxelRegion::new(LocalVoxelCoord::new(0, 0, 0), LocalVoxelCoord::new(x, y, z));
    mesh_surface_region(
        body.cells(),
        whole,
        body.cell_size(),
        body.texture_origin(),
        &options(roughness),
    )
    .unwrap()
    .unwrap()
    .into_payload()
}

fn body_triangles(body: &VoxelBody, roughness: f32) -> Vec<Triangle> {
    let at = body.pose().translation;
    triangles(&body_mesh(body, roughness), [at.x, at.y, at.z])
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
    [0.0, 0.5].into_iter().for_each(broken_out);
}

fn broken_out(roughness: f32) {
    let before = scene_triangles(&rock(roughness));
    assert_closed(&before, "the rock");
    let (scene, body) = broken(7.0, roughness);
    assert!(body.has_surface());
    let (hole, piece) = (scene_triangles(&scene), body_triangles(&body, roughness));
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

/// The cells of a body as a scene's voxels: the scene its pieces were in.
fn all_solid(bodies: &VoxelBodies) -> u32 {
    bodies.iter().map(|(_, body)| body.solid().count()).sum()
}

#[test]
fn a_hit_piece_is_closed_and_so_is_every_piece_it_splits_into() {
    [0.0, 0.5].into_iter().for_each(hit_and_split);
}

fn hit_and_split(roughness: f32) {
    let (_, body) = broken(8.0, roughness);
    let (untouched, count) = (body_triangles(&body, roughness), body.solid().count());
    let middle_of = body.pose().to_world(
        body.cells()
            .dims()
            .to_array()
            .map(|at| f64::from(at) * 0.5 * VOXEL),
    );
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(body);
    // A slab through its middle, and a shot beside that.
    let at = [middle_of.x, middle_of.y, middle_of.z];
    let slab = VoxelBrush {
        center: at,
        shape: VoxelBrushShape::Box {
            half_extents: [0.15, 2.0, 2.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        power: Some(1.0),
        scorch: None,
    };
    let shot = VoxelBrush {
        center: [at[0] + 0.5, at[1], at[2] + 0.4],
        shape: VoxelBrushShape::Sphere { radius: 0.25 },
        ..slab
    };
    let pose = bodies.get(id).unwrap().pose();
    let brushes = [slab, shot].map(|brush| brush.into_body(pose));
    let edit = bodies
        .edit(
            id,
            &VoxelBodyBatch {
                brushes: &brushes,
                pieces: VoxelPieces::Split { rubble_below: 4 },
                ..VoxelBodyBatch::default()
            },
        )
        .unwrap();
    assert_eq!(edit.children.len(), 1);
    let gone = edit
        .vacated
        .iter()
        .filter(|cell| !matches!(cell.to, VacatedTo::Child(_)));
    assert_eq!(all_solid(&bodies) + gone.count() as u32, count);
    let mut drawn = Vec::new();
    for (_, body) in bodies.iter() {
        assert!(body.has_surface());
        let solid = body.occupied().unwrap();
        assert!(solid.min.to_array().iter().all(|at| *at > 0));
        let piece = body_triangles(body, roughness);
        assert_closed(&piece, "a piece");
        drawn.extend(piece);
    }
    // What the slab did not reach is where it was.
    let after = Places::new(drawn.iter().map(middle));
    let far: Vec<_> = (untouched.iter().map(middle))
        .filter(|place| place[0] - at[0] < -0.45)
        .collect();
    assert!(far.len() > 40);
    assert!(far.iter().all(|place| after.has(*place)));
}

#[test]
fn a_settled_piece_is_drawn_as_it_was_turned_to_the_grid_and_grown_on_to_the_scene() {
    let before = scene_triangles(&rock(0.0));
    // Back where it was, nothing outside shows that it was ever gone.
    let (mut scene, body) = broken(7.0, 0.0);
    let settling = scene.settle_voxel_body(&body);
    assert!(settling.blocked.is_empty());
    VoxelDensityEditService::apply(&mut scene, &[settling.surface.unwrap()]).unwrap();
    let healed = scene_triangles(&scene);
    assert_closed(&healed, "the healed rock");
    assert_eq!(healed.len(), before.len());
    let places = Places::new(healed.iter().map(middle));
    let off = before
        .iter()
        .filter(|triangle| !places.has(middle(triangle)));
    assert!(off.count() < before.len() / 10);

    // On its side in open air, all but on the grid: the same surface, turned.
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let askew = VoxelBodyPose {
        translation: core_space::WorldPos::new(3.205, 3.297, 4.4),
        rotation: [half, 0.0, 0.0, half],
    };
    let (mut scene, body) = broken(7.0, 0.0);
    let body = body.with_pose(askew);
    let settling = scene.settle_voxel_body(&body);
    let laid = body.clone().with_pose(settling.pose);
    let alone = scene_triangles(&scene).len();
    VoxelDensityEditService::apply(&mut scene, &[settling.surface.unwrap()]).unwrap();
    let mesh = body_mesh(&body, 0.0);
    let drawn = triangles(&mesh, [0.0; 3]).into_iter().map(|corners| {
        corners.map(|at| {
            let at = laid.pose().to_world(at);
            [at.x, at.y, at.z]
        })
    });
    let after = scene_triangles(&scene);
    assert_closed(&after, "the rock and the piece");
    assert_eq!(after.len(), alone + body_triangles(&body, 0.0).len());
    let corners = Places::new(after.iter().flatten().copied());
    let missing = drawn.flatten().filter(|at| !corners.has(*at)).count();
    assert_eq!(missing, 0);

    // At a slant it stays as it lies, but for what is smaller than a voxel.
    let slanting = VoxelBodyPose {
        translation: core_space::WorldPos::new(3.2, 3.4, 4.4),
        rotation: [0.3, 0.2, -0.4, (1.0_f64 - 0.29).sqrt()],
    };
    let (mut scene, body) = broken(7.0, 0.0);
    let body = body.with_pose(slanting);
    let rock = Places::new(scene_triangles(&scene).iter().map(middle));
    let settling = scene.settle_voxel_body(&body);
    assert_eq!(settling.pose, slanting);
    let (now, was) = (settling.free.len() as f64, f64::from(body.solid().count()));
    assert!((now / was - 1.0).abs() < 0.07, "{now} voxels of {was}");
    for settled in &settling.free {
        let cell = slanting.to_world(body.cell_center(settled.cell));
        let voxel = settled.address.map(|at| (at as f64 + 0.5) * VOXEL);
        let away = std::iter::zip([cell.x, cell.y, cell.z], voxel).map(|(a, b)| (a - b).powi(2));
        assert!(away.sum::<f64>().sqrt() < 0.9 * VOXEL);
    }
    VoxelDensityEditService::apply(&mut scene, &[settling.surface.unwrap()]).unwrap();
    let after = scene_triangles(&scene);
    assert_closed(&after, "the rock and the slanting piece");
    let piece: Vec<_> = after
        .iter()
        .filter(|triangle| !rock.has(middle(triangle)))
        .collect();
    let drawn = triangles(&body_mesh(&body, 0.0), [0.0; 3]);
    let off: Vec<f64> = (drawn.iter().flatten())
        .map(|at| {
            let at = slanting.to_world(*at);
            let far = |corner: &[f64; 3]| {
                let away = std::iter::zip([at.x, at.y, at.z], corner).map(|(a, b)| (a - b).powi(2));
                away.sum::<f64>().sqrt()
            };
            piece
                .iter()
                .flat_map(|triangle| triangle.iter())
                .map(far)
                .fold(f64::MAX, f64::min)
        })
        .collect();
    let off = off.into_iter().fold(0.0, f64::max);
    assert!(off < VOXEL, "{off} m from a corner");
    let volume = |triangles: &[[[f64; 3]; 3]]| {
        let six = |[a, b, c]: &[[f64; 3]; 3]| {
            a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        };
        triangles.iter().map(six).sum::<f64>()
    };
    let piece: Vec<_> = piece.into_iter().copied().collect();
    let kept = volume(&piece) / volume(&drawn);
    assert!((0.93..1.0).contains(&kept), "{kept} of its volume");
}

/// The surface's crossings a scene stores, by voxel and axis.
fn crossings(scene: &VoxelCollisionScene) -> BTreeMap<(Address, usize), [i32; 4]> {
    let world = scene.voxel_world();
    let mut all = BTreeMap::new();
    for (chunk, cells) in world.resident_chunks() {
        let origin = world.grid().chunk_origin_voxel(chunk).to_array();
        for (cell, axis, crossing) in cells.edge_crossings() {
            let cell = cell.to_array();
            let at = std::array::from_fn(|axis| origin[axis] + i64::from(cell[axis]));
            let [x, y, z] = crossing.normal;
            let parts = [crossing.at, x, y, z].map(|part| (part * 1e3).round() as i32);
            all.insert((at, axis), parts);
        }
    }
    all
}

#[test]
fn a_piece_that_settles_where_it_was_brings_back_the_crossings_it_had() {
    // A slab whose top is stored to cross its voxels elsewhere, and at another
    // angle, than their densities say. It is thick enough to break within.
    let mut scene =
        VoxelCollisionScene::from_material_voxels_with_mesh_options(VOXEL, 64, [], options(0.0))
            .unwrap();
    let (min, size) = ([10; 3], [30_u32, 16, 30]);
    let at = |index: u32| {
        let [x, y] = [size[0], size[1]];
        [index % x, index / x % y, index / (x * y)]
    };
    let top = 12;
    let count = size.iter().product::<u32>();
    let distances = (0..count).map(|index| at(index)[1] as f32 + 0.5 - top as f32);
    let slope = |at: [u32; 3]| 0.1 * (at[0] as f32).sin();
    let stored = (0..count).filter(|index| at(*index)[1] == top - 1);
    let stored = stored.map(|index| {
        let lean = slope(at(index));
        let long = (1.0 + lean * lean).sqrt();
        StampCrossing {
            index,
            axis: 1,
            crossing: svc_volume::EdgeCrossing {
                at: 0.3 + lean,
                normal: [lean / long, 1.0 / long, 0.0],
            },
        }
    });
    let slab = VoxelDensityEdit::Stamp {
        min,
        size,
        distances: distances.collect(),
        crossings: stored.collect(),
        operation: VoxelDensityOperation::Add,
        material_slot: 1,
    };
    VoxelDensityEditService::apply(&mut scene, &[slab]).unwrap();
    let before = crossings(&scene);
    assert_eq!(before.len(), 900);
    let lost = |after: &BTreeMap<_, _>| {
        let kept = |(edge, was): &(&_, &_)| after.get(*edge) == Some(*was);
        before.iter().filter(|crossing| !kept(crossing)).count()
    };

    let near = |at: &Address| {
        let [x, y, z] = std::array::from_fn(|axis| (at[axis] - [25, 22, 25][axis]) as f32);
        x * x + y * y + z * z < 36.0
    };
    let piece = scene.solid_voxels().into_iter().filter(near);
    let detached = scene.detach_voxels(piece.collect::<Vec<_>>()).unwrap();
    VoxelDensityEditService::apply(&mut scene, &[detached.broken.unwrap()]).unwrap();
    assert!(lost(&crossings(&scene)) > 80);

    let settling = scene.settle_voxel_body(&detached.body);
    VoxelDensityEditService::apply(&mut scene, &[settling.surface.unwrap()]).unwrap();
    assert_eq!(lost(&crossings(&scene)), 0);
}
