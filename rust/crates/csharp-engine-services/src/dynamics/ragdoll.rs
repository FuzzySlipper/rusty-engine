//! Limited joints between Dynamics bodies, and ragdolls: bodies per bone of
//! an animation instance, spawned at its evaluated pose and placing its bones
//! as a world-space pose layer after every step. A driven ragdoll's motors
//! aim, before every step, for the instance's pose below that layer; its
//! animated bones (and kinematic roots) follow that pose, carried forward to
//! the end of the step, and are not placed.

use engine_spatial::{
    DynamicsJoint, DynamicsJointFrame, DynamicsJointLimit, DynamicsPlacement, DynamicsWind,
    RagdollBone, RagdollDrive, RagdollLink, RagdollMaterial, RagdollShape, RagdollSpawn,
};
use render_model::{PlacedJoint, PlacedPoseLayer};

use super::*;

/// A bone without an end joint.
const NO_END_JOINT: u32 = u32::MAX;

pub(super) struct Ragdoll {
    pub(super) world: u64,
    instance: u64,
    bones: Vec<RagdollBone>,
    /// The rig joint each bone places.
    joints: Vec<u32>,
    links: Vec<RagdollLink>,
    blend: f32,
    /// Each link's motor strength and whether the root follows the pose,
    /// while the ragdoll is driven.
    drive: Option<(Vec<RagdollDrive>, bool)>,
}

impl Ragdoll {
    /// Per bone, whether it follows the pose rather than its body: animated
    /// bones, and roots while driven kinematically.
    fn follows(&self) -> Vec<bool> {
        let kinematic = self.drive.as_ref().is_some_and(|(_, kinematic)| *kinematic);
        self.bones
            .iter()
            .enumerate()
            .map(|(index, bone)| {
                bone.animated || (kinematic && !self.links.iter().any(|link| link.child == index))
            })
            .collect()
    }
}

pub(super) enum RagdollSlot {
    Active(Ragdoll),
    Tombstoned,
}

fn ragdoll_error(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_RAGDOLL", message)
}

