//! Cubes and a reconstructed material in one scene, as they are drawn: a wall
//! has its relief down to the soil it stands in, and neither has a gap or a
//! face twice where they meet or where chunks do, before edits and after.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use core_space::Direction6;
use engine_spatial::{
    MaterialSurface, MaterialVoxel, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions,
    SurfaceMode, VoxelCollisionScene, VoxelEdit, VoxelEditService,
};
use render_model::{
    MeshPayloadDescriptor, MeshPayloadSource, RenderDiff, RenderHandle, RenderMaterialDescriptor,
    ShadowCasting, Transform,
};
use render_projection::{
    voxel_material_id, VoxelLevelOfDetail, VoxelProjectionInstance, VoxelRenderProjector,
};
use svc_cube_faces::{in_plane_axes, CubeFace};
use svc_mesh::{CubeRelief, Reliefs};

const SOIL: u16 = 1;
const WALL: u16 = 2;
const EDGE: u32 = 8;
const SIZE: f64 = 0.5;
const WIDE: i64 = 40;

fn top(x: i64, z: i64) -> i64 {
    5 + (x / 7 + z / 9).rem_euclid(3)
}

/// Soil in hills, and a wall two cubes thick that stands in it and turns.
fn land([x, y, z]: [i64; 3]) -> Option<u16> {
    let along = (18..20).contains(&z) && (4..30).contains(&x);
    let across = (28..30).contains(&x) && (18..34).contains(&z);
    if (along || across) && (2..19).contains(&y) {
        return Some(WALL);
    }
    (y < top(x, z)).then_some(SOIL)
}

fn whole_land() -> BTreeMap<[i64; 3], u16> {
    let places = (0..WIDE * 20 * WIDE).map(|at| [at % WIDE, at / WIDE % 20, at / WIDE / 20]);
    places.filter_map(|at| Some((at, land(at)?))).collect()
}

fn options(soil: SurfaceMode) -> SurfaceMeshOptions {
    let cubes = MaterialSurface {
        mode: SurfaceMode::GreedyCubes,
        character: SurfaceCharacter::default(),
    };
    SurfaceMeshOptions {
        materials: SurfaceMaterials::new([(WALL, cubes)]).unwrap(),
        ..SurfaceMeshOptions::with_mode(soil)
    }
}

/// A picture that cuts one half cube of every cube's side.
fn bricks() -> Arc<Reliefs> {
    let cut = vec![true, false, false, false];
    let bricks = Arc::new(CubeRelief::new(2, cut, 0, 0.0).unwrap());
    Arc::new(Reliefs::of([(WALL, bricks)]))
}

fn scene(cells: &BTreeMap<[i64; 3], u16>, soil: SurfaceMode) -> VoxelCollisionScene {
    let voxels = cells.iter().map(|(address, slot)| MaterialVoxel {
        state: 0,
        address: *address,
        material_slot: *slot,
    });
    let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        SIZE,
        EDGE,
        voxels,
        options(soil),
    )
    .unwrap();
    scene.set_coarse_meshes(true);
    scene.set_reliefs(bricks());
    scene
}

/// What a renderer holds: each node's place and mesh, but for those that only
/// cast.
#[derive(Default)]
struct Drawn {
    projector: VoxelRenderProjector,
    nodes: BTreeMap<RenderHandle, ([f32; 3], Option<MeshPayloadDescriptor>)>,
}

impl Drawn {
    fn project(&mut self, scene: &VoxelCollisionScene) {
        let instance = VoxelProjectionInstance {
            instance_id: "land".to_owned(),
            asset_id: "land".to_owned(),
            transform: Transform::IDENTITY,
            scene,
        };
        let materials = [SOIL, WALL].map(|slot| {
            let material = RenderMaterialDescriptor::plain(voxel_material_id(slot));
            (slot, material)
        });
        let update = self.projector.project(&[instance], &materials.into());
        for operation in update.frame.ops {
            match operation {
                RenderDiff::Create { handle, node, .. } => {
                    if node.shadow_casting != ShadowCasting::Only {
                        self.nodes
                            .insert(handle, (node.transform.translation, None));
                    }
                }
                RenderDiff::Destroy { handle } => {
                    self.nodes.remove(&handle);
                }
                RenderDiff::ReplaceMeshPayload { handle, payload } => {
                    if let Some(node) = self.nodes.get_mut(&handle) {
                        node.1 = Some(payload);
                    }
                }
                _ => {}
            }
        }
    }

