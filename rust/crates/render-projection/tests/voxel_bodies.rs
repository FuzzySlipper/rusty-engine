//! Voxel bodies drawn as cube meshes: which blocks an edit sends, and that the
//! retained meshes are always those of the bodies as they are.

use std::collections::{BTreeMap, BTreeSet};

use core_space::{ChunkDims, Direction6, LocalVoxelCoord, VoxelCoord, WorldPos};
use core_voxel::VoxelValue;
use engine_spatial::{
    SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyEdit, VoxelBodyId, VoxelBodyPlan,
    VoxelBodyPose,
};
use render_model::{
    MeshPayloadDescriptor, MeshPayloadSource, RenderDiff, RenderHandle, RenderMaterialDescriptor,
    TextureFilter, TextureWrap, Transform, VoxelSurfaceAlphaModeDescriptor, VoxelSurfaceDescriptor,
    VoxelSurfaceMappingDescriptor,
};
use render_projection::{VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook, VoxelBodyMeshReadout};

const EDGE: u32 = 8;

fn cell(x: u32, y: u32, z: u32) -> LocalVoxelCoord {
    LocalVoxelCoord::new(x, y, z)
}

fn block(size: u32) -> VoxelBody {
    let dims = ChunkDims::new(size, size, size).unwrap();
    let values: Vec<_> = (0..dims.volume())
        .map(|index| VoxelValue::solid_raw(1 + (index / 37 % 3) as u16))
        .collect();
    VoxelBody::new(dims, 0.25, &values)
        .unwrap()
        .with_texture_origin(VoxelCoord::new(1000, -7, 40))
}

type Materials = BTreeMap<String, RenderMaterialDescriptor>;

/// Materials tiled every `cells` cells.
fn materials(cells: f32) -> Materials {
    (1..=3)
        .map(|slot| {
            let material = RenderMaterialDescriptor {
                voxel_surface: Some(VoxelSurfaceDescriptor {
                    schema_version: 1,
                    filter: TextureFilter::Linear,
                    wrap: TextureWrap::Repeat,
                    alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
                    mapping: VoxelSurfaceMappingDescriptor::Repeat {
                        texture: "texture/tile".to_owned(),
                        texture_version: 1,
                        texture_identity: "tile".to_owned(),
                        tile_scale_cells: [cells; 2],
                        tile_origin_cells: [0.0; 2],
                    },
                }),
                ..RenderMaterialDescriptor::plain(format!("material/{slot}"))
            };
            (material.id.clone(), material)
        })
        .collect()
}

fn look() -> VoxelBodyLook {
    VoxelBodyLook {
        materials: (1..=3)
            .map(|slot| (slot, format!("material/{slot}")))
            .collect(),
        corner_occlusion: 0.5,
        ..VoxelBodyLook::default()
    }
}

/// What the renderer holds: each body's root transform and its meshes by the
/// corner their bounds start at.
#[derive(Default)]
struct Retained {
    assets: BTreeSet<String>,
    roots: BTreeMap<RenderHandle, Transform>,
    meshes: BTreeMap<RenderHandle, (RenderHandle, Option<MeshPayloadDescriptor>)>,
}

