//! The shared firefight played through the product's calls: every recorded cut
//! as a batch of brushes, its pieces found by the service, drawn as meshes.

use core_space::ChunkDims;
use core_voxel::VoxelValue;
use render_model::MeshPayloadSource;
use voxel_bodies_fixture::{
    corridor::corridor,
    material::{material, palette},
    replay::{hero_replay, Event, Stage, RUBBLE},
    Grid, Pose, VOXEL_SIZE,
};

use super::*;

/// A drawn block: its faces, where it is and its groups' ranges.
type Block = (Vec<[u32; 2]>, [i32; 3], Vec<(u32, u32)>);

/// The blocks a list of operations leaves on the screen, in a stable order.
fn blocks(operations: &[RenderDiff]) -> Vec<Block> {
    let mut blocks: Vec<Block> = operations
        .iter()
        .filter_map(|operation| match operation {
            RenderDiff::ReplaceMeshPayload { payload, .. } => Some(payload),
            _ => None,
        })
        .map(|payload| {
            let MeshPayloadSource::CubeFaces(cubes) = &payload.source else {
                panic!("a mesh of cubes")
            };
            (
                cubes.faces.to_vec(),
                cubes.shape.base,
                payload
                    .groups
                    .iter()
                    .map(|group| (group.start, group.count))
                    .collect(),
            )
        })
        .collect();
    blocks.sort_unstable();
    blocks
}

/// The blocks of `stage` drawn at once, by nothing that saw the run.
fn fresh(stage: &Stage) -> Vec<Block> {
    let mut bodies = VoxelBodies::default();
    let mut meshes = VoxelBodyDrawings::new(
        "body",
        VOXEL_BODY_REGION_EDGE,
        SurfaceMeshOptions::default(),
    );
    for staged in stage.bodies.values() {
        let [x, y, z] = staged.grid.dims;
        let values: Vec<_> = staged
            .grid
            .cells
            .iter()
            .map(|&material| match material {
                0 => VoxelValue::EMPTY,
                _ => VoxelValue::solid_raw(material.into()),
            })
            .collect();
        let dims = ChunkDims::new(x, y, z).unwrap();
        let id = bodies.insert(VoxelBody::new(dims, VOXEL_SIZE, &values).unwrap());
        meshes.show(
            id,
            bodies.get(id).unwrap(),
            all_materials(),
            VoxelBodyDrawing::Meshes,
            None,
            |_| true,
        );
    }
    blocks(&meshes.draw(&bodies, |_| None).unwrap().0)
}

fn all_materials() -> VoxelBodyLook {
    VoxelBodyLook {
        materials: palette()
            .map(|(slot, _)| (slot.into(), format!("material/{slot:03}")))
            .collect(),
        ..VoxelBodyLook::default()
    }
}

fn placed(pose: &Pose) -> NativeTransform {
    let [x, y, z] = pose.translation;
    native_pose(VoxelBodyPose {
        translation: WorldPos::new(x, y, z),
        rotation: pose.rotation,
    })
}

fn native_cell([x, y, z]: [u32; 3]) -> NativeVoxelBodyCell {
    NativeVoxelBodyCell { x, y, z }
}

/// A brush that covers one cell of a body's own grid.
fn dab(cell: [u32; 3], power: f32, scorch: f32) -> NativeVoxelBodyBrush {
    let middle = |at: u32| ((f64::from(at) + 0.5) * VOXEL_SIZE) as f32;
    let half = 0.4 * VOXEL_SIZE as f32;
    NativeVoxelBodyBrush {
        space: NativeVoxelBodySpace::Body,
        shape: NativeVoxelBodyBrushShape::Box,
        center: NativeVec3 {
            x: middle(cell[0]),
            y: middle(cell[1]),
            z: middle(cell[2]),
        },
        half_extents: NativeVec3 {
            x: half,
            y: half,
            z: half,
        },
        power,
        scorch,
        ..NativeVoxelBodyBrush::default()
    }
}

