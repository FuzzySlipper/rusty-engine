use std::collections::BTreeSet;

use core_space::{
    ChunkCoord, ChunkDims, Direction6, GridId, LocalVoxelCoord, LocalVoxelRegion, VoxelGridSpec,
};
use core_voxel::{VoxelMaterialId, VoxelState, VoxelValue};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

use crate::{
    mesh_chunk_in_world_with_options, mesh_cube_grid, mesh_cube_region,
    mesh_cubes_of_chunk_by_cell, mesh_voxel_chunk, CubeFaces, MaterialSurface, MeshPayload,
    Neighbourhood, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions, SurfaceMode,
    VertexPlacement,
};

const WATER: u16 = 7;
const GLASS: u16 = 8;

fn solid(slot: u16, state: u16) -> VoxelValue {
    VoxelValue::solid(VoxelMaterialId::new(slot)).with_state(VoxelState::from_raw(state).unwrap())
}

/// The chunks within one of the origin chunk, from absolute voxels.
fn world(dims: [u32; 3], cell: impl Fn([i64; 3]) -> VoxelValue) -> VoxelWorld {
    let dims = ChunkDims::new(dims[0], dims[1], dims[2]).unwrap();
    let spec = VoxelGridSpec::new(GridId::new(0), 0.125, dims).unwrap();
    let mut world = VoxelWorld::new(spec);
    for index in 0..27_i64 {
        let coord = ChunkCoord::new(index % 3 - 1, index / 3 % 3 - 1, index / 9 - 1);
        let mut chunk = VoxelChunk::from_spec(&spec);
        let [width, height, depth] = dims.to_array();
        for z in 0..depth {
            for y in 0..height {
                for x in 0..width {
                    let local = LocalVoxelCoord::new(x, y, z);
                    let at = spec.chunk_local_to_voxel(coord, local).to_array();
                    chunk.set(local, cell(at)).unwrap();
                }
            }
        }
        if !chunk.is_empty() {
            world.insert(coord, chunk);
        }
    }
    world
}

fn by_cell(world: &VoxelWorld, options: &SurfaceMeshOptions) -> MeshPayload {
    let (spec, coord) = (world.grid(), ChunkCoord::ORIGIN);
    let around = Neighbourhood::around(world, &spec, coord);
    let chunk = world.get(coord).unwrap();
    mesh_cubes_of_chunk_by_cell(world, &spec, coord, chunk, &around, options)
        .unwrap()
        .into_payload()
}

/// The origin chunk's payload is the one made cell by cell, with vertex
/// occlusion and without, and with water and glass see-through and not.
fn matches_reference(name: &str, world: &VoxelWorld) {
    for vertex_occlusion in [0.0, 0.42] {
        for non_occluding in [BTreeSet::new(), BTreeSet::from([WATER, GLASS])] {
            let options = SurfaceMeshOptions {
                vertex_occlusion,
                non_occluding,
                ..SurfaceMeshOptions::default()
            };
            let reference = by_cell(world, &options);
            let mesh = mesh_chunk_in_world_with_options(world, ChunkCoord::ORIGIN, &options)
                .unwrap()
                .unwrap();
            // Field by field, for a failure that can be read.
            let case = format!("{name}, occlusion {vertex_occlusion}, {options:?}");
            assert_eq!(mesh.stats, reference.stats, "{case}");
            assert_eq!(mesh.groups, reference.groups, "{case}");
            assert!(mesh == reference, "{case}: the streams differ");
        }
    }
}

/// A repeatable value for a voxel.
fn noise(at: [i64; 3], seed: u64) -> u64 {
    let mut hash = seed ^ 0x9e37_79b9_7f4a_7c15;
    for value in at {
        hash = (hash ^ value as u64).wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^= hash >> 32;
    }
    hash
}

/// The chunk sizes in use, and the longest rows along each axis.
const SIZES: [[u32; 3]; 5] = [[16; 3], [32; 3], [62, 3, 9], [7, 62, 4], [5, 8, 62]];

