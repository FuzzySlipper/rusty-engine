//! How sound meets a collision scene: the solid a straight line crosses
//! and how enclosed a point is. The open-air path round solid is the air
//! graph's ([`crate::AirGraph`]).
//!
//! These are geometric readings of the scene's collidable voxels and static
//! meshes, and of the boxes a product made solid for sound; the audio model
//! that turns them into level, filtering and reverb
//! lives with the audio service. Entity boxes take no part.

use std::collections::BTreeSet;

use core_space::{ChunkCoord, WorldPos, WorldVec};
use core_voxel::VoxelValue;
use svc_collision::Ray;
use svc_volume::VoxelChunk;

use crate::{SoundSolids, TurnedBox, VoxelCollisionScene};

/// How far an enclosure ray looks.
pub const ENCLOSURE_METRES: f64 = 24.0;
/// How far past a segment's end a solid measurement reads surfaces to learn
/// whether the segment starts inside a mesh.
const MESH_BEYOND: f64 = 64.0;

/// How enclosed a point is: the share of its level and upward rays that meet
/// collision within [`ENCLOSURE_METRES`], and their mean free length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Enclosure {
    pub closed: f64,
    pub mean_free_metres: f64,
}

/// What a sound meets: a scene's collision, and the boxes a product
/// made solid for sound beside it.
#[derive(Clone, Copy)]
pub struct SoundWalls<'a> {
    pub scene: &'a VoxelCollisionScene,
    pub solids: &'a SoundSolids,
}

impl<'a> SoundWalls<'a> {
    /// A scene with no boxes beside it.
    pub fn of(scene: &'a VoxelCollisionScene) -> Self {
        Self {
            scene,
            solids: SoundSolids::NONE,
        }
    }

    /// Metres of solid between `from` and `to`: collidable voxels,
    /// static-mesh interiors and boxes, where they overlap counted once.
    pub fn solid_metres(&self, from: [f64; 3], to: [f64; 3]) -> f64 {
        let Some((direction, length)) = unit(sub(to, from)) else {
            return 0.0;
        };
        let mut spans = Vec::new();
        self.scene
            .voxel_spans(from, direction, length, false, &mut spans);
        self.scene.mesh_spans(from, direction, length, &mut spans);
        let solids = self.solids.iter();
        spans.extend(solids.filter_map(|solid| solid.span(from, direction, length)));
        union_length(&mut spans)
    }

    /// Whether the segment from `from` to `to` meets nothing solid.
    pub fn segment_clear(&self, from: [f64; 3], to: [f64; 3]) -> bool {
        let Some((direction, length)) = unit(sub(to, from)) else {
            return true;
        };
        if (self.solids.iter()).any(|solid| solid.span(from, direction, length).is_some()) {
            return false;
        }
        // Step microscopically inward from the segment's endpoints so an
        // endpoint resting directly on a solid voxel face heading into open
        // air is not falsely rejected by closed-cuboid `t = 0` / `t = length`
        // contacts, matching half-open voxel semantics while keeping the
        // chunk-grid DDA `raycast_world_any` fast path.
        let eps = (self.scene.voxel_size * 1.0e-5).min(length * 0.25);
        let start = [
            from[0] + direction[0] * eps,
            from[1] + direction[1] * eps,
            from[2] + direction[2] * eps,
        ];
        let inner_length = length - 2.0 * eps;
        if !self.scene.raycast_world_any(start, direction, inner_length) {
            return true;
        }
        // If a parallel ray lies right on a voxel grid plane, closed cuboids
        // may graze the adjacent face; confirm with half-open voxel spans.
        let grid = self.scene.voxel_world.grid();
        let origin = grid.origin_world().to_array();
        let size = self.scene.voxel_size;
        let grazing_plane = (0..3).any(|axis| {
            direction[axis] == 0.0 && {
                let rel = (from[axis] - origin[axis]) / size;
                (rel - rel.round()).abs() <= 1.0e-5
            }
        });
        if !grazing_plane {
            return false;
        }
        if self
            .scene
            .static_mesh_projection()
            .raycast(ray(from, direction), length)
            .is_some()
        {
            return false;
        }
        let mut spans = Vec::new();
        self.scene
            .voxel_spans(from, direction, length, true, &mut spans);
        spans.is_empty()
    }

    /// How enclosed `at` is, from thirteen rays: straight up, eight level
    /// bearings and four rising ones. Ground below does not count.
    pub fn enclosure(&self, at: [f64; 3]) -> Enclosure {
        const LEVEL: f64 = std::f64::consts::FRAC_1_SQRT_2;
        let mut directions = vec![[0.0, 1.0, 0.0]];
        for step in 0..8 {
            let angle = f64::from(step) * std::f64::consts::FRAC_PI_4;
            directions.push([angle.cos(), 0.0, angle.sin()]);
        }
        for step in 0..4 {
            let angle = (f64::from(step) + 0.5) * std::f64::consts::FRAC_PI_2;
            directions.push([angle.cos() * LEVEL, LEVEL, angle.sin() * LEVEL]);
        }
        let mut hits = 0_u32;
        let mut free = 0.0;
        for direction in &directions {
            let scene = self.scene.raycast_world(at, *direction, ENCLOSURE_METRES);
            let solids = (self.solids.iter())
                .filter_map(|solid| solid.span(at, *direction, ENCLOSURE_METRES))
                .map(|(enters, _)| enters);
            let met = solids.chain(scene.as_ref().map(hit_distance));
            match met.min_by(f64::total_cmp) {
                Some(distance) => {
                    hits += 1;
                    free += distance;
                }
                None => free += ENCLOSURE_METRES,
            }
        }
        let rays = directions.len() as f64;
        Enclosure {
            closed: f64::from(hits) / rays,
            mean_free_metres: free / rays,
        }
    }
}

