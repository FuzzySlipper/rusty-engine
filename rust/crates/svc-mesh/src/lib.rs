//! Deterministic greedy visible-surface voxel mesher → [`MeshPayload`].
//!
//! Every solid voxel contributes faces whose neighbour does not hide them;
//! internal faces and resident-neighbour seams are culled. Remaining coplanar
//! faces with the same material and normal are merged into deterministic
//! rectangles.
//! Positions, normals, tile coordinates, indices, material groups, and bounds
//! form a renderer-neutral mesh payload. Vertices are chunk-local; callers own
//! world placement and renderer integration.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{
    ChunkCoord, Direction6, LocalVoxelCoord, LocalVoxelRegion, VoxelCoord, VoxelGridSpec,
};
use core_voxel::VoxelValue;
use svc_cube_faces::{in_plane_axes, CubeShape};
use svc_spatial::VoxelWorld;
use svc_volume::{CellRow, VoxelChunk};

mod binary;
mod cube_faces;
pub mod distance_field;
pub mod heightfield;
pub mod heightfield_collider;
mod heightfield_levels;
pub mod heightfield_tiles;
mod levels;
mod occlusion;
mod reach;
mod relief;
mod remesh;
pub mod scatter;
mod surface;

pub use cube_faces::CubeFaces;
pub use levels::{
    chunks_around, chunks_reached, coarser_chunk, coarser_grid, mesh_level_seam, CellBox, Coarser,
};
pub use reach::{reached_chunks, ChunkReach, VoxelChange};
pub use relief::{
    mesh_relief_chunk, mesh_relief_grid, mesh_relief_region, relief_cells, CubeRelief, ReliefMesh,
    Reliefs, MAX_BORDER, RELIEF_GRID_MAX_EDGE, RELIEF_REACH,
};
pub use remesh::{remesh_chunk_in_world, ChunkMesh, Remesh};
pub use surface::TriangleSource;

/// How far beyond a chunk its vertex occlusion reads, in voxels
/// ([`SurfaceMeshOptions::vertex_occlusion`]): an edit within this reach of
/// a neighbour remeshes it.
pub const VERTEX_OCCLUSION_REACH: u32 = occlusion::REACH as u32;
mod terrain_layers;

pub use svc_cube_faces::{state_direction, texture_mapping};

pub use terrain_layers::{
    TerrainLayers, CHUNK_TERRAIN_LAYERS, MAX_TERRAIN_LAYERS, MAX_TERRAIN_LAYER_SLOTS,
    MAX_TERRAIN_TRANSITION_CELLS,
};

/// Renderer-neutral derived presentation selected for canonical voxel facts.
///
/// Omission at every public caller remains [`GreedyCubes`](Self::GreedyCubes).
/// A mode selects how voxels are drawn; it never changes voxel storage or
/// edit semantics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceMode {
    #[default]
    GreedyCubes,
    MarchingCubes,
    DualContouring,
}

impl SurfaceMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GreedyCubes => "greedyCubes",
            Self::MarchingCubes => "marchingCubes",
            Self::DualContouring => "dualContouring",
        }
    }

    /// Whether this mode reconstructs a smooth surface from samples.
    pub const fn is_reconstructed(self) -> bool {
        !matches!(self, Self::GreedyCubes)
    }
}

/// How a reconstructed material places the vertex of each surface cell.
///
/// Where materials meet in one cell the sharper placement wins
/// (`Smooth` < `Sharp` < `Blocky` < a cube material).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VertexPlacement {
    /// The mean of the cell's edge crossings: rounded, blob-like surfaces.
    Smooth,
    /// The QEF minimizer of the crossings and interpolated gradients: keeps
    /// corners and edges at any angle.
    #[default]
    Sharp,
    /// Blocks on the sample grid: the material's crossings sit on the face
    /// between samples whatever the densities, and every crossing normal of a
    /// cell it wins snaps to its edge axis, so a cube of material meshes as a
    /// cube and neighbouring materials meet its planes.
    Blocky,
}

/// Per-material character of a reconstructed surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceCharacter {
    pub placement: VertexPlacement,
    /// The largest angle between a facet and its vertex's interpolated
    /// normal at which the vertex is shaded smooth; beyond it the facet is
    /// shaded flat. 180 shades everything smooth, 0 everything flat.
    pub crease_angle_degrees: f32,
    /// Deterministic per-cell vertex displacement, as a fraction of a cell
    /// (0 to 0.5). The displacement depends only on the global cell, so
    /// independently meshed regions agree.
    pub roughness: f32,
}

impl Default for SurfaceCharacter {
    fn default() -> Self {
        Self {
            placement: VertexPlacement::Sharp,
            crease_angle_degrees: 180.0,
            roughness: 0.0,
        }
    }
}

impl SurfaceCharacter {
    /// Clamps the crease angle into 0 to 180 degrees and the roughness into
    /// 0 to 0.5. A non-finite value has no place in either range.
    fn normalized(self) -> Result<Self, MeshError> {
        if !self.crease_angle_degrees.is_finite() || !self.roughness.is_finite() {
            return Err(MeshError::InvalidSurfaceCharacter);
        }
        Ok(Self {
            crease_angle_degrees: self.crease_angle_degrees.clamp(0.0, 180.0),
            roughness: self.roughness.clamp(0.0, 0.5),
            ..self
        })
    }
}

/// How one material slot is surfaced.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialSurface {
    /// Voxel data only; scalar volumes are always dual contoured.
    pub mode: SurfaceMode,
    pub character: SurfaceCharacter,
}

impl MaterialSurface {
    /// Dual-contoured Blocky without roughness: the surface is the voxels'
    /// own block faces wherever it is drawn.
    pub fn draws_exact_blocks(&self) -> bool {
        self.mode == SurfaceMode::DualContouring
            && self.character.placement == VertexPlacement::Blocky
            && self.character.roughness == 0.0
    }
}

/// Material slots whose surface differs from the default: the session mode
/// with the default character. Cheap to clone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SurfaceMaterials(Arc<[(u16, MaterialSurface)]>);

impl SurfaceMaterials {
    /// A slot named more than once takes its last surface.
    pub fn new(
        entries: impl IntoIterator<Item = (u16, MaterialSurface)>,
    ) -> Result<Self, MeshError> {
        let mut entries = entries
            .into_iter()
            .map(|(slot, surface)| {
                Ok((
                    slot,
                    MaterialSurface {
                        character: surface.character.normalized()?,
                        ..surface
                    },
                ))
            })
            .collect::<Result<Vec<_>, MeshError>>()?;
        // The sort is stable, so each slot's surfaces stay in their given
        // order and the dedup can keep the last.
        entries.sort_by_key(|(slot, _)| *slot);
        entries.dedup_by(|later, earlier| {
            let same = later.0 == earlier.0;
            if same {
                *earlier = *later;
            }
            same
        });
        Ok(Self(entries.into()))
    }

    pub fn get(&self, slot: u16) -> Option<&MaterialSurface> {
        self.0
            .binary_search_by_key(&slot, |(entry, _)| *entry)
            .ok()
            .map(|index| &self.0[index].1)
    }

    pub fn entries(&self) -> &[(u16, MaterialSurface)] {
        &self.0
    }
}

/// Prospective work and retention ceilings for one derived mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceMeshLimits {
    pub max_source_faces: u64,
    pub max_sampled_cells: u64,
    pub max_vertices: u32,
    pub max_indices: u32,
    pub max_temporary_field_bytes: u64,
    pub max_material_partitions: u32,
}

impl Default for SurfaceMeshLimits {
    fn default() -> Self {
        Self {
            max_source_faces: 2_000_000,
            max_sampled_cells: 4_000_000,
            max_vertices: 8_000_000,
            max_indices: 12_000_000,
            max_temporary_field_bytes: 256 * 1024 * 1024,
            max_material_partitions: 4_096,
        }
    }
}

/// The session mode, limits and per-material surfaces of one voxel mesh.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SurfaceMeshOptions {
    /// The mode of every material without its own surface.
    pub mode: SurfaceMode,
    pub limits: SurfaceMeshLimits,
    pub materials: SurfaceMaterials,
    /// Material slots that do not hide a neighbour's cube face, such as water
    /// or glass. Two voxels of one such slot still hide their shared face.
    pub non_occluding: BTreeSet<u16>,
    /// Material slots that glow. A small light is what one looks for far
    /// away, so it counts for more in what a wider cube is made of
    /// ([`coarser_chunk`]); nothing else reads them.
    pub glowing: BTreeSet<u16>,
    /// Give every vertex weights for these layers ([`MeshPayload::layer_weights`]).
    pub terrain_layers: Option<TerrainLayers>,
    /// Build each chunk's coarse signed distance field with its mesh
    /// ([`MeshPayload::distance_field`]) for the renderer's distance-field
    /// occlusion. Off by default: a scene whose product has not selected
    /// that occlusion pays nothing for the fields.
    pub distance_fields: bool,
    /// Darken each vertex by the solid voxels around it
    /// ([`MeshPayload::occlusion`]), by this strength (0, the default, off;
    /// 1 the full occlusion). Reconstructed vertices look out over their
    /// normal; cube face corners take the classic voxel rule.
    pub vertex_occlusion: f32,
    /// Ignore the chunks' stored crossing normals (#9504) and estimate every
    /// crossing's normal from its cell's densities, as before they existed:
    /// an A/B switch for measuring what the stored normals change.
    pub ignore_stored_normals: bool,
}

impl SurfaceMeshOptions {
    pub fn with_mode(mode: SurfaceMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    /// The surface of one material slot.
    pub fn surface(&self, slot: u16) -> MaterialSurface {
        self.materials
            .get(slot)
            .copied()
            .unwrap_or(MaterialSurface {
                mode: self.mode,
                character: SurfaceCharacter::default(),
            })
    }

    /// Whether any material may surface with `mode`.
    pub fn uses_mode(&self, mode: SurfaceMode) -> bool {
        self.mode == mode
            || self
                .materials
                .entries()
                .iter()
                .any(|(_, surface)| surface.mode == mode)
    }

    /// Whether a `neighbour` voxel hides the cube face a `slot` voxel shows it.
    fn hides(&self, slot: u16, neighbour: u16) -> bool {
        neighbour == slot || !self.non_occluding.contains(&neighbour)
    }

    /// Whether a slot is drawn as cubes.
    fn is_cube(&self, slot: u16) -> bool {
        self.surface(slot).mode == SurfaceMode::GreedyCubes
    }

    /// Whether some voxel of `chunk` is of a reconstructed material.
    pub fn is_reconstructed_in(&self, chunk: &VoxelChunk) -> bool {
        let wanted = |value: VoxelValue| {
            let slot = value.material().map(|material| material.raw());
            slot.is_some_and(|slot| !self.is_cube(slot))
        };
        let [_, height, depth] = chunk.dims().to_array();
        chunk.may_hold(wanted)
            && (0..depth)
                .flat_map(|z| (0..height).map(move |y| (y, z)))
                .any(|(y, z)| chunk.row(y, z).runs().any(|(value, _)| wanted(value)))
    }

    /// Whether every material is drawn as cubes.
    pub fn all_greedy(&self) -> bool {
        !self.uses_mode(SurfaceMode::MarchingCubes) && !self.uses_mode(SurfaceMode::DualContouring)
    }

    /// Whether a scene keeps the cubes of a chunk apart from its reconstructed
    /// surface: where there are both, and no terrain layers, which cubes carry
    /// by the vertex.
    pub fn cubes_apart(&self) -> bool {
        !self.all_greedy()
            && self.uses_mode(SurfaceMode::GreedyCubes)
            && self.terrain_layers.is_none()
    }

    fn characters(&self) -> surface::Characters<'_> {
        surface::Characters {
            materials: &self.materials,
            default_mode: self.mode,
        }
    }
}

/// One contiguous run of indices sharing a material slot: one draw range of
/// the mesh, bound to that slot's material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshGroup {
    pub state: u16,
    pub material_slot: u16,
    /// The cube face of greedy output, or the box-projection face of
    /// reconstructed output. Scalar volumes have none.
    pub direction: Option<Direction6>,
    /// How this run was surfaced.
    pub surface_mode: SurfaceMode,
    /// First index (into `indices`) of the run.
    pub start: u32,
    /// Number of indices in the run (a multiple of 3).
    pub count: u32,
}

/// Axis-aligned bounds of the mesh, in chunk-local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshBounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// Debug counters for the mesher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MeshStats {
    pub surface_mode: SurfaceMode,
    pub vertices: u32,
    pub indices: u32,
    pub triangles: u32,
    /// Greedy output rectangles.
    pub quads: u32,
    /// Greedy output rectangles, retained as the historical emitted-face name.
    pub faces_emitted: u32,
    /// Visible unit faces before greedy merging.
    ///
    /// Runtime admission charges this value so compression never weakens the
    /// existing bounded-work contract.
    pub source_faces: u32,
    /// Faces culled because the neighbour was opaque (internal or resident border).
    pub faces_culled: u32,
    /// Scalar cells inspected by reconstructed modes. Greedy cubes report 0.
    pub sampled_cells: u64,
    /// Dual-contouring cells whose Hermite system did not have full rank.
    pub qef_rank_deficient: u32,
    /// Dual-contouring cells that used the deterministic mass-point fallback.
    pub qef_fallbacks: u32,
    /// Owned dual-contouring cells the surface passes through more than once,
    /// whose single vertex pinches the separate sheets together (#9507).
    pub multi_loop_cells: u32,
}

