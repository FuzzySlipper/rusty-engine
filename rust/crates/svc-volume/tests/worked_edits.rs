//! The two structural controls of the voxel body campaign worked through the
//! edit record, field by field, as physics and the renderers read it. The
//! fixture's own plain flood fill decides the pieces.

use std::collections::BTreeMap;

use core_space::{ChunkDims, LocalVoxelCoord, LocalVoxelRegion, VoxelCoord, WorldPos};
use core_voxel::VoxelValue;
use svc_volume::{
    VacatedTo, VoxelBodies, VoxelBody, VoxelBodyEdit, VoxelBodyMotion, VoxelBodyPlan,
    VoxelBodyPose, VoxelBodyRevisions,
};
use voxel_bodies_fixture::controls::{StructuralControl, DOOR, PILLAR};
use voxel_bodies_fixture::{Sphere, VOXEL_SIZE};

/// The material the scorch leaves; the controls are material 1 throughout.
const SCORCHED: VoxelValue = VoxelValue::solid_raw(2);
const INTACT: VoxelValue = VoxelValue::solid_raw(1);

fn l(x: u32, y: u32, z: u32) -> LocalVoxelCoord {
    LocalVoxelCoord::new(x, y, z)
}

fn cell([x, y, z]: [u32; 3]) -> LocalVoxelCoord {
    l(x, y, z)
}

/// The control's block, held by its anchors.
fn body(control: &StructuralControl) -> VoxelBody {
    let grid = control.grid();
    let [x, y, z] = grid.dims;
    let value = |&byte: &u8| match byte {
        0 => VoxelValue::EMPTY,
        slot => VoxelValue::solid_raw(slot.into()),
    };
    let values: Vec<_> = grid.cells.iter().map(value).collect();
    VoxelBody::new(ChunkDims::new(x, y, z).unwrap(), VOXEL_SIZE, &values)
        .unwrap()
        .with_support(
            (0..grid.cells.len())
                .map(|index| grid.cell(index))
                .filter(|&at| control.is_anchor(at))
                .map(cell),
        )
}

/// The control's batch: its cut, and every piece but the one that keeps the
/// identity as a child.
fn plan(control: &StructuralControl) -> VoxelBodyPlan {
    let mut grid = control.grid();
    let list = |cells: &[usize]| {
        cells
            .iter()
            .map(|&at| cell(grid_cell(control, at)))
            .collect()
    };
    let destroyed = list(&grid.remove(|at| control.removes(at)));
    let children = grid
        .pieces()
        .iter()
        .zip(control.expected.pieces)
        .filter(|(_, expected)| !expected.keeps_identity)
        .map(|(piece, _)| list(&piece.cells))
        .collect();
    VoxelBodyPlan {
        destroyed,
        children,
        ..Default::default()
    }
}

fn grid_cell(control: &StructuralControl, index: usize) -> [u32; 3] {
    let [x, y, _] = control.dims.map(|edge| edge as usize);
    [index % x, index / x % y, index / (x * y)].map(|at| at as u32)
}

/// A reader that kept its own copy of a body's cells brings it up to date from
/// the record alone, and builds the pieces from it.
fn follow(cells: &mut BTreeMap<[u32; 3], VoxelValue>, edit: &VoxelBodyEdit, bodies: &VoxelBodies) {
    let mut pieces = vec![BTreeMap::new(); edit.children.len()];
    for vacated in &edit.vacated {
        assert!(cells.remove(&vacated.cell.to_array()).is_some());
        if let VacatedTo::Child(child) = vacated.to {
            let offset = edit.children[child as usize].offset.to_array();
            let at = vacated.cell.to_array();
            let local = std::array::from_fn(|axis| at[axis] - offset[axis]);
            pieces[child as usize].insert(local, vacated.value);
        }
    }
    for paint in &edit.repainted {
        assert_eq!(
            cells.insert(paint.cell.to_array(), paint.after),
            Some(paint.before)
        );
    }
    if let Some(body) = bodies.get(edit.body) {
        assert_eq!(*cells, contents(body));
    } else {
        assert!(cells.is_empty() && edit.after.is_none());
    }
    for (piece, child) in pieces.iter().zip(&edit.children) {
        assert_eq!(*piece, contents(bodies.get(child.id).unwrap()));
    }
}

fn contents(body: &VoxelBody) -> BTreeMap<[u32; 3], VoxelValue> {
    body.solid()
        .iter()
        .map(|cell| (cell.to_array(), body.value(cell)))
        .collect()
}

