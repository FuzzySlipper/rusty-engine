//! Meshing the part of a chunk an edit reached gives the mesh of the whole
//! chunk, bit for bit, and an edit reaches no chunk it was not said to.

use std::collections::{BTreeMap, BTreeSet};

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelCoord, VoxelGridSpec};
use core_voxel::VoxelValue;
use svc_mesh::{
    mesh_voxel_chunk, reached_chunks, remesh_chunk_in_world, ChunkMesh, MaterialSurface,
    MeshPayload, MeshStats, MeshedChunk, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions,
    SurfaceMode, TerrainLayers, VertexPlacement, VoxelChange, VoxelMesh,
};
use svc_spatial::VoxelWorld;
use svc_volume::{EdgeCrossing, VoxelChunk};

const SIZE: i64 = 12;
/// Chunks along each axis of the world.
const CHUNKS: i64 = 2;
const EDITS: usize = 40;

struct Random(u64);
impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (value ^ (value >> 31)) as f64 / u64::MAX as f64
    }

    fn below(&mut self, end: i64) -> i64 {
        ((self.next() * end as f64) as i64).min(end - 1)
    }
}

fn spec() -> VoxelGridSpec {
    VoxelGridSpec::new(
        GridId::new(0),
        0.125,
        ChunkDims::cubic(SIZE as u32).unwrap(),
    )
    .unwrap()
}

fn local(voxel: [i64; 3]) -> (ChunkCoord, LocalVoxelCoord) {
    spec().voxel_to_chunk_local(VoxelCoord::new(voxel[0], voxel[1], voxel[2]))
}

/// A thick floor of slot 1 with a wall of slot 2 on it and a pool of slot 4.
fn world(slots: &[u16]) -> VoxelWorld {
    let mut world = VoxelWorld::new(spec());
    for z in 0..CHUNKS {
        for y in 0..CHUNKS {
            for x in 0..CHUNKS {
                world.insert(ChunkCoord::new(x, y, z), VoxelChunk::from_spec(&spec()));
            }
        }
    }
    let end = SIZE * CHUNKS;
    for z in 0..end {
        for y in 0..end {
            for x in 0..end {
                let slot = if y < 8 {
                    slots[0]
                } else if (10..14).contains(&x) && y < 19 {
                    slots[1]
                } else if x > 16 && y < 11 {
                    slots[slots.len() - 1]
                } else {
                    continue;
                };
                let (chunk, at) = local([x, y, z]);
                world
                    .get_mut(chunk)
                    .unwrap()
                    .set(at, VoxelValue::solid_raw(slot))
                    .unwrap();
            }
        }
    }
    world
}

/// Carve, fill or paint a ball, storing crossings where a carve leaves them,
/// and say what changed.
fn edit(
    world: &mut VoxelWorld,
    random: &mut Random,
    slots: &[u16],
) -> Vec<(VoxelCoord, VoxelChange)> {
    let end = SIZE * CHUNKS;
    let center = [0, 1, 2].map(|_| random.next() * end as f64);
    let center = [center[0], 4.0 + center[1] * 0.6, center[2]];
    let radius = 0.8 + random.next() * 2.5;
    let slot = slots[random.below(slots.len() as i64) as usize];
    let kind = random.below(4);
    let mut changes = Vec::new();
    for z in 0..end {
        for y in 0..end {
            for x in 0..end {
                let at = [x, y, z];
                let distance = (0..3)
                    .map(|axis| (at[axis] as f64 + 0.5 - center[axis]).powi(2))
                    .sum::<f64>()
                    .sqrt()
                    - radius;
                if distance > 1.0 || (kind == 2 && distance > 0.0) {
                    continue;
                }
                let (chunk, voxel) = local(at);
                let chunk = world.get_mut(chunk).unwrap();
                let was = chunk.get(voxel).unwrap();
                let density = chunk.density(voxel).unwrap();
                let (value, density) = match kind {
                    // Paint.
                    2 if was.is_empty() => continue,
                    2 => (VoxelValue::solid_raw(slot), density),
                    // Fill.
                    1 if distance < 0.0 => {
                        let value = if was.is_empty() {
                            VoxelValue::solid_raw(slot)
                        } else {
                            was
                        };
                        (value, distance as f32)
                    }
                    1 => continue,
                    _ if -distance as f32 > density => {
                        let value = if distance <= 0.0 {
                            VoxelValue::EMPTY
                        } else {
                            was
                        };
                        (value, distance as f32)
                    }
                    _ => continue,
                };
                let recoloured = chunk.set(voxel, value).unwrap();
                let reshaped = chunk.set_density(voxel, density).unwrap();
                let axis = random.below(3) as usize;
                let crossing = (kind == 3 && random.next() < 0.7).then(|| EdgeCrossing {
                    at: random.next() as f32,
                    normal: [0.6, 0.8, 0.0],
                });
                let crossed = chunk.set_edge_crossing(voxel, axis, crossing).unwrap();
                let change = if was.is_empty() != value.is_empty() {
                    VoxelChange::Solidity
                } else if recoloured {
                    VoxelChange::Material
                } else if reshaped || crossed {
                    VoxelChange::Density
                } else {
                    continue;
                };
                changes.push((VoxelCoord::new(x, y, z), change));
            }
        }
    }
    changes
}

