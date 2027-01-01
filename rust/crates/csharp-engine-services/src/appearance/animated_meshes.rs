use super::*;

impl RuntimeAppearanceBridge {
    pub(super) unsafe fn update_animated_mesh_materials(
        &mut self,
        request: &NativeAnimatedMeshMaterialUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let bindings = borrowed_slice(
            request.bindings,
            request.bindings_len,
            "animated mesh material bindings",
        )?;
        let call = &mut self.call;
        let (identity, embedded_slots) =
            animated_appearance_slots(call, request.appearance, "material bindings")?;
        // The resource's default slot materials stand under the bindings; a
        // repeated slot takes its last binding.
        let mut by_slot: BTreeMap<u16, NativeMaterialHandle> = call
            .state
            .animated_appearances
            .get(&request.appearance.value)
            .and_then(|resource| call.state.animated_default_materials.get(resource))
            .into_iter()
            .flatten()
            .filter(|(_, handle)| call.state.materials.contains_key(handle))
            .map(|&(slot, value)| (slot, NativeMaterialHandle { value }))
            .collect();
        for binding in bindings {
            let slot = u16::try_from(binding.material_slot).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_SLOT",
                    "animated mesh material slot exceeded u16",
                )
            })?;
            if !embedded_slots.contains(&slot) {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_SLOT",
                    "animated mesh material binding names an unbound embedded slot",
                ));
            }
            by_slot.insert(slot, binding.material);
        }
        let mut material_overrides = Vec::with_capacity(by_slot.len());
        let mut material_handles = BTreeSet::new();
        for (slot, handle) in by_slot {
            let material = call
                .state
                .materials
                .get(&handle.value)
                .cloned()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_MATERIAL_HANDLE",
                        "material handle is not live",
                    )
                })?;
            material_overrides.push(MeshMaterialSlot { slot, material });
            material_handles.insert(handle.value);
        }
        match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::AnimatedMesh {
                material_overrides: current,
                ..
            }) => {
                *current = material_overrides;
            }
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_APPEARANCE",
                    "material bindings require a live animated mesh appearance",
                ));
            }
        }
        call.state
            .bind_appearance_materials(request.appearance.value, material_handles);
        if reap_retired_character_materials(&mut call.state) {
            release_unowned_internal_resources(&mut call.state);
            call.reconcile_resources = true;
        }
        Ok(())
    }

    /// Replaces the factor overrides of an animated appearance's embedded
    /// material slots.
    pub(super) unsafe fn update_animated_mesh_material_factors(
        &mut self,
        request: &NativeAnimatedMeshMaterialFactorsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let factors = borrowed_slice(
            request.factors,
            request.factors_len,
            "animated mesh material factors",
        )?;
        let call = &mut self.call;
        let (identity, embedded_slots) =
            animated_appearance_slots(call, request.appearance, "material factors")?;
        let mut parameters = BTreeMap::new();
        let mut perceived = false;
        for factor in factors {
            let slot = u16::try_from(factor.material_slot)
                .ok()
                .filter(|slot| embedded_slots.contains(slot))
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATED_MESH_SLOT",
                        "animated mesh material factors name an unbound embedded slot",
                    )
                })?;
            let value =
                mesh_material_parameters(factor, "CSHARP_ANIMATED_MESH_FACTORS", &mut perceived)?;
            parameters.insert(slot, value);
        }
        match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::AnimatedMesh {
                material_parameters: current,
                ..
            }) => *current = parameters,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_APPEARANCE",
                    "material factors require a live animated mesh appearance",
                ))
            }
        }
        if perceived {
            self.request_warnings
                .warn("CSHARP_ANIMATED_MESH_FACTORS", || {
                    MESH_FACTORS_PERCEIVED.to_owned()
                });
        }
        Ok(())
    }

    pub(super) fn open_animated_mesh(
        &mut self,
        request: &NativeAnimatedMeshResourceRequest,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        let requested_path = unsafe {
            borrowed_utf8(
                request.path.bytes,
                request.path.len,
                "animated mesh resource path",
            )?
            .to_owned()
        };
        let content = self.content_path(&requested_path)?;
        self.admit_animated_mesh(content, request.deferred)
    }

    /// Admits an animated GLB; `deferred`, the renderer prepares it off the
    /// update with this call's preparation batch.
    pub(crate) fn admit_animated_mesh(
        &mut self,
        content: crate::content::RetainedContent,
        deferred: bool,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        if !deferred {
            return self.admit_animated_content(content, false);
        }
        let resource = self.imports.animated(content, false)?;
        self.admit_imported_animated_mesh(resource, true)
    }

    /// Admits an imported animated mesh; `deferred`, as
    /// [`Self::admit_animated_mesh`].
    pub(crate) fn admit_imported_animated_mesh(
        &mut self,
        mut resource: CsharpRenderResource,
        deferred: bool,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        if !deferred {
            let handle = self.call.state.render_resources.admit(resource)?;
            return Ok(NativeRenderResourceHandle { value: handle });
        }
        resource.defer();
        let handle = self.call.state.render_resources.admit(resource)?;
        self.define_deferred_animated_mesh(handle)?;
        Ok(NativeRenderResourceHandle { value: handle })
    }

    /// Defines a live deferred animated mesh when this call ends, with its
    /// preparation batch, whether or not an appearance shows it yet.
    pub(crate) fn define_deferred_animated_mesh(
        &mut self,
        handle: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        self.join_preparation_batch()?;
        let call = &mut self.call;
        let mesh = animated_mesh_asset(&call.state.render_resources, handle)?.clone();
        let catalog = &mut call.state.projector.resources_mut().animated_meshes;
        if !catalog.contains(&mesh.asset) {
            catalog.push(Arc::new(mesh));
        }
        call.reconcile_resources = true;
        Ok(())
    }

    pub(super) fn open_animation_clip_pack(
        &mut self,
        request: &NativeAnimationClipPackResourceRequest,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        let requested_path = unsafe {
            borrowed_utf8(
                request.path.bytes,
                request.path.len,
                "animation clip-pack resource path",
            )?
            .to_owned()
        };
        let content = self.content_path(&requested_path)?;
        self.admit_animation_clip_pack(content)
    }

    fn admit_animation_clip_pack(
        &mut self,
        content: crate::content::RetainedContent,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        self.admit_animated_content(content, true)
    }

    fn admit_animated_content(
        &mut self,
        content: crate::content::RetainedContent,
        clip_pack: bool,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        let resource = self.imports.animated(content, clip_pack)?;
        let handle = self.call.state.render_resources.admit(resource)?;
        Ok(NativeRenderResourceHandle { value: handle })
    }

    pub(super) fn associate_animation_clip_pack(
        &mut self,
        request: &NativeAnimationClipPackAssociationRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.associate_clip_pack(request, AnimationClipPackBinding::Rig)
    }

    pub(super) fn associate_clip_pack(
        &mut self,
        request: &NativeAnimationClipPackAssociationRequest,
        binding: AnimationClipPackBinding,
    ) -> Result<(), CsharpEngineServicesError> {
        let producer = borrowed_request_utf8(request.producer, "animation clip-pack producer")?;
        let license = borrowed_request_utf8(request.license, "animation clip-pack license")?;

        let primary = self.resource(request.primary_mesh.value)?.clone();
        if primary.kind() != CsharpRenderResourceKind::AnimatedMesh {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_PRIMARY",
                "clip-pack association requires an admitted primary animated mesh",
            ));
        }
        let pack = self.resource(request.clip_pack.value)?.clone();
        if pack.kind() != CsharpRenderResourceKind::AnimationClipPack {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_RESOURCE_KIND",
                "clip-pack association requires an admitted animation clip-pack resource",
            ));
        }
        let asset = format!(
            "animation-clip-pack/{}",
            render_model::content_name(pack.identity())
        );
        // Every open of one model is the same resource, so a later opener
        // associates what an earlier one did, and may do so once an appearance
        // has closed association to anything new.
        if primary
            .animated_mesh()
            .is_some_and(|mesh| mesh.clip_packs.iter().any(|carried| carried.asset == asset))
        {
            return Ok(());
        }
        let primary_mesh = primary.animated_mesh().cloned().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_PRIMARY",
                "primary animated mesh resource did not retain an animated descriptor",
            )
        })?;
        let pack_mesh = pack.animated_mesh().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_RESOURCE_KIND",
                "clip-pack resource did not retain an imported animated descriptor",
            )
        })?;
        let primary_rig = primary_mesh.rig.clone().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_PRIMARY_RIG",
                "primary animated mesh has no importer-derived named skin rig",
            )
        })?;
        let pack_rig = pack_mesh.rig.clone().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_RIG",
                "animation clip-pack has no importer-derived named skin rig",
            )
        })?;
        // Both bindings bind a pack's channels to the primary's nodes by name
        // (`animation_pose::asset_clips`), never by joint index, so a
        // mismatch cannot read out of range: it is reported, and the pack
        // binds. A primary joint the pack does not animate stays at rest. The
        // early return above makes this once per pack and primary.
        match binding {
            AnimationClipPackBinding::Rig if !primary_rig.is_clip_compatible_with(&pack_rig) => {
                warn_on_admission(
                    self.diagnostics_sink.as_ref(),
                    "CSHARP_ANIMATION_CLIP_PACK_RIG",
                    format!(
                        "clip pack `{}` binds to `{}` by rig, but their importer-derived rig signatures differ",
                        pack.path(),
                        primary.path()
                    ),
                );
            }
            AnimationClipPackBinding::JointNames => {
                let optional = primary.optional_joints();
                let missing = primary_rig
                    .joints
                    .iter()
                    .filter(|joint| {
                        !optional.iter().any(|opt| opt == &joint.id)
                            && !pack_rig.joints.iter().any(|named| named.id == joint.id)
                    })
                    .map(|joint| format!("`{}`", joint.id))
                    .collect::<Vec<_>>();
                if !missing.is_empty() {
                    warn_on_admission(
                        self.diagnostics_sink.as_ref(),
                        "CSHARP_ANIMATION_CLIP_PACK_RIG",
                        format!(
                            "clip pack `{}` does not name {} of `{}`'s joints, which stay at rest: {}",
                            pack.path(),
                            missing.len(),
                            primary.path(),
                            missing.join(", ")
                        ),
                    );
                }
            }
            AnimationClipPackBinding::Rig => {}
        }
        // A pack clip whose id the primary already plays (its own or an
        // earlier pack's) replaces it: `animation_pose::asset_clips` keys
        // clips by id, own clips first and then each pack in association
        // order, so the last association's clip of an id plays.
        let shared = pack_mesh
            .clips
            .iter()
            .filter(|clip| mesh_clip_ids(&primary_mesh).any(|id| id == clip.id))
            .map(|clip| format!("`{}`", clip.id))
            .collect::<Vec<_>>();
        if !shared.is_empty() {
            warn_on_admission(
                self.diagnostics_sink.as_ref(),
                "CSHARP_ANIMATION_CLIP_PACK_CLIP_ID",
                format!(
                    "clip pack `{}` carries clips `{}` already plays, and the pack's play in their place: {}",
                    pack.path(),
                    primary.path(),
                    shared.join(", ")
                ),
            );
        }
        let clip_pack = AnimationClipPack {
            asset,
            runtime_format: pack_mesh.runtime_format,
            identity: pack.identity().to_owned(),
            rig: pack_rig,
            clips: pack_mesh.clips.clone(),
            provenance: AnimationClipPackProvenance {
                producer,
                source_identity: pack.identity().to_owned(),
                target_identity: primary.identity().to_owned(),
                license,
            },
            binding,
            translation_fits: Vec::new(),
        };
        let mut assembled = primary_mesh;
        assembled.clip_packs.push(clip_pack);

        let call = &mut self.call;
        // Animated appearances and graphs are what hold an animated mesh.
        if call.state.render_resources.held(request.primary_mesh.value) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_ASSOCIATION_CLOSED",
                "associate clip packs before creating an animated appearance or graph for the primary mesh",
            ));
        }
        *call
            .state
            .render_resources
            .animated_mesh_mut(request.primary_mesh.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_HANDLE",
                    "unknown primary animated mesh resource handle",
                )
            })? = assembled;
        call.state.add_held(
            Holder::AnimationClipPack,
            request.primary_mesh.value,
            request.clip_pack.value,
        );
        Ok(())
    }

    pub(super) fn fit_animation_clip_translation(
        &mut self,
        request: &NativeAnimationClipTranslationFitRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let clip = borrowed_request_utf8(request.clip, "fitted clip")?;
        let joint = borrowed_request_utf8(request.joint, "fitted joint")?;
        let scale = [request.scale.x, request.scale.y, request.scale.z];
        let offset = [request.offset.x, request.offset.y, request.offset.z];
        if !scale.iter().chain(&offset).all(|value| value.is_finite()) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_FIT",
                "a clip translation fit's scale and offset are finite",
            ));
        }
        let pack = self.resource(request.clip_pack.value)?.clone();
        let asset = format!(
            "animation-clip-pack/{}",
            render_model::content_name(pack.identity())
        );
        let call = &mut self.call;
        if call.state.render_resources.held(request.primary_mesh.value) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_ASSOCIATION_CLOSED",
                "fit clips before creating an animated appearance or graph for the primary mesh",
            ));
        }
        let mesh = call
            .state
            .render_resources
            .animated_mesh_mut(request.primary_mesh.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_HANDLE",
                    "unknown primary animated mesh resource handle",
                )
            })?;
        let carried = mesh
            .clip_packs
            .iter_mut()
            .find(|carried| carried.asset == asset)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CLIP_FIT",
                    "fit a clip of a pack associated with the primary mesh",
                )
            })?;
        if !carried.clips.iter().any(|descriptor| descriptor.id == clip) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_FIT",
                format!("the clip pack has no clip `{clip}`"),
            ));
        }
        if !carried.rig.joints.iter().any(|named| named.id == joint) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_FIT",
                format!("the clip pack has no joint `{joint}`"),
            ));
        }
        carried
            .translation_fits
            .retain(|fit| fit.clip != clip || fit.joint != joint);
        carried.translation_fits.push(AnimationClipTranslationFit {
            clip,
            joint,
            scale,
            offset,
        });
        Ok(())
    }

    pub(super) fn create_animated_mesh_appearance(
        &mut self,
        request: NativeAnimatedMeshAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let asset = {
            let state = &mut self.call.state;
            let mesh = animated_mesh_asset(&state.render_resources, request.resource.value)?;
            let catalog = &mut state.projector.resources_mut().animated_meshes;
            if !catalog.contains(&mesh.asset) {
                catalog.push(Arc::new(mesh.clone()));
            }
            mesh.asset.clone()
        };
        // Default slot materials still live; a disposed one leaves its slot
        // drawing as its GLB material does.
        let defaults: Vec<(u16, u64, String)> = {
            let state = &self.call.state;
            state
                .animated_default_materials
                .get(&request.resource.value)
                .into_iter()
                .flatten()
                .filter_map(|&(slot, handle)| {
                    Some((slot, handle, state.materials.get(&handle)?.clone()))
                })
                .collect()
        };
        let appearance = self.allocate_appearance(Appearance::AnimatedMesh {
            splat: Default::default(),
            inspection: Default::default(),
            asset,
            material_overrides: defaults
                .iter()
                .map(|(slot, _, material)| MeshMaterialSlot {
                    slot: *slot,
                    material: material.clone(),
                })
                .collect(),
            material_parameters: BTreeMap::new(),
        })?;
        let state = &mut self.call.state;
        state
            .animated_appearances
            .insert(appearance.value, request.resource.value);
        if !defaults.is_empty() {
            state.bind_appearance_materials(
                appearance.value,
                defaults.iter().map(|(_, handle, _)| *handle).collect(),
            );
        }
        self.set_appearance_resources(appearance.value, [request.resource.value])?;
        Ok(appearance)
    }
}

