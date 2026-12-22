use super::*;
use serde::Deserialize;
use std::sync::{Mutex, PoisonError, Weak};
use voxel_asset::VoxelAsset;

/// The spatial content file format. Its ids, bounds and derivation settings
/// describe the artifact for its tooling; admission reads the schema
/// versions, collision and navigation.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpatialContentArtifact {
    pub(super) schema_version: u32,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    pub(super) static_mesh_artifact_id: String,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    pub(super) bounds: SpatialContentBounds,
    pub(super) collision: SpatialContentCollision,
    pub(super) navigation: SpatialContentNavigation,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
pub(super) struct SpatialContentBounds {
    pub(super) min: [f64; 3],
    pub(super) max: [f64; 3],
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpatialContentCollision {
    pub(super) positions: Vec<[f64; 3]>,
    pub(super) triangles: Vec<[u32; 3]>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpatialContentNavigation {
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    pub(super) id: String,
    pub(super) config: SpatialContentNavigationConfig,
    pub(super) cells: Vec<SpatialContentNavigationCell>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpatialContentNavigationConfig {
    pub(super) schema_version: u32,
    pub(super) cell_size: f64,
    pub(super) level_quantum: f64,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    pub(super) maximum_slope_degrees: f64,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    pub(super) required_headroom: f64,
    #[cfg_attr(not(test), allow(dead_code, reason = "descriptive"))]
    pub(super) support_probe_drop: f64,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpatialContentNavigationCell {
    pub(super) column: i64,
    pub(super) row: i64,
    pub(super) level: i64,
    pub(super) support_height: f64,
    pub(super) walkable: bool,
}

/// An admitted artifact's walkable cells in its own grid, with their support
/// heights.
pub(super) struct ContentNavigationCells {
    pub(super) cell_size: f64,
    pub(super) level_quantum: f64,
    pub(super) cells: Vec<(VoxelCoord, f64)>,
}

/// A spatial content artifact as admitted: its collider asset, under an id
/// given at admission, and its navigation cells. One is parsed per content
/// identity (`ContentIdentity`) and shared, unchanged, by the base artifact
/// and every placement of it; a reloaded file with new bytes has a new
/// identity and is a new admission.
pub(super) struct AdmittedSpatialContent {
    /// The content path it was first admitted from, for inspection.
    pub(super) path: String,
    /// Its collider asset's id, and the base artifact's instance id.
    pub(super) asset_id: StaticMeshAssetId,
    pub(super) collision: Option<StaticMeshColliderAsset>,
    pub(super) navigation: ContentNavigationCells,
}

impl AdmittedSpatialContent {
    pub(super) fn asset(&self) -> Option<StaticMeshAssetId> {
        self.collision.as_ref().map(|asset| asset.id)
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

impl RuntimeSpatialBridge {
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
                || !session.grids.is_empty()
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

        let cells = asset.cells();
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
}

pub(super) fn parse_spatial_content_artifact(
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
pub(super) fn asset_used_after(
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
pub(super) type AdmittedContentCache = Arc<Mutex<ContentAdmissions>>;

#[derive(Default)]
pub(super) struct ContentAdmissions {
    admitted: BTreeMap<crate::content::ContentKey, Weak<AdmittedSpatialContent>>,
    /// How many collider asset ids admissions have taken. Ids count down
    /// from `u64::MAX`, the top of the range the digest-derived ids spread
    /// over, away from the ids products choose for their own assets.
    pub(super) assets_taken: u64,
}

/// The admitted form of a spatial content artifact, parsed the first time a
/// session uses that content and shared while any session does.
pub(super) fn admit_content(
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
pub(super) struct ContentArrival {
    pub(super) id: u64,
    pub(super) content: crate::content::RetainedContent,
    pub(super) offset: [i64; 3],
    pub(super) turns: u8,
    pub(super) translation: [f64; 3],
}

impl ContentArrival {
    pub(super) fn admit(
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