impl Game {
    fn stand(&self, name: &str, grid: &Grid, pose: &Pose) -> u64 {
        let slots: Vec<u32> = grid.cells.iter().map(|&slot| slot.into()).collect();
        let support: Vec<_> = corridor()
            .iter()
            .find(|body| body.name == name)
            .into_iter()
            .flat_map(|body| &body.anchors)
            .map(|anchor| NativeVoxelBodyRegion {
                min: native_cell(anchor.min),
                max: native_cell(anchor.max),
            })
            .collect();
        let request = NativeVoxelBodyCreateRequest {
            size: native_cell(grid.dims),
            cell_size: VOXEL_SIZE,
            transform: placed(pose),
            texture_origin: NativeVoxelAddress::default(),
            surface_session: NativeOptionalSpatialSession::default(),
            densities: null(),
            densities_len: 0,
            crossings: null(),
            crossings_len: 0,
            material_slots: slots.as_ptr(),
            material_slots_len: slots.len(),
            states: null(),
            states_len: 0,
            support_cells: support.as_ptr(),
            support_cells_len: support.len(),
            protected_cells: null(),
            protected_cells_len: 0,
        };
        let mut body = NativeVoxelBodyHandle::default();
        let bodies = self.bodies();
        let code = unsafe { (bodies.create)(bodies.context, &request, &mut body, null_mut()) };
        assert_eq!(code, ABI_OK);
        body.value
    }

    /// Strikes a body with `brushes` at once; the pieces, with their offsets.
    fn strike(&self, body: u64, brushes: &[NativeVoxelBodyBrush]) -> Vec<(u64, [u32; 3])> {
        let scorches: Vec<_> = palette()
            .map(|(slot, material)| (slot, material.scorched))
            .filter(|(slot, scorched)| slot != scorched)
            .map(|(slot, scorched)| NativeVoxelBodyScorch {
                material_slot: slot.into(),
                variant: 0,
                to_material_slot: scorched.into(),
                to_variant: 0,
            })
            .collect();
        let request = NativeVoxelBodyEditRequest {
            body: NativeVoxelBodyReference { value: body },
            brushes: brushes.as_ptr(),
            brushes_len: brushes.len(),
            resistances: null(),
            resistances_len: 0,
            scorches: scorches.as_ptr(),
            scorches_len: scorches.len(),
            impulses: null(),
            impulses_len: 0,
            cells: std::ptr::null(),
            cells_len: 0,
            shatters: std::ptr::null(),
            shatters_len: 0,
            jolts: std::ptr::null(),
            jolts_len: 0,
            burst: 0.0,
            split: true,
            rubble_below: RUBBLE as u32,
            ..Default::default()
        };
        let bodies = self.bodies();
        let mut result = std::mem::MaybeUninit::<NativeVoxelBodyEditResult>::zeroed();
        // SAFETY: a zeroed result is one of null arrays and no body.
        let result = unsafe {
            let code = (bodies.edit)(bodies.context, &request, result.as_mut_ptr(), null_mut());
            assert_eq!(code, ABI_OK);
            result.assume_init()
        };
        assert!(result.changed);
        if result.pieces_len == 0 {
            return Vec::new();
        }
        let pieces = unsafe { std::slice::from_raw_parts(result.pieces, result.pieces_len) };
        pieces
            .iter()
            .map(|piece| {
                let NativeVoxelBodyCell { x, y, z } = piece.offset;
                (piece.body.value, [x, y, z])
            })
            .collect()
    }

