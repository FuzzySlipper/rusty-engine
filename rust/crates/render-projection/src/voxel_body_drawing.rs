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
//! A body near the viewer whose materials have relief ([`VoxelBodyLook::relief`])
//! shows it either way. Threads make it: a piece that breaks off has it in its
//! first frame, or if there are many a little later, and a body that comes near
//! goes on as it is until it is ready.
//!
//! Only the drawing changes: the body, its pose and its physics are not touched.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use core_space::WorldPos;
use engine_spatial::{
    Asked, ReliefWork, VoxelBodies, VoxelBody, VoxelBodyChild, VoxelBodyEdit, VoxelBodyId,
    VoxelBodyMotion, VoxelBodyPose,
};
use render_model::{
    InPlaceOf, RenderDiff, RenderHandle, RenderLayer, RenderMaterialDescriptor, Transform,
    VolumeBox, MAX_VOLUME_CELLS,
};
use svc_mesh::{MeshError, SurfaceMeshOptions};

use crate::{
    voxel_body_mesh::{Blocks, Meshes, SharedMesh, VoxelBodyMeshReadout},
    voxel_volume::{carve, carve_regions, may_be_carved, Carved, Volumes},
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

/// How long a frame waits for the relief of what broke in it.
const RELIEF_WAITS: Duration = Duration::from_millis(2);

/// How many cells of bodies newly shown with meshes have their relief meshed at
/// once in a frame.
const RELIEF_AT_ONCE: u64 = 40 * 1000;

/// How much farther than where it gets its relief a body keeps it.
const KEEPS_RELIEF: f64 = 1.15;

/// What comes of `nodes` shows the same cells with relief or without: the
/// light baked around them stays.
fn another_detail(nodes: Vec<RenderHandle>) -> RenderDiff {
    RenderDiff::ChangeDetail {
        handles: nodes,
        coarse: Vec::new(),
    }
}

/// Where a view is seen from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelBodyEye {
    pub position: WorldPos,
    /// The tangent of half its vertical angle.
    pub half_height: f64,
    /// From how far away cells have their relief, in cells' edges; 0 for none.
    pub relief: f64,
    /// It sees what is far away as large as what is near: cells have their
    /// relief wherever they are if they have it a metre away.
    pub orthographic: bool,
}

/// The primary view's eye in the scene and in the backdrop.
#[derive(Debug, Clone, Copy, Default)]
struct Eyes {
    scene: Option<VoxelBodyEye>,
    backdrop: Option<VoxelBodyEye>,
}

impl Eyes {
    fn on(&self, layer: RenderLayer) -> Option<VoxelBodyEye> {
        match layer {
            RenderLayer::Backdrop => self.backdrop,
            _ => self.scene,
        }
    }
}

/// What a thread made of a body.
#[derive(Debug)]
enum Made {
    Volume(Carved),
    VolumeRegions {
        gen: u64,
        regions: Vec<(VolumeBox, Vec<core_voxel::VoxelValue>)>,
    },
    Meshes(Blocks),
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

#[derive(Debug)]
struct Shown {
    choice: VoxelBodyDrawing,
    look: Arc<VoxelBodyLook>,
    visible: bool,
    /// Meshes are on the screen; else a volume is.
    meshed: bool,
    /// What is on the screen has relief.
    relief: bool,
    /// Meshes are being made to take its place, with relief or without.
    building: Option<bool>,
    /// The relief a thread is making for it.
    asked: Option<Asked>,
    /// Its cells may show relief.
    may_have_relief: bool,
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
    /// Look at how the body stands again.
    fn measure(&mut self, body: &VoxelBody) {
        let state = body.state();
        self.stands = state.motion() == VoxelBodyMotion::Fixed;
        if let Some(solid) = state.occupied {
            let [min, max] = [solid.min, solid.max]
                .map(|corner| corner.to_array().map(|at| f64::from(at) * body.cell_size()));
            self.middle = std::array::from_fn(|axis| 0.5 * (min[axis] + max[axis]));
            let across: f64 = (0..3).map(|axis| (max[axis] - min[axis]).powi(2)).sum();
            self.radius = 0.5 * across.sqrt();
        }
        let relief = self.look.relief.as_ref();
        self.may_have_relief =
            !body.has_surface() && relief.is_some_and(|reliefs| reliefs.may_show_on(body.cells()));
    }

