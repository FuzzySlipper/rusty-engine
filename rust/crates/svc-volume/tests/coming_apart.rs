//! Bodies that come apart without losing a cell: brittle ones in shards, and
//! glued ones at their joints.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_space::{ChunkDims, LocalVoxelCoord, VoxelCoord};
use core_voxel::VoxelValue;
use svc_volume::{
    GluedParts, VacatedTo, VoxelBodies, VoxelBody, VoxelBodyBatch, VoxelBodyEdit, VoxelBodyId,
    VoxelBrush, VoxelBrushShape, VoxelJolt, VoxelPieces, VoxelShatter,
};

const CELL: f64 = 0.03;
const CLAY: u16 = 1;
const WOOD: u16 = 2;
const SPLIT: VoxelPieces = VoxelPieces::Split { rubble_below: 0 };
const BRITTLE: &[VoxelShatter] = &[VoxelShatter {
    slot: CLAY,
    shard: 5.0 * CELL,
    reach: 2.0,
}];

fn body(size: [u32; 3], slot: impl Fn([u32; 3]) -> u16) -> VoxelBody {
    let [x, y, z] = size;
    let values: Vec<_> = (0..x * y * z)
        .map(|at| match slot([at % x, at / x % y, at / (x * y)]) {
            0 => VoxelValue::EMPTY,
            slot => VoxelValue::solid_raw(slot),
        })
        .collect();
    VoxelBody::new(ChunkDims::new(x, y, z).unwrap(), CELL, &values).unwrap()
}

/// A hollow round vase with a bottom, 16 cells wide and 20 high.
fn vase() -> VoxelBody {
    body([16, 20, 16], |[x, y, z]| {
        let out = (f64::from(x) - 7.5).hypot(f64::from(z) - 7.5);
        u16::from(out < 7.9 && (y < 2 || out > 5.9))
    })
}

/// A blow at a cell that takes nothing away.
fn blow(at: [f64; 3], radius: f64) -> VoxelBrush {
    VoxelBrush {
        center: at.map(|at| at * CELL),
        shape: VoxelBrushShape::Sphere {
            radius: radius * CELL,
        },
        power: None,
        scorch: None,
    }
}

fn land(
    bodies: &mut VoxelBodies,
    id: VoxelBodyId,
    brushes: &[VoxelBrush],
    shatters: &[VoxelShatter],
) -> Option<VoxelBodyEdit> {
    let batch = VoxelBodyBatch {
        brushes,
        shatters,
        pieces: SPLIT,
        ..Default::default()
    };
    bodies.edit(id, &batch)
}

/// Every body's cells by the addresses they had in the first.
fn cells(bodies: &VoxelBodies) -> Vec<[i64; 3]> {
    let mut cells: Vec<_> = (bodies.iter())
        .flat_map(|(_, body)| {
            let origin = body.texture_origin().to_array();
            body.solid().iter().map(move |cell| {
                let cell = cell.to_array();
                std::array::from_fn(|axis| origin[axis] + i64::from(cell[axis]))
            })
        })
        .collect();
    cells.sort_unstable();
    cells
}

#[test]
fn a_vase_falls_into_shards_and_these_stay_whole() {
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(vase());
    let before = cells(&bodies);
    let blow = [blow([8.0, 0.0, 15.0], 1.5)];
    let edit = land(&mut bodies, id, &blow, BRITTLE).expect("it breaks");
    assert_eq!(cells(&bodies), before, "no cell is lost");
    assert!(!edit
        .vacated
        .iter()
        .any(|cell| cell.to == VacatedTo::Destroyed));
    let sizes: Vec<_> = bodies
        .iter()
        .map(|(_, body)| body.solid().count())
        .collect();
    assert!((12..60).contains(&sizes.len()), "{sizes:?}");
    assert!(sizes.iter().all(|&cells| cells >= 12), "{sizes:?}");
    // What was the vase is its largest shard.
    let kept = bodies.get(id).expect("one keeps its name").solid().count();
    assert_eq!(Some(kept), sizes.iter().copied().max());
    assert!(u64::from(kept) < before.len() as u64 / 6);
    // They hit the floor again, and are as they were.
    let ids: Vec<_> = bodies.iter().map(|(id, _)| id).collect();
    let again = [self::blow([1.0, 1.0, 1.0], 4.0)];
    for shard in ids {
        assert!(land(&mut bodies, shard, &again, BRITTLE).is_none());
    }
    // What would be rubble is part of a shard.
    let whole = bodies.insert(vase());
    let batch = VoxelBodyBatch {
        brushes: &blow,
        shatters: BRITTLE,
        pieces: VoxelPieces::Split { rubble_below: 25 },
        ..Default::default()
    };
    let edit = bodies.edit(whole, &batch).expect("it breaks");
    assert!(edit.rubble.is_empty() && edit.children.len() > 6);
    // Another vase has other shards.
    let other = bodies.insert(vase());
    land(&mut bodies, other, &blow, BRITTLE).expect("it breaks");
    let other = bodies.get(other).unwrap();
    assert_ne!(other.solid(), bodies.get(id).unwrap().solid());
}