impl VoxelCollisionScene {
    /// The stretches of solid along a unit `direction` from `from` for
    /// `length` metres, in the collision and in `solids`, as distances from
    /// `from`, nearest first and overlaps joined, added to `spans`.
    pub(crate) fn solid_spans(
        &self,
        solids: &[TurnedBox],
        from: [f64; 3],
        direction: [f64; 3],
        length: f64,
        spans: &mut Vec<(f64, f64)>,
    ) {
        let has_meshes = self.static_mesh_projection().instance_count() > 0;
        if solids.is_empty() && !has_meshes && spans.is_empty() {
            self.voxel_spans(from, direction, length, false, spans);
            return;
        }
        let mut raw = Vec::new();
        self.voxel_spans(from, direction, length, false, &mut raw);
        if has_meshes {
            self.mesh_spans(from, direction, length, &mut raw);
        }
        raw.extend((solids.iter()).filter_map(|solid| solid.span(from, direction, length)));
        raw.sort_by(|left, right| left.0.total_cmp(&right.0));
        for (start, end) in raw {
            match spans.last_mut() {
                Some(open) if start <= open.1 => open.1 = open.1.max(end),
                _ => spans.push((start, end)),
            }
        }
    }

    /// Whether any resident voxel chunk intersecting `[min, max]` may hold a
    /// collidable solid voxel.
    pub(crate) fn has_collidable_voxels_in_box(&self, min: [f64; 3], max: [f64; 3]) -> bool {
        if self.voxel_world.resident_len() == 0 {
            return false;
        }
        let grid = self.voxel_world.grid();
        let lo = grid.voxel_to_chunk(grid.world_to_voxel(WorldPos::new(min[0], min[1], min[2])));
        let hi = grid.voxel_to_chunk(grid.world_to_voxel(WorldPos::new(max[0], max[1], max[2])));
        let excluded = ExcludedMaterials::new(&self.noncollidable_materials);
        let box_chunks = (hi.x - lo.x + 1).max(0) as u128
            * (hi.y - lo.y + 1).max(0) as u128
            * (hi.z - lo.z + 1).max(0) as u128;
        if box_chunks <= self.voxel_world.resident_len() as u128 {
            for z in lo.z..=hi.z {
                for y in lo.y..=hi.y {
                    for x in lo.x..=hi.x {
                        let coord = ChunkCoord::new(x, y, z);
                        if let Some(chunk) = self.voxel_world.get(coord) {
                            if chunk.may_hold(|v| excluded.is_collidable(v)) {
                                return true;
                            }
                        }
                    }
                }
            }
            false
        } else {
            self.voxel_world.resident_chunks().any(|(coord, chunk)| {
                coord.x >= lo.x
                    && coord.x <= hi.x
                    && coord.y >= lo.y
                    && coord.y <= hi.y
                    && coord.z >= lo.z
                    && coord.z <= hi.z
                    && chunk.may_hold(|v| excluded.is_collidable(v))
            })
        }
    }