    /// Draw the scene with every chunk fine and all of its relief.
    fn settle(&mut self, scene: &VoxelCollisionScene) {
        let near = VoxelLevelOfDetail {
            viewer: [10.0, 5.0, 10.0],
            coarse_distance: 1.0e4,
            relief_distance: 1.0e3,
            zoom: None,
        };
        self.projector.set_level_of_detail("land", Some(near));
        self.project(scene);
        let chunks: Vec<_> = scene.mesh_chunks().map(|chunk| chunk.chunk).collect();
        scene.await_relief(&chunks, Duration::from_secs(30));
        self.project(scene);
    }

    /// The faces of cubes, each as those of half cubes, and the triangles of
    /// what is not cubes by their corners, in cells.
    fn read(&self) -> (Vec<HalfFace>, Vec<[[i64; 3]; 3]>) {
        let (mut faces, mut triangles) = (Vec::new(), Vec::new());
        for (place, payload) in self.nodes.values() {
            let Some(payload) = payload else { continue };
            match &payload.source {
                MeshPayloadSource::CubeFaces(cubes) => {
                    let half = (place.map(f64::from)).map(|at| (at / SIZE * 2.0).round() as i64);
                    let wide = (2.0 * cubes.shape.tile_scale) as i64;
                    for face in cubes.faces.iter().map(|face| CubeFace::unpack(*face)) {
                        half_faces(&face, cubes.shape.base, wide, half, &mut faces);
                    }
                }
                MeshPayloadSource::Inline {
                    positions, indices, ..
                } => {
                    let corner = |index: u32| -> [i64; 3] {
                        std::array::from_fn(|axis| {
                            let at = positions[index as usize * 3 + axis] + place[axis];
                            (f64::from(at) / SIZE * UNITS).round() as i64
                        })
                    };
                    let corners = indices.as_chunks::<3>().0.iter();
                    triangles.extend(corners.map(|corners| corners.map(corner)));
                }
                _ => panic!("neither cubes nor triangles"),
            }
        }
        faces.sort();
        (faces, triangles)
    }
}

/// Corners are told apart to this share of a cell.
const UNITS: f64 = 4096.0;

/// A half cube and the side of it that shows.
type HalfFace = ([i64; 3], Direction6);

fn half_faces(
    face: &CubeFace,
    base: [i32; 3],
    wide: i64,
    origin: [i64; 3],
    found: &mut Vec<HalfFace>,
) {
    let (u_axis, v_axis) = in_plane_axes(face.direction);
    for v in 0..i64::from(face.sides[1]) * wide {
        for u in 0..i64::from(face.sides[0]) * wide {
            let mut at: [i64; 3] = std::array::from_fn(|axis| {
                origin[axis] + (i64::from(base[axis]) + i64::from(face.cell[axis])) * wide
            });
            at[u_axis] += u;
            at[v_axis] += v;
            let axis = face.direction.axis().index();
            at[axis] += i64::from(face.direction.is_positive()) * (wide - 1);
            found.push((at, face.direction));
        }
    }
}

/// Every line through the cubes goes in by a face and out by the next: none is
/// missing and none is there twice.
fn assert_closed(faces: &[HalfFace]) {
    let mut lines = BTreeMap::<(usize, [i64; 3]), Vec<(i64, bool)>>::new();
    for (at, side) in faces {
        let axis = side.axis().index();
        let mut line = *at;
        let place = std::mem::replace(&mut line[axis], 0);
        let plane = place + i64::from(side.is_positive());
        (lines.entry((axis, line)).or_default()).push((plane, side.is_positive()));
    }
    for (line, mut faces) in lines {
        faces.sort();
        assert!(faces.len().is_multiple_of(2), "{line:?}: {faces:?}");
        for pair in faces.chunks(2) {
            assert!(!pair[0].1 && pair[1].1, "{line:?}: {faces:?}");
        }
    }
}

fn beside([x, y, z]: [i64; 3], side: Direction6) -> [i64; 3] {
    let [dx, dy, dz] = side.offset().map(i64::from);
    [x + dx, y + dy, z + dz]
}