#[test]
fn a_pane_breaks_out_of_its_frame_and_its_rim_holds() {
    // A frame of wood two cells wide about a pane, held at its lower edge.
    let window = body([24, 24, 2], |[x, y, _]| {
        let pane = (2..22).contains(&x) && (2..22).contains(&y);
        if pane {
            CLAY
        } else {
            WOOD
        }
    });
    let frame = window.solid().iter().filter(|cell| {
        let edge = |at: u32| !(2..22).contains(&at);
        edge(cell.x) || edge(cell.y)
    });
    let frame: BTreeSet<_> = frame.map(LocalVoxelCoord::to_array).collect();
    let foot: Vec<_> = window.solid().iter().filter(|cell| cell.y == 0).collect();
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(window.with_support(foot));
    let edit = land(&mut bodies, id, &[blow([12.0, 12.0, 1.0], 1.0)], BRITTLE).unwrap();
    assert!(edit.children.len() >= 6);
    let left: BTreeSet<_> = bodies.get(id).unwrap().solid().iter().collect();
    let left: BTreeSet<_> = left.into_iter().map(LocalVoxelCoord::to_array).collect();
    assert_eq!(left, frame);

    // One whose pane is held in the frame keeps the shards there.
    let window = body([24, 24, 2], |_| CLAY);
    let rim: Vec<_> = window.solid().iter().filter(|cell| cell.x == 0).collect();
    let id = bodies.insert(window.with_support(rim.clone()));
    let edit = land(&mut bodies, id, &[blow([12.0, 12.0, 1.0], 1.0)], BRITTLE).unwrap();
    let after = edit.after.expect("the rim stays");
    assert_eq!(after.support_count as usize, rim.len());
    assert!(after.solid_count as usize > rim.len());
}

#[test]
fn cracks_run_only_so_far_and_pass_protected_cells_by() {
    let slab = || body([64, 8, 8], |_| CLAY);
    let near = [VoxelShatter {
        reach: 6.0 * CELL,
        ..BRITTLE[0]
    }];
    let blow = [blow([0.0, 4.0, 4.0], 1.0)];
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(slab());
    let edit = land(&mut bodies, id, &blow, &near).unwrap();
    let left = bodies.get(id).unwrap().solid();
    assert!((20..64).all(|x| left.contains(LocalVoxelCoord::new(x, 4, 4))));
    assert!(!left.contains(LocalVoxelCoord::new(1, 4, 4)));
    assert!((2..40).contains(&edit.children.len()));
    let whole = slab();
    let all: Vec<_> = whole.solid().iter().collect();
    let id = bodies.insert(whole.with_protected(all));
    assert!(land(&mut bodies, id, &blow, &near).is_none());
}

/// A stool: a seat, part 0, and two legs, 1 and 2, with a rung between them
/// that is part 3.
fn stool(glues: [f32; 4]) -> VoxelBody {
    let size = [20, 14, 4];
    let part = |[x, y, _]: [u32; 3]| match () {
        () if y >= 12 => Some(0),
        () if x < 3 => Some(1),
        () if x >= 17 => Some(2),
        () if (4..6).contains(&y) => Some(3),
        () => None,
    };
    let stool = body(size, |cell| if part(cell).is_some() { WOOD } else { 0 });
    let [x, y, z] = size;
    let parts = (0..x * y * z).map(|at| part([at % x, at / x % y, at / (x * y)]).unwrap_or(0));
    let dims = ChunkDims::new(x, y, z).unwrap();
    let parts = GluedParts::new(dims, VoxelCoord::ORIGIN, parts.collect(), glues.into());
    stool.with_parts(Arc::new(parts))
}

fn jolted(
    bodies: &mut VoxelBodies,
    id: VoxelBodyId,
    at: [f64; 3],
    strength: f32,
) -> Option<VoxelBodyEdit> {
    let jolts = [VoxelJolt {
        center: at.map(|at| at * CELL),
        strength,
        reach: 1.0,
    }];
    let batch = VoxelBodyBatch {
        jolts: &jolts,
        pieces: SPLIT,
        ..Default::default()
    };
    bodies.edit(id, &batch)
}

#[test]
fn glue_gives_way_where_a_blow_is_harder_than_it() {
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(stool([1.0, 0.5, 0.5, 0.2]));
    let before = cells(&bodies);
    let foot = [1.5, 0.0, 2.0];
    assert!(jolted(&mut bodies, id, foot, 0.2).is_none(), "too weak");
    // The rung goes, at both ends.
    let edit = jolted(&mut bodies, id, [10.0, 5.0, 2.0], 0.4).expect("it gives way");
    let [rung] = edit.children.as_slice() else {
        panic!("one piece: {edit:?}")
    };
    assert_eq!(
        (rung.offset.to_array(), rung.state.solid_count),
        ([3, 4, 0], 14 * 2 * 4)
    );
    // A hard blow at one leg's foot takes that leg off and leaves the other.
    let edit = jolted(&mut bodies, id, foot, 0.85).expect("it gives way");
    let [leg] = edit.children.as_slice() else {
        panic!("one piece: {edit:?}")
    };
    assert_eq!(
        (leg.offset.to_array(), leg.state.solid_count),
        ([0, 0, 0], 3 * 12 * 4)
    );
    assert_eq!(cells(&bodies), before);
    // A leg cut in two is glued to nothing: it holds.
    assert!(jolted(&mut bodies, leg.id, foot, 100.0).is_none());
    // The rest knows its joint still.
    let edit = jolted(&mut bodies, id, [18.0, 12.0, 2.0], 0.6).expect("it gives way");
    assert_eq!(edit.children.len(), 1);
}