/// The primary animated mesh an animated appearance draws.
fn animated_mesh_asset(
    resources: &RenderResourceRegistry,
    resource: u64,
) -> Result<&AnimatedMeshAsset, CsharpEngineServicesError> {
    let resource = resources.resource(resource)?;
    if resource.kind() != CsharpRenderResourceKind::AnimatedMesh {
        return Err(CsharpEngineServicesError::new(
            "CSHARP_ANIMATION_RESOURCE_KIND",
            "animated mesh appearance requires an admitted primary animated GLB resource",
        ));
    }
    resource.animated_mesh().ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_ANIMATION_RESOURCE_KIND",
            "animated mesh appearance requires an admitted animated GLB resource",
        )
    })
}

/// Every clip an animated mesh plays: its own, then its clip packs'.
pub(super) fn mesh_clip_ids(mesh: &AnimatedMeshAsset) -> impl Iterator<Item = &str> {
    mesh_clips(mesh).map(|(_, clip)| clip.id.as_str())
}

/// Every clip an animated mesh plays with its clip pack: 0 for its own,
/// then each pack's from 1, in association order (`ReadClips`).
pub(crate) fn mesh_clips(
    mesh: &AnimatedMeshAsset,
) -> impl Iterator<Item = (u32, &AnimationClipDescriptor)> {
    mesh.clips.iter().map(|clip| (0, clip)).chain(
        mesh.clip_packs
            .iter()
            .enumerate()
            .flat_map(|(pack, clips)| clips.clips.iter().map(move |clip| (pack as u32 + 1, clip))),
    )
}

