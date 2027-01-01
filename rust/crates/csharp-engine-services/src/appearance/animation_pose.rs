//! Product pose controls on animation instances (`SetPose`), the admitted
//! rig's joints (`ReadJoints`), the joints the Engine evaluated
//! (`ReadJointPose`), and joints sampled at simulation time
//! (`SampleJointPose`).
//!
//! A pose is retained on its instance, and its node is told it when the call
//! settles ([`tell_node`]). The scene's poses are evaluated once as each call settles
//! ([`::animation_pose::AnimatedScene`], kept with the appearance state, and
//! the parts rigs' [`super::parts_rigs::PartsRigScene`]),
//! for realizers to draw and for joint reads, ragdolls and severed parts to
//! read. A sample poses the mesh here through the same evaluator, so it
//! answers within the call.

use super::*;

/// What a ragdoll or a severed part spawns from: an instance's rig size and
/// its evaluated joints.
pub(crate) struct RagdollSource {
    pub(crate) joints: usize,
    pub(crate) rest: Vec<PosedJoint>,
    pub(crate) latest: ::animation_pose::PosedJoints,
    pub(crate) previous: Option<::animation_pose::PosedJoints>,
    /// `latest` before its ragdoll layer, when it has one.
    pub(crate) unlayered: Option<Vec<PosedJoint>>,
    /// `previous` before its ragdoll layer, when it has one.
    pub(crate) previous_unlayered: Option<Vec<PosedJoint>>,
}

const NO_PARENT: u32 = u32::MAX;

/// Evaluates the poses a settled call can have changed, at the time it
/// reached, with its instances placed in `world` (the committed world with
/// the call's changes). Returns the changed poses and the `once` clips that
/// ended.
pub(crate) fn evaluate_poses(
    call: &mut RuntimeAppearanceCall,
    world: &render_presentation::PresentationWorld,
) -> ::animation_pose::Settled {
    let state = &mut call.state;
    let (poses, resources) = (&mut state.poses, &state.render_resources);
    let mut settled = poses.settle(
        world.elapsed_seconds(),
        world,
        &|asset| decoded_model(resources, asset),
        POSERS,
    );
    settled
        .poses
        .ops
        .extend(state.parts_rigs.settle(world.elapsed_seconds(), world));
    settled
}

/// How many help the settling thread to pose many instances: more gain little.
const POSERS: usize = 5;

/// The decoded mesh of an animated mesh asset a renderer change defines.
fn decoded_model(
    resources: &RenderResourceRegistry,
    asset: &AnimatedMeshAsset,
) -> Option<Arc<::animation_pose::PoseModel>> {
    let identity =
        ::animation_pose::resource_identity("animated-mesh-resource", asset.identity.as_deref())?;
    let body = resources.by_identity(&identity).or_else(|| {
        resources
            .recently_released()
            .find(|resource| resource.resource() == identity)
    })?;
    body.pose_model(|pack| resources.by_identity(pack).map(|pack| pack.shared_bytes()))
        .ok()
}

/// The admitted rig of the mesh an instance plays.
fn instance_rig<'a>(
    state: &'a RuntimeAppearanceState,
    instance: &AnimationInstance,
) -> Option<&'a AnimationRigSignature> {
    instance_mesh(&state.render_resources, instance)?
        .rig
        .as_ref()
}

/// Each rig joint's parent index.
fn rig_parents(joints: &[AnimationRigJoint]) -> Vec<u32> {
    let index: BTreeMap<&str, u32> = joints
        .iter()
        .enumerate()
        .map(|(position, joint)| (joint.id.as_str(), position as u32))
        .collect();
    joints
        .iter()
        .map(|joint| {
            joint
                .parent
                .as_deref()
                .and_then(|parent| index.get(parent).copied())
                .unwrap_or(NO_PARENT)
        })
        .collect()
}

fn descends(parents: &[u32], joint: u32, ancestor: u32) -> bool {
    let mut cursor = parents[joint as usize];
    while cursor != NO_PARENT {
        if cursor == ancestor {
            return true;
        }
        cursor = parents[cursor as usize];
    }
    false
}

fn pose_error(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_ANIMATION_POSE", message)
}

fn pose_space(space: NativePoseSpace) -> PoseSpace {
    match space {
        NativePoseSpace::Local => PoseSpace::Local,
        NativePoseSpace::Model => PoseSpace::Model,
        NativePoseSpace::World => PoseSpace::World,
    }
}

fn vec3(value: NativeVec3) -> [f32; 3] {
    [value.x, value.y, value.z]
}

pub(super) fn native_vec3([x, y, z]: [f32; 3]) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

fn transform_value(value: NativeTransform) -> Transform {
    Transform {
        translation: vec3(value.translation),
        rotation: [
            value.rotation.x,
            value.rotation.y,
            value.rotation.z,
            value.rotation.w,
        ],
        scale: vec3(value.scale),
    }
}

fn native_transform_of(value: &Transform) -> NativeTransform {
    let [x, y, z] = value.translation;
    let [qx, qy, qz, qw] = value.rotation;
    let [sx, sy, sz] = value.scale;
    NativeTransform {
        translation: NativeVec3 { x, y, z },
        rotation: NativeQuat {
            x: qx,
            y: qy,
            z: qz,
            w: qw,
        },
        scale: NativeVec3 {
            x: sx,
            y: sy,
            z: sz,
        },
    }
}

