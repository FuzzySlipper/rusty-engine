//! Voxel bodies in the scene, each drawn as a volume or as meshes, by the
//! product's choice or by what the body is doing.
//!
//! Drawn [`VoxelBodyDrawing::Automatic`], what stands is meshes and what moves
//! is a volume. A moving volume costs the CPU nothing much and is drawn from the
//! cells it breaks off with; a resting mesh costs the GPU a fraction of a
//! volume. So a piece breaks off as a volume, whatever its parent is, and is
//! given meshes once it has rested, if it is near enough to gain by them. They
//! are made out of sight, a block at a time, and take the volume's place in a
//! frame that has them all, with those of the other bodies that are ready: each
//! such frame draws the shadow maps around it again. A body that moves again goes
//! back; one that is only woken where it lies, by a shot at the floor say, does
//! not.
//!
//! While volumes are off ([`VoxelBodyDrawings::draw_volumes`]) every body is
//! meshes, whatever was chosen for it.
//!
//! Only the drawing changes: the body, its pose and its physics are not touched.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use core_space::WorldPos;
use engine_spatial::{
    VoxelBodies, VoxelBody, VoxelBodyChild, VoxelBodyEdit, VoxelBodyId, VoxelBodyMotion,
    VoxelBodyPose,
};
use render_model::{
    InPlaceOf, RenderDiff, RenderHandle, RenderLayer, RenderMaterialDescriptor, Transform,
    MAX_VOLUME_CELLS,
};
use svc_mesh::{MeshError, SurfaceMeshOptions};

use crate::{
    voxel_body_mesh::{Meshes, VoxelBodyMeshReadout},
    voxel_volume::Volumes,
    VoxelBodyLook,
};

/// How a body is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum VoxelBodyDrawing {
    /// But for a body with a surface, or of more cells along an edge than a
    /// volume holds.
    #[default]
    Volume,
    Meshes,
    /// Whichever suits what it is doing ([`VoxelBodyDrawings::choose`]).
    Automatic,
}

/// How many calls in a row a body rests before it is given meshes. The solver
/// has seen it still for half a second by then; this waits for the neighbours
/// that will knock it again.
const RESTED_CALLS: u32 = 30;

/// How far a body has moved from where it lay before its meshes go, in cells.
/// The solver stirs what it wakes by thousandths of that. What has moved this
/// far is awake for long enough that a change pays, there and back.
const MOVED_CELLS: f64 = 0.01;

/// How many calls the meshes of a body that is ready wait for others.
const READY_CALLS: u32 = 15;

/// What a resting body gains by meshes, in microseconds of an RTX 3080 at
/// 1080p, for each time over it would fill the view from top to bottom: the
/// walk through its cells, less the triangles' pixels.
const VOLUME_WALK: f64 = 40.0;

/// What a mesh costs the CPU a frame at rest, in microseconds.
const RESTING_MESH: f64 = 2.0;

/// What a mesh costs the CPU a frame as it moves, shadows included, beyond a
/// volume.
const MOVING_MESH: f64 = 23.0;

/// How much of what the waiting meshes cost a frame as they move is spent on
/// making them volumes, beyond the time there is.
const RELIEF: f64 = 0.25;

/// Where a view is seen from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelBodyEye {
    pub position: WorldPos,
    /// The tangent of half its vertical angle.
    pub half_height: f64,
}

/// What the drawing of the bodies left to it depends on beside the bodies.
pub struct VoxelBodyConditions<'a> {
    /// The primary view's eye in the scene and in the backdrop. A body is taken
    /// to be near a missing one.
    pub scene: Option<VoxelBodyEye>,
    pub backdrop: Option<VoxelBodyEye>,
    /// Whether volumes show the catalog material of an id as meshes do, as in
    /// [`VoxelBodyDrawings::show`].
    pub by_volumes: &'a dyn Fn(&str) -> bool,
    /// Whether the solver has a loose body at rest. One it does not hold is.
    pub asleep: &'a dyn Fn(VoxelBodyId) -> bool,
    /// Whether there is time for another piece of work, a volume or the mesh of
    /// a block, with so much more than usual. The first is done without asking.
    pub more: &'a mut dyn FnMut(Duration) -> bool,
}