pub(crate) unsafe extern "C" fn open_animated_mesh(
    context: *mut c_void,
    request: *const NativeAnimatedMeshResourceRequest,
    result: *mut NativeRenderResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.open_animated_mesh(&*request),
    )
}
pub(crate) unsafe extern "C" fn open_animation_clip_pack(
    context: *mut c_void,
    request: *const NativeAnimationClipPackResourceRequest,
    result: *mut NativeRenderResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.open_animation_clip_pack(&*request),
    )
}
pub(crate) unsafe extern "C" fn associate_animation_clip_pack(
    context: *mut c_void,
    request: *const NativeAnimationClipPackAssociationRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.associate_animation_clip_pack(&*request),
    )
}
pub(crate) unsafe extern "C" fn associate_animation_clip_pack_by_joint_names(
    context: *mut c_void,
    request: *const NativeAnimationClipPackAssociationRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.associate_clip_pack(&*request, AnimationClipPackBinding::JointNames)
        },
    )
}
pub(crate) unsafe extern "C" fn fit_animation_clip_translation(
    context: *mut c_void,
    request: *const NativeAnimationClipTranslationFitRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.fit_animation_clip_translation(&*request),
    )
}

pub(crate) unsafe extern "C" fn create_animated_mesh_appearance(
    context: *mut c_void,
    request: *const NativeAnimatedMeshAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_animated_mesh_appearance(*request),
    )
}