#[test]
fn a_solid_block_and_a_checkerboard_match() {
    for dims in SIZES {
        matches_reference("solid world", &world(dims, |_| solid(1, 0)));
        matches_reference(
            "lone solid chunk",
            &world(dims, |at| {
                let within = (0..3).all(|axis| (0..i64::from(dims[axis])).contains(&at[axis]));
                if within {
                    solid(1, 0)
                } else {
                    VoxelValue::EMPTY
                }
            }),
        );
        matches_reference(
            "checkerboard",
            &world(dims, |at| {
                if at.iter().sum::<i64>() % 2 == 0 {
                    solid(3, 0)
                } else {
                    VoxelValue::EMPTY
                }
            }),
        );
    }
}

#[test]
fn mixed_orientations_and_variants_match() {
    for dims in SIZES {
        matches_reference(
            "states in bands",
            &world(dims, |[x, y, z]| {
                if y > 9 + (x + z) % 3 {
                    VoxelValue::EMPTY
                } else {
                    solid(
                        2 + (z.rem_euclid(9) / 5) as u16,
                        x.rem_euclid(13) as u16 / 2,
                    )
                }
            }),
        );
    }
}

#[test]
fn a_carved_room_matches() {
    for dims in SIZES {
        matches_reference(
            "carved room",
            &world(dims, |[x, y, z]| {
                let within = |point: [f64; 3], radius: f64| {
                    let offset = [x as f64 + 0.5, y as f64 + 0.5, z as f64 + 0.5];
                    (0..3)
                        .map(|axis| (offset[axis] - point[axis]).powi(2))
                        .sum::<f64>()
                        <= radius * radius
                };
                let carved = (3..13).contains(&x) && (2..11).contains(&y) && z > 1
                    || within([14.0, 9.0, 6.0], 6.5)
                    || within([-1.0, 15.0, 15.0], 5.0);
                if carved {
                    VoxelValue::EMPTY
                } else if y < 2 {
                    solid(4, 0)
                } else {
                    solid(5, 0)
                }
            }),
        );
    }
}

/// Unlike materials meeting inside a chunk and across its edges, see-through
/// ones among them in several states.
#[test]
fn a_boundary_between_unlike_materials_matches() {
    for dims in SIZES {
        matches_reference(
            "lake bed",
            &world(dims, |[x, y, z]| {
                let bed = 4 + (x / 5 + z / 7).rem_euclid(3);
                match y {
                    _ if y < bed => solid(1 + (x < 6) as u16, 0),
                    _ if y > 12 => VoxelValue::EMPTY,
                    _ if x.rem_euclid(11) == 3 => solid(GLASS, 0),
                    _ => solid(WATER, (z.rem_euclid(6) / 3 + y % 2) as u16),
                }
            }),
        );
    }
}

/// Every kind of neighbour at every place, from a few kinds to one a cell.
#[test]
fn noise_matches() {
    for (seed, dims) in SIZES.into_iter().enumerate() {
        for (fill, kinds) in [(8, 1), (50, 3), (50, 12), (92, 9), (70, 40_000)] {
            matches_reference(
                &format!("noise {fill}% of {kinds} kinds"),
                &world(dims, |at| {
                    let value = noise(at, seed as u64);
                    if value % 100 >= fill {
                        return VoxelValue::EMPTY;
                    }
                    let kind = (value >> 32) % kinds;
                    solid(
                        (kind / 3 + 1) as u16 % 11,
                        (kind % 3 + kind / 33 * 4) as u16,
                    )
                }),
            );
        }
    }
}

/// Cubes among reconstructed cells, see-through ones of either too, have the
/// faces they have cell by cell.
#[test]
fn cubes_beside_reconstructed_cells_match() {
    let surface = |mode, placement| MaterialSurface {
        mode,
        character: SurfaceCharacter {
            placement,
            ..Default::default()
        },
    };
    let (smooth, blocky) = (VertexPlacement::Smooth, VertexPlacement::Blocky);
    let materials = [
        (1, surface(SurfaceMode::DualContouring, smooth)),
        (2, surface(SurfaceMode::MarchingCubes, smooth)),
        (3, surface(SurfaceMode::DualContouring, blocky)),
        (GLASS, surface(SurfaceMode::DualContouring, smooth)),
    ];
    for (seed, dims) in SIZES.into_iter().enumerate() {
        for (fill, vertex_occlusion) in [(50, 0.42), (90, 0.0), (97, 0.42)] {
            let options = SurfaceMeshOptions {
                vertex_occlusion,
                non_occluding: BTreeSet::from([WATER, GLASS]),
                materials: SurfaceMaterials::new(materials).unwrap(),
                ..SurfaceMeshOptions::default()
            };
            let world = world(dims, |at| {
                let value = noise(at, seed as u64);
                if value % 100 >= fill {
                    return VoxelValue::EMPTY;
                }
                // Water in pools, for its faces toward a bed that go.
                let pool = at[1].rem_euclid(5) > 2;
                let slot = [1, 2, 3, 4, 5, WATER, WATER, GLASS][(value >> 32) as usize % 8];
                solid(if pool && slot > 3 { WATER } else { slot }, 0)
            });
            let reference = by_cell(&world, &options);
            let mesh = mesh_voxel_chunk(&world, ChunkCoord::ORIGIN, &options)
                .unwrap()
                .unwrap();
            let mesh = mesh.mesh.into_payload();
            assert!(!mesh.indices.is_empty());
            assert_eq!(mesh.groups, reference.groups, "{dims:?} {fill}");
            assert!(mesh == reference, "{dims:?} {fill}: the streams differ");
        }
    }
}

