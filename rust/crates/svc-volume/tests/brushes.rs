//! Batches of brushes against the plain answers of the fixture's grid.

use std::collections::BTreeSet;

use core_space::{ChunkDims, LocalVoxelCoord, WorldPos};
use core_voxel::{VoxelMaterialId, VoxelShape, VoxelState, VoxelValue};
use svc_volume::{
    VacatedTo, VoxelBodies, VoxelBody, VoxelBodyBatch, VoxelBodyEdit, VoxelBodyId, VoxelBodyMotion,
    VoxelBodyPose, VoxelBrush, VoxelBrushShape, VoxelPieces, VoxelScorch,
};
use voxel_bodies_fixture::controls::{StructuralControl, CONTROLS, PILLAR};
use voxel_bodies_fixture::{CellBox, Grid, VOXEL_SIZE};

const SPLIT: VoxelPieces = VoxelPieces::Split { rubble_below: 0 };

fn l([x, y, z]: [u32; 3]) -> LocalVoxelCoord {
    LocalVoxelCoord::new(x, y, z)
}

fn body(grid: &Grid) -> VoxelBody {
    let [x, y, z] = grid.dims;
    let value = |&byte: &u8| match byte {
        0 => VoxelValue::EMPTY,
        slot => VoxelValue::solid_raw(slot.into()),
    };
    let values: Vec<_> = grid.cells.iter().map(value).collect();
    VoxelBody::new(ChunkDims::new(x, y, z).unwrap(), VOXEL_SIZE, &values).unwrap()
}

fn sphere(center: [f64; 3], radius: f64) -> VoxelBrush {
    VoxelBrush {
        center: center.map(|at| at * VOXEL_SIZE),
        shape: VoxelBrushShape::Sphere {
            radius: radius * VOXEL_SIZE,
        },
        power: Some(0.0),
        scorch: None,
    }
}

fn cut_box(cells: CellBox) -> VoxelBrush {
    let half = |axis: usize| f64::from(cells.max[axis] - cells.min[axis]) * 0.5 * VOXEL_SIZE;
    let middle = |axis: usize| f64::from(cells.max[axis] + cells.min[axis]) * 0.5 * VOXEL_SIZE;
    VoxelBrush {
        center: std::array::from_fn(middle),
        shape: VoxelBrushShape::Box {
            half_extents: std::array::from_fn(half),
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        power: Some(0.0),
        scorch: None,
    }
}

fn went(edit: &VoxelBodyEdit, to: VacatedTo) -> BTreeSet<[u32; 3]> {
    edit.vacated
        .iter()
        .filter(|vacated| vacated.to == to)
        .map(|vacated| vacated.cell.to_array())
        .collect()
}

fn anchored(control: &StructuralControl) -> VoxelBody {
    let grid = control.grid();
    let anchors = (0..grid.cells.len())
        .map(|index| grid.cell(index))
        .filter(|&cell| control.is_anchor(cell))
        .map(l);
    body(&grid).with_support(anchors)
}

#[test]
fn the_structural_controls_split_as_stated() {
    for control in CONTROLS {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(anchored(&control));
        let mut brushes = vec![sphere(control.cut.centre, control.cut.radius)];
        brushes.extend(control.removed_boxes.iter().copied().map(cut_box));
        let edit = bodies
            .edit(
                id,
                &VoxelBodyBatch {
                    brushes: &brushes,
                    pieces: SPLIT,
                    ..Default::default()
                },
            )
            .unwrap();
        let name = control.name;
        let expected = control.expected;
        assert_eq!(
            went(&edit, VacatedTo::Destroyed).len(),
            expected.removed,
            "{name}"
        );
        let after = edit.after.unwrap();
        assert_eq!(
            edit.before.support_count - after.support_count,
            expected.anchors_removed as u32,
            "{name}"
        );
        for piece in expected.pieces {
            let (count, motion) = if piece.keeps_identity {
                (after.solid_count, after.motion())
            } else {
                let [child] = edit.children.as_slice() else {
                    panic!("{name}: one child")
                };
                assert_eq!(child.offset.to_array(), piece.bounds.min, "{name}");
                (child.state.solid_count, child.state.motion())
            };
            assert_eq!(count as usize, piece.cells, "{name}");
            assert_eq!(motion == VoxelBodyMotion::Fixed, piece.anchored, "{name}");
        }
    }
}

/// Small steps of a multiplicative generator: repeatable, and good enough to
/// scatter shots.
struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
        ((self.0 >> 33) % u64::from(limit.max(1))) as u32
    }

    fn point(&mut self, dims: [u32; 3]) -> [f64; 3] {
        dims.map(|size| f64::from(self.below(size * 4 + 1)) * 0.25)
    }
}