/// A renderable mesh for one chunk: separate `f32` attribute streams, a `u32`
/// index stream, material-slot groups, bounds, and stats (ADR 0007).
#[derive(Debug, Clone, PartialEq)]
pub struct MeshPayload {
    pub surface_mode: SurfaceMode,
    /// 3 `f32` per vertex (chunk-local).
    pub positions: Vec<f32>,
    /// 3 `f32` per vertex (outward face normal).
    pub normals: Vec<f32>,
    /// 2 signed `f32` cell-space coordinates per vertex, from the mesher's
    /// texture origin: a world chunk's origin voxel, or a voxel object's
    /// cell zero. A world chunk's absolute coordinates add each group's
    /// [`texture_mapping::voxel_tile_offset`] of its origin, which a drawing
    /// moves back by whole tile repeats far from the world origin, where f32
    /// would no longer hold them to a texel.
    pub tile_coordinates: Vec<f32>,
    /// With [`SurfaceMeshOptions::terrain_layers`],
    /// [`CHUNK_TERRAIN_LAYERS`] unorm8 weights per vertex (0 to 255 for 0 to
    /// 1, summing to about 255), in [`Self::layer_palette`]'s order. A
    /// reconstructed vertex blends the layers of the voxels around it; a
    /// cube face takes its own slot's layer. Empty otherwise.
    pub layer_weights: Vec<u8>,
    /// With [`Self::layer_weights`], the layer each of a vertex's weights
    /// stands for: the 1 to [`CHUNK_TERRAIN_LAYERS`] layers the chunk draws,
    /// in layer order. Empty otherwise.
    pub layer_palette: Vec<u8>,
    /// While meshing, [`TerrainLayers::width`] `f32` weights per vertex in
    /// layer order, which [`terrain_layers::narrow`] makes
    /// [`Self::layer_weights`].
    pub(crate) wide_weights: Vec<f32>,
    /// With [`SurfaceMeshOptions::vertex_occlusion`], 1 `f32` per vertex: how
    /// much ambient light reaches it (1 in the open, down toward 0 in a
    /// closed corner), baked with the strength. Empty otherwise.
    pub occlusion: Vec<f32>,
    /// 3 `u32` per triangle.
    pub indices: Vec<u32>,
    /// Groups whose `count`s tile `indices`.
    pub groups: Vec<MeshGroup>,
    /// The voxel (or scalar sample) that owns each triangle, in absolute
    /// coordinates: the inside endpoint of a dual-contoured edge, the first
    /// inside corner of a marched cell, or the first cell of a cube face.
    /// Collision maps a reconstructed triangle to its voxel through it.
    pub triangle_owners: Vec<[i64; 3]>,
    /// For each triangle, how many voxels along x, y and z its owners cover
    /// from its `triangle_owners` entry, as an inclusive box: a merged block
    /// face is owned by the voxels under it. Empty when every triangle has
    /// one owner.
    pub triangle_owner_spans: Vec<[u32; 3]>,
    /// Where each reconstructed triangle came from, for
    /// [`remesh_chunk_in_world`]. Empty for a surface of cubes alone; the
    /// cube triangles of a mixed one have none worth reading.
    pub triangle_sources: Vec<TriangleSource>,
    /// The absolute cells counted in [`MeshStats::multi_loop_cells`], sorted.
    pub multi_loop_cells: Vec<[i64; 3]>,
    pub bounds: MeshBounds,
    pub stats: MeshStats,
    /// The chunk's coarse signed distance field (`distance_field`), built
    /// over its box from the chunk and its resident neighbours by the world
    /// chunk meshers; `None` from the object and scalar meshers.
    pub distance_field: Option<distance_field::DistanceField>,
}

/// A chunk's mesh as its session keeps it.
#[derive(Debug, Clone, PartialEq)]
pub enum VoxelMesh {
    /// Cubes alone, by their faces.
    Cubes(Box<CubeFaces>),
    /// A reconstructed surface, with or without cubes, or cubes that carry
    /// terrain layers.
    Triangles(Box<MeshPayload>),
}

impl VoxelMesh {
    pub fn groups(&self) -> &[MeshGroup] {
        match self {
            Self::Cubes(cubes) => &cubes.groups,
            Self::Triangles(payload) => &payload.groups,
        }
    }

    /// The mesh as triangles.
    pub fn into_payload(self) -> MeshPayload {
        match self {
            Self::Cubes(cubes) => cubes.into_payload(),
            Self::Triangles(payload) => *payload,
        }
    }
}

/// A chunk's meshes as its scene keeps them.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshedChunk {
    pub mesh: VoxelMesh,
    /// The chunk's reconstructed surface, where `mesh` is its cubes alone
    /// ([`SurfaceMeshOptions::cubes_apart`]), if it has one.
    pub smooth: Option<Box<MeshPayload>>,
}

/// A meshing failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshError {
    InvalidSurfaceCharacter,
    /// A terrain layer set needs 1 to 32 distinct slots (16 without a
    /// mapping), each on a layer below 16, and a transition of 1 to 4 voxels.
    InvalidTerrainLayers,
    /// The chunk would emit more vertices than a `u32` index can address.
    TooManyVertices {
        vertices: u64,
    },
    TooManyFaces {
        faces: u64,
        limit: u64,
    },
    TooManySampledCells {
        cells: u64,
        limit: u64,
    },
    TooManyIndices {
        indices: u64,
        limit: u32,
    },
    TooManyMaterialPartitions {
        partitions: u64,
        limit: u32,
    },
    TemporaryFieldTooLarge {
        bytes: u64,
        limit: u64,
    },
    CoordinateRangeTooLarge,
    InvalidCellSize,
    InvalidPivot,
    InvalidSampleDimensions {
        dimensions: [usize; 3],
    },
    InvalidSampleCount {
        expected: usize,
        actual: usize,
    },
    InvalidScalarOrigin,
    InvalidIsovalue,
}

impl core::fmt::Display for MeshError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            MeshError::InvalidTerrainLayers => write!(
                f,
                "a terrain layer set needs 1 to {MAX_TERRAIN_LAYER_SLOTS} distinct material slots, each on a layer below {MAX_TERRAIN_LAYERS}, and a transition of 1 to {MAX_TERRAIN_TRANSITION_CELLS} voxels"
            ),
            MeshError::InvalidSurfaceCharacter => write!(
                f,
                "a surface character needs a finite crease angle and roughness"
            ),
            MeshError::TooManyVertices { vertices } => {
                write!(
                    f,
                    "mesh would need {vertices} vertices, exceeding u32 index range"
                )
            }
            MeshError::TooManyFaces { faces, limit } => {
                write!(f, "mesh would emit {faces} faces; limit is {limit}")
            }
            MeshError::TooManySampledCells { cells, limit } => {
                write!(
                    f,
                    "surface extraction would sample {cells} cells; limit is {limit}"
                )
            }
            MeshError::TooManyIndices { indices, limit } => {
                write!(f, "mesh would need {indices} indices; limit is {limit}")
            }
            MeshError::TooManyMaterialPartitions { partitions, limit } => write!(
                f,
                "mesh would need {partitions} material partitions; limit is {limit}"
            ),
            MeshError::TemporaryFieldTooLarge { bytes, limit } => write!(
                f,
                "surface extraction would retain {bytes} temporary field bytes; limit is {limit}"
            ),
            MeshError::CoordinateRangeTooLarge => {
                write!(f, "surface extraction coordinate range is too large")
            }
            MeshError::InvalidCellSize => write!(f, "cell size must be finite and positive"),
            MeshError::InvalidPivot => write!(f, "pivot components must be finite"),
            MeshError::InvalidSampleDimensions { dimensions } => write!(
                f,
                "scalar sample dimensions must be at least 2 on every axis; got {dimensions:?}"
            ),
            MeshError::InvalidSampleCount { expected, actual } => write!(
                f,
                "scalar sample count is {actual}; dimensions require exactly {expected}"
            ),
            MeshError::InvalidScalarOrigin => write!(f, "scalar sample origin must be finite"),
            MeshError::InvalidIsovalue => write!(f, "scalar isovalue must be finite"),
        }
    }
}

impl std::error::Error for MeshError {}

// ── Face geometry ──────────────────────────────────────────────────────────────

/// A face's corners' occlusion levels (`occlusion::OcclusionField::cube_corner_levels`)
/// when faces are occluded; every corner open otherwise, so the lanes merge
/// as before.
const OPEN_CORNERS: [u8; 4] = [3; 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Face {
    state: u16,
    slot: u16,
    coordinate: [i64; 3],
    dir: Direction6,
    /// Its corners' occlusion levels: faces merge only with equal corners,
    /// so a merged quad's corners keep their own.
    occlusion: [u8; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Quad {
    state: u16,
    slot: u16,
    coordinate: [i64; 3],
    dir: Direction6,
    u_length: u32,
    v_length: u32,
    occlusion: [u8; 4],
    /// Of a cell that is cut ([`binary`]).
    cut: Option<svc_cube_faces::Cut>,
}

/// Merge each exact `(material, normal, plane, corner occlusion)` lane
/// independently.
fn greedy_merge_faces(faces: Vec<Face>) -> Result<Vec<Quad>, MeshError> {
    type FacePlane = (u16, u16, Direction6, i64, [u8; 4]);
    let mut planes: BTreeMap<FacePlane, Vec<(i64, i64)>> = BTreeMap::new();
    for face in faces {
        let axis = face.dir.axis().index();
        let (u_axis, v_axis) = in_plane_axes(face.dir);
        planes
            .entry((
                face.slot,
                face.state,
                face.dir,
                face.coordinate[axis],
                face.occlusion,
            ))
            .or_default()
            .push((face.coordinate[v_axis], face.coordinate[u_axis]));
    }

    let mut quads = Vec::new();
    for ((slot, state, dir, plane, occlusion), mut cells) in planes {
        cells.sort_unstable();
        cells.dedup();
        let axis = dir.axis().index();
        let (u_axis, v_axis) = in_plane_axes(dir);
        for [v_start, u_start, u_length, v_length] in plane_rectangles(&cells)? {
            let mut coordinate = [0_i64; 3];
            coordinate[axis] = plane;
            coordinate[u_axis] = u_start;
            coordinate[v_axis] = v_start;
            quads.push(Quad {
                state,
                slot,
                coordinate,
                dir,
                u_length: u_length as u32,
                v_length: v_length as u32,
                occlusion,
                cut: None,
            });
        }
    }
    Ok(quads)
}

/// The rectangles `[v, u, u_length, v_length]` covering one lane's `(v, u)`
/// cells, given ascending. The least remaining cell starts a rectangle, which
/// grows along `u` and then across complete rows along `v`. Removing each
/// accepted rectangle makes disconnected regions and holes deterministic
/// without ever bridging absent cells. A lane as compact as a chunk face is
/// merged on a grid of its extent; a sparse one on a set of its cells.
fn plane_rectangles(cells: &[(i64, i64)]) -> Result<Vec<[i64; 4]>, MeshError> {
    let (Some(&(v_low, _)), Some(&(v_high, _))) = (cells.first(), cells.last()) else {
        return Ok(Vec::new());
    };
    let (u_low, u_high) = cells
        .iter()
        .fold((i64::MAX, i64::MIN), |(low, high), &(_, u)| {
            (low.min(u), high.max(u))
        });
    // Past the last cell a rectangle's growth stops, without overflowing.
    let extent = |low: i64, high: i64| {
        high.checked_add(1)
            .and_then(|end| end.checked_sub(low))
            .and_then(|extent| usize::try_from(extent).ok())
    };
    let grid = extent(u_low, u_high)
        .zip(extent(v_low, v_high))
        .filter(|(width, height)| {
            width
                .checked_mul(*height)
                .is_some_and(|area| area <= cells.len().saturating_mul(16).max(4096))
        });
    let Some((width, height)) = grid else {
        return sparse_plane_rectangles(cells.iter().copied().collect());
    };
    let mut open = vec![false; width * height];
    let at = |v: i64, u: i64| (v - v_low) as usize * width + (u - u_low) as usize;
    for &(v, u) in cells {
        open[at(v, u)] = true;
    }
    let mut rectangles = Vec::new();
    for &(v, u) in cells {
        if !open[at(v, u)] {
            continue;
        }
        let (row, column) = ((v - v_low) as usize, (u - u_low) as usize);
        let mut u_length = 1;
        while column + u_length < width && open[row * width + column + u_length] {
            u_length += 1;
        }
        let mut v_length = 1;
        while row + v_length < height
            && (column..column + u_length).all(|column| open[(row + v_length) * width + column])
        {
            v_length += 1;
        }
        for row in row..row + v_length {
            open[row * width + column..row * width + column + u_length].fill(false);
        }
        rectangles.push([v, u, u_length as i64, v_length as i64]);
    }
    Ok(rectangles)
}

/// [`plane_rectangles`] over a set of cells.
fn sparse_plane_rectangles(mut cells: BTreeSet<(i64, i64)>) -> Result<Vec<[i64; 4]>, MeshError> {
    let mut rectangles = Vec::new();
    while let Some(&(v_start, u_start)) = cells.first() {
        let mut u_length = 1_u32;
        loop {
            if cells.contains(&(v_start, u_start + i64::from(u_length))) {
                u_length = u_length.checked_add(1).ok_or(MeshError::TooManyVertices {
                    vertices: u64::from(u32::MAX) + 1,
                })?;
            } else {
                break;
            }
        }

        let mut v_length = 1_u32;
        'rows: loop {
            let next_v = v_start + i64::from(v_length);
            for u_offset in 0..u_length {
                if !cells.contains(&(next_v, u_start + i64::from(u_offset))) {
                    break 'rows;
                }
            }
            v_length = v_length.checked_add(1).ok_or(MeshError::TooManyVertices {
                vertices: u64::from(u32::MAX) + 1,
            })?;
        }

        for v_offset in 0..v_length {
            for u_offset in 0..u_length {
                cells.remove(&(v_start + i64::from(v_offset), u_start + i64::from(u_offset)));
            }
        }
        rectangles.push([v_start, u_start, i64::from(u_length), i64::from(v_length)]);
    }
    Ok(rectangles)
}

// ── Mesher ─────────────────────────────────────────────────────────────────────

/// Extract a dual-contoured surface from an explicit, bounded scalar lattice.
///
/// Samples are lattice points in x-fastest order at
/// `origin + [x, y, z] * spacing`. Values below `isovalue` are inside; a value
/// equal to the isovalue is outside. The supplied point lattice is the entire
/// domain: crossings at its boundary remain open rather than receiving an
/// invented padding layer or cap. Sampled geometry uses material slot zero;
/// its product attributes are supplied by the owning implicit-surface service.
pub fn mesh_scalar_samples(
    origin: [f64; 3],
    spacing: f64,
    dimensions: [usize; 3],
    samples: &[f32],
    isovalue: f32,
    limits: SurfaceMeshLimits,
) -> Result<MeshPayload, MeshError> {
    let surface = mesh_scalar_surface(
        ScalarVolume {
            origin,
            spacing,
            dimensions,
            samples,
            materials: None,
            isovalue,
        },
        &SurfaceMaterials::default(),
        None,
        limits,
    )?;
    let mut lanes = BTreeMap::<u16, Vec<u32>>::new();
    for (triangle, slot) in surface.triangles.iter().zip(&surface.slots) {
        lanes.entry(*slot).or_default().extend_from_slice(triangle);
    }
    let mut indices = Vec::with_capacity(surface.triangles.len() * 3);
    let mut groups = Vec::with_capacity(lanes.len());
    for (slot, lane) in lanes {
        let start = indices.len() as u32;
        indices.extend(lane);
        groups.push(MeshGroup {
            state: 0,
            material_slot: slot,
            direction: None,
            surface_mode: SurfaceMode::DualContouring,
            start,
            count: indices.len() as u32 - start,
        });
    }
    let bounds = bounds_of(surface.positions.iter().copied());
    Ok(MeshPayload {
        surface_mode: SurfaceMode::DualContouring,
        positions: surface.positions.into_iter().flatten().collect(),
        normals: surface.normals.into_iter().flatten().collect(),
        tile_coordinates: Vec::new(),
        layer_weights: Vec::new(),
        layer_palette: Vec::new(),
        wide_weights: Vec::new(),
        occlusion: Vec::new(),
        indices,
        groups,
        triangle_owners: surface.owners,
        triangle_owner_spans: Vec::new(),
        triangle_sources: Vec::new(),
        multi_loop_cells: Vec::new(),
        bounds,
        stats: surface.stats,
        distance_field: None,
    })
}

/// A dense scalar lattice: `origin + [x, y, z] * spacing` in x-fastest order.
/// Values below `isovalue` are inside. Each sample may carry a material slot;
/// without them every sample is slot zero. Samples are finite: their owner
/// (`svc-implicit`'s sampled volume) refuses others when they are written.
#[derive(Debug, Clone, Copy)]
pub struct ScalarVolume<'a> {
    pub origin: [f64; 3],
    pub spacing: f64,
    pub dimensions: [usize; 3],
    pub samples: &'a [f32],
    pub materials: Option<&'a [u16]>,
    pub isovalue: f32,
}

/// The samples `[min, max)` of a scalar volume whose surface one extraction
/// owns: a quad belongs to the region holding its edge's inside sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScalarRegion {
    pub min: [usize; 3],
    pub max: [usize; 3],
}

