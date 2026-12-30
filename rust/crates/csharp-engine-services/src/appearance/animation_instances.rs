use super::*;

const MAX_ANIMATION_REALIZATION_FACTS: usize = 128;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum AnimationRealizationFact {
    MeshInspection {
        object_id: u64,
        generation: u64,
        request: u32,
        bounds_min: [f32; 3],
        bounds_max: [f32; 3],
        has_bounds: bool,
    },
    NaturalCompletion {
        object_id: u64,
        generation: u64,
        clip: String,
    },
}

/// A value an animation instance holds for its object's node, as last sent
/// to the renderer. A new node has the default.
#[derive(Clone)]
pub(super) struct SentValue<T>(Option<(RenderHandle, T)>);

impl<T> Default for SentValue<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Clone + Default + PartialEq> SentValue<T> {
    /// What node `shown` has to be told so that it has `value`, or the
    /// default while the node is not the instance's (`None`): nothing when
    /// it has it already.
    pub(super) fn change(&mut self, shown: RenderHandle, value: Option<Cow<'_, T>>) -> Option<T> {
        let rest = T::default();
        let has = match &self.0 {
            Some((node, sent)) if *node == shown => sent,
            _ => &rest,
        };
        if *has == *value.as_deref().unwrap_or(&rest) {
            return None;
        }
        let value = value.map_or(rest, Cow::into_owned);
        self.0 = Some((shown, value.clone()));
        Some(value)
    }
}

#[derive(Clone)]
pub(super) struct AnimationInstance {
    pub(super) appearance: u64,
    /// The projector's name for the appearance, which an object still shows
    /// after the appearance is released.
    pub(super) appearance_name: String,
    /// The mesh the appearance draws.
    pub(super) resource: u64,
    pub(super) object_id: u64,
    pub(super) asset: String,
    /// What it plays, as a node that plays nothing yet is told it.
    pub(super) direct_playback: Option<AnimatedMeshPlaybackCommand>,
    /// Where `direct_playback` is on the node that plays it.
    playback_timeline: AnimatedMeshPlaybackTimeline,
    pending_playback: bool,
    pub(super) last_playback_target: Option<RenderHandle>,
    pub(super) controller: Option<u64>,
    /// The product's pose controls (`SetPose`).
    pub(super) pose: AnimatedMeshPose,
    /// The product's clip layers (`SetLayers`), laid under the controls.
    pub(super) clip_layers: Vec<ClipLayer>,
    /// The layer a Dynamics ragdoll places its bones with.
    pub(super) ragdoll: Option<PlacedPoseLayer>,
    /// The joints Dynamics severed parts cut off, by part handle.
    pub(super) cuts: BTreeMap<u64, JointCut>,
    /// Its splats' Gaussian group tints (`SetSplatGroupTint`), each a
    /// different group, in the order first set.
    pub(super) splat_groups: Vec<render_model::SplatGroupTint>,
    pub(super) splat_groups_sent: SentValue<Vec<render_model::SplatGroupTint>>,
    /// The colour set its splats draw (`SetSplatColorSet`).
    pub(super) splat_color_set: u32,
    pub(super) splat_color_set_sent: SentValue<u32>,
    /// Its product shader value (`SetInstanceParameter`).
    pub(super) instance_parameter: [f32; 4],
    pub(super) instance_parameter_sent: SentValue<[f32; 4]>,
    /// The product's morph target weights and their shares
    /// (`SetMorphWeights`).
    pub(super) morph_weights: Vec<f32>,
    pub(super) morph_shares: Vec<f32>,
    /// The portrait the Engine plays on it (`Characters.SetPortrait`).
    pub(super) portrait: Option<Box<characters::Portrait>>,
    /// Where a character body's eyes look, relative to its head, before a
    /// portrait's eye dart (`Characters.SetGaze`).
    pub(super) gaze: parahuman_core::EyeLookState,
}

/// The live animation instances, by handle, and those whose node may not have
/// what they hold: a call settles those only, so instances that play on as
/// they were cost it nothing.
#[derive(Default)]
pub(super) struct AnimationInstances {
    live: BTreeMap<u64, AnimationInstance>,
    untold: BTreeSet<u64>,
}

