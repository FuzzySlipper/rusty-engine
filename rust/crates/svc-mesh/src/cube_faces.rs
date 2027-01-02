//! A mesh of cubes alone, kept as its faces (`svc_cube_faces`) with the
//! groups, bounds and counts a [`MeshPayload`] has.

use svc_cube_faces::{
    state_direction, CubeFace, CubeMesh, CubeShape, PackedFace, FACE_INDICES, FACE_VERTICES,
};

use crate::{
    cube_layer_weights, distance_field, MeshBounds, MeshError, MeshGroup, MeshPayload, MeshStats,
    Quad, SurfaceMeshLimits, SurfaceMeshOptions, SurfaceMode, VoxelMesh,
};

/// A mesh of cubes alone. Its groups' ranges are of the indices its faces
/// expand to, [`FACE_INDICES`] each.
#[derive(Debug, Clone, PartialEq)]
pub struct CubeFaces {
    pub surface_mode: SurfaceMode,
    pub faces: Vec<PackedFace>,
    pub shape: CubeShape,
    /// The absolute cell its grid starts at.
    pub origin: [i64; 3],
    pub groups: Vec<MeshGroup>,
    pub bounds: MeshBounds,
    pub stats: MeshStats,
    /// [`MeshPayload::distance_field`].
    pub distance_field: Option<distance_field::DistanceField>,
    /// Whether, in a chunk of a world, a cube is beside a cell of a
    /// reconstructed material by a side, an edge or a corner. That one's
    /// surface ends at such cubes, and they close it as they stand, so both
    /// are drawn fine there.
    pub touches_smooth: bool,
}

impl CubeFaces {
    /// The faces of `quads`, which are in cells from the shape's base and
    /// ordered by slot, state and direction. `seen` is how many cell faces
    /// they merge and how many were hidden.
    pub(crate) fn of(
        quads: &[Quad],
        shape: CubeShape,
        origin: [i64; 3],
        [source_faces, faces_culled]: [u32; 2],
        limits: SurfaceMeshLimits,
    ) -> Result<Self, MeshError> {
        let vertices = quads.len() as u64 * FACE_VERTICES as u64;
        if vertices > u64::from(limits.max_vertices) {
            return Err(MeshError::TooManyVertices { vertices });
        }
        let indices = quads.len() as u64 * FACE_INDICES as u64;
        if indices > u64::from(limits.max_indices) {
            return Err(MeshError::TooManyIndices {
                indices,
                limit: limits.max_indices,
            });
        }
        let mut slots = 0_u64;
        let mut last_slot: Option<u16> = None;
        for quad in quads {
            if last_slot != Some(quad.slot) {
                debug_assert!(
                    last_slot.is_none_or(|prev| quad.slot > prev),
                    "quads must be ordered by slot"
                );
                slots += 1;
                last_slot = Some(quad.slot);
            }
        }
        if slots > u64::from(limits.max_material_partitions) {
            return Err(MeshError::TooManyMaterialPartitions {
                partitions: slots,
                limit: limits.max_material_partitions,
            });
        }

        let mut faces = Vec::with_capacity(quads.len());
        let mut groups: Vec<MeshGroup> = Vec::new();
        let (mut low, mut high) = ([u16::MAX; 3], [0; 3]);
        for quad in quads {
            let direction = Some(state_direction(quad.dir, quad.state));
            match groups.last_mut() {
                Some(last)
                    if (last.material_slot, last.state, last.direction)
                        == (quad.slot, quad.state, direction) =>
                {
                    last.count += FACE_INDICES as u32;
                }
                _ => groups.push(MeshGroup {
                    state: quad.state,
                    material_slot: quad.slot,
                    direction,
                    surface_mode: SurfaceMode::GreedyCubes,
                    start: (faces.len() * FACE_INDICES) as u32,
                    count: FACE_INDICES as u32,
                }),
            }
            let cells_ok = quad
                .coordinate
                .into_iter()
                .all(|cell| (0..i64::from(svc_cube_faces::MAX_EDGE)).contains(&cell));
            let sides_ok = [quad.u_length, quad.v_length]
                .into_iter()
                .all(|side| u8::try_from(i64::from(side) - 1).is_ok());
            if !cells_ok || !sides_ok {
                return Err(MeshError::CoordinateRangeTooLarge);
            }
            let face = CubeFace {
                cell: quad.coordinate.map(|cell| cell as u16),
                sides: [quad.u_length as u16, quad.v_length as u16],
                direction: quad.dir,
                turns: (quad.state & 3) as u8,
                levels: quad.occlusion,
                cut: quad.cut,
            };
            let corners = face.corners();
            let mut reach = |corner: [u16; 3]| {
                for axis in 0..3 {
                    low[axis] = low[axis].min(corner[axis]);
                    high[axis] = high[axis].max(corner[axis]);
                }
            };
            // The first and third corner of a rectangle are its least and most.
            reach(corners[0]);
            reach(corners[2]);
            if face.cut.is_some() {
                reach(corners[1]);
                reach(corners[3]);
            }
            faces.push(face.pack());
        }
        let bounds = if faces.is_empty() {
            MeshBounds {
                min: [0.0; 3],
                max: [0.0; 3],
            }
        } else {
            MeshBounds {
                min: shape.position(low),
                max: shape.position(high),
            }
        };
        Ok(Self {
            surface_mode: SurfaceMode::GreedyCubes,
            stats: MeshStats {
                surface_mode: SurfaceMode::GreedyCubes,
                vertices: vertices as u32,
                indices: indices as u32,
                triangles: quads.len() as u32 * 2,
                quads: quads.len() as u32,
                faces_emitted: quads.len() as u32,
                source_faces,
                faces_culled,
                sampled_cells: 0,
                qef_rank_deficient: 0,
                qef_fallbacks: 0,
                multi_loop_cells: 0,
            },
            faces,
            shape,
            origin,
            groups,
            bounds,
            distance_field: None,
            touches_smooth: false,
        })
    }

