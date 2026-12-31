use super::*;
use std::{cell::RefCell, rc::Rc};

/// Private Engine wiring between the named Spatial and Dynamics families.
/// Product code can only pass the typed session owner through the generated
/// binding request; it never retains or observes this projection directly.
#[derive(Clone)]
pub(crate) struct SpatialCollisionSource {
    pub(super) scenes: Rc<RefCell<BTreeMap<u64, SpatialCollisionSceneState>>>,
    next_cursor_identity: Rc<RefCell<u64>>,
    /// Each session's world origin as of its last published scene, for the
    /// services that resolve world positions into its local frame (a
    /// backdrop's anchor).
    pub(super) origins: Rc<RefCell<BTreeMap<u64, core_space::WorldOrigin>>>,
    /// The air graphs kept for sessions a service asked one of, told of
    /// each scene their session publishes.
    pub(super) airs: Rc<RefCell<BTreeMap<u64, crate::air::AirKeeper>>>,
    /// The boxes products made solid for sound, of the sessions that have any.
    pub(super) sound_solids: Rc<RefCell<BTreeMap<u64, Arc<SoundSolids>>>>,
}

pub(super) struct SpatialCollisionSceneState {
    scene: Arc<VoxelCollisionScene>,
    cursor_identity: u64,
}

impl SpatialCollisionSource {
    pub(super) fn new() -> Self {
        Self {
            scenes: Rc::new(RefCell::new(BTreeMap::new())),
            next_cursor_identity: Rc::new(RefCell::new(1)),
            origins: Rc::new(RefCell::new(BTreeMap::new())),
            airs: Rc::new(RefCell::new(BTreeMap::new())),
            sound_solids: Rc::new(RefCell::new(BTreeMap::new())),
        }
    }

