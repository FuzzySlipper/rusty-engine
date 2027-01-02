//! Conventional spatial services over object-centric entity state.
//!
//! The voxel authority and Parry collision projection expose a typed query
//! vocabulary to a small, centrally scheduled motion system. Gameplay objects
//! remain ordinary entity views with data components; collision internals
//! never become the runtime spine and components do not acquire scattered
//! update hooks.

#![forbid(unsafe_code)]

mod character_motion;
pub use character_motion::{CharacterMotion, CharacterStance};
mod character_modes;
pub use character_modes::{CharacterMovementFact, CharacterMovementMode, CharacterMovementRequest};
mod character_bodies;
mod character_controller;
mod character_tether;
mod crawler;
pub use character_tether::{CharacterTetherFact, CharacterTetherRequest};
pub use crawler::{
    step_crawler, CrawlerCommand, CrawlerConfig, CrawlerContact, CrawlerError, CrawlerMotion,
    CrawlerStepReceipt, CrawlerSurface, CrawlerTransition,
};
mod acoustics;
mod cube_levels;
mod density_batch;
mod entity_motion;
mod relief;
mod relief_work;
pub use acoustics::{Enclosure, SoundWalls, ENCLOSURE_METRES};
mod sound_solids;
pub use sound_solids::{SoundSolids, TurnedBox};
mod air_graph;
pub use air_graph::{
    chunk_distance as air_chunk_distance, chunks_within as air_chunks_within, AirChunk,
    AirChunkKey, AirGraph, AirOpening, AirPocket, AirPocketId, AirRoute, AirRouteFailure,
    AirRoutes, AirSceneChange, AirSceneWatch, AIR_BEARING_METRES, AIR_CELL_METRES, AIR_CHUNK_CELLS,
    AIR_CHUNK_METRES, AIR_PORT_METRES,
};
mod occlusion;
mod perception;
mod physics;
mod rigid_body;
mod surface_collision;
mod surface_navigation;
pub use surface_navigation::{
    derive_surface_navigation, sample_surface_line, surface_corner, surface_edge,
    surface_edge_kind, surface_lines, surface_neighbors, SurfaceBlock, SurfaceCell, SurfaceEdge,
    SurfaceEdgeKind, SurfaceEdgeOutcome, SurfaceFace, SurfaceLine, SurfaceNavigation,
    SurfaceNavigationConfig, SurfaceNavigationError, SurfaceNode, SurfaceRegion, SurfaceSample,
    SurfaceSampleOutcome,
};
mod transform;
pub use transform::{EntityTransform, Quat};
mod trigger;
mod voxel_body;
mod voxel_body_surface;
mod voxel_density;
mod voxel_edit;
mod voxel_loose;
mod voxel_picking;
mod voxel_residency;
mod world_origin;

pub use character_bodies::{CharacterBodyTouch, CharacterBodyTouchKind, CharacterDynamics};
pub use character_controller::{
    character_edge_is_traversable, character_edge_outcome,
    character_edge_outcome_between_clear_supports, character_jump_outcome, character_jump_plan,
    CharacterAirConfig, CharacterBlockKind, CharacterConfigError, CharacterContactFact,
    CharacterContactKind, CharacterControllerCommand, CharacterControllerConfig,
    CharacterControllerError, CharacterControllerReadout, CharacterControllerReceipt,
    CharacterControllerService, CharacterEdgeOutcome, CharacterExternalMotionConfig,
    CharacterGround, CharacterGroundConfig, CharacterGroundFact, CharacterJumpConfig,
    CharacterJumpOutcome, CharacterJumpPlan, CharacterMeshInstance, CharacterPlatformConfig,
    CharacterPlatformFact, CharacterRecoveryConfig, CharacterRequestPerception,
    CharacterShapeConfig, CharacterSolverConfig, CharacterStanceFact, CharacterStepFact,
    CharacterStepSubject, CharacterSupporter, CharacterSurfaceConfig, CharacterSurroundings,
    CharacterVerticalConfig, FirstPersonLookCommand, FirstPersonLookConfig,
    FirstPersonLookDiagnostic, FirstPersonLookError, FirstPersonLookReceipt,
    FirstPersonLookService, FirstPersonLookState,
};
pub use core_space::{GlobalPosition, WorldOrigin};
pub use entity_motion::{
    EntityMotionCommand, EntityMotionError, EntityMotionOutcome, EntityMotionResolution,
    EntityMotionService, MotionBounds, MotionSpatialEntity,
};
pub use occlusion::{
    SpatialOcclusionCollider, SpatialOcclusionError, SpatialOcclusionHit, SpatialOcclusionQuery,
    SpatialOcclusionService,
};
pub use perception::{
    SpatialPerceptionAggregate, SpatialPerceptionError, SpatialPerceptionObserver,
    SpatialPerceptionPage, SpatialPerceptionPair, SpatialPerceptionPairKind,
    SpatialPerceptionQuery, SpatialPerceptionReadout, SpatialPerceptionService,
    SpatialPerceptionTarget,
};
pub use physics::{
    integrate_kinematic, integrate_kinematic_with_query, CollisionMode, CollisionResolution,
    IntegrationResult, KinematicBody, KinematicCollisionQuery, KinematicShape, PhysicsError,
    PhysicsStep, PhysicsWorld,
};
pub use rigid_body::{RigidBody, RigidBodyInertiaPolicy};
pub use svc_collision::{
    DynamicsAction, DynamicsAnchorObservation, DynamicsBlast, DynamicsBodyId, DynamicsBodyInput,
    DynamicsBodyOutput, DynamicsCompound, DynamicsContact, DynamicsConvex,
    DynamicsEnvironmentReceipt, DynamicsError, DynamicsFluid, DynamicsGust, DynamicsHull,
    DynamicsHullCell, DynamicsHullDrag, DynamicsJoint, DynamicsJointError, DynamicsJointFrame,
    DynamicsJointLimit, DynamicsJointMotor, DynamicsMassProperties, DynamicsPart,
    DynamicsPerceived, DynamicsPlacement, DynamicsRayFilter, DynamicsRayHit,
    DynamicsRopeSolverConfig, DynamicsShape, DynamicsSleep, DynamicsSolver, DynamicsStepReceipt,
    DynamicsTether, DynamicsTetherEndpoint, DynamicsTetherError, DynamicsTetherReadout,
    DynamicsVoxelBodyInput, DynamicsVoxelHit, DynamicsVoxelWeight, DynamicsWaterPlane,
    DynamicsWaterReadout, DynamicsWave, DynamicsWaves, DynamicsWind, RagdollBone, RagdollDrive,
    RagdollLink, RagdollMaterial, RagdollShape, RagdollSpawn,
};
pub use svc_collision::{
    DynamicsSoftBodyBodyAttachment, DynamicsSoftBodyCellModel, DynamicsSoftBodyError,
    DynamicsSoftBodyForces, DynamicsSoftBodyId, DynamicsSoftBodyInput, DynamicsSoftBodyMaterial,
    DynamicsSoftBodyParticle, DynamicsSoftBodyReadout, DynamicsSoftBodySettings,
    DynamicsSoftBodyShape, DynamicsSoftBodySkin, DynamicsSoftBodySolver, DynamicsSoftBodySurface,
    DynamicsSoftness,
};
pub use trigger::{
    KinematicTriggerDefinition, TriggerCollider, TriggerGeometrySource, TriggerLifecycleReceipt,
    TriggerOverlapFact, TriggerOverlapFactKind, TriggerOverlapPair, TriggerOverlapReadout,
    TriggerReconcileCause, TriggerReconcileReceipt, TriggerRestoreReceipt, TriggerVolumeDiagnostic,
    TriggerVolumeDiagnosticCode, TriggerVolumeError, TriggerVolumeSystem,
};

pub use cube_levels::{CubeLevels, CubeLevelsRebuild, CUBE_LEVELS};
pub use relief::ReliefPiece;
pub use relief_work::{make_relief, Asked, ReliefWork};
pub use svc_collision::{
    cast_character_capsule_against_obstacles, character_capsule_overlap_obstacles,
    CharacterCapsule, CharacterCapsuleCastHit, CharacterCapsuleOverlap,
    CharacterCollisionQueryError, CharacterCollisionQueryStats, CharacterCollisionSource,
    CharacterObstacle, CharacterSurfaceContact, CollisionBox, CollisionParts, CollisionTriangle,
    ContactPose, ContactQueryError, ContactShape, ContactSource, ContactTarget, InspectedCollider,
    InspectedColliderSource, ModelSurface, ModelSurfaceHit, ModelSurfacePoint, NearCollision,
    PlacedModelSurface, ShapeContact, SolidBox, StaticMeshAssetId, StaticMeshBaked,
    StaticMeshColliderAsset, StaticMeshColliderInstance, StaticMeshCollisionError,
    StaticMeshCollisionProjection, StaticMeshCollisionReceipt, StaticMeshFootprints, StaticMeshHit,
    StaticMeshInstanceId, StaticMeshResidencyPlan, StaticMeshTransform, Surroundings, CUBOID_LINES,
    TRIANGLE_LINES,
};
pub use svc_mesh::distance_field;
pub use svc_mesh::{
    MaterialSurface, MeshError as SurfaceMeshError, SurfaceCharacter, SurfaceMaterials,
    SurfaceMeshLimits, SurfaceMeshOptions, SurfaceMode, TerrainLayers, VertexPlacement,
    MAX_TERRAIN_LAYERS, MAX_TERRAIN_LAYER_SLOTS, MAX_TERRAIN_TRANSITION_CELLS,
};
pub use svc_volume::{
    CellMask, GluedParts, RepaintedCell, VacatedCell, VacatedTo, VoxelBodies, VoxelBody,
    VoxelBodyBatch, VoxelBodyChild, VoxelBodyEdit, VoxelBodyId, VoxelBodyKind, VoxelBodyMotion,
    VoxelBodyPlan, VoxelBodyPose, VoxelBodyRevisions, VoxelBodyRubble, VoxelBodyState, VoxelBrush,
    VoxelBrushShape, VoxelJolt, VoxelPalette, VoxelPieces, VoxelScorch, VoxelShatter,
    BROKEN_SURFACE_REACH, DEFAULT_DENSITY_MAGNITUDE,
};
pub use voxel_body::{DetachedVoxels, SettledCell, VoxelBodySettling};
pub use voxel_body_surface::{edited_voxel_body_surface, voxel_body_surface};
pub use voxel_density::{
    density_stamp_box, density_voxel_center, voxel_count, EdgeCrossing, StampCrossing,
    VoxelDensityApplyError, VoxelDensityEdit, VoxelDensityEditService, VoxelDensityOperation,
    VoxelDensityReceipt, VoxelDensityRejection, VoxelDensityShape, VoxelSample,
    MAX_DENSITY_EDIT_VOXELS, STAMP_MARGIN_VOXELS,
};
pub use voxel_edit::{
    validate_voxel_address, validate_voxel_material_slot, VoxelAuthorityValidationError, VoxelEdit,
    VoxelEditApplyError, VoxelEditFact, VoxelEditReceipt, VoxelEditRejection, VoxelEditService,
    VoxelProjectionRevisions, VoxelSourceRevision, MAX_VOXEL_COORDINATE_ABS,
};
pub use voxel_loose::{LoosePiece, LooseSearch, LooseVoxels};
pub use voxel_picking::{VoxelPickError, VoxelPickRay, VoxelPickService};
pub use voxel_residency::{
    DeferredChunkRebuild, ResidentVoxelChunk, VoxelChunkIdentity, VoxelChunkPayload,
    VoxelChunkResidencyApplyError, VoxelChunkResidencyOperation, VoxelChunkResidencyReceipt,
    VoxelChunkResidencyRejection, VoxelChunkResidencyService,
};
pub use world_origin::{
    PreparedWorldOriginRebase, WorldOriginAffectedTransform, WorldOriginEntity, WorldOriginReadout,
    WorldOriginRebaseError, WorldOriginRebaseReceipt, WorldOriginRebaseRequest,
    WorldOriginRebaseService, WorldOriginState, DEFAULT_LOCAL_COORDINATE_ENVELOPE,
};

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use core_ids::EntityId;
use core_math::Vec3;
use core_space::{
    ChunkCoord, ChunkDims, Face, GridId, LocalVoxelCoord, VoxelCoord, VoxelGridSpec, WorldPos,
    WorldVec,
};
use core_voxel::{VoxelMaterialId, VoxelValue};
use svc_collision::{
    ChunkSurfaceParts, CollisionHit, CollisionProjection, PreparedChunkParts, Ray,
};
use svc_cube_faces::{CubeFace, CubeMesh, CubeShape, PackedFace};
use svc_mesh::{ChunkReach, MeshError, VoxelChange, VoxelMesh};
use svc_spatial::VoxelWorld;
use svc_volume::{VolumeError, VoxelChunk};