    /// The meshes of a grid's regions as one, from the grid point `foot`: a
    /// group for each slot, state and direction. `None` of none.
    pub(crate) fn joined(
        regions: Vec<Self>,
        foot: [i32; 3],
        limits: SurfaceMeshLimits,
    ) -> Result<Option<Self>, MeshError> {
        let Some(first) = regions.first() else {
            return Ok(None);
        };
        if regions.len() == 1 && first.shape.base == [0; 3] {
            let mut single = regions.into_iter().next().expect("checked len == 1");
            let from_foot = foot.map(|cell| (f64::from(cell) * single.shape.cell_size) as f32);
            single.shape.base = foot.map(|cell| -cell);
            single.origin = foot.map(i64::from);
            for (axis, offset) in from_foot.iter().enumerate() {
                single.bounds.min[axis] -= offset;
                single.bounds.max[axis] -= offset;
            }
            return Ok(Some(single));
        }
        let shape = CubeShape {
            base: foot.map(|cell| -cell),
            ..first.shape
        };
        let count = regions.iter().map(|mesh| mesh.faces.len()).sum::<usize>();
        let vertices = (count * FACE_VERTICES) as u64;
        if vertices > u64::from(limits.max_vertices) {
            return Err(MeshError::TooManyVertices { vertices });
        }
        let indices = (count * FACE_INDICES) as u64;
        if indices > u64::from(limits.max_indices) {
            return Err(MeshError::TooManyIndices {
                indices,
                limit: limits.max_indices,
            });
        }
        // In the order a mesh's faces are in: slot, state, direction.
        let mut runs = Vec::new();
        for (region, mesh) in regions.iter().enumerate() {
            for (at, group) in mesh.groups.iter().enumerate() {
                let start = group.start as usize / FACE_INDICES;
                let faces = &mesh.faces[start..start + group.count as usize / FACE_INDICES];
                let toward = CubeFace::unpack(faces[0]).direction as u32;
                runs.push((
                    (group.material_slot, group.state, toward),
                    (region, at),
                    faces,
                ));
            }
        }
        runs.sort_by_key(|(like, place, _)| (*like, *place));
        let mut joined = Self {
            surface_mode: SurfaceMode::GreedyCubes,
            faces: Vec::with_capacity(count),
            shape,
            origin: foot.map(i64::from),
            groups: Vec::new(),
            bounds: MeshBounds {
                min: [f32::INFINITY; 3],
                max: [f32::NEG_INFINITY; 3],
            },
            stats: MeshStats {
                vertices: vertices as u32,
                indices: indices as u32,
                triangles: count as u32 * 2,
                quads: count as u32,
                faces_emitted: count as u32,
                source_faces: regions.iter().map(|mesh| mesh.stats.source_faces).sum(),
                faces_culled: regions.iter().map(|mesh| mesh.stats.faces_culled).sum(),
                ..first.stats
            },
            distance_field: None,
            touches_smooth: false,
        };
        let mut last = None;
        for (like, (region, at), faces) in runs {
            let mesh = &regions[region];
            let count = (faces.len() * FACE_INDICES) as u32;
            match joined.groups.last_mut() {
                Some(group) if last == Some(like) => group.count += count,
                _ => joined.groups.push(MeshGroup {
                    start: (joined.faces.len() * FACE_INDICES) as u32,
                    count,
                    ..mesh.groups[at]
                }),
            }
            last = Some(like);
            // A region's base is the cell of the grid it starts at.
            let base = mesh.shape.base.map(|cell| cell as u16);
            let faces = faces.iter().map(|&packed| {
                let mut face = CubeFace::unpack(packed);
                for axis in 0..3 {
                    face.cell[axis] += base[axis];
                }
                face.pack()
            });
            joined.faces.extend(faces);
        }
        let from_foot = foot.map(|cell| (f64::from(cell) * shape.cell_size) as f32);
        for mesh in &regions {
            for (axis, foot) in from_foot.iter().enumerate() {
                let bounds = &mut joined.bounds;
                bounds.min[axis] = bounds.min[axis].min(mesh.bounds.min[axis] - foot);
                bounds.max[axis] = bounds.max[axis].max(mesh.bounds.max[axis] - foot);
            }
        }
        Ok(Some(joined))
    }

