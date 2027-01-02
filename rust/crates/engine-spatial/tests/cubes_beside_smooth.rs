//! A scene of cubes and a reconstructed material keeps the two apart: a chunk
//! of cubes alone is what it is in a scene of cubes, and edits and arrivals
//! give what a scene built in one pass has.

use engine_spatial::{
    DeferredChunkRebuild, MaterialSurface, MaterialVoxel, SurfaceMaterials, SurfaceMeshOptions,
    SurfaceMode, VoxelChunkIdentity, VoxelChunkPayload, VoxelChunkResidencyOperation,
    VoxelChunkResidencyService, VoxelCollisionScene, VoxelEdit, VoxelEditService, VoxelMeshChunk,
    VoxelSurface,
};

const CHUNK: i64 = 8;
const SOIL: u16 = 1;
const WALL: u16 = 2;
const WATER: u16 = 3;

/// Deterministic pseudo-random sequence for repeatable workloads.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, bound: i64) -> i64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % bound as u64) as i64
    }
}

fn soil_and_cubes(mode: SurfaceMode) -> SurfaceMeshOptions {
    let cubes = MaterialSurface {
        mode: SurfaceMode::GreedyCubes,
        character: Default::default(),
    };
    SurfaceMeshOptions {
        materials: SurfaceMaterials::new([(WALL, cubes), (WATER, cubes)]).unwrap(),
        ..cubes_alone(mode)
    }
}

fn cubes_alone(mode: SurfaceMode) -> SurfaceMeshOptions {
    SurfaceMeshOptions {
        vertex_occlusion: 0.4,
        distance_fields: true,
        non_occluding: [WATER].into(),
        ..SurfaceMeshOptions::with_mode(mode)
    }
}

fn scene(voxels: Vec<MaterialVoxel>, options: SurfaceMeshOptions) -> VoxelCollisionScene {
    VoxelCollisionScene::from_material_voxels_with_mesh_options(1.0, CHUNK as u32, voxels, options)
        .unwrap()
}

/// What tells two meshes of a chunk apart.
fn told_by(chunk: &VoxelMeshChunk) -> Vec<(u64, u64)> {
    let parts = chunk.parts();
    parts
        .map(|mesh| (mesh.content_hash, mesh.field_hash))
        .collect()
}

#[test]
fn a_chunk_of_cubes_is_what_it_is_in_a_scene_of_cubes() {
    // A tower of cubes, and soil from 24 cells on.
    let tower = |x: i64, y: i64, z: i64| (x * 5 + y * 3 + z * 7) % 11 != 0;
    let mut voxels = Vec::new();
    for x in 0..48 {
        for z in 0..16 {
            for y in 0..20 {
                let soil = x >= 24 && y < 6 + (x + z) % 3;
                if soil || x < 20 && tower(x, y, z) {
                    voxels.push(MaterialVoxel {
                        state: 0,
                        address: [x, y, z],
                        material_slot: if soil { SOIL } else { WALL },
                    });
                }
            }
        }
    }
    let cubes: Vec<_> = (voxels.iter().copied())
        .filter(|voxel| voxel.material_slot != SOIL)
        .collect();
    for mode in [SurfaceMode::DualContouring, SurfaceMode::MarchingCubes] {
        let mixed = scene(voxels.clone(), soil_and_cubes(mode));
        let alone = scene(cubes.clone(), cubes_alone(SurfaceMode::GreedyCubes));
        let mut compared = 0;
        // Those beside the soil's first chunks read it for their shade.
        for chunk in alone.mesh_chunks().filter(|chunk| chunk.chunk[0] < 2) {
            let beside = mixed.mesh_chunk(chunk.chunk).unwrap();
            assert!(matches!(beside.surface, VoxelSurface::Cubes { .. }));
            assert_eq!(beside.content_hash, chunk.content_hash);
            assert!(beside.smooth.is_none());
            assert!(beside == chunk, "{:?}", chunk.chunk);
            compared += 1;
        }
        assert_eq!(compared, 12);
        let soil = mixed.mesh_chunk([4, 0, 0]).unwrap();
        assert!(soil.index_count() == 0 && soil.smooth.is_some());
    }
}