    /// Look at what its cells are again.
    fn read(&mut self, body: &VoxelBody, beyond: &BTreeSet<u16>) {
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

    /// Whether it is near enough to `eyes` for its relief.
    fn wants_relief(&self, body: &VoxelBody, eyes: &Eyes) -> bool {
        if !self.may_have_relief || !self.visible {
            return false;
        }
        eyes.on(self.look.layer).is_some_and(|eye| {
            let has = self.relief || self.building == Some(true);
            let up_to = eye.relief * body.cell_size() * if has { KEEPS_RELIEF } else { 1.0 };
            let far = (body.pose().to_world(self.middle) - eye.position).length();
            match eye.orthographic {
                true => up_to >= 1.0,
                false => up_to > 0.0 && far - self.radius < up_to,
            }
        })
    }

    /// How much of the view's height it fills, or 1 without a view.
    fn fills(&self, pose: VoxelBodyPose, eye: Option<VoxelBodyEye>) -> f64 {
        eye.map_or(1.0, |eye| {
            let far = (pose.to_world(self.middle) - eye.position).length();
            (self.radius / (eye.half_height * far.max(self.radius))).min(1.0)
        })
    }
}

/// Whether a volume shows the body: its walk ends at the sides of whole cells,
/// not at a surface or a slope, and it holds only so many cells along an edge.
fn fits_a_volume(body: &VoxelBody) -> bool {
    let dims = body.dims();
    let is_cut = |value: core_voxel::VoxelValue| value.state().is_cut();
    // A piece has its parent's palette, and not every value in it.
    let has_slopes = (body.palette().values().iter()).any(|value| is_cut(*value))
        && (body.solid().iter()).any(|cell| is_cut(body.value(cell)));
    !body.has_surface()
        && !has_slopes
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
#[derive(Debug)]
pub struct VoxelBodyDrawings {
    volumes: Volumes,
    meshes: Meshes,
    shown: BTreeMap<VoxelBodyId, Shown>,
    looks: Vec<SharedLook>,
    /// Whether a body may be a volume.
    draws_volumes: bool,
    /// For how many calls some body has been ready.
    ready_calls: u32,
    eyes: Eyes,
    relief: ReliefWork<(VoxelBodyId, Made)>,
    /// The bodies that broke since the last call.
    broke: BTreeSet<VoxelBodyId>,
    /// How many cells may still be meshed with relief at once.
    at_once: u64,
}

impl VoxelBodyDrawings {
    /// `name` heads the id of every volume and shared mesh, and differs from any other's in the
    /// scene. Meshes are of blocks `region_edge` cells long (at most
    /// [`svc_mesh::CUBE_REGION_MAX_EDGE`]), or of the whole body for one no
    /// longer than two. `options` gives their limits
    /// ([`svc_mesh::mesh_cube_region`]); the corner shade and the see-through
    /// slots are each look's.
    pub fn new(name: impl Into<String>, region_edge: u32, options: SurfaceMeshOptions) -> Self {
        let name = name.into();
        Self {
            meshes: Meshes::new(name.clone(), region_edge, options),
            volumes: Volumes::new(name),
            shown: BTreeMap::new(),
            looks: Vec::new(),
            draws_volumes: true,
            ready_calls: 0,
            eyes: Eyes::default(),
            relief: ReliefWork::default(),
            broke: BTreeSet::new(),
            at_once: RELIEF_AT_ONCE,
        }
    }

    /// Where the frame is seen from, for what is shown from here on.
    pub fn see_from(&mut self, scene: Option<VoxelBodyEye>, backdrop: Option<VoxelBodyEye>) {
        self.eyes = Eyes { scene, backdrop };
    }

    /// Whether a body may be a volume from here on: `voxel_volumes` of the
    /// renderer's settings in effect. Those that are the other way are changed
    /// over by [`Self::choose`].
    pub fn draw_volumes(&mut self, may: bool) {
        self.draws_volumes = may;
    }

    /// The node a shown body draws at.
    pub fn handle(&self, id: VoxelBodyId) -> Option<RenderHandle> {
        let shown = self.shown.get(&id)?;
        match shown.meshed {
            true => self.meshes.handle((id, shown.relief)),
            false => self.volumes.handle(id),
        }
    }

    /// Whether a shown body is drawn with its relief.
    pub fn has_relief(&self, id: VoxelBodyId) -> bool {
        self.shown.get(&id).is_some_and(|shown| shown.relief)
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
        match self.shown.get(&id) {
            Some(shown) if shown.meshed => self.meshes.mesh_count((id, shown.relief)),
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
            relief: false,
            building: None,
            asked: None,
            may_have_relief: false,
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
        let automatic = choice == VoxelBodyDrawing::Automatic;
        if automatic || shown.look.relief.is_some() {
            shown.measure(body);
        }
        shown.meshed = match choice {
            VoxelBodyDrawing::Volume => {
                shown.beyond_volumes = !fits_a_volume(body);
                shown.beyond_volumes || !self.draws_volumes
            }
            VoxelBodyDrawing::Meshes => true,
            VoxelBodyDrawing::Automatic => {
                shown.read(body, self.beyond_volumes(&shown.look));
                // An object as its kind is stands somewhere until it is moved.
                let still = shown.stands || body.kind().is_some();
                still || shown.beyond_volumes || !self.draws_volumes
            }
        };
        if shown.meshed && shown.wants_relief(body, &self.eyes) {
            let cells = match self.meshes.shared_mesh(body, &shown.look, true) {
                SharedMesh::None => body.dims().volume(),
                SharedMesh::Building => u64::MAX,
                SharedMesh::There => 0,
            };
            shown.relief = cells <= self.at_once;
            self.at_once -= if shown.relief { cells } else { 0 };
        }
        self.put(id, body, &shown, place, ops);
        self.break_into(id, body, &mut shown);
        self.shown.insert(id, shown);
    }

    /// A volume that is new, or changed so far that it lost its relief, has it
    /// made before all else.
    fn break_into(&mut self, id: VoxelBodyId, body: &VoxelBody, shown: &mut Shown) {
        if !shown.meshed
            && !self.volumes.is_carved(id)
            && may_be_carved(body)
            && shown.wants_relief(body, &self.eyes)
        {
            shown.asked = Some(self.ask_carved(id, body, shown, true));
            self.broke.insert(id);
        }
    }

    fn ask_carved(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        shown: &Shown,
        urgent: bool,
    ) -> Asked {
        let (cells, look) = (Arc::clone(body.cells()), Arc::clone(&shown.look));
        let address = body.texture_origin().to_array();
        self.relief.ask(urgent, move || {
            let reliefs = look.relief.as_deref().expect("its relief is wanted");
            (id, Made::Volume(carve(&cells, address, &look, reliefs)))
        })
    }

    fn ask_carved_regions(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        shown: &Shown,
        gen: u64,
        regions: Vec<VolumeBox>,
    ) -> Asked {
        let (cells, look) = (Arc::clone(body.cells()), Arc::clone(&shown.look));
        let address = body.texture_origin().to_array();
        self.relief.ask(true, move || {
            let reliefs = look.relief.as_deref().expect("its relief is wanted");
            let regions = carve_regions(&cells, &regions, address, &look, reliefs);
            (id, Made::VolumeRegions { gen, regions })
        })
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
            let id = (id, shown.relief);
            ops.push(self.meshes.show(id, body, &shown.look, place, false));
        } else {
            self.volumes
                .show(id, body, shown.look.clone(), place, None, ops);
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
        let node = self.handle(edit.body);
        let (Some(node), Some(mut shown)) = (node, self.shown.remove(&edit.body)) else {
            return ops;
        };
        // What was made for the cells it had is no use now.
        self.stop_building(edit.body, &mut shown, &mut ops);
        shown.rested = 0;
        let was = (edit.body, shown.relief);
        let was_meshed = shown.meshed;
        let left = bodies.get(edit.body);
        if let Some(body) = left {
            let automatic = shown.choice == VoxelBodyDrawing::Automatic;
            if automatic || shown.look.relief.is_some() {
                shown.measure(body);
            }
            if automatic {
                shown.read(body, self.beyond_volumes(&shown.look));
            }
            // One that comes loose, or was, is about to move: it is given no
            // meshes for the cells it has left.
            if automatic
                && shown.meshed
                && !shown.stands
                && !shown.beyond_volumes
                && self.draws_volumes
            {
                (shown.meshed, shown.relief) = (false, false);
                let place = Place {
                    visible: shown.visible,
                    in_place_of: Some(InPlaceOf::Node {
                        node,
                        offset: [0.0; 3],
                    }),
                };
                self.put(edit.body, body, &shown, place, &mut ops);
            } else if shown.meshed {
                self.meshes.edit(edit, body, &mut ops);
            } else {
                ops.extend(self.volumes.edit(edit, body));
                shown.relief = self.volumes.is_carved(edit.body);
                if let Some((gen, regions)) = self.volumes.pending_carve(edit.body) {
                    shown.asked =
                        Some(self.ask_carved_regions(edit.body, body, &shown, gen, regions));
                    self.broke.insert(edit.body);
                }
            }
            self.break_into(edit.body, body, &mut shown);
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
                ops.extend(self.meshes.release(was));
            }
            self.shown.insert(edit.body, shown);
        }
        ops
    }

    fn stop_building(&mut self, id: VoxelBodyId, shown: &mut Shown, ops: &mut Vec<RenderDiff>) {
        (shown.ready, shown.asked) = (false, None);
        if let Some(relief) = shown.building.take() {
            ops.extend(self.meshes.release((id, relief)));
        }
    }

    /// Move a shown body to its pose, with the meshes being made for it.
    pub fn place(
        &mut self,
        id: VoxelBodyId,
        pose: VoxelBodyPose,
    ) -> impl Iterator<Item = RenderDiff> {
        let building = self.shown.get_mut(&id).and_then(|shown| {
            shown.placed = true;
            shown.building
        });
        let unseen = building.and_then(|relief| self.meshes.handle((id, relief)));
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
        for relief in [false, true] {
            ops.extend(self.meshes.release((id, relief)));
        }
        ops
    }

    /// Take in what the threads made, waiting a little for what just broke.
    /// Returns the volumes of bodies that are meshes yet.
    fn take_in(
        &mut self,
        bodies: &VoxelBodies,
        ops: &mut Vec<RenderDiff>,
    ) -> Result<BTreeMap<VoxelBodyId, Carved>, MeshError> {
        let broke = std::mem::take(&mut self.broke);
        let first = (broke.iter()).filter_map(|id| self.shown.get(id)?.asked.as_ref());
        let mut volumes = BTreeMap::new();
        for (job, (id, made)) in self.relief.take_in(first, RELIEF_WAITS) {
            let shown = self.shown.get_mut(&id);
            let shown = shown.filter(|shown| shown.asked.as_ref().is_some_and(|own| own.is(job)));
            let (Some(shown), Some(body)) = (shown, bodies.get(id)) else {
                continue;
            };
            shown.asked = None;
            match made {
                Made::Meshes(blocks) => self.meshes.give((id, true), blocks)?,
                Made::Volume(carved) if shown.meshed => {
                    volumes.insert(id, carved);
                }
                Made::Volume(carved) => {
                    if !broke.contains(&id) {
                        ops.push(another_detail(
                            self.volumes.handle(id).into_iter().collect(),
                        ));
                    }
                    ops.extend(self.volumes.carve(id, body, carved));
                    shown.relief = true;
                }
                Made::VolumeRegions { gen, regions } if !shown.meshed => {
                    ops.extend(self.volumes.apply_carved_regions(id, gen, body, regions));
                }
                Made::VolumeRegions { .. } => {}
            }
        }
        Ok(volumes)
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
        self.see_from(conditions.scene, conditions.backdrop);
        self.at_once = RELIEF_AT_ONCE;
        let mut carved = self.take_in(bodies, ops)?;
        let (mut moving, mut resting) = (Vec::new(), Vec::new());
        // The volumes that come within reach of their relief, or leave it.
        let mut nearing = Vec::new();
        // Carved volumes whose pending async region re-carve has no active job
        // (for example after an interrupted transition to resting meshes).
        let mut pending_carves = Vec::new();
        for (&id, shown) in &mut self.shown {
            let only_ever_meshes = shown.choice == VoxelBodyDrawing::Meshes;
            if only_ever_meshes && !shown.may_have_relief {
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
            let only_meshes = only_ever_meshes || shown.beyond_volumes || !self.draws_volumes;
            let Some(body) = bodies.get(id) else {
                continue;
            };
            if rests {
                shown.lay = body.pose();
            }
            let wanted = shown.wants_relief(body, &self.eyes);
            let stays = only_meshes || (automatic && (rests || !shown.left(body)));
            // A body its meshes show as they should be needs no others.
            let needs = match shown.meshed {
                true => shown.relief != wanted,
                false => true,
            };
            if let Some(relief) = shown.building.filter(|_| !stays || !needs) {
                (shown.building, shown.ready, shown.asked) = (None, false, None);
                ops.extend(self.meshes.release((id, relief)));
            }
            if !shown.visible {
                continue;
            }
            if shown.meshed {
                if !stays {
                    shown.waits = true;
                    let cost = MOVING_MESH * self.meshes.mesh_count((id, shown.relief)) as f64;
                    moving.push((cost, wanted && may_be_carved(body), id));
                } else if needs {
                    shown.waits = true;
                    let fills = shown.fills(body.pose(), self.eyes.on(shown.look.layer));
                    let gain = match shown.building {
                        Some(_) => f64::MAX,
                        None => VOLUME_WALK * fills.powi(2),
                    };
                    resting.extend((!shown.ready).then_some((gain, wanted, id)));
                } else {
                    shown.asked = None;
                }
                continue;
            }
            let gain = if shown.beyond_volumes {
                f64::INFINITY
            } else if only_meshes || shown.building.is_some() {
                f64::MAX
            } else if automatic && shown.rested >= RESTED_CALLS {
                let eye = self.eyes.on(shown.look.layer);
                let walk = VOLUME_WALK * shown.fills(body.pose(), eye).powi(2);
                // One as its kind is goes back to the mesh the others have.
                walk - if body.kind().is_some() {
                    0.0
                } else {
                    RESTING_MESH
                }
            } else {
                0.0
            };
            if gain > 0.0 || (shown.stands && automatic) {
                shown.waits = true;
                resting.extend((!shown.ready).then_some((gain, wanted, id)));
            } else if shown.relief != (wanted && may_be_carved(body)) {
                nearing.push((id, !shown.relief));
            } else if let Some((gen, regions)) = self.volumes.pending_carve(id) {
                if shown.asked.is_none() {
                    pending_carves.push((id, gen, regions));
                }
            } else {
                shown.asked = None;
            }
        }
        for (id, relief) in nearing {
            let (Some(body), Some(mut shown)) = (bodies.get(id), self.shown.remove(&id)) else {
                continue;
            };
            if !relief {
                ops.push(another_detail(
                    self.volumes.handle(id).into_iter().collect(),
                ));
                ops.extend(self.volumes.smooth(id, body));
                (shown.relief, shown.asked) = (false, None);
            } else if shown.asked.is_none() {
                shown.asked = Some(self.ask_carved(id, body, &shown, false));
            }
            self.shown.insert(id, shown);
        }
        for (id, gen, regions) in pending_carves {
            let (Some(body), Some(mut shown)) = (bodies.get(id), self.shown.remove(&id)) else {
                continue;
            };
            if shown.asked.is_none() {
                shown.asked = Some(self.ask_carved_regions(id, body, &shown, gen, regions));
            }
            self.shown.insert(id, shown);
        }
        let mut readout = VoxelBodyChoiceReadout::default();
        let mut first = true;
        moving.sort_by(|a, b| b.0.total_cmp(&a.0));
        let cost: f64 = moving.iter().map(|(cost, ..)| cost).sum();
        let relief = Duration::from_secs_f64(1e-6 * RELIEF * cost);
        for (_, wanted, id) in moving {
            let Some(body) = bodies.get(id) else {
                continue;
            };
            let halves = carved.remove(&id);
            if wanted && halves.is_none() {
                // It goes on as meshes until its volume is made.
                if let Some(mut shown) = self.shown.remove(&id) {
                    if shown.asked.is_none() {
                        shown.asked = Some(self.ask_carved(id, body, &shown, true));
                    }
                    self.shown.insert(id, shown);
                }
                continue;
            }
            if !std::mem::take(&mut first) && halves.is_none() && !(conditions.more)(relief) {
                break;
            }
            let node = self.handle(id).expect("a meshed body's node");
            let Some(shown) = self.shown.get_mut(&id) else {
                continue;
            };
            // Its meshes, which show the same cells, draw until the volume's
            // shaders are made.
            let place = Place {
                visible: true,
                in_place_of: Some(InPlaceOf::Drawing { node }),
            };
            let was = (id, std::mem::replace(&mut shown.relief, halves.is_some()));
            (self.volumes).show(id, body, shown.look.clone(), place, halves, ops);
            ops.extend(self.meshes.release(was));
            (shown.meshed, shown.waits) = (false, false);
            readout.to_volumes += 1;
        }
        resting.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut unready = resting.len();
        for (gain, wanted, id) in resting {
            let at_once = gain == f64::INFINITY;
            let free = std::mem::take(&mut first) || at_once;
            if !free && !(conditions.more)(Duration::ZERO) {
                break;
            }
            let node = self.handle(id).expect("a shown body's node");
            let (Some(body), Some(shown)) = (bodies.get(id), self.shown.get_mut(&id)) else {
                continue;
            };
            // What must be meshes in this call has no time for relief.
            let relief = shown.building.unwrap_or(wanted && !at_once);
            if shown.building.is_none() {
                let shared = self.meshes.shared_mesh(body, &shown.look, relief);
                if relief && shared == SharedMesh::Building {
                    continue;
                }
                shown.building = Some(relief);
                let place = in_place_of(node);
                let drawing = (id, relief);
                ops.push(self.meshes.show(drawing, body, &shown.look, place, true));
                shown.asked = (relief && shared == SharedMesh::None).then(|| {
                    let mesher = self.meshes.mesher(drawing, body);
                    (self.relief).ask(false, move || (id, Made::Meshes(mesher.blocks())))
                });
            }
            if shown.asked.is_some() {
                continue;
            }
            let more = &mut || at_once || (conditions.more)(Duration::ZERO);
            shown.ready = (self.meshes).build((id, relief), body, &material, ops, meshed, more)?;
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

    /// Put the meshes that are ready in place of what the bodies were drawn as,
    /// all at once, unless there are `others` worth waiting for.
    fn reveal(
        &mut self,
        others: bool,
        ops: &mut Vec<RenderDiff>,
        readout: &mut VoxelBodyChoiceReadout,
    ) {
        let ready = (self.shown.iter_mut()).filter(|(_, shown)| shown.ready && shown.visible);
        let ready: Vec<_> = ready.collect();
        // A volume that does not show its body as it is goes at once.
        let wrong = |shown: &Shown| !shown.meshed && (shown.beyond_volumes || !self.draws_volumes);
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
            let relief = shown.building.take().expect("it was built");
            if shown.meshed {
                let nodes = [false, true].map(|relief| self.meshes.nodes((id, relief)));
                ops.push(another_detail(nodes.into_iter().flatten().collect()));
            }
            ops.extend(self.meshes.reveal((id, relief)));
            if shown.meshed {
                ops.extend(self.meshes.release((id, shown.relief)));
            } else {
                ops.extend(self.volumes.release(id));
            }
            (shown.ready, shown.waits) = (false, false);
            (shown.meshed, shown.relief) = (true, relief);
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
                    shown.read(body, &shared.beyond_volumes);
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
