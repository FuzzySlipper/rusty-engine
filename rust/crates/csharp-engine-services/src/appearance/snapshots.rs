use super::*;
use render_projection::RuntimeAppearanceFact;

impl RuntimeAppearanceBridge {
    /// Empties the retained object set, as an empty snapshot does, so that
    /// product shutdown may dispose what it showed in any order. Ghost plates
    /// go first, as their sources must outlive them.
    pub(crate) fn retire_snapshot(&mut self) -> Result<(), CsharpEngineServicesError> {
        let ghosts: Vec<u64> = self.call.state.ghost_plates.keys().copied().collect();
        for handle in ghosts {
            self.presentation_destroy_ghost_plate(NativeGhostPlatePresentationHandle {
                value: handle,
            })?;
            self.call.state.retired_ghost_plates.insert(handle);
        }
        self.stage_changes(&[], None, &BTreeMap::new())
    }

    /// Makes the given facts the complete retained object set. A snapshot
    /// cannot name joints, so each object keeps its attachment.
    pub(super) unsafe fn stage_snapshot(
        &mut self,
        facts: *const NativeAppearanceFact,
        fact_count: usize,
    ) -> Result<(), CsharpEngineServicesError> {
        // SAFETY: the callback is synchronous and the pointer/length pair came from C#.
        let facts = unsafe { borrowed_slice(facts, fact_count, "appearance facts") }?;
        let projector = &self.call.state.projector;
        let joints: BTreeMap<u64, String> = facts
            .iter()
            .filter_map(|fact| {
                let joint = projector.object_joint(fact.object_id)?;
                Some((fact.object_id, joint.to_owned()))
            })
            .collect();
        let attachments = joints
            .iter()
            .map(|(object, joint)| (*object, joint.as_str()))
            .collect();
        self.stage_changes(facts, None, &attachments)
    }

    /// Applies changed objects, removals and joint attachments to the
    /// retained scene. With no removal list the facts are the complete object
    /// set. Only the named objects are examined.
    pub(super) fn stage_changes(
        &mut self,
        facts: &[NativeAppearanceFact],
        removals: Option<&[u64]>,
        attachments: &BTreeMap<u64, &str>,
    ) -> Result<(), CsharpEngineServicesError> {
        let call = &mut self.call;
        let state: &mut RuntimeAppearanceState = &mut call.state;
        // A fact naming a released (or never made) appearance goes to the
        // projector under the name that handle had, which it does not hold:
        // a new object is left out, a retained one keeps what it showed, and
        // the call warns once per object (`CSHARP_APPEARANCE_MISSING_REFERENCE`).
        // Handles are never reused, so the name is never a later appearance's.
        // One lookup per fact; the names of misses are made after.
        let mut misses = Vec::new();
        let mut owned = Vec::with_capacity(facts.len());
        for (index, fact) in facts.iter().enumerate() {
            let appearance = match state.appearances.get(&fact.appearance.value) {
                Some(identity) => identity.as_str(),
                None => {
                    misses.push(index);
                    ""
                }
            };
            owned.push(RuntimeAppearanceFact {
                object_id: fact.object_id,
                parent_object_id: fact.has_parent_object.then_some(fact.parent_object_id),
                appearance,
                transform: product_transform(fact.transform, "CSHARP_APPEARANCE_TRANSFORM")?,
                visible: fact.visible,
                layer: native_render_layer(fact.layer)?,
                shadow_casting: match fact.shadow_casting {
                    NativeShadowCasting::Cast => ShadowCasting::Cast,
                    NativeShadowCasting::None => ShadowCasting::None,
                },
                joint: attachments.get(&fact.object_id).copied(),
            });
        }
        let released: Vec<String> = misses
            .iter()
            .map(|index| appearance_identity(facts[*index].appearance.value))
            .collect();
        for (index, name) in misses.iter().zip(&released) {
            owned[*index].appearance = name;
        }
        let mut fact_ids: Vec<u64> = owned.iter().map(|fact| fact.object_id).collect();
        fact_ids.sort_unstable();
        fact_ids.dedup();
        let named = |object: &u64| fact_ids.binary_search(object).is_ok();
        for child in attachments.keys() {
            if !named(child) {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_JOINT_ATTACHMENT",
                    format!("attachment child object {child} is not among the changed objects"),
                ));
            }
        }

        // A ghost plate's source must stay: its presentation is captured and
        // recaptured from the source node.
        for ghost in state.ghost_plates.values() {
            let source = ghost.source_object_id;
            let kept = named(&source)
                || removals.is_some_and(|removals| !removals.contains(&source))
                    && state.projector.object_appearance(source).is_some();
            if !kept {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_GHOST_PLATE_SNAPSHOT_ORDER",
                    "dispose ghost plate presentations before removing their source object",
                ));
            }
        }

        // Parented lights follow their parent in and out of the scene. A light
        // waits exactly while its parent is out of the published scene, so
        // only parents this change publishes or removes change their lights.
        let lights_of = |parent: &u64| {
            state
                .parented_lights
                .get(parent)
                .into_iter()
                .flatten()
                .copied()
        };
        let mut light_puts = Vec::new();
        let mut shown = Vec::new();
        for handle in fact_ids.iter().flat_map(lights_of) {
            if state.pending_lights.contains(&handle) {
                light_puts.push(state.lights[&handle].clone());
                shown.push(handle);
            }
        }
        let removed: BTreeSet<u64> = match removals {
            Some(removals) => removals.iter().copied().collect(),
            None => state.parented_lights.keys().copied().collect(),
        };
        let mut light_removals = Vec::new();
        let mut hidden = Vec::new();
        for handle in removed
            .iter()
            .filter(|parent| !named(parent))
            .flat_map(lights_of)
        {
            if !state.pending_lights.contains(&handle) {
                light_removals.push(state.lights[&handle].light_id);
                hidden.push(handle);
            }
        }
        let projected =
            state
                .projector
                .change_with_lights(&owned, removals, &light_puts, &light_removals);
        let frame = projected.map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_VISUAL_SNAPSHOT", format!("{error:?}"))
        })?;
        // A light whose parent was left out (its fact named a released
        // appearance) waits with it.
        let state = &mut call.state;
        for handle in shown {
            let parent = state.lights[&handle].parent_object_id;
            if parent.is_none_or(|parent| state.projector.object_handle(parent).is_some()) {
                state.pending_lights.remove(&handle);
            }
        }
        state.pending_lights.extend(hidden);
        if release_unshown_appearances(state) {
            reap_retired_character_materials(state);
            release_unowned_internal_resources(state);
            call.reconcile_resources = true;
        }
        push_extra_frame(call, frame);
        self.flush_all_animations()?;
        Ok(())
    }

    /// Publishes the call's resource releases and any appearance changes
    /// still pending in the projector.
    pub(super) fn reconcile_resources_now(&mut self) -> Result<(), CsharpEngineServicesError> {
        let call = &mut self.call;
        let frame = call.state.projector.reconcile().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_RESOURCE_RELEASE", format!("{error:?}"))
        })?;
        push_extra_frame(call, frame);
        self.flush_all_animations()
    }
}