/// Dual-contoured scalar geometry with a material slot per triangle, before
/// render attributes. Positions are in the volume's world space.
#[derive(Debug, Clone, PartialEq)]
pub struct ScalarSurface {
    pub positions: Vec<[f32; 3]>,
    /// Per-vertex normals averaged from the cell's Hermite data.
    pub normals: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// The material slot of each triangle: its edge's inside sample.
    pub slots: Vec<u16>,
    /// The inside sample (lattice coordinate) of each triangle's edge.
    pub owners: Vec<[i64; 3]>,
    /// Triangles one sample beyond a requested region. They share the
    /// region's border vertices, so normals computed over every triangle
    /// agree with the neighbouring region; drop them before drawing.
    pub halo: Vec<bool>,
    pub stats: MeshStats,
}

/// Dual-contour a scalar volume, or one region of it with a one-sample halo
/// ring. A region's geometry is identical to the same triangles of the whole
/// volume, so regions meshed independently meet without seams. Each
/// material's [`SurfaceCharacter`] places the vertices of its cells.
pub fn mesh_scalar_surface(
    volume: ScalarVolume<'_>,
    materials: &SurfaceMaterials,
    region: Option<ScalarRegion>,
    limits: SurfaceMeshLimits,
) -> Result<ScalarSurface, MeshError> {
    if !volume.origin.iter().all(|value| value.is_finite()) {
        return Err(MeshError::InvalidScalarOrigin);
    }
    if !volume.spacing.is_finite() || volume.spacing <= 0.0 {
        return Err(MeshError::InvalidCellSize);
    }
    let pivot = volume.origin.map(|value| 0.5 - value / volume.spacing);
    if !pivot.iter().all(|value| value.is_finite()) {
        return Err(MeshError::InvalidPivot);
    }
    let dims = volume.dimensions;
    if dims.iter().any(|dimension| *dimension < 2) {
        return Err(MeshError::InvalidSampleDimensions { dimensions: dims });
    }
    let count = surface::checked_product(dims)?;
    if volume.samples.len() != count {
        return Err(MeshError::InvalidSampleCount {
            expected: count,
            actual: volume.samples.len(),
        });
    }
    if let Some(materials) = volume.materials {
        if materials.len() != count {
            return Err(MeshError::InvalidSampleCount {
                expected: count,
                actual: materials.len(),
            });
        }
    }
    let characters = surface::Characters {
        materials,
        default_mode: SurfaceMode::DualContouring,
    };
    let mut reconstruction = surface::Reconstruction::default();
    match region {
        None => {
            let lattice = surface::Lattice::scalar(
                [0; 3],
                dims,
                volume.samples.iter().copied(),
                volume.materials.map(<[u16]>::to_vec),
                volume.isovalue,
                limits,
            )?;
            let owner = surface::Owner {
                min: [0; 3],
                max: dims.map(|value| value as i64),
                reach: None,
            };
            surface::dual_contour(
                &lattice,
                characters,
                owner,
                false,
                None,
                limits,
                &mut reconstruction,
            )?;
        }
        Some(region) => {
            if (0..3)
                .any(|axis| region.min[axis] >= region.max[axis] || region.max[axis] > dims[axis])
            {
                return Err(MeshError::CoordinateRangeTooLarge);
            }
            // The owned samples, their one-sample halo ring, and the samples
            // of every cell those quads use.
            let low: [usize; 3] = std::array::from_fn(|axis| region.min[axis].saturating_sub(2));
            let high: [usize; 3] =
                std::array::from_fn(|axis| (region.max[axis] + 2).min(dims[axis]));
            let sub_dims: [usize; 3] = std::array::from_fn(|axis| high[axis] - low[axis]);
            let index = |x: usize, y: usize, z: usize| (z * dims[1] + y) * dims[0] + x;
            let mut samples = Vec::with_capacity(surface::checked_product(sub_dims)?);
            let mut sub_materials = volume
                .materials
                .map(|_| Vec::with_capacity(samples.capacity()));
            for z in low[2]..high[2] {
                for y in low[1]..high[1] {
                    let row = index(low[0], y, z)..index(high[0], y, z);
                    samples.extend_from_slice(&volume.samples[row.clone()]);
                    if let (Some(target), Some(source)) = (&mut sub_materials, volume.materials) {
                        target.extend_from_slice(&source[row]);
                    }
                }
            }
            let lattice = surface::Lattice::scalar(
                low.map(|value| value as i64),
                sub_dims,
                samples.into_iter(),
                sub_materials,
                volume.isovalue,
                limits,
            )?;
            let owner = surface::Owner {
                min: region.min.map(|value| value as i64),
                max: region.max.map(|value| value as i64),
                reach: None,
            };
            surface::dual_contour(
                &lattice,
                characters,
                owner,
                true,
                None,
                limits,
                &mut reconstruction,
            )?;
        }
    }
    let mut positions = Vec::with_capacity(reconstruction.positions.len());
    let mut normals = Vec::with_capacity(reconstruction.positions.len());
    for (point, normal) in reconstruction.positions.iter().zip(&reconstruction.normals) {
        let mut position = [0.0_f32; 3];
        let mut rendered_normal = [0.0_f32; 3];
        for axis in 0..3 {
            position[axis] = ((point[axis] - pivot[axis]) * volume.spacing) as f32;
            rendered_normal[axis] = normal[axis] as f32;
        }
        positions.push(position);
        normals.push(rendered_normal);
    }
    let triangles = reconstruction.triangles.len() as u32;
    let kept = reconstruction.halo.iter().filter(|halo| !**halo).count() as u32;
    Ok(ScalarSurface {
        stats: MeshStats {
            surface_mode: SurfaceMode::DualContouring,
            vertices: positions.len() as u32,
            indices: triangles * 3,
            triangles,
            quads: kept / 2,
            faces_emitted: kept,
            source_faces: kept / 2,
            faces_culled: 0,
            sampled_cells: reconstruction.sampled_cells,
            qef_rank_deficient: reconstruction.rank_deficient,
            qef_fallbacks: reconstruction.fallbacks,
            multi_loop_cells: reconstruction.multi_loop_cells.len() as u32,
        },
        positions,
        normals,
        triangles: reconstruction.triangles,
        slots: reconstruction.slots,
        owners: reconstruction.owners,
        halo: reconstruction.halo,
    })
}

/// The occlusion field around a chunk when the options ask for vertex
/// occlusion.
fn occlusion_field(
    world: &VoxelWorld,
    spec: &VoxelGridSpec,
    options: &SurfaceMeshOptions,
    origin: [i64; 3],
    size: [i64; 3],
) -> Option<occlusion::OcclusionField> {
    (options.vertex_occlusion > 0.0).then(|| {
        occlusion::OcclusionField::around_chunk(
            world,
            spec,
            &options.non_occluding,
            origin,
            size,
            options.vertex_occlusion,
        )
    })
}

/// The owned reconstructed triangles of a voxel lattice.
fn reconstruction(
    mut lattice: surface::Lattice,
    options: &SurfaceMeshOptions,
    owner: surface::Owner<'_>,
) -> Result<surface::Reconstruction, MeshError> {
    let mut reconstruction = surface::Reconstruction::default();
    // Occluding materials meet non-occluding ones as they meet air, and each
    // non-occluding material keeps only its own surface: against air and
    // other non-occluding materials.
    let present = lattice.set_see_through(&options.non_occluding);
    extract(&lattice, options, owner, None, &mut reconstruction)?;
    for slot in present {
        lattice.flip_see_through(slot);
        extract(&lattice, options, owner, Some(slot), &mut reconstruction)?;
        lattice.flip_see_through(slot);
    }
    Ok(reconstruction)
}

/// Append the surfaces of every reconstructed mode in use, only those of
/// `kept` when given.
fn extract(
    lattice: &surface::Lattice,
    options: &SurfaceMeshOptions,
    owner: surface::Owner<'_>,
    kept: Option<u16>,
    out: &mut surface::Reconstruction,
) -> Result<(), MeshError> {
    let characters = options.characters();
    if options.uses_mode(SurfaceMode::DualContouring) {
        surface::dual_contour(lattice, characters, owner, false, kept, options.limits, out)?;
    }
    if options.uses_mode(SurfaceMode::MarchingCubes) {
        surface::march(lattice, characters, owner, kept, options.limits, out)?;
    }
    Ok(())
}

/// Append `second` to `first`: offset indices, concatenate groups.
fn merge_payloads(
    mut first: MeshPayload,
    second: MeshPayload,
    mode: SurfaceMode,
    limits: SurfaceMeshLimits,
) -> Result<MeshPayload, MeshError> {
    let vertex_base = (first.positions.len() / 3) as u32;
    let index_base = first.indices.len() as u32;
    let (first_triangles, second_triangles) = (first.indices.len() / 3, second.indices.len() / 3);
    surface::check_output_growth(
        u64::from(vertex_base),
        u64::from(index_base),
        (second.positions.len() / 3) as u64,
        second.indices.len() as u64,
        limits,
    )?;
    let had_first = !first.indices.is_empty();
    let (first_vertices, second_vertices) = (first.positions.len() / 3, second.positions.len() / 3);
    first.positions.extend(second.positions);
    first.normals.extend(second.normals);
    first.tile_coordinates.extend(second.tile_coordinates);
    first.wide_weights.extend(second.wide_weights);
    // A side without occlusion is open.
    if !first.occlusion.is_empty() || !second.occlusion.is_empty() {
        first.occlusion.resize(first_vertices, 1.0);
        let mut occlusion = second.occlusion;
        occlusion.resize(second_vertices, 1.0);
        first.occlusion.extend(occlusion);
    }
    first
        .indices
        .extend(second.indices.into_iter().map(|index| index + vertex_base));
    first
        .groups
        .extend(second.groups.into_iter().map(|group| MeshGroup {
            start: group.start + index_base,
            ..group
        }));
    first.triangle_owners.extend(second.triangle_owners);
    if !second.triangle_sources.is_empty() {
        first
            .triangle_sources
            .resize(first_triangles, TriangleSource::default());
        first.triangle_sources.extend(second.triangle_sources);
    }
    first.multi_loop_cells.extend(second.multi_loop_cells);
    first.multi_loop_cells.sort_unstable();
    if !first.triangle_owner_spans.is_empty() || !second.triangle_owner_spans.is_empty() {
        let mut spans = second.triangle_owner_spans;
        spans.resize(second_triangles, [1; 3]);
        first.triangle_owner_spans.resize(first_triangles, [1; 3]);
        first.triangle_owner_spans.extend(spans);
    }
    first.bounds = if had_first {
        MeshBounds {
            min: std::array::from_fn(|axis| first.bounds.min[axis].min(second.bounds.min[axis])),
            max: std::array::from_fn(|axis| first.bounds.max[axis].max(second.bounds.max[axis])),
        }
    } else {
        second.bounds
    };
    let stats = &mut first.stats;
    stats.surface_mode = mode;
    stats.vertices += second.stats.vertices;
    stats.indices += second.stats.indices;
    stats.triangles += second.stats.triangles;
    stats.quads += second.stats.quads;
    stats.faces_emitted += second.stats.faces_emitted;
    stats.faces_culled += second.stats.faces_culled;
    stats.sampled_cells += second.stats.sampled_cells;
    stats.qef_rank_deficient += second.stats.qef_rank_deficient;
    stats.qef_fallbacks += second.stats.qef_fallbacks;
    stats.multi_loop_cells += second.stats.multi_loop_cells;
    first.surface_mode = mode;
    Ok(first)
}

fn bounds_of(points: impl Iterator<Item = [f32; 3]>) -> MeshBounds {
    let mut minimum = [f32::INFINITY; 3];
    let mut maximum = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for point in points {
        any = true;
        for axis in 0..3 {
            minimum[axis] = minimum[axis].min(point[axis]);
            maximum[axis] = maximum[axis].max(point[axis]);
        }
    }
    if any {
        MeshBounds {
            min: minimum,
            max: maximum,
        }
    } else {
        MeshBounds {
            min: [0.0; 3],
            max: [0.0; 3],
        }
    }
}