impl std::ops::Deref for AnimationInstances {
    type Target = BTreeMap<u64, AnimationInstance>;

    fn deref(&self) -> &Self::Target {
        &self.live
    }
}

impl AnimationInstances {
    pub(super) fn insert(&mut self, handle: u64, instance: AnimationInstance) {
        self.live.insert(handle, instance);
        self.untold.insert(handle);
    }

    pub(super) fn get_mut(&mut self, handle: &u64) -> Option<&mut AnimationInstance> {
        let instance = self.live.get_mut(handle)?;
        self.untold.insert(*handle);
        Some(instance)
    }

    pub(super) fn remove(&mut self, handle: &u64) -> Option<AnimationInstance> {
        self.live.remove(handle)
    }

    /// Has `tell` tell the node of each instance that may not have what the
    /// instance holds.
    pub(super) fn tell(&mut self, mut tell: impl FnMut(&mut AnimationInstance)) {
        let live = &mut self.live;
        self.untold.retain(|handle| {
            let Some(instance) = live.get_mut(handle) else {
                return false;
            };
            tell(instance);
            // A portrait plays on, and eyes that look somewhere take effect
            // with a character body's joints, whenever they arrive.
            instance.portrait.is_some()
                || instance.gaze.yaw_deg != 0.0
                || instance.gaze.pitch_deg != 0.0
        });
    }
}

impl AnimationInstance {
    /// Takes a playback command given at `now`. A pause or resume says
    /// nothing to a node that plays nothing, so what it leaves playing is
    /// held instead: the clip, how far in it is, and whether it is paused.
    /// One that changes nothing, as a resume of a running clip, leaves what
    /// was held. While its node does not play it (`plays`), it has not begun.
    fn command_playback(&mut self, command: &AnimatedMeshPlaybackCommand, now: f64, plays: bool) {
        if !plays {
            self.begin_playback(now);
        }
        let before = self.playback_timeline.clone();
        // Refused only for a time that is not finite, which the Engine's is.
        let _ = self.playback_timeline.apply_command(command, now);
        let holds = match command {
            AnimatedMeshPlaybackCommand::Pause | AnimatedMeshPlaybackCommand::Resume => {
                if self.playback_timeline == before {
                    self.direct_playback.take()
                } else {
                    self.playback_timeline.snapshot_command(now).ok().flatten()
                }
            }
            _ => None,
        };
        self.direct_playback = Some(holds.unwrap_or_else(|| command.clone()));
    }

    /// Starts what it plays at `now`, on a node that plays nothing yet, and
    /// returns what that node is told.
    fn begin_playback(&mut self, now: f64) -> Option<&AnimatedMeshPlaybackCommand> {
        self.playback_timeline = AnimatedMeshPlaybackTimeline::default();
        let playback = self.direct_playback.as_ref()?;
        let _ = self.playback_timeline.apply_command(playback, now);
        Some(playback)
    }

    /// Starts what it plays on `node`, which shows its appearance, unless
    /// the node plays it already.
    pub(super) fn play_on(
        &mut self,
        node: RenderHandle,
        now: f64,
        poses: &mut ::animation_pose::AnimatedScene,
    ) {
        if self.last_playback_target == Some(node) {
            return;
        }
        let Some(playback) = self.begin_playback(now) else {
            return;
        };
        poses.play(node, playback, now);
        self.pending_playback = false;
        self.last_playback_target = Some(node);
    }
}

impl RuntimeAppearanceBridge {
    pub(crate) fn ingest_animation_realization_feedback(
        &mut self,
        replace_owner: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = AnimationRealizationFact>,
    ) {
        if replace_owner {
            self.animation_realization_facts.clear();
            self.animation_realization_evicted = evicted_fact_count;
        }
        self.animation_realization_evicted =
            self.animation_realization_evicted.max(evicted_fact_count);
        for fact in facts {
            if self.animation_realization_facts.len() == MAX_ANIMATION_REALIZATION_FACTS {
                self.animation_realization_facts.pop_front();
                self.animation_realization_evicted =
                    self.animation_realization_evicted.saturating_add(1);
            }
            let id = self.next_animation_fact_id;
            self.next_animation_fact_id += 1;
            self.animation_realization_facts.push_back((id, fact));
        }
    }