/// How a body newly shown stands in the scene.
pub(crate) struct Place {
    pub visible: bool,
    pub in_place_of: Option<InPlaceOf>,
}

/// A look, and the slots only meshes show as their materials are.
#[derive(Debug, Clone)]
struct SharedLook {
    look: Arc<VoxelBodyLook>,
    beyond_volumes: BTreeSet<u16>,
}

#[derive(Debug, Clone)]
struct Shown {
    choice: VoxelBodyDrawing,
    look: Arc<VoxelBodyLook>,
    visible: bool,
    /// Meshes are on the screen; else a volume is.
    meshed: bool,
    /// Meshes are being made to take the volume's place.
    building: bool,
    /// It has them all, still out of sight.
    ready: bool,
    /// It waits for its other drawing, or for the rest of it.
    waits: bool,
    /// It was placed since the last [`VoxelBodyDrawings::choose`].
    placed: bool,
    /// For how many of those calls in a row it has rested.
    rested: u32,
    /// Where it last rested, or was first shown.
    lay: VoxelBodyPose,
    /// Its support holds it where it is.
    stands: bool,
    /// Only meshes show it as it is, or at all.
    beyond_volumes: bool,
    /// The middle of its cells in its frame, and how far they reach from it.
    middle: [f64; 3],
    radius: f64,
}

impl Shown {
    /// Look at the body's cells again.
    fn measure(&mut self, body: &VoxelBody, beyond: &BTreeSet<u16>) {
        let state = body.state();
        self.stands = state.motion() == VoxelBodyMotion::Fixed;
        if let Some(solid) = state.occupied {
            let [min, max] = [solid.min, solid.max]
                .map(|corner| corner.to_array().map(|at| f64::from(at) * body.cell_size()));
            self.middle = std::array::from_fn(|axis| 0.5 * (min[axis] + max[axis]));
            let across: f64 = (0..3).map(|axis| (max[axis] - min[axis]).powi(2)).sum();
            self.radius = 0.5 * across.sqrt();
        }
        let has = |slot: Option<u16>| slot.is_some_and(|slot| beyond.contains(&slot));
        // A piece has its parent's palette, and not every value in it.
        let slot = |value: core_voxel::VoxelValue| value.material().map(|material| material.raw());
        self.beyond_volumes = !fits_a_volume(body)
            || (!beyond.is_empty()
                && (body.palette().values().iter()).any(|value| has(slot(*value)))
                && (body.solid().iter()).any(|cell| has(slot(body.value(cell)))));
    }

    /// Whether any of its cells has left where it lay.
    fn left(&self, body: &VoxelBody) -> bool {
        let (was, now) = (self.lay, body.pose());
        let apart = now.to_world(self.middle) - was.to_world(self.middle);
        let turned: f64 = (was.rotation.iter().zip(now.rotation))
            .map(|(was, now)| (now - was).powi(2))
            .sum();
        // Two unit quaternions are half as far apart as the angle between them.
        let moved = apart.length() + 2.0 * turned.sqrt() * self.radius;
        moved > MOVED_CELLS * body.cell_size()
    }

    /// How much of the view's height it fills, or 1 without a view.
    fn fills(&self, pose: VoxelBodyPose, eye: Option<VoxelBodyEye>) -> f64 {
        eye.map_or(1.0, |eye| {
            let far = (pose.to_world(self.middle) - eye.position).length();
            (self.radius / (eye.half_height * far.max(self.radius))).min(1.0)
        })
    }
}

/// Whether a volume shows the body: its walk ends at the sides of cells, not at
/// a surface, and it holds only so many cells along an edge.
fn fits_a_volume(body: &VoxelBody) -> bool {
    let dims = body.dims();
    !body.has_surface()
        && [dims.x(), dims.y(), dims.z()]
            .into_iter()
            .all(|edge| edge <= MAX_VOLUME_CELLS)
}

/// What [`VoxelBodyDrawings::choose`] did, beside the meshes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoxelBodyChoiceReadout {
    pub to_volumes: u32,
    pub to_meshes: u32,
    /// The bodies that wait for time.
    pub waiting: u32,
}

