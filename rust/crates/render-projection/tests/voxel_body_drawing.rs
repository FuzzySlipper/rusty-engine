//! Voxel bodies whose drawing is left to the Engine: which way each is drawn,
//! and that a body is on the screen once, as it is, through every change.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use core_space::{ChunkDims, LocalVoxelCoord, WorldPos};
use core_voxel::{VoxelShape, VoxelState, VoxelValue};
use engine_spatial::{
    SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyId, VoxelBodyKind, VoxelBodyPlan,
    VoxelBodyPose,
};
use render_model::{
    InPlaceOf, MaterialAlphaModeDescriptor, MaterialShaderDescriptor, MeshPayloadDescriptor,
    RenderDiff, RenderHandle, RenderMaterialDescriptor, Transform, VoxelVolume, MAX_VOLUME_CELLS,
};
use render_projection::{
    VoxelBodyConditions, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyEye, VoxelBodyLook,
    VoxelBodyMeshReadout,
};

use svc_mesh::{CubeRelief, Reliefs};

const STONE: u16 = 1;
const GLASS: u16 = 2;
const CELL: f64 = 0.1;
const EDGE: u32 = 8;
/// Calls enough for a body to be known at rest, or on the move.
const LONG: u32 = 60;

#[derive(Default)]
struct Node {
    transform: Transform,
    visible: bool,
    volume: Option<String>,
    parent: Option<RenderHandle>,
    mesh: Option<MeshPayloadDescriptor>,
    asset: Option<String>,
}

/// What the renderer holds.
#[derive(Default)]
struct Retained {
    meshes: BTreeMap<String, MeshPayloadDescriptor>,
    nodes: BTreeMap<RenderHandle, Node>,
    volumes: BTreeMap<String, VoxelVolume>,
}

impl Retained {
    fn apply(&mut self, ops: &[RenderDiff]) {
        for op in ops {
            match op.clone() {
                RenderDiff::Create {
                    handle,
                    parent,
                    node,
                } => {
                    self.replaces(node.in_place_of);
                    let node = Node {
                        transform: node.transform,
                        visible: node.visible,
                        parent,
                        ..Node::default()
                    };
                    assert!(self.nodes.insert(handle, node).is_none());
                }
                RenderDiff::CreateStaticMeshInstance {
                    handle,
                    parent,
                    instance,
                } => {
                    let node = Node {
                        visible: instance.visible,
                        parent,
                        asset: Some(instance.asset),
                        ..Node::default()
                    };
                    assert!(self.nodes.insert(handle, node).is_none());
                }
                RenderDiff::CreateVoxelVolumeInstance {
                    handle,
                    parent,
                    instance,
                } => {
                    self.replaces(instance.in_place_of);
                    let node = Node {
                        transform: instance.transform,
                        visible: instance.visible,
                        volume: Some(instance.volume),
                        parent,
                        ..Node::default()
                    };
                    assert!(self.nodes.insert(handle, node).is_none());
                }
                RenderDiff::Update {
                    handle,
                    transform,
                    visible,
                    ..
                } => {
                    let node = self.nodes.get_mut(&handle).unwrap();
                    node.transform = transform.unwrap_or(node.transform);
                    node.visible = visible.unwrap_or(node.visible);
                }
                RenderDiff::ReplaceMeshPayload { handle, payload } => {
                    self.nodes.get_mut(&handle).unwrap().mesh = Some(payload);
                }
                RenderDiff::Destroy { handle } => {
                    assert!(self.nodes.remove(&handle).is_some());
                    self.nodes.retain(|_, node| node.parent != Some(handle));
                }
                RenderDiff::DefineVoxelVolume { volume } => {
                    // One that is there is the same body with its relief, or without.
                    self.volumes.insert(volume.id.clone(), volume);
                }
                RenderDiff::UpdateVoxelVolume { volume, edit } => {
                    self.volumes.get_mut(&volume).unwrap().apply(&edit);
                }
                RenderDiff::ReleaseVoxelVolume { volume } => {
                    assert!(self.volumes.remove(&volume).is_some());
                }
                RenderDiff::DefineStaticMesh { asset } => {
                    self.meshes.insert(asset.asset, asset.payload);
                }
                RenderDiff::ReleaseStaticMesh { asset } => {
                    assert!(self.meshes.remove(&asset).is_some());
                    let mut drawn = self.nodes.values().filter_map(|node| node.asset.as_ref());
                    assert!(drawn.all(|drawn| *drawn != asset), "{asset} is drawn");
                }
                RenderDiff::ChangeDetail { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    /// What a node takes the place of is still there to be read.
    fn replaces(&self, what: Option<InPlaceOf>) {
        if let Some(InPlaceOf::Node { node, .. } | InPlaceOf::Drawing { node }) = what {
            assert!(self.nodes.contains_key(&node));
        }
    }

    /// What is on the screen: each volume's cells or a body's meshes, where it
    /// stands.
    fn picture(&self) -> Vec<String> {
        let mut picture: Vec<_> = (self.nodes.iter())
            .filter(|(_, node)| node.visible && node.parent.is_none())
            .map(|(handle, node)| {
                let at = node.transform;
                if let Some(volume) = &node.volume {
                    let volume = &self.volumes[volume];
                    let solid = |cell| volume.cells.get(cell) != 0;
                    let [x, y, z] = volume.cells.dims();
                    let cells: Vec<_> = (0..z)
                        .flat_map(|z| (0..y).flat_map(move |y| (0..x).map(move |x| [x, y, z])))
                        .filter(|cell| solid(*cell))
                        .collect();
                    return format!("volume {at:?} {cells:?}");
                }
                let children = self.nodes.values();
                let mut meshes: Vec<_> = children
                    .filter(|child| child.parent == Some(*handle))
                    .map(|child| {
                        let shared = child.asset.as_ref().and_then(|id| self.meshes.get(id));
                        let mesh = child.mesh.as_ref().or(shared).expect("a mesh");
                        assert!(mesh.layout.index_count > 0);
                        format!("{:?}", mesh.source)
                    })
                    .collect();
                meshes.sort();
                format!("meshes {at:?} {meshes:?}")
            })
            .collect();
        picture.sort();
        picture
    }
}

fn opaque(id: &str) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor::plain(id)
}

/// Whether volumes show it as meshes do, with no product's shader.
fn is_by_volumes(material: Option<&RenderMaterialDescriptor>) -> bool {
    material.is_none_or(|material| material.volumes_show(|_| false))
}

/// A material of a product's shader, which these volumes do not draw.
fn shaded(id: &str) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        shader: Some(MaterialShaderDescriptor {
            shader: "shader/any".to_owned(),
            parameters: Default::default(),
            textures: Default::default(),
            displacement_bound: 0.0,
            skinned: false,
        }),
        ..opaque(id)
    }
}

struct Scene {
    bodies: VoxelBodies,
    drawings: VoxelBodyDrawings,
    retained: Retained,
    choice: VoxelBodyDrawing,
    materials: BTreeMap<String, RenderMaterialDescriptor>,
    see_through: BTreeSet<u16>,
    relief: Option<Arc<Reliefs>>,
    awake: BTreeSet<VoxelBodyId>,
    volumes: bool,
    eye: Option<VoxelBodyEye>,
    /// Pieces of work a call has time for.
    time: u32,
    /// The most a call was asked for beyond its usual time.
    beyond: Duration,
    last: VoxelBodyMeshReadout,
}

impl Scene {
    fn new() -> Self {
        let materials = ["stone", "glass"].map(|id| (id.to_owned(), opaque(id)));
        Self {
            bodies: VoxelBodies::default(),
            drawings: VoxelBodyDrawings::new("body", EDGE, SurfaceMeshOptions::default()),
            retained: Retained::default(),
            choice: VoxelBodyDrawing::Automatic,
            materials: materials.into(),
            see_through: BTreeSet::new(),
            relief: None,
            awake: BTreeSet::new(),
            volumes: true,
            eye: Some(VoxelBodyEye {
                position: WorldPos::ORIGIN,
                half_height: 0.7,
                relief: 0.0,
                orthographic: false,
            }),
            time: 100,
            beyond: Duration::ZERO,
            last: VoxelBodyMeshReadout::default(),
        }
    }