/// The projector identity and embedded material slots of a live animated
/// mesh appearance; `purpose` names the request in the refusal.
fn animated_appearance_slots(
    call: &RuntimeAppearanceCall,
    appearance: NativeAppearanceHandle,
    purpose: &str,
) -> Result<(String, BTreeSet<u16>), CsharpEngineServicesError> {
    let identity = call
        .state
        .appearances
        .get(&appearance.value)
        .cloned()
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_APPEARANCE_HANDLE",
                "appearance handle is not live",
            )
        })?;
    let resource_handle = call
        .state
        .animated_appearances
        .get(&appearance.value)
        .copied()
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATED_MESH_APPEARANCE",
                format!("{purpose} require a live animated mesh appearance"),
            )
        })?;
    let embedded_slots = call
        .state
        .render_resources
        .get(resource_handle)
        .and_then(CsharpRenderResource::animated_mesh)
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_RESOURCE_KIND",
                "animated appearance no longer has its admitted mesh resource",
            )
        })?
        .embedded_material_slots
        .iter()
        .map(|binding| binding.slot)
        .collect();
    Ok((identity, embedded_slots))
}

pub(crate) unsafe extern "C" fn update_animated_mesh_materials(
    context: *mut c_void,
    request: *const NativeAnimatedMeshMaterialUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.update_animated_mesh_materials(&*request),
    )
}
pub(crate) unsafe extern "C" fn update_animated_mesh_material_factors(
    context: *mut c_void,
    request: *const NativeAnimatedMeshMaterialFactorsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.update_animated_mesh_material_factors(&*request)
        },
    )
}
pub(crate) unsafe extern "C" fn destroy_animated_mesh_appearance(
    context: *mut c_void,
    appearance: NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.destroy_appearance(appearance),
    )
}