    fn read_animation_realization(
        &mut self,
    ) -> Result<NativeAnimationRealizationResult, CsharpEngineServicesError> {
        let facts = self
            .animation_realization_facts
            .iter()
            .map(|(id, fact)| animation_realization_receipt(*id, fact))
            .collect::<Box<[_]>>();
        let result = NativeAnimationRealizationResult {
            facts: facts.as_ptr(),
            facts_len: facts.len(),
            evicted_fact_count: self.animation_realization_evicted,
        };
        self.borrowed.hold(facts);
        Ok(result)
    }

    fn set_mesh_inspection(
        &mut self,
        request: &NativeAnimatedMeshInspectionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let call = &mut self.call;
        let identity = call
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_APPEARANCE_HANDLE",
                    "appearance handle is not live",
                )
            })?;
        match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::AnimatedMesh { inspection, .. }) => {
                *inspection = render_model::AnimatedMeshInspection {
                    wireframe: request.wireframe,
                    matte: request.matte,
                    bounds_request: request.bounds_request,
                };
                Ok(())
            }
            _ => Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATED_MESH_APPEARANCE",
                "inspection requires an animated mesh appearance",
            )),
        }
    }

    pub(super) fn set_splat_appearance(
        &mut self,
        request: &NativeSplatAppearanceRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let palette =
            unsafe { borrowed_slice(request.palette, request.palette_len, "splat palette") }?
                .iter()
                .map(|color| [color.r, color.g, color.b])
                .collect();
        let appearance = render_model::SplatAppearance {
            multiplier: [
                request.multiplier.x,
                request.multiplier.y,
                request.multiplier.z,
            ],
            pixel_grid: request.pixel_grid,
            pixel_coverage: request.pixel_coverage,
            palette,
            pose_rate: request.pose_rate,
            lighting: match request.lighting {
                NativeSplatLighting::Unlit => render_model::SplatLighting::Unlit,
                NativeSplatLighting::Lit => render_model::SplatLighting::Lit,
            },
            light_floor: request.light_floor,
            shadow_caster: match request.shadow_caster {
                NativeSplatShadowCaster::None => render_model::SplatShadowCaster::None,
                NativeSplatShadowCaster::Splats => render_model::SplatShadowCaster::Splats,
                NativeSplatShadowCaster::Ellipsoids => render_model::SplatShadowCaster::Ellipsoids,
                NativeSplatShadowCaster::Core => render_model::SplatShadowCaster::Core,
            },
            fade_near: request.fade_near,
            fade_far: request.fade_far,
            surface_bias: request.surface_bias,
            material: request.material,
            close_near: request.close_near,
            close_far: request.close_far,
            close_bias: request.close_bias,
            diffuse_wrap: request.diffuse_wrap,
            transparency: request.transparency,
        };
        let mut appearance = appearance;
        let perceived = appearance.validate().map_err(|refusal| {
            CsharpEngineServicesError::new("CSHARP_SPLAT_APPEARANCE", refusal)
        })?;
        // At -1 the wrapped light divides 0 by 0 into the colour history, and
        // below it turns the facing over.
        appearance.diffuse_wrap = appearance.diffuse_wrap.clamp(0.0, 1.0);
        let call = &mut self.call;
        let identity = call
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_APPEARANCE_HANDLE",
                    "appearance handle is not live",
                )
            })?;
        match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::AnimatedMesh { splat, .. }) => *splat = appearance,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_APPEARANCE",
                    "a splat appearance requires an animated mesh appearance",
                ))
            }
        }
        if let Some(perceived) = perceived {
            self.request_warnings.warn("CSHARP_SPLAT_APPEARANCE", || {
                format!("{perceived}; the splats are drawn as given")
            });
        }
        Ok(())
    }

    pub(super) fn set_splat_group_tint(
        &mut self,
        request: &NativeSplatGroupTintRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let mut tint = render_model::SplatGroupTint {
            group: request.group,
            target: [request.target.r, request.target.g, request.target.b],
            weight: request.weight,
        };
        let perceived = tint.validate().map_err(|message| {
            CsharpEngineServicesError::new("CSHARP_SPLAT_GROUP_TINT", message)
        })?;
        // A huge one would mix the colour past any finite value.
        tint.target = tint.target.map(|value| value.clamp(0.0, 1.0));
        tint.weight = tint.weight.clamp(0.0, 1.0);
        let tints = &mut self
            .call
            .state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?
            .splat_groups;
        let mut perceived = perceived.map(str::to_owned);
        match tints.iter().position(|held| held.group == tint.group) {
            Some(at) if tint.weight == 0.0 => {
                tints.remove(at);
            }
            Some(at) => tints[at] = tint,
            None if tint.weight == 0.0 => {}
            None => {
                // The renderer draws the first 8; groups are at most 255.
                if tints.len() >= render_model::SPLAT_GROUP_TINTS_MAX {
                    perceived.get_or_insert_with(|| {
                        format!(
                            "an instance tints at most {} Gaussian groups at once; group {} is held but not drawn until one is cleared",
                            render_model::SPLAT_GROUP_TINTS_MAX,
                            tint.group
                        )
                    });
                }
                tints.push(tint);
            }
        }
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_SPLAT_GROUP_TINT", || perceived);
        }
        Ok(())
    }

    pub(super) fn set_splat_color_set(
        &mut self,
        request: &NativeSplatColorSetRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let state = &mut self.call.state;
        let instance = state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        instance.splat_color_set = request.set;
        if request.set == 0 {
            return Ok(());
        }
        // Held for as long as an object shows the appearance, released or
        // not; without it nothing draws the set.
        let resource = instance.resource;
        let Some(body) = state.render_resources.get(resource) else {
            return Ok(());
        };
        let sets = body.animated_mesh().map_or(0, |mesh| mesh.splat_color_sets);
        if request.set > sets {
            let path = body.path().to_owned();
            self.request_warnings.warn_for_part(
                "CSHARP_SPLAT_COLOR_SET",
                resource,
                request.set,
                || {
                    format!(
                        "`{path}` has {sets} splat colour sets past its base and no set {}: its instances asking for it draw the base colours",
                        request.set
                    )
                },
            );
        }
        Ok(())
    }

    pub(super) fn set_instance_parameter(
        &mut self,
        request: &NativeInstanceParameterRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let value = request.value;
        self.call
            .state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?
            .instance_parameter = [value.x, value.y, value.z, value.w];
        Ok(())
    }

    pub(super) fn create_animation_instance(
        &mut self,
        request: NativeAnimationInstanceRequest,
    ) -> Result<NativeAnimationInstanceHandle, CsharpEngineServicesError> {
        let (resource, asset) = self.animation_instance_mesh(request, None)?;
        let state = &mut self.call.state;
        let handle = state.next_animation_instance;
        state.next_animation_instance = handle + 1;
        count_user(
            &mut state.appearance_animation_instances,
            request.appearance.value,
            true,
        );
        state.animation_objects.insert(request.object_id, handle);
        state.animation_instances.insert(
            handle,
            AnimationInstance {
                appearance: request.appearance.value,
                appearance_name: appearance_identity(request.appearance.value),
                resource,
                object_id: request.object_id,
                asset,
                direct_playback: None,
                playback_timeline: AnimatedMeshPlaybackTimeline::default(),
                pending_playback: false,
                last_playback_target: None,
                controller: None,
                pose: AnimatedMeshPose::default(),
                clip_layers: Vec::new(),
                ragdoll: None,
                cuts: BTreeMap::new(),
                splat_groups: Vec::new(),
                splat_groups_sent: SentValue::default(),
                splat_color_set: 0,
                splat_color_set_sent: SentValue::default(),
                instance_parameter: [0.0; 4],
                instance_parameter_sent: SentValue::default(),
                morph_weights: Vec::new(),
                morph_shares: Vec::new(),
                portrait: None,
                gaze: Default::default(),
            },
        );
        Ok(NativeAnimationInstanceHandle { value: handle })
    }

    /// Resolves the animated asset for an instance request. `replacing` names
    /// the instance being replaced, which may keep its object identity.
    fn animation_instance_mesh(
        &self,
        request: NativeAnimationInstanceRequest,
        replacing: Option<u64>,
    ) -> Result<(u64, String), CsharpEngineServicesError> {
        let state = &self.call.state;
        let resource = state
            .animated_appearances
            .get(&request.appearance.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_APPEARANCE",
                    "animation instances require a live animated-mesh appearance",
                )
            })?;
        if state
            .animation_objects
            .get(&request.object_id)
            .is_some_and(|holder| Some(*holder) != replacing)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE_OBJECT",
                "a product object may have only one retained animation instance",
            ));
        }
        let mesh = state
            .render_resources
            .get(resource)
            .and_then(CsharpRenderResource::animated_mesh)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_RESOURCE",
                    "animated appearance resource is unavailable",
                )
            })?;
        Ok((resource, mesh.asset.clone()))
    }

    pub(super) fn destroy_animation_instance(
        &mut self,
        handle: NativeAnimationInstanceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        self.release_animation_instance(handle)?;
        Ok(())
    }

    /// Removes an instance, returning its object.
    fn release_animation_instance(
        &mut self,
        handle: NativeAnimationInstanceHandle,
    ) -> Result<u64, CsharpEngineServicesError> {
        let call = &mut self.call;
        let now = call.clock.0;
        let state = &mut call.state;
        let instance = state
            .animation_instances
            .get_mut(&handle.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        // Kept: a controller's parameter, trigger and tick calls look its
        // instance up with `expect("controller instance remains live")`, and
        // its flush would fail every later snapshot.
        if instance.controller.is_some() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE_IN_USE",
                "dispose the animation controller before disposing its instance",
            ));
        }
        // Leave a node that outlives the instance without what it held. A
        // node a prior snapshot removed or replaced has lost it already.
        let (object_id, appearance) = (instance.object_id, instance.appearance);
        if let Some(node) = state.projector.object_handle(object_id) {
            let ops = animation_pose::tell_node(instance, node, None, now, &mut state.poses);
            if !ops.is_empty() {
                push_extra_frame(call, render_model::RenderFrameDiff::from_ops(ops));
            }
        }
        call.state.animation_instances.remove(&handle.value);
        call.state.animation_objects.remove(&object_id);
        count_user(
            &mut call.state.appearance_animation_instances,
            appearance,
            false,
        );
        Ok(object_id)
    }

    fn replace_animation_instance(
        &mut self,
        prior: NativeAnimationInstanceHandle,
        request: NativeAnimationInstanceRequest,
    ) -> Result<NativeAnimationInstanceHandle, CsharpEngineServicesError> {
        // Refuse an unusable replacement before the prior instance is released.
        self.animation_instance_mesh(request, Some(prior.value))?;
        self.release_animation_instance(prior)?;
        self.create_animation_instance(request)
    }

    pub(super) fn set_animation_playback(
        &mut self,
        request: &NativeAnimationPlaybackRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let clip = unsafe {
            borrowed_utf8(
                request.clip.bytes,
                request.clip.len,
                "animation playback clip",
            )?
        }
        .to_owned();
        let command = match request.kind {
            NativeAnimationPlaybackKind::Play => AnimatedMeshPlaybackCommand::Play {
                clip,
                r#loop: match request.loop_mode {
                    NativeAnimationLoopMode::Once => AnimationLoopMode::Once,
                    NativeAnimationLoopMode::Repeat => AnimationLoopMode::Repeat,
                    NativeAnimationLoopMode::PingPong => AnimationLoopMode::PingPong,
                },
                speed: request.speed,
                weight: request.weight,
                restart: request.restart,
                fade_seconds: request.has_fade.then_some(request.fade_seconds),
                start_offset_seconds: None,
                start_normalized_time: request.normalized_time,
                start_paused: false,
            },
            NativeAnimationPlaybackKind::Stop => AnimatedMeshPlaybackCommand::Stop {
                fade_seconds: request.has_fade.then_some(request.fade_seconds),
            },
            NativeAnimationPlaybackKind::Sample => AnimatedMeshPlaybackCommand::Sample {
                clip,
                normalized_time: request.normalized_time,
            },
            NativeAnimationPlaybackKind::Pause => AnimatedMeshPlaybackCommand::Pause,
            NativeAnimationPlaybackKind::Resume => AnimatedMeshPlaybackCommand::Resume,
        };
        let perceived = command.validate().map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_PLAYBACK",
                format!("invalid playback command: {error:?}"),
            )
        })?;
        let call = &mut self.call;
        let now = call.clock.0;
        let state = &mut call.state;
        let instance = state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        if instance.controller.is_some() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE_MODE",
                "direct playback cannot be mixed with a controller on one instance",
            ));
        }
        let clip_missing = command_clip(&command).is_some_and(|clip| {
            !instance_mesh(&state.render_resources, instance)
                .is_some_and(|mesh| mesh_clip_ids(mesh).any(|candidate| candidate == clip))
        });
        if clip_missing {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP",
                "playback references a clip absent from the admitted animated GLB",
            ));
        }
        let node = state.projector.object_handle(instance.object_id);
        // A node that has shown another appearance since the last call
        // settled plays this instance's playback still, and is stopped as
        // this one settles if it shows the other then.
        let playing = node.filter(|node| instance.last_playback_target == Some(*node));
        instance.command_playback(&command, now, playing.is_some());
        if let Some(node) = playing {
            state.poses.play(node, &command, now);
        } else {
            instance.pending_playback = true;
            if let Some(node) = instance_target(&state.projector, instance) {
                instance.play_on(node, now, &mut state.poses);
            }
        }
        if let Some(perceived) = perceived {
            self.request_warnings.warn("CSHARP_ANIMATION_PLAYBACK", || {
                format!("the playback command plays as given: {perceived:?}")
            });
        }
        Ok(())
    }

    pub(super) fn read_animation(
        &mut self,
    ) -> Result<NativeAnimationReadout, CsharpEngineServicesError> {
        let call = &self.call;
        Ok(NativeAnimationReadout {
            admitted_meshes: u32::try_from(call.state.render_resources.animated_meshes().count())
                .unwrap_or(u32::MAX),
            admitted_clip_packs: u32::try_from(call.state.render_resources.clip_pack_count())
                .unwrap_or(u32::MAX),
            retained_clip_pack_associations: u32::try_from(
                call.state
                    .render_resources
                    .animated_meshes()
                    .filter(|mesh| mesh.runtime_format == AnimatedMeshRuntimeFormat::Glb)
                    .map(|mesh| mesh.clip_packs.len())
                    .sum::<usize>(),
            )
            .unwrap_or(u32::MAX),
            retained_instances: u32::try_from(call.state.animation_instances.len())
                .unwrap_or(u32::MAX),
            retained_graphs: u32::try_from(call.state.animation_graphs.len()).unwrap_or(u32::MAX),
            retained_controllers: u32::try_from(call.state.animation_controllers.len())
                .unwrap_or(u32::MAX),
            pending_playback_commands: u32::try_from(
                call.state
                    .animation_instances
                    .values()
                    .filter(|instance| instance.pending_playback)
                    .count(),
            )
            .unwrap_or(u32::MAX),
        })
    }
}