pub const MAX_CHUNK_SIZE: u32 = 64;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialVoxel {
    #[serde(default)]
    pub state: u16,
    pub address: [i64; 3],
    pub material_slot: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelMeshGroup {
    pub state: u16,
    pub material_slot: u16,
    /// The cube face of a greedy run, or the box-projection face of a
    /// reconstructed run.
    pub direction: Option<core_space::Direction6>,
    pub surface_mode: SurfaceMode,
    pub start: u32,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VoxelMeshChunk {
    pub chunk: [i64; 3],
    /// Hash of the complete derived mesh payload, including the selected surface
    /// mode and neighbor-dependent seam geometry.
    pub content_hash: u64,
    pub surface_mode: SurfaceMode,
    pub translation: [f32; 3],
    /// The absolute voxel at the chunk's local origin, and the voxel size:
    /// `origin_voxel + position / voxel_size` is a vertex's absolute cell
    /// position, stable across world-origin rebases.
    pub origin_voxel: [i64; 3],
    pub voxel_size: f32,
    /// Voxels per axis: the chunk's box is `size * voxel_size` from its
    /// origin.
    pub size: [u32; 3],
    /// What it draws beside `smooth`. This, and every other list here, is shared, so a
    /// presentation's mesh payload holds it without copying and a
    /// world-origin rebase moves the chunk without copying it.
    pub surface: VoxelSurface,
    /// Its reconstructed surface as a mesh of its own, where the scene keeps
    /// that apart from cubes (`svc_mesh::MeshedChunk`) and the chunk has one.
    /// All else here but the distance field and `multi_loop_cells` is of the
    /// cubes alone then. It carries the distance field where there are none.
    pub smooth: Option<Arc<VoxelMeshChunk>>,
    /// Whether its cubes touch a reconstructed surface
    /// (`svc_mesh::CubeFaces::touches_smooth`): both are drawn fine there.
    pub touches_smooth: bool,
    /// Sixteen unorm8 terrain layer weights per vertex when the session has
    /// terrain layers (`svc_mesh::MeshPayload::layer_weights`); empty
    /// otherwise.
    pub layer_weights: Arc<Vec<u8>>,
    /// The layer each weight stands for when the session has terrain layers
    /// (`svc_mesh::MeshPayload::layer_palette`); empty otherwise.
    pub layer_palette: Arc<Vec<u8>>,
    /// The chunk's coarse signed distance field over its box
    /// (`svc_mesh::distance_field`, `FIELD_CELLS`³ bytes, x fastest); empty
    /// when the mesher made none.
    pub distance_field: Arc<Vec<u8>>,
    /// Hash of `distance_field` alone: a neighbour's edit within the field's
    /// reach changes it without `content_hash`, and republishes the field
    /// alone.
    pub field_hash: u64,
    /// Ranges of the surface's indices, which they cover.
    pub groups: Arc<Vec<VoxelMeshGroup>>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub vertices: u32,
    pub quads: u32,
    pub faces_culled: u32,
    /// Owned dual-contouring cells the surface passes through more than
    /// once, pinched to one vertex (#9507), by absolute coordinate.
    pub multi_loop_cells: Arc<Vec<[i64; 3]>>,
}

/// The triangles of a chunk's mesh, as the chunk keeps them.
#[derive(Debug, Clone, PartialEq)]
pub enum VoxelSurface {
    /// Cubes alone, by their faces.
    Cubes {
        faces: Arc<Vec<PackedFace>>,
        shape: CubeShape,
    },
    /// A reconstructed surface, or cubes that carry terrain layers.
    Triangles(VoxelTriangles),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VoxelTriangles {
    pub positions: Arc<Vec<f32>>,
    pub normals: Arc<Vec<f32>>,
    /// From the chunk's `origin_voxel`: each group's absolute tile
    /// coordinates add `svc_mesh::texture_mapping::voxel_tile_offset` of it.
    pub tile_coordinates: Arc<Vec<f32>>,
    /// One occlusion per vertex when the session has vertex occlusion
    /// (`svc_mesh::MeshPayload::occlusion`); empty otherwise.
    pub occlusion: Arc<Vec<f32>>,
    pub indices: Arc<Vec<u32>>,
    /// The chunk-local storage index (x-fastest) of the voxel owning each
    /// triangle. Collision maps a reconstructed triangle to its voxel.
    pub triangle_owners: Arc<Vec<u32>>,
    /// For each triangle, how many voxels along x, y and z its owners cover
    /// from its owner: a merged block face is owned by the voxels under it.
    /// Empty when every triangle has one owner.
    pub triangle_owner_spans: Arc<Vec<[u32; 3]>>,
    /// Where each triangle came from, for an edit to remesh the part of the
    /// chunk it reaches (`svc_mesh::remesh_chunk_in_world`). Empty for a
    /// surface of cubes alone.
    pub triangle_sources: Arc<Vec<svc_mesh::TriangleSource>>,
}

impl VoxelTriangles {
    /// Those of `mesh` in a chunk of `size` voxels from `origin`.
    fn of(mesh: &mut svc_mesh::MeshPayload, origin: [i64; 3], size: [u32; 3]) -> Self {
        let size = size.map(i64::from);
        let owner = |owner: &[i64; 3]| {
            let local: [i64; 3] = std::array::from_fn(|axis| owner[axis] - origin[axis]);
            debug_assert!((0..3).all(|axis| (0..size[axis]).contains(&local[axis])));
            ((local[2] * size[1] + local[1]) * size[0] + local[0]) as u32
        };
        Self {
            triangle_owners: Arc::new(mesh.triangle_owners.iter().map(owner).collect()),
            positions: Arc::new(std::mem::take(&mut mesh.positions)),
            normals: Arc::new(std::mem::take(&mut mesh.normals)),
            tile_coordinates: Arc::new(std::mem::take(&mut mesh.tile_coordinates)),
            occlusion: Arc::new(std::mem::take(&mut mesh.occlusion)),
            indices: Arc::new(std::mem::take(&mut mesh.indices)),
            triangle_owner_spans: Arc::new(std::mem::take(&mut mesh.triangle_owner_spans)),
            triangle_sources: Arc::new(std::mem::take(&mut mesh.triangle_sources)),
        }
    }
}

impl VoxelMeshChunk {
    /// Its surface as triangles: a mesh of cubes is expanded to them.
    pub fn triangles(&self) -> Cow<'_, VoxelTriangles> {
        match &self.surface {
            VoxelSurface::Triangles(triangles) => Cow::Borrowed(triangles),
            VoxelSurface::Cubes { faces, shape } => {
                let cubes = CubeMesh {
                    faces,
                    shape: *shape,
                };
                let streams = cubes.streams();
                let owner = |face: &PackedFace| {
                    let [x, y, z] = CubeFace::unpack(*face).cell.map(u32::from);
                    [(z * self.size[1] + y) * self.size[0] + x; 2]
                };
                Cow::Owned(VoxelTriangles {
                    positions: Arc::new(streams.positions),
                    normals: Arc::new(streams.normals),
                    tile_coordinates: Arc::new(streams.tiles),
                    occlusion: Arc::new(streams.light),
                    indices: Arc::new(streams.indices),
                    triangle_owners: Arc::new(faces.iter().flat_map(owner).collect()),
                    ..VoxelTriangles::default()
                })
            }
        }
    }

    /// The mesh its reconstructed surface is in, with its triangles. A mesh of
    /// cubes alone has none.
    fn reconstructed(&self) -> Option<(&Self, &VoxelTriangles)> {
        let mesh = self.smooth.as_deref().unwrap_or(self);
        match &mesh.surface {
            VoxelSurface::Triangles(triangles) => Some((mesh, triangles)),
            VoxelSurface::Cubes { .. } => None,
        }
    }

    /// Its own mesh and its reconstructed surface's, where that is apart.
    pub fn parts(&self) -> impl Iterator<Item = &Self> {
        std::iter::once(self).chain(self.smooth.as_deref())
    }

    /// It, a chunk's cubes, with the surface beside them.
    fn with_smooth(mut self, smooth: Option<Arc<Self>>) -> Self {
        if let Some(smooth) = &smooth {
            self.multi_loop_cells = smooth.multi_loop_cells.clone();
        }
        self.smooth = smooth;
        self.share_distance_field();
        self
    }

    fn set_distance_field(&mut self, field: Vec<u8>) {
        self.field_hash = field_hash(&field);
        self.distance_field = Arc::new(field);
        self.share_distance_field();
    }

    /// The renderer takes a field from what is drawn, and once.
    fn share_distance_field(&mut self) {
        let alone = self.groups.is_empty();
        if let Some(smooth) = &mut self.smooth {
            let (field, hash) = if alone {
                (self.distance_field.clone(), self.field_hash)
            } else {
                (Arc::default(), field_hash(&[]))
            };
            if smooth.field_hash != hash {
                let smooth = Arc::make_mut(smooth);
                smooth.distance_field = field;
                smooth.field_hash = hash;
            }
        }
    }

    /// How many indices its groups cover.
    pub fn index_count(&self) -> u32 {
        self.groups
            .last()
            .map_or(0, |group| group.start + group.count)
    }
}

/// Coarse meshes built together ([`VoxelCollisionScene::coarse_mesh_chunks`]).
#[derive(Debug)]
pub struct CoarseMeshes {
    /// One per requested chunk, in input order.
    pub meshes: Vec<Option<Result<VoxelMeshChunk, CollisionSceneError>>>,
    /// Time spent meshing, summed over chunks (they mesh in parallel, so wall
    /// time can be shorter).
    pub microseconds: u64,
}

/// Exact chunk-mesh publication performed at one accepted voxel revision.
///
/// Dirty coordinates include removed chunks so retained projection can destroy
/// their stable handles. Rebuilt and reused counts describe the candidate that
/// was published; all coordinates are deterministic signed world chunk IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelChunkMeshUpdate {
    pub source_revision: VoxelSourceRevision,
    /// The `mesh_state` this update was applied to, or `None` for a build.
    pub previous_mesh_state: Option<u64>,
    pub surface_mode: SurfaceMode,
    pub dirty_chunks: Vec<[i64; 3]>,
    pub rebuilt_chunks: usize,
    pub reused_chunks: usize,
    pub removed_chunks: usize,
    /// Time spent meshing the rebuilt chunks, summed over chunks (chunks may
    /// mesh in parallel, so wall time can be shorter).
    pub mesh_microseconds: u64,
    /// Time spent building the changed chunks' colliders, summed over
    /// chunks like `mesh_microseconds`.
    pub collider_microseconds: u64,
}

/// Static collision authority plus its query-optimized derived projection.
///
/// Keeping both layers together preserves the important invariant that the
/// Parry representation accelerates queries but never becomes canonical state.
#[derive(Clone)]
pub struct VoxelCollisionScene {
    voxel_world: VoxelWorld,
    projection: CollisionProjection,
    voxel_size: f64,
    chunk_size: u32,
    solid_voxel_count: usize,
    noncollidable_materials: BTreeSet<u16>,
    /// Cached O(1) bitset mirror of `noncollidable_materials`, rebuilt only on
    /// [`Self::set_noncollidable_materials`] so acoustic cell loops never touch
    /// a `BTreeSet`.
    noncollidable_bits: Arc<[u64]>,
    /// Shared so an unchanged chunk's mesh is never copied.
    mesh_chunks: BTreeMap<ChunkCoord, Arc<VoxelMeshChunk>>,
    /// How many of `mesh_chunks` each section of [`Self::cube_levels`] covers
    /// whose cubes touch a reconstructed surface.
    sections_touching: BTreeMap<(u32, [i64; 3]), u32>,
    /// The sum of `mesh_chunks`' `multi_loop_cells`, kept as meshes are
    /// installed and removed.
    multi_loop_cells: u64,
    mesh_options: SurfaceMeshOptions,
    mesh_update: VoxelChunkMeshUpdate,
    /// Process-unique identity of this scene's chunk meshes. Every build
    /// (including a world-origin rebase) and every local change takes a new
    /// one; a clone shares it until either copy changes.
    mesh_state: u64,
    /// The latest local mesh changes, oldest first: the `mesh_state` each
    /// was applied to and its dirty chunks ([`Self::dirty_chunks_since`]).
    /// Beyond the latest, it names no more chunks than the scene has
    /// meshes. A build starts it empty.
    mesh_history: VecDeque<(u64, Vec<[i64; 3]>)>,
    /// How many chunks `mesh_history` names, counting repeats.
    mesh_history_chunks: usize,
    /// Each meshed chunk's coarse mesh, kept while a presentation draws the
    /// scene's distant chunks coarse ([`Self::set_coarse_meshes`]); `None`
    /// when they are not kept.
    coarse_chunks: Option<BTreeMap<ChunkCoord, Arc<VoxelMeshChunk>>>,
    /// Chunks whose coarse mesh a synchronous change dropped, to be built on
    /// a worker thread ([`DeferredChunkRebuild::coarse`]).
    stale_coarse: BTreeSet<ChunkCoord>,
    /// What it keeps for its cubes instead, unless they are in one mesh with a
    /// reconstructed surface.
    cube_levels: Option<cube_levels::KeptLevels>,
    relief: Option<relief::KeptRelief>,
    /// Each resident chunk's share of `solid_voxel_count`, so a chunk that
    /// leaves is accounted without walking its voxels.
    chunk_accounts: BTreeMap<ChunkCoord, usize>,
    source_revision: VoxelSourceRevision,
    /// The source revision the meshes and colliders show while a deferred
    /// residency change rebuilds them (`DeferredChunkRebuild`); `None` when
    /// they show the voxels as they are.
    projected_revision: Option<VoxelSourceRevision>,
    /// The chunks each deferred change not yet installed rebuilds, by the
    /// revision it wrote: their meshes are of the voxels before it.
    deferring: Vec<(VoxelSourceRevision, BTreeSet<ChunkCoord>)>,
    /// Process-unique identity of the last change that rebuilt the entire
    /// scene synchronously (material collidability or distance-field toggle):
    /// invalidates every in-flight deferred rebuild.
    global_sync_state: u64,
    /// Monotonic counter bumped by every synchronous local edit or residency
    /// apply, paired with the chunks touched while deferred rebuilds run.
    sync_seq: u64,
    sync_touched: BTreeMap<ChunkCoord, u64>,
    world_origin: WorldOrigin,
    rebase_revision: u64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SceneBuildRevision {
    pub source: VoxelSourceRevision,
    pub world_origin: WorldOrigin,
    pub rebase: u64,
}

impl SceneBuildRevision {
    const fn initial(source: VoxelSourceRevision) -> Self {
        Self {
            source,
            world_origin: WorldOrigin::ZERO,
            rebase: 0,
        }
    }
}

fn next_mesh_state() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl std::fmt::Debug for VoxelCollisionScene {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VoxelCollisionScene")
            .field("voxel_size", &self.voxel_size)
            .field("chunk_size", &self.chunk_size)
            .field("solid_voxel_count", &self.solid_voxel_count)
            .field("mesh_chunk_count", &self.mesh_chunks.len())
            .field("source_revision", &self.source_revision)
            .field("world_origin", &self.world_origin)
            .field("rebase_revision", &self.rebase_revision)
            .field("resident_chunk_count", &self.voxel_world.resident_len())
            .field("projection_version", &self.projection.version())
            .finish()
    }
}

#[derive(Debug)]
pub enum CollisionSceneError {
    InvalidVoxelSize,
    InvalidChunkSize,
    Volume {
        voxel: [i64; 3],
        source: VolumeError,
    },
    Mesh(MeshError),
    StaticMeshRebase(StaticMeshCollisionError),
}

impl std::fmt::Display for CollisionSceneError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for CollisionSceneError {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionRayHit {
    pub voxel: [i64; 3],
    pub face: Face,
    pub point: [f64; 3],
    /// The unit surface normal at the impact.
    pub normal: [f64; 3],
    pub distance: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpatialCollisionHit {
    Voxel(CollisionRayHit),
    StaticMesh(StaticMeshHit),
}

impl VoxelCollisionScene {
    /// Build a scene from canonical integer voxel addresses. Input order and
    /// duplicate addresses do not affect the resulting projection.
    pub fn from_solid_voxels(
        voxel_size: f64,
        chunk_size: u32,
        solids: impl IntoIterator<Item = [i64; 3]>,
    ) -> Result<Self, CollisionSceneError> {
        Self::build(
            voxel_size,
            chunk_size,
            solids.into_iter().map(|address| MaterialVoxel {
                state: 0,
                address,
                material_slot: 1,
            }),
            SurfaceMeshOptions::default(),
        )
    }

    pub fn from_solid_voxels_with_mesh_options(
        voxel_size: f64,
        chunk_size: u32,
        solids: impl IntoIterator<Item = [i64; 3]>,
        mesh_options: SurfaceMeshOptions,
    ) -> Result<Self, CollisionSceneError> {
        Self::build(
            voxel_size,
            chunk_size,
            solids.into_iter().map(|address| MaterialVoxel {
                state: 0,
                address,
                material_slot: 1,
            }),
            mesh_options,
        )
    }

    pub fn from_material_voxels(
        voxel_size: f64,
        chunk_size: u32,
        voxels: impl IntoIterator<Item = MaterialVoxel>,
    ) -> Result<Self, CollisionSceneError> {
        Self::build(
            voxel_size,
            chunk_size,
            voxels,
            SurfaceMeshOptions::default(),
        )
    }

    pub fn from_material_voxels_with_mesh_options(
        voxel_size: f64,
        chunk_size: u32,
        voxels: impl IntoIterator<Item = MaterialVoxel>,
        mesh_options: SurfaceMeshOptions,
    ) -> Result<Self, CollisionSceneError> {
        Self::build(voxel_size, chunk_size, voxels, mesh_options)
    }

    /// Rebuild concrete persisted authority at its accepted live revision.
    /// Authored projects normally start at revision zero; runtime snapshots use
    /// this constructor to retain their optimistic-concurrency boundary.
    pub fn from_material_voxels_at_revision(
        voxel_size: f64,
        chunk_size: u32,
        voxels: impl IntoIterator<Item = MaterialVoxel>,
        source_revision: VoxelSourceRevision,
    ) -> Result<Self, CollisionSceneError> {
        Self::build_at_revision(
            voxel_size,
            chunk_size,
            voxels,
            source_revision,
            SurfaceMeshOptions::default(),
        )
    }

    fn build(
        voxel_size: f64,
        chunk_size: u32,
        voxels: impl IntoIterator<Item = MaterialVoxel>,
        mesh_options: SurfaceMeshOptions,
    ) -> Result<Self, CollisionSceneError> {
        Self::build_at_revision(
            voxel_size,
            chunk_size,
            voxels,
            VoxelSourceRevision::INITIAL,
            mesh_options,
        )
    }

    fn build_at_revision(
        voxel_size: f64,
        chunk_size: u32,
        voxels: impl IntoIterator<Item = MaterialVoxel>,
        source_revision: VoxelSourceRevision,
        mesh_options: SurfaceMeshOptions,
    ) -> Result<Self, CollisionSceneError> {
        let voxel_world = Self::build_voxel_world(voxel_size, chunk_size, voxels)?;
        Self::build_from_voxel_world_at_revision(
            voxel_size,
            chunk_size,
            voxel_world,
            SceneBuildRevision::initial(source_revision),
            mesh_options,
        )
    }

    fn build_voxel_world(
        voxel_size: f64,
        chunk_size: u32,
        voxels: impl IntoIterator<Item = MaterialVoxel>,
    ) -> Result<VoxelWorld, CollisionSceneError> {
        if !(1..=MAX_CHUNK_SIZE).contains(&chunk_size) {
            return Err(CollisionSceneError::InvalidChunkSize);
        }
        let dimensions = ChunkDims::cubic(chunk_size).expect("validated non-zero chunk size");
        let grid = VoxelGridSpec::new(GridId::new(0), voxel_size, dimensions)
            .ok_or(CollisionSceneError::InvalidVoxelSize)?;
        let mut chunks = BTreeMap::new();
        // A voxel listed twice takes its last material and state.
        for material_voxel in voxels {
            let address = material_voxel.address;
            let voxel = VoxelCoord::new(address[0], address[1], address[2]);
            let (chunk_coord, local) = grid.voxel_to_chunk_local(voxel);
            let chunk = chunks
                .entry(chunk_coord)
                .or_insert_with(|| VoxelChunk::from_spec(&grid));
            chunk
                .set(
                    local,
                    VoxelValue::solid(VoxelMaterialId::new(material_voxel.material_slot))
                        // A state past the 15-bit encoding has no meaning and
                        // reads as the default state.
                        .with_state(
                            core_voxel::VoxelState::from_raw(material_voxel.state)
                                .unwrap_or_default(),
                        ),
                )
                .map_err(|source| CollisionSceneError::Volume {
                    voxel: address,
                    source,
                })?;
        }

        let mut voxel_world = VoxelWorld::new(grid);
        for (coord, chunk) in chunks {
            voxel_world.insert(coord, chunk);
        }
        Ok(voxel_world)
    }

    /// Build every derived projection from `voxel_world`. Used for fresh
    /// scenes and world-origin rebases; local edits and residency changes
    /// update only what they touch.
    pub(crate) fn build_from_voxel_world_at_revision(
        voxel_size: f64,
        chunk_size: u32,
        voxel_world: VoxelWorld,
        revisions: SceneBuildRevision,
        mesh_options: SurfaceMeshOptions,
    ) -> Result<Self, CollisionSceneError> {
        let grid = voxel_world.grid();
        debug_assert_eq!(grid.voxel_size(), voxel_size);
        debug_assert_eq!(grid.chunk_dims().to_array(), [chunk_size; 3]);
        // A chunk that changes remeshes only the chunks next to it for their
        // layers, so a transition must stay within one chunk.
        if mesh_options
            .terrain_layers
            .as_ref()
            .is_some_and(|layers| u32::from(layers.transition_cells()) + 1 >= chunk_size)
        {
            return Err(CollisionSceneError::Mesh(MeshError::InvalidTerrainLayers));
        }
        // Every voxel was validated when it entered `voxel_world`.
        let mut solid_voxel_count = 0usize;
        let mut chunk_accounts = BTreeMap::new();
        for (coordinate, chunk) in voxel_world.resident_chunks() {
            let count = chunk.solid_count();
            solid_voxel_count += count;
            chunk_accounts.insert(coordinate, count);
        }
        let (mesh_chunks, mesh_microseconds) = build_mesh_chunks(&voxel_world, &mesh_options)?;
        let dirty_chunks = voxel_world
            .resident_chunks()
            .map(|(coordinate, _)| coordinate.to_array())
            .collect();
        let rebuilt_chunks = mesh_chunks.len();
        let multi_loop_cells = mesh_chunks
            .values()
            .map(|chunk| chunk.multi_loop_cells.len() as u64)
            .sum();
        let mut sections_touching = BTreeMap::new();
        for (coordinate, _) in mesh_chunks.iter().filter(|(_, mesh)| mesh.touches_smooth) {
            count_touching(&mut sections_touching, *coordinate, true);
        }
        let projection = CollisionProjection::build(&VoxelWorld::new(grid));
        let mut scene = Self {
            projection,
            voxel_world,
            voxel_size,
            chunk_size,
            solid_voxel_count,
            noncollidable_materials: BTreeSet::new(),
            noncollidable_bits: Arc::from([]),
            mesh_chunks,
            sections_touching,
            multi_loop_cells,
            mesh_update: VoxelChunkMeshUpdate {
                source_revision: revisions.source,
                previous_mesh_state: None,
                surface_mode: mesh_options.mode,
                dirty_chunks,
                rebuilt_chunks,
                reused_chunks: 0,
                removed_chunks: 0,
                mesh_microseconds,
                collider_microseconds: 0,
            },
            mesh_options,
            mesh_state: next_mesh_state(),
            mesh_history: VecDeque::new(),
            mesh_history_chunks: 0,
            coarse_chunks: None,
            stale_coarse: BTreeSet::new(),
            cube_levels: None,
            relief: None,
            chunk_accounts,
            source_revision: revisions.source,
            projected_revision: None,
            deferring: Vec::new(),
            global_sync_state: next_mesh_state(),
            sync_seq: 0,
            sync_touched: BTreeMap::new(),
            world_origin: revisions.world_origin,
            rebase_revision: revisions.rebase,
        };
        let coordinates: Vec<_> = scene
            .voxel_world
            .resident_chunks()
            .map(|(coordinate, _)| coordinate)
            .collect();
        // Part of building the projection: no version bump.
        let colliders = scene.prepare_colliders(&coordinates);
        scene.install_prepared(coordinates.into_iter().zip(colliders));
        Ok(scene)
    }

    pub fn solid_voxel_count(&self) -> usize {
        self.solid_voxel_count
    }

    /// Dual-contouring cells pinched to one vertex across every chunk mesh.
    pub fn multi_loop_cells(&self) -> u64 {
        self.multi_loop_cells
    }

    pub fn voxel_size(&self) -> f64 {
        self.voxel_size
    }

    pub fn chunk_size(&self) -> u32 {
        self.chunk_size
    }

    /// Every solid voxel address, sorted. Computed from the chunks on each call.
    pub fn solid_voxels(&self) -> Vec<[i64; 3]> {
        self.material_voxels()
            .into_iter()
            .map(|voxel| voxel.address)
            .collect()
    }

    /// Every solid voxel with its material and state, sorted by address.
    /// Computed from the chunks on each call.
    pub fn material_voxels(&self) -> Vec<MaterialVoxel> {
        let grid = self.voxel_world.grid();
        let mut voxels: Vec<_> = self
            .voxel_world
            .resident_chunks()
            .flat_map(|(coordinate, chunk)| {
                chunk.iter().filter_map(move |(local, value)| {
                    material_voxel_at(grid, coordinate, local, value)
                })
            })
            .collect();
        voxels.sort_unstable();
        voxels
    }

    /// The signed density at `address` (negative inside, in voxel units),
    /// or `None` outside the resident chunks. A voxel without an explicit
    /// density reads -0.5 when solid and 0.5 when empty.
    pub fn density(&self, address: [i64; 3]) -> Option<f32> {
        let grid = self.voxel_world.grid();
        let (coordinate, local) =
            grid.voxel_to_chunk_local(VoxelCoord::new(address[0], address[1], address[2]));
        self.voxel_world.get(coordinate)?.density(local)
    }

    /// The voxel at `address`, if solid.
    pub fn material_voxel(&self, address: [i64; 3]) -> Option<MaterialVoxel> {
        let grid = self.voxel_world.grid();
        let (coordinate, local) =
            grid.voxel_to_chunk_local(VoxelCoord::new(address[0], address[1], address[2]));
        let value = self.voxel_world.get(coordinate)?.get(local)?;
        material_voxel_at(grid, coordinate, local, value)
    }

    /// Chunk meshes in chunk order.
    pub fn mesh_chunks(&self) -> impl ExactSizeIterator<Item = &VoxelMeshChunk> + '_ {
        self.mesh_chunks.values().map(|chunk| chunk.as_ref())
    }

    pub const fn mesh_options(&self) -> &SurfaceMeshOptions {
        &self.mesh_options
    }

    /// Whether chunks build their distance fields
    /// (`SurfaceMeshOptions::distance_fields`).
    pub fn distance_fields(&self) -> bool {
        self.mesh_options.distance_fields
    }

    /// Build every resident chunk's distance field, or drop them all: the
    /// renderer's distance-field occlusion was selected or deselected. The
    /// meshes, colliders, voxels and source revision are unchanged; the
    /// refreshed chunks are the next mesh update's dirty chunks, so a
    /// projection republishes their fields alone. Nothing happens when the
    /// setting is already so.
    pub fn set_distance_fields(&mut self, enabled: bool) {
        if self.mesh_options.distance_fields == enabled {
            return;
        }
        self.mesh_options.distance_fields = enabled;
        if self.cube_levels.is_some() {
            self.cube_levels = Some(cube_levels::KeptLevels::build(
                &self.voxel_world,
                &self.mesh_options,
            ));
        }
        let coordinates: Vec<ChunkCoord> = self.mesh_chunks.keys().copied().collect();
        let refreshed: Vec<(ChunkCoord, VoxelMeshChunk)> =
            surface_collision::in_parallel(&coordinates, |coordinate| {
                self.mesh_chunks.get(&coordinate).and_then(|retained| {
                    refresh_distance_field(&self.voxel_world, coordinate, retained, enabled)
                        .map(|chunk| (coordinate, chunk))
                })
            })
            .into_iter()
            .flatten()
            .collect();
        if refreshed.is_empty() {
            return;
        }
        let rebuilt_chunks = refreshed.len();
        let mut dirty_chunks = Vec::with_capacity(rebuilt_chunks);
        for (coordinate, chunk) in refreshed {
            self.mesh_chunks.insert(coordinate, Arc::new(chunk));
            dirty_chunks.push(coordinate.to_array());
        }
        let previous_mesh_state = std::mem::replace(&mut self.mesh_state, next_mesh_state());
        self.global_sync_state = self.mesh_state;
        self.sync_touched.clear();
        self.mesh_update = VoxelChunkMeshUpdate {
            source_revision: self.source_revision,
            previous_mesh_state: Some(previous_mesh_state),
            surface_mode: self.mesh_options.mode,
            dirty_chunks,
            rebuilt_chunks,
            reused_chunks: self.mesh_chunks.len() - rebuilt_chunks,
            removed_chunks: 0,
            mesh_microseconds: 0,
            collider_microseconds: 0,
        };
        self.record_mesh_update(&BTreeSet::new());
    }

    /// Count these material slots, and no others, as glowing in what far cubes
    /// are made of ([`Self::cube_levels`]). The levels take in the chunks that
    /// show one that begins or ends to as they do an edit.
    pub fn set_glowing_materials(&mut self, slots: BTreeSet<u16>) {
        let turned = &slots ^ &self.mesh_options.glowing;
        if let Some(levels) = &mut self.cube_levels {
            let shows = |mesh: &VoxelMeshChunk| {
                let mut groups = mesh.groups.iter();
                groups.any(|group| turned.contains(&group.material_slot))
            };
            let chunks = self.mesh_chunks.iter();
            levels.changed(chunks.filter(|(_, mesh)| shows(mesh)).map(|(at, _)| *at));
        }
        self.mesh_options.glowing = slots;
    }

    /// Replace the surface modes and characters. Every chunk is remeshed and
    /// its collision rebuilt from what is drawn; the voxels, static meshes,
    /// collision materials, source revision and world origin are kept. A
    /// failed rebuild leaves the scene unchanged.
    pub fn set_mesh_options(
        &mut self,
        options: SurfaceMeshOptions,
    ) -> Result<(), CollisionSceneError> {
        let mut candidate = Self::build_from_voxel_world_at_revision(
            self.voxel_size,
            self.chunk_size,
            self.voxel_world.clone(),
            SceneBuildRevision {
                source: self.source_revision,
                world_origin: self.world_origin,
                rebase: self.rebase_revision,
            },
            options,
        )?;
        if !self.noncollidable_materials.is_empty() {
            candidate.set_noncollidable_materials(self.noncollidable_materials.clone());
        }
        candidate
            .projection
            .copy_static_meshes_from(&self.projection);
        let keep = self.keeps_coarse_meshes();
        candidate.keep_coarse_meshes(keep, keep);
        candidate.relief = self.relief.as_ref().map(relief::KeptRelief::renewed);
        *self = candidate;
        Ok(())
    }

    /// Whether a distant chunk can be drawn coarse: the chunk edge is even.
    /// Cubes are drawn from their levels ([`Self::cube_levels`]), and
    /// reconstructed surfaces, with cubes that carry terrain layers, from their
    /// chunks' coarse meshes.
    pub fn has_coarse_meshes(&self) -> bool {
        self.chunk_size.is_multiple_of(2)
    }

    /// Whether its cubes are drawn from their levels while it keeps them
    /// ([`Self::cube_levels`]).
    pub fn has_cube_levels(&self) -> bool {
        self.has_coarse_meshes()
            && (self.mesh_options.all_greedy() || self.mesh_options.cubes_apart())
    }

    /// Whether its distant chunks have coarse meshes of their own, of all they
    /// draw or of their reconstructed surface.
    pub fn coarse_chunk_by_chunk(&self) -> bool {
        self.has_coarse_meshes() && !self.mesh_options.all_greedy()
    }

    /// The meshes distant chunks are drawn with, in input order: their
    /// reconstructed materials from a lattice twice as coarse, with skirts
    /// (`svc_mesh::mesh_chunk_coarse_in_world`), built in parallel, and the
    /// time spent meshing them. Drawing only: collision and picking keep
    /// each chunk's own mesh. `None` for a chunk without a mesh, or for
    /// every chunk of a scene of cubes alone. Of a scene that keeps its
    /// reconstructed surface apart it is that surface alone.
    pub fn coarse_mesh_chunks(&self, chunks: &[[i64; 3]]) -> CoarseMeshes {
        let coordinates: Vec<_> = chunks
            .iter()
            .map(|chunk| ChunkCoord::new(chunk[0], chunk[1], chunk[2]))
            .collect();
        let built = surface_collision::in_parallel(&coordinates, |coordinate| {
            if !self.coarse_chunk_by_chunk() || !self.mesh_chunks.contains_key(&coordinate) {
                return None;
            }
            let started = Instant::now();
            let grid = self.voxel_world.grid();
            self.voxel_world.get(coordinate)?;
            let mesh = svc_mesh::mesh_chunk_coarse_in_world(
                &self.voxel_world,
                coordinate,
                &self.mesh_options,
            )?;
            Some(mesh.map_err(CollisionSceneError::Mesh).map(|mesh| {
                let mesh = place_mesh(grid, coordinate, VoxelMesh::Triangles(Box::new(mesh)));
                (mesh, started.elapsed().as_micros() as u64)
            }))
        });
        let mut microseconds = 0_u64;
        let meshes = built
            .into_iter()
            .map(|mesh| {
                mesh.map(|mesh| {
                    mesh.map(|(mesh, time)| {
                        microseconds = microseconds.saturating_add(time);
                        mesh
                    })
                })
            })
            .collect();
        CoarseMeshes {
            meshes,
            microseconds,
        }
    }

    /// The coarse mesh of one chunk; see [`Self::coarse_mesh_chunks`].
    pub fn coarse_mesh_chunk(
        &self,
        chunk: [i64; 3],
    ) -> Option<Result<VoxelMeshChunk, CollisionSceneError>> {
        self.coarse_mesh_chunks(&[chunk]).meshes.pop().flatten()
    }

    /// Keep every meshed chunk's coarse mesh beside its mesh, for a
    /// presentation that draws distant chunks coarse, or drop them. Turning
    /// them on builds them all here, in parallel; after that each change
    /// builds the coarse meshes it reaches off the caller's thread: a
    /// deferred residency change with its meshes, a synchronous change in a
    /// follow-up ([`DeferredChunkRebuild::coarse`]), and until then the
    /// chunks it reached have none. Either way consumers compare every chunk
    /// once. A scene that has none ([`Self::has_coarse_meshes`]) keeps none.
    /// Cubes have their levels instead, which every change leaves as
    /// they were until a worker has taken it in
    /// ([`Self::rebuild_cube_levels`]).
    pub fn set_coarse_meshes(&mut self, keep: bool) {
        self.keep_coarse_meshes(keep, keep);
    }

    /// [`Self::set_coarse_meshes`] for its chunks' coarse meshes and for the
    /// levels of its cubes, each where it has them. Whether either changed.
    pub fn keep_coarse_meshes(&mut self, chunks: bool, levels: bool) -> bool {
        let chunks = chunks && self.coarse_chunk_by_chunk();
        let levels = levels && self.has_cube_levels();
        if (chunks, levels) == (self.coarse_chunks.is_some(), self.cube_levels.is_some()) {
            return false;
        }
        if levels != self.cube_levels.is_some() {
            self.cube_levels = levels
                .then(|| cube_levels::KeptLevels::build(&self.voxel_world, &self.mesh_options));
        }
        if chunks != self.coarse_chunks.is_some() {
            self.stale_coarse.clear();
            self.coarse_chunks = chunks.then(|| {
                let coordinates: Vec<_> = self.mesh_chunks.keys().copied().collect();
                let source = self.rebuild_source();
                source
                    .coarse_meshes(&coordinates)
                    .into_iter()
                    .filter_map(|(coordinate, mesh)| mesh.map(|mesh| (coordinate, mesh)))
                    .collect()
            });
        }
        self.mesh_state = next_mesh_state();
        self.mesh_history.clear();
        self.mesh_history_chunks = 0;
        true
    }

    /// Whether the scene keeps what its distant chunks are drawn from.
    pub fn keeps_coarse_meshes(&self) -> bool {
        self.coarse_chunks.is_some() || self.cube_levels.is_some()
    }

    /// Whether it keeps its chunks' coarse meshes ([`Self::coarse_mesh`]).
    pub fn keeps_coarse_chunks(&self) -> bool {
        self.coarse_chunks.is_some()
    }

    /// A chunk's kept coarse mesh: `None` when the scene keeps none, or the
    /// chunk's is not built yet or it has no mesh.
    pub fn coarse_mesh(&self, chunk: [i64; 3]) -> Option<&Arc<VoxelMeshChunk>> {
        self.coarse_chunks
            .as_ref()?
            .get(&ChunkCoord::new(chunk[0], chunk[1], chunk[2]))
    }

    /// Whether a synchronous change left chunks without their coarse mesh
    /// ([`DeferredChunkRebuild::coarse`] builds them).
    pub fn has_stale_coarse_meshes(&self) -> bool {
        !self.stale_coarse.is_empty()
    }

    /// The mesh of one chunk, if it has one.
    pub fn mesh_chunk(&self, chunk: [i64; 3]) -> Option<&VoxelMeshChunk> {
        self.mesh_chunks
            .get(&ChunkCoord::new(chunk[0], chunk[1], chunk[2]))
            .map(|chunk| chunk.as_ref())
    }

    /// [`Self::mesh_chunk`] as the scene shares it.
    pub fn shared_mesh_chunk(&self, chunk: [i64; 3]) -> Option<&Arc<VoxelMeshChunk>> {
        self.mesh_chunks
            .get(&ChunkCoord::new(chunk[0], chunk[1], chunk[2]))
    }

    pub fn mesh_update(&self) -> &VoxelChunkMeshUpdate {
        &self.mesh_update
    }

    /// Identity of the current chunk meshes. Two scenes with the same state
    /// have the same meshes. When `mesh_update().previous_mesh_state` is the
    /// state a consumer last saw, `mesh_update().dirty_chunks` names every
    /// chunk mesh that changed since then; [`Self::dirty_chunks_since`]
    /// answers for a consumer several changes behind.
    pub const fn mesh_state(&self) -> u64 {
        self.mesh_state
    }

    /// Every chunk whose mesh changed or went since the scene had
    /// `mesh_state`, in chunk order: none when it still has it. `None` when
    /// that state is not among the recent local changes (a rebuilt scene, or
    /// a consumer too many changes behind); compare every chunk then.
    pub fn dirty_chunks_since(&self, mesh_state: u64) -> Option<Vec<[i64; 3]>> {
        if mesh_state == self.mesh_state {
            return Some(Vec::new());
        }
        // Newest first, so a consumer one change behind reads one entry.
        let mut dirty = BTreeSet::new();
        for (before, changed) in self.mesh_history.iter().rev() {
            dirty.extend(changed.iter().copied());
            if *before == mesh_state {
                return Some(dirty.into_iter().collect());
            }
        }
        None
    }

    pub const fn source_revision(&self) -> VoxelSourceRevision {
        self.source_revision
    }

    /// The revision the meshes and colliders show: the source revision,
    /// or the one before a deferred residency change still rebuilding them.
    pub const fn projection_revisions(&self) -> VoxelProjectionRevisions {
        VoxelProjectionRevisions::coherent(match self.projected_revision {
            Some(revision) => revision,
            None => self.source_revision,
        })
    }

    pub const fn world_origin(&self) -> WorldOrigin {
        self.world_origin
    }

    pub const fn rebase_revision(&self) -> u64 {
        self.rebase_revision
    }

    /// This scene in the frame of `target`. Nothing is remeshed or rebuilt:
    /// the voxels, meshes and collision shapes are shared with this scene,
    /// each chunk mesh is placed again, and the collision projection carries
    /// the move ([`CollisionProjection::rebase`]), so the cost follows the
    /// resident chunk count only through those placements.
    fn rebased_candidate(
        &self,
        target: WorldOrigin,
        rebase_revision: u64,
    ) -> Result<Self, CollisionSceneError> {
        let target_cell = target.cell();
        let previous = self.world_origin.cell();
        let delta = WorldVec::new(
            (i128::from(previous[0]) - i128::from(target_cell[0])) as f64,
            (i128::from(previous[1]) - i128::from(target_cell[1])) as f64,
            (i128::from(previous[2]) - i128::from(target_cell[2])) as f64,
        );
        let mut candidate = self.clone();
        candidate.voxel_world = candidate.voxel_world.with_world_origin(WorldPos::new(
            -(target_cell[0] as f64),
            -(target_cell[1] as f64),
            -(target_cell[2] as f64),
        ));
        let grid = candidate.voxel_world.grid();
        candidate
            .projection
            .rebase(grid, delta)
            .map_err(CollisionSceneError::StaticMeshRebase)?;
        candidate.mesh_chunks = self
            .mesh_chunks
            .iter()
            .map(|(coordinate, mesh)| (*coordinate, placed_in(grid, mesh.clone())))
            .collect();
        if let Some(coarse) = &self.coarse_chunks {
            candidate.coarse_chunks = Some(
                coarse
                    .iter()
                    .map(|(coordinate, mesh)| (*coordinate, placed_in(grid, mesh.clone())))
                    .collect(),
            );
        }
        candidate.cube_levels = self.cube_levels.as_ref().map(|kept| kept.rebased(grid));
        candidate.relief = self.relief.as_ref().map(|kept| kept.rebased(grid));
        // Every mesh moved: readers compare them all, as after a build.
        candidate.mesh_update = VoxelChunkMeshUpdate {
            source_revision: self.source_revision,
            previous_mesh_state: None,
            surface_mode: self.mesh_options.mode,
            dirty_chunks: self
                .mesh_chunks
                .keys()
                .map(|coordinate| coordinate.to_array())
                .collect(),
            rebuilt_chunks: 0,
            reused_chunks: self.mesh_chunks.len(),
            removed_chunks: 0,
            mesh_microseconds: 0,
            collider_microseconds: 0,
        };
        candidate.mesh_state = next_mesh_state();
        candidate.mesh_history.clear();
        candidate.mesh_history_chunks = 0;
        // The voxels are as they were, so a deferred rebuild still building
        // stays good: its collider parts stand where these do (see
        // `CollisionProjection::rebase`) and its meshes are placed in this
        // frame as they install.
        candidate.world_origin = target;
        candidate.rebase_revision = rebase_revision;
        Ok(candidate)
    }

    pub fn resident_chunk_count(&self) -> usize {
        self.voxel_world.resident_len()
    }

    pub fn resident_chunk_coordinates(&self) -> Vec<[i64; 3]> {
        self.voxel_world
            .resident_chunks()
            .map(|(coordinate, _)| coordinate.to_array())
            .collect()
    }

    /// The collision between two corners.
    pub fn near_collision(&self, min: WorldPos, max: WorldPos) -> NearCollision {
        self.projection.near_collision(min, max)
    }

    pub fn projection_version(&self) -> u64 {
        self.projection.version()
    }

    /// The collision shapes a Dynamics world binds as its static environment.
    pub fn bind_dynamics_environment(
        &self,
        solver: &mut DynamicsSolver,
    ) -> DynamicsEnvironmentReceipt {
        solver.bind_environment(&self.projection)
    }

    pub fn collider_chunk_count(&self) -> usize {
        self.projection.collider_count()
    }

    pub fn has_collider_chunk(&self, chunk: [i64; 3]) -> bool {
        self.projection
            .has_collider(ChunkCoord::new(chunk[0], chunk[1], chunk[2]))
    }

    /// The retained voxel authority that owns this scene's collision and
    /// mesh derivations. Consumers may derive another named Engine
    /// projection from it, but do not receive mutable voxel storage through
    /// this read-only access.
    pub fn voxel_world(&self) -> &VoxelWorld {
        &self.voxel_world
    }

    /// The height where the run of collidable voxels containing `point` ends
    /// below it, or `None` when `point` is not in a collidable voxel. The
    /// walk down stops at `floor`.
    pub fn collidable_voxel_run_bottom(&self, point: [f64; 3], floor: f64) -> Option<f64> {
        let grid = self.voxel_world.grid();
        let solid = |chunk: &VoxelChunk, local| {
            chunk.get(local).is_some_and(|value| {
                value
                    .material()
                    .is_some_and(|material| !self.noncollidable_materials.contains(&material.raw()))
            })
        };
        let mut cell = grid.world_to_voxel(WorldPos::new(point[0], point[1], point[2]));
        let (mut coordinate, mut local) = grid.voxel_to_chunk_local(cell);
        let mut chunk = self.voxel_world.get(coordinate)?;
        if !solid(chunk, local) {
            return None;
        }
        // The walk reads its chunk straight until it leaves it below.
        loop {
            let bottom = grid.voxel_min_world(cell).y;
            if bottom <= floor {
                return Some(bottom);
            }
            let below = if local.y > 0 {
                (chunk, LocalVoxelCoord::new(local.x, local.y - 1, local.z))
            } else {
                coordinate = ChunkCoord::new(coordinate.x, coordinate.y - 1, coordinate.z);
                let Some(chunk) = self.voxel_world.get(coordinate) else {
                    return Some(bottom);
                };
                (
                    chunk,
                    LocalVoxelCoord::new(local.x, grid.chunk_dims().y() - 1, local.z),
                )
            };
            if !solid(below.0, below.1) {
                return Some(bottom);
            }
            (chunk, local) = below;
            cell.y -= 1;
        }
    }

    /// Where the run of collidable voxels containing `point` ends along
    /// `axis` (0 X, 1 Y, 2 Z), toward positive or negative, as that axis's
    /// coordinate; `None` when `point` is not in a collidable voxel. The walk
    /// stops `limit` along. [`Self::collidable_voxel_run_bottom`] is the
    /// downward walk the planar columns take.
    pub fn collidable_voxel_run_end(
        &self,
        point: [f64; 3],
        axis: usize,
        positive: bool,
        limit: f64,
    ) -> Option<f64> {
        let grid = self.voxel_world.grid();
        let solid = |cell: VoxelCoord| {
            let (coordinate, local) = grid.voxel_to_chunk_local(cell);
            self.voxel_world
                .get(coordinate)
                .and_then(|chunk| chunk.get(local))
                .is_some_and(|value| {
                    value.material().is_some_and(|material| {
                        !self.noncollidable_materials.contains(&material.raw())
                    })
                })
        };
        let mut cell = grid.world_to_voxel(WorldPos::new(point[0], point[1], point[2]));
        if !solid(cell) {
            return None;
        }
        let size = grid.voxel_size();
        let start = point[axis];
        loop {
            let low = [
                grid.voxel_min_world(cell).x,
                grid.voxel_min_world(cell).y,
                grid.voxel_min_world(cell).z,
            ][axis];
            let end = if positive { low + size } else { low };
            if (end - start).abs() >= limit {
                return Some(end);
            }
            let step = if positive { 1 } else { -1 };
            match axis {
                0 => cell.x += step,
                1 => cell.y += step,
                _ => cell.z += step,
            }
            if !solid(cell) {
                return Some(end);
            }
        }
    }

    pub fn contains_point(&self, point: [f64; 3]) -> bool {
        self.projection
            .contains_point(WorldPos::new(point[0], point[1], point[2]))
    }

    pub fn raycast(
        &self,
        origin: [f64; 3],
        direction: [f64; 3],
        max_distance: f64,
    ) -> Option<CollisionRayHit> {
        self.projection
            .raycast(
                Ray::new(
                    WorldPos::new(origin[0], origin[1], origin[2]),
                    WorldVec::new(direction[0], direction[1], direction[2]),
                ),
                max_distance,
            )
            .map(|hit| CollisionRayHit {
                voxel: hit.voxel.to_array(),
                face: hit.face,
                point: hit.point.to_array(),
                normal: [hit.normal.x, hit.normal.y, hit.normal.z],
                distance: hit.distance,
            })
    }

    /// Cast against the coherent voxel projection plus the caller-supplied
    /// static-mesh projection. Voxel-only editing continues to use [`Self::raycast`].
    pub fn raycast_world(
        &self,
        origin: [f64; 3],
        direction: [f64; 3],
        max_distance: f64,
    ) -> Option<SpatialCollisionHit> {
        self.projection
            .raycast_world(
                Ray::new(
                    WorldPos::new(origin[0], origin[1], origin[2]),
                    WorldVec::new(direction[0], direction[1], direction[2]),
                ),
                max_distance,
            )
            .map(|hit| match hit {
                CollisionHit::Voxel(hit) => SpatialCollisionHit::Voxel(CollisionRayHit {
                    voxel: hit.voxel.to_array(),
                    face: hit.face,
                    point: hit.point.to_array(),
                    normal: [hit.normal.x, hit.normal.y, hit.normal.z],
                    distance: hit.distance,
                }),
                CollisionHit::StaticMesh(hit) => SpatialCollisionHit::StaticMesh(hit),
            })
    }

    /// Whether another scene has the same collision in the same place, by
    /// comparing the collision itself: every query answers alike in both.
    pub fn collides_as(&self, other: &Self) -> bool {
        self.noncollidable_materials == other.noncollidable_materials
            && self.voxel_world.holds_as(&other.voxel_world)
            && self.projection.collides_as(&other.projection)
    }

    /// The voxel chunk and static-mesh colliders meeting the box
    /// `min..max`, nearest its centre first, with their parts there, up to
    /// `budget` wire lines in all ([`svc_collision::CollisionProjection::inspect_region`]).
    pub fn inspect_collision_region(
        &self,
        min: [f64; 3],
        max: [f64; 3],
        budget: usize,
    ) -> Vec<InspectedCollider> {
        self.projection.inspect_region(
            WorldPos::new(min[0], min[1], min[2]),
            WorldPos::new(max[0], max[1], max[2]),
            budget,
        )
    }

    /// At most `limit` collision triangles and voxel cuboids meeting the box
    /// `min..max` ([`svc_collision::CollisionProjection::collision_parts`]).
    pub fn collision_parts(&self, min: [f64; 3], max: [f64; 3], limit: usize) -> CollisionParts {
        self.projection.collision_parts(
            WorldPos::new(min[0], min[1], min[2]),
            WorldPos::new(max[0], max[1], max[2]),
            limit,
        )
    }

    pub fn static_mesh_collision_revision(&self) -> u64 {
        self.projection.static_mesh_revision()
    }

    /// Read one retained collision-resident mesh instance's authored identity
    /// and current pose for a bounded call-local Engine service. The returned
    /// value does not expose the retained shape or create a second authority.
    pub fn static_mesh_instance(
        &self,
        id: StaticMeshInstanceId,
    ) -> Option<(StaticMeshAssetId, StaticMeshTransform)> {
        self.projection.static_mesh_instance(id)
    }

    /// Stable identity for the retained static-mesh collision topology. Pose
    /// is excluded only for explicitly admitted moving instances; all other
    /// retained instances keep their complete pose in the identity.
    pub fn static_mesh_collision_topology_hash_excluding_pose(
        &self,
        moving_instances: &std::collections::BTreeSet<StaticMeshInstanceId>,
    ) -> u64 {
        self.projection
            .static_mesh_collision_topology_hash_excluding_pose(moving_instances)
    }

    /// Number of caller-owned static collision assets currently admitted into
    /// the derived projection.
    pub fn projection_static_mesh_asset_count(&self) -> usize {
        self.projection.static_mesh_asset_count()
    }

    /// Number of caller-owned static collision instances currently admitted
    /// into the derived projection.
    pub fn projection_static_mesh_instance_count(&self) -> usize {
        self.projection.static_mesh_instance_count()
    }

    pub fn replace_static_mesh_colliders(
        &mut self,
        assets: impl IntoIterator<Item = StaticMeshColliderAsset>,
        instances: impl IntoIterator<Item = StaticMeshColliderInstance>,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        self.projection.replace_static_meshes(assets, instances)
    }

    /// Incremental authored collision residency in the current local origin frame.
    pub fn apply_static_mesh_residency(
        &mut self,
        assets: impl IntoIterator<Item = StaticMeshColliderAsset>,
        instances: impl IntoIterator<Item = StaticMeshColliderInstance>,
        removed_assets: impl IntoIterator<Item = StaticMeshAssetId>,
        removed_instances: impl IntoIterator<Item = StaticMeshInstanceId>,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        self.projection.apply_static_mesh_residency(
            assets,
            instances,
            removed_assets,
            removed_instances,
        )
    }

    /// The static-mesh colliders, to plan a residency delta against off
    /// this scene ([`StaticMeshCollisionProjection::plan_residency`]).
    pub fn static_mesh_projection(&self) -> &StaticMeshCollisionProjection {
        self.projection.static_meshes()
    }

    /// Install a static-mesh delta planned against [`Self::static_mesh_projection`]
    /// and baked away from the scene; one planned before a later change is
    /// refused (`StaticMeshCollisionError::Superseded`).
    pub fn install_static_mesh_residency(
        &mut self,
        plan: StaticMeshResidencyPlan,
        baked: StaticMeshBaked,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        self.projection.install_static_mesh_residency(plan, baked)
    }

    /// Select collision participation independently of retained visual voxels.
    /// Material slots omitted from this set retain ordinary solid collision.
    pub fn noncollidable_materials(&self) -> &BTreeSet<u16> {
        &self.noncollidable_materials
    }

    pub fn set_noncollidable_materials(&mut self, materials: BTreeSet<u16>) {
        self.noncollidable_bits = build_material_bitset(&materials);
        self.noncollidable_materials = materials;
        let coordinates: Vec<_> = self
            .voxel_world
            .resident_chunks()
            .map(|(coordinate, _)| coordinate)
            .collect();
        let colliders = self.prepare_colliders(&coordinates);
        self.install_prepared(coordinates.into_iter().zip(colliders));
        self.projection.touch();
        self.global_sync_state = next_mesh_state();
        self.sync_touched.clear();
    }

    /// What rebuilding chunks reads, lent from this scene.
    fn rebuild_source(&self) -> RebuildSource<'_> {
        RebuildSource {
            world: &self.voxel_world,
            options: &self.mesh_options,
            noncollidable: &self.noncollidable_materials,
            projection: &self.projection,
        }
    }

    /// What rebuilding `dirty` chunks reads, for a worker thread: the voxels
    /// in `dirty` plus their neighbour halo, and the colliders `dirty` may
    /// keep. Chunks are shared via `Arc`, not copied.
    #[cfg(test)]
    pub(crate) fn rebuild_snapshot(&self, dirty: &BTreeSet<ChunkCoord>) -> RebuildSnapshot {
        self.rebuild_snapshot_for(dirty, &BTreeSet::new(), None)
    }

    pub(crate) fn snapshot_halo(&self) -> i64 {
        if self.mesh_options.distance_fields {
            svc_mesh::distance_field_reach_voxels(self.chunk_size)
                .div_ceil(self.chunk_size)
                .max(1) as i64
        } else {
            1
        }
    }

    pub(crate) fn rebuild_snapshot_for(
        &self,
        dirty: &BTreeSet<ChunkCoord>,
        field_dirty: &BTreeSet<ChunkCoord>,
        coarse: Option<&BTreeSet<ChunkCoord>>,
    ) -> RebuildSnapshot {
        let resident = self.voxel_world.resident_len();
        let seed_count = dirty.len() + field_dirty.len() + coarse.map_or(0, BTreeSet::len);
        let halo = self.snapshot_halo();
        let side = (2 * halo + 1) as usize;
        let reach_volume = side * side * side;
        let world = if seed_count.saturating_mul(reach_volume).saturating_mul(2) >= resident {
            self.voxel_world.clone()
        } else {
            let mut part = VoxelWorld::new(self.voxel_world.grid());
            for &center in dirty
                .iter()
                .chain(field_dirty.iter())
                .chain(coarse.into_iter().flatten())
            {
                let span = if dirty.contains(&center) || field_dirty.contains(&center) {
                    halo
                } else {
                    1
                };
                for z in -span..=span {
                    for y in -span..=span {
                        for x in -span..=span {
                            let at = ChunkCoord::new(center.x + x, center.y + y, center.z + z);
                            if let Some(held) = self.voxel_world.get_shared(at) {
                                part.insert_shared(at, Arc::clone(held));
                            }
                        }
                    }
                }
            }
            part
        };
        RebuildSnapshot {
            world,
            options: self.mesh_options.clone(),
            noncollidable: self.noncollidable_materials.clone(),
            projection: self.projection.chunk_subset(dirty.iter().copied()),
        }
    }

    /// Rebuild `dirty` chunks from the current voxels
    /// ([`RebuildSource::rebuild`]).
    pub(crate) fn rebuild_chunks(
        &self,
        changed: &BTreeSet<ChunkCoord>,
        dirty: &BTreeSet<ChunkCoord>,
        field_dirty: &BTreeSet<ChunkCoord>,
    ) -> Result<ChunkRebuild, CollisionSceneError> {
        self.rebuild_source()
            .rebuild(changed, dirty, field_dirty, None, &BTreeMap::new())
    }

    /// Rebuild what `edit` reaches, just written: of a chunk whose mesh is
    /// of the voxels before it, only the part the edit reaches.
    pub(crate) fn rebuild_edited(
        &self,
        edit: &EditReach,
    ) -> Result<ChunkRebuild, CollisionSceneError> {
        let parts = edit
            .parts
            .iter()
            .filter(|(chunk, _)| {
                !self
                    .deferring
                    .iter()
                    .any(|(_, dirty)| dirty.contains(chunk))
            })
            .filter_map(|(chunk, reach)| Some((*chunk, (self.mesh_chunks.get(chunk)?, reach))))
            .collect();
        self.rebuild_source()
            .rebuild(&edit.changed, &edit.dirty, &edit.field_dirty, None, &parts)
    }

    /// What an edit of `changes`, just written, reaches.
    pub(crate) fn edit_reach(&self, changes: &[(VoxelCoord, VoxelChange)]) -> EditReach {
        let grid = self.voxel_world.grid();
        let mut edit = EditReach::default();
        // Changes come in runs of one chunk, and those at the same sides of it
        // reach the same neighbours.
        let extent = grid.chunk_dims().to_array();
        let field_reach = svc_mesh::distance_field_reach_voxels(self.chunk_size);
        let sides = |local: [u32; 3], reach: u32| {
            let near = |axis: usize| {
                let (low, high) = (local[axis] < reach, local[axis] + reach >= extent[axis]);
                (u32::from(low) | u32::from(high) << 1) << (2 * axis)
            };
            1u64 << (near(0) | near(1) | near(2))
        };
        let mut last = None;
        let (mut meshed, mut fields) = (0u64, 0u64);
        for (voxel, change) in changes {
            let (chunk, local) = grid.voxel_to_chunk_local(*voxel);
            if last != Some(chunk) {
                edit.changed.insert(chunk);
                last = Some(chunk);
                (meshed, fields) = (0, 0);
            }
            let local = [local.x, local.y, local.z];
            // Cubes read one cell past their chunk.
            let at = sides(local, 1);
            if self.mesh_options.all_greedy() && meshed & at == 0 {
                meshed |= at;
                edit.dirty.extend(self.mesh_neighbourhood_of_voxel(*voxel));
            }
            let at = sides(local, field_reach);
            if *change == VoxelChange::Solidity && fields & at == 0 {
                fields |= at;
                edit.field_dirty
                    .extend(self.field_neighbourhood_of_voxel(*voxel));
            }
        }
        if !self.mesh_options.all_greedy() {
            edit.parts =
                svc_mesh::reached_chunks(&grid, &self.mesh_options, changes.iter().copied());
            edit.parts.retain(|chunk, _| {
                edit.changed.contains(chunk) || self.voxel_world.get(*chunk).is_some()
            });
            edit.dirty.extend(edit.parts.keys());
        }
        edit
    }

    fn prepare_collider(
        &self,
        coordinate: ChunkCoord,
        mesh: Option<&VoxelMeshChunk>,
    ) -> Option<PreparedChunkParts> {
        self.rebuild_source()
            .prepare_collider(coordinate, mesh, None)
    }

    /// The colliders of `coordinates`, built in parallel from their current
    /// voxels and meshes.
    fn prepare_colliders(&self, coordinates: &[ChunkCoord]) -> Vec<Option<PreparedChunkParts>> {
        surface_collision::in_parallel(coordinates, |coordinate| {
            self.prepare_collider(
                coordinate,
                self.mesh_chunks.get(&coordinate).map(|mesh| mesh.as_ref()),
            )
        })
    }

    /// Install prepared colliders in order; `None` removes a chunk's. Does
    /// not bump the projection version.
    fn install_prepared(
        &mut self,
        colliders: impl IntoIterator<Item = (ChunkCoord, Option<PreparedChunkParts>)>,
    ) {
        for (coordinate, prepared) in colliders {
            match prepared {
                Some(parts) => self.projection.install_chunk_parts(coordinate, parts),
                None => self.projection.remove_chunk(coordinate),
            }
        }
    }

    /// Chunks whose mesh depends on voxels in `owner`: the owner and its
    /// resident face neighbours, or all those around it where meshes read
    /// across edges and corners ([`Self::meshes_read_diagonally`]).
    pub(crate) fn mesh_neighbourhood(&self, owner: ChunkCoord) -> Vec<ChunkCoord> {
        const FACES: [(i64, i64, i64); 6] = [
            (-1, 0, 0),
            (1, 0, 0),
            (0, -1, 0),
            (0, 1, 0),
            (0, 0, -1),
            (0, 0, 1),
        ];
        let mut chunks = vec![owner];
        let mut consider = |(x, y, z): (i64, i64, i64)| {
            let candidate = ChunkCoord::new(owner.x + x, owner.y + y, owner.z + z);
            if (x, y, z) != (0, 0, 0) && self.voxel_world.get(candidate).is_some() {
                chunks.push(candidate);
            }
        };
        if !self.meshes_read_diagonally() {
            FACES.into_iter().for_each(&mut consider);
        } else {
            let reach = self.mesh_reach_chunks();
            for x in -reach..=reach {
                for y in -reach..=reach {
                    for z in -reach..=reach {
                        consider((x, y, z));
                    }
                }
            }
        }
        chunks
    }

    /// How many chunks away a chunk's mesh reads voxels: one, unless chunks
    /// are smaller than the reach of a reconstructed surface's occlusion.
    fn mesh_reach_chunks(&self) -> i64 {
        let occluded = !self.mesh_options.all_greedy() && self.mesh_options.vertex_occlusion > 0.0;
        if occluded {
            i64::from(svc_mesh::VERTEX_OCCLUSION_REACH.div_ceil(self.chunk_size))
        } else {
            1
        }
    }

    /// Whether a chunk's mesh reads the cells diagonal to its own: the samples
    /// of a reconstructed surface, and the shade at a cube's corner.
    fn meshes_read_diagonally(&self) -> bool {
        !self.mesh_options.all_greedy() || self.mesh_options.vertex_occlusion > 0.0
    }

    /// Chunks of a session of cubes whose mesh depends on the voxel at
    /// `voxel`: its own chunk, plus a resident neighbour only when the voxel
    /// lies on their shared boundary (edges and corners too as in
    /// [`Self::mesh_neighbourhood`]). A reconstructed session's are
    /// `svc_mesh::reached_chunks`.
    fn mesh_neighbourhood_of_voxel(&self, voxel: VoxelCoord) -> Vec<ChunkCoord> {
        let grid = self.voxel_world.grid();
        let extent = grid.chunk_dims().to_array();
        let (owner, local) = grid.voxel_to_chunk_local(voxel);
        let local = [local.x, local.y, local.z];
        // Cubes read one cell past their chunk.
        let sides: [_; 3] = std::array::from_fn(|axis| {
            -i64::from(local[axis] == 0)..=i64::from(local[axis] + 1 == extent[axis])
        });
        let diagonally = self.meshes_read_diagonally();
        let mut chunks = vec![owner];
        for z in sides[2].clone() {
            for y in sides[1].clone() {
                for x in sides[0].clone() {
                    let away = [x, y, z].iter().filter(|side| **side != 0).count();
                    let candidate = ChunkCoord::new(owner.x + x, owner.y + y, owner.z + z);
                    if (away == 1 || away > 1 && diagonally)
                        && self.voxel_world.get(candidate).is_some()
                    {
                        chunks.push(candidate);
                    }
                }
            }
        }
        chunks
    }

    /// Chunks whose distance field depends on the voxel at `voxel`: its own
    /// chunk and the resident neighbours whose field reaches it
    /// (`svc_mesh::distance_field_reach_voxels`), edge and corner
    /// neighbours included.
    fn field_neighbourhood_of_voxel(&self, voxel: VoxelCoord) -> Vec<ChunkCoord> {
        if !self.mesh_options.distance_fields {
            return Vec::new();
        }
        let grid = self.voxel_world.grid();
        let [width, height, depth] = grid.chunk_dims().to_array();
        let (owner, local) = grid.voxel_to_chunk_local(voxel);
        let reach = svc_mesh::distance_field_reach_voxels(self.chunk_size);
        let offsets = |at: u32, extent: u32| {
            let mut offsets = vec![0i64];
            if at < reach {
                offsets.push(-1);
            }
            if at + reach >= extent {
                offsets.push(1);
            }
            offsets
        };
        let mut chunks = vec![owner];
        for x in offsets(local.x, width) {
            for y in offsets(local.y, height) {
                for z in &offsets(local.z, depth) {
                    let candidate = ChunkCoord::new(owner.x + x, owner.y + y, owner.z + z);
                    if (x, y, *z) != (0, 0, 0) && self.voxel_world.get(candidate).is_some() {
                        chunks.push(candidate);
                    }
                }
            }
        }
        chunks
    }

    /// Chunks whose distance field depends on `owner` being resident: it and
    /// all its resident neighbours.
    pub(crate) fn field_neighbourhood(&self, owner: ChunkCoord) -> Vec<ChunkCoord> {
        if !self.mesh_options.distance_fields {
            return Vec::new();
        }
        let mut chunks = vec![owner];
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    let candidate = ChunkCoord::new(owner.x + x, owner.y + y, owner.z + z);
                    if (x, y, z) != (0, 0, 0) && self.voxel_world.get(candidate).is_some() {
                        chunks.push(candidate);
                    }
                }
            }
        }
        chunks
    }

    /// Count `added` solid voxels in and `removed` out of a chunk.
    pub(crate) fn account_voxels(&mut self, chunk: ChunkCoord, added: usize, removed: usize) {
        self.solid_voxel_count = self.solid_voxel_count + added - removed;
        if let Some(count) = self.chunk_accounts.get_mut(&chunk) {
            *count = *count + added - removed;
        }
    }

    /// Account every solid voxel of a chunk: `chunk`, or the resident one.
    pub(crate) fn account_chunk(
        &mut self,
        coordinate: ChunkCoord,
        chunk: Option<&VoxelChunk>,
        present: bool,
    ) {
        // The share a resident chunk was accounted with.
        let cached = (!present)
            .then(|| self.chunk_accounts.remove(&coordinate))
            .flatten();
        let count = match cached {
            Some(count) => count,
            None => {
                let Some(chunk) = chunk.or_else(|| self.voxel_world.get(coordinate)) else {
                    return;
                };
                chunk.solid_count()
            }
        };
        if present {
            self.chunk_accounts.insert(coordinate, count);
            self.solid_voxel_count += count;
        } else {
            self.solid_voxel_count -= count;
        }
    }

    /// Publish one local change whose voxels are already written: install the
    /// rebuilt meshes, replace the changed chunks' colliders, and advance the
    /// source revision.
    pub(crate) fn publish_local_change(
        &mut self,
        dirty: &BTreeSet<ChunkCoord>,
        field_dirty: &BTreeSet<ChunkCoord>,
        rebuild: ChunkRebuild,
    ) {
        self.source_revision = self.source_revision.next();
        self.publish_rebuild(dirty, rebuild);
        self.sync_seq += 1;
        if !self.deferring.is_empty() {
            for &chunk in dirty.iter().chain(field_dirty.iter()) {
                self.sync_touched.insert(chunk, self.sync_seq);
            }
        }
    }

    /// Install rebuilt meshes and colliders for voxels already written at
    /// the current source revision.
    pub(crate) fn publish_rebuild(
        &mut self,
        dirty: &BTreeSet<ChunkCoord>,
        mut rebuild: ChunkRebuild,
    ) {
        // A field-only refresh goes on the mesh the chunk has now, which an
        // earlier deferred change may have installed after this rebuild read
        // the voxels.
        for (coordinate, field) in rebuild.fields {
            if let Some(current) = self.mesh_chunks.get(&coordinate) {
                if *current.distance_field != field {
                    let mut chunk = current.as_ref().clone();
                    chunk.set_distance_field(field);
                    rebuild.meshes.insert(coordinate, Some(Arc::new(chunk)));
                }
            }
        }
        let mut rebuilt_chunks = 0;
        let mut removed_chunks = 0;
        let mut rebuilt = Vec::new();
        let grid = self.voxel_world.grid();
        for (coordinate, mesh) in rebuild.meshes {
            match mesh {
                Some(mesh) => {
                    // Built before a world-origin rebase, it goes where this
                    // frame places it.
                    self.multi_loop_cells += mesh.multi_loop_cells.len() as u64;
                    let touches = mesh.touches_smooth;
                    let replaced = self.mesh_chunks.insert(coordinate, placed_in(grid, mesh));
                    if let Some(replaced) = &replaced {
                        self.multi_loop_cells -= replaced.multi_loop_cells.len() as u64;
                    }
                    if touches != replaced.is_some_and(|mesh| mesh.touches_smooth) {
                        count_touching(&mut self.sections_touching, coordinate, touches);
                    }
                    rebuilt_chunks += 1;
                    rebuilt.push(coordinate);
                }
                None => {
                    if let Some(removed) = self.mesh_chunks.remove(&coordinate) {
                        self.multi_loop_cells -= removed.multi_loop_cells.len() as u64;
                        if removed.touches_smooth {
                            count_touching(&mut self.sections_touching, coordinate, false);
                        }
                        removed_chunks += 1;
                    }
                }
            }
        }
        if let Some(levels) = &mut self.cube_levels {
            levels.changed(rebuild.changed);
        }
        let coarse_changed = self.install_coarse(rebuild.coarse_reach, rebuild.coarse);
        self.install_prepared(rebuild.colliders);
        self.projection.touch();
        let previous_mesh_state = std::mem::replace(&mut self.mesh_state, next_mesh_state());
        self.mesh_update = VoxelChunkMeshUpdate {
            source_revision: self.source_revision,
            previous_mesh_state: Some(previous_mesh_state),
            surface_mode: self.mesh_options.mode,
            // The rebuilt meshes, which may include field-only refreshes
            // past `dirty`.
            dirty_chunks: dirty
                .iter()
                .chain(rebuilt.iter())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|coordinate| coordinate.to_array())
                .collect(),
            rebuilt_chunks,
            reused_chunks: self.mesh_chunks.len() - rebuilt_chunks,
            removed_chunks,
            mesh_microseconds: rebuild.microseconds,
            collider_microseconds: rebuild.collider_microseconds,
        };
        self.record_mesh_update(&coarse_changed);
    }

    /// Install the coarse meshes a rebuild built, or, when it built none,
    /// drop those its change reached and leave them to be built off the
    /// caller's thread. Returns the chunks whose coarse mesh changed.
    fn install_coarse(
        &mut self,
        reach: BTreeSet<ChunkCoord>,
        built: Option<BTreeMap<ChunkCoord, Option<Arc<VoxelMeshChunk>>>>,
    ) -> BTreeSet<ChunkCoord> {
        let Some(kept) = self.coarse_chunks.as_mut() else {
            return BTreeSet::new();
        };
        let mut changed = BTreeSet::new();
        match built {
            Some(built) => {
                let grid = self.voxel_world.grid();
                for (coordinate, mesh) in built {
                    let mesh = mesh.map(|mesh| placed_in(grid, mesh));
                    self.stale_coarse.remove(&coordinate);
                    // Only a chunk with a mesh has a coarse one, and only a
                    // coarse mesh that came, went or differs is a change.
                    let was = match mesh.filter(|_| self.mesh_chunks.contains_key(&coordinate)) {
                        Some(mesh) => {
                            let same =
                                |was: &Arc<VoxelMeshChunk>| was.content_hash == mesh.content_hash;
                            match kept.get(&coordinate) {
                                Some(was) if same(was) => continue,
                                _ => kept.insert(coordinate, mesh),
                            }
                        }
                        None => kept.remove(&coordinate),
                    };
                    if was.is_some() || kept.contains_key(&coordinate) {
                        changed.insert(coordinate);
                    }
                }
            }
            None => {
                for coordinate in reach {
                    if kept.remove(&coordinate).is_some() {
                        changed.insert(coordinate);
                    }
                    if self.mesh_chunks.contains_key(&coordinate) {
                        self.stale_coarse.insert(coordinate);
                    }
                }
            }
        }
        // A chunk whose mesh went has no coarse mesh either.
        let gone: Vec<_> = kept
            .keys()
            .filter(|coordinate| !self.mesh_chunks.contains_key(coordinate))
            .copied()
            .collect();
        for coordinate in gone {
            kept.remove(&coordinate);
            self.stale_coarse.remove(&coordinate);
            changed.insert(coordinate);
        }
        changed
    }

    /// Take the chunks a synchronous change left without their coarse mesh.
    pub(crate) fn take_stale_coarse(&mut self) -> BTreeSet<ChunkCoord> {
        std::mem::take(&mut self.stale_coarse)
    }

    /// Give back chunks taken with [`Self::take_stale_coarse`] whose coarse
    /// meshes were not installed.
    pub(crate) fn restore_stale_coarse(&mut self, stale: BTreeSet<ChunkCoord>) {
        if self.coarse_chunks.is_some() {
            self.stale_coarse.extend(
                stale
                    .into_iter()
                    .filter(|coordinate| self.mesh_chunks.contains_key(coordinate)),
            );
        }
    }

    /// Add the mesh update just made to the history, dropping the oldest
    /// changes once it names more chunks than the scene has meshes: a
    /// consumer that far behind compares every chunk anyway.
    /// `coarse` names the chunks whose coarse mesh alone changed too.
    fn record_mesh_update(&mut self, coarse: &BTreeSet<ChunkCoord>) {
        let Some(previous) = self.mesh_update.previous_mesh_state else {
            return;
        };
        let mut changed = self.mesh_update.dirty_chunks.clone();
        if !coarse.is_empty() {
            changed.extend(coarse.iter().map(|coordinate| coordinate.to_array()));
            changed.sort_unstable();
            changed.dedup();
        }
        self.mesh_history_chunks += changed.len();
        self.mesh_history.push_back((previous, changed));
        while self.mesh_history.len() > 1 && self.mesh_history_chunks > self.mesh_chunks.len() {
            let (_, dropped) = self.mesh_history.pop_front().expect("more than one");
            self.mesh_history_chunks -= dropped.len();
        }
    }

    pub fn aabb_overlaps_solid(&self, min: [f64; 3], max: [f64; 3]) -> bool {
        self.projection.aabb_overlaps_solid(
            WorldPos::new(min[0], min[1], min[2]),
            WorldPos::new(max[0], max[1], max[2]),
        )
    }

    /// Query the coherent voxel/static-mesh projection for an axis-aligned
    /// swept box. Foreign callers cannot reconstruct collision geometry from
    /// source facts; they ask this Engine-owned projection instead.
    pub fn axis_sweep_overlaps(&self, min: [f64; 3], max: [f64; 3], translation: [f64; 3]) -> bool {
        self.projection.axis_swept_aabb_overlaps_solid(
            WorldPos::new(min[0], min[1], min[2]),
            WorldPos::new(max[0], max[1], max[2]),
            WorldVec::new(translation[0], translation[1], translation[2]),
        )
    }

    /// Cast the Engine-owned capsule representation through the current
    /// voxel/static-mesh projection.
    pub fn cast_character_capsule(
        &self,
        capsule: CharacterCapsule,
        translation: WorldVec,
        contact_skin: f64,
    ) -> Result<Option<CharacterCapsuleCastHit>, CharacterCollisionQueryError> {
        self.projection
            .cast_character_capsule(capsule, translation, contact_skin)
    }

    /// Read the deepest Engine-owned capsule overlap in the current
    /// voxel/static-mesh projection.
    pub fn character_capsule_overlap(
        &self,
        capsule: CharacterCapsule,
    ) -> Result<Option<CharacterCapsuleOverlap>, CharacterCollisionQueryError> {
        self.projection.character_capsule_overlap(capsule)
    }

    /// The voxel or static-mesh surface nearest a ball within `reach` of
    /// its rim, or the deepest overlap.
    pub fn nearest_character_surface(
        &self,
        center: WorldPos,
        radius: f64,
        reach: f64,
    ) -> Result<Option<CharacterSurfaceContact>, CharacterCollisionQueryError> {
        self.projection
            .nearest_character_surface(center, radius, reach)
    }

    /// Whether the capsule overlaps anything, without finding the deepest
    /// contact: cheaper where only the answer matters.
    pub fn character_capsule_intersects(
        &self,
        capsule: CharacterCapsule,
    ) -> Result<bool, CharacterCollisionQueryError> {
        self.projection.character_capsule_intersects(capsule)
    }

    /// Every caller-posed target, and the voxel/static-mesh world, that a
    /// shape placed at `at` overlaps.
    pub fn overlap_contacts(
        &self,
        shape: ContactShape,
        at: ContactPose,
        targets: &[ContactTarget],
        world: bool,
    ) -> Result<Vec<ShapeContact>, ContactQueryError> {
        self.projection.overlap_contacts(shape, at, targets, world)
    }

    /// Every caller-posed target, and the voxel/static-mesh world, that a
    /// shape moving and turning from `start` to `end` meets, by time of
    /// impact.
    pub fn sweep_contacts(
        &self,
        shape: ContactShape,
        start: ContactPose,
        end: ContactPose,
        pivot: [f64; 3],
        targets: &[ContactTarget],
        world: bool,
    ) -> Result<Vec<ShapeContact>, ContactQueryError> {
        self.projection
            .sweep_contacts(shape, start, end, pivot, targets, world)
    }
}

