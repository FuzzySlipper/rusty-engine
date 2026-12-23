//! What drawing voxel bodies as cube meshes costs, from a committed edit to the
//! frame operations a renderer reads, for blocks of several sizes: the shared
//! corridor firefight, sustained fire on a room, five hundred holes in a solid
//! block, and hundreds of bodies moving (`voxel-bodies-fixture`).
//!
//! Run with:
//! `cargo run --release -p render-projection --example voxel_body_edits`
//!
//! `scene` is the same run drawn as scenes of 32³ chunks, whose edits also
//! rebuild their colliders. Timings are observations, not gates.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use core_space::{ChunkDims, LocalVoxelCoord, WorldPos};
use core_voxel::VoxelValue;
use engine_spatial::{
    MaterialVoxel, SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyId, VoxelBodyPlan,
    VoxelBodyPose, VoxelCollisionScene, VoxelEdit, VoxelEditService,
};
use render_model::{
    MeshPayloadDescriptor, MeshPayloadSource, RenderDiff, RenderHandle, RenderMaterialDescriptor,
    Transform,
};
use render_projection::{
    voxel_material_id, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook, VoxelProjectionInstance,
    VoxelRenderProjector,
};
use voxel_bodies_fixture::{
    material::palette,
    replay::{hero_replay, Event},
    shots::Edit,
    stress::{
        block, crowd, crowd_moves, perforation, struck, sustained, sustained_room, COVERAGES,
    },
    Pose, VOXEL_SIZE,
};

const SHADE: f32 = 0.6;
const REPEATS: usize = 5;

fn main() {
    let runs = [
        ("firefight", hero_replay().ticks),
        (
            "sustained",
            struck(sustained_room(), Pose::at([0.0; 3]), sustained()),
        ),
        (
            "perforation",
            struck(
                block(),
                Pose::at([0.0; 3]),
                perforation().into_iter().map(|hit| vec![hit]),
            ),
        ),
        (
            "768 moving",
            std::iter::once(crowd(768, COVERAGES[0]))
                .chain((1..120).map(|tick| crowd_moves(768, tick, COVERAGES[0])))
                .collect(),
        ),
    ];
    println!(
        "{:<20} {:>8} {:>8} {:>8} {:>8} {:>7} {:>8} {:>8} {:>7} {:>8} {:>8}",
        "µs per changed tick",
        "create",
        "p50",
        "p95",
        "worst",
        "meshes",
        "KB p50",
        "KB all",
        "drawn",
        "groups",
        "tris"
    );
    for (name, ticks) in &runs {
        for edge in [8, 16, 32, 62] {
            report(&format!("{name} {edge}³"), ticks, || {
                Box::new(Blocks::new(edge))
            });
        }
        if *name != "768 moving" {
            report(&format!("{name} scene"), ticks, || {
                Box::new(Scenes::default())
            });
        }
    }
}

/// One way of drawing: the changes of a tick, timed, and the operations they
/// make.
trait Drawing {
    fn tick(&mut self, events: &[Event]) -> (Duration, Vec<RenderDiff>);
}

fn report(name: &str, ticks: &[Vec<Event>], make: impl Fn() -> Box<dyn Drawing>) {
    // Each tick's fastest repeat: the work is the same every time.
    let mut times = vec![Duration::MAX; ticks.len()];
    let mut sent = Vec::new();
    let mut held = BTreeMap::new();
    for repeat in 0..REPEATS {
        let mut drawing = make();
        for (tick, events) in ticks
            .iter()
            .enumerate()
            .filter(|(_, tick)| !tick.is_empty())
        {
            let (took, operations) = drawing.tick(events);
            times[tick] = times[tick].min(took);
            if repeat == 0 {
                let mut meshes = (0, 0);
                for operation in operations {
                    if let RenderDiff::ReplaceMeshPayload { payload, .. } = &operation {
                        meshes = (meshes.0 + 1, meshes.1 + bytes(payload));
                    }
                    hold(&mut held, operation);
                }
                sent.push(meshes);
            }
        }
    }
    let mut changed: Vec<_> = times[1..]
        .iter()
        .filter(|time| **time != Duration::MAX)
        .map(Duration::as_micros)
        .collect();
    changed.sort_unstable();
    let at = |values: &[u128], part: usize| values[(values.len() - 1) * part / 100];
    let later = &sent[1..];
    let mut sizes: Vec<_> = later.iter().map(|(_, bytes)| *bytes as u128).collect();
    sizes.sort_unstable();
    let groups: usize = held.values().map(|(groups, _)| groups).sum();
    let triangles: usize = held.values().map(|(_, triangles)| triangles).sum();
    println!(
        "{name:<20} {:>8} {:>8} {:>8} {:>8} {:>7.1} {:>8} {:>8} {:>7} {groups:>8} {triangles:>8}",
        times[0].as_micros(),
        at(&changed, 50),
        at(&changed, 95),
        at(&changed, 100),
        later.iter().map(|(meshes, _)| *meshes).sum::<usize>() as f64 / later.len() as f64,
        at(&sizes, 50) / 1024,
        sizes.iter().sum::<u128>() / 1024,
        held.len(),
    );
}