    fn classify_chunk<'a>(
        &'a self,
        coord: ChunkCoord,
        excluded: &ExcludedMaterials<'_>,
    ) -> ChunkKind<'a> {
        let Some(resident) = self.voxel_world.get(coord) else {
            return ChunkKind::Empty;
        };
        if !resident.may_hold(|value| excluded.is_collidable(value)) {
            return ChunkKind::Empty;
        }
        if !resident.may_hold(|value| !excluded.is_collidable(value)) {
            return ChunkKind::Full;
        }
        let has_excluded = !excluded.is_empty()
            && resident.may_hold(|value| {
                value
                    .material()
                    .is_some_and(|material| excluded.contains(material.raw()))
            });
        ChunkKind::Mixed {
            resident,
            has_excluded,
        }
    }

    /// Spans of collidable voxels along the ray, as distances from `from`,
    /// skipping empty/full chunks and stepping X-rows by bitmask/runs.
    /// `first` stops at the first solid voxel.
    fn voxel_spans(
        &self,
        from: [f64; 3],
        direction: [f64; 3],
        length: f64,
        first: bool,
        spans: &mut Vec<(f64, f64)>,
    ) {
        if self.voxel_world.resident_len() == 0 {
            return;
        }
        let excluded = ExcludedMaterials::new(&self.noncollidable_materials);
        let non_zero = usize::from(direction[0] != 0.0)
            + usize::from(direction[1] != 0.0)
            + usize::from(direction[2] != 0.0);
        if non_zero == 1 {
            let axis = if direction[0] != 0.0 {
                0
            } else if direction[1] != 0.0 {
                1
            } else {
                2
            };
            self.voxel_spans_axis_aligned(
                from,
                axis,
                direction[axis],
                length,
                first,
                &excluded,
                spans,
            );
            return;
        }
        self.voxel_spans_general(from, direction, length, first, &excluded, spans);
    }

    #[allow(clippy::too_many_arguments)]
    fn voxel_spans_axis_aligned(
        &self,
        from: [f64; 3],
        axis: usize,
        dir: f64,
        length: f64,
        first: bool,
        excluded: &ExcludedMaterials<'_>,
        spans: &mut Vec<(f64, f64)>,
    ) {
        let grid = self.voxel_world.grid();
        let size = self.voxel_size;
        let origin = grid.origin_world().to_array();
        let dims = grid.chunk_dims().to_array();
        let dim = dims[axis] as usize;
        let dim_i64 = i64::from(dims[axis]);

        let start = grid.world_to_voxel(WorldPos::new(from[0], from[1], from[2]));
        let (start_chunk, start_local) = grid.voxel_to_chunk_local(start);
        let mut chunk_arr = start_chunk.to_array();
        let fixed_local = start_local.to_array();
        let mut local_pos = fixed_local[axis] as usize;

        let step: i64 = if dir > 0.0 { 1 } else { -1 };
        let inv_dir = 1.0 / dir;
        let mut entered: Option<f64> = None;
        let mut at = 0.0_f64;

        loop {
            let coord = ChunkCoord::new(chunk_arr[0], chunk_arr[1], chunk_arr[2]);
            let chunk_origin_v = chunk_arr[axis] * dim_i64;
            let chunk_boundary_v = if dir > 0.0 {
                chunk_origin_v + dim_i64
            } else {
                chunk_origin_v
            };
            let chunk_exit_t =
                (origin[axis] + chunk_boundary_v as f64 * size - from[axis]) * inv_dir;

            match self.classify_chunk(coord, excluded) {
                ChunkKind::Empty => {
                    if let Some(start) = entered.take() {
                        spans.push((start, at));
                    }
                    if chunk_exit_t >= length {
                        break;
                    }
                    at = chunk_exit_t;
                    chunk_arr[axis] += step;
                    local_pos = if dir > 0.0 { 0 } else { dim - 1 };
                }
                ChunkKind::Full => {
                    if entered.is_none() {
                        entered = Some(at);
                        if first {
                            break;
                        }
                    }
                    if chunk_exit_t >= length {
                        break;
                    }
                    at = chunk_exit_t;
                    chunk_arr[axis] += step;
                    local_pos = if dir > 0.0 { 0 } else { dim - 1 };
                }
                ChunkKind::Mixed {
                    resident,
                    has_excluded,
                } => {
                    let boundary_t = |voxel_edge: i64| -> f64 {
                        (origin[axis] + voxel_edge as f64 * size - from[axis]) * inv_dir
                    };
                    if dir > 0.0 {
                        let local_end = if chunk_exit_t < length {
                            dim
                        } else {
                            let est = ((from[axis] + dir * length - origin[axis]) / size).ceil()
                                as i64
                                - chunk_origin_v;
                            let mut end = est.clamp(local_pos as i64 + 1, dim_i64) as usize;
                            while end > local_pos + 1
                                && boundary_t(chunk_origin_v + (end - 1) as i64) >= length
                            {
                                end -= 1;
                            }
                            while end < dim && boundary_t(chunk_origin_v + end as i64) < length {
                                end += 1;
                            }
                            end
                        };
                        let mut hit_first = false;
                        if axis == 0 {
                            let (ly, lz) = (fixed_local[1], fixed_local[2]);
                            if !has_excluded && dims[0] <= 64 {
                                let bits = resident.solid_rows().row(ly as usize, lz as usize);
                                let mut x = local_pos;
                                while x < local_end {
                                    let shifted = bits >> x;
                                    let is_solid = (shifted & 1) != 0;
                                    let run = if is_solid {
                                        shifted.trailing_ones() as usize
                                    } else {
                                        shifted.trailing_zeros() as usize
                                    }
                                    .min(local_end - x);
                                    if is_solid != entered.is_some() {
                                        let t = if x == local_pos {
                                            at
                                        } else {
                                            boundary_t(chunk_origin_v + x as i64)
                                        };
                                        if is_solid {
                                            entered = Some(t);
                                            if first {
                                                hit_first = true;
                                                break;
                                            }
                                        } else if let Some(start) = entered.take() {
                                            spans.push((start, t));
                                        }
                                    }
                                    x += run;
                                }
                            } else {
                                let mut x = local_pos;
                                for (value, run) in
                                    resident.row(ly, lz).columns(local_pos..local_end).runs()
                                {
                                    let is_solid = if has_excluded {
                                        excluded.is_collidable(value)
                                    } else {
                                        value.is_solid()
                                    };
                                    if is_solid != entered.is_some() {
                                        let t = if x == local_pos {
                                            at
                                        } else {
                                            boundary_t(chunk_origin_v + x as i64)
                                        };
                                        if is_solid {
                                            entered = Some(t);
                                            if first {
                                                hit_first = true;
                                                break;
                                            }
                                        } else if let Some(start) = entered.take() {
                                            spans.push((start, t));
                                        }
                                    }
                                    x += run;
                                }
                            }
                        } else {
                            let lx = fixed_local[0] as usize;
                            for p in local_pos..local_end {
                                let (ly, lz) = if axis == 1 {
                                    (p as u32, fixed_local[2])
                                } else {
                                    (fixed_local[1], p as u32)
                                };
                                let value = resident.row(ly, lz).at(lx);
                                let is_solid = if has_excluded {
                                    excluded.is_collidable(value)
                                } else {
                                    value.is_solid()
                                };
                                if is_solid != entered.is_some() {
                                    let t = if p == local_pos {
                                        at
                                    } else {
                                        boundary_t(chunk_origin_v + p as i64)
                                    };
                                    if is_solid {
                                        entered = Some(t);
                                        if first {
                                            hit_first = true;
                                            break;
                                        }
                                    } else if let Some(start) = entered.take() {
                                        spans.push((start, t));
                                    }
                                }
                            }
                        }
                        if hit_first || chunk_exit_t >= length {
                            break;
                        }
                        at = chunk_exit_t;
                        chunk_arr[axis] += 1;
                        local_pos = 0;
                    } else {
                        let local_first = if chunk_exit_t < length {
                            0
                        } else {
                            let est = ((from[axis] + dir * length - origin[axis]) / size).floor()
                                as i64
                                - chunk_origin_v;
                            let mut low = est.clamp(0, local_pos as i64) as usize;
                            while low < local_pos
                                && boundary_t(chunk_origin_v + low as i64 + 1) >= length
                            {
                                low += 1;
                            }
                            while low > 0 && boundary_t(chunk_origin_v + low as i64) < length {
                                low -= 1;
                            }
                            low
                        };
                        let mut hit_first = false;
                        if axis == 0 {
                            let (ly, lz) = (fixed_local[1], fixed_local[2]);
                            if !has_excluded && dims[0] <= 64 {
                                let bits = resident.solid_rows().row(ly as usize, lz as usize);
                                let mut x = local_pos as isize;
                                let stop = local_first as isize;
                                while x >= stop {
                                    let xu = x as usize;
                                    let shifted = bits << (63 - xu);
                                    let is_solid = (shifted >> 63) != 0;
                                    let run = if is_solid {
                                        shifted.leading_ones() as usize
                                    } else {
                                        shifted.leading_zeros() as usize
                                    }
                                    .min((x - stop + 1) as usize);
                                    if is_solid != entered.is_some() {
                                        let t = if xu == local_pos {
                                            at
                                        } else {
                                            boundary_t(chunk_origin_v + xu as i64 + 1)
                                        };
                                        if is_solid {
                                            entered = Some(t);
                                            if first {
                                                hit_first = true;
                                                break;
                                            }
                                        } else if let Some(start) = entered.take() {
                                            spans.push((start, t));
                                        }
                                    }
                                    x -= run as isize;
                                }
                            } else {
                                let row = resident.row(ly, lz);
                                for x in (local_first..=local_pos).rev() {
                                    let value = row.at(x);
                                    let is_solid = if has_excluded {
                                        excluded.is_collidable(value)
                                    } else {
                                        value.is_solid()
                                    };
                                    if is_solid != entered.is_some() {
                                        let t = if x == local_pos {
                                            at
                                        } else {
                                            boundary_t(chunk_origin_v + x as i64 + 1)
                                        };
                                        if is_solid {
                                            entered = Some(t);
                                            if first {
                                                hit_first = true;
                                                break;
                                            }
                                        } else if let Some(start) = entered.take() {
                                            spans.push((start, t));
                                        }
                                    }
                                }
                            }
                        } else {
                            let lx = fixed_local[0] as usize;
                            for p in (local_first..=local_pos).rev() {
                                let (ly, lz) = if axis == 1 {
                                    (p as u32, fixed_local[2])
                                } else {
                                    (fixed_local[1], p as u32)
                                };
                                let value = resident.row(ly, lz).at(lx);
                                let is_solid = if has_excluded {
                                    excluded.is_collidable(value)
                                } else {
                                    value.is_solid()
                                };
                                if is_solid != entered.is_some() {
                                    let t = if p == local_pos {
                                        at
                                    } else {
                                        boundary_t(chunk_origin_v + p as i64 + 1)
                                    };
                                    if is_solid {
                                        entered = Some(t);
                                        if first {
                                            hit_first = true;
                                            break;
                                        }
                                    } else if let Some(start) = entered.take() {
                                        spans.push((start, t));
                                    }
                                }
                            }
                        }
                        if hit_first || chunk_exit_t >= length {
                            break;
                        }
                        at = chunk_exit_t;
                        chunk_arr[axis] -= 1;
                        local_pos = dim - 1;
                    }
                }
            }
        }
        if let Some(start) = entered {
            spans.push((start, if first { start } else { length }));
        }
    }

    fn voxel_spans_general(
        &self,
        from: [f64; 3],
        direction: [f64; 3],
        length: f64,
        first: bool,
        excluded: &ExcludedMaterials<'_>,
        spans: &mut Vec<(f64, f64)>,
    ) {
        let grid = self.voxel_world.grid();
        let size = self.voxel_size;
        let origin = grid.origin_world().to_array();
        let dims = grid.chunk_dims().to_array();
        let dims_i64 = dims.map(i64::from);

        let start = grid.world_to_voxel(WorldPos::new(from[0], from[1], from[2]));
        let mut cell = [start.x, start.y, start.z];
        let mut step = [0_i64; 3];
        let mut next = [f64::INFINITY; 3];
        let mut inv_dir = [0.0_f64; 3];
        let boundary_t = |axis: usize, cell_v: i64, step_a: i64, inv_d: f64| -> f64 {
            let edge = if step_a > 0 { cell_v + 1 } else { cell_v };
            (origin[axis] + edge as f64 * size - from[axis]) * inv_d
        };
        for axis in 0..3 {
            if direction[axis] > 0.0 {
                step[axis] = 1;
                inv_dir[axis] = 1.0 / direction[axis];
                next[axis] = boundary_t(axis, cell[axis], 1, inv_dir[axis]);
            } else if direction[axis] < 0.0 {
                step[axis] = -1;
                inv_dir[axis] = 1.0 / direction[axis];
                next[axis] = boundary_t(axis, cell[axis], -1, inv_dir[axis]);
            }
        }

        let (start_chunk, start_local) = grid.voxel_to_chunk_local(start);
        let mut chunk_arr = start_chunk.to_array();
        let mut local = start_local.to_array();
        let mut kind = self.classify_chunk(start_chunk, excluded);
        let mut entered: Option<f64> = None;
        let mut at = 0.0;

        loop {
            match kind {
                ChunkKind::Empty | ChunkKind::Full => {
                    let is_solid = matches!(kind, ChunkKind::Full);
                    if is_solid {
                        if entered.is_none() {
                            entered = Some(at);
                            if first {
                                break;
                            }
                        }
                    } else if let Some(start) = entered.take() {
                        spans.push((start, at));
                    }
                    // Jump straight to the nearest chunk exit plane.
                    let mut chunk_t = [f64::INFINITY; 3];
                    for a in 0..3 {
                        if step[a] > 0 {
                            let edge = (chunk_arr[a] + 1) * dims_i64[a];
                            chunk_t[a] = (origin[a] + edge as f64 * size - from[a]) * inv_dir[a];
                        } else if step[a] < 0 {
                            let edge = chunk_arr[a] * dims_i64[a];
                            chunk_t[a] = (origin[a] + edge as f64 * size - from[a]) * inv_dir[a];
                        }
                    }
                    let exit_axis = if chunk_t[0] <= chunk_t[1] && chunk_t[0] <= chunk_t[2] {
                        0
                    } else if chunk_t[1] <= chunk_t[2] {
                        1
                    } else {
                        2
                    };
                    let exit_t = chunk_t[exit_axis];
                    if exit_t >= length {
                        break;
                    }
                    at = exit_t;
                    for a in 0..3 {
                        if a == exit_axis {
                            chunk_arr[a] += step[a];
                            if step[a] > 0 {
                                local[a] = 0;
                                cell[a] = chunk_arr[a] * dims_i64[a];
                            } else {
                                local[a] = dims[a] - 1;
                                cell[a] = (chunk_arr[a] + 1) * dims_i64[a] - 1;
                            }
                            next[a] = boundary_t(a, cell[a], step[a], inv_dir[a]);
                        } else if step[a] != 0 {
                            let c_min = chunk_arr[a] * dims_i64[a];
                            let c_max = c_min + dims_i64[a] - 1;
                            let est = ((from[a] + direction[a] * exit_t - origin[a]) / size).floor()
                                as i64;
                            let mut c = est.clamp(c_min, c_max);
                            // Align `c` with the exact voxel boundary order of 1-voxel DDA.
                            let mut t = boundary_t(a, c, step[a], inv_dir[a]);
                            while (t < exit_t || (t == exit_t && a < exit_axis))
                                && ((step[a] > 0 && c < c_max) || (step[a] < 0 && c > c_min))
                            {
                                c += step[a];
                                t = boundary_t(a, c, step[a], inv_dir[a]);
                            }
                            while ((step[a] > 0 && c > c_min) || (step[a] < 0 && c < c_max)) && {
                                let prev_t = boundary_t(a, c - step[a], step[a], inv_dir[a]);
                                prev_t > exit_t || (prev_t == exit_t && a > exit_axis)
                            } {
                                c -= step[a];
                                t = boundary_t(a, c, step[a], inv_dir[a]);
                            }
                            cell[a] = c;
                            local[a] = (c - c_min) as u32;
                            next[a] = t;
                        }
                    }
                    kind = self.classify_chunk(
                        ChunkCoord::new(chunk_arr[0], chunk_arr[1], chunk_arr[2]),
                        excluded,
                    );
                }
                ChunkKind::Mixed {
                    resident,
                    has_excluded,
                } => {
                    let value = resident.row(local[1], local[2]).at(local[0] as usize);
                    let solid = if has_excluded {
                        excluded.is_collidable(value)
                    } else {
                        value.is_solid()
                    };
                    match (solid, entered) {
                        (true, None) => {
                            entered = Some(at);
                            if first {
                                break;
                            }
                        }
                        (false, Some(start)) => {
                            spans.push((start, at));
                            entered = None;
                        }
                        _ => {}
                    }
                    let axis = if next[0] <= next[1] && next[0] <= next[2] {
                        0
                    } else if next[1] <= next[2] {
                        1
                    } else {
                        2
                    };
                    if next[axis] >= length {
                        break;
                    }
                    at = next[axis];
                    cell[axis] += step[axis];
                    next[axis] = boundary_t(axis, cell[axis], step[axis], inv_dir[axis]);
                    if step[axis] > 0 {
                        local[axis] += 1;
                        if local[axis] == dims[axis] {
                            local[axis] = 0;
                            chunk_arr[axis] += 1;
                            kind = self.classify_chunk(
                                ChunkCoord::new(chunk_arr[0], chunk_arr[1], chunk_arr[2]),
                                excluded,
                            );
                        }
                    } else if local[axis] == 0 {
                        local[axis] = dims[axis] - 1;
                        chunk_arr[axis] -= 1;
                        kind = self.classify_chunk(
                            ChunkCoord::new(chunk_arr[0], chunk_arr[1], chunk_arr[2]),
                            excluded,
                        );
                    } else {
                        local[axis] -= 1;
                    }
                }
            }
        }
        if let Some(start) = entered {
            spans.push((start, if first { start } else { length }));
        }
    }

    /// Spans inside static meshes along the ray, overlapping meshes as one.
    /// Each surface met adds one to a winding count going in (its triangle
    /// faces against the ray) and takes one off coming out; the ray is in
    /// solid wherever the count is above zero. The count the segment starts
    /// at is read from every surface on past its end to [`MESH_BEYOND`]
    /// metres, where the line is taken to be out of every mesh again, so a
    /// segment that starts in rock counts it.
    fn mesh_spans(
        &self,
        from: [f64; 3],
        direction: [f64; 3],
        length: f64,
        spans: &mut Vec<(f64, f64)>,
    ) {
        let surfaces = self
            .static_mesh_projection()
            .crossings(ray(from, direction), length + MESH_BEYOND);
        if surfaces.is_empty() {
            return;
        }
        // Out of every mesh past the last surface; never below zero inside.
        let total: i32 = surfaces.iter().map(|(_, turn)| *turn).sum();
        let lowest = surfaces
            .iter()
            .scan(0, |count, (_, turn)| {
                *count += turn;
                Some(*count)
            })
            .min()
            .unwrap_or(0);
        let mut count = (-total).max(-lowest).max(0);
        let mut entered = (count > 0).then_some(0.0);
        for (surface, turn) in surfaces {
            if surface >= length {
                break;
            }
            count += turn;
            match (entered, count > 0) {
                (None, true) => entered = Some(surface),
                (Some(start), false) => {
                    spans.push((start, surface));
                    entered = None;
                }
                _ => {}
            }
        }
        if let Some(start) = entered {
            spans.push((start, length));
        }
    }
}