/// Mesh one resident chunk with its materials' surface modes.
///
/// A scene of both cubes and reconstructed materials gets them apart
/// ([`MeshedChunk`]), and a chunk that no reconstructed surface reaches costs
/// what it does in a scene of cubes.
///
/// Reconstructed materials sample the chunk and a one-voxel halo of its
/// resident neighbours (absent neighbours read as empty), including their
/// densities. A dual-contoured quad belongs to the chunk holding its edge's
/// solid endpoint and a marched polygon to the chunk holding its cell's first
/// solid corner, so adjacent chunk calls make identical decisions without
/// duplicating a primitive. Cube materials keep their greedy faces; a cube
/// face against a reconstructed material is kept, since that material's
/// surface may not cover it, unless a non-occluding cube's surroundings
/// leave nothing else to see there, and so is
/// a face against a different non-occluding material. Returned positions remain local to `coord`,
/// matching the existing chunk transform contract.
pub fn mesh_voxel_chunk(
    world: &VoxelWorld,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
) -> Option<Result<MeshedChunk, MeshError>> {
    let chunk = world.get(coord)?;
    let spec = world.grid();
    let around = Neighbourhood::around(world, &spec, coord);
    let meshed = (|| {
        let cubes = (options.uses_mode(SurfaceMode::GreedyCubes))
            .then(|| mesh_cubes_of_chunk(world, &spec, coord, chunk, &around, options))
            .transpose()?;
        let smooth = || mesh_smooth_of_chunk(world, &spec, coord, options);
        let (mesh, smooth) = match cubes {
            None => (VoxelMesh::Triangles(Box::new(smooth()?)), None),
            Some(cubes) if options.all_greedy() => (cubes.layered(options), None),
            Some(cubes) if options.cubes_apart() => {
                let smooth = (around.smooth_reaches(1, options))
                    .then(smooth)
                    .transpose()?
                    .filter(|smooth| !smooth.indices.is_empty());
                (VoxelMesh::Cubes(Box::new(cubes)), smooth.map(Box::new))
            }
            Some(cubes) => (with_smooth(cubes, Some(smooth()?), options)?, None),
        };
        Ok(MeshedChunk { mesh, smooth })
    })();
    Some(meshed.map(|mut meshed| {
        let field = options.distance_fields.then(|| around.distance_field());
        match &mut meshed.mesh {
            VoxelMesh::Cubes(cubes) => cubes.distance_field = field.flatten(),
            VoxelMesh::Triangles(payload) => {
                payload.distance_field = field.flatten();
                narrow_layer_weights(payload, options);
            }
        }
        meshed
    }))
}

/// The cubes alone of one resident chunk, as [`mesh_voxel_chunk`] has them in
/// a scene that is all cubes or keeps them apart.
pub fn mesh_cubes_in_world(
    world: &VoxelWorld,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
) -> Option<Result<VoxelMesh, MeshError>> {
    let chunk = world.get(coord)?;
    let spec = world.grid();
    let around = Neighbourhood::around(world, &spec, coord);
    let cubes = mesh_cubes_of_chunk(world, &spec, coord, chunk, &around, options);
    Some(cubes.map(|cubes| {
        let field = || around.distance_field();
        let field = options.distance_fields.then(field).flatten();
        let mut mesh = cubes.layered(options);
        match &mut mesh {
            VoxelMesh::Cubes(cubes) => cubes.distance_field = field,
            VoxelMesh::Triangles(payload) => {
                payload.distance_field = field;
                narrow_layer_weights(payload, options);
            }
        }
        mesh
    }))
}

/// [`mesh_voxel_chunk`] as triangles, its cubes before its reconstructed
/// surface.
pub fn mesh_chunk_in_world_with_options(
    world: &VoxelWorld,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
) -> Option<Result<MeshPayload, MeshError>> {
    let meshed = mesh_voxel_chunk(world, coord, options)?;
    Some(meshed.and_then(|MeshedChunk { mesh, smooth }| {
        Ok(match mesh {
            VoxelMesh::Cubes(cubes) if options.cubes_apart() => {
                with_smooth(*cubes, smooth.map(|smooth| *smooth), options)?
            }
            mesh => mesh,
        }
        .into_payload())
    }))
}

/// Narrows a chunk's terrain layer weights to the palette it draws
/// (`terrain_layers::narrow`).
fn narrow_layer_weights(payload: &mut MeshPayload, options: &SurfaceMeshOptions) {
    if let Some(layers) = &options.terrain_layers {
        let (weights, palette) =
            terrain_layers::narrow(layers, std::mem::take(&mut payload.wide_weights));
        payload.layer_weights = weights;
        payload.layer_palette = palette;
    }
}

/// A resident chunk's distance field alone (`distance_field`), from the
/// chunk and its resident neighbours: what [`mesh_voxel_chunk`]
/// publishes with the mesh, for a chunk whose neighbour changed within the
/// field's reach without touching its mesh.
pub fn chunk_distance_field(
    world: &VoxelWorld,
    coord: ChunkCoord,
) -> Option<distance_field::DistanceField> {
    world.get(coord)?;
    Neighbourhood::around(world, &world.grid(), coord).distance_field()
}

/// Voxels an edit reaches into a neighbouring chunk's distance field: the
/// field's reach in its cells, each `size / FIELD_CELLS` voxels; 0 for a
/// chunk size the fields do not cover (`chunk_distance_field`).
pub fn distance_field_reach_voxels(chunk_size: u32) -> u32 {
    if !chunk_size.is_multiple_of(distance_field::FIELD_CELLS as u32) {
        return 0;
    }
    chunk_size / distance_field::FIELD_CELLS as u32 * distance_field::REACH as u32
}

/// A chunk's resident neighbours, resolved once per meshed chunk so the
/// face tests read voxels without a chunk lookup each. Covers the chunk and
/// one chunk beyond it on every side, which holds every voxel within a
/// chunk's extent of the chunk; a voxel past that is treated as absent.
struct Neighbourhood<'a> {
    /// The chunk's origin voxel.
    origin: [i64; 3],
    size: [i64; 3],
    /// By X, Y and Z offset from the chunk, each from -1, X fastest.
    chunks: [Option<&'a VoxelChunk>; 27],
}

impl<'a> Neighbourhood<'a> {
    fn around(world: &'a VoxelWorld, spec: &VoxelGridSpec, coord: ChunkCoord) -> Self {
        let chunks = std::array::from_fn(|index| {
            let offset = |axis: usize| (index / 3_usize.pow(axis as u32)) as i64 % 3 - 1;
            world.get(ChunkCoord::new(
                coord.x + offset(0),
                coord.y + offset(1),
                coord.z + offset(2),
            ))
        });
        Self {
            origin: spec.chunk_origin_voxel(coord).to_array(),
            size: spec.chunk_dims().to_array().map(i64::from),
            chunks,
        }
    }

    /// The chunk's distance field, for chunk sizes its cells tile exactly
    /// (multiples of `FIELD_CELLS` on every axis); the renderer maps the
    /// field onto the chunk's box.
    fn distance_field(&self) -> Option<distance_field::DistanceField> {
        if self
            .size
            .iter()
            .any(|extent| extent % distance_field::FIELD_CELLS as i64 != 0)
        {
            return None;
        }
        Some(distance_field::build(
            |voxel| {
                self.slot(VoxelCoord::new(voxel[0], voxel[1], voxel[2]))
                    .is_some()
            },
            self.origin,
            self.size,
        ))
    }

    /// Put the chunk and the one-cell halo of its resident neighbours in the
    /// mesher's boards, which hold a chunk of its size.
    fn put_cells(&self, boards: &mut binary::Boards, options: &SurfaceMeshOptions) {
        for index in 0..self.chunks.len() {
            self.rows(index, 1, |at, row| boards.put_row(at, row, options));
        }
    }

    /// Whether a reconstructed surface may own a triangle of the chunk. A
    /// dual-contoured one is the chunk's where its own voxels are; a marched
    /// one also where the first solid corner of a cell is a cube of the chunk.
    /// Its cells are `cell` voxels wide.
    fn smooth_reaches(&self, cell: u32, options: &SurfaceMeshOptions) -> bool {
        let centre = self.chunks.len() / 2;
        if self.chunks[centre].is_some_and(|chunk| options.is_reconstructed_in(chunk)) {
            return true;
        }
        let wanted = |value: VoxelValue| {
            let slot = value.material().map(|material| material.raw());
            slot.is_some_and(|slot| !options.is_cube(slot))
        };
        options.uses_mode(SurfaceMode::MarchingCubes)
            && (0..self.chunks.len()).any(|index| {
                let mut holds = false;
                if self.chunks[index].is_some_and(|chunk| chunk.may_hold(wanted)) {
                    self.rows(index, cell, |_, row| {
                        holds = holds || row.runs().any(|(value, _)| wanted(value));
                    });
                }
                holds
            })
    }

    /// [`CubeFaces::touches_smooth`] of the chunk.
    fn cubes_touch_smooth(&self, options: &SurfaceMeshOptions) -> bool {
        let size = self.size.map(|edge| edge as usize);
        binary::with_boards(size, |boards| {
            self.put_cells(boards, options);
            boards.touches_smooth()
        })
    }

    /// The rows of one of the chunks that are within `halo` cells of the middle
    /// one, each with its place in the padded box.
    fn rows(&self, index: usize, halo: u32, mut each: impl FnMut([usize; 3], CellRow<'_>)) {
        // Where a neighbour's cells within the halo are: the first one's
        // place in the padded box, and those cells.
        let [width, height, depth] = self.size.map(|edge| edge as u32);
        let span = |offset: usize, edge: u32| match offset {
            0 => (0, edge - halo..edge),
            1 => (halo as usize, 0..edge),
            _ => ((edge + halo) as usize, 0..halo),
        };
        let Some(chunk) = self.chunks[index] else {
            return;
        };
        let (x, columns) = span(index % 3, width);
        let (y, rows) = span(index / 3 % 3, height);
        let (z, layers) = span(index / 9, depth);
        let columns = columns.start as usize..columns.end as usize;
        for (layer_index, layer) in layers.enumerate() {
            for (row_index, row) in rows.clone().enumerate() {
                each(
                    [x, y + row_index, z + layer_index],
                    chunk.row(row, layer).columns(columns.clone()),
                );
            }
        }
    }

    /// The material slot of a resident voxel, if solid.
    fn slot(&self, voxel: VoxelCoord) -> Option<u16> {
        let mut index = 0;
        let mut local = [0_u32; 3];
        for (axis, value) in voxel.to_array().into_iter().enumerate() {
            let offset = value.checked_sub(self.origin[axis])?;
            let (chunk, within) = if offset < 0 {
                (0, offset.checked_add(self.size[axis])?)
            } else if offset < self.size[axis] {
                (1, offset)
            } else {
                (2, offset - self.size[axis])
            };
            if !(0..self.size[axis]).contains(&within) {
                return None;
            }
            index += chunk * 3_usize.pow(axis as u32);
            local[axis] = within as u32;
        }
        self.chunks[index]?
            .get(LocalVoxelCoord::new(local[0], local[1], local[2]))
            .and_then(|value| value.material())
            .map(|material| material.raw())
    }
}

/// Mesh a chunk's cubes: on bitboards, or, for a chunk
/// whose rows do not fit a word with their halo, cell by cell.
fn mesh_cubes_of_chunk(
    world: &VoxelWorld,
    spec: &VoxelGridSpec,
    coord: ChunkCoord,
    chunk: &VoxelChunk,
    around: &Neighbourhood<'_>,
    options: &SurfaceMeshOptions,
) -> Result<CubeFaces, MeshError> {
    let size = around.size.map(|edge| edge as usize);
    if size.iter().any(|edge| *edge > binary::MAX_EDGE) {
        return mesh_cubes_of_chunk_by_cell(world, spec, coord, chunk, around, options);
    }
    let occlusion = (options.vertex_occlusion > 0.0).then_some(options.vertex_occlusion);
    let (touches_smooth, faces) = binary::with_boards(size, |boards| {
        around.put_cells(boards, options);
        (boards.touches_smooth(), boards.faces(occlusion.is_some()))
    });
    let cubes = CubeFaces::of(
        &faces.quads,
        CubeShape {
            base: [0; 3],
            cell_size: spec.voxel_size(),
            tile_scale: 1.0,
            corner_light: occlusion.map(occlusion::corner_light),
            // A scene's cubes keep one diagonal.
            brighter_diagonal: false,
        },
        around.origin,
        [faces.source_faces, faces.faces_culled],
        SurfaceMeshLimits::default(),
    )?;
    Ok(CubeFaces {
        touches_smooth,
        ..cubes
    })
}

/// The longest edge of a region [`mesh_cube_region`] meshes.
pub const CUBE_REGION_MAX_EDGE: u32 = binary::MAX_EDGE as u32;

/// Mesh the cells of one region of a dense grid of cubes with nothing beyond
/// it, such as a voxel body: its visible faces, merged where slot, state,
/// direction and all four corner shades agree. `None` when it shows no face.
///
/// Positions are from the grid's own origin, and tile coordinates and
/// triangle owners in its cells, so the regions of a grid share one root and
/// their textures run on across them. A region reads one cell around itself
/// (`VoxelBodyEdit::tiles_reading` with a reach of 1 lists those a change
/// touches). A face's two triangles meet along its brighter diagonal, so a
/// shaded corner looks the same in every direction and orientation.
///
/// `options` gives the corner shade's strength, the see-through slots and the
/// limits. An edge above [`CUBE_REGION_MAX_EDGE`] is refused.
pub fn mesh_cube_region(
    cells: &VoxelChunk,
    region: LocalVoxelRegion,
    cell_size: f64,
    options: &SurfaceMeshOptions,
) -> Result<Option<CubeFaces>, MeshError> {
    let (low, size) = (region.min.to_array(), region.size());
    if size.contains(&0) {
        return Ok(None);
    }
    if size.iter().any(|edge| *edge > CUBE_REGION_MAX_EDGE) {
        return Err(MeshError::CoordinateRangeTooLarge);
    }
    let dims = cells.dims().to_array();
    // The region with its halo, inside the grid, and where a cell of it is
    // in the padded box.
    let first = low.map(|edge| edge.saturating_sub(1));
    let end: [u32; 3] = std::array::from_fn(|axis| (low[axis] + size[axis] + 1).min(dims[axis]));
    let padded = |axis: usize, at: u32| (at + 1 - low[axis]) as usize;
    let shaded = options.vertex_occlusion > 0.0;
    let faces = binary::with_boards(size.map(|edge| edge as usize), |boards| {
        for z in first[2]..end[2] {
            for y in first[1]..end[1] {
                boards.put_row(
                    [padded(0, first[0]), padded(1, y), padded(2, z)],
                    cells.row(y, z).columns(first[0] as usize..end[0] as usize),
                    options,
                );
            }
        }
        boards.faces(shaded)
    });
    if faces.quads.is_empty() {
        return Ok(None);
    }
    CubeFaces::of(
        &faces.quads,
        CubeShape {
            base: low.map(|edge| edge as i32),
            cell_size,
            tile_scale: 1.0,
            corner_light: shaded.then(|| occlusion::corner_light(options.vertex_occlusion)),
            brighter_diagonal: shaded,
        },
        [0; 3],
        [faces.source_faces, faces.faces_culled],
        options.limits,
    )
    .map(Some)
}

/// Mesh all of a dense grid of cubes as one mesh, for something that is placed
/// many times over: the faces [`mesh_cube_region`] finds, those of a slot,
/// state and direction in one group. `None` when it shows no face.
///
/// `foot` is the grid point the mesh's origin lies at, in cells from the
/// grid's first. Positions and tile coordinates count from it, and
/// [`CubeFaces::origin`] says where in the grid it is, which places the
/// pictures as a voxel body of the same cells has them.
///
/// A grid with an edge above [`svc_cube_faces::MAX_EDGE`] is refused.
pub fn mesh_cube_grid(
    cells: &VoxelChunk,
    foot: [i32; 3],
    cell_size: f64,
    options: &SurfaceMeshOptions,
) -> Result<Option<CubeFaces>, MeshError> {
    let dims = cells.dims().to_array();
    if dims.iter().any(|edge| *edge > svc_cube_faces::MAX_EDGE) {
        return Err(MeshError::CoordinateRangeTooLarge);
    }
    let regions = |axis: usize| (0..dims[axis]).step_by(CUBE_REGION_MAX_EDGE as usize);
    let mut meshes = Vec::new();
    for z in regions(2) {
        for y in regions(1) {
            for x in regions(0) {
                let low = [x, y, z];
                let [right, top, back] =
                    std::array::from_fn(|axis| (low[axis] + CUBE_REGION_MAX_EDGE).min(dims[axis]));
                let region = LocalVoxelRegion::new(
                    LocalVoxelCoord::new(x, y, z),
                    LocalVoxelCoord::new(right, top, back),
                );
                meshes.extend(mesh_cube_region(cells, region, cell_size, options)?);
            }
        }
    }
    CubeFaces::joined(meshes, foot, options.limits)
}

/// [`mesh_cubes_of_chunk`] cell by cell, for a chunk of any size.
fn mesh_cubes_of_chunk_by_cell(
    world: &VoxelWorld,
    spec: &VoxelGridSpec,
    coord: ChunkCoord,
    chunk: &VoxelChunk,
    around: &Neighbourhood<'_>,
    options: &SurfaceMeshOptions,
) -> Result<CubeFaces, MeshError> {
    let field = occlusion_field(world, spec, options, around.origin, around.size);
    let voxels = chunk.iter();
    mesh_cubes_by_cell(spec, coord, voxels, [0; 3], around, options, field.as_ref())
}

/// The reconstructed surface of one chunk, its terrain layer weights still wide.
fn mesh_smooth_of_chunk(
    world: &VoxelWorld,
    spec: &VoxelGridSpec,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
) -> Result<MeshPayload, MeshError> {
    let min = spec.chunk_origin_voxel(coord).to_array();
    let size = spec.chunk_dims().to_array().map(i64::from);
    let occlusion = occlusion_field(world, spec, options, min, size);
    let owned = OwnedBox {
        coord,
        min,
        size,
        cut_from: [0; 3],
        reach: None,
    };
    reconstructed_box(world, options, owned, occlusion.as_ref())
}

/// Voxels of one chunk whose reconstructed surface is wanted.
#[derive(Clone, Copy)]
struct OwnedBox<'a> {
    coord: ChunkCoord,
    /// The first voxel, absolute, and how many along each axis.
    min: [i64; 3],
    size: [i64; 3],
    /// What the voxels' addresses count from: roughness goes by them.
    cut_from: [i64; 3],
    /// Only what an edit reached of them.
    reach: Option<&'a ChunkReach>,
}