/// Groups and triangles of each mesh a renderer would hold.
fn hold(held: &mut BTreeMap<RenderHandle, (usize, usize)>, operation: RenderDiff) {
    match operation {
        RenderDiff::ReplaceMeshPayload { handle, payload } => {
            let triangles = payload.layout.index_count as usize / 3;
            held.insert(handle, (payload.groups.len(), triangles));
        }
        RenderDiff::Destroy { handle } => {
            held.remove(&handle);
        }
        _ => {}
    }
}

fn bytes(payload: &MeshPayloadDescriptor) -> usize {
    let MeshPayloadSource::Inline {
        positions,
        normals,
        uvs,
        colors,
        indices,
    } = &payload.source
    else {
        return 0;
    };
    let optional = [uvs, colors].map(|stream| stream.as_ref().map_or(0, |stream| stream.len()));
    4 * (positions.len() + normals.len() + indices.len() + optional.iter().sum::<usize>())
}

fn options() -> SurfaceMeshOptions {
    SurfaceMeshOptions {
        vertex_occlusion: SHADE,
        ..SurfaceMeshOptions::default()
    }
}

struct Blocks {
    bodies: VoxelBodies,
    ids: BTreeMap<u32, VoxelBodyId>,
    meshes: VoxelBodyDrawings,
    look: VoxelBodyLook,
    materials: BTreeMap<String, RenderMaterialDescriptor>,
}

impl Blocks {
    fn new(edge: u32) -> Self {
        let ids = || palette().map(|(id, _)| (u16::from(id), voxel_material_id(u16::from(id))));
        Self {
            bodies: VoxelBodies::default(),
            ids: BTreeMap::new(),
            meshes: VoxelBodyDrawings::new("body", edge, SurfaceMeshOptions::default()),
            look: VoxelBodyLook {
                corner_occlusion: SHADE,
                materials: ids().collect(),
                ..VoxelBodyLook::default()
            },
            materials: ids()
                .map(|(_, id)| (id.clone(), RenderMaterialDescriptor::plain(id)))
                .collect(),
        }
    }
}

impl Drawing for Blocks {
    fn tick(&mut self, events: &[Event]) -> (Duration, Vec<RenderDiff>) {
        let mut took = Duration::ZERO;
        let mut operations = Vec::new();
        let mut timed = |run: &mut dyn FnMut() -> Vec<RenderDiff>| {
            let started = Instant::now();
            operations.extend(run());
            took += started.elapsed();
        };
        for event in events {
            match event {
                Event::Create {
                    body, grid, pose, ..
                } => {
                    let [x, y, z] = grid.dims;
                    let values: Vec<_> = grid
                        .cells
                        .iter()
                        .map(|&material| match material {
                            0 => VoxelValue::EMPTY,
                            _ => VoxelValue::solid_raw(u16::from(material)),
                        })
                        .collect();
                    let dims = ChunkDims::new(x, y, z).unwrap();
                    let made = VoxelBody::new(dims, VOXEL_SIZE, &values).unwrap();
                    let id = self.bodies.insert(made.with_pose(body_pose(pose)));
                    self.ids.insert(*body, id);
                    let made = self.bodies.get(id).unwrap();
                    timed(&mut || {
                        let (look, way) = (self.look.clone(), VoxelBodyDrawing::Meshes);
                        self.meshes.show(id, made, look, way, None, |_| None)
                    });
                }
                Event::Edit { body, edit, .. } => {
                    let id = self.ids[body];
                    let Some(edit) = self
                        .bodies
                        .get(id)
                        .map(|body| plan(edit, body.dims().to_array()))
                        .and_then(|plan| self.bodies.commit(id, &plan))
                    else {
                        continue;
                    };
                    timed(&mut || self.meshes.edit(&edit, &self.bodies));
                }
                Event::Move { body, pose } => {
                    let (id, pose) = (self.ids[body], body_pose(pose));
                    if let Some(body) = self.bodies.get_mut(id) {
                        body.set_pose(pose);
                        timed(&mut || self.meshes.place(id, pose).collect());
                    }
                }
                Event::Destroy { body } => {
                    if let Some(id) = self.ids.remove(body) {
                        self.bodies.remove(id);
                        timed(&mut || self.meshes.release(id));
                    }
                }
                Event::Freed { .. } | Event::MoveProp { .. } => {}
            }
        }
        let materials = &self.materials;
        timed(&mut || {
            let drawn = self.meshes.draw(&self.bodies, |id| materials.get(id));
            drawn.unwrap().0
        });
        (took, operations)
    }
}