/// What rebuilding chunks reads: the voxels, how they mesh and collide, the
/// colliders a rebuild may keep, and the meshes whose fields refresh. A scene
/// lends its own; a deferred rebuild owns copies of the chunks it reaches
/// ([`RebuildSnapshot`]).
pub(crate) struct RebuildSource<'a> {
    world: &'a VoxelWorld,
    options: &'a SurfaceMeshOptions,
    noncollidable: &'a BTreeSet<u16>,
    projection: &'a CollisionProjection,
}

impl RebuildSource<'_> {
    /// Rebuild `dirty` chunks from the current voxels: each one's mesh
    /// (`None` removes one) and the collider of each one whose collider
    /// changes, built together on the meshing threads. A cube chunk's
    /// collider follows its own voxels, so only `changed` chunks rebuild it;
    /// one with reconstructed materials collides with what is drawn of them,
    /// which its neighbours shape.
    /// `field_dirty` chunks outside `dirty` keep their meshes and rebuild
    /// only their distance fields, applied to the mesh each has when the
    /// rebuild is published.
    /// `coarse` names the chunks whose coarse meshes to build too, or
    /// `None` to leave the coarse meshes the change reaches to be built
    /// later.
    /// A chunk in `parts` is rebuilt in the part an edit reached where that
    /// gives the same mesh and collider for less.
    pub(crate) fn rebuild(
        &self,
        changed: &BTreeSet<ChunkCoord>,
        dirty: &BTreeSet<ChunkCoord>,
        field_dirty: &BTreeSet<ChunkCoord>,
        coarse: Option<&BTreeSet<ChunkCoord>>,
        parts: &EditedParts<'_>,
    ) -> Result<ChunkRebuild, CollisionSceneError> {
        let greedy = self.options.all_greedy();
        // A marched triangle may be a cube chunk's beside that surface.
        let marched = self.options.uses_mode(SurfaceMode::MarchingCubes);
        let coordinates: Vec<_> = dirty.iter().copied().collect();
        // Of a reconstructed session, a chunk's surface and collider take
        // over a millisecond, many times what starting a thread does.
        let chunks_per_thread = if greedy {
            surface_collision::CHUNKS_PER_THREAD
        } else {
            1
        };
        let build = |coordinate| {
            let part = parts.get(&coordinate).copied();
            let started = Instant::now();
            let mesh = match self.world.get(coordinate) {
                Some(chunk) if !chunk.is_empty() => {
                    match part.and_then(|part| self.remesh(coordinate, part, field_dirty)) {
                        Some(remeshed) => remeshed?,
                        None => {
                            let mesh = build_mesh_chunk(self.world, coordinate, self.options)?;
                            RebuiltMesh::Mesh(Arc::new(mesh))
                        }
                    }
                }
                _ => RebuiltMesh::Gone,
            };
            let meshing = started.elapsed().as_micros() as u64;
            let neighbours_shape = || {
                let holds = |chunk| self.options.is_reconstructed_in(chunk);
                !greedy && (marched || self.world.get(coordinate).is_some_and(holds))
            };
            let collider = (changed.contains(&coordinate) || neighbours_shape()).then(|| {
                let started = Instant::now();
                let drawn = match &mesh {
                    RebuiltMesh::Gone => None,
                    RebuiltMesh::Same => part.map(|(before, _)| before.as_ref()),
                    RebuiltMesh::Mesh(mesh) => Some(mesh.as_ref()),
                };
                let collider = self.prepare_collider(coordinate, drawn, part);
                (collider, started.elapsed().as_micros() as u64)
            });
            Ok::<_, CollisionSceneError>((mesh, meshing, collider))
        };
        let built = surface_collision::in_parallel_by(chunks_per_thread, &coordinates, build);
        let mut rebuild = ChunkRebuild {
            meshes: BTreeMap::new(),
            fields: Vec::new(),
            colliders: Vec::new(),
            changed: changed.clone(),
            coarse_reach: if greedy {
                BTreeSet::new()
            } else {
                coarse_reach(self.world, changed)
            },
            coarse: None,
            microseconds: 0,
            collider_microseconds: 0,
        };
        for (coordinate, built) in coordinates.into_iter().zip(built) {
            let (mesh, meshing, collider) = built?;
            rebuild.microseconds = rebuild.microseconds.saturating_add(meshing);
            match mesh {
                RebuiltMesh::Mesh(mesh) => {
                    rebuild.meshes.insert(coordinate, Some(mesh));
                }
                RebuiltMesh::Gone => {
                    rebuild.meshes.insert(coordinate, None);
                }
                RebuiltMesh::Same => {}
            }
            if let Some((collider, microseconds)) = collider {
                rebuild.collider_microseconds =
                    rebuild.collider_microseconds.saturating_add(microseconds);
                rebuild.colliders.push((coordinate, collider));
            }
        }
        // A neighbour's edit reached these chunks' fields without touching
        // their meshes: rebuild the field alone.
        let field_alone = field_dirty.iter().filter(|coordinate| {
            !dirty.contains(coordinate)
                || parts.contains_key(coordinate) && !rebuild.meshes.contains_key(coordinate)
        });
        for coordinate in field_alone {
            if let Some(field) =
                distance_field_data(self.world, *coordinate, self.options.distance_fields)
            {
                rebuild.fields.push((*coordinate, field));
            }
        }
        if let Some(coarse) = coarse {
            let started = Instant::now();
            let coordinates: Vec<_> = coarse.iter().copied().collect();
            rebuild.coarse = Some(self.coarse_meshes(&coordinates).into_iter().collect());
            let elapsed = started.elapsed().as_micros() as u64;
            rebuild.microseconds = rebuild.microseconds.saturating_add(elapsed);
        }
        Ok(rebuild)
    }

    /// The coarse meshes of `coordinates`, built in parallel: `None` for a
    /// chunk without a mesh, or one whose coarse mesh fails to build, which
    /// is then drawn from its mesh.
    pub(crate) fn coarse_meshes(
        &self,
        coordinates: &[ChunkCoord],
    ) -> Vec<(ChunkCoord, Option<Arc<VoxelMeshChunk>>)> {
        let built = surface_collision::in_parallel(coordinates, |coordinate| {
            let grid = self.world.grid();
            self.world
                .get(coordinate)
                .filter(|chunk| !chunk.is_empty())?;
            let mesh =
                svc_mesh::mesh_chunk_coarse_in_world(self.world, coordinate, self.options)?.ok()?;
            let mesh = VoxelMesh::Triangles(Box::new(mesh));
            Some(Arc::new(place_mesh(grid, coordinate, mesh)))
        });
        coordinates.iter().copied().zip(built).collect()
    }

    /// The mesh of `coordinate` from its mesh before an edit and what the
    /// edit reached of it; `None` when it must be, or is as well, meshed
    /// whole.
    fn remesh(
        &self,
        coordinate: ChunkCoord,
        (before, reach): EditedPart<'_>,
        field_dirty: &BTreeSet<ChunkCoord>,
    ) -> Option<Result<RebuiltMesh, CollisionSceneError>> {
        let held = before.reconstructed();
        let groups: Vec<_> = held
            .iter()
            .flat_map(|(mesh, _)| mesh.groups.iter())
            .map(|group| svc_mesh::MeshGroup {
                state: group.state,
                material_slot: group.material_slot,
                direction: group.direction,
                surface_mode: group.surface_mode,
                start: group.start,
                count: group.count,
            })
            .collect();
        let mesh = held.map_or_else(svc_mesh::ChunkMesh::default, |(mesh, surface)| {
            svc_mesh::ChunkMesh {
                positions: &surface.positions,
                normals: &surface.normals,
                tile_coordinates: &surface.tile_coordinates,
                layer_weights: &mesh.layer_weights,
                layer_palette: &mesh.layer_palette,
                occlusion: &surface.occlusion,
                indices: &surface.indices,
                groups: &groups,
                triangle_owners: &surface.triangle_owners,
                triangle_sources: &surface.triangle_sources,
                multi_loop_cells: &mesh.multi_loop_cells,
            }
        });
        let remeshed =
            svc_mesh::remesh_chunk_in_world(self.world, coordinate, self.options, &mesh, reach)?;
        Some(remeshed.map_err(CollisionSceneError::Mesh).map(|remeshed| {
            let grid = self.world.grid();
            let surface = remeshed
                .surface
                .map(|mesh| place_mesh(grid, coordinate, VoxelMesh::Triangles(mesh)));
            let mut chunk = match (remeshed.cubes, surface) {
                (None, None) => return RebuiltMesh::Same,
                (None, Some(surface)) => surface,
                (Some(cubes), surface) => {
                    let cubes = place_mesh(grid, coordinate, VoxelMesh::Cubes(cubes));
                    let same = cubes.content_hash == before.content_hash
                        && cubes.touches_smooth == before.touches_smooth;
                    if surface.is_none() && same {
                        return RebuiltMesh::Same;
                    }
                    let smooth = match surface {
                        None => before.smooth.clone(),
                        Some(mesh) => (!mesh.groups.is_empty()).then(|| Arc::new(mesh)),
                    };
                    cubes.with_smooth(smooth)
                }
            };
            // The field depends on which voxels are solid alone.
            if field_dirty.contains(&coordinate) {
                let enabled = self.options.distance_fields;
                let field = distance_field_data(self.world, coordinate, enabled);
                chunk.set_distance_field(field.unwrap_or_default());
            } else {
                chunk.distance_field = before.distance_field.clone();
                chunk.field_hash = before.field_hash;
                chunk.share_distance_field();
            }
            RebuiltMesh::Mesh(Arc::new(chunk))
        }))
    }

    /// The collider of `coordinate` from its current voxels and `mesh`, its
    /// drawn mesh; `None` when the chunk is not resident. Cubes collide
    /// as every collidable voxel, and reconstructed materials with their
    /// drawn surfaces and the voxels no surface passes through. `part` is
    /// the part of the chunk an edit reached since its collider was built.
    pub(crate) fn prepare_collider(
        &self,
        coordinate: ChunkCoord,
        mesh: Option<&VoxelMeshChunk>,
        part: Option<EditedPart<'_>>,
    ) -> Option<PreparedChunkParts> {
        // A chunk that is not resident has no collider.
        let chunk = self.world.get(coordinate)?;
        let surface = mesh.and_then(VoxelMeshChunk::reconstructed);
        if self.options.all_greedy()
            || self.options.cubes_apart()
                && surface.is_none()
                && !self.options.is_reconstructed_in(chunk)
        {
            return Some(
                self.projection
                    .prepare_colliding_chunk(coordinate, chunk, |value| {
                        self.noncollidable.is_empty()
                            || value.material().is_some_and(|material| {
                                !self.noncollidable.contains(&material.raw())
                            })
                    }),
            );
        }
        let participation = surface_collision::noncollidable_key(self.noncollidable);
        let cubes = surface_collision::collider_cubes(
            self.world,
            self.noncollidable,
            self.options,
            coordinate,
        );
        let parts = self.projection.prepare_chunk_parts(
            coordinate,
            &cubes,
            // The triangles depend on which materials collide as well as on
            // the drawn mesh.
            surface.map_or(0, |(mesh, _)| mesh.content_hash) ^ participation,
            |installed| {
                let Some((mesh, triangles)) = surface else {
                    return ChunkSurfaceParts::Whole(Vec::new());
                };
                let surface = |only: Option<&[u32]>| {
                    surface_collision::collider_surface(
                        self.world,
                        self.noncollidable,
                        coordinate,
                        (&mesh.groups, triangles),
                        only,
                    )
                };
                // The triangles the edit did not reach are those of the
                // installed collider, when it is the edited mesh's own and no
                // face merges across the chunk.
                let before = part.and_then(|(before, _)| before.reconstructed());
                match (part, before) {
                    (Some((_, reach)), Some((before, was)))
                        if installed == Some(before.content_hash ^ participation)
                            && was.triangle_owner_spans.is_empty()
                            && triangles.triangle_owner_spans.is_empty() =>
                    {
                        let replaced =
                            surface_collision::moved_parts(self.world, coordinate, reach);
                        ChunkSurfaceParts::Changed {
                            parts: surface(Some(&replaced)),
                            replaced,
                        }
                    }
                    _ => ChunkSurfaceParts::Whole(surface(None)),
                }
            },
        );
        Some(parts)
    }
}