impl RuntimeAppearanceBridge {
    fn set_animation_pose(
        &mut self,
        request: &NativeAnimationPoseRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let two_bone_ik = unsafe {
            borrowed_slice(
                request.two_bone_ik,
                request.two_bone_ik_len,
                "animation pose IK",
            )?
        };
        let overrides = unsafe {
            borrowed_slice(
                request.overrides,
                request.overrides_len,
                "animation pose overrides",
            )?
        };
        let twists =
            unsafe { borrowed_slice(request.twists, request.twists_len, "animation pose twists")? };
        let mut pose = AnimatedMeshPose {
            clip_layers: Vec::new(),
            two_bone_ik: two_bone_ik
                .iter()
                .map(|ik| TwoBoneIkConstraint {
                    root: ik.root,
                    mid: ik.mid,
                    end: ik.end,
                    space: pose_space(ik.space),
                    target: vec3(ik.target),
                    pole: vec3(ik.pole),
                    weight: ik.weight,
                })
                .collect(),
            overrides: overrides
                .iter()
                .map(|joint| JointOverride {
                    joint: joint.joint,
                    space: pose_space(joint.space),
                    additive: joint.additive,
                    rotation: joint.override_rotation.then_some([
                        joint.rotation.x,
                        joint.rotation.y,
                        joint.rotation.z,
                        joint.rotation.w,
                    ]),
                    translation: joint
                        .override_translation
                        .then_some(vec3(joint.translation)),
                    scale: joint.override_scale.then_some(joint.scale),
                    weight: joint.weight,
                })
                .collect(),
            twists: twists
                .iter()
                .map(|twist| JointTwist {
                    joint: twist.joint,
                    from: twist.from,
                    to: twist.to,
                    share: twist.share,
                    kind: match twist.kind {
                        NativeJointTwistKind::Follow => JointTwistKind::Follow,
                        NativeJointTwistKind::Counter => JointTwistKind::Counter,
                    },
                })
                .collect(),
            layers: Vec::new(),
            cuts: Vec::new(),
            morph_weights: Default::default(),
            morph_shares: Default::default(),
        };
        let perceived = pose
            .validate()
            .map_err(|error| pose_error(format!("invalid pose: {error:?}")))?;
        pose.clamp_weights();
        let mut warning = perceived.map(|error| {
            format!("the pose is evaluated with its weights clamped to 0 to 1: {error:?}")
        });
        let state = &mut self.call.state;
        let instance = state
            .animation_instances
            .get(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        if pose.controls() {
            match instance_rig(state, instance) {
                // Every control names a joint the evaluation skips.
                None => {
                    warning.get_or_insert_with(|| {
                        "pose controls on a mesh without a skinned rig do nothing".to_owned()
                    });
                }
                Some(rig) => {
                    let parents = rig_parents(&rig.joints);
                    let joints = parents.len() as u32;
                    // `descends` walks `parents` from each IK joint.
                    if let Some(joint) = pose
                        .two_bone_ik
                        .iter()
                        .flat_map(|ik| [ik.root, ik.mid, ik.end])
                        .find(|joint| *joint >= joints)
                    {
                        return Err(pose_error(format!(
                            "IK joint {joint} is outside the rig's {joints} joints"
                        )));
                    }
                    // Evaluation skips a joint the rig does not have.
                    if let Some(joint) = pose
                        .overrides
                        .iter()
                        .map(|joint| joint.joint)
                        .chain(
                            pose.twists
                                .iter()
                                .flat_map(|twist| [twist.joint, twist.from, twist.to]),
                        )
                        .find(|joint| *joint >= joints)
                    {
                        warning.get_or_insert_with(|| {
                            format!(
                                "joint {joint} is outside the rig's {joints} joints; its control does nothing"
                            )
                        });
                    }
                    // A chain that does not descend solves to some pose.
                    if let Some(ik) = pose.two_bone_ik.iter().find(|ik| {
                        !descends(&parents, ik.mid, ik.root) || !descends(&parents, ik.end, ik.mid)
                    }) {
                        warning.get_or_insert_with(|| {
                            format!(
                                "IK joint {} does not descend from {} or {} from {}; the chain is solved as given",
                                ik.mid, ik.root, ik.end, ik.mid
                            )
                        });
                    }
                }
            }
        }
        state
            .animation_instances
            .get_mut(&request.instance.value)
            .expect("checked above")
            .pose = pose;
        if let Some(message) = warning {
            self.request_warnings
                .warn("CSHARP_ANIMATION_POSE", || message);
        }
        Ok(())
    }

    fn set_animation_layers(
        &mut self,
        request: &NativeAnimationLayersRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let layers =
            unsafe { borrowed_slice(request.layers, request.layers_len, "animation clip layers")? };
        let weights = unsafe {
            borrowed_slice(
                request.joint_weights,
                request.joint_weights_len,
                "animation layer joint weights",
            )?
        };
        let state = &mut self.call.state;
        let instance = state
            .animation_instances
            .get(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        let mesh = instance_mesh(&state.render_resources, instance)
            .ok_or_else(|| pose_error("clip layers need an animated mesh"))?;
        let clips: Vec<&str> = mesh_clips(mesh).map(|(_, clip)| clip.id.as_str()).collect();
        let joints = mesh.rig.as_ref().map_or(0, |rig| rig.joints.len());
        let mut warning = None;
        let clip_layers = layers
            .iter()
            .map(|layer| {
                let clip = clips.get(layer.clip as usize).ok_or_else(|| {
                    pose_error(format!(
                        "clip {} is outside the mesh's {} clips",
                        layer.clip,
                        clips.len()
                    ))
                })?;
                let start = layer.joint_weights_start as usize;
                let mask = start
                    .checked_add(layer.joint_weights_len as usize)
                    .and_then(|end| weights.get(start..end))
                    .ok_or_else(|| pose_error("a layer's joint weights lie outside the list"))?;
                // Sampling skips a joint the rig does not have.
                if let Some(joint) = mask.iter().find(|joint| joint.joint as usize >= joints) {
                    warning.get_or_insert_with(|| {
                        format!(
                            "joint {} is outside the rig's {joints} joints; its weight does nothing",
                            joint.joint
                        )
                    });
                }
                Ok(ClipLayer {
                    clip: (*clip).to_owned(),
                    time: layer.time,
                    normalized: layer.normalized,
                    weight: layer.weight,
                    blend: if layer.additive {
                        ClipLayerBlend::Additive
                    } else {
                        ClipLayerBlend::Override
                    },
                    reference_time: layer.reference_time,
                    joint_weights: mask
                        .iter()
                        .map(|joint| JointWeight {
                            joint: joint.joint,
                            weight: joint.weight,
                        })
                        .collect(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut checked = AnimatedMeshPose {
            clip_layers,
            ..AnimatedMeshPose::default()
        };
        let perceived = checked
            .validate()
            .map_err(|error| pose_error(format!("invalid clip layers: {error:?}")))?;
        checked.clamp_weights();
        state
            .animation_instances
            .get_mut(&request.instance.value)
            .expect("checked above")
            .clip_layers = checked.clip_layers;
        if let Some(message) = perceived
            .map(|error| {
                format!(
                    "the clip layers are sampled with their weights clamped to 0 to 1: {error:?}"
                )
            })
            .or(warning)
        {
            self.request_warnings
                .warn("CSHARP_ANIMATION_POSE", || message);
        }
        Ok(())
    }

    /// The morph targets an animated mesh's weights name, in weight order.
    pub(crate) fn read_animation_morph_targets(
        &mut self,
        resource: NativeRenderResourceHandle,
    ) -> Result<NativeAnimationMorphTargetsResult, CsharpEngineServicesError> {
        let model = self.pose_model(resource.value)?;
        let readout = model
            .morph_targets()
            .iter()
            .map(|name| NativeAnimationMorphTarget {
                name: NativeUtf8Slice {
                    bytes: name.as_ptr(),
                    len: name.len(),
                },
            })
            .collect::<Box<[_]>>();
        let result = NativeAnimationMorphTargetsResult {
            targets: readout.as_ptr(),
            targets_len: readout.len(),
        };
        self.borrowed.hold((model, readout));
        Ok(result)
    }

    /// Replaces an instance's morph target weights and their shares as given
    /// (glTF weights may be negative or past 1). A NaN or infinite one is
    /// refused: it would stay in the retained pose and its scene snapshot.
    pub(super) fn set_animation_morph_weights(
        &mut self,
        request: &NativeAnimationMorphWeightsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let weights =
            unsafe { borrowed_slice(request.weights, request.weights_len, "morph weights")? };
        let shares = unsafe { borrowed_slice(request.shares, request.shares_len, "morph shares")? };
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
        for (name, values) in [("weight", weights), ("share", shares)] {
            if let Some(index) = values.iter().position(|value| !value.is_finite()) {
                return Err(pose_error(format!(
                    "morph {name} {index} is {}: a {name} must be finite",
                    values[index]
                )));
            }
        }
        instance.morph_weights = weights.to_vec();
        instance.morph_shares = shares.to_vec();
        Ok(())
    }

    pub(crate) fn read_animation_joints(
        &mut self,
        resource: NativeRenderResourceHandle,
    ) -> Result<NativeAnimationJointInfoResult, CsharpEngineServicesError> {
        let joints = self
            .resource(resource.value)?
            .animated_mesh()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_RESOURCE",
                    "resource is not an animated mesh",
                )
            })?
            .rig
            .as_ref()
            .map(|rig| rig.joints.clone())
            .unwrap_or_default();
        let parents = rig_parents(&joints);
        let readout = joints
            .iter()
            .zip(&parents)
            .map(|(joint, parent)| NativeAnimationJointInfo {
                id: NativeUtf8Slice {
                    bytes: joint.id.as_ptr(),
                    len: joint.id.len(),
                },
                parent: *parent,
            })
            .collect::<Box<[_]>>();
        let result = NativeAnimationJointInfoResult {
            joints: readout.as_ptr(),
            joints_len: readout.len(),
        };
        self.borrowed.hold((joints, readout));
        Ok(result)
    }

    fn read_animation_joint_pose(
        &mut self,
        instance: NativeAnimationInstanceHandle,
    ) -> Result<NativeAnimationJointPoseResult, CsharpEngineServicesError> {
        let reading = self.joint_reading(instance.value)?;
        let Some(reading) = reading else {
            return Ok(NativeAnimationJointPoseResult {
                joints: std::ptr::null(),
                joints_len: 0,
                ik_chains: std::ptr::null(),
                ik_chains_len: 0,
                world: native_transform_of(&Transform::IDENTITY),
                seconds: 0.0,
                reported: false,
            });
        };
        let joints = reading
            .latest
            .joints
            .iter()
            .map(|joint| NativeJointPose {
                model: native_transform_of(&joint.model),
                world: native_transform_of(&joint.world),
            })
            .collect::<Box<[_]>>();
        let ik_chains = reading
            .ik_chains
            .iter()
            .map(|chain| NativeIkChainReach {
                target_model: native_vec3(chain.target_model),
                target_world: native_vec3(chain.target_world),
                end_model: native_vec3(chain.end_model),
                end_world: native_vec3(chain.end_world),
                shortfall: chain.shortfall,
                straightened: chain.straightened,
            })
            .collect::<Box<[_]>>();
        let result = NativeAnimationJointPoseResult {
            joints: joints.as_ptr(),
            joints_len: joints.len(),
            ik_chains: ik_chains.as_ptr(),
            ik_chains_len: ik_chains.len(),
            world: native_transform_of(&reading.latest.world),
            seconds: reading.latest.seconds,
            reported: true,
        };
        self.borrowed.hold((joints, ik_chains));
        Ok(result)
    }

    /// The joints the Engine last evaluated for a live instance, during a
    /// call; `None` while its node has no evaluated pose (it is not in the
    /// published scene, or was published this call).
    fn joint_reading(
        &self,
        instance: u64,
    ) -> Result<Option<::animation_pose::JointReading>, CsharpEngineServicesError> {
        let state = &self.call.state;
        let instance = state.animation_instances.get(&instance).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE",
                "animation instance is not live",
            )
        })?;
        Ok(instance_target(&state.projector, instance)
            .and_then(|target| state.poses.joints(target)))
    }

    /// The decoded pose model of an animated mesh resource, kept with the
    /// resource.
    pub(super) fn pose_model(
        &self,
        resource: u64,
    ) -> Result<Arc<::animation_pose::PoseModel>, CsharpEngineServicesError> {
        let resources = &self.call.state.render_resources;
        let body = resources.resource(resource)?;
        if body.animated_mesh().is_none() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_RESOURCE",
                "resource is not an animated mesh",
            ));
        }
        body.pose_model(|identity| {
            resources
                .by_identity(identity)
                .map(|pack| pack.shared_bytes())
        })
        .map_err(|error| pose_error(format!("the mesh could not be posed: {error}")))
    }

    fn sample_animation_joint_pose(
        &mut self,
        request: &NativeAnimationPoseSampleRequest,
    ) -> Result<NativeAnimationPoseSampleResult, CsharpEngineServicesError> {
        let state = &self.call.state;
        let instance = state
            .animation_instances
            .get(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        let resource = instance.resource;
        let mut controls = AnimatedMeshPose::default();
        if request.apply_pose_controls {
            controls = instance.pose.clone();
            controls.layers.extend(instance.ragdoll.iter().cloned());
        }
        if request.use_current_playback {
            // What it plays includes its clip layers.
            controls.clip_layers.clone_from(&instance.clip_layers);
            let call = &self.call;
            let state = &call.state;
            let target = instance_target(
                &state.projector,
                &state.animation_instances[&request.instance.value],
            )
            .ok_or_else(|| {
                pose_error("the instance is not in the published scene, so it plays nothing")
            })?;
            let now = call.clock.1;
            let model = self.pose_model(resource)?;
            let state = &self.call.state;
            let actions = state.poses.actions(target, &model, now);
            let world = transform_value(request.placement);
            let joints = model.sample_actions(&actions, &controls, &world);
            return Ok(self.hold_joints(&joints));
        }
        self.sample_joints(
            resource,
            &NativeAnimationModelPoseSampleRequest {
                resource: NativeRenderResourceHandle { value: resource },
                clip: request.clip,
                time: request.time,
                blend_clip: request.blend_clip,
                blend_time: request.blend_time,
                blend_weight: request.blend_weight,
                normalized: request.normalized,
                placement: request.placement,
            },
            &controls,
        )
    }

    fn sample_animation_model_joint_pose(
        &mut self,
        request: &NativeAnimationModelPoseSampleRequest,
    ) -> Result<NativeAnimationPoseSampleResult, CsharpEngineServicesError> {
        self.sample_joints(
            request.resource.value,
            request,
            &AnimatedMeshPose::default(),
        )
    }

    /// The joints of `resource`'s mesh sampled as `request` says, under
    /// `controls`.
    fn sample_joints(
        &mut self,
        resource: u64,
        request: &NativeAnimationModelPoseSampleRequest,
        controls: &AnimatedMeshPose,
    ) -> Result<NativeAnimationPoseSampleResult, CsharpEngineServicesError> {
        let clip = unsafe { borrowed_utf8(request.clip.bytes, request.clip.len, "sample clip")? };
        let blend_clip = unsafe {
            borrowed_utf8(
                request.blend_clip.bytes,
                request.blend_clip.len,
                "sample blend clip",
            )?
        };
        let model = self.pose_model(resource)?;
        let blend = if blend_clip.is_empty() {
            0.0
        } else {
            request.blend_weight.clamp(0.0, 1.0)
        };
        let sample = |clip, time, weight| ::animation_pose::ClipSample {
            clip,
            time,
            normalized: request.normalized,
            weight,
        };
        let samples: Vec<_> = [
            (!clip.is_empty()).then(|| sample(clip, request.time, 1.0 - blend)),
            (!blend_clip.is_empty()).then(|| sample(blend_clip, request.blend_time, blend)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let world = transform_value(request.placement);
        let joints = model
            .sample(&samples, controls, &world)
            .map_err(pose_error)?;
        Ok(self.hold_joints(&joints))
    }

    /// Sampled joints as a borrowed result.
    fn hold_joints(&mut self, joints: &[PosedJoint]) -> NativeAnimationPoseSampleResult {
        let joints = joints
            .iter()
            .map(|joint| NativeJointPose {
                model: native_transform_of(&joint.model),
                world: native_transform_of(&joint.world),
            })
            .collect::<Box<[_]>>();
        let result = NativeAnimationPoseSampleResult {
            joints: joints.as_ptr(),
            joints_len: joints.len(),
        };
        self.borrowed.hold(joints);
        result
    }

    /// The evaluated joints a ragdoll or a severed part of `instance` spawns
    /// from, during a call; without them, refused with `unposed`.
    pub(crate) fn ragdoll_source(
        &self,
        instance: u64,
        unposed: &'static str,
    ) -> Result<RagdollSource, CsharpEngineServicesError> {
        let joints = {
            let state = &self.call.state;
            state
                .animation_instances
                .get(&instance)
                .and_then(|instance| instance_rig(state, instance))
                .map_or(0, |rig| rig.joints.len())
        };
        let reading = self.joint_reading(instance)?.ok_or_else(|| {
            CsharpEngineServicesError::new(
                unposed,
                "the instance has no evaluated pose: publish it in a call before",
            )
        })?;
        Ok(RagdollSource {
            joints,
            rest: reading.rest,
            latest: reading.latest,
            previous: reading.previous,
            unlayered: reading.unlayered,
            previous_unlayered: reading.previous_unlayered,
        })
    }

    /// The layer a ragdoll places its bones with, over the product's pose
    /// controls; `None` releases them. Nothing for an instance that is gone.
    pub(crate) fn set_ragdoll_layer(
        &mut self,
        instance: u64,
        layer: Option<PlacedPoseLayer>,
    ) -> Result<(), CsharpEngineServicesError> {
        let state = &mut self.call.state;
        if let Some(instance) = state.animation_instances.get_mut(&instance) {
            instance.ragdoll = layer;
        }
        Ok(())
    }

    /// Whether `joint` of `instance` is cut off already: it or a joint
    /// above it is cut.
    pub(crate) fn joint_cut_off(
        &self,
        instance: u64,
        joint: u32,
    ) -> Result<bool, CsharpEngineServicesError> {
        let state = &self.call.state;
        let Some(instance) = state.animation_instances.get(&instance) else {
            return Ok(false);
        };
        let parents =
            instance_rig(state, instance).map_or_else(Vec::new, |rig| rig_parents(&rig.joints));
        Ok(instance.cuts.values().any(|cut| {
            cut.joint == joint
                || ((joint as usize) < parents.len() && descends(&parents, joint, cut.joint))
        }))
    }

    /// The joint a severed part cuts off `instance`; `None` releases it.
    /// Returns whether the instance lives.
    pub(crate) fn set_joint_cut(
        &mut self,
        instance: u64,
        part: u64,
        cut: Option<JointCut>,
    ) -> Result<bool, CsharpEngineServicesError> {
        let state = &mut self.call.state;
        let Some(instance) = state.animation_instances.get_mut(&instance) else {
            return Ok(false);
        };
        match cut {
            Some(cut) => instance.cuts.insert(part, cut),
            None => instance.cuts.remove(&part),
        };
        Ok(true)
    }

    /// Whether an animation instance lives, during a call.
    pub(crate) fn animation_instance_lives(
        &self,
        instance: u64,
    ) -> Result<bool, CsharpEngineServicesError> {
        Ok(self.call.state.animation_instances.contains_key(&instance))
    }
}

/// The pose an instance holds for its node: the product's controls and clip
/// layers, then its ragdoll's layer, its severed parts' cuts, and its
/// portrait and gaze.
fn instance_pose(
    instance: &AnimationInstance,
    bodies: &BTreeMap<u64, characters::CharacterBodyState>,
) -> AnimatedMeshPose {
    let mut pose = instance.pose.clone();
    pose.clip_layers.clone_from(&instance.clip_layers);
    pose.layers.extend(instance.ragdoll.iter().cloned());
    pose.cuts.extend(instance.cuts.values().cloned());
    pose.morph_weights.clone_from(&instance.morph_weights);
    pose.morph_shares.clone_from(&instance.morph_shares);
    let mut look = instance.gaze;
    if let Some(portrait) = &instance.portrait {
        portrait.weigh(&mut pose);
        look.yaw_deg += portrait.look().yaw_deg;
        look.pitch_deg += portrait.look().pitch_deg;
    }
    if look.yaw_deg != 0.0 || look.pitch_deg != 0.0 {
        let eyes = bodies
            .get(&instance.resource)
            .and_then(|kept| kept.eyes.as_ref());
        if let Some(eyes) = eyes {
            pose.overrides.extend(eyes.overrides(look));
        }
    }
    pose
}

/// Tells `node`, the node of `instance`'s object, what the instance holds for
/// it: its playback and `controls` go to `poses`, and what a realizer draws
/// from (its splat group tints and colour set, and its product shader value)
/// is returned as renderer changes, each only when the node does not have it
/// yet. A node that does not show the instance's appearance, or is losing the
/// instance, takes `None` for `controls` and goes without all of it.
pub(super) fn tell_node(
    instance: &mut AnimationInstance,
    node: RenderHandle,
    controls: Option<AnimatedMeshPose>,
    now: f64,
    poses: &mut ::animation_pose::AnimatedScene,
) -> Vec<RenderDiff> {
    let own = controls.is_some();
    // A playback command is told as it is given; this is for a node the
    // appearance left or came back to.
    if own {
        instance.play_on(node, now, poses);
    } else if instance.last_playback_target == Some(node) {
        let stop = AnimatedMeshPlaybackCommand::Stop { fade_seconds: None };
        poses.play(node, &stop, now);
        instance.last_playback_target = None;
    }
    poses.set_controls(node, controls.unwrap_or_default());
    let mut ops = Vec::new();
    let tints = own.then_some(Cow::Borrowed(&instance.splat_groups));
    if let Some(tints) = instance.splat_groups_sent.change(node, tints) {
        ops.push(RenderDiff::SetSplatGroupTints {
            handle: node,
            tints,
        });
    }
    let set = own.then_some(Cow::Borrowed(&instance.splat_color_set));
    if let Some(set) = instance.splat_color_set_sent.change(node, set) {
        ops.push(RenderDiff::SetSplatColorSet { handle: node, set });
    }
    let parameter = own.then_some(Cow::Borrowed(&instance.instance_parameter));
    if let Some(parameter) = instance.instance_parameter_sent.change(node, parameter) {
        ops.push(RenderDiff::SetAnimatedMeshInstanceParameter {
            handle: node,
            parameter,
        });
    }
    ops
}

/// Tells the node of each instance that changed, or whose object did, what the
/// instance holds for it ([`tell_node`]). It is for the instance's own appearance, so a node that
/// shows another goes without, and has it again when the appearance returns.
/// Runs as the call settles, after every other write of the call. Portraits
/// play on by the call's host seconds, so they keep moving while gameplay
/// time is held.
pub(super) fn settle_poses(call: &mut RuntimeAppearanceCall) {
    let mut ops = Vec::new();
    let host_seconds = call.host_seconds;
    let now = call.clock.0;
    let RuntimeAppearanceState {
        animation_instances,
        projector,
        character_bodies,
        poses,
        ..
    } = &mut call.state;
    animation_instances.tell(|instance| {
        if let Some(portrait) = &mut instance.portrait {
            portrait.play(host_seconds);
        }
        let Some(node) = projector.object_handle(instance.object_id) else {
            return;
        };
        let controls =
            instance_target(projector, instance).map(|_| instance_pose(instance, character_bodies));
        ops.extend(tell_node(instance, node, controls, now, poses));
    });
    if !ops.is_empty() {
        push_extra_frame(call, RenderFrameDiff::from_ops(ops));
    }
}

pub(crate) unsafe extern "C" fn set_animation_pose(
    context: *mut c_void,
    request: *const NativeAnimationPoseRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_animation_pose(&*request),
    )
}

pub(crate) unsafe extern "C" fn set_animation_layers(
    context: *mut c_void,
    request: *const NativeAnimationLayersRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_animation_layers(&*request),
    )
}