/// Retained voxel bodies.
///
/// A body is shown once ([`Self::show`]), then follows its edits
/// ([`Self::edit`]) and its pose ([`Self::place`]); its pieces show themselves
/// from the edit that made them. [`Self::choose`] and then [`Self::draw`] end a
/// round of changes.
#[derive(Debug, Clone)]
pub struct VoxelBodyDrawings {
    volumes: Volumes,
    meshes: Meshes,
    shown: BTreeMap<VoxelBodyId, Shown>,
    looks: Vec<SharedLook>,
    /// Whether a body may be a volume.
    draws_volumes: bool,
    /// For how many calls some body has been ready.
    ready_calls: u32,
}

impl VoxelBodyDrawings {
    /// `name` heads every volume's id, and differs from any other's in the
    /// scene. Meshes are of blocks `region_edge` cells long (at most
    /// [`svc_mesh::CUBE_REGION_MAX_EDGE`]), or of the whole body for one no
    /// longer than two. `options` gives their limits
    /// ([`svc_mesh::mesh_cube_region`]); the corner shade and the see-through
    /// slots are each look's.
    pub fn new(name: impl Into<String>, region_edge: u32, options: SurfaceMeshOptions) -> Self {
        Self {
            volumes: Volumes::new(name),
            meshes: Meshes::new(region_edge, options),
            shown: BTreeMap::new(),
            looks: Vec::new(),
            draws_volumes: true,
            ready_calls: 0,
        }
    }

    /// Whether a body may be a volume from here on: `voxel_volumes` of the
    /// renderer's settings in effect. Those that are the other way are changed
    /// over by [`Self::choose`].
    pub fn draw_volumes(&mut self, may: bool) {
        self.draws_volumes = may;
    }

    /// The node a shown body draws at.
    pub fn handle(&self, id: VoxelBodyId) -> Option<RenderHandle> {
        match self.shown.get(&id)?.meshed {
            true => self.meshes.handle(id),
            false => self.volumes.handle(id),
        }
    }

    /// Whether a shown body is drawn with meshes; else it is a volume.
    pub fn is_meshed(&self, id: VoxelBodyId) -> Option<bool> {
        self.shown.get(&id).map(|shown| shown.meshed)
    }

    /// Whether a body waits for its other drawing.
    pub fn waits(&self, id: VoxelBodyId) -> bool {
        self.shown.get(&id).is_some_and(|shown| shown.waits)
    }

    /// How many meshes a body is drawn with.
    pub fn mesh_count(&self, id: VoxelBodyId) -> usize {
        match self.is_meshed(id) {
            Some(true) => self.meshes.mesh_count(id),
            _ => 0,
        }
    }

    /// Show `body` as it now is; `in_place_of` what the last frame drew of it,
    /// if it drew it otherwise. `by_volumes` says of a catalog material, by its
    /// id, whether volumes show it as meshes do
    /// (`RenderMaterialDescriptor::volumes_show`).
    pub fn show(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        look: VoxelBodyLook,
        choice: VoxelBodyDrawing,
        in_place_of: Option<InPlaceOf>,
        by_volumes: impl Fn(&str) -> bool,
    ) -> Vec<RenderDiff> {
        let mut ops = self.release(id);
        let known = self.looks.iter().find(|shared| *shared.look == look);
        let look = known.map(|shared| shared.look.clone()).unwrap_or_else(|| {
            let look = Arc::new(look);
            self.looks.push(SharedLook {
                look: look.clone(),
                beyond_volumes: look.beyond_volumes(by_volumes),
            });
            look
        });
        let place = Place {
            visible: true,
            in_place_of,
        };
        self.create(id, body, look, choice, place, &mut ops);
        ops
    }

    fn create(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        look: Arc<VoxelBodyLook>,
        choice: VoxelBodyDrawing,
        place: Place,
        ops: &mut Vec<RenderDiff>,
    ) {
        let mut shown = Shown {
            choice,
            look,
            visible: place.visible,
            meshed: false,
            building: false,
            ready: false,
            waits: false,
            placed: false,
            rested: 0,
            lay: body.pose(),
            stands: false,
            beyond_volumes: false,
            middle: [0.0; 3],
            radius: 0.0,
        };
        shown.meshed = match choice {
            VoxelBodyDrawing::Volume => {
                shown.beyond_volumes = !fits_a_volume(body);
                shown.beyond_volumes || !self.draws_volumes
            }
            VoxelBodyDrawing::Meshes => true,
            VoxelBodyDrawing::Automatic => {
                shown.measure(body, self.beyond_volumes(&shown.look));
                shown.stands || shown.beyond_volumes || !self.draws_volumes
            }
        };
        self.put(id, body, &shown, place, ops);
        self.shown.insert(id, shown);
    }