/// A chunk's reconstructed surface: all of its mesh, or the part beside its
/// cubes.
fn surface_of(chunk: &mut MeshedChunk) -> Option<&mut Box<MeshPayload>> {
    match &mut chunk.mesh {
        VoxelMesh::Triangles(mesh) => Some(mesh),
        VoxelMesh::Cubes(_) => chunk.smooth.as_mut(),
    }
}

/// A chunk in what is drawn and collided with: the counts of what was sampled
/// to make it differ.
fn drawn(mut chunk: MeshedChunk) -> MeshedChunk {
    if let Some(mesh) = surface_of(&mut chunk) {
        mesh.stats = MeshStats {
            sampled_cells: 0,
            qef_rank_deficient: 0,
            qef_fallbacks: 0,
            source_faces: 0,
            ..mesh.stats
        };
    }
    chunk
}

fn remesh(
    world: &VoxelWorld,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
    chunk: &MeshedChunk,
    reach: &svc_mesh::ChunkReach,
) -> Option<MeshedChunk> {
    let mut chunk = chunk.clone();
    let before = surface_of(&mut chunk).cloned();
    let origin = spec().chunk_origin_voxel(coord).to_array();
    let owners: Vec<u32> = before
        .iter()
        .flat_map(|before| &before.triangle_owners)
        .map(|owner| {
            let [x, y, z] = std::array::from_fn(|axis| owner[axis] - origin[axis]);
            ((z * SIZE + y) * SIZE + x) as u32
        })
        .collect();
    let mesh = before
        .as_ref()
        .map_or_else(ChunkMesh::default, |before| ChunkMesh {
            positions: &before.positions,
            normals: &before.normals,
            tile_coordinates: &before.tile_coordinates,
            layer_weights: &before.layer_weights,
            layer_palette: &before.layer_palette,
            occlusion: &before.occlusion,
            indices: &before.indices,
            groups: &before.groups,
            triangle_owners: &owners,
            triangle_sources: &before.triangle_sources,
            multi_loop_cells: &before.multi_loop_cells,
        });
    let remeshed = remesh_chunk_in_world(world, coord, options, &mesh, reach)?.unwrap();
    match remeshed.cubes {
        Some(cubes) => {
            chunk.mesh = VoxelMesh::Cubes(cubes);
            if let Some(surface) = remeshed.surface {
                chunk.smooth = (!surface.indices.is_empty()).then_some(surface);
            }
        }
        None => {
            if let Some(surface) = remeshed.surface {
                chunk.mesh = VoxelMesh::Triangles(surface);
            }
        }
    }
    Some(chunk)
}

/// Edit a world over and over, each time from the meshes the last edit left,
/// and compare every chunk with its mesh made whole. Returns how many chunks
/// were remeshed in part and how many could not be.
fn check(slots: &[u16], options: &SurfaceMeshOptions) -> (usize, usize) {
    let whole =
        |world: &VoxelWorld, coord| mesh_voxel_chunk(world, coord, options).unwrap().unwrap();
    let mut world = world(slots);
    let coords: Vec<ChunkCoord> = world.resident_chunks().map(|(coord, _)| coord).collect();
    let mut meshes: BTreeMap<ChunkCoord, MeshedChunk> = coords
        .iter()
        .map(|coord| (*coord, whole(&world, *coord)))
        .collect();
    let mut random = Random(12177);
    let (mut parts, mut wholes) = (0, 0);
    for index in 0..EDITS {
        let changes = edit(&mut world, &mut random, slots);
        let reached = reached_chunks(&spec(), options, changes);
        for coord in &coords {
            let fresh = whole(&world, *coord);
            let context = format!("edit {index}, chunk {coord:?}");
            let mesh = match reached.get(coord) {
                Some(reach) => match remesh(&world, *coord, options, &meshes[coord], reach) {
                    Some(mesh) => {
                        parts += 1;
                        mesh
                    }
                    None => {
                        wholes += 1;
                        fresh.clone()
                    }
                },
                None => meshes[coord].clone(),
            };
            let (left, right) = (drawn(mesh.clone()), drawn(fresh));
            assert!(left == right, "{context}");
            meshes.insert(*coord, mesh);
        }
    }
    (parts, wholes)
}