pub(crate) unsafe extern "C" fn read_animation_joints(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeAnimationJointInfoResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.read_animation_joints(resource),
    )
}

pub(crate) unsafe extern "C" fn read_animation_morph_targets(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeAnimationMorphTargetsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.read_animation_morph_targets(resource),
    )
}

pub(crate) unsafe extern "C" fn set_animation_morph_weights(
    context: *mut c_void,
    request: *const NativeAnimationMorphWeightsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.set_animation_morph_weights(&*request),
    )
}

pub(crate) unsafe extern "C" fn read_animation_joint_pose(
    context: *mut c_void,
    instance: NativeAnimationInstanceHandle,
    result: *mut NativeAnimationJointPoseResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.read_animation_joint_pose(instance),
    )
}

pub(crate) unsafe extern "C" fn sample_animation_joint_pose(
    context: *mut c_void,
    request: *const NativeAnimationPoseSampleRequest,
    result: *mut NativeAnimationPoseSampleResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.sample_animation_joint_pose(&*request),
    )
}

pub(crate) unsafe extern "C" fn sample_animation_model_joint_pose(
    context: *mut c_void,
    request: *const NativeAnimationModelPoseSampleRequest,
    result: *mut NativeAnimationPoseSampleResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.sample_animation_model_joint_pose(&*request),
    )
}

/// The joint attachment fixture's character as object 7, published in the
/// open call, with its rig joint indices by name.
#[cfg(test)]
pub(crate) fn character_for_test(
    bridge: &mut RuntimeAppearanceBridge,
) -> (NativeAnimationInstanceHandle, BTreeMap<String, u32>) {
    let path = b"body.glb";
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            },
            deferred: false,
        })
        .expect("admitted animated GLB");
    let joints = bridge.read_animation_joints(resource).expect("rig joints");
    // SAFETY: the result borrows bridge storage until the next call.
    let joints = unsafe { std::slice::from_raw_parts(joints.joints, joints.joints_len) }
        .iter()
        .enumerate()
        .map(|(index, joint)| {
            let id = unsafe { std::slice::from_raw_parts(joint.id.bytes, joint.id.len) };
            (String::from_utf8(id.to_vec()).unwrap(), index as u32)
        })
        .collect();
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .expect("animated appearance");
    let instance = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance,
            object_id: 7,
        })
        .expect("animation instance");
    let fact = super::tests::appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("snapshot");
    (instance, joints)
}

/// Ends the open call as the service set ends one: its renderer changes
/// reach `world`, Engine time moves on by `advance`, and the scene's poses
/// are evaluated there.
#[cfg(test)]
pub(crate) fn end_call_posed(
    bridge: &mut RuntimeAppearanceBridge,
    world: &mut render_presentation::PresentationWorld,
    advance: f64,
) {
    bridge.settle_call();
    settle_call_posed(bridge, world, advance);
}

/// [`end_call_posed`] for a call the bridge has settled.
#[cfg(test)]
pub(crate) fn settle_call_posed(
    bridge: &mut RuntimeAppearanceBridge,
    world: &mut render_presentation::PresentationWorld,
    advance: f64,
) {
    for output in std::mem::take(&mut bridge.call.outputs) {
        match output {
            RuntimeAppearanceCallOutput::Frame(frame) => {
                world.apply(frame).expect("the world admits the call");
            }
            RuntimeAppearanceCallOutput::Presentation(frame) => {
                world
                    .apply_presentation(&frame)
                    .expect("the world admits the call");
            }
        }
    }
    world.advance_elapsed(advance);
    let settled = evaluate_poses(&mut bridge.call, world);
    world
        .apply(settled.poses)
        .expect("the world retains the poses");
    bridge.warn_missing_references();
}

/// Releases the appearance an instance was made on.
#[cfg(test)]
pub(crate) fn release_appearance_for_test(
    bridge: &mut RuntimeAppearanceBridge,
    instance: NativeAnimationInstanceHandle,
) {
    let state = &bridge.call.state;
    let value = state.animation_instances[&instance.value].appearance;
    bridge
        .destroy_appearance(NativeAppearanceHandle { value })
        .unwrap();
}

/// Publishes the joint attachment fixture's character (object 7) at
/// `height` in the open call.
#[cfg(test)]
pub(crate) fn place_character_for_test(
    bridge: &mut RuntimeAppearanceBridge,
    instance: NativeAnimationInstanceHandle,
    height: f32,
) {
    let appearance = bridge.call.state.animation_instances[&instance.value].appearance;
    let mut fact = super::tests::appearance_fact(NativeAppearanceHandle { value: appearance });
    fact.transform.translation.y = height;
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("snapshot");
}

/// The ragdoll layer the open call holds for `instance`.
#[cfg(test)]
pub(crate) fn ragdoll_layer_for_test(
    bridge: &RuntimeAppearanceBridge,
    instance: NativeAnimationInstanceHandle,
) -> Option<PlacedPoseLayer> {
    bridge.call.state.animation_instances[&instance.value]
        .ragdoll
        .clone()
}

/// The pose controls the node of object 7 has in `call`.
#[cfg(test)]
pub(crate) fn controls_for_test(call: &RuntimeAppearanceCall) -> AnimatedMeshPose {
    let node = call.state.projector.object_handle(7).expect("object 7");
    let controls = call.state.poses.controls(node);
    controls.expect("an animated node").clone()
}