    /// Its faces with their layers' weights at their corners, when `options`
    /// has terrain layers: those are kept by the vertex.
    pub(crate) fn layered(self, options: &SurfaceMeshOptions) -> VoxelMesh {
        let Some(layers) = &options.terrain_layers else {
            return VoxelMesh::Cubes(Box::new(self));
        };
        let mut payload = self.into_payload();
        cube_layer_weights(&mut payload, layers);
        VoxelMesh::Triangles(Box::new(payload))
    }

    /// The mesh as triangles.
    pub fn into_payload(self) -> MeshPayload {
        let streams = CubeMesh {
            faces: &self.faces,
            shape: self.shape,
        }
        .streams();
        let owner = |face: &PackedFace| {
            let cell = CubeFace::unpack(*face).cell;
            let owner = std::array::from_fn(|axis| {
                self.origin[axis] + i64::from(self.shape.base[axis]) + i64::from(cell[axis])
            });
            [owner; 2]
        };
        MeshPayload {
            surface_mode: self.surface_mode,
            positions: streams.positions,
            normals: streams.normals,
            tile_coordinates: streams.tiles,
            layer_weights: Vec::new(),
            layer_palette: Vec::new(),
            wide_weights: Vec::new(),
            occlusion: streams.light,
            indices: streams.indices,
            groups: self.groups,
            triangle_owners: self.faces.iter().flat_map(owner).collect(),
            triangle_owner_spans: Vec::new(),
            triangle_sources: Vec::new(),
            multi_loop_cells: Vec::new(),
            bounds: self.bounds,
            stats: self.stats,
            distance_field: self.distance_field,
        }
    }
}