/// The animated mesh an instance plays. Its appearance holds it, released
/// or not, for as long as an object shows it.
pub(super) fn instance_mesh<'a>(
    resources: &'a RenderResourceRegistry,
    instance: &AnimationInstance,
) -> Option<&'a AnimatedMeshAsset> {
    resources.get(instance.resource)?.animated_mesh()
}

fn command_clip(command: &AnimatedMeshPlaybackCommand) -> Option<&str> {
    match command {
        AnimatedMeshPlaybackCommand::Play { clip, .. }
        | AnimatedMeshPlaybackCommand::Sample { clip, .. } => Some(clip),
        AnimatedMeshPlaybackCommand::Stop { .. }
        | AnimatedMeshPlaybackCommand::Pause
        | AnimatedMeshPlaybackCommand::Resume => None,
    }
}

pub(crate) unsafe extern "C" fn set_splat_appearance(
    context: *mut c_void,
    request: *const NativeSplatAppearanceRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_splat_appearance(&*request),
    )
}
pub(crate) unsafe extern "C" fn set_splat_group_tint(
    context: *mut c_void,
    request: *const NativeSplatGroupTintRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_splat_group_tint(&*request),
    )
}
pub(crate) unsafe extern "C" fn set_splat_color_set(
    context: *mut c_void,
    request: *const NativeSplatColorSetRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_splat_color_set(&*request),
    )
}
pub(crate) unsafe extern "C" fn set_instance_parameter(
    context: *mut c_void,
    request: *const NativeInstanceParameterRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_instance_parameter(&*request),
    )
}