/// Pack non-collidable material slot IDs into a compact `u64` bitset for O(1)
/// membership checks during acoustic ray scans.
fn build_material_bitset(materials: &BTreeSet<u16>) -> Arc<[u64]> {
    let Some(&max_slot) = materials.last() else {
        return Arc::from([]);
    };
    let mut words = vec![0_u64; usize::from(max_slot >> 6) + 1];
    for &slot in materials {
        words[usize::from(slot >> 6)] |= 1_u64 << (slot & 63);
    }
    Arc::from(words)
}

/// What one edit reaches: the chunks it changed, those whose mesh depends on
/// a changed voxel, those whose distance field does, and which voxels of each
/// of a reconstructed session's own the surface that may have changed.
#[derive(Default)]
pub(crate) struct EditReach {
    changed: BTreeSet<ChunkCoord>,
    pub(crate) dirty: BTreeSet<ChunkCoord>,
    field_dirty: BTreeSet<ChunkCoord>,
    parts: BTreeMap<ChunkCoord, ChunkReach>,
}

/// A chunk's mesh of the voxels before an edit, and what the edit reached of
/// it.
type EditedPart<'a> = (&'a Arc<VoxelMeshChunk>, &'a ChunkReach);
type EditedParts<'a> = BTreeMap<ChunkCoord, EditedPart<'a>>;

