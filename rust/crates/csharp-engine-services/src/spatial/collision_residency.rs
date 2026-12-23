use super::*;

/// What a static mesh collider is, and the world box it fills where known.
type MeshFootprint = (u64, Option<([f64; 3], [f64; 3])>);

impl SpatialSession {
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
    pub(super) fn start_deferred(&mut self) {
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
            Ok(static_deferred::Prepared::Collision(plan, baked)) => self
                .change_static_meshes(|session| {
                    Arc::make_mut(&mut session.scene).install_static_mesh_residency(plan, baked)
                })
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

    /// Applies a collision change confined to the world boxes `change`
    /// returns, so the next collision-derived navigation publication
    /// re-derives only the columns near them.
    pub(crate) fn change_collision<R>(
        &mut self,
        change: impl FnOnce(&mut VoxelCollisionScene) -> (R, Vec<([f64; 3], [f64; 3])>),
    ) -> R {
        let before = SceneRevisions::of(&self.scene);
        let (result, regions) = change(Arc::make_mut(&mut self.scene));
        self.record_change(before, regions);
        result
    }

    /// [`Self::change_collision`] for a change of the static mesh colliders:
    /// the world boxes of those it placed, moved or removed, read before and
    /// after it.
    pub(super) fn change_static_meshes<R>(&mut self, change: impl FnOnce(&mut Self) -> R) -> R {
        let before = SceneRevisions::of(&self.scene);
        let mut stood = self.mesh_footprints();
        let result = change(self);
        let mut regions = Vec::new();
        for (id, (identity, bounds)) in self.mesh_footprints() {
            match stood.remove(&id) {
                Some((same, _)) if same == identity => {}
                Some((_, former)) => regions.extend([former, bounds]),
                None => regions.push(bounds),
            }
        }
        regions.extend(stood.into_values().map(|(_, former)| former));
        // A mesh whose bounds are unknown may have changed anything, which
        // unrecorded makes the next publication derive everything.
        if let Some(regions) = regions.into_iter().collect() {
            self.record_change(before, regions);
        }
        result
    }

    /// The static mesh colliders as [`Self::change_static_meshes`] compares
    /// them, or none while no navigation is derived from them.
    fn mesh_footprints(&self) -> BTreeMap<StaticMeshInstanceId, MeshFootprint> {
        if self.derivations.is_empty() && self.grids.values().all(|grid| grid.cache.is_none()) {
            return BTreeMap::new();
        }
        self.scene
            .static_mesh_projection()
            .instance_footprints()
            .map(|(id, identity, bounds)| (id, (identity, bounds)))
            .collect()
    }

    fn record_change(&mut self, before: SceneRevisions, regions: Vec<([f64; 3], [f64; 3])>) {
        let after = SceneRevisions::of(&self.scene);
        for cache in self
            .grids
            .values_mut()
            .filter_map(|grid| grid.cache.as_mut())
        {
            cache.record_change(before, after, regions.clone());
        }
        for pending in self.derivations.values_mut() {
            pending
                .changes
                .record_change(before, after, regions.clone());
        }
    }
}

impl RuntimeSpatialBridge {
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

    fn replace_collision(
        &mut self,
        request: &NativeCollisionReplaceRequest,
    ) -> Result<NativeCollisionReplaceReceipt, CsharpEngineServicesError> {
        self.mutate_collision(request, None)
    }

    pub(super) fn apply_collision_residency(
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

    pub(super) fn read_collision_residency(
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
        let receipt = session
            .change_static_meshes(|session| {
                source.change_scene(request.session, &mut session.scene, |scene| {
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

pub(super) unsafe extern "C" fn replace_spatial_collision(
    context: *mut c_void,
    request: *const NativeCollisionReplaceRequest,
    receipt: *mut NativeCollisionReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.replace_collision(&*request),
    )
}

pub(super) unsafe extern "C" fn apply_collision_residency(
    context: *mut c_void,
    request: *const NativeCollisionResidencyRequest,
    receipt: *mut NativeCollisionReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.apply_collision_residency(&*request),
    )
}

pub(super) unsafe extern "C" fn read_collision_residency(
    context: *mut c_void,
    request: NativeCollisionResidencyReadRequest,
    output: *mut NativeCollisionResidencyReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_collision_residency(request),
    )
}