/// Chunks wider than a 64-bit word mesh through 128-bit boards up to 126, and
/// chunks wider than 126 still fall back cell by cell.
#[test]
fn a_chunk_wider_than_a_word_still_meshes() {
    for dims in [
        [64, 4, 4],
        [4, 64, 4],
        [4, 4, 64],
        [126, 3, 5],
        [5, 126, 3],
        [3, 5, 126],
        [128, 4, 4],
    ] {
        matches_reference(
            &format!("wide {dims:?}"),
            &world(dims, |[x, y, z]| {
                if (x + y + z).rem_euclid(5) == 0 {
                    VoxelValue::EMPTY
                } else {
                    solid(1 + (x.rem_euclid(7) / 4) as u16, y.rem_euclid(3) as u16)
                }
            }),
        );
    }
}

/// A 64³ chunk matches cell-by-cell through the 128-bit binary boards.
#[test]
fn a_64_cubed_chunk_matches_reference() {
    let dims = [64, 64, 64];
    matches_reference(
        "64 cubed",
        &world(dims, |[x, y, z]| {
            if y < 6 {
                solid(1, 0)
            } else if (x - 32).abs() < 18 && (z - 32).abs() < 18 && y < 44 {
                if (x + z).rem_euclid(11) == 0 {
                    solid(GLASS, 0)
                } else {
                    solid(2, (x.rem_euclid(4)) as u16)
                }
            } else {
                VoxelValue::EMPTY
            }
        }),
    );
}

/// A body's grid with cells and holes of every kind in it.
fn body_cells() -> VoxelChunk {
    cells_of([40, 21, 33])
}

fn cells_of([width, height, depth]: [u32; 3]) -> VoxelChunk {
    let dims = ChunkDims::new(width, height, depth).unwrap();
    let mut cells = VoxelChunk::new(GridId::new(0), dims);
    for z in 0..depth {
        for y in 0..height {
            for x in 0..width {
                let kind = noise([x, y, z].map(|at| i64::from(at / 3)), 5) % 9;
                let value = match kind {
                    0..=2 => VoxelValue::EMPTY,
                    3 => solid(GLASS, 0),
                    kind => solid(1 + (kind % 2) as u16, (kind % 4) as u16),
                };
                cells.set(LocalVoxelCoord::new(x, y, z), value).unwrap();
            }
        }
    }
    cells
}

/// A unit face: its cell, slot, state and authored direction, the way it
/// faces, and its corners' light.
type UnitFace = ([i64; 3], u16, u16, Option<Direction6>, [i64; 3], [u32; 4]);