/// No triangle is there twice, and the surface ends only against a cube, or
/// under the land where nothing is.
fn assert_sewn(triangles: &[[[i64; 3]; 3]], cells: &BTreeMap<[i64; 3], u16>) {
    let mut seen = BTreeSet::new();
    let mut edges = BTreeMap::<[[i64; 3]; 2], i32>::new();
    for corners in triangles {
        let mut sorted = *corners;
        sorted.sort_unstable();
        // One that is thinner than the corners are told apart counts for none.
        if sorted[0] != sorted[1] && sorted[1] != sorted[2] {
            assert!(seen.insert(sorted), "{sorted:?} is there twice");
        }
        for at in 0..3 {
            let (a, b) = (corners[at], corners[(at + 1) % 3]);
            if a != b {
                *edges.entry([a.min(b), a.max(b)]).or_default() += if a < b { 1 } else { -1 };
            }
        }
    }
    for (edge, uses) in edges {
        if uses == 0 {
            continue;
        }
        // Within half a cell of one.
        let near_cube = edge.iter().all(|corner| {
            let low = corner.map(|at| (at as f64 / UNITS - 0.5).ceil() as i64 - 1);
            (0..27).any(|part| {
                let at = [0, 1, 2].map(|axis| low[axis] + part / 3_i64.pow(axis as u32) % 3);
                let is_near = (0..3).all(|axis| {
                    let corner = corner[axis] as f64 / UNITS - at[axis] as f64;
                    (-0.5..=1.5).contains(&corner)
                });
                is_near && cells.get(&at) == Some(&WALL)
            })
        });
        assert!(near_cube, "the surface is open at {edge:?}");
    }
}

/// That the wall shows its relief wherever it stands free, and is whole where
/// soil lies against it.
fn assert_relief(faces: &[HalfFace], cells: &BTreeMap<[i64; 3], u16>) -> usize {
    let found: BTreeSet<_> = faces.iter().copied().collect();
    let is = |at: [i64; 3]| cells.get(&at).copied();
    let mut free = 0;
    for (cell, _) in cells.iter().filter(|(_, slot)| **slot == WALL) {
        for side in Direction6::ALL {
            let axis = side.axis().index();
            let (u, v) = in_plane_axes(side);
            let halves = |depth: i64| {
                [[0, 0], [1, 0], [0, 1], [1, 1]].map(|[du, dv]| {
                    let mut half = cell.map(|at| 2 * at);
                    half[u] += du;
                    half[v] += dv;
                    half[axis] += if side.is_positive() { 1 - depth } else { depth };
                    (half, side)
                })
            };
            let count = |depth| {
                halves(depth)
                    .iter()
                    .filter(|face| found.contains(*face))
                    .count()
            };
            let touches_soil = Direction6::ALL
                .iter()
                .any(|side| is(beside(*cell, *side)) == Some(SOIL));
            let front = is(beside(*cell, side));
            if front == Some(SOIL) {
                assert_eq!(count(0), 4, "{cell:?} {side:?} against soil");
            }
            let alone = |other: Direction6| other == side || is(beside(*cell, other)).is_some();
            // A cube about a corner of which the free wall turns is left whole.
            let turns = [[1, 1], [1, -1], [-1, 1], [-1, -1]]
                .into_iter()
                .any(|[du, dv]| {
                    let is_free = |by: [i64; 2]| {
                        let mut at = *cell;
                        (at[u], at[v]) = (at[u] + by[0], at[v] + by[1]);
                        is(at) == Some(WALL) && is(beside(at, side)).is_none()
                    };
                    is_free([du, 0]) && is_free([0, dv]) && !is_free([du, dv])
                });
            if front.is_none() && !touches_soil && !turns && Direction6::ALL.into_iter().all(alone)
            {
                assert_eq!((count(0), count(1)), (3, 1), "{cell:?} {side:?} free");
                free +=
                    usize::from(is(beside(beside(*cell, Direction6::NegY), side)) == Some(SOIL));
            }
        }
    }
    free
}

fn check(scene: &VoxelCollisionScene, drawn: &mut Drawn, cells: &BTreeMap<[i64; 3], u16>) {
    drawn.settle(scene);
    let (faces, triangles) = drawn.read();
    assert_closed(&faces);
    assert_sewn(&triangles, cells);
    let at_the_foot = assert_relief(&faces, cells);
    assert!(at_the_foot > 20, "{at_the_foot} cubes right above the soil");
    // As it would be drawn of the same cells anew.
    let mut fresh = Drawn::default();
    fresh.settle(&self::scene(cells, scene.mesh_options().mode));
    let (mut triangles, mut others) = (triangles, fresh.read().1);
    triangles.sort_unstable();
    others.sort_unstable();
    assert!(faces == fresh.read().0 && triangles == others);
}

