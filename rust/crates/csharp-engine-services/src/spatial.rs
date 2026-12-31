mod artifact_binary;
mod character;
mod collision_geometry;
mod collision_inspection;
mod collision_navigation;
mod collision_residency;
mod collision_scene;
mod contacts;
mod content_artifacts;
mod content_residency;
mod crawler;
mod crowd_ground;
mod heightfield_collider;
mod inspection;
mod light;
mod navigation_areas;
mod navigation_ends;
mod navigation_grids;
mod navigation_paths;
mod navigation_solids;
mod queries;
mod shared_grids;
mod static_deferred;
mod surface_navigation;
#[cfg(test)]
mod tests;
mod triggers;
mod vegetation_collider;

pub(crate) use collision_scene::SpatialCollisionSource;
pub(crate) use content_artifacts::VoxelAssetSpatialPublishFacts;
pub(crate) use crowd_ground::{CellCosts, CrowdCells, GroundMark};
pub(crate) use light::{lights, luminance, unit_normal};
pub(crate) use queries::native_array;

use crate::composition::{
    borrowed_slice, native_quat, native_vec3, native_vec3_value, CsharpEngineServicesError, ABI_OK,
};
use crate::operation_diagnostics::{serve, Refusal, RefusalDiagnostic};
use core_ids::EntityId;
use core_math::Vec3;
use core_space::{VoxelCoord, VoxelGridSpec};
use csharp_engine_abi::*;
use engine_spatial::{
    character_edge_outcome, character_edge_outcome_between_clear_supports, character_jump_plan,
    CharacterCapsule, CharacterCollisionQueryStats, CharacterCollisionSource,
    CharacterControllerConfig, CharacterControllerError, CharacterControllerReceipt,
    CharacterControllerService, CharacterEdgeOutcome, CharacterGround, CharacterJumpOutcome,
    CharacterJumpPlan, CharacterObstacle, CharacterStance, MaterialVoxel, ShapeContact, SolidBox,
    SoundSolids, StaticMeshAssetId, StaticMeshBaked, StaticMeshColliderAsset,
    StaticMeshColliderInstance, StaticMeshFootprints, StaticMeshInstanceId,
    StaticMeshResidencyPlan, StaticMeshTransform, SurfaceMeshOptions, SurfaceMode, Surroundings,
    TriggerVolumeSystem, TurnedBox, VoxelCollisionScene,
};
use runtime_diagnostics::{
    RuntimeDiagnosticDisposition, RuntimeDiagnosticEvent, RuntimeDiagnosticSeverity,
    RuntimeDiagnosticsSink, RuntimeUpdateAttribution,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use svc_pathfinding::{
    planar_nav_offsets, ColumnTable, NavEdgeAdmission, NavProjection, NavTraversalOverlay,
    PlanarNavNeighborPolicy, VolumetricNavTraversalOverlay,
};

use character::{
    capture_character_continuation, character_config, character_obstacle,
    default_character_controller_config, native_character_collision_source,
    native_character_config, native_character_source, propose_character_step,
    read_character_controller, validate_character_controller_command,
    validate_character_controller_config,
};
use collision_navigation::{
    derive_collision_navigation, CollisionNavigationCache, CollisionNavigationDelta,
    CollisionNavigationGraph, CollisionNavigationPolicy, ColumnBounds, DerivationKey, GridChanges,
    Lane, Previous, SceneRevisions, SupportSnap,
};
use collision_residency::{
    apply_collision_residency, read_collision_residency, replace_spatial_collision,
};
#[cfg(test)]
use content_artifacts::parse_spatial_content_artifact;
use content_artifacts::{
    admit_content, asset_used_after, AdmittedContentCache, AdmittedSpatialContent, ContentArrival,
    ContentNavigationCells, SpatialContentArtifact, SpatialContentBounds, SpatialContentCollision,
    SpatialContentNavigation, SpatialContentNavigationCell, SpatialContentNavigationConfig,
};
use content_residency::{
    admit_content_batch, apply_spatial_content_artifact_residency, layer_cells,
    read_spatial_content_artifact, replace_spatial_content_artifact, ComposedCells,
    ContentAdmission, ContentBatch, PlacedContentArtifact, SpatialContentComposition,
};
use navigation_areas::{NavigationArea, NavigationRules};
use navigation_grids::{
    clear_navigation, clear_spatial_navigation_traversal,
    clear_spatial_volumetric_navigation_traversal, native_nav_cell, nav_cell, navigation_grid,
    read_navigation_grids, read_navigation_projection, read_spatial_collision_navigation,
    read_spatial_collision_navigation_changes, replace_spatial_collision_navigation,
    replace_spatial_navigation, replace_spatial_navigation_traversal,
    replace_spatial_volumetric_navigation_traversal, replace_spatial_voxel_navigation,
    volumetric_config, CancelOnDrop, NavigationGrid, NavigationSource, NavigationState,
    NavigationVerticalMapping, PendingDerivation, Stand, COLLISION_NAVIGATION_CLEARANCE_EPSILON,
    COLLISION_NAVIGATION_EPSILON,
};
#[cfg(test)]
use navigation_paths::evaluate_navigation_step_facts;
use navigation_paths::{
    evaluate_navigation_step, evaluate_navigation_waypoint, request_navigation_path,
    request_volumetric_navigation_path, request_weighted_navigation_path,
    request_weighted_volumetric_navigation_path,
};
use queries::{
    aabb_overlaps, cast_capsule, cast_ray, cast_segment, collider_bounds, contains_point,
    filter_matches, filtered_entities, ignored_set, native_f64_vec3, overlap_aabb, overlap_capsule,
    pick_voxel, sweep_aabb,
};
pub use shared_grids::SharedNavigationGrids;
use triggers::{
    checked_u32, query_triggers_at_points, read_trigger, reconcile_triggers, register_trigger,
    restore_triggers, set_trigger_active,
};

/// Engine-owned collision/navigation mechanisms. Player and game state never
/// live here: character and ray queries read the call's typed facts directly.
pub(crate) struct RuntimeSpatialBridge {
    pub(crate) sessions: BTreeMap<u64, SpatialSession>,
    /// The latest Spatial or Voxel refusal; both tables share this bridge.
    collision_source: SpatialCollisionSource,
    sibling_appearance: Option<*mut crate::appearance::RuntimeAppearanceBridge>,
    /// The Dynamics worlds a character step meets the bodies of.
    sibling_dynamics: Option<*const crate::dynamics::RuntimeDynamicsBridge>,
    /// The ImplicitSurfaces owner a density stamp reads its field from.
    pub(crate) sibling_implicit: Option<*mut crate::implicit_surfaces::RuntimeImplicitBridge>,
    content: Option<*const crate::content::RuntimeContentBridge>,
    admitted_content: AdmittedContentCache,
    next_session: u64,
    /// Whole grids kept for other sessions; the test host's only.
    pub(crate) shared_grids: Option<Arc<SharedNavigationGrids>>,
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
    /// What the call's edits of voxels had fly off.
    pub(crate) thrown: Vec<crate::debris::Thrown>,
    /// How much debris there is in the game as a whole, of bodies as well.
    pub(crate) debris: NativeVoxelDebrisSettings,
    /// What a product request asked for outside its range and went on.
    pub(crate) request_warnings: crate::diagnostics::RequestWarnings,
}

pub(crate) struct SpatialSession {
    pub(crate) scene: Arc<VoxelCollisionScene>,
    pub(crate) world_origin: engine_spatial::WorldOriginState,
    /// The published grids by id: collision-derived ones, for agents of
    /// several sizes, beside the composition's; or one of another kind,
    /// alone.
    grids: BTreeMap<u64, NavigationGrid>,
    /// What is closed or dear on whatever grid is laid under an id.
    navigation_areas: BTreeMap<u64, navigation_areas::NavigationAreas>,
    /// The grid published last, which a request naming no grid reads.
    latest_grid: Option<u64>,
    navigation_revision: u64,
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
    /// The scene's levels taking in its changes on a worker thread. Nothing
    /// waits for it: what is far shows a change a little later.
    cube_levels: Option<engine_spatial::CubeLevelsRebuild>,
    /// When the next of those may begin.
    cube_levels_from: Option<Instant>,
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
        for grid in self.grids.values_mut() {
            for (origin, shift) in grid.navigation.grid_origin.iter_mut().zip(shift) {
                *origin += shift;
            }
            if let Some(cache) = &mut grid.cache {
                cache.rebase(before, after, shift);
            }
        }
        self.shift_areas(shift);
        self.rebase_surface_grids(shift);
    }
}