/// A blend weight within 0 to 1; NaN is 0.
fn blend(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn limit(limits: NativeDynamicsJointLimits) -> DynamicsJointLimit {
    let (min, max) = (f64::from(limits.min_angle), f64::from(limits.max_angle));
    match limits.kind {
        NativeDynamicsJointKind::Hinge => DynamicsJointLimit::Hinge { min, max },
        NativeDynamicsJointKind::Cone => DynamicsJointLimit::Cone {
            swing: f64::from(limits.swing_angle),
            twist_min: min,
            twist_max: max,
        },
    }
}

/// A bone's tip from its joint at rest, its shape and its mass.
pub(super) fn bone_spec(
    source: &crate::appearance::RagdollSource,
    bone: &NativeDynamicsRagdollBone,
    code: &'static str,
) -> Result<([f64; 3], RagdollShape, f64), CsharpEngineServicesError> {
    let joint = |index: u32| {
        source.rest.get(index as usize).ok_or_else(|| {
            CsharpEngineServicesError::new(
                code,
                format!(
                    "joint {index} is outside the rig's {} joints",
                    source.joints
                ),
            )
        })
    };
    let rest = placement(joint(bone.joint)?);
    let tip = if bone.end_joint == NO_END_JOINT {
        [0.0, f64::from(bone.length), 0.0]
    } else {
        rest.local_point(placement(joint(bone.end_joint)?).translation)
    };
    let shape = match bone.shape {
        NativeDynamicsRagdollShape::Capsule => RagdollShape::Capsule {
            radius: f64::from(bone.radius),
        },
        NativeDynamicsRagdollShape::Box => RagdollShape::Box {
            half_width: f64::from(bone.radius),
            half_depth: f64::from(bone.half_depth),
        },
    };
    Ok((tip, shape, f64::from(bone.mass)))
}

pub(super) fn placement(joint: &render_model::PosedJoint) -> DynamicsPlacement {
    DynamicsPlacement {
        translation: joint.world.translation.map(f64::from),
        rotation: joint.world.rotation.map(f64::from),
    }
}

impl RuntimeDynamicsBridge {
    /// The sibling Animation bridge, for ragdolls. Refreshed when the
    /// NativeEngineApi is assembled; used only within a product call.
    pub(crate) fn bind_appearance(
        &mut self,
        appearance: &mut crate::appearance::RuntimeAppearanceBridge,
    ) {
        self.appearance = Some(appearance as *mut crate::appearance::RuntimeAppearanceBridge);
    }

    pub(super) fn appearance(
        &mut self,
    ) -> Result<&mut crate::appearance::RuntimeAppearanceBridge, CsharpEngineServicesError> {
        let appearance = self
            .appearance
            .ok_or_else(|| ragdoll_error("ragdolls need the Animation service"))?;
        // SAFETY: EngineServiceSet owns both bridges and refreshes this
        // pointer whenever it hands out the function tables.
        Ok(unsafe { &mut *appearance })
    }

    fn set_joint(
        &mut self,
        request: NativeDynamicsJointRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        for body in [request.first, request.second] {
            self.world_body(request.world.value, body.value, "CSHARP_DYNAMICS_JOINT")?;
        }
        let frame = |anchor: NativeVec3, rotation: NativeQuat| DynamicsJointFrame {
            anchor: vec3_f64(native_vec3_value(anchor)),
            rotation: quat_f64(native_quat_value(rotation)),
        };
        let perceived = self
            .active_world_mut(request.world.value)?
            .solver
            .set_joint(DynamicsJoint {
                id: request.id,
                first: DynamicsBodyId(request.first.value),
                second: DynamicsBodyId(request.second.value),
                first_frame: frame(request.first_anchor, request.first_rotation),
                second_frame: frame(request.second_anchor, request.second_rotation),
                limit: limit(request.limits),
                damping: f64::from(request.limits.damping),
                contacts_enabled: request.contacts_enabled,
            })
            .map_err(solver_error("CSHARP_DYNAMICS_JOINT"))?;
        self.warn("CSHARP_DYNAMICS_JOINT", perceived);
        Ok(())
    }

    fn remove_joint(
        &mut self,
        request: NativeDynamicsJointRemoveRequest,
    ) -> Result<NativeDynamicsJointReleaseReceipt, CsharpEngineServicesError> {
        Ok(NativeDynamicsJointReleaseReceipt {
            released: self
                .active_world_mut(request.world.value)?
                .solver
                .remove_joint(request.id),
        })
    }

    fn create_ragdoll(
        &mut self,
        request: &NativeDynamicsRagdollRequest,
    ) -> Result<NativeDynamicsRagdollHandle, CsharpEngineServicesError> {
        let bones = unsafe { borrowed_slice(request.bones, request.bones_len, "ragdoll bones") }?;
        let links = unsafe { borrowed_slice(request.links, request.links_len, "ragdoll links") }?;
        let blend = blend(request.blend);
        self.active_world(request.world.value)?;
        let source = self
            .appearance()?
            .ragdoll_source(request.instance.value, "CSHARP_RAGDOLL_POSE")?;
        if bones.is_empty() {
            return Err(ragdoll_error("a ragdoll needs a bone"));
        }
        if links
            .iter()
            .any(|link| link.parent as usize >= bones.len() || link.child as usize >= bones.len())
        {
            return Err(ragdoll_error(
                "a link names a bone the ragdoll does not have",
            ));
        }
        let mut specs = Vec::with_capacity(bones.len());
        for bone in bones {
            specs.push(bone_spec(&source, bone, "CSHARP_RAGDOLL")?);
        }
        let placements = |joints: &[render_model::PosedJoint]| {
            bones
                .iter()
                .map(|bone| placement(&joints[bone.joint as usize]))
                .collect::<Vec<_>>()
        };
        let spawn = RagdollSpawn {
            rest: placements(&source.rest),
            current: placements(&source.latest.joints),
            previous: source.previous.as_ref().map(|previous| {
                (
                    placements(&previous.joints),
                    source.latest.seconds - previous.seconds,
                )
            }),
        };
        let mut solver_bones = Vec::with_capacity(bones.len());
        for (bone, (tip, shape, mass)) in bones.iter().zip(specs) {
            solver_bones.push(RagdollBone {
                body: DynamicsBodyId(Self::allocate(&mut self.next_body)),
                tip,
                shape,
                mass,
                animated: bone.animated,
            });
        }
        let mut solver_links = Vec::with_capacity(links.len());
        for link in links {
            let id = self.next_internal_joint;
            self.next_internal_joint -= 1;
            solver_links.push(RagdollLink {
                joint: id,
                parent: link.parent as usize,
                child: link.child as usize,
                axis: vec3_f64(native_vec3_value(link.axis)),
                limit: limit(link.limits),
                damping: f64::from(link.limits.damping),
            });
        }
        let material = RagdollMaterial {
            collision_groups: request.collision_groups,
            collision_mask: request.collision_mask,
            friction: f64::from(request.friction),
            restitution: f64::from(request.restitution),
            linear_damping: f64::from(request.linear_damping),
            angular_damping: f64::from(request.angular_damping),
        };
        let perceived = self
            .active_world_mut(request.world.value)?
            .solver
            .insert_ragdoll(&solver_bones, &solver_links, material, &spawn)
            .map_err(solver_error("CSHARP_RAGDOLL"))?;
        let handle = Self::allocate(&mut self.next_ragdoll);
        self.ragdolls.insert(
            handle,
            RagdollSlot::Active(Ragdoll {
                world: request.world.value,
                instance: request.instance.value,
                bones: solver_bones,
                joints: bones.iter().map(|bone| bone.joint).collect(),
                links: solver_links,
                blend,
                drive: None,
            }),
        );
        self.place_ragdoll(handle)?;
        self.warn("CSHARP_RAGDOLL", perceived);
        Ok(NativeDynamicsRagdollHandle { value: handle })
    }

    fn active_ragdoll(&self, handle: u64) -> Result<&Ragdoll, CsharpEngineServicesError> {
        match self.ragdolls.get(&handle) {
            Some(RagdollSlot::Active(ragdoll)) => Ok(ragdoll),
            Some(RagdollSlot::Tombstoned) => Err(tombstoned("ragdoll")),
            None => Err(unknown("ragdoll", handle)),
        }
    }

    /// Place the ragdoll's simulated bones from their bodies, as one layer
    /// over its instance's pose mixed in by the blend. Bones that follow the
    /// pose keep it.
    fn place_ragdoll(&mut self, handle: u64) -> Result<(), CsharpEngineServicesError> {
        let ragdoll = self.active_ragdoll(handle)?;
        let world = self.active_world(ragdoll.world)?;
        let follows = ragdoll.follows();
        let joints = world
            .solver
            .ragdoll_placements(&ragdoll.bones)
            .into_iter()
            .zip(&ragdoll.joints)
            .zip(follows)
            .filter_map(|((placement, joint), follows)| {
                let placement = placement.filter(|_| !follows)?;
                Some(PlacedJoint {
                    joint: *joint,
                    rotation: placement.rotation.map(|value| value as f32),
                    translation: placement.translation.map(|value| value as f32),
                })
            })
            .collect();
        let layer = PlacedPoseLayer {
            weight: ragdoll.blend,
            joints,
        };
        let instance = ragdoll.instance;
        self.appearance()?.set_ragdoll_layer(instance, Some(layer))
    }

    /// After a step of `world`, its ragdolls place their bones again.
    pub(super) fn place_ragdolls_of(
        &mut self,
        world: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        let handles: Vec<u64> = self
            .ragdolls
            .iter()
            .filter_map(|(handle, slot)| match slot {
                RagdollSlot::Active(ragdoll) if ragdoll.world == world => Some(*handle),
                _ => None,
            })
            .collect();
        for handle in handles {
            self.place_ragdoll(handle)?;
        }
        Ok(())
    }

    /// Remove a ragdoll's bodies and joints and release its bones to the
    /// clips. A ragdoll of a destroyed world only releases its bones.
    pub(super) fn release_ragdoll(&mut self, handle: u64) -> Result<(), CsharpEngineServicesError> {
        let Some(RagdollSlot::Active(ragdoll)) =
            self.ragdolls.insert(handle, RagdollSlot::Tombstoned)
        else {
            return Ok(());
        };
        if let Some(WorldSlot::Active(world)) = self.worlds.get_mut(&ragdoll.world) {
            for link in &ragdoll.links {
                world.solver.remove_joint(link.joint);
            }
            for bone in &ragdoll.bones {
                world.solver.remove_body(bone.body);
            }
        }
        if self.appearance.is_some() {
            self.appearance()?
                .set_ragdoll_layer(ragdoll.instance, None)?;
        }
        Ok(())
    }

    fn destroy_ragdoll(
        &mut self,
        handle: NativeDynamicsRagdollHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        match self.ragdolls.get(&handle.value) {
            Some(RagdollSlot::Active(_)) => self.release_ragdoll(handle.value),
            Some(RagdollSlot::Tombstoned) => Ok(()),
            None => Err(unknown("ragdoll", handle.value)),
        }
    }

    fn set_ragdoll_blend(
        &mut self,
        request: NativeDynamicsRagdollBlendRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let value = blend(request.blend);
        self.active_ragdoll(request.ragdoll.value)?;
        if let Some(RagdollSlot::Active(ragdoll)) = self.ragdolls.get_mut(&request.ragdoll.value) {
            ragdoll.blend = value;
        }
        self.place_ragdoll(request.ragdoll.value)
    }

    /// Blow air past the ragdoll's simulated bones; drag 0 stops it.
    fn set_ragdoll_wind(
        &mut self,
        request: NativeDynamicsRagdollWindRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let ragdoll = self.active_ragdoll(request.ragdoll.value)?;
        let wind = DynamicsWind {
            wind: vec3_f64(native_vec3_value(request.wind)),
            drag: f64::from(request.drag),
        };
        let blown = (wind.drag != 0.0).then_some(wind);
        let bodies: Vec<_> = ragdoll
            .bones
            .iter()
            .filter(|bone| !bone.animated)
            .map(|bone| bone.body)
            .collect();
        let world = ragdoll.world;
        let solver = &mut self.active_world_mut(world)?.solver;
        let mut perceived = None;
        for body in bodies {
            perceived = perceived.or(solver
                .set_body_wind(body, blown)
                .map_err(solver_error("CSHARP_RAGDOLL"))?);
        }
        self.warn("CSHARP_RAGDOLL", perceived);
        Ok(())
    }

    fn set_ragdoll_drive(
        &mut self,
        request: &NativeDynamicsRagdollDriveRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let drives =
            unsafe { borrowed_slice(request.drives, request.drives_len, "ragdoll drives") }?;
        let handle = request.ragdoll.value;
        let ragdoll = self.active_ragdoll(handle)?;
        // Links past the drives given go undriven, and drives past the
        // links are not read. A drive that is not finite would put a NaN
        // into the motors; a negative one is taken as zero.
        let mut perceived = !drives.is_empty() && drives.len() != ragdoll.links.len();
        if drives.iter().any(|drive| {
            ![drive.stiffness, drive.damping, drive.max_torque]
                .iter()
                .all(|value| value.is_finite())
        }) {
            return Err(ragdoll_error(
                "a drive's stiffness, damping and max torque are finite",
            ));
        }
        perceived |= drives
            .iter()
            .any(|drive| drive.stiffness < 0.0 || drive.damping < 0.0 || drive.max_torque < 0.0);
        let drive = (!drives.is_empty()).then(|| {
            (
                drives
                    .iter()
                    .map(|drive| RagdollDrive {
                        stiffness: f64::from(drive.stiffness.max(0.0)),
                        damping: f64::from(drive.damping.max(0.0)),
                        max_torque: f64::from(drive.max_torque.max(0.0)),
                    })
                    .collect(),
                request.root == NativeDynamicsRagdollRoot::Kinematic,
            )
        });
        let world = ragdoll.world;
        if drive.is_none() {
            // Undriven: no motors, and the root simulates.
            let (bones, links) = (ragdoll.bones.clone(), ragdoll.links.clone());
            let limp = vec![
                RagdollDrive {
                    stiffness: 0.0,
                    damping: 0.0,
                    max_torque: 0.0,
                };
                links.len()
            ];
            let target = self
                .active_world(world)?
                .solver
                .ragdoll_placements(&bones)
                .into_iter()
                .map(|placement| {
                    placement.unwrap_or(DynamicsPlacement {
                        translation: [0.0; 3],
                        rotation: [0.0, 0.0, 0.0, 1.0],
                    })
                })
                .collect::<Vec<_>>();
            let perceived = self
                .active_world_mut(world)?
                .solver
                .drive_ragdoll(&bones, &links, &limp, &target, false)
                .map_err(solver_error("CSHARP_RAGDOLL"))?;
            self.warn("CSHARP_RAGDOLL", perceived);
        }
        if let Some(RagdollSlot::Active(ragdoll)) = self.ragdolls.get_mut(&handle) {
            ragdoll.drive = drive;
        }
        self.warn("CSHARP_RAGDOLL", perceived.then_some("drive"));
        Ok(())
    }

    /// Before a step of `world` lasting `seconds`, its driven ragdolls aim
    /// their motors at their instances' latest pose below the ragdoll layer,
    /// and bones that follow the pose move to it, carried forward by its
    /// latest motion to the end of the step. A ragdoll whose instance is gone
    /// keeps its last aim.
    pub(super) fn drive_ragdolls_of(
        &mut self,
        world: u64,
        seconds: f64,
    ) -> Result<(), CsharpEngineServicesError> {
        let driven: Vec<u64> = self
            .ragdolls
            .iter()
            .filter_map(|(handle, slot)| match slot {
                RagdollSlot::Active(ragdoll)
                    if ragdoll.world == world
                        && (ragdoll.drive.is_some()
                            || ragdoll.bones.iter().any(|bone| bone.animated)) =>
                {
                    Some(*handle)
                }
                _ => None,
            })
            .collect();
        for handle in driven {
            let ragdoll = self.active_ragdoll(handle)?;
            let instance = ragdoll.instance;
            let Ok(source) = self
                .appearance()?
                .ragdoll_source(instance, "CSHARP_RAGDOLL_POSE")
            else {
                continue;
            };
            let ragdoll = self.active_ragdoll(handle)?;
            // Both poses below the ragdoll's layer: the bones' own motion
            // never moves what they aim for.
            let pose = source.unlayered.as_deref().unwrap_or(&source.latest.joints);
            let ahead = source.previous.as_ref().and_then(|previous| {
                let interval = source.latest.seconds - previous.seconds;
                let before = source
                    .previous_unlayered
                    .as_deref()
                    .unwrap_or(&previous.joints);
                (interval > 0.0).then_some((before, seconds / interval))
            });
            let Some(target) = ragdoll
                .joints
                .iter()
                .map(|joint| {
                    let now = placement(pose.get(*joint as usize)?);
                    Some(
                        match ahead.and_then(|(previous, factor)| {
                            Some((placement(previous.get(*joint as usize)?), factor))
                        }) {
                            Some((before, factor)) => now.carried(before, factor),
                            None => now,
                        },
                    )
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let (drives, kinematic) = ragdoll.drive.clone().unwrap_or_else(|| {
                (
                    vec![
                        RagdollDrive {
                            stiffness: 0.0,
                            damping: 0.0,
                            max_torque: 0.0,
                        };
                        ragdoll.links.len()
                    ],
                    false,
                )
            });
            let (bones, links) = (ragdoll.bones.clone(), ragdoll.links.clone());
            let perceived = self
                .active_world_mut(world)?
                .solver
                .drive_ragdoll(&bones, &links, &drives, &target, kinematic)
                .map_err(solver_error("CSHARP_RAGDOLL"))?;
            self.warn("CSHARP_RAGDOLL", perceived);
        }
        Ok(())
    }

    fn apply_ragdoll_impulse(
        &mut self,
        request: NativeDynamicsRagdollImpulseRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let ragdoll = self.active_ragdoll(request.ragdoll.value)?;
        let body = ragdoll
            .bones
            .get(request.bone as usize)
            .ok_or_else(|| ragdoll_error(format!("the ragdoll has no bone {}", request.bone)))?
            .body;
        let world = ragdoll.world;
        self.active_world_mut(world)?
            .solver
            .apply_impulse_at_point(
                body,
                vec3_f64(native_vec3_value(request.point)),
                vec3_f64(native_vec3_value(request.impulse)),
            )
            .map_err(solver_error("CSHARP_RAGDOLL"))
    }

    pub(super) fn apply_point_impulse(
        &mut self,
        request: NativeDynamicsPointImpulseRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(request.body.value)?;
        self.active_world_mut(world)?
            .solver
            .apply_impulse_at_point(
                DynamicsBodyId(request.body.value),
                vec3_f64(native_vec3_value(request.point)),
                vec3_f64(native_vec3_value(request.impulse)),
            )
            .map_err(solver_error("CSHARP_DYNAMICS_IMPULSE"))
    }

    fn read_ragdoll(
        &mut self,
        handle: NativeDynamicsRagdollHandle,
    ) -> Result<NativeDynamicsRagdollResult, CsharpEngineServicesError> {
        let ragdoll = self.active_ragdoll(handle.value)?;
        let world = self.active_world(ragdoll.world)?;
        let resting = ragdoll.bones.iter().all(|bone| {
            world
                .solver
                .body(bone.body)
                .is_some_and(|body| body.sleeping)
        });
        let bones = world
            .solver
            .ragdoll_placements(&ragdoll.bones)
            .into_iter()
            .map(|placement| {
                let placement = placement.unwrap_or(DynamicsPlacement {
                    translation: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                });
                NativeTransform {
                    translation: native_vec3(vec3_f32(placement.translation)),
                    rotation: {
                        let [x, y, z, w] = placement.rotation.map(|value| value as f32);
                        NativeQuat { x, y, z, w }
                    },
                    scale: NativeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                }
            })
            .collect::<Box<[_]>>();
        let result = NativeDynamicsRagdollResult {
            bones: bones.as_ptr(),
            bones_len: bones.len(),
            resting,
            blend: ragdoll.blend,
        };
        self.ragdoll_bones = bones;
        Ok(result)
    }
}

pub(super) fn ragdoll_call<T>(
    context: *mut c_void,
    receipt: *mut NativeOperationErrorReceipt,
    output: *mut T,
    call: impl FnOnce(&mut RuntimeDynamicsBridge) -> Result<T, CsharpEngineServicesError>,
) -> i32 {
    clear_receipt(receipt);
    if context.is_null() || output.is_null() {
        return 0;
    }
    match call(unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, receipt),
    }
}

pub(super) unsafe extern "C" fn set_joint(
    context: *mut c_void,
    request: NativeDynamicsJointRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    let mut done = ();
    ragdoll_call(context, receipt, &mut done, |bridge| {
        bridge.set_joint(request)
    })
}

pub(super) unsafe extern "C" fn remove_joint(
    context: *mut c_void,
    request: NativeDynamicsJointRemoveRequest,
    result: *mut NativeDynamicsJointReleaseReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    ragdoll_call(context, receipt, result, |bridge| {
        bridge.remove_joint(request)
    })
}

pub(super) unsafe extern "C" fn create_ragdoll(
    context: *mut c_void,
    request: *const NativeDynamicsRagdollRequest,
    handle: *mut NativeDynamicsRagdollHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if request.is_null() {
        clear_receipt(receipt);
        return 0;
    }
    ragdoll_call(context, receipt, handle, |bridge| {
        bridge.create_ragdoll(unsafe { &*request })
    })
}

pub(super) unsafe extern "C" fn destroy_ragdoll(
    context: *mut c_void,
    handle: NativeDynamicsRagdollHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    let mut done = ();
    ragdoll_call(context, receipt, &mut done, |bridge| {
        bridge.destroy_ragdoll(handle)
    })
}

pub(super) unsafe extern "C" fn set_ragdoll_blend(
    context: *mut c_void,
    request: NativeDynamicsRagdollBlendRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    let mut done = ();
    ragdoll_call(context, receipt, &mut done, |bridge| {
        bridge.set_ragdoll_blend(request)
    })
}

pub(super) unsafe extern "C" fn set_ragdoll_wind(
    context: *mut c_void,
    request: NativeDynamicsRagdollWindRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    let mut done = ();
    ragdoll_call(context, receipt, &mut done, |bridge| {
        bridge.set_ragdoll_wind(request)
    })
}

pub(super) unsafe extern "C" fn set_ragdoll_drive(
    context: *mut c_void,
    request: *const NativeDynamicsRagdollDriveRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if request.is_null() {
        clear_receipt(receipt);
        return 0;
    }
    let mut done = ();
    ragdoll_call(context, receipt, &mut done, |bridge| {
        bridge.set_ragdoll_drive(unsafe { &*request })
    })
}

pub(super) unsafe extern "C" fn apply_ragdoll_impulse(
    context: *mut c_void,
    request: NativeDynamicsRagdollImpulseRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    let mut done = ();
    ragdoll_call(context, receipt, &mut done, |bridge| {
        bridge.apply_ragdoll_impulse(request)
    })
}

pub(super) unsafe extern "C" fn apply_point_impulse(
    context: *mut c_void,
    request: NativeDynamicsPointImpulseRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    let mut done = ();
    ragdoll_call(context, receipt, &mut done, |bridge| {
        bridge.apply_point_impulse(request)
    })
}

pub(super) unsafe extern "C" fn read_ragdoll(
    context: *mut c_void,
    handle: NativeDynamicsRagdollHandle,
    result: *mut NativeDynamicsRagdollResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    ragdoll_call(context, receipt, result, |bridge| {
        bridge.read_ragdoll(handle)
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::appearance::{
        character_for_test, end_call_posed, place_character_for_test, ragdoll_layer_for_test,
        RuntimeAppearanceBridge,
    };

    const BODY_GLB: &[u8] =
        include_bytes!("../../../../../fixtures/csharp-joint-attachments/content/body.glb");
    const TICK: f32 = 1.0 / 60.0;

    fn limits(kind: NativeDynamicsJointKind, min: f32, max: f32) -> NativeDynamicsJointLimits {
        NativeDynamicsJointLimits {
            kind,
            min_angle: min,
            max_angle: max,
            swing_angle: 0.6,
            damping: 0.5,
        }
    }

    #[test]
    fn a_ragdoll_spawns_from_the_evaluated_pose_and_places_its_bones_until_released() {
        let mut appearance = crate::appearance::create(
            Default::default(),
            BTreeMap::from([("body.glb".to_owned(), crate::ContentBytes::from(BODY_GLB))]),
        );
        let mut scene = render_presentation::PresentationWorld::default();
        scene.advance_elapsed(1.0);
        appearance.set_presentation_clock(1.0, 0.0);
        appearance.begin_call();
        let (instance, joints) = character_for_test(&mut appearance);
        end_call_posed(&mut appearance, &mut scene, 0.0);
        // Evaluated a tick apart, 2 cm lower: the pose falls at 1.2 m/s.
        appearance.set_presentation_clock(1.0, 1.0 / 60.0);
        appearance.begin_call();
        place_character_for_test(&mut appearance, instance, -0.02);
        end_call_posed(&mut appearance, &mut scene, 1.0 / 60.0);

        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut dynamics = RuntimeDynamicsBridge::new(spatial.collision_source());
        dynamics.bind_appearance(&mut appearance);
        appearance.begin_call();
        let world = dynamics
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        let bone = |joint: &str, end: Option<&str>, length: f32| NativeDynamicsRagdollBone {
            joint: joints[joint],
            end_joint: end.map_or(NO_END_JOINT, |end| joints[end]),
            length,
            shape: NativeDynamicsRagdollShape::Capsule,
            radius: 0.08,
            half_depth: 0.0,
            mass: 5.0,
            animated: false,
        };
        let bones = [
            bone("Hips", Some("Spine"), 0.0),
            bone("LeftUpLeg", Some("LeftLeg"), 0.0),
            bone("LeftLeg", None, 0.45),
        ];
        let links = [
            NativeDynamicsRagdollLink {
                parent: 0,
                child: 1,
                axis: NativeVec3 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0,
                },
                limits: limits(NativeDynamicsJointKind::Cone, -0.3, 0.3),
            },
            NativeDynamicsRagdollLink {
                parent: 1,
                child: 2,
                axis: NativeVec3 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                },
                limits: limits(NativeDynamicsJointKind::Hinge, 0.0, 2.4),
            },
        ];
        let request = |instance| NativeDynamicsRagdollRequest {
            world,
            instance,
            bones: bones.as_ptr(),
            bones_len: bones.len(),
            links: links.as_ptr(),
            links_len: links.len(),
            collision_groups: 1,
            collision_mask: u32::MAX,
            friction: 0.8,
            restitution: 0.0,
            linear_damping: 0.0,
            angular_damping: 0.2,
            blend: 1.0,
        };
        let ragdoll = dynamics.create_ragdoll(&request(instance)).unwrap();

        // Spawned where the latest evaluation drew it, falling as it fell.
        let source = appearance
            .ragdoll_source(instance.value, "CSHARP_RAGDOLL_POSE")
            .unwrap();
        let drawn = source.latest.joints[joints["Hips"] as usize]
            .world
            .translation;
        assert!((source.latest.world.translation[1] + 0.02).abs() < 1e-6);
        let layer = ragdoll_layer_for_test(&appearance, instance).expect("a layer");
        assert_eq!((layer.joints.len(), layer.weight), (3, 1.0));
        let placed = layer.joints;
        assert_eq!(placed[0].joint, joints["Hips"]);
        let hips = placed[0].translation;
        assert!(
            (0..3).all(|axis| (hips[axis] - drawn[axis]).abs() < 1e-5),
            "{hips:?} {drawn:?}"
        );
        let solver = &dynamics.active_world(world.value).unwrap().solver;
        let RagdollSlot::Active(spawned) = &dynamics.ragdolls[&ragdoll.value] else {
            unreachable!()
        };
        let velocity = solver.body(spawned.bones[0].body).unwrap().linear_velocity;
        assert!((velocity[1] + 1.2).abs() < 1e-3, "{velocity:?}");

        // A step moves the bones; the blend weights them.
        let action: [NativeDynamicsAction; 0] = [];
        dynamics
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: TICK,
                steps: 10,
                actions: action.as_ptr(),
                actions_len: 0,
            })
            .unwrap();
        let fallen = ragdoll_layer_for_test(&appearance, instance).unwrap();
        assert!(fallen.joints[0].translation[1] < hips[1] - 0.1);
        dynamics
            .set_ragdoll_blend(NativeDynamicsRagdollBlendRequest {
                ragdoll,
                blend: 0.5,
            })
            .unwrap();
        assert_eq!(
            ragdoll_layer_for_test(&appearance, instance)
                .unwrap()
                .weight,
            0.5
        );
        let read = dynamics.read_ragdoll(ragdoll).unwrap();
        assert_eq!((read.bones_len, read.resting, read.blend), (3, false, 0.5));
        // A blend outside 0 to 1 clamps, and NaN is 0.
        for (requested, clamped) in [(1.2, 1.0), (-0.5, 0.0), (f32::NAN, 0.0), (0.5, 0.5)] {
            dynamics
                .set_ragdoll_blend(NativeDynamicsRagdollBlendRequest {
                    ragdoll,
                    blend: requested,
                })
                .unwrap();
            assert_eq!(
                ragdoll_layer_for_test(&appearance, instance)
                    .unwrap()
                    .weight,
                clamped
            );
            assert_eq!(dynamics.read_ragdoll(ragdoll).unwrap().blend, clamped);
        }

        // The call sends them as the instance's pose.
        let call = appearance.take_staged_call();
        let sent = call
            .render_ops()
            .into_iter()
            .find_map(|op| match op {
                render_model::RenderDiff::SetAnimatedMeshPose { pose, .. } => Some(pose),
                _ => None,
            })
            .expect("the ragdoll's bones are sent");
        assert_eq!((sent.overrides.len(), sent.layers.len()), (0, 1));
        assert_eq!(sent.layers[0].joints.len(), 3);
        appearance.commit(call);

        // Disposing the ragdoll removes its bodies and releases the bones.
        appearance.begin_call();
        dynamics.bind_appearance(&mut appearance);
        dynamics.destroy_ragdoll(ragdoll).unwrap();
        assert!(ragdoll_layer_for_test(&appearance, instance).is_none());
        let solver = &dynamics.active_world(world.value).unwrap().solver;
        assert_eq!((solver.body_count(), solver.joint_count()), (0, 0));
        assert!(dynamics.read_ragdoll(ragdoll).is_err());
    }

    #[test]
    fn a_driven_ragdoll_aims_at_the_pose_below_its_layer_and_falls_when_released() {
        let mut appearance = crate::appearance::create(
            Default::default(),
            BTreeMap::from([("body.glb".to_owned(), crate::ContentBytes::from(BODY_GLB))]),
        );
        let mut scene = render_presentation::PresentationWorld::default();
        scene.advance_elapsed(1.0);
        appearance.set_presentation_clock(1.0, 0.0);
        appearance.begin_call();
        let (instance, joints) = character_for_test(&mut appearance);
        end_call_posed(&mut appearance, &mut scene, 0.0);

        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        let mut dynamics = RuntimeDynamicsBridge::new(spatial.collision_source());
        dynamics.bind_diagnostics_sink(sink.clone());
        dynamics.bind_appearance(&mut appearance);
        appearance.begin_call();
        let world = dynamics
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        let bone = |joint: &str, end: &str| NativeDynamicsRagdollBone {
            joint: joints[joint],
            end_joint: joints[end],
            length: 0.0,
            shape: NativeDynamicsRagdollShape::Capsule,
            radius: 0.06,
            half_depth: 0.0,
            mass: 5.0,
            animated: false,
        };
        let bones = [
            bone("Hips", "Spine"),
            bone("LeftUpLeg", "LeftLeg"),
            bone("LeftLeg", "LeftFoot"),
        ];
        let links = [
            NativeDynamicsRagdollLink {
                parent: 0,
                child: 1,
                axis: NativeVec3 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0,
                },
                limits: limits(NativeDynamicsJointKind::Cone, -0.3, 0.3),
            },
            NativeDynamicsRagdollLink {
                parent: 1,
                child: 2,
                axis: NativeVec3 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                },
                limits: limits(NativeDynamicsJointKind::Hinge, 0.0, 2.4),
            },
        ];
        let ragdoll = dynamics
            .create_ragdoll(&NativeDynamicsRagdollRequest {
                world,
                instance,
                bones: bones.as_ptr(),
                bones_len: bones.len(),
                links: links.as_ptr(),
                links_len: links.len(),
                collision_groups: 1,
                collision_mask: u32::MAX,
                friction: 0.8,
                restitution: 0.0,
                linear_damping: 0.0,
                angular_damping: 0.2,
                blend: 1.0,
            })
            .unwrap();
        let strong = [NativeDynamicsRagdollLinkDrive {
            stiffness: 300.0,
            damping: 15.0,
            max_torque: 500.0,
        }; 2];
        let drive = |dynamics: &mut RuntimeDynamicsBridge,
                     drives: &[NativeDynamicsRagdollLinkDrive],
                     root| {
            dynamics.set_ragdoll_drive(&NativeDynamicsRagdollDriveRequest {
                ragdoll,
                drives: drives.as_ptr(),
                drives_len: drives.len(),
                root,
            })
        };
        // One drive per link, or none: fewer leave the rest undriven, and a
        // negative strength counts as zero, each with one warning. One that
        // is not finite is refused.
        let codes = |sink: &runtime_diagnostics::RuntimeDiagnosticsSink| {
            sink.snapshot()
                .events
                .iter()
                .filter(|event| event.code() == "CSHARP_RAGDOLL")
                .count()
        };
        let before = codes(&sink);
        drive(
            &mut dynamics,
            &strong[..1],
            NativeDynamicsRagdollRoot::Kinematic,
        )
        .unwrap();
        let negative = [NativeDynamicsRagdollLinkDrive {
            stiffness: -1.0,
            ..strong[0]
        }; 2];
        drive(
            &mut dynamics,
            &negative,
            NativeDynamicsRagdollRoot::Kinematic,
        )
        .unwrap();
        assert_eq!(codes(&sink), before.max(1));
        let unbounded = [NativeDynamicsRagdollLinkDrive {
            damping: f32::NAN,
            ..strong[0]
        }; 2];
        assert!(drive(
            &mut dynamics,
            &unbounded,
            NativeDynamicsRagdollRoot::Kinematic
        )
        .is_err());
        drive(&mut dynamics, &strong, NativeDynamicsRagdollRoot::Kinematic).unwrap();
        let step = |dynamics: &mut RuntimeDynamicsBridge, steps: u32| {
            let action: [NativeDynamicsAction; 0] = [];
            dynamics
                .step(&NativeDynamicsStepRequest {
                    world,
                    step_seconds: TICK,
                    steps,
                    actions: action.as_ptr(),
                    actions_len: 0,
                })
                .unwrap();
        };
        // Calls of a running game: step, then the call settles the pose.
        let mut calls = |dynamics: &mut RuntimeDynamicsBridge,
                         appearance: &mut RuntimeAppearanceBridge,
                         count: usize,
                         steps: u32| {
            for _ in 0..count {
                step(dynamics, steps);
                end_call_posed(appearance, &mut scene, f64::from(TICK) * f64::from(steps));
                appearance.begin_call();
                dynamics.bind_appearance(appearance);
            }
        };
        calls(&mut dynamics, &mut appearance, 60, 1);

        // It aims for the pose below its own layer, and holds it.
        let source = appearance
            .ragdoll_source(instance.value, "CSHARP_RAGDOLL_POSE")
            .unwrap();
        let target = source.unlayered.expect("the pose below the ragdoll layer");
        let read = dynamics.read_ragdoll(ragdoll).unwrap();
        let placed = unsafe { std::slice::from_raw_parts(read.bones, read.bones_len) };
        for (index, joint) in ["Hips", "LeftUpLeg", "LeftLeg"].into_iter().enumerate() {
            let want = target[joints[joint] as usize].world.translation;
            let got = placed[index].translation;
            let off = [got.x - want[0], got.y - want[1], got.z - want[2]]
                .map(|delta| delta * delta)
                .iter()
                .sum::<f32>()
                .sqrt();
            assert!(off < 0.05, "{joint} is {off} m from its pose");
        }
        let solver = &dynamics.active_world(world.value).unwrap().solver;
        let RagdollSlot::Active(driven) = &dynamics.ragdolls[&ragdoll.value] else {
            unreachable!()
        };
        let hips = driven.bones[0].body;
        assert!(solver.body_is_kinematic(hips));
        let standing = solver.body(hips).unwrap().translation[1];

        // Knocked aside, the leg's motors keep aiming at the pose: what the
        // bones do never moves their targets, one step a call or several.
        let motors = |dynamics: &RuntimeDynamicsBridge| {
            let RagdollSlot::Active(driven) = &dynamics.ragdolls[&ragdoll.value] else {
                unreachable!()
            };
            let solver = &dynamics.active_world(world.value).unwrap().solver;
            driven
                .links
                .iter()
                .map(|link| solver.joint_motor(link.joint).expect("a motor").target)
                .collect::<Vec<_>>()
        };
        let aimed = motors(&dynamics);
        dynamics
            .apply_ragdoll_impulse(NativeDynamicsRagdollImpulseRequest {
                ragdoll,
                bone: 2,
                point: {
                    let [x, y, z] = target[joints["LeftFoot"] as usize].world.translation;
                    NativeVec3 { x, y, z }
                },
                impulse: NativeVec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 30.0,
                },
            })
            .unwrap();
        for steps in [1, 1, 4, 4] {
            calls(&mut dynamics, &mut appearance, 1, steps);
            let read = dynamics.read_ragdoll(ragdoll).unwrap();
            let shin =
                unsafe { std::slice::from_raw_parts(read.bones, read.bones_len) }[2].rotation;
            let want = target[joints["LeftLeg"] as usize].world.rotation;
            let off = 2.0
                * (shin.x * want[0] + shin.y * want[1] + shin.z * want[2] + shin.w * want[3])
                    .abs()
                    .min(1.0)
                    .acos();
            assert!(off > 0.1, "the shin is knocked aside ({off} rad)");
            for (got, want) in motors(&dynamics).iter().zip(&aimed) {
                let turn = got
                    .iter()
                    .zip(want)
                    .map(|(got, want)| got * want)
                    .sum::<f64>()
                    .abs();
                assert!(turn > 1.0 - 1e-9, "{got:?} aims away from {want:?}");
            }
        }
        calls(&mut dynamics, &mut appearance, 60, 1);

        // Undriven, the root simulates and the ragdoll falls.
        drive(&mut dynamics, &[], NativeDynamicsRagdollRoot::Kinematic).unwrap();
        calls(&mut dynamics, &mut appearance, 30, 1);
        let solver = &dynamics.active_world(world.value).unwrap().solver;
        assert!(!solver.body_is_kinematic(hips));
        let fallen = solver.body(hips).unwrap().translation[1];
        assert!(fallen < standing - 0.5, "{standing} -> {fallen}");
    }

    #[test]
    fn animated_bones_follow_the_pose_ahead_and_simulated_bones_hang_from_them() {
        let mut appearance = crate::appearance::create(
            Default::default(),
            BTreeMap::from([("body.glb".to_owned(), crate::ContentBytes::from(BODY_GLB))]),
        );
        let mut scene = render_presentation::PresentationWorld::default();
        scene.advance_elapsed(1.0);
        appearance.set_presentation_clock(1.0, 0.0);
        appearance.begin_call();
        let (instance, joints) = character_for_test(&mut appearance);
        end_call_posed(&mut appearance, &mut scene, 0.0);
        // Evaluated a tick apart, 2 cm lower: the pose falls 2 cm a tick.
        appearance.set_presentation_clock(1.0, 1.0 / 60.0);
        appearance.begin_call();
        place_character_for_test(&mut appearance, instance, -0.02);
        end_call_posed(&mut appearance, &mut scene, 1.0 / 60.0);

        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut dynamics = RuntimeDynamicsBridge::new(spatial.collision_source());
        dynamics.bind_appearance(&mut appearance);
        appearance.begin_call();
        let world = dynamics
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        let bone = |joint: &str, end: &str, animated| NativeDynamicsRagdollBone {
            joint: joints[joint],
            end_joint: joints[end],
            length: 0.0,
            shape: NativeDynamicsRagdollShape::Capsule,
            radius: 0.06,
            half_depth: 0.0,
            mass: 5.0,
            animated,
        };
        let bones = [
            bone("Hips", "Spine", true),
            bone("LeftUpLeg", "LeftLeg", false),
        ];
        let links = [NativeDynamicsRagdollLink {
            parent: 0,
            child: 1,
            axis: NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            limits: limits(NativeDynamicsJointKind::Cone, -0.3, 0.3),
        }];
        let ragdoll = dynamics
            .create_ragdoll(&NativeDynamicsRagdollRequest {
                world,
                instance,
                bones: bones.as_ptr(),
                bones_len: bones.len(),
                links: links.as_ptr(),
                links_len: links.len(),
                collision_groups: 1,
                collision_mask: u32::MAX,
                friction: 0.8,
                restitution: 0.0,
                linear_damping: 0.0,
                angular_damping: 0.2,
                blend: 1.0,
            })
            .unwrap();
        // Only the simulated leg is placed; the hips keep the pose.
        let layer = ragdoll_layer_for_test(&appearance, instance).expect("a layer");
        assert_eq!(layer.joints.len(), 1);
        assert_eq!(layer.joints[0].joint, joints["LeftUpLeg"]);

        let drawn = appearance
            .ragdoll_source(instance.value, "CSHARP_RAGDOLL_POSE")
            .unwrap()
            .latest
            .joints[joints["Hips"] as usize]
            .world
            .translation;
        let action: [NativeDynamicsAction; 0] = [];
        dynamics
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: TICK,
                steps: 1,
                actions: action.as_ptr(),
                actions_len: 0,
            })
            .unwrap();
        // By the end of the step the hips are where the pose will be: a
        // tick further down, as it was moving.
        let read = dynamics.read_ragdoll(ragdoll).unwrap();
        let placed = unsafe { std::slice::from_raw_parts(read.bones, read.bones_len) };
        let hips = placed[0].translation;
        let want = [drawn[0], drawn[1] - 0.02, drawn[2]];
        assert!(
            (hips.x - want[0]).abs() < 1e-4
                && (hips.y - want[1]).abs() < 1e-4
                && (hips.z - want[2]).abs() < 1e-4,
            "{hips:?} {want:?}"
        );
        let solver = &dynamics.active_world(world.value).unwrap().solver;
        let RagdollSlot::Active(spawned) = &dynamics.ragdolls[&ragdoll.value] else {
            unreachable!()
        };
        assert!(solver.body_is_kinematic(spawned.bones[0].body));
        assert!(!solver.body_is_kinematic(spawned.bones[1].body));
        assert_eq!(
            ragdoll_layer_for_test(&appearance, instance)
                .unwrap()
                .joints
                .len(),
            1
        );
    }

    /// An instance published in the call that spawns the ragdoll has no
    /// evaluated pose yet.
    #[test]
    fn a_ragdoll_needs_an_evaluated_pose() {
        let mut appearance = crate::appearance::create(
            Default::default(),
            BTreeMap::from([("body.glb".to_owned(), crate::ContentBytes::from(BODY_GLB))]),
        );
        appearance.begin_call();
        let (instance, joints) = character_for_test(&mut appearance);
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut dynamics = RuntimeDynamicsBridge::new(spatial.collision_source());
        dynamics.bind_appearance(&mut appearance);
        let world = dynamics
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let bones = [NativeDynamicsRagdollBone {
            joint: joints["Hips"],
            end_joint: NO_END_JOINT,
            length: 0.3,
            shape: NativeDynamicsRagdollShape::Box,
            radius: 0.15,
            half_depth: 0.1,
            mass: 10.0,
            animated: false,
        }];
        let request = NativeDynamicsRagdollRequest {
            world,
            instance,
            bones: bones.as_ptr(),
            bones_len: 1,
            links: std::ptr::null(),
            links_len: 0,
            collision_groups: 1,
            collision_mask: u32::MAX,
            friction: 0.5,
            restitution: 0.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            blend: 1.0,
        };
        let unreported = dynamics.create_ragdoll(&request).unwrap_err();
        assert_eq!(unreported.code(), "CSHARP_RAGDOLL_POSE");
        assert_eq!(
            dynamics
                .active_world(world.value)
                .unwrap()
                .solver
                .body_count(),
            0
        );
    }
}