/// The reconstructed surface of a box of a chunk's voxels, from the chunk's
/// origin, its terrain layer weights still wide. Boxes that share a side meet
/// as chunks do.
fn reconstructed_box(
    world: &VoxelWorld,
    options: &SurfaceMeshOptions,
    OwnedBox {
        coord,
        min,
        size,
        cut_from,
        reach,
    }: OwnedBox<'_>,
    occlusion: Option<&occlusion::OcclusionField>,
) -> Result<MeshPayload, MeshError> {
    let spec = world.grid();
    let origin = spec.chunk_origin_voxel(coord).to_array();
    let mut lattice = box_lattice(world, min, size, 1, options.limits)?;
    lattice.cut_from = cut_from;
    if options.ignore_stored_normals {
        lattice.clear_edge_crossings();
    }
    let owner = surface::Owner {
        min,
        max: std::array::from_fn(|axis| min[axis] + size[axis]),
        reach,
    };
    let field = options
        .terrain_layers
        .as_ref()
        .map(|layers| terrain_layers::LayerField::around_chunk(world, &spec, layers, min, size));
    let mut reconstruction = reconstruction(lattice, options, owner)?;
    if reach.is_none() {
        reconstruction.chunk_region = Some((owner.min, owner.max));
    }
    surface::voxel_payload(
        reconstruction,
        options.characters(),
        spec.voxel_size(),
        origin.map(|value| value as f64),
        origin.map(|value| value as f64),
        1.0,
        options.limits,
        field.as_ref(),
        occlusion,
    )
}

/// Mesh the cells of one region of a grid with nothing beyond it, as
/// [`mesh_cube_region`] does, with each material on the surface `options`
/// gives it: what [`mesh_voxel_chunk`] draws of the same
/// voxels in a scene. `None` when nothing of it shows.
///
/// A reconstructed surface lies up to a cell outside its solid cells and reads
/// the densities there, so a grid keeps an empty cell around them. A region
/// reads one cell around itself for the surface, and three when `options`
/// shades corners.
///
/// `address` is the address the grid's first cell had in the scene it came
/// from: a rough surface keeps its shape by it.
pub fn mesh_surface_region(
    cells: &Arc<VoxelChunk>,
    region: LocalVoxelRegion,
    cell_size: f64,
    address: VoxelCoord,
    options: &SurfaceMeshOptions,
) -> Result<Option<VoxelMesh>, MeshError> {
    if options.all_greedy() {
        let cubes = mesh_cube_region(cells, region, cell_size, options)?;
        return Ok(cubes.map(|cubes| VoxelMesh::Cubes(Box::new(cubes))));
    }
    let size = region.size().map(i64::from);
    if size.contains(&0) {
        return Ok(None);
    }
    // The grid is a scene of one chunk.
    let spec = VoxelGridSpec::new(cells.grid_id(), cell_size, cells.dims())
        .ok_or(MeshError::CoordinateRangeTooLarge)?;
    let mut world = VoxelWorld::new(spec);
    let coord = ChunkCoord::new(0, 0, 0);
    world.insert_shared(coord, cells.clone());
    let min = region.min.to_array().map(i64::from);
    let occlusion = occlusion_field(&world, &spec, options, min, size);
    let owned = OwnedBox {
        coord,
        min,
        size,
        cut_from: address.to_array(),
        reach: None,
    };
    let smooth = reconstructed_box(&world, options, owned, occlusion.as_ref())?;
    let within = (region.min.z..region.max.z).flat_map(|z| {
        (region.min.y..region.max.y).flat_map(move |y| {
            let row = (cells.row(y, z)).columns(region.min.x as usize..region.max.x as usize);
            let cell = move |x| LocalVoxelCoord::new(x, y, z);
            (region.min.x..).map(cell).zip(row.iter())
        })
    });
    let mut mesh = if options.uses_mode(SurfaceMode::GreedyCubes) {
        let around = Neighbourhood::around(&world, &spec, coord);
        let (base, field) = (region.min.to_array(), occlusion.as_ref());
        let cubes = mesh_cubes_by_cell(&spec, coord, within, base, &around, options, field)?;
        with_smooth(cubes, Some(smooth), options)?
    } else {
        VoxelMesh::Triangles(Box::new(smooth))
    };
    if let VoxelMesh::Triangles(mesh) = &mut mesh {
        narrow_layer_weights(mesh, options);
    }
    Ok((!mesh.groups().is_empty()).then_some(mesh))
}

/// Mesh one resident chunk's reconstructed materials from a lattice twice as
/// coarse, for drawing it far away: each sample stands for a 2×2×2 block of
/// voxels, solid only where the whole block is (with its smallest density),
/// so the coarse surface lies inside the fine one. Coarse chunks meet each
/// other without seams, as fine ones do; a skirt below every open edge of the
/// surface hides the gaps against a fine neighbour. Positions, tile
/// coordinates and terrain layer weights are in the chunk's voxel units, as
/// for [`mesh_voxel_chunk`]. A scene that keeps cubes apart gets its
/// reconstructed surface alone; in one with terrain layers cube materials keep
/// their full resolution faces. `None` when the chunk is absent, every
/// material is drawn as cubes, or the chunk edge is odd, and where cubes are
/// kept apart when no reconstructed surface reaches the chunk or cubes touch it
/// there ([`CubeFaces::touches_smooth`]).
pub fn mesh_chunk_coarse_in_world(
    world: &VoxelWorld,
    coord: ChunkCoord,
    options: &SurfaceMeshOptions,
) -> Option<Result<MeshPayload, MeshError>> {
    let chunk = world.get(coord)?;
    let spec = world.grid();
    let size = spec.chunk_dims().to_array().map(i64::from);
    if options.all_greedy() || size.iter().any(|edge| edge % 2 != 0) {
        return None;
    }
    let around = Neighbourhood::around(world, &spec, coord);
    if options.cubes_apart()
        && (!around.smooth_reaches(2, options) || around.cubes_touch_smooth(options))
    {
        return None;
    }
    Some((|| {
        let origin = spec.chunk_origin_voxel(coord).to_array();
        let lattice = chunk_lattice(world, coord, 2, options.limits)?.coarsened(options.limits)?;
        let owner = surface::Owner {
            min: origin.map(|value| value / 2),
            max: std::array::from_fn(|axis| (origin[axis] + size[axis]) / 2),
            reach: None,
        };
        // Coarse vertices lie within one coarse cell, two voxels, of the chunk.
        let field = options.terrain_layers.as_ref().map(|layers| {
            terrain_layers::LayerField::around_chunk(
                world,
                &spec,
                layers,
                origin.map(|value| value - 1),
                size.map(|value| value + 2),
            )
        });
        let mut reconstruction = reconstruction(lattice, options, owner)?;
        reconstruction.chunk_region = Some((owner.min, owner.max));
        surface::add_skirts(&mut reconstruction, COARSE_SKIRT_DEPTH);
        // Coarse chunks draw far away: no occlusion.
        let smooth = surface::voxel_payload(
            reconstruction,
            options.characters(),
            spec.voxel_size(),
            origin.map(|value| value as f64),
            origin.map(|value| value as f64),
            2.0,
            options.limits,
            field.as_ref(),
            None,
        )?;
        let mut mesh = smooth;
        if options.uses_mode(SurfaceMode::GreedyCubes) && !options.cubes_apart() {
            let open = SurfaceMeshOptions {
                vertex_occlusion: 0.0,
                ..options.clone()
            };
            let cubes = mesh_cubes_of_chunk(world, &spec, coord, chunk, &around, &open)?;
            mesh = with_smooth(cubes, Some(mesh), options)?.into_payload();
        }
        narrow_layer_weights(&mut mesh, options);
        Ok(mesh)
    })())
}

/// How far a coarse skirt reaches below the surface, in coarse cells: as far
/// as a fine surface can lie from the coarse one.
const COARSE_SKIRT_DEPTH: f64 = 1.0;

/// The samples of one chunk and `halo` voxels of its resident neighbours
/// around it (absent neighbours read as empty), including their densities.
fn chunk_lattice(
    world: &VoxelWorld,
    coord: ChunkCoord,
    halo: i64,
    limits: SurfaceMeshLimits,
) -> Result<surface::Lattice, MeshError> {
    let spec = world.grid();
    box_lattice(
        world,
        spec.chunk_origin_voxel(coord).to_array(),
        spec.chunk_dims().to_array().map(i64::from),
        halo,
        limits,
    )
}

/// [`chunk_lattice`] for the box of `size` voxels from `origin`.
fn box_lattice(
    world: &VoxelWorld,
    origin: [i64; 3],
    size: [i64; 3],
    halo: i64,
    limits: SurfaceMeshLimits,
) -> Result<surface::Lattice, MeshError> {
    let spec = world.grid();
    let mut low = [0_i64; 3];
    for axis in 0..3 {
        origin[axis]
            .checked_add(size[axis] + halo)
            .ok_or(MeshError::CoordinateRangeTooLarge)?;
        low[axis] = origin[axis]
            .checked_sub(halo)
            .ok_or(MeshError::CoordinateRangeTooLarge)?;
    }
    let dims = size.map(|value| (value + 2 * halo) as usize);
    let mut lattice = surface::Lattice::voxels(low, dims, limits)?;
    let last: [i64; 3] = std::array::from_fn(|axis| low[axis] + dims[axis] as i64 - 1);
    let first_chunk = spec.voxel_to_chunk(VoxelCoord::new(low[0], low[1], low[2]));
    let last_chunk = spec.voxel_to_chunk(VoxelCoord::new(last[0], last[1], last[2]));
    let extent = spec.chunk_dims().to_array().map(i64::from);
    for cz in first_chunk.z..=last_chunk.z {
        for cy in first_chunk.y..=last_chunk.y {
            for cx in first_chunk.x..=last_chunk.x {
                let coord = ChunkCoord::new(cx, cy, cz);
                let Some(source) = world.get(coord) else {
                    continue;
                };
                let chunk_origin = spec.chunk_origin_voxel(coord).to_array();
                let from: [u32; 3] = std::array::from_fn(|axis| {
                    (low[axis].max(chunk_origin[axis]) - chunk_origin[axis]) as u32
                });
                let to: [u32; 3] = std::array::from_fn(|axis| {
                    ((last[axis] + 1).min(chunk_origin[axis] + extent[axis]) - chunk_origin[axis])
                        as u32
                });
                let global = |local: LocalVoxelCoord| {
                    [
                        chunk_origin[0] + i64::from(local.x),
                        chunk_origin[1] + i64::from(local.y),
                        chunk_origin[2] + i64::from(local.z),
                    ]
                };
                for z in from[2]..to[2] {
                    for y in from[1]..to[1] {
                        for x in from[0]..to[0] {
                            let local = LocalVoxelCoord::new(x, y, z);
                            let value = source.get(local).expect("local within chunk");
                            let density = source.density(local).expect("local within chunk");
                            lattice.set_voxel(
                                global(local),
                                value.material().map(|material| material.raw()),
                                density,
                            );
                        }
                    }
                }
                // Crossing normals are stored by the edge's lower voxel; every
                // chunk meshing an edge reads the same one.
                source.edge_crossings_within(from, to, |local, axis, crossing| {
                    lattice.set_edge_crossing(global(local), axis, crossing.at, crossing.normal);
                });
            }
        }
    }
    Ok(lattice)
}

/// Cubes and the reconstructed surface beside them as one mesh.
fn with_smooth(
    mut cubes: CubeFaces,
    smooth: Option<MeshPayload>,
    options: &SurfaceMeshOptions,
) -> Result<VoxelMesh, MeshError> {
    let Some(smooth) = smooth.filter(|smooth| !smooth.indices.is_empty()) else {
        cubes.surface_mode = options.mode;
        cubes.stats.surface_mode = options.mode;
        return Ok(cubes.layered(options));
    };
    let cubes = cubes.layered(options).into_payload();
    let merged = merge_payloads(cubes, smooth, options.mode, options.limits)?;
    Ok(VoxelMesh::Triangles(Box::new(merged)))
}