impl RuntimeSpatialBridge {
    pub(crate) fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
            collision_source: SpatialCollisionSource::new(),
            sibling_appearance: None,
            sibling_dynamics: None,
            sibling_implicit: None,
            content: None,
            admitted_content: AdmittedContentCache::default(),
            next_session: 1,
            shared_grids: None,
            next_heightfield_collider: 1,
            prepared_world_origins: BTreeMap::new(),
            next_world_origin_prepared: 1,
            borrowed: Default::default(),
            update_attribution: RuntimeUpdateAttribution::default(),
            last_character_query_stats: CharacterCollisionQueryStats::default(),
            distance_fields: false,
            diagnostics: None,
            request_warnings: Default::default(),
            thrown: Vec::new(),
            debris: crate::debris::SETTINGS,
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

    /// Keep a session's coarse meshes while a presentation draws its distant
    /// chunks coarse, or drop them (`VoxelCollisionScene::set_coarse_meshes`):
    /// `smooth` for a scene with reconstructed materials, `cubes` for one of
    /// cubes alone. Nothing happens when they are already so.
    pub(crate) fn keep_coarse_meshes(
        &mut self,
        handle: NativeSpatialSessionHandle,
        smooth: bool,
        cubes: bool,
    ) -> Result<(), CsharpEngineServicesError> {
        let scene = &self.session_mut(handle)?.scene;
        let keep = if scene.mesh_options().all_greedy() {
            cubes
        } else {
            smooth
        };
        if scene.keeps_coarse_meshes() == (keep && scene.has_coarse_meshes()) {
            return Ok(());
        }
        self.edit_scene(handle, |session| {
            Arc::make_mut(&mut session.scene).set_coarse_meshes(keep)
        })
    }

