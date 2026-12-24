use super::*;

impl RuntimeAppearanceBridge {
    pub(super) fn open_resource(
        &mut self,
        request: &NativeRenderResourceRequest,
    ) -> Result<NativeRenderResourceInfo, CsharpEngineServicesError> {
        // SAFETY: the borrowed path is copied before the direct callback returns.
        let requested_path = unsafe {
            borrowed_utf8(request.path.bytes, request.path.len, "resource path")?.to_owned()
        };
        let content = self.content_path(&requested_path)?;
        // SAFETY: the borrowed keywords are copied before the call returns.
        let keywords = unsafe { shader_keywords(request.shader_keywords)? };
        self.admit_resource(
            content,
            request.filter,
            request.wrap,
            request.color_space,
            &keywords,
            false,
        )
    }

    pub(crate) fn admit_resource(
        &mut self,
        content: crate::content::RetainedContent,
        filter: NativeTextureFilter,
        wrap: NativeTextureWrap,
        color_space: NativeTextureColorSpace,
        shader_keywords: &[String],
        deferred: bool,
    ) -> Result<NativeRenderResourceInfo, CsharpEngineServicesError> {
        let (mut resource, warning) =
            self.imports
                .file(content, filter, wrap, color_space, shader_keywords)?;
        let deferred = deferred && resource.defer();
        if deferred {
            self.join_preparation_batch()?;
        }
        let sink = self.diagnostics_sink.clone();
        let state = &mut self.call.state;
        // Its warning is published once, when the body is first staged; a
        // re-open shares the staged asset and says nothing new.
        if let Some(warning) = warning.filter(|_| !state.render_resources.is_staged(&resource)) {
            warn_on_admission(sink.as_ref(), warning.code, warning.message);
        }
        let handle = state.render_resources.admit(resource)?;
        let info = state.render_resources.info(handle)?;
        if deferred {
            // Published when this call ends, so the renderer prepares it with
            // this call's batch, before anything samples it. Removing the
            // resource releases it.
            if let Some(texture) = state.render_resources.resource(handle)?.texture().cloned() {
                retain_texture_descriptor(&mut state.projector.resources_mut().textures, texture);
            }
            self.call.reconcile_resources = true;
        }
        Ok(info)
    }

    pub(super) fn destroy_resource(
        &mut self,
        resource: NativeRenderResourceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = resource.value;
        let camera_view = self.camera_view;
        let sink = self.diagnostics_sink.clone();
        let call = &mut self.call;
        // A body still building, or failed, has nothing to remove.
        if call.state.render_resources.release_reserved(handle) {
            return Ok(());
        }
        if !call.state.render_resources.release_owner(handle)? {
            return Ok(());
        }
        // SAFETY: `bind_camera_view` points at the sibling owner retained by
        // EngineServiceSet, used only during this synchronous callback.
        if camera_view
            .is_some_and(|camera_view| unsafe { &mut *camera_view }.resource_released(handle))
        {
            // The sky names the caller's handles. Released, whether or not an
            // Engine holder keeps the resource alive, it resolves to none,
            // and the camera view republishes what named it when the call
            // ends: the sky draws without it from this call on.
            let name = call
                .state
                .render_resources
                .resource(handle)?
                .asset_identity()
                .to_owned();
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_RENDER_RESOURCE_IN_USE",
                format!(
                    "renderer resource `{name}` is released while the sky, a moon, the star \
                     field, a decal atlas or the image effect uses it; they draw without it"
                ),
            );
        }
        if let Some(owner) = resource_live_owner(&call.state, handle) {
            // The caller's ownership ends now; the resource lives on for its
            // holders, and the call that releases the last of them frees it
            // (`unhold` queues it, `release_unowned_internal_resources`).
            let registry = &mut call.state.render_resources;
            let name = registry.resource(handle)?.asset_identity().to_owned();
            let holders = registry.disown(handle);
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_RENDER_RESOURCE_IN_USE",
                format!(
                    "renderer resource `{name}` is still held {holders} time(s), first by a live \
                     {owner}; it is released when the last holder lets go"
                ),
            );
            return Ok(());
        }
        remove_resource(&mut call.state, handle)?;
        reap_retired_character_materials(&mut call.state);
        release_unowned_internal_resources(&mut call.state);
        call.reconcile_resources = true;
        Ok(())
    }

    pub(super) fn resource(
        &self,
        handle: u64,
    ) -> Result<&CsharpRenderResource, CsharpEngineServicesError> {
        let state = &self.call.state;
        state.render_resources.resource(handle)
    }

    /// This call's deferred textures and meshes form its preparation batch.
    pub(crate) fn join_preparation_batch(&mut self) -> Result<(), CsharpEngineServicesError> {
        self.call.join_preparation_batch();
        Ok(())
    }

    /// The latest preparation batch, the current call's included.
    pub(crate) fn preparation_batch(&self) -> u64 {
        self.call.state.preparation_batch
    }

    /// How far the renderer's deferred preparation is; `None` without a
    /// renderer.
    pub(crate) fn ingest_renderer_preparation(
        &mut self,
        preparation: Option<crate::RendererPreparation>,
    ) {
        // A batch once drawn stays drawn: a renderer rebuilt from the
        // committed world prepares its deferred resources again without
        // reopening finished batches.
        let completed = self
            .renderer_preparation
            .map_or(0, |previous| previous.completed_batch);
        self.renderer_preparation = preparation.map(|preparation| crate::RendererPreparation {
            completed_batch: preparation.completed_batch.max(completed),
            ..preparation
        });
    }

    pub(crate) fn resource_preparation(
        &self,
    ) -> csharp_engine_abi::NativeResourcePreparationReadout {
        let last_batch = self.preparation_batch();
        // A batch with a partition still being cut is not done, renderer or not.
        let (oldest_cut, cuts) = self.partitions_cutting();
        // Nor one with a character body building, or not yet drawable.
        let (oldest_body, bodies, failed_bodies) = self.character_bodies_preparing();
        // Nor one with a mesh being made of another.
        let (oldest_made, making, failed_made) = self.meshes_being_made();
        let cut = oldest_cut
            .into_iter()
            .chain(oldest_body)
            .chain(oldest_made)
            .min()
            .map_or(last_batch, |batch| batch - 1);
        let cuts = cuts + bodies + making;
        let failed_cuts = self.failed_partition_cuts + failed_bodies + failed_made;
        match self.renderer_preparation {
            Some(renderer) => csharp_engine_abi::NativeResourcePreparationReadout {
                completed_batch: renderer.completed_batch.min(last_batch).min(cut),
                last_batch,
                pending_resources: renderer.pending + cuts,
                failed_resources: renderer.failed + failed_cuts,
            },
            // Nothing prepares or draws the textures and meshes, so they
            // wait for nothing.
            None => csharp_engine_abi::NativeResourcePreparationReadout {
                completed_batch: cut.min(last_batch),
                last_batch,
                pending_resources: cuts,
                failed_resources: failed_cuts,
            },
        }
    }
}