/// Each has the distance it is given: one drawn coarse or wide leaves the other
/// as it was.
#[test]
fn soil_and_cubes_are_drawn_coarser_each_by_its_own_distance() {
    let mut scene = scene(&whole_land(), SurfaceMode::DualContouring);
    if let Some(rebuild) = scene.rebuild_cube_levels() {
        rebuild.install(&mut scene);
    }
    let level = |coarse_distance| {
        Some(VoxelLevelOfDetail {
            viewer: [0.0, 2.0, 0.0],
            coarse_distance,
            relief_distance: 0.0,
            zoom: None,
        })
    };
    const FAR: f64 = 1.0e4;
    let drawn = |cubes: f64, soil: f64| {
        let mut drawn = Drawn::default();
        drawn.projector.set_level_of_detail("land", level(cubes));
        drawn
            .projector
            .set_smooth_level_of_detail("land", level(soil));
        drawn.project(&scene);
        let (faces, mut triangles) = drawn.read();
        triangles.sort_unstable();
        (faces, triangles)
    };
    let fine = drawn(FAR, FAR);
    let (soil_coarse, cubes_wide) = (drawn(FAR, 6.0), drawn(6.0, FAR));
    assert!(soil_coarse.0 == fine.0 && cubes_wide.1 == fine.1);
    assert!(soil_coarse.1.len() * 3 < fine.1.len() * 2);
    assert!(cubes_wide.0 != fine.0);
    let both = drawn(6.0, 6.0);
    assert!(both.0 == cubes_wide.0 && both.1 == soil_coarse.1);
}

#[test]
fn a_wall_has_its_relief_down_to_the_soil_and_no_gap_there_after_edits_too() {
    build_and_dig(SurfaceMode::DualContouring);
}

#[test]
fn a_wall_in_marched_soil_has_them_too() {
    build_and_dig(SurfaceMode::MarchingCubes);
}

fn build_and_dig(soil: SurfaceMode) {
    let mut cells = whole_land();
    let mut scene = scene(&cells, soil);
    let mut drawn = Drawn::default();
    check(&scene, &mut drawn, &cells);

    let filled = |from: [i64; 3], to: [i64; 3], slot: Option<u16>| {
        let mut edits = Vec::new();
        for z in from[2]..to[2] {
            for y in from[1]..to[1] {
                for x in from[0]..to[0] {
                    edits.push(([x, y, z], slot));
                }
            }
        }
        edits
    };
    // By the chunk borders at 8, 16 and 24, and across them.
    let steps = [
        (
            "a hole in the wall",
            filled([14, 9, 18], [18, 13, 20], None),
        ),
        ("one cube deep", filled([22, 8, 18], [25, 9, 19], None)),
        (
            "soil dug from the wall",
            filled([10, 4, 14], [18, 9, 18], None),
        ),
        (
            "soil heaped against it",
            filled([20, 5, 20], [27, 11, 25], Some(SOIL)),
        ),
        (
            "a wall built on soil",
            filled([6, 8, 30], [18, 14, 32], Some(WALL)),
        ),
        (
            "the soil under it dug",
            filled([7, 6, 29], [12, 9, 33], None),
        ),
        (
            "wall in place of soil",
            filled([33, 3, 6], [35, 12, 17], Some(WALL)),
        ),
        (
            "soil in place of wall",
            filled([28, 7, 24], [30, 12, 26], Some(SOIL)),
        ),
    ];
    for (name, edits) in steps {
        println!("{name}");
        let applied: Vec<_> = (edits.iter())
            .map(|(address, slot)| match slot {
                Some(material_slot) => VoxelEdit::Set {
                    address: *address,
                    material_slot: *material_slot,
                },
                None => VoxelEdit::Clear { address: *address },
            })
            .collect();
        VoxelEditService::apply(&mut scene, &applied).unwrap();
        for (address, slot) in edits {
            match slot {
                Some(slot) => cells.insert(address, slot),
                None => cells.remove(&address),
            };
        }
        check(&scene, &mut drawn, &cells);
    }
}