/// One body followed by hand: its bytes, and the cells that hold it.
#[derive(Clone)]
struct Plain {
    grid: Grid,
    support: BTreeSet<[u32; 3]>,
    protected: BTreeSet<[u32; 3]>,
}

/// Fire random batches at a body and at every piece that comes off it, and
/// check each against the plain grid: every cell tested, every piece flooded.
#[test]
fn a_long_firefight_agrees_with_the_plain_grid() {
    const RESISTANCES: [(u16, f32); 2] = [(2, 1.0), (3, 5.0)];
    let resistance = |byte: u8| match byte {
        2 => 1.0,
        3 => 5.0,
        _ => 0.0,
    };
    let (mut searched, mut split, mut crumbled) = (0, 0, 0);
    for seed in 0..60 {
        let mut rng = Rng(seed * 7919 + 1);
        let dims = [
            [12, 9, 7],
            [70, 5, 4],
            [5, 16, 5],
            [1, 9, 30],
            [130, 3, 3],
            [24, 24, 3],
        ][seed as usize % 6];
        let mut grid = Grid::filled(dims, 1);
        for index in 0..grid.cells.len() {
            grid.cells[index] = [1, 1, 1, 1, 1, 2, 2, 3, 0][rng.below(9) as usize];
        }
        let cells = |kept: &dyn Fn([u32; 3]) -> bool, grid: &Grid| -> BTreeSet<_> {
            (0..grid.cells.len())
                .map(|index| grid.cell(index))
                .filter(|&cell| grid.get(cell) != 0 && kept(cell))
                .collect()
        };
        let feet = seed % 3;
        let support = cells(
            &|[_, y, z]| (feet > 0 && y == 0) || (feet > 1 && z == 0),
            &grid,
        );
        let protected = cells(&|[x, _, _]| x == 2, &grid);
        let mut bodies = VoxelBodies::default();
        let first = bodies.insert(
            body(&grid)
                .with_support(support.iter().copied().map(l))
                .with_protected(protected.iter().copied().map(l)),
        );
        let mut plain = vec![(
            first,
            Plain {
                grid,
                support,
                protected,
            },
        )];

        for _ in 0..40 {
            let Some(at) = plain
                .len()
                .checked_sub(1)
                .map(|last| rng.below(last as u32 + 1) as usize)
            else {
                break;
            };
            let (id, mut before): (VoxelBodyId, Plain) = plain.swap_remove(at);
            let dims = before.grid.dims;
            let hits: Vec<_> = (0..1 + rng.below(4))
                .map(|_| {
                    let power = [0.0, 1.0, 9.0][rng.below(3) as usize];
                    let center = rng.point(dims);
                    (center, f64::from(rng.below(9)) * 0.5, power)
                })
                .collect();
            let brushes: Vec<_> = hits
                .iter()
                .map(|&(center, radius, power)| VoxelBrush {
                    power: Some(power),
                    ..sphere(center, radius)
                })
                .collect();
            let rubble_below = [0, 3, 12][rng.below(3) as usize];
            let splits = rng.below(5) > 0;
            let edit = bodies.edit(
                id,
                &VoxelBodyBatch {
                    brushes: &brushes,
                    resistances: &RESISTANCES,
                    pieces: if splits {
                        VoxelPieces::Split { rubble_below }
                    } else {
                        VoxelPieces::Keep
                    },
                    ..Default::default()
                },
            );

            // The plain answer.
            let old = before.grid.clone();
            let removed: BTreeSet<_> = before
                .grid
                .remove(|cell| {
                    !before.protected.contains(&cell)
                        && hits.iter().any(|&(center, radius, power)| {
                            voxel_bodies_fixture::Sphere::new(center, radius).contains(cell)
                                && resistance(old.get(cell)) <= power
                        })
                })
                .into_iter()
                .map(|index| old.cell(index))
                .collect();
            before.support.retain(|cell| !removed.contains(cell));
            before.protected.retain(|cell| !removed.contains(cell));
            let mut children = Vec::new();
            let mut rubble = Vec::new();
            if splits {
                searched += 1;
                let pieces = before.grid.pieces();
                let largest = pieces.iter().map(|piece| piece.cells.len()).max();
                let mut kept = false;
                for piece in pieces {
                    let cells: BTreeSet<_> =
                        piece.cells.iter().map(|&index| old.cell(index)).collect();
                    let small = cells.len() < rubble_below as usize;
                    if !before.support.is_disjoint(&cells) {
                        continue;
                    }
                    if before.support.is_empty() && !small && !kept && Some(cells.len()) == largest
                    {
                        kept = true;
                        continue;
                    }
                    for &cell in &cells {
                        before.grid.set(cell, 0);
                    }
                    if small {
                        rubble.push(cells);
                    } else {
                        children.push((cells, piece.bounds));
                    }
                }
            }
            split += children.len();
            crumbled += rubble.len();

            let Some(edit) = edit else {
                assert!(removed.is_empty() && children.is_empty() && rubble.is_empty());
                plain.push((id, before));
                continue;
            };
            assert_eq!(went(&edit, VacatedTo::Destroyed), removed);
            assert_eq!(edit.children.len(), children.len());
            assert_eq!(edit.rubble.len(), rubble.len());
            for (index, cells) in rubble.iter().enumerate() {
                assert_eq!(went(&edit, VacatedTo::Rubble(index as u32)), *cells);
            }
            let left = before.grid.solid_count();
            assert_eq!(
                edit.after.map_or(0, |after| after.solid_count) as usize,
                left
            );
            assert_eq!(
                edit.before.solid_count as usize,
                left + edit.vacated.len(),
                "every cell is somewhere"
            );
            for (index, (cells, bounds)) in children.into_iter().enumerate() {
                assert_eq!(went(&edit, VacatedTo::Child(index as u32)), cells);
                let child = &edit.children[index];
                let size = std::array::from_fn(|axis| bounds.max[axis] - bounds.min[axis]);
                assert_eq!(child.dims.to_array(), size);
                let local = |cell: [u32; 3]| std::array::from_fn(|at| cell[at] - bounds.min[at]);
                let mut grid = Grid::filled(size, 0);
                for &cell in &cells {
                    grid.set(local(cell), old.get(cell));
                }
                let protected = before.protected.intersection(&cells);
                let protected: BTreeSet<[u32; 3]> = protected.map(|&cell| local(cell)).collect();
                before.protected.retain(|cell| !cells.contains(cell));
                plain.push((
                    child.id,
                    Plain {
                        grid,
                        support: BTreeSet::new(),
                        protected,
                    },
                ));
            }
            before.protected.retain(|&cell| before.grid.get(cell) != 0);
            if left > 0 {
                plain.push((id, before));
            } else {
                assert!(bodies.get(id).is_none());
            }

            assert_eq!(bodies.iter().len(), plain.len());
            for (id, plain) in &plain {
                let held = bodies.get(*id).unwrap();
                assert!(held.cells().iter().all(|(cell, value)| {
                    value.material().map_or(0, VoxelMaterialId::raw)
                        == u16::from(plain.grid.get(cell.to_array()))
                }));
                let cells = |mask: &svc_volume::CellMask| -> BTreeSet<_> {
                    mask.iter().map(|cell| cell.to_array()).collect()
                };
                assert_eq!(cells(held.support()), plain.support);
                assert_eq!(cells(held.protected()), plain.protected);
            }
        }
    }
    assert!(
        searched > 1000 && split > 200 && crumbled > 200,
        "the shots exercise it: {searched} batches, {split} bodies, {crumbled} rubble"
    );
}