/// The faces of those of a chunk's `voxels` that are cubes, cell by cell.
fn mesh_cubes_by_cell(
    spec: &VoxelGridSpec,
    coord: ChunkCoord,
    voxels: impl Iterator<Item = (LocalVoxelCoord, VoxelValue)>,
    base: [u32; 3],
    around: &Neighbourhood<'_>,
    options: &SurfaceMeshOptions,
    occlusion: Option<&occlusion::OcclusionField>,
) -> Result<CubeFaces, MeshError> {
    mesh_core(
        spec,
        coord,
        voxels,
        base,
        |slot| options.is_cube(slot),
        |slot, voxel, dir| {
            around.slot(voxel).is_some_and(|n| {
                options.hides(slot, n)
                    && (options.is_cube(n)
                        || reconstructed_surface_covers(around, options, slot, voxel, dir))
            })
        },
        occlusion,
    )
}

/// Whether a non-occluding cube's face toward a reconstructed solid at
/// `voxel` (in direction `dir`) can go: the rule of
/// `TypedBoards::covered_by_smooth`, cell by cell. Occluding cubes keep their
/// faces: no reconstructed surface meets them.
fn reconstructed_surface_covers(
    around: &Neighbourhood<'_>,
    options: &SurfaceMeshOptions,
    slot: u16,
    voxel: VoxelCoord,
    dir: Direction6,
) -> bool {
    if !options.non_occluding.contains(&slot) {
        return false;
    }
    // Only dual contouring places Blocky vertices on the block's planes;
    // marching cubes interpolates its crossings whatever the placement, so a
    // marching bank is no exact block.
    let block = |slot: u16| options.surface(slot).draws_exact_blocks();
    if around.slot(voxel).is_some_and(block) {
        return true;
    }
    let normal = dir.offset();
    let [first, second] = match normal.iter().position(|&axis| axis != 0) {
        Some(0) => [[0, 1, 0], [0, 0, 1]],
        Some(1) => [[1, 0, 0], [0, 0, 1]],
        _ => [[1, 0, 0], [0, 1, 0]],
    };
    (-1..=1_i64).all(|a| {
        (-1..=1_i64).all(|b| {
            let beside = VoxelCoord::new(
                voxel.x + a * first[0] + b * second[0],
                voxel.y + a * first[1] + b * second[1],
                voxel.z + a * first[2] + b * second[2],
            );
            around.slot(beside).is_some_and(|n| options.hides(slot, n))
        })
    })
}

/// Gives each cube face vertex all of its slot's layer weight: cube faces
/// keep their block look.
fn cube_layer_weights(cubes: &mut MeshPayload, layers: &TerrainLayers) {
    let width = layers.width();
    let mut weights = vec![0.0; cubes.positions.len() / 3 * width];
    let unowned = layers.outside();
    for vertex in weights.chunks_exact_mut(width) {
        vertex.copy_from_slice(&unowned[..width]);
    }
    for group in &cubes.groups {
        let range = group.start as usize..(group.start + group.count) as usize;
        let one_hot = layers.one_hot(group.material_slot);
        for &vertex in &cubes.indices[range] {
            let at = vertex as usize * width;
            weights[at..at + width].copy_from_slice(&one_hot[..width]);
        }
    }
    cubes.wide_weights = weights;
}

/// Core mesher: `hides(slot, world_voxel, dir)` answers whether a voxel hides
/// the face a `slot` voxel shows it in direction `dir`. The chunk's `voxels`
/// of `include`d materials, none before `base`, drive emission.
fn mesh_core(
    spec: &VoxelGridSpec,
    coord: ChunkCoord,
    voxels: impl Iterator<Item = (LocalVoxelCoord, VoxelValue)>,
    base: [u32; 3],
    include: impl Fn(u16) -> bool,
    hides: impl Fn(u16, VoxelCoord, Direction6) -> bool,
    occlusion: Option<&occlusion::OcclusionField>,
) -> Result<CubeFaces, MeshError> {
    // Collect visible faces in deterministic order, with culling stats.
    let mut faces: Vec<Face> = Vec::new();
    let mut faces_culled = 0u32;
    for (local, value) in voxels {
        let Some(material) = value.material() else {
            continue;
        };
        if !include(material.raw()) {
            continue;
        }
        let world_voxel = spec.chunk_local_to_voxel(coord, local);
        let local = local.to_array();
        let coordinate = std::array::from_fn(|axis| i64::from(local[axis] - base[axis]));
        for dir in Direction6::ALL {
            if hides(material.raw(), world_voxel.neighbor(dir), dir) {
                faces_culled += 1;
            } else {
                faces.push(Face {
                    state: value.state().plain().raw(),
                    slot: material.raw(),
                    coordinate,
                    dir,
                    occlusion: occlusion.map_or(OPEN_CORNERS, |field| {
                        field.cube_corner_levels(world_voxel, dir)
                    }),
                });
            }
        }
    }

    let source_faces = faces.len() as u32;
    CubeFaces::of(
        &greedy_merge_faces(faces)?,
        CubeShape {
            base: base.map(|cell| cell as i32),
            cell_size: spec.voxel_size(),
            tile_scale: 1.0,
            corner_light: occlusion.map(|field| occlusion::corner_light(field.strength())),
            brighter_diagonal: false,
        },
        spec.chunk_origin_voxel(coord).to_array(),
        [source_faces, faces_culled],
        SurfaceMeshLimits::default(),
    )
}