/// A product transform where it enters the render path: every component
/// finite. A non-finite one would reach the renderer's aggregates (a run's
/// culling bounds, the indirect light bricks it marks), not only its own
/// object. Any finite value is admitted; a zero rotation draws as the
/// identity (render-wgpu `convert::rotation`).
pub(crate) fn product_transform(
    value: NativeTransform,
    code: &'static str,
) -> Result<Transform, CsharpEngineServicesError> {
    let transform = Transform {
        translation: [
            value.translation.x,
            value.translation.y,
            value.translation.z,
        ],
        rotation: [
            value.rotation.x,
            value.rotation.y,
            value.rotation.z,
            value.rotation.w,
        ],
        scale: [value.scale.x, value.scale.y, value.scale.z],
    };
    if !transform
        .translation
        .iter()
        .chain(&transform.rotation)
        .chain(&transform.scale)
        .all(|value| value.is_finite())
    {
        return Err(CsharpEngineServicesError::new(
            code,
            "a transform's translation, rotation and scale must be finite",
        ));
    }
    Ok(transform)
}

fn native_render_layer(value: NativeRenderLayer) -> Result<RenderLayer, CsharpEngineServicesError> {
    match value {
        NativeRenderLayer::Scene => Ok(RenderLayer::Scene),
        NativeRenderLayer::Debug => Ok(RenderLayer::Debug),
        NativeRenderLayer::Ui => Ok(RenderLayer::Ui),
        NativeRenderLayer::Viewmodel => Ok(RenderLayer::Viewmodel),
        NativeRenderLayer::Backdrop => Ok(RenderLayer::Backdrop),
    }
}

/// The renderer node an animation instance animates: its object, while the
/// object shows the instance's appearance, released or not.
pub(super) fn instance_target(
    projector: &RuntimeAppearanceProjector,
    instance: &AnimationInstance,
) -> Option<RenderHandle> {
    (projector.object_appearance(instance.object_id) == Some(instance.appearance_name.as_str()))
        .then(|| projector.object_handle(instance.object_id))
        .flatten()
}

/// Whether `op` gives the renderer something it has not drawn: a new
/// object, or a mesh for one. It can draw with pipelines not made yet,
/// which the renderer makes on its workers, so the call that stages it is a
/// preparation batch, as one that defers a resource is.
pub(crate) fn draws_anew(op: &RenderDiff) -> bool {
    matches!(
        op,
        RenderDiff::Create { .. }
            | RenderDiff::CreateStaticMeshInstance { .. }
            | RenderDiff::CreateAnimatedMeshInstance { .. }
            | RenderDiff::CreateScatterPatch { .. }
            | RenderDiff::CreateVoxelVolumeInstance { .. }
            | RenderDiff::ReplaceMeshPayload { .. }
            | RenderDiff::DefineStaticMesh { .. }
    )
}

pub(crate) unsafe extern "C" fn publish_appearance_snapshot(
    context: *mut c_void,
    facts: *const NativeAppearanceFact,
    fact_count: usize,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.stage_snapshot(facts, fact_count),
    )
}

pub(crate) unsafe extern "C" fn publish_appearance_changes(
    context: *mut c_void,
    request: *const NativeAppearanceChangesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = &*request;
            let facts = borrowed_slice(request.upserts, request.upserts_len, "appearance facts")?;
            let removals = borrowed_slice(request.removals, request.removals_len, "removals")?;
            let rows = borrowed_slice(
                request.attachments,
                request.attachments_len,
                "joint attachments",
            )?;
            // A child attached twice takes its last joint; the projection
            // resolves each joint in its parent's rig.
            let mut attachments = BTreeMap::new();
            for row in rows {
                let joint = borrowed_utf8(row.joint.bytes, row.joint.len, "joint name")?;
                attachments.insert(row.child_object_id, joint);
            }
            bridge.stage_changes(facts, Some(removals), &attachments)
        },
    )
}