    /// Give the scene a body's drawing.
    fn put(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        shown: &Shown,
        place: Place,
        ops: &mut Vec<RenderDiff>,
    ) {
        if shown.meshed {
            ops.push(self.meshes.show(id, body, &shown.look, place, false));
        } else {
            self.volumes.show(id, body, shown.look.clone(), place, ops);
        }
    }

    fn beyond_volumes(&self, look: &Arc<VoxelBodyLook>) -> &BTreeSet<u16> {
        let shared = (self.looks.iter()).find(|shared| Arc::ptr_eq(&shared.look, look));
        &shared.expect("a shown body's look is kept").beyond_volumes
    }

    /// Bring a shown body to where `edit` left it, and show the pieces that
    /// came off it. `bodies` is as committed, or later: what is read is each
    /// body as it now is.
    pub fn edit(&mut self, edit: &VoxelBodyEdit, bodies: &VoxelBodies) -> Vec<RenderDiff> {
        let mut ops = Vec::new();
        let (Some(mut shown), Some(node)) =
            (self.shown.get(&edit.body).cloned(), self.handle(edit.body))
        else {
            return ops;
        };
        // What was made for the cells it had is no use now.
        self.stop_building(edit.body, &mut shown, &mut ops);
        shown.rested = 0;
        let was_meshed = shown.meshed;
        let left = bodies.get(edit.body);
        if let Some(body) = left {
            let automatic = shown.choice == VoxelBodyDrawing::Automatic;
            if automatic {
                shown.measure(body, self.beyond_volumes(&shown.look));
            }
            // One that comes loose, or was, is about to move: it is given no
            // meshes for the cells it has left.
            if automatic
                && shown.meshed
                && !shown.stands
                && !shown.beyond_volumes
                && self.draws_volumes
            {
                shown.meshed = false;
                let place = Place {
                    visible: shown.visible,
                    in_place_of: Some(InPlaceOf::Node {
                        node,
                        offset: [0.0; 3],
                    }),
                };
                self.put(edit.body, body, &shown, place, &mut ops);
            } else if shown.meshed {
                self.meshes.edit(edit);
            } else {
                ops.extend(self.volumes.edit(edit, body));
            }
        }
        for child in &edit.children {
            if let Some(body) = bodies.get(child.id) {
                let place = Place {
                    visible: shown.visible,
                    in_place_of: Some(broke_off(node, child, body)),
                };
                let look = shown.look.clone();
                self.create(child.id, body, look, shown.choice, place, &mut ops);
            }
        }
        // After its pieces, which are placed by where it was.
        if left.is_none() {
            ops.extend(self.release(edit.body));
        } else {
            if was_meshed && !shown.meshed {
                ops.extend(self.meshes.release(edit.body));
            }
            self.shown.insert(edit.body, shown);
        }
        ops
    }

    fn stop_building(&mut self, id: VoxelBodyId, shown: &mut Shown, ops: &mut Vec<RenderDiff>) {
        shown.ready = false;
        if std::mem::take(&mut shown.building) {
            ops.extend(self.meshes.release(id));
        }
    }

    /// Move a shown body to its pose, with the meshes being made for it.
    pub fn place(
        &mut self,
        id: VoxelBodyId,
        pose: VoxelBodyPose,
    ) -> impl Iterator<Item = RenderDiff> {
        let building = self.shown.get_mut(&id).is_some_and(|shown| {
            shown.placed = true;
            shown.building
        });
        let unseen = building.then(|| self.meshes.handle(id)).flatten();
        let nodes = self.handle(id).into_iter().chain(unseen);
        nodes.map(move |handle| RenderDiff::Update {
            handle,
            transform: Some(transform(pose)),
            material: None,
            visible: None,
            metadata: None,
        })
    }

    pub fn set_visible(&mut self, id: VoxelBodyId, visible: bool) -> Option<RenderDiff> {
        self.shown.get_mut(&id)?.visible = visible;
        Some(RenderDiff::Update {
            handle: self.handle(id)?,
            transform: None,
            material: None,
            visible: Some(visible),
            metadata: None,
        })
    }