/// A chunk may own some of a surface that its own cells have no part in.
#[test]
fn a_surface_is_the_same_however_the_land_is_cut_into_chunks() {
    for mode in [SurfaceMode::DualContouring, SurfaceMode::MarchingCubes] {
        // Soil and wall by turns, in blocks as wide as the smaller chunks.
        let mut random = Lcg(7);
        let mut voxels = Vec::new();
        for at in 0..16 * 16 * 16 {
            let address = [at % 16, at / 16 % 16, at / 256];
            let block: i64 = address.iter().map(|edge| edge / CHUNK).sum();
            if random.next(6) > 0 {
                voxels.push(MaterialVoxel {
                    state: 0,
                    address,
                    material_slot: if block % 2 == 0 { SOIL } else { WALL },
                });
            }
        }
        let surface = |chunk_size: u32| {
            let scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
                1.0,
                chunk_size,
                voxels.iter().copied(),
                soil_and_cubes(mode),
            )
            .unwrap();
            let mut triangles = Vec::new();
            let mut owners = 0;
            for chunk in scene.mesh_chunks() {
                let block: i64 = chunk.chunk.iter().sum();
                let Some(smooth) = &chunk.smooth else {
                    continue;
                };
                owners += block.rem_euclid(2);
                let VoxelSurface::Triangles(mesh) = &smooth.surface else {
                    panic!("a surface is of triangles")
                };
                let origin = chunk.chunk.map(|edge| edge * i64::from(chunk_size));
                for corners in mesh.indices.as_chunks::<3>().0 {
                    let mut corners = corners.map(|corner| {
                        let at = corner as usize * 3;
                        [0, 1, 2].map(|axis| {
                            let at = f64::from(mesh.positions[at + axis]) + origin[axis] as f64;
                            (at * 1024.0).round() as i64
                        })
                    });
                    corners.sort_unstable();
                    triangles.push(corners);
                }
            }
            triangles.sort_unstable();
            (triangles, owners)
        };
        let (small, owners) = surface(CHUNK as u32);
        assert!(small.len() > 1_000);
        assert!(small == surface(16).0, "{mode:?}");
        // Chunks of wall alone that own some of it.
        assert_eq!(owners > 0, mode == SurfaceMode::MarchingCubes);
    }
}

fn assert_as_built_anew(scene: &VoxelCollisionScene, context: &str) {
    let voxels = scene.material_voxels();
    let fresh = self::scene(voxels, scene.mesh_options().clone());
    let meshes = |scene: &VoxelCollisionScene| {
        let chunks = scene.mesh_chunks();
        let chunks = chunks.filter(|chunk| chunk.parts().any(|mesh| mesh.index_count() > 0));
        chunks
            .map(|chunk| (chunk.chunk, told_by(chunk)))
            .collect::<Vec<_>>()
    };
    assert_eq!(meshes(scene), meshes(&fresh), "{context}");
    assert_eq!(
        scene.multi_loop_cells(),
        fresh.multi_loop_cells(),
        "{context}"
    );
    for x in (-1..26).step_by(2) {
        for z in (-1..18).step_by(3) {
            for (from, toward) in [
                ([x as f64 + 0.3, 30.0, z as f64 + 0.6], [0.0, -1.0, 0.0]),
                ([-3.0, x as f64 + 0.3, z as f64 + 0.6], [1.0, 0.0, 0.0]),
            ] {
                assert_eq!(
                    scene.raycast(from, toward, 40.0),
                    fresh.raycast(from, toward, 40.0),
                    "{context}: ray from {from:?}"
                );
            }
        }
    }
}