fn borrowed_request_utf8(
    value: NativeUtf8Slice,
    field: &'static str,
) -> Result<String, CsharpEngineServicesError> {
    unsafe { borrowed_utf8(value.bytes, value.len, field) }.map(str::to_owned)
}

pub(crate) unsafe extern "C" fn read_animated_mesh_info(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeAnimatedMeshInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let mesh = bridge
                .resource(resource.value)?
                .animated_mesh()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATION_RESOURCE",
                        "resource is not an animated mesh",
                    )
                })?;
            let vector = |v: [f32; 3]| NativeVec3 {
                x: v[0],
                y: v[1],
                z: v[2],
            };
            Ok::<_, CsharpEngineServicesError>(NativeAnimatedMeshInfo {
                bounds_min: vector(mesh.bounds.min),
                bounds_max: vector(mesh.bounds.max),
                clip_count: mesh_clips(mesh).count() as u32,
                material_count: mesh.embedded_material_slots.len() as u32,
                joint_count: mesh.rig.as_ref().map_or(0, |rig| rig.joints.len() as u32),
            })
        },
    )
}

pub(crate) unsafe extern "C" fn read_asset_extras(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeByteResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let resource = bridge.resource(resource.value)?;
            if resource.animated_mesh().is_none() {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_RESOURCE",
                    "resource is not an animated mesh or clip pack",
                ));
            }
            let extras = asset_import::glb_asset_extras(resource.bytes())
                .map_err(|error| {
                    CsharpEngineServicesError::new("CSHARP_ANIMATION_RESOURCE", error.message)
                })?
                .unwrap_or_default();
            let result = NativeByteResult {
                bytes: extras.as_ptr(),
                len: extras.len(),
            };
            bridge.borrowed.hold(extras);
            Ok(result)
        },
    )
}