#[cfg(test)]
#[path = "../tests/support/cells.rs"]
mod cells;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::{mesh_cells, mesh_chunk, MeshVoxelCell};
    use core_space::{ChunkDims, GridId, LocalVoxelCoord};
    use core_voxel::VoxelValue;
    use texture_mapping::{project_voxel_surface_tile_corners, repeat_voxel_tile_coordinate};

    fn spec() -> VoxelGridSpec {
        VoxelGridSpec::new(GridId::new(0), 1.0, ChunkDims::cubic(4).unwrap()).unwrap()
    }

    fn chunk_with(solids: &[(LocalVoxelCoord, u16)]) -> VoxelChunk {
        let mut c = VoxelChunk::from_spec(&spec());
        for &(loc, m) in solids {
            c.set(loc, VoxelValue::solid_raw(m)).unwrap();
        }
        c
    }

    fn l(x: u32, y: u32, z: u32) -> LocalVoxelCoord {
        LocalVoxelCoord::new(x, y, z)
    }

    fn mesh_cubes(cell_size: f64, cells: &[MeshVoxelCell]) -> MeshPayload {
        mesh_cells(cell_size, cells, SurfaceMeshOptions::default()).unwrap()
    }

    fn mesh_chunk_cubes(coord: ChunkCoord, chunk: &VoxelChunk) -> MeshPayload {
        mesh_chunk(&spec(), coord, chunk, &SurfaceMeshOptions::default()).unwrap()
    }

    impl MeshPayload {
        /// A deterministic, human-readable dump for golden fixtures.
        fn to_fixture_string(&self) -> String {
            use core::fmt::Write;
            let mut s = String::new();
            let st = self.stats;
            let _ = writeln!(
                s,
                "mesh v={} i={} quads={} emitted={} source={} culled={}",
                st.vertices,
                st.indices,
                st.quads,
                st.faces_emitted,
                st.source_faces,
                st.faces_culled
            );
            let _ = writeln!(
                s,
                "bounds min={:?} max={:?}",
                self.bounds.min, self.bounds.max
            );
            for g in &self.groups {
                if let Some(direction) = g.direction {
                    let _ = writeln!(
                        s,
                        "group slot={} direction={direction:?} start={} count={}",
                        g.material_slot, g.start, g.count
                    );
                } else {
                    let _ = writeln!(
                        s,
                        "group slot={} start={} count={}",
                        g.material_slot, g.start, g.count
                    );
                }
            }
            for (i, p) in self.positions.as_chunks::<3>().0.iter().enumerate() {
                let n = &self.normals[i * 3..i * 3 + 3];
                let _ = writeln!(s, "v{i} pos={:?} nrm={:?}", p, n);
            }
            for (t, tri) in self.indices.as_chunks::<3>().0.iter().enumerate() {
                let _ = writeln!(s, "t{t} {} {} {}", tri[0], tri[1], tri[2]);
            }
            s
        }
    }

    #[test]
    fn single_voxel_emits_six_faces() {
        let c = chunk_with(&[(l(1, 1, 1), 1)]);
        let m = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        assert_eq!(m.stats.quads, 6);
        assert_eq!(m.stats.source_faces, 6);
        assert_eq!(m.stats.vertices, 24);
        assert_eq!(m.stats.indices, 36);
        assert_eq!(m.stats.faces_culled, 0);
        assert_eq!(m.groups.len(), 6);
        assert!(m
            .groups
            .iter()
            .all(|group| group.material_slot == 1 && group.count == 6));
        assert_eq!(
            m.groups
                .iter()
                .filter_map(|group| group.direction)
                .collect::<BTreeSet<_>>(),
            Direction6::ALL.into_iter().collect()
        );
    }

    #[test]
    fn emitted_winding_matches_emitted_normal() {
        let c = chunk_with(&[(l(1, 1, 1), 1), (l(2, 1, 1), 1)]);
        let m = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        for tri in m.indices.as_chunks::<3>().0.iter() {
            let p: Vec<[f32; 3]> = tri
                .iter()
                .map(|&i| {
                    let i = i as usize * 3;
                    [m.positions[i], m.positions[i + 1], m.positions[i + 2]]
                })
                .collect();
            let gn = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            let i0 = tri[0] as usize * 3;
            let sn = [m.normals[i0], m.normals[i0 + 1], m.normals[i0 + 2]];
            assert!(
                dot(gn, sn) > 0.0,
                "winding/normal mismatch: gn={gn:?} sn={sn:?}"
            );
        }
    }

    fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }
    fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }
    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    #[test]
    fn two_adjacent_voxels_cull_the_shared_face() {
        let c = chunk_with(&[(l(1, 1, 1), 1), (l(2, 1, 1), 1)]);
        let m = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        // 12 potential faces, 2 shared faces culled, and the remaining ten
        // source faces merge into the six rectangles of one cuboid.
        assert_eq!(m.stats.quads, 6);
        assert_eq!(m.stats.source_faces, 10);
        assert_eq!(m.stats.faces_culled, 2);
    }

    #[test]
    fn full_solid_chunk_emits_only_the_exterior_shell() {
        let c = VoxelChunk::filled(spec().id(), spec().chunk_dims(), VoxelValue::solid_raw(1));
        let m = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        assert_eq!(m.stats.quads, 6);
        assert_eq!(m.stats.source_faces, 6 * 4 * 4);
        assert_eq!(m.bounds.min, [0.0; 3]);
        assert_eq!(m.bounds.max, [4.0; 3]);
    }

    #[test]
    fn faces_are_grouped_by_material_slot_and_direction() {
        let c = chunk_with(&[(l(0, 0, 0), 3), (l(2, 2, 2), 1)]);
        let m = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        assert_eq!(m.groups.len(), 12);
        assert_eq!(
            m.groups
                .iter()
                .map(|group| (group.material_slot, group.direction))
                .collect::<BTreeSet<_>>(),
            Direction6::ALL
                .into_iter()
                .flat_map(|direction| [(1, Some(direction)), (3, Some(direction))])
                .collect()
        );
        assert_eq!(
            m.groups.iter().map(|g| g.count).sum::<u32>(),
            m.stats.indices
        );
    }

    #[test]
    fn meshing_is_deterministic() {
        let c = chunk_with(&[(l(1, 1, 1), 1), (l(2, 1, 1), 2), (l(0, 3, 0), 1)]);
        let a = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        let b = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        assert_eq!(a, b);
    }

    #[test]
    fn neighbor_chunk_culls_border_faces() {
        let mut world = VoxelWorld::new(spec());
        let mut c0 = VoxelChunk::from_spec(&spec());
        c0.set(l(3, 0, 0), VoxelValue::solid_raw(1)).unwrap(); // +X border of chunk 0
        let mut c1 = VoxelChunk::from_spec(&spec());
        c1.set(l(0, 0, 0), VoxelValue::solid_raw(1)).unwrap(); // -X border of chunk 1
        world.insert(ChunkCoord::new(0, 0, 0), c0);
        world.insert(ChunkCoord::new(1, 0, 0), c1);

        let with_neighbor = mesh_chunk_in_world_with_options(
            &world,
            ChunkCoord::new(0, 0, 0),
            &SurfaceMeshOptions::default(),
        )
        .unwrap()
        .unwrap();
        // The +X face is culled by the neighbour → 5 faces (vs 6 standalone).
        assert_eq!(with_neighbor.stats.quads, 5);
        assert_eq!(with_neighbor.stats.faces_culled, 1);
    }

    #[test]
    fn empty_chunk_meshes_to_nothing() {
        let c = VoxelChunk::from_spec(&spec());
        let m = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        assert_eq!(m.stats.quads, 0);
        assert!(m.positions.is_empty() && m.indices.is_empty() && m.groups.is_empty());
        assert_eq!(
            m.bounds,
            MeshBounds {
                min: [0.0; 3],
                max: [0.0; 3]
            }
        );
    }

    #[test]
    fn two_voxel_line_matches_committed_golden() {
        // The named golden fixture; regenerate intentionally if the mesher changes.
        let c = chunk_with(&[(l(0, 0, 0), 1), (l(1, 0, 0), 1)]);
        let m = mesh_chunk_cubes(ChunkCoord::ORIGIN, &c);
        let golden = include_str!("../../../../fixtures/voxel-mesh/two-voxel-line.mesh.txt");
        assert_eq!(m.to_fixture_string(), golden);
    }

    fn reconstructed(mode: SurfaceMode, cells: &[MeshVoxelCell]) -> MeshPayload {
        mesh_cells(
            1.0,
            cells,
            SurfaceMeshOptions {
                mode,
                ..SurfaceMeshOptions::default()
            },
        )
        .unwrap()
    }

    fn assert_valid_reconstructed(mesh: &MeshPayload, mode: SurfaceMode) {
        assert_eq!(mesh.surface_mode, mode);
        assert_eq!(mesh.stats.surface_mode, mode);
        assert_eq!(
            mesh.tile_coordinates.len(),
            mesh.stats.vertices as usize * 2
        );
        assert_eq!(mesh.triangle_owners.len(), mesh.indices.len() / 3);
        assert_eq!(mesh.positions.len(), mesh.stats.vertices as usize * 3);
        assert_eq!(mesh.normals.len(), mesh.stats.vertices as usize * 3);
        assert_eq!(mesh.indices.len(), mesh.stats.indices as usize);
        assert_eq!(mesh.indices.len() % 3, 0);
        assert!(mesh.positions.iter().all(|value| value.is_finite()));
        assert!(mesh.normals.iter().all(|value| value.is_finite()));
        assert!(mesh
            .indices
            .iter()
            .all(|index| *index < mesh.stats.vertices));
        assert_eq!(
            mesh.groups.iter().map(|group| group.count).sum::<u32>(),
            mesh.stats.indices
        );
        for normal in mesh.normals.as_chunks::<3>().0.iter() {
            let length =
                (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
            assert!((length - 1.0).abs() < 1.0e-4, "normal={normal:?}");
        }
    }

    fn scalar_samples(
        dimensions: [usize; 3],
        mut value: impl FnMut(usize, usize, usize) -> f32,
    ) -> Vec<f32> {
        let mut samples = Vec::with_capacity(dimensions.into_iter().product());
        for z in 0..dimensions[2] {
            for y in 0..dimensions[1] {
                for x in 0..dimensions[0] {
                    samples.push(value(x, y, z));
                }
            }
        }
        samples
    }

    #[test]
    fn scalar_samples_interpolate_nonbinary_sloped_planes_at_the_crossing() {
        let mesh = mesh_scalar_samples(
            [0.0; 3],
            1.0,
            [3, 3, 3],
            &scalar_samples([3, 3, 3], |x, _, _| x as f32 - 0.25),
            0.0,
            SurfaceMeshLimits::default(),
        )
        .unwrap();

        assert_eq!(mesh.surface_mode, SurfaceMode::DualContouring);
        assert_eq!(mesh.groups.len(), 1);
        assert_eq!(mesh.groups[0].material_slot, 0);
        assert_eq!(mesh.groups[0].direction, None);
        assert_eq!(mesh.indices.len(), 6);
        for point in mesh.positions.as_chunks::<3>().0 {
            assert!((point[0] - 0.25).abs() < 1.0e-5, "point={point:?}");
        }
    }

    #[test]
    fn scalar_sample_origin_and_spacing_are_applied_to_output_positions() {
        let mesh = mesh_scalar_samples(
            [10.0, -4.0, 2.0],
            2.0,
            [3, 3, 3],
            &scalar_samples([3, 3, 3], |x, _, _| x as f32 - 0.25),
            0.0,
            SurfaceMeshLimits::default(),
        )
        .unwrap();

        for point in mesh.positions.as_chunks::<3>().0 {
            assert!((point[0] - 10.5).abs() < 1.0e-5, "point={point:?}");
        }
    }

    #[test]
    fn scalar_sphere_is_closed_and_topologically_outward() {
        let dimensions = [5, 5, 5];
        let samples = scalar_samples(dimensions, |x, y, z| {
            let dx = x as f32 - 2.0;
            let dy = y as f32 - 2.0;
            let dz = z as f32 - 2.0;
            (dx * dx + dy * dy + dz * dz).sqrt() - 1.6
        });
        let mesh = mesh_scalar_samples(
            [0.0; 3],
            1.0,
            dimensions,
            &samples,
            0.0,
            SurfaceMeshLimits::default(),
        )
        .unwrap();

        let mut edge_uses = BTreeMap::<(u32, u32), u32>::new();
        for triangle in mesh.indices.as_chunks::<3>().0 {
            for (left, right) in [
                (triangle[0], triangle[1]),
                (triangle[1], triangle[2]),
                (triangle[2], triangle[0]),
            ] {
                *edge_uses
                    .entry((left.min(right), left.max(right)))
                    .or_default() += 1;
            }
            let point = |index: u32| -> [f32; 3] {
                let offset = index as usize * 3;
                [
                    mesh.positions[offset],
                    mesh.positions[offset + 1],
                    mesh.positions[offset + 2],
                ]
            };
            let a = point(triangle[0]);
            let b = point(triangle[1]);
            let c = point(triangle[2]);
            let centroid = [
                (a[0] + b[0] + c[0]) / 3.0 - 2.0,
                (a[1] + b[1] + c[1]) / 3.0 - 2.0,
                (a[2] + b[2] + c[2]) / 3.0 - 2.0,
            ];
            assert!(dot(cross(sub(b, a), sub(c, a)), centroid) > 0.0);
        }
        assert!(!edge_uses.is_empty());
        assert!(edge_uses.values().all(|uses| *uses == 2));
    }

    #[test]
    fn scalar_boundary_crossings_remain_open_without_a_cap() {
        let mesh = mesh_scalar_samples(
            [0.0; 3],
            1.0,
            [3, 3, 3],
            &scalar_samples([3, 3, 3], |x, _, _| x as f32 - 0.25),
            0.0,
            SurfaceMeshLimits::default(),
        )
        .unwrap();

        let mut edge_uses = BTreeMap::<(u32, u32), u32>::new();
        for triangle in mesh.indices.as_chunks::<3>().0 {
            for (left, right) in [
                (triangle[0], triangle[1]),
                (triangle[1], triangle[2]),
                (triangle[2], triangle[0]),
            ] {
                *edge_uses
                    .entry((left.min(right), left.max(right)))
                    .or_default() += 1;
            }
        }
        assert!(edge_uses.values().any(|uses| *uses == 1));
    }

    #[test]
    fn scalar_sample_input_rejects_invalid_shape_values_and_limits() {
        assert!(matches!(
            mesh_scalar_samples(
                [0.0; 3],
                1.0,
                [1, 2, 2],
                &[],
                0.0,
                SurfaceMeshLimits::default()
            ),
            Err(MeshError::InvalidSampleDimensions { .. })
        ));
        assert!(matches!(
            mesh_scalar_samples(
                [0.0; 3],
                1.0,
                [2, 2, 2],
                &[0.0; 7],
                0.0,
                SurfaceMeshLimits::default()
            ),
            Err(MeshError::InvalidSampleCount {
                expected: 8,
                actual: 7
            })
        ));
        assert!(matches!(
            mesh_scalar_samples(
                [f64::NAN, 0.0, 0.0],
                1.0,
                [2, 2, 2],
                &[0.0; 8],
                0.0,
                SurfaceMeshLimits::default()
            ),
            Err(MeshError::InvalidScalarOrigin)
        ));
        assert!(matches!(
            mesh_scalar_samples(
                [0.0; 3],
                f64::NAN,
                [2, 2, 2],
                &[0.0; 8],
                0.0,
                SurfaceMeshLimits::default()
            ),
            Err(MeshError::InvalidCellSize)
        ));
        assert!(matches!(
            mesh_scalar_samples(
                [0.0; 3],
                1.0,
                [2, 2, 2],
                &[0.0; 8],
                f32::INFINITY,
                SurfaceMeshLimits::default()
            ),
            Err(MeshError::InvalidIsovalue)
        ));
        assert!(matches!(
            mesh_scalar_samples(
                [0.0; 3],
                1.0,
                [2, 2, 2],
                &[0.0; 8],
                0.0,
                SurfaceMeshLimits {
                    max_sampled_cells: 0,
                    ..SurfaceMeshLimits::default()
                },
            ),
            Err(MeshError::TooManySampledCells { cells: 1, limit: 0 })
        ));
    }

    fn fixture_hash(mesh: &MeshPayload) -> String {
        // FNV-1a keeps this regression fingerprint dependency-free and makes
        // the exact checked bytes visible through `to_fixture_string`.
        let fixture = format!("mode={:?}\n{}", mesh.surface_mode, mesh.to_fixture_string());
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in fixture.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    #[test]
    fn every_surface_mode_matches_its_committed_golden_hash() {
        let cells = [
            MeshVoxelCell {
                coordinate: [0, 0, 0],
                material_slot: 2,
            },
            MeshVoxelCell {
                coordinate: [1, 0, 0],
                material_slot: 1,
            },
            MeshVoxelCell {
                coordinate: [1, 1, 0],
                material_slot: 1,
            },
            MeshVoxelCell {
                coordinate: [1, 1, 1],
                material_slot: 3,
            },
        ];
        let actual = [
            fixture_hash(&reconstructed(SurfaceMode::GreedyCubes, &cells)),
            fixture_hash(&reconstructed(SurfaceMode::MarchingCubes, &cells)),
            fixture_hash(&reconstructed(SurfaceMode::DualContouring, &cells)),
        ];
        assert_eq!(
            actual,
            ["824508ac67d6e268", "5c33d0d3f66e8374", "ef2eb49eaae203b9"]
        );
    }

    #[test]
    fn reconstructed_modes_are_deterministic_for_adversarial_voxel_topologies() {
        let fixtures = [
            vec![MeshVoxelCell {
                coordinate: [-2, 3, -1],
                material_slot: 1,
            }],
            vec![
                MeshVoxelCell {
                    coordinate: [0, 0, 0],
                    material_slot: 1,
                },
                MeshVoxelCell {
                    coordinate: [1, 1, 1],
                    material_slot: 2,
                },
            ],
            (0..4)
                .flat_map(|x| {
                    (0..4).filter_map(move |z| {
                        (x != 1 || z != 1).then_some(MeshVoxelCell {
                            coordinate: [x, 0, z],
                            material_slot: if x < 2 { 3 } else { 4 },
                        })
                    })
                })
                .collect(),
            (0..3)
                .flat_map(|x| {
                    (0..3).flat_map(move |y| {
                        (0..3).filter_map(move |z| {
                            (x == 0 || x == 2 || y == 0 || y == 2 || z == 0 || z == 2).then_some(
                                MeshVoxelCell {
                                    coordinate: [x, y, z],
                                    material_slot: 5,
                                },
                            )
                        })
                    })
                })
                .collect(),
            vec![
                MeshVoxelCell {
                    coordinate: [-3, 0, 0],
                    material_slot: 6,
                },
                MeshVoxelCell {
                    coordinate: [3, 0, 0],
                    material_slot: 7,
                },
            ],
        ];
        for mode in [SurfaceMode::MarchingCubes, SurfaceMode::DualContouring] {
            for cells in &fixtures {
                let first = reconstructed(mode, cells);
                let mut reversed = cells.clone();
                reversed.reverse();
                let second = reconstructed(mode, &reversed);
                assert_eq!(first, second, "mode={mode:?} cells={cells:?}");
                assert_valid_reconstructed(&first, mode);
            }
        }
    }

    #[test]
    fn marching_cubes_exercises_every_binary_cube_case_without_invalid_geometry() {
        for case in 0_u16..=255 {
            let cells = (0..8)
                .filter(|corner| case & (1 << corner) != 0)
                .map(|corner| MeshVoxelCell {
                    coordinate: [
                        i64::from((corner == 1 || corner == 2 || corner == 5 || corner == 6) as u8),
                        i64::from((corner == 2 || corner == 3 || corner == 6 || corner == 7) as u8),
                        i64::from((corner >= 4) as u8),
                    ],
                    material_slot: 1,
                })
                .collect::<Vec<_>>();
            let mesh = reconstructed(SurfaceMode::MarchingCubes, &cells);
            assert_valid_reconstructed(&mesh, SurfaceMode::MarchingCubes);
        }
    }

    #[test]
    fn reconstructed_quotas_reject_prospectively() {
        let cells = [
            MeshVoxelCell {
                coordinate: [0, 0, 0],
                material_slot: 1,
            },
            MeshVoxelCell {
                coordinate: [100, 100, 100],
                material_slot: 1,
            },
        ];
        let error = mesh_cells(
            1.0,
            &cells,
            SurfaceMeshOptions {
                mode: SurfaceMode::DualContouring,
                limits: SurfaceMeshLimits {
                    max_sampled_cells: 1_000,
                    ..SurfaceMeshLimits::default()
                },
                ..SurfaceMeshOptions::default()
            },
        )
        .unwrap_err();
        assert!(matches!(error, MeshError::TooManySampledCells { .. }));

        let error = mesh_cells(
            1.0,
            &cells[..1],
            SurfaceMeshOptions {
                mode: SurfaceMode::MarchingCubes,
                limits: SurfaceMeshLimits {
                    max_vertices: 1,
                    ..SurfaceMeshLimits::default()
                },
                ..SurfaceMeshOptions::default()
            },
        )
        .unwrap_err();
        assert!(matches!(error, MeshError::TooManyVertices { .. }));
    }

    fn triangle_positions(mesh: &MeshPayload, translation: [f32; 3]) -> Vec<Vec<[i32; 3]>> {
        let mut triangles = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| {
                let mut points = triangle
                    .iter()
                    .map(|index| {
                        let offset = *index as usize * 3;
                        std::array::from_fn(|axis| {
                            ((mesh.positions[offset + axis] + translation[axis]) * 1_000_000.0)
                                .round() as i32
                        })
                    })
                    .collect::<Vec<_>>();
                points.sort_unstable();
                points
            })
            .collect::<Vec<_>>();
        triangles.sort_unstable();
        triangles
    }

    #[test]
    fn reconstructed_world_chunks_match_one_global_surface_without_seam_cracks() {
        let mut world = VoxelWorld::new(spec());
        let mut left = VoxelChunk::from_spec(&spec());
        left.set(l(3, 1, 1), VoxelValue::solid_raw(1)).unwrap();
        let mut right = VoxelChunk::from_spec(&spec());
        right.set(l(0, 1, 1), VoxelValue::solid_raw(1)).unwrap();
        world.insert(ChunkCoord::new(0, 0, 0), left);
        world.insert(ChunkCoord::new(1, 0, 0), right);

        let global_cells = [
            MeshVoxelCell {
                coordinate: [3, 1, 1],
                material_slot: 1,
            },
            MeshVoxelCell {
                coordinate: [4, 1, 1],
                material_slot: 1,
            },
        ];
        for mode in [SurfaceMode::MarchingCubes, SurfaceMode::DualContouring] {
            let options = SurfaceMeshOptions {
                mode,
                ..SurfaceMeshOptions::default()
            };
            let global = mesh_cells(1.0, &global_cells, options.clone()).unwrap();
            let left = mesh_chunk_in_world_with_options(&world, ChunkCoord::new(0, 0, 0), &options)
                .unwrap()
                .unwrap();
            let right =
                mesh_chunk_in_world_with_options(&world, ChunkCoord::new(1, 0, 0), &options)
                    .unwrap()
                    .unwrap();
            let mut partitioned = triangle_positions(&left, [0.0; 3]);
            partitioned.extend(triangle_positions(&right, [4.0, 0.0, 0.0]));
            partitioned.sort_unstable();
            assert_eq!(
                partitioned,
                triangle_positions(&global, [0.0; 3]),
                "mode={mode:?}"
            );
        }
    }

    #[test]
    fn greedy_rectangles_preserve_exact_material_surface_with_holes_and_relief() {
        let mut cells = Vec::new();
        for y in 0..3 {
            for x in 0..3 {
                if [x, y] != [1, 1] {
                    cells.push(MeshVoxelCell {
                        coordinate: [x, y, 0],
                        material_slot: 1,
                    });
                }
            }
        }
        cells.extend([
            MeshVoxelCell {
                coordinate: [0, 0, 1],
                material_slot: 1,
            },
            MeshVoxelCell {
                coordinate: [4, 0, 0],
                material_slot: 2,
            },
            MeshVoxelCell {
                coordinate: [4, 1, 0],
                material_slot: 2,
            },
        ]);

        let faces = visible_faces(&cells);
        let quads = greedy_merge_faces(faces.iter().copied().collect()).unwrap();
        assert_eq!(expand_quads(&quads), faces);
        assert!(
            quads.len() < faces.len(),
            "the fixture must exercise actual merging"
        );
        assert!(quads.iter().any(|quad| quad.slot == 1));
        assert!(quads.iter().any(|quad| quad.slot == 2));

        let mesh = mesh_cubes(1.0, &cells);
        assert_eq!(mesh.stats.source_faces as usize, faces.len());
        assert_eq!(mesh.stats.quads as usize, quads.len());
        assert_eq!(mesh.bounds.min, [0.0, 0.0, 0.0]);
        assert_eq!(mesh.bounds.max, [5.0, 3.0, 2.0]);
    }

    #[test]
    fn a_plane_merges_the_same_on_its_grid_as_on_its_cell_set() {
        // Deterministic patterns: holes, ragged rows and isolated cells, on
        // a compact grid and spread far enough apart to take the set path.
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        for spread in [1_i64, 1 << 20] {
            for density in [2_u64, 5, 9] {
                let mut cells: Vec<(i64, i64)> = (0..24_i64)
                    .flat_map(|v| (0..24_i64).map(move |u| (v, u)))
                    .filter(|_| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        state % 10 < density
                    })
                    .map(|(v, u)| (v * spread, u - 12))
                    .collect();
                cells.sort_unstable();
                let rectangles = plane_rectangles(&cells).unwrap();
                assert_eq!(
                    rectangles,
                    sparse_plane_rectangles(cells.iter().copied().collect()).unwrap()
                );
                let covered: usize = rectangles
                    .iter()
                    .map(|[_, _, u_length, v_length]| (u_length * v_length) as usize)
                    .sum();
                assert_eq!(covered, cells.len());
            }
        }
    }

    #[test]
    fn broad_same_material_wall_collapses_without_weakening_source_face_accounting() {
        let cells = (0..32)
            .flat_map(|y| {
                (0..48).map(move |x| MeshVoxelCell {
                    coordinate: [x, y, 0],
                    material_slot: 7,
                })
            })
            .collect::<Vec<_>>();
        let mesh = mesh_cubes(0.25, &cells);

        assert_eq!(mesh.stats.source_faces, 3_232);
        assert_eq!(mesh.stats.quads, 6);
        assert_eq!(mesh.stats.vertices, 24);
        assert_eq!(mesh.bounds.max, [12.0, 8.0, 0.25]);
    }

    #[test]
    fn texture_mapping_spike_preserves_greedy_geometry_for_rectangles_and_material_borders() {
        let cases = [(1_i64, 1_i64, 6_u32, 6_u32), (7, 1, 30, 6), (5, 3, 46, 6)];
        for (width, height, source_faces, quads) in cases {
            let cells = (0..height)
                .flat_map(|y| {
                    (0..width).map(move |x| MeshVoxelCell {
                        coordinate: [x, y, 0],
                        material_slot: 1,
                    })
                })
                .collect::<Vec<_>>();
            let mesh = mesh_cubes(1.0, &cells);
            assert_eq!(mesh.stats.source_faces, source_faces);
            assert_eq!(mesh.stats.quads, quads);
            assert_eq!(mesh.stats.vertices, quads * 4);
            assert_eq!(mesh.stats.indices, quads * 6);
        }

        let mixed = [
            MeshVoxelCell {
                coordinate: [0, 0, 0],
                material_slot: 1,
            },
            MeshVoxelCell {
                coordinate: [1, 0, 0],
                material_slot: 2,
            },
        ];
        let mesh = mesh_cubes(1.0, &mixed);
        assert_eq!(mesh.stats.source_faces, 10);
        assert_eq!(mesh.stats.quads, 10);
        assert_eq!(mesh.groups.len(), 10);
    }

    #[test]
    fn wound_greedy_corners_keep_pictures_unmirrored_on_all_six_faces() {
        for dir in Direction6::ALL {
            let face = svc_cube_faces::CubeFace {
                cell: [7, 5, 3],
                sides: [5, 3],
                direction: dir,
                turns: 0,
                levels: OPEN_CORNERS,
                cut: None,
            };
            let corners = face.corners().map(|corner| corner.map(i64::from));
            let tiles = project_voxel_surface_tile_corners(dir, corners, [0, 0, 0]);
            let signed_area = tiles
                .iter()
                .zip(tiles.iter().cycle().skip(1))
                .take(4)
                .map(|(left, right)| left[0] * right[1] - left[1] * right[0])
                .sum::<f32>()
                * 0.5;
            // The corners run anticlockwise as the face is seen, and V runs
            // down the picture.
            assert!(
                signed_area < 0.0,
                "tile winding mirrored for {dir:?}: {tiles:?}"
            );
            let u_min = tiles
                .iter()
                .map(|point| point[0])
                .fold(f32::INFINITY, f32::min);
            let u_max = tiles
                .iter()
                .map(|point| point[0])
                .fold(f32::NEG_INFINITY, f32::max);
            let v_min = tiles
                .iter()
                .map(|point| point[1])
                .fold(f32::INFINITY, f32::min);
            let v_max = tiles
                .iter()
                .map(|point| point[1])
                .fold(f32::NEG_INFINITY, f32::max);
            assert_eq!((u_max - u_min) * (v_max - v_min), 15.0);
        }
    }

    #[test]
    fn independently_meshed_chunk_origins_share_one_texture_phase() {
        let left = project_voxel_surface_tile_corners(
            Direction6::PosZ,
            [[15, 0, 1], [16, 0, 1], [16, 1, 1], [15, 1, 1]],
            [-16, -8, 0],
        );
        let right = project_voxel_surface_tile_corners(
            Direction6::PosZ,
            [[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]],
            [0, -8, 0],
        );
        assert_eq!([left[1], left[2]], [right[0], right[3]]);
    }

    #[test]
    fn production_mesh_stream_draws_tile_coordinates_from_the_chunk_origin() {
        // Chunk (1, 0, 0) starts at voxel (4, 0, 0): its tile coordinates
        // are an object's at cell zero, and its groups' offsets carry the 4.
        let chunk = chunk_with(&[(l(0, 0, 0), 1)]);
        let world_mesh = mesh_chunk_cubes(ChunkCoord::new(1, 0, 0), &chunk);
        let object_mesh = mesh_chunk_cubes(ChunkCoord::ORIGIN, &chunk);
        assert_eq!(world_mesh.tile_coordinates, object_mesh.tile_coordinates);
        let offsets: Vec<[f64; 2]> = world_mesh
            .groups
            .iter()
            .map(|group| {
                texture_mapping::voxel_tile_offset(
                    group.direction.unwrap(),
                    group.state,
                    [4.0, 0.0, 0.0],
                )
            })
            .collect();
        assert!(offsets.iter().flatten().any(|offset| offset.abs() == 4.0));
    }

    #[test]
    fn a_groups_offset_restores_its_absolute_tile_coordinates_in_every_state() {
        let origin = [110_248_i64, -16, -36_920];
        let point = [3_i64, 1, 2];
        let absolute = std::array::from_fn(|axis| point[axis] + origin[axis]);
        for dir in Direction6::ALL {
            for state in 0..4 {
                let relative = svc_cube_faces::state_tile_point(dir, point, state);
                let offset = texture_mapping::voxel_tile_offset(
                    state_direction(dir, state),
                    state,
                    origin.map(|value| value as f64),
                );
                let expected = svc_cube_faces::state_tile_point(dir, absolute, state);
                for axis in 0..2 {
                    assert_eq!(
                        f64::from(relative[axis]) + offset[axis],
                        f64::from(expected[axis]),
                        "{dir:?} state {state}"
                    );
                }
            }
        }
    }

    #[test]
    fn representative_corpora_record_exact_tile_attribute_cost() {
        let sparse = mesh_cubes(
            1.0,
            &[MeshVoxelCell {
                coordinate: [0, 0, 0],
                material_slot: 1,
            }],
        );
        let solid_cells = (0..4)
            .flat_map(|x| (0..4).flat_map(move |y| (0..4).map(move |z| [x, y, z])))
            .map(|coordinate| MeshVoxelCell {
                coordinate,
                material_slot: 1,
            })
            .collect::<Vec<_>>();
        let solid = mesh_cubes(1.0, &solid_cells);
        let checker_cells = (0..4)
            .flat_map(|x| (0..4).map(move |y| [x, y, 0]))
            .map(|coordinate| MeshVoxelCell {
                coordinate,
                material_slot: if (coordinate[0] + coordinate[1]) % 2 == 0 {
                    1
                } else {
                    2
                },
            })
            .collect::<Vec<_>>();
        let checker = mesh_cubes(1.0, &checker_cells);
        let strip_cells = (0..128)
            .map(|x| MeshVoxelCell {
                coordinate: [x, 0, 0],
                material_slot: 1,
            })
            .collect::<Vec<_>>();
        let strip = mesh_cubes(1.0, &strip_cells);

        let mut world = VoxelWorld::new(spec());
        for x in 0..2 {
            let chunk =
                VoxelChunk::filled(spec().id(), spec().chunk_dims(), VoxelValue::solid_raw(1));
            world.insert(ChunkCoord::new(x, 0, 0), chunk);
        }
        let multi = (0..2)
            .map(|x| {
                mesh_chunk_in_world_with_options(
                    &world,
                    ChunkCoord::new(x, 0, 0),
                    &SurfaceMeshOptions::default(),
                )
                .unwrap()
                .unwrap()
            })
            .collect::<Vec<_>>();

        let measurements = [
            (
                "sparse",
                sparse.stats.quads,
                sparse.stats.vertices,
                sparse.stats.indices,
                sparse.tile_coordinates.len() * 4,
            ),
            (
                "solid",
                solid.stats.quads,
                solid.stats.vertices,
                solid.stats.indices,
                solid.tile_coordinates.len() * 4,
            ),
            (
                "checker",
                checker.stats.quads,
                checker.stats.vertices,
                checker.stats.indices,
                checker.tile_coordinates.len() * 4,
            ),
            (
                "strip",
                strip.stats.quads,
                strip.stats.vertices,
                strip.stats.indices,
                strip.tile_coordinates.len() * 4,
            ),
            (
                "multi",
                multi.iter().map(|mesh| mesh.stats.quads).sum(),
                multi.iter().map(|mesh| mesh.stats.vertices).sum(),
                multi.iter().map(|mesh| mesh.stats.indices).sum(),
                multi
                    .iter()
                    .map(|mesh| mesh.tile_coordinates.len() * 4)
                    .sum(),
            ),
        ];
        assert_eq!(
            measurements,
            [
                ("sparse", 6, 24, 36, 192),
                ("solid", 6, 24, 36, 192),
                ("checker", 48, 192, 288, 1536),
                ("strip", 6, 24, 36, 192),
                ("multi", 10, 40, 60, 320),
            ]
        );
        for (_, _, vertices, _, uv_bytes) in measurements {
            assert_eq!(uv_bytes, vertices as usize * 2 * 4);
        }
    }

    #[test]
    fn atlas_repeat_spike_keeps_each_region_isolated_over_an_n_by_m_quad() {
        let regions = [
            ([0.0_f64, 0.0_f64], [32.0_f64, 16.0_f64]),
            ([40.0_f64, 8.0_f64], [16.0_f64, 24.0_f64]),
        ];
        for (minimum, extent) in regions {
            for tile in [[-3.25, -1.5], [0.0, 0.0], [2.75, 1.25], [5.0, 3.0]] {
                let repeated = repeat_voxel_tile_coordinate(tile, [1.0, 1.0], [0.0, 0.0]).unwrap();
                let uv = [
                    (minimum[0] + 0.5 + repeated[0] * (extent[0] - 1.0)) / 64.0,
                    (minimum[1] + 0.5 + repeated[1] * (extent[1] - 1.0)) / 64.0,
                ];
                let safe_min = [(minimum[0] + 0.5) / 64.0, (minimum[1] + 0.5) / 64.0];
                let safe_max = [
                    (minimum[0] + extent[0] - 0.5) / 64.0,
                    (minimum[1] + extent[1] - 0.5) / 64.0,
                ];
                assert!((safe_min[0]..=safe_max[0]).contains(&uv[0]));
                assert!((safe_min[1]..=safe_max[1]).contains(&uv[1]));
            }
        }
    }

    fn visible_faces(cells: &[MeshVoxelCell]) -> BTreeSet<Face> {
        let occupied = cells
            .iter()
            .map(|cell| (cell.coordinate, cell.material_slot))
            .collect::<BTreeMap<_, _>>();
        let mut faces = BTreeSet::new();
        for (&coordinate, &slot) in &occupied {
            for dir in Direction6::ALL {
                let offset = dir.offset();
                let neighbour = [
                    coordinate[0] + i64::from(offset[0]),
                    coordinate[1] + i64::from(offset[1]),
                    coordinate[2] + i64::from(offset[2]),
                ];
                if !occupied.contains_key(&neighbour) {
                    faces.insert(Face {
                        state: 0,
                        slot,
                        coordinate,
                        dir,
                        occlusion: OPEN_CORNERS,
                    });
                }
            }
        }
        faces
    }

    fn expand_quads(quads: &[Quad]) -> BTreeSet<Face> {
        let mut faces = BTreeSet::new();
        for quad in quads {
            let (u_axis, v_axis) = in_plane_axes(quad.dir);
            for v_offset in 0..quad.v_length {
                for u_offset in 0..quad.u_length {
                    let mut coordinate = quad.coordinate;
                    coordinate[u_axis] += i64::from(u_offset);
                    coordinate[v_axis] += i64::from(v_offset);
                    faces.insert(Face {
                        state: 0,
                        slot: quad.slot,
                        coordinate,
                        dir: quad.dir,
                        occlusion: OPEN_CORNERS,
                    });
                }
            }
        }
        faces
    }
}
