//! Chunk meshing, and collision that follows reconstructed surfaces.
//!
//! A chunk whose materials are all drawn as cubes keeps the established
//! cuboid collider. When any material is reconstructed, each chunk collider
//! is derived from what is drawn: a cuboid for every cube-material voxel and
//! for every reconstructed voxel no surface passes through (all 26
//! neighbours solid), plus the chunk's reconstructed surface triangles, each
//! owned by the voxel that produced it.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use core_space::{ChunkCoord, LocalVoxelCoord, VoxelCoord};
use svc_collision::{ChunkSurfaceCollider, VoxelBox};
use svc_mesh::{ChunkReach, SurfaceMeshOptions};
use svc_spatial::VoxelWorld;

use crate::{build_mesh_chunk, CollisionSceneError, VoxelMeshChunk};

/// Below this many chunks per thread, a rebuild stays on the calling thread.
/// A chunk's mesh and collider together take a few hundred microseconds, so
/// two of them outweigh starting a thread.
const CHUNKS_PER_THREAD: usize = 2;

/// Mesh `coordinates` (all resident and non-empty), in parallel when there
/// are enough of them. Returns the meshes in input order and the summed
/// per-chunk meshing time in microseconds.
pub(crate) fn mesh_chunks(
    world: &VoxelWorld,
    coordinates: &[ChunkCoord],
    options: &SurfaceMeshOptions,
) -> Result<(Vec<Arc<VoxelMeshChunk>>, u64), CollisionSceneError> {
    let built = in_parallel(coordinates, |coordinate| {
        let started = Instant::now();
        build_mesh_chunk(world, coordinate, options)
            .map(|mesh| (Arc::new(mesh), started.elapsed().as_micros() as u64))
    });
    let mut meshes = Vec::with_capacity(coordinates.len());
    let mut microseconds = 0_u64;
    for result in built {
        let (mesh, time) = result?;
        meshes.push(mesh);
        microseconds = microseconds.saturating_add(time);
    }
    Ok((meshes, microseconds))
}

/// `build` for each coordinate, in input order, on scoped threads when there
/// are enough coordinates.
pub(crate) fn in_parallel<T: Send>(
    coordinates: &[ChunkCoord],
    build: impl Fn(ChunkCoord) -> T + Sync,
) -> Vec<T> {
    let build_slice = |slice: &[ChunkCoord]| slice.iter().map(|c| build(*c)).collect::<Vec<_>>();
    let threads = std::thread::available_parallelism()
        .map_or(1, |threads| threads.get())
        .min(coordinates.len() / CHUNKS_PER_THREAD);
    if threads <= 1 {
        return build_slice(coordinates);
    }
    let per_thread = coordinates.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let handles: Vec<_> = coordinates
            .chunks(per_thread)
            .map(|slice| scope.spawn(|| build_slice(slice)))
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("chunk meshing does not panic"))
            .collect()
    })
}