#[test]
fn a_brush_that_removes_nothing_leaves_scorch_and_no_scorch_leaves_nothing() {
    let turned = |slot, variant: u16| {
        VoxelValue::solid(VoxelMaterialId::new(slot))
            .with_state(VoxelState::from_raw(variant << 2 | 3).unwrap())
    };
    let dims = ChunkDims::new(5, 1, 1).unwrap();
    let values = [
        turned(1, 0),
        turned(1, 4),
        turned(1, 6),
        turned(2, 0),
        turned(3, 0),
    ];
    let body = VoxelBody::new(dims, 1.0, &values)
        .unwrap()
        .with_support([l([0, 0, 0])]);
    let rule = |slot, variant, to_slot, to_variant| VoxelScorch {
        slot,
        variant,
        to_slot,
        to_variant,
    };
    let scorches = [rule(1, 0, 1, 9), rule(1, 6, 1, 8), rule(2, 0, 7, 0)];
    let batch = VoxelBodyBatch {
        brushes: &[VoxelBrush {
            center: [0.0, 0.5, 0.5],
            shape: VoxelBrushShape::Sphere { radius: 1.0 },
            power: None,
            scorch: Some(4.0),
        }],
        scorches: &scorches,
        pieces: SPLIT,
        ..Default::default()
    };
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(body);
    let edit = bodies.edit(id, &batch).unwrap();
    assert!(edit.vacated.is_empty() && edit.children.is_empty());
    assert_eq!(
        edit.repainted
            .iter()
            .map(|paint| paint.after)
            .collect::<Vec<_>>(),
        [turned(1, 9), turned(1, 9), turned(1, 8), turned(7, 0)],
        "each slot keeps its turns, and slot 3 has no rule"
    );
    let after = edit.after.unwrap();
    assert_eq!((after.support_count, after.solid_count), (1, 5));
    assert_eq!(
        (after.revisions.occupancy, after.revisions.material),
        (0, 1)
    );
    // Scorched already, the same batch changes nothing.
    assert_eq!(bodies.edit(id, &batch), None);
}

