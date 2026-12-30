use super::*;

#[derive(Debug, Clone, Copy)]
pub(super) struct SpatialContentIdentity {
    content_reference: NativeContentReferenceHandle,
    collision_revision: u64,
    navigation_revision: u64,
    collision_vertex_count: u64,
    collision_triangle_count: u64,
    navigation_cell_count: u64,
    collision_projection_hash: u64,
    navigation_projection_hash: u64,
}

/// A placed artifact: its collision is the static-mesh instance under its
/// product identity, of its content's asset.
#[derive(Clone)]
pub(super) struct PlacedContentArtifact {
    pub(super) content: Arc<AdmittedSpatialContent>,
    pub(super) offset: [i64; 3],
    /// Quarter turns about +Y, 0 to 3.
    pub(super) turns: u8,
    /// Continuous world-unit translation after the integer offset and turn.
    pub(super) translation: [f64; 3],
}

impl PlacedContentArtifact {
    pub(super) fn asset(&self) -> Option<StaticMeshAssetId> {
        self.content.asset()
    }

    pub(super) fn cells(&self) -> impl Iterator<Item = ComposedCell> + '_ {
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
pub(super) fn layer_cells(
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
pub(super) struct ComposedCells {
    /// The support and centre each layer puts in each cell it covers; a
    /// layer covering a cell twice keeps its higher support.
    pub(super) layers: BTreeMap<(VoxelCoord, CompositionLayer), (f64, [f64; 2])>,
    /// The layers with a cell centred off its grid cell's centre in X/Z.
    pub(super) translated: BTreeSet<CompositionLayer>,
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
    pub(super) fn remove(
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
    pub(super) fn composed(&self, cell: VoxelCoord) -> Option<(f64, [f64; 2])> {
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
    pub(super) fn navigation(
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
        let cells = composed.iter().map(|&(cell, ..)| cell);
        let projection = NavProjection::from_walkable_cells(grid, cells);
        let stands = composed
            .into_iter()
            .map(|(cell, height, place)| (cell, Stand { height, place }));
        NavigationState {
            source: NavigationSource::Content,
            traversal: NavigationRules::default(),
            projection_hash: projection.projection_hash(),
            projection,
            policy: PlanarNavNeighborPolicy {
                max_step_cells,
                diagonal: false,
                long_diagonals: false,
            },
            edge_admission: None,
            components: None,
            agent_height_voxels: 0,
            require_solid_floor: false,
            volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
            vertical_mapping: Some(NavigationVerticalMapping::new(
                level_quantum,
                ColumnTable::new(stands),
                !self.translated.is_empty(),
                None,
                true,
                grid,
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
pub(super) struct SpatialContentComposition {
    pub(super) active: bool,
    pub(super) base: Option<(SpatialContentIdentity, Arc<AdmittedSpatialContent>)>,
    pub(super) placed: BTreeMap<u64, PlacedContentArtifact>,
    pub(super) cells: ComposedCells,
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
    pub(super) fn recompose_cells(&mut self, grid: Option<VoxelGridSpec>) {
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

    /// The composition's navigation after its `touched` cells changed: the
    /// `former` one changed in place on the same `grid` when they are fewer
    /// than the cells it holds, otherwise built whole. Overlays a product
    /// set on it go, as when it is built.
    fn recomposed_navigation(
        &self,
        former: Option<NavigationState>,
        grid: VoxelGridSpec,
        max_step_cells: u8,
        grid_origin: [f64; 3],
        revision: u64,
        mut touched: Vec<VoxelCoord>,
    ) -> NavigationState {
        let level_quantum = self.level_quantum();
        touched.sort_unstable();
        touched.dedup();
        if let Some(mut current) = former.filter(|former| {
            former.projection.grid() == grid
                && former.vertical_mapping.is_some()
                && touched.len() < former.projection.walkable_len()
        }) {
            current.recompose(&self.cells, &touched, level_quantum);
            current.policy = PlanarNavNeighborPolicy {
                max_step_cells,
                diagonal: false,
                long_diagonals: false,
            };
            current.traversal.set_rows(NavTraversalOverlay::empty());
            current.volumetric_traversal = VolumetricNavTraversalOverlay::empty();
            current.revision = revision;
            current
        } else {
            self.cells
                .navigation(grid, max_step_cells, grid_origin, revision, level_quantum)
        }
    }
}

impl SpatialSession {
    /// Install a content batch a worker admitted: its collision, then the
    /// composition and navigation it built, under a new navigation revision.
    pub(super) fn install_content(&mut self, admission: ContentAdmission) -> Result<(), String> {
        let ContentAdmission {
            composition,
            mut navigation,
            collision,
            baked,
        } = admission;
        let installed = self.change_static_meshes(|session| {
            Arc::make_mut(&mut session.scene).install_static_mesh_residency(collision, baked)
        });
        if let Err(error) = installed {
            // The worker changed the cells it took; the layers are as they
            // were.
            self.content.recompose_cells(self.content_grid_spec());
            return Err(format!("{error:?}"));
        }
        let former = self.take_content_grid(navigation.grid_id());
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
        self.publish(navigation, None);
        let replaced = (cells, former);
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
    pub(super) fn content_grid_origin(&self) -> [f64; 3] {
        self.content_grid()
            .map_or([0.0; 3], |navigation| navigation.grid_origin)
    }

    pub(super) fn content_grid_spec(&self) -> Option<VoxelGridSpec> {
        self.content_grid()
            .map(|navigation| navigation.projection.grid())
    }

    /// Whether `navigation` is the composition's grid.
    pub(super) fn is_content_grid(&self, navigation: &NavigationState) -> bool {
        self.content.active && matches!(navigation.source, NavigationSource::Content)
    }

    /// Whether the composition's grid is under `grid_id`.
    pub(super) fn is_content_grid_id(&self, grid_id: u64) -> bool {
        let content = self.content_grid();
        content.is_some_and(|content| content.grid_id() == grid_id)
    }

    /// The composition's grid.
    pub(super) fn content_grid(&self) -> Option<&NavigationState> {
        self.grids
            .values()
            .map(|grid| &grid.navigation)
            .find(|navigation| self.is_content_grid(navigation))
    }

    /// Takes the composition's grid for a content publication on `grid_id`,
    /// which follows. Grids under other ids keep standing and deriving; one
    /// under `grid_id` or the composition's id, and its derivation, go, as
    /// does one that held the session alone.
    fn take_content_grid(&mut self, grid_id: u64) -> Option<NavigationState> {
        let content = self.content_grid().map(NavigationState::grid_id);
        self.drop_lone_grid();
        for id in content.into_iter().chain([grid_id]) {
            self.derivations.remove(&id);
            self.refused_derivations.remove(&id);
        }
        let taken = content.and_then(|id| self.grids.remove(&id));
        self.grids.remove(&grid_id);
        taken.map(|grid| grid.navigation)
    }

    /// Recomposes the composition's grid where it stands, after its
    /// `touched` cells changed, under a new navigation revision. Which grid
    /// is the latest does not change.
    pub(super) fn recompose_content_grid(&mut self, touched: Vec<VoxelCoord>) {
        let id = self.content_grid().map(NavigationState::grid_id);
        let Some(current) = id.and_then(|id| self.grids.remove(&id)) else {
            return;
        };
        let current = current.navigation;
        let (grid, max_step_cells, grid_origin) = (
            current.projection.grid(),
            current.policy.max_step_cells,
            current.grid_origin,
        );
        self.navigation_revision += 1;
        let navigation = self.content.recomposed_navigation(
            Some(current),
            grid,
            max_step_cells,
            grid_origin,
            self.navigation_revision,
            touched,
        );
        let cache = None;
        self.grids
            .insert(navigation.grid_id(), NavigationGrid { navigation, cache });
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
}

impl RuntimeSpatialBridge {
    pub(super) fn replace_content_artifact(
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
            steps: NativeNavigationSteps::Straight,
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
        session.take_content_grid(request.navigation_grid_id);
        session.navigation_revision = navigation_revision;
        session.publish(navigation, None);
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
    pub(super) fn apply_content_artifact_residency(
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
        let receipt = session
            .change_static_meshes(|session| {
                source.change_scene(request.session, &mut session.scene, |scene| {
                    scene.install_static_mesh_residency(collision, baked)
                })
            })
            .map_err(content_collision_error)?;
        let former = session.take_content_grid(config.grid_id);
        let touched = session
            .content
            .place(&leaving, arriving, grid, &AtomicUsize::new(0));
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session.content.recomposed_navigation(
            former,
            grid,
            config.max_step_cells,
            grid_origin,
            navigation_revision,
            touched,
        );
        session.publish(navigation, None);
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
}

pub(super) unsafe extern "C" fn replace_spatial_content_artifact(
    context: *mut c_void,
    request: *const NativeSpatialContentArtifactReplaceRequest,
    output: *mut NativeSpatialContentArtifactReplaceReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.replace_content_artifact(&*request),
    )
}

pub(super) unsafe extern "C" fn apply_spatial_content_artifact_residency(
    context: *mut c_void,
    request: *const NativeSpatialContentArtifactResidencyRequest,
    output: *mut NativeSpatialContentArtifactResidencyReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.apply_content_artifact_residency(&*request),
    )
}

pub(super) unsafe extern "C" fn read_spatial_content_artifact(
    context: *mut c_void,
    request: NativeSpatialContentArtifactReadRequest,
    readout: *mut NativeSpatialContentArtifactReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_content_artifact(request),
    )
}

/// The rotation `turns` quarter turns about +Y, as a quaternion.
fn quarter_turn_rotation(turns: u8) -> [f64; 4] {
    let half = f64::from(turns) * std::f64::consts::FRAC_PI_4;
    [0.0, half.sin(), 0.0, half.cos()]
}

/// The cell `[column, row]` of an artifact turned `turns` quarter turns about
/// +Y around its origin, where a quarter turn takes (x, z) to (z, -x).
pub(super) fn quarter_turned_cell([column, row]: [i64; 2], turns: u8) -> [i64; 2] {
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
pub(super) fn quarter_turned_point([x, z]: [f64; 2], turns: u8) -> [f64; 2] {
    match turns {
        1 => [z, -x],
        2 => [-x, -z],
        3 => [-z, x],
        _ => [x, z],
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
    pub(crate) fn placing(&self) -> static_deferred::Placing {
        static_deferred::Placing {
            ids: self.arrivals.iter().map(|arrival| arrival.id).collect(),
            grid_id: self.config.grid_id,
        }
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
        steps: NativeNavigationSteps::Straight,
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
pub(super) fn admit_content_batch(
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