#[test]
fn the_pillar_cut() {
    // The left pillar of the corridor, standing in the room at cell (6, 2, 24)
    // and held by its bottom two layers.
    let place = VoxelBodyPose::at(WorldPos::new(
        6.0 * VOXEL_SIZE,
        2.0 * VOXEL_SIZE,
        24.0 * VOXEL_SIZE,
    ));
    let pillar = body(&PILLAR)
        .with_pose(place)
        .with_texture_origin(VoxelCoord::new(6, 2, 24));

    // Everything within the cut goes, and the cells one farther out are
    // scorched.
    let scorch = Sphere::new(PILLAR.cut.centre, PILLAR.cut.radius + 1.0);
    let repainted: Vec<_> = pillar
        .solid()
        .iter()
        .filter(|at| scorch.contains(at.to_array()) && !PILLAR.removes(at.to_array()))
        .map(|at| (at, SCORCHED))
        .collect();
    let plan = VoxelBodyPlan {
        repainted: repainted.clone(),
        ..plan(&PILLAR)
    };

    let mut mirror = contents(&pillar);
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(pillar);
    let edit = bodies.commit(id, &plan).unwrap();

    // The body it was made on, and where that stood.
    assert_eq!(edit.body, id);
    assert_eq!(edit.dims.to_array(), [10, 24, 10]);
    assert_eq!(edit.pose, place);
    assert_eq!(edit.before.solid_count, 2400);
    assert_eq!(edit.before.support_count, 200);
    assert_eq!(edit.before.motion(), VoxelBodyMotion::Fixed);

    // The stump keeps the identity, stays fixed, and has shrunk in place.
    let after = edit.after.unwrap();
    assert_eq!(after.solid_count, 720);
    assert_eq!(after.support_count, 200);
    assert_eq!(after.motion(), VoxelBodyMotion::Fixed);
    assert!(!edit.freed());
    assert_eq!(
        after.occupied,
        Some(LocalVoxelRegion::new(l(0, 0, 0), l(10, 11, 10)))
    );
    assert_eq!(
        after.revisions,
        VoxelBodyRevisions {
            pose: 0,
            material: 1,
            occupancy: 1,
        }
    );
    let stump = bodies.get(id).unwrap();
    assert_eq!(stump.state(), after);
    assert_eq!(stump.dims(), edit.dims, "the grid is never cropped");
    assert_eq!(stump.pose(), place);

    // The top comes free as a body of its own, cropped, and where it was.
    let [top] = edit.children.as_slice() else {
        panic!("one child: {:?}", edit.children);
    };
    assert_ne!(top.id, id);
    assert_eq!(top.offset, l(0, 13, 0));
    assert_eq!(top.dims.to_array(), [10, 11, 10]);
    assert_eq!(top.state.solid_count, 720);
    assert_eq!(top.state.support_count, 0);
    assert_eq!(top.state.motion(), VoxelBodyMotion::Moving);
    assert_eq!(top.state.revisions, VoxelBodyRevisions::default());
    assert_eq!(
        top.pose,
        VoxelBodyPose::at(WorldPos::new(
            6.0 * VOXEL_SIZE,
            15.0 * VOXEL_SIZE,
            24.0 * VOXEL_SIZE,
        ))
    );
    let top_body = bodies.get(top.id).unwrap();
    assert_eq!(top_body.texture_origin(), VoxelCoord::new(6, 15, 24));
    assert_eq!(top_body.palette(), stump.palette());

    // The parent's collider and drawing lose 960 destroyed cells and the 720
    // that left with the top; nothing is unaccounted for.
    let count = |to| {
        edit.vacated
            .iter()
            .filter(|vacated| vacated.to == to)
            .count()
    };
    assert_eq!(count(VacatedTo::Destroyed), 960);
    assert_eq!(count(VacatedTo::Child(0)), 720);
    assert_eq!(edit.vacated.len(), 960 + 720);
    assert!(edit.rubble.is_empty());
    // In storage order: the lowest cell of the hole in the z = 0 layer.
    let first = edit.vacated[0];
    assert_eq!(first.cell, l(4, 7, 0));
    assert_eq!(first.value, INTACT);
    assert_eq!(first.to, VacatedTo::Destroyed);

    // Scorch on the stump is a material change; scorch on the top left with it.
    let (stump_paint, top_paint): (Vec<_>, Vec<_>) =
        repainted.iter().partition(|(cell, _)| cell.y < 12);
    assert_eq!(edit.repainted.len(), stump_paint.len());
    assert!(edit
        .repainted
        .iter()
        .all(|paint| (paint.before, paint.after) == (INTACT, SCORCHED)));
    assert!(!top_paint.is_empty());
    for (cell, _) in top_paint {
        assert_eq!(
            top_body.value(l(cell.x, cell.y - 13, cell.z)),
            SCORCHED,
            "{cell:?}"
        );
    }
    let scorch = stump.palette().entry(SCORCHED).unwrap();
    assert_eq!(stump.palette().values()[scorch as usize], SCORCHED);

    // What a renderer updates: tight boxes in an atlas, or whole mesh tiles.
    let regions = edit.changed_regions(8);
    assert!(edit
        .changed_cells()
        .all(|cell| regions.iter().filter(|r| r.contains(cell)).count() == 1));
    assert_eq!(edit.tiles_reading(32, 1), [[0, 0, 0]]);

    follow(&mut mirror, &edit, &bodies);

    // A second hit before anyone has read the first: both survive in order.
    let second = bodies
        .commit(
            id,
            &VoxelBodyPlan {
                destroyed: vec![l(4, 3, 4), l(4, 12, 4)],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(second.vacated.len(), 1, "the other cell was already gone");
    assert_eq!(second.before, after);
    assert_eq!(second.after.unwrap().revisions.occupancy, 2);
    assert_eq!(second.after.unwrap().revisions.material, 1);
    follow(&mut mirror, &second, &bodies);
}

#[test]
fn the_door_comes_free() {
    let door = body(&DOOR);
    let mut mirror = contents(&door);
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(door);
    let edit = bodies.commit(id, &plan(&DOOR)).unwrap();
    let after = edit.after.unwrap();
    assert_eq!(edit.vacated.len(), 328);
    assert_eq!(after.solid_count, 632);
    assert_eq!((edit.before.support_count, after.support_count), (96, 0));
    assert!(edit.freed(), "the same body goes from fixed to moving");
    assert!(edit.children.is_empty() && edit.repainted.is_empty());
    assert_eq!(after.revisions.material, 0);
    assert_eq!(bodies.iter().map(|(id, _)| id).collect::<Vec<_>>(), [id]);
    follow(&mut mirror, &edit, &bodies);
}