    /// Take a body out of the scene.
    pub fn release(&mut self, id: VoxelBodyId) -> Vec<RenderDiff> {
        self.shown.remove(&id);
        let mut ops = self.volumes.release(id);
        ops.extend(self.meshes.release(id));
        ops
    }

    /// Change how the bodies left to it are drawn, and a [`VoxelBodyDrawing::Volume`]
    /// as volumes go off or on, as far as there is time: once
    /// a frame, after the frame's edits and moves. Those that gain most come
    /// first, a body half done before them. A volume that no longer shows its
    /// body as it is gives way in this call, time or not.
    pub fn choose<'m>(
        &mut self,
        bodies: &VoxelBodies,
        material: impl Fn(&str) -> Option<&'m RenderMaterialDescriptor>,
        conditions: VoxelBodyConditions<'_>,
        ops: &mut Vec<RenderDiff>,
        meshed: &mut VoxelBodyMeshReadout,
    ) -> Result<VoxelBodyChoiceReadout, MeshError> {
        self.read_materials(bodies, conditions.by_volumes);
        let (mut moving, mut resting) = (Vec::new(), Vec::new());
        for (&id, shown) in &mut self.shown {
            if shown.choice == VoxelBodyDrawing::Meshes {
                continue;
            }
            let automatic = shown.choice == VoxelBodyDrawing::Automatic;
            let placed = std::mem::take(&mut shown.placed);
            let rests = !placed && (shown.stands || (conditions.asleep)(id));
            shown.rested = match rests {
                true => shown.rested.saturating_add(1),
                false => 0,
            };
            shown.waits = false;
            let only_meshes = shown.beyond_volumes || !self.draws_volumes;
            let Some(body) = bodies.get(id) else {
                continue;
            };
            if rests {
                shown.lay = body.pose();
            }
            let stays = only_meshes || (automatic && (rests || !shown.left(body)));
            if shown.building && !stays {
                (shown.building, shown.ready) = (false, false);
                ops.extend(self.meshes.release(id));
            }
            if !shown.visible {
                continue;
            }
            if shown.meshed {
                if !stays {
                    shown.waits = true;
                    moving.push((MOVING_MESH * self.meshes.mesh_count(id) as f64, id));
                }
                continue;
            }
            let gain = if shown.beyond_volumes {
                f64::INFINITY
            } else if only_meshes || shown.building {
                f64::MAX
            } else if automatic && shown.rested >= RESTED_CALLS {
                let eye = match shown.look.layer {
                    RenderLayer::Backdrop => conditions.backdrop,
                    _ => conditions.scene,
                };
                VOLUME_WALK * shown.fills(body.pose(), eye).powi(2) - RESTING_MESH
            } else {
                continue;
            };
            if gain > 0.0 || shown.stands {
                shown.waits = true;
                resting.extend((!shown.ready).then_some((gain, id)));
            }
        }
        let mut readout = VoxelBodyChoiceReadout::default();
        let mut first = true;
        moving.sort_by(|a, b| b.0.total_cmp(&a.0));
        let cost: f64 = moving.iter().map(|(cost, _)| cost).sum();
        let relief = Duration::from_secs_f64(1e-6 * RELIEF * cost);
        for (_, id) in moving {
            if !std::mem::take(&mut first) && !(conditions.more)(relief) {
                break;
            }
            let node = self.meshes.handle(id).expect("a meshed body's node");
            let (Some(body), Some(shown)) = (bodies.get(id), self.shown.get_mut(&id)) else {
                continue;
            };
            let place = in_place_of(node);
            (self.volumes).show(id, body, shown.look.clone(), place, ops);
            ops.extend(self.meshes.release(id));
            (shown.meshed, shown.waits) = (false, false);
            readout.to_volumes += 1;
        }
        resting.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut unready = resting.len();
        for (gain, id) in resting {
            let at_once = gain == f64::INFINITY;
            let free = std::mem::take(&mut first) || at_once;
            if !free && !(conditions.more)(Duration::ZERO) {
                break;
            }
            let node = self.volumes.handle(id).expect("a volume's node");
            let (Some(body), Some(shown)) = (bodies.get(id), self.shown.get_mut(&id)) else {
                continue;
            };
            if !std::mem::replace(&mut shown.building, true) {
                let place = in_place_of(node);
                ops.push(self.meshes.show(id, body, &shown.look, place, true));
            }
            let more = &mut || at_once || (conditions.more)(Duration::ZERO);
            shown.ready = (self.meshes).build(id, body, &material, ops, meshed, more)?;
            if !shown.ready {
                break;
            }
            unready -= 1;
        }
        self.reveal(unready > 0, ops, &mut readout);
        let waiting = self.shown.values().filter(|shown| shown.waits);
        readout.waiting = waiting.count() as u32;
        Ok(readout)
    }

    /// Put the meshes that are ready in their volumes' places, all at once,
    /// unless there are `others` worth waiting for.
    fn reveal(
        &mut self,
        others: bool,
        ops: &mut Vec<RenderDiff>,
        readout: &mut VoxelBodyChoiceReadout,
    ) {
        let ready = (self.shown.iter_mut()).filter(|(_, shown)| shown.ready && shown.visible);
        let ready: Vec<_> = ready.collect();
        // A volume that does not show its body as it is goes at once.
        let wrong = |shown: &Shown| shown.beyond_volumes || !self.draws_volumes;
        self.ready_calls = match ready.is_empty() {
            true => 0,
            false => self.ready_calls + 1,
        };
        if others && self.ready_calls < READY_CALLS && !ready.iter().any(|(_, shown)| wrong(shown))
        {
            return;
        }
        self.ready_calls = 0;
        for (&id, shown) in ready {
            ops.extend(self.meshes.reveal(id));
            ops.extend(self.volumes.release(id));
            (shown.building, shown.ready) = (false, false);
            (shown.meshed, shown.waits) = (true, false);
            readout.to_meshes += 1;
        }
    }

    /// Find out again which slots only meshes show, and whose bodies have them.
    fn read_materials(&mut self, bodies: &VoxelBodies, by_volumes: &dyn Fn(&str) -> bool) {
        self.looks
            .retain(|shared| Arc::strong_count(&shared.look) > 1);
        for shared in &mut self.looks {
            let now = shared.look.beyond_volumes(by_volumes);
            if shared.beyond_volumes == now {
                continue;
            }
            shared.beyond_volumes = now;
            let automatic = (self.shown.iter_mut()).filter(|(_, shown)| {
                shown.choice == VoxelBodyDrawing::Automatic
                    && Arc::ptr_eq(&shown.look, &shared.look)
            });
            for (&id, shown) in automatic {
                if let Some(body) = bodies.get(id) {
                    shown.measure(body, &shared.beyond_volumes);
                }
            }
        }
    }

    /// Mesh the blocks that changed since the last call, from `bodies` as they
    /// now are. `material` gives a catalog material by its id: its tile repeat
    /// places the textures, and one that changed meshes its bodies again.
    pub fn draw<'m>(
        &mut self,
        bodies: &VoxelBodies,
        material: impl Fn(&str) -> Option<&'m RenderMaterialDescriptor>,
    ) -> Result<(Vec<RenderDiff>, VoxelBodyMeshReadout), MeshError> {
        let (mut ops, mut readout) = (Vec::new(), VoxelBodyMeshReadout::default());
        (self.meshes).draw(bodies, &material, &mut ops, &mut readout)?;
        Ok((ops, readout))
    }
}

/// Where a body's other drawing stands: where the one at `node` does.
fn in_place_of(node: RenderHandle) -> Place {
    Place {
        visible: true,
        in_place_of: Some(InPlaceOf::Node {
            node,
            offset: [0.0; 3],
        }),
    }
}

/// Where a piece was in the body it broke off, which draws at `node`.
fn broke_off(node: RenderHandle, child: &VoxelBodyChild, piece: &VoxelBody) -> InPlaceOf {
    let metres = |cells| (f64::from(cells) * piece.cell_size()) as f32;
    InPlaceOf::Node {
        node,
        offset: child.offset.to_array().map(metres),
    }
}

pub(crate) fn transform(pose: VoxelBodyPose) -> Transform {
    let at = pose.translation;
    Transform {
        translation: [at.x as f32, at.y as f32, at.z as f32],
        rotation: pose.rotation.map(|part| part as f32),
        ..Transform::IDENTITY
    }
}