pub(crate) unsafe extern "C" fn set_mesh_inspection(
    context: *mut c_void,
    request: *const NativeAnimatedMeshInspectionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_mesh_inspection(&*request),
    )
}

pub(crate) unsafe extern "C" fn create_animation_instance(
    context: *mut c_void,
    request: *const NativeAnimationInstanceRequest,
    result: *mut NativeAnimationInstanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_animation_instance(*request),
    )
}
pub(crate) unsafe extern "C" fn destroy_animation_instance(
    context: *mut c_void,
    value: NativeAnimationInstanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.destroy_animation_instance(value),
    )
}
pub(crate) unsafe extern "C" fn replace_animation_instance(
    context: *mut c_void,
    prior: NativeAnimationInstanceHandle,
    request: *const NativeAnimationInstanceRequest,
    result: *mut NativeAnimationInstanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.replace_animation_instance(prior, *request),
    )
}
pub(crate) unsafe extern "C" fn set_animation_playback(
    context: *mut c_void,
    request: *const NativeAnimationPlaybackRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_animation_playback(&*request),
    )
}

pub(crate) unsafe extern "C" fn read_animation(
    context: *mut c_void,
    result: *mut NativeAnimationReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        RuntimeAppearanceBridge::read_animation,
    )
}

pub(crate) unsafe extern "C" fn read_animation_realization(
    context: *mut c_void,
    result: *mut NativeAnimationRealizationResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.read_animation_realization(),
    )
}