impl Retained {
    fn apply(&mut self, operations: Vec<RenderDiff>) {
        for operation in operations {
            match operation {
                RenderDiff::Create {
                    handle,
                    parent: None,
                    node,
                } => assert!(self.roots.insert(handle, node.transform).is_none()),
                RenderDiff::DefineStaticMesh { asset } => {
                    asset.validate().unwrap();
                    assert!(self.assets.insert(asset.asset));
                }
                RenderDiff::CreateStaticMeshInstance {
                    handle,
                    parent: Some(root),
                    instance,
                } => {
                    instance.validate().unwrap();
                    assert_eq!(instance.transform, Transform::IDENTITY);
                    assert!(self.assets.contains(&instance.asset));
                    assert!(self.roots.contains_key(&root));
                    assert!(self.meshes.insert(handle, (root, None)).is_none());
                }
                RenderDiff::Update {
                    handle,
                    transform: Some(transform),
                    ..
                } => *self.roots.get_mut(&handle).unwrap() = transform,
                RenderDiff::ReplaceMeshPayload { handle, payload } => {
                    payload.validate().unwrap();
                    self.meshes.get_mut(&handle).unwrap().1 = Some(payload);
                }
                RenderDiff::Destroy { handle } => {
                    if self.roots.remove(&handle).is_some() {
                        self.meshes.retain(|_, (root, _)| *root != handle);
                    } else {
                        assert!(self.meshes.remove(&handle).is_some());
                    }
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    /// The scene without its handles, which count up over a run.
    fn scene(&self) -> Vec<(Transform, Vec<MeshPayloadDescriptor>)> {
        let mut scene: Vec<_> = self
            .roots
            .iter()
            .map(|(root, transform)| {
                let mut meshes: Vec<_> = self
                    .meshes
                    .values()
                    .filter(|(of, _)| of == root)
                    .map(|(_, mesh)| mesh.clone().expect("a mesh for every block"))
                    .collect();
                meshes.sort_by(|a, b| format!("{:?}", a.source).cmp(&format!("{:?}", b.source)));
                (*transform, meshes)
            })
            .collect();
        scene.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
        scene
    }
}

/// Bodies drawn, and what the renderer holds of them.
struct Drawing {
    meshes: VoxelBodyDrawings,
    retained: Retained,
}

impl Drawing {
    /// Shows every one of `bodies`.
    fn of(bodies: &VoxelBodies, materials: &Materials) -> Self {
        let mut drawing = Self {
            meshes: VoxelBodyDrawings::new("body", EDGE, SurfaceMeshOptions::default()),
            retained: Retained::default(),
        };
        for (id, body) in bodies.iter() {
            let shown =
                drawing
                    .meshes
                    .show(id, body, look(), VoxelBodyDrawing::Meshes, None, |_| true);
            drawing.retained.apply(shown);
        }
        drawing.draw(bodies, materials);
        drawing
    }

    fn edit(&mut self, edit: &VoxelBodyEdit, bodies: &VoxelBodies) {
        self.retained.apply(self.meshes.edit(edit, bodies));
    }

    fn draw(&mut self, bodies: &VoxelBodies, materials: &Materials) -> VoxelBodyMeshReadout {
        let (operations, readout) = self.meshes.draw(bodies, |id| materials.get(id)).unwrap();
        self.retained.apply(operations);
        readout
    }
}

fn destroy(bodies: &mut VoxelBodies, id: VoxelBodyId, cells: &[LocalVoxelCoord]) -> VoxelBodyEdit {
    let plan = VoxelBodyPlan {
        destroyed: cells.to_vec(),
        ..VoxelBodyPlan::default()
    };
    bodies.commit(id, &plan).unwrap()
}

#[test]
fn an_edit_sends_the_blocks_that_read_it() {
    let materials = materials(4.0);
    for (hit, touched) in [
        (cell(11, 10, 11), 1),
        (cell(8, 11, 11), 2),
        (cell(8, 8, 11), 4),
        (cell(8, 8, 8), 8),
        (cell(7, 7, 7), 8),
        (cell(0, 0, 0), 2),
    ] {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(block(24));
        let mut drawing = Drawing::of(&bodies, &materials);
        // The block in the middle shows nothing.
        assert_eq!(drawing.meshes.mesh_count(id), 26);
        assert_eq!(
            drawing.draw(&bodies, &materials),
            VoxelBodyMeshReadout::default()
        );

        // Two edits before one drawing mesh a block once.
        let edit = destroy(&mut bodies, id, &[hit]);
        drawing.edit(&edit, &bodies);
        let edit = destroy(&mut bodies, id, &[cell(11, 11, 11), cell(12, 11, 11)]);
        drawing.edit(&edit, &bodies);
        let after = drawing.draw(&bodies, &materials);
        assert_eq!(after.meshed_regions, touched, "a hit at {hit:?}");
    }
}

#[test]
fn incremental_drawing_is_that_of_a_fresh_one() {
    let materials = materials(4.0);
    let mut bodies = VoxelBodies::default();
    let first = bodies.insert(block(24));
    let mut drawing = Drawing::of(&bodies, &materials);
    let mut random = 12181_u64;
    let mut below = |count: u32| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % u64::from(count)) as u32
    };
    for step in 0..40 {
        // Two edits before some drawings.
        for _ in 0..1 + step % 2 {
            let Some(body) = bodies.get(first) else { break };
            let centre = [below(24), below(24), below(24)];
            let (mut near, mut ring, mut slab) = (vec![], vec![], vec![]);
            for at in body.solid().iter() {
                let apart: u32 = at
                    .to_array()
                    .iter()
                    .zip(centre)
                    .map(|(a, b)| a.abs_diff(b).pow(2))
                    .sum();
                match apart {
                    0..=9 => near.push(at),
                    10..=16 => ring.push((at, VoxelValue::solid_raw(3))),
                    _ if step == 20 && at.y >= 16 => slab.push(at),
                    _ => {}
                }
            }
            let plan = VoxelBodyPlan {
                destroyed: near,
                repainted: ring,
                children: if slab.is_empty() { vec![] } else { vec![slab] },
                rubble: vec![],
            };
            if let Some(edit) = bodies.commit(first, &plan) {
                drawing.edit(&edit, &bodies);
            }
        }
        if step % 3 == 0 {
            let pose = VoxelBodyPose::at(WorldPos::new(f64::from(step), 0.0, 0.0));
            if let Some(body) = bodies.get_mut(first) {
                body.set_pose(pose);
                let moved = drawing.meshes.place(first, pose).collect();
                drawing.retained.apply(moved);
            }
        }
        drawing.draw(&bodies, &materials);
        let fresh = Drawing::of(&bodies, &materials);
        assert!(
            drawing.retained.scene() == fresh.retained.scene(),
            "after step {step}"
        );
    }
    let pieces = bodies.iter().len();
    assert!(pieces > 1);
    drawing.retained.apply(drawing.meshes.release(first));
    assert_eq!(drawing.retained.roots.len(), pieces - 1);
    // Its last cell gone, a body goes with the edit.
    let (last, body) = bodies.iter().last().unwrap();
    let cells: Vec<_> = body.solid().iter().collect();
    let edit = destroy(&mut bodies, last, &cells);
    drawing.edit(&edit, &bodies);
    assert_eq!(drawing.retained.roots.len(), pieces - 2);
}

#[test]
fn a_moved_body_moves_its_root_alone() {
    let materials = materials(4.0);
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(block(16));
    let mut drawing = Drawing::of(&bodies, &materials);
    let pose = VoxelBodyPose {
        translation: WorldPos::new(1.0, 2.0, 3.0),
        rotation: [0.0, 0.6, 0.0, 0.8],
    };
    let moved = drawing.meshes.place(id, pose).collect();
    drawing.retained.apply(moved);
    let root = drawing.meshes.handle(id).unwrap();
    assert_eq!(drawing.retained.roots[&root].translation, [1.0, 2.0, 3.0]);
    assert_eq!(drawing.draw(&bodies, &materials).meshed_regions, 0);
}

/// Every corner a body draws, as the parent's cells, with its tile coordinates.
fn placed(mesh: &MeshPayloadDescriptor, offset: [f32; 3]) -> Vec<([i32; 6], [f32; 2])> {
    let MeshPayloadSource::CubeFaces(cubes) = &mesh.source else {
        panic!("a mesh of cubes")
    };
    let faces = cubes.faces.iter().zip(cubes.vertices());
    faces
        .flat_map(|(face, vertices)| vertices.map(|vertex| (svc_cube_faces::normal(*face), vertex)))
        .map(|(normal, vertex)| {
            let key = std::array::from_fn(|part| match part {
                0..3 => (vertex.position[part] / 0.25 + offset[part]).round() as i32,
                _ => normal[part - 3].round() as i32,
            });
            (key, vertex.tile)
        })
        .collect()
}

#[test]
fn a_piece_keeps_the_texture_it_had() {
    let materials = materials(4.0);
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(block(24));
    let mut drawing = Drawing::of(&bodies, &materials);
    let before = drawing.retained.scene().remove(0).1;
    let loose = bodies
        .get(id)
        .unwrap()
        .solid()
        .iter()
        .filter(|at| at.x >= 5 && at.y >= 13)
        .collect();
    let plan = VoxelBodyPlan {
        children: vec![loose],
        ..VoxelBodyPlan::default()
    };
    let edit = bodies.commit(id, &plan).unwrap();
    let child = edit.children[0].clone();
    drawing.edit(&edit, &bodies);
    drawing.draw(&bodies, &materials);
    drawing.retained.apply(drawing.meshes.release(id));
    let after = drawing.retained.scene().remove(0).1;

    let whole: BTreeMap<_, _> = before
        .iter()
        .flat_map(|mesh| placed(mesh, [0.0; 3]))
        .collect();
    let offset = child.offset.to_array().map(|at| at as f32);
    let mut compared = 0;
    for (corner, uv) in after.iter().flat_map(|mesh| placed(mesh, offset)) {
        if let Some(had) = whole.get(&corner) {
            // The same texel: whole tiles apart at most.
            for axis in 0..2 {
                let tiles = (uv[axis] - had[axis]) / 4.0;
                assert!((tiles - tiles.round()).abs() < 1e-4, "{corner:?}");
            }
            compared += 1;
        }
    }
    assert!(compared > 50, "{compared} corners compared");
}

#[test]
fn a_changed_tile_repeat_draws_every_body_again() {
    let mut bodies = VoxelBodies::default();
    bodies.insert(block(16));
    let mut drawing = Drawing::of(&bodies, &materials(4.0));
    let again = drawing.draw(&bodies, &materials(3.0));
    assert_eq!(again.meshed_regions, 1);
}

#[test]
fn the_corners_are_as_dark_as_the_look_says() {
    let mut bodies = VoxelBodies::default();
    // A cell standing on a floor darkens the floor's corners beside it.
    let dims = ChunkDims::new(3, 2, 3).unwrap();
    let cells: Vec<_> = (0..18)
        .map(|index| match index {
            10 | 0..=2 | 6..=8 | 12..=14 => VoxelValue::solid_raw(1),
            _ => VoxelValue::EMPTY,
        })
        .collect();
    let id = bodies.insert(VoxelBody::new(dims, 0.25, &cells).unwrap());
    let darkest = |corner_occlusion: f32| {
        let mut meshes = VoxelBodyDrawings::new("body", EDGE, SurfaceMeshOptions::default());
        let look = VoxelBodyLook {
            corner_occlusion,
            ..look()
        };
        meshes.show(
            id,
            bodies.get(id).unwrap(),
            look,
            VoxelBodyDrawing::Meshes,
            None,
            |_| true,
        );
        let (operations, _) = meshes.draw(&bodies, |_| None).unwrap();
        let payload = operations.iter().find_map(|operation| match operation {
            RenderDiff::ReplaceMeshPayload { payload, .. } => Some(payload),
            _ => None,
        });
        let MeshPayloadSource::CubeFaces(cubes) = &payload.unwrap().source else {
            panic!("a mesh of cubes")
        };
        cubes.shape.corner_light?;
        let vertices = cubes.vertices().flatten();
        vertices.map(|vertex| vertex.light).reduce(f32::min)
    };
    assert_eq!(darkest(0.0), None);
    let (half, full) = (darkest(0.5).unwrap(), darkest(1.0).unwrap());
    assert!(full < half && half < 1.0, "{full} {half}");
}

#[test]
fn a_see_through_cell_does_not_hide_the_face_behind_it() {
    const GLASS: u16 = 2;
    let mut bodies = VoxelBodies::default();
    let cells = [1, GLASS, GLASS].map(VoxelValue::solid_raw);
    let dims = ChunkDims::new(3, 1, 1).unwrap();
    let id = bodies.insert(VoxelBody::new(dims, 0.25, &cells).unwrap());
    let triangles = |see_through: BTreeSet<u16>| {
        let mut meshes = VoxelBodyDrawings::new("body", EDGE, SurfaceMeshOptions::default());
        let look = VoxelBodyLook {
            see_through,
            ..look()
        };
        meshes.show(
            id,
            bodies.get(id).unwrap(),
            look,
            VoxelBodyDrawing::Meshes,
            None,
            |_| true,
        );
        meshes.draw(&bodies, |_| None).unwrap().1.triangles
    };
    // One more face, the first cell's; none between the two of glass.
    let hidden = triangles(BTreeSet::new());
    assert_eq!(triangles(BTreeSet::from([GLASS])), hidden + 2);
}

#[test]
fn a_body_of_two_blocks_a_side_is_one_mesh() {
    let materials = materials(4.0);
    for (size, blocks) in [(2 * EDGE, 1), (2 * EDGE + 1, 26)] {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(block(size));
        let drawing = Drawing::of(&bodies, &materials);
        assert_eq!(drawing.meshes.mesh_count(id), blocks);
    }
}

#[test]
fn a_face_draws_with_its_own_material() {
    let materials = materials(4.0);
    let mut bodies = VoxelBodies::default();
    let dims = ChunkDims::new(4, 4, 4).unwrap();
    let body = VoxelBody::new(dims, 0.25, &[VoxelValue::solid_raw(1); 64]).unwrap();
    let id = bodies.insert(body);
    let mut meshes = VoxelBodyDrawings::new("body", EDGE, SurfaceMeshOptions::default());
    let mut draw = |look: VoxelBodyLook| {
        let mut operations = meshes.show(
            id,
            bodies.get(id).unwrap(),
            look,
            VoxelBodyDrawing::Meshes,
            None,
            |_| true,
        );
        let (drawn, readout) = meshes.draw(&bodies, |id| materials.get(id)).unwrap();
        operations.extend(drawn);
        (operations, readout)
    };
    let topped = VoxelBodyLook {
        materials: BTreeMap::from([(1, "material/1".to_owned())]),
        face_materials: BTreeMap::from([((1, 0, Direction6::PosY), "material/2".to_owned())]),
        ..VoxelBodyLook::default()
    };
    let (operations, _) = draw(topped);
    let [RenderDiff::Create { .. }, RenderDiff::DefineStaticMesh { .. }, RenderDiff::CreateStaticMeshInstance { instance, .. }, RenderDiff::ReplaceMeshPayload { payload, .. }] =
        &operations[..]
    else {
        panic!("{operations:?}")
    };
    let mut drawn = BTreeMap::new();
    for group in &payload.groups {
        let material = &instance.material_overrides[usize::from(group.material_slot)];
        assert_eq!(material.slot, group.material_slot);
        *drawn.entry(material.material.as_str()).or_insert(0) += group.count / 6;
    }
    assert_eq!(
        drawn,
        BTreeMap::from([("material/1", 5), ("material/2", 1)])
    );

    // Shown again in another look, it is drawn anew.
    let (operations, readout) = draw(VoxelBodyLook::default());
    assert!(matches!(operations[0], RenderDiff::Destroy { .. }));
    assert_eq!(readout.published_meshes, 1);
    assert_eq!(readout.unbound_slots, BTreeSet::from([1]));
}