    /// The material slots the session's presentations draw glowing
    /// (`VoxelCollisionScene::set_glowing_materials`).
    pub(crate) fn set_glowing_materials(
        &mut self,
        handle: NativeSpatialSessionHandle,
        slots: std::collections::BTreeSet<u16>,
    ) -> Result<(), CsharpEngineServicesError> {
        let options = self.session_mut(handle)?.scene.mesh_options();
        if slots == options.glowing {
            return Ok(());
        }
        self.edit_scene(handle, |session| {
            Arc::make_mut(&mut session.scene).set_glowing_materials(slots)
        })
    }

    /// The relief a presentation of the session draws its cubes with
    /// (`VoxelCollisionScene::set_reliefs`).
    pub(crate) fn set_reliefs(
        &mut self,
        handle: NativeSpatialSessionHandle,
        reliefs: Arc<svc_mesh::Reliefs>,
    ) -> Result<(), CsharpEngineServicesError> {
        let now = self.session_mut(handle)?.scene.reliefs();
        if now.map_or(reliefs.is_empty(), |now| **now == *reliefs) {
            return Ok(());
        }
        self.edit_scene(handle, |session| {
            Arc::make_mut(&mut session.scene).set_reliefs(reliefs)
        })
    }

    pub(crate) fn bind_dynamics(&mut self, dynamics: &crate::dynamics::RuntimeDynamicsBridge) {
        // As `bind_appearance`.
        self.sibling_dynamics = Some(dynamics);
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
        self.install_cube_levels();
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

    pub(crate) fn update_attribution(&self) -> RuntimeUpdateAttribution {
        self.update_attribution
    }

    pub(crate) fn bind_content(&mut self, content: &crate::content::RuntimeContentBridge) {
        self.content = Some(content as *const crate::content::RuntimeContentBridge);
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
                grids: BTreeMap::new(),
                navigation_areas: BTreeMap::new(),
                latest_grid: None,
                navigation_revision: 0,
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
                cube_levels: None,
                cube_levels_from: None,
                static_deferred: Default::default(),
                heightfield_colliders: Default::default(),
                vegetation_colliders: Default::default(),
                diagnostics: self.diagnostics.clone(),
            },
        );
        self.publish_scene(NativeSpatialSessionHandle { value }, scene);
        Ok(NativeSpatialSessionHandle { value })
    }
}

impl RuntimeSpatialBridge {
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
}

pub(crate) fn surface_mode(mode: NativeVoxelSurfaceMode) -> SurfaceMode {
    match mode {
        NativeVoxelSurfaceMode::GreedyCubes => SurfaceMode::GreedyCubes,
        NativeVoxelSurfaceMode::MarchingCubes => SurfaceMode::MarchingCubes,
        NativeVoxelSurfaceMode::DualContouring => SurfaceMode::DualContouring,
    }
}

unsafe extern "C" fn create_spatial_session(
    context: *mut c_void,
    config: NativeSpatialSessionConfig,
    handle: *mut NativeSpatialSessionHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        handle,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.create(config),
    )
}

unsafe extern "C" fn destroy_spatial_session(
    context: *mut c_void,
    handle: NativeSpatialSessionHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeSpatialBridge| {
            bridge.sessions.remove(&handle.value).ok_or_else(|| {
                spatial_error(
                    "CSHARP_SPATIAL_SESSION",
                    "C# used an unknown or disposed spatial session",
                )
            })?;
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
                .sound_solids
                .borrow_mut()
                .remove(&handle.value);
            bridge
                .collision_source
                .origins
                .borrow_mut()
                .remove(&handle.value);
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

unsafe extern "C" fn read_projection(
    context: *mut c_void,
    request: NativeSpatialProjectionReadRequest,
    readout: *mut NativeSpatialProjectionReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_projection(request),
    )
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
        read_collision_navigation_changes: read_spatial_collision_navigation_changes,
        replace_navigation_traversal: replace_spatial_navigation_traversal,
        clear_navigation_traversal: clear_spatial_navigation_traversal,
        set_navigation_areas: navigation_areas::set_areas,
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
        evaluate_navigation_waypoint,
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
        sample_light: light::sample_light,
        set_sound_solids: collision_scene::set_sound_solids,
        read_collision_geometry: collision_geometry::read_collision_geometry,
    }
}

fn spatial_error(code: &'static str, detail: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(code, detail)
}

fn finite_vec3(value: Vec3) -> bool {
    [value.x, value.y, value.z].into_iter().all(f32::is_finite)
}