#[test]
fn a_scorched_slope_stays_one_where_its_variant_leaves_room() {
    let slope = VoxelShape::toward([0, 1, 1], false).unwrap();
    let state = |variant: u16| VoxelState::from_raw(variant << 2 | 1).unwrap();
    let cut =
        |slot, variant| VoxelValue::solid_raw(slot).with_state(state(variant).with_shape(slope));
    let whole = |slot, variant| VoxelValue::solid_raw(slot).with_state(state(variant));
    let values = [cut(1, 0), cut(1, 6), cut(2, 3), cut(3, 0)];
    let dims = ChunkDims::new(4, 1, 1).unwrap();
    let body = VoxelBody::new(dims, 1.0, &values).unwrap();
    let rule = |slot, variant, to_slot, to_variant| VoxelScorch {
        slot,
        variant,
        to_slot,
        to_variant,
    };
    let scorches = [
        rule(1, 0, 1, 9),
        rule(1, 6, 1, 63),
        rule(2, 0, 7, 0),
        rule(3, 0, 3, 64),
    ];
    let batch = VoxelBodyBatch {
        brushes: &[VoxelBrush {
            center: [0.0, 0.5, 0.5],
            shape: VoxelBrushShape::Sphere { radius: 1.0 },
            power: None,
            scorch: Some(4.0),
        }],
        scorches: &scorches,
        pieces: SPLIT,
        ..Default::default()
    };
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(body);
    let edit = bodies.edit(id, &batch).unwrap();
    let after: Vec<_> = edit.repainted.iter().map(|paint| paint.after).collect();
    assert_eq!(after, [cut(1, 9), cut(1, 63), cut(7, 0), whole(3, 64)]);
    assert_eq!(bodies.edit(id, &batch), None, "scorched already");
}

#[test]
fn a_cell_scorched_as_it_breaks_off_is_counted() {
    let scorches = [VoxelScorch {
        slot: 1,
        variant: 0,
        to_slot: 1,
        to_variant: 1,
    }];
    // The middle of three is cut, and the last, which nothing holds, painted.
    let brushes = [
        cut_box(CellBox::new([1, 0, 0], [2, 1, 1])),
        VoxelBrush {
            power: None,
            scorch: Some(0.0),
            ..cut_box(CellBox::new([2, 0, 0], [3, 1, 1]))
        },
    ];
    for (rubble_below, pieces) in [(0, (1, 0)), (2, (0, 1))] {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(body(&Grid::filled([3, 1, 1], 1)).with_support([l([0, 0, 0])]));
        let batch = VoxelBodyBatch {
            brushes: &brushes,
            scorches: &scorches,
            pieces: VoxelPieces::Split { rubble_below },
            ..Default::default()
        };
        let edit = bodies.edit(id, &batch).unwrap();
        assert_eq!((edit.children.len(), edit.rubble.len()), pieces);
        assert!(edit.repainted.is_empty(), "nothing that stayed was painted");
        assert_eq!(edit.painted_count, 1);
    }
}

