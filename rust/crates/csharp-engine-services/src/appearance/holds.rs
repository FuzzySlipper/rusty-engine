use super::*;

impl RuntimeAppearanceBridge {
    /// Count a scatter growing `appearance` (or one fewer): an appearance
    /// a scatter grows is not disposed under it.
    pub(crate) fn hold_for_scatter(
        &mut self,
        appearance: u64,
        held: bool,
    ) -> Result<(), CsharpEngineServicesError> {
        let call = &mut self.call;
        if held {
            // The mesh is defined with the catalog's pending changes, which
            // publish with this call even when no snapshot does.
            call.reconcile_resources = true;
        }
        let holds = &mut call.state.scatter_appearances;
        if held {
            *holds.entry(appearance).or_default() += 1;
        } else if let Some(count) = holds.get_mut(&appearance) {
            *count -= 1;
            if *count == 0 {
                holds.remove(&appearance);
            }
        }
        Ok(())
    }

    /// Count an Engine-drawn surface (a heightfield, a water field, voxel
    /// bodies) drawing
    /// with `material`, and return its catalog id. A material released under
    /// it warns, and the surface draws the lit fallback.
    pub(crate) fn hold_for_engine_surface(
        &mut self,
        material: u64,
    ) -> Result<String, CsharpEngineServicesError> {
        let call = &mut self.call;
        let id = call
            .state
            .material_id(material)
            .map(str::to_owned)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SURFACE_MATERIAL",
                    "a heightfield's, water field's or voxel body's material must be live",
                )
            })?;
        // The surface's meshes name the material, defined with the catalog's
        // pending changes, which publish with this call even when no snapshot
        // does.
        call.reconcile_resources = true;
        count_user(&mut call.state.engine_surface_materials, material, true);
        Ok(id)
    }

    /// A heightfield or water field no longer draws with `material`. It
    /// looks nothing up, so a surface lets go of a material that was already
    /// released.
    pub(crate) fn release_for_engine_surface(
        &mut self,
        material: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        count_user(
            &mut self.call.state.engine_surface_materials,
            material,
            false,
        );
        Ok(())
    }

    pub(super) fn set_appearance_resources(
        &mut self,
        appearance: u64,
        resources: impl IntoIterator<Item = u64>,
    ) -> Result<(), CsharpEngineServicesError> {
        let resources = resources
            .into_iter()
            .filter(|handle| *handle != 0)
            .collect::<BTreeSet<_>>();
        let call = &mut self.call;
        for resource in &resources {
            if call.state.render_resources.get(*resource).is_none() {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_HANDLE",
                    "appearance selected an unavailable resource",
                ));
            }
        }
        call.state
            .set_held(Holder::Appearance, appearance, resources);
        Ok(())
    }

    pub(crate) fn destroy_appearance(
        &mut self,
        appearance: NativeAppearanceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let call = &mut self.call;
        // Released while the published scene shows it, its objects keep what
        // they showed until a fact names another appearance or removes them.
        let shown = call
            .state
            .appearances
            .get(&appearance.value)
            .map_or(0, |identity| {
                call.state.projector.appearance_users(identity)
            });
        if shown > 0 {
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_APPEARANCE_IN_USE",
                format!(
                    "appearance {} is released while {shown} published object(s) show it; \
                     they keep what they showed until a fact names another appearance",
                    appearance.value
                ),
            );
        }
        // Released while these still name it, they keep their own handles,
        // which no later appearance reuses: an animation instance's pose and
        // playback calls, a sprite playback's frame selection and a
        // scatter's re-set refuse, a sprite playback stops advancing, and a
        // scatter draws nothing. Only the call that releases a live
        // appearance warns.
        let state = &call.state;
        let live = state.appearances.contains_key(&appearance.value);
        let uses = [
            (
                "CSHARP_ANIMATION_APPEARANCE_IN_USE",
                state
                    .appearance_animation_instances
                    .get(&appearance.value)
                    .copied(),
                "animation instance(s)",
            ),
            (
                "CSHARP_SPRITE_PLAYBACK_APPEARANCE_IN_USE",
                state
                    .sprite_playbacks_by_appearance
                    .get(&appearance.value)
                    .map(|playbacks| playbacks.len() as u32)
                    .filter(|count| *count > 0),
                "sprite playback(s)",
            ),
            (
                "CSHARP_SCATTER_APPEARANCE_IN_USE",
                state.scatter_appearances.get(&appearance.value).copied(),
                "scatter(s)",
            ),
        ];
        let named = uses
            .iter()
            .filter_map(|(code, count, users)| {
                count.map(|count| (*code, format!("{count} {users}")))
            })
            .collect::<Vec<_>>();
        if let Some((code, _)) = named.first().filter(|_| live) {
            let users = named
                .iter()
                .map(|(_, users)| users.as_str())
                .collect::<Vec<_>>();
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                code,
                format!(
                    "appearance {} is released while {} still use it",
                    appearance.value,
                    users.join(", ")
                ),
            );
        }
        let Some(identity) = call.state.appearances.remove(&appearance.value) else {
            // Match the other generated retained owners: replacement-first
            // then owner disposal is safe and has no renderer side channel.
            return Ok(());
        };
        // The handle is dead: what its own calls consult goes now.
        call.state.animated_appearances.remove(&appearance.value);
        call.state
            .sprite_playbacks_by_appearance
            .remove(&appearance.value);
        if let Some(atlas) = call
            .state
            .sprite_appearance_atlases
            .remove(&appearance.value)
        {
            if let Some(appearances) = call.state.sprite_atlas_appearances.get_mut(&atlas) {
                appearances.remove(&appearance.value);
            }
        }
        let removed = call.state.projector.remove_appearance(&identity);
        if let Some(Appearance::PartsRig { .. }) = removed.as_deref() {
            call.state.forget_parts_rig_appearance(appearance.value);
        }
        // What it draws stays defined while published objects show it, so
        // they keep exactly what they showed, an animated mesh's joints
        // included, until a fact names another appearance or removes them.
        if shown > 0 {
            call.state
                .shown_released
                .insert(appearance.value, (identity, removed));
        } else {
            release_appearance_holds(&mut call.state, appearance.value, removed);
        }
        reap_retired_character_materials(&mut call.state);
        release_unowned_internal_resources(&mut call.state);
        call.reconcile_resources = true;
        Ok(())
    }
}