fn plan(edit: &Edit, dims: [u32; 3]) -> VoxelBodyPlan {
    let cell = |index: u32| {
        let [x, y, _] = dims;
        LocalVoxelCoord::new(index % x, index / x % y, index / (x * y))
    };
    VoxelBodyPlan {
        destroyed: edit.removed.iter().map(|&index| cell(index)).collect(),
        repainted: edit
            .painted
            .iter()
            .map(|&(index, material)| (cell(index), VoxelValue::solid_raw(u16::from(material))))
            .collect(),
        ..VoxelBodyPlan::default()
    }
}

fn body_pose(pose: &Pose) -> VoxelBodyPose {
    let [x, y, z] = pose.translation;
    VoxelBodyPose {
        translation: WorldPos::new(x, y, z),
        rotation: pose.rotation,
    }
}

#[derive(Default)]
struct Scenes {
    scenes: BTreeMap<u32, (VoxelCollisionScene, Transform, [u32; 3])>,
    projector: VoxelRenderProjector,
}

impl Drawing for Scenes {
    fn tick(&mut self, events: &[Event]) -> (Duration, Vec<RenderDiff>) {
        let mut took = Duration::ZERO;
        for event in events {
            match event {
                Event::Create {
                    body, grid, pose, ..
                } => {
                    let solids: Vec<_> = (0..grid.cells.len())
                        .filter(|&index| grid.cells[index] != 0)
                        .map(|index| MaterialVoxel {
                            address: grid.cell(index).map(i64::from),
                            material_slot: u16::from(grid.cells[index]),
                            state: 0,
                        })
                        .collect();
                    let started = Instant::now();
                    let scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
                        VOXEL_SIZE,
                        32,
                        solids,
                        options(),
                    )
                    .unwrap();
                    took += started.elapsed();
                    self.scenes
                        .insert(*body, (scene, transform(pose), grid.dims));
                }
                Event::Edit { body, edit, .. } => {
                    let (scene, _, dims) = self.scenes.get_mut(body).unwrap();
                    let plan = plan(edit, *dims);
                    let address = |cell: LocalVoxelCoord| cell.to_array().map(i64::from);
                    let edits: Vec<_> = plan
                        .destroyed
                        .iter()
                        .map(|&cell| VoxelEdit::Clear {
                            address: address(cell),
                        })
                        .chain(plan.repainted.iter().zip(&edit.painted).map(
                            |(&(cell, _), &(_, material))| VoxelEdit::Set {
                                address: address(cell),
                                material_slot: u16::from(material),
                            },
                        ))
                        .collect();
                    let started = Instant::now();
                    VoxelEditService::apply(scene, &edits).unwrap();
                    took += started.elapsed();
                }
                Event::Move { body, pose } => {
                    self.scenes.get_mut(body).unwrap().1 = transform(pose);
                }
                Event::Destroy { body } => {
                    self.scenes.remove(body);
                }
                Event::Freed { .. } | Event::MoveProp { .. } => {}
            }
        }
        let started = Instant::now();
        let instances: Vec<_> = self
            .scenes
            .iter()
            .map(|(body, (scene, transform, _))| VoxelProjectionInstance {
                instance_id: format!("body-{body}"),
                asset_id: format!("body-{body}"),
                transform: *transform,
                scene,
            })
            .collect();
        let operations = self
            .projector
            .project(&instances, &BTreeMap::new())
            .frame
            .ops;
        (took + started.elapsed(), operations)
    }
}

fn transform(pose: &Pose) -> Transform {
    Transform {
        translation: pose.translation.map(|part| part as f32),
        rotation: pose.rotation.map(|part| part as f32),
        scale: [1.0; 3],
    }
}