/// The joints the open call cuts off `instance`, by part.
#[cfg(test)]
pub(crate) fn cuts_for_test(
    bridge: &RuntimeAppearanceBridge,
    instance: NativeAnimationInstanceHandle,
) -> Option<Vec<JointCut>> {
    bridge
        .call
        .state
        .animation_instances
        .get(&instance.value)
        .map(|instance| instance.cuts.values().cloned().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;

    const CHARACTER_GLB: &[u8] =
        include_bytes!("../../../../../fixtures/csharp-joint-attachments/content/body.glb");

    fn joint_index(
        bridge: &mut RuntimeAppearanceBridge,
        resource: NativeRenderResourceHandle,
    ) -> BTreeMap<String, u32> {
        let joints = bridge.read_animation_joints(resource).expect("rig joints");
        // SAFETY: the result borrows bridge storage until the next call.
        let joints = unsafe { std::slice::from_raw_parts(joints.joints, joints.joints_len) };
        joints
            .iter()
            .enumerate()
            .map(|(index, joint)| {
                let id = unsafe { std::slice::from_raw_parts(joint.id.bytes, joint.id.len) };
                (String::from_utf8(id.to_vec()).unwrap(), index as u32)
            })
            .collect()
    }

    fn utf8(value: &str) -> NativeUtf8Slice {
        NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        }
    }

    fn placed_at(x: f32) -> NativeTransform {
        NativeTransform {
            translation: NativeVec3 { x, y: 0.0, z: 0.0 },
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
        }
    }

    /// Samples and copies the joints before the next call on the bridge.
    fn sampled(
        bridge: &mut RuntimeAppearanceBridge,
        request: &NativeAnimationPoseSampleRequest,
    ) -> Result<Vec<NativeJointPose>, CsharpEngineServicesError> {
        let result = bridge.sample_animation_joint_pose(request)?;
        Ok(unsafe { std::slice::from_raw_parts(result.joints, result.joints_len) }.to_vec())
    }

    fn hand_x(joints: &[NativeJointPose], hand: u32) -> (f32, f32) {
        let joint = joints[hand as usize];
        (joint.model.translation.x, joint.world.translation.x)
    }

    #[test]
    fn a_sampled_pose_needs_no_renderer_and_follows_the_clip_controls_and_placement() {
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), {
                let mut content = BTreeMap::new();
                content.insert(
                    "body.glb".to_owned(),
                    crate::ContentBytes::from(CHARACTER_GLB),
                );
                content
            });
        bridge.begin_call();
        let (instance, joints) = character_for_test(&mut bridge);
        let hand = joints["RightHand"];
        let resource = NativeRenderResourceHandle {
            value: bridge.call.state.animated_appearances
                [&bridge.call.state.animation_instances[&instance.value].appearance],
        };
        let request = |clip: &'static str, time: f32| NativeAnimationPoseSampleRequest {
            instance,
            clip: utf8(clip),
            time,
            blend_clip: utf8(""),
            blend_time: 0.0,
            blend_weight: 0.0,
            normalized: true,
            placement: placed_at(2.0),
            apply_pose_controls: true,
            use_current_playback: false,
        };
        let early = sampled(&mut bridge, &request("run", 0.1)).unwrap();
        let late = sampled(&mut bridge, &request("run", 0.6)).unwrap();
        assert_eq!(early.len(), joints.len(), "one per rig joint");
        assert_ne!(hand_x(&early, hand), hand_x(&late, hand), "the clip moves");
        let (model, world) = hand_x(&late, hand);
        assert!((world - (model + 2.0)).abs() < 1e-5, "{model} {world}");
        // Sampling twice is the same pose: nothing is retained.
        let again = sampled(&mut bridge, &request("run", 0.6)).unwrap();
        assert_eq!(hand_x(&again, hand), hand_x(&late, hand));
        // A blend with weight 0 is the first clip; weight 1 the second.
        let blended = |weight| NativeAnimationPoseSampleRequest {
            blend_clip: utf8("run"),
            blend_time: 0.1,
            blend_weight: weight,
            ..request("run", 0.6)
        };
        let none = sampled(&mut bridge, &blended(0.0)).unwrap();
        let full = sampled(&mut bridge, &blended(1.0)).unwrap();
        assert_eq!(hand_x(&none, hand), hand_x(&late, hand));
        assert_eq!(hand_x(&full, hand), hand_x(&early, hand));
        // The rest pose, by resource without an instance.
        let rest = bridge
            .sample_animation_model_joint_pose(&NativeAnimationModelPoseSampleRequest {
                resource,
                clip: utf8(""),
                time: 0.0,
                blend_clip: utf8(""),
                blend_time: 0.0,
                blend_weight: 0.0,
                normalized: true,
                placement: placed_at(2.0),
            })
            .unwrap();
        let rest = unsafe { std::slice::from_raw_parts(rest.joints, rest.joints_len) }.to_vec();
        assert_ne!(hand_x(&rest, hand), hand_x(&early, hand));

        // The instance's controls apply on request: a hand placed in the
        // scene lands there.
        let target = NativeVec3 {
            x: 5.0,
            y: 1.0,
            z: 0.5,
        };
        bridge
            .set_animation_pose(&NativeAnimationPoseRequest {
                instance,
                two_bone_ik: std::ptr::null(),
                two_bone_ik_len: 0,
                overrides: &NativeJointOverride {
                    joint: hand,
                    space: NativePoseSpace::World,
                    additive: false,
                    override_rotation: false,
                    rotation: NativeQuat::default(),
                    override_translation: true,
                    translation: target,
                    override_scale: false,
                    scale: 1.0,
                    weight: 1.0,
                },
                overrides_len: 1,
                twists: std::ptr::null(),
                twists_len: 0,
            })
            .unwrap();
        let controlled = sampled(&mut bridge, &request("run", 0.6)).unwrap();
        let placed = controlled[hand as usize].world.translation;
        assert!(
            (placed.x - target.x).abs() < 1e-4 && (placed.y - target.y).abs() < 1e-4,
            "{placed:?}"
        );
        let uncontrolled = sampled(
            &mut bridge,
            &NativeAnimationPoseSampleRequest {
                apply_pose_controls: false,
                ..request("run", 0.6)
            },
        )
        .unwrap();
        assert_eq!(hand_x(&uncontrolled, hand), hand_x(&late, hand));

        // A joint scaled to 0 reads back with its scale.
        bridge
            .set_animation_pose(&NativeAnimationPoseRequest {
                instance,
                two_bone_ik: std::ptr::null(),
                two_bone_ik_len: 0,
                overrides: &NativeJointOverride {
                    joint: hand,
                    space: NativePoseSpace::Local,
                    additive: false,
                    override_rotation: false,
                    rotation: NativeQuat::default(),
                    override_translation: false,
                    translation: NativeVec3::default(),
                    override_scale: true,
                    scale: 0.0,
                    weight: 1.0,
                },
                overrides_len: 1,
                twists: std::ptr::null(),
                twists_len: 0,
            })
            .unwrap();
        let collapsed = sampled(&mut bridge, &request("run", 0.6)).unwrap();
        let hand_pose = collapsed[hand as usize].model;
        assert_eq!(
            [hand_pose.scale.x, hand_pose.scale.y, hand_pose.scale.z],
            [0.0; 3]
        );
        assert!(hand_pose.rotation.w.is_finite());
        assert_eq!(hand_x(&collapsed, hand), hand_x(&late, hand));

        let refused = sampled(&mut bridge, &request("fly", 0.5)).unwrap_err();
        assert!(refused.to_string().contains("fly"), "{refused}");
    }

    /// Sampling current playback reads what the renderer will draw for the
    /// call: commands anchored at the call's start on the presentation
    /// timeline, posed at its end, across calls and through a cross-fade.
    #[test]
    fn current_playback_is_sampled_at_the_time_the_call_is_drawn() {
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), {
                let mut content = BTreeMap::new();
                content.insert(
                    "body.glb".to_owned(),
                    crate::ContentBytes::from(CHARACTER_GLB),
                );
                content
            });
        let play = |bridge: &mut RuntimeAppearanceBridge,
                    instance,
                    clip: &'static str,
                    fade: Option<f32>| {
            bridge
                .set_animation_playback(&NativeAnimationPlaybackRequest {
                    instance,
                    kind: NativeAnimationPlaybackKind::Play,
                    clip: utf8(clip),
                    loop_mode: NativeAnimationLoopMode::Repeat,
                    speed: 1.0,
                    weight: 1.0,
                    restart: true,
                    fade_seconds: fade.unwrap_or(0.0),
                    has_fade: fade.is_some(),
                    normalized_time: 0.0,
                })
                .unwrap();
        };
        let explicit = |instance, clip, time, blend_clip, blend_time, blend_weight| {
            NativeAnimationPoseSampleRequest {
                instance,
                clip: utf8(clip),
                time,
                blend_clip: utf8(blend_clip),
                blend_time,
                blend_weight,
                normalized: false,
                placement: placed_at(0.0),
                apply_pose_controls: false,
                use_current_playback: false,
            }
        };
        let current = |instance| NativeAnimationPoseSampleRequest {
            use_current_playback: true,
            ..explicit(instance, "", 0.0, "", 0.0, 0.0)
        };
        let same = |a: &[NativeJointPose], b: &[NativeJointPose]| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    let (a, b) = (a.model.translation, b.model.translation);
                    (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6 && (a.z - b.z).abs() < 1e-6
                })
        };
        let end_call = |bridge: &mut RuntimeAppearanceBridge| {
            bridge.end_call();
        };

        // The first call runs from 1.0 to 1.25: idle starts at 1.0.
        bridge.set_presentation_clock(1.0, 0.25);
        bridge.begin_call();
        let (instance, _) = character_for_test(&mut bridge);
        play(&mut bridge, instance, "idle", None);
        let now = sampled(&mut bridge, &current(instance)).unwrap();
        let idle = sampled(&mut bridge, &explicit(instance, "idle", 0.25, "", 0.0, 0.0)).unwrap();
        assert!(same(&now, &idle), "idle 0.25 s in at the call's end");
        end_call(&mut bridge);

        // The next call, 1.25 to 1.5, cross-fades to run over a second.
        bridge.set_presentation_clock(1.25, 0.25);
        bridge.begin_call();
        let still = sampled(&mut bridge, &current(instance)).unwrap();
        let idle = sampled(&mut bridge, &explicit(instance, "idle", 0.5, "", 0.0, 0.0)).unwrap();
        assert!(same(&still, &idle), "the playback carries across calls");
        play(&mut bridge, instance, "run", Some(1.0));
        let fading = sampled(&mut bridge, &current(instance)).unwrap();
        let blend = sampled(
            &mut bridge,
            &explicit(instance, "idle", 0.5, "run", 0.25, 0.25),
        )
        .unwrap();
        assert!(same(&fading, &blend), "a quarter through the fade");
        assert!(!same(&fading, &idle));
        end_call(&mut bridge);

        // A call with no admitted time samples where the last one drew.
        bridge.set_presentation_clock(1.5, 0.0);
        bridge.begin_call();
        let held = sampled(&mut bridge, &current(instance)).unwrap();
        assert!(same(&held, &blend));
        end_call(&mut bridge);
    }

    /// `Play` starts its clip at the request's `NormalizedTime`, a fraction
    /// of the clip's length that wraps for a looping clip, on a restart and
    /// into a cross-fade; a same-clip `Play` without a restart continues the
    /// clip, and a malformed start point is refused.
    #[test]
    fn play_starts_its_clip_at_the_normalized_time() {
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), {
                let mut content = BTreeMap::new();
                content.insert(
                    "body.glb".to_owned(),
                    crate::ContentBytes::from(CHARACTER_GLB),
                );
                content
            });
        let play = |instance,
                    clip: &'static str,
                    restart: bool,
                    fade: Option<f32>,
                    normalized_time: f32| NativeAnimationPlaybackRequest {
            instance,
            kind: NativeAnimationPlaybackKind::Play,
            clip: utf8(clip),
            loop_mode: NativeAnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart,
            fade_seconds: fade.unwrap_or(0.0),
            has_fade: fade.is_some(),
            normalized_time,
        };
        let explicit = |instance, clip, time, blend_clip, blend_time, blend_weight| {
            NativeAnimationPoseSampleRequest {
                instance,
                clip: utf8(clip),
                time,
                blend_clip: utf8(blend_clip),
                blend_time,
                blend_weight,
                normalized: false,
                placement: placed_at(0.0),
                apply_pose_controls: false,
                use_current_playback: false,
            }
        };
        let current = |instance| NativeAnimationPoseSampleRequest {
            use_current_playback: true,
            ..explicit(instance, "", 0.0, "", 0.0, 0.0)
        };
        let same = |a: &[NativeJointPose], b: &[NativeJointPose]| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    let (a, b) = (a.model.translation, b.model.translation);
                    (a.x - b.x).abs() < 1e-5 && (a.y - b.y).abs() < 1e-5 && (a.z - b.z).abs() < 1e-5
                })
        };

        // A call of no length poses where its commands start.
        bridge.set_presentation_clock(1.0, 0.0);
        bridge.begin_call();
        let (instance, _) = character_for_test(&mut bridge);
        let (run, idle) = {
            let state = &bridge.call.state;
            let appearance = state.animation_instances[&instance.value].appearance;
            let model = bridge
                .pose_model(state.animated_appearances[&appearance])
                .unwrap();
            let length = |clip| model.clip_duration(model.clip_index(clip).unwrap());
            (length("run"), length("idle"))
        };
        bridge
            .set_animation_playback(&play(instance, "run", true, None, 0.37))
            .unwrap();
        let started = sampled(&mut bridge, &current(instance)).unwrap();
        let at_37 = sampled(
            &mut bridge,
            &NativeAnimationPoseSampleRequest {
                normalized: true,
                ..explicit(instance, "run", 0.37, "", 0.0, 0.0)
            },
        )
        .unwrap();
        assert!(same(&started, &at_37), "run starts 37 % in");
        let at_0 = sampled(&mut bridge, &explicit(instance, "run", 0.0, "", 0.0, 0.0)).unwrap();
        assert!(!same(&started, &at_0));

        // A looping clip wraps a start point past its end.
        bridge
            .set_animation_playback(&play(instance, "run", true, None, 1.37))
            .unwrap();
        let wrapped = sampled(&mut bridge, &current(instance)).unwrap();
        assert!(same(&wrapped, &at_37), "1.37 wraps to 37 %");

        // The same clip played without a restart continues where it is.
        bridge
            .set_animation_playback(&play(instance, "run", false, None, 0.8))
            .unwrap();
        let continued = sampled(&mut bridge, &current(instance)).unwrap();
        assert!(same(&continued, &at_37), "run continues");

        // A non-finite start would be carried on by a later continued play.
        for malformed in [f32::NAN, f32::INFINITY] {
            let refused = bridge
                .set_animation_playback(&play(instance, "run", true, None, malformed))
                .unwrap_err();
            assert!(
                refused.to_string().contains("InvalidNormalizedTime"),
                "{refused}"
            );
        }
        bridge.end_call();

        // The next call, 2.0 to 2.25, cross-fades over a second into idle
        // started 60 % in. Run started at 1.0, 37 % in.
        bridge.set_presentation_clock(2.0, 0.25);
        bridge.begin_call();
        bridge
            .set_animation_playback(&play(instance, "idle", false, Some(1.0), 0.6))
            .unwrap();
        let fading = sampled(&mut bridge, &current(instance)).unwrap();
        let wrap = |time: f32, length: f32| time.rem_euclid(length);
        let blend = sampled(
            &mut bridge,
            &explicit(
                instance,
                "run",
                wrap(0.37 * run + 1.25, run),
                "idle",
                wrap(0.6 * idle + 0.25, idle),
                0.25,
            ),
        )
        .unwrap();
        assert!(same(&fading, &blend), "idle fades in from 60 %");
        let from_start = sampled(
            &mut bridge,
            &explicit(
                instance,
                "run",
                wrap(0.37 * run + 1.25, run),
                "idle",
                0.25,
                0.25,
            ),
        )
        .unwrap();
        assert!(!same(&fading, &from_start));
        bridge.end_call();
    }

    const CLIP_PACK_GLB: &[u8] =
        include_bytes!("../../../../../fixtures/csharp-joint-attachments/content/body.clips.glb");

    /// A mesh's and a clip pack's `asset.extras` read back as their GLBs have
    /// them, and a GLB without any reads empty.
    #[test]
    fn asset_extras_read_back_from_a_mesh_and_a_clip_pack() {
        let extras = serde_json::json!({
            "tool": "fixture",
            "firstPerson": {"weapon": {"joint": "weapon_r", "mount": {"scale": 1.25}}}
        });
        let with_extras = |glb: &[u8]| {
            let length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let mut document: serde_json::Value =
                serde_json::from_slice(&glb[20..20 + length]).unwrap();
            document["asset"]["extras"] = extras.clone();
            let mut json = document.to_string().into_bytes();
            json.resize(json.len().next_multiple_of(4), b' ');
            let mut bytes = glb[..12].to_vec();
            bytes.extend((json.len() as u32).to_le_bytes());
            bytes.extend(&glb[16..20]);
            bytes.extend(json);
            bytes.extend(&glb[20 + length..]);
            let whole = bytes.len() as u32;
            bytes[8..12].copy_from_slice(&whole.to_le_bytes());
            bytes
        };
        let content = [
            ("plain.glb", CHARACTER_GLB.to_vec()),
            ("body.glb", with_extras(CHARACTER_GLB)),
            ("body.clips.glb", with_extras(CLIP_PACK_GLB)),
        ]
        .map(|(path, bytes)| (path.to_owned(), crate::ContentBytes::from(bytes)));
        let mut bridge = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::from(content),
        );
        bridge.begin_call();
        let mesh = |bridge: &mut RuntimeAppearanceBridge, path| {
            bridge
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: utf8(path),
                    deferred: false,
                })
                .unwrap()
        };
        let plain = mesh(&mut bridge, "plain.glb");
        let body = mesh(&mut bridge, "body.glb");
        let pack = bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: utf8("body.clips.glb"),
            })
            .unwrap();
        let mut read = |resource| {
            let mut result = NativeByteResult {
                bytes: std::ptr::null(),
                len: 0,
            };
            let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
            assert_eq!(
                unsafe { super::read_asset_extras(context, resource, &mut result, &mut error) },
                ABI_OK
            );
            unsafe { std::slice::from_raw_parts(result.bytes, result.len) }.to_vec()
        };
        assert!(read(plain).is_empty());
        for resource in [body, pack] {
            let json: serde_json::Value = serde_json::from_slice(&read(resource)).unwrap();
            assert_eq!(json, extras);
        }
    }

    /// A skeleton-only clip pack's clips join the mesh's own in `ReadClips`
    /// and play as clip layers over the playback: an override on the arm at
    /// half weight and an additive nod, sampled as the instance plays.
    #[test]
    fn clip_layers_from_a_skeleton_only_pack_lay_over_the_playback() {
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), {
                let mut content = BTreeMap::new();
                content.insert(
                    "body.glb".to_owned(),
                    crate::ContentBytes::from(CHARACTER_GLB),
                );
                content.insert(
                    "body.clips.glb".to_owned(),
                    crate::ContentBytes::from(CLIP_PACK_GLB),
                );
                content
            });
        bridge.set_presentation_clock(0.0, 0.25);
        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: utf8("body.glb"),
                deferred: false,
            })
            .unwrap();
        let pack = bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: utf8("body.clips.glb"),
            })
            .expect("a pack without a mesh is admitted");
        bridge
            .associate_animation_clip_pack(&NativeAnimationClipPackAssociationRequest {
                primary_mesh: resource,
                clip_pack: pack,
                producer: utf8("fixture"),
                license: utf8("CC0"),
            })
            .expect("the pack shares the body's rig");
        let mut clips = NativeAnimationClipInfoResult {
            clips: std::ptr::null(),
            clips_len: 0,
        };
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        assert_eq!(
            unsafe { super::read_animation_clips(context, resource, &mut clips, &mut error) },
            ABI_OK
        );
        let clips: Vec<(String, u32)> =
            unsafe { std::slice::from_raw_parts(clips.clips, clips.clips_len) }
                .iter()
                .map(|clip| {
                    let id = unsafe { std::slice::from_raw_parts(clip.id.bytes, clip.id.len) };
                    (String::from_utf8(id.to_vec()).unwrap(), clip.clip_pack)
                })
                .collect();
        let expected: Vec<(String, u32)> = [
            ("idle", 0),
            ("run", 0),
            ("jump", 0),
            ("wave", 1),
            ("nod", 1),
            ("leap", 1),
        ]
        .map(|(id, pack)| (id.to_owned(), pack))
        .to_vec();
        assert_eq!(clips, expected, "own clips, then the pack's");
        let joints = joint_index(&mut bridge, resource);
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .unwrap();
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 7,
            })
            .unwrap();
        let fact = super::super::tests::appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        bridge
            .set_animation_playback(&NativeAnimationPlaybackRequest {
                instance,
                kind: NativeAnimationPlaybackKind::Play,
                clip: utf8("run"),
                loop_mode: NativeAnimationLoopMode::Repeat,
                speed: 1.0,
                weight: 1.0,
                restart: true,
                fade_seconds: 0.0,
                has_fade: false,
                normalized_time: 0.0,
            })
            .unwrap();
        let current = NativeAnimationPoseSampleRequest {
            instance,
            clip: utf8(""),
            time: 0.0,
            blend_clip: utf8(""),
            blend_time: 0.0,
            blend_weight: 0.0,
            normalized: false,
            placement: placed_at(0.0),
            apply_pose_controls: false,
            use_current_playback: true,
        };
        let rotation = |joints: &[NativeJointPose], joint: u32| {
            let q = joints[joint as usize].model.rotation;
            [q.x, q.y, q.z, q.w]
        };
        let base = sampled(&mut bridge, &current).unwrap();
        let (arm, head, leg) = (joints["RightArm"], joints["Head"], joints["LeftUpLeg"]);
        let layers = [
            NativeAnimationClipLayer {
                clip: 3,
                time: 0.25,
                normalized: true,
                weight: 0.5,
                additive: false,
                reference_time: 0.0,
                joint_weights_start: 0,
                joint_weights_len: 2,
            },
            NativeAnimationClipLayer {
                clip: 4,
                time: 0.5,
                normalized: true,
                weight: 1.0,
                additive: true,
                reference_time: 0.0,
                joint_weights_start: 0,
                joint_weights_len: 0,
            },
        ];
        let arms = [
            NativeAnimationJointWeight {
                joint: arm,
                weight: 1.0,
            },
            NativeAnimationJointWeight {
                joint: joints["RightForeArm"],
                weight: 1.0,
            },
        ];
        let set = |bridge: &mut RuntimeAppearanceBridge, layers: &[NativeAnimationClipLayer]| {
            bridge.set_animation_layers(&NativeAnimationLayersRequest {
                instance,
                layers: layers.as_ptr(),
                layers_len: layers.len(),
                joint_weights: arms.as_ptr(),
                joint_weights_len: arms.len(),
            })
        };
        set(&mut bridge, &layers).unwrap();
        let layered = sampled(&mut bridge, &current).unwrap();
        assert_ne!(
            rotation(&layered, arm),
            rotation(&base, arm),
            "the arm waves"
        );
        assert_ne!(
            rotation(&layered, head),
            rotation(&base, head),
            "the head nods"
        );
        assert_eq!(
            rotation(&layered, leg),
            rotation(&base, leg),
            "the run's legs"
        );
        // The node has the layers with the instance's other controls as the
        // call settles.
        bridge.settle_call();
        assert_eq!(controls_for_test(&bridge.call).clip_layers.len(), 2);
        bridge.warn_missing_references();

        bridge.set_presentation_clock(0.25, 0.25);
        bridge.begin_call();
        let refused = set(
            &mut bridge,
            &[NativeAnimationClipLayer {
                clip: 6,
                ..layers[0]
            }],
        )
        .unwrap_err();
        assert!(
            refused.to_string().contains("outside the mesh's 6 clips"),
            "{refused}"
        );
        set(&mut bridge, &[]).unwrap();
        let cleared = sampled(&mut bridge, &current).unwrap();
        let run_now = sampled(
            &mut bridge,
            &NativeAnimationPoseSampleRequest {
                clip: utf8("run"),
                time: 0.5,
                use_current_playback: false,
                ..current
            },
        )
        .unwrap();
        assert_eq!(rotation(&cleared, arm), rotation(&run_now, arm), "cleared");
    }

    /// Every open of one model is one resource. A second opener associates
    /// the pack the first did, after the first's appearance closed association,
    /// and either can go while the other plays the pack's clip.
    #[test]
    fn a_second_opener_of_a_model_shares_its_clip_pack() {
        let open = |bridge: &mut RuntimeAppearanceBridge, object_id| {
            let resource = bridge
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: utf8("body.glb"),
                    deferred: false,
                })
                .unwrap();
            let pack = bridge
                .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                    path: utf8("body.clips.glb"),
                })
                .unwrap();
            bridge
                .associate_animation_clip_pack(&NativeAnimationClipPackAssociationRequest {
                    primary_mesh: resource,
                    clip_pack: pack,
                    producer: utf8("fixture"),
                    license: utf8("CC0"),
                })
                .expect("the opener's pack is on the model");
            let appearance = bridge
                .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
                .unwrap();
            let instance = bridge
                .create_animation_instance(NativeAnimationInstanceRequest {
                    appearance,
                    object_id,
                })
                .unwrap();
            (resource, pack, appearance, instance)
        };
        let wave = |bridge: &mut RuntimeAppearanceBridge, instance| {
            bridge.set_animation_playback(&NativeAnimationPlaybackRequest {
                instance,
                kind: NativeAnimationPlaybackKind::Play,
                clip: utf8("wave"),
                loop_mode: NativeAnimationLoopMode::Repeat,
                speed: 1.0,
                weight: 1.0,
                restart: true,
                fade_seconds: 0.0,
                has_fade: false,
                normalized_time: 0.0,
            })
        };
        for first_goes in [true, false] {
            let mut bridge =
                RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), {
                    let mut content = BTreeMap::new();
                    content.insert(
                        "body.glb".to_owned(),
                        crate::ContentBytes::from(CHARACTER_GLB),
                    );
                    content.insert(
                        "body.clips.glb".to_owned(),
                        crate::ContentBytes::from(CLIP_PACK_GLB),
                    );
                    content
                });
            bridge.begin_call();
            let first = open(&mut bridge, 7);
            let second = open(&mut bridge, 8);
            assert_eq!(first.0.value, second.0.value, "one model, one resource");
            wave(&mut bridge, first.3).expect("the first plays the pack's clip");
            wave(&mut bridge, second.3).expect("the second plays the pack's clip");

            let (gone, stays) = if first_goes {
                (first, second)
            } else {
                (second, first)
            };
            bridge.destroy_animation_instance(gone.3).unwrap();
            bridge.destroy_appearance(gone.2).unwrap();
            bridge.destroy_resource(gone.0).unwrap();
            bridge.destroy_resource(gone.1).unwrap();
            wave(&mut bridge, stays.3).expect("the other plays on");

            // With the last one gone, the next opener starts a fresh model.
            bridge.destroy_animation_instance(stays.3).unwrap();
            bridge.destroy_appearance(stays.2).unwrap();
            bridge.destroy_resource(stays.0).unwrap();
            bridge.destroy_resource(stays.1).unwrap();
            let again = open(&mut bridge, 9);
            wave(&mut bridge, again.3).expect("a fresh model carries the pack again");
        }
    }

    /// A decoded pose model lives with its resource: released with it, and
    /// decoded afresh when the model is opened again.
    #[test]
    fn a_sampled_model_is_released_with_its_resource() {
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), {
                let mut content = BTreeMap::new();
                content.insert(
                    "body.glb".to_owned(),
                    crate::ContentBytes::from(CHARACTER_GLB),
                );
                content
            });
        let path = b"body.glb";
        let open = |bridge: &mut RuntimeAppearanceBridge| {
            bridge
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: NativeUtf8Slice {
                        bytes: path.as_ptr(),
                        len: path.len(),
                    },
                    deferred: false,
                })
                .expect("admitted animated GLB")
        };
        let sample = |bridge: &mut RuntimeAppearanceBridge, resource| {
            let result = bridge
                .sample_animation_model_joint_pose(&NativeAnimationModelPoseSampleRequest {
                    resource,
                    clip: utf8("run"),
                    time: 0.5,
                    blend_clip: utf8(""),
                    blend_time: 0.0,
                    blend_weight: 0.0,
                    normalized: true,
                    placement: placed_at(0.0),
                })
                .expect("a sample");
            assert!(result.joints_len > 0);
        };
        let end_call = |bridge: &mut RuntimeAppearanceBridge| {
            bridge.end_call();
        };
        bridge.begin_call();
        let first = open(&mut bridge);
        sample(&mut bridge, first);
        let decoded = Arc::downgrade(&bridge.pose_model(first.value).unwrap());
        sample(&mut bridge, first);
        assert!(
            Arc::ptr_eq(
                &decoded.upgrade().unwrap(),
                &bridge.pose_model(first.value).unwrap()
            ),
            "a live resource keeps its decoded model"
        );
        end_call(&mut bridge);

        bridge.begin_call();
        bridge.destroy_resource(first).unwrap();
        end_call(&mut bridge);
        // Released bodies stay servable for the call after their release.
        for _ in 0..2 {
            bridge.begin_call();
            end_call(&mut bridge);
        }
        assert!(
            decoded.upgrade().is_none(),
            "the decoded model went with its resource"
        );

        bridge.begin_call();
        let again = open(&mut bridge);
        sample(&mut bridge, again);
        end_call(&mut bridge);
    }

    #[test]
    fn a_pose_is_checked_against_the_rig_sent_once_when_it_changes_and_its_joints_read_back() {
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "body.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            content_resources,
        );
        let mut world = render_presentation::PresentationWorld::default();
        let path = b"body.glb";
        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                deferred: false,
            })
            .expect("admitted animated GLB");
        let joints = joint_index(&mut bridge, resource);
        let (arm, forearm, hand) = (
            joints["RightArm"],
            joints["RightForeArm"],
            joints["RightHand"],
        );
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("animated appearance");
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 7,
            })
            .expect("animation instance");
        let fact = super::super::tests::appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("snapshot");

        let ik = |root: u32, mid: u32, end: u32| NativeTwoBoneIk {
            root,
            mid,
            end,
            space: NativePoseSpace::World,
            target: NativeVec3 {
                x: 0.3,
                y: 1.4,
                z: 0.4,
            },
            pole: NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: -2.0,
            },
            weight: 1.0,
        };
        let request = |chain: &[NativeTwoBoneIk]| NativeAnimationPoseRequest {
            instance,
            two_bone_ik: chain.as_ptr(),
            two_bone_ik_len: chain.len(),
            overrides: std::ptr::null(),
            overrides_len: 0,
            twists: std::ptr::null(),
            twists_len: 0,
        };
        let outside = [ik(arm, forearm, 9_999)];
        assert!(bridge.set_animation_pose(&request(&outside)).is_err());
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        let backwards = [ik(hand, forearm, arm)];
        bridge
            .set_animation_pose(&request(&backwards))
            .expect("a chain that does not descend is solved as given");
        let warned: Vec<String> = sink
            .snapshot()
            .events
            .iter()
            .map(|event| format!("{}: {}", event.code(), event.message()))
            .collect();
        assert!(
            warned.len() == 1
                && warned[0].starts_with("CSHARP_ANIMATION_POSE")
                && warned[0].contains("does not descend"),
            "{warned:?}"
        );

        let chain = [ik(arm, forearm, hand)];
        bridge
            .set_animation_pose(&request(&chain))
            .expect("a valid pose");
        bridge
            .set_animation_pose(&request(&chain))
            .expect("written again");
        assert_eq!(
            controls_for_test(&bridge.call),
            AnimatedMeshPose::default(),
            "told when the call settles"
        );
        let unposed = bridge.read_animation_joint_pose(instance).unwrap();
        assert!(!unposed.reported, "no settle has posed it yet");
        bridge.settle_call();
        assert_eq!(controls_for_test(&bridge.call).two_bone_ik.len(), 1);
        settle_call_posed(&mut bridge, &mut world, 0.0);

        // Rewritten unchanged each update, it poses nothing again.
        bridge.begin_call();
        bridge.set_animation_pose(&request(&chain)).unwrap();
        bridge.settle_call();
        assert_eq!(evaluate_poses(&mut bridge.call, &world).poses.ops, []);
        settle_call_posed(&mut bridge, &mut world, 0.0);

        // The pose the first settle evaluated reads back in later calls, with
        // the IK chain's target and how far the drawn hand is from it.
        bridge.begin_call();
        let pose = bridge.read_animation_joint_pose(instance).unwrap();
        assert!(pose.reported);
        assert_eq!((pose.joints_len, pose.seconds), (joints.len(), 0.0));
        let read = unsafe { *pose.joints.add(hand as usize) };
        assert!(
            (read.world.translation.x - read.model.translation.x).abs() < 1e-5,
            "placed at the origin"
        );
        assert_eq!(pose.ik_chains_len, 1);
        let chain = unsafe { *pose.ik_chains };
        assert_eq!(
            (
                chain.target_world.x,
                chain.target_world.y,
                chain.target_world.z
            ),
            (0.3, 1.4, 0.4)
        );
        let reached = (chain.end_world.x - read.world.translation.x).abs() < 1e-5
            && (chain.end_world.y - read.world.translation.y).abs() < 1e-5;
        assert!(reached, "the chain ends at the drawn hand");

        // Destroying the instance clears the controls it left on the target;
        // its pose goes with it.
        bridge.destroy_animation_instance(instance).unwrap();
        assert_eq!(controls_for_test(&bridge.call), AnimatedMeshPose::default());
        assert!(bridge.read_animation_joint_pose(instance).is_err());
        end_call_posed(&mut bridge, &mut world, 0.25);
    }

    /// A group tint is held on its instance, sent as the call settles only
    /// when it changed, held with a warning past the cap, and cleared from a
    /// target the instance leaves.
    #[test]
    fn splat_group_tints_are_held_sent_when_they_change_capped_and_cleared() {
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "body.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            content_resources,
        );
        let mut world = render_presentation::PresentationWorld::default();
        bridge.begin_call();
        let (instance, _) = character_for_test(&mut bridge);
        let tint = |group: u8, weight: f32| NativeSplatGroupTintRequest {
            instance,
            group,
            target: NativeColor {
                r: 0.2,
                g: 0.1,
                b: 0.05,
                a: 1.0,
            },
            weight,
        };
        let sent = |call: &RuntimeAppearanceCall| -> Vec<Vec<render_model::SplatGroupTint>> {
            call.render_ops()
                .into_iter()
                .filter_map(|op| match op {
                    RenderDiff::SetSplatGroupTints { tints, .. } => Some(tints),
                    _ => None,
                })
                .collect()
        };
        let error = bridge.set_splat_group_tint(&tint(1, f32::NAN)).unwrap_err();
        assert_eq!(error.code(), "CSHARP_SPLAT_GROUP_TINT");
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        // A weight past 1 is clamped to 1; the loop below replaces it.
        bridge.set_splat_group_tint(&tint(1, 1.5)).unwrap();
        for group in 1..=8 {
            bridge.set_splat_group_tint(&tint(group, 0.5)).unwrap();
        }
        // A ninth is held, and drawn once one before it clears.
        bridge.set_splat_group_tint(&tint(9, 0.5)).unwrap();
        let codes: Vec<String> = sink
            .snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect();
        assert_eq!(codes, ["CSHARP_SPLAT_GROUP_TINT"], "one warning");
        // A held group changes and clears; a cleared one frees its place.
        bridge.set_splat_group_tint(&tint(8, 1.0)).unwrap();
        bridge.set_splat_group_tint(&tint(1, 0.0)).unwrap();
        bridge.set_splat_group_tint(&tint(9, 0.25)).unwrap();
        bridge.settle_call();
        let tints = sent(&bridge.call);
        assert_eq!(tints.len(), 1);
        let groups: Vec<(u8, f32)> = tints[0].iter().map(|t| (t.group, t.weight)).collect();
        assert_eq!(
            groups,
            [
                (2, 0.5),
                (3, 0.5),
                (4, 0.5),
                (5, 0.5),
                (6, 0.5),
                (7, 0.5),
                (8, 1.0),
                (9, 0.25)
            ]
        );
        settle_call_posed(&mut bridge, &mut world, 0.0);

        // Set again unchanged, it is not sent again.
        bridge.begin_call();
        bridge.set_splat_group_tint(&tint(9, 0.25)).unwrap();
        bridge.settle_call();
        assert!(sent(&bridge.call).is_empty());
        settle_call_posed(&mut bridge, &mut world, 0.0);

        // Destroying the instance clears the tints it left on the target.
        bridge.begin_call();
        bridge.destroy_animation_instance(instance).unwrap();
        bridge.settle_call();
        assert_eq!(sent(&bridge.call), [Vec::new()]);
        settle_call_posed(&mut bridge, &mut world, 0.0);
    }

    /// An instance's splat colour set is held on it, sent as the call
    /// settles only when it changed, and put back to the base on a target
    /// the instance leaves. One the asset does not have is sent, which the
    /// renderer draws as the base, with one warning a set.
    #[test]
    fn a_splat_color_set_is_sent_when_it_changes_and_a_missing_one_warns_once() {
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "body.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            content_resources,
        );
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        let mut world = render_presentation::PresentationWorld::default();
        bridge.begin_call();
        let (instance, _) = character_for_test(&mut bridge);
        let state = &mut bridge.call.state;
        let resource = *state.animated_appearances.values().next().unwrap();
        state
            .render_resources
            .animated_mesh_mut(resource)
            .unwrap()
            .splat_color_sets = 2;
        let choose = |bridge: &mut RuntimeAppearanceBridge, set: u32| {
            bridge
                .set_splat_color_set(&NativeSplatColorSetRequest { instance, set })
                .unwrap();
        };
        let sent = |call: &RuntimeAppearanceCall| -> Vec<u32> {
            call.render_ops()
                .into_iter()
                .filter_map(|op| match op {
                    RenderDiff::SetSplatColorSet { set, .. } => Some(set),
                    _ => None,
                })
                .collect()
        };
        let warnings = || {
            sink.snapshot()
                .events
                .iter()
                .filter(|event| event.code() == "CSHARP_SPLAT_COLOR_SET")
                .count()
        };
        // The base until chosen: a new instance sends nothing.
        bridge.settle_call();
        assert!(sent(&bridge.call).is_empty());
        settle_call_posed(&mut bridge, &mut world, 0.0);

        for (set, sends, warned) in [(2, true, 0), (2, false, 0), (3, true, 1), (4, true, 2)] {
            bridge.begin_call();
            choose(&mut bridge, set);
            choose(&mut bridge, set);
            bridge.settle_call();
            assert_eq!(
                sent(&bridge.call),
                if sends { vec![set] } else { Vec::new() }
            );
            assert_eq!(warnings(), warned, "set {set}");
            settle_call_posed(&mut bridge, &mut world, 0.0);
        }

        // Released while its object shows it, the appearance's mesh still
        // says which sets there are.
        bridge.begin_call();
        let own = held(&mut bridge, instance).appearance;
        bridge
            .destroy_appearance(NativeAppearanceHandle { value: own })
            .unwrap();
        bridge.settle_call();
        settle_call_posed(&mut bridge, &mut world, 0.0);
        for _ in 0..2 {
            bridge.begin_call();
            choose(&mut bridge, 5);
            assert_eq!(warnings(), 3, "set 5, once");
            bridge.settle_call();
            settle_call_posed(&mut bridge, &mut world, 0.0);
        }

        bridge.begin_call();
        choose(&mut bridge, 3);
        assert_eq!(warnings(), 3, "set 3 has been warned of");
        let missing = bridge
            .set_splat_color_set(&NativeSplatColorSetRequest {
                instance: NativeAnimationInstanceHandle { value: 999 },
                set: 1,
            })
            .unwrap_err();
        assert_eq!(missing.code(), "CSHARP_ANIMATION_INSTANCE");
        bridge.destroy_animation_instance(instance).unwrap();
        bridge.settle_call();
        assert_eq!(sent(&bridge.call), [0]);
        settle_call_posed(&mut bridge, &mut world, 0.0);
    }

    type SetValue = fn(&mut RuntimeAppearanceBridge, NativeAnimationInstanceHandle);
    /// An open call that published an animated mesh on object 7.
    type Figure = fn() -> (RuntimeAppearanceBridge, NativeAnimationInstanceHandle);

    fn rigged() -> (RuntimeAppearanceBridge, NativeAnimationInstanceHandle) {
        let content = BTreeMap::from([(
            "body.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        )]);
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let (instance, _) = character_for_test(&mut bridge);
        (bridge, instance)
    }

    /// A character body, whose eyes turn and whose face has expressions.
    fn character() -> (RuntimeAppearanceBridge, NativeAnimationInstanceHandle) {
        let content = characters::tests::characters_content_for_test();
        let mut bridge =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let instance = characters::tests::body_for_test(&mut bridge);
        (bridge, instance)
    }

    fn held(
        bridge: &mut RuntimeAppearanceBridge,
        instance: NativeAnimationInstanceHandle,
    ) -> &mut AnimationInstance {
        let state = &mut bridge.call.state;
        state.animation_instances.get_mut(&instance.value).unwrap()
    }

    /// A value an instance holds for its node, as the node is told it.
    #[derive(Debug, Clone, PartialEq)]
    enum NodeValue {
        /// A renderer change, on no node.
        Drawn(Box<RenderDiff>),
        Controls(AnimatedMeshPose),
        /// What it plays from the call's start on.
        Playback(AnimatedMeshPlaybackCommand),
    }

    /// An instance on object 7 that holds one value for its node.
    struct HeldValue {
        bridge: RuntimeAppearanceBridge,
        world: render_presentation::PresentationWorld,
        instance: NativeAnimationInstanceHandle,
        own: NativeAppearanceHandle,
        /// The value of a node without it, which says which value it is.
        cleared: NodeValue,
        /// What its node is told when it takes the value.
        value: NodeValue,
        /// The node with the controls and the playback it last had.
        last: (
            Option<RenderHandle>,
            AnimatedMeshPose,
            AnimatedMeshPlaybackTimeline,
        ),
    }

    impl HeldValue {
        fn new(figure: Figure, set: SetValue, cleared: &NodeValue) -> Self {
            let (mut bridge, instance) = figure();
            set(&mut bridge, instance);
            let own = NativeAppearanceHandle {
                value: held(&mut bridge, instance).appearance,
            };
            let mut this = Self {
                bridge,
                world: Default::default(),
                instance,
                own,
                cleared: cleared.clone(),
                value: cleared.clone(),
                last: Default::default(),
            };
            let sent = this.settle();
            assert_eq!(sent.len(), 1);
            this.value = sent.into_iter().next().unwrap();
            assert_ne!(this.value, *cleared);
            this
        }

        fn begin(&mut self) {
            let now = self.world.elapsed_seconds();
            self.bridge.set_presentation_clock(now, 0.1);
            self.bridge.begin_call();
        }

        /// Ends the call in the world, which refuses an operation its node
        /// cannot take; returns what the node was told of the value.
        fn settle(&mut self) -> Vec<NodeValue> {
            self.bridge.settle_call();
            let told = match &self.cleared {
                NodeValue::Drawn(cleared) => self
                    .bridge
                    .call
                    .render_ops()
                    .into_iter()
                    .filter(|op| {
                        std::mem::discriminant(op) == std::mem::discriminant(cleared.as_ref())
                    })
                    .map(|mut op| {
                        match &mut op {
                            RenderDiff::SetSplatGroupTints { handle, .. }
                            | RenderDiff::SetSplatColorSet { handle, .. }
                            | RenderDiff::SetAnimatedMeshInstanceParameter { handle, .. } => {
                                *handle = RenderHandle::new(0);
                            }
                            _ => unreachable!("not an instance's value"),
                        }
                        NodeValue::Drawn(Box::new(op))
                    })
                    .collect(),
                NodeValue::Controls(_) => self.told_scene().0.into_iter().collect(),
                NodeValue::Playback(_) => self.told_scene().1.into_iter().collect(),
            };
            settle_call_posed(&mut self.bridge, &mut self.world, 0.1);
            told
        }

        /// The controls and the playback the call gave the object's node, a
        /// new one having neither.
        fn told_scene(&mut self) -> (Option<NodeValue>, Option<NodeValue>) {
            let call = &self.bridge.call;
            let node = call.state.projector.object_handle(7);
            let poses = &call.state.poses;
            let controls = node.and_then(|node| poses.controls(node)).cloned();
            let playback = node.and_then(|node| poses.playback(node)).cloned();
            let now = (
                node,
                controls.unwrap_or_default(),
                playback.unwrap_or_default(),
            );
            let before = std::mem::replace(&mut self.last, now.clone());
            let before = if before.0 == node {
                before
            } else {
                Default::default()
            };
            let playback = now.2.snapshot_command(call.clock.0).unwrap();
            (
                (now.1 != before.1).then_some(NodeValue::Controls(now.1)),
                playback
                    .filter(|_| now.2 != before.2)
                    .map(NodeValue::Playback),
            )
        }

        /// Its joints as the last call drew them, read in a call of its own.
        fn joints(&mut self) -> Vec<PosedJoint> {
            self.begin();
            let reading = self.bridge.joint_reading(self.instance.value).unwrap();
            self.settle();
            reading.expect("posed").latest.joints
        }

        fn show(&mut self, appearance: NativeAppearanceHandle) {
            let fact = super::super::tests::appearance_fact(appearance);
            unsafe { self.bridge.stage_snapshot(&fact, 1) }.expect("snapshot");
        }

        fn cube(&mut self) -> NativeAppearanceHandle {
            self.bridge
                .create_primitive(super::super::tests::primitive_request())
                .unwrap()
        }

        /// Another appearance of the instance's mesh, whose node is kept.
        fn other(&mut self) -> NativeAppearanceHandle {
            let resource = NativeRenderResourceHandle {
                value: self.bridge.call.state.animated_appearances[&self.own.value],
            };
            self.bridge
                .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
                .unwrap()
        }
    }

    /// What an instance holds for its node is its appearance's: it does not
    /// follow the object onto a cube, leaves a node another appearance of the
    /// same mesh keeps, and is sent again when the appearance returns.
    fn leaves_with_its_appearance(figure: Figure, set: SetValue, cleared: NodeValue) {
        let mut held = HeldValue::new(figure, set, &cleared);
        held.begin();
        let (cube, other, own) = (held.cube(), held.other(), held.own);
        assert_eq!(held.settle(), [], "unchanged");
        let value = [held.value.clone()];
        let clears = [cleared.clone()];
        for (step, shown, sends) in [
            ("a cube", cube, &[][..]),
            ("its own after a cube", own, &value),
            ("another of its mesh", other, &clears),
            ("the other again", other, &[]),
            ("its own after the other", own, &value),
            ("its own again", own, &[]),
        ] {
            held.begin();
            held.show(shown);
            assert_eq!(held.settle(), sends, "{step}");
        }
        // Destroyed after its object left it, it has nothing to clear.
        held.begin();
        held.show(other);
        held.settle();
        held.begin();
        held.bridge
            .destroy_animation_instance(held.instance)
            .unwrap();
        assert_eq!(held.settle(), [], "destroyed afterwards");

        // Destroyed in the call its object leaves it, it clears the node
        // another appearance keeps.
        for (cubed, sends) in [(true, &[][..]), (false, &clears)] {
            let mut held = HeldValue::new(figure, set, &cleared);
            held.begin();
            let shown = if cubed { held.cube() } else { held.other() };
            held.show(shown);
            held.bridge
                .destroy_animation_instance(held.instance)
                .unwrap();
            assert_eq!(held.settle(), sends, "destroyed in the call, cube {cubed}");
        }
    }

    /// An object keeps exactly what it showed of an appearance released while
    /// it shows it, what its instance holds included.
    fn stays_on_a_released_appearance(figure: Figure, set: SetValue, cleared: NodeValue) {
        let mut held = HeldValue::new(figure, set, &cleared);
        held.begin();
        let (other, own) = (held.other(), held.own);
        held.bridge.destroy_appearance(own).unwrap();
        assert_eq!(held.settle(), [], "released");
        held.begin();
        held.show(own);
        assert_eq!(held.settle(), [], "published still");
        held.begin();
        let joints = held.bridge.joint_reading(held.instance.value).unwrap();
        assert!(joints.is_some(), "a driven ragdoll still reads its pose");
        held.show(other);
        assert_eq!(held.settle(), [cleared], "replaced");
    }

    /// Both rules for each value an instance holds for its node, given as the
    /// figure it is on, how it is set and what a node left without it is told.
    macro_rules! instance_value_tests {
        ($($name:ident on $figure:ident: $set:expr, $cleared:expr;)*) => {
            mod instance_values {
                use super::*;
                $(mod $name {
                    use super::*;

                    #[test]
                    fn leaves_with_its_appearance() {
                        super::super::leaves_with_its_appearance($figure, $set, $cleared);
                    }

                    #[test]
                    fn stays_on_a_released_appearance() {
                        super::super::stays_on_a_released_appearance($figure, $set, $cleared);
                    }
                })*
            }
        };
    }

    fn drawn(op: RenderDiff) -> NodeValue {
        NodeValue::Drawn(Box::new(op))
    }

    fn at_rest() -> NodeValue {
        NodeValue::Controls(AnimatedMeshPose::default())
    }

    fn stopped() -> NodeValue {
        NodeValue::Playback(AnimatedMeshPlaybackCommand::Stop { fade_seconds: None })
    }

    /// Plays `idle`, or holds or continues it.
    fn play_idle(
        bridge: &mut RuntimeAppearanceBridge,
        instance: NativeAnimationInstanceHandle,
        kind: NativeAnimationPlaybackKind,
    ) {
        bridge
            .set_animation_playback(&NativeAnimationPlaybackRequest {
                instance,
                kind,
                clip: utf8("idle"),
                loop_mode: NativeAnimationLoopMode::Repeat,
                speed: 1.0,
                weight: 1.0,
                restart: true,
                fade_seconds: 0.0,
                has_fade: false,
                normalized_time: 0.0,
            })
            .unwrap();
    }

    /// A node its instance's appearance returns to plays the clip again: held
    /// where a pause held it, or on from where it was resumed. Commands given
    /// while the object shows something else are kept the same way.
    #[test]
    fn a_paused_or_resumed_clip_returns_with_its_appearance() {
        use NativeAnimationPlaybackKind::{Pause, Play, Resume};
        // What the node is told to play: how far in, and whether it is held.
        let returned = |told: &[NodeValue]| match told {
            [NodeValue::Playback(AnimatedMeshPlaybackCommand::Play {
                clip,
                start_offset_seconds,
                start_paused,
                ..
            })] if clip == "idle" => (start_offset_seconds.unwrap_or(0.0), *start_paused),
            _ => panic!("not one play of the clip: {told:?}"),
        };
        for cubed in [true, false] {
            for (after, away, offset, paused) in [
                (&[Pause][..], &[][..], 0.3, true),
                (&[Pause, Resume], &[], 0.3, false),
                // A resume of a running clip, or a pause of a held one,
                // changes nothing.
                (&[Resume], &[], 0.0, false),
                (&[Pause, Pause], &[], 0.3, true),
                // Nothing runs while the object shows something else.
                (&[], &[Pause], 0.0, true),
                (&[], &[Play, Pause], 0.0, true),
                (&[Pause], &[Resume], 0.3, false),
            ] {
                let case = format!("cube {cubed}, {after:?}, away {away:?}");
                let mut held = HeldValue::new(
                    rigged,
                    |bridge, instance| play_idle(bridge, instance, Play),
                    &stopped(),
                );
                // It has played 0.1 s, and 0.3 s once these are over.
                for _ in 0..2 {
                    held.begin();
                    held.settle();
                }
                for kind in after {
                    held.begin();
                    play_idle(&mut held.bridge, held.instance, *kind);
                    held.settle();
                }
                let before = held.joints();
                held.begin();
                let shown = if cubed { held.cube() } else { held.other() };
                held.show(shown);
                held.settle();
                for kind in away {
                    held.begin();
                    play_idle(&mut held.bridge, held.instance, *kind);
                    assert_eq!(held.settle(), [], "{case}: told another node");
                }
                held.begin();
                held.show(held.own);
                let (sent_offset, sent_paused) = returned(&held.settle());
                assert!(
                    (sent_offset - offset).abs() < 1e-9 && sent_paused == paused,
                    "{case}: {sent_offset} {sent_paused}"
                );
                let first = held.joints();
                let second = held.joints();
                assert_eq!(first == second, paused, "{case}: held still");
                if after == [Pause] && away.is_empty() {
                    assert!(first == before, "{case}: the held pose");
                }
                // Its next command goes on from there.
                held.begin();
                play_idle(
                    &mut held.bridge,
                    held.instance,
                    if paused { Resume } else { Pause },
                );
                let (_, now_paused) = returned(&held.settle());
                assert_eq!(now_paused, !paused, "{case}");
            }
        }
    }

    /// A node that showed another appearance for part of a call, and its own
    /// again at its end, does as every command of the call said, in order.
    #[test]
    fn commands_given_around_a_return_within_a_call_all_reach_the_node() {
        use NativeAnimationPlaybackKind::{Pause, Play, Resume, Sample, Stop};
        for (away, back, moves) in [
            (&[Sample][..], &[][..], false),
            (&[Stop], &[], false),
            (&[Stop], &[Resume], false),
            (&[Pause], &[], false),
            (&[Pause], &[Resume], true),
            (&[Stop], &[Play], true),
            (&[Stop, Play], &[Pause], false),
        ] {
            let case = format!("away {away:?}, back {back:?}");
            let play: SetValue = |bridge, instance| play_idle(bridge, instance, Play);
            let mut held = HeldValue::new(rigged, play, &stopped());
            held.begin();
            let other = held.other();
            held.show(other);
            for kind in away {
                play_idle(&mut held.bridge, held.instance, *kind);
            }
            held.show(held.own);
            for kind in back {
                play_idle(&mut held.bridge, held.instance, *kind);
            }
            held.settle();
            held.begin();
            assert_eq!(held.settle(), [], "{case}: sent once");
            let first = held.joints();
            assert_eq!(held.joints() != first, moves, "{case}");
        }
    }

    /// A resume given in the call the object leaves a running clip's
    /// appearance does not change where the clip starts when it returns.
    #[test]
    fn a_resume_of_a_running_clip_keeps_its_start() {
        use NativeAnimationPlaybackKind::{Play, Resume};
        let play: SetValue = |bridge, instance| play_idle(bridge, instance, Play);
        let mut held = HeldValue::new(rigged, play, &stopped());
        held.begin();
        held.settle();
        held.begin();
        let other = held.other();
        held.show(other);
        play_idle(&mut held.bridge, held.instance, Resume);
        held.settle();
        held.begin();
        held.show(held.own);
        assert_eq!(held.settle(), [held.value.clone()]);
    }

    /// An appearance released while its object shows it leaves its instance
    /// the mesh: every call that consults it answers as before.
    #[test]
    fn an_instance_consults_its_mesh_after_its_appearance_is_released() {
        use NativeAnimationPlaybackKind::Play;
        let play: SetValue = |bridge, instance| play_idle(bridge, instance, Play);
        let mut held = HeldValue::new(rigged, play, &stopped());
        held.begin();
        held.bridge.destroy_appearance(held.own).unwrap();
        held.settle();
        held.begin();
        play_idle(&mut held.bridge, held.instance, Play);
        assert_eq!(held.settle().len(), 1, "a clip plays");
        held.begin();
        let current = NativeAnimationPoseSampleRequest {
            instance: held.instance,
            clip: utf8(""),
            time: 0.0,
            blend_clip: utf8(""),
            blend_time: 0.0,
            blend_weight: 0.0,
            normalized: false,
            placement: placed_at(0.0),
            apply_pose_controls: false,
            use_current_playback: true,
        };
        sampled(&mut held.bridge, &current).expect("a pose is sampled");
        let state = &held.bridge.call.state;
        let instance = &state.animation_instances[&held.instance.value];
        assert!(instance_rig(state, instance).is_some(), "its rig");
        held.settle();

        let gaze: SetValue = |bridge, instance| {
            bridge
                .set_character_gaze(&NativeCharacterGazeRequest {
                    instance,
                    yaw_degrees: 10.0,
                    pitch_degrees: 0.0,
                })
                .unwrap();
        };
        let mut held = HeldValue::new(character, gaze, &at_rest());
        held.begin();
        held.bridge.destroy_appearance(held.own).unwrap();
        gaze(&mut held.bridge, held.instance);
        held.bridge
            .set_character_portrait(&NativeCharacterPortraitRequest {
                instance: held.instance,
                mood: NativeCharacterMood::Happy,
                expression: NativeCharacterExpression::default(),
                speech_level: 0.0,
                auto_blink: false,
            })
            .expect("a portrait starts");
        assert_eq!(held.settle().len(), 1, "its pose");
    }

    instance_value_tests! {
        group_tint on rigged: |bridge, instance| {
            held(bridge, instance).splat_groups = vec![render_model::SplatGroupTint {
                group: 1,
                target: [1.0, 0.0, 0.0],
                weight: 0.5,
            }];
        }, drawn(RenderDiff::SetSplatGroupTints {
            handle: RenderHandle::new(0),
            tints: Vec::new(),
        });
        color_set on rigged: |bridge, instance| {
            held(bridge, instance).splat_color_set = 1;
        }, drawn(RenderDiff::SetSplatColorSet { handle: RenderHandle::new(0), set: 0 });
        instance_parameter on rigged: |bridge, instance| {
            held(bridge, instance).instance_parameter = [1.0, 2.0, 3.0, 4.0];
        }, drawn(RenderDiff::SetAnimatedMeshInstanceParameter {
            handle: RenderHandle::new(0),
            parameter: [0.0; 4],
        });
        pose_controls on rigged: |bridge, instance| {
            held(bridge, instance).pose.overrides = vec![JointOverride {
                joint: 1,
                space: PoseSpace::Local,
                additive: true,
                rotation: Some([0.0, 0.6, 0.0, 0.8]),
                translation: None,
                scale: None,
                weight: 1.0,
            }];
        }, at_rest();
        clip_layers on rigged: |bridge, instance| {
            held(bridge, instance).clip_layers = vec![ClipLayer {
                clip: "idle".to_owned(),
                time: 0.0,
                normalized: true,
                weight: 0.5,
                blend: Default::default(),
                reference_time: 0.0,
                joint_weights: Vec::new(),
            }];
        }, at_rest();
        ragdoll on rigged: |bridge, instance| {
            let layer = PlacedPoseLayer {
                weight: 1.0,
                joints: vec![render_model::PlacedJoint {
                    joint: 1,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    translation: [0.0, 1.0, 0.0],
                }],
            };
            bridge.set_ragdoll_layer(instance.value, Some(layer)).unwrap();
        }, at_rest();
        severed_part on rigged: |bridge, instance| {
            let cut = JointCut {
                joint: 2,
                pose: vec![Transform::default(); 64],
                placement: Transform::default(),
            };
            bridge.set_joint_cut(instance.value, 1, Some(cut)).unwrap();
        }, at_rest();
        morph_weights on rigged: |bridge, instance| {
            held(bridge, instance).morph_weights = vec![0.5];
        }, at_rest();
        gaze on character: |bridge, instance| {
            bridge
                .set_character_gaze(&NativeCharacterGazeRequest {
                    instance,
                    yaw_degrees: 10.0,
                    pitch_degrees: 0.0,
                })
                .unwrap();
        }, at_rest();
        portrait on character: |bridge, instance| {
            bridge
                .set_character_portrait(&NativeCharacterPortraitRequest {
                    instance,
                    mood: NativeCharacterMood::Happy,
                    expression: NativeCharacterExpression::default(),
                    speech_level: 0.0,
                    auto_blink: false,
                })
                .unwrap();
        }, at_rest();
        playback on rigged: |bridge, instance| {
            play_idle(bridge, instance, NativeAnimationPlaybackKind::Play);
        }, stopped();
    }

    /// An instance's product shader value is held on it, sent as the call
    /// settles only when it changed (the last value of the call), and
    /// cleared from a target the instance leaves.
    #[test]
    fn an_instance_parameter_is_sent_when_it_changes_and_cleared() {
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "body.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            content_resources,
        );
        let mut world = render_presentation::PresentationWorld::default();
        bridge.begin_call();
        let (instance, _) = character_for_test(&mut bridge);
        let set = |bridge: &mut RuntimeAppearanceBridge, x: f32| {
            bridge
                .set_instance_parameter(&NativeInstanceParameterRequest {
                    instance,
                    value: NativeVec4 {
                        x,
                        y: 2.0,
                        z: 3.0,
                        w: 4.0,
                    },
                })
                .unwrap();
        };
        let sent = |call: &RuntimeAppearanceCall| -> Vec<[f32; 4]> {
            call.render_ops()
                .into_iter()
                .filter_map(|op| match op {
                    RenderDiff::SetAnimatedMeshInstanceParameter { parameter, .. } => {
                        Some(parameter)
                    }
                    _ => None,
                })
                .collect()
        };
        // Zero until set: a new instance sends nothing.
        bridge.settle_call();
        assert!(sent(&bridge.call).is_empty());
        settle_call_posed(&mut bridge, &mut world, 0.0);

        bridge.begin_call();
        set(&mut bridge, 0.5);
        set(&mut bridge, 1.0);
        bridge.settle_call();
        assert_eq!(sent(&bridge.call), [[1.0, 2.0, 3.0, 4.0]]);
        settle_call_posed(&mut bridge, &mut world, 0.0);

        bridge.begin_call();
        set(&mut bridge, 1.0);
        bridge.settle_call();
        assert!(
            sent(&bridge.call).is_empty(),
            "unchanged, it is not sent again"
        );
        settle_call_posed(&mut bridge, &mut world, 0.0);

        bridge.begin_call();
        let missing = bridge
            .set_instance_parameter(&NativeInstanceParameterRequest {
                instance: NativeAnimationInstanceHandle { value: 999 },
                value: NativeVec4::default(),
            })
            .unwrap_err();
        assert_eq!(missing.code(), "CSHARP_ANIMATION_INSTANCE");
        bridge.destroy_animation_instance(instance).unwrap();
        bridge.settle_call();
        assert_eq!(sent(&bridge.call), [[0.0; 4]]);
        settle_call_posed(&mut bridge, &mut world, 0.0);
    }
}