    /// The session's air graph, kept from the first time it is asked for
    /// until the session goes.
    pub(crate) fn air(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<crate::air::AirReader, CsharpEngineServicesError> {
        if let Some(keeper) = self.airs.borrow().get(&handle.value) {
            return Ok(keeper.reader());
        }
        let scene = self.scene(handle)?;
        let keeper = crate::air::AirKeeper::new(&scene, &self.sound_solids(handle));
        let reader = keeper.reader();
        self.airs.borrow_mut().insert(handle.value, keeper);
        Ok(reader)
    }

    fn sound_solids(&self, handle: NativeSpatialSessionHandle) -> Arc<SoundSolids> {
        let solids = self.sound_solids.borrow();
        solids.get(&handle.value).cloned().unwrap_or_default()
    }

    /// What sound meets in a session.
    pub(crate) fn walls(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<crate::acoustics::Walls, CsharpEngineServicesError> {
        Ok(crate::acoustics::Walls {
            scene: self.scene(handle)?,
            solids: self.sound_solids(handle),
        })
    }

    /// Moves a session's boxes with the world's origin; the air graph learns
    /// of it with the scene that moved.
    pub(crate) fn move_sound_solids(&self, handle: NativeSpatialSessionHandle, by: [f64; 3]) {
        if let Some(solids) = self.sound_solids.borrow_mut().get_mut(&handle.value) {
            *solids = Arc::new(solids.moved(by));
        }
    }

    /// The session's world origin, while it lives.
    pub(crate) fn world_origin(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Option<core_space::WorldOrigin> {
        self.origins.borrow().get(&handle.value).copied()
    }

    pub(crate) fn scene(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<Arc<VoxelCollisionScene>, CsharpEngineServicesError> {
        self.scenes
            .borrow()
            .get(&handle.value)
            .map(|value| value.scene.clone())
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPATIAL_SESSION",
                    "C# used an unknown or disposed spatial session",
                )
            })
    }

    /// A monotonically assigned publication identity. Unlike a projection-local revision, it
    /// cannot alias when a rebuilt scene begins again at projection version one.
    pub(crate) fn cursor_identity(
        &self,
        handle: NativeSpatialSessionHandle,
    ) -> Result<u64, CsharpEngineServicesError> {
        self.scenes
            .borrow()
            .get(&handle.value)
            .map(|value| value.cursor_identity)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPATIAL_SESSION",
                    "C# used an unknown or disposed spatial session",
                )
            })
    }

    /// Drop the shared copy of a session's scene so the session holds the
    /// only reference and can mutate it in place. Publish it again
    /// afterwards, or [`Self::restore`] the returned publication identity
    /// when nothing changed.
    fn detach(&self, handle: NativeSpatialSessionHandle) -> Option<u64> {
        self.scenes
            .borrow_mut()
            .remove(&handle.value)
            .map(|published| published.cursor_identity)
    }

    /// Publish an unchanged scene again under the identity it had before
    /// [`Self::detach`].
    fn restore(
        &self,
        handle: NativeSpatialSessionHandle,
        scene: Arc<VoxelCollisionScene>,
        cursor_identity: Option<u64>,
    ) {
        if let Some(cursor_identity) = cursor_identity {
            self.scenes.borrow_mut().insert(
                handle.value,
                SpatialCollisionSceneState {
                    scene,
                    cursor_identity,
                },
            );
        }
    }

    /// Applies `change` to a session's scene in place and publishes the
    /// result. The published copy is detached first, so the scene is copied
    /// only while a reader still holds it, and that reader keeps seeing it
    /// unchanged. `change` leaves the scene unchanged when it refuses; the
    /// publication then stays as it was.
    pub(super) fn change_scene<R, E>(
        &self,
        handle: NativeSpatialSessionHandle,
        scene: &mut Arc<VoxelCollisionScene>,
        change: impl FnOnce(&mut VoxelCollisionScene) -> Result<R, E>,
    ) -> Result<R, E> {
        let published = self.detach(handle);
        match change(Arc::make_mut(scene)) {
            Ok(result) => {
                self.publish_scene(handle, Arc::clone(scene));
                Ok(result)
            }
            Err(error) => {
                self.restore(handle, Arc::clone(scene), published);
                Err(error)
            }
        }
    }

    pub(crate) fn publish_scene(
        &self,
        handle: NativeSpatialSessionHandle,
        scene: Arc<VoxelCollisionScene>,
    ) {
        if let Some(keeper) = self.airs.borrow_mut().get_mut(&handle.value) {
            keeper.changed(&scene, &self.sound_solids(handle));
        }
        let mut next_identity = self.next_cursor_identity.borrow_mut();
        let cursor_identity = *next_identity;
        *next_identity += 1;
        self.scenes.borrow_mut().insert(
            handle.value,
            SpatialCollisionSceneState {
                scene,
                cursor_identity,
            },
        );
    }
}

impl RuntimeSpatialBridge {
    fn set_sound_solids(
        &mut self,
        request: &NativeSoundSolidsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let solids = unsafe { borrowed_slice(request.solids, request.solids_len, "sound solids") }?;
        let removed = unsafe {
            borrowed_slice(request.removed, request.removed_len, "removed sound solids")
        }?;
        let source = &self.collision_source;
        let walls = source.walls(request.session)?;
        let set = solids.iter().map(|solid| (solid.id, turned_box(solid)));
        let Some(solids) = walls.solids.changed(set, removed) else {
            return Ok(());
        };
        let solids = Arc::new(solids);
        if let Some(keeper) = source.airs.borrow_mut().get_mut(&request.session.value) {
            keeper.changed(&walls.scene, &solids);
        }
        let mut known = source.sound_solids.borrow_mut();
        known.insert(request.session.value, solids);
        Ok(())
    }

    pub(crate) fn collision_source(&self) -> SpatialCollisionSource {
        self.collision_source.clone()
    }

    pub(crate) fn publish_scene(
        &self,
        handle: NativeSpatialSessionHandle,
        scene: Arc<VoxelCollisionScene>,
    ) {
        if let Some(session) = self.sessions.get(&handle.value) {
            self.collision_source
                .origins
                .borrow_mut()
                .insert(handle.value, session.world_origin.origin());
        }
        self.collision_source.publish_scene(handle, scene);
    }