/// What rebuilding one chunk's mesh gave.
enum RebuiltMesh {
    /// The chunk draws nothing now.
    Gone,
    /// The mesh it has stands.
    Same,
    Mesh(Arc<VoxelMeshChunk>),
}

/// What a deferred rebuild reads, owned by its worker thread.
pub(crate) struct RebuildSnapshot {
    world: VoxelWorld,
    options: SurfaceMeshOptions,
    noncollidable: BTreeSet<u16>,
    projection: CollisionProjection,
}

impl RebuildSnapshot {
    pub(crate) fn source(&self) -> RebuildSource<'_> {
        RebuildSource {
            world: &self.world,
            options: &self.options,
            noncollidable: &self.noncollidable,
            projection: &self.projection,
        }
    }
}

/// Rebuilt `dirty` chunks: their meshes (`None` removes one), the distance
/// fields of field-only chunks, the colliders that change (`None` removes
/// one), and the summed meshing and collider times.
pub(crate) struct ChunkRebuild {
    meshes: BTreeMap<ChunkCoord, Option<Arc<VoxelMeshChunk>>>,
    fields: Vec<(ChunkCoord, Vec<u8>)>,
    colliders: Vec<(ChunkCoord, Option<PreparedChunkParts>)>,
    /// The chunks that changed, for the levels of its cubes.
    changed: BTreeSet<ChunkCoord>,
    /// The chunks whose coarse meshes the change reaches, and the coarse
    /// meshes built, if any were.
    coarse_reach: BTreeSet<ChunkCoord>,
    coarse: Option<BTreeMap<ChunkCoord, Option<Arc<VoxelMeshChunk>>>>,
    microseconds: u64,
    collider_microseconds: u64,
}

