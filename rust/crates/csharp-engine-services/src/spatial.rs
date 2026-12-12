mod artifact_binary;
mod collision_geometry;
mod collision_inspection;
mod collision_navigation;
mod contacts;
mod crawler;
mod heightfield_collider;
mod inspection;
mod static_deferred;
mod surface_navigation;
mod vegetation_collider;

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    ops::RangeInclusive,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, PoisonError, Weak,
    },
    time::Instant,
};

use crate::operation_diagnostics::{clear_receipt, refuse};
use collision_navigation::{
    derive_collision_navigation, ChangesSince, CollisionNavigationCache, CollisionNavigationDelta,
    CollisionNavigationGraph, CollisionNavigationPolicy, ColumnBounds, Lane, SceneRevisions,
    SupportSnap,
};
use core_ids::EntityId;
use core_math::{Vec2, Vec3};
use core_space::{ChunkDims, GridId, VoxelCoord, VoxelGridSpec};
use csharp_engine_abi::*;
use engine_spatial::{
    character_edge_outcome, character_edge_outcome_between_clear_supports, character_jump_plan,
    CharacterCapsule, CharacterCollisionQueryStats, CharacterCollisionSource, CharacterConfigError,
    CharacterContactFact, CharacterContactKind, CharacterControllerCommand,
    CharacterControllerConfig, CharacterControllerError, CharacterControllerReceipt,
    CharacterControllerService, CharacterEdgeOutcome, CharacterGroundFact, CharacterJumpOutcome,
    CharacterJumpPlan, CharacterMeshInstance as SpatialCharacterMeshInstance, CharacterObstacle,
    CharacterRequestPerception, CharacterStepColliders, CharacterStepSubject, CharacterStepWorld,
    MaterialVoxel, ShapeContact, SpatialOcclusionCollider, SpatialOcclusionQuery,
    SpatialOcclusionService, StaticMeshAssetId, StaticMeshBaked, StaticMeshColliderAsset,
    StaticMeshColliderInstance, StaticMeshInstanceId, StaticMeshResidencyPlan, StaticMeshTransform,
    SurfaceMeshOptions, SurfaceMode, TriggerCollider, TriggerGeometrySource, TriggerOverlapFact,
    TriggerOverlapFactKind, TriggerReconcileCause, TriggerVolumeError, TriggerVolumeSystem,
    VoxelCollisionScene, VoxelPickRay, VoxelPickService,
};
use entity_state::{
    CharacterMotionComponent, CharacterStance, EntityTransform, Quat, TransformComponent,
};
use runtime_diagnostics::{
    RuntimeDiagnosticDisposition, RuntimeDiagnosticEvent, RuntimeDiagnosticSeverity,
    RuntimeDiagnosticsSink, RuntimeUpdateAttribution,
};
use serde::Deserialize;
use svc_pathfinding::{
    build_nav_projection, find_path_with_edge_admission, find_path_with_policy,
    find_path_with_traversal_and_edge_admission, find_path_with_traversal_policy,
    find_volumetric_path, find_weighted_path_with_edge_admission, find_weighted_path_with_policy,
    find_weighted_volumetric_path, planar_nav_offsets, propose_direct_nav_movement,
    DirectNavMovementRequest, NavComponents, NavEdgeAdmission, NavError, NavPathOutcome,
    NavPathQuery, NavProjection, NavProjectionConfig, NavTraversalCell, NavTraversalOverlay,
    PlanarNavNeighborPolicy, VolumetricAgentVolume, VolumetricNavConfig, VolumetricNavError,
    VolumetricNavOutcome, VolumetricNavQuery, VolumetricNavTraversalCell,
    VolumetricNavTraversalOverlay, VolumetricNeighborSet, VolumetricTraversalRule,
    VolumetricVerticalPolicy, WeightedNavPathError, WeightedNavPathOutcome,
    WeightedVolumetricNavPathError,
};
use voxel_asset::{resolve_voxel_asset, VoxelAsset};

use crate::composition::{
    borrowed_slice, borrowed_utf8, native_quat, native_quat_value, native_vec3, native_vec3_value,
    CsharpEngineServicesError, ABI_OK,
};

const COLLISION_NAVIGATION_EPSILON: f64 = 0.001;
const COLLISION_NAVIGATION_CLEARANCE_EPSILON: f64 = 0.02;

/// The spatial content file format. Its ids, bounds and derivation settings
/// describe the artifact for its tooling; admission reads the schema
/// versions, collision and navigation.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpatialContentArtifact {
    schema_version: u32,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    static_mesh_artifact_id: String,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    bounds: SpatialContentBounds,
    collision: SpatialContentCollision,
    navigation: SpatialContentNavigation,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
struct SpatialContentBounds {
    min: [f64; 3],
    max: [f64; 3],
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpatialContentCollision {
    positions: Vec<[f64; 3]>,
    triangles: Vec<[u32; 3]>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpatialContentNavigation {
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    id: String,
    config: SpatialContentNavigationConfig,
    cells: Vec<SpatialContentNavigationCell>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpatialContentNavigationConfig {
    schema_version: u32,
    cell_size: f64,
    level_quantum: f64,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    maximum_slope_degrees: f64,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    required_headroom: f64,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    support_probe_drop: f64,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpatialContentNavigationCell {
    column: i64,
    row: i64,
    level: i64,
    support_height: f64,
    walkable: bool,
}

#[derive(Debug, Clone, Copy)]
struct SpatialContentIdentity {
    content_reference: NativeContentReferenceHandle,
    collision_revision: u64,
    navigation_revision: u64,
    collision_vertex_count: u64,
    collision_triangle_count: u64,
    navigation_cell_count: u64,
    collision_projection_hash: u64,
    navigation_projection_hash: u64,
}

/// An admitted artifact's walkable cells in its own grid, with their support
/// heights.
struct ContentNavigationCells {
    cell_size: f64,
    level_quantum: f64,
    cells: Vec<(VoxelCoord, f64)>,
}

/// A spatial content artifact as admitted: its collider asset, under an id
/// given at admission, and its navigation cells. One is parsed per content
/// identity (`ContentIdentity`) and shared, unchanged, by the base artifact
/// and every placement of it; a reloaded file with new bytes has a new
/// identity and is a new admission.
struct AdmittedSpatialContent {
    /// The content path it was first admitted from, for inspection.
    path: String,
    /// Its collider asset's id, and the base artifact's instance id.
    asset_id: StaticMeshAssetId,
    collision: Option<StaticMeshColliderAsset>,
    navigation: ContentNavigationCells,
}

impl AdmittedSpatialContent {
    fn asset(&self) -> Option<StaticMeshAssetId> {
        self.collision.as_ref().map(|asset| asset.id)
    }
}

/// A placed artifact: its collision is the static-mesh instance under its
/// product identity, of its content's asset.
#[derive(Clone)]
struct PlacedContentArtifact {
    content: Arc<AdmittedSpatialContent>,
    offset: [i64; 3],
    /// Quarter turns about +Y, 0 to 3.
    turns: u8,
    /// Continuous world-unit translation after the integer offset and turn.
    translation: [f64; 3],
}

impl PlacedContentArtifact {
    fn asset(&self) -> Option<StaticMeshAssetId> {
        self.content.asset()
    }

    fn cells(&self) -> impl Iterator<Item = ComposedCell> + '_ {
        layer_cells(
            &self.content.navigation,
            self.offset,
            self.turns,
            self.translation,
        )
    }
}

/// One artifact cell where its layer of the composition puts it: the grid
/// cell, its support height and its continuous X/Z centre.
type ComposedCell = (VoxelCoord, f64, [f64; 2]);

/// A layer of the composition: the base artifact (`None`) first, then the
/// placed ones by id.
type CompositionLayer = Option<u64>;

/// The cells `cells` covers placed at `offset` whole cells and levels,
/// `turns` quarter turns and a continuous `translation`.
fn layer_cells(
    cells: &ContentNavigationCells,
    [column, level, row]: [i64; 3],
    turns: u8,
    [translation_x, translation_y, translation_z]: [f64; 3],
) -> impl Iterator<Item = ComposedCell> + '_ {
    let rise = level as f64 * cells.level_quantum + translation_y;
    cells.cells.iter().map(move |(cell, support)| {
        let [x, z] = quarter_turned_cell([cell.x, cell.z], turns);
        let at = VoxelCoord::new(x + column, cell.y + level, z + row);
        let local_center = [
            (cell.x as f64 + 0.5) * cells.cell_size,
            (cell.z as f64 + 0.5) * cells.cell_size,
        ];
        let [turned_center_x, turned_center_z] = quarter_turned_point(local_center, turns);
        let center = [
            turned_center_x + column as f64 * cells.cell_size + translation_x,
            turned_center_z + row as f64 * cells.cell_size + translation_z,
        ];
        (at, support + rise, center)
    })
}

/// What every layer of a composition puts in each cell, so a call that
/// adds or removes layers recomposes only their cells. A cell takes the
/// highest support, the earliest layer's on a tie.
#[derive(Default)]
struct ComposedCells {
    /// The support and centre each layer puts in each cell it covers; a
    /// layer covering a cell twice keeps its higher support.
    layers: BTreeMap<(VoxelCoord, CompositionLayer), (f64, [f64; 2])>,
    /// The layers with a cell centred off its grid cell's centre in X/Z.
    translated: BTreeSet<CompositionLayer>,
}

impl ComposedCells {
    fn add(
        &mut self,
        layer: CompositionLayer,
        cells: impl Iterator<Item = ComposedCell>,
        grid: VoxelGridSpec,
        touched: &mut Vec<VoxelCoord>,
    ) {
        for (at, support, center) in cells {
            let grid_center = grid.voxel_center_world(at);
            if (center[0] - grid_center.x).abs() > f64::EPSILON
                || (center[1] - grid_center.z).abs() > f64::EPSILON
            {
                self.translated.insert(layer);
            }
            match self.layers.entry((at, layer)) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert((support, center));
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    if support > entry.get().0 {
                        entry.insert((support, center));
                    }
                }
            }
            touched.push(at);
        }
    }

    /// Takes out a layer that [`Self::add`] put `cells` in.
    fn remove(
        &mut self,
        layer: CompositionLayer,
        cells: impl Iterator<Item = ComposedCell>,
        touched: &mut Vec<VoxelCoord>,
    ) {
        self.translated.remove(&layer);
        for (at, ..) in cells {
            if self.layers.remove(&(at, layer)).is_some() {
                touched.push(at);
            }
        }
    }

    /// The support and centre a cell takes, if any layer covers it.
    fn composed(&self, cell: VoxelCoord) -> Option<(f64, [f64; 2])> {
        let mut best: Option<(f64, [f64; 2])> = None;
        for &(support, center) in self
            .layers
            .range((cell, None)..=(cell, Some(u64::MAX)))
            .map(|(_, value)| value)
        {
            if best.is_none_or(|(current, _)| support > current) {
                best = Some((support, center));
            }
        }
        best
    }

    /// The composition's whole navigation at `revision`.
    fn navigation(
        &self,
        grid: VoxelGridSpec,
        max_step_cells: u8,
        grid_origin: [f64; 3],
        revision: u64,
        level_quantum: f64,
    ) -> NavigationState {
        // The layers come by cell, so each cell's winner is known in turn.
        let mut composed: Vec<(VoxelCoord, f64, [f64; 2])> = Vec::new();
        for (&(cell, _), &(support, center)) in &self.layers {
            match composed.last_mut() {
                Some(last) if last.0 == cell => {
                    if support > last.1 {
                        *last = (cell, support, center);
                    }
                }
                _ => composed.push((cell, support, center)),
            }
        }
        let supports: BTreeMap<_, _> = composed
            .iter()
            .map(|&(cell, support, _)| (cell, support))
            .collect();
        let cell_centers = composed
            .into_iter()
            .map(|(cell, _, center)| (cell, center))
            .collect();
        let projection = NavProjection::from_walkable_cells(grid, supports.keys().copied());
        NavigationState {
            source: NavigationSource::HostWalkableCells,
            traversal: NavTraversalOverlay::empty(),
            projection_hash: projection.projection_hash(),
            projection,
            policy: PlanarNavNeighborPolicy {
                max_step_cells,
                diagonal: false,
            },
            edge_admission: None,
            components: None,
            agent_height_voxels: 0,
            require_solid_floor: false,
            volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
            vertical_mapping: Some(NavigationVerticalMapping::new(
                level_quantum,
                supports,
                cell_centers,
                !self.translated.is_empty(),
                None,
                true,
                grid.voxel_size(),
            )),
            revision,
            grid_origin,
            edge_kinds: None,
        }
    }
}

/// The artifacts that make up a session's planar navigation: the base one
/// `ReplaceContentArtifact` installed and those placed beside it. Its grid
/// stands beside collision-derived grids on other ids; replacing collision
/// or navigation another way ends it. Unloading every artifact does not, so
/// a later placement keeps the composition's grid.
#[derive(Default)]
struct SpatialContentComposition {
    active: bool,
    base: Option<(SpatialContentIdentity, Arc<AdmittedSpatialContent>)>,
    placed: BTreeMap<u64, PlacedContentArtifact>,
    cells: ComposedCells,
}

impl SpatialContentComposition {
    /// Take the `leaving` placements out and put the `arriving` ones in,
    /// counting each cell in `progress`; returns the cells touched.
    fn place(
        &mut self,
        leaving: &BTreeSet<u64>,
        arriving: BTreeMap<u64, PlacedContentArtifact>,
        grid: VoxelGridSpec,
        progress: &AtomicUsize,
    ) -> Vec<VoxelCoord> {
        let mut touched = Vec::new();
        for id in leaving {
            if let Some(placed) = self.placed.remove(id) {
                self.cells
                    .remove(Some(*id), counted(placed.cells(), progress), &mut touched);
            }
        }
        for (id, placed) in arriving {
            self.cells.add(
                Some(id),
                counted(placed.cells(), progress),
                grid,
                &mut touched,
            );
            self.placed.insert(id, placed);
        }
        self.active = true;
        touched
    }

    /// Compose the cells again from the layers, after a deferred batch that
    /// took them was lost or failed to install.
    fn recompose_cells(&mut self, grid: Option<VoxelGridSpec>) {
        let mut cells = ComposedCells::default();
        if let Some(grid) = grid {
            let mut touched = Vec::new();
            if let Some((_, base)) = &self.base {
                cells.add(
                    None,
                    layer_cells(&base.navigation, [0; 3], 0, [0.0; 3]),
                    grid,
                    &mut touched,
                );
            }
            for (id, placed) in &self.placed {
                cells.add(Some(*id), placed.cells(), grid, &mut touched);
            }
        }
        self.cells = cells;
    }

    /// The level quantum every layer shares, or one with no layers.
    fn level_quantum(&self) -> f64 {
        self.base
            .as_ref()
            .map(|(_, content)| &content.navigation)
            .or_else(|| {
                self.placed
                    .values()
                    .next()
                    .map(|placed| &placed.content.navigation)
            })
            .map_or(1.0, |cells| cells.level_quantum)
    }

    /// Brings `navigation` to the composition after its `touched` cells
    /// changed: in place when it is the composition's own (`installed`) on
    /// `grid` and they are fewer than the cells it holds, otherwise built
    /// whole. Overlays a product set on it go, as when it is built.
    #[allow(
        clippy::too_many_arguments,
        reason = "the navigation's grid, policy, frame and revision are separate facts"
    )]
    fn install_navigation(
        &self,
        navigation: &mut Option<NavigationState>,
        installed: bool,
        grid: VoxelGridSpec,
        max_step_cells: u8,
        grid_origin: [f64; 3],
        revision: u64,
        mut touched: Vec<VoxelCoord>,
    ) {
        let level_quantum = self.level_quantum();
        touched.sort_unstable();
        touched.dedup();
        if let Some(current) = navigation.as_mut().filter(|current| {
            installed
                && current.projection.grid() == grid
                && current.vertical_mapping.is_some()
                && touched.len() < current.projection.walkable_len()
        }) {
            current.recompose(&self.cells, &touched, level_quantum);
            current.policy = PlanarNavNeighborPolicy {
                max_step_cells,
                diagonal: false,
            };
            current.traversal = NavTraversalOverlay::empty();
            current.volumetric_traversal = VolumetricNavTraversalOverlay::empty();
            current.revision = revision;
        } else {
            *navigation = Some(self.cells.navigation(
                grid,
                max_step_cells,
                grid_origin,
                revision,
                level_quantum,
            ));
        }
    }
}

/// Engine-owned collision/navigation mechanisms. Player and game state never
/// live here: character and ray queries read the call's typed facts directly.
pub(crate) struct RuntimeSpatialBridge {
    pub(crate) sessions: BTreeMap<u64, SpatialSession>,
    /// The latest Spatial or Voxel refusal; both tables share this bridge.
    pub(crate) operation_diagnostics: crate::operation_diagnostics::OperationDiagnostics,
    collision_source: SpatialCollisionSource,
    sibling_appearance: Option<*mut crate::appearance::RuntimeAppearanceBridge>,
    /// The ImplicitSurfaces owner a density stamp reads its field from.
    pub(crate) sibling_implicit: Option<*mut crate::implicit_surfaces::RuntimeImplicitBridge>,
    content: Option<*const crate::content::RuntimeContentBridge>,
    admitted_content: AdmittedContentCache,
    next_session: u64,
    next_heightfield_collider: u64,
    pub(crate) prepared_world_origins: BTreeMap<u64, crate::world_origin::PreparedWorldOriginOwner>,
    pub(crate) next_world_origin_prepared: u64,
    /// Backing of the latest borrowed Spatial, Kinematic or Voxel result.
    pub(crate) borrowed: crate::operation_diagnostics::BorrowedResult,
    update_attribution: RuntimeUpdateAttribution,
    last_character_query_stats: CharacterCollisionQueryStats,
    /// Whether sessions build chunk distance fields: the renderer's
    /// distance-field occlusion is selected (`RendererSettings`).
    distance_fields: bool,
    /// Where sessions report a deferred change they could not install.
    diagnostics: Option<RuntimeDiagnosticsSink>,
    /// What a product request asked for outside its range and went on.
    pub(crate) request_warnings: crate::diagnostics::RequestWarnings,
}

/// A collision-derived grid standing beside the one published last.
struct NavigationGrid {
    navigation: NavigationState,
    cache: Option<CollisionNavigationCache>,
}

/// What turns a derivation's delta into a grid, besides the delta.
#[derive(Clone, Copy)]
struct GridFinish {
    grid: VoxelGridSpec,
    policy: PlanarNavNeighborPolicy,
    step_height: f64,
    cell_size: f64,
    snap: SupportSnap,
}

impl GridFinish {
    /// The grid `delta` describes, applied to the cache it was derived
    /// against and the graph installed from it (in place) when there are
    /// those, with its components labelled and hashed. Its receipt's time
    /// runs from `started`.
    fn build(
        self,
        delta: CollisionNavigationDelta,
        previous: Option<CollisionNavigationCache>,
        installed: Option<CollisionNavigationGraph>,
        started: Instant,
    ) -> DerivedGrid {
        let (derived_columns, reused_columns, edge_tests) = (
            delta.derived_columns(),
            delta.reused_columns(),
            delta.edge_tests(),
        );
        let (cache, graph) = delta.apply(self.grid, previous, installed);
        let CollisionNavigationGraph {
            projection,
            supports: support_heights,
            centers: cell_centers,
            edge_admission,
            jumps,
        } = graph;
        let components = NavComponents::label(&projection, &edge_admission, self.policy);
        let projection_hash = collision_navigation_projection_hash(&projection, &edge_admission);
        // Supports standing off their column's centre keep their cells:
        // positions still map to cells by column.
        let vertical_mapping = NavigationVerticalMapping::new(
            self.cell_size,
            support_heights,
            cell_centers,
            false,
            Some(self.snap),
            false,
            self.cell_size,
        );
        let receipt = NativeCollisionNavigationReplaceReceipt {
            walkable_cell_count: projection.walkable_len() as u64,
            projection_hash,
            navigation_revision: 0,
            derived_column_count: derived_columns,
            reused_column_count: reused_columns,
            edge_test_count: edge_tests,
            derivation_microseconds: u64::try_from(started.elapsed().as_micros())
                .unwrap_or(u64::MAX),
            component_count: components.len() as u64,
            pending: false,
        };
        DerivedGrid {
            cache,
            navigation: NavigationState {
                source: NavigationSource::CollisionDerived(receipt),
                projection,
                projection_hash,
                policy: self.policy,
                edge_admission: Some(edge_admission),
                components: Some(components),
                agent_height_voxels: 0,
                require_solid_floor: true,
                traversal: NavTraversalOverlay::empty(),
                volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
                vertical_mapping: Some(vertical_mapping),
                revision: 0,
                grid_origin: [0.0; 3],
                edge_kinds: Some(NavigationEdgeKinds {
                    jumps,
                    step_height: self.step_height,
                }),
            },
        }
    }
}

/// A collision-derived grid built and ready to install; its revision is set
/// when it installs.
struct DerivedGrid {
    cache: CollisionNavigationCache,
    navigation: NavigationState,
}

/// What installing a collision-derived grid replaced.
type ReplacedGrid = (
    Option<CollisionNavigationCache>,
    Option<NavigationState>,
    SpatialContentComposition,
);

/// What a deferred derivation's worker hands back: the grid, `None` once
/// cancelled, or why it was refused.
type DerivationOutcome = Result<Option<DerivedGrid>, String>;

/// A collision-derived grid deriving on a worker from the scene as it was at
/// the call, and the collision changes made since.
struct PendingDerivation {
    /// Held for its drop.
    _cancel: CancelOnDrop,
    worker: std::thread::JoinHandle<DerivationOutcome>,
    changes: ChangesSince,
}

/// Cancels a deferred derivation when its pending entry is dropped: the
/// worker stops between runs of columns and its result is dropped.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct SpatialSession {
    pub(crate) scene: Arc<VoxelCollisionScene>,
    pub(crate) world_origin: engine_spatial::WorldOriginState,
    /// The grid published last, which a request naming no grid reads.
    navigation: Option<NavigationState>,
    navigation_revision: u64,
    /// The last collision-derived publication's columns and edges, kept so
    /// the next one derives only what moved or changed.
    collision_navigation: Option<CollisionNavigationCache>,
    /// Other collision-derived grids, for agents of other sizes, by grid id.
    grids_beside: BTreeMap<u64, NavigationGrid>,
    /// Collision-derived grids deriving on workers, by grid id. Dropping one
    /// cancels it.
    derivations: BTreeMap<u64, PendingDerivation>,
    /// Grids whose latest deferred derivation was refused.
    refused_derivations: BTreeSet<u64>,
    /// Surface-crawler grids, by grid id, beside the planar ones.
    surface_grids: BTreeMap<u64, surface_navigation::SurfaceGrid>,
    /// Surface grids deriving on workers; dropping one cancels it.
    surface_derivations: BTreeMap<u64, surface_navigation::PendingSurfaceDerivation>,
    refused_surface_derivations: BTreeSet<u64>,
    content: SpatialContentComposition,
    controller: CharacterControllerService,
    last_character_receipt: Option<CharacterControllerReceipt>,
    last_character_config: Option<NativeCharacterControllerConfig>,
    last_character_mesh_entities: BTreeMap<u64, u64>,
    /// The product obstacle boxes the last character step collided with:
    /// none an admitted mesh instance represents.
    last_character_obstacles: Vec<CharacterObstacle>,
    triggers: TriggerVolumeSystem,
    /// Deferred residency changes' meshes and colliders, oldest first,
    /// building on worker threads until they install.
    pub(crate) deferred: std::collections::VecDeque<engine_spatial::DeferredChunkRebuild>,
    /// Deferred static collision and spatial content batches, prepared one
    /// at a time.
    static_deferred: static_deferred::StaticDeferred,
    /// Heightfield colliders, whose tiles ride those batches.
    heightfield_colliders: heightfield_collider::SessionColliders,
    /// Vegetation copies standing as colliders, which ride them too.
    vegetation_colliders: vegetation_collider::SessionVegetation,
    /// Where a deferred change nobody waits on reports its refusal.
    diagnostics: Option<RuntimeDiagnosticsSink>,
}

impl SpatialSession {
    /// Reports a deferred change that installed nothing: nobody is waiting
    /// on its receipt, so the host's diagnostics are where it is seen.
    pub(super) fn report_deferred_refusal(&self, code: &'static str, message: String) {
        if let Some(sink) = &self.diagnostics {
            // A report must not fail the update that makes it.
            let _ = sink.publish(RuntimeDiagnosticEvent::new(
                RuntimeDiagnosticSeverity::Warning,
                RuntimeDiagnosticDisposition::RejectedRecoverable,
                "spatial",
                code,
                message,
            ));
        }
    }

    /// Install every deferred residency change's meshes and colliders,
    /// waiting for those still building: a change that is not deferred
    /// follows. Callers republish the scene, as
    /// [`RuntimeSpatialBridge::edit_scene`] does.
    pub(crate) fn settle(&mut self) {
        while let Some(rebuild) = self.deferred.pop_front() {
            self.install(rebuild);
        }
        self.settle_static();
    }

    /// Install the deferred static collision and content batches, with the
    /// heightfield tiles sampled so far, waiting for those still baking.
    /// Deferred residency rebuilds keep building.
    pub(crate) fn settle_static(&mut self) {
        self.flush_heightfield_colliders();
        while !self.static_deferred.is_empty() {
            self.start_deferred();
            if let Some(taken) = self.static_deferred.take() {
                self.install_static(taken);
            }
        }
    }

    /// Install the deferred static collision or content batch prepared so
    /// far and start the next. Returns whether any installed.
    pub(crate) fn install_built_collision(&mut self) -> bool {
        let mut installed = false;
        while self.static_deferred.is_baked() {
            let taken = self.static_deferred.take().expect("checked above");
            self.install_static(taken);
            self.start_deferred();
            installed = true;
        }
        installed
    }

    /// Start preparing the next deferred batch, when none is being prepared,
    /// against the session as the batches before it left it. A content
    /// batch takes the composed cells with it until it installs; every
    /// change that would read them installs it first.
    fn start_deferred(&mut self) {
        let Some((number, batch)) = self.static_deferred.next() else {
            return;
        };
        let projection = self.scene.static_mesh_projection().clone();
        match batch {
            static_deferred::DeferredBatch::Collision(batch) => {
                self.static_deferred
                    .spawn(number, false, Vec::new(), move |progress| {
                        static_deferred::bake(&projection, batch, progress)
                    });
            }
            static_deferred::DeferredBatch::Content(batch) => {
                let grid_origin = self.content_grid_origin();
                let composition = SpatialContentComposition {
                    active: self.content.active,
                    base: self.content.base.clone(),
                    placed: self.content.placed.clone(),
                    cells: std::mem::take(&mut self.content.cells),
                };
                let placing = batch.placing();
                self.static_deferred
                    .spawn(number, true, placing, move |progress| {
                        admit_content_batch(composition, grid_origin, &projection, batch, progress)
                    });
            }
        }
    }

    fn install_static(&mut self, taken: static_deferred::Taken) {
        let static_deferred::Taken {
            number,
            content,
            baked,
        } = taken;
        let installed = match baked {
            Ok(static_deferred::Prepared::Collision(plan, baked)) => Arc::make_mut(&mut self.scene)
                .install_static_mesh_residency(plan, baked)
                .map(drop)
                .map_err(|error| format!("{error:?}")),
            Ok(static_deferred::Prepared::Content(admission)) => self.install_content(*admission),
            Err(refused) => {
                if content {
                    match refused.cells {
                        Some(cells) => self.content.cells = cells,
                        None => self.content.recompose_cells(self.content_grid_spec()),
                    }
                }
                Err(refused.reason)
            }
        };
        if let Err(error) = &installed {
            // Nobody is waiting on a receipt: the batch changes nothing, and
            // the readout counts it refused.
            self.report_deferred_refusal(
                "CSHARP_COLLISION_RESIDENCY_DEFERRED",
                format!("batch {number}: {error}"),
            );
        }
        self.static_deferred.finish(number, installed.is_err());
        self.heightfield_colliders
            .finished(number, installed.is_ok());
    }

    /// Install a content batch a worker admitted: its collision, then the
    /// composition and navigation it built, under a new navigation revision.
    fn install_content(&mut self, admission: ContentAdmission) -> Result<(), String> {
        let ContentAdmission {
            composition,
            mut navigation,
            collision,
            baked,
        } = admission;
        if let Err(error) =
            Arc::make_mut(&mut self.scene).install_static_mesh_residency(collision, baked)
        {
            // The worker changed the cells it took; the layers are as they
            // were.
            self.content.recompose_cells(self.content_grid_spec());
            return Err(format!("{error:?}"));
        }
        self.bring_content_forward(navigation.grid_id());
        self.navigation_revision += 1;
        navigation.revision = self.navigation_revision;
        let SpatialContentComposition {
            base,
            placed,
            cells,
            ..
        } = std::mem::replace(&mut self.content, composition);
        // The placements that left let go of their admitted artifacts here,
        // as a synchronous change's do: an artifact nothing holds is gone
        // from the admission cache now, and a later placement of its content
        // is admitted anew under a new collider asset id. Released on the
        // thread below, it raced the next batch's admission, which could
        // revive the old id, and the projection then differed from the
        // synchronous calls' (#11617). An artifact frees three flat vectors.
        drop((base, placed));
        let replaced = (cells, self.navigation.replace(navigation));
        // Freeing a large composition's navigation takes an update several
        // milliseconds, so a thread of its own does it; when none can be
        // spawned, the closure and what it holds drop here.
        let _ = std::thread::Builder::new()
            .name("rusty-content-release".to_owned())
            .spawn(move || drop(replaced));
        Ok(())
    }

    /// Where the composition's navigation grid's zero corner lies; a first
    /// placement starts a composition on the current frame.
    fn content_grid_origin(&self) -> [f64; 3] {
        self.content_grid()
            .map_or([0.0; 3], |navigation| navigation.grid_origin)
    }

    fn content_grid_spec(&self) -> Option<VoxelGridSpec> {
        self.content_grid()
            .map(|navigation| navigation.projection.grid())
    }

    /// Whether `navigation` is the composition's grid: while a composition
    /// is active, the one grid the session holds that is not derived from
    /// collision.
    fn is_content_grid(&self, navigation: &NavigationState) -> bool {
        self.content.active && !matches!(navigation.source, NavigationSource::CollisionDerived(_))
    }

    /// The composition's grid, the latest or standing beside it.
    fn content_grid(&self) -> Option<&NavigationState> {
        self.navigation
            .iter()
            .chain(self.grids_beside.values().map(|grid| &grid.navigation))
            .find(|navigation| self.is_content_grid(navigation))
    }

    /// Makes the composition's grid the latest for a content publication
    /// on `grid_id`. Collision-derived grids under other ids stand beside
    /// it and keep deriving; one under `grid_id` or the composition's id,
    /// and its derivation, go. With no composition, a grid of another kind
    /// goes too: it held the session alone.
    fn bring_content_forward(&mut self, grid_id: u64) {
        let current = self
            .content_grid()
            .map_or(grid_id, NavigationState::grid_id);
        if !self.content.active {
            self.grids_beside.retain(|_, grid| {
                matches!(
                    grid.navigation.source,
                    NavigationSource::CollisionDerived(_)
                )
            });
        }
        self.bring_forward(current);
        for id in [current, grid_id] {
            self.derivations.remove(&id);
            self.refused_derivations.remove(&id);
            self.grids_beside.remove(&id);
        }
        if self
            .navigation
            .as_ref()
            .is_some_and(|latest| matches!(latest.source, NavigationSource::CollisionDerived(_)))
        {
            self.navigation = None;
        }
        self.collision_navigation = None;
    }

    /// Recomposes the composition's grid where it stands, after its
    /// `touched` cells changed, under a new navigation revision. Which grid
    /// is the latest does not change.
    fn recompose_content_grid(&mut self, touched: Vec<VoxelCoord>) {
        let latest = self
            .navigation
            .as_ref()
            .is_some_and(|navigation| self.is_content_grid(navigation));
        let mut slot = if latest {
            self.navigation.take()
        } else {
            let Some(id) = self.content_grid().map(NavigationState::grid_id) else {
                return;
            };
            self.grids_beside.remove(&id).map(|grid| grid.navigation)
        };
        let Some((grid, max_step_cells, grid_origin)) = slot.as_ref().map(|current| {
            (
                current.projection.grid(),
                current.policy.max_step_cells,
                current.grid_origin,
            )
        }) else {
            return;
        };
        let revision = self.navigation_revision + 1;
        self.content.install_navigation(
            &mut slot,
            true,
            grid,
            max_step_cells,
            grid_origin,
            revision,
            touched,
        );
        self.navigation_revision = revision;
        match (latest, slot) {
            (true, slot) => self.navigation = slot,
            (false, Some(navigation)) => {
                self.grids_beside.insert(
                    navigation.grid_id(),
                    NavigationGrid {
                        navigation,
                        cache: None,
                    },
                );
            }
            (false, None) => {}
        }
    }

    /// A content residency receipt for the composition live now.
    fn content_residency_receipt(
        &self,
        collision_revision_before: u64,
        deferred_batch: u64,
    ) -> NativeSpatialContentArtifactResidencyReceipt {
        let live = self.scene.static_mesh_projection();
        let navigation = self.content_grid().map_or((0, 0), |navigation| {
            (
                navigation.projection.walkable_len() as u64,
                navigation.projection_hash,
            )
        });
        NativeSpatialContentArtifactResidencyReceipt {
            collision_revision_before,
            collision_revision_after: live.revision(),
            navigation_revision: self.navigation_revision,
            instance_count: self.content.placed.len() as u64,
            navigation_cell_count: navigation.0,
            collision_projection_hash: live.projection_hash(),
            navigation_projection_hash: navigation.1,
            deferred_batch,
        }
    }

    /// Install the deferred residency changes built so far, oldest first,
    /// stopping at the first still building. Returns whether any installed.
    pub(crate) fn install_built(&mut self) -> bool {
        let mut installed = false;
        while self
            .deferred
            .front()
            .is_some_and(|rebuild| rebuild.is_built())
        {
            let rebuild = self.deferred.pop_front().expect("checked above");
            self.install(rebuild);
            installed = true;
        }
        installed
    }

    fn install(&mut self, rebuild: engine_spatial::DeferredChunkRebuild) {
        let changed: Vec<_> = rebuild.changed_chunks().collect();
        let installed = self.change_collision(|scene| {
            let installed = rebuild.install(scene);
            let regions = changed
                .iter()
                .map(|chunk| {
                    crate::voxel::collision_reach(scene, crate::voxel::chunk_box(scene, *chunk))
                })
                .collect();
            (installed, regions)
        });
        if let Err(error) = installed {
            // Nobody is waiting on a receipt: the change's chunks are back as
            // they were, as a synchronous change that fails leaves them, or
            // keep their meshes until a later change rebuilds them.
            self.report_deferred_refusal("CSHARP_VOXEL_RESIDENCY_DEFERRED", error.to_string());
        }
    }

    /// Applies a collision change confined to the world boxes `change`
    /// returns, so the next collision-derived navigation publication
    /// re-derives only the columns near them.
    pub(crate) fn change_collision<R>(
        &mut self,
        change: impl FnOnce(&mut VoxelCollisionScene) -> (R, Vec<([f64; 3], [f64; 3])>),
    ) -> R {
        let before = SceneRevisions::of(&self.scene);
        let (result, regions) = change(Arc::make_mut(&mut self.scene));
        let after = SceneRevisions::of(&self.scene);
        let beside = self.grids_beside.values_mut();
        for cache in self
            .collision_navigation
            .iter_mut()
            .chain(beside.filter_map(|grid| grid.cache.as_mut()))
        {
            cache.record_change(before, after, regions.clone());
        }
        for pending in self.derivations.values_mut() {
            pending
                .changes
                .record_change(before, after, regions.clone());
        }
        result
    }

    /// Installs the scene a world-origin rebase produced. Local coordinates
    /// moved by `origin_before - origin_after` whole units. The installed
    /// navigation's grid moves with them by that amount; the collision
    /// navigation cache moves when that is a whole number of cells.
    pub(crate) fn rebase_collision(
        &mut self,
        scene: Arc<VoxelCollisionScene>,
        origin_before: [i64; 3],
        origin_after: [i64; 3],
    ) {
        let before = SceneRevisions::of(&self.scene);
        self.scene = scene;
        // A grid deriving now would install in the frame the scene left.
        self.derivations.clear();
        let shift =
            [0, 1, 2].map(|axis| origin_before[axis].saturating_sub(origin_after[axis]) as f64);
        let after = SceneRevisions::of(&self.scene);
        let beside = self.grids_beside.values_mut();
        let (navigations, caches): (Vec<_>, Vec<_>) = beside
            .map(|grid| (&mut grid.navigation, grid.cache.as_mut()))
            .unzip();
        for navigation in self.navigation.iter_mut().chain(navigations) {
            for (origin, shift) in navigation.grid_origin.iter_mut().zip(shift) {
                *origin += shift;
            }
        }
        for cache in self
            .collision_navigation
            .iter_mut()
            .chain(caches.into_iter().flatten())
        {
            cache.rebase(before, after, shift);
        }
        self.rebase_surface_grids(shift);
    }

    /// The grid a request names; 0 is the one published last.
    fn grid(&self, grid_id: u64) -> Option<&NavigationState> {
        match self.navigation.as_ref() {
            Some(latest) if grid_id == 0 || latest.grid_id() == grid_id => Some(latest),
            _ => self.grids_beside.get(&grid_id).map(|grid| &grid.navigation),
        }
    }

    fn grid_mut(&mut self, grid_id: u64) -> Option<&mut NavigationState> {
        match self.navigation.as_mut() {
            Some(latest) if grid_id == 0 || latest.grid_id() == grid_id => Some(latest),
            _ => self
                .grids_beside
                .get_mut(&grid_id)
                .map(|grid| &mut grid.navigation),
        }
    }

    /// The columns and edges of the grid a request names.
    fn grid_cache(&self, grid_id: u64) -> Option<&CollisionNavigationCache> {
        let latest = self.navigation.as_ref();
        if grid_id == 0 || latest.is_some_and(|latest| latest.grid_id() == grid_id) {
            return self.collision_navigation.as_ref();
        }
        self.grids_beside.get(&grid_id)?.cache.as_ref()
    }

    /// Makes `grid_id` the latest for a publication. The grid that was
    /// latest stands beside it when collision-derived or the composition's;
    /// navigation of another kind holds a session alone.
    fn bring_forward(&mut self, grid_id: u64) {
        if self
            .navigation
            .as_ref()
            .is_some_and(|latest| latest.grid_id() == grid_id)
        {
            return;
        }
        let forward = self.grids_beside.remove(&grid_id);
        let stands_beside = self.navigation.as_ref().is_some_and(|latest| {
            matches!(latest.source, NavigationSource::CollisionDerived(_))
                || self.is_content_grid(latest)
        });
        if forward.is_none() && !stands_beside {
            return;
        }
        let (navigation, cache) = match forward {
            Some(grid) => (Some(grid.navigation), grid.cache),
            None => (None, None),
        };
        let cache = std::mem::replace(&mut self.collision_navigation, cache);
        if let Some(latest) = std::mem::replace(&mut self.navigation, navigation) {
            if stands_beside {
                self.grids_beside.insert(
                    latest.grid_id(),
                    NavigationGrid {
                        navigation: latest,
                        cache,
                    },
                );
            }
        }
    }

    /// Installs a built collision-derived grid as the latest under a new
    /// navigation revision. Returns its receipt and what it replaced.
    fn install_collision_grid(
        &mut self,
        grid_id: u64,
        derived: DerivedGrid,
    ) -> (NativeCollisionNavigationReplaceReceipt, ReplacedGrid) {
        let DerivedGrid {
            mut cache,
            mut navigation,
        } = derived;
        self.bring_forward(grid_id);
        self.navigation_revision += 1;
        let revision = self.navigation_revision;
        let NavigationSource::CollisionDerived(receipt) = &mut navigation.source else {
            unreachable!("a derived grid is collision-derived");
        };
        receipt.navigation_revision = revision;
        let receipt = *receipt;
        navigation.revision = revision;
        cache.set_installed(revision);
        self.refused_derivations.remove(&grid_id);
        // Replacing the composition's own grid ends the composition.
        let content = match &self.navigation {
            Some(latest) if self.is_content_grid(latest) => std::mem::take(&mut self.content),
            _ => SpatialContentComposition::default(),
        };
        let replaced = (
            self.collision_navigation.replace(cache),
            self.navigation.replace(navigation),
            content,
        );
        (receipt, replaced)
    }

    /// Installs the grids whose deferred derivations are done, without
    /// waiting for any still deriving. What they replace is freed on a
    /// thread of its own.
    pub(crate) fn install_derived_navigation(&mut self) {
        let finished: Vec<u64> = self
            .derivations
            .iter()
            .filter(|(_, pending)| pending.worker.is_finished())
            .map(|(grid_id, _)| *grid_id)
            .collect();
        for grid_id in finished {
            let PendingDerivation {
                _cancel: _,
                worker,
                changes,
            } = self.derivations.remove(&grid_id).expect("listed above");
            let outcome = worker
                .join()
                .unwrap_or_else(|_| Err("the worker panicked".to_owned()));
            match outcome {
                Ok(Some(mut derived)) => {
                    derived.cache.follow(changes);
                    let (_, replaced) = self.install_collision_grid(grid_id, derived);
                    // Freeing a large grid takes an update milliseconds; when
                    // no thread can be spawned, it drops here.
                    let _ = std::thread::Builder::new()
                        .name("rusty-navigation-release".to_owned())
                        .spawn(move || drop(replaced));
                }
                // Only a dropped entry is cancelled, and this one was not.
                Ok(None) => {}
                Err(reason) => {
                    self.report_deferred_refusal(
                        "CSHARP_COLLISION_NAVIGATION_DEFERRED",
                        format!("grid {grid_id}: {reason}"),
                    );
                    self.refused_derivations.insert(grid_id);
                }
            }
        }
    }

    /// Clears one grid. When it was the latest, the highest grid left takes
    /// its place.
    fn clear_grid(&mut self, grid_id: u64) {
        self.clear_surface_grid(grid_id);
        self.derivations.remove(&grid_id);
        if self
            .content_grid()
            .is_some_and(|grid| grid.grid_id() == grid_id)
        {
            self.content = SpatialContentComposition::default();
        }
        if self.grids_beside.remove(&grid_id).is_some() {
            return;
        }
        if !self
            .navigation
            .as_ref()
            .is_some_and(|latest| latest.grid_id() == grid_id)
        {
            return;
        }
        let next = self.grids_beside.pop_last().map(|(_, grid)| grid);
        match next {
            Some(grid) => {
                self.navigation = Some(grid.navigation);
                self.collision_navigation = grid.cache;
            }
            None => self.navigation = None,
        }
    }

    fn grid_info(&self, navigation: &NavigationState, latest: bool) -> NativeNavigationGridInfo {
        let cache = self
            .grid_cache(navigation.grid_id())
            .filter(|_| matches!(navigation.source, NavigationSource::CollisionDerived(_)));
        let bounds = cache.map(CollisionNavigationCache::bounds);
        let shape = cache.map(|cache| cache.key().policy.character.shape);
        NativeNavigationGridInfo {
            grid_id: navigation.grid_id(),
            kind: navigation.kind(),
            latest,
            walkable_cell_count: navigation.projection.walkable_len() as u64,
            projection_hash: navigation.projection_hash(),
            navigation_revision: navigation.revision,
            cell_size: navigation.projection.grid().voxel_size(),
            agent_radius: shape.map_or(0.0, |shape| shape.radius),
            agent_height: shape.map_or(0.0, |shape| shape.standing_height),
            min_x: bounds.map_or(0, |bounds| bounds.min_x),
            max_x: bounds.map_or(0, |bounds| bounds.max_x),
            min_z: bounds.map_or(0, |bounds| bounds.min_z),
            max_z: bounds.map_or(0, |bounds| bounds.max_z),
        }
    }
}

/// Facts returned after an admitted asset becomes the canonical scene for a
/// fresh Spatial session. The scene itself stays owned by the session; this
/// value contains only fixed readout data needed by the voxel-content backing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VoxelAssetSpatialPublishFacts {
    pub(crate) revision_before: u64,
    pub(crate) revision_after: u64,
    pub(crate) voxel_size: f64,
    pub(crate) chunk_size: u32,
    pub(crate) solid_voxel_count: u64,
    pub(crate) resident_chunk_count: u64,
    pub(crate) projection_version: u64,
    pub(crate) collision_revision: u64,
    pub(crate) mesh_revision: u64,
}

struct SpatialTriggerDiagnosticValue {
    code: String,
    message: String,
    source: String,
}

enum SpatialTriggerOperationError {
    Service(CsharpEngineServicesError),
    Trigger(TriggerVolumeError),
}

enum SpatialCharacterValidationError {
    Service(CsharpEngineServicesError),
    Controller(CharacterControllerError),
}

/// A retained navigation source is Engine-owned state. C# only borrows typed
/// cells for replacement calls and observes bounded query facts; it never owns
/// a pathfinding graph or a voxel world.
#[allow(
    clippy::large_enum_variant,
    reason = "navigation source retains the live voxel scene inline so source replacement has no extra allocation boundary"
)]
enum NavigationSource {
    HostWalkableCells,
    VoxelDerived(VoxelCollisionScene),
    /// With the receipt of the publication that installed it.
    CollisionDerived(NativeCollisionNavigationReplaceReceipt),
}

struct NavigationState {
    source: NavigationSource,
    projection: NavProjection,
    projection_hash: u64,
    policy: PlanarNavNeighborPolicy,
    edge_admission: Option<NavEdgeAdmission>,
    /// The components of the projection over the edge admission, labelled
    /// at publication; collision-derived navigation only.
    components: Option<NavComponents>,
    agent_height_voxels: u32,
    require_solid_floor: bool,
    traversal: NavTraversalOverlay,
    volumetric_traversal: VolumetricNavTraversalOverlay,
    vertical_mapping: Option<NavigationVerticalMapping>,
    revision: u64,
    /// Where the grid's zero corner lies in the session's current local
    /// frame. A publication's cells, supports and overlays keep their grid;
    /// each world-origin commit moves the grid with the world instead.
    grid_origin: [f64; 3],
    /// What tells a path's jumps and drops from its walks; collision-derived
    /// navigation only.
    edge_kinds: Option<NavigationEdgeKinds>,
}

struct NavigationEdgeKinds {
    jumps: BTreeSet<(VoxelCoord, VoxelCoord)>,
    /// A support lower than this below the one before is a drop.
    step_height: f64,
}

struct NavigationVerticalMapping {
    level_quantum: f64,
    support_heights: BTreeMap<VoxelCoord, f64>,
    /// Continuous X/Z centers for composed authored cells. The integer
    /// projection remains the topology; these centers keep path waypoints and
    /// position admission on the same transform as collision.
    cell_centers: BTreeMap<VoxelCoord, [f64; 2]>,
    /// Whether any authored cell moved off the integer navigation grid in X/Z.
    /// The position lookup can stay column-indexed for the common aligned case.
    has_continuous_horizontal_translation: bool,
    /// How far from a support a point may lie and still map to it:
    /// collision-derived navigation's configured snap, or for admitted
    /// artifacts (`None`) a step of the session's policy and one cell
    /// across; see [`NavigationState::world_cell`].
    snap: Option<SupportSnap>,
    /// Whether [`Self::columns`] keys a cell by the grid column its centre
    /// lies in (composed artifact cells) rather than its own column
    /// (collision-derived supports, which stand off their column's centre).
    columns_by_centre: bool,
    /// Every supported cell, ordered by the X/Z column a position looks it
    /// up in. A composed cell's centre lies in its own column until an
    /// artifact is translated, so one keying serves both lookups and a
    /// translation arriving or leaving changes only its own cells' keys. A
    /// position reads only the columns near it, whatever the session's cell
    /// count.
    columns: BTreeSet<([i64; 2], VoxelCoord)>,
}

/// The X/Z column a position looks `cell` up in; see
/// [`NavigationVerticalMapping::columns`].
fn lookup_column(
    cell: VoxelCoord,
    center: Option<&[f64; 2]>,
    by_centre: bool,
    cell_size: f64,
) -> [i64; 2] {
    match center {
        Some(center) if by_centre => center.map(|at| (at / cell_size).floor() as i64),
        _ => [cell.x, cell.z],
    }
}

impl NavigationVerticalMapping {
    fn new(
        level_quantum: f64,
        support_heights: BTreeMap<VoxelCoord, f64>,
        cell_centers: BTreeMap<VoxelCoord, [f64; 2]>,
        has_continuous_horizontal_translation: bool,
        snap: Option<SupportSnap>,
        columns_by_centre: bool,
        cell_size: f64,
    ) -> Self {
        let columns = support_heights
            .keys()
            .map(|&cell| {
                let key =
                    lookup_column(cell, cell_centers.get(&cell), columns_by_centre, cell_size);
                (key, cell)
            })
            .collect();
        Self {
            level_quantum,
            support_heights,
            cell_centers,
            has_continuous_horizontal_translation,
            snap,
            columns_by_centre,
            columns,
        }
    }

    /// The cells looked up in column `x` at rows `z`.
    fn column_cells(
        &self,
        x: i64,
        z: RangeInclusive<i64>,
    ) -> impl Iterator<Item = VoxelCoord> + '_ {
        let low = VoxelCoord::new(i64::MIN, i64::MIN, i64::MIN);
        let high = VoxelCoord::new(i64::MAX, i64::MAX, i64::MAX);
        self.columns
            .range(([x, *z.start()], low)..=([x, *z.end()], high))
            .map(|&(_, cell)| cell)
    }
}

impl NavigationState {
    /// Brings a composed navigation's `touched` cells to what `composed`
    /// puts in them; every other cell keeps its support and lookup.
    fn recompose(&mut self, composed: &ComposedCells, touched: &[VoxelCoord], level_quantum: f64) {
        let cell_size = self.projection.grid().voxel_size();
        let Some(vertical) = self.vertical_mapping.as_mut() else {
            return;
        };
        let by_centre = vertical.columns_by_centre;
        let mut walkable = Vec::new();
        for &cell in touched {
            let was = vertical.support_heights.contains_key(&cell);
            if was {
                let key =
                    lookup_column(cell, vertical.cell_centers.get(&cell), by_centre, cell_size);
                vertical.columns.remove(&(key, cell));
            }
            match composed.composed(cell) {
                Some((support, center)) => {
                    vertical.support_heights.insert(cell, support);
                    vertical.cell_centers.insert(cell, center);
                    let key = lookup_column(cell, Some(&center), by_centre, cell_size);
                    vertical.columns.insert((key, cell));
                    if !was {
                        walkable.push((cell, true));
                    }
                }
                None => {
                    vertical.support_heights.remove(&cell);
                    vertical.cell_centers.remove(&cell);
                    if was {
                        walkable.push((cell, false));
                    }
                }
            }
        }
        vertical.has_continuous_horizontal_translation = !composed.translated.is_empty();
        vertical.level_quantum = level_quantum;
        self.projection.set_walkable_cells(walkable);
        self.projection_hash = self.projection.projection_hash();
    }

    fn projection_hash(&self) -> u64 {
        self.projection_hash
    }

    fn grid_id(&self) -> u64 {
        u64::from(self.projection.grid().id().raw())
    }

    fn kind(&self) -> NativeNavigationProjectionKind {
        match &self.source {
            NavigationSource::HostWalkableCells => {
                NativeNavigationProjectionKind::HostWalkableCells
            }
            NavigationSource::VoxelDerived(_) => NativeNavigationProjectionKind::VoxelDerived,
            NavigationSource::CollisionDerived(_) => {
                NativeNavigationProjectionKind::CollisionDerived
            }
        }
    }

    fn voxel_world(&self) -> Option<&svc_spatial::VoxelWorld> {
        match &self.source {
            // A collision-derived surface includes meshes; its voxel subset
            // cannot describe free 3D space for volumetric navigation.
            NavigationSource::HostWalkableCells | NavigationSource::CollisionDerived(_) => None,
            NavigationSource::VoxelDerived(scene) => Some(scene.voxel_world()),
        }
    }

    /// The identity of the voxels volumetric navigation reads: the scene's
    /// source revision with its mesh state, which every scene build takes
    /// anew, so two scenes at one revision differ.
    fn volumetric_source_hash(&self) -> Option<u64> {
        match &self.source {
            NavigationSource::VoxelDerived(scene) => {
                Some(scene.source_revision().raw() ^ scene.mesh_state().rotate_left(32))
            }
            NavigationSource::HostWalkableCells | NavigationSource::CollisionDerived(_) => None,
        }
    }

    /// A local position in the grid's own frame.
    fn grid_position(&self, local: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|axis| local[axis] - self.grid_origin[axis])
    }

    fn world_cell(&self, position: Vec3) -> VoxelCoord {
        let [px, y, pz] = self.grid_position([position.x, position.y, position.z].map(f64::from));
        let base = self
            .projection
            .grid()
            .world_to_voxel(core_space::WorldPos::new(px, y, pz));
        let Some(vertical) = &self.vertical_mapping else {
            return base;
        };
        let grid = self.projection.grid();
        let cell_size = grid.voxel_size();
        let snap = vertical.snap.unwrap_or_else(|| {
            // An admitted artifact's walker steps up or down max_step_cells
            // levels between neighbouring cells, so a point stands on a
            // support within one such step (at least a level) of its height,
            // in its own cell or a neighbour's.
            let step = f64::from(self.policy.max_step_cells.max(1)) * vertical.level_quantum;
            SupportSnap {
                above: step,
                below: step,
                across: cell_size,
            }
        });
        // The nearest support across, then up or down, within the snap: the
        // containing cell's own supports are across zero. A translated
        // artifact's cell covers the cell around its translated centre, which
        // is looked up in the column that centre lies in, so its footprint
        // reaches up to one column further.
        let translated = vertical.has_continuous_horizontal_translation;
        let half_cell = cell_size * 0.5;
        let ring = (snap.across / cell_size).ceil().min(1024.0) as i64 + i64::from(translated);
        let [x, z] = if translated {
            [px, pz].map(|at| (at / cell_size).floor() as i64)
        } else {
            [base.x, base.z]
        };
        let mut best: Option<(f64, f64, VoxelCoord)> = None;
        for cx in x.saturating_sub(ring)..=x.saturating_add(ring) {
            for cell in vertical.column_cells(cx, z.saturating_sub(ring)..=z.saturating_add(ring)) {
                let Some(&support) = vertical.support_heights.get(&cell) else {
                    continue;
                };
                let low = if translated {
                    let Some(&[center_x, center_z]) = vertical.cell_centers.get(&cell) else {
                        continue;
                    };
                    [center_x - half_cell, center_z - half_cell]
                } else {
                    let min = grid.voxel_min_world(VoxelCoord::new(cell.x, 0, cell.z));
                    [min.x, min.z]
                };
                let across = [(px, low[0]), (pz, low[1])]
                    .map(|(at, low)| (low - at).max(at - (low + cell_size)).max(0.0));
                let across = across[0].hypot(across[1]);
                let rise = y - support;
                if across > snap.across || rise > snap.above || -rise > snap.below {
                    continue;
                }
                let key = (across, rise.abs());
                if best.is_none_or(|(a, r, _)| key < (a, r)) {
                    best = Some((key.0, key.1, cell));
                }
            }
        }
        // No support within the snap: a cell no navigation holds, so the
        // query answers not walkable. A translated artifact owns only its
        // translated cells, so the integer cell is not a fallback either.
        best.map_or(VoxelCoord::new(base.x, i64::MIN, base.z), |(_, _, cell)| {
            cell
        })
    }

    /// How each cell of `path` is reached from the one before.
    fn path_edge_kinds(&self, path: &[VoxelCoord]) -> Box<[NativeNavigationPathEdge]> {
        let Some(kinds) = &self.edge_kinds else {
            return vec![NativeNavigationPathEdge::default(); path.len()].into_boxed_slice();
        };
        let height = |cell: &VoxelCoord| {
            self.vertical_mapping
                .as_ref()
                .and_then(|vertical| vertical.support_heights.get(cell))
                .copied()
        };
        std::iter::once(NativeNavigationEdgeKind::Walk)
            .chain(path.windows(2).map(|pair| {
                if kinds.jumps.contains(&(pair[0], pair[1])) {
                    NativeNavigationEdgeKind::Jump
                } else if height(&pair[0])
                    .zip(height(&pair[1]))
                    .is_some_and(|(from, to)| from - to > kinds.step_height)
                {
                    NativeNavigationEdgeKind::Drop
                } else {
                    NativeNavigationEdgeKind::Walk
                }
            }))
            .take(path.len())
            .map(|kind| NativeNavigationPathEdge { kind })
            .collect()
    }

    fn cell_center(&self, cell: VoxelCoord) -> Vec3 {
        let center = self.projection.grid().voxel_center_world(cell);
        let y = self
            .vertical_mapping
            .as_ref()
            .and_then(|vertical| vertical.support_heights.get(&cell))
            .copied()
            .unwrap_or(center.y);
        let [x, z] = self
            .vertical_mapping
            .as_ref()
            .and_then(|vertical| vertical.cell_centers.get(&cell).copied())
            .unwrap_or([center.x, center.z]);
        let [ox, oy, oz] = self.grid_origin;
        Vec3::new((x + ox) as f32, (y + oy) as f32, (z + oz) as f32)
    }
}

/// Private Engine wiring between the named Spatial and Dynamics families.
/// Product code can only pass the typed session owner through the generated
/// binding request; it never retains or observes this projection directly.
#[derive(Clone)]
pub(crate) struct SpatialCollisionSource {
    scenes: Rc<RefCell<BTreeMap<u64, SpatialCollisionSceneState>>>,
    next_cursor_identity: Rc<RefCell<u64>>,
    /// Each session's world origin as of its last published scene, for the
    /// services that resolve world positions into its local frame (a
    /// backdrop's anchor).
    origins: Rc<RefCell<BTreeMap<u64, core_space::WorldOrigin>>>,
    /// The air graphs kept for sessions a service asked one of, told of
    /// each scene their session publishes.
    airs: Rc<RefCell<BTreeMap<u64, crate::air::AirKeeper>>>,
}

struct SpatialCollisionSceneState {
    scene: Arc<VoxelCollisionScene>,
    cursor_identity: u64,
}

impl SpatialCollisionSource {
    fn new() -> Self {
        Self {
            scenes: Rc::new(RefCell::new(BTreeMap::new())),
            next_cursor_identity: Rc::new(RefCell::new(1)),
            origins: Rc::new(RefCell::new(BTreeMap::new())),
            airs: Rc::new(RefCell::new(BTreeMap::new())),
        }
    }

    /// The session's air graph, kept from the first time it is asked for
    /// until the session goes.
    pub(crate) fn air(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<crate::air::AirReader, CsharpEngineServicesError> {
        if let Some(keeper) = self.airs.borrow().get(&handle.value) {
            return Ok(keeper.reader());
        }
        let scene = self.scene(handle)?;
        let keeper = crate::air::AirKeeper::new(&scene);
        let reader = keeper.reader();
        self.airs.borrow_mut().insert(handle.value, keeper);
        Ok(reader)
    }

    /// The session's world origin, while it lives.
    pub(crate) fn world_origin(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Option<core_space::WorldOrigin> {
        self.origins.borrow().get(&handle.value).copied()
    }

    pub(crate) fn scene(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<Arc<VoxelCollisionScene>, CsharpEngineServicesError> {
        self.scenes
            .borrow()
            .get(&handle.value)
            .map(|value| value.scene.clone())
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPATIAL_SESSION",
                    "C# used an unknown or disposed spatial session",
                )
            })
    }

    /// A monotonically assigned publication identity. Unlike a projection-local revision, it
    /// cannot alias when a rebuilt scene begins again at projection version one.
    pub(crate) fn cursor_identity(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<u64, CsharpEngineServicesError> {
        self.scenes
            .borrow()
            .get(&handle.value)
            .map(|value| value.cursor_identity)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPATIAL_SESSION",
                    "C# used an unknown or disposed spatial session",
                )
            })
    }

    /// Drop the shared copy of a session's scene so the session holds the
    /// only reference and can mutate it in place. Publish it again
    /// afterwards, or [`Self::restore`] the returned publication identity
    /// when nothing changed.
    fn detach(&self, handle: NativeSpatialSessionHandle) -> Option<u64> {
        self.scenes
            .borrow_mut()
            .remove(&handle.value)
            .map(|published| published.cursor_identity)
    }

    /// Publish an unchanged scene again under the identity it had before
    /// [`Self::detach`].
    fn restore(
        &self,
        handle: NativeSpatialSessionHandle,
        scene: Arc<VoxelCollisionScene>,
        cursor_identity: Option<u64>,
    ) {
        if let Some(cursor_identity) = cursor_identity {
            self.scenes.borrow_mut().insert(
                handle.value,
                SpatialCollisionSceneState {
                    scene,
                    cursor_identity,
                },
            );
        }
    }

    /// Applies `change` to a session's scene in place and publishes the
    /// result. The published copy is detached first, so the scene is copied
    /// only while a reader still holds it, and that reader keeps seeing it
    /// unchanged. `change` leaves the scene unchanged when it refuses; the
    /// publication then stays as it was.
    fn change_scene<R, E>(
        &self,
        handle: NativeSpatialSessionHandle,
        scene: &mut Arc<VoxelCollisionScene>,
        change: impl FnOnce(&mut VoxelCollisionScene) -> Result<R, E>,
    ) -> Result<R, E> {
        let published = self.detach(handle);
        match change(Arc::make_mut(scene)) {
            Ok(result) => {
                self.publish_scene(handle, Arc::clone(scene));
                Ok(result)
            }
            Err(error) => {
                self.restore(handle, Arc::clone(scene), published);
                Err(error)
            }
        }
    }

    pub(crate) fn publish_scene(
        &self,
        handle: NativeSpatialSessionHandle,
        scene: Arc<VoxelCollisionScene>,
    ) {
        if let Some(keeper) = self.airs.borrow_mut().get_mut(&handle.value) {
            keeper.scene_changed(&scene);
        }
        let mut next_identity = self.next_cursor_identity.borrow_mut();
        let cursor_identity = *next_identity;
        *next_identity += 1;
        self.scenes.borrow_mut().insert(
            handle.value,
            SpatialCollisionSceneState {
                scene,
                cursor_identity,
            },
        );
    }
}

impl RuntimeSpatialBridge {
    pub(crate) fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
            operation_diagnostics: Default::default(),
            collision_source: SpatialCollisionSource::new(),
            sibling_appearance: None,
            sibling_implicit: None,
            content: None,
            admitted_content: AdmittedContentCache::default(),
            next_session: 1,
            next_heightfield_collider: 1,
            prepared_world_origins: BTreeMap::new(),
            next_world_origin_prepared: 1,
            borrowed: Default::default(),
            update_attribution: RuntimeUpdateAttribution::default(),
            last_character_query_stats: CharacterCollisionQueryStats::default(),
            distance_fields: false,
            diagnostics: None,
            request_warnings: Default::default(),
        }
    }

    /// Binds where sessions report deferred changes they could not install
    /// and where requests warn of what they went on past.
    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.request_warnings.bind(sink.clone());
        self.diagnostics = Some(sink);
    }

    /// Build or drop every session's chunk distance fields as the renderer's
    /// distance-field occlusion is selected or deselected; sessions created
    /// later follow. Returns whether any scene changed, so the caller can
    /// republish the presentations.
    pub(crate) fn set_distance_fields(&mut self, enabled: bool) -> bool {
        self.distance_fields = enabled;
        let handles: Vec<u64> = self
            .sessions
            .iter()
            .filter(|(_, session)| session.scene.distance_fields() != enabled)
            .map(|(value, _)| *value)
            .collect();
        let mut changed = false;
        for value in handles {
            let handle = NativeSpatialSessionHandle { value };
            let edited = self.edit_scene(handle, |session| {
                session.change_collision(|scene| {
                    scene.set_distance_fields(enabled);
                    ((), Vec::new())
                })
            });
            changed |= edited.is_ok();
        }
        changed
    }

    pub(crate) fn collision_source(&self) -> SpatialCollisionSource {
        self.collision_source.clone()
    }

    /// Keep a session's coarse meshes while a presentation draws its distant
    /// chunks coarse, or drop them (`VoxelCollisionScene::set_coarse_meshes`).
    /// Nothing happens when they are already so.
    pub(crate) fn keep_coarse_meshes(
        &mut self,
        handle: NativeSpatialSessionHandle,
        keep: bool,
    ) -> Result<(), CsharpEngineServicesError> {
        let scene = &self.session_mut(handle)?.scene;
        if scene.keeps_coarse_meshes() == (keep && scene.has_coarse_meshes()) {
            return Ok(());
        }
        self.edit_scene(handle, |session| {
            Arc::make_mut(&mut session.scene).set_coarse_meshes(keep)
        })
    }

    pub(crate) fn bind_appearance(
        &mut self,
        appearance: &mut crate::appearance::RuntimeAppearanceBridge,
    ) {
        // The sibling bridge is retained by EngineServiceSet. This pointer is
        // refreshed while the NativeEngineApi is assembled and used only for
        // synchronous, copy-on-admission collision replacement.
        self.sibling_appearance =
            Some(appearance as *mut crate::appearance::RuntimeAppearanceBridge);
    }

    pub(crate) fn bind_implicit(
        &mut self,
        implicit: &mut crate::implicit_surfaces::RuntimeImplicitBridge,
    ) {
        // Retained by EngineServiceSet like the appearance sibling; a stamp
        // reads a field through it within one synchronous call.
        self.sibling_implicit =
            Some(implicit as *mut crate::implicit_surfaces::RuntimeImplicitBridge);
    }

    pub(crate) fn reset_update_attribution(&mut self) {
        self.update_attribution = RuntimeUpdateAttribution::default();
    }

    /// Install the deferred residency rebuilds built so far, and the grids
    /// derived off the update, as a call begins; one still building waits
    /// for a later call and holds back those after it. In an update,
    /// installing residency counts as residency time.
    pub(crate) fn settle_deferred_residency(&mut self) {
        let mut perceived = Vec::new();
        for session in self.sessions.values_mut() {
            if !session.derivations.is_empty() {
                session.install_derived_navigation();
            }
            if !session.surface_derivations.is_empty() {
                perceived.extend(session.install_surface_derivations());
            }
        }
        for perceived in perceived {
            self.request_warnings.warn(perceived.code(), || {
                format!("a surface navigation grid went on past a documented rule: {perceived}")
            });
        }
        let handles: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, session)| {
                session
                    .deferred
                    .front()
                    .is_some_and(|rebuild| rebuild.is_built())
                    || session.static_deferred.is_baked()
                    || session.heightfield_colliders.has_batch()
            })
            .map(|(value, _)| NativeSpatialSessionHandle { value: *value })
            .collect();
        for handle in handles {
            let started = std::time::Instant::now();
            let _ = self.edit_scene_deferring(handle, |session| {
                session.install_built();
                session.install_built_collision();
                session.flush_heightfield_colliders();
            });
            let duration_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
            self.update_attribution.voxel_residency_duration_us = self
                .update_attribution
                .voxel_residency_duration_us
                .saturating_add(duration_us);
        }
    }

    /// Install a session's deferred residency rebuilds before a change that
    /// does not pass through [`Self::edit_scene`].
    pub(crate) fn settle_deferred(
        &mut self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let session = self.session_mut(handle)?;
        if !session.deferred.is_empty() || !session.static_deferred.is_empty() {
            self.edit_scene(handle, |_| ())?;
        }
        Ok(())
    }

    /// Install a session's deferred static collision and content batches
    /// before a world-origin rebase: a batch prepared in one frame does not
    /// install in another. Its deferred residency rebuilds keep building
    /// and install in whichever frame they finish in.
    pub(crate) fn settle_static_deferred(
        &mut self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        if !self.session_mut(handle)?.static_deferred.is_empty() {
            self.edit_scene_deferring(handle, SpatialSession::settle_static)?;
        }
        Ok(())
    }

    pub(crate) fn update_attribution(&self) -> RuntimeUpdateAttribution {
        self.update_attribution
    }

    fn record_character_step_attribution(
        &mut self,
        duration_us: u64,
        cast_count: u64,
        query_stats: CharacterCollisionQueryStats,
    ) {
        self.update_attribution.character_step_calls = self
            .update_attribution
            .character_step_calls
            .saturating_add(1);
        self.update_attribution.character_step_duration_us = self
            .update_attribution
            .character_step_duration_us
            .saturating_add(duration_us);
        self.update_attribution.character_step_cast_count = self
            .update_attribution
            .character_step_cast_count
            .saturating_add(cast_count);
        self.update_attribution.character_step_candidate_count = self
            .update_attribution
            .character_step_candidate_count
            .saturating_add(query_stats.candidate_count());
        self.update_attribution.character_step_narrow_phase_count = self
            .update_attribution
            .character_step_narrow_phase_count
            .saturating_add(query_stats.narrow_phase_count());
    }

    pub(crate) fn record_voxel_residency_attribution(&mut self, duration_us: u64) {
        self.update_attribution.voxel_residency_calls = self
            .update_attribution
            .voxel_residency_calls
            .saturating_add(1);
        self.update_attribution.voxel_residency_duration_us = self
            .update_attribution
            .voxel_residency_duration_us
            .saturating_add(duration_us);
    }

    pub(crate) fn bind_content(&mut self, content: &crate::content::RuntimeContentBridge) {
        self.content = Some(content as *const crate::content::RuntimeContentBridge);
    }

    pub(crate) fn publish_scene(
        &self,
        handle: NativeSpatialSessionHandle,
        scene: Arc<VoxelCollisionScene>,
    ) {
        if let Some(session) = self.sessions.get(&handle.value) {
            self.collision_source
                .origins
                .borrow_mut()
                .insert(handle.value, session.world_origin.origin());
        }
        self.collision_source.publish_scene(handle, scene);
    }

    /// Change a session's scene in place, after its deferred residency
    /// rebuilds install (waiting for any still building). Callers mutate it
    /// through `Arc::make_mut`; with the shared copy detached the session
    /// holds the only reference, so nothing is cloned. The scene is
    /// republished after.
    pub(crate) fn edit_scene<R>(
        &mut self,
        handle: NativeSpatialSessionHandle,
        edit: impl FnOnce(&mut SpatialSession) -> R,
    ) -> Result<R, CsharpEngineServicesError> {
        self.edit_scene_deferring(handle, |session| {
            session.settle();
            edit(session)
        })
    }

    /// [`Self::edit_scene`] for a deferred residency change or its install,
    /// which leave the rebuilds still building to build.
    pub(crate) fn edit_scene_deferring<R>(
        &mut self,
        handle: NativeSpatialSessionHandle,
        edit: impl FnOnce(&mut SpatialSession) -> R,
    ) -> Result<R, CsharpEngineServicesError> {
        self.session_mut(handle)?;
        self.collision_source.detach(handle);
        let session = self.session_mut(handle)?;
        let result = edit(session);
        // The coarse meshes a synchronous change dropped are built on a
        // worker, installing in order with the deferred changes.
        if session.scene.has_stale_coarse_meshes() {
            session
                .deferred
                .extend(engine_spatial::DeferredChunkRebuild::coarse(Arc::make_mut(
                    &mut session.scene,
                )));
        }
        let scene = Arc::clone(&session.scene);
        self.publish_scene(handle, scene);
        Ok(result)
    }

    pub(crate) fn session_mut(
        &mut self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<&mut SpatialSession, CsharpEngineServicesError> {
        self.sessions.get_mut(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_SPATIAL_SESSION",
                "C# used an unknown spatial session",
            )
        })
    }

    fn create(
        &mut self,
        config: NativeSpatialSessionConfig,
    ) -> Result<NativeSpatialSessionHandle, CsharpEngineServicesError> {
        let scene = VoxelCollisionScene::from_solid_voxels_with_mesh_options(
            config.collision_voxel_size,
            config.collision_chunk_size,
            std::iter::empty(),
            SurfaceMeshOptions {
                mode: surface_mode(config.voxel_surface_mode),
                distance_fields: self.distance_fields,
                ..SurfaceMeshOptions::default()
            },
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPATIAL_CREATE", error.to_string())
        })?;
        let value = self.next_session;
        self.next_session += 1;
        let scene = Arc::new(scene);
        self.sessions.insert(
            value,
            SpatialSession {
                scene: Arc::clone(&scene),
                world_origin: engine_spatial::WorldOriginState::default(),
                navigation: None,
                navigation_revision: 0,
                collision_navigation: None,
                grids_beside: BTreeMap::new(),
                derivations: BTreeMap::new(),
                refused_derivations: BTreeSet::new(),
                surface_grids: BTreeMap::new(),
                surface_derivations: BTreeMap::new(),
                refused_surface_derivations: BTreeSet::new(),
                content: SpatialContentComposition::default(),
                controller: CharacterControllerService::default(),
                last_character_receipt: None,
                last_character_config: None,
                last_character_mesh_entities: BTreeMap::new(),
                last_character_obstacles: Vec::new(),
                triggers: TriggerVolumeSystem::default(),
                deferred: Default::default(),
                static_deferred: Default::default(),
                heightfield_colliders: Default::default(),
                vegetation_colliders: Default::default(),
                diagnostics: self.diagnostics.clone(),
            },
        );
        self.publish_scene(NativeSpatialSessionHandle { value }, scene);
        Ok(NativeSpatialSessionHandle { value })
    }

    /// Resolve an admitted VoxelAsset into the canonical Spatial scene of a
    /// newly-created session and install it. This is deliberately an
    /// initialization operation rather than a replacement path: once any
    /// scene, history, navigation, trigger, or world-origin state has been
    /// used, callers must choose one of the existing named Spatial/Voxel
    /// operations instead. A refusal changes nothing.
    pub(crate) fn publish_voxel_asset(
        &mut self,
        handle: NativeSpatialSessionHandle,
        asset: &VoxelAsset,
    ) -> Result<VoxelAssetSpatialPublishFacts, CsharpEngineServicesError> {
        let scene_before = {
            let session = self.session_mut(handle)?;
            let scene = session.scene.as_ref();
            if scene.voxel_size() != asset.grid.cell_size {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_ASSET_SPATIAL_COMPATIBILITY",
                    "voxel asset cell size does not match the Spatial session",
                ));
            }
            if scene.chunk_size() != asset.grid.chunk_size {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_ASSET_SPATIAL_COMPATIBILITY",
                    "voxel asset chunk size does not match the Spatial session",
                ));
            }
            if scene.source_revision().raw() != 0
                || scene.solid_voxel_count() != 0
                || scene.resident_chunk_count() != 0
                || scene.projection_static_mesh_asset_count() != 0
                || scene.projection_static_mesh_instance_count() != 0
                || session.navigation.is_some()
                || session.navigation_revision != 0
                || session.last_character_receipt.is_some()
                || session.triggers.definitions().next().is_some()
                || session.triggers.active_overlaps().next().is_some()
                || session.world_origin.origin() != core_space::WorldOrigin::ZERO
                || session.world_origin.revision() != 0
            {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_ASSET_SPATIAL_LIFECYCLE",
                    "voxel asset staging requires a fresh, empty Spatial session",
                ));
            }
            Arc::clone(&session.scene)
        };

        let cells = resolve_voxel_asset(asset);
        let mut candidate = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            asset.grid.cell_size,
            asset.grid.chunk_size,
            cells.into_iter().map(|cell| MaterialVoxel {
                state: 0,
                address: cell.coordinate,
                material_slot: cell.material_slot,
            }),
            scene_before.mesh_options().clone(),
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_VOXEL_ASSET_SPATIAL_BUILD", error.to_string())
        })?;
        candidate.set_noncollidable_materials(scene_before.noncollidable_materials().clone());
        let candidate = Arc::new(candidate);
        let facts = VoxelAssetSpatialPublishFacts {
            revision_before: scene_before.source_revision().raw(),
            revision_after: candidate.source_revision().raw(),
            voxel_size: candidate.voxel_size(),
            chunk_size: candidate.chunk_size(),
            solid_voxel_count: candidate.solid_voxel_count() as u64,
            resident_chunk_count: candidate.resident_chunk_count() as u64,
            projection_version: candidate.projection_version(),
            collision_revision: candidate.projection_revisions().collision().raw(),
            mesh_revision: candidate.projection_revisions().mesh().raw(),
        };
        self.session_mut(handle)?.scene = Arc::clone(&candidate);
        self.publish_scene(handle, candidate);
        Ok(facts)
    }

    fn replace_collision(
        &mut self,
        request: &NativeCollisionReplaceRequest,
    ) -> Result<NativeCollisionReplaceReceipt, CsharpEngineServicesError> {
        self.mutate_collision(request, None)
    }

    fn apply_collision_residency(
        &mut self,
        request: &NativeCollisionResidencyRequest,
    ) -> Result<NativeCollisionReplaceReceipt, CsharpEngineServicesError> {
        let removed_assets = unsafe {
            borrowed_slice(
                request.removed_assets,
                request.removed_assets_len,
                "removed collision assets",
            )
        }?;
        let removed_instances = unsafe {
            borrowed_slice(
                request.removed_instances,
                request.removed_instances_len,
                "removed collision instances",
            )
        }?;
        let replace = NativeCollisionReplaceRequest {
            session: request.session,
            assets: request.assets,
            assets_len: request.assets_len,
            vertices: request.vertices,
            vertices_len: request.vertices_len,
            triangles: request.triangles,
            triangles_len: request.triangles_len,
            instances: request.instances,
            instances_len: request.instances_len,
        };
        if request.deferred {
            return self.defer_collision_residency(&replace, removed_assets, removed_instances);
        }
        self.mutate_collision(&replace, Some((removed_assets, removed_instances)))
    }

    /// A collision request's assets' geometry, copied, and its instances.
    fn copy_collision_request(
        &mut self,
        request: &NativeCollisionReplaceRequest,
    ) -> Result<
        (
            Vec<static_deferred::CopiedAsset>,
            Vec<StaticMeshColliderInstance>,
        ),
        CsharpEngineServicesError,
    > {
        let assets =
            unsafe { borrowed_slice(request.assets, request.assets_len, "collision assets") }?;
        let vertices = unsafe {
            borrowed_slice(request.vertices, request.vertices_len, "collision vertices")
        }?;
        let triangles = unsafe {
            borrowed_slice(
                request.triangles,
                request.triangles_len,
                "collision triangles",
            )
        }?;
        let instances = unsafe {
            borrowed_slice(
                request.instances,
                request.instances_len,
                "collision instances",
            )
        }?;
        let mut geometry = Vec::with_capacity(assets.len());
        for asset in assets {
            let (positions, triangles) = if asset.mesh_resource.value == 0 {
                let positions = range_slice(
                    vertices,
                    asset.first_vertex,
                    asset.vertex_count,
                    "asset vertices",
                )?
                .iter()
                .map(|value| [f64::from(value.x), f64::from(value.y), f64::from(value.z)])
                .collect::<Vec<_>>();
                let triangles = range_slice(
                    triangles,
                    asset.first_triangle,
                    asset.triangle_count,
                    "asset triangles",
                )?
                .iter()
                .map(|value| [value.a, value.b, value.c])
                .collect::<Vec<_>>();
                (positions, triangles)
            } else {
                self.copy_inline_mesh_collision(asset.mesh_resource)?
            };
            geometry.push((asset.id, positions, triangles));
        }
        let instances = instances
            .iter()
            .map(|instance| StaticMeshColliderInstance {
                id: StaticMeshInstanceId(instance.id),
                asset: StaticMeshAssetId(instance.asset),
                transform: static_mesh_transform(instance.transform),
            })
            .collect();
        Ok((geometry, instances))
    }

    /// Queue a deferred residency batch (`NativeCollisionResidencyRequest::deferred`).
    fn defer_collision_residency(
        &mut self,
        request: &NativeCollisionReplaceRequest,
        removed_assets: &[u64],
        removed_instances: &[u64],
    ) -> Result<NativeCollisionReplaceReceipt, CsharpEngineServicesError> {
        let (assets, instances) = self.copy_collision_request(request)?;
        let session = self.session_mut(request.session)?;
        // Composed spatial content leaving the composition changes
        // navigation with the collision: that change is not deferred.
        let base_asset = session
            .content
            .base
            .as_ref()
            .map(|(_, admitted)| admitted.asset_id.0);
        let placing: BTreeSet<u64> = session.static_deferred.placing().collect();
        let composed = removed_instances
            .iter()
            .copied()
            .chain(instances.iter().map(|instance| instance.id.0))
            .any(|id| {
                session.content.placed.contains_key(&id)
                    || placing.contains(&id)
                    || base_asset == Some(id)
            });
        if composed {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_COLLISION_DEFERRED_CONTENT",
                "a deferred collision batch cannot remove or replace composed spatial content's instances",
            ));
        }
        let batch = session
            .static_deferred
            .push(static_deferred::DeferredBatch::Collision(
                static_deferred::StaticBatch {
                    assets,
                    instances,
                    removed_assets: removed_assets
                        .iter()
                        .copied()
                        .map(StaticMeshAssetId)
                        .collect(),
                    removed_instances: removed_instances
                        .iter()
                        .copied()
                        .map(StaticMeshInstanceId)
                        .collect(),
                },
            ));
        session.start_deferred();
        let live = session.scene.static_mesh_projection();
        Ok(NativeCollisionReplaceReceipt {
            revision_before: live.revision(),
            revision_after: live.revision(),
            asset_count: live.asset_count() as u64,
            instance_count: live.instance_count() as u64,
            projection_hash: live.projection_hash(),
            deferred_batch: batch,
        })
    }

    fn read_collision_residency(
        &mut self,
        request: NativeCollisionResidencyReadRequest,
    ) -> Result<NativeCollisionResidencyReadout, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        Ok(session
            .static_deferred
            .readout(session.scene.static_mesh_collision_revision()))
    }

    fn mutate_collision(
        &mut self,
        request: &NativeCollisionReplaceRequest,
        removed: Option<(&[u64], &[u64])>,
    ) -> Result<NativeCollisionReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let (geometry, instances) = self.copy_collision_request(request)?;
        let mut admitted = Vec::with_capacity(geometry.len());
        for (id, positions, triangles) in geometry {
            admitted.push(
                StaticMeshColliderAsset::new(StaticMeshAssetId(id), positions, triangles).map_err(
                    |error| {
                        CsharpEngineServicesError::new(
                            "CSHARP_COLLISION_ASSET",
                            format!("{error:?}"),
                        )
                    },
                )?,
            );
        }
        let source = self.collision_source.clone();
        let session = self.session_mut(request.session)?;
        // An artifact, placed or the base, whose instance the product
        // removes or replaces here leaves the composition, with its
        // navigation cells and, once nothing else uses it, its asset. The
        // base artifact's instance id is its asset id.
        let base_asset = session
            .content
            .base
            .as_ref()
            .map(|(_, admitted)| admitted.asset_id);
        let mut leaving = BTreeSet::new();
        let mut base_leaves = false;
        if let Some((_, removed_instances)) = removed {
            if base_asset.is_some() || !session.content.placed.is_empty() {
                for id in removed_instances
                    .iter()
                    .copied()
                    .chain(instances.iter().map(|instance| instance.id.0))
                {
                    if session.content.placed.contains_key(&id) {
                        leaving.insert(id);
                    }
                    base_leaves |= base_asset.is_some_and(|asset| asset.0 == id);
                }
            }
        }
        let mut released_assets = BTreeSet::new();
        let recomposing = !leaving.is_empty() || base_leaves;
        if recomposing {
            if session.content_grid().is_none() {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION",
                    "composed spatial content has no navigation",
                ));
            }
            // Whatever else uses a leaving asset after the delta, an
            // artifact's instance or the product's own, keeps it.
            let replaced: BTreeSet<StaticMeshInstanceId> = removed
                .into_iter()
                .flat_map(|(_, removed_instances)| removed_instances.iter().copied())
                .map(StaticMeshInstanceId)
                .chain(instances.iter().map(|instance| instance.id))
                .collect();
            released_assets.extend(
                leaving
                    .iter()
                    .filter_map(|id| session.content.placed[id].asset())
                    .chain(base_asset.filter(|_| base_leaves))
                    .filter(|asset| {
                        !asset_used_after(
                            session.scene.static_mesh_projection(),
                            *asset,
                            &replaced,
                            &instances,
                        )
                    }),
            );
        }
        let receipt = source
            .change_scene(request.session, &mut session.scene, |scene| {
                if let Some((removed_assets, removed_instances)) = removed {
                    scene.apply_static_mesh_residency(
                        admitted,
                        instances,
                        removed_assets
                            .iter()
                            .copied()
                            .map(StaticMeshAssetId)
                            .chain(released_assets),
                        removed_instances.iter().copied().map(StaticMeshInstanceId),
                    )
                } else {
                    scene.replace_static_mesh_colliders(admitted, instances)
                }
            })
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_COLLISION_REPLACE", format!("{error:?}"))
            })?;
        if removed.is_none() {
            session.content = SpatialContentComposition::default();
        } else if recomposing {
            let mut touched = Vec::new();
            for id in &leaving {
                if let Some(placed) = session.content.placed.remove(id) {
                    session
                        .content
                        .cells
                        .remove(Some(*id), placed.cells(), &mut touched);
                }
            }
            if base_leaves {
                if let Some((_, base)) = session.content.base.take() {
                    session.content.cells.remove(
                        None,
                        layer_cells(&base.navigation, [0; 3], 0, [0.0; 3]),
                        &mut touched,
                    );
                }
            }
            session.recompose_content_grid(touched);
        }
        Ok(NativeCollisionReplaceReceipt {
            revision_before: receipt.revision_before,
            revision_after: receipt.revision_after,
            asset_count: receipt.asset_count as u64,
            instance_count: receipt.instance_count as u64,
            projection_hash: receipt.projection_hash,
            deferred_batch: 0,
        })
    }

    fn copy_inline_mesh_collision(
        &mut self,
        resource: NativeMeshResourceReference,
    ) -> Result<crate::render_resources::CollisionMeshGeometry, CsharpEngineServicesError> {
        let appearance = self.sibling_appearance.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_COLLISION_MESH_UNBOUND",
                "collision mesh references require the current Graphics owner",
            )
        })?;
        // SAFETY: bind_appearance points at the sibling owner retained by
        // EngineServiceSet. The Geometry helper copies the staged inline
        // payload before this Spatial call returns.
        crate::render_resources::copy_inline_mesh_geometry(
            unsafe { &*appearance },
            NativeMeshResourceHandle {
                value: resource.value,
            },
        )
    }

    fn replace_content_artifact(
        &mut self,
        request: &NativeSpatialContentArtifactReplaceRequest,
    ) -> Result<NativeSpatialContentArtifactReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let content_owner = self.content.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_SPATIAL_CONTENT_OWNER",
                "Spatial has no Engine Content owner",
            )
        })?;
        // SAFETY: EngineServiceSet binds this pointer to its boxed Content
        // owner. Generated service calls are serialized and the immutable
        // retained entry is cloned before Spatial mutates its own state.
        let content = unsafe { &*content_owner }
            .retained_content(request.content)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPATIAL_CONTENT_REFERENCE",
                    "unknown or stale content reference",
                )
            })?;
        let admitted = admit_content(&self.admitted_content, &content, self.diagnostics.as_ref())?;
        let navigation_grid = navigation_grid(NativePlanarNavConfig {
            grid_id: request.navigation_grid_id,
            cell_size: admitted.navigation.cell_size,
            chunk_size: request.navigation_chunk_size,
            max_step_cells: request.navigation_max_step_cells,
        })?;
        let max_step_cells = u8::try_from(request.navigation_max_step_cells).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "maximum navigation step exceeded u8",
            )
        })?;
        let mut composition = SpatialContentComposition {
            active: true,
            ..SpatialContentComposition::default()
        };
        composition.cells.add(
            None,
            layer_cells(&admitted.navigation, [0; 3], 0, [0.0; 3]),
            navigation_grid,
            &mut Vec::new(),
        );

        let (assets, instances) = match &admitted.collision {
            None => (Vec::new(), Vec::new()),
            Some(asset) => {
                let instance = StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(asset.id.0),
                    asset: asset.id,
                    transform: StaticMeshTransform::IDENTITY,
                };
                (vec![asset.clone()], vec![instance])
            }
        };
        let (collision_vertex_count, collision_triangle_count) =
            admitted.collision.as_ref().map_or((0, 0), |asset| {
                (asset.positions.len() as u64, asset.triangles.len() as u64)
            });

        let source = self.collision_source.clone();
        let session = self.session_mut(request.session)?;
        let collision = source
            .change_scene(request.session, &mut session.scene, |scene| {
                scene.replace_static_mesh_colliders(assets, instances)
            })
            .map_err(|error| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPATIAL_CONTENT_COLLISION",
                    format!("{error:?}"),
                )
            })?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = composition.cells.navigation(
            navigation_grid,
            max_step_cells,
            [0.0; 3],
            navigation_revision,
            admitted.navigation.level_quantum,
        );
        let identity = SpatialContentIdentity {
            content_reference: request.content,
            collision_revision: collision.revision_after,
            navigation_revision,
            collision_vertex_count,
            collision_triangle_count,
            navigation_cell_count: navigation.projection.walkable_len() as u64,
            collision_projection_hash: collision.projection_hash,
            navigation_projection_hash: navigation.projection_hash,
        };
        composition.base = Some((identity, admitted));
        session.bring_content_forward(request.navigation_grid_id);
        session.navigation_revision = navigation_revision;
        session.navigation = Some(navigation);
        session.content = composition;
        Ok(NativeSpatialContentArtifactReplaceReceipt {
            content_reference_value: identity.content_reference.value,
            collision_revision_before: collision.revision_before,
            collision_revision_after: identity.collision_revision,
            navigation_revision: identity.navigation_revision,
            collision_vertex_count: identity.collision_vertex_count,
            collision_triangle_count: identity.collision_triangle_count,
            navigation_cell_count: identity.navigation_cell_count,
            collision_projection_hash: identity.collision_projection_hash,
            navigation_projection_hash: identity.navigation_projection_hash,
        })
    }

    /// Admits and removes placed artifacts; see
    /// `NativeSpatialContentArtifactResidencyRequest`. A refusal changes nothing.
    fn apply_content_artifact_residency(
        &mut self,
        request: &NativeSpatialContentArtifactResidencyRequest,
    ) -> Result<NativeSpatialContentArtifactResidencyReceipt, CsharpEngineServicesError> {
        let (arrivals, removed) = self.read_content_residency(request)?;
        let config = ContentNavigationConfig {
            grid_id: request.navigation_grid_id,
            chunk_size: request.navigation_chunk_size,
            max_step_cells: u8::try_from(request.navigation_max_step_cells).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_CONFIG",
                    "maximum navigation step exceeded u8",
                )
            })?,
        };
        if request.deferred {
            let cache = Arc::clone(&self.admitted_content);
            let diagnostics = self.diagnostics.clone();
            let session = self.session_mut(request.session)?;
            let batch = session
                .static_deferred
                .push(static_deferred::DeferredBatch::Content(ContentBatch {
                    arrivals,
                    removed,
                    config,
                    cache,
                    diagnostics,
                }));
            session.start_deferred();
            let revision = session.scene.static_mesh_projection().revision();
            return Ok(session.content_residency_receipt(revision, batch));
        }
        self.settle_deferred(request.session)?;
        let arriving = arrivals
            .into_iter()
            .map(|arrival| arrival.admit(&self.admitted_content, self.diagnostics.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        let source = self.collision_source.clone();
        let session = self.session_mut(request.session)?;
        let composing = session.content.active;
        let grid_origin = session.content_grid_origin();
        let ContentResidencyPlan {
            grid,
            arriving,
            leaving,
            collision,
            ..
        } = plan_content_residency(
            &session.content,
            grid_origin,
            arriving,
            &removed,
            config,
            session.scene.static_mesh_projection(),
        )?;
        let baked = collision
            .bake(&AtomicUsize::new(0))
            .map_err(content_collision_error)?;
        let receipt = source
            .change_scene(request.session, &mut session.scene, |scene| {
                scene.install_static_mesh_residency(collision, baked)
            })
            .map_err(content_collision_error)?;
        session.bring_content_forward(config.grid_id);
        let touched = session
            .content
            .place(&leaving, arriving, grid, &AtomicUsize::new(0));
        let navigation_revision = session.navigation_revision + 1;
        session.content.install_navigation(
            &mut session.navigation,
            composing,
            grid,
            config.max_step_cells,
            grid_origin,
            navigation_revision,
            touched,
        );
        session.navigation_revision = navigation_revision;
        Ok(session.content_residency_receipt(receipt.revision_before, 0))
    }

    /// A residency request's placements, their artifacts read but not yet
    /// admitted, and its removals.
    fn read_content_residency(
        &self,
        request: &NativeSpatialContentArtifactResidencyRequest,
    ) -> Result<(Vec<ContentArrival>, Vec<u64>), CsharpEngineServicesError> {
        let admitted = unsafe {
            borrowed_slice(
                request.admitted,
                request.admitted_len,
                "admitted spatial content artifacts",
            )
        }?;
        let removed = unsafe {
            borrowed_slice(
                request.removed,
                request.removed_len,
                "removed spatial content artifacts",
            )
        }?;
        let content_owner = self.content.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_SPATIAL_CONTENT_OWNER",
                "Spatial has no Engine Content owner",
            )
        })?;
        let mut arrivals = Vec::with_capacity(admitted.len());
        for placement in admitted {
            let translation = native_vec3_value(placement.translation);
            if !finite_vec3(translation) {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPATIAL_CONTENT_TRANSFORM",
                    "continuous spatial content translation must be finite",
                ));
            }
            // SAFETY: EngineServiceSet binds this pointer to its boxed Content
            // owner; the retained entry is cloned before Spatial changes.
            let content = unsafe { &*content_owner }
                .retained_content(placement.content)
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_SPATIAL_CONTENT_REFERENCE",
                        "unknown or stale content reference",
                    )
                })?;
            arrivals.push(ContentArrival {
                id: placement.id,
                content,
                offset: [
                    placement.column_offset,
                    placement.level_offset,
                    placement.row_offset,
                ],
                turns: (placement.quarter_turns % 4) as u8,
                translation: [
                    f64::from(translation.x),
                    f64::from(translation.y),
                    f64::from(translation.z),
                ],
            });
        }
        Ok((arrivals, removed.to_vec()))
    }

    fn read_content_artifact(
        &mut self,
        request: NativeSpatialContentArtifactReadRequest,
    ) -> Result<NativeSpatialContentArtifactReadout, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let Some((identity, _)) = &session.content.base else {
            return Ok(NativeSpatialContentArtifactReadout::default());
        };
        Ok(NativeSpatialContentArtifactReadout {
            present: true,
            content_reference_value: identity.content_reference.value,
            collision_revision: session.scene.static_mesh_collision_revision(),
            navigation_revision: session.navigation_revision,
            collision_vertex_count: identity.collision_vertex_count,
            collision_triangle_count: identity.collision_triangle_count,
            navigation_cell_count: identity.navigation_cell_count,
            collision_projection_hash: identity.collision_projection_hash,
            navigation_projection_hash: identity.navigation_projection_hash,
        })
    }

    fn replace_navigation(
        &mut self,
        request: &NativeNavigationReplaceRequest,
    ) -> Result<NativeNavigationReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        self.session_mut(request.session)?
            .refuse_surface_grid(request.config.grid_id)?;
        let cells =
            unsafe { borrowed_slice(request.cells, request.cells_len, "navigation cells") }?;
        let dimensions = ChunkDims::cubic(request.config.chunk_size).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "navigation chunk size was zero",
            )
        })?;
        let grid_id = u32::try_from(request.config.grid_id).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "navigation grid id exceeded u32",
            )
        })?;
        let grid = VoxelGridSpec::new(GridId::new(grid_id), request.config.cell_size, dimensions)
            .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "navigation cell size was invalid",
            )
        })?;
        let projection = NavProjection::from_walkable_cells(
            grid,
            cells
                .iter()
                .map(|cell| VoxelCoord::new(cell.x, cell.y, cell.z)),
        );
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: u8::try_from(request.config.max_step_cells).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_CONFIG",
                    "maximum navigation step exceeded u8",
                )
            })?,
            diagonal: false,
        };
        let traversal = NavTraversalOverlay::empty();
        let session = self.session_mut(request.session)?;
        session.navigation_revision += 1;
        let navigation_revision = session.navigation_revision;
        let receipt = NativeNavigationReplaceReceipt {
            walkable_cell_count: projection.walkable_len() as u64,
            projection_hash: projection.projection_hash(),
            navigation_revision,
        };
        session.grids_beside.clear();
        session.derivations.clear();
        session.navigation = Some(NavigationState {
            source: NavigationSource::HostWalkableCells,
            projection,
            projection_hash: receipt.projection_hash,
            policy,
            edge_admission: None,
            components: None,
            agent_height_voxels: 0,
            require_solid_floor: false,
            traversal,
            volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
            vertical_mapping: None,
            revision: navigation_revision,
            grid_origin: [0.0; 3],
            edge_kinds: None,
        });
        session.content = SpatialContentComposition::default();
        Ok(receipt)
    }

    fn replace_voxel_navigation(
        &mut self,
        request: &NativeNavigationVoxelReplaceRequest,
    ) -> Result<NativeNavigationReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        self.session_mut(request.session)?
            .refuse_surface_grid(request.config.grid_id)?;
        let solids = unsafe {
            borrowed_slice(
                request.solid_cells,
                request.solid_cells_len,
                "navigation solid cells",
            )
        }?;
        navigation_grid(request.config)?;
        let max_step_cells = u8::try_from(request.config.max_step_cells).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "maximum navigation step exceeded u8",
            )
        })?;
        let scene = VoxelCollisionScene::from_solid_voxels(
            request.config.cell_size,
            request.config.chunk_size,
            solids.iter().map(|cell| [cell.x, cell.y, cell.z]),
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_NAVIGATION_VOXELS", error.to_string())
        })?;
        let projection = build_nav_projection(
            scene.voxel_world(),
            NavProjectionConfig {
                agent_height_voxels: request.agent_height_voxels,
                require_solid_floor: request.require_solid_floor,
            },
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_NAVIGATION_CONFIG", error.label())
        })?;
        let traversal = NavTraversalOverlay::empty();
        let session = self.session_mut(request.session)?;
        session.navigation_revision += 1;
        let navigation_revision = session.navigation_revision;
        let receipt = NativeNavigationReplaceReceipt {
            walkable_cell_count: projection.walkable_len() as u64,
            projection_hash: projection.projection_hash(),
            navigation_revision,
        };
        session.grids_beside.clear();
        session.derivations.clear();
        session.navigation = Some(NavigationState {
            source: NavigationSource::VoxelDerived(scene),
            projection,
            projection_hash: receipt.projection_hash,
            policy: PlanarNavNeighborPolicy {
                max_step_cells,
                diagonal: false,
            },
            edge_admission: None,
            components: None,
            agent_height_voxels: request.agent_height_voxels,
            require_solid_floor: request.require_solid_floor,
            traversal,
            volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
            vertical_mapping: None,
            revision: navigation_revision,
            grid_origin: [0.0; 3],
            edge_kinds: None,
        });
        session.content = SpatialContentComposition::default();
        Ok(receipt)
    }

    fn replace_collision_navigation(
        &mut self,
        request: &NativeCollisionNavigationReplaceRequest,
    ) -> Result<NativeCollisionNavigationReplaceReceipt, CsharpEngineServicesError> {
        // Checking the request reads no session state; only a synchronous
        // derivation installs the deferred batches first (below).
        self.session_mut(request.session)?
            .refuse_surface_grid(request.config.grid_id)?;
        let (world_min, world_max) = (
            native_vec3_value(request.world_min),
            native_vec3_value(request.world_max),
        );
        if !finite_vec3(world_min) || !finite_vec3(world_max) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_COLLISION_NAVIGATION_REGION",
                "collision navigation region must be finite",
            ));
        }
        // The region lies between the two corners in either order.
        let (world_min, world_max) = (
            Vec3::new(
                world_min.x.min(world_max.x),
                world_min.y.min(world_max.y),
                world_min.z.min(world_max.z),
            ),
            Vec3::new(
                world_min.x.max(world_max.x),
                world_min.y.max(world_max.y),
                world_min.z.max(world_max.z),
            ),
        );
        let (navigation_policy, snap) = CollisionNavigationPolicy::from_native(&request.config)?;
        let grid = navigation_policy.grid()?;
        let policy = navigation_policy.neighbor_policy();
        let step_height = f64::from(navigation_policy.character.surface.maximum_step_height);
        let max_cells = request.config.maximum_cells;
        let min_cell = grid.world_to_voxel(core_space::WorldPos::new(
            f64::from(world_min.x),
            0.0,
            f64::from(world_min.z),
        ));
        let max_cell = grid.world_to_voxel(core_space::WorldPos::new(
            f64::from(world_max.x) - COLLISION_NAVIGATION_EPSILON,
            0.0,
            f64::from(world_max.z) - COLLISION_NAVIGATION_EPSILON,
        ));
        // Conversion saturates outside the integer lattice. Leave one cell of
        // headroom for footprint corners and neighbour arithmetic.
        if min_cell.x <= i64::MIN + 1
            || min_cell.z <= i64::MIN + 1
            || max_cell.x >= i64::MAX - 1
            || max_cell.z >= i64::MAX - 1
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_COLLISION_NAVIGATION_BUDGET",
                "collision navigation bounds exceed the representable grid",
            ));
        }
        let columns = max_cell
            .x
            .checked_sub(min_cell.x)
            .and_then(|value| value.checked_add(1))
            .and_then(|value| u64::try_from(value).ok())
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_COLLISION_NAVIGATION_BUDGET",
                    "collision navigation region cannot be represented by the requested grid",
                )
            })?;
        let rows = max_cell
            .z
            .checked_sub(min_cell.z)
            .and_then(|value| value.checked_add(1))
            .and_then(|value| u64::try_from(value).ok())
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_COLLISION_NAVIGATION_BUDGET",
                    "collision navigation region cannot be represented by the requested grid",
                )
            })?;
        if columns == 0 || rows == 0 || columns.saturating_mul(rows) > u64::from(max_cells) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_COLLISION_NAVIGATION_BUDGET",
                "collision navigation region exceeds its maximum cell budget",
            ));
        }
        let bounds = ColumnBounds {
            min_x: min_cell.x,
            max_x: max_cell.x,
            min_z: min_cell.z,
            max_z: max_cell.z,
        };
        let world_y = [f64::from(world_min.y), f64::from(world_max.y)];
        let grid_id = request.config.grid_id;
        let finish = GridFinish {
            grid,
            policy,
            step_height,
            cell_size: request.config.cell_size,
            snap,
        };
        if request.deferred {
            return self.derive_collision_navigation_deferred(
                request.session,
                world_y,
                navigation_policy,
                bounds,
                finish,
            );
        }
        self.settle_deferred(request.session)?;
        let session = self.session_mut(request.session)?;
        session.derivations.remove(&grid_id);
        let started = std::time::Instant::now();
        let previous = match session.grids_beside.get(&grid_id) {
            Some(beside) => beside.cache.as_ref(),
            None => session.collision_navigation.as_ref(),
        };
        let delta = derive_collision_navigation(
            &session.scene,
            grid,
            world_y,
            navigation_policy,
            bounds,
            previous,
            Lane::Call,
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_COLLISION_NAVIGATION_PROJECTION", error.code())
        })?
        .expect("a derivation in the call is never cancelled");
        session.bring_forward(grid_id);
        // The installed navigation is updated in place when it is the one the
        // cache describes; nothing below can fail.
        let previous = session.collision_navigation.take();
        let installed = previous
            .as_ref()
            .and_then(CollisionNavigationCache::installed_revision)
            .filter(|&revision| {
                session
                    .navigation
                    .as_ref()
                    .is_some_and(|navigation| navigation.revision == revision)
            })
            .and_then(|_| session.navigation.take())
            .and_then(|navigation| {
                let vertical = navigation.vertical_mapping?;
                Some(CollisionNavigationGraph {
                    projection: navigation.projection,
                    supports: vertical.support_heights,
                    centers: vertical.cell_centers,
                    edge_admission: navigation.edge_admission?,
                    jumps: navigation
                        .edge_kinds
                        .map(|kinds| kinds.jumps)
                        .unwrap_or_default(),
                })
            });
        let derived = finish.build(delta, previous, installed, started);
        let (receipt, _) = session.install_collision_grid(grid_id, derived);
        Ok(receipt)
    }

    /// Start deriving a collision-derived grid on a worker from the scene as
    /// it is now; it installs at the start of a later call
    /// ([`SpatialSession::install_derived_navigation`]).
    fn derive_collision_navigation_deferred(
        &mut self,
        handle: NativeSpatialSessionHandle,
        world_y: [f64; 2],
        policy: CollisionNavigationPolicy,
        bounds: ColumnBounds,
        finish: GridFinish,
    ) -> Result<NativeCollisionNavigationReplaceReceipt, CsharpEngineServicesError> {
        let session = self.session_mut(handle)?;
        let grid_id = policy.grid_id;
        // A derivation of the grid already running is cancelled.
        session.derivations.remove(&grid_id);
        session.refused_derivations.remove(&grid_id);
        let scene = Arc::clone(&session.scene);
        let changes = ChangesSince::new(SceneRevisions::of(&scene));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker = {
            let cancel = Arc::clone(&cancel);
            std::thread::Builder::new()
                .name("rusty-collision-navigation".to_owned())
                .spawn(move || -> DerivationOutcome {
                    crate::worker_priority::below_normal();
                    let started = std::time::Instant::now();
                    let delta = derive_collision_navigation(
                        &scene,
                        finish.grid,
                        world_y,
                        policy,
                        bounds,
                        None,
                        Lane::Worker(&cancel),
                    )
                    .map_err(|error| error.code().to_owned())?;
                    // Collision edits stop copying the scene once it is let go.
                    drop(scene);
                    Ok(delta.map(|delta| finish.build(delta, None, None, started)))
                })
                .map_err(|error| {
                    CsharpEngineServicesError::new(
                        "CSHARP_COLLISION_NAVIGATION_WORKER",
                        format!("no worker thread to derive the navigation: {error}"),
                    )
                })?
        };
        session.derivations.insert(
            grid_id,
            PendingDerivation {
                _cancel: CancelOnDrop(cancel),
                worker,
                changes,
            },
        );
        Ok(NativeCollisionNavigationReplaceReceipt {
            pending: true,
            ..Default::default()
        })
    }

    /// A collision-derived grid's deferred derivation and installed receipt.
    fn read_collision_navigation(
        &mut self,
        request: NativeCollisionNavigationReadRequest,
    ) -> Result<NativeCollisionNavigationReadout, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let installed = match session.navigation.as_ref() {
            Some(latest) if latest.grid_id() == request.grid_id => Some(latest),
            _ => session
                .grids_beside
                .get(&request.grid_id)
                .map(|grid| &grid.navigation),
        };
        let installed = match installed.map(|navigation| &navigation.source) {
            Some(NavigationSource::CollisionDerived(receipt)) => *receipt,
            _ => NativeCollisionNavigationReplaceReceipt::default(),
        };
        Ok(NativeCollisionNavigationReadout {
            pending: session.derivations.contains_key(&request.grid_id),
            refused: session.refused_derivations.contains(&request.grid_id),
            installed,
        })
    }

    fn replace_navigation_traversal(
        &mut self,
        request: &NativeNavigationTraversalReplaceRequest,
    ) -> Result<NativeNavigationTraversalReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let cells = unsafe {
            borrowed_slice(
                request.cells,
                request.cells_len,
                "navigation traversal cells",
            )
        }?;
        let traversal =
            NavTraversalOverlay::from_cells(cells.iter().map(|cell| NavTraversalCell {
                coord: nav_cell(cell.cell),
                allowed: cell.allowed,
                cost: cell.traversal_cost,
            }))
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_NAVIGATION_TRAVERSAL", error.label())
            })?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session.grid_mut(request.grid_id).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_TRAVERSAL",
                "navigation projection is unavailable",
            )
        })?;
        navigation.traversal = traversal;
        navigation.revision = navigation_revision;
        let receipt = NativeNavigationTraversalReplaceReceipt {
            traversal_cell_count: navigation.traversal.len() as u64,
            navigation_revision,
        };
        session.navigation_revision = navigation_revision;
        Ok(receipt)
    }

    fn clear_navigation_traversal(
        &mut self,
        request: NativeNavigationTraversalClearRequest,
    ) -> Result<NativeNavigationTraversalReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session.grid_mut(request.grid_id).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_TRAVERSAL",
                "navigation projection is unavailable",
            )
        })?;
        navigation.traversal = NavTraversalOverlay::empty();
        navigation.revision = navigation_revision;
        let receipt = NativeNavigationTraversalReplaceReceipt {
            traversal_cell_count: 0,
            navigation_revision,
        };
        session.navigation_revision = navigation_revision;
        Ok(receipt)
    }

    fn replace_volumetric_navigation_traversal(
        &mut self,
        request: &NativeNavigationVolumetricTraversalReplaceRequest,
    ) -> Result<NativeNavigationVolumetricTraversalReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let cells = unsafe {
            borrowed_slice(
                request.cells,
                request.cells_len,
                "volumetric navigation traversal cells",
            )
        }?;
        let traversal = VolumetricNavTraversalOverlay::from_cells(cells.iter().map(|cell| {
            VolumetricNavTraversalCell {
                coord: nav_cell(cell.cell),
                allowed: cell.allowed,
                cost: cell.traversal_cost,
            }
        }));
        let session = self.planar_session(request.session, request.grid_id)?;
        let source_hash = session
            .grid(request.grid_id)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_VOLUMETRIC_TRAVERSAL",
                    "navigation projection is unavailable",
                )
            })?
            .volumetric_source_hash()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_VOLUMETRIC_TRAVERSAL",
                    "voxel-derived navigation is unavailable",
                )
            })?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session
            .grid_mut(request.grid_id)
            .expect("navigation checked above");
        navigation.volumetric_traversal = traversal;
        navigation.revision = navigation_revision;
        let receipt = NativeNavigationVolumetricTraversalReplaceReceipt {
            traversal_cell_count: navigation.volumetric_traversal.len() as u64,
            volumetric_source_hash: source_hash,
            navigation_revision,
        };
        session.navigation_revision = navigation_revision;
        Ok(receipt)
    }

    fn clear_volumetric_navigation_traversal(
        &mut self,
        request: NativeNavigationVolumetricTraversalClearRequest,
    ) -> Result<NativeNavigationVolumetricTraversalReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let source_hash = session
            .grid(request.grid_id)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_VOLUMETRIC_TRAVERSAL",
                    "navigation projection is unavailable",
                )
            })?
            .volumetric_source_hash()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_VOLUMETRIC_TRAVERSAL",
                    "voxel-derived navigation is unavailable",
                )
            })?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session
            .grid_mut(request.grid_id)
            .expect("navigation checked above");
        navigation.volumetric_traversal = VolumetricNavTraversalOverlay::empty();
        navigation.revision = navigation_revision;
        let receipt = NativeNavigationVolumetricTraversalReplaceReceipt {
            traversal_cell_count: 0,
            volumetric_source_hash: source_hash,
            navigation_revision,
        };
        session.navigation_revision = navigation_revision;
        Ok(receipt)
    }

    fn read_navigation_grids(
        &mut self,
        request: NativeNavigationGridsRequest,
    ) -> Result<NativeNavigationGridsResult, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let beside = session.grids_beside.values();
        let mut grids: Vec<_> = beside
            .map(|grid| session.grid_info(&grid.navigation, false))
            .chain(
                session
                    .navigation
                    .iter()
                    .map(|latest| session.grid_info(latest, true)),
            )
            .chain(session.surface_grid_infos())
            .collect();
        grids.sort_unstable_by_key(|grid| grid.grid_id);
        let grids = grids.into_boxed_slice();
        let result = NativeNavigationGridsResult {
            grids: grids.as_ptr(),
            grids_len: grids.len(),
        };
        self.borrowed.hold(grids);
        Ok(result)
    }

    fn read_navigation_projection(
        &mut self,
        request: NativeNavigationProjectionReadRequest,
    ) -> Result<NativeNavigationProjectionReadout, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid(request.grid_id) else {
            return Ok(NativeNavigationProjectionReadout {
                navigation_revision: session.navigation_revision,
                ..Default::default()
            });
        };
        Ok(NativeNavigationProjectionReadout {
            present: true,
            kind: navigation.kind(),
            walkable_cell_count: navigation.projection.walkable_len() as u64,
            projection_hash: navigation.projection_hash(),
            navigation_revision: navigation.revision,
            agent_height_voxels: navigation.agent_height_voxels,
            require_solid_floor: navigation.require_solid_floor,
            max_step_cells: u32::from(navigation.policy.max_step_cells),
            traversal_cell_count: navigation.traversal.len() as u64,
        })
    }

    fn request_navigation_path(
        &mut self,
        request: NativeNavigationPathRequest,
    ) -> Result<NativeNavigationPathResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid_mut(request.grid_id) else {
            return Ok(NativeNavigationPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let query = NavPathQuery {
            start: nav_cell(request.start),
            goal: nav_cell(request.goal),
            max_visited: request.max_visited as usize,
        };
        let result = navigation.edge_admission.as_ref().map_or_else(
            || find_path_with_policy(&navigation.projection, query, navigation.policy),
            |edges| {
                find_path_with_edge_admission(
                    &navigation.projection,
                    edges,
                    navigation.components.as_ref(),
                    query,
                    navigation.policy,
                )
            },
        );
        let (outcome, visited, path, path_hash) = match result {
            Ok(result) => (
                match result.outcome {
                    NavPathOutcome::Reached => NativeNavigationPathOutcome::Reached,
                    NavPathOutcome::NoPath => NativeNavigationPathOutcome::NoPath,
                },
                result.visited,
                result.path,
                result.path_hash,
            ),
            Err(error) => (navigation_outcome(error), 0, Vec::new(), 0),
        };
        let edge_kinds = navigation.path_edge_kinds(&path);
        let path = native_path(&path);
        let result = NativeNavigationPathResult {
            path: path.as_ptr(),
            path_len: path.len(),
            edges: edge_kinds.as_ptr(),
            edges_len: edge_kinds.len(),
            outcome,
            kind: navigation.kind(),
            visited: u32::try_from(visited).unwrap_or(u32::MAX),
            navigation_revision: navigation.revision,
            projection_hash: navigation.projection_hash(),
            path_hash,
        };
        self.borrowed.hold((path, edge_kinds));
        Ok(result)
    }

    fn request_weighted_navigation_path(
        &mut self,
        request: NativeNavigationWeightedPathRequest,
    ) -> Result<NativeNavigationWeightedPathResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid_mut(request.grid_id) else {
            return Ok(NativeNavigationWeightedPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let query = NavPathQuery {
            start: nav_cell(request.start),
            goal: nav_cell(request.goal),
            max_visited: request.max_visited as usize,
        };
        let result = navigation.edge_admission.as_ref().map_or_else(
            || {
                find_weighted_path_with_policy(
                    &navigation.projection,
                    &navigation.traversal,
                    query,
                    navigation.policy,
                )
            },
            |edges| {
                find_weighted_path_with_edge_admission(
                    &navigation.projection,
                    &navigation.traversal,
                    edges,
                    navigation.components.as_ref(),
                    query,
                    navigation.policy,
                )
            },
        );
        let (outcome, visited, total_traversal_cost, path, path_hash) = match result {
            Ok(result) => (
                match result.outcome {
                    WeightedNavPathOutcome::Reached => NativeNavigationPathOutcome::Reached,
                    WeightedNavPathOutcome::NoPath => NativeNavigationPathOutcome::NoPath,
                    WeightedNavPathOutcome::BudgetExhausted => {
                        NativeNavigationPathOutcome::BudgetExhausted
                    }
                },
                result.visited,
                result.total_cost,
                result.path,
                result.path_hash,
            ),
            Err(error) => (weighted_navigation_outcome(error), 0, 0, Vec::new(), 0),
        };
        let edge_kinds = navigation.path_edge_kinds(&path);
        let path = native_path(&path);
        let result = NativeNavigationWeightedPathResult {
            path: path.as_ptr(),
            path_len: path.len(),
            edges: edge_kinds.as_ptr(),
            edges_len: edge_kinds.len(),
            outcome,
            kind: navigation.kind(),
            visited: u32::try_from(visited).unwrap_or(u32::MAX),
            total_traversal_cost,
            navigation_revision: navigation.revision,
            projection_hash: navigation.projection_hash(),
            path_hash,
        };
        self.borrowed.hold((path, edge_kinds));
        Ok(result)
    }

    fn request_volumetric_navigation_path(
        &mut self,
        request: NativeNavigationVolumetricPathRequest,
    ) -> Result<NativeNavigationPathResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid_mut(request.grid_id) else {
            return Ok(NativeNavigationPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let kind = navigation.kind();
        let revision = navigation.revision;
        let projection_hash = navigation.projection_hash();
        let Some(world) = navigation.voxel_world() else {
            return Ok(NativeNavigationPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                kind,
                navigation_revision: revision,
                projection_hash,
                ..Default::default()
            });
        };
        let result = find_volumetric_path(
            world,
            VolumetricNavQuery {
                start: nav_cell(request.start),
                goal: nav_cell(request.goal),
                max_visited: request.max_visited as usize,
                config: volumetric_config(request.config),
            },
        );
        let (outcome, visited, path, path_hash) = match result {
            Ok(result) => (
                match result.outcome {
                    VolumetricNavOutcome::Reached => NativeNavigationPathOutcome::Reached,
                    VolumetricNavOutcome::NoPath => NativeNavigationPathOutcome::NoPath,
                    VolumetricNavOutcome::BudgetExhausted => {
                        NativeNavigationPathOutcome::BudgetExhausted
                    }
                },
                result.visited,
                result.path,
                result.path_hash,
            ),
            Err(error) => (volumetric_navigation_outcome(error), 0, Vec::new(), 0),
        };
        let edge_kinds = vec![NativeNavigationPathEdge::default(); path.len()].into_boxed_slice();
        let path = native_path(&path);
        let result = NativeNavigationPathResult {
            path: path.as_ptr(),
            path_len: path.len(),
            edges: edge_kinds.as_ptr(),
            edges_len: edge_kinds.len(),
            outcome,
            kind,
            visited: u32::try_from(visited).unwrap_or(u32::MAX),
            navigation_revision: revision,
            projection_hash,
            path_hash,
        };
        self.borrowed.hold((path, edge_kinds));
        Ok(result)
    }

    fn request_weighted_volumetric_navigation_path(
        &mut self,
        request: NativeNavigationVolumetricWeightedPathRequest,
    ) -> Result<NativeNavigationVolumetricWeightedPathResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid_mut(request.grid_id) else {
            return Ok(NativeNavigationVolumetricWeightedPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let kind = navigation.kind();
        let revision = navigation.revision;
        let (Some(world), Some(source_hash)) = (
            navigation.voxel_world(),
            navigation.volumetric_source_hash(),
        ) else {
            return Ok(NativeNavigationVolumetricWeightedPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                kind,
                navigation_revision: revision,
                ..Default::default()
            });
        };
        let result = find_weighted_volumetric_path(
            world,
            &navigation.volumetric_traversal,
            VolumetricNavQuery {
                start: nav_cell(request.start),
                goal: nav_cell(request.goal),
                max_visited: request.max_visited as usize,
                config: volumetric_config(request.config),
            },
        );
        let (outcome, visited, total_traversal_cost, path, path_hash) = match result {
            Ok(result) => (
                match result.outcome {
                    WeightedNavPathOutcome::Reached => NativeNavigationPathOutcome::Reached,
                    WeightedNavPathOutcome::NoPath => NativeNavigationPathOutcome::NoPath,
                    WeightedNavPathOutcome::BudgetExhausted => {
                        NativeNavigationPathOutcome::BudgetExhausted
                    }
                },
                result.visited,
                result.total_cost,
                result.path,
                result.path_hash,
            ),
            Err(error) => (
                weighted_volumetric_navigation_outcome(error),
                0,
                0,
                Vec::new(),
                0,
            ),
        };
        let path = native_path(&path);
        let result = NativeNavigationVolumetricWeightedPathResult {
            path: path.as_ptr(),
            path_len: path.len(),
            outcome,
            kind,
            visited: u32::try_from(visited).unwrap_or(u32::MAX),
            total_traversal_cost,
            navigation_revision: revision,
            volumetric_source_hash: source_hash,
            path_hash,
        };
        self.borrowed.hold(path);
        Ok(result)
    }

    fn clear_navigation(
        &mut self,
        request: NativeNavigationClearRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let session = self.session_mut(request.session)?;
        session.navigation_revision += 1;
        if request.grid_id != 0 {
            session.clear_grid(request.grid_id);
            return Ok(());
        }
        session.navigation = None;
        session.grids_beside.clear();
        session.derivations.clear();
        session.clear_surface_grids();
        session.content = SpatialContentComposition::default();
        Ok(())
    }

    fn evaluate_navigation(
        &mut self,
        request: NativeNavigationStepRequest,
    ) -> Result<NativeNavigationStepResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid(request.grid_id) else {
            return Ok(NativeNavigationStepResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let (mut result, path_cells) = evaluate_navigation_step_facts(navigation, request);
        let edge_kinds = navigation.path_edge_kinds(&path_cells);
        let path = native_path(&path_cells);
        result.path = path.as_ptr();
        result.path_len = path.len();
        result.edges = edge_kinds.as_ptr();
        result.edges_len = edge_kinds.len();
        result.next_edge_kind = edge_kinds.get(1).map(|edge| edge.kind).unwrap_or_default();
        if result.next_edge_kind == NativeNavigationEdgeKind::Jump {
            result.next_jump_departure =
                next_jump_departure(session, request.grid_id, navigation, &path_cells)?;
        }
        self.borrowed.hold((path, edge_kinds));
        Ok(result)
    }
}

/// When the mover, standing on the first path cell's support, holds toward
/// the second after jumping, as the derivation's jump model plans it.
fn next_jump_departure(
    session: &SpatialSession,
    grid_id: u64,
    navigation: &NavigationState,
    path: &[VoxelCoord],
) -> Result<f32, CsharpEngineServicesError> {
    let (Some(cache), [from, to, ..]) = (session.grid_cache(grid_id), path) else {
        return Ok(0.0);
    };
    let support = |cell: &VoxelCoord| {
        let vertical = navigation.vertical_mapping.as_ref()?;
        let height = *vertical.support_heights.get(cell)?;
        let center = navigation.projection.grid().voxel_center_world(*cell);
        let [x, z] = vertical
            .cell_centers
            .get(cell)
            .copied()
            .unwrap_or([center.x, center.z]);
        Some(core_space::WorldPos::new(x, height, z))
    };
    let (Some(from), Some(to)) = (support(from), support(to)) else {
        return Ok(0.0);
    };
    let policy = &cache.key().policy;
    let plan = collision_navigation::jump_plan(&session.scene, policy, from, to)
        .map_err(collision_navigation::projection_error)?;
    Ok(plan.departure as f32)
}

fn evaluate_navigation_step_facts(
    navigation: &NavigationState,
    request: NativeNavigationStepRequest,
) -> (NativeNavigationStepResult, Vec<VoxelCoord>) {
    let from = native_vec3_value(request.from);
    let target = native_vec3_value(request.target);
    if !finite_vec3(from) || !finite_vec3(target) {
        return (
            navigation_step_failure(navigation, NativeNavigationPathOutcome::NonFinitePosition),
            Vec::new(),
        );
    }
    if !request.max_step_units.is_finite() || request.max_step_units <= 0.0 {
        return (
            navigation_step_failure(navigation, NativeNavigationPathOutcome::InvalidStep),
            Vec::new(),
        );
    }
    let start = navigation.world_cell(from);
    let goal = navigation.world_cell(target);
    // Evaluation is the read-only route used by assisted movement. It must use
    // the same retained traversal overlay as the weighted full-path query so
    // product-owned door or hazard facts cannot be bypassed by a pure step.
    let query = NavPathQuery {
        start,
        goal,
        max_visited: request.max_visited as usize,
    };
    let path = navigation.edge_admission.as_ref().map_or_else(
        || {
            find_path_with_traversal_policy(
                &navigation.projection,
                &navigation.traversal,
                query,
                navigation.policy,
            )
        },
        |edges| {
            find_path_with_traversal_and_edge_admission(
                &navigation.projection,
                &navigation.traversal,
                edges,
                navigation.components.as_ref(),
                query,
                navigation.policy,
            )
        },
    );
    let path = match path {
        Ok(path) => path,
        Err(error) => {
            return (
                navigation_step_failure(navigation, weighted_navigation_outcome(error)),
                Vec::new(),
            )
        }
    };
    if path.outcome == NavPathOutcome::NoPath {
        let mut failure = navigation_step_failure(navigation, NativeNavigationPathOutcome::NoPath);
        failure.visited = path.visited as u32;
        if let Some(nearest) = path.nearest {
            failure.nearest_present = true;
            failure.nearest_cell = native_nav_cell(nearest);
            failure.nearest = native_vec3(navigation.cell_center(nearest));
        }
        return (failure, Vec::new());
    }
    let next_cell = path.path.get(1).copied().unwrap_or(start);
    let step_target = if next_cell == goal {
        target
    } else {
        navigation.cell_center(next_cell)
    };
    let movement = propose_direct_nav_movement(DirectNavMovementRequest {
        from,
        target: step_target,
        max_step_units: request.max_step_units,
    });
    let Ok(movement) = movement else {
        // An intermediate cell centre carries an unbounded content support
        // height, so the computed step target can still be non-finite.
        return (
            navigation_step_failure(navigation, NativeNavigationPathOutcome::NonFinitePosition),
            Vec::new(),
        );
    };
    (
        NativeNavigationStepResult {
            outcome: NativeNavigationPathOutcome::Reached,
            next_waypoint: native_vec3(movement.next_waypoint),
            next_path_cell: native_nav_cell(next_cell),
            reached: u32::from(next_cell == goal && movement.reached),
            visited: path.visited as u32,
            navigation_revision: navigation.revision,
            projection_hash: navigation.projection_hash(),
            path_hash: path.path_hash,
            ..Default::default()
        },
        path.path,
    )
}

impl RuntimeSpatialBridge {
    fn propose_character(
        &mut self,
        request: NativeCharacterStepRequest,
    ) -> Result<NativeCharacterStepReceipt, CsharpEngineServicesError> {
        self.last_character_query_stats = CharacterCollisionQueryStats::default();
        let obstacle_values = unsafe {
            borrowed_slice(
                request.obstacles,
                request.obstacles_len,
                "character obstacles",
            )
        }?;
        let mesh_values = unsafe {
            borrowed_slice(
                request.mesh_instances,
                request.mesh_instances_len,
                "character mesh instances",
            )
        }?;
        let session = self.session_mut(request.session)?;
        let position = native_vec3_value(request.position);
        let motion = character_motion(request.motion)?;
        let subject = CharacterStepSubject {
            entity: CALL_LOCAL_CHARACTER,
            transform: TransformComponent::from_transform(EntityTransform::at(position)),
            motion,
        };
        let (mesh_poses, mesh_instances) = character_mesh_instances(&session.scene, mesh_values)?;
        let mesh_entities = mesh_values
            .iter()
            .map(|value| (value.instance, value.entity))
            .collect::<BTreeMap<_, _>>();
        // A mesh admission's retained pose comes first, so it is the pose the
        // controller reads for an entity also listed as a box obstacle, whose
        // box the controller drops in favour of the mesh.
        let (obstacle_poses, obstacles) = character_obstacles(obstacle_values);
        let mut poses = mesh_poses;
        poses.extend(obstacle_poses);
        apply_character_support(&mut poses, request.motion, request.support);
        let world = CharacterCallWorld { poses };
        let (config, narrowed) = character_config_saturating(request.config);
        let receipt = session
            .controller
            .step_subject(
                &world,
                &session.scene,
                subject,
                &config,
                CharacterControllerCommand {
                    tether: character_tether(request.tether),
                    ..character_command(request.command)
                },
                CharacterStepColliders::new(&obstacles, &mesh_instances),
            )
            .map_err(|error| CsharpEngineServicesError::new(error.code(), error.to_string()))?;
        session.last_character_receipt = Some(receipt.clone());
        session.last_character_config = Some(request.config);
        session.last_character_mesh_entities = mesh_entities;
        session.last_character_obstacles = CharacterStepColliders::new(&obstacles, &mesh_instances)
            .effective_obstacles(&world, CALL_LOCAL_CHARACTER);
        let query_stats = receipt.collision_query_stats;
        let mut native_receipt =
            native_character_receipt(&receipt, &session.last_character_mesh_entities);
        native_receipt.tether.reaction = NativeDynamicsAnchorReaction {
            present: request.tether.dynamic && receipt.tether.reaction_impulse != Vec3::ZERO,
            anchor: request.tether.dynamic_anchor,
            impulse: native_vec3(receipt.tether.reaction_impulse),
        };
        self.last_character_query_stats = query_stats;
        self.warn_character_perceived(narrowed, receipt.perceived);
        Ok(native_receipt)
    }

    /// Warns once per code of what an applied character step went on past.
    fn warn_character_perceived(
        &mut self,
        narrowed: Option<(&'static str, &'static str)>,
        perceived: CharacterRequestPerception,
    ) {
        if let Some((field, kind)) = narrowed {
            self.request_warnings.warn("CSHARP_CHARACTER_CONFIG", || {
                format!("{field} exceeded {kind}; the solver used the largest it holds")
            });
        }
        if let Some(field) = perceived.config {
            self.request_warnings.warn(
                CharacterControllerError::InvalidConfig(CharacterConfigError { field }).code(),
                || format!("character controller config field {field} is outside its documented range; the step used it as given"),
            );
        }
        if let Some(what) = perceived.command {
            self.request_warnings
                .warn(CharacterControllerError::InvalidCommand.code(), || {
                    format!("character controller command {what} is outside its documented range; the step went on past it")
                });
        }
        if let Some(what) = perceived.tether {
            self.request_warnings
                .warn(CharacterControllerError::InvalidTether.code(), || {
                    format!("character {what} request is outside its documented range; the step went on past it")
                });
        }
        if let Some(instance) = perceived.mesh_motion {
            self.request_warnings.warn(
                CharacterControllerError::InvalidMeshMotion { instance }.code(),
                || format!("character mesh instance {instance:?} has a non-finite velocity; its support carried the character without it"),
            );
        }
    }

    fn take_character_query_stats(&mut self) -> CharacterCollisionQueryStats {
        std::mem::take(&mut self.last_character_query_stats)
    }

    fn capture_character_continuation(
        &mut self,
        request: NativeCharacterContinuationCaptureRequest,
    ) -> Result<NativeCharacterContinuationCheckpoint, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let receipt = session.last_character_receipt.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_CHARACTER_CONTINUATION",
                "character continuation capture requires an admitted character step",
            )
        })?;
        if receipt.generation != request.expected_generation {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_CHARACTER_CONTINUATION",
                "character continuation capture used a stale controller generation",
            ));
        }
        let config = session.last_character_config.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_CHARACTER_CONTINUATION",
                "character continuation capture had no admitted controller configuration",
            )
        })?;
        Ok(NativeCharacterContinuationCheckpoint {
            source_session_identity: request.session.value,
            source_generation: receipt.generation,
            config,
            motion: native_character_motion(receipt.motion_after),
        })
    }

    fn default_character_controller_config(&self) -> NativeCharacterControllerConfig {
        native_character_config(CharacterControllerConfig::responsive_fps())
    }

    fn validate_character_controller_config(
        &self,
        value: NativeCharacterControllerConfig,
    ) -> Result<(), SpatialCharacterValidationError> {
        character_config(value)
            .map_err(SpatialCharacterValidationError::Service)?
            .validate()
            .map_err(|error| {
                SpatialCharacterValidationError::Controller(
                    CharacterControllerError::InvalidConfig(error),
                )
            })
    }

    fn validate_character_controller_command(
        &self,
        request: NativeCharacterControllerValidationRequest,
    ) -> Result<(), SpatialCharacterValidationError> {
        let config =
            character_config(request.config).map_err(SpatialCharacterValidationError::Service)?;
        character_command(request.command)
            .validate_against(&config)
            .map_err(SpatialCharacterValidationError::Controller)
    }

    fn read_character_controller(
        &mut self,
        request: NativeCharacterControllerReadRequest,
    ) -> Result<NativeCharacterControllerResult, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let readout = session.controller.readout();
        let receipt = session.last_character_receipt.as_ref();
        let contacts = receipt
            .map(|value| {
                value
                    .contacts
                    .iter()
                    .map(|contact| {
                        native_character_contact(*contact, &session.last_character_mesh_entities)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
            .into_boxed_slice();
        let result = NativeCharacterControllerResult {
            contacts: contacts.as_ptr(),
            contacts_len: contacts.len(),
            present: readout.is_some(),
            generation: readout.map_or(0, |value| value.generation),
            // As in the receipt, the proposal's own identity is not reported.
            entity: 0,
            command_sequence: readout.map_or(0, |value| value.command_sequence),
            grounded: readout.is_some_and(|value| value.grounded),
            block_count: receipt.map_or(0, |value| value.blocks.len() as u32),
            collision_world_hash: readout.map_or(0, |value| value.collision_world_hash),
            recovery_distance: receipt.map_or(0.0, |value| value.recovery_distance),
        };
        self.borrowed.hold(contacts);
        Ok(result)
    }

    fn read_projection(
        &mut self,
        request: NativeSpatialProjectionReadRequest,
    ) -> Result<NativeSpatialProjectionReadout, CsharpEngineServicesError> {
        let scene = self.session_mut(request.session)?.scene.as_ref();
        Ok(NativeSpatialProjectionReadout {
            source_revision: scene.source_revision().raw(),
            collision_revision: scene.static_mesh_collision_revision(),
            projection_version: scene.projection_version(),
            resident_chunk_count: scene.resident_chunk_count() as u64,
            collider_chunk_count: scene.collider_chunk_count() as u64,
            static_mesh_revision: scene.static_mesh_collision_revision(),
            static_mesh_asset_count: scene.projection_static_mesh_asset_count() as u64,
            static_mesh_instance_count: scene.projection_static_mesh_instance_count() as u64,
        })
    }

    fn contains_point(
        &mut self,
        request: NativeSpatialContainsPointRequest,
    ) -> Result<NativeSpatialQueryReceipt, CsharpEngineServicesError> {
        let point = native_vec3_value(request.point);
        if !finite_vec3(point) {
            return Err(spatial_error(
                "CSHARP_SPATIAL_POINT",
                "point was not finite",
            ));
        }
        let scene = self.session_mut(request.session)?.scene.as_ref();
        Ok(query_receipt(
            scene,
            scene.contains_point([f64::from(point.x), f64::from(point.y), f64::from(point.z)]),
            false,
            0,
        ))
    }

    fn cast_ray(
        &mut self,
        request: &NativeSpatialRaycastRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "spatial query entities",
            )
        }?;
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_entities,
                request.ignored_entities_len,
                "spatial ignored entities",
            )
        }?;
        let overrides = unsafe {
            borrowed_slice(
                request.hitbox_overrides,
                request.hitbox_overrides_len,
                "spatial hitbox overrides",
            )
        }?;
        let scene = self.session_mut(request.session)?.scene.clone();
        let hit = cast_ray_parts(
            scene.as_ref(),
            request.origin,
            request.direction,
            request.max_distance,
            request.filter,
            entities,
            ignored,
            overrides,
        )?;
        self.warn_ray(
            &hit,
            request.origin,
            request.direction,
            request.max_distance,
        );
        Ok(hit)
    }

    /// A ray outside its documented rules meets nothing; it warns once.
    fn warn_ray(
        &mut self,
        hit: &NativeSpatialHit,
        origin: NativeVec3,
        direction: NativeVec3,
        max_distance: f64,
    ) {
        if hit.present {
            return;
        }
        let query = SpatialOcclusionQuery {
            origin: native_array(origin),
            direction: native_array(direction),
            max_distance,
            ignored_entities: &[],
        };
        if let Some(perceived) = query.perceived() {
            self.request_warnings.warn("CSHARP_SPATIAL_RAY", || {
                format!("a ray broke a documented rule and met nothing: {perceived}")
            });
        }
    }

    fn cast_segment(
        &mut self,
        request: &NativeSpatialSegmentCastRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let start = native_vec3_value(request.start);
        let end = native_vec3_value(request.end);
        let delta = end - start;
        let max_distance = f64::from(delta.length());
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "spatial query entities",
            )
        }?;
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_entities,
                request.ignored_entities_len,
                "spatial ignored entities",
            )
        }?;
        let overrides = unsafe {
            borrowed_slice(
                request.hitbox_overrides,
                request.hitbox_overrides_len,
                "spatial hitbox overrides",
            )
        }?;
        let scene = self.session_mut(request.session)?.scene.clone();
        let direction = NativeVec3 {
            x: request.end.x - request.start.x,
            y: request.end.y - request.start.y,
            z: request.end.z - request.start.z,
        };
        let hit = cast_ray_parts(
            scene.as_ref(),
            request.start,
            direction,
            max_distance,
            request.filter,
            entities,
            ignored,
            overrides,
        )?;
        self.warn_ray(&hit, request.start, direction, max_distance);
        Ok(hit)
    }

    fn overlap_aabb(
        &mut self,
        request: &NativeSpatialAabbQueryRequest,
    ) -> Result<NativeSpatialQueryReceipt, CsharpEngineServicesError> {
        self.aabb_query(request, false)
    }

    fn sweep_aabb(
        &mut self,
        request: &NativeSpatialAabbQueryRequest,
    ) -> Result<NativeSpatialQueryReceipt, CsharpEngineServicesError> {
        self.aabb_query(request, true)
    }

    fn aabb_query(
        &mut self,
        request: &NativeSpatialAabbQueryRequest,
        sweep: bool,
    ) -> Result<NativeSpatialQueryReceipt, CsharpEngineServicesError> {
        // A non-finite corner would be answered wrongly rather than refused
        // by the narrow phase.
        let (min, max) = (native_array(request.min), native_array(request.max));
        if !min.into_iter().chain(max).all(f64::is_finite) {
            return Err(spatial_error(
                "CSHARP_SPATIAL_AABB",
                "AABB corners were not finite",
            ));
        }
        // The box lies between the two corners in either order; every
        // consumer below reads the same ordered pair.
        let (min, max) = (
            [0, 1, 2].map(|axis| min[axis].min(max[axis])),
            [0, 1, 2].map(|axis| min[axis].max(max[axis])),
        );
        let translation = native_vec3_value(request.translation);
        if !finite_vec3(translation) {
            return Err(spatial_error(
                "CSHARP_SPATIAL_SWEEP",
                "translation was not finite",
            ));
        }
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "spatial query entities",
            )
        }?;
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_entities,
                request.ignored_entities_len,
                "spatial ignored entities",
            )
        }?;
        let scene = self.session_mut(request.session)?.scene.clone();
        let ignored = ignored_set(ignored)?;
        let records = filtered_entities(entities, request.filter, &ignored);
        let voxel_or_mesh = if sweep {
            scene.axis_sweep_overlaps(
                min,
                max,
                [
                    f64::from(translation.x),
                    f64::from(translation.y),
                    f64::from(translation.z),
                ],
            )
        } else {
            scene.aabb_overlaps_solid(min, max)
        };
        let entity_hit = records.iter().any(|record| {
            let (record_min, record_max) = collider_bounds(*record);
            if sweep {
                swept_aabb_overlaps(
                    min,
                    max,
                    [
                        f64::from(translation.x),
                        f64::from(translation.y),
                        f64::from(translation.z),
                    ],
                    record_min,
                    record_max,
                )
            } else {
                aabb_overlaps(min, max, record_min, record_max)
            }
        });
        let hit = voxel_or_mesh || entity_hit;
        Ok(query_receipt(
            scene.as_ref(),
            hit,
            sweep && hit,
            u32::from(hit),
        ))
    }

    fn cast_capsule(
        &mut self,
        request: &NativeSpatialCapsuleQueryRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        self.capsule_query(request, false)
    }

    fn overlap_capsule(
        &mut self,
        request: &NativeSpatialCapsuleQueryRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        self.capsule_query(request, true)
    }

    /// A capsule query, with a negative half height, radius or contact skin
    /// taken as zero (svc-collision's capsule admission) and warned of once
    /// it is answered.
    fn capsule_query(
        &mut self,
        request: &NativeSpatialCapsuleQueryRequest,
        overlap: bool,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let hit = self.answer_capsule_query(request, overlap)?;
        if request.half_height < 0.0
            || request.radius < 0.0
            || (!overlap && request.contact_skin < 0.0)
        {
            self.request_warnings.warn("CSHARP_SPATIAL_CAPSULE", || {
                "a capsule query's half height, radius or contact skin was negative; the query took it as zero".to_owned()
            });
        }
        Ok(hit)
    }

    fn answer_capsule_query(
        &mut self,
        request: &NativeSpatialCapsuleQueryRequest,
        overlap: bool,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let center = native_vec3_value(request.center);
        let translation = native_vec3_value(request.translation);
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "spatial query entities",
            )
        }?;
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_entities,
                request.ignored_entities_len,
                "spatial ignored entities",
            )
        }?;
        let scene = self.session_mut(request.session)?.scene.clone();
        let ignored = ignored_set(ignored)?;
        let records = filtered_entities(entities, request.filter, &ignored);
        let obstacles = records
            .iter()
            .copied()
            .filter(|value| value.enabled && !value.trigger)
            .map(character_obstacle)
            .collect::<Result<Vec<_>, _>>()?;
        let capsule = CharacterCapsule {
            center: core_space::WorldPos::new(
                f64::from(center.x),
                f64::from(center.y),
                f64::from(center.z),
            ),
            half_height: request.half_height,
            radius: request.radius,
        };
        if overlap {
            let scene_hit = scene
                .character_capsule_overlap(capsule)
                .map_err(|error| spatial_error("CSHARP_SPATIAL_CAPSULE", format!("{error:?}")))?;
            let entity_hit = engine_spatial::character_capsule_overlap_obstacles(
                capsule, &obstacles,
            )
            .map_err(|error| spatial_error("CSHARP_SPATIAL_CAPSULE", format!("{error:?}")))?;
            Ok(nearest_capsule_overlap(scene_hit, entity_hit))
        } else {
            let scene_hit = scene
                .cast_character_capsule(
                    capsule,
                    core_space::WorldVec::new(
                        f64::from(translation.x),
                        f64::from(translation.y),
                        f64::from(translation.z),
                    ),
                    request.contact_skin,
                )
                .map_err(|error| spatial_error("CSHARP_SPATIAL_CAPSULE", format!("{error:?}")))?;
            let entity_hit = engine_spatial::cast_character_capsule_against_obstacles(
                capsule,
                core_space::WorldVec::new(
                    f64::from(translation.x),
                    f64::from(translation.y),
                    f64::from(translation.z),
                ),
                request.contact_skin,
                &obstacles,
            )
            .map_err(|error| spatial_error("CSHARP_SPATIAL_CAPSULE", format!("{error:?}")))?;
            Ok(nearest_capsule_cast(scene_hit, entity_hit))
        }
    }

    fn pick_voxel(
        &mut self,
        request: NativeSpatialPickRequest,
    ) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
        let scene = self.session_mut(request.session)?.scene.clone();
        let hit = VoxelPickService::pick(
            scene.as_ref(),
            VoxelPickRay {
                origin: native_array(request.origin),
                direction: native_array(request.direction),
                max_distance: request.max_distance,
            },
        )
        .map_err(|error| spatial_error("CSHARP_SPATIAL_PICK", format!("{error:?}")))?;
        if hit.is_none() {
            let ray = VoxelPickRay {
                origin: native_array(request.origin),
                direction: native_array(request.direction),
                max_distance: request.max_distance,
            };
            if let Some(perceived) = ray.perceived() {
                self.request_warnings.warn("CSHARP_SPATIAL_PICK", || {
                    format!(
                        "a voxel pick ray broke a documented rule and met nothing: {perceived:?}"
                    )
                });
            }
        }
        Ok(
            hit.map_or_else(NativeSpatialHit::default, |hit| NativeSpatialHit {
                present: true,
                kind: NativeSpatialHitKind::Voxel,
                voxel_x: hit.voxel[0],
                voxel_y: hit.voxel[1],
                voxel_z: hit.voxel[2],
                face: native_face_value(hit.face),
                point: native_f64_vec3(hit.point),
                distance: hit.distance,
                ..Default::default()
            }),
        )
    }

    fn register_trigger(
        &mut self,
        request: &NativeSpatialTriggerRegisterRequest,
    ) -> Result<(), SpatialTriggerOperationError> {
        let scope =
            unsafe { borrowed_utf8(request.scope.bytes, request.scope.len, "trigger scope") }
                .map_err(SpatialTriggerOperationError::Service)?;
        let tag = unsafe { borrowed_utf8(request.tag.bytes, request.tag.len, "trigger tag") }
            .map_err(SpatialTriggerOperationError::Service)?;
        let geometry = match request.geometry {
            NativeSpatialTriggerGeometry::ActiveCollision => TriggerGeometrySource::ActiveCollision,
            NativeSpatialTriggerGeometry::EntityBounds => TriggerGeometrySource::EntityBounds,
        };
        let tags = (!tag.is_empty()).then_some(tag).into_iter();
        self.session_mut(request.session)
            .map_err(SpatialTriggerOperationError::Service)?
            .triggers
            .register(
                engine_spatial::KinematicTriggerDefinition::new(
                    EntityId::new(request.trigger),
                    scope,
                    tags,
                )
                .with_geometry_source(geometry),
            );
        Ok(())
    }

    fn reconcile_triggers(
        &mut self,
        request: &NativeSpatialTriggerReconcileRequest,
    ) -> Result<NativeSpatialTriggerReconcileResult, SpatialTriggerOperationError> {
        let entities =
            unsafe { borrowed_slice(request.entities, request.entities_len, "trigger entities") }
                .map_err(SpatialTriggerOperationError::Service)?;
        let cause = native_trigger_cause(request.cause);
        let session = self
            .session_mut(request.session)
            .map_err(SpatialTriggerOperationError::Service)?;
        let receipt = session
            .triggers
            .reconcile(trigger_colliders(entities), request.tick, cause);
        let facts = native_trigger_facts(&receipt.facts);
        let result = NativeSpatialTriggerReconcileResult {
            facts: facts.as_ptr(),
            facts_len: facts.len(),
            tick: receipt.tick,
            cause: request.cause,
            continued_count: checked_u32(receipt.continued.len(), "trigger continued count")
                .map_err(SpatialTriggerOperationError::Service)?,
            active_overlap_count: checked_u32(
                receipt.active_overlaps.len(),
                "trigger active overlap count",
            )
            .map_err(SpatialTriggerOperationError::Service)?,
            diagnostic_count: checked_u32(receipt.diagnostics.len(), "trigger diagnostic count")
                .map_err(SpatialTriggerOperationError::Service)?,
        };
        self.borrowed.hold(facts);
        Ok(result)
    }

    fn set_trigger_active(
        &mut self,
        request: &NativeSpatialTriggerSetActiveRequest,
    ) -> Result<NativeSpatialTriggerLifecycleResult, SpatialTriggerOperationError> {
        let session = self
            .session_mut(request.session)
            .map_err(SpatialTriggerOperationError::Service)?;
        let receipt = session
            .triggers
            .set_active(EntityId::new(request.trigger), request.active, request.tick)
            .map_err(SpatialTriggerOperationError::Trigger)?;
        let facts = native_trigger_facts(&receipt.facts);
        let result = NativeSpatialTriggerLifecycleResult {
            facts: facts.as_ptr(),
            facts_len: facts.len(),
            trigger: receipt.trigger.raw(),
            active: receipt.active,
            removed_overlap_count: checked_u32(
                receipt.removed_overlaps.len(),
                "retired trigger overlap count",
            )
            .map_err(SpatialTriggerOperationError::Service)?,
        };
        self.borrowed.hold(facts);
        Ok(result)
    }

    fn restore_triggers(
        &mut self,
        request: &NativeSpatialTriggerRestoreRequest,
    ) -> Result<NativeSpatialTriggerRestoreReceipt, SpatialTriggerOperationError> {
        let active_triggers = unsafe {
            borrowed_slice(
                request.active_triggers,
                request.active_triggers_len,
                "active trigger ids",
            )
        }
        .map_err(SpatialTriggerOperationError::Service)?;
        let active_triggers = active_triggers
            .iter()
            .copied()
            .map(EntityId::new)
            .collect::<Vec<_>>();
        let entities = unsafe {
            borrowed_slice(
                request.entities,
                request.entities_len,
                "trigger restore entities",
            )
        }
        .map_err(SpatialTriggerOperationError::Service)?;
        let session = self
            .session_mut(request.session)
            .map_err(SpatialTriggerOperationError::Service)?;
        let receipt = session
            .triggers
            .restore(&active_triggers, trigger_colliders(entities))
            .map_err(SpatialTriggerOperationError::Trigger)?;
        // Restore establishes a baseline and produces no enter or exit edges;
        // they come from later product-driven reconciliation.
        Ok(NativeSpatialTriggerRestoreReceipt {
            registered_count: checked_u32(receipt.registered_count, "registered trigger count")
                .map_err(SpatialTriggerOperationError::Service)?,
            active_count: checked_u32(receipt.active_count, "active trigger count")
                .map_err(SpatialTriggerOperationError::Service)?,
            active_overlap_count: checked_u32(
                receipt.active_overlaps.len(),
                "restored trigger overlap count",
            )
            .map_err(SpatialTriggerOperationError::Service)?,
            diagnostic_count: checked_u32(
                receipt.diagnostics.len(),
                "trigger restore diagnostic count",
            )
            .map_err(SpatialTriggerOperationError::Service)?,
        })
    }

    fn retain_trigger_operation_diagnostic(
        &mut self,
        error: &SpatialTriggerOperationError,
        receipt: *mut NativeOperationErrorReceipt,
    ) {
        let values = match error {
            SpatialTriggerOperationError::Trigger(error) => error
                .diagnostics
                .iter()
                .map(|diagnostic| SpatialTriggerDiagnosticValue {
                    code: diagnostic.code.code().to_owned(),
                    message: diagnostic.message.clone(),
                    source: diagnostic
                        .entity
                        .map(|entity| format!("entity:{}", entity.raw()))
                        .unwrap_or_default(),
                })
                .collect(),
            SpatialTriggerOperationError::Service(error) => vec![SpatialTriggerDiagnosticValue {
                code: error.code().to_owned(),
                message: error.detail().to_owned(),
                source: String::new(),
            }],
        };
        self.retain_spatial_operation_diagnostic(&values, receipt);
    }

    fn retain_character_validation_diagnostic(
        &mut self,
        error: &SpatialCharacterValidationError,
        receipt: *mut NativeOperationErrorReceipt,
    ) {
        let value = match error {
            SpatialCharacterValidationError::Service(error) => SpatialTriggerDiagnosticValue {
                code: error.code().to_owned(),
                message: error.detail().to_owned(),
                source: String::new(),
            },
            SpatialCharacterValidationError::Controller(error) => SpatialTriggerDiagnosticValue {
                code: error.code().to_owned(),
                message: error.to_string(),
                source: match error {
                    CharacterControllerError::InvalidConfig(error) => error.field.to_owned(),
                    CharacterControllerError::InvalidCommand => "command".to_owned(),
                    _ => String::new(),
                },
            },
        };
        self.retain_spatial_operation_diagnostic(&[value], receipt);
    }

    fn retain_spatial_operation_diagnostic(
        &mut self,
        values: &[SpatialTriggerDiagnosticValue],
        receipt: *mut NativeOperationErrorReceipt,
    ) {
        self.operation_diagnostics.retain_all(
            values.iter().map(|value| {
                (
                    value.code.as_str(),
                    value.message.as_str(),
                    value.source.as_str(),
                )
            }),
            receipt,
        );
    }

    fn read_trigger(
        &mut self,
        request: NativeSpatialTriggerReadRequest,
    ) -> Result<NativeSpatialTriggerReadResult, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let trigger = EntityId::new(request.trigger);
        let readout = session
            .triggers
            .current_overlaps(trigger)
            .map_err(|error| spatial_error("CSHARP_SPATIAL_TRIGGER", error.to_string()))?;
        let active = session
            .triggers
            .is_active(trigger)
            .map_err(|error| spatial_error("CSHARP_SPATIAL_TRIGGER", error.to_string()))?;
        let subjects = readout
            .subjects
            .iter()
            .map(|subject| NativeSpatialTriggerOverlapSubject {
                subject: subject.raw(),
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let result = NativeSpatialTriggerReadResult {
            subjects: subjects.as_ptr(),
            subjects_len: subjects.len(),
            trigger: request.trigger,
            active,
        };
        self.borrowed.hold(subjects);
        Ok(result)
    }

    fn query_triggers_at_points(
        &mut self,
        request: &NativeSpatialTriggerPointQueryRequest,
    ) -> Result<NativeSpatialTriggerPointQueryResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "trigger query points") }?;
        let count = checked_u32(points.len(), "trigger query point count")?;
        let session = self.session_mut(request.session)?;
        let hits = points
            .iter()
            .enumerate()
            .flat_map(|(index, point)| {
                session
                    .triggers
                    .triggers_containing(native_vec3_value(*point))
                    .into_iter()
                    .map(move |trigger| NativeSpatialTriggerPointHit {
                        point: index as u32,
                        trigger: trigger.raw(),
                    })
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let result = NativeSpatialTriggerPointQueryResult {
            hits: hits.as_ptr(),
            hits_len: hits.len(),
            points: count,
        };
        self.borrowed.hold(hits);
        Ok(result)
    }
}

fn native_trigger_facts(facts: &[TriggerOverlapFact]) -> Box<[NativeSpatialTriggerFact]> {
    facts
        .iter()
        .map(|fact| NativeSpatialTriggerFact {
            enter: fact.kind == TriggerOverlapFactKind::Enter,
            trigger: fact.pair.trigger,
            subject: fact.pair.subject,
            tick: fact.tick,
            cause: native_trigger_cause_value(fact.cause),
        })
        .collect()
}

pub(crate) fn surface_mode(mode: NativeVoxelSurfaceMode) -> SurfaceMode {
    match mode {
        NativeVoxelSurfaceMode::GreedyCubes => SurfaceMode::GreedyCubes,
        NativeVoxelSurfaceMode::MarchingCubes => SurfaceMode::MarchingCubes,
        NativeVoxelSurfaceMode::DualContouring => SurfaceMode::DualContouring,
    }
}

fn range_slice<'a, T>(
    values: &'a [T],
    first: u32,
    count: u32,
    field: &'static str,
) -> Result<&'a [T], CsharpEngineServicesError> {
    let end = (first as usize)
        .checked_add(count as usize)
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_SPATIAL_RANGE",
                format!("C# {field} range overflowed"),
            )
        })?;
    values.get(first as usize..end).ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_SPATIAL_RANGE",
            format!("C# {field} exceeded its span"),
        )
    })
}

fn static_mesh_transform(value: NativeTransform) -> StaticMeshTransform {
    StaticMeshTransform {
        translation: [
            f64::from(value.translation.x),
            f64::from(value.translation.y),
            f64::from(value.translation.z),
        ],
        rotation: [
            f64::from(value.rotation.x),
            f64::from(value.rotation.y),
            f64::from(value.rotation.z),
            f64::from(value.rotation.w),
        ],
        scale: [
            f64::from(value.scale.x),
            f64::from(value.scale.y),
            f64::from(value.scale.z),
        ],
    }
}

/// The carry-anchor pose of a retained mesh instance. Collision admission
/// already refused non-finite values and a zero rotation, so the stored pose
/// only needs its rotation normalized.
fn retained_mesh_entity_transform(value: StaticMeshTransform) -> EntityTransform {
    let [x, y, z, w] = value.rotation;
    let inverse_length = (x * x + y * y + z * z + w * w).sqrt().recip();
    EntityTransform {
        translation: Vec3::new(
            value.translation[0] as f32,
            value.translation[1] as f32,
            value.translation[2] as f32,
        ),
        rotation: Quat::new(
            (x * inverse_length) as f32,
            (y * inverse_length) as f32,
            (z * inverse_length) as f32,
            (w * inverse_length) as f32,
        ),
        // The synthetic support entity is a rigid pose used only for carry
        // anchors. Retained mesh scale remains owned by the collision
        // projection and participates in its topology identity.
        scale: Vec3::ONE,
    }
}

fn character_motion(
    value: NativeCharacterMotion,
) -> Result<CharacterMotionComponent, CsharpEngineServicesError> {
    let stance = match value.stance {
        NativeCharacterStance::Standing => CharacterStance::Standing,
        NativeCharacterStance::Crouched => CharacterStance::Crouched,
    };
    Ok(CharacterMotionComponent {
        tether_attached: value.tether_attached,
        tether_id: value.tether_id,
        tether_length: value.tether_length,
        tether_taut: value.tether_taut,
        tether_anchor_id: value.tether_anchor_id,
        tether_anchor_point: native_vec3_value(value.tether_anchor_point),
        tether_local_anchor: native_vec3_value(value.tether_local_anchor),
        controlled_velocity: native_vec3_value(value.controlled_velocity),
        external_velocity: native_vec3_value(value.external_velocity),
        stance,
        grounded: value.grounded,
        jump_buffer_remaining: value.jump_buffer_remaining,
        coyote_remaining: value.coyote_remaining,
        landing_lockout_remaining: value.landing_lockout_remaining,
        support_entity: value
            .support_entity_present
            .then_some(EntityId::new(value.support_entity)),
        support_local_anchor: native_vec3_value(value.support_local_anchor),
        support_previous_translation: native_vec3_value(value.support_previous_translation),
        support_previous_rotation: if !value.support_entity_present {
            Quat::IDENTITY
        } else {
            native_quat_value(value.support_previous_rotation)
        },
        support_point_velocity: native_vec3_value(value.support_point_velocity),
        fall_origin_y: value.fall_origin_y,
        peak_y: value.peak_y,
        last_command_sequence: value.last_command_sequence,
        collision_world_hash: value.collision_world_hash,
    })
}

/// The proposed character's identity in every call. Products allocate entity
/// identities from 1 upward and never reach this one, so every identity a
/// call names stays the product's. The controller only uses it to leave the
/// character out of its own obstacles; it reaches no receipt or collision
/// identity.
const CALL_LOCAL_CHARACTER: EntityId = EntityId::new(u64::MAX);

/// Entity poses one character proposal supplies. Box obstacles reach the
/// controller as [`CharacterStepColliders`], so only poses are looked up here.
struct CharacterCallWorld {
    poses: EntityPoses,
}

type EntityPoses = Vec<(EntityId, EntityTransform)>;

impl CharacterStepWorld for CharacterCallWorld {
    fn obstacles(&self, _controlled: EntityId) -> Vec<CharacterObstacle> {
        Vec::new()
    }

    fn world_transform(&self, entity: EntityId) -> Option<EntityTransform> {
        self.poses
            .iter()
            .find(|(candidate, _)| *candidate == entity)
            .map(|(_, transform)| *transform)
    }

    fn rigid_body_linear_velocity(&self, _entity: EntityId) -> Option<Vec3> {
        None
    }
}

/// Add the support pose the product reports, or remove it when the product
/// reports the support destroyed. A pose the call already has for that entity
/// (a retained mesh admission or a box obstacle) stays the support pose, so
/// the product may pass an empty support value for mesh support. Without a
/// pose for the continuation's support entity the controller observes
/// support loss and departs cleanly.
fn apply_character_support(
    poses: &mut EntityPoses,
    motion: NativeCharacterMotion,
    support: NativeCharacterSupport,
) {
    if !motion.support_entity_present || !support.present {
        return;
    }
    let entity = EntityId::new(support.entity);
    match support.lifecycle {
        NativeCharacterSupportLifecycle::Destroyed => {
            poses.retain(|(candidate, _)| *candidate != entity);
        }
        NativeCharacterSupportLifecycle::Active | NativeCharacterSupportLifecycle::Disabled => {
            if !poses.iter().any(|(candidate, _)| *candidate == entity) {
                poses.push((entity, native_entity_transform(support.transform)));
            }
        }
    }
}

fn character_mesh_instances(
    scene: &VoxelCollisionScene,
    values: &[NativeCharacterMeshInstance],
) -> Result<(EntityPoses, Vec<SpatialCharacterMeshInstance>), CsharpEngineServicesError> {
    let mut poses = Vec::with_capacity(values.len());
    let mut admitted = Vec::with_capacity(values.len());
    for value in values {
        let linear_velocity = native_vec3_value(value.linear_velocity);
        let angular_velocity = native_vec3_value(value.angular_velocity);
        let Some((_, retained_transform)) =
            scene.static_mesh_instance(StaticMeshInstanceId(value.instance))
        else {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_CHARACTER_MESH_INSTANCE",
                "C# mesh admission named a static instance absent from retained Spatial collision",
            ));
        };
        poses.push((
            EntityId::new(value.entity),
            retained_mesh_entity_transform(retained_transform),
        ));
        admitted.push(SpatialCharacterMeshInstance {
            instance: StaticMeshInstanceId(value.instance),
            entity: EntityId::new(value.entity),
            linear_velocity: core_space::WorldVec::new(
                f64::from(linear_velocity.x),
                f64::from(linear_velocity.y),
                f64::from(linear_velocity.z),
            ),
            angular_velocity: core_space::WorldVec::new(
                f64::from(angular_velocity.x),
                f64::from(angular_velocity.y),
                f64::from(angular_velocity.z),
            ),
        });
    }
    Ok((poses, admitted))
}

/// Poses for every product obstacle plus the collision-enabled boxes, in
/// entity order. A box is the obstacle's bounds placed at its translation:
/// the bounds already carry any scale, so the pose is the rigid translation
/// and rotation the controller carries a supported character with. Box values
/// are validated where collision consumes them.
fn character_obstacles(
    values: &[NativeCharacterObstacle],
) -> (EntityPoses, Vec<CharacterObstacle>) {
    let mut poses = Vec::with_capacity(values.len());
    let mut obstacles = Vec::with_capacity(values.len());
    for value in values {
        let transform = EntityTransform {
            scale: Vec3::ONE,
            ..native_entity_transform(value.transform)
        };
        poses.push((EntityId::new(value.entity), transform));
        if !value.collision_enabled {
            continue;
        }
        let min = native_vec3_value(value.bounds_min);
        let max = native_vec3_value(value.bounds_max);
        let center = transform.translation + (min + max) * 0.5;
        let half_extents = (max - min) * 0.5;
        let linear_velocity = native_vec3_value(value.linear_velocity);
        let angular_velocity = native_vec3_value(value.angular_velocity);
        obstacles.push(CharacterObstacle {
            id: value.entity,
            center: core_space::WorldPos::new(
                f64::from(center.x),
                f64::from(center.y),
                f64::from(center.z),
            ),
            half_extents: core_space::WorldVec::new(
                f64::from(half_extents.x),
                f64::from(half_extents.y),
                f64::from(half_extents.z),
            ),
            linear_velocity: core_space::WorldVec::new(
                f64::from(linear_velocity.x),
                f64::from(linear_velocity.y),
                f64::from(linear_velocity.z),
            ),
            angular_velocity: core_space::WorldVec::new(
                f64::from(angular_velocity.x),
                f64::from(angular_velocity.y),
                f64::from(angular_velocity.z),
            ),
        });
    }
    obstacles.sort_by_key(|obstacle| obstacle.id);
    (poses, obstacles)
}

/// The configuration, refusing a solver count that does not fit the
/// controller's field: for validation and the services that refuse it.
fn character_config(
    value: NativeCharacterControllerConfig,
) -> Result<CharacterControllerConfig, CsharpEngineServicesError> {
    match character_config_saturating(value) {
        (config, None) => Ok(config),
        (_, Some((field, kind))) => Err(CsharpEngineServicesError::new(
            "CSHARP_CHARACTER_CONFIG",
            format!("{field} exceeded {kind}"),
        )),
    }
}

/// The configuration as a step reads it, with a solver count too large for
/// the controller's field saturated to the largest it holds (a count only
/// bounds a loop), and the first such count's field and type.
fn character_config_saturating(
    value: NativeCharacterControllerConfig,
) -> (
    CharacterControllerConfig,
    Option<(&'static str, &'static str)>,
) {
    let mut narrowed = None;
    let mut u8_field = |value: u32, field| {
        u8::try_from(value).unwrap_or_else(|_| {
            narrowed = narrowed.or(Some((field, "u8")));
            u8::MAX
        })
    };
    let mut config = CharacterControllerConfig::responsive_fps();
    config.shape.standing_height = value.shape.standing_height;
    config.shape.crouched_height = value.shape.crouched_height;
    config.shape.radius = value.shape.radius;
    config.shape.contact_skin = value.shape.contact_skin;
    config.shape.clearance_padding = value.shape.clearance_padding;
    config.ground.forward_speed = value.ground.forward_speed;
    config.ground.backward_speed = value.ground.backward_speed;
    config.ground.strafe_speed = value.ground.strafe_speed;
    config.ground.acceleration = value.ground.acceleration;
    config.ground.braking = value.ground.braking;
    config.ground.friction = value.ground.friction;
    config.ground.stop_speed = value.ground.stop_speed;
    config.ground.direction_change_multiplier = value.ground.direction_change_multiplier;
    config.air.maximum_speed = value.air.maximum_speed;
    config.air.acceleration = value.air.acceleration;
    config.air.braking = value.air.braking;
    config.air.wish_speed_cap = value.air.wish_speed_cap;
    config.air.lateral_control = value.air.lateral_control;
    config.air.drag = value.air.drag;
    config.vertical.gravity = value.vertical.gravity;
    config.vertical.terminal_rise_speed = value.vertical.terminal_rise_speed;
    config.vertical.terminal_fall_speed = value.vertical.terminal_fall_speed;
    config.vertical.jump_speed = value.vertical.jump_speed;
    config.vertical.grounded_downward_bias = value.vertical.grounded_downward_bias;
    config.jump.buffer_seconds = value.jump.buffer_seconds;
    config.jump.coyote_seconds = value.jump.coyote_seconds;
    config.jump.landing_lockout_seconds = value.jump.landing_lockout_seconds;
    config.jump.held_input_retriggers = value.jump.held_input_retriggers;
    config.surface.maximum_slope_radians = value.surface.maximum_slope_radians;
    config.surface.slope_hysteresis_radians = value.surface.slope_hysteresis_radians;
    config.surface.steep_slide_acceleration = value.surface.steep_slide_acceleration;
    config.surface.steep_slide_speed = value.surface.steep_slide_speed;
    config.surface.maximum_step_height = value.surface.maximum_step_height;
    config.surface.minimum_step_width = value.surface.minimum_step_width;
    config.surface.floor_snap_distance = value.surface.floor_snap_distance;
    config.surface.floor_snap_speed_limit = value.surface.floor_snap_speed_limit;
    config.surface.ledge_support_fraction = value.surface.ledge_support_fraction;
    config.recovery.maximum_distance = value.recovery.maximum_distance;
    config.recovery.maximum_speed = value.recovery.maximum_speed;
    config.recovery.normal_nudge = value.recovery.normal_nudge;
    config.recovery.unresolved_tolerance = value.recovery.unresolved_tolerance;
    config.platform.carry_translation = value.platform.carry_translation;
    config.platform.carry_rotation = value.platform.carry_rotation;
    config.platform.inherit_departure_velocity = value.platform.inherit_departure_velocity;
    config.platform.departure_velocity_factor = value.platform.departure_velocity_factor;
    config.platform.support_loss_grace_seconds = value.platform.support_loss_grace_seconds;
    config.platform.crush_tolerance = value.platform.crush_tolerance;
    config.external_motion.impulse_scale = value.external_motion.impulse_scale;
    config.external_motion.external_decay_per_second =
        value.external_motion.external_decay_per_second;
    config.external_motion.maximum_external_speed = value.external_motion.maximum_external_speed;
    config.external_motion.authored_mass = value.external_motion.authored_mass;
    config.external_motion.dynamic_impulse_factor = value.external_motion.dynamic_impulse_factor;
    config.external_motion.maximum_dynamic_impulse = value.external_motion.maximum_dynamic_impulse;
    config.solver.maximum_slide_planes =
        u8_field(value.solver.maximum_slide_planes, "maximumSlidePlanes");
    config.solver.maximum_cast_iterations = u8_field(
        value.solver.maximum_cast_iterations,
        "maximumCastIterations",
    );
    config.solver.maximum_recovery_passes = u8_field(
        value.solver.maximum_recovery_passes,
        "maximumRecoveryPasses",
    );
    config.solver.maximum_step_attempts =
        u8_field(value.solver.maximum_step_attempts, "maximumStepAttempts");
    let mut u16_field = |value: u32, field| {
        u16::try_from(value).unwrap_or_else(|_| {
            narrowed = narrowed.or(Some((field, "u16")));
            u16::MAX
        })
    };
    config.solver.maximum_contacts = u16_field(value.solver.maximum_contacts, "maximumContacts");
    config.solver.maximum_displacement_per_step = value.solver.maximum_displacement_per_step;
    config.solver.maximum_queries_per_step = u16_field(
        value.solver.maximum_queries_per_step,
        "maximumQueriesPerStep",
    );
    (config, narrowed)
}

fn native_character_config(value: CharacterControllerConfig) -> NativeCharacterControllerConfig {
    NativeCharacterControllerConfig {
        shape: NativeCharacterShapeConfig {
            standing_height: value.shape.standing_height,
            crouched_height: value.shape.crouched_height,
            radius: value.shape.radius,
            contact_skin: value.shape.contact_skin,
            clearance_padding: value.shape.clearance_padding,
        },
        ground: NativeCharacterGroundConfig {
            forward_speed: value.ground.forward_speed,
            backward_speed: value.ground.backward_speed,
            strafe_speed: value.ground.strafe_speed,
            acceleration: value.ground.acceleration,
            braking: value.ground.braking,
            friction: value.ground.friction,
            stop_speed: value.ground.stop_speed,
            direction_change_multiplier: value.ground.direction_change_multiplier,
        },
        air: NativeCharacterAirConfig {
            maximum_speed: value.air.maximum_speed,
            acceleration: value.air.acceleration,
            braking: value.air.braking,
            wish_speed_cap: value.air.wish_speed_cap,
            lateral_control: value.air.lateral_control,
            drag: value.air.drag,
        },
        vertical: NativeCharacterVerticalConfig {
            gravity: value.vertical.gravity,
            terminal_rise_speed: value.vertical.terminal_rise_speed,
            terminal_fall_speed: value.vertical.terminal_fall_speed,
            jump_speed: value.vertical.jump_speed,
            grounded_downward_bias: value.vertical.grounded_downward_bias,
        },
        jump: NativeCharacterJumpConfig {
            buffer_seconds: value.jump.buffer_seconds,
            coyote_seconds: value.jump.coyote_seconds,
            landing_lockout_seconds: value.jump.landing_lockout_seconds,
            held_input_retriggers: value.jump.held_input_retriggers,
        },
        surface: NativeCharacterSurfaceConfig {
            maximum_slope_radians: value.surface.maximum_slope_radians,
            slope_hysteresis_radians: value.surface.slope_hysteresis_radians,
            steep_slide_acceleration: value.surface.steep_slide_acceleration,
            steep_slide_speed: value.surface.steep_slide_speed,
            maximum_step_height: value.surface.maximum_step_height,
            minimum_step_width: value.surface.minimum_step_width,
            floor_snap_distance: value.surface.floor_snap_distance,
            floor_snap_speed_limit: value.surface.floor_snap_speed_limit,
            ledge_support_fraction: value.surface.ledge_support_fraction,
        },
        recovery: NativeCharacterRecoveryConfig {
            maximum_distance: value.recovery.maximum_distance,
            maximum_speed: value.recovery.maximum_speed,
            normal_nudge: value.recovery.normal_nudge,
            unresolved_tolerance: value.recovery.unresolved_tolerance,
        },
        platform: NativeCharacterPlatformConfig {
            carry_translation: value.platform.carry_translation,
            carry_rotation: value.platform.carry_rotation,
            inherit_departure_velocity: value.platform.inherit_departure_velocity,
            departure_velocity_factor: value.platform.departure_velocity_factor,
            support_loss_grace_seconds: value.platform.support_loss_grace_seconds,
            crush_tolerance: value.platform.crush_tolerance,
        },
        external_motion: NativeCharacterExternalMotionConfig {
            impulse_scale: value.external_motion.impulse_scale,
            external_decay_per_second: value.external_motion.external_decay_per_second,
            maximum_external_speed: value.external_motion.maximum_external_speed,
            authored_mass: value.external_motion.authored_mass,
            dynamic_impulse_factor: value.external_motion.dynamic_impulse_factor,
            maximum_dynamic_impulse: value.external_motion.maximum_dynamic_impulse,
        },
        solver: NativeCharacterSolverConfig {
            maximum_slide_planes: u32::from(value.solver.maximum_slide_planes),
            maximum_cast_iterations: u32::from(value.solver.maximum_cast_iterations),
            maximum_recovery_passes: u32::from(value.solver.maximum_recovery_passes),
            maximum_contacts: u32::from(value.solver.maximum_contacts),
            maximum_step_attempts: u32::from(value.solver.maximum_step_attempts),
            maximum_displacement_per_step: value.solver.maximum_displacement_per_step,
            maximum_queries_per_step: u32::from(value.solver.maximum_queries_per_step),
        },
    }
}

fn character_command(value: NativeCharacterControllerCommand) -> CharacterControllerCommand {
    CharacterControllerCommand {
        movement: engine_spatial::CharacterMovementRequest {
            mode: match value.movement.mode {
                NativeCharacterMovementMode::Walking => {
                    engine_spatial::CharacterMovementMode::Walking
                }
                NativeCharacterMovementMode::Swimming => {
                    engine_spatial::CharacterMovementMode::Swimming
                }
                NativeCharacterMovementMode::Climbing => {
                    engine_spatial::CharacterMovementMode::Climbing
                }
                NativeCharacterMovementMode::Flying => {
                    engine_spatial::CharacterMovementMode::Flying
                }
            },
            vertical_intent: value.movement.vertical_intent,
            speed: value.movement.speed,
            acceleration: value.movement.acceleration,
            drag: value.movement.drag,
            minimum: native_vec3_value(value.movement.minimum),
            maximum: native_vec3_value(value.movement.maximum),
            gravity_scale: value.movement.gravity_scale,
            buoyancy: value.movement.buoyancy,
            climb_reach: value.movement.climb_reach,
        },
        tether: None,
        planar_intent: Vec2::new(value.planar_intent.x, value.planar_intent.y),
        heading_yaw_radians: value.heading_yaw_radians,
        jump_pressed: value.jump_pressed,
        jump_held: value.jump_held,
        crouch_requested: value.crouch_requested,
        external_velocity: native_vec3_value(value.external_velocity),
        external_impulse: native_vec3_value(value.external_impulse),
        step_seconds: value.step_seconds,
        sequence: value.sequence,
    }
}

fn native_character_motion(value: CharacterMotionComponent) -> NativeCharacterMotion {
    NativeCharacterMotion {
        tether_attached: value.tether_attached,
        tether_id: value.tether_id,
        tether_length: value.tether_length,
        tether_taut: value.tether_taut,
        tether_anchor_id: value.tether_anchor_id,
        tether_anchor_point: native_vec3(value.tether_anchor_point),
        tether_local_anchor: native_vec3(value.tether_local_anchor),
        controlled_velocity: native_vec3(value.controlled_velocity),
        external_velocity: native_vec3(value.external_velocity),
        grounded: value.grounded,
        stance: match value.stance {
            CharacterStance::Standing => NativeCharacterStance::Standing,
            CharacterStance::Crouched => NativeCharacterStance::Crouched,
        },
        jump_buffer_remaining: value.jump_buffer_remaining,
        coyote_remaining: value.coyote_remaining,
        landing_lockout_remaining: value.landing_lockout_remaining,
        support_entity_present: value.support_entity.is_some(),
        support_entity: value.support_entity.map_or(0, EntityId::raw),
        support_local_anchor: native_vec3(value.support_local_anchor),
        support_previous_translation: native_vec3(value.support_previous_translation),
        support_previous_rotation: native_quat(value.support_previous_rotation),
        support_point_velocity: native_vec3(value.support_point_velocity),
        fall_origin_y: value.fall_origin_y,
        peak_y: value.peak_y,
        last_command_sequence: value.last_command_sequence,
        collision_world_hash: value.collision_world_hash,
    }
}

fn native_character_source(
    source: CharacterCollisionSource,
    mesh_entities: &BTreeMap<u64, u64>,
) -> (
    NativeCharacterCollisionSourceKind,
    u64,
    u64,
    u64,
    i64,
    i64,
    i64,
) {
    match source {
        CharacterCollisionSource::VoxelChunk(chunk) => (
            NativeCharacterCollisionSourceKind::VoxelChunk,
            0,
            0,
            0,
            chunk.x,
            chunk.y,
            chunk.z,
        ),
        CharacterCollisionSource::StaticMesh { instance, asset } => {
            mesh_entities.get(&instance.0).map_or(
                (
                    NativeCharacterCollisionSourceKind::StaticMesh,
                    0,
                    instance.0,
                    asset.0,
                    0,
                    0,
                    0,
                ),
                |entity| {
                    (
                        NativeCharacterCollisionSourceKind::ActiveEntity,
                        *entity,
                        instance.0,
                        asset.0,
                        0,
                        0,
                        0,
                    )
                },
            )
        }
        CharacterCollisionSource::ActiveEntity(entity) => (
            NativeCharacterCollisionSourceKind::ActiveEntity,
            entity,
            0,
            0,
            0,
            0,
            0,
        ),
    }
}

fn native_character_block_flags(mask: u32) -> NativeCharacterBlockFlags {
    match mask {
        0 => NativeCharacterBlockFlags::None,
        1 => NativeCharacterBlockFlags::Wall,
        2 => NativeCharacterBlockFlags::Ceiling,
        3 => NativeCharacterBlockFlags::WallCeiling,
        4 => NativeCharacterBlockFlags::SteepSlope,
        5 => NativeCharacterBlockFlags::WallSteepSlope,
        6 => NativeCharacterBlockFlags::CeilingSteepSlope,
        7 => NativeCharacterBlockFlags::WallCeilingSteepSlope,
        8 => NativeCharacterBlockFlags::StartSolid,
        9 => NativeCharacterBlockFlags::WallStartSolid,
        10 => NativeCharacterBlockFlags::CeilingStartSolid,
        11 => NativeCharacterBlockFlags::WallCeilingStartSolid,
        12 => NativeCharacterBlockFlags::SteepSlopeStartSolid,
        13 => NativeCharacterBlockFlags::WallSteepSlopeStartSolid,
        14 => NativeCharacterBlockFlags::CeilingSteepSlopeStartSolid,
        15 => NativeCharacterBlockFlags::WallCeilingSteepSlopeStartSolid,
        16 => NativeCharacterBlockFlags::SolverBudget,
        17 => NativeCharacterBlockFlags::WallSolverBudget,
        18 => NativeCharacterBlockFlags::CeilingSolverBudget,
        19 => NativeCharacterBlockFlags::WallCeilingSolverBudget,
        20 => NativeCharacterBlockFlags::SteepSlopeSolverBudget,
        21 => NativeCharacterBlockFlags::WallSteepSlopeSolverBudget,
        22 => NativeCharacterBlockFlags::CeilingSteepSlopeSolverBudget,
        23 => NativeCharacterBlockFlags::WallCeilingSteepSlopeSolverBudget,
        24 => NativeCharacterBlockFlags::StartSolidSolverBudget,
        25 => NativeCharacterBlockFlags::WallStartSolidSolverBudget,
        26 => NativeCharacterBlockFlags::CeilingStartSolidSolverBudget,
        27 => NativeCharacterBlockFlags::WallCeilingStartSolidSolverBudget,
        28 => NativeCharacterBlockFlags::SteepSlopeStartSolidSolverBudget,
        29 => NativeCharacterBlockFlags::WallSteepSlopeStartSolidSolverBudget,
        30 => NativeCharacterBlockFlags::CeilingSteepSlopeStartSolidSolverBudget,
        31 => NativeCharacterBlockFlags::WallCeilingSteepSlopeStartSolidSolverBudget,
        _ => unreachable!("character block mask only contains five owner bits"),
    }
}

fn native_character_contact(
    value: CharacterContactFact,
    mesh_entities: &BTreeMap<u64, u64>,
) -> NativeCharacterContact {
    let (
        source_kind,
        source_entity,
        source_instance,
        source_asset,
        source_voxel_x,
        source_voxel_y,
        source_voxel_z,
    ) = native_character_source(value.source, mesh_entities);
    NativeCharacterContact {
        present: true,
        kind: match value.kind {
            CharacterContactKind::Ground => NativeCharacterContactKind::Ground,
            CharacterContactKind::SteepSlope => NativeCharacterContactKind::SteepSlope,
            CharacterContactKind::Wall => NativeCharacterContactKind::Wall,
            CharacterContactKind::Ceiling => NativeCharacterContactKind::Ceiling,
        },
        start_solid: value.start_solid,
        point: native_vec3(value.point),
        normal: native_vec3(value.normal),
        time_of_impact: value.time_of_impact,
        source_kind,
        source_entity,
        source_instance,
        source_asset,
        source_voxel_x,
        source_voxel_y,
        source_voxel_z,
    }
}

fn native_character_ground(
    value: CharacterGroundFact,
    mesh_entities: &BTreeMap<u64, u64>,
) -> NativeCharacterGround {
    let (
        source_kind,
        source_entity,
        source_instance,
        source_asset,
        source_voxel_x,
        source_voxel_y,
        source_voxel_z,
    ) = native_character_source(value.source, mesh_entities);
    NativeCharacterGround {
        present: true,
        point: native_vec3(value.point),
        normal: native_vec3(value.normal),
        snapped_distance: value.snapped_distance,
        source_kind,
        source_entity,
        source_instance,
        source_asset,
        source_voxel_x,
        source_voxel_y,
        source_voxel_z,
    }
}

fn native_character_receipt(
    receipt: &engine_spatial::CharacterControllerReceipt,
    mesh_entities: &BTreeMap<u64, u64>,
) -> NativeCharacterStepReceipt {
    let contact = receipt
        .contacts
        .first()
        .copied()
        .map(|contact| native_character_contact(contact, mesh_entities))
        .unwrap_or_default();
    let ground = receipt
        .ground
        .map(|ground| native_character_ground(ground, mesh_entities))
        .unwrap_or_default();
    let floor_probe = receipt
        .floor_probe
        .map(|probe| NativeCharacterFloorProbe {
            present: true,
            rejected_hit: probe
                .rejected_hit
                .map(|contact| native_character_contact(contact, mesh_entities))
                .unwrap_or_default(),
            accepted_support: probe
                .accepted_support
                .map(|ground| native_character_ground(ground, mesh_entities))
                .unwrap_or_default(),
        })
        .unwrap_or_default();
    let stance = NativeCharacterStanceFact {
        requested: match receipt.stance.requested {
            CharacterStance::Standing => NativeCharacterStance::Standing,
            CharacterStance::Crouched => NativeCharacterStance::Crouched,
        },
        accepted: match receipt.stance.accepted {
            CharacterStance::Standing => NativeCharacterStance::Standing,
            CharacterStance::Crouched => NativeCharacterStance::Crouched,
        },
        blocked: receipt.stance.blocked,
    };
    let step = receipt
        .step
        .map(|value| NativeCharacterStep {
            present: true,
            attempted: value.attempted,
            accepted: value.accepted,
            rise: value.rise,
        })
        .unwrap_or_default();
    let platform = receipt
        .platform
        .map(|value| NativeCharacterPlatform {
            present: true,
            entity: value.entity.raw(),
            carried_displacement: native_vec3(value.carried_displacement),
            point_velocity: native_vec3(value.point_velocity),
            departed: value.departed,
        })
        .unwrap_or_default();
    let block_mask = receipt.blocks.iter().fold(0u32, |mask, block| {
        mask | match block {
            engine_spatial::CharacterBlockKind::Wall => 1,
            engine_spatial::CharacterBlockKind::Ceiling => 2,
            engine_spatial::CharacterBlockKind::SteepSlope => 4,
            engine_spatial::CharacterBlockKind::StartSolid => 8,
            engine_spatial::CharacterBlockKind::SolverBudget => 16,
        }
    });
    NativeCharacterStepReceipt {
        movement: NativeCharacterMovementFact {
            mode: match receipt.movement.mode {
                engine_spatial::CharacterMovementMode::Walking => {
                    NativeCharacterMovementMode::Walking
                }
                engine_spatial::CharacterMovementMode::Swimming => {
                    NativeCharacterMovementMode::Swimming
                }
                engine_spatial::CharacterMovementMode::Climbing => {
                    NativeCharacterMovementMode::Climbing
                }
                engine_spatial::CharacterMovementMode::Flying => {
                    NativeCharacterMovementMode::Flying
                }
            },
            immersion: receipt.movement.immersion,
            head_submerged: receipt.movement.head_submerged,
            climb_attached: receipt.movement.climb_attached,
            climb_at_bottom: receipt.movement.climb_at_bottom,
            climb_at_top: receipt.movement.climb_at_top,
        },
        tether: native_character_tether_fact(receipt.tether),
        generation: receipt.generation,
        // The product owns its character's identity; the proposal's own is
        // call-local and not reported.
        entity: 0,
        command_sequence: receipt.command_sequence,
        transform_before: NativeTransform {
            translation: native_vec3(receipt.transform_before.translation),
            rotation: native_quat(receipt.transform_before.rotation),
            scale: native_vec3(receipt.transform_before.scale),
        },
        transform: NativeTransform {
            translation: native_vec3(receipt.transform_after.translation),
            rotation: native_quat(receipt.transform_after.rotation),
            scale: native_vec3(receipt.transform_after.scale),
        },
        motion: native_character_motion(receipt.motion_after),
        wish_velocity: native_vec3(receipt.wish_velocity),
        displacement: native_vec3(receipt.displacement),
        contact,
        ground,
        floor_probe,
        stance,
        step,
        platform,
        block_flags: native_character_block_flags(block_mask),
        contact_count: receipt.contacts.len() as u32,
        cast_count: receipt.cast_count as u32,
        recovery_passes: receipt.recovery_passes as u32,
        recovery_distance: receipt.recovery_distance,
    }
}

fn native_entity_transform(value: NativeTransform) -> EntityTransform {
    EntityTransform {
        translation: native_vec3_value(value.translation),
        rotation: native_quat_value(value.rotation),
        scale: native_vec3_value(value.scale),
    }
}

unsafe extern "C" fn create_spatial_session(
    context: *mut c_void,
    config: NativeSpatialSessionConfig,
    handle: *mut NativeSpatialSessionHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || handle.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.create(config) {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn destroy_spatial_session(
    context: *mut c_void,
    handle: NativeSpatialSessionHandle,
) -> i32 {
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    if bridge.sessions.remove(&handle.value).is_some() {
        bridge
            .prepared_world_origins
            .retain(|_, prepared| prepared.session != handle.value);
        bridge
            .collision_source
            .scenes
            .borrow_mut()
            .remove(&handle.value);
        bridge
            .collision_source
            .airs
            .borrow_mut()
            .remove(&handle.value);
        bridge
            .collision_source
            .origins
            .borrow_mut()
            .remove(&handle.value);
        ABI_OK
    } else {
        0
    }
}

unsafe extern "C" fn replace_spatial_collision(
    context: *mut c_void,
    request: *const NativeCollisionReplaceRequest,
    receipt: *mut NativeCollisionReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    crate::operation_diagnostics::clear_receipt(error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.replace_collision(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => {
            bridge.operation_diagnostics.retain(&refusal, error);
            0
        }
    }
}

unsafe extern "C" fn apply_collision_residency(
    context: *mut c_void,
    request: *const NativeCollisionResidencyRequest,
    receipt: *mut NativeCollisionReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    crate::operation_diagnostics::clear_receipt(error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.apply_collision_residency(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => {
            bridge.operation_diagnostics.retain(&refusal, error);
            0
        }
    }
}

unsafe extern "C" fn read_collision_residency(
    context: *mut c_void,
    request: NativeCollisionResidencyReadRequest,
    output: *mut NativeCollisionResidencyReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    crate::operation_diagnostics::clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.read_collision_residency(request) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => {
            bridge.operation_diagnostics.retain(&refusal, error);
            0
        }
    }
}

unsafe extern "C" fn replace_spatial_content_artifact(
    context: *mut c_void,
    request: *const NativeSpatialContentArtifactReplaceRequest,
    output: *mut NativeSpatialContentArtifactReplaceReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    // SAFETY: the caller supplies a writable receipt for this direct call.
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.replace_content_artifact(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(error) => {
            let diagnostic = SpatialTriggerDiagnosticValue {
                code: error.code().to_owned(),
                message: error.detail().to_owned(),
                source: String::new(),
            };
            bridge.retain_spatial_operation_diagnostic(&[diagnostic], receipt);
            0
        }
    }
}

unsafe extern "C" fn apply_spatial_content_artifact_residency(
    context: *mut c_void,
    request: *const NativeSpatialContentArtifactResidencyRequest,
    output: *mut NativeSpatialContentArtifactResidencyReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.apply_content_artifact_residency(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn read_spatial_content_artifact(
    context: *mut c_void,
    request: NativeSpatialContentArtifactReadRequest,
    readout: *mut NativeSpatialContentArtifactReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.read_content_artifact(request) {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn replace_spatial_navigation(
    context: *mut c_void,
    request: *const NativeNavigationReplaceRequest,
    receipt: *mut NativeNavigationReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.replace_navigation(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn replace_spatial_voxel_navigation(
    context: *mut c_void,
    request: *const NativeNavigationVoxelReplaceRequest,
    receipt: *mut NativeNavigationReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .replace_voxel_navigation(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn replace_spatial_collision_navigation(
    context: *mut c_void,
    request: *const NativeCollisionNavigationReplaceRequest,
    receipt: *mut NativeCollisionNavigationReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .replace_collision_navigation(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn read_spatial_collision_navigation(
    context: *mut c_void,
    request: NativeCollisionNavigationReadRequest,
    output: *mut NativeCollisionNavigationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.read_collision_navigation(request)
    {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn replace_spatial_navigation_traversal(
    context: *mut c_void,
    request: *const NativeNavigationTraversalReplaceRequest,
    receipt: *mut NativeNavigationTraversalReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .replace_navigation_traversal(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn clear_spatial_navigation_traversal(
    context: *mut c_void,
    request: NativeNavigationTraversalClearRequest,
    receipt: *mut NativeNavigationTraversalReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .clear_navigation_traversal(request)
    {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn replace_spatial_volumetric_navigation_traversal(
    context: *mut c_void,
    request: *const NativeNavigationVolumetricTraversalReplaceRequest,
    receipt: *mut NativeNavigationVolumetricTraversalReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .replace_volumetric_navigation_traversal(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn clear_spatial_volumetric_navigation_traversal(
    context: *mut c_void,
    request: NativeNavigationVolumetricTraversalClearRequest,
    receipt: *mut NativeNavigationVolumetricTraversalReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .clear_volumetric_navigation_traversal(request)
    {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn read_navigation_grids(
    context: *mut c_void,
    request: NativeNavigationGridsRequest,
    result: *mut NativeNavigationGridsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || result.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.read_navigation_grids(request) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn read_navigation_projection(
    context: *mut c_void,
    request: NativeNavigationProjectionReadRequest,
    readout: *mut NativeNavigationProjectionReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .read_navigation_projection(request)
    {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn request_navigation_path(
    context: *mut c_void,
    request: NativeNavigationPathRequest,
    readout: *mut NativeNavigationPathResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.request_navigation_path(request) {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn request_weighted_navigation_path(
    context: *mut c_void,
    request: NativeNavigationWeightedPathRequest,
    readout: *mut NativeNavigationWeightedPathResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .request_weighted_navigation_path(request)
    {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn request_volumetric_navigation_path(
    context: *mut c_void,
    request: NativeNavigationVolumetricPathRequest,
    readout: *mut NativeNavigationPathResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .request_volumetric_navigation_path(request)
    {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn request_weighted_volumetric_navigation_path(
    context: *mut c_void,
    request: NativeNavigationVolumetricWeightedPathRequest,
    readout: *mut NativeNavigationVolumetricWeightedPathResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .request_weighted_volumetric_navigation_path(request)
    {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn clear_navigation(
    context: *mut c_void,
    request: NativeNavigationClearRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.clear_navigation(request) {
        Ok(()) => ABI_OK,
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn propose_character_step(
    context: *mut c_void,
    request: *const NativeCharacterStepRequest,
    receipt: *mut NativeCharacterStepReceipt,
    error_receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if error_receipt.is_null() {
        return 0;
    }
    unsafe { *error_receipt = std::mem::zeroed() };
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    let request = unsafe { *request };
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    let started = Instant::now();
    let result = bridge.propose_character(request);
    let duration_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    let cast_count = result
        .as_ref()
        .map_or(0, |receipt| u64::from(receipt.cast_count));
    let query_stats = bridge.take_character_query_stats();
    bridge.record_character_step_attribution(duration_us, cast_count, query_stats);
    match result {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(error) => {
            retain_character_validation_error(
                bridge,
                &SpatialCharacterValidationError::Service(error),
                error_receipt,
            );
            0
        }
    }
}

unsafe extern "C" fn capture_character_continuation(
    context: *mut c_void,
    request: NativeCharacterContinuationCaptureRequest,
    checkpoint: *mut NativeCharacterContinuationCheckpoint,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || checkpoint.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .capture_character_continuation(request)
    {
        Ok(value) => {
            unsafe { *checkpoint = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn default_character_controller_config(
    context: *mut c_void,
    config: *mut NativeCharacterControllerConfig,
) -> i32 {
    if context.is_null() || config.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    unsafe { *config = bridge.default_character_controller_config() };
    ABI_OK
}

unsafe extern "C" fn validate_character_controller_config(
    context: *mut c_void,
    config: *const NativeCharacterControllerConfig,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    // SAFETY: the receipt is borrowed for this direct call and starts without
    // a retained diagnostic on every observable path.
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || config.is_null() {
        return 0;
    }
    // SAFETY: context and config are borrowed only for this direct callback.
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.validate_character_controller_config(unsafe { *config }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            retain_character_validation_error(bridge, &error, receipt);
            0
        }
    }
}

unsafe extern "C" fn validate_character_controller_command(
    context: *mut c_void,
    request: *const NativeCharacterControllerValidationRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    // SAFETY: the receipt is borrowed for this direct call and starts without
    // a retained diagnostic on every observable path.
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || request.is_null() {
        return 0;
    }
    // SAFETY: context and request are borrowed only for this direct callback.
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.validate_character_controller_command(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            retain_character_validation_error(bridge, &error, receipt);
            0
        }
    }
}

fn retain_character_validation_error(
    bridge: &mut RuntimeSpatialBridge,
    error: &SpatialCharacterValidationError,
    receipt: *mut NativeOperationErrorReceipt,
) {
    bridge.retain_character_validation_diagnostic(error, receipt);
}

unsafe extern "C" fn read_character_controller(
    context: *mut c_void,
    request: NativeCharacterControllerReadRequest,
    result: *mut NativeCharacterControllerResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || result.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.read_character_controller(request)
    {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn evaluate_navigation_step(
    context: *mut c_void,
    request: NativeNavigationStepRequest,
    receipt: *mut NativeNavigationStepResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || receipt.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.evaluate_navigation(request) {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn read_projection(
    context: *mut c_void,
    request: NativeSpatialProjectionReadRequest,
    readout: *mut NativeSpatialProjectionReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.read_projection(request) {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn contains_point(
    context: *mut c_void,
    request: NativeSpatialContainsPointRequest,
    receipt: *mut NativeSpatialQueryReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.contains_point(request) {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

macro_rules! spatial_request_with_output {
    ($name:ident, $method:ident, $request:ty, $output:ty) => {
        unsafe extern "C" fn $name(
            context: *mut c_void,
            request: *const $request,
            output: *mut $output,
        ) -> i32 {
            if context.is_null() || request.is_null() || output.is_null() {
                return 0;
            }
            match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
                .$method(unsafe { &*request })
            {
                Ok(value) => {
                    unsafe { *output = value };
                    ABI_OK
                }
                Err(_) => 0,
            }
        }
    };
}

spatial_request_with_output!(
    cast_ray,
    cast_ray,
    NativeSpatialRaycastRequest,
    NativeSpatialHit
);
spatial_request_with_output!(
    cast_segment,
    cast_segment,
    NativeSpatialSegmentCastRequest,
    NativeSpatialHit
);
spatial_request_with_output!(
    overlap_aabb,
    overlap_aabb,
    NativeSpatialAabbQueryRequest,
    NativeSpatialQueryReceipt
);
spatial_request_with_output!(
    sweep_aabb,
    sweep_aabb,
    NativeSpatialAabbQueryRequest,
    NativeSpatialQueryReceipt
);
spatial_request_with_output!(
    cast_capsule,
    cast_capsule,
    NativeSpatialCapsuleQueryRequest,
    NativeSpatialHit
);
spatial_request_with_output!(
    overlap_capsule,
    overlap_capsule,
    NativeSpatialCapsuleQueryRequest,
    NativeSpatialHit
);
unsafe extern "C" fn pick_voxel(
    context: *mut c_void,
    request: NativeSpatialPickRequest,
    hit: *mut NativeSpatialHit,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || hit.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.pick_voxel(request) {
        Ok(value) => {
            unsafe { *hit = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn register_trigger(
    context: *mut c_void,
    request: *const NativeSpatialTriggerRegisterRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    // SAFETY: the receipt is borrowed for this direct call and starts without
    // a retained diagnostic on every observable path.
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || request.is_null() {
        return 0;
    }
    // SAFETY: bridge context and request are retained for this callback only.
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.register_trigger(unsafe { &*request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            retain_trigger_operation_error(bridge, &error, receipt);
            0
        }
    }
}

unsafe extern "C" fn reconcile_triggers(
    context: *mut c_void,
    request: *const NativeSpatialTriggerReconcileRequest,
    output: *mut NativeSpatialTriggerReconcileResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    // SAFETY: the receipt is borrowed for this direct call and starts without
    // a retained diagnostic on every observable path.
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    // SAFETY: bridge context/request/output are retained for this callback only.
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.reconcile_triggers(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(error) => {
            retain_trigger_operation_error(bridge, &error, receipt);
            0
        }
    }
}

unsafe extern "C" fn set_trigger_active(
    context: *mut c_void,
    request: *const NativeSpatialTriggerSetActiveRequest,
    output: *mut NativeSpatialTriggerLifecycleResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.set_trigger_active(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(error) => {
            retain_trigger_operation_error(bridge, &error, receipt);
            0
        }
    }
}

unsafe extern "C" fn restore_triggers(
    context: *mut c_void,
    request: *const NativeSpatialTriggerRestoreRequest,
    output: *mut NativeSpatialTriggerRestoreReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    match bridge.restore_triggers(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(error) => {
            retain_trigger_operation_error(bridge, &error, receipt);
            0
        }
    }
}

fn retain_trigger_operation_error(
    bridge: &mut RuntimeSpatialBridge,
    error: &SpatialTriggerOperationError,
    receipt: *mut NativeOperationErrorReceipt,
) {
    bridge.retain_trigger_operation_diagnostic(error, receipt);
}

unsafe extern "C" fn read_trigger(
    context: *mut c_void,
    request: NativeSpatialTriggerReadRequest,
    result: *mut NativeSpatialTriggerReadResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || result.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }.read_trigger(request) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn query_triggers_at_points(
    context: *mut c_void,
    request: *const NativeSpatialTriggerPointQueryRequest,
    result: *mut NativeSpatialTriggerPointQueryResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeSpatialBridge>() }
        .query_triggers_at_points(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

pub(crate) fn api(bridge: &mut RuntimeSpatialBridge) -> NativeSpatialApi {
    NativeSpatialApi {
        context: (bridge as *mut RuntimeSpatialBridge).cast(),
        create_session: create_spatial_session,
        destroy_session: destroy_spatial_session,
        replace_collision: replace_spatial_collision,
        apply_collision_residency,
        read_collision_residency,
        create_heightfield_collider: heightfield_collider::create,
        destroy_heightfield_collider: heightfield_collider::destroy,
        set_heightfield_collider_focuses: heightfield_collider::set_focuses,
        read_heightfield_collider_requests: heightfield_collider::read_requests,
        commit_heightfield_collider_tile: heightfield_collider::commit_tile,
        invalidate_heightfield_collider: heightfield_collider::invalidate,
        read_heightfield_collider: heightfield_collider::read,
        replace_content_artifact: replace_spatial_content_artifact,
        read_content_artifact: read_spatial_content_artifact,
        apply_content_artifact_residency: apply_spatial_content_artifact_residency,
        replace_navigation: replace_spatial_navigation,
        replace_voxel_navigation: replace_spatial_voxel_navigation,
        replace_collision_navigation: replace_spatial_collision_navigation,
        read_collision_navigation: read_spatial_collision_navigation,
        replace_navigation_traversal: replace_spatial_navigation_traversal,
        clear_navigation_traversal: clear_spatial_navigation_traversal,
        replace_volumetric_navigation_traversal: replace_spatial_volumetric_navigation_traversal,
        clear_volumetric_navigation_traversal: clear_spatial_volumetric_navigation_traversal,
        read_navigation_projection,
        read_navigation_grids,
        read_map: inspection::read_map,
        default_collision_navigation_config: collision_navigation::default_config,
        explain_collision_navigation_column: collision_navigation::explain_column,
        explain_collision_navigation_edge: collision_navigation::explain_edge,
        request_navigation_path,
        request_weighted_navigation_path,
        request_weighted_volumetric_navigation_path,
        request_volumetric_navigation_path,
        clear_navigation,
        default_character_controller_config,
        validate_character_controller_config,
        validate_character_controller_command,
        propose_character_step,
        capture_character_continuation,
        read_character_controller,
        default_crawler_config: crawler::default_config,
        propose_crawler_step: crawler::propose_step,
        default_surface_navigation_config: surface_navigation::default_config,
        replace_surface_navigation: surface_navigation::replace,
        read_surface_navigation: surface_navigation::read,
        request_surface_navigation_path: surface_navigation::request_path,
        explain_surface_navigation_cell: surface_navigation::explain_cell,
        explain_surface_navigation_edge: surface_navigation::explain_edge,
        evaluate_navigation_step,
        read_projection,
        contains_point,
        cast_ray,
        cast_segment,
        overlap_aabb,
        sweep_aabb,
        cast_capsule,
        overlap_capsule,
        pick_voxel,
        register_trigger,
        reconcile_triggers,
        set_trigger_active,
        restore_triggers,
        read_trigger,
        query_triggers_at_points,
        overlap_contacts: contacts::overlap_contacts,
        sweep_contacts: contacts::sweep_contacts,
        read_collision_geometry: collision_geometry::read_collision_geometry,
    }
}

fn parse_spatial_content_artifact(
    path: &str,
    bytes: &[u8],
    diagnostics: Option<&RuntimeDiagnosticsSink>,
) -> Result<SpatialContentArtifact, CsharpEngineServicesError> {
    let artifact: SpatialContentArtifact = if bytes.starts_with(artifact_binary::MAGIC) {
        artifact_binary::decode(bytes).map_err(|error| {
            spatial_error(
                "CSHARP_SPATIAL_CONTENT_SCHEMA",
                format!("spatial artifact '{path}' was not a valid binary artifact: {error}"),
            )
        })?
    } else {
        serde_json::from_slice(bytes).map_err(|error| {
            spatial_error(
                "CSHARP_SPATIAL_CONTENT_SCHEMA",
                format!("spatial artifact '{path}' was not canonical schema JSON: {error}"),
            )
        })?
    };
    let versions = (
        artifact.schema_version,
        artifact.navigation.config.schema_version,
    );
    if versions != (1, 1) {
        if let Some(sink) = diagnostics {
            // A warning must not fail the admission it describes.
            let _ = sink.publish(RuntimeDiagnosticEvent::new(
                RuntimeDiagnosticSeverity::Warning,
                RuntimeDiagnosticDisposition::Accepted,
                "spatial",
                "CSHARP_SPATIAL_CONTENT_SCHEMA",
                format!(
                    "spatial artifact '{path}' states schema version {} and navigation config \
                     schema version {}; it is read as version 1",
                    versions.0, versions.1
                ),
            ));
        }
    }
    // Navigation divides positions by the level quantum; the cell size is
    // the navigation grid's, which refuses an unusable one.
    let level_quantum = artifact.navigation.config.level_quantum;
    if !level_quantum.is_finite() || level_quantum <= 0.0 {
        return Err(spatial_error(
            "CSHARP_SPATIAL_CONTENT_NAVIGATION",
            "navigation level quantum was not positive",
        ));
    }
    Ok(artifact)
}

/// The rotation `turns` quarter turns about +Y, as a quaternion.
fn quarter_turn_rotation(turns: u8) -> [f64; 4] {
    let half = f64::from(turns) * std::f64::consts::FRAC_PI_4;
    [0.0, half.sin(), 0.0, half.cos()]
}

/// The cell `[column, row]` of an artifact turned `turns` quarter turns about
/// +Y around its origin, where a quarter turn takes (x, z) to (z, -x).
fn quarter_turned_cell([column, row]: [i64; 2], turns: u8) -> [i64; 2] {
    match turns {
        1 => [row, -column - 1],
        2 => [-column - 1, -row - 1],
        3 => [-row - 1, column],
        _ => [column, row],
    }
}

/// The continuous center of a cell turned `turns` quarter turns about +Y.
/// This is the same transform as [`quarter_turned_cell`] without the integer
/// cell-boundary adjustment, so authored navigation and collision agree when a
/// placement also carries a fractional translation.
fn quarter_turned_point([x, z]: [f64; 2], turns: u8) -> [f64; 2] {
    match turns {
        1 => [z, -x],
        2 => [-x, -z],
        3 => [-z, x],
        _ => [x, z],
    }
}

/// An artifact's walkable cells and their support heights.
fn content_navigation_cells(navigation: &SpatialContentNavigation) -> ContentNavigationCells {
    ContentNavigationCells {
        cell_size: navigation.config.cell_size,
        level_quantum: navigation.config.level_quantum,
        cells: navigation
            .cells
            .iter()
            .filter(|cell| cell.walkable)
            .map(|cell| {
                (
                    VoxelCoord::new(cell.column, cell.level, cell.row),
                    cell.support_height,
                )
            })
            .collect(),
    }
}

/// Whether a collision instance still uses `asset` after a residency delta
/// that removes or replaces the `replaced` instances and upserts `instances`.
fn asset_used_after(
    projection: &engine_spatial::StaticMeshCollisionProjection,
    asset: StaticMeshAssetId,
    replaced: &BTreeSet<StaticMeshInstanceId>,
    instances: &[StaticMeshColliderInstance],
) -> bool {
    projection
        .asset_users(asset)
        .any(|id| !replaced.contains(&id))
        || instances.iter().any(|instance| instance.asset == asset)
}

/// Admitted spatial content by `ContentIdentity::key` (the SHA-256 staging
/// or an inventory stated, or a supplied body's counted id) while a session
/// uses it,
/// shared with the workers that admit deferred placements.
type AdmittedContentCache = Arc<Mutex<ContentAdmissions>>;

#[derive(Default)]
struct ContentAdmissions {
    admitted: BTreeMap<crate::content::ContentKey, Weak<AdmittedSpatialContent>>,
    /// How many collider asset ids admissions have taken. Ids count down
    /// from `u64::MAX`, the top of the range the digest-derived ids spread
    /// over, away from the ids products choose for their own assets.
    assets_taken: u64,
}

/// The admitted form of a spatial content artifact, parsed the first time a
/// session uses that content and shared while any session does.
fn admit_content(
    cache: &Mutex<ContentAdmissions>,
    content: &crate::content::RetainedContent,
    diagnostics: Option<&RuntimeDiagnosticsSink>,
) -> Result<Arc<AdmittedSpatialContent>, CsharpEngineServicesError> {
    let key = content.identity.key();
    let cached = || {
        cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .admitted
            .get(&key)
            .and_then(Weak::upgrade)
    };
    if let Some(admitted) = cached() {
        return Ok(admitted);
    }
    let artifact = parse_spatial_content_artifact(&content.path, &content.bytes, diagnostics)?;
    let asset_id = {
        let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
        let id = StaticMeshAssetId(u64::MAX - cache.assets_taken);
        cache.assets_taken += 1;
        id
    };
    let navigation = content_navigation_cells(&artifact.navigation);
    let positions = artifact.collision.positions;
    let collision = (!positions.is_empty())
        .then(|| {
            StaticMeshColliderAsset::new(asset_id, positions, artifact.collision.triangles).map_err(
                |error| {
                    CsharpEngineServicesError::new(
                        "CSHARP_SPATIAL_CONTENT_COLLISION",
                        format!("{error:?}"),
                    )
                },
            )
        })
        .transpose()?;
    let admitted = Arc::new(AdmittedSpatialContent {
        path: content.path.clone(),
        asset_id,
        collision,
        navigation,
    });
    let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
    // A worker may have admitted the same content meanwhile.
    if let Some(admitted) = cache.admitted.get(&key).and_then(Weak::upgrade) {
        return Ok(admitted);
    }
    cache
        .admitted
        .retain(|_, admitted| admitted.strong_count() > 0);
    cache.admitted.insert(key, Arc::downgrade(&admitted));
    Ok(admitted)
}

/// A placement as the product asked for it, its artifact read but not yet
/// admitted.
struct ContentArrival {
    id: u64,
    content: crate::content::RetainedContent,
    offset: [i64; 3],
    turns: u8,
    translation: [f64; 3],
}

impl ContentArrival {
    fn admit(
        self,
        cache: &Mutex<ContentAdmissions>,
        diagnostics: Option<&RuntimeDiagnosticsSink>,
    ) -> Result<(u64, PlacedContentArtifact), CsharpEngineServicesError> {
        Ok((
            self.id,
            PlacedContentArtifact {
                content: admit_content(cache, &self.content, diagnostics)?,
                offset: self.offset,
                turns: self.turns,
                translation: self.translation,
            },
        ))
    }
}

/// The navigation settings of a content residency request.
#[derive(Clone, Copy)]
struct ContentNavigationConfig {
    grid_id: u64,
    chunk_size: u32,
    max_step_cells: u8,
}

/// A deferred content residency request as the product made it.
pub(crate) struct ContentBatch {
    arrivals: Vec<ContentArrival>,
    removed: Vec<u64>,
    config: ContentNavigationConfig,
    cache: AdmittedContentCache,
    /// Where an artifact's admission warns, from the worker.
    diagnostics: Option<RuntimeDiagnosticsSink>,
}

impl ContentBatch {
    /// The ids it places.
    pub(crate) fn placing(&self) -> Vec<u64> {
        self.arrivals.iter().map(|arrival| arrival.id).collect()
    }
}

/// A content residency change planned against the composition and static
/// collision it starts from.
struct ContentResidencyPlan {
    grid: VoxelGridSpec,
    arriving: BTreeMap<u64, PlacedContentArtifact>,
    /// Placements removed or replaced by an arriving id.
    leaving: BTreeSet<u64>,
    collision: StaticMeshResidencyPlan,
    /// The navigation cells taken out and put in.
    cells: usize,
}

/// Plan placing `arrivals` and removing `removed` in `composition`, whose
/// navigation grid's zero corner is at `grid_origin`, with the static
/// collision `projection`. Removals apply first; an arriving id replaces the
/// placement or collision instance it named, and the last of an id wins.
fn plan_content_residency(
    composition: &SpatialContentComposition,
    grid_origin: [f64; 3],
    arrivals: Vec<(u64, PlacedContentArtifact)>,
    removed: &[u64],
    config: ContentNavigationConfig,
    projection: &engine_spatial::StaticMeshCollisionProjection,
) -> Result<ContentResidencyPlan, CsharpEngineServicesError> {
    let arriving: BTreeMap<u64, PlacedContentArtifact> = arrivals.into_iter().collect();
    let leaving: BTreeSet<u64> = removed
        .iter()
        .chain(arriving.keys())
        .copied()
        .filter(|id| composition.placed.contains_key(id))
        .collect();
    let remaining = || {
        composition
            .placed
            .iter()
            .filter(|(id, _)| !leaving.contains(id))
    };

    // The grid is the artifacts' own: the base's cell size, else the
    // first placement's. The resident artifacts share one cell size and
    // level quantum; every arriving one must too.
    let resident_cells = composition
        .base
        .as_ref()
        .map(|(_, content)| (None, &content.navigation))
        .or_else(|| {
            remaining()
                .next()
                .map(|(id, placed)| (Some(*id), &placed.content.navigation))
        });
    let first_cells = match (resident_cells, arriving.first_key_value()) {
        (Some((Some(resident), _)), Some((arriving, placed))) if *arriving < resident => {
            Some(&placed.content.navigation)
        }
        (Some((_, cells)), _) => Some(cells),
        (None, arriving) => arriving.map(|(_, placed)| &placed.content.navigation),
    };
    let grid = navigation_grid(NativePlanarNavConfig {
        grid_id: config.grid_id,
        cell_size: first_cells.map_or(1.0, |cells| cells.cell_size),
        chunk_size: config.chunk_size,
        max_step_cells: u32::from(config.max_step_cells),
    })?;
    let mut level_quantum = None;
    for cells in resident_cells
        .map(|(_, cells)| cells)
        .into_iter()
        .chain(arriving.values().map(|placed| &placed.content.navigation))
    {
        if cells.cell_size != grid.voxel_size()
            || level_quantum.is_some_and(|quantum| quantum != cells.level_quantum)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPATIAL_CONTENT_NAVIGATION_GRID",
                "composed spatial artifacts must share one navigation cell size and level quantum",
            ));
        }
        level_quantum = Some(cells.level_quantum);
    }

    // An arriving id replaces whatever collision instance it named.
    let removed_instances: BTreeSet<StaticMeshInstanceId> = leaving
        .iter()
        .chain(arriving.keys())
        .map(|id| StaticMeshInstanceId(*id))
        .collect();
    let instances: Vec<StaticMeshColliderInstance> = arriving
        .iter()
        .filter_map(|(id, placed)| {
            let asset = placed.asset()?;
            let [column, level, row] = placed.offset;
            Some(StaticMeshColliderInstance {
                id: StaticMeshInstanceId(*id),
                asset,
                transform: StaticMeshTransform {
                    translation: [
                        grid_origin[0]
                            + column as f64 * placed.content.navigation.cell_size
                            + placed.translation[0],
                        grid_origin[1]
                            + level as f64 * placed.content.navigation.level_quantum
                            + placed.translation[1],
                        grid_origin[2]
                            + row as f64 * placed.content.navigation.cell_size
                            + placed.translation[2],
                    ],
                    rotation: quarter_turn_rotation(placed.turns),
                    ..StaticMeshTransform::IDENTITY
                },
            })
        })
        .collect();
    // Assets: add an arriving one no artifact used, drop a leaving one
    // no collision instance, an artifact's or the product's own, uses
    // any more. The base artifact's instance id is its asset id.
    let base_asset = composition
        .base
        .as_ref()
        .map(|(_, admitted)| admitted.asset_id);
    let composed = |asset: StaticMeshAssetId| {
        projection.asset_users(asset).any(|instance| {
            composition.placed.contains_key(&instance.0)
                || base_asset.is_some_and(|base| base.0 == instance.0)
        })
    };
    let mut new_assets = BTreeMap::new();
    for placed in arriving.values() {
        if let Some(asset) = &placed.content.collision {
            if !new_assets.contains_key(&asset.id) && !composed(asset.id) {
                new_assets.insert(asset.id, asset.clone());
            }
        }
    }
    let removed_assets: BTreeSet<StaticMeshAssetId> = leaving
        .iter()
        .filter_map(|id| composition.placed[id].asset())
        .filter(|asset| {
            Some(*asset) != base_asset
                && !asset_used_after(projection, *asset, &removed_instances, &instances)
        })
        .collect();
    let cells = leaving
        .iter()
        .map(|id| &composition.placed[id])
        .chain(arriving.values())
        .map(|placed| placed.content.navigation.cells.len())
        .sum();
    let collision = projection
        .plan_residency(
            new_assets.into_values(),
            instances,
            removed_assets,
            removed_instances,
        )
        .map_err(content_collision_error)?;
    Ok(ContentResidencyPlan {
        grid,
        arriving,
        leaving,
        collision,
        cells,
    })
}

fn content_collision_error(
    error: engine_spatial::StaticMeshCollisionError,
) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_SPATIAL_CONTENT_COLLISION", format!("{error:?}"))
}

/// A deferred content batch admitted on a worker: the composition and
/// navigation it leaves, and its collision planned and baked.
pub(crate) struct ContentAdmission {
    composition: SpatialContentComposition,
    navigation: NavigationState,
    collision: StaticMeshResidencyPlan,
    baked: StaticMeshBaked,
}

/// Admit a deferred content batch away from the session, against the
/// composition (its cells taken from the session) and static collision it
/// starts from: admit its artifacts, plan and bake their collision, compose
/// their cells and build the navigation whole. A refusal hands the cells
/// back unchanged.
fn admit_content_batch(
    mut composition: SpatialContentComposition,
    grid_origin: [f64; 3],
    projection: &engine_spatial::StaticMeshCollisionProjection,
    batch: ContentBatch,
    progress: &static_deferred::Progress,
) -> static_deferred::Baked {
    let planned = batch
        .arrivals
        .into_iter()
        .map(|arrival| arrival.admit(&batch.cache, batch.diagnostics.as_ref()))
        .collect::<Result<Vec<_>, _>>()
        .and_then(|arriving| {
            plan_content_residency(
                &composition,
                grid_origin,
                arriving,
                &batch.removed,
                batch.config,
                projection,
            )
        })
        .and_then(|plan| {
            progress
                .planned_instances
                .store(plan.collision.instance_count(), Ordering::Relaxed);
            progress.planned_cells.store(plan.cells, Ordering::Relaxed);
            let baked = plan
                .collision
                .bake(&progress.baked_instances)
                .map_err(content_collision_error)?;
            Ok((plan, baked))
        });
    let (plan, baked) = match planned {
        Ok(planned) => planned,
        Err(error) => {
            return Err(static_deferred::Refused {
                reason: error.to_string(),
                cells: Some(composition.cells),
            })
        }
    };
    let ContentResidencyPlan {
        grid,
        arriving,
        leaving,
        collision,
        cells,
    } = plan;
    composition.place(&leaving, arriving, grid, &progress.composed_cells);
    progress.composed_cells.store(cells, Ordering::Relaxed);
    let navigation = composition.cells.navigation(
        grid,
        batch.config.max_step_cells,
        grid_origin,
        0,
        composition.level_quantum(),
    );
    Ok(static_deferred::Prepared::Content(Box::new(
        ContentAdmission {
            composition,
            navigation,
            collision,
            baked,
        },
    )))
}

/// `cells`, counted in `progress` a block at a time.
fn counted<'a, T: 'a>(
    cells: impl Iterator<Item = T> + 'a,
    progress: &'a AtomicUsize,
) -> impl Iterator<Item = T> + 'a {
    const BLOCK: usize = 4096;
    cells.enumerate().map(move |(index, cell)| {
        if index % BLOCK == BLOCK - 1 {
            progress.fetch_add(BLOCK, Ordering::Relaxed);
        }
        cell
    })
}

/// The composition's navigation at `revision` composed whole: one planar
/// projection over the base artifact's cells and every placed artifact's,
/// moved by its offset. A cell two artifacts both declare takes the higher
/// support. All must share the grid's cell size and one level quantum.
/// Residency recomposes only the cells it changes; tests hold that to this.
#[cfg(test)]
fn compose_content_navigation<'a>(
    grid: VoxelGridSpec,
    max_step_cells: u8,
    grid_origin: [f64; 3],
    revision: u64,
    base: Option<&'a ContentNavigationCells>,
    placed: impl IntoIterator<Item = &'a PlacedContentArtifact>,
) -> Result<NavigationState, CsharpEngineServicesError> {
    let mut supports: BTreeMap<VoxelCoord, f64> = BTreeMap::new();
    let mut cell_centers: BTreeMap<VoxelCoord, [f64; 2]> = BTreeMap::new();
    let mut has_continuous_horizontal_translation = false;
    let mut level_quantum = None;
    let layers = base
        .map(|cells| (cells, [0; 3], 0, [0.0; 3]))
        .into_iter()
        .chain(placed.into_iter().map(|placed| {
            (
                &placed.content.navigation,
                placed.offset,
                placed.turns,
                placed.translation,
            )
        }));
    for (cells, [column, level, row], turns, [translation_x, translation_y, translation_z]) in
        layers
    {
        if cells.cell_size != grid.voxel_size()
            || level_quantum.is_some_and(|quantum| quantum != cells.level_quantum)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPATIAL_CONTENT_NAVIGATION_GRID",
                "composed spatial artifacts must share one navigation cell size and level quantum",
            ));
        }
        level_quantum = Some(cells.level_quantum);
        let rise = level as f64 * cells.level_quantum + translation_y;
        for (cell, support) in &cells.cells {
            let [x, z] = quarter_turned_cell([cell.x, cell.z], turns);
            let at = VoxelCoord::new(x + column, cell.y + level, z + row);
            let local_center = [
                (cell.x as f64 + 0.5) * cells.cell_size,
                (cell.z as f64 + 0.5) * cells.cell_size,
            ];
            let [turned_center_x, turned_center_z] = quarter_turned_point(local_center, turns);
            let center = [
                turned_center_x + column as f64 * cells.cell_size + translation_x,
                turned_center_z + row as f64 * cells.cell_size + translation_z,
            ];
            let grid_center = grid.voxel_center_world(at);
            has_continuous_horizontal_translation |= (center[0] - grid_center.x).abs()
                > f64::EPSILON
                || (center[1] - grid_center.z).abs() > f64::EPSILON;
            let support = support + rise;
            if supports.get(&at).is_none_or(|current| support > *current) {
                supports.insert(at, support);
                cell_centers.insert(at, center);
            }
        }
    }
    let projection = NavProjection::from_walkable_cells(grid, supports.keys().copied());
    Ok(NavigationState {
        source: NavigationSource::HostWalkableCells,
        traversal: NavTraversalOverlay::empty(),
        projection_hash: projection.projection_hash(),
        projection,
        policy: PlanarNavNeighborPolicy {
            max_step_cells,
            diagonal: false,
        },
        edge_admission: None,
        components: None,
        agent_height_voxels: 0,
        require_solid_floor: false,
        volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
        vertical_mapping: Some(NavigationVerticalMapping::new(
            level_quantum.unwrap_or(1.0),
            supports,
            cell_centers,
            has_continuous_horizontal_translation,
            None,
            true,
            grid.voxel_size(),
        )),
        revision,
        grid_origin,
        edge_kinds: None,
    })
}

fn spatial_error(code: &'static str, detail: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(code, detail)
}

fn finite_vec3(value: Vec3) -> bool {
    [value.x, value.y, value.z].into_iter().all(f32::is_finite)
}

fn navigation_grid(
    config: NativePlanarNavConfig,
) -> Result<VoxelGridSpec, CsharpEngineServicesError> {
    let dimensions = ChunkDims::cubic(config.chunk_size).ok_or_else(|| {
        CsharpEngineServicesError::new("CSHARP_NAVIGATION_CONFIG", "navigation chunk size was zero")
    })?;
    let grid_id = u32::try_from(config.grid_id).map_err(|_| {
        CsharpEngineServicesError::new(
            "CSHARP_NAVIGATION_CONFIG",
            "navigation grid id exceeded u32",
        )
    })?;
    VoxelGridSpec::new(GridId::new(grid_id), config.cell_size, dimensions).ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_NAVIGATION_CONFIG",
            "navigation cell size was invalid",
        )
    })
}

fn collision_navigation_projection_hash(
    projection: &NavProjection,
    edges: &NavEdgeAdmission,
) -> u64 {
    // The generated surface handle exposes one projection identity. Collision
    // geometry can preserve every walkable column while changing a separating
    // wall or a climbable lip, so fold the retained edge policy into that
    // identity rather than reporting a stale cell-only hash.
    projection.projection_hash().rotate_left(17) ^ edges.admission_hash().rotate_right(11)
}

fn nav_cell(value: NativePlanarNavCell) -> VoxelCoord {
    VoxelCoord::new(value.x, value.y, value.z)
}

fn native_nav_cell(value: VoxelCoord) -> NativePlanarNavCell {
    let [x, y, z] = value.to_array();
    NativePlanarNavCell { x, y, z }
}

fn navigation_outcome(error: NavError) -> NativeNavigationPathOutcome {
    match error {
        NavError::InvalidAgentHeight => NativeNavigationPathOutcome::InvalidAgentHeight,
        NavError::InvalidQueryBudget => NativeNavigationPathOutcome::InvalidQueryBudget,
        NavError::StartNotWalkable { .. } => NativeNavigationPathOutcome::StartNotWalkable,
        NavError::GoalNotWalkable { .. } => NativeNavigationPathOutcome::GoalNotWalkable,
    }
}

fn weighted_navigation_outcome(error: WeightedNavPathError) -> NativeNavigationPathOutcome {
    match error {
        WeightedNavPathError::InvalidQueryBudget => NativeNavigationPathOutcome::InvalidQueryBudget,
        WeightedNavPathError::StartNotWalkable { .. } => {
            NativeNavigationPathOutcome::StartNotWalkable
        }
        WeightedNavPathError::GoalNotWalkable { .. } => {
            NativeNavigationPathOutcome::GoalNotWalkable
        }
        WeightedNavPathError::StartBlocked { .. } => NativeNavigationPathOutcome::StartBlocked,
        WeightedNavPathError::GoalBlocked { .. } => NativeNavigationPathOutcome::GoalBlocked,
        WeightedNavPathError::CostOverflow => NativeNavigationPathOutcome::CostOverflow,
    }
}

fn weighted_volumetric_navigation_outcome(
    error: WeightedVolumetricNavPathError,
) -> NativeNavigationPathOutcome {
    match error {
        WeightedVolumetricNavPathError::InvalidAgentVolume => {
            NativeNavigationPathOutcome::InvalidAgentVolume
        }
        WeightedVolumetricNavPathError::InvalidQueryBudget => {
            NativeNavigationPathOutcome::InvalidQueryBudget
        }
        WeightedVolumetricNavPathError::StartNotTraversable { .. } => {
            NativeNavigationPathOutcome::StartNotTraversable
        }
        WeightedVolumetricNavPathError::GoalNotTraversable { .. } => {
            NativeNavigationPathOutcome::GoalNotTraversable
        }
        WeightedVolumetricNavPathError::StartBlocked { .. } => {
            NativeNavigationPathOutcome::StartBlocked
        }
        WeightedVolumetricNavPathError::GoalBlocked { .. } => {
            NativeNavigationPathOutcome::GoalBlocked
        }
        WeightedVolumetricNavPathError::CostOverflow => NativeNavigationPathOutcome::CostOverflow,
    }
}

fn volumetric_navigation_outcome(error: VolumetricNavError) -> NativeNavigationPathOutcome {
    match error {
        VolumetricNavError::InvalidAgentVolume => NativeNavigationPathOutcome::InvalidAgentVolume,
        VolumetricNavError::InvalidQueryBudget => NativeNavigationPathOutcome::InvalidQueryBudget,
        VolumetricNavError::StartNotTraversable { .. } => {
            NativeNavigationPathOutcome::StartNotTraversable
        }
        VolumetricNavError::GoalNotTraversable { .. } => {
            NativeNavigationPathOutcome::GoalNotTraversable
        }
    }
}

fn volumetric_config(value: NativeNavigationVolumetricConfig) -> VolumetricNavConfig {
    VolumetricNavConfig {
        agent_volume: VolumetricAgentVolume {
            size_x: value.size_x,
            size_y: value.size_y,
            size_z: value.size_z,
        },
        neighbor_set: match value.neighbor_set {
            NativeNavigationVolumetricNeighborSet::Planar4 => VolumetricNeighborSet::Planar4,
            NativeNavigationVolumetricNeighborSet::Faces6 => VolumetricNeighborSet::Faces6,
        },
        vertical_policy: match value.vertical_policy {
            NativeNavigationVolumetricVerticalPolicy::DisallowVertical => {
                VolumetricVerticalPolicy::DisallowVertical
            }
            NativeNavigationVolumetricVerticalPolicy::AllowVertical => {
                VolumetricVerticalPolicy::AllowVertical
            }
        },
        traversal_rule: match value.traversal_rule {
            NativeNavigationVolumetricTraversalRule::EmptyCells => {
                VolumetricTraversalRule::EmptyCells
            }
            NativeNavigationVolumetricTraversalRule::SolidCells => {
                VolumetricTraversalRule::SolidCells
            }
        },
    }
}

fn native_path(path: &[VoxelCoord]) -> Box<[NativePlanarNavCell]> {
    path.iter().copied().map(native_nav_cell).collect()
}

fn navigation_step_failure(
    navigation: &NavigationState,
    outcome: NativeNavigationPathOutcome,
) -> NativeNavigationStepResult {
    NativeNavigationStepResult {
        outcome,
        navigation_revision: navigation.revision,
        projection_hash: navigation.projection_hash(),
        ..Default::default()
    }
}

pub(crate) fn native_array(value: NativeVec3) -> [f64; 3] {
    [f64::from(value.x), f64::from(value.y), f64::from(value.z)]
}

fn native_f64_vec3(value: [f64; 3]) -> NativeVec3 {
    NativeVec3 {
        x: value[0] as f32,
        y: value[1] as f32,
        z: value[2] as f32,
    }
}

fn query_receipt(
    scene: &VoxelCollisionScene,
    present: bool,
    blocked: bool,
    overlaps: u32,
) -> NativeSpatialQueryReceipt {
    NativeSpatialQueryReceipt {
        present,
        blocked,
        overlaps,
        projection_version: scene.projection_version(),
        source_revision: scene.source_revision().raw(),
    }
}

fn checked_u32(value: usize, field: &'static str) -> Result<u32, CsharpEngineServicesError> {
    u32::try_from(value)
        .map_err(|_| spatial_error("CSHARP_SPATIAL_RESULT", format!("{field} exceeded u32")))
}

fn ignored_set(values: &[u64]) -> Result<Vec<EntityId>, CsharpEngineServicesError> {
    Ok(values.iter().copied().map(EntityId::new).collect())
}

fn filter_matches(value: NativeSpatialEntityCollider, filter: NativeSpatialQueryFilter) -> bool {
    if filter.collision_group == 0 && filter.collision_mask == 0 {
        return true;
    }
    let groups_match = filter.collision_mask == 0
        || value.collision_group == 0
        || value.collision_group & filter.collision_mask != 0;
    let masks_match = filter.collision_group == 0
        || value.collision_mask == 0
        || filter.collision_group & value.collision_mask != 0;
    groups_match && masks_match
}

fn filtered_entities(
    values: &[NativeSpatialEntityCollider],
    filter: NativeSpatialQueryFilter,
    ignored: &[EntityId],
) -> Vec<NativeSpatialEntityCollider> {
    values
        .iter()
        .copied()
        .filter(|value| {
            filter_matches(*value, filter) && !ignored.contains(&EntityId::new(value.entity))
        })
        .collect()
}

fn trigger_colliders(
    values: &[NativeSpatialEntityCollider],
) -> impl Iterator<Item = TriggerCollider> + '_ {
    values.iter().map(|value| TriggerCollider {
        entity: EntityId::new(value.entity),
        min: native_vec3_value(value.min),
        max: native_vec3_value(value.max),
        collision_enabled: value.enabled,
    })
}

fn collider_bounds(value: NativeSpatialEntityCollider) -> ([f64; 3], [f64; 3]) {
    (native_array(value.min), native_array(value.max))
}

fn aabb_overlaps(
    first_min: [f64; 3],
    first_max: [f64; 3],
    second_min: [f64; 3],
    second_max: [f64; 3],
) -> bool {
    first_min[0] <= second_max[0]
        && first_max[0] >= second_min[0]
        && first_min[1] <= second_max[1]
        && first_max[1] >= second_min[1]
        && first_min[2] <= second_max[2]
        && first_max[2] >= second_min[2]
}

fn swept_aabb_overlaps(
    min: [f64; 3],
    max: [f64; 3],
    translation: [f64; 3],
    obstacle_min: [f64; 3],
    obstacle_max: [f64; 3],
) -> bool {
    let destination_min = [
        min[0] + translation[0],
        min[1] + translation[1],
        min[2] + translation[2],
    ];
    let destination_max = [
        max[0] + translation[0],
        max[1] + translation[1],
        max[2] + translation[2],
    ];
    let swept_min = [
        min[0].min(destination_min[0]),
        min[1].min(destination_min[1]),
        min[2].min(destination_min[2]),
    ];
    let swept_max = [
        max[0].max(destination_max[0]),
        max[1].max(destination_max[1]),
        max[2].max(destination_max[2]),
    ];
    aabb_overlaps(swept_min, swept_max, obstacle_min, obstacle_max)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the query keeps copied ray fields and separately borrowed collider input families explicit"
)]
fn cast_ray_parts(
    scene: &VoxelCollisionScene,
    origin: NativeVec3,
    direction: NativeVec3,
    max_distance: f64,
    filter: NativeSpatialQueryFilter,
    entity_values: &[NativeSpatialEntityCollider],
    ignored_values: &[u64],
    override_values: &[NativeSpatialEntityCollider],
) -> Result<NativeSpatialHit, CsharpEngineServicesError> {
    let origin = native_array(origin);
    let direction = native_array(direction);
    let ignored = ignored_set(ignored_values)?;
    let entities = filtered_entities(entity_values, filter, &ignored);
    let colliders = entities.iter().filter(|value| value.enabled).map(|value| {
        let bounds = override_values
            .iter()
            .find(|candidate| candidate.entity == value.entity)
            .unwrap_or(value);
        SpatialOcclusionCollider {
            entity: EntityId::new(value.entity),
            min: native_array(bounds.min),
            max: native_array(bounds.max),
        }
    });
    let hit = SpatialOcclusionService::cast_ray(
        scene,
        SpatialOcclusionQuery {
            origin,
            direction,
            max_distance,
            ignored_entities: &ignored,
        },
        colliders,
    )
    .map_err(|error| spatial_error("CSHARP_SPATIAL_RAY", error.to_string()))?;
    Ok(hit.map(native_occlusion_hit).unwrap_or_default())
}

fn native_occlusion_hit(value: engine_spatial::SpatialOcclusionHit) -> NativeSpatialHit {
    match value {
        engine_spatial::SpatialOcclusionHit::Entity {
            entity,
            point,
            normal,
            distance,
        } => NativeSpatialHit {
            present: true,
            kind: NativeSpatialHitKind::Entity,
            entity: entity.raw(),
            point: native_f64_vec3(point),
            normal: native_f64_vec3(normal),
            distance,
            ..Default::default()
        },
        engine_spatial::SpatialOcclusionHit::Voxel(hit) => NativeSpatialHit {
            present: true,
            kind: NativeSpatialHitKind::Voxel,
            voxel_x: hit.voxel[0],
            voxel_y: hit.voxel[1],
            voxel_z: hit.voxel[2],
            face: native_face_value(hit.face),
            point: native_f64_vec3(hit.point),
            normal: native_f64_vec3(hit.normal),
            distance: hit.distance,
            ..Default::default()
        },
        engine_spatial::SpatialOcclusionHit::StaticMesh(hit) => NativeSpatialHit {
            present: true,
            kind: NativeSpatialHitKind::StaticMesh,
            instance: hit.instance.0,
            asset: hit.asset.0,
            point: native_f64_vec3([hit.point.x, hit.point.y, hit.point.z]),
            normal: native_f64_vec3([hit.normal.x, hit.normal.y, hit.normal.z]),
            distance: hit.distance,
            ..Default::default()
        },
    }
}

fn character_obstacle(
    value: NativeSpatialEntityCollider,
) -> Result<CharacterObstacle, CsharpEngineServicesError> {
    let (min, max) = collider_bounds(value);
    Ok(CharacterObstacle {
        id: value.entity,
        center: core_space::WorldPos::new(
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        ),
        half_extents: core_space::WorldVec::new(
            (max[0] - min[0]) * 0.5,
            (max[1] - min[1]) * 0.5,
            (max[2] - min[2]) * 0.5,
        ),
        linear_velocity: core_space::WorldVec::ZERO,
        angular_velocity: core_space::WorldVec::ZERO,
    })
}

fn nearest_capsule_cast(
    scene: Option<engine_spatial::CharacterCapsuleCastHit>,
    entity: Option<engine_spatial::CharacterCapsuleCastHit>,
) -> NativeSpatialHit {
    let winner = match (scene, entity) {
        (Some(scene), Some(entity)) => {
            if entity.time_of_impact < scene.time_of_impact
                || (entity.time_of_impact == scene.time_of_impact && entity.source < scene.source)
            {
                Some(entity)
            } else {
                Some(scene)
            }
        }
        (Some(scene), None) => Some(scene),
        (None, Some(entity)) => Some(entity),
        (None, None) => None,
    };
    winner.map(native_capsule_cast_hit).unwrap_or_default()
}

fn native_capsule_cast_hit(value: engine_spatial::CharacterCapsuleCastHit) -> NativeSpatialHit {
    let mut result = native_character_collision_source(value.source);
    result.present = true;
    result.point = native_f64_vec3([value.point.x, value.point.y, value.point.z]);
    result.normal = native_f64_vec3([value.normal.x, value.normal.y, value.normal.z]);
    result.time_of_impact = value.time_of_impact;
    result.distance = value.time_of_impact;
    result.start_solid = value.start_solid;
    result.converged = value.converged;
    result
}

fn nearest_capsule_overlap(
    scene: Option<engine_spatial::CharacterCapsuleOverlap>,
    entity: Option<engine_spatial::CharacterCapsuleOverlap>,
) -> NativeSpatialHit {
    let winner = match (scene, entity) {
        (Some(scene), Some(entity)) => {
            if entity.penetration_depth > scene.penetration_depth
                || (entity.penetration_depth == scene.penetration_depth
                    && entity.source < scene.source)
            {
                Some(entity)
            } else {
                Some(scene)
            }
        }
        (Some(scene), None) => Some(scene),
        (None, Some(entity)) => Some(entity),
        (None, None) => None,
    };
    winner.map(native_capsule_overlap).unwrap_or_default()
}

fn native_capsule_overlap(value: engine_spatial::CharacterCapsuleOverlap) -> NativeSpatialHit {
    let mut result = native_character_collision_source(value.source);
    result.present = true;
    result.point = native_f64_vec3([value.point.x, value.point.y, value.point.z]);
    result.normal = native_f64_vec3([value.normal.x, value.normal.y, value.normal.z]);
    result.penetration_depth = value.penetration_depth;
    result
}

fn native_character_collision_source(
    value: engine_spatial::CharacterCollisionSource,
) -> NativeSpatialHit {
    match value {
        engine_spatial::CharacterCollisionSource::VoxelChunk(_) => NativeSpatialHit {
            kind: NativeSpatialHitKind::Voxel,
            ..Default::default()
        },
        engine_spatial::CharacterCollisionSource::StaticMesh { instance, asset } => {
            NativeSpatialHit {
                kind: NativeSpatialHitKind::StaticMesh,
                instance: instance.0,
                asset: asset.0,
                ..Default::default()
            }
        }
        engine_spatial::CharacterCollisionSource::ActiveEntity(entity) => NativeSpatialHit {
            kind: NativeSpatialHitKind::Entity,
            entity,
            ..Default::default()
        },
    }
}

fn native_face_value(value: core_space::Face) -> NativeSpatialFace {
    match value {
        core_space::Face::PosX => NativeSpatialFace::PosX,
        core_space::Face::NegX => NativeSpatialFace::NegX,
        core_space::Face::PosY => NativeSpatialFace::PosY,
        core_space::Face::NegY => NativeSpatialFace::NegY,
        core_space::Face::PosZ => NativeSpatialFace::PosZ,
        core_space::Face::NegZ => NativeSpatialFace::NegZ,
    }
}

fn native_trigger_cause(value: NativeSpatialTriggerCause) -> TriggerReconcileCause {
    match value {
        NativeSpatialTriggerCause::Scheduled => TriggerReconcileCause::Scheduled,
        NativeSpatialTriggerCause::Spawn => TriggerReconcileCause::Spawn,
        NativeSpatialTriggerCause::Movement => TriggerReconcileCause::Movement,
        NativeSpatialTriggerCause::Teleport => TriggerReconcileCause::Teleport,
        NativeSpatialTriggerCause::ActivationChanged => TriggerReconcileCause::ActivationChanged,
        NativeSpatialTriggerCause::LifecycleChanged => TriggerReconcileCause::LifecycleChanged,
        NativeSpatialTriggerCause::Restore => TriggerReconcileCause::Restore,
    }
}

fn native_trigger_cause_value(value: TriggerReconcileCause) -> NativeSpatialTriggerCause {
    match value {
        TriggerReconcileCause::Scheduled => NativeSpatialTriggerCause::Scheduled,
        TriggerReconcileCause::Spawn => NativeSpatialTriggerCause::Spawn,
        TriggerReconcileCause::Movement => NativeSpatialTriggerCause::Movement,
        TriggerReconcileCause::Teleport => NativeSpatialTriggerCause::Teleport,
        TriggerReconcileCause::ActivationChanged => NativeSpatialTriggerCause::ActivationChanged,
        TriggerReconcileCause::LifecycleChanged => NativeSpatialTriggerCause::LifecycleChanged,
        TriggerReconcileCause::Restore => NativeSpatialTriggerCause::Restore,
    }
}

fn character_tether(
    value: NativeCharacterTetherRequest,
) -> Option<engine_spatial::CharacterTetherRequest> {
    value
        .enabled
        .then_some(engine_spatial::CharacterTetherRequest {
            id: value.id,
            local_anchor: native_vec3_value(value.local_anchor),
            anchor_id: if value.dynamic {
                value.dynamic_anchor.body.value
            } else {
                0
            },
            anchor_valid: !value.dynamic
                || (value.dynamic_anchor.valid && value.dynamic_anchor.body.value != 0),
            anchor_point: native_vec3_value(if value.dynamic {
                value.dynamic_anchor.point
            } else {
                value.fixed_anchor
            }),
            anchor_velocity: if value.dynamic {
                native_vec3_value(value.dynamic_anchor.point_velocity)
            } else {
                Vec3::ZERO
            },
            anchor_response: if value.dynamic {
                [
                    native_vec3_value(value.dynamic_anchor.response_x),
                    native_vec3_value(value.dynamic_anchor.response_y),
                    native_vec3_value(value.dynamic_anchor.response_z),
                ]
            } else {
                [Vec3::ZERO; 3]
            },
            maximum_length: value.maximum_length,
            target_length: value.target_length,
            reel_speed: value.reel_speed,
        })
}

fn native_character_tether_fact(
    value: engine_spatial::CharacterTetherFact,
) -> NativeCharacterTetherFact {
    NativeCharacterTetherFact {
        id: value.id,
        attached: value.attached,
        released: value.released,
        invalidated: value.invalidated,
        taut: value.taut,
        caught: value.caught,
        saturated: value.saturated,
        unresolved: value.unresolved,
        character_point: native_vec3(value.character_point),
        anchor_point: native_vec3(value.anchor_point),
        maximum_length: value.maximum_length,
        distance: value.distance,
        radial_velocity: value.radial_velocity,
        tangential_velocity: native_vec3(value.tangential_velocity),
        correction: native_vec3(value.correction),
        reaction: NativeDynamicsAnchorReaction::default(),
    }
}

#[cfg(test)]
mod tests {
    mod deferred_navigation;
    mod heightfield_collider;
    mod vegetation_collider;

    use super::*;

    #[test]
    fn ray_reads_borrowed_colliders_with_filter_ignore_and_hitbox_override() {
        let collider = |entity, min_x, max_x| NativeSpatialEntityCollider {
            entity,
            min: NativeVec3 {
                x: min_x,
                y: -1.0,
                z: -1.0,
            },
            max: NativeVec3 {
                x: max_x,
                y: 2.0,
                z: 2.0,
            },
            enabled: true,
            ..Default::default()
        };
        let entities = [
            collider(10, 4.0, 5.0),
            collider(11, 6.0, 7.0),
            NativeSpatialEntityCollider {
                enabled: false,
                ..collider(12, 1.0, 1.5)
            },
            NativeSpatialEntityCollider {
                collision_group: 0b10,
                ..collider(13, 1.0, 1.5)
            },
        ];
        let filter = NativeSpatialQueryFilter {
            collision_group: 0b1,
            collision_mask: 0b1,
        };
        let origin = NativeVec3 {
            x: 0.0,
            y: 0.5,
            z: 0.5,
        };
        let direction = NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        };
        let empty = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
        let cast = |scene: &VoxelCollisionScene, ignored: &[u64], overrides: &[_]| {
            cast_ray_parts(
                scene, origin, direction, 20.0, filter, &entities, ignored, overrides,
            )
            .unwrap()
        };

        // Disabled and filtered-out records never occlude.
        let hit = cast(&empty, &[], &[]);
        assert_eq!(
            (hit.kind, hit.entity, hit.distance),
            (NativeSpatialHitKind::Entity, 10, 4.0)
        );
        assert_eq!((hit.normal.x, hit.normal.y, hit.normal.z), (-1.0, 0.0, 0.0));
        let hit = cast(&empty, &[10], &[]);
        assert_eq!((hit.entity, hit.distance), (11, 6.0));
        // An override replaces only the named active collider's box.
        let hit = cast(
            &empty,
            &[],
            &[collider(10, 8.0, 9.0), collider(12, 0.5, 0.6)],
        );
        assert_eq!((hit.entity, hit.distance), (11, 6.0));
        // World geometry takes part in the same nearest ordering.
        let wall = VoxelCollisionScene::from_solid_voxels(1.0, 8, [[2, 0, 0]]).unwrap();
        let hit = cast(&wall, &[], &[]);
        assert_eq!((hit.kind, hit.distance), (NativeSpatialHitKind::Voxel, 2.0));
        assert_eq!((hit.normal.x, hit.normal.y, hit.normal.z), (-1.0, 0.0, 0.0));
    }

    #[test]
    fn capsule_queries_ignore_disabled_and_trigger_colliders() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        for (enabled, trigger) in [(true, false), (false, false), (true, true)] {
            let collider = NativeSpatialEntityCollider {
                entity: 42,
                min: NativeVec3 {
                    x: 1.0,
                    y: -1.0,
                    z: -1.0,
                },
                max: NativeVec3 {
                    x: 2.0,
                    y: 1.0,
                    z: 1.0,
                },
                enabled,
                trigger,
                ..Default::default()
            };
            let mut request = NativeSpatialCapsuleQueryRequest {
                session,
                center: NativeVec3::default(),
                half_height: 0.5,
                radius: 0.25,
                translation: NativeVec3 {
                    x: 3.0,
                    y: 0.0,
                    z: 0.0,
                },
                contact_skin: 0.02,
                filter: NativeSpatialQueryFilter::default(),
                entities: &collider,
                entities_len: 1,
                ignored_entities: std::ptr::null(),
                ignored_entities_len: 0,
            };
            assert_eq!(
                bridge.cast_capsule(&request).unwrap().present,
                enabled && !trigger,
                "cast enabled={enabled} trigger={trigger}"
            );
            request.center.x = 1.5;
            assert_eq!(
                bridge.overlap_capsule(&request).unwrap().present,
                enabled && !trigger,
                "overlap enabled={enabled} trigger={trigger}"
            );
        }
    }

    #[test]
    fn aabb_queries_read_reversed_corners_as_the_same_box_and_refuse_non_finite_ones() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let entity_session = create_session(&api);
        let voxel_session = create_session(&api);
        bridge.sessions.get_mut(&voxel_session.value).unwrap().scene =
            Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 8, [[1, 1, 1]]).unwrap());
        let corner = |value: f32| NativeVec3 {
            x: value,
            y: value,
            z: value,
        };
        let collider = NativeSpatialEntityCollider {
            entity: 7,
            min: corner(1.0),
            max: corner(2.0),
            enabled: true,
            ..Default::default()
        };
        for (session, entities) in [(entity_session, 1), (voxel_session, 0)] {
            for (min, max) in [(0.0, 3.0), (3.0, 0.0)] {
                let request = NativeSpatialAabbQueryRequest {
                    session,
                    min: corner(min),
                    max: corner(max),
                    translation: NativeVec3 {
                        x: 0.5,
                        y: 0.0,
                        z: 0.0,
                    },
                    filter: NativeSpatialQueryFilter::default(),
                    entities: &collider,
                    entities_len: entities,
                    ignored_entities: std::ptr::null(),
                    ignored_entities_len: 0,
                };
                let what = format!("entities={entities} corners={min}..{max}");
                assert!(
                    bridge.overlap_aabb(&request).unwrap().present,
                    "overlap {what}"
                );
                assert!(bridge.sweep_aabb(&request).unwrap().present, "sweep {what}");
            }
        }

        // A non-finite corner is refused, not answered.
        for bad in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            let base = NativeSpatialAabbQueryRequest {
                session: voxel_session,
                min: corner(0.0),
                max: corner(3.0),
                translation: NativeVec3::default(),
                filter: NativeSpatialQueryFilter::default(),
                entities: &collider,
                entities_len: 1,
                ignored_entities: std::ptr::null(),
                ignored_entities_len: 0,
            };
            let mut low = base;
            low.min.x = bad;
            let mut high = base;
            high.max.y = bad;
            for request in [low, high] {
                for (kind, result) in [
                    ("overlap", bridge.overlap_aabb(&request)),
                    ("sweep", bridge.sweep_aabb(&request)),
                ] {
                    let error = result.expect_err(kind);
                    assert_eq!(error.code(), "CSHARP_SPATIAL_AABB", "{kind} {bad}");
                }
            }
        }
    }

    #[test]
    fn non_finite_capsule_queries_are_refused_and_rays_outside_their_rules_meet_nothing() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let mut capsule = NativeSpatialCapsuleQueryRequest {
            session,
            center: NativeVec3 {
                x: f32::NAN,
                y: 0.0,
                z: 0.0,
            },
            half_height: 0.5,
            radius: 0.25,
            translation: NativeVec3::default(),
            contact_skin: 0.02,
            filter: NativeSpatialQueryFilter::default(),
            entities: std::ptr::null(),
            entities_len: 0,
            ignored_entities: std::ptr::null(),
            ignored_entities_len: 0,
        };
        for result in [
            bridge.cast_capsule(&capsule),
            bridge.overlap_capsule(&capsule),
        ] {
            let error = result.unwrap_err();
            assert_eq!(
                (error.code(), error.detail()),
                ("CSHARP_SPATIAL_CAPSULE", "InvalidCapsule")
            );
        }
        capsule.center.x = 0.0;
        capsule.translation.x = f32::INFINITY;
        let error = bridge.cast_capsule(&capsule).unwrap_err();
        assert_eq!(
            (error.code(), error.detail()),
            ("CSHARP_SPATIAL_CAPSULE", "InvalidTranslation")
        );

        let mut ray = NativeSpatialRaycastRequest {
            session,
            origin: NativeVec3 {
                x: f32::NAN,
                y: 0.0,
                z: 0.0,
            },
            direction: NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            max_distance: 10.0,
            filter: NativeSpatialQueryFilter::default(),
            entities: std::ptr::null(),
            entities_len: 0,
            ignored_entities: std::ptr::null(),
            ignored_entities_len: 0,
            hitbox_overrides: std::ptr::null(),
            hitbox_overrides_len: 0,
        };
        // A ray outside its documented rules meets nothing.
        let nothing =
            |result: Result<NativeSpatialHit, CsharpEngineServicesError>| !result.unwrap().present;
        assert!(nothing(bridge.cast_ray(&ray)));
        ray.origin.x = 0.0;
        ray.max_distance = 0.0;
        assert!(nothing(bridge.cast_ray(&ray)));
        // A segment from a point to itself has no length to cast.
        let segment = NativeSpatialSegmentCastRequest {
            session,
            start: NativeVec3::default(),
            end: NativeVec3::default(),
            filter: NativeSpatialQueryFilter::default(),
            entities: std::ptr::null(),
            entities_len: 0,
            ignored_entities: std::ptr::null(),
            ignored_entities_len: 0,
            hitbox_overrides: std::ptr::null(),
            hitbox_overrides_len: 0,
        };
        assert!(nothing(bridge.cast_segment(&segment)));
    }

    fn utf8(value: &str) -> NativeUtf8Slice {
        NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        }
    }

    fn copied_utf8(value: NativeUtf8Slice) -> String {
        // SAFETY: this test copies the receipt before its exact Spatial backing
        // release, which is the generated binding's required lifetime rule.
        unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(value.bytes, value.len)) }
            .to_owned()
    }

    fn take_operation_diagnostic_code(
        _api: &NativeSpatialApi,
        receipt: NativeOperationErrorReceipt,
    ) -> String {
        assert_eq!(receipt.diagnostics_len, 1);
        copied_utf8(unsafe { *receipt.diagnostics }.code)
    }

    #[test]
    fn sessions_build_distance_fields_only_while_the_renderer_traces_them() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let first = create_session(&api);
        assert!(
            !bridge.sessions[&first.value].scene.distance_fields(),
            "a session builds no fields until the setting asks"
        );
        assert!(bridge.set_distance_fields(true), "the live session changed");
        assert!(bridge.sessions[&first.value].scene.distance_fields());
        let second = create_session(&api);
        assert!(
            bridge.sessions[&second.value].scene.distance_fields(),
            "a session created later follows the setting"
        );
        assert!(
            !bridge.set_distance_fields(true),
            "already so: nothing changed"
        );
        assert!(bridge.set_distance_fields(false));
        assert!(bridge
            .sessions
            .values()
            .all(|session| !session.scene.distance_fields()));
    }

    fn create_session(api: &NativeSpatialApi) -> NativeSpatialSessionHandle {
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (api.create_session)(
                    api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 16,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        session
    }

    fn replace_navigation(
        api: &NativeSpatialApi,
        session: NativeSpatialSessionHandle,
        cells: &[NativePlanarNavCell],
    ) {
        let mut receipt = NativeNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_navigation)(
                    api.context,
                    &NativeNavigationReplaceRequest {
                        session,
                        config: NativePlanarNavConfig {
                            grid_id: 1,
                            cell_size: 1.0,
                            chunk_size: 8,
                            max_step_cells: 1,
                        },
                        cells: cells.as_ptr(),
                        cells_len: cells.len(),
                    },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
    }

    #[test]
    fn mesh_resource_collision_is_copied_before_graphics_release() {
        let mut appearance = crate::appearance::RuntimeAppearanceBridge::new(
            render_projection::RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        );
        appearance.begin_call();
        let appearance_context =
            (&mut appearance as *mut crate::appearance::RuntimeAppearanceBridge).cast();
        let mut material = NativeMaterialHandle::default();
        assert_eq!(
            unsafe {
                crate::appearance::create_material(
                    appearance_context,
                    NativeMaterialRequest {
                        texture_scale: NativeVec2::default(),
                        texture_offset: NativeVec2::default(),
                        stochastic_tiling: 0.0,
                        shader: Default::default(),
                        triplanar_sharpness: 0.0,
                        color: NativeColor {
                            r: 0.8,
                            g: 0.8,
                            b: 0.8,
                            a: 1.0,
                        },
                        texture: NativeRenderResourceReference::default(),
                        roughness: 1.0,
                        metalness: 0.0,
                        normal_map: NativeRenderResourceReference::default(),
                        normal_scale: 1.0,
                        texture_tint: NativeColor {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 1.0,
                        },
                        emission_color: NativeVec3::default(),
                        emission_intensity: 0.0,
                        double_sided: false,
                        alpha_mode: NativeMaterialAlphaMode::Opaque,
                        alpha_cutoff: 0.5,
                        emission_map: Default::default(),
                        occlusion_map: Default::default(),
                        orm_map: Default::default(),
                        occlusion_strength: 0.0,
                        unlit: false,
                        flat_shading: false,
                        keep_dry: false,
                        sinks_under_snow: false,
                        billboard: Default::default(),
                        wind_bend: 0.0,
                        wind_flutter: 0.0,
                        water: Default::default(),
                        translucent_shadow: false,
                        screen_reflection: 0.0,
                    },
                    &mut material,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let positions = [
            NativeVec3 {
                x: -1.0,
                y: 0.0,
                z: -1.0,
            },
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: -1.0,
            },
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 1.0,
            },
            NativeVec3 {
                x: -1.0,
                y: 0.0,
                z: 1.0,
            },
        ];
        let normals = [NativeVec3 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
        }; 4];
        let indices = [0, 2, 1, 0, 3, 2];
        let groups = [NativeMeshGroup {
            material_slot: 0,
            start: 0,
            count: indices.len() as u32,
        }];
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 0,
            material,
        }];
        let mut mesh = NativeMeshResourceHandle::default();
        assert_eq!(
            unsafe {
                crate::render_resources::create_mesh_resource(
                    appearance_context,
                    &NativeMeshResourceCreateRequest {
                        positions: positions.as_ptr(),
                        positions_len: positions.len(),
                        normals: normals.as_ptr(),
                        normals_len: normals.len(),
                        uvs: std::ptr::null(),
                        uvs_len: 0,
                        colors: std::ptr::null(),
                        colors_len: 0,
                        indices: indices.as_ptr(),
                        indices_len: indices.len(),
                        groups: groups.as_ptr(),
                        groups_len: groups.len(),
                        bindings: bindings.as_ptr(),
                        bindings_len: bindings.len(),
                        layer_weights: std::ptr::null(),
                        layer_weights_len: 0,
                        layer_palette: std::ptr::null(),
                        layer_palette_len: 0,
                        billboard: false,
                        deferred: false,
                        product_data: std::ptr::null(),
                        product_data_len: 0,
                    },
                    &mut mesh,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_appearance(&mut appearance);
        let spatial_api = api(&mut bridge);
        let session = create_session(&spatial_api);
        let assets = [NativeStaticMeshAsset {
            id: 7,
            mesh_resource: NativeMeshResourceReference { value: mesh.value },
            first_vertex: 0,
            vertex_count: 0,
            first_triangle: 0,
            triangle_count: 0,
        }];
        let instances = [NativeStaticMeshInstance {
            id: 9,
            asset: 7,
            transform: NativeTransform {
                translation: NativeVec3::default(),
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
        }];
        let mut receipt = NativeCollisionReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (spatial_api.replace_collision)(
                    spatial_api.context,
                    &NativeCollisionReplaceRequest {
                        session,
                        assets: assets.as_ptr(),
                        assets_len: assets.len(),
                        vertices: std::ptr::null(),
                        vertices_len: 0,
                        triangles: std::ptr::null(),
                        triangles_len: 0,
                        instances: instances.as_ptr(),
                        instances_len: instances.len(),
                    },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                crate::appearance::destroy_mesh_resource(
                    appearance_context,
                    mesh,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let mut hit = NativeSpatialHit::default();
        assert_eq!(
            unsafe {
                (spatial_api.cast_ray)(
                    spatial_api.context,
                    &NativeSpatialRaycastRequest {
                        session,
                        origin: NativeVec3 {
                            x: 0.0,
                            y: 1.0,
                            z: 0.0,
                        },
                        direction: NativeVec3 {
                            x: 0.0,
                            y: -1.0,
                            z: 0.0,
                        },
                        max_distance: 2.0,
                        filter: NativeSpatialQueryFilter::default(),
                        entities: std::ptr::null(),
                        entities_len: 0,
                        ignored_entities: std::ptr::null(),
                        ignored_entities_len: 0,
                        hitbox_overrides: std::ptr::null(),
                        hitbox_overrides_len: 0,
                    },
                    &mut hit,
                )
            },
            ABI_OK
        );
        assert!(hit.present);
        assert_eq!(hit.kind, NativeSpatialHitKind::StaticMesh);
        assert_eq!(hit.asset, 7);
    }

    fn navigation_step_request(
        session: NativeSpatialSessionHandle,
        max_visited: u32,
    ) -> NativeNavigationStepRequest {
        NativeNavigationStepRequest {
            session,
            from: NativeVec3 {
                x: 0.5,
                y: 0.5,
                z: 0.5,
            },
            target: NativeVec3 {
                x: 2.5,
                y: 0.5,
                z: 0.5,
            },
            max_step_units: 0.5,
            max_visited,
            grid_id: 0,
        }
    }

    fn collision_navigation_request(
        session: NativeSpatialSessionHandle,
    ) -> NativeCollisionNavigationReplaceRequest {
        NativeCollisionNavigationReplaceRequest {
            session,
            world_min: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            world_max: NativeVec3 {
                x: 3.0,
                y: 3.0,
                z: 1.0,
            },
            config: NativeCollisionNavigationConfig {
                grid_id: 91,
                chunk_size: 8,
                maximum_cells: 32,
                ..collision_navigation::flat_config(1.0, 1, 0.25, 1.0, 45.0)
            },
            deferred: false,
        }
    }

    #[test]
    fn collision_navigation_projects_retained_collision_and_evaluation_reuses_overlay() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::new(
            VoxelCollisionScene::from_solid_voxels(1.0, 8, [[0, 0, 0], [1, 0, 0], [2, 0, 0]])
                .unwrap(),
        );
        let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_collision_navigation)(
                    api.context,
                    &collision_navigation_request(session),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.walkable_cell_count, 3);
        let projection = bridge
            .sessions
            .get(&session.value)
            .unwrap()
            .navigation
            .as_ref()
            .unwrap();
        assert_eq!(
            projection.kind(),
            NativeNavigationProjectionKind::CollisionDerived
        );
        assert!(
            projection.voxel_world().is_none(),
            "a mesh-derived surface is not a volumetric free-space grid"
        );

        let mut step = navigation_step_request(session, 32);
        step.from.y = 1.02;
        step.target.y = 1.02;
        let mut evaluated = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    step,
                    &mut evaluated,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(evaluated.outcome, NativeNavigationPathOutcome::Reached);

        let before = navigation_state_fingerprint(&bridge, session);
        for (minimum, maximum) in [(-f32::MAX, f32::MAX), (f32::MAX / 2.0, f32::MAX)] {
            let mut invalid = collision_navigation_request(session);
            invalid.world_min.x = minimum;
            invalid.world_max.x = maximum;
            assert_ne!(
                unsafe {
                    (api.replace_collision_navigation)(
                        api.context,
                        &invalid,
                        &mut receipt,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            assert_eq!(navigation_state_fingerprint(&bridge, session), before);
        }

        let blocked = [NativeNavigationTraversalCell {
            cell: NativePlanarNavCell { x: 1, y: 1, z: 0 },
            allowed: false,
            traversal_cost: 1,
        }];
        let mut overlay = NativeNavigationTraversalReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_navigation_traversal)(
                    api.context,
                    &NativeNavigationTraversalReplaceRequest {
                        session,
                        cells: blocked.as_ptr(),
                        cells_len: blocked.len(),
                        grid_id: 0,
                    },
                    &mut overlay,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    step,
                    &mut evaluated,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(evaluated.outcome, NativeNavigationPathOutcome::NoPath);
    }

    #[test]
    fn collision_navigation_connects_an_offset_quarter_meter_step_with_character_edges() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let vertices = [
            NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 1.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            },
            // The riser is offset inside the route's first cell-to-cell span,
            // matching the west-mouth failure shape rather than an aligned
            // grid stair.
            NativeVec3 {
                x: 0.75,
                y: 0.25,
                z: 0.0,
            },
            NativeVec3 {
                x: 3.0,
                y: 0.25,
                z: 0.0,
            },
            NativeVec3 {
                x: 3.0,
                y: 0.25,
                z: 1.0,
            },
            NativeVec3 {
                x: 0.75,
                y: 0.25,
                z: 1.0,
            },
            NativeVec3 {
                x: 0.75,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 0.75,
                y: 0.0,
                z: 1.0,
            },
        ];
        let triangles = [
            NativeTriangle { a: 0, b: 2, c: 1 },
            NativeTriangle { a: 0, b: 3, c: 2 },
            NativeTriangle { a: 4, b: 6, c: 5 },
            NativeTriangle { a: 4, b: 7, c: 6 },
            NativeTriangle { a: 8, b: 9, c: 7 },
            NativeTriangle { a: 8, b: 7, c: 4 },
        ];
        let assets = [NativeStaticMeshAsset {
            id: 40,
            mesh_resource: NativeMeshResourceReference { value: 0 },
            first_vertex: 0,
            vertex_count: vertices.len() as u32,
            first_triangle: 0,
            triangle_count: triangles.len() as u32,
        }];
        let instances = [NativeStaticMeshInstance {
            id: 40,
            asset: 40,
            transform: NativeTransform {
                translation: NativeVec3::default(),
                rotation: NativeQuat {
                    w: 1.0,
                    ..Default::default()
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
        }];
        let mut collision = NativeCollisionReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_collision)(
                    api.context,
                    &NativeCollisionReplaceRequest {
                        session,
                        assets: assets.as_ptr(),
                        assets_len: assets.len(),
                        vertices: vertices.as_ptr(),
                        vertices_len: vertices.len(),
                        triangles: triangles.as_ptr(),
                        triangles_len: triangles.len(),
                        instances: instances.as_ptr(),
                        instances_len: instances.len(),
                    },
                    &mut collision,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let navigation = collision_navigation_request(session);
        let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_collision_navigation)(
                    api.context,
                    &navigation,
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.walkable_cell_count, 3);

        let request = NativeNavigationPathRequest {
            session,
            start: NativePlanarNavCell { x: 0, y: 0, z: 0 },
            goal: NativePlanarNavCell { x: 2, y: 0, z: 0 },
            max_visited: 32,
            grid_id: 0,
        };
        let path = bridge.request_navigation_path(request).unwrap();
        assert_eq!(path.outcome, NativeNavigationPathOutcome::Reached);
        let weighted = bridge
            .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
                session,
                start: request.start,
                goal: request.goal,
                max_visited: request.max_visited,
                grid_id: 0,
            })
            .unwrap();
        assert_eq!(weighted.outcome, NativeNavigationPathOutcome::Reached);

        let mut step = navigation_step_request(session, 32);
        step.from.y = 0.02;
        step.target.y = 0.27;
        let evaluated = bridge.evaluate_navigation(step).unwrap();
        assert_eq!(evaluated.outcome, NativeNavigationPathOutcome::Reached);

        let reverse = bridge
            .request_navigation_path(NativeNavigationPathRequest {
                start: request.goal,
                goal: request.start,
                ..request
            })
            .unwrap();
        assert_eq!(reverse.outcome, NativeNavigationPathOutcome::Reached);
    }

    #[test]
    fn collision_navigation_uses_retained_static_mesh_support_and_wall_clearance() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let vertices = [
            NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 3.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 3.0,
                y: 0.0,
                z: 1.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            },
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 1.0,
            },
            NativeVec3 {
                x: 1.0,
                y: 2.0,
                z: 1.0,
            },
            NativeVec3 {
                x: 1.0,
                y: 2.0,
                z: 0.0,
            },
        ];
        let triangles = [
            NativeTriangle { a: 0, b: 2, c: 1 },
            NativeTriangle { a: 0, b: 3, c: 2 },
            NativeTriangle { a: 4, b: 6, c: 5 },
            NativeTriangle { a: 4, b: 7, c: 6 },
        ];
        let assets = [NativeStaticMeshAsset {
            id: 19,
            mesh_resource: NativeMeshResourceReference { value: 0 },
            first_vertex: 0,
            vertex_count: vertices.len() as u32,
            first_triangle: 0,
            triangle_count: 2,
        }];
        let instances = [NativeStaticMeshInstance {
            id: 20,
            asset: 19,
            transform: NativeTransform {
                translation: NativeVec3::default(),
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
        }];
        let mut collision = NativeCollisionReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_collision)(
                    api.context,
                    &NativeCollisionReplaceRequest {
                        session,
                        assets: assets.as_ptr(),
                        assets_len: assets.len(),
                        vertices: vertices.as_ptr(),
                        vertices_len: vertices.len(),
                        triangles: triangles.as_ptr(),
                        triangles_len: triangles.len(),
                        instances: instances.as_ptr(),
                        instances_len: instances.len(),
                    },
                    &mut collision,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_collision_navigation)(
                    api.context,
                    &collision_navigation_request(session),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            receipt.walkable_cell_count, 3,
            "static mesh floor provides support"
        );
        let low_ceiling_vertices = [
            NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 3.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 3.0,
                y: 0.0,
                z: 1.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 0.5,
                z: 0.0,
            },
            NativeVec3 {
                x: 3.0,
                y: 0.5,
                z: 0.0,
            },
            NativeVec3 {
                x: 3.0,
                y: 0.5,
                z: 1.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 0.5,
                z: 1.0,
            },
        ];
        let low_ceiling_triangles = [
            NativeTriangle { a: 0, b: 2, c: 1 },
            NativeTriangle { a: 0, b: 3, c: 2 },
            NativeTriangle { a: 4, b: 5, c: 6 },
            NativeTriangle { a: 4, b: 6, c: 7 },
        ];
        let low_ceiling_asset = [NativeStaticMeshAsset {
            id: 21,
            mesh_resource: NativeMeshResourceReference { value: 0 },
            first_vertex: 0,
            vertex_count: low_ceiling_vertices.len() as u32,
            first_triangle: 0,
            triangle_count: low_ceiling_triangles.len() as u32,
        }];
        let low_ceiling_instance = [NativeStaticMeshInstance {
            id: 22,
            asset: 21,
            transform: instances[0].transform,
        }];
        assert_eq!(
            unsafe {
                (api.replace_collision)(
                    api.context,
                    &NativeCollisionReplaceRequest {
                        session,
                        assets: low_ceiling_asset.as_ptr(),
                        assets_len: 1,
                        vertices: low_ceiling_vertices.as_ptr(),
                        vertices_len: low_ceiling_vertices.len(),
                        triangles: low_ceiling_triangles.as_ptr(),
                        triangles_len: low_ceiling_triangles.len(),
                        instances: low_ceiling_instance.as_ptr(),
                        instances_len: 1,
                    },
                    &mut collision,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.replace_collision_navigation)(
                    api.context,
                    &collision_navigation_request(session),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut low_step = navigation_step_request(session, 32);
        low_step.from.y = 0.02;
        low_step.target.y = 0.02;
        let mut low_receipt = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    low_step,
                    &mut low_receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            low_receipt.outcome,
            NativeNavigationPathOutcome::StartNotWalkable,
            "a roof support cannot relabel the lower floor as walkable"
        );
        let wall_assets = [NativeStaticMeshAsset {
            triangle_count: triangles.len() as u32,
            ..assets[0]
        }];
        assert_eq!(
            unsafe {
                (api.replace_collision)(
                    api.context,
                    &NativeCollisionReplaceRequest {
                        session,
                        assets: wall_assets.as_ptr(),
                        assets_len: wall_assets.len(),
                        vertices: vertices.as_ptr(),
                        vertices_len: vertices.len(),
                        triangles: triangles.as_ptr(),
                        triangles_len: triangles.len(),
                        instances: instances.as_ptr(),
                        instances_len: instances.len(),
                    },
                    &mut collision,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.replace_collision_navigation)(
                    api.context,
                    &collision_navigation_request(session),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            receipt.walkable_cell_count, 3,
            "standing capsules remain valid on either side of a thin wall"
        );
        let mut step = navigation_step_request(session, 32);
        step.from.y = 0.02;
        step.target.y = 0.02;
        let mut evaluated = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    step,
                    &mut evaluated,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            evaluated.outcome,
            NativeNavigationPathOutcome::NoPath,
            "edge admission prevents a route from crossing the thin wall"
        );
        let path = bridge
            .request_navigation_path(NativeNavigationPathRequest {
                session,
                start: NativePlanarNavCell { x: 0, y: 0, z: 0 },
                goal: NativePlanarNavCell { x: 2, y: 0, z: 0 },
                max_visited: 32,
                grid_id: 0,
            })
            .unwrap();
        assert_eq!(path.outcome, NativeNavigationPathOutcome::NoPath);
        let weighted = bridge
            .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
                session,
                start: NativePlanarNavCell { x: 0, y: 0, z: 0 },
                goal: NativePlanarNavCell { x: 2, y: 0, z: 0 },
                max_visited: 32,
                grid_id: 0,
            })
            .unwrap();
        assert_eq!(weighted.outcome, NativeNavigationPathOutcome::NoPath);
    }

    fn navigation_state_fingerprint(
        bridge: &RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
    ) -> (
        u64,
        u64,
        u64,
        NavTraversalOverlay,
        VolumetricNavTraversalOverlay,
        u64,
    ) {
        let session = bridge.sessions.get(&session.value).expect("live session");
        let navigation = session.navigation.as_ref().expect("installed navigation");
        (
            session.navigation_revision,
            navigation.revision,
            navigation.projection_hash(),
            navigation.traversal.clone(),
            navigation.volumetric_traversal.clone(),
            session.scene.static_mesh_collision_revision(),
        )
    }

    #[test]
    fn evaluate_navigation_step_returns_typed_facts_without_retained_state_mutation() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let cells = [
            NativePlanarNavCell { x: 0, y: 0, z: 0 },
            NativePlanarNavCell { x: 1, y: 0, z: 0 },
            NativePlanarNavCell { x: 2, y: 0, z: 0 },
        ];
        replace_navigation(&api, session, &cells);

        let retained = navigation_state_fingerprint(&bridge, session);
        let mut step = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    navigation_step_request(session, 32),
                    &mut step,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);
        // The step returns its whole path; copy it before the next call.
        let path = unsafe { std::slice::from_raw_parts(step.path, step.path_len) }.to_vec();
        assert_eq!(
            path.iter().map(|cell| cell.x).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_eq!(step.next_path_cell.x, 1);

        let assert_unchanged =
            |receipt: NativeNavigationStepResult, expected: NativeNavigationPathOutcome| {
                assert_eq!(receipt.outcome, expected);
                assert_eq!(navigation_state_fingerprint(&bridge, session), retained);
            };

        let mut receipt = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    navigation_step_request(session, 32),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_unchanged(receipt, NativeNavigationPathOutcome::Reached);

        let mut non_finite = navigation_step_request(session, 32);
        non_finite.from.x = f32::NAN;
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    non_finite,
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_unchanged(receipt, NativeNavigationPathOutcome::NonFinitePosition);

        // A bad step is refused before the path search: even with a budget
        // the search would refuse, the step is what is reported.
        for (max_step_units, max_visited) in [(0.0, 32), (-0.5, 32), (f32::NAN, 32), (-0.5, 0)] {
            let mut invalid_step = navigation_step_request(session, max_visited);
            invalid_step.max_step_units = max_step_units;
            assert_eq!(
                unsafe {
                    (api.evaluate_navigation_step)(
                        api.context,
                        invalid_step,
                        &mut receipt,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            assert_unchanged(receipt, NativeNavigationPathOutcome::InvalidStep);
            assert_eq!(receipt.visited, 0);
        }

        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    navigation_step_request(session, 0),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_unchanged(receipt, NativeNavigationPathOutcome::InvalidQueryBudget);

        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    navigation_step_request(session, 2),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_unchanged(receipt, NativeNavigationPathOutcome::Reached);

        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    navigation_step_request(session, 1),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_unchanged(receipt, NativeNavigationPathOutcome::NoPath);

        let invalid_session = NativeSpatialSessionHandle { value: u64::MAX };
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    navigation_step_request(invalid_session, 32),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            0
        );
        assert_eq!(navigation_state_fingerprint(&bridge, session), retained);
    }

    #[test]
    fn evaluate_navigation_step_reports_no_path_and_missing_projection_without_state_changes() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let cells = [
            NativePlanarNavCell { x: 0, y: 0, z: 0 },
            NativePlanarNavCell { x: 2, y: 0, z: 0 },
        ];
        replace_navigation(&api, session, &cells);
        let retained = navigation_state_fingerprint(&bridge, session);

        let mut receipt = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    navigation_step_request(session, 32),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.outcome, NativeNavigationPathOutcome::NoPath);
        assert_eq!(navigation_state_fingerprint(&bridge, session), retained);

        let no_navigation = create_session(&api);
        let no_navigation_revision = bridge
            .sessions
            .get(&no_navigation.value)
            .expect("live session")
            .navigation_revision;
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    navigation_step_request(no_navigation, 32),
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            receipt.outcome,
            NativeNavigationPathOutcome::ProjectionUnavailable
        );
        let missing = bridge
            .sessions
            .get(&no_navigation.value)
            .expect("live session");
        assert!(missing.navigation.is_none());
        assert_eq!(missing.navigation_revision, no_navigation_revision);
    }

    #[test]
    fn character_validation_uses_proposal_rules_without_mutating_session_state() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let mut config: NativeCharacterControllerConfig = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { (api.default_character_controller_config)(api.context, &mut config) },
            ABI_OK
        );

        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.validate_character_controller_config)(api.context, &config, &mut receipt)
            },
            ABI_OK
        );
        let command = NativeCharacterControllerCommand {
            movement: Default::default(),
            planar_intent: NativeVec2::default(),
            heading_yaw_radians: 0.0,
            jump_pressed: false,
            jump_held: false,
            crouch_requested: false,
            external_velocity: NativeVec3::default(),
            external_impulse: NativeVec3::default(),
            step_seconds: 1.0 / 60.0,
            sequence: 1,
        };
        let mut request = NativeCharacterControllerValidationRequest { config, command };
        assert_eq!(
            unsafe {
                (api.validate_character_controller_command)(api.context, &request, &mut receipt)
            },
            ABI_OK
        );
        assert!(bridge.sessions.is_empty());

        let assert_rejected = |receipt: &mut NativeOperationErrorReceipt,
                               status: i32,
                               expected_code: &str,
                               expected_source: &str| {
            assert_eq!(status, 0);
            assert_eq!(receipt.diagnostics_len, 1);
            let diagnostic = unsafe { *receipt.diagnostics };
            assert_eq!(copied_utf8(diagnostic.code), expected_code);
            assert_eq!(copied_utf8(diagnostic.source), expected_source);
            *receipt = unsafe { std::mem::zeroed() };
        };

        let mut invalid_config = config;
        invalid_config.shape.crouched_height = invalid_config.shape.radius;
        let status = unsafe {
            (api.validate_character_controller_config)(api.context, &invalid_config, &mut receipt)
        };
        assert_rejected(
            &mut receipt,
            status,
            "invalid-character-controller-config",
            "shape.crouchedHeight",
        );

        request.command.planar_intent.x = 1.01;
        let status = unsafe {
            (api.validate_character_controller_command)(api.context, &request, &mut receipt)
        };
        assert_rejected(
            &mut receipt,
            status,
            "invalid-character-controller-command",
            "command",
        );

        // A slow fixed step is solved as sub-steps; past the slowest the
        // runtime admits (1 s), a step is refused.
        request.command.planar_intent.x = 0.0;
        request.command.step_seconds = 0.5;
        assert_eq!(
            unsafe {
                (api.validate_character_controller_command)(api.context, &request, &mut receipt)
            },
            ABI_OK
        );
        request.command.step_seconds = 1.5;
        let status = unsafe {
            (api.validate_character_controller_command)(api.context, &request, &mut receipt)
        };
        assert_rejected(
            &mut receipt,
            status,
            "invalid-character-controller-command",
            "command",
        );
        assert!(bridge.sessions.is_empty());
    }

    #[test]
    fn volumetric_weighted_navigation_bridge_retains_overlay_and_source_identity() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let solids = [NativePlanarNavCell { x: 0, y: 0, z: 0 }];
        let navigation_config = NativePlanarNavConfig {
            grid_id: 0,
            cell_size: 1.0,
            chunk_size: 8,
            max_step_cells: 1,
        };
        let mut navigation_receipt = NativeNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_voxel_navigation)(
                    api.context,
                    &NativeNavigationVoxelReplaceRequest {
                        session,
                        config: navigation_config,
                        agent_height_voxels: 1,
                        require_solid_floor: false,
                        solid_cells: solids.as_ptr(),
                        solid_cells_len: solids.len(),
                    },
                    &mut navigation_receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let overlay_cells = [NativeNavigationVolumetricTraversalCell {
            cell: NativePlanarNavCell { x: 0, y: 2, z: 0 },
            allowed: true,
            traversal_cost: 4,
        }];
        let mut overlay_receipt = NativeNavigationVolumetricTraversalReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_volumetric_navigation_traversal)(
                    api.context,
                    &NativeNavigationVolumetricTraversalReplaceRequest {
                        session,
                        cells: overlay_cells.as_ptr(),
                        cells_len: overlay_cells.len(),
                        grid_id: 0,
                    },
                    &mut overlay_receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(overlay_receipt.traversal_cell_count, 1);
        assert_ne!(overlay_receipt.volumetric_source_hash, 0);

        let mut readout = NativeNavigationVolumetricWeightedPathResult::default();
        assert_eq!(
            unsafe {
                (api.request_weighted_volumetric_navigation_path)(
                    api.context,
                    NativeNavigationVolumetricWeightedPathRequest {
                        session,
                        start: NativePlanarNavCell { x: 0, y: 1, z: 0 },
                        goal: NativePlanarNavCell { x: 0, y: 2, z: 0 },
                        max_visited: 4096,
                        config: NativeNavigationVolumetricConfig {
                            size_x: 1,
                            size_y: 1,
                            size_z: 1,
                            neighbor_set: NativeNavigationVolumetricNeighborSet::Faces6,
                            vertical_policy:
                                NativeNavigationVolumetricVerticalPolicy::AllowVertical,
                            traversal_rule: NativeNavigationVolumetricTraversalRule::EmptyCells,
                        },
                        grid_id: 0,
                    },
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(readout.outcome, NativeNavigationPathOutcome::Reached);
        assert_eq!(readout.total_traversal_cost, 4);
        assert_eq!(readout.path_len, 2);
        assert_eq!(
            readout.volumetric_source_hash,
            overlay_receipt.volumetric_source_hash
        );

        let mut clear_receipt = NativeNavigationVolumetricTraversalReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.clear_volumetric_navigation_traversal)(
                    api.context,
                    NativeNavigationVolumetricTraversalClearRequest {
                        session,
                        grid_id: 0,
                    },
                    &mut clear_receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(clear_receipt.traversal_cell_count, 0);
        assert_eq!(
            clear_receipt.volumetric_source_hash,
            readout.volumetric_source_hash
        );
    }

    #[test]
    fn spatial_session_surface_mode_selects_only_the_derived_mesh_posture() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::MarchingCubes,
            })
            .expect("selected surface mode creates a canonical scene");
        let voxel_api = crate::voxel::api(&mut bridge);
        let edits = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 0, y: 0, z: 0 },
            material_slot: 1,
        }];
        let mut receipt = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel_api.apply_edits)(
                    voxel_api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edits.as_ptr(),
                        edits_len: edits.len(),
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        let scene = &bridge.sessions[&session.value].scene;
        assert_eq!(scene.mesh_options().mode, SurfaceMode::MarchingCubes);
        assert_eq!(scene.solid_voxel_count(), 1);
        assert_eq!(receipt.accepted_revision, 1);
    }

    #[test]
    fn native_voxel_pick_returns_the_editable_hit_cell_from_the_same_session_revision() {
        let mut bridge = RuntimeSpatialBridge::new();
        let spatial_api = api(&mut bridge);
        let session = create_session(&spatial_api);
        let voxel_api = crate::voxel::api(&mut bridge);
        let address = NativeVoxelAddress { x: 8, y: 3, z: 7 };
        let admitted = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address,
            material_slot: 1,
        }];
        let mut admitted_receipt = NativeVoxelEditReceipt::default();
        let mut admitted_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel_api.apply_edits)(
                    voxel_api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: admitted.as_ptr(),
                        edits_len: admitted.len(),
                    },
                    &mut admitted_receipt,
                    &mut admitted_error,
                )
            },
            ABI_OK
        );
        assert_eq!(admitted_error.diagnostics_len, 0);

        let mut cast = NativeSpatialHit::default();
        assert_eq!(
            unsafe {
                (spatial_api.cast_ray)(
                    spatial_api.context,
                    &NativeSpatialRaycastRequest {
                        session,
                        origin: NativeVec3 {
                            x: 12.5,
                            y: 3.5,
                            z: 7.5,
                        },
                        direction: NativeVec3 {
                            x: -1.0,
                            y: 0.0,
                            z: 0.0,
                        },
                        max_distance: 10.0,
                        filter: NativeSpatialQueryFilter::default(),
                        entities: std::ptr::null(),
                        entities_len: 0,
                        ignored_entities: std::ptr::null(),
                        ignored_entities_len: 0,
                        hitbox_overrides: std::ptr::null(),
                        hitbox_overrides_len: 0,
                    },
                    &mut cast,
                )
            },
            ABI_OK
        );
        assert!(cast.present);
        assert_eq!(cast.kind, NativeSpatialHitKind::Voxel);
        assert_eq!([cast.voxel_x, cast.voxel_y, cast.voxel_z], [8, 3, 7]);
        assert_eq!(cast.face, NativeSpatialFace::PosX);

        let mut picked = NativeSpatialHit::default();
        assert_eq!(
            unsafe {
                (spatial_api.pick_voxel)(
                    spatial_api.context,
                    NativeSpatialPickRequest {
                        session,
                        origin: NativeVec3 {
                            x: 12.5,
                            y: 3.5,
                            z: 7.5,
                        },
                        direction: NativeVec3 {
                            x: -1.0,
                            y: 0.0,
                            z: 0.0,
                        },
                        max_distance: 10.0,
                    },
                    &mut picked,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(picked.present);
        assert_eq!(picked.kind, NativeSpatialHitKind::Voxel);
        assert_eq!([picked.voxel_x, picked.voxel_y, picked.voxel_z], [8, 3, 7]);
        assert_eq!(picked.face, NativeSpatialFace::PosX);

        // A ray that meets no voxel is an absent hit, not a refusal.
        let mut missed = NativeSpatialHit::default();
        assert_eq!(
            unsafe {
                (spatial_api.pick_voxel)(
                    spatial_api.context,
                    NativeSpatialPickRequest {
                        session,
                        origin: NativeVec3 {
                            x: 12.5,
                            y: 3.5,
                            z: 7.5,
                        },
                        direction: NativeVec3 {
                            x: 1.0,
                            y: 0.0,
                            z: 0.0,
                        },
                        max_distance: 10.0,
                    },
                    &mut missed,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(!missed.present);

        let mut before_clear = NativeVoxelReadout::default();
        assert_eq!(
            unsafe {
                (voxel_api.read)(
                    voxel_api.context,
                    NativeVoxelReadRequest {
                        session,
                        address: NativeVoxelAddress {
                            x: picked.voxel_x,
                            y: picked.voxel_y,
                            z: picked.voxel_z,
                        },
                    },
                    &mut before_clear,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(before_clear.present);
        assert_eq!(before_clear.address, address);

        let clear = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Clear,
            address: before_clear.address,
            material_slot: 0,
        }];
        let mut clear_receipt = NativeVoxelEditReceipt::default();
        let mut clear_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel_api.apply_edits)(
                    voxel_api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: clear.as_ptr(),
                        edits_len: clear.len(),
                    },
                    &mut clear_receipt,
                    &mut clear_error,
                )
            },
            ABI_OK
        );
        assert_eq!(clear_error.diagnostics_len, 0);
        assert_eq!(
            clear_receipt.revision_before,
            admitted_receipt.accepted_revision
        );
        assert_eq!(
            clear_receipt.accepted_revision,
            admitted_receipt.accepted_revision + 1
        );

        let mut after_clear = NativeVoxelReadout::default();
        assert_eq!(
            unsafe {
                (voxel_api.read)(
                    voxel_api.context,
                    NativeVoxelReadRequest {
                        session,
                        address: before_clear.address,
                    },
                    &mut after_clear,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(!after_clear.present);
        assert_eq!(after_clear.address, address);
    }

    #[test]
    fn character_step_accepts_empty_borrowed_obstacle_span() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("character session creates");
        let receipt = bridge
            .propose_character(NativeCharacterStepRequest {
                tether: NativeCharacterTetherRequest::default(),
                session,
                position: NativeVec3 {
                    x: 0.0,
                    y: 2.0,
                    z: 0.0,
                },
                motion: NativeCharacterMotion {
                    stance: NativeCharacterStance::Standing,
                    fall_origin_y: 2.0,
                    peak_y: 2.0,
                    ..Default::default()
                },
                support: NativeCharacterSupport::default(),
                obstacles: std::ptr::null(),
                obstacles_len: 0,
                mesh_instances: std::ptr::null(),
                mesh_instances_len: 0,
                config: bridge.default_character_controller_config(),
                command: NativeCharacterControllerCommand {
                    movement: Default::default(),
                    planar_intent: NativeVec2::default(),
                    heading_yaw_radians: 0.0,
                    jump_pressed: false,
                    jump_held: false,
                    crouch_requested: false,
                    external_velocity: NativeVec3::default(),
                    external_impulse: NativeVec3::default(),
                    step_seconds: 1.0 / 60.0,
                    sequence: 1,
                },
            })
            .expect("empty obstacle input is a valid borrowed span");

        assert_eq!(receipt.command_sequence, 1);
    }

    #[test]
    fn a_character_step_goes_on_past_a_perceived_request_and_warns_once_per_code() {
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_diagnostics_sink(sink.clone());
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("character session creates");
        let mut config = bridge.default_character_controller_config();
        config.shape.crouched_height = config.shape.standing_height;
        config.solver.maximum_contacts = u32::MAX;
        let request =
            |config, intent: f32, step_seconds: f32, sequence| NativeCharacterStepRequest {
                tether: NativeCharacterTetherRequest::default(),
                session,
                position: NativeVec3 {
                    x: 0.0,
                    y: 2.0,
                    z: 0.0,
                },
                motion: NativeCharacterMotion {
                    stance: NativeCharacterStance::Standing,
                    fall_origin_y: 2.0,
                    peak_y: 2.0,
                    ..Default::default()
                },
                support: NativeCharacterSupport::default(),
                obstacles: std::ptr::null(),
                obstacles_len: 0,
                mesh_instances: std::ptr::null(),
                mesh_instances_len: 0,
                config,
                command: NativeCharacterControllerCommand {
                    movement: Default::default(),
                    planar_intent: NativeVec2 { x: intent, y: 0.0 },
                    heading_yaw_radians: 0.0,
                    jump_pressed: false,
                    jump_held: false,
                    crouch_requested: false,
                    external_velocity: NativeVec3::default(),
                    external_impulse: NativeVec3::default(),
                    step_seconds,
                    sequence,
                },
            };
        // A refused step warns of nothing.
        assert!(bridge
            .propose_character(request(config, 1.5, 1.5, 1))
            .is_err());
        assert!(sink.snapshot().events.is_empty());
        for sequence in 2..=3 {
            bridge
                .propose_character(request(config, 1.5, 1.0 / 60.0, sequence))
                .expect("a perceived request is solved");
        }
        let codes = sink
            .snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            codes,
            [
                "CSHARP_CHARACTER_CONFIG",
                "invalid-character-controller-config",
                "invalid-character-controller-command",
            ],
            "one warning per code"
        );
    }

    #[test]
    fn embedded_character_failure_has_a_retained_native_reason() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .unwrap();
        let mut solids = Vec::new();
        for x in -2..=2 {
            for y in 0..=4 {
                for z in -2..=2 {
                    solids.push([x, y, z]);
                }
            }
        }
        bridge.session_mut(session).unwrap().scene =
            Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 8, solids).unwrap());
        let request = NativeCharacterStepRequest {
            tether: NativeCharacterTetherRequest::default(),
            session,
            position: NativeVec3 {
                x: 0.0,
                y: 2.0,
                z: 0.0,
            },
            motion: NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 2.0,
                peak_y: 2.0,
                ..Default::default()
            },
            support: NativeCharacterSupport::default(),
            obstacles: std::ptr::null(),
            obstacles_len: 0,
            mesh_instances: std::ptr::null(),
            mesh_instances_len: 0,
            config: bridge.default_character_controller_config(),
            command: NativeCharacterControllerCommand {
                movement: Default::default(),
                planar_intent: NativeVec2::default(),
                heading_yaw_radians: 0.0,
                jump_pressed: false,
                jump_held: false,
                crouch_requested: false,
                external_velocity: NativeVec3::default(),
                external_impulse: NativeVec3::default(),
                step_seconds: 1.0 / 60.0,
                sequence: 1,
            },
        };
        let api = api(&mut bridge);
        let mut output: NativeCharacterStepReceipt = unsafe { std::mem::zeroed() };
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { (api.propose_character_step)(api.context, &request, &mut output, &mut error) },
            0
        );
        assert_ne!(error.diagnostics_len, 0);
        let diagnostic = unsafe { &*error.diagnostics };
        let code =
            unsafe { std::slice::from_raw_parts(diagnostic.code.bytes, diagnostic.code.len) };
        assert_eq!(code, b"unresolved-character-controller-penetration");
        assert!(bridge
            .session_mut(session)
            .unwrap()
            .last_character_receipt
            .is_none());
    }

    #[test]
    fn character_step_rejects_a_malformed_obstacle_span_and_admits_scaled_bounds() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("character session creates");
        let config = bridge.default_character_controller_config();
        let request = |obstacles: *const NativeCharacterObstacle, obstacles_len: usize| {
            NativeCharacterStepRequest {
                tether: NativeCharacterTetherRequest::default(),
                session,
                position: NativeVec3 {
                    x: 0.0,
                    y: 2.0,
                    z: 0.0,
                },
                motion: NativeCharacterMotion {
                    stance: NativeCharacterStance::Standing,
                    fall_origin_y: 2.0,
                    peak_y: 2.0,
                    ..Default::default()
                },
                support: NativeCharacterSupport::default(),
                obstacles,
                obstacles_len,
                mesh_instances: std::ptr::null(),
                mesh_instances_len: 0,
                config,
                command: NativeCharacterControllerCommand {
                    movement: Default::default(),
                    planar_intent: NativeVec2::default(),
                    heading_yaw_radians: 0.0,
                    jump_pressed: false,
                    jump_held: false,
                    crouch_requested: false,
                    external_velocity: NativeVec3::default(),
                    external_impulse: NativeVec3::default(),
                    step_seconds: 1.0 / 60.0,
                    sequence: 1,
                },
            }
        };

        let pointer_error = bridge
            .propose_character(request(std::ptr::null(), 1))
            .expect_err("a non-empty borrowed span requires a pointer");
        assert_eq!(pointer_error.code(), "CSHARP_SPATIAL_POINTER");
        assert_eq!(
            pointer_error.detail(),
            "C# character obstacles had length without a pointer"
        );

        // Bounds already carry the obstacle's scale: the box is admitted as
        // given, and a supported character is not carried by the scale.
        let scaled = [NativeCharacterObstacle {
            entity: 2,
            transform: NativeTransform {
                translation: NativeVec3 {
                    x: 0.0,
                    y: 0.85,
                    z: 0.0,
                },
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 2.0,
                    z: 1.0,
                },
            },
            bounds_min: NativeVec3 {
                x: -1.0,
                y: -0.25,
                z: -1.0,
            },
            bounds_max: NativeVec3 {
                x: 1.0,
                y: 0.25,
                z: 1.0,
            },
            collision_enabled: true,
            linear_velocity: NativeVec3::default(),
            angular_velocity: NativeVec3::default(),
        }];
        let first = bridge
            .propose_character(request(scaled.as_ptr(), scaled.len()))
            .expect("a scaled obstacle is admitted");
        assert!(first.ground.present);
        assert_eq!(first.motion.support_entity, 2);
        assert!((first.transform.translation.y - 2.0).abs() < 0.05);
        let base = request(scaled.as_ptr(), scaled.len());
        let second = bridge
            .propose_character(NativeCharacterStepRequest {
                position: first.transform.translation,
                motion: first.motion,
                support: NativeCharacterSupport {
                    present: true,
                    lifecycle: NativeCharacterSupportLifecycle::Active,
                    entity: 2,
                    transform: scaled[0].transform,
                },
                command: NativeCharacterControllerCommand {
                    sequence: 2,
                    ..base.command
                },
                ..base
            })
            .expect("the character stays on the scaled obstacle");
        assert!(second.platform.present && !second.platform.departed);
        assert_eq!(second.platform.carried_displacement.y, 0.0);
        assert!((second.transform.translation.y - first.transform.translation.y).abs() < 1.0e-4);
    }

    #[test]
    fn character_mesh_admission_rejects_an_unknown_instance_without_advancing_generation() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("character session creates");
        let asset = StaticMeshColliderAsset::new(
            StaticMeshAssetId(7),
            vec![
                [-1.0, 0.0, -1.0],
                [1.0, 0.0, -1.0],
                [1.0, 0.0, 1.0],
                [-1.0, 0.0, 1.0],
            ],
            vec![[0, 1, 2], [0, 2, 3]],
        )
        .expect("mesh geometry is valid");
        let instances = [
            StaticMeshColliderInstance {
                id: StaticMeshInstanceId(9),
                asset: StaticMeshAssetId(7),
                transform: StaticMeshTransform::IDENTITY,
            },
            StaticMeshColliderInstance {
                id: StaticMeshInstanceId(10),
                asset: StaticMeshAssetId(7),
                transform: StaticMeshTransform::IDENTITY,
            },
        ];
        let next_scene = {
            let current = bridge.sessions.get(&session.value).unwrap().scene.as_ref();
            let mut candidate = current.clone();
            candidate
                .replace_static_mesh_colliders([asset], instances)
                .expect("mesh residency admits");
            Arc::new(candidate)
        };
        bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::clone(&next_scene);
        bridge.publish_scene(session, next_scene);

        let config = bridge.default_character_controller_config();
        let base = |meshes: &[NativeCharacterMeshInstance],
                    obstacles: &[NativeCharacterObstacle],
                    motion: NativeCharacterMotion,
                    position: NativeVec3,
                    sequence: u64| NativeCharacterStepRequest {
            tether: NativeCharacterTetherRequest::default(),
            session,
            position,
            motion,
            support: NativeCharacterSupport::default(),
            obstacles: obstacles.as_ptr(),
            obstacles_len: obstacles.len(),
            mesh_instances: meshes.as_ptr(),
            mesh_instances_len: meshes.len(),
            config,
            command: NativeCharacterControllerCommand {
                movement: Default::default(),
                planar_intent: NativeVec2::default(),
                heading_yaw_radians: 0.0,
                jump_pressed: false,
                jump_held: false,
                crouch_requested: false,
                external_velocity: NativeVec3::default(),
                external_impulse: NativeVec3::default(),
                step_seconds: 1.0 / 60.0,
                sequence,
            },
        };
        let first = bridge
            .propose_character(base(
                &[],
                &[],
                NativeCharacterMotion {
                    stance: NativeCharacterStance::Standing,
                    fall_origin_y: 2.0,
                    peak_y: 2.0,
                    ..Default::default()
                },
                NativeVec3 {
                    x: 0.0,
                    y: 2.0,
                    z: 0.0,
                },
                1,
            ))
            .expect("baseline proposal succeeds");
        assert_eq!(
            bridge
                .sessions
                .get(&session.value)
                .unwrap()
                .controller
                .readout()
                .unwrap()
                .generation,
            1
        );

        let mut invalid = |meshes: &[NativeCharacterMeshInstance],
                           obstacles: &[NativeCharacterObstacle]| {
            bridge.propose_character(base(
                meshes,
                obstacles,
                first.motion,
                first.transform.translation,
                2,
            ))
        };
        let unknown = [NativeCharacterMeshInstance {
            instance: 999,
            entity: 2,
            linear_velocity: NativeVec3::default(),
            angular_velocity: NativeVec3::default(),
        }];
        let error = invalid(&unknown, &[]).expect_err("unknown mesh instance is rejected");
        assert_eq!(error.code(), "CSHARP_CHARACTER_MESH_INSTANCE");

        assert_eq!(
            bridge
                .sessions
                .get(&session.value)
                .unwrap()
                .controller
                .readout()
                .unwrap()
                .generation,
            1,
            "an unknown mesh instance must not advance controller generation"
        );
    }

    #[test]
    fn character_step_carries_with_a_moving_retained_mesh_over_a_same_entity_box() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("character session creates");
        let place = |bridge: &mut RuntimeSpatialBridge, x: f64| {
            let asset = StaticMeshColliderAsset::new(
                StaticMeshAssetId(7),
                vec![
                    [-2.0, 0.0, -2.0],
                    [2.0, 0.0, -2.0],
                    [2.0, 0.0, 2.0],
                    [-2.0, 0.0, 2.0],
                ],
                vec![[0, 2, 1], [0, 3, 2]],
            )
            .expect("mesh geometry is valid");
            let mut candidate = bridge
                .sessions
                .get(&session.value)
                .unwrap()
                .scene
                .as_ref()
                .clone();
            candidate
                .replace_static_mesh_colliders(
                    [asset],
                    [StaticMeshColliderInstance {
                        id: StaticMeshInstanceId(9),
                        asset: StaticMeshAssetId(7),
                        transform: StaticMeshTransform {
                            translation: [x, 0.0, 0.0],
                            ..StaticMeshTransform::IDENTITY
                        },
                    }],
                )
                .expect("mesh residency admits");
            let next = Arc::new(candidate);
            bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::clone(&next);
            bridge.publish_scene(session, next);
        };
        place(&mut bridge, 0.0);
        let meshes = [NativeCharacterMeshInstance {
            instance: 9,
            entity: 2,
            linear_velocity: NativeVec3::default(),
            angular_velocity: NativeVec3::default(),
        }];
        // The same entity listed as a box far away: the mesh is its collision
        // and support pose.
        let boxes = [NativeCharacterObstacle {
            entity: 2,
            transform: NativeTransform {
                translation: NativeVec3 {
                    x: 6.0,
                    y: 0.0,
                    z: 0.0,
                },
                ..NativeTransform::default()
            },
            bounds_min: NativeVec3 {
                x: -0.5,
                y: -0.5,
                z: -0.5,
            },
            bounds_max: NativeVec3 {
                x: 0.5,
                y: 0.5,
                z: 0.5,
            },
            collision_enabled: true,
            ..Default::default()
        }];
        let config = bridge.default_character_controller_config();
        let request = |position: NativeVec3, motion: NativeCharacterMotion, sequence: u64| {
            NativeCharacterStepRequest {
                tether: NativeCharacterTetherRequest::default(),
                session,
                position,
                motion,
                support: NativeCharacterSupport::default(),
                obstacles: boxes.as_ptr(),
                obstacles_len: boxes.len(),
                mesh_instances: meshes.as_ptr(),
                mesh_instances_len: meshes.len(),
                config,
                command: NativeCharacterControllerCommand {
                    movement: Default::default(),
                    planar_intent: NativeVec2::default(),
                    heading_yaw_radians: 0.0,
                    jump_pressed: false,
                    jump_held: false,
                    crouch_requested: false,
                    external_velocity: NativeVec3::default(),
                    external_impulse: NativeVec3::default(),
                    step_seconds: 1.0 / 60.0,
                    sequence,
                },
            }
        };
        let landed = bridge
            .propose_character(request(
                NativeVec3 {
                    x: 0.0,
                    y: 0.92,
                    z: 0.0,
                },
                NativeCharacterMotion {
                    stance: NativeCharacterStance::Standing,
                    fall_origin_y: 0.92,
                    peak_y: 0.92,
                    ..Default::default()
                },
                1,
            ))
            .expect("the character lands on the retained mesh");
        assert!(landed.ground.present);
        assert!(landed.motion.support_entity_present);
        assert_eq!(landed.motion.support_entity, 2);

        place(&mut bridge, 0.2);
        let carried = bridge
            .propose_character(request(landed.transform.translation, landed.motion, 2))
            .expect("the character rides the moved mesh");
        assert!(carried.platform.present && !carried.platform.departed);
        assert_eq!(carried.platform.entity, 2);
        assert!((carried.platform.carried_displacement.x - 0.2).abs() < 1.0e-4);
        assert!(
            (carried.transform.translation.x - landed.transform.translation.x - 0.2).abs() < 1.0e-3
        );
    }

    #[test]
    fn character_step_borrows_moving_obstacle_for_support_and_next_call_carry() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("character session creates");
        let config = bridge.default_character_controller_config();
        // Entity 1, the first an EntityStore allocates, is the product's.
        let platform = |x| NativeCharacterObstacle {
            entity: 1,
            transform: NativeTransform {
                translation: NativeVec3 { x, y: 0.75, z: 0.0 },
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
            bounds_min: NativeVec3 {
                x: -1.0,
                y: -0.25,
                z: -1.0,
            },
            bounds_max: NativeVec3 {
                x: 1.0,
                y: 0.25,
                z: 1.0,
            },
            collision_enabled: true,
            linear_velocity: NativeVec3 {
                x: 12.0,
                y: 0.0,
                z: 0.0,
            },
            angular_velocity: NativeVec3::default(),
        };
        let first_obstacles = [platform(0.0)];
        let first = bridge
            .propose_character(NativeCharacterStepRequest {
                tether: NativeCharacterTetherRequest::default(),
                session,
                position: NativeVec3 {
                    x: 0.0,
                    y: 1.9,
                    z: 0.0,
                },
                motion: NativeCharacterMotion {
                    stance: NativeCharacterStance::Standing,
                    fall_origin_y: 1.9,
                    peak_y: 1.9,
                    ..Default::default()
                },
                support: NativeCharacterSupport::default(),
                obstacles: first_obstacles.as_ptr(),
                obstacles_len: first_obstacles.len(),
                mesh_instances: std::ptr::null(),
                mesh_instances_len: 0,
                config,
                command: NativeCharacterControllerCommand {
                    movement: Default::default(),
                    planar_intent: NativeVec2::default(),
                    heading_yaw_radians: 0.0,
                    jump_pressed: false,
                    jump_held: false,
                    crouch_requested: false,
                    external_velocity: NativeVec3::default(),
                    external_impulse: NativeVec3::default(),
                    step_seconds: 1.0 / 60.0,
                    sequence: 1,
                },
            })
            .expect("first proposal lands on the borrowed platform");
        assert!(first.ground.present);
        assert_eq!(first.ground.source_entity, 1);
        assert!(first.motion.support_entity_present);
        assert_eq!(first.motion.support_entity, 1);
        assert!((first.motion.support_point_velocity.x - 12.0).abs() < 1.0e-4);
        // One borrowed result carries the last proposal's contacts; copy it
        // before the next call, as generated C# does.
        let latest = bridge
            .read_character_controller(NativeCharacterControllerReadRequest { session })
            .unwrap();
        let contacts =
            unsafe { std::slice::from_raw_parts(latest.contacts, latest.contacts_len) }.to_vec();
        assert!(latest.present && latest.generation == first.generation);
        assert_eq!(contacts.len(), first.contact_count as usize);
        assert_eq!(contacts.len(), 1);
        if let Some(contact) = contacts.first() {
            assert_eq!(contact.source_entity, first.contact.source_entity);
            assert_eq!(contact.kind as u32, first.contact.kind as u32);
        }

        let second_obstacles = [platform(0.2)];
        let second = bridge
            .propose_character(NativeCharacterStepRequest {
                tether: NativeCharacterTetherRequest::default(),
                session,
                position: first.transform.translation,
                motion: first.motion,
                support: NativeCharacterSupport {
                    present: true,
                    lifecycle: NativeCharacterSupportLifecycle::Active,
                    entity: 1,
                    transform: second_obstacles[0].transform,
                },
                obstacles: second_obstacles.as_ptr(),
                obstacles_len: second_obstacles.len(),
                mesh_instances: std::ptr::null(),
                mesh_instances_len: 0,
                config,
                command: NativeCharacterControllerCommand {
                    movement: Default::default(),
                    planar_intent: NativeVec2::default(),
                    heading_yaw_radians: 0.0,
                    jump_pressed: false,
                    jump_held: false,
                    crouch_requested: false,
                    external_velocity: NativeVec3::default(),
                    external_impulse: NativeVec3::default(),
                    step_seconds: 1.0 / 60.0,
                    sequence: 2,
                },
            })
            .expect("second proposal carries with the moved obstacle");
        assert!(second.platform.present);
        assert_eq!(second.platform.entity, 1);
        assert!(!second.platform.departed);
        assert!((second.platform.carried_displacement.x - 0.2).abs() < 1.0e-4);
        assert!(second.displacement.x > 0.19);

        // A destroyed support leaves no pose to carry from: the character
        // departs with the support's point velocity instead of failing.
        let destroyed = NativeCharacterStepRequest {
            tether: NativeCharacterTetherRequest::default(),
            session,
            position: first.transform.translation,
            motion: first.motion,
            support: NativeCharacterSupport {
                present: true,
                lifecycle: NativeCharacterSupportLifecycle::Destroyed,
                entity: 1,
                transform: second_obstacles[0].transform,
            },
            obstacles: std::ptr::null(),
            obstacles_len: 0,
            mesh_instances: std::ptr::null(),
            mesh_instances_len: 0,
            config,
            command: NativeCharacterControllerCommand {
                movement: Default::default(),
                planar_intent: NativeVec2::default(),
                heading_yaw_radians: 0.0,
                jump_pressed: false,
                jump_held: false,
                crouch_requested: false,
                external_velocity: NativeVec3::default(),
                external_impulse: NativeVec3::default(),
                step_seconds: 1.0 / 60.0,
                sequence: 2,
            },
        };
        let departed = bridge
            .propose_character(destroyed)
            .expect("a destroyed support departs");
        assert!(departed.platform.present);
        assert_eq!(departed.platform.entity, 1);
        assert!(departed.platform.departed);
        assert!(!departed.motion.support_entity_present);

        // A support fact naming another entity supplies no pose for the
        // continuation's support either, so the character leaves it the same
        // way.
        let mismatched = bridge
            .propose_character(NativeCharacterStepRequest {
                support: NativeCharacterSupport {
                    present: true,
                    lifecycle: NativeCharacterSupportLifecycle::Active,
                    entity: 7,
                    transform: second_obstacles[0].transform,
                },
                ..destroyed
            })
            .expect("a support fact for another entity departs");
        assert!(mismatched.platform.present);
        assert_eq!(mismatched.platform.entity, 1);
        assert!(mismatched.platform.departed);
        assert!(!mismatched.motion.support_entity_present);
    }

    #[test]
    fn a_body_with_the_first_entity_identity_blocks_a_proposal() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 16,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .unwrap();
        let mut config = bridge.default_character_controller_config();
        config.ground.strafe_speed = 20.0;
        let wall = [NativeCharacterObstacle {
            entity: 1,
            transform: NativeTransform {
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
                ..Default::default()
            },
            bounds_min: NativeVec3 {
                x: -0.5,
                y: -1.0,
                z: -0.5,
            },
            bounds_max: NativeVec3 {
                x: 0.5,
                y: 1.0,
                z: 0.5,
            },
            collision_enabled: true,
            ..Default::default()
        }];
        // From either side, the proposal stops at entity 1's body.
        for direction in [1.0f32, -1.0] {
            let mut position = NativeVec3 {
                x: -1.5 * direction,
                y: 0.95,
                z: 0.0,
            };
            let mut motion = NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 0.95,
                peak_y: 0.95,
                ..Default::default()
            };
            let mut blocked = false;
            for sequence in 1..=20 {
                let step = bridge
                    .propose_character(NativeCharacterStepRequest {
                        tether: NativeCharacterTetherRequest::default(),
                        session,
                        position,
                        motion,
                        support: NativeCharacterSupport::default(),
                        obstacles: wall.as_ptr(),
                        obstacles_len: 1,
                        mesh_instances: std::ptr::null(),
                        mesh_instances_len: 0,
                        config,
                        command: NativeCharacterControllerCommand {
                            movement: Default::default(),
                            planar_intent: NativeVec2 {
                                x: direction,
                                y: 0.0,
                            },
                            heading_yaw_radians: 0.0,
                            jump_pressed: false,
                            jump_held: false,
                            crouch_requested: false,
                            external_velocity: NativeVec3::default(),
                            external_impulse: NativeVec3::default(),
                            step_seconds: 1.0 / 60.0,
                            sequence,
                        },
                    })
                    .unwrap();
                position = step.transform.translation;
                motion = step.motion;
                blocked |= step.contact.present && step.contact.source_entity == 1;
            }
            assert!(blocked, "met entity 1's body moving {direction}");
            assert!(
                position.x.abs() > 0.5,
                "passed entity 1's body: {}",
                position.x
            );
        }
    }

    /// What product-held character motion needs after a far world-origin
    /// rebase (#8806). The product shifts its own positions by the commit
    /// receipt's cell delta; each case steps once with the motion left as it
    /// was and once with the frame-dependent values that C#
    /// `CharacterMotion.Rebased` moves shifted too.
    #[test]
    fn rebased_character_motion_needs_the_origin_delta() {
        const FAR: f32 = 4096.0;
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .unwrap();
        let config = bridge.default_character_controller_config();
        let v = |x, y, z| NativeVec3 { x, y, z };
        let command = |sequence| NativeCharacterControllerCommand {
            movement: Default::default(),
            planar_intent: NativeVec2::default(),
            heading_yaw_radians: 0.0,
            jump_pressed: false,
            jump_held: false,
            crouch_requested: false,
            external_velocity: NativeVec3::default(),
            external_impulse: NativeVec3::default(),
            step_seconds: 1.0 / 60.0,
            sequence,
        };
        let platform = |x: f32, y: f32| NativeCharacterObstacle {
            entity: 2,
            transform: NativeTransform {
                translation: v(x, y, 0.0),
                rotation: NativeQuat {
                    w: 1.0,
                    ..Default::default()
                },
                scale: v(1.0, 1.0, 1.0),
            },
            bounds_min: v(-1.0, -0.25, -1.0),
            bounds_max: v(1.0, 0.25, 1.0),
            collision_enabled: true,
            linear_velocity: v(12.0, 0.0, 0.0),
            angular_velocity: NativeVec3::default(),
        };
        let step = |bridge: &mut RuntimeSpatialBridge,
                    position: NativeVec3,
                    motion: NativeCharacterMotion,
                    obstacle: Option<NativeCharacterObstacle>,
                    tether: NativeCharacterTetherRequest,
                    sequence| {
            let obstacles: Vec<_> = obstacle.into_iter().collect();
            bridge.propose_character(NativeCharacterStepRequest {
                tether,
                session,
                position,
                motion,
                support: obstacle
                    .filter(|_| motion.support_entity_present)
                    .map(|value| NativeCharacterSupport {
                        present: true,
                        lifecycle: NativeCharacterSupportLifecycle::Active,
                        entity: value.entity,
                        transform: value.transform,
                    })
                    .unwrap_or_default(),
                obstacles: obstacles.as_ptr(),
                obstacles_len: obstacles.len(),
                mesh_instances: std::ptr::null(),
                mesh_instances_len: 0,
                config,
                command: command(sequence),
            })
        };
        let add = |a: NativeVec3, b: NativeVec3| v(a.x + b.x, a.y + b.y, a.z + b.z);
        let shift_motion = |mut motion: NativeCharacterMotion, delta: NativeVec3| {
            motion.support_previous_translation = add(motion.support_previous_translation, delta);
            motion.tether_anchor_point = add(motion.tether_anchor_point, delta);
            motion.fall_origin_y += delta.y;
            motion.peak_y += delta.y;
            motion
        };
        let rebase = |bridge: &mut RuntimeSpatialBridge, target: [i64; 3]| {
            let world_origin = crate::world_origin::api(bridge);
            let request = NativeWorldOriginPrepareRequest {
                session,
                target_cell_x: target[0],
                target_cell_y: target[1],
                target_cell_z: target[2],
                entities: std::ptr::null(),
                entities_len: 0,
                exclude_outside_envelope: false,
            };
            let mut prepared = NativeWorldOriginPreparedHandle::default();
            assert_eq!(
                unsafe {
                    (world_origin.prepare)(
                        world_origin.context,
                        &request,
                        &mut prepared,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            let mut receipt = NativeWorldOriginCommitReceipt::default();
            assert_eq!(
                unsafe {
                    (world_origin.commit)(
                        world_origin.context,
                        NativeWorldOriginCommitRequest { prepared },
                        &mut receipt,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            // The same delta rusty-dagger derives: before cell minus after cell.
            v(
                (receipt.origin_before_cell_x - receipt.origin_after_cell_x) as f32,
                (receipt.origin_before_cell_y - receipt.origin_after_cell_y) as f32,
                (receipt.origin_before_cell_z - receipt.origin_after_cell_z) as f32,
            )
        };

        // Support carry: stand on a platform far out, rebase, then the
        // platform moves 0.2 in the new frame.
        let landed = step(
            &mut bridge,
            v(FAR, 1.9, 0.0),
            NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 1.9,
                peak_y: 1.9,
                ..Default::default()
            },
            Some(platform(FAR, 0.75)),
            NativeCharacterTetherRequest::default(),
            1,
        )
        .unwrap();
        assert!(landed.motion.support_entity_present);
        let delta = rebase(&mut bridge, [FAR as i64, 0, 0]);
        assert_eq!((delta.x, delta.y, delta.z), (-FAR, 0.0, 0.0));
        let moved = Some(platform(0.2, 0.75));
        let position = add(landed.transform.translation, delta);
        let unshifted = step(
            &mut bridge,
            position,
            landed.motion,
            moved,
            Default::default(),
            2,
        )
        .unwrap();
        let shifted = step(
            &mut bridge,
            position,
            shift_motion(landed.motion, delta),
            moved,
            Default::default(),
            2,
        )
        .unwrap();
        eprintln!(
            "support: world hash {} -> {}; unshifted carry {:?} displacement {:?}; shifted carry {:?} displacement {:?}",
            landed.motion.collision_world_hash,
            unshifted.motion.collision_world_hash,
            unshifted.platform.carried_displacement,
            unshifted.displacement,
            shifted.platform.carried_displacement,
            shifted.displacement,
        );
        assert!((shifted.platform.carried_displacement.x - 0.2).abs() < 1.0e-3);
        assert!(
            unshifted.displacement.x.abs() > 1_000.0,
            "an unshifted support anchor carries the character by the whole origin delta"
        );

        // Fixed tether with no support: reel in, rebase another FAR, keep reeling.
        let anchor = |x| NativeCharacterTetherRequest {
            enabled: true,
            id: 7,
            fixed_anchor: v(x, 4.0, 0.0),
            maximum_length: 3.0,
            target_length: 2.0,
            reel_speed: 6.0,
            ..Default::default()
        };
        let hanging = NativeCharacterMotion {
            stance: NativeCharacterStance::Standing,
            fall_origin_y: 1.9,
            peak_y: 1.9,
            ..Default::default()
        };
        let mut reeled =
            step(&mut bridge, v(0.0, 1.9, 0.0), hanging, None, anchor(0.0), 3).unwrap();
        for sequence in 4..8 {
            let (position, motion) = (reeled.transform.translation, reeled.motion);
            reeled = step(&mut bridge, position, motion, None, anchor(0.0), sequence).unwrap();
        }
        assert!(reeled.motion.tether_length < 2.6);
        let delta = rebase(&mut bridge, [2 * FAR as i64, 0, 0]);
        let position = add(reeled.transform.translation, delta);
        let unshifted = step(
            &mut bridge,
            position,
            reeled.motion,
            None,
            anchor(delta.x),
            8,
        )
        .unwrap();
        let shifted = step(
            &mut bridge,
            position,
            shift_motion(reeled.motion, delta),
            None,
            anchor(delta.x),
            8,
        )
        .unwrap();
        eprintln!(
            "tether: reeled {} -> unshifted {} shifted {}",
            reeled.motion.tether_length,
            unshifted.motion.tether_length,
            shifted.motion.tether_length,
        );
        assert!(shifted.motion.tether_length < reeled.motion.tether_length);
        assert!(
            unshifted.motion.tether_length > reeled.motion.tether_length,
            "an unshifted anchor reattaches the rope at full length"
        );

        // Falling: airborne 8 above the old frame, rebase one cell up in Y.
        let falling = step(
            &mut bridge,
            v(0.0, 12.0, 0.0),
            NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 12.0,
                peak_y: 12.0,
                ..Default::default()
            },
            None,
            Default::default(),
            9,
        )
        .unwrap();
        let delta = rebase(&mut bridge, [2 * FAR as i64, 8, 0]);
        let position = add(falling.transform.translation, delta);
        let unshifted = step(
            &mut bridge,
            position,
            falling.motion,
            None,
            Default::default(),
            10,
        )
        .unwrap();
        let shifted = step(
            &mut bridge,
            position,
            shift_motion(falling.motion, delta),
            None,
            Default::default(),
            10,
        )
        .unwrap();
        eprintln!(
            "fall: y {} peak unshifted {} shifted {}",
            unshifted.transform.translation.y, unshifted.motion.peak_y, shifted.motion.peak_y,
        );
        assert!((shifted.motion.peak_y - 4.0).abs() < 1.0e-3);
        assert!(
            (unshifted.motion.peak_y - 12.0).abs() < 1.0e-3,
            "an unshifted peak overstates the landing fall by the Y delta"
        );
    }

    fn continuation_step(
        config: NativeCharacterControllerConfig,
        session: NativeSpatialSessionHandle,
        position: NativeVec3,
        motion: NativeCharacterMotion,
        sequence: u64,
    ) -> NativeCharacterStepRequest {
        NativeCharacterStepRequest {
            tether: NativeCharacterTetherRequest::default(),
            session,
            position,
            motion,
            support: NativeCharacterSupport::default(),
            obstacles: std::ptr::null(),
            obstacles_len: 0,
            mesh_instances: std::ptr::null(),
            mesh_instances_len: 0,
            config,
            command: NativeCharacterControllerCommand {
                movement: Default::default(),
                planar_intent: NativeVec2::default(),
                heading_yaw_radians: 0.0,
                jump_pressed: false,
                jump_held: false,
                crouch_requested: false,
                external_velocity: NativeVec3::default(),
                external_impulse: NativeVec3::default(),
                step_seconds: 1.0 / 60.0,
                sequence,
            },
        }
    }

    fn continuation_motion_at(y: f32) -> NativeCharacterMotion {
        NativeCharacterMotion {
            stance: NativeCharacterStance::Standing,
            fall_origin_y: y,
            peak_y: y,
            ..Default::default()
        }
    }

    fn set_continuation_floor(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
    ) {
        let edits = (-2..=2)
            .flat_map(|x| (-2..=2).map(move |z| (x, z)))
            .map(|(x, z)| NativeVoxelEdit {
                state: 0,
                kind: NativeVoxelEditKind::Set,
                address: NativeVoxelAddress { x, y: 0, z },
                material_slot: 1,
            })
            .collect::<Vec<_>>();
        let voxel_api = crate::voxel::api(bridge);
        let mut receipt = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (voxel_api.apply_edits)(
                    voxel_api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edits.as_ptr(),
                        edits_len: edits.len(),
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
    }

    #[test]
    fn character_continuation_capture_takes_only_the_named_step() {
        let mut bridge = RuntimeSpatialBridge::new();
        let config = bridge.default_character_controller_config();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 16,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("session creates");
        let player = bridge
            .propose_character(continuation_step(
                config,
                session,
                NativeVec3 {
                    x: 0.0,
                    y: 3.0,
                    z: 0.0,
                },
                continuation_motion_at(3.0),
                1,
            ))
            .expect("player step succeeds");
        assert!(bridge
            .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
                session,
                expected_generation: player.generation + 1,
            })
            .is_err());

        // An edit between the step and the capture leaves the captured motion
        // what the next step starts from.
        set_continuation_floor(&mut bridge, session);
        let checkpoint = bridge
            .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
                session,
                expected_generation: player.generation,
            })
            .expect("the latest step captures after an edit");
        assert_eq!(checkpoint.source_generation, player.generation);
        assert_eq!(checkpoint.motion.last_command_sequence, 1);
        assert_eq!(
            checkpoint.motion.collision_world_hash,
            player.motion.collision_world_hash
        );

        // The session's latest step is now another character's: capturing the
        // player's generation must not return that character's motion.
        let other = bridge
            .propose_character(continuation_step(
                config,
                session,
                NativeVec3 {
                    x: 0.0,
                    y: 8.0,
                    z: 0.0,
                },
                continuation_motion_at(8.0),
                7,
            ))
            .expect("another character's step succeeds");
        assert_ne!(other.generation, player.generation);
        assert!(bridge
            .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
                session,
                expected_generation: player.generation,
            })
            .is_err());
    }

    #[test]
    fn character_continuation_checkpoint_resumes_airborne_motion_in_a_new_session() {
        let mut bridge = RuntimeSpatialBridge::new();
        let config = bridge.default_character_controller_config();
        let session_config = NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 16,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        };
        let source = bridge
            .create(session_config)
            .expect("source session creates");
        let start = NativeVec3 {
            x: 0.0,
            y: 3.0,
            z: 0.0,
        };
        let first = bridge
            .propose_character(continuation_step(
                config,
                source,
                start,
                continuation_motion_at(3.0),
                1,
            ))
            .expect("airborne source step succeeds");
        assert!(!first.motion.grounded);
        let checkpoint = bridge
            .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
                session: source,
                expected_generation: first.generation,
            })
            .expect("latest admitted continuation captures");

        let target = bridge
            .create(session_config)
            .expect("target session creates");
        let uninterrupted = bridge
            .propose_character(continuation_step(
                config,
                source,
                first.transform.translation,
                first.motion,
                2,
            ))
            .expect("uninterrupted airborne continuation succeeds");
        let resumed = bridge
            .propose_character(continuation_step(
                checkpoint.config,
                target,
                first.transform.translation,
                checkpoint.motion,
                2,
            ))
            .expect("resumed airborne continuation succeeds");
        assert_eq!(resumed.motion.grounded, uninterrupted.motion.grounded);
        assert_eq!(resumed.motion.last_command_sequence, 2);
        assert!(
            (resumed.motion.controlled_velocity.y - uninterrupted.motion.controlled_velocity.y)
                .abs()
                < 1.0e-5
        );
        assert!(
            (resumed.transform.translation.y - uninterrupted.transform.translation.y).abs()
                < 1.0e-5
        );
    }

    #[test]
    fn character_continuation_in_a_differently_sized_session_probes_its_collision() {
        // The same cells at another voxel size are other collision. Nothing in
        // the checkpoint's motion is counted in cells, and the next step
        // probes the ground it finds.
        let mut bridge = RuntimeSpatialBridge::new();
        let config = bridge.default_character_controller_config();
        let session_config = NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 16,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        };
        let source = bridge
            .create(session_config)
            .expect("source session creates");
        set_continuation_floor(&mut bridge, source);
        // Standing on the 1 m floor, whose top is at y = 1.
        let standing = NativeVec3 {
            x: 0.0,
            y: 1.9,
            z: 0.0,
        };
        let first = bridge
            .propose_character(continuation_step(
                config,
                source,
                standing,
                continuation_motion_at(1.9),
                1,
            ))
            .expect("source step succeeds");
        assert!(first.motion.grounded);
        let checkpoint = bridge
            .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
                session: source,
                expected_generation: first.generation,
            })
            .expect("grounded continuation captures");

        let resume_in = |bridge: &mut RuntimeSpatialBridge, session_config| {
            let target = bridge.create(session_config).expect("target creates");
            set_continuation_floor(bridge, target);
            bridge
                .propose_character(continuation_step(
                    checkpoint.config,
                    target,
                    first.transform.translation,
                    checkpoint.motion,
                    2,
                ))
                .expect("resumed step succeeds")
        };
        let same = resume_in(&mut bridge, session_config);
        assert!(same.motion.grounded);
        // At 0.5 m the floor's top is at y = 0.5, beyond the floor snap.
        let smaller = resume_in(
            &mut bridge,
            NativeSpatialSessionConfig {
                collision_voxel_size: 0.5,
                ..session_config
            },
        );
        assert!(!smaller.motion.grounded);
    }

    #[test]
    fn character_continuation_checkpoint_resumes_grounded_support_motion() {
        let mut bridge = RuntimeSpatialBridge::new();
        let config = bridge.default_character_controller_config();
        let session_config = NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 16,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        };
        let source = bridge
            .create(session_config)
            .expect("source session creates");
        let target = bridge
            .create(session_config)
            .expect("target session creates");
        let platform = NativeCharacterObstacle {
            entity: 2,
            transform: NativeTransform {
                translation: NativeVec3 {
                    x: 0.0,
                    y: 0.75,
                    z: 0.0,
                },
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
            bounds_min: NativeVec3 {
                x: -1.0,
                y: -0.25,
                z: -1.0,
            },
            bounds_max: NativeVec3 {
                x: 1.0,
                y: 0.25,
                z: 1.0,
            },
            collision_enabled: true,
            linear_velocity: NativeVec3::default(),
            angular_velocity: NativeVec3::default(),
        };
        let obstacles = [platform];
        let first = bridge
            .propose_character(NativeCharacterStepRequest {
                tether: NativeCharacterTetherRequest::default(),
                session: source,
                position: NativeVec3 {
                    x: 0.0,
                    y: 1.9,
                    z: 0.0,
                },
                motion: NativeCharacterMotion {
                    stance: NativeCharacterStance::Standing,
                    fall_origin_y: 1.9,
                    peak_y: 1.9,
                    ..Default::default()
                },
                support: NativeCharacterSupport::default(),
                obstacles: obstacles.as_ptr(),
                obstacles_len: obstacles.len(),
                mesh_instances: std::ptr::null(),
                mesh_instances_len: 0,
                config,
                command: NativeCharacterControllerCommand {
                    movement: Default::default(),
                    planar_intent: NativeVec2::default(),
                    heading_yaw_radians: 0.0,
                    jump_pressed: false,
                    jump_held: false,
                    crouch_requested: false,
                    external_velocity: NativeVec3::default(),
                    external_impulse: NativeVec3::default(),
                    step_seconds: 1.0 / 60.0,
                    sequence: 1,
                },
            })
            .expect("source lands on support");
        assert!(first.motion.grounded && first.motion.support_entity_present);
        let checkpoint = bridge
            .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
                session: source,
                expected_generation: first.generation,
            })
            .expect("grounded continuation captures");
        let support = NativeCharacterSupport {
            present: true,
            lifecycle: NativeCharacterSupportLifecycle::Active,
            entity: 2,
            transform: platform.transform,
        };
        let next = |session, motion| NativeCharacterStepRequest {
            tether: NativeCharacterTetherRequest::default(),
            session,
            position: first.transform.translation,
            motion,
            support,
            obstacles: obstacles.as_ptr(),
            obstacles_len: obstacles.len(),
            mesh_instances: std::ptr::null(),
            mesh_instances_len: 0,
            config,
            command: NativeCharacterControllerCommand {
                movement: Default::default(),
                planar_intent: NativeVec2::default(),
                heading_yaw_radians: 0.0,
                jump_pressed: false,
                jump_held: false,
                crouch_requested: false,
                external_velocity: NativeVec3::default(),
                external_impulse: NativeVec3::default(),
                step_seconds: 1.0 / 60.0,
                sequence: 2,
            },
        };
        let uninterrupted = bridge
            .propose_character(next(source, first.motion))
            .expect("uninterrupted grounded continuation succeeds");
        let resumed = bridge
            .propose_character(next(target, checkpoint.motion))
            .expect("resumed grounded continuation succeeds");
        assert!(resumed.motion.grounded && resumed.motion.support_entity_present);
        assert_eq!(
            resumed.motion.support_entity,
            uninterrupted.motion.support_entity
        );
        assert_eq!(
            resumed.motion.last_command_sequence,
            uninterrupted.motion.last_command_sequence
        );
        assert!(
            (resumed.transform.translation.y - uninterrupted.transform.translation.y).abs()
                < 1.0e-5
        );
    }

    #[test]
    fn placements_share_one_admitted_artifact_per_content_digest() {
        // A strip of `columns` walkable 1 m cells floored by two triangles.
        let strip = |columns: usize| -> crate::ContentBytes {
            let cells: Vec<String> = (0..columns)
                .map(|column| {
                    format!(r#"{{"column":{column},"row":0,"level":0,"supportHeight":0.0,"walkable":true}}"#)
                })
                .collect();
            crate::ContentBytes::from(format!(
                r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/strip","bounds":{{"min":[0.0,-1.0,0.0],"max":[{columns}.0,1.0,1.0]}},"collision":{{"positions":[[0.0,0.0,0.0],[{columns}.0,0.0,0.0],[0.0,0.0,1.0],[{columns}.0,0.0,1.0]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/strip","config":{{"schemaVersion":1,"cellSize":1.0,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
                cells.join(",")
            ).into_bytes())
        };
        let path = "spatial/strip.json";
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
            path.to_owned(),
            strip(3),
        )]));
        let open = |content: &mut crate::content::RuntimeContentBridge| {
            let api = crate::content::api(content);
            let mut reference = NativeContentReferenceHandle::default();
            assert_eq!(
                unsafe {
                    (api.open_reference)(
                        api.context,
                        &NativeContentOpenRequest {
                            path: NativeUtf8Slice {
                                bytes: path.as_ptr(),
                                len: path.len(),
                            },
                        },
                        &mut reference,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            reference
        };
        let (first, second) = (open(&mut content), open(&mut content));
        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_content(&content);
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("session creates");
        let place = |id, content, column_offset| NativeSpatialContentArtifactInstance {
            id,
            content,
            column_offset,
            level_offset: 0,
            row_offset: 0,
            quarter_turns: 0,
            translation: NativeVec3::default(),
        };
        let residency = |bridge: &mut RuntimeSpatialBridge,
                         admitted: &[NativeSpatialContentArtifactInstance],
                         removed: &[u64]| {
            bridge
                .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                    session,
                    admitted: admitted.as_ptr(),
                    admitted_len: admitted.len(),
                    removed: removed.as_ptr(),
                    removed_len: removed.len(),
                    navigation_grid_id: 7,
                    navigation_chunk_size: 8,
                    navigation_max_step_cells: 1,
                    deferred: false,
                })
                .expect("placements admit")
        };

        // The base, two placements in one call and one more in a later call
        // through another reference all use the one admitted form.
        bridge
            .replace_content_artifact(&NativeSpatialContentArtifactReplaceRequest {
                session,
                content: first,
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
            })
            .expect("base admits");
        residency(&mut bridge, &[place(1, first, 3), place(2, first, 6)], &[]);
        residency(&mut bridge, &[place(3, second, 9)], &[]);
        let composition = &bridge.sessions[&session.value].content;
        let base = &composition.base.as_ref().expect("base artifact").1;
        for id in [1, 2, 3] {
            assert!(Arc::ptr_eq(base, &composition.placed[&id].content));
        }

        // A reloaded file is other bytes: a reference to it admits its own
        // form, and the resident placements keep the one they were placed
        // with.
        content.reload(BTreeMap::from([(path.to_owned(), strip(5))]));
        bridge.bind_content(&content);
        let reloaded = open(&mut content);
        let receipt = residency(&mut bridge, &[place(4, reloaded, 12)], &[]);
        assert_eq!(receipt.navigation_cell_count, 4 * 3 + 5);
        let composition = &bridge.sessions[&session.value].content;
        let original = &composition.placed[&1].content;
        let changed = &composition.placed[&4].content;
        assert!(!Arc::ptr_eq(original, changed));
        assert_eq!(original.navigation.cells.len(), 3);
        assert_eq!(changed.navigation.cells.len(), 5);
        assert_ne!(original.asset(), changed.asset());

        // A form no session uses any more is let go.
        let released = Arc::downgrade(changed);
        residency(&mut bridge, &[], &[4]);
        assert!(released.upgrade().is_none());
    }

    #[test]
    fn spatial_content_is_admitted_once_per_file() {
        let path = "floor.json";
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
            path.to_owned(),
            spatial_artifact("floor", 1.0, &[(0, 0, 0, 0.0)]),
        )]));
        let cache = std::sync::Mutex::new(ContentAdmissions::default());
        let first =
            admit_content(&cache, &content.retained_path(path).unwrap(), None).expect("admitted");
        let again =
            admit_content(&cache, &content.retained_path(path).unwrap(), None).expect("admitted");
        assert!(Arc::ptr_eq(&first, &again), "one admission per file");
        assert_eq!(first.asset_id, StaticMeshAssetId(u64::MAX));
        assert_eq!(first.asset(), Some(first.asset_id));

        // A reloaded file is a new admission with the next id.
        content.reload(BTreeMap::from([(
            path.to_owned(),
            spatial_artifact("floor", 1.0, &[(0, 0, 0, 0.0), (1, 0, 0, 0.0)]),
        )]));
        let reloaded =
            admit_content(&cache, &content.retained_path(path).unwrap(), None).expect("admitted");
        assert!(!Arc::ptr_eq(&first, &reloaded));
        assert_eq!(reloaded.asset_id, StaticMeshAssetId(u64::MAX - 1));
        assert_eq!(reloaded.navigation.cells.len(), 2);
    }

    #[test]
    fn two_loose_files_with_equal_bytes_share_one_admission() {
        let floor = spatial_artifact("floor", 1.0, &[(0, 0, 0, 0.0)]);
        let content = crate::content::RuntimeContentBridge::new(BTreeMap::from([
            ("a/floor.json".to_owned(), floor.clone()),
            ("b/floor.json".to_owned(), floor),
        ]));
        let cache = std::sync::Mutex::new(ContentAdmissions::default());
        let admit = |path| {
            admit_content(&cache, &content.retained_path(path).unwrap(), None).expect("admitted")
        };
        let (one, two) = (admit("a/floor.json"), admit("b/floor.json"));
        assert!(
            Arc::ptr_eq(&one, &two),
            "equal stated digests share one admission"
        );
        assert_eq!(cache.lock().unwrap().assets_taken, 1);
    }

    #[test]
    fn two_references_to_one_bundle_file_share_one_admission() {
        use sha2::Digest as _;
        // A staged build bundle, whose inventory states each file's SHA-256
        // as `rusty dev` staging and packing write it.
        let directory = tempfile::tempdir().unwrap();
        let bytes = spatial_artifact("floor", 1.0, &[(0, 0, 0, 0.0)]);
        std::fs::create_dir(directory.path().join("levels")).unwrap();
        std::fs::write(directory.path().join("levels/floor.json"), bytes.as_ref()).unwrap();
        std::fs::write(
            directory.path().join(".rusty-bundles.json"),
            serde_json::to_vec(
                &serde_json::json!({"bundles": [{"id": "levels", "root": "levels",
                "files": [{"path": "floor.json", "byteLength": bytes.len(),
                    "sha256": format!("{:x}", sha2::Sha256::digest(bytes.as_ref()))}]}]}),
            )
            .unwrap(),
        )
        .unwrap();
        let bundles = crate::content::ProductContentBundles::admit(
            &product_container::ProductSource::open(directory.path()).unwrap(),
            "",
        )
        .unwrap();
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::new());
        content.bind_bundles(bundles);
        let api = crate::content::api(&mut content);
        let mut bundle = csharp_engine_abi::NativeContentBundleHandle::default();
        assert_eq!(
            unsafe {
                (api.open_bundle)(
                    api.context,
                    &csharp_engine_abi::NativeContentBundleOpenRequest { id: utf8("levels") },
                    &mut bundle,
                )
            },
            ABI_OK
        );
        let reference = || {
            let mut reference = NativeContentReferenceHandle::default();
            assert_eq!(
                unsafe {
                    (api.open_bundle_reference)(
                        api.context,
                        &csharp_engine_abi::NativeContentBundleReferenceRequest {
                            bundle,
                            path: utf8("floor.json"),
                        },
                        &mut reference,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            reference
        };
        let (first, second) = (reference(), reference());
        assert_ne!(first.value, second.value);

        let cache = std::sync::Mutex::new(ContentAdmissions::default());
        let admit = |handle| {
            admit_content(&cache, &content.retained_content(handle).unwrap(), None)
                .expect("admitted")
        };
        let (one, two) = (admit(first), admit(second));
        assert!(Arc::ptr_eq(&one, &two), "one admission per bundle file");
        assert_eq!(one.asset_id, two.asset_id);
        assert_eq!(cache.lock().unwrap().assets_taken, 1);
    }

    /// A spatial content artifact of 1 m cells `(column, row, level,
    /// support)` at `level_quantum`, floored by two triangles.
    fn spatial_artifact(
        name: &str,
        level_quantum: f64,
        cells: &[(i64, i64, i64, f64)],
    ) -> crate::ContentBytes {
        let width = cells.iter().map(|cell| cell.0 + 1).max().unwrap_or(1);
        let depth = cells.iter().map(|cell| cell.1 + 1).max().unwrap_or(1);
        let cells: Vec<String> = cells
            .iter()
            .map(|(column, row, level, support)| {
                format!(r#"{{"column":{column},"row":{row},"level":{level},"supportHeight":{support:?},"walkable":true}}"#)
            })
            .collect();
        crate::ContentBytes::from(format!(
            r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/{name}","bounds":{{"min":[0.0,-1.0,0.0],"max":[{width}.0,1.0,{depth}.0]}},"collision":{{"positions":[[0.0,0.0,0.0],[{width}.0,0.0,0.0],[0.0,0.0,{depth}.0],[{width}.0,0.0,{depth}.0]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/{name}","config":{{"schemaVersion":1,"cellSize":1.0,"levelQuantum":{level_quantum:?},"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
            cells.join(",")
        ).into_bytes())
    }

    fn open_content(
        content: &mut crate::content::RuntimeContentBridge,
        path: &str,
    ) -> NativeContentReferenceHandle {
        let api = crate::content::api(content);
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.open_reference)(
                    api.context,
                    &NativeContentOpenRequest { path: utf8(path) },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        reference
    }

    /// Everything a composed navigation answers queries from.
    #[allow(clippy::type_complexity)]
    fn composed_navigation_view(
        navigation: &NavigationState,
    ) -> (
        (
            VoxelGridSpec,
            u64,
            Vec<VoxelCoord>,
            u8,
            [u64; 3],
            u64,
            NavTraversalOverlay,
        ),
        (
            u64,
            Vec<(VoxelCoord, u64, [u64; 2])>,
            bool,
            Vec<([i64; 2], VoxelCoord)>,
        ),
    ) {
        let vertical = navigation
            .vertical_mapping
            .as_ref()
            .expect("composed mapping");
        assert_eq!(
            vertical.support_heights.keys().collect::<Vec<_>>(),
            vertical.cell_centers.keys().collect::<Vec<_>>()
        );
        (
            (
                navigation.projection.grid(),
                navigation.projection_hash,
                navigation.projection.walkable_cells().collect(),
                navigation.policy.max_step_cells,
                navigation.grid_origin.map(f64::to_bits),
                navigation.revision,
                navigation.traversal.clone(),
            ),
            (
                vertical.level_quantum.to_bits(),
                vertical
                    .support_heights
                    .iter()
                    .map(|(cell, support)| {
                        (
                            *cell,
                            support.to_bits(),
                            vertical.cell_centers[cell].map(f64::to_bits),
                        )
                    })
                    .collect(),
                vertical.has_continuous_horizontal_translation,
                vertical.columns.iter().copied().collect(),
            ),
        )
    }

    /// The cells a position query may answer for `position`, read from
    /// every support rather than the column lookup: the nearest support
    /// across, then in height, whose footprint (the integer cell, or the cell
    /// around a translated centre) lies within a cell of it and whose height
    /// is within a step (`max_step_cells` levels, at least one).
    fn composed_position_cells(navigation: &NavigationState, position: Vec3) -> Vec<VoxelCoord> {
        let vertical = navigation.vertical_mapping.as_ref().unwrap();
        let [px, y, pz] =
            navigation.grid_position([position.x, position.y, position.z].map(f64::from));
        let grid = navigation.projection.grid();
        let base = grid.world_to_voxel(core_space::WorldPos::new(px, y, pz));
        let cell_size = grid.voxel_size();
        let step = f64::from(navigation.policy.max_step_cells.max(1)) * vertical.level_quantum;
        let keyed: Vec<((f64, f64), VoxelCoord)> = vertical
            .support_heights
            .iter()
            .filter_map(|(&cell, &support)| {
                let [low_x, low_z] = if vertical.has_continuous_horizontal_translation {
                    vertical.cell_centers[&cell].map(|center| center - cell_size * 0.5)
                } else {
                    [cell.x as f64 * cell_size, cell.z as f64 * cell_size]
                };
                let across = (low_x - px)
                    .max(px - (low_x + cell_size))
                    .max(0.0)
                    .hypot((low_z - pz).max(pz - (low_z + cell_size)).max(0.0));
                let rise = (y - support).abs();
                (across <= cell_size && rise <= step).then_some(((across, rise), cell))
            })
            .collect();
        let Some(&(best, _)) = keyed.iter().min_by(|(left, _), (right, _)| {
            left.0.total_cmp(&right.0).then(left.1.total_cmp(&right.1))
        }) else {
            return vec![VoxelCoord::new(base.x, i64::MIN, base.z)];
        };
        keyed
            .into_iter()
            .filter(|(key, _)| *key == best)
            .map(|(_, cell)| cell)
            .collect()
    }

    #[test]
    fn residency_recomposes_only_changed_artifacts_as_a_whole_composition_would() {
        let paths = [
            "spatial/a.json",
            "spatial/b.json",
            "spatial/c.json",
            "spatial/d.json",
            "spatial/e.json",
            "spatial/f.json",
        ];
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([
            // A base with a cell it declares twice and two levels.
            (
                paths[0].to_owned(),
                spatial_artifact(
                    "a",
                    0.25,
                    &[
                        (0, 0, 0, 0.0),
                        (1, 0, 0, 0.25),
                        (2, 0, 1, 0.5),
                        (1, 0, 0, 0.5),
                        (0, 1, 0, 0.0),
                    ],
                ),
            ),
            (
                paths[1].to_owned(),
                spatial_artifact(
                    "b",
                    0.25,
                    &[(0, 0, 0, 0.5), (1, 0, 0, 0.0), (0, 1, 0, 0.25)],
                ),
            ),
            // The same supports as the base: overlaps tie.
            (
                paths[2].to_owned(),
                spatial_artifact(
                    "c",
                    0.25,
                    &[(0, 0, 0, 0.0), (1, 0, 0, 0.25), (0, 1, 0, 0.0)],
                ),
            ),
            // Another level quantum.
            (
                paths[3].to_owned(),
                spatial_artifact("d", 0.5, &[(0, 0, 0, 0.0)]),
            ),
            // A wider floor, and one small cell to translate beside it.
            (
                paths[4].to_owned(),
                spatial_artifact(
                    "e",
                    0.25,
                    &(0..6)
                        .flat_map(|column| (0..6).map(move |row| (column, row, 0, 0.0)))
                        .collect::<Vec<_>>(),
                ),
            ),
            (
                paths[5].to_owned(),
                spatial_artifact("f", 0.25, &[(0, 0, 0, 0.5)]),
            ),
        ]));
        let [a, b, c, d, e, f] = paths.map(|path| open_content(&mut content, path));
        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_content(&content);
        let session = create_session(&api(&mut bridge));
        let place =
            |id, content, [column, level, row]: [i64; 3], quarter_turns, [x, y, z]: [f32; 3]| {
                NativeSpatialContentArtifactInstance {
                    id,
                    content,
                    column_offset: column,
                    level_offset: level,
                    row_offset: row,
                    quarter_turns,
                    translation: NativeVec3 { x, y, z },
                }
            };
        let residency = |bridge: &mut RuntimeSpatialBridge,
                         admitted: &[NativeSpatialContentArtifactInstance],
                         removed: &[u64]| {
            bridge.apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: admitted.as_ptr(),
                admitted_len: admitted.len(),
                removed: removed.as_ptr(),
                removed_len: removed.len(),
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
                deferred: false,
            })
        };
        let remove_instances = |bridge: &mut RuntimeSpatialBridge, removed: &[u64]| {
            bridge
                .apply_collision_residency(&NativeCollisionResidencyRequest {
                    session,
                    assets: std::ptr::null(),
                    assets_len: 0,
                    vertices: std::ptr::null(),
                    vertices_len: 0,
                    triangles: std::ptr::null(),
                    triangles_len: 0,
                    instances: std::ptr::null(),
                    instances_len: 0,
                    removed_assets: std::ptr::null(),
                    removed_assets_len: 0,
                    removed_instances: removed.as_ptr(),
                    removed_instances_len: removed.len(),
                    deferred: false,
                })
                .expect("collision residency applies");
        };
        // The installed navigation against the whole composition composed
        // afresh.
        let assert_whole = |bridge: &RuntimeSpatialBridge| {
            let session = &bridge.sessions[&session.value];
            let navigation = session.navigation.as_ref().expect("composed navigation");
            let whole = compose_content_navigation(
                navigation.projection.grid(),
                navigation.policy.max_step_cells,
                navigation.grid_origin,
                navigation.revision,
                session
                    .content
                    .base
                    .as_ref()
                    .map(|(_, content)| &content.navigation),
                session.content.placed.values(),
            )
            .expect("the composition composes");
            assert_eq!(
                composed_navigation_view(navigation),
                composed_navigation_view(&whole)
            );
            // Positions over every cell, changed or not, find what the
            // supports say they should.
            for x in (-16..72).map(|step| step as f32 * 0.25 + 0.1) {
                for z in (-16..72).map(|step| step as f32 * 0.25 + 0.1) {
                    for y in [0.0, 0.3, 1.0] {
                        let position = Vec3::new(x, y, z);
                        let cell = navigation.world_cell(position);
                        assert!(
                            composed_position_cells(navigation, position).contains(&cell),
                            "{position:?} found {cell:?}"
                        );
                    }
                }
            }
            navigation.projection.walkable_len()
        };
        let continuous = |bridge: &RuntimeSpatialBridge| {
            bridge.sessions[&session.value]
                .navigation
                .as_ref()
                .unwrap()
                .vertical_mapping
                .as_ref()
                .unwrap()
                .has_continuous_horizontal_translation
        };

        bridge
            .replace_content_artifact(&NativeSpatialContentArtifactReplaceRequest {
                session,
                content: a,
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
            })
            .expect("base admits");
        assert_whole(&bridge);
        let quarter = [0.25, 0.125, 0.25];
        residency(
            &mut bridge,
            &[
                place(1, b, [1, 0, 0], 0, [0.0; 3]),
                place(2, c, [0, 0, 1], 1, [0.0; 3]),
                place(3, a, [2, 1, 0], 0, quarter),
            ],
            &[],
        )
        .unwrap();
        assert_whole(&bridge);
        assert!(continuous(&bridge));
        // Replace one, remove another, and tie with the base.
        residency(&mut bridge, &[place(2, b, [0, 0, 1], 2, [0.0; 3])], &[1]).unwrap();
        assert_whole(&bridge);
        residency(&mut bridge, &[place(4, c, [0, 0, 0], 0, [0.0; 3])], &[]).unwrap();
        assert_whole(&bridge);
        residency(&mut bridge, &[place(1, b, [1, 0, 0], 3, [0.0; 3])], &[4]).unwrap();
        assert_whole(&bridge);
        // Ties whose centres differ: the earliest layer's centre holds.
        let across = [0.25, 0.0, 0.0];
        residency(
            &mut bridge,
            &[
                place(4, c, [0, 0, 0], 0, across),
                place(7, c, [0, 0, 0], 0, [0.0; 3]),
            ],
            &[],
        )
        .unwrap();
        assert_whole(&bridge);
        residency(&mut bridge, &[place(4, c, [0, 0, 0], 0, [0.0; 3])], &[7]).unwrap();
        assert_whole(&bridge);
        residency(&mut bridge, &[place(7, c, [0, 0, 0], 0, across)], &[]).unwrap();
        assert_whole(&bridge);
        // Another grid composes it whole.
        bridge
            .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: std::ptr::null(),
                admitted_len: 0,
                removed: std::ptr::null(),
                removed_len: 0,
                navigation_grid_id: 8,
                navigation_chunk_size: 4,
                navigation_max_step_cells: 2,
                deferred: false,
            })
            .unwrap();
        assert_whole(&bridge);

        // A refusal changes nothing.
        let unchanged = |bridge: &RuntimeSpatialBridge| {
            let held = &bridge.sessions[&session.value];
            (
                composed_navigation_view(held.navigation.as_ref().unwrap()),
                held.navigation_revision,
                held.scene.static_mesh_collision_revision(),
                held.content.placed.keys().copied().collect::<Vec<_>>(),
                bridge.collision_source.cursor_identity(session).unwrap(),
            )
        };
        let before = unchanged(&bridge);
        assert_eq!(
            residency(&mut bridge, &[place(5, d, [5, 0, 5], 0, [0.0; 3])], &[1])
                .unwrap_err()
                .code(),
            "CSHARP_SPATIAL_CONTENT_NAVIGATION_GRID"
        );
        assert_eq!(unchanged(&bridge), before);

        // Collision residency takes out placed artifacts, then the base.
        remove_instances(&mut bridge, &[3, 7]);
        assert_whole(&bridge);
        let base_instance = bridge.sessions[&session.value]
            .content
            .base
            .as_ref()
            .unwrap()
            .1
            .asset()
            .unwrap()
            .0;
        remove_instances(&mut bridge, &[base_instance]);
        assert!(bridge.sessions[&session.value].content.base.is_none());
        assert_whole(&bridge);
        // The last translated artifact is gone: positions look up their own
        // column again.
        assert!(!continuous(&bridge));
        // A translated arrival looks them up by footprint again.
        residency(&mut bridge, &[place(6, a, [-3, 0, 0], 0, quarter)], &[]).unwrap();
        assert_whole(&bridge);
        assert!(continuous(&bridge));
        // Beside a wider aligned floor, one small translated cell arrives
        // and leaves, by content residency and by collision residency,
        // changing only its own cell.
        residency(&mut bridge, &[place(8, e, [8, 0, 8], 0, [0.0; 3])], &[6]).unwrap();
        assert!(assert_whole(&bridge) > 36);
        assert!(!continuous(&bridge));
        let small = place(9, f, [9, 1, 9], 0, [0.25, 0.0, 0.0]);
        residency(&mut bridge, &[small], &[]).unwrap();
        assert_whole(&bridge);
        assert!(continuous(&bridge));
        residency(&mut bridge, &[], &[9]).unwrap();
        assert_whole(&bridge);
        assert!(!continuous(&bridge));
        // Its centre further than the next column over.
        let small = place(9, f, [9, 1, 9], 0, [2.75, 0.0, 0.0]);
        residency(&mut bridge, &[small], &[]).unwrap();
        assert_whole(&bridge);
        remove_instances(&mut bridge, &[9]);
        assert_whole(&bridge);
        assert!(!continuous(&bridge));
        // Removing everything leaves an empty composition; another level
        // quantum may start it again.
        residency(&mut bridge, &[], &[1, 2, 4, 6, 7, 8]).unwrap();
        assert_eq!(assert_whole(&bridge), 0);
        residency(&mut bridge, &[place(5, d, [5, 0, 5], 0, [0.0; 3])], &[]).unwrap();
        assert_eq!(assert_whole(&bridge), 1);
    }

    /// Content navigation, however it arrives, replaces only the collision
    /// grid on its own id: the others stand beside it, a grid id stands in
    /// one place, and naming the composition's grid clears it alone.
    #[test]
    fn content_residency_replaces_only_its_own_grid() {
        let path = "spatial/a.json";
        for (content_grid, deferred) in [(1, false), (7, false), (1, true), (7, true)] {
            let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
                path.to_owned(),
                spatial_artifact("a", 0.25, &[(0, 0, 0, 0.0), (1, 0, 0, 0.0)]),
            )]));
            let artifact = open_content(&mut content, path);
            let mut bridge = RuntimeSpatialBridge::new();
            bridge.bind_content(&content);
            let session = create_session(&api(&mut bridge));
            for grid_id in [1, 2] {
                let mut publish = collision_navigation_request(session);
                publish.config.grid_id = grid_id;
                bridge.replace_collision_navigation(&publish).unwrap();
            }
            let admitted = [NativeSpatialContentArtifactInstance {
                id: 1,
                content: artifact,
                column_offset: 0,
                level_offset: 0,
                row_offset: 0,
                quarter_turns: 0,
                translation: NativeVec3::default(),
            }];
            bridge
                .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                    session,
                    admitted: admitted.as_ptr(),
                    admitted_len: admitted.len(),
                    removed: std::ptr::null(),
                    removed_len: 0,
                    navigation_grid_id: content_grid,
                    navigation_chunk_size: 8,
                    navigation_max_step_cells: 1,
                    deferred,
                })
                .unwrap();
            bridge.settle_deferred(session).unwrap();

            let held = |bridge: &mut RuntimeSpatialBridge| {
                let grids = bridge
                    .read_navigation_grids(NativeNavigationGridsRequest { session })
                    .unwrap();
                unsafe { std::slice::from_raw_parts(grids.grids, grids.grids_len) }
                    .iter()
                    .map(|grid| grid.grid_id)
                    .collect::<Vec<_>>()
            };
            let mut all = vec![1, 2, content_grid];
            all.sort_unstable();
            all.dedup();
            assert_eq!(held(&mut bridge), all, "deferred: {deferred}");
            bridge
                .clear_navigation(NativeNavigationClearRequest {
                    session,
                    grid_id: content_grid,
                })
                .unwrap();
            all.retain(|grid| *grid != content_grid);
            assert_eq!(held(&mut bridge), all, "deferred: {deferred}");
            assert!(!bridge.sessions[&session.value].content.active);
            let projection = bridge
                .read_navigation_projection(NativeNavigationProjectionReadRequest {
                    session,
                    grid_id: content_grid,
                })
                .unwrap();
            assert!(!projection.present, "deferred: {deferred}");
        }
    }

    /// A position over a column whose only support is on another level
    /// stands on a neighbouring column's support within a step of its
    /// height, or nowhere; never on the other level. The translated
    /// footprints of a placement with a continuous translation answer the
    /// same.
    #[test]
    fn artifact_positions_map_within_a_step_of_their_height() {
        const UPPER: f64 = 19.0;
        let upper = (UPPER / 0.25) as i64;
        let path = "spatial/levels.json";
        // Floor in columns 0, 2 and 3; column 1 holds only a support 19 m
        // up; columns 5 and 6 hold only supports up there, with nothing in
        // column 4.
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
            path.to_owned(),
            spatial_artifact(
                "levels",
                0.25,
                &[
                    (0, 0, 0, 0.0),
                    (1, 0, upper, UPPER),
                    (2, 0, 0, 0.0),
                    (3, 0, 0, 0.0),
                    (5, 0, upper, UPPER),
                    (6, 0, upper, UPPER),
                ],
            ),
        )]));
        let artifact = open_content(&mut content, path);
        for shift in [0.0, 0.25] {
            let mut bridge = RuntimeSpatialBridge::new();
            bridge.bind_content(&content);
            let session = create_session(&api(&mut bridge));
            let admitted = [NativeSpatialContentArtifactInstance {
                id: 1,
                content: artifact,
                column_offset: 0,
                level_offset: 0,
                row_offset: 0,
                quarter_turns: 0,
                translation: NativeVec3 {
                    x: shift as f32,
                    y: 0.0,
                    z: 0.0,
                },
            }];
            bridge
                .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                    session,
                    admitted: admitted.as_ptr(),
                    admitted_len: admitted.len(),
                    removed: std::ptr::null(),
                    removed_len: 0,
                    navigation_grid_id: 7,
                    navigation_chunk_size: 8,
                    navigation_max_step_cells: 2,
                    deferred: false,
                })
                .unwrap();
            let navigation = bridge.sessions[&session.value].navigation.as_ref().unwrap();
            assert_eq!(
                navigation
                    .vertical_mapping
                    .as_ref()
                    .unwrap()
                    .has_continuous_horizontal_translation,
                shift != 0.0
            );
            let step = |bridge: &mut RuntimeSpatialBridge, from: f64, target: f64| {
                let at = |x: f64| NativeVec3 {
                    x: (x + shift) as f32,
                    y: 0.02,
                    z: 0.5,
                };
                let result = bridge
                    .evaluate_navigation(NativeNavigationStepRequest {
                        session,
                        from: at(from),
                        target: at(target),
                        max_step_units: 0.5,
                        max_visited: 64,
                        grid_id: 0,
                    })
                    .unwrap();
                let first = (result.path_len > 0)
                    .then(|| unsafe { *result.path })
                    .map(|cell| [cell.x, cell.y, cell.z]);
                (result.outcome, first)
            };

            // Standing in column 1, a quarter metre from column 2's floor,
            // the walker starts on that floor and reaches column 3.
            assert_eq!(
                step(&mut bridge, 1.75, 3.5),
                (NativeNavigationPathOutcome::Reached, Some([2, 0, 0])),
                "shift {shift}"
            );
            // Standing on the floor, column 1 is the floor beside it too.
            assert_eq!(
                step(&mut bridge, 3.5, 1.75).0,
                NativeNavigationPathOutcome::Reached,
                "shift {shift}"
            );
            // In column 5 no floor lies within a cell: not walkable, at
            // either end.
            assert_eq!(
                step(&mut bridge, 5.5, 3.5).0,
                NativeNavigationPathOutcome::StartNotWalkable,
                "shift {shift}"
            );
            assert_eq!(
                step(&mut bridge, 3.5, 5.5).0,
                NativeNavigationPathOutcome::GoalNotWalkable,
                "shift {shift}"
            );
        }
    }

    #[test]
    fn residency_changes_the_scene_in_place_unless_a_reader_holds_it() {
        let path = "spatial/a.json";
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
            path.to_owned(),
            spatial_artifact("a", 0.25, &[(0, 0, 0, 0.0), (1, 0, 0, 0.0)]),
        )]));
        let a = open_content(&mut content, path);
        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_content(&content);
        let session = create_session(&api(&mut bridge));
        let residency = |bridge: &mut RuntimeSpatialBridge, id: u64, removed: &[u64]| {
            let admitted = [NativeSpatialContentArtifactInstance {
                id,
                content: a,
                column_offset: id as i64 * 2,
                level_offset: 0,
                row_offset: 0,
                quarter_turns: 0,
                translation: NativeVec3::default(),
            }];
            bridge
                .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                    session,
                    admitted: admitted.as_ptr(),
                    admitted_len: admitted.len(),
                    removed: removed.as_ptr(),
                    removed_len: removed.len(),
                    navigation_grid_id: 7,
                    navigation_chunk_size: 8,
                    navigation_max_step_cells: 1,
                    deferred: false,
                })
                .unwrap()
        };
        let scene =
            |bridge: &RuntimeSpatialBridge| Arc::clone(&bridge.sessions[&session.value].scene);
        residency(&mut bridge, 1, &[]);

        // Nothing else holds the scene: it changes where it is.
        let before = Arc::as_ptr(&scene(&bridge));
        let identity = bridge.collision_source.cursor_identity(session).unwrap();
        residency(&mut bridge, 2, &[]);
        assert_eq!(Arc::as_ptr(&scene(&bridge)), before);
        assert!(bridge.collision_source.cursor_identity(session).unwrap() > identity);
        assert!(Arc::ptr_eq(
            &bridge.collision_source.scene(session).unwrap(),
            &scene(&bridge)
        ));

        // A reader holding the published scene keeps it unchanged.
        let held = bridge.collision_source.scene(session).unwrap();
        let held_revision = held.static_mesh_collision_revision();
        residency(&mut bridge, 3, &[1]);
        assert_eq!(held.static_mesh_collision_revision(), held_revision);
        assert_eq!(held.projection_static_mesh_instance_count(), 2);
        let published = bridge.collision_source.scene(session).unwrap();
        assert!(!Arc::ptr_eq(&held, &published));
        assert!(Arc::ptr_eq(&published, &scene(&bridge)));
        assert_eq!(published.projection_static_mesh_instance_count(), 2);
        assert!(published
            .static_mesh_instance(StaticMeshInstanceId(1))
            .is_none());
        assert!(published
            .static_mesh_instance(StaticMeshInstanceId(3))
            .is_some());
        drop((held, published));

        // A change the scene refuses keeps the publication as it was, for a
        // reader holding it too.
        let identity = bridge.collision_source.cursor_identity(session).unwrap();
        let published = bridge.collision_source.scene(session).unwrap();
        let revision = published.static_mesh_collision_revision();
        let missing_asset = [NativeStaticMeshInstance {
            id: 900,
            asset: 901,
            transform: NativeTransform {
                translation: NativeVec3::default(),
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
        }];
        assert!(bridge
            .apply_collision_residency(&NativeCollisionResidencyRequest {
                session,
                assets: std::ptr::null(),
                assets_len: 0,
                vertices: std::ptr::null(),
                vertices_len: 0,
                triangles: std::ptr::null(),
                triangles_len: 0,
                instances: missing_asset.as_ptr(),
                instances_len: missing_asset.len(),
                removed_assets: std::ptr::null(),
                removed_assets_len: 0,
                removed_instances: [3u64].as_ptr(),
                removed_instances_len: 1,
                deferred: false,
            })
            .is_err());
        assert_eq!(
            bridge.collision_source.cursor_identity(session).unwrap(),
            identity
        );
        for scene in [published, bridge.collision_source.scene(session).unwrap()] {
            assert_eq!(scene.static_mesh_collision_revision(), revision);
            assert!(scene
                .static_mesh_instance(StaticMeshInstanceId(3))
                .is_some());
        }
        assert!(bridge.sessions[&session.value]
            .content
            .placed
            .contains_key(&3));
    }

    #[test]
    fn a_non_finite_intermediate_cell_centre_refuses_the_step() {
        // The fixture strip with only the middle cell's support height raised
        // past the f32 range: the artifact admits it, and the step toward
        // that cell's centre would otherwise carry a NaN height.
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures/csharp-spatial-artifact/valid.json");
        let valid: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fixture).unwrap()).unwrap();
        let step = |support_height: f64| {
            let mut artifact = valid.clone();
            artifact["navigation"]["cells"][1]["supportHeight"] = support_height.into();
            let path = "spatial/floor.json";
            let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
                path.to_owned(),
                crate::ContentBytes::from(serde_json::to_vec(&artifact).unwrap()),
            )]));
            let api = crate::content::api(&mut content);
            let mut reference = NativeContentReferenceHandle::default();
            assert_eq!(
                unsafe {
                    (api.open_reference)(
                        api.context,
                        &NativeContentOpenRequest {
                            path: NativeUtf8Slice {
                                bytes: path.as_ptr(),
                                len: path.len(),
                            },
                        },
                        &mut reference,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            let mut bridge = RuntimeSpatialBridge::new();
            bridge.bind_content(&content);
            let session = bridge
                .create(NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 8,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                })
                .expect("session creates");
            bridge
                .replace_content_artifact(&NativeSpatialContentArtifactReplaceRequest {
                    session,
                    content: reference,
                    navigation_grid_id: 7,
                    navigation_chunk_size: 8,
                    navigation_max_step_cells: 1,
                })
                .expect("artifact admits");
            bridge
                .evaluate_navigation(NativeNavigationStepRequest {
                    session,
                    from: NativeVec3 {
                        x: 0.5,
                        y: 0.0,
                        z: 0.5,
                    },
                    target: NativeVec3 {
                        x: 2.5,
                        y: 0.0,
                        z: 0.5,
                    },
                    max_step_units: 0.5,
                    max_visited: 32,
                    grid_id: 0,
                })
                .expect("step evaluates")
        };

        let flat = step(0.0);
        assert_eq!(flat.outcome, NativeNavigationPathOutcome::Reached);
        assert_eq!(
            (
                flat.next_waypoint.x,
                flat.next_waypoint.y,
                flat.next_waypoint.z
            ),
            (1.0, 0.0, 0.5)
        );
        assert_eq!(flat.next_path_cell.x, 1);

        let raised = step(1e39);
        assert_eq!(
            raised.outcome,
            NativeNavigationPathOutcome::NonFinitePosition
        );
        assert_eq!(raised.reached, 0);
    }

    #[test]
    fn trigger_callbacks_retain_copyable_diagnostics_and_release_spatial_leases() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let scope = "fixture.trigger";
        let tag = "fixture";
        let request = NativeSpatialTriggerRegisterRequest {
            session,
            trigger: 41,
            scope: utf8(scope),
            tag: utf8(tag),
            geometry: NativeSpatialTriggerGeometry::EntityBounds,
        };
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };

        assert_eq!(
            unsafe { (api.register_trigger)(api.context, &request, &mut receipt) },
            ABI_OK
        );
        assert_eq!(receipt.diagnostics_len, 0);

        // Registering the same trigger again replaces its definition.
        receipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { (api.register_trigger)(api.context, &request, &mut receipt) },
            ABI_OK
        );
        assert_eq!(receipt.diagnostics_len, 0);

        let mut lifecycle: NativeSpatialTriggerLifecycleResult = unsafe { std::mem::zeroed() };
        receipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.set_trigger_active)(
                    api.context,
                    &NativeSpatialTriggerSetActiveRequest {
                        session,
                        trigger: 999,
                        active: false,
                        tick: 1,
                    },
                    &mut lifecycle,
                    &mut receipt,
                )
            },
            0
        );
        assert_eq!(receipt.diagnostics_len, 1);
        let diagnostic = unsafe { *receipt.diagnostics };
        assert_eq!(copied_utf8(diagnostic.code), "missing-trigger-definition");
        assert_eq!(
            copied_utf8(diagnostic.message),
            "trigger definition is not registered"
        );
        assert_eq!(copied_utf8(diagnostic.source), "entity:999");

        let mut read: NativeSpatialTriggerReadResult = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.read_trigger)(
                    api.context,
                    NativeSpatialTriggerReadRequest {
                        session,
                        trigger: 41,
                    },
                    &mut read,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(read.trigger, 41);

        let mut reconcile: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
        receipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.reconcile_triggers)(
                    api.context,
                    &NativeSpatialTriggerReconcileRequest {
                        session,
                        tick: 7,
                        cause: NativeSpatialTriggerCause::Scheduled,
                        entities: std::ptr::null(),
                        entities_len: 1,
                    },
                    &mut reconcile,
                    &mut receipt,
                )
            },
            0
        );
        assert_eq!(receipt.diagnostics_len, 1);
        let diagnostic = unsafe { *receipt.diagnostics };
        assert_eq!(copied_utf8(diagnostic.code), "CSHARP_SPATIAL_POINTER");
        assert!(!copied_utf8(diagnostic.message).is_empty());

        let mut unchanged: NativeSpatialTriggerReadResult = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.read_trigger)(
                    api.context,
                    NativeSpatialTriggerReadRequest {
                        session,
                        trigger: 41,
                    },
                    &mut unchanged,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(unchanged.trigger, read.trigger);
        assert_eq!(unchanged.subjects_len, read.subjects_len);
    }

    /// Copies borrowed trigger facts before the next call, as generated C# does.
    fn trigger_facts(
        facts: *const NativeSpatialTriggerFact,
        len: usize,
    ) -> Vec<NativeSpatialTriggerFact> {
        if len == 0 {
            return Vec::new();
        }
        unsafe { std::slice::from_raw_parts(facts, len) }.to_vec()
    }

    #[test]
    fn trigger_reconcile_reports_enter_stay_and_exit_from_collider_rows() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.register_trigger)(
                    api.context,
                    &NativeSpatialTriggerRegisterRequest {
                        session,
                        trigger: 41,
                        scope: utf8("fixture.zone"),
                        tag: utf8("fixture"),
                        geometry: NativeSpatialTriggerGeometry::ActiveCollision,
                    },
                    &mut error,
                )
            },
            ABI_OK
        );
        let cube = |entity, x: f32, half: f32| NativeSpatialEntityCollider {
            entity,
            min: NativeVec3 {
                x: x - half,
                y: -half,
                z: -half,
            },
            max: NativeVec3 {
                x: x + half,
                y: half,
                z: half,
            },
            enabled: true,
            ..Default::default()
        };
        let mut reconcile = |tick, subject_x: Option<f32>| {
            let mut rows = vec![cube(41, 0.0, 0.5)];
            rows.extend(subject_x.map(|x| cube(50, x, 0.25)));
            let mut receipt: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe {
                    (api.reconcile_triggers)(
                        api.context,
                        &NativeSpatialTriggerReconcileRequest {
                            session,
                            tick,
                            cause: NativeSpatialTriggerCause::Movement,
                            entities: rows.as_ptr(),
                            entities_len: rows.len(),
                        },
                        &mut receipt,
                        &mut error,
                    )
                },
                ABI_OK
            );
            let facts = trigger_facts(receipt.facts, receipt.facts_len);
            let first = facts.first().map(|fact| {
                assert!(fact.trigger == 41 && fact.subject == 50 && fact.tick == tick);
                fact.enter
            });
            (receipt, facts.len(), first)
        };

        let (_, count, fact) = reconcile(1, Some(2.0));
        assert_eq!((count, fact), (0, None));
        let (_, count, fact) = reconcile(2, Some(0.5));
        assert_eq!((count, fact), (1, Some(true)));
        let (stayed, count, fact) = reconcile(3, Some(-0.5));
        assert_eq!((count, stayed.continued_count, fact), (0, 1, None));
        let (exited, count, fact) = reconcile(4, Some(-2.0));
        assert_eq!((count, fact), (1, Some(false)));
        assert_eq!(exited.active_overlap_count, 0);

        // A removed subject row exits like any other departure; a trigger
        // without a row senses nothing and reports why.
        reconcile(5, Some(0.0));
        let (_, count, fact) = reconcile(6, None);
        assert_eq!((count, fact), (1, Some(false)));
        let mut receipt: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.reconcile_triggers)(
                    api.context,
                    &NativeSpatialTriggerReconcileRequest {
                        session,
                        tick: 7,
                        cause: NativeSpatialTriggerCause::Scheduled,
                        entities: std::ptr::null(),
                        entities_len: 0,
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!((receipt.facts_len, receipt.diagnostic_count), (0, 1));
    }

    #[test]
    fn trigger_point_queries_read_the_last_reconciled_geometry_of_active_triggers() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        for trigger in [41_u64, 42] {
            assert_eq!(
                unsafe {
                    (api.register_trigger)(
                        api.context,
                        &NativeSpatialTriggerRegisterRequest {
                            session,
                            trigger,
                            scope: utf8("fixture.pool"),
                            tag: utf8("water"),
                            geometry: NativeSpatialTriggerGeometry::ActiveCollision,
                        },
                        &mut error,
                    )
                },
                ABI_OK
            );
        }
        let cube = |entity, x: f32, half: f32| NativeSpatialEntityCollider {
            entity,
            min: NativeVec3 {
                x: x - half,
                y: -half,
                z: -half,
            },
            max: NativeVec3 {
                x: x + half,
                y: half,
                z: half,
            },
            enabled: true,
            ..Default::default()
        };
        let point = |x: f32| NativeVec3 { x, y: 0.0, z: 0.0 };
        let query = |bridge: &mut RuntimeSpatialBridge, points: &[NativeVec3]| {
            let result = bridge
                .query_triggers_at_points(&NativeSpatialTriggerPointQueryRequest {
                    session,
                    points: points.as_ptr(),
                    points_len: points.len(),
                })
                .unwrap();
            assert_eq!(result.points as usize, points.len());
            unsafe { std::slice::from_raw_parts(result.hits, result.hits_len) }
                .iter()
                .map(|hit| (hit.point, hit.trigger))
                .collect::<Vec<_>>()
        };
        // Before any reconcile the triggers have no geometry.
        assert!(query(&mut bridge, &[point(0.0)]).is_empty());

        // A nested pair: 42 inside 41. Points need not be subjects.
        let rows = [cube(41, 0.0, 4.0), cube(42, 0.0, 1.0)];
        let mut receipt: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.reconcile_triggers)(
                    api.context,
                    &NativeSpatialTriggerReconcileRequest {
                        session,
                        tick: 1,
                        cause: NativeSpatialTriggerCause::Scheduled,
                        entities: rows.as_ptr(),
                        entities_len: rows.len(),
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(
            query(
                &mut bridge,
                &[point(0.0), point(2.0), point(4.0), point(9.0)]
            ),
            [(0, 41), (0, 42), (1, 41)]
        );

        // An inactive trigger contains nothing.
        let mut lifecycle: NativeSpatialTriggerLifecycleResult = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.set_trigger_active)(
                    api.context,
                    &NativeSpatialTriggerSetActiveRequest {
                        session,
                        trigger: 42,
                        active: false,
                        tick: 2,
                    },
                    &mut lifecycle,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(query(&mut bridge, &[point(0.0)]), [(0, 41)]);
        assert!(query(&mut bridge, &[]).is_empty());
    }

    #[test]
    fn trigger_lifecycle_and_restore_are_fail_atomic_and_session_owned() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        for (trigger, scope) in [(41, "fixture.first"), (42, "fixture.second")] {
            let request = NativeSpatialTriggerRegisterRequest {
                session,
                trigger,
                scope: utf8(scope),
                tag: utf8("fixture"),
                geometry: NativeSpatialTriggerGeometry::EntityBounds,
            };
            let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe { (api.register_trigger)(api.context, &request, &mut error) },
                ABI_OK
            );
        }
        let entities = [
            NativeSpatialEntityCollider {
                entity: 41,
                min: NativeVec3::default(),
                max: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
                enabled: true,
                ..Default::default()
            },
            NativeSpatialEntityCollider {
                entity: 42,
                min: NativeVec3::default(),
                max: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
                enabled: true,
                ..Default::default()
            },
            NativeSpatialEntityCollider {
                entity: 50,
                min: NativeVec3 {
                    x: 0.25,
                    y: 0.25,
                    z: 0.25,
                },
                max: NativeVec3 {
                    x: 0.75,
                    y: 0.75,
                    z: 0.75,
                },
                enabled: true,
                ..Default::default()
            },
        ];
        let mut reconcile: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.reconcile_triggers)(
                    api.context,
                    &NativeSpatialTriggerReconcileRequest {
                        session,
                        tick: 1,
                        cause: NativeSpatialTriggerCause::Spawn,
                        entities: entities.as_ptr(),
                        entities_len: entities.len(),
                    },
                    &mut reconcile,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(reconcile.facts_len, 2);

        let mut lifecycle: NativeSpatialTriggerLifecycleResult = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.set_trigger_active)(
                    api.context,
                    &NativeSpatialTriggerSetActiveRequest {
                        session,
                        trigger: 41,
                        active: false,
                        tick: 2,
                    },
                    &mut lifecycle,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(lifecycle.removed_overlap_count, 1);
        let exits = trigger_facts(lifecycle.facts, lifecycle.facts_len);
        assert_eq!(exits.len(), 1);
        assert!(!exits[0].enter && exits[0].trigger == 41 && exits[0].subject == 50);
        let mut read: NativeSpatialTriggerReadResult = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.read_trigger)(
                    api.context,
                    NativeSpatialTriggerReadRequest {
                        session,
                        trigger: 41,
                    },
                    &mut read,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(!read.active && read.subjects_len == 0);

        // Deactivating an inactive trigger is idempotent.
        error = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.set_trigger_active)(
                    api.context,
                    &NativeSpatialTriggerSetActiveRequest {
                        session,
                        trigger: 41,
                        active: false,
                        tick: 3,
                    },
                    &mut lifecycle,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert!(!lifecycle.active && lifecycle.facts_len == 0);
        assert_eq!(lifecycle.removed_overlap_count, 0);
        error = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.set_trigger_active)(
                    api.context,
                    &NativeSpatialTriggerSetActiveRequest {
                        session,
                        trigger: 999,
                        active: false,
                        tick: 3,
                    },
                    &mut lifecycle,
                    &mut error,
                )
            },
            0
        );
        assert_eq!(
            take_operation_diagnostic_code(&api, error),
            "missing-trigger-definition"
        );
        assert_eq!(
            unsafe {
                (api.set_trigger_active)(
                    api.context,
                    &NativeSpatialTriggerSetActiveRequest {
                        session,
                        trigger: 41,
                        active: true,
                        tick: 4,
                    },
                    &mut lifecycle,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(lifecycle.facts_len, 0);

        let active = [42_u64];
        let mut restored = NativeSpatialTriggerRestoreReceipt::default();
        assert_eq!(
            unsafe {
                (api.restore_triggers)(
                    api.context,
                    &NativeSpatialTriggerRestoreRequest {
                        session,
                        active_triggers: active.as_ptr(),
                        active_triggers_len: active.len(),
                        entities: entities.as_ptr(),
                        entities_len: entities.len(),
                    },
                    &mut restored,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(
            (
                restored.registered_count,
                restored.active_count,
                restored.active_overlap_count,
            ),
            (2, 1, 1)
        );
        // Trigger 42 still overlaps subject 50 after restore.
        assert_eq!(
            unsafe {
                (api.read_trigger)(
                    api.context,
                    NativeSpatialTriggerReadRequest {
                        session,
                        trigger: 42,
                    },
                    &mut read,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let subjects = unsafe { std::slice::from_raw_parts(read.subjects, read.subjects_len) };
        assert!(read.active && subjects.len() == 1 && subjects[0].subject == 50);

        let repeated_active = [42_u64, 42_u64];
        error = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.restore_triggers)(
                    api.context,
                    &NativeSpatialTriggerRestoreRequest {
                        session,
                        active_triggers: repeated_active.as_ptr(),
                        active_triggers_len: repeated_active.len(),
                        entities: entities.as_ptr(),
                        entities_len: entities.len(),
                    },
                    &mut restored,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(
            (
                restored.registered_count,
                restored.active_count,
                restored.active_overlap_count,
            ),
            (2, 1, 1)
        );

        assert_eq!(
            unsafe { (api.destroy_session)(api.context, session) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.read_trigger)(
                    api.context,
                    NativeSpatialTriggerReadRequest {
                        session,
                        trigger: 42,
                    },
                    &mut read,
                    std::ptr::null_mut(),
                )
            },
            0
        );
    }

    /// Commits `session`'s world origin to `target` and returns how far local
    /// coordinates moved: origin before minus origin after.
    fn commit_world_origin(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        target: [i64; 3],
    ) -> [f32; 3] {
        let world_origin = crate::world_origin::api(bridge);
        let request = NativeWorldOriginPrepareRequest {
            session,
            target_cell_x: target[0],
            target_cell_y: target[1],
            target_cell_z: target[2],
            entities: std::ptr::null(),
            entities_len: 0,
            exclude_outside_envelope: false,
        };
        let mut prepared = NativeWorldOriginPreparedHandle::default();
        assert_eq!(
            unsafe {
                (world_origin.prepare)(
                    world_origin.context,
                    &request,
                    &mut prepared,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut receipt = NativeWorldOriginCommitReceipt::default();
        assert_eq!(
            unsafe {
                (world_origin.commit)(
                    world_origin.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        [
            receipt.origin_before_cell_x - receipt.origin_after_cell_x,
            receipt.origin_before_cell_y - receipt.origin_after_cell_y,
            receipt.origin_before_cell_z - receipt.origin_after_cell_z,
        ]
        .map(|value| value as f32)
    }

    /// One navigation step with its path copied out of bridge storage.
    fn navigation_step(
        api: &NativeSpatialApi,
        session: NativeSpatialSessionHandle,
        from: [f32; 3],
        target: [f32; 3],
    ) -> (NativeNavigationStepResult, Vec<NativePlanarNavCell>) {
        let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        let mut step = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    NativeNavigationStepRequest {
                        session,
                        from: vec3(from),
                        target: vec3(target),
                        max_step_units: 0.5,
                        max_visited: 64,
                        grid_id: 0,
                    },
                    &mut step,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let path = if step.path_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(step.path, step.path_len) }.to_vec()
        };
        (step, path)
    }

    /// Takes the same step before and after two origin commits (one by a
    /// non-whole number of cells, one moving every axis) and checks that the
    /// route, its cells and overlays are unchanged while every returned
    /// position moved with local coordinates.
    fn assert_navigation_follows_origin(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        from: [f32; 3],
        target: [f32; 3],
        unreachable: Option<[f32; 3]>,
    ) {
        let api = api(bridge);
        let translated =
            |point: [f32; 3], delta: [f32; 3]| [0, 1, 2].map(|axis| point[axis] + delta[axis]);
        let close = |left: NativeVec3, right: [f32; 3]| {
            (left.x - right[0]).abs() < 1.0e-3
                && (left.y - right[1]).abs() < 1.0e-3
                && (left.z - right[2]).abs() < 1.0e-3
        };
        let at = |value: NativeVec3| [value.x, value.y, value.z];
        let cells = |path: &[NativePlanarNavCell]| {
            path.iter()
                .map(|cell| (cell.x, cell.y, cell.z))
                .collect::<Vec<_>>()
        };
        let (before, before_path) = navigation_step(&api, session, from, target);
        assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);
        let before_nearest = unreachable.map(|goal| navigation_step(&api, session, from, goal).0);
        if let Some(nearest) = before_nearest {
            assert_eq!(nearest.outcome, NativeNavigationPathOutcome::NoPath);
            assert!(nearest.nearest_present);
        }
        let retained = navigation_state_fingerprint(bridge, session);

        let mut moved = [0.0_f32; 3];
        for origin in [[1_000, 3, 5], [-7, -2, 999]] {
            let delta = commit_world_origin(bridge, session, origin);
            moved = translated(moved, delta);
            let (after, after_path) = navigation_step(
                &api,
                session,
                translated(from, moved),
                translated(target, moved),
            );
            assert_eq!(
                after.outcome,
                NativeNavigationPathOutcome::Reached,
                "after {origin:?}"
            );
            assert_eq!(
                cells(&after_path),
                cells(&before_path),
                "the route changed after {origin:?}"
            );
            assert_eq!(
                cells(&[after.next_path_cell]),
                cells(&[before.next_path_cell])
            );
            assert_eq!(after.path_hash, before.path_hash);
            assert!(
                close(
                    after.next_waypoint,
                    translated(at(before.next_waypoint), moved)
                ),
                "waypoint {:?} did not move with the origin by {moved:?} from {:?}",
                after.next_waypoint,
                before.next_waypoint
            );
            if let (Some(goal), Some(nearest)) = (unreachable, before_nearest) {
                let (after, _) = navigation_step(
                    &api,
                    session,
                    translated(from, moved),
                    translated(goal, moved),
                );
                assert_eq!(after.outcome, NativeNavigationPathOutcome::NoPath);
                assert_eq!(cells(&[after.nearest_cell]), cells(&[nearest.nearest_cell]));
                assert!(close(after.nearest, translated(at(nearest.nearest), moved)));
            }
            assert_eq!(
                navigation_state_fingerprint(bridge, session),
                retained,
                "a commit changed the retained navigation"
            );
            let (stale, _) = navigation_step(&api, session, from, target);
            assert_ne!(
                stale.outcome,
                NativeNavigationPathOutcome::Reached,
                "the pre-commit local position still navigated after {origin:?}"
            );
        }
    }

    #[test]
    fn host_walkable_navigation_follows_world_origin_commits() {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        // Two rows of 0.8 m cells, an island at x = 5, and a closed cell the
        // route detours around.
        let mut cells: Vec<_> = (0..3)
            .flat_map(|x| (0..2).map(move |z| NativePlanarNavCell { x, y: 0, z }))
            .collect();
        cells.push(NativePlanarNavCell { x: 5, y: 0, z: 0 });
        let mut receipt = NativeNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_navigation)(
                    api.context,
                    &NativeNavigationReplaceRequest {
                        session,
                        config: NativePlanarNavConfig {
                            grid_id: 1,
                            cell_size: 0.8,
                            chunk_size: 8,
                            max_step_cells: 1,
                        },
                        cells: cells.as_ptr(),
                        cells_len: cells.len(),
                    },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let closed = [NativeNavigationTraversalCell {
            cell: NativePlanarNavCell { x: 1, y: 0, z: 0 },
            allowed: false,
            traversal_cost: 1,
        }];
        let mut overlay = NativeNavigationTraversalReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_navigation_traversal)(
                    api.context,
                    &NativeNavigationTraversalReplaceRequest {
                        session,
                        cells: closed.as_ptr(),
                        cells_len: closed.len(),
                        grid_id: 0,
                    },
                    &mut overlay,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let (detour, path) = navigation_step(&api, session, [0.4, 0.4, 0.4], [2.0, 0.4, 0.4]);
        assert_eq!(detour.outcome, NativeNavigationPathOutcome::Reached);
        assert!(path.iter().all(|cell| cell.x != 1 || cell.z != 0));
        assert_navigation_follows_origin(
            &mut bridge,
            session,
            [0.4, 0.4, 0.4],
            [2.0, 0.4, 0.4],
            Some([4.4, 0.4, 0.4]),
        );
    }

    #[test]
    fn collision_and_voxel_derived_navigation_follow_world_origin_commits() {
        let floor = || (0..3).flat_map(|x| (0..2).map(move |z| [x, 0, z]));

        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        bridge.sessions.get_mut(&session.value).unwrap().scene =
            Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 8, floor()).unwrap());
        let mut request = collision_navigation_request(session);
        request.world_max.z = 2.0;
        let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_collision_navigation)(
                    api.context,
                    &request,
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.walkable_cell_count, 6);
        assert_navigation_follows_origin(
            &mut bridge,
            session,
            [0.5, 1.02, 0.5],
            [2.5, 1.02, 1.5],
            None,
        );
        // A publication after the commits derives in the current frame, where
        // the floor moved by the commits' total (7, 2, -999).
        let [x, y, z] = [7.0, 2.0, -999.0];
        let mut republished = request;
        republished.world_min = NativeVec3 { x, y, z };
        republished.world_max = NativeVec3 {
            x: x + 3.0,
            y: y + 3.0,
            z: z + 2.0,
        };
        assert_eq!(
            unsafe {
                (api.replace_collision_navigation)(
                    api.context,
                    &republished,
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.walkable_cell_count, 6);
        assert_eq!(
            receipt.reused_column_count, 6,
            "the cache moved with whole cells"
        );
        let (step, _) = navigation_step(
            &api,
            session,
            [x + 0.5, y + 1.02, z + 0.5],
            [x + 2.5, y + 1.02, z + 1.5],
        );
        assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);

        let mut bridge = RuntimeSpatialBridge::new();
        let api = super::api(&mut bridge);
        let session = create_session(&api);
        let solids: Vec<_> = floor()
            .map(|[x, y, z]| NativePlanarNavCell { x, y, z })
            .collect();
        let mut receipt = NativeNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.replace_voxel_navigation)(
                    api.context,
                    &NativeNavigationVoxelReplaceRequest {
                        session,
                        config: NativePlanarNavConfig {
                            grid_id: 0,
                            cell_size: 1.0,
                            chunk_size: 8,
                            max_step_cells: 1,
                        },
                        agent_height_voxels: 1,
                        require_solid_floor: true,
                        solid_cells: solids.as_ptr(),
                        solid_cells_len: solids.len(),
                    },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.walkable_cell_count, 6);
        assert_navigation_follows_origin(
            &mut bridge,
            session,
            [0.5, 1.5, 0.5],
            [2.5, 1.5, 1.5],
            None,
        );
    }

    /// Square floor tiles of `n` × `n` quads, one asset a tile, as a terrain
    /// window admits them: the tile's id, its vertices and its triangles.
    fn floor_tiles(
        ids: &[u64],
        n: u32,
        lift: f32,
    ) -> (
        Vec<NativeStaticMeshAsset>,
        Vec<NativeVec3>,
        Vec<NativeTriangle>,
    ) {
        let (mut assets, mut vertices, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
        for &id in ids {
            let (first_vertex, first_triangle) = (vertices.len() as u32, triangles.len() as u32);
            for z in 0..=n {
                for x in 0..=n {
                    vertices.push(NativeVec3 {
                        x: x as f32 + id as f32 * n as f32,
                        y: id as f32 * 0.01 + lift,
                        z: z as f32,
                    });
                }
            }
            for z in 0..n {
                for x in 0..n {
                    let corner = z * (n + 1) + x;
                    triangles.push(NativeTriangle {
                        a: corner,
                        b: corner + n + 1,
                        c: corner + 1,
                    });
                    triangles.push(NativeTriangle {
                        a: corner + 1,
                        b: corner + n + 1,
                        c: corner + n + 2,
                    });
                }
            }
            assets.push(NativeStaticMeshAsset {
                id,
                mesh_resource: NativeMeshResourceReference { value: 0 },
                first_vertex,
                vertex_count: (n + 1) * (n + 1),
                first_triangle,
                triangle_count: 2 * n * n,
            });
        }
        (assets, vertices, triangles)
    }

    fn placed(id: u64, asset: u64) -> NativeStaticMeshInstance {
        NativeStaticMeshInstance {
            id,
            asset,
            transform: NativeTransform {
                translation: NativeVec3::default(),
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collision_residency(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        tiles: &[u64],
        instances: &[NativeStaticMeshInstance],
        removed_assets: &[u64],
        removed_instances: &[u64],
        lift: f32,
        deferred: bool,
    ) -> Result<NativeCollisionReplaceReceipt, CsharpEngineServicesError> {
        let (assets, vertices, triangles) = floor_tiles(tiles, 16, lift);
        bridge.apply_collision_residency(&NativeCollisionResidencyRequest {
            session,
            assets: assets.as_ptr(),
            assets_len: assets.len(),
            vertices: vertices.as_ptr(),
            vertices_len: vertices.len(),
            triangles: triangles.as_ptr(),
            triangles_len: triangles.len(),
            instances: instances.as_ptr(),
            instances_len: instances.len(),
            removed_assets: removed_assets.as_ptr(),
            removed_assets_len: removed_assets.len(),
            removed_instances: removed_instances.as_ptr(),
            removed_instances_len: removed_instances.len(),
            deferred,
        })
    }

    /// Where rays down over the tiles meet the static colliders.
    fn floor_hits(
        bridge: &RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
    ) -> Vec<Option<f64>> {
        let scene = &bridge.sessions[&session.value].scene;
        (0..6 * 16)
            .map(|x| {
                scene
                    .raycast_world([x as f64 + 0.5, 10.0, 8.5], [0.0, -1.0, 0.0], 20.0)
                    .map(|hit| match hit {
                        engine_spatial::SpatialCollisionHit::StaticMesh(hit) => hit.distance,
                        engine_spatial::SpatialCollisionHit::Voxel(hit) => -hit.distance,
                    })
            })
            .collect()
    }

    /// Begin calls until the session's deferred batches are done.
    fn settle_collision(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle) {
        while bridge
            .read_collision_residency(NativeCollisionResidencyReadRequest { session })
            .unwrap()
            .pending_batches
            > 0
        {
            bridge.settle_deferred_residency();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn deferred_collision_residency_installs_once_baked_as_a_synchronous_batch_applies() {
        let (mut sync, mut deferred) = (RuntimeSpatialBridge::new(), RuntimeSpatialBridge::new());
        let (sync_session, session) = (
            create_session(&api(&mut sync)),
            create_session(&api(&mut deferred)),
        );
        let read = |bridge: &mut RuntimeSpatialBridge| {
            bridge
                .read_collision_residency(NativeCollisionResidencyReadRequest { session })
                .unwrap()
        };
        let window: Vec<_> = (1..=4).map(|tile| placed(tile, tile)).collect();
        let tiles = [1, 2, 3, 4];
        collision_residency(
            &mut sync,
            sync_session,
            &tiles,
            &window,
            &[],
            &[],
            0.0,
            false,
        )
        .unwrap();
        let receipt =
            collision_residency(&mut deferred, session, &tiles, &window, &[], &[], 0.0, true)
                .unwrap();
        // Nothing changes in the call: the receipt names the batch, and the
        // readout says how far it is.
        assert_eq!(receipt.deferred_batch, 1);
        assert_eq!(
            (
                receipt.revision_before,
                receipt.revision_after,
                receipt.instance_count
            ),
            (0, 0, 0)
        );
        assert!(floor_hits(&deferred, session).iter().all(Option::is_none));
        let reading = read(&mut deferred);
        assert_eq!((reading.completed_batch, reading.pending_batches), (0, 1));
        assert!(reading.baked_instances <= reading.planned_instances);
        settle_collision(&mut deferred, session);
        let reading = read(&mut deferred);
        assert_eq!((reading.completed_batch, reading.refused_batches), (1, 0));
        assert_eq!(reading.static_collision_revision, 1);
        assert_eq!(
            floor_hits(&deferred, session),
            floor_hits(&sync, sync_session)
        );
        assert!(floor_hits(&deferred, session)[16..80]
            .iter()
            .all(Option::is_some));

        // While batches are in flight: one raises tile 2's geometry by a
        // metre and removes tile 3, the next moves tile 4 onto a new asset
        // and removes tile 2. They bake one after another and end as the
        // same batches applied in turn.
        // Admitted tiles, placed instances, removed assets and instances.
        type Batch<'a> = (
            &'a [u64],
            Vec<NativeStaticMeshInstance>,
            &'a [u64],
            &'a [u64],
        );
        let batches: [Batch; 2] = [
            (&[2], vec![], &[3], &[3]),
            (&[5], vec![placed(4, 5)], &[2, 4], &[2]),
        ];
        for (tiles, instances, removed_assets, removed_instances) in &batches {
            for (bridge, session, deferred) in [
                (&mut sync, sync_session, false),
                (&mut deferred, session, true),
            ] {
                collision_residency(
                    bridge,
                    session,
                    tiles,
                    instances,
                    removed_assets,
                    removed_instances,
                    1.0,
                    deferred,
                )
                .unwrap();
            }
            deferred.settle_deferred_residency();
        }
        settle_collision(&mut deferred, session);
        assert_eq!(
            floor_hits(&deferred, session),
            floor_hits(&sync, sync_session)
        );
        let scene = |bridge: &RuntimeSpatialBridge, session: NativeSpatialSessionHandle| {
            let scene = &bridge.sessions[&session.value].scene;
            (
                scene.projection_static_mesh_instance_count(),
                scene.static_mesh_projection().projection_hash(),
            )
        };
        assert_eq!(scene(&deferred, session), scene(&sync, sync_session));

        // A batch whose instance names no asset is refused when it is
        // planned, changing nothing; a synchronous change after a deferred
        // one installs it first.
        let before = floor_hits(&deferred, session);
        collision_residency(
            &mut deferred,
            session,
            &[],
            &[placed(9, 99)],
            &[],
            &[],
            0.0,
            true,
        )
        .unwrap();
        collision_residency(
            &mut deferred,
            session,
            &[6],
            &[placed(6, 6)],
            &[],
            &[],
            0.0,
            true,
        )
        .unwrap();
        collision_residency(&mut deferred, session, &[], &[], &[], &[6], 0.0, false).unwrap();
        let reading = read(&mut deferred);
        assert_eq!(
            (
                reading.pending_batches,
                reading.completed_batch,
                reading.refused_batches
            ),
            (0, 5, 1)
        );
        assert_eq!(floor_hits(&deferred, session), before);
    }

    /// A spatial content artifact: a strip of `columns` walkable cells of
    /// `cell_size` floored by two triangles.
    fn content_strip(columns: usize, cell_size: f64) -> crate::ContentBytes {
        let cells: Vec<String> = (0..columns)
            .map(|column| {
                format!(
                    r#"{{"column":{column},"row":0,"level":0,"supportHeight":0.0,"walkable":true}}"#
                )
            })
            .collect();
        let length = columns as f64 * cell_size;
        crate::ContentBytes::from(format!(
            r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/strip","bounds":{{"min":[0.0,-1.0,0.0],"max":[{length},1.0,{cell_size}]}},"collision":{{"positions":[[0.0,0.0,0.0],[{length},0.0,0.0],[0.0,0.0,{cell_size}],[{length},0.0,{cell_size}]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/strip","config":{{"schemaVersion":1,"cellSize":{cell_size},"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
            cells.join(",")
        ).into_bytes())
    }

    #[test]
    fn deferred_content_residency_installs_as_the_synchronous_calls_leave_it() {
        let paths = [
            "spatial/long.json",
            "spatial/short.json",
            "spatial/coarse.json",
        ];
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([
            (paths[0].to_owned(), content_strip(400, 1.0)),
            (paths[1].to_owned(), content_strip(40, 1.0)),
            (paths[2].to_owned(), content_strip(40, 2.0)),
        ]));
        let open = |content: &mut crate::content::RuntimeContentBridge, path: &str| {
            let api = crate::content::api(content);
            let mut reference = NativeContentReferenceHandle::default();
            assert_eq!(
                unsafe {
                    (api.open_reference)(
                        api.context,
                        &NativeContentOpenRequest {
                            path: NativeUtf8Slice {
                                bytes: path.as_ptr(),
                                len: path.len(),
                            },
                        },
                        &mut reference,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            reference
        };
        let [long, short, coarse] = paths.map(|path| open(&mut content, path));
        let (mut sync, mut deferred) = (RuntimeSpatialBridge::new(), RuntimeSpatialBridge::new());
        sync.bind_content(&content);
        deferred.bind_content(&content);
        let sink =
            RuntimeDiagnosticsSink::new(runtime_diagnostics::RuntimeDiagnosticsConfig::default())
                .unwrap();
        deferred.bind_diagnostics_sink(sink.clone());
        let config = NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        };
        let session = sync.create(config).unwrap();
        assert_eq!(deferred.create(config).unwrap(), session);
        let place =
            |id, content, column_offset, quarter_turns| NativeSpatialContentArtifactInstance {
                id,
                content,
                column_offset,
                level_offset: 0,
                row_offset: 4,
                quarter_turns,
                translation: NativeVec3 {
                    x: 0.0,
                    y: 0.5,
                    z: 0.0,
                },
            };
        let residency = |bridge: &mut RuntimeSpatialBridge,
                         admitted: &[NativeSpatialContentArtifactInstance],
                         removed: &[u64],
                         deferred: bool| {
            bridge.apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: admitted.as_ptr(),
                admitted_len: admitted.len(),
                removed: removed.as_ptr(),
                removed_len: removed.len(),
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
                deferred,
            })
        };
        let read = |bridge: &mut RuntimeSpatialBridge| {
            bridge
                .read_collision_residency(NativeCollisionResidencyReadRequest { session })
                .unwrap()
        };
        // What queries see: the navigation and collision live now.
        let live = |bridge: &RuntimeSpatialBridge| {
            let session = &bridge.sessions[&session.value];
            let navigation = session.navigation.as_ref();
            let projection = session.scene.static_mesh_projection();
            (
                navigation.map(|navigation| {
                    (
                        navigation.projection.walkable_len(),
                        navigation.projection_hash,
                        navigation.revision,
                    )
                }),
                session.navigation_revision,
                (projection.instance_count(), projection.projection_hash()),
                session.content.placed.keys().copied().collect::<Vec<_>>(),
                session.content.cells.layers.len(),
            )
        };
        let hit_at = |bridge: &RuntimeSpatialBridge, x: f64, z: f64| {
            bridge.sessions[&session.value]
                .scene
                .raycast_world([x, 10.0, z], [0.0, -1.0, 0.0], 20.0)
                .is_some()
        };

        // Two placements, one turned, then a removal and a refused
        // placement while they are in flight: nothing is live until a call
        // installs them, and then they leave what the synchronous calls do.
        let receipt = residency(
            &mut deferred,
            &[place(1, long, 0, 0), place(2, short, 500, 2)],
            &[],
            true,
        )
        .unwrap();
        assert_eq!((receipt.deferred_batch, receipt.instance_count), (1, 0));
        residency(
            &mut sync,
            &[place(1, long, 0, 0), place(2, short, 500, 2)],
            &[],
            false,
        )
        .unwrap();
        // A deferred collision batch may not take out a placement still in
        // flight.
        let refusal = collision_residency(&mut deferred, session, &[], &[], &[], &[2], 0.0, true)
            .unwrap_err();
        assert_eq!(refusal.code(), "CSHARP_COLLISION_DEFERRED_CONTENT");
        let receipt = residency(&mut deferred, &[place(3, short, 700, 1)], &[1], true).unwrap();
        assert_eq!(receipt.deferred_batch, 2);
        residency(&mut sync, &[place(3, short, 700, 1)], &[1], false).unwrap();
        let refused = residency(&mut deferred, &[place(4, coarse, 900, 0)], &[], true).unwrap();
        assert_eq!(
            residency(&mut sync, &[place(4, coarse, 900, 0)], &[], false)
                .unwrap_err()
                .code(),
            "CSHARP_SPATIAL_CONTENT_NAVIGATION_GRID"
        );
        assert!(deferred.sessions[&session.value].navigation.is_none());
        assert!(!hit_at(&deferred, 100.5, 4.5));
        let reading = read(&mut deferred);
        assert_eq!((reading.pending_batches, reading.completed_batch), (3, 0));
        settle_collision(&mut deferred, session);
        let reading = read(&mut deferred);
        assert_eq!(
            (
                reading.completed_batch,
                reading.refused_batches,
                reading.last_refused_batch
            ),
            (refused.deferred_batch, 1, refused.deferred_batch)
        );
        // Nobody waits on its receipt, so the refusal is reported to the
        // host's diagnostics.
        let reported = sink.snapshot().events;
        assert!(reported
            .iter()
            .any(|event| event.code() == "CSHARP_COLLISION_RESIDENCY_DEFERRED"));
        assert_eq!(live(&deferred), live(&sync));
        // The first went with the removal; the second is turned a half turn
        // and the third a quarter turn about their origins.
        assert!(!hit_at(&deferred, 100.5, 4.5));
        assert!(hit_at(&deferred, 480.5, 3.5));
        assert!(hit_at(&deferred, 700.5, -10.0));

        // A synchronous change after a deferred one installs it first; the
        // refused batch handed the composition back whole, so later
        // placements recompose from it.
        residency(&mut deferred, &[place(5, long, 1000, 3)], &[], true).unwrap();
        residency(&mut deferred, &[], &[3], false).unwrap();
        residency(&mut sync, &[place(5, long, 1000, 3)], &[], false).unwrap();
        residency(&mut sync, &[], &[3], false).unwrap();
        assert_eq!(read(&mut deferred).pending_batches, 0);
        assert_eq!(live(&deferred), live(&sync));
        let navigation = deferred.sessions[&session.value]
            .navigation
            .as_ref()
            .unwrap();
        let whole = deferred.sessions[&session.value].content.cells.navigation(
            navigation.projection.grid(),
            1,
            navigation.grid_origin,
            navigation.revision,
            0.25,
        );
        assert_eq!(whole.projection_hash, navigation.projection_hash);
    }
}