/// The unit faces a payload's quads cover.
fn unit_faces(mesh: &MeshPayload, cell_size: f64) -> BTreeSet<UnitFace> {
    let mut faces = BTreeSet::new();
    for group in &mesh.groups {
        for quad in (group.start..group.start + group.count).step_by(6) {
            let base = mesh.indices[quad as usize] as usize / 4 * 4;
            let normal: [i64; 3] = std::array::from_fn(|axis| mesh.normals[base * 3 + axis] as i64);
            let corners: [[i64; 3]; 4] = std::array::from_fn(|corner| {
                std::array::from_fn(|axis| {
                    let at = f64::from(mesh.positions[(base + corner) * 3 + axis]);
                    (at / cell_size).round() as i64
                })
            });
            let light = std::array::from_fn(|corner| {
                mesh.occlusion
                    .get(base + corner)
                    .map_or(0, |light| light.to_bits())
            });
            let low: [i64; 3] =
                std::array::from_fn(|axis| corners.iter().map(|at| at[axis]).min().unwrap());
            let high: [i64; 3] = std::array::from_fn(|axis| {
                let high = corners.iter().map(|at| at[axis]).max().unwrap();
                high.max(low[axis] + 1)
            });
            for z in low[2]..high[2] {
                for y in low[1]..high[1] {
                    for x in low[0]..high[0] {
                        // The cell behind the face.
                        let cell = std::array::from_fn(|axis| {
                            [x, y, z][axis] - i64::from(normal[axis] > 0)
                        });
                        let slot = group.material_slot;
                        let face = (cell, slot, group.state, group.direction, normal, light);
                        assert!(faces.insert(face), "{face:?} is drawn twice");
                    }
                }
            }
        }
    }
    faces
}

fn body_options(vertex_occlusion: f32) -> SurfaceMeshOptions {
    SurfaceMeshOptions {
        vertex_occlusion,
        non_occluding: BTreeSet::from([GLASS]),
        ..SurfaceMeshOptions::default()
    }
}

/// A body drawn in regions shows the faces, shades and materials the scene
/// showed for the same cells, whatever the regions' size.
#[test]
fn a_body_in_regions_shows_the_faces_of_the_same_scene_chunk() {
    const CELL: f64 = 0.125;
    let cells = body_cells();
    let dims = cells.dims();
    let mut world = VoxelWorld::new(VoxelGridSpec::new(GridId::new(0), CELL, dims).unwrap());
    world.insert(ChunkCoord::ORIGIN, cells.clone());
    for vertex_occlusion in [0.0, 0.42] {
        let options = body_options(vertex_occlusion);
        let scene = mesh_chunk_in_world_with_options(&world, ChunkCoord::ORIGIN, &options)
            .unwrap()
            .unwrap();
        let expected = unit_faces(&scene, CELL);
        assert_eq!(expected.len(), scene.stats.source_faces as usize);
        for tile in [8, 16, 32, 62] {
            let mut drawn = BTreeSet::new();
            let [width, height, depth] = dims.to_array();
            for z in (0..depth).step_by(tile) {
                for y in (0..height).step_by(tile) {
                    for x in (0..width).step_by(tile) {
                        let tile = tile as u32;
                        let region = LocalVoxelRegion::new(
                            LocalVoxelCoord::new(x, y, z),
                            LocalVoxelCoord::new(
                                (x + tile).min(width),
                                (y + tile).min(height),
                                (z + tile).min(depth),
                            ),
                        );
                        let mesh = mesh_cube_region(&cells, region, CELL, &options).unwrap();
                        let mesh = mesh.map(CubeFaces::into_payload);
                        for face in mesh.iter().flat_map(|mesh| unit_faces(mesh, CELL)) {
                            assert!(drawn.insert(face), "{face:?} is in two regions");
                        }
                    }
                }
            }
            assert!(
                drawn == expected,
                "regions of {tile}, occlusion {vertex_occlusion}"
            );
        }
    }
}

/// A grid meshed whole, its origin at a point of it, shows the faces the same
/// cells show in a scene, with a group for each slot, state and direction and
/// its pictures where the grid's origin puts them.
#[test]
fn a_grid_meshed_whole_shows_the_faces_of_the_same_scene_chunk() {
    shows_the_faces_of_a_scene_chunk(&cells_of([70, 21, 130]));
}

/// The middle region of a wall has rows alike with their halo on both sides:
/// all 64 bits of a word (#13101).
#[test]
fn a_long_wall_of_one_material_has_no_gaps() {
    for dims in [[187, 9, 3], [3, 187, 9], [9, 3, 187]] {
        let [width, height, depth] = dims;
        let dims = ChunkDims::new(width, height, depth).unwrap();
        let wall = vec![solid(1, 0); dims.volume() as usize];
        let wall = VoxelChunk::from_values(GridId::new(0), dims, &wall).unwrap();
        shows_the_faces_of_a_scene_chunk(&wall);
    }
}