    fn move_to(&self, body: u64, pose: &Pose) {
        let bodies = self.bodies();
        let request = NativeVoxelBodyPoseRequest {
            body: NativeVoxelBodyReference { value: body },
            transform: placed(pose),
        };
        let mut readout = NativeVoxelBodyReadout::default();
        let code = unsafe { (bodies.set_pose)(bodies.context, request, &mut readout, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    fn drawn_blocks(&self) -> Vec<Block> {
        blocks(&self.scene())
    }
}

#[test]
fn the_firefight_draws_as_its_cells_were_recorded() {
    let replay = hero_replay();
    let mut game = Game::new();
    let (presentation, _) = game.call(|game| {
        let bound: Vec<_> = palette()
            .map(|(slot, _)| NativeVoxelSceneMaterialBinding {
                material_slot: slot.into(),
                material: game.material(),
            })
            .collect();
        let request = NativeVoxelBodyPresentationCreateRequest {
            drawing: NativeVoxelBodyDrawing::Meshes,
            ..look(&bound)
        };
        let mut presentation = NativeVoxelBodyPresentationHandle::default();
        let bodies = game.bodies();
        let code = unsafe {
            (bodies.create_presentation)(bodies.context, &request, &mut presentation, null_mut())
        };
        assert_eq!(code, ABI_OK);
        presentation
    });
    let mut bodies: BTreeMap<u32, u64> = BTreeMap::new();
    let mut stage = Stage::default();
    let mut pieces_seen = 0;
    for (tick, events) in replay.ticks.iter().enumerate() {
        // The pieces of the tick: the service finds them by itself.
        let children: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Create {
                    body,
                    grid,
                    parent: Some((parent, offset)),
                    ..
                } => Some((*body, *parent, *offset, grid)),
                _ => None,
            })
            .collect();
        let mut cut = false;
        game.call(|game| {
            for event in events {
                match event {
                    Event::Create {
                        body,
                        name,
                        grid,
                        pose,
                        parent: None,
                        ..
                    } => {
                        let stands = game.stand(name, grid, pose);
                        game.show(presentation, stands, true);
                        bodies.insert(*body, stands);
                    }
                    Event::Edit { body, edit, .. } => {
                        let grid = &stage.bodies[body].grid;
                        // What a cell that left in a piece is there.
                        let in_a_piece = |cell: [u32; 3]| {
                            children
                                .iter()
                                .filter(|(_, parent, ..)| parent == body)
                                .find_map(|(_, _, offset, piece)| {
                                    let own = [0, 1, 2]
                                        .map(|axis: usize| cell[axis].wrapping_sub(offset[axis]));
                                    let inside = (0..3).all(|axis| own[axis] < piece.dims[axis]);
                                    inside.then_some(())?;
                                    Some(piece.cells[piece.index(own)]).filter(|&held| held != 0)
                                })
                        };
                        let mut painted = edit.painted.clone();
                        let mut brushes = Vec::new();
                        for &index in &edit.removed {
                            let cell = grid.cell(index as usize);
                            match in_a_piece(cell) {
                                None => brushes.push(dab(cell, 1.0, -1.0)),
                                Some(held) if held != grid.cells[index as usize] => {
                                    painted.push((index, held));
                                }
                                Some(_) => {}
                            }
                        }
                        for (index, painted) in painted {
                            let index = index as usize;
                            assert_eq!(material(grid.cells[index]).scorched, painted);
                            brushes.push(dab(grid.cell(index), -1.0, 0.0));
                        }
                        let found = game.strike(bodies[body], &brushes);
                        let recorded = children.iter().filter(|child| child.1 == *body);
                        assert_eq!(found.len(), recorded.clone().count(), "tick {tick}");
                        for (child, _, offset, _) in recorded {
                            let piece = found.iter().find(|(_, at)| at == offset);
                            bodies.insert(*child, piece.expect("the recorded piece").0);
                        }
                        pieces_seen += found.len();
                        cut = true;
                    }
                    Event::Move { body, pose } => game.move_to(bodies[body], pose),
                    Event::Destroy { body } => panic!("body {body} does not end in this run"),
                    Event::Create { .. } | Event::Freed { .. } | Event::MoveProp { .. } => {}
                }
            }
        });
        for event in events {
            stage.apply(event);
        }
        if cut || tick + 1 == replay.ticks.len() {
            assert!(game.drawn_blocks() == fresh(&stage), "after tick {tick}");
        }
    }
    assert_eq!(pieces_seen, 1);
    assert_eq!(game.shown(presentation) as usize, stage.bodies.len());
}