    fn show(&mut self, body: VoxelBody) -> VoxelBodyId {
        let look = VoxelBodyLook {
            materials: [(STONE, "stone".into()), (GLASS, "glass".into())].into(),
            see_through: self.see_through.clone(),
            relief: self.relief.clone(),
            ..VoxelBodyLook::default()
        };
        let id = self.bodies.insert(body);
        let (body, choice) = (self.bodies.get(id).unwrap(), self.choice);
        let materials = &self.materials;
        self.drawings.draw_volumes(self.volumes);
        self.drawings.see_from(self.eye, None);
        let ops = (self.drawings).show(id, body, look, choice, None, |id| {
            is_by_volumes(materials.get(id))
        });
        self.retained.apply(&ops);
        id
    }

    fn commit(&mut self, id: VoxelBodyId, plan: VoxelBodyPlan) -> Vec<VoxelBodyId> {
        let edit = self.bodies.commit(id, &plan).expect("an edit");
        let ops = self.drawings.edit(&edit, &self.bodies);
        self.retained.apply(&ops);
        edit.children.iter().map(|child| child.id).collect()
    }

    fn place(&mut self, id: VoxelBodyId, pose: VoxelBodyPose) {
        self.bodies.get_mut(id).unwrap().set_pose(pose);
        let ops: Vec<_> = self.drawings.place(id, pose).collect();
        self.retained.apply(&ops);
    }

    /// The end of a call: what it gives the renderer.
    fn settle(&mut self) -> Vec<RenderDiff> {
        let (awake, materials) = (&self.awake, &self.materials);
        let (mut left, mut most) = (self.time, Duration::ZERO);
        self.drawings.draw_volumes(self.volumes);
        let conditions = VoxelBodyConditions {
            scene: self.eye,
            backdrop: None,
            by_volumes: &|id| is_by_volumes(materials.get(id)),
            asleep: &|id| !awake.contains(&id),
            more: &mut |beyond| {
                most = most.max(beyond);
                left = left.saturating_sub(1);
                left > 0
            },
        };
        let (mut ops, mut last) = (Vec::new(), VoxelBodyMeshReadout::default());
        let material = |id: &str| materials.get(id);
        (self.drawings)
            .choose(&self.bodies, material, conditions, &mut ops, &mut last)
            .unwrap();
        let (drawn, meshed) = self.drawings.draw(&self.bodies, material).unwrap();
        last.meshed_regions += meshed.meshed_regions;
        ops.extend(drawn);
        self.retained.apply(&ops);
        (self.last, self.beyond) = (last, most);
        ops
    }

    fn settle_for(&mut self, calls: u32) {
        for _ in 0..calls {
            self.settle();
        }
    }

