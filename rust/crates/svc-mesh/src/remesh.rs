//! Meshing the part of a chunk an edit reached, and splicing it into the
//! chunk's last mesh.
//!
//! The surface of the reached voxels is reconstructed from the samples around
//! them exactly as the whole chunk's would be, and takes the place of their
//! old triangles in the order meshing the whole chunk emits them. The result
//! is the mesh [`mesh_chunk_in_world_with_options`] makes of the same voxels,
//! stream for stream and bit for bit: it does not depend on how the chunk
//! came to hold them.
//!
//! [`mesh_chunk_in_world_with_options`]: crate::mesh_chunk_in_world_with_options

use std::collections::BTreeMap;

use core_space::{ChunkCoord, Direction6, VoxelGridSpec};
use core_voxel::VoxelValue;
use svc_spatial::VoxelWorld;

use crate::terrain_layers::{self, CHUNK_TERRAIN_LAYERS};
use crate::{
    mesh_cubes_of_chunk, occlusion_field, reconstructed_box, ChunkReach, CubeFaces, MeshBounds,
    MeshError, MeshGroup, MeshPayload, MeshStats, Neighbourhood, OwnedBox, SurfaceMeshOptions,
    SurfaceMode, TriangleSource,
};

/// A chunk's reconstructed surface as it stood before an edit, from the voxels
/// before it: its mesh, or [`MeshedChunk::smooth`](crate::MeshedChunk::smooth)
/// where that is apart. One that had none is empty.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChunkMesh<'a> {
    pub positions: &'a [f32],
    pub normals: &'a [f32],
    pub tile_coordinates: &'a [f32],
    pub layer_weights: &'a [u8],
    pub layer_palette: &'a [u8],
    pub occlusion: &'a [f32],
    pub indices: &'a [u32],
    pub groups: &'a [MeshGroup],
    /// The storage index (x-fastest) of each triangle's owner in the chunk.
    pub triangle_owners: &'a [u32],
    pub triangle_sources: &'a [TriangleSource],
    pub multi_loop_cells: &'a [[i64; 3]],
}

/// What [`remesh_chunk_in_world`] made of a chunk.
/// Without a distance field: that depends on other voxels than the surface, so
/// its owner keeps or rebuilds it.
#[derive(Debug)]
pub struct Remesh {
    /// The chunk's cubes, in a scene that keeps them apart
    /// ([`SurfaceMeshOptions::cubes_apart`]): all of them, as that costs little.
    pub cubes: Option<Box<CubeFaces>>,
    /// Its reconstructed surface, which may have come to be empty. `None` when
    /// the edit changed none of its triangles.
    pub surface: Option<Box<MeshPayload>>,
}

/// The mesh of `coord` after an edit that reached `reach` of it, from its
/// mesh before. `None` when the chunk is to be meshed whole: the edit reached
/// from one end of it to the other along every axis, an exact block's
/// faces merge across the chunk ([`crate::VertexPlacement::Blocky`] without
/// roughness), a terrain layer came or went, the chunk has cubes that carry
/// terrain layers, a chunk of cubes
/// kept apart is reached by no reconstructed surface, or the mesh is past a
/// limit.
pub fn remesh_chunk_in_world(
    world: &VoxelWorld,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
    before: &ChunkMesh<'_>,
    reach: &ChunkReach,
) -> Option<Result<Remesh, MeshError>> {
    let chunk = world.get(coord)?;
    // Nothing would be kept, and finding that out costs more than meshing.
    if reach.box_voxels() == world.grid().chunk_dims().volume() as usize {
        return None;
    }
    let exact_blocks = |groups: &[MeshGroup]| {
        groups
            .iter()
            .any(|group| options.surface(group.material_slot).draws_exact_blocks())
    };
    if options.all_greedy() || exact_blocks(before.groups) {
        return None;
    }
    let spec = world.grid();
    if options.uses_mode(SurfaceMode::GreedyCubes) && !options.cubes_apart() {
        let has = |value: VoxelValue| {
            value
                .material()
                .is_some_and(|slot| options.is_cube(slot.raw()))
        };
        if (before.groups.iter()).any(|group| options.is_cube(group.material_slot))
            || chunk.iter().any(|(_, value)| has(value))
        {
            return None;
        }
    }
    let around = Neighbourhood::around(world, &spec, coord);
    // Cubes alone are quickly meshed.
    let apart = options.cubes_apart();
    if apart && before.indices.is_empty() && !around.smooth_reaches(1, options) {
        return None;
    }
    let patch = match patch(world, &spec, coord, options, reach) {
        Ok(patch) => patch,
        Err(error) => return Some(Err(error)),
    };
    if exact_blocks(&patch.groups) {
        return None;
    }
    let surface = splice(&spec, coord, options, before, patch, reach)?.map(Box::new);
    let cubes = apart.then(|| mesh_cubes_of_chunk(world, &spec, coord, chunk, &around, options));
    Some(cubes.transpose().map(|cubes| Remesh {
        cubes: cubes.map(Box::new),
        surface,
    }))
}