pub(crate) unsafe extern "C" fn open_render_resource(
    context: *mut c_void,
    request: *const NativeRenderResourceRequest,
    result: *mut NativeRenderResourceInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.open_resource(&*request),
    )
}

pub(crate) unsafe extern "C" fn destroy_render_resource(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.destroy_resource(resource),
    )
}

pub(crate) unsafe extern "C" fn read_resource_preparation(
    context: *mut c_void,
    result: *mut csharp_engine_abi::NativeResourcePreparationReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            Ok::<_, CsharpEngineServicesError>(bridge.resource_preparation())
        },
    )
}

pub(super) fn resource_set(handles: impl IntoIterator<Item = u64>) -> BTreeSet<u64> {
    handles.into_iter().filter(|handle| *handle != 0).collect()
}

fn remove_resource(
    state: &mut RuntimeAppearanceState,
    handle: u64,
) -> Result<CsharpRenderResource, CsharpEngineServicesError> {
    let resource = state.render_resources.remove(handle)?;
    if let Some(texture) = resource.texture() {
        state.projector.resources_mut().textures.remove(&texture.id);
    }
    if let Some(animated) = resource.animated_mesh() {
        state
            .projector
            .resources_mut()
            .animated_meshes
            .remove(&animated.asset);
        state.animated_default_materials.remove(&handle);
        state.character_bodies.remove(&handle);
        state.release_held(Holder::CharacterBody, handle);
    }
    if let Some(shader) = resource.shader() {
        state.projector.resources_mut().shaders.remove(&shader.id);
    }
    state.release_held(Holder::AnimationClipPack, handle);
    Ok(resource)
}

pub(super) fn release_unowned_internal_resources(state: &mut RuntimeAppearanceState) -> bool {
    let mut released = false;
    while let Some(handle) = state.render_resources.take_unowned() {
        // The handle came from a monotonic internal slot that neither the
        // caller nor any retained holder still names.
        remove_resource(state, handle).expect("live internal resource slot");
        released = true;
    }
    released
}

pub(crate) unsafe extern "C" fn open_render_resource_from_content(
    context: *mut c_void,
    request: *const NativeRenderResourceContentRequest,
    result: *mut NativeRenderResourceInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            bridge
                .content_reference(request.content)
                .and_then(|content| {
                    let keywords = unsafe { shader_keywords(request.shader_keywords)? };
                    bridge.admit_resource(
                        content,
                        request.filter,
                        request.wrap,
                        request.color_space,
                        &keywords,
                        request.deferred,
                    )
                })
        },
    )
}

pub(crate) unsafe extern "C" fn read_texture_info(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeTextureResourceInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let texture = bridge.resource(resource.value)?.texture().ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_HANDLE",
                    "the render resource is not a texture",
                )
            })?;
            Ok::<_, CsharpEngineServicesError>(NativeTextureResourceInfo {
                width: texture.width,
                height: texture.height,
            })
        },
    )
}