fn surface(
    mode: SurfaceMode,
    placement: VertexPlacement,
    crease: f32,
    roughness: f32,
) -> MaterialSurface {
    MaterialSurface {
        mode,
        character: SurfaceCharacter {
            placement,
            crease_angle_degrees: crease,
            roughness,
        },
    }
}

const CONTOUR: SurfaceMode = SurfaceMode::DualContouring;

fn shot_wall() -> SurfaceMeshOptions {
    SurfaceMeshOptions {
        mode: CONTOUR,
        vertex_occlusion: 0.42,
        materials: SurfaceMaterials::new([
            (1, surface(CONTOUR, VertexPlacement::Sharp, 35.0, 0.0)),
            (2, surface(CONTOUR, VertexPlacement::Sharp, 50.0, 0.08)),
            (3, surface(CONTOUR, VertexPlacement::Smooth, 180.0, 0.0)),
        ])
        .unwrap(),
        ..SurfaceMeshOptions::default()
    }
}

#[test]
fn a_part_of_a_contoured_chunk_remeshes_to_the_whole() {
    let (parts, wholes) = check(&[1, 2, 3], &shot_wall());
    assert!(parts > EDITS && wholes == 0, "{parts} {wholes}");
}

#[test]
fn a_part_remeshes_to_the_whole_with_see_through_and_marched_materials() {
    let options = SurfaceMeshOptions {
        non_occluding: BTreeSet::from([3, 4]),
        materials: SurfaceMaterials::new([
            (1, surface(CONTOUR, VertexPlacement::Sharp, 35.0, 0.0)),
            (
                2,
                surface(
                    SurfaceMode::MarchingCubes,
                    VertexPlacement::Smooth,
                    40.0,
                    0.0,
                ),
            ),
            (4, surface(CONTOUR, VertexPlacement::Smooth, 180.0, 0.0)),
        ])
        .unwrap(),
        ..shot_wall()
    };
    let (parts, wholes) = check(&[1, 2, 3, 4], &options);
    assert!(parts > EDITS && wholes == 0, "{parts} {wholes}");
}

#[test]
fn a_part_remeshes_to_the_whole_beside_cubes() {
    let options = SurfaceMeshOptions {
        materials: SurfaceMaterials::new([
            (1, surface(CONTOUR, VertexPlacement::Sharp, 35.0, 0.0)),
            (
                2,
                surface(SurfaceMode::GreedyCubes, VertexPlacement::Sharp, 180.0, 0.0),
            ),
        ])
        .unwrap(),
        ..shot_wall()
    };
    // A chunk of cubes that no surface reaches is meshed whole.
    let (parts, wholes) = check(&[1, 2, 3], &options);
    assert!(parts > EDITS && parts > wholes, "{parts} {wholes}");
}

/// A layer that comes or goes changes every vertex's weights, so such a
/// chunk is meshed whole.
#[test]
fn a_part_remeshes_to_the_whole_while_its_terrain_layers_stay() {
    let options = SurfaceMeshOptions {
        terrain_layers: Some(TerrainLayers::new(vec![1, 2, 3], 2).unwrap()),
        ..shot_wall()
    };
    let (parts, wholes) = check(&[1, 2, 3], &options);
    assert!(parts > wholes, "{parts} {wholes}");
}

/// Exact blocks merge their faces across the chunk, so a chunk that draws
/// any is meshed whole; the others still remesh in part.
#[test]
fn a_chunk_that_draws_exact_blocks_is_meshed_whole() {
    let options = SurfaceMeshOptions {
        materials: SurfaceMaterials::new([(
            2,
            surface(CONTOUR, VertexPlacement::Blocky, 0.0, 0.0),
        )])
        .unwrap(),
        ..shot_wall()
    };
    let (parts, wholes) = check(&[1, 3, 2], &options);
    assert!(parts > 0 && wholes > 0, "{parts} {wholes}");
}