impl ChunkRebuild {
    /// Whether it built the coarse meshes its change reaches.
    pub(crate) fn built_coarse(&self) -> bool {
        self.coarse.is_some()
    }
}

/// `mesh` where `grid` places its chunk, as a build would: the same mesh
/// when it is there already, a copy moved there when a world-origin rebase
/// moved the grid since it was built. Its streams are shared, not copied.
fn placed_in(grid: VoxelGridSpec, mesh: Arc<VoxelMeshChunk>) -> Arc<VoxelMeshChunk> {
    let origin = grid.voxel_min_world(VoxelCoord::new(
        mesh.origin_voxel[0],
        mesh.origin_voxel[1],
        mesh.origin_voxel[2],
    ));
    let translation = [origin.x as f32, origin.y as f32, origin.z as f32];
    if mesh.translation == translation {
        return mesh;
    }
    Arc::new(VoxelMeshChunk {
        translation,
        smooth: (mesh.smooth.as_ref()).map(|smooth| placed_in(grid, smooth.clone())),
        ..mesh.as_ref().clone()
    })
}

/// Counts a chunk whose cubes touch a reconstructed surface in the sections
/// over it, or no longer.
fn count_touching(sections: &mut BTreeMap<(u32, [i64; 3]), u32>, chunk: ChunkCoord, touches: bool) {
    for level in 1..=CUBE_LEVELS {
        let section = (level, chunk.to_array().map(|edge| edge >> level));
        let count = sections.entry(section).or_default();
        if touches {
            *count += 1;
        } else {
            *count -= 1;
            if *count == 0 {
                sections.remove(&section);
            }
        }
    }
}

