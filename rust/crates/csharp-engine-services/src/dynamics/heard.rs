//! What is to be heard of a world's steps (`engine.Impacts`). The Impacts
//! bridge says which worlds and bodies it listens to and takes what touched;
//! nothing here knows how it sounds.

use svc_impact::{ContactEar, EarContact, EarSide, Touch};

use super::*;

/// The touches of a listened world's steps, until the call is done.
#[derive(Default)]
pub(crate) struct Heard {
    ear: ContactEar,
    pub(crate) touches: Vec<Touch>,
    /// How long the steps took that they are from.
    pub(crate) seconds: f32,
    /// How many of `touches` have been told what they are made of.
    pub(crate) told: usize,
    /// The newest body there was as the last step was heard: handles count up.
    newest: u64,
    /// The world was moved: places heard before stand elsewhere now.
    pub(crate) moved: bool,
}

impl DynamicsWorld {
    /// Hears what the step just done had touch. `newest` is the newest body of
    /// any world.
    pub(super) fn listen(&mut self, seconds: f64, newest: u64) {
        let Some(heard) = &mut self.heard else {
            return;
        };
        let solver = &self.solver;
        // How large they are is asked for what is heard alone.
        let side = |body: u64, mass: f64| EarSide {
            body,
            mass: mass as f32,
            size: 1.0,
            material: None,
        };
        let before = std::mem::replace(&mut heard.newest, newest);
        let all = heard.ear.wants_still();
        let contacts = solver.contacts().iter().filter_map(|contact| {
            let second = contact.second.map_or(0, |body| body.0);
            let new = contact.first.0.max(second) > before;
            if contact.still && !new && !all {
                return None;
            }
            let [x, y, z] = contact.slip;
            Some(EarContact {
                first: side(contact.first.0, contact.masses[0]),
                second: side(second, contact.masses[1]),
                point: contact.point.map(|at| at as f32),
                normal: contact.impulse.map(|part| part as f32),
                impulse: contact.impulse_magnitude as f32,
                slip: (x * x + y * y + z * z).sqrt() as f32,
                pace: contact.pace as f32,
                new,
            })
        });
        let [x, y, z] = solver.gravity();
        let gravity = (x * x + y * y + z * z).sqrt();
        let from = heard.touches.len();
        heard
            .ear
            .listen(contacts, seconds as f32, gravity as f32, &mut heard.touches);
        for touch in &mut heard.touches[from..] {
            touch.after += heard.seconds;
            for side in [&mut touch.first, &mut touch.second] {
                if let Some(volume) = solver.body_volume(DynamicsBodyId(side.body)) {
                    side.size = volume.cbrt() as f32;
                }
            }
        }
        heard.seconds += seconds as f32;
    }
}

impl RuntimeDynamicsBridge {
    /// Listens to a world's steps from now on, or no longer.
    pub(crate) fn hear_world(
        &mut self,
        world: u64,
        heard: bool,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_world_mut(world)?;
        if heard {
            world.heard.get_or_insert_default();
        } else {
            world.heard = None;
        }
        Ok(())
    }

    /// Gives a body a sound of its own, by the product's number.
    pub(crate) fn set_body_sound(
        &mut self,
        body: u64,
        material: u32,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(body)?;
        self.active_world_mut(world)?.sounds.insert(body, material);
        Ok(())
    }

    /// The worlds that are listened to.
    pub(crate) fn heard_worlds(&self) -> Vec<u64> {
        let worlds = self.worlds.live.iter();
        worlds
            .filter(|(_, world)| world.heard.is_some())
            .map(|(&handle, _)| handle)
            .collect()
    }

    pub(crate) fn heard(&mut self, world: u64) -> Option<&mut Heard> {
        self.worlds.live.get_mut(&world)?.heard.as_mut()
    }

    /// The spatial session a world stands in.
    pub(crate) fn session(&self, world: u64) -> NativeSpatialSessionHandle {
        let world = self.worlds.live.get(&world);
        NativeSpatialSessionHandle {
            value: world.map_or(0, |world| world.session),
        }
    }

    pub(crate) fn body_sound(&self, world: u64, body: u64) -> Option<u32> {
        self.worlds.live.get(&world)?.sounds.get(&body).copied()
    }

    /// The voxel body a body is, and where it stands.
    pub(crate) fn voxel_body(&self, world: u64, body: u64) -> Option<(VoxelBodyId, VoxelBodyPose)> {
        let world = self.worlds.live.get(&world)?;
        let id = world.voxel_bodies.get(&body)?.id();
        Some((id, world.solver.voxel_body_pose(DynamicsBodyId(body))?))
    }
}