/// The reconstructed surface of the voxels `reach` reaches, as the whole
/// chunk's is made, its terrain layer weights still wide.
fn patch(
    world: &VoxelWorld,
    spec: &VoxelGridSpec,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
    reach: &ChunkReach,
) -> Result<MeshPayload, MeshError> {
    let (min, size) = (reach.min, reach.dims.map(|extent| extent as i64));
    let occlusion = occlusion_field(world, spec, options, min, size);
    let owned = OwnedBox {
        coord,
        min,
        size,
        cut_from: [0; 3],
        reach: Some(reach),
    };
    reconstructed_box(world, options, owned, occlusion.as_ref())
}

/// The old triangles of a voxel the edit reached go.
const GONE: u8 = 1;
/// A triangle of this voxel may share a vertex with a new one.
const BESIDE: u8 = 2;

/// `patch` in place of the triangles of `before` that `reach` reaches; no mesh
/// when neither holds any. `None` when only the whole chunk
/// tells which layers it weighs, or the mesh is past a limit.
fn splice(
    spec: &VoxelGridSpec,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
    before: &ChunkMesh<'_>,
    patch: MeshPayload,
    reach: &ChunkReach,
) -> Option<Option<MeshPayload>> {
    let origin = spec.chunk_origin_voxel(coord).to_array();
    let size = spec.chunk_dims().to_array().map(|extent| extent as usize);
    let storage = |voxel: [i64; 3]| {
        let [x, y, z] = std::array::from_fn(|axis| (voxel[axis] - origin[axis]) as usize);
        (z * size[1] + y) * size[0] + x
    };
    let owner_at = |storage: u32| {
        let storage = storage as usize;
        [
            origin[0] + (storage % size[0]) as i64,
            origin[1] + (storage / size[0] % size[1]) as i64,
            origin[2] + (storage / (size[0] * size[1])) as i64,
        ]
    };
    let mut marks = vec![0_u8; size[0] * size[1] * size[2]];
    let near: [std::ops::Range<i64>; 3] = std::array::from_fn(|axis| {
        let end = reach.min[axis] + reach.dims[axis] as i64;
        (reach.min[axis] - 1).max(origin[axis])..(end + 1).min(origin[axis] + size[axis] as i64)
    });
    for z in near[2].clone() {
        for y in near[1].clone() {
            let row = storage([near[0].start, y, z]);
            marks[row..row + (near[0].end - near[0].start) as usize].fill(BESIDE);
        }
    }
    for voxel in reach.reached() {
        marks[storage(voxel)] = GONE;
    }
    let gone = |triangle: usize| marks[before.triangle_owners[triangle] as usize] == GONE;

    // The reconstructed lanes of either mesh, in the order a chunk has them.
    let mut lanes = BTreeMap::<(u16, Option<Direction6>), [Option<&MeshGroup>; 2]>::new();
    for (side, groups) in [before.groups, &patch.groups].into_iter().enumerate() {
        for group in groups {
            lanes
                .entry((group.material_slot, group.direction))
                .or_default()[side] = Some(group);
        }
    }
    let triangles = |group: Option<&MeshGroup>| {
        group.map_or(0..0, |group| {
            (group.start / 3) as usize..((group.start + group.count) / 3) as usize
        })
    };
    let mut multi_loop_cells: Vec<_> = before
        .multi_loop_cells
        .iter()
        .filter(|cell| !reach.changes_cell(**cell))
        .chain(
            patch
                .multi_loop_cells
                .iter()
                .filter(|cell| reach.changes_cell(**cell)),
        )
        .copied()
        .collect();
    multi_loop_cells.sort_unstable();
    // A pinched cell on the chunk's side may have all its triangles in the
    // next chunk.
    if multi_loop_cells == before.multi_loop_cells
        && patch.indices.is_empty()
        && !lanes.values().any(|[old, _]| triangles(*old).any(gone))
    {
        return Some(None);
    }

    // The new vertices by the cell each lies in, as lists through `next`: an
    // old triangle that stays shares those of its cells.
    let cells = size.map(|extent| extent + 1);
    let cell_at = |cell: [i64; 3]| {
        let [x, y, z] = std::array::from_fn(|axis| (cell[axis] - origin[axis] + 1) as usize);
        (z * cells[1] + y) * cells[0] + x
    };
    let new_vertices = patch.positions.len() / 3;
    let mut in_cell = vec![0_u32; cells[0] * cells[1] * cells[2]];
    let mut next = vec![u32::MAX; new_vertices];
    // The lane each belongs to.
    let mut lane_of = vec![0_u32; new_vertices];
    for (lane, [_, new]) in lanes.values().enumerate() {
        if !new.is_some_and(|group| group.surface_mode == SurfaceMode::DualContouring) {
            continue;
        }
        for triangle in triangles(*new) {
            let corners = patch.triangle_sources[triangle].cells(patch.triangle_owners[triangle]);
            for (corner, cell) in corners.into_iter().enumerate() {
                let vertex = patch.indices[triangle * 3 + corner];
                if next[vertex as usize] == u32::MAX {
                    let first = &mut in_cell[cell_at(cell)];
                    next[vertex as usize] = std::mem::replace(first, vertex + 1);
                    lane_of[vertex as usize] = lane as u32;
                }
            }
        }
    }

    // Vertices of both meshes under one number: the old ones, then the new.
    let old_vertices = before.positions.len() / 3;
    let mut same_as: Vec<u32> = (0..new_vertices as u32)
        .map(|vertex| old_vertices as u32 + vertex)
        .collect();
    let normal_bits = |normals: &[f32], vertex: u32| {
        let at = vertex as usize * 3;
        [normals[at], normals[at + 1], normals[at + 2]].map(f32::to_bits)
    };
    for (lane, [old, new]) in lanes.values().enumerate() {
        if new.is_none()
            || !old.is_some_and(|group| group.surface_mode == SurfaceMode::DualContouring)
        {
            continue;
        }
        for triangle in triangles(*old) {
            let owner = before.triangle_owners[triangle];
            if marks[owner as usize] != BESIDE {
                continue;
            }
            let corners = before.triangle_sources[triangle].cells(owner_at(owner));
            for (corner, cell) in corners.into_iter().enumerate() {
                let mut candidate = in_cell[cell_at(cell)];
                while candidate != 0 {
                    let new = candidate - 1;
                    let old = before.indices[triangle * 3 + corner];
                    if lane_of[new as usize] == lane as u32
                        && normal_bits(&patch.normals, new) == normal_bits(before.normals, old)
                    {
                        same_as[new as usize] = old;
                    }
                    candidate = next[new as usize];
                }
            }
        }
    }

    // Every triangle in order, its vertices numbered as they first appear.
    let count = before.triangle_owners.len() + patch.triangle_owners.len();
    let mut mesh = MeshPayload {
        surface_mode: options.mode,
        positions: Vec::new(),
        normals: Vec::new(),
        tile_coordinates: Vec::new(),
        layer_weights: Vec::new(),
        layer_palette: Vec::new(),
        wide_weights: Vec::new(),
        occlusion: Vec::new(),
        indices: Vec::with_capacity(count * 3),
        groups: Vec::with_capacity(lanes.len()),
        triangle_owners: Vec::with_capacity(count),
        triangle_owner_spans: Vec::new(),
        triangle_sources: Vec::with_capacity(count),
        multi_loop_cells: Vec::new(),
        bounds: MeshBounds {
            min: [0.0; 3],
            max: [0.0; 3],
        },
        stats: MeshStats::default(),
        distance_field: None,
    };
    let mut place = vec![u32::MAX; old_vertices + new_vertices];
    let mut order: Vec<u32> = Vec::with_capacity(old_vertices + new_vertices);
    let mut mode = None;
    for ((material_slot, direction), [old, new]) in &lanes {
        let surface_mode = old.or(*new).expect("a lane has a side").surface_mode;
        let contoured = surface_mode == SurfaceMode::DualContouring;
        let start = mesh.indices.len() as u32;
        let mut emit = |corners: [u32; 3], owner, source| {
            for vertex in corners {
                let place = &mut place[vertex as usize];
                if *place == u32::MAX {
                    *place = order.len() as u32;
                    order.push(vertex);
                }
                mesh.indices.push(*place);
            }
            mesh.triangle_owners.push(owner);
            mesh.triangle_sources.push(source);
        };
        let mut arriving = triangles(*new)
            .map(|triangle| {
                let corners = std::array::from_fn(|corner| {
                    same_as[patch.indices[triangle * 3 + corner] as usize]
                });
                (
                    corners,
                    patch.triangle_owners[triangle],
                    patch.triangle_sources[triangle],
                )
            })
            .peekable();
        for triangle in triangles(*old).filter(|triangle| !gone(*triangle)) {
            let (owner, source) = (
                owner_at(before.triangle_owners[triangle]),
                before.triangle_sources[triangle],
            );
            if arriving.peek().is_some() {
                let order = source.order(contoured, owner, origin);
                while let Some((corners, owner, source)) = arriving
                    .next_if(|(_, owner, source)| source.order(contoured, *owner, origin) < order)
                {
                    emit(corners, owner, source);
                }
            }
            let corners = std::array::from_fn(|corner| before.indices[triangle * 3 + corner]);
            emit(corners, owner, source);
        }
        for (corners, owner, source) in arriving {
            emit(corners, owner, source);
        }
        let count = mesh.indices.len() as u32 - start;
        if count > 0 {
            mode.get_or_insert(surface_mode);
            mesh.groups.push(MeshGroup {
                state: 0,
                material_slot: *material_slot,
                direction: *direction,
                surface_mode,
                start,
                count,
            });
        }
    }
    let limits = options.limits;
    if order.len() as u64 > u64::from(limits.max_vertices)
        || mesh.indices.len() as u64 > u64::from(limits.max_indices)
        || mesh.groups.len() as u64 > u64::from(limits.max_material_partitions)
    {
        return None;
    }

    fn gather<T: Copy>(order: &[u32], old: &[T], new: &[T], width: usize) -> Vec<T> {
        let mut gathered = Vec::with_capacity(order.len() * width);
        for vertex in order {
            let at = *vertex as usize * width;
            gathered.extend_from_slice(match at.checked_sub(old.len()) {
                None => &old[at..at + width],
                Some(at) => &new[at..at + width],
            });
        }
        gathered
    }
    mesh.positions = gather(&order, before.positions, &patch.positions, 3);
    mesh.normals = gather(&order, before.normals, &patch.normals, 3);
    mesh.tile_coordinates = gather(&order, before.tile_coordinates, &patch.tile_coordinates, 2);
    if options.vertex_occlusion > 0.0 {
        mesh.occlusion = gather(&order, before.occlusion, &patch.occlusion, 1);
    }
    if let Some(layers) = &options.terrain_layers {
        let palette = before.layer_palette;
        // The palette is the layers the chunk's vertices weigh, the most
        // weighed past a mesh's most. It stands when the new vertices weigh
        // no other layer and a vertex still weighs each of its own.
        let width = layers.width();
        if palette.len() == CHUNK_TERRAIN_LAYERS && width > CHUNK_TERRAIN_LAYERS {
            return None;
        }
        let mut weighed = [false; terrain_layers::MAX_TERRAIN_LAYERS];
        for vertex in patch.wide_weights.chunks_exact(width) {
            for (weighed, weight) in weighed.iter_mut().zip(vertex) {
                *weighed |= *weight > 0.0;
            }
        }
        if (0..width).any(|layer| weighed[layer] && !palette.contains(&(layer as u8))) {
            return None;
        }
        let narrowed = terrain_layers::narrow_to(palette, width, &patch.wide_weights);
        mesh.layer_weights = gather(
            &order,
            before.layer_weights,
            &narrowed,
            CHUNK_TERRAIN_LAYERS,
        );
        let mut kept = [false; CHUNK_TERRAIN_LAYERS];
        for vertex in mesh.layer_weights.as_chunks::<CHUNK_TERRAIN_LAYERS>().0 {
            for (kept, weight) in kept.iter_mut().zip(vertex) {
                *kept |= *weight > 0;
            }
        }
        if !kept[..palette.len()].iter().all(|kept| *kept) {
            return None;
        }
        mesh.layer_palette = palette.to_vec();
    }
    if !order.is_empty() {
        mesh.bounds = MeshBounds {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        };
        for point in mesh.positions.as_chunks::<3>().0 {
            for axis in 0..3 {
                mesh.bounds.min[axis] = mesh.bounds.min[axis].min(point[axis]);
                mesh.bounds.max[axis] = mesh.bounds.max[axis].max(point[axis]);
            }
        }
    }
    mesh.multi_loop_cells = multi_loop_cells;
    let mode = mode.unwrap_or(options.mode);
    let triangles = mesh.triangle_owners.len() as u32;
    mesh.surface_mode = mode;
    mesh.stats = MeshStats {
        surface_mode: mode,
        vertices: order.len() as u32,
        indices: triangles * 3,
        triangles,
        quads: if mode == SurfaceMode::DualContouring {
            triangles / 2
        } else {
            0
        },
        faces_emitted: triangles,
        multi_loop_cells: mesh.multi_loop_cells.len() as u32,
        // What this meshing sampled and solved, not the chunk.
        ..patch.stats
    };
    Some(Some(mesh))
}