    /// As many calls as threads need for what they are asked to make.
    fn settle_until(&mut self, done: impl Fn(&Self) -> bool) {
        for _ in 0..5_000 {
            self.settle();
            if done(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("not drawn as it should be");
    }

    /// The scene's bodies drawn afresh, each the way it is now.
    fn afresh(&self) -> Vec<String> {
        let mut fresh = Scene::new();
        fresh.relief = self.relief.clone();
        fresh.eye = self.eye;
        let mut has_relief = Vec::new();
        for (id, body) in self.bodies.iter() {
            fresh.choice = match self.drawings.is_meshed(id).expect("shown") {
                true => VoxelBodyDrawing::Meshes,
                false => VoxelBodyDrawing::Volume,
            };
            has_relief.push((fresh.show(body.clone()), self.drawings.has_relief(id)));
        }
        fresh.settle_until(|fresh| {
            let as_it_is = |(id, relief): &(_, bool)| fresh.drawings.has_relief(*id) == *relief;
            has_relief.iter().all(as_it_is)
        });
        fresh.retained.picture()
    }

    fn meshed(&self, id: VoxelBodyId) -> bool {
        self.drawings.is_meshed(id).expect("shown")
    }
}

fn at(x: u32, y: u32, z: u32) -> LocalVoxelCoord {
    LocalVoxelCoord::new(x, y, z)
}

/// A pillar of stone `distance` metres away; `standing` on its bottom cells.
fn pillar([x, y, z]: [u32; 3], distance: f64, standing: bool) -> VoxelBody {
    let dims = ChunkDims::new(x, y, z).unwrap();
    let values = vec![VoxelValue::solid_raw(STONE); (x * y * z) as usize];
    let body = VoxelBody::new(dims, CELL, &values).unwrap();
    let foot = (0..x).flat_map(|x| (0..z).map(move |z| at(x, 0, z)));
    let foot: Vec<_> = foot.filter(|_| standing).collect();
    body.with_support(foot)
        .with_pose(VoxelBodyPose::at(WorldPos::new(0.0, 0.0, -distance)))
}

/// The cells of `body` whose height is in `y`.
fn rows(scene: &Scene, id: VoxelBodyId, y: std::ops::Range<u32>) -> Vec<LocalVoxelCoord> {
    let solid = scene.bodies.get(id).unwrap().solid();
    solid.iter().filter(|cell| y.contains(&cell.y)).collect()
}

#[test]
fn a_piece_breaks_off_as_a_volume_and_what_stands_stays_meshes() {
    let mut scene = Scene::new();
    let id = scene.show(pillar([4, 24, 4], 5.0, true));
    scene.settle();
    assert!(scene.meshed(id));
    // Cut through the middle: the top is loose, the foot stands.
    let plan = VoxelBodyPlan {
        destroyed: rows(&scene, id, 11..12),
        children: vec![rows(&scene, id, 12..24)],
        ..VoxelBodyPlan::default()
    };
    let top = scene.commit(id, plan)[0];
    scene.awake.insert(top);
    scene.settle();
    assert!(scene.meshed(id));
    assert!(!scene.meshed(top));
    // Both of the pillar's blocks lost cells or a neighbour; none is the piece's.
    assert!(scene.last.meshed_regions <= 3);
    assert_eq!(scene.retained.picture(), scene.afresh());
    // The foot loses its support, and is a volume in the same call.
    let plan = VoxelBodyPlan {
        destroyed: rows(&scene, id, 0..1),
        ..VoxelBodyPlan::default()
    };
    scene.commit(id, plan);
    scene.awake.insert(id);
    scene.settle();
    assert!(!scene.meshed(id));
    assert_eq!(scene.last.meshed_regions, 0);
    assert_eq!(scene.retained.picture(), scene.afresh());
}

#[test]
fn a_body_that_rests_near_is_given_meshes_and_one_far_away_is_not() {
    let mut scene = Scene::new();
    let near = scene.show(pillar([8, 8, 8], 4.0, false));
    let far = scene.show(pillar([8, 8, 8], 90.0, false));
    scene.awake.extend([near, far]);
    scene.settle_for(LONG);
    assert!(!scene.meshed(near));
    scene.awake.clear();
    scene.settle();
    assert!(!scene.meshed(near), "it has only just come to rest");
    // The mesh comes and the volume goes in one frame.
    let swap = (0..LONG)
        .map(|_| scene.settle())
        .find(|ops| !ops.is_empty());
    let swap = swap.expect("meshes");
    assert_eq!(swaps(&swap), 1);
    assert!(scene.meshed(near) && !scene.meshed(far));
    assert_eq!(scene.retained.picture(), scene.afresh());
    // A nudge changes nothing; a body that goes on moving is a volume again,
    // in place of its meshes.
    scene.awake.insert(near);
    scene.settle_for(3);
    scene.awake.clear();
    scene.settle_for(LONG);
    assert!(scene.meshed(near));
    let node = scene.drawings.handle(near).unwrap();
    scene.awake.insert(near);
    let swap = (1..LONG).find_map(|call| {
        let slid = 0.01 * f64::from(call);
        scene.place(near, VoxelBodyPose::at(WorldPos::new(slid, 0.0, -4.0)));
        Some(scene.settle()).filter(|ops| !ops.is_empty())
    });
    let replaced = swap.unwrap().into_iter().find_map(|op| match op {
        RenderDiff::CreateVoxelVolumeInstance { instance, .. } => instance.in_place_of,
        _ => None,
    });
    assert_eq!(replaced, Some(InPlaceOf::Drawing { node }));
    assert!(!scene.meshed(near));
    assert_eq!(scene.retained.picture(), scene.afresh());
}

/// A shot at the floor wakes all that lies on it.
#[test]
fn a_body_that_is_woken_where_it_lies_keeps_its_meshes() {
    let mut scene = Scene::new();
    let [still, slides, turns] =
        [2.0, 3.0, 4.0].map(|away| scene.show(pillar([8, 8, 8], away, false)));
    scene.settle_for(LONG);
    assert!([still, slides, turns].iter().all(|id| scene.meshed(*id)));
    scene.awake.extend([still, slides, turns]);
    for call in 1..=LONG {
        // As far to and fro as a solver leaves a body that lies on another.
        let jitter = 0.000_02 * f64::from(call % 2);
        scene.place(still, VoxelBodyPose::at(WorldPos::new(jitter, 0.0, -2.0)));
        let slid = 0.000_1 * f64::from(call);
        scene.place(slides, VoxelBodyPose::at(WorldPos::new(slid, 0.0, -3.0)));
        let (sin, cos) = (0.000_2 * f64::from(call)).sin_cos();
        let mut turned = VoxelBodyPose::at(WorldPos::new(0.0, 0.0, -4.0));
        turned.rotation = [0.0, sin, 0.0, cos];
        scene.place(turns, turned);
        scene.settle();
        assert!(scene.meshed(still));
        assert_eq!(scene.retained.picture(), scene.afresh());
    }
    assert!(!scene.meshed(slides) && !scene.meshed(turns));
}

/// How many bodies' meshes took their volumes' places.
fn swaps(ops: &[RenderDiff]) -> usize {
    let gone = |op: &&RenderDiff| matches!(op, RenderDiff::ReleaseVoxelVolume { .. });
    ops.iter().filter(gone).count()
}

#[test]
fn a_room_that_comes_to_rest_is_meshed_over_many_calls_and_changes_in_one() {
    let mut scene = Scene::new();
    let distances = [4.0, 2.0, 3.5, 2.5, 3.0];
    let ids = distances.map(|away| scene.show(pillar([8, 8, 8], away, false)));
    scene.time = 1;
    let volumes = scene.retained.picture();
    let mut order = Vec::new();
    while !scene.meshed(ids[0]) {
        assert_eq!(scene.retained.picture(), volumes);
        let ops = scene.settle();
        assert!(scene.last.meshed_regions <= 1);
        order.extend(ops.iter().filter_map(|op| match op {
            RenderDiff::Create { node, .. } => Some(-node.transform.translation[2]),
            _ => None,
        }));
        assert!([0, 5].contains(&swaps(&ops)));
    }
    assert_eq!(order, [2.0, 2.5, 3.0, 3.5, 4.0], "the nearest first");
    assert_eq!(scene.retained.picture(), scene.afresh());
}

/// Meshes that wait for others are no part of the scene yet: whatever happens to
/// their body, it is on the screen once, as it is.
#[test]
fn a_body_that_is_ready_changes_when_the_rest_is_or_soon() {
    let mut scene = Scene::new();
    let small = [1.5, 2.0, 2.5, 3.0, 3.5, 4.0];
    let small = small.map(|away| scene.show(pillar([8, 8, 8], away, false)));
    let large = scene.show(pillar([32, 32, 32], 17.0, false));
    scene.time = 1;
    let made = |scene: &Scene| {
        let nodes = scene.retained.nodes.values();
        nodes.filter(|node| node.mesh.is_some()).count()
    };
    while made(&scene) < small.len() {
        assert_eq!(swaps(&scene.settle()), 0);
    }
    let [hit, moved, gone, hidden, still, _] = small;
    let plan = VoxelBodyPlan {
        destroyed: rows(&scene, hit, 6..8),
        ..VoxelBodyPlan::default()
    };
    scene.commit(hit, plan);
    scene.place(moved, VoxelBodyPose::at(WorldPos::new(1.0, 0.0, -2.0)));
    scene.bodies.remove(gone);
    let ops = scene.drawings.release(gone);
    scene.retained.apply(&ops);
    let ops = scene.drawings.set_visible(hidden, false);
    scene.retained.apply(ops.as_slice());
    let mut calls = 0;
    while !scene.meshed(still) {
        scene.settle();
        assert_eq!(scene.retained.picture().len(), 5);
        calls += 1;
    }
    assert!(calls < LONG / 2, "it did not wait for the large one");
    assert!(!scene.meshed(large) && !scene.meshed(hidden));
    assert!(!scene.meshed(hit) && !scene.meshed(moved));
    // The one that was out of sight is as it was when it is seen again.
    let ops = scene.drawings.set_visible(hidden, true);
    scene.retained.apply(ops.as_slice());
    assert_eq!(scene.retained.picture(), scene.afresh());
    scene.settle_for(2 * LONG);
    assert!([hit, moved, hidden, large]
        .iter()
        .all(|id| scene.meshed(*id)));
    assert_eq!(scene.retained.picture(), scene.afresh());
}

/// What moves as meshes costs every frame it does, so the more of it there is
/// the more of it changes in a call.
#[test]
fn a_heap_that_is_knocked_over_is_given_more_time() {
    let mut scene = Scene::new();
    let ids: Vec<_> = (0..200)
        .map(|at| scene.show(pillar([8, 8, 8], 2.0 + 0.001 * f64::from(at), false)))
        .collect();
    scene.settle_for(LONG);
    assert!(ids.iter().all(|id| scene.meshed(*id)));
    scene.awake.extend(ids.iter().copied());
    for &id in &ids {
        scene.place(id, VoxelBodyPose::at(WorldPos::new(1.0, 0.0, -2.0)));
    }
    scene.settle();
    let first = scene.beyond;
    scene.settle();
    assert!(first > Duration::from_micros(500), "{first:?}");
    assert!(scene.beyond < first);
    while scene.drawings.waits(ids[199]) || scene.drawings.waits(ids[0]) {
        scene.settle();
    }
    assert_eq!(scene.retained.picture(), scene.afresh());
}

#[test]
fn a_large_body_is_a_volume_until_its_last_mesh_is_made() {
    let mut scene = Scene::new();
    let id = scene.show(pillar([24, 24, 24], 5.0, false));
    scene.time = 2;
    let begun = |scene: &Scene| scene.last.meshed_regions > 0;
    while !begun(&scene) {
        scene.settle();
    }
    let volume = scene.afresh();
    let mut calls = 0;
    while !scene.meshed(id) {
        assert_eq!(scene.retained.picture(), volume);
        assert!(scene.drawings.waits(id));
        scene.settle();
        calls += 1;
    }
    // 27 blocks, two a call.
    assert_eq!(calls, 13);
    assert!(!scene.drawings.waits(id));
    assert_eq!(scene.retained.picture(), scene.afresh());

    // Hit while its meshes are made, it stays the volume it was, less the cells.
    let other = scene.show(pillar([24, 24, 24], 5.0, false));
    while !begun(&scene) {
        scene.settle();
    }
    let plan = VoxelBodyPlan {
        destroyed: rows(&scene, other, 20..24),
        ..VoxelBodyPlan::default()
    };
    scene.commit(other, plan);
    scene.settle();
    assert!(!scene.meshed(other) && !scene.drawings.waits(other));
    assert_eq!(scene.retained.picture(), scene.afresh());
    // So it does when something moves it.
    while !begun(&scene) {
        scene.settle();
    }
    scene.place(other, VoxelBodyPose::at(WorldPos::new(1.0, 0.0, -5.0)));
    scene.settle();
    assert!(!scene.meshed(other) && !scene.drawings.waits(other));
    assert_eq!(scene.retained.picture(), scene.afresh());
}

#[test]
fn what_a_volume_cannot_show_is_meshes_as_it_moves() {
    let mut scene = Scene::new();
    // A pane beside stone, in a loose body: a product's shader.
    scene.materials.insert("glass".to_owned(), shaded("glass"));
    let mut wall = pillar([8, 8, 1], 5.0, false);
    let values: Vec<_> = (wall.cells().iter())
        .map(|(cell, value)| match cell.x < 4 {
            true => VoxelValue::solid_raw(GLASS),
            false => value,
        })
        .collect();
    let dims = ChunkDims::new(8, 8, 1).unwrap();
    wall = VoxelBody::new(dims, CELL, &values).unwrap();
    let id = scene.show(wall);
    scene.awake.insert(id);
    scene.settle_for(LONG);
    assert!(scene.meshed(id));
    // Of its pieces the one of stone alone can be a volume.
    let solid = scene.bodies.get(id).unwrap().solid();
    let stone = solid.iter().filter(|cell| cell.x >= 4).collect();
    let plan = VoxelBodyPlan {
        children: vec![stone],
        ..VoxelBodyPlan::default()
    };
    let piece = scene.commit(id, plan)[0];
    scene.awake.insert(piece);
    scene.settle();
    assert!(scene.meshed(id) && !scene.meshed(piece));
    // A material that is given the shader takes the body it is on with it.
    scene.materials.insert("stone".to_owned(), shaded("stone"));
    scene.settle();
    assert!(scene.meshed(piece));
    assert_eq!(scene.retained.picture(), scene.afresh());
}

/// A volume shows whole cubes alone. A piece without a slope is one, though it
/// has the palette of what it was part of.
#[test]
fn a_body_with_slopes_is_meshes_as_it_moves_and_breaks() {
    let slope = VoxelShape::toward([1, 1, 0], false).unwrap();
    let cut = VoxelValue::solid_raw(STONE).with_state(VoxelState::DEFAULT.with_shape(slope));
    let dims = ChunkDims::new(8, 8, 1).unwrap();
    let values: Vec<_> = (0..64)
        .map(|at| match at % 8 {
            0..4 => cut,
            _ => VoxelValue::solid_raw(STONE),
        })
        .collect();
    for choice in [VoxelBodyDrawing::Volume, VoxelBodyDrawing::Automatic] {
        let mut scene = Scene::new();
        scene.choice = choice;
        let wall = VoxelBody::new(dims, CELL, &values).unwrap();
        let id = scene.show(wall.with_pose(VoxelBodyPose::at(WorldPos::new(0.0, 0.0, -5.0))));
        scene.awake.insert(id);
        scene.settle_for(LONG);
        assert!(scene.meshed(id));
        let solid = scene.bodies.get(id).unwrap().solid();
        let of = |xs: std::ops::Range<u32>| solid.iter().filter(move |at| xs.contains(&at.x));
        let plan = VoxelBodyPlan {
            destroyed: of(1..2).collect(),
            children: vec![of(0..1).collect(), of(4..8).collect()],
            ..VoxelBodyPlan::default()
        };
        let pieces = scene.commit(id, plan);
        scene.awake.extend(&pieces);
        scene.settle();
        let meshed: Vec<_> = pieces.iter().map(|id| scene.meshed(*id)).collect();
        assert_eq!((scene.meshed(id), &meshed[..]), (true, &[true, false][..]));
        assert_eq!(scene.retained.picture(), scene.afresh());
    }
}

/// A volume shows glass, and cells that do not hide those beside them.
#[test]
fn a_moving_body_of_glass_is_a_volume() {
    let mut scene = Scene::new();
    let glass = RenderMaterialDescriptor {
        alpha_mode: MaterialAlphaModeDescriptor::Blend,
        ..opaque("stone")
    };
    scene.materials.insert("stone".to_owned(), glass);
    scene.see_through = [STONE].into();
    let id = scene.show(pillar([8, 8, 1], 5.0, false));
    scene.awake.insert(id);
    scene.settle_for(LONG);
    assert!(!scene.meshed(id));
    let volume = scene.retained.volumes.values().next().expect("a volume");
    assert_eq!(volume.palette[1].see_through, Some(STONE));
}

/// Its meshes take several calls, and it goes on moving in each.
#[test]
fn a_body_changes_to_meshes_where_it_has_moved_to() {
    let mut scene = Scene::new();
    let id = scene.show(pillar([24, 24, 24], 5.0, false));
    scene.awake.insert(id);
    scene.settle();
    scene.volumes = false;
    scene.time = 2;
    let mut calls = 0;
    while !scene.meshed(id) {
        calls += 1;
        let to = WorldPos::new(0.1 * f64::from(calls), 0.0, -5.0);
        scene.place(id, VoxelBodyPose::at(to));
        scene.settle();
        assert_eq!(scene.retained.picture(), scene.afresh(), "call {calls}");
    }
    assert!(calls > 10);
}

/// A volume shows the shader of a product nowhere, so there is no frame to wait
/// for time in, however little there is and whatever else is being made.
#[test]
fn what_comes_to_need_meshes_has_them_in_that_call() {
    let mut scene = Scene::new();
    scene.materials.insert("glass".to_owned(), shaded("glass"));
    scene.time = 1;
    let half_done = scene.show(pillar([32, 32, 32], 2.0, false));
    scene.settle_for(LONG / 2 + 5);
    let [scorched, other] = [5.0, 6.0].map(|away| scene.show(pillar([24, 24, 24], away, false)));
    scene.awake.extend([scorched, other]);
    scene.settle();
    assert!(scene.drawings.waits(half_done));
    let all = [half_done, scorched, other];
    assert!(all.iter().all(|id| !scene.meshed(*id)));
    // Hit as it moves, and scorched to the shader where it was hit.
    let plan = VoxelBodyPlan {
        destroyed: rows(&scene, scorched, 23..24),
        repainted: (rows(&scene, scorched, 22..23).into_iter())
            .map(|cell| (cell, VoxelValue::solid_raw(GLASS)))
            .collect(),
        ..VoxelBodyPlan::default()
    };
    scene.commit(scorched, plan);
    scene.place(scorched, VoxelBodyPose::at(WorldPos::new(1.0, 0.0, -5.0)));
    scene.settle();
    assert_eq!(all.map(|id| scene.meshed(id)), [false, true, false]);
    assert_eq!(scene.retained.picture(), scene.afresh());
    // The material the others are of takes the shader, one of them half done.
    scene.materials.insert("stone".to_owned(), shaded("stone"));
    scene.settle();
    assert_eq!(all.map(|id| scene.meshed(id)), [true; 3]);
    assert_eq!(scene.retained.picture(), scene.afresh());
}

/// A body of more cells along an edge than a volume holds is meshes however it
/// is to be drawn; one of as many is not, nor is what breaks off the longer.
#[test]
fn a_body_longer_than_a_volume_is_meshes() {
    for choice in [VoxelBodyDrawing::Volume, VoxelBodyDrawing::Automatic] {
        let mut scene = Scene::new();
        scene.choice = choice;
        let [longest, longer] = [MAX_VOLUME_CELLS, MAX_VOLUME_CELLS + 1]
            .map(|length| scene.show(pillar([length, 4, 1], 5.0, false)));
        scene.awake = [longest, longer].into();
        scene.settle_for(LONG);
        assert!(!scene.meshed(longest) && scene.meshed(longer), "{choice:?}");
        assert_eq!(scene.retained.picture(), scene.afresh());

        let solid = scene.bodies.get(longer).unwrap().solid();
        let end = solid.iter().filter(|cell| cell.x > 1000).collect();
        let plan = VoxelBodyPlan {
            children: vec![end],
            ..VoxelBodyPlan::default()
        };
        let end = scene.commit(longer, plan)[0];
        scene.awake.insert(end);
        scene.settle();
        assert!(scene.meshed(longer) && !scene.meshed(end), "{choice:?}");
        assert_eq!(scene.retained.picture(), scene.afresh());
    }
}

/// A setting takes volumes away and gives them back: from bodies left to it,
/// and from those the product wants as volumes.
#[test]
fn without_volumes_every_body_is_meshes_and_with_them_again_as_it_was() {
    for choice in [VoxelBodyDrawing::Automatic, VoxelBodyDrawing::Volume] {
        let mut scene = Scene::new();
        scene.choice = choice;
        let body = scene.show(pillar([8, 16, 8], 5.0, false));
        scene.awake.insert(body);
        scene.settle();
        assert!(!scene.meshed(body), "{choice:?}");

        scene.volumes = false;
        scene.settle();
        assert!(scene.meshed(body), "{choice:?}");
        let plan = VoxelBodyPlan {
            destroyed: rows(&scene, body, 8..9),
            children: vec![rows(&scene, body, 9..16)],
            ..VoxelBodyPlan::default()
        };
        let piece = scene.commit(body, plan)[0];
        let new = scene.show(pillar([8, 8, 8], 90.0, false));
        let all = [body, piece, new];
        scene.awake.extend(all);
        assert!(all.iter().all(|&id| scene.meshed(id)), "{choice:?}");
        scene.settle_for(LONG);
        assert!(all.iter().all(|&id| scene.meshed(id)), "{choice:?}");
        assert_eq!(scene.retained.picture(), scene.afresh());

        scene.volumes = true;
        for id in all {
            let to = WorldPos::new(1.0, 0.0, -3.0);
            scene.place(id, VoxelBodyPose::at(to));
        }
        scene.settle();
        assert!(!all.iter().any(|&id| scene.meshed(id)), "{choice:?}");
        assert_eq!(scene.retained.picture(), scene.afresh());
        assert!(!scene.drawings.waits(body));
    }
}

/// Whatever happens in whatever order, each visible body is on the screen
/// once, as it is.
#[test]
fn every_body_is_on_the_screen_once_through_every_change() {
    let mut random = 12240_u64;
    let mut below = |count: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % count as u64) as usize
    };
    let mut scene = Scene::new();
    // A hit may scorch what is left to this.
    scene.materials.insert("glass".to_owned(), shaded("glass"));
    // Those that are volumes whatever they look like, and those nobody sees.
    let (mut volumes, mut hidden) = (BTreeSet::new(), BTreeSet::new());
    // To volumes, to meshes.
    let (mut changes, mut hit_waiting, mut scorched) = ([0, 0], 0, 0);
    let ways = |scene: &Scene| -> BTreeMap<_, _> {
        let all = scene.bodies.iter();
        all.map(|(id, _)| (id, scene.meshed(id))).collect()
    };
    for step in 0..2700 {
        // Few enough at a time that some work is always half done.
        scene.time = 1 + below(3) as u32;
        // For a while in each round nothing but meshes will do, moving or not.
        scene.volumes = step % 270 < 180;
        let ids: Vec<_> = scene.bodies.iter().map(|(id, _)| id).collect();
        let before = ways(&scene);
        if ids.len() < 6 {
            let size = [8 + below(12) as u32, 8 + below(12) as u32, 8];
            scene.choice = match below(4) {
                0 => VoxelBodyDrawing::Volume,
                _ => VoxelBodyDrawing::Automatic,
            };
            let id = scene.show(pillar(size, 2.0 + below(8) as f64, below(2) == 0));
            scene.awake.insert(id);
            volumes.extend((scene.choice == VoxelBodyDrawing::Volume).then_some(id));
        }
        // Long quiet between bursts, so bodies come to rest, and a little more
        // as they are being given their meshes.
        let busy = step % 90 < 20 || (55..61).contains(&(step % 90));
        if let (true, Some(&id)) = (busy, ids.get(below(ids.len().max(1)))) {
            match below(6) {
                0 => {
                    scene.awake.insert(id);
                }
                1 => {
                    let to = WorldPos::new(below(5) as f64, 0.0, -2.0 - below(5) as f64);
                    scene.place(id, VoxelBodyPose::at(to));
                }
                2 => {
                    let show = hidden.remove(&id);
                    if !show {
                        hidden.insert(id);
                    }
                    let ops = scene.drawings.set_visible(id, show);
                    scene.retained.apply(ops.as_slice());
                }
                3 if ids.len() > 4 => {
                    scene.bodies.remove(id);
                    hidden.remove(&id);
                    let ops = scene.drawings.release(id);
                    scene.retained.apply(&ops);
                }
                _ => {
                    let height = scene.bodies.get(id).unwrap().dims().y();
                    let at = below(height as usize) as u32;
                    let above = rows(&scene, id, at + 1..height);
                    let destroyed = rows(&scene, id, at..at + 1);
                    if destroyed.is_empty() {
                        continue;
                    }
                    let mut plan = VoxelBodyPlan {
                        destroyed,
                        children: [above].into_iter().filter(|cut| !cut.is_empty()).collect(),
                        ..VoxelBodyPlan::default()
                    };
                    if at > 0 && below(3) == 0 {
                        let paint = VoxelValue::solid_raw([STONE, GLASS][below(2)]);
                        let left = rows(&scene, id, 0..1).into_iter();
                        plan.repainted = left.map(|cell| (cell, paint)).collect();
                    }
                    hit_waiting += u32::from(scene.drawings.waits(id));
                    let pieces = scene.commit(id, plan);
                    if volumes.contains(&id) {
                        volumes.extend(pieces.iter().copied());
                    }
                    if hidden.contains(&id) {
                        hidden.extend(pieces.iter().copied());
                    }
                    if scene.bodies.get(id).is_none() {
                        hidden.remove(&id);
                    }
                    scene.awake.extend(pieces);
                }
            }
        } else if step % 90 == 25 {
            scene.awake.clear();
        }
        scene.settle();
        for (id, meshed) in ways(&scene) {
            let changed = before.get(&id).is_some_and(|before| *before != meshed);
            changes[usize::from(meshed)] += u32::from(changed);
            let solid = scene.bodies.get(id).unwrap();
            let glass = VoxelValue::solid_raw(GLASS);
            if !volumes.contains(&id) && solid.cells().iter().any(|(_, value)| value == glass) {
                assert!(meshed || hidden.contains(&id), "step {step}");
                scorched += u32::from(changed);
            }
        }
        let visible = scene.bodies.iter().filter(|(id, _)| !hidden.contains(id));
        assert_eq!(
            scene.retained.picture().len(),
            visible.count(),
            "step {step}"
        );
        if hidden.is_empty() {
            assert!(scene.retained.picture() == scene.afresh(), "step {step}");
        }
        let drawn = scene.bodies.iter().filter(|(id, _)| !scene.meshed(*id));
        assert_eq!(scene.retained.volumes.len(), drawn.count(), "step {step}");
    }
    let covered = changes.iter().all(|&changes| changes > 20) && hit_waiting > 0 && scorched > 0;
    assert!(
        covered,
        "{changes:?}, {hit_waiting} hit as they waited, {scorched} scorched"
    );
}

fn destroy(destroyed: Vec<LocalVoxelCoord>) -> VoxelBodyPlan {
    VoxelBodyPlan {
        destroyed,
        ..VoxelBodyPlan::default()
    }
}

#[test]
fn a_body_near_the_viewer_has_its_relief_and_so_have_its_pieces() {
    let cut = (0..64).map(|at| (2..6).contains(&(at % 8)) && (2..6).contains(&(at / 8)));
    let relief = Arc::new(CubeRelief::new(8, cut.collect(), 2, 0.2).unwrap());
    let mut scene = Scene::new();
    scene.relief = Some(Arc::new(Reliefs::of([(STONE, relief)])));
    let eye = |far: f64, relief: f64| {
        Some(VoxelBodyEye {
            position: WorldPos::new(0.0, 0.0, far),
            half_height: 0.7,
            relief,
            orthographic: false,
        })
    };
    // Up to 10 m away.
    scene.eye = eye(0.0, 10.0 / CELL);
    let wall = scene.show(pillar([20, 40, 6], 5.0, true));
    let has = |scene: &Scene, id| scene.drawings.has_relief(id);
    scene.settle_until(|scene| has(scene, wall));
    assert!(scene.meshed(wall));
    assert_eq!(scene.retained.picture(), scene.afresh());

    // Shot through, and its upper half comes loose with its relief.
    let hole: Vec<_> = (rows(&scene, wall, 10..12).into_iter())
        .filter(|cell| cell.x < 3)
        .collect();
    scene.commit(wall, destroy(hole));
    scene.settle();
    assert!(has(&scene, wall), "a hole is drawn at once");
    assert_eq!(scene.retained.picture(), scene.afresh());
    let breaks = VoxelBodyPlan {
        children: vec![rows(&scene, wall, 21..40)],
        ..destroy(rows(&scene, wall, 20..21))
    };
    let [piece] = scene.commit(wall, breaks)[..] else {
        panic!("one piece")
    };
    scene.awake.insert(piece);
    scene.settle_until(|scene| has(scene, piece));
    assert!(!scene.meshed(piece) && has(&scene, wall));
    assert_eq!(scene.retained.picture(), scene.afresh());

    // Shot as it falls, once a little and once all over.
    let nick = rows(&scene, piece, 0..1).into_iter().take(3).collect();
    scene.commit(piece, destroy(nick));
    assert!(has(&scene, piece), "a nick is carved at once");
    scene.settle();
    assert_eq!(scene.retained.picture(), scene.afresh());
    let holes = |scene: &Scene, id| {
        let cells = rows(scene, id, 2..38).into_iter();
        let holes = cells.filter(|cell| [cell.x, cell.y].iter().all(|at| at % 4 == 0));
        destroy(holes.collect())
    };
    scene.commit(piece, holes(&scene, piece));
    assert!(has(&scene, piece));
    scene.settle();
    assert_eq!(scene.retained.picture(), scene.afresh());
    // A larger one keeps its untouched relief and re-carves its dirty regions
    // on threads.
    let large = scene.show(pillar([40, 40, 12], 5.0, false));
    scene.awake.insert(large);
    scene.settle_until(|scene| has(scene, large));
    scene.commit(large, holes(&scene, large));
    assert!(has(&scene, large));
    let expected = scene.afresh();
    assert_ne!(scene.retained.picture(), expected);
    scene.settle_until(|scene| {
        assert!(has(scene, large));
        scene.retained.picture() == expected
    });
    let ops = scene.drawings.release(large);
    scene.retained.apply(&ops);
    scene.bodies.remove(large);

    // At rest it is meshes, and a volume when it moves on, with relief always.
    scene.awake.clear();
    scene.settle_until(|scene| {
        assert!(has(scene, piece));
        scene.meshed(piece)
    });
    assert_eq!(scene.retained.picture(), scene.afresh());
    scene.awake.insert(piece);
    let pose = VoxelBodyPose::at(WorldPos::new(0.0, 1.0, -5.0));
    scene.place(piece, pose);
    scene.settle_until(|scene| {
        assert!(has(scene, piece));
        !scene.meshed(piece)
    });
    assert_eq!(scene.retained.picture(), scene.afresh());

    // The viewer goes away and comes back, and then has it switched off.
    for (eye, relief) in [
        (eye(20.0, 10.0 / CELL), false),
        (eye(0.0, 10.0 / CELL), true),
        (eye(0.0, 0.0), false),
    ] {
        scene.eye = eye;
        scene.settle_until(|scene| [wall, piece].iter().all(|id| has(scene, *id) == relief));
        assert_eq!(scene.retained.picture(), scene.afresh());
        assert!(scene.meshed(wall) && !scene.meshed(piece));
    }
    // What is made for nothing is not kept.
    scene.settle_for(3);
    assert!(!scene.drawings.waits(wall) && !scene.drawings.waits(piece));
    assert_eq!(scene.retained.volumes.len(), 1);
}

/// Rough stone, cut where a picture of it is dark.
fn rough() -> Arc<Reliefs> {
    let cut = (0..64).map(|at| (at * 7 + at / 8) % 5 == 0);
    let relief = Arc::new(CubeRelief::new(8, cut.collect(), 2, 0.2).unwrap());
    Arc::new(Reliefs::of([(STONE, relief)]))
}

#[test]
fn objects_of_a_kind_share_a_mesh_until_one_is_cut() {
    // How many meshes are the kinds', beside the empty one.
    let shared = |scene: &Scene| {
        let ids = scene.retained.meshes.keys();
        ids.filter(|id| id.contains("-kind/")).count()
    };
    for relief in [0.0, 100.0] {
        let [mut scene, mut alone] = [0; 2].map(|_| {
            let mut scene = Scene::new();
            scene.relief = Some(rough());
            scene.eye.as_mut().unwrap().relief = relief;
            scene
        });
        // Loose, and asleep where they were put.
        let chair = pillar([4, 8, 4], 0.0, false);
        let places = (0..6).map(|at| VoxelBodyPose::at(WorldPos::new(f64::from(at), 0.0, -4.0)));
        let show = |scene: &mut Scene, kind: Option<u64>| -> Vec<VoxelBodyId> {
            let of = kind.map_or(chair.clone(), |kind| {
                chair.clone().of_kind(VoxelBodyKind(kind))
            });
            let places = places.clone();
            places
                .map(|at| scene.show(of.clone().with_pose(at)))
                .collect()
        };
        let chairs = show(&mut scene, Some(1));
        alone.choice = VoxelBodyDrawing::Meshes;
        show(&mut alone, None);
        let near = |scene: &Scene| {
            let mut bodies = scene.bodies.iter();
            bodies.all(|(id, _)| scene.drawings.has_relief(id) == (relief > 0.0))
        };
        // The first call has them all, as if each had its own.
        let ops = scene.settle();
        alone.settle();
        assert!(near(&scene) && near(&alone));
        assert_eq!(scene.last.meshed_regions, 1);
        assert_eq!(shared(&scene), 1);
        assert_eq!(scene.retained.picture(), alone.retained.picture());
        let made = |op: &&RenderDiff| matches!(op, RenderDiff::ReplaceMeshPayload { .. });
        assert_eq!(ops.iter().filter(made).count(), 0);
        // Another kind has a mesh of its own.
        let others = show(&mut scene, Some(2));
        scene.settle();
        assert_eq!(shared(&scene), 2);
        for id in others {
            let ops = scene.drawings.release(id);
            scene.retained.apply(&ops);
            scene.bodies.remove(id);
        }
        assert_eq!(shared(&scene), 1);
        // One that is pushed is a volume, and one that is cut its own.
        scene.awake.insert(chairs[0]);
        let moved = VoxelBodyPose::at(WorldPos::new(0.0, 0.5, -4.0));
        scene.place(chairs[0], moved);
        scene.commit(chairs[1], destroy(vec![at(0, 7, 0)]));
        scene.settle_until(|scene| {
            let broken = [chairs[0], chairs[1]];
            broken.iter().all(|id| !scene.drawings.waits(*id)) && near(scene)
        });
        assert!(!scene.meshed(chairs[0]));
        assert_eq!(shared(&scene), 1);
        assert_eq!(scene.retained.picture(), scene.afresh());
        // At rest again, the one shares the mesh as before.
        scene.awake.clear();
        scene.settle_until(|scene| scene.meshed(chairs[0]) && near(scene));
        assert_eq!(scene.retained.picture(), scene.afresh());
        assert_eq!(scene.last.meshed_regions, 0);
        for id in chairs {
            scene.commit(id, destroy(rows(&scene, id, 0..8)));
        }
        assert_eq!(shared(&scene), 0);
        assert!(scene.retained.nodes.is_empty());
    }
}

#[test]
fn objects_that_stand_and_are_cut_are_meshes_of_their_own_at_once() {
    let mut scene = Scene::new();
    let shelf = pillar([20, 24, 4], 5.0, true).of_kind(VoxelBodyKind(4));
    let [cut, whole] = [0; 2].map(|_| scene.show(shelf.clone()));
    scene.settle();
    assert_eq!(scene.last.meshed_regions, 1);
    scene.commit(cut, destroy(vec![at(19, 23, 3)]));
    scene.settle();
    assert!(scene.meshed(cut) && scene.meshed(whole));
    assert_eq!(scene.drawings.mesh_count(cut), 9);
    assert_eq!(scene.drawings.mesh_count(whole), 1);
    // A cut after that meshes what it reached.
    scene.commit(cut, destroy(vec![at(18, 23, 3)]));
    scene.settle();
    assert!(scene.last.meshed_regions <= 2);
}

#[test]
fn a_crowd_of_a_kind_that_comes_near_has_its_relief_made_once() {
    let mut scene = Scene::new();
    scene.relief = Some(rough());
    let chair = pillar([4, 8, 4], 30.0, false).of_kind(VoxelBodyKind(1));
    let chairs: Vec<_> = (0..40).map(|_| scene.show(chair.clone())).collect();
    scene.settle_for(3);
    let has = |scene: &Scene| {
        let relief = chairs.iter().map(|id| scene.drawings.has_relief(*id));
        relief.filter(|has| *has).count()
    };
    assert_eq!(has(&scene), 0);
    scene.eye.as_mut().unwrap().relief = 1000.0;
    let mut meshed = 0;
    for _ in 0..5_000 {
        scene.settle();
        meshed += scene.last.meshed_regions;
        if has(&scene) > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!((has(&scene), meshed), (40, 1), "all in one frame");
    assert_eq!(scene.retained.picture(), scene.afresh());
}