/// The cuboid voxels of one chunk of a session with reconstructed materials:
/// cube materials, and reconstructed voxels no surface passes through: none
/// touches empty space or a different non-occluding material.
/// Noncollidable materials contribute nothing; a reconstructed voxel beside a
/// noncollidable solid that occludes keeps its cuboid, since no surface is
/// drawn between them.
pub(crate) fn collider_cubes(
    world: &VoxelWorld,
    noncollidable: &BTreeSet<u16>,
    options: &SurfaceMeshOptions,
    coordinate: ChunkCoord,
) -> Vec<VoxelCoord> {
    let grid = world.grid();
    let Some(chunk) = world.get(coordinate) else {
        return Vec::new();
    };
    let size = grid.chunk_dims().to_array().map(|value| value as usize);
    let origin = grid.chunk_origin_voxel(coordinate);
    // Materials of the chunk and a one-voxel halo; `None` is empty. Every u16
    // is a material slot, so none can stand for empty.
    let halo = size.map(|value| value + 2);
    let mut materials: Vec<Option<u16>> = vec![None; halo[0] * halo[1] * halo[2]];
    let index = |x: usize, y: usize, z: usize| (z * halo[1] + y) * halo[0] + x;
    for dz in -1..=1_i64 {
        for dy in -1..=1_i64 {
            for dx in -1..=1_i64 {
                let neighbour =
                    ChunkCoord::new(coordinate.x + dx, coordinate.y + dy, coordinate.z + dz);
                let Some(source) = world.get(neighbour) else {
                    continue;
                };
                // The neighbour's voxels within one voxel of this chunk.
                let range = |offset: i64, extent: usize| match offset {
                    -1 => (extent as u32 - 1)..extent as u32,
                    0 => 0..extent as u32,
                    _ => 0..1,
                };
                let at = |offset: i64, local: u32, extent: usize| {
                    (offset * extent as i64 + i64::from(local) + 1) as usize
                };
                for lz in range(dz, size[2]) {
                    for ly in range(dy, size[1]) {
                        for lx in range(dx, size[0]) {
                            let local = LocalVoxelCoord::new(lx, ly, lz);
                            if let Some(material) =
                                source.get(local).and_then(|value| value.material())
                            {
                                materials[index(
                                    at(dx, lx, size[0]),
                                    at(dy, ly, size[1]),
                                    at(dz, lz, size[2]),
                                )] = Some(material.raw());
                            }
                        }
                    }
                }
            }
        }
    }
    let mut cubes = Vec::new();
    for (local, value) in chunk.iter() {
        let Some(material) = value.material() else {
            continue;
        };
        let slot = material.raw();
        if noncollidable.contains(&slot) {
            continue;
        }
        let voxel = VoxelCoord::new(
            origin.x + i64::from(local.x),
            origin.y + i64::from(local.y),
            origin.z + i64::from(local.z),
        );
        if !options.surface(slot).mode.is_reconstructed() {
            cubes.push(voxel);
            continue;
        }
        let [x, y, z] = [local.x, local.y, local.z].map(|value| value as usize + 1);
        let mut interior = true;
        let mut beside_noncollidable = false;
        for dz in 0..3 {
            for dy in 0..3 {
                for dx in 0..3 {
                    let Some(neighbour) = materials[index(x + dx - 1, y + dy - 1, z + dz - 1)]
                    else {
                        interior = false;
                        continue;
                    };
                    // The surface also meets a different non-occluding material.
                    let see_through =
                        neighbour != slot && options.non_occluding.contains(&neighbour);
                    if see_through {
                        interior = false;
                    } else if noncollidable.contains(&neighbour)
                        && [dx, dy, dz].iter().filter(|offset| **offset != 1).count() == 1
                    {
                        beside_noncollidable = true;
                    }
                }
            }
        }
        if interior || beside_noncollidable {
            cubes.push(voxel);
        }
    }
    cubes
}

/// The voxels along each edge of the cubes a chunk's surface collider is
/// divided into: an edit rebuilds the triangles of the cubes it reaches. A
/// surface fills most cubes it passes through, so smaller ones save little
/// and cost every query more bounds to test.
const PART_VOXELS: u32 = 8;

/// Which part of its chunk's surface collider a voxel's triangles belong to.
fn part_of(local: [u32; 3], size: [u32; 3]) -> u32 {
    let [x, y, z] = local.map(|at| at / PART_VOXELS);
    let [width, height, _] = size.map(|extent| extent.div_ceil(PART_VOXELS));
    (z * height + y) * width + x
}