/// `value` as inline feedback text, cut at a character boundary to its 96
/// bytes.
pub(super) fn feedback_text(value: &str) -> NativeAnimationFeedbackText {
    let mut out = NativeAnimationFeedbackText::default();
    let text = &value.as_bytes()[..value.floor_char_boundary(out.bytes.len())];
    out.len = text.len() as u32;
    out.bytes[..text.len()].copy_from_slice(text);
    out
}

pub(super) fn animation_realization_receipt(
    fact_id: u64,
    fact: &AnimationRealizationFact,
) -> NativeAnimationRealizationFact {
    match *fact {
        AnimationRealizationFact::MeshInspection {
            object_id,
            generation,
            request,
            bounds_min,
            bounds_max,
            has_bounds,
        } => NativeAnimationRealizationFact {
            kind: NativeAnimationRealizationFactKind::MeshInspection,
            fact_id,
            object_id,
            generation,
            bounds_request: request,
            has_bounds,
            bounds_min: animation_pose::native_vec3(bounds_min),
            bounds_max: animation_pose::native_vec3(bounds_max),
            ..Default::default()
        },
        AnimationRealizationFact::NaturalCompletion {
            object_id,
            generation,
            ref clip,
        } => NativeAnimationRealizationFact {
            kind: NativeAnimationRealizationFactKind::NaturalCompletion,
            fact_id,
            object_id,
            generation,
            clip: feedback_text(clip),
            ..Default::default()
        },
    }
}