fn shows_the_faces_of_a_scene_chunk(cells: &VoxelChunk) {
    const CELL: f64 = 0.125;
    const FOOT: [i32; 3] = [33, 2, -5];
    let mut world =
        VoxelWorld::new(VoxelGridSpec::new(GridId::new(0), CELL, cells.dims()).unwrap());
    world.insert(ChunkCoord::ORIGIN, cells.clone());
    for vertex_occlusion in [0.0, 0.42] {
        let options = body_options(vertex_occlusion);
        let scene = mesh_chunk_in_world_with_options(&world, ChunkCoord::ORIGIN, &options)
            .unwrap()
            .unwrap();
        let mesh = mesh_cube_grid(cells, FOOT, CELL, &options)
            .unwrap()
            .unwrap();
        assert_eq!(mesh.origin, FOOT.map(i64::from));
        let kinds = mesh.groups.iter();
        let kinds: BTreeSet<_> = kinds
            .map(|group| (group.material_slot, group.state, group.direction))
            .collect();
        assert_eq!(kinds.len(), mesh.groups.len());
        let (bounds, stats) = (mesh.bounds, mesh.stats);
        let mesh = mesh.into_payload();
        let points = mesh.positions.as_chunks::<3>().0;
        for axis in 0..3 {
            let along = points.iter().map(|point| point[axis]);
            let (low, high) = along.fold((f32::MAX, f32::MIN), |(low, high), at| {
                (low.min(at), high.max(at))
            });
            assert_eq!((low, high), (bounds.min[axis], bounds.max[axis]));
        }
        let drawn: BTreeSet<UnitFace> = unit_faces(&mesh, CELL)
            .into_iter()
            .map(|(cell, slot, state, direction, normal, light)| {
                let cell = std::array::from_fn(|axis| cell[axis] + i64::from(FOOT[axis]));
                (cell, slot, state, direction, normal, light)
            })
            .collect();
        assert_eq!(drawn.len(), stats.source_faces as usize);
        assert!(
            drawn == unit_faces(&scene, CELL),
            "occlusion {vertex_occlusion}"
        );
    }
}

/// Every face of a body splits between its brighter opposing corners, in all
/// six directions, and keeps facing outwards.
#[test]
fn a_body_splits_its_faces_along_the_brighter_diagonal() {
    let cells = body_cells();
    let [width, height, depth] = cells.dims().to_array();
    let whole = LocalVoxelRegion::new(
        LocalVoxelCoord::new(0, 0, 0),
        LocalVoxelCoord::new(width, height, depth),
    );
    let mesh = mesh_cube_region(&cells, whole, 0.125, &body_options(0.42))
        .unwrap()
        .unwrap()
        .into_payload();
    let point = |vertex: u32| -> [f32; 3] {
        std::array::from_fn(|axis| mesh.positions[vertex as usize * 3 + axis])
    };
    let mut turned = BTreeSet::new();
    for quad in mesh.indices.as_chunks::<6>().0 {
        let base = quad.iter().min().unwrap();
        let (shared, apart): (Vec<u32>, Vec<u32>) = (0..4)
            .map(|corner| base + corner)
            .partition(|corner| quad.iter().filter(|index| *index == corner).count() == 2);
        let light = |corners: &[u32]| -> f32 {
            corners
                .iter()
                .map(|corner| mesh.occlusion[*corner as usize])
                .sum()
        };
        assert!(light(&shared) > light(&apart) - 1.0e-5, "{quad:?}");
        let normal: [f32; 3] = std::array::from_fn(|axis| mesh.normals[*base as usize * 3 + axis]);
        if shared[0] != *base {
            turned.insert(normal.map(|value| value as i32));
        }
        for triangle in quad.as_chunks::<3>().0 {
            let [a, b, c] = [point(triangle[0]), point(triangle[1]), point(triangle[2])];
            let (u, v): ([f32; 3], [f32; 3]) = (
                std::array::from_fn(|axis| b[axis] - a[axis]),
                std::array::from_fn(|axis| c[axis] - a[axis]),
            );
            let facing = (0..3)
                .map(|axis| {
                    let (next, last) = ((axis + 1) % 3, (axis + 2) % 3);
                    normal[axis] * (u[next] * v[last] - u[last] * v[next])
                })
                .sum::<f32>();
            assert!(facing > 0.0, "{quad:?} faces inwards");
        }
    }
    assert_eq!(
        turned.len(),
        6,
        "each direction has quads split the other way"
    );
}