    /// Change a session's scene in place, after its deferred residency
    /// rebuilds install (waiting for any still building). Callers mutate it
    /// through `Arc::make_mut`; with the shared copy detached the session
    /// holds the only reference, so nothing is cloned. The scene is
    /// republished after.
    pub(crate) fn edit_scene<R>(
        &mut self,
        handle: NativeSpatialSessionHandle,
        edit: impl FnOnce(&mut SpatialSession) -> R,
    ) -> Result<R, CsharpEngineServicesError> {
        self.edit_scene_deferring(handle, |session| {
            session.settle();
            edit(session)
        })
    }

    /// [`Self::edit_scene`] for a deferred residency change or its install,
    /// which leave the rebuilds still building to build.
    pub(crate) fn edit_scene_deferring<R>(
        &mut self,
        handle: NativeSpatialSessionHandle,
        edit: impl FnOnce(&mut SpatialSession) -> R,
    ) -> Result<R, CsharpEngineServicesError> {
        self.session_mut(handle)?;
        self.collision_source.detach(handle);
        let session = self.session_mut(handle)?;
        let result = edit(session);
        // The coarse meshes a synchronous change dropped are built on a
        // worker, installing in order with the deferred changes.
        if session.scene.has_stale_coarse_meshes() {
            session
                .deferred
                .extend(engine_spatial::DeferredChunkRebuild::coarse(Arc::make_mut(
                    &mut session.scene,
                )));
        }
        session.begin_cube_levels();
        let scene = Arc::clone(&session.scene);
        self.publish_scene(handle, scene);
        Ok(result)
    }

    /// Install the levels rebuilt so far, and begin on what changed since.
    /// Only what is drawn far away changes, so the scene is published under
    /// the identity it had.
    pub(super) fn install_cube_levels(&mut self) {
        let source = self.collision_source.clone();
        for (value, session) in &mut self.sessions {
            let built = |rebuild: &mut engine_spatial::CubeLevelsRebuild| rebuild.is_built();
            let built = session.cube_levels.take_if(built);
            if built.is_none() && !session.cube_levels_due() {
                continue;
            }
            let handle = NativeSpatialSessionHandle { value: *value };
            let published = source.detach(handle);
            if let Some(rebuild) = built {
                rebuild.install(Arc::make_mut(&mut session.scene));
            }
            session.begin_cube_levels();
            source.restore(handle, Arc::clone(&session.scene), published);
        }
    }
}

impl SpatialSession {
    /// Whether its levels have changes to take in and it is time to begin.
    fn cube_levels_due(&self) -> bool {
        self.cube_levels.is_none()
            && self
                .cube_levels_from
                .is_none_or(|from| Instant::now() >= from)
            && self.scene.chunks_ahead_of_levels().next().is_some()
    }

    fn begin_cube_levels(&mut self) {
        if self.cube_levels_due() {
            self.cube_levels = Arc::make_mut(&mut self.scene).rebuild_cube_levels();
            self.cube_levels_from = Some(Instant::now() + CUBE_LEVELS_APART);
        }
    }
}

/// The least time from the start of one rebuild of a scene's levels to the next.
/// Each hands the renderer new levels for all the chunks it reached, and ground
/// that streams in would have it do so at every update. What is ahead of its
/// levels is drawn by finer cubes meanwhile.
const CUBE_LEVELS_APART: Duration = Duration::from_millis(250);

/// A product's box as the readings of a scene take it.
pub(super) fn turned_box(solid: &NativeSpatialBox) -> TurnedBox {
    TurnedBox::new(
        native_array(solid.min),
        native_array(solid.max),
        f64::from(solid.turn),
    )
}

pub(super) unsafe extern "C" fn set_sound_solids(
    context: *mut c_void,
    request: *const NativeSoundSolidsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.set_sound_solids(&*request),
    )
}