#[test]
fn power_leaves_what_resists_it_and_scorch_does_not_weaken_it() {
    // An iron core in concrete, scorched to another look of the same slot.
    let mut grid = Grid::filled([7, 7, 7], 1);
    grid.fill(CellBox::new([3, 0, 3], [4, 7, 4]), 2);
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(body(&grid));
    let hit = |power| VoxelBrush {
        power: Some(power),
        scorch: Some(1.0 * VOXEL_SIZE),
        ..sphere([3.5, 3.5, 3.5], 2.0)
    };
    let scorches = [VoxelScorch {
        slot: 2,
        variant: 0,
        to_slot: 2,
        to_variant: 1,
    }];
    let batch = |brushes: &'static [VoxelBrush]| VoxelBodyBatch {
        brushes,
        resistances: &[(2, 3.0)],
        scorches: Box::leak(Box::new(scorches)),
        shatters: &[],
        jolts: &[],
        pieces: SPLIT,
        cells: &[],
    };
    let weak = batch(Box::leak(Box::new([hit(2.0), hit(2.0)])));
    let edit = bodies.edit(id, &weak).unwrap();
    let core = l([3, 3, 3]);
    assert!(edit.changed_cells().any(|cell| cell == core));
    assert_eq!(bodies.get(id).unwrap().value(core).state().variant(), 1);
    assert_eq!(
        edit.repainted.len(),
        7,
        "the core, inside the hit and beyond"
    );
    assert_eq!(bodies.edit(id, &weak), None, "scorched iron still resists");
    let strong = batch(Box::leak(Box::new([hit(3.0)])));
    assert!(went(&bodies.edit(id, &strong).unwrap(), VacatedTo::Destroyed).contains(&[3, 3, 3]));
}

#[test]
fn a_second_cut_lands_on_a_turned_piece_where_it_stands() {
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(anchored(&PILLAR));
    let cut = |brushes: &[VoxelBrush], bodies: &mut VoxelBodies, id| {
        bodies.edit(
            id,
            &VoxelBodyBatch {
                brushes,
                pieces: SPLIT,
                ..Default::default()
            },
        )
    };
    let edit = cut(
        &[sphere(PILLAR.cut.centre, PILLAR.cut.radius)],
        &mut bodies,
        id,
    )
    .unwrap();
    let top = edit.children[0].id;
    // It fell on its side: its own +Y now points along the world's -X.
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let pose = VoxelBodyPose {
        translation: WorldPos::new(3.0, 0.5, -2.0),
        rotation: [0.0, 0.0, half, half],
    };
    bodies.get_mut(top).unwrap().set_pose(pose);
    // A slab one cell thick across the world's X, turned a quarter about X,
    // which leaves it covering the same cells.
    let from_end = 5.5 * VOXEL_SIZE;
    let slab = VoxelBrush {
        center: [
            3.0 - from_end,
            0.5 + 5.0 * VOXEL_SIZE,
            -2.0 + 5.0 * VOXEL_SIZE,
        ],
        shape: VoxelBrushShape::Box {
            half_extents: [0.4 * VOXEL_SIZE, 2.0, 2.0],
            rotation: [half, 0.0, 0.0, half],
        },
        power: Some(0.0),
        scorch: None,
    };
    let edit = cut(&[slab.into_body(pose)], &mut bodies, top).unwrap();
    let removed = went(&edit, VacatedTo::Destroyed);
    assert_eq!(removed.len(), 100);
    assert!(removed.iter().all(|cell| cell[1] == 5));
    assert_eq!(edit.children.len(), 1, "it broke across again");
    let child = &edit.children[0];
    assert_eq!(child.pose.rotation, pose.rotation);
    let end = bodies.get(top).unwrap().cell_min(child.offset);
    assert_eq!(child.pose.translation, pose.to_world(end));
}

/// Cells named one by one become what is said of them, protected or not and
/// whatever a brush over them does, and a layer of them cuts as a brush would.
#[test]
fn named_cells_become_what_is_said_of_them() {
    let mut bodies = VoxelBodies::default();
    let plain = anchored(&PILLAR);
    let layer: Vec<_> = (plain.solid().iter().filter(|cell| cell.y == 8)).collect();
    let above = l([layer[0].x, 9, layer[0].z]);
    let id = bodies.insert(plain.clone().with_protected([layer[0]]));
    let charred = VoxelValue::solid_raw(9);
    let nowhere = l([400, 8, 0]);
    let mut cells: Vec<_> = (layer.iter().chain([&nowhere]))
        .map(|cell| (*cell, VoxelValue::EMPTY))
        .collect();
    cells.push((above, charred));
    let edit = (bodies.edit(
        id,
        &VoxelBodyBatch {
            cells: &cells,
            brushes: &[cut_box(CellBox {
                min: above.to_array(),
                max: above.to_array().map(|at| at + 1),
            })],
            pieces: SPLIT,
            ..Default::default()
        },
    ))
    .expect("changed");
    let named: BTreeSet<_> = layer.iter().map(|cell| cell.to_array()).collect();
    assert_eq!(went(&edit, VacatedTo::Destroyed), named);
    assert_eq!(edit.painted_count, 1);
    let child = &edit.children[0];
    let offset = child.offset.to_array();
    let moved = l([0, 1, 2].map(|axis| above.to_array()[axis] - offset[axis]));
    assert_eq!(bodies.get(child.id).unwrap().value(moved), charred);
}