fn build_mesh_chunks(
    world: &VoxelWorld,
    options: &SurfaceMeshOptions,
) -> Result<(BTreeMap<ChunkCoord, Arc<VoxelMeshChunk>>, u64), CollisionSceneError> {
    let coordinates: Vec<_> = world
        .resident_chunks()
        .filter(|(_, chunk)| !chunk.is_empty())
        .map(|(coordinate, _)| coordinate)
        .collect();
    let (meshes, microseconds) = surface_collision::mesh_chunks(world, &coordinates, options)?;
    Ok((coordinates.into_iter().zip(meshes).collect(), microseconds))
}

pub(crate) fn build_mesh_chunk(
    world: &VoxelWorld,
    coordinate: ChunkCoord,
    options: &SurfaceMeshOptions,
) -> Result<VoxelMeshChunk, CollisionSceneError> {
    let grid = world.grid();
    let meshed = svc_mesh::mesh_voxel_chunk(world, coordinate, options)
        .expect("resident coordinate")
        .map_err(CollisionSceneError::Mesh)?;
    let smooth = (meshed.smooth)
        .map(|mesh| Arc::new(place_mesh(grid, coordinate, VoxelMesh::Triangles(mesh))));
    Ok(place_mesh(grid, coordinate, meshed.mesh).with_smooth(smooth))
}