/// The parts of `coordinate`'s surface collider whose triangles an edit may
/// have moved.
pub(crate) fn moved_parts(
    world: &VoxelWorld,
    coordinate: ChunkCoord,
    reach: &ChunkReach,
) -> Vec<u32> {
    let grid = world.grid();
    let size = grid.chunk_dims().to_array();
    let origin = grid.chunk_origin_voxel(coordinate).to_array();
    let mut parts: Vec<u32> = Vec::new();
    for voxel in reach.moved() {
        let part = part_of(
            std::array::from_fn(|axis| (voxel[axis] - origin[axis]) as u32),
            size,
        );
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    parts
}

/// The reconstructed triangles one chunk draws, owned by their voxels,
/// without noncollidable materials: every part's, or those of the parts in
/// `only`.
pub(crate) fn collider_surface(
    world: &VoxelWorld,
    noncollidable: &BTreeSet<u16>,
    coordinate: ChunkCoord,
    mesh: &VoxelMeshChunk,
    only: Option<&[u32]>,
) -> Vec<(u32, ChunkSurfaceCollider)> {
    let grid = world.grid();
    let size = grid.chunk_dims().to_array();
    let origin = grid.chunk_origin_voxel(coordinate);
    let base = grid.voxel_min_world(origin);
    let count = size
        .iter()
        .map(|extent| extent.div_ceil(PART_VOXELS) as usize)
        .product();
    let wanted: Vec<bool> = match only {
        Some(only) => {
            let mut wanted = vec![false; count];
            for part in only {
                wanted[*part as usize] = true;
            }
            wanted
        }
        None => vec![true; count],
    };
    let mut parts: Vec<ChunkSurfaceCollider> = Vec::new();
    parts.resize_with(count, ChunkSurfaceCollider::default);
    // The part each vertex was last put in and its place there: a part's
    // triangles share their vertices, but for the odd one two parts use
    // in turn.
    let mut placed = vec![(u32::MAX, 0_u32); mesh.positions.len() / 3];
    for group in mesh.groups.iter().filter(|group| {
        group.surface_mode.is_reconstructed() && !noncollidable.contains(&group.material_slot)
    }) {
        for triangle in (group.start / 3) as usize..((group.start + group.count) / 3) as usize {
            let owner = mesh.triangle_owners[triangle];
            let local = [
                owner % size[0],
                owner / size[0] % size[1],
                owner / (size[0] * size[1]),
            ];
            let part = part_of(local, size);
            if !wanted[part as usize] {
                continue;
            }
            let surface = &mut parts[part as usize];
            surface.triangles.push(std::array::from_fn(|corner| {
                let vertex = mesh.indices[triangle * 3 + corner] as usize;
                if placed[vertex].0 != part {
                    placed[vertex] = (part, surface.positions.len() as u32);
                    let at = vertex * 3;
                    surface.positions.push([
                        base.x + f64::from(mesh.positions[at]),
                        base.y + f64::from(mesh.positions[at + 1]),
                        base.z + f64::from(mesh.positions[at + 2]),
                    ]);
                }
                placed[vertex].1
            }));
            let owner = VoxelCoord::new(
                origin.x + i64::from(local[0]),
                origin.y + i64::from(local[1]),
                origin.z + i64::from(local[2]),
            );
            let span = mesh
                .triangle_owner_spans
                .get(triangle)
                .map_or([0; 3], |span| span.map(|cells| i64::from(cells) - 1));
            surface.owners.push(VoxelBox {
                min: owner,
                max: VoxelCoord::new(owner.x + span[0], owner.y + span[1], owner.z + span[2]),
            });
        }
    }
    (0..count as u32)
        .zip(parts)
        .filter(|(_, surface)| !surface.triangles.is_empty())
        .collect()
}

/// Identity of a noncollidable material set, mixed into a surface collider's
/// key so a participation change replaces the retained triangles even when
/// the drawn mesh is unchanged. The empty set is 0, leaving the key the mesh's.
pub(crate) fn noncollidable_key(materials: &BTreeSet<u16>) -> u64 {
    materials.iter().fold(0, |key, material| {
        (key ^ u64::from(*material).wrapping_add(1)).wrapping_mul(0x100000001b3)
    })
}