pub(crate) unsafe extern "C" fn destroy_appearance(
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

/// A kind of retained Engine object that holds renderer resources.
#[derive(Clone, Copy)]
pub(super) enum Holder {
    Appearance,
    Material,
    SpriteAtlas,
    AnimationGraph,
    AnimationClipPack,
    Billboard,
    Emitter,
    PartsRig,
    CharacterBody,
}

/// The resources each holder of one kind holds.
#[derive(Clone, Default)]
pub(super) struct HeldResources(pub(super) BTreeMap<u64, BTreeSet<u64>>);

impl HeldResources {
    pub(super) fn get(&self, holder: u64) -> Option<&BTreeSet<u64>> {
        self.0.get(&holder)
    }

    fn holds(&self, handle: u64) -> bool {
        self.0.values().any(|resources| resources.contains(&handle))
    }
}

/// One more (`add`) or one fewer user of `key`.
pub(super) fn count_user(users: &mut BTreeMap<u64, u32>, key: u64, add: bool) {
    if add {
        *users.entry(key).or_default() += 1;
    } else if let Some(count) = users.get_mut(&key) {
        *count -= 1;
        if *count == 0 {
            users.remove(&key);
        }
    }
}

impl RuntimeAppearanceState {
    /// `appearance` now binds exactly `materials`.
    pub(super) fn bind_appearance_materials(&mut self, appearance: u64, materials: BTreeSet<u64>) {
        for material in &materials {
            count_user(&mut self.material_appearances, *material, true);
        }
        let previous = if materials.is_empty() {
            self.appearance_materials.remove(&appearance)
        } else {
            self.appearance_materials.insert(appearance, materials)
        };
        for material in previous.into_iter().flatten() {
            count_user(&mut self.material_appearances, material, false);
        }
    }

    fn held_resources(
        &mut self,
        holder: Holder,
    ) -> (&mut HeldResources, &mut RenderResourceRegistry) {
        let held = match holder {
            Holder::Appearance => &mut self.appearance_resources,
            Holder::Material => &mut self.material_resources,
            Holder::SpriteAtlas => &mut self.sprite_atlas_resources,
            Holder::AnimationGraph => &mut self.animation_graph_resources,
            Holder::AnimationClipPack => &mut self.animation_clip_pack_resources,
            Holder::Billboard => &mut self.billboard_resources,
            Holder::Emitter => &mut self.emitter_resources,
            Holder::PartsRig => &mut self.parts_rig_resources,
            Holder::CharacterBody => &mut self.character_body_resources,
        };
        (held, &mut self.render_resources)
    }

    /// `owner` now holds exactly `resources`. Every hold is counted in the
    /// registry, so releasing an owner never scans the others.
    pub(super) fn set_held(&mut self, holder: Holder, owner: u64, resources: BTreeSet<u64>) {
        let (held, registry) = self.held_resources(holder);
        registry.hold(&resources);
        if let Some(previous) = held.0.insert(owner, resources) {
            registry.unhold(&previous);
        }
    }

    pub(super) fn add_held(&mut self, holder: Holder, owner: u64, resource: u64) {
        let (held, registry) = self.held_resources(holder);
        if held.0.entry(owner).or_default().insert(resource) {
            registry.hold(&BTreeSet::from([resource]));
        }
    }

    pub(super) fn release_held(&mut self, holder: Holder, owner: u64) {
        let (held, registry) = self.held_resources(holder);
        if let Some(previous) = held.0.remove(&owner) {
            registry.unhold(&previous);
        }
    }
}

/// The kind of live holder keeping a resource, for a refusal's message.
/// Lets go of what a released appearance held: its resources, materials and
/// mesh, and the catalog entries it synthesized itself. Inline/content
/// static meshes and legacy sprites synthesize renderer catalog entries per
/// appearance; once the owner is gone those entries must not become
/// invisible resource retainers. Other appearances added none, so they
/// leave the catalog alone.
fn release_appearance_holds(
    state: &mut RuntimeAppearanceState,
    appearance: u64,
    removed: Option<Arc<Appearance>>,
) {
    state.release_held(Holder::Appearance, appearance);
    state.bind_appearance_materials(appearance, BTreeSet::new());
    if let Some(resource) = state.mesh_appearances.remove(&appearance) {
        count_user(&mut state.mesh_resource_appearances, resource, false);
    }
    match removed.as_deref() {
        Some(Appearance::StaticMesh { .. }) => {
            // Its synthesized materials are its mesh's slot materials.
            let resources = state.projector.resources_mut();
            let mesh = format!("mesh/native-{appearance}");
            if let Some(held) = resources.static_meshes.get(&mesh).cloned() {
                resources.static_meshes.remove(&mesh);
                let materials = format!("material/native-{appearance}-");
                for slot in &held.material_slots {
                    if slot.material.starts_with(&materials) {
                        resources.materials.remove(&slot.material);
                    }
                }
            }
        }
        Some(Appearance::Sprite { sprite })
            if sprite.asset == format!("sprite/native-{appearance}") =>
        {
            let resources = state.projector.resources_mut();
            resources
                .textures
                .remove(&format!("texture/native-{appearance}"));
            resources.sprite_atlases.remove(&sprite.asset);
        }
        _ => {}
    }
}

/// Lets go of what each appearance released while shown held, once no
/// published object shows it; whether any went. Empty in normal running.
pub(super) fn release_unshown_appearances(state: &mut RuntimeAppearanceState) -> bool {
    if state.shown_released.is_empty() {
        return false;
    }
    let unshown: Vec<u64> = state
        .shown_released
        .iter()
        .filter(|(_, (identity, _))| state.projector.appearance_users(identity) == 0)
        .map(|(appearance, _)| *appearance)
        .collect();
    for appearance in &unshown {
        if let Some((_, removed)) = state.shown_released.remove(appearance) {
            release_appearance_holds(state, *appearance, removed);
        }
    }
    !unshown.is_empty()
}

pub(super) fn resource_live_owner(
    state: &RuntimeAppearanceState,
    handle: u64,
) -> Option<&'static str> {
    if !state.render_resources.held(handle) {
        return None;
    }
    [
        (&state.appearance_resources, "appearance"),
        (&state.material_resources, "material"),
        (&state.sprite_atlas_resources, "sprite atlas"),
        (&state.animation_graph_resources, "animation graph"),
        (
            &state.animation_clip_pack_resources,
            "animation clip-pack association",
        ),
        (&state.billboard_resources, "billboard"),
        (&state.emitter_resources, "particle emitter"),
        (&state.parts_rig_resources, "parts rig"),
        (&state.character_body_resources, "character body"),
    ]
    .into_iter()
    .find_map(|(holders, owner)| holders.holds(handle).then_some(owner))
}

/// The projector's name for the appearance a handle makes.
pub(super) fn appearance_identity(handle: u64) -> String {
    format!("appearance/native-{handle}")
}

/// A release that went ahead while something still used what it released.
pub(crate) fn warn_released_in_use(
    sink: Option<&RuntimeDiagnosticsSink>,
    source: &str,
    code: &str,
    message: String,
) {
    if let Some(sink) = sink {
        // A warning must not fail the call it describes.
        let _ = sink.publish(runtime_diagnostics::RuntimeDiagnosticEvent::new(
            runtime_diagnostics::RuntimeDiagnosticSeverity::Warning,
            runtime_diagnostics::RuntimeDiagnosticDisposition::Accepted,
            source,
            code,
            message,
        ));
    }
}
