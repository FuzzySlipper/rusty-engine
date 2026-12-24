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

use core_space::{ChunkCoord, VoxelCoord};
use core_voxel::VoxelValue;
use svc_collision::{ChunkSurfaceCollider, VoxelBox};
use svc_mesh::{ChunkReach, SurfaceMeshOptions};
use svc_spatial::VoxelWorld;
use svc_volume::CellRow;

use crate::{build_mesh_chunk, CollisionSceneError, VoxelMeshChunk};

/// Below this many chunks per thread, a rebuild stays on the calling thread.
/// The mesh and collider of a chunk of cubes together take a few hundred
/// microseconds, so two of them outweigh starting a thread.
pub(crate) const CHUNKS_PER_THREAD: usize = 2;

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
    in_parallel_by(CHUNKS_PER_THREAD, coordinates, build)
}

/// [`in_parallel`] with a thread for as few as `per_thread`, the
/// calling thread one of them.
pub(crate) fn in_parallel_by<I: Copy + Sync, T: Send>(
    per_thread: usize,
    items: &[I],
    build: impl Fn(I) -> T + Sync,
) -> Vec<T> {
    let build_slice = |slice: &[I]| slice.iter().map(|item| build(*item)).collect::<Vec<_>>();
    let threads = std::thread::available_parallelism()
        .map_or(1, |threads| threads.get())
        .min(items.len() / per_thread);
    if threads <= 1 {
        return build_slice(items);
    }
    let (first, rest) = items.split_at(items.len().div_ceil(threads));
    std::thread::scope(|scope| {
        let handles: Vec<_> = rest
            .chunks(first.len())
            .map(|slice| scope.spawn(|| build_slice(slice)))
            .collect();
        let mut built = build_slice(first);
        for handle in handles {
            built.extend(handle.join().expect("meshing does not panic"));
        }
        built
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
    let halo = size.map(|value| value + 2);
    let mut solid = vec![0_u8; halo[0] * halo[1] * halo[2]];
    let mut last = VoxelValue::EMPTY;
    let mut special = false;
    halo_rows(world, coordinate, |mut first, row| {
        for (value, length) in row.runs() {
            solid[first..][..length].fill(u8::from(!value.is_empty()));
            first += length;
            if value != last {
                last = value;
                special |= value.material().is_some_and(|material| {
                    options.non_occluding.contains(&material.raw())
                        || noncollidable.contains(&material.raw())
                });
            }
        }
    });
    // Neither kind of material whose neighbours need more than being solid.
    if !special {
        erode(&mut solid, halo);
    }
    let materials = if special {
        let mut materials = vec![None; solid.len()];
        halo_rows(world, coordinate, |mut first, row| {
            for (value, length) in row.runs() {
                let material = value.material().map(|material| material.raw());
                materials[first..][..length].fill(material);
                first += length;
            }
        });
        materials
    } else {
        Vec::new()
    };
    let index = |x: usize, y: usize, z: usize| (z * halo[1] + y) * halo[0] + x;
    let mut cubes = Vec::with_capacity(size[0] * size[1] * size[2]);
    let mut last = None;
    for z in 0..size[2] {
        for y in 0..size[1] {
            let row = chunk.row(y as u32, z as u32);
            let first = index(1, y + 1, z + 1);
            for (x, value) in row.iter().enumerate() {
                let Some(material) = value.material() else {
                    continue;
                };
                let slot = material.raw();
                let (_, collides, reconstructed) = match last {
                    Some(last @ (at, _, _)) if at == slot => last,
                    _ => *last.insert((
                        slot,
                        !noncollidable.contains(&slot),
                        options.surface(slot).mode.is_reconstructed(),
                    )),
                };
                let cuboid = !reconstructed
                    || if special {
                        inside(&materials, first + x, halo, slot, noncollidable, options)
                    } else {
                        solid[first + x] != 0
                    };
                if collides && cuboid {
                    cubes.push(VoxelCoord::new(
                        origin.x + x as i64,
                        origin.y + y as i64,
                        origin.z + z as i64,
                    ));
                }
            }
        }
    }
    cubes
}

/// Every row of the voxels of a chunk and one voxel around it, with where
/// the row starts in a box of them (x-fastest).
fn halo_rows(world: &VoxelWorld, coordinate: ChunkCoord, mut row: impl FnMut(usize, CellRow<'_>)) {
    let size = world.grid().chunk_dims().to_array();
    let halo = size.map(|extent| extent as usize + 2);
    // Each neighbour's voxels within one of this chunk, and where they start
    // in the box.
    let span = |offset: i64, extent: u32| match offset {
        -1 => (extent - 1..extent, 0),
        0 => (0..extent, 1),
        _ => (0..1, extent as usize + 1),
    };
    let columns = |xs: std::ops::Range<u32>| xs.start as usize..xs.end as usize;
    for dz in -1..=1_i64 {
        for dy in -1..=1_i64 {
            for dx in -1..=1_i64 {
                let neighbour =
                    ChunkCoord::new(coordinate.x + dx, coordinate.y + dy, coordinate.z + dz);
                let Some(source) = world.get(neighbour) else {
                    continue;
                };
                let (xs, first_x) = span(dx, size[0]);
                let (ys, first_y) = span(dy, size[1]);
                let (zs, first_z) = span(dz, size[2]);
                for (z, at_z) in zs.zip(first_z..) {
                    for (y, at_y) in ys.clone().zip(first_y..) {
                        row(
                            (at_z * halo[1] + at_y) * halo[0] + first_x,
                            source.row(y, z).columns(columns(xs.clone())),
                        );
                    }
                }
            }
        }
    }
}

/// Leave set the voxels of a box of `size` set with the 26 around them, one
/// axis at a time. The box's outermost voxels are left meaningless.
fn erode(solid: &mut [u8], size: [usize; 3]) {
    for stride in [1, size[0], size[0] * size[1]] {
        let end = solid.len() - 2 * stride;
        // A result stands one stride back until its pass is done, where
        // none after it reads it.
        for at in 0..end {
            solid[at] &= solid[at + stride] & solid[at + 2 * stride];
        }
        solid.copy_within(0..end, stride);
    }
}

/// Whether the reconstructed voxel of `slot` at `at` of a box of `size`
/// keeps its cuboid where see-through or noncollidable materials are about.
fn inside(
    materials: &[Option<u16>],
    at: usize,
    size: [usize; 3],
    slot: u16,
    noncollidable: &BTreeSet<u16>,
    options: &SurfaceMeshOptions,
) -> bool {
    let corner = at - 1 - size[0] - size[0] * size[1];
    let mut interior = true;
    for dz in 0..3 {
        for dy in 0..3 {
            for dx in 0..3 {
                let Some(neighbour) = materials[corner + (dz * size[1] + dy) * size[0] + dx] else {
                    interior = false;
                    continue;
                };
                // The surface also meets a different non-occluding material.
                if neighbour != slot && options.non_occluding.contains(&neighbour) {
                    interior = false;
                } else if noncollidable.contains(&neighbour)
                    && [dx, dy, dz].iter().filter(|offset| **offset != 1).count() == 1
                {
                    return true;
                }
            }
        }
    }
    interior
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
    let surface = mesh.reconstructed();
    let mut placed = vec![(u32::MAX, 0_u32); surface.positions.len() / 3];
    for group in mesh.groups.iter().filter(|group| {
        group.surface_mode.is_reconstructed() && !noncollidable.contains(&group.material_slot)
    }) {
        for triangle in (group.start / 3) as usize..((group.start + group.count) / 3) as usize {
            let owner = surface.triangle_owners[triangle];
            let local = [
                owner % size[0],
                owner / size[0] % size[1],
                owner / (size[0] * size[1]),
            ];
            let part = part_of(local, size);
            if !wanted[part as usize] {
                continue;
            }
            let collider = &mut parts[part as usize];
            collider.triangles.push(std::array::from_fn(|corner| {
                let vertex = surface.indices[triangle * 3 + corner] as usize;
                if placed[vertex].0 != part {
                    placed[vertex] = (part, collider.positions.len() as u32);
                    let at = vertex * 3;
                    collider.positions.push([
                        base.x + f64::from(surface.positions[at]),
                        base.y + f64::from(surface.positions[at + 1]),
                        base.z + f64::from(surface.positions[at + 2]),
                    ]);
                }
                placed[vertex].1
            }));
            let owner = VoxelCoord::new(
                origin.x + i64::from(local[0]),
                origin.y + i64::from(local[1]),
                origin.z + i64::from(local[2]),
            );
            let span = surface
                .triangle_owner_spans
                .get(triangle)
                .map_or([0; 3], |span| span.map(|cells| i64::from(cells) - 1));
            collider.owners.push(VoxelBox {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erosion_leaves_the_voxels_with_no_empty_neighbour() {
        let size = [9, 7, 8];
        let index = |x: usize, y: usize, z: usize| (z * size[1] + y) * size[0] + x;
        let mut state = 12177_u64;
        let before: Vec<u8> = (0..size.iter().product())
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                u8::from(state >> 40 & 31 != 0)
            })
            .collect();
        let mut eroded = before.clone();
        erode(&mut eroded, size);
        let mut counts = [0, 0];
        for z in 1..size[2] - 1 {
            for y in 1..size[1] - 1 {
                for x in 1..size[0] - 1 {
                    let all = (0..27).all(|at| {
                        before[index(x + at % 3 - 1, y + at / 3 % 3 - 1, z + at / 9 - 1)] != 0
                    });
                    assert_eq!(eroded[index(x, y, z)] != 0, all, "{x} {y} {z}");
                    counts[usize::from(all)] += 1;
                }
            }
        }
        assert!(counts[0] > 0 && counts[1] > 0, "{counts:?}");
    }
}