fn assert_coarse_as_built_anew(scene: &VoxelCollisionScene, context: &str) {
    for chunk in scene.mesh_chunks() {
        let kept = scene.coarse_mesh(chunk.chunk).map(|mesh| (**mesh).clone());
        let built = scene.coarse_mesh_chunk(chunk.chunk).transpose().unwrap();
        assert!(kept == built, "{context}: {:?}", chunk.chunk);
    }
}

/// A chunk of one kind, or of both, by `kind`.
fn cells(random: &mut Lcg, kind: i64) -> VoxelChunkPayload {
    let slots = (0..CHUNK * CHUNK * CHUNK)
        .map(|at| {
            let y = at / CHUNK % CHUNK;
            match (kind, random.next(8)) {
                (_, 0) => 0,
                (0, _) => SOIL,
                (1, 1) => WATER,
                (1, _) => WALL,
                (_, 1) => WATER,
                _ if y < 4 => SOIL,
                _ if at % CHUNK < 3 => WALL,
                _ => 0,
            }
        })
        .collect();
    VoxelChunkPayload::new([CHUNK as u32; 3], slots)
}

/// Edits that turn chunks from one kind to another and back, by chunk borders
/// most of all, and chunks that arrive and go beside them.
#[test]
fn edits_and_arrivals_give_what_a_scene_built_in_one_pass_has() {
    for mode in [SurfaceMode::DualContouring, SurfaceMode::MarchingCubes] {
        let mut random = Lcg(0x13464);
        let mut scene = scene(Vec::new(), soil_and_cubes(mode));
        scene.set_coarse_meshes(true);
        let mut block = Vec::new();
        for x in 0..3 {
            for y in 0..2 {
                for z in 0..2 {
                    block.push(VoxelChunkResidencyOperation::Admit {
                        chunk: VoxelChunkIdentity::new(x, y, z),
                        payload: cells(&mut random, (x + y) % 3),
                    });
                }
            }
        }
        VoxelChunkResidencyService::apply(&mut scene, &block).unwrap();
        assert_as_built_anew(&scene, "admitted");
        for step in 0..50 {
            let context = format!("{mode:?} step {step}");
            if step % 10 == 9 {
                // A chunk goes and comes back otherwise, on a worker.
                let chunk = VoxelChunkIdentity::new(random.next(3), random.next(2), 0);
                let kind = random.next(3);
                let operations = [VoxelChunkResidencyOperation::Replace {
                    chunk,
                    payload: cells(&mut random, kind),
                }];
                let (_, rebuild) =
                    VoxelChunkResidencyService::apply_deferred(&mut scene, operations.to_vec())
                        .unwrap();
                rebuild.install(&mut scene).unwrap();
            } else {
                let center = [
                    random.next(3) * CHUNK + random.next(3) - 1,
                    random.next(2 * CHUNK),
                    random.next(2) * CHUNK + random.next(3) - 1,
                ];
                let slot = random.next(4) as u16;
                let reach = 1 + random.next(3);
                let mut edits = Vec::new();
                for at in 0..reach * reach * reach {
                    let by = [at % reach, at / reach % reach, at / reach / reach];
                    let address = std::array::from_fn(|axis| center[axis] + by[axis]);
                    if (0..3).any(|axis| address[axis] < 0 || address[axis] >= [24, 16, 16][axis]) {
                        continue;
                    }
                    edits.push(match slot {
                        0 => VoxelEdit::Clear { address },
                        material_slot => VoxelEdit::Set {
                            address,
                            material_slot,
                        },
                    });
                }
                // Setting what is there already changes nothing.
                if VoxelEditService::apply(&mut scene, &edits).is_err() {
                    continue;
                }
            }
            assert_as_built_anew(&scene, &context);
            if let Some(rebuild) = DeferredChunkRebuild::coarse(&mut scene) {
                rebuild.install(&mut scene).unwrap();
            }
            assert_coarse_as_built_anew(&scene, &context);
        }
    }
}