pub(crate) unsafe extern "C" fn read_animation_clips(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeAnimationClipInfoResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let clips = bridge
                .resource(resource.value)?
                .animated_mesh()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATION_RESOURCE",
                        "resource is not an animated mesh",
                    )
                })?
                .clone();
            let clips = mesh_clips(&clips)
                .map(|(pack, clip)| (pack, clip.clone()))
                .collect::<Vec<_>>();
            let utf8 = |value: &str| NativeUtf8Slice {
                bytes: value.as_ptr(),
                len: value.len(),
            };
            let readout = clips
                .iter()
                .map(|(pack, clip)| NativeAnimationClipInfo {
                    id: utf8(&clip.id),
                    name: utf8(clip.name.as_deref().unwrap_or(&clip.id)),
                    duration_seconds: clip.duration_seconds.unwrap_or_default(),
                    has_duration: clip.duration_seconds.is_some(),
                    clip_pack: *pack,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let result = NativeAnimationClipInfoResult {
                clips: readout.as_ptr(),
                clips_len: readout.len(),
            };
            bridge.borrowed.hold((clips, readout));
            Ok::<_, CsharpEngineServicesError>(result)
        },
    )
}

// Content import is a recoverable editing operation. A rejected source has not
// staged a resource and must not poison the surrounding product callback.
pub(crate) unsafe extern "C" fn open_animated_mesh_from_content(
    context: *mut c_void,
    request: *const NativeAnimationContentRequest,
    result: *mut NativeRenderResourceHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeAppearanceBridge| {
            let content = bridge.content_reference((*request).content)?;
            bridge.admit_animated_mesh(content, (*request).deferred)
        },
    )
}

pub(crate) unsafe extern "C" fn open_animation_clip_pack_from_content(
    context: *mut c_void,
    request: *const NativeAnimationContentRequest,
    result: *mut NativeRenderResourceHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeAppearanceBridge| {
            let content = bridge.content_reference((*request).content)?;
            bridge.admit_animation_clip_pack(content)
        },
    )
}