fn place_mesh(grid: VoxelGridSpec, coordinate: ChunkCoord, mesh: VoxelMesh) -> VoxelMeshChunk {
    let first = grid.chunk_origin_voxel(coordinate);
    let origin = grid.voxel_min_world(first);
    let (origin_voxel, size) = (first.to_array(), grid.chunk_dims().to_array());
    let (mut layer_weights, mut layer_palette) = (Vec::new(), Vec::new());
    let mut multi_loop_cells = Vec::new();
    let mut touches_smooth = false;
    let (content_hash, surface);
    let (surface_mode, groups, bounds, stats, field) = match mesh {
        VoxelMesh::Cubes(cubes) => {
            content_hash = cube_faces_hash(&cubes);
            touches_smooth = cubes.touches_smooth;
            surface = VoxelSurface::Cubes {
                faces: Arc::new(cubes.faces),
                shape: cubes.shape,
            };
            let field = cubes.distance_field;
            (
                cubes.surface_mode,
                cubes.groups,
                cubes.bounds,
                cubes.stats,
                field,
            )
        }
        VoxelMesh::Triangles(mut mesh) => {
            content_hash = mesh_payload_hash(&mesh);
            surface = VoxelSurface::Triangles(VoxelTriangles::of(&mut mesh, origin_voxel, size));
            (layer_weights, layer_palette) = (mesh.layer_weights, mesh.layer_palette);
            multi_loop_cells = mesh.multi_loop_cells;
            let field = mesh.distance_field;
            (
                mesh.surface_mode,
                mesh.groups,
                mesh.bounds,
                mesh.stats,
                field,
            )
        }
    };
    let distance_field = field.map_or_else(Vec::new, |field| field.data);
    VoxelMeshChunk {
        chunk: coordinate.to_array(),
        content_hash,
        field_hash: field_hash(&distance_field),
        surface_mode,
        translation: [origin.x as f32, origin.y as f32, origin.z as f32],
        origin_voxel,
        voxel_size: grid.voxel_size() as f32,
        size,
        surface,
        smooth: None,
        touches_smooth,
        layer_weights: Arc::new(layer_weights),
        layer_palette: Arc::new(layer_palette),
        distance_field: Arc::new(distance_field),
        groups: Arc::new(
            groups
                .into_iter()
                .map(|group| VoxelMeshGroup {
                    state: group.state,
                    material_slot: group.material_slot,
                    direction: group.direction,
                    surface_mode: group.surface_mode,
                    start: group.start,
                    count: group.count,
                })
                .collect(),
        ),
        bounds_min: bounds.min,
        bounds_max: bounds.max,
        vertices: stats.vertices,
        quads: stats.quads,
        faces_culled: stats.faces_culled,
        multi_loop_cells: Arc::new(multi_loop_cells),
    }
}

/// The chunks whose coarse meshes a change to `changed` reaches: a coarse
/// mesh reads two voxels into each neighbour, edges and corners included.
/// A chunk no longer in `world` was evicted and reaches only itself: its
/// neighbours keep their coarse meshes, as they keep their meshes.
pub(crate) fn coarse_reach(
    world: &VoxelWorld,
    changed: &BTreeSet<ChunkCoord>,
) -> BTreeSet<ChunkCoord> {
    changed
        .iter()
        .flat_map(|owner| {
            let reach = i64::from(world.get(*owner).is_some());
            (-reach..=reach).flat_map(move |x| {
                (-reach..=reach).flat_map(move |y| {
                    (-reach..=reach)
                        .map(move |z| ChunkCoord::new(owner.x + x, owner.y + y, owner.z + z))
                })
            })
        })
        .collect()
}

fn material_voxel_at(
    grid: VoxelGridSpec,
    coordinate: ChunkCoord,
    local: LocalVoxelCoord,
    value: VoxelValue,
) -> Option<MaterialVoxel> {
    value.material().map(|material| MaterialVoxel {
        state: value.state().raw(),
        address: grid.chunk_local_to_voxel(coordinate, local).to_array(),
        material_slot: material.raw(),
    })
}

/// A retained chunk with its distance field rebuilt from the world as it is
/// now (for a chunk a neighbour's edit reached without touching its mesh),
/// or dropped when the scene no longer builds fields. `None` when nothing
/// changes.
pub(crate) fn refresh_distance_field(
    world: &VoxelWorld,
    coordinate: ChunkCoord,
    retained: &VoxelMeshChunk,
    enabled: bool,
) -> Option<VoxelMeshChunk> {
    let data = distance_field_data(world, coordinate, enabled)?;
    if data == *retained.distance_field {
        return None;
    }
    let mut chunk = retained.clone();
    chunk.set_distance_field(data);
    Some(chunk)
}

/// A chunk's distance field from its voxels (empty while fields are off);
/// `None` when the chunk is not resident.
fn distance_field_data(
    world: &VoxelWorld,
    coordinate: ChunkCoord,
    enabled: bool,
) -> Option<Vec<u8>> {
    if enabled {
        Some(svc_mesh::chunk_distance_field(world, coordinate)?.data)
    } else {
        Some(Vec::new())
    }
}

/// The replacement key of a chunk's distance field alone.
fn field_hash(field: &[u8]) -> u64 {
    let mut hash = WordHash::default();
    hash.words([field.len() as u32]);
    hash.words(field.chunks(4).map(|bytes| {
        let mut word = [0_u8; 4];
        word[..bytes.len()].copy_from_slice(bytes);
        u32::from_le_bytes(word)
    }));
    hash.finish()
}

fn mesh_payload_hash(mesh: &svc_mesh::MeshPayload) -> u64 {
    let mut hash = WordHash::default();
    hash.words(mesh.surface_mode.as_str().bytes().map(u32::from));
    for stream in [
        &mesh.positions,
        &mesh.normals,
        &mesh.tile_coordinates,
        &mesh.occlusion,
    ] {
        hash.words([stream.len() as u32]);
        hash.words(stream.iter().map(|value| value.to_bits()));
    }
    hash.words([mesh.layer_weights.len() as u32]);
    hash.words(mesh.layer_weights.iter().copied().map(u32::from));
    hash.words([mesh.layer_palette.len() as u32]);
    hash.words(mesh.layer_palette.iter().copied().map(u32::from));
    hash.words([mesh.indices.len() as u32]);
    hash.words(mesh.indices.iter().copied());
    hash.groups(&mesh.groups);
    hash.words(
        mesh.bounds
            .min
            .into_iter()
            .chain(mesh.bounds.max)
            .map(f32::to_bits),
    );
    hash.finish()
}

/// As [`mesh_payload_hash`], of what a mesh of cubes is expanded from. Its
/// chunk's place and cell size are its session's.
fn cube_faces_hash(cubes: &svc_mesh::CubeFaces) -> u64 {
    let mut hash = WordHash::default();
    hash.words(cubes.surface_mode.as_str().bytes().map(u32::from));
    let light = cubes.shape.corner_light;
    hash.words(light.into_iter().flatten().map(f32::to_bits));
    hash.words([cubes.faces.len() as u32]);
    hash.words(cubes.faces.iter().flatten().copied());
    hash.groups(&cubes.groups);
    hash.finish()
}

/// A content identity over 32-bit words: each word is mixed into one of four
/// independent lanes in turn, and the lanes are folded at the end. Words and
/// lanes rather than FNV over bytes keep a large chunk's mesh hash a small
/// share of meshing it.
struct WordHash {
    lanes: [u64; 4],
    words: u64,
}

impl Default for WordHash {
    fn default() -> Self {
        Self {
            lanes: [
                0x243f_6a88_85a3_08d3,
                0x1319_8a2e_0370_7344,
                0xa409_3822_299f_31d0,
                0x082e_fa98_ec4e_6c89,
            ],
            words: 0,
        }
    }
}

impl WordHash {
    fn words(&mut self, words: impl IntoIterator<Item = u32>) {
        for word in words {
            let lane = &mut self.lanes[(self.words % 4) as usize];
            // One multiply per word; the rotation brings the product's high
            // bits down for the next word's multiply.
            *lane = (*lane ^ u64::from(word))
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .rotate_left(31);
            self.words += 1;
        }
    }

    fn groups(&mut self, groups: &[svc_mesh::MeshGroup]) {
        for group in groups {
            self.words([
                u32::from(group.material_slot),
                u32::from(group.state),
                group
                    .direction
                    .map_or(u32::MAX, |direction| direction as u32),
                group.start,
                group.count,
            ]);
            self.words(group.surface_mode.as_str().bytes().map(u32::from));
        }
    }

    fn finish(self) -> u64 {
        self.lanes
            .into_iter()
            .fold(finalize(self.words), |hash, lane| finalize(hash ^ lane))
    }
}

/// splitmix64's finalizer: a bijection that spreads every input bit over the
/// result.
fn finalize(value: u64) -> u64 {
    let value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionAxis {
    X,
    Y,
    Z,
}

impl MotionAxis {
    const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    const fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MotionFact {
    Moved {
        entity: EntityId,
        before: Vec3,
        after: Vec3,
    },
    Blocked {
        entity: EntityId,
        axis: MotionAxis,
        attempted_delta: f32,
    },
}

/// One box that moves at its own velocity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KinematicBodyView {
    pub entity: EntityId,
    pub translation: Vec3,
    pub half_extents: Vec3,
    pub velocity: Vec3,
}

/// One kinematic body whose translation or velocity changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedKinematicBody {
    pub entity: EntityId,
    pub translation_before: Vec3,
    pub translation_after: Vec3,
    pub velocity_before: Vec3,
    pub velocity_after: Vec3,
}

/// Motion resolved for a body set. The caller applies it.
#[derive(Debug, Clone, PartialEq)]
pub struct KinematicMotionResolution {
    pub bodies_considered: usize,
    pub moved_bodies: usize,
    pub blocked_axes: usize,
    /// Changed bodies in input order.
    pub changed: Vec<ResolvedKinematicBody>,
    pub facts: Vec<MotionFact>,
}

#[derive(Debug)]
pub enum MotionPhaseError {
    InvalidDeltaSeconds { actual: f32 },
}

impl std::fmt::Display for MotionPhaseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for MotionPhaseError {}

/// Moves kinematic boxes one step.
///
/// Collision is checked independently on X, Y, then Z. A blocked axis stops
/// and zeroes that velocity component while the other axes can still move.
pub struct KinematicMotionSystem;

impl KinematicMotionSystem {
    /// Resolve `bodies` against static collision and `dynamic_blockers`. The
    /// caller applies the changed translations and velocities.
    pub fn resolve(
        scene: &VoxelCollisionScene,
        delta_seconds: f32,
        bodies: &[KinematicBodyView],
        dynamic_blockers: &[KinematicBodyView],
    ) -> Result<KinematicMotionResolution, MotionPhaseError> {
        // Each axis sweeps continuously, so any finite step resolves, a
        // negative one backward; a NaN one would read as blocked and
        // silently zero every velocity.
        if !delta_seconds.is_finite() {
            return Err(MotionPhaseError::InvalidDeltaSeconds {
                actual: delta_seconds,
            });
        }

        let mut changed = Vec::new();
        let mut facts = Vec::new();
        let mut moved_bodies = 0usize;
        let mut blocked_axes = 0usize;

        for body in bodies {
            let before = body.translation;
            let mut position = body.translation.to_array();
            let before_velocity = body.velocity;
            let mut velocity = body.velocity.to_array();
            let half_extents = body.half_extents.to_array();

            for axis in MotionAxis::ALL {
                let index = axis.index();
                let delta = velocity[index] * delta_seconds;
                if delta == 0.0 {
                    continue;
                }
                let min = [
                    f64::from(position[0] - half_extents[0]),
                    f64::from(position[1] - half_extents[1]),
                    f64::from(position[2] - half_extents[2]),
                ];
                let max = [
                    f64::from(position[0] + half_extents[0]),
                    f64::from(position[1] + half_extents[1]),
                    f64::from(position[2] + half_extents[2]),
                ];
                let mut translation = [0.0; 3];
                translation[index] = f64::from(delta);

                if scene.axis_sweep_overlaps(min, max, translation)
                    || dynamic_axis_sweep_overlaps(
                        body.entity,
                        min,
                        max,
                        translation,
                        dynamic_blockers,
                    )
                {
                    velocity[index] = 0.0;
                    blocked_axes += 1;
                    facts.push(MotionFact::Blocked {
                        entity: body.entity,
                        axis,
                        attempted_delta: delta,
                    });
                } else {
                    position[index] += delta;
                }
            }

            let after = Vec3::new(position[0], position[1], position[2]);
            let after_velocity = Vec3::new(velocity[0], velocity[1], velocity[2]);
            if after != before {
                moved_bodies += 1;
                facts.push(MotionFact::Moved {
                    entity: body.entity,
                    before,
                    after,
                });
            }
            if after != before || after_velocity != before_velocity {
                changed.push(ResolvedKinematicBody {
                    entity: body.entity,
                    translation_before: before,
                    translation_after: after,
                    velocity_before: before_velocity,
                    velocity_after: after_velocity,
                });
            }
        }

        Ok(KinematicMotionResolution {
            bodies_considered: bodies.len(),
            moved_bodies,
            blocked_axes,
            changed,
            facts,
        })
    }
}

fn dynamic_axis_sweep_overlaps(
    moving: EntityId,
    min: [f64; 3],
    max: [f64; 3],
    translation: [f64; 3],
    blockers: &[KinematicBodyView],
) -> bool {
    let swept_min = [
        min[0].min(min[0] + translation[0]),
        min[1].min(min[1] + translation[1]),
        min[2].min(min[2] + translation[2]),
    ];
    let swept_max = [
        max[0].max(max[0] + translation[0]),
        max[1].max(max[1] + translation[1]),
        max[2].max(max[2] + translation[2]),
    ];
    blockers.iter().any(|blocker| {
        if blocker.entity == moving {
            return false;
        }
        let center = blocker.translation.to_array();
        let half = blocker.half_extents.to_array();
        let blocker_min = [
            f64::from(center[0] - half[0]),
            f64::from(center[1] - half[1]),
            f64::from(center[2] - half[2]),
        ];
        let blocker_max = [
            f64::from(center[0] + half[0]),
            f64::from(center[1] + half[1]),
            f64::from(center[2] + half[2]),
        ];
        (0..3)
            .all(|axis| swept_min[axis] < blocker_max[axis] && swept_max[axis] > blocker_min[axis])
    })
}