enum ChunkKind<'a> {
    Empty,
    Full,
    Mixed {
        resident: &'a VoxelChunk,
        has_excluded: bool,
    },
}

/// Fast non-collidable material filter: zero work when empty, stack array
/// scan for small sets, falling back to `BTreeSet` only past 8 entries.
struct ExcludedMaterials<'a> {
    inline: [u16; 8],
    len: usize,
    set: &'a BTreeSet<u16>,
}

impl<'a> ExcludedMaterials<'a> {
    fn new(set: &'a BTreeSet<u16>) -> Self {
        let mut inline = [0_u16; 8];
        let len = set.len();
        if len <= inline.len() {
            for (dst, &slot) in inline.iter_mut().zip(set.iter()) {
                *dst = slot;
            }
        }
        Self { inline, len, set }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    fn contains(&self, slot: u16) -> bool {
        if self.len == 0 {
            false
        } else if self.len <= self.inline.len() {
            self.inline[..self.len].contains(&slot)
        } else {
            self.set.contains(&slot)
        }
    }

    #[inline]
    fn is_collidable(&self, value: VoxelValue) -> bool {
        value
            .material()
            .is_some_and(|material| !self.contains(material.raw()))
    }
}

fn hit_distance(hit: &crate::SpatialCollisionHit) -> f64 {
    match hit {
        crate::SpatialCollisionHit::Voxel(hit) => hit.distance,
        crate::SpatialCollisionHit::StaticMesh(hit) => hit.distance,
    }
}

fn ray(origin: [f64; 3], direction: [f64; 3]) -> Ray {
    Ray::new(
        WorldPos::new(origin[0], origin[1], origin[2]),
        WorldVec::new(direction[0], direction[1], direction[2]),
    )
}

fn union_length(spans: &mut [(f64, f64)]) -> f64 {
    spans.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut total = 0.0;
    let mut open: Option<(f64, f64)> = None;
    for &(start, end) in spans.iter() {
        match open {
            Some((from, to)) if start <= to => open = Some((from, to.max(end))),
            Some((from, to)) => {
                total += to - from;
                open = Some((start, end));
            }
            None => open = Some((start, end)),
        }
    }
    if let Some((from, to)) = open {
        total += to - from;
    }
    total
}

fn sub(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [left[0] - right[0], left[1] - right[1], left[2] - right[2]]
}

fn scale(value: [f64; 3], by: f64) -> [f64; 3] {
    value.map(|component| component * by)
}

fn distance(left: [f64; 3], right: [f64; 3]) -> f64 {
    let difference = sub(left, right);
    (difference[0] * difference[0] + difference[1] * difference[1] + difference[2] * difference[2])
        .sqrt()
}

fn unit(value: [f64; 3]) -> Option<([f64; 3], f64)> {
    let length = distance(value, [0.0; 3]);
    (length.is_finite() && length > 0.0).then(|| (scale(value, 1.0 / length), length))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fast_voxel_spans_tests {
    use super::*;
    use crate::{AirChunk, MaterialVoxel};

    /// Naive 1-voxel-per-step reference implementation matching the original
    /// `voxel_spans` algorithm.
    fn reference_voxel_spans(
        scene: &VoxelCollisionScene,
        from: [f64; 3],
        direction: [f64; 3],
        length: f64,
        first: bool,
    ) -> Vec<(f64, f64)> {
        let grid = scene.voxel_world.grid();
        let size = scene.voxel_size;
        let start = grid.world_to_voxel(WorldPos::new(from[0], from[1], from[2]));
        let corner = grid.voxel_min_world(start);
        let corner = [corner.x, corner.y, corner.z];
        let mut cell = [start.x, start.y, start.z];
        let mut step = [0_i64; 3];
        let mut next = [f64::INFINITY; 3];
        let mut delta = [f64::INFINITY; 3];
        for axis in 0..3 {
            if direction[axis] > 0.0 {
                step[axis] = 1;
                next[axis] = (corner[axis] + size - from[axis]) / direction[axis];
                delta[axis] = size / direction[axis];
            } else if direction[axis] < 0.0 {
                step[axis] = -1;
                next[axis] = (corner[axis] - from[axis]) / direction[axis];
                delta[axis] = -size / direction[axis];
            }
        }
        let mut spans = Vec::new();
        let mut chunk: Option<(ChunkCoord, Option<&VoxelChunk>)> = None;
        let mut entered: Option<f64> = None;
        let mut at = 0.0;
        loop {
            let (coordinate, local) =
                grid.voxel_to_chunk_local(core_space::VoxelCoord::new(cell[0], cell[1], cell[2]));
            let resident = match chunk {
                Some((held, resident)) if held == coordinate => resident,
                _ => {
                    let resident = scene.voxel_world.get(coordinate);
                    chunk = Some((coordinate, resident));
                    resident
                }
            };
            let solid = resident.is_some_and(|resident| {
                resident.get(local).is_some_and(|value| {
                    value.material().is_some_and(|material| {
                        !scene.noncollidable_materials.contains(&material.raw())
                    })
                })
            });
            match (solid, entered) {
                (true, None) => {
                    entered = Some(at);
                    if first {
                        break;
                    }
                }
                (false, Some(start)) => {
                    spans.push((start, at));
                    entered = None;
                }
                _ => {}
            }
            let axis = if next[0] <= next[1] && next[0] <= next[2] {
                0
            } else if next[1] <= next[2] {
                1
            } else {
                2
            };
            if next[axis] >= length {
                break;
            }
            at = next[axis];
            cell[axis] += step[axis];
            next[axis] += delta[axis];
        }
        if let Some(start) = entered {
            spans.push((start, if first { start } else { length }));
        }
        spans
    }

    fn assert_spans_close(actual: &[(f64, f64)], expected: &[(f64, f64)], label: &str) {
        assert_eq!(
            actual.len(),
            expected.len(),
            "{label}: {actual:?} vs {expected:?}"
        );
        for (a, e) in actual.iter().zip(expected) {
            assert!(
                (a.0 - e.0).abs() < 1e-9 && (a.1 - e.1).abs() < 1e-9,
                "{label}: {actual:?} vs {expected:?}"
            );
        }
    }

    #[test]
    fn fast_voxel_spans_matches_reference_across_gaps_mixed_chunks_and_exclusions() {
        // 8-voxel chunks at 0.25 m: full solid chunk (-1,0,0), empty gap (0,0,0),
        // mixed chunk (1,0,0) with multiple materials, non-resident gap (2,0,0),
        // mixed chunk (3,0,0).
        let mut voxels = Vec::new();
        // Full solid chunk (-1,0,0): x in -8..0, y in 0..8, z in 0..8
        for z in 0..8 {
            for y in 0..8 {
                for x in -8..0 {
                    voxels.push(MaterialVoxel {
                        state: 0,
                        address: [x, y, z],
                        material_slot: 1,
                    });
                }
            }
        }
        // Mixed chunk (1,0,0): alternating bands of slots 1, 2, 3, 12.
        for z in 0..8 {
            for y in 0..8 {
                for x in 8..16 {
                    if (x + y * 3 + z) % 3 != 0 {
                        let slot = match (x + z) % 4 {
                            0 => 1,
                            1 => 2,
                            2 => 3,
                            _ => 12,
                        };
                        voxels.push(MaterialVoxel {
                            state: 0,
                            address: [x, y, z],
                            material_slot: slot,
                        });
                    }
                }
            }
        }
        // Mixed chunk (3,0,0) & (1,1,0) & (1,0,1).
        for z in 0..12 {
            for y in 0..12 {
                for x in 24..30 {
                    if (x ^ y ^ z) & 1 == 0 {
                        voxels.push(MaterialVoxel {
                            state: 0,
                            address: [x, y, z],
                            material_slot: 1 + (x % 3) as u16,
                        });
                    }
                }
            }
        }
        let mut scene = VoxelCollisionScene::from_material_voxels(0.25, 8, voxels).unwrap();

        let excluded_sets = [
            BTreeSet::new(),
            BTreeSet::from([2_u16, 12]),
            (2_u16..=14).collect(), // > 8 entries: exercises BTreeSet fallback
        ];
        let rays: &[([f64; 3], [f64; 3], f64)] = &[
            ([-3.0, 0.5, 0.5], [1.0, 0.0, 0.0], 12.0),
            ([9.0, 0.5, 0.5], [-1.0, 0.0, 0.0], 12.0),
            ([2.3, -1.0, 0.6], [0.0, 1.0, 0.0], 5.0),
            ([2.3, 3.5, 0.6], [0.0, -1.0, 0.0], 5.0),
            ([2.6, 0.6, -1.0], [0.0, 0.0, 1.0], 5.0),
            ([2.6, 0.6, 3.5], [0.0, 0.0, -1.0], 5.0),
            // Exact voxel-boundary length tests.
            ([-2.0, 0.5, 0.5], [1.0, 0.0, 0.0], 6.0),
            ([4.0, 0.5, 0.5], [-1.0, 0.0, 0.0], 6.0),
            // General 3D diagonal rays across full, empty, and mixed chunks.
            ([-2.5, -0.5, -0.5], [0.8, 0.35, 0.48], 14.0),
            ([8.5, 3.2, 2.8], [-0.75, -0.4, -0.52], 14.0),
            ([0.1, 0.1, 0.1], [1.0, 1.0, 1.0], 10.0),
        ];

        for excluded in excluded_sets {
            scene.set_noncollidable_materials(excluded);
            for &(from, raw_dir, length) in rays {
                let (dir, _) = unit(raw_dir).unwrap();
                for first in [false, true] {
                    let mut actual = Vec::new();
                    scene.voxel_spans(from, dir, length, first, &mut actual);
                    let expected = reference_voxel_spans(&scene, from, dir, length, first);
                    assert_spans_close(
                        &actual,
                        &expected,
                        &format!("from={from:?} dir={dir:?} len={length} first={first}"),
                    );
                }
            }
        }
    }

    #[test]
    fn fine_3cm_air_chunk_voxel_spans_is_substantially_faster_than_naive_scan() {
        // 3.125 cm voxels in 32³ (1 m) chunks: ground slab at y = 0..4 + a
        // vertical wall at x = 256..260 (8.0..8.125 m) spanning part of a 16 m³ AirChunk.
        let mut voxels = Vec::new();
        for x in 0..512 {
            for z in 0..64 {
                voxels.push(MaterialVoxel {
                    state: 0,
                    address: [x, 0, z],
                    material_slot: 1,
                });
            }
        }
        for y in 1..64 {
            for z in 0..64 {
                for x in 256..260 {
                    voxels.push(MaterialVoxel {
                        state: 0,
                        address: [x, y, z],
                        material_slot: 1,
                    });
                }
            }
        }
        let scene = VoxelCollisionScene::from_material_voxels(0.03125, 32, voxels).unwrap();

        // Compare 256 scanlines across the 16.5 m AirChunk span against naive reference.
        let length = 16.5;
        let mut lines = Vec::new();
        for u in 0..16 {
            for v in 0..16 {
                let y = (u as f64 + 0.5) * 0.5;
                let z = (v as f64 + 0.5) * 0.5;
                lines.push(([-0.25, y, z], [1.0, 0.0, 0.0]));
            }
        }

        let mut fast_spans = Vec::new();
        let t0 = std::time::Instant::now();
        let mut fast_total = 0_usize;
        for &(from, dir) in &lines {
            fast_spans.clear();
            scene.voxel_spans(from, dir, length, false, &mut fast_spans);
            fast_total += fast_spans.len();
        }
        let fast_elapsed = t0.elapsed();

        let t1 = std::time::Instant::now();
        let mut ref_total = 0_usize;
        for &(from, dir) in &lines {
            let expected = reference_voxel_spans(&scene, from, dir, length, false);
            fast_spans.clear();
            scene.voxel_spans(from, dir, length, false, &mut fast_spans);
            assert_spans_close(&fast_spans, &expected, "3cm scanline");
            ref_total += expected.len();
        }
        let ref_elapsed = t1.elapsed();
        assert_eq!(fast_total, ref_total);
        assert!(
            fast_elapsed < ref_elapsed,
            "expected fast voxel_spans ({fast_elapsed:?}) < naive reference ({ref_elapsed:?})"
        );

        // Building a full 16 m³ AirChunk in open air skips immediately.
        let open = AirChunk::build(SoundWalls::of(&scene), [10, 10, 10]);
        assert!(open.is_open());
    }
}
