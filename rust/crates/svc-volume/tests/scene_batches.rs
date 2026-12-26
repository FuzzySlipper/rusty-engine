//! The voxel bodies scene's stress inputs through [`VoxelBodies::edit`], cell
//! for cell against the fixture's plain rule.

use core_space::ChunkDims;
use core_voxel::VoxelValue;
use svc_volume::{
    VoxelBodies, VoxelBody, VoxelBodyBatch, VoxelBrush, VoxelBrushShape, VoxelPieces, VoxelScorch,
};
use voxel_bodies_fixture::{
    material::palette,
    shots::{strike, Impact, SCORCH},
    stress::{block, perforation, sustained, sustained_room},
    Grid, VOXEL_SIZE,
};

fn values(grid: &Grid) -> Vec<VoxelValue> {
    let value = |&byte: &u8| match byte {
        0 => VoxelValue::EMPTY,
        slot => VoxelValue::solid_raw(slot.into()),
    };
    grid.cells.iter().map(value).collect()
}

/// Lands `batches` on `grid` both ways and compares after each.
fn agree(mut grid: Grid, batches: &[Vec<Impact>]) {
    let resistances: Vec<_> = palette()
        .map(|(id, entry)| (id.into(), entry.resistance.into()))
        .collect();
    let scorches: Vec<_> = palette()
        .filter(|(id, entry)| entry.scorched != *id)
        .map(|(id, entry)| VoxelScorch {
            slot: id.into(),
            variant: 0,
            to_slot: entry.scorched.into(),
            to_variant: 0,
        })
        .collect();
    let [x, y, z] = grid.dims;
    let dims = ChunkDims::new(x, y, z).unwrap();
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(VoxelBody::new(dims, VOXEL_SIZE, &values(&grid)).unwrap());
    for (at, batch) in batches.iter().enumerate() {
        let brushes: Vec<_> = batch
            .iter()
            .map(|impact| VoxelBrush {
                center: impact.centre.map(|edge| edge * VOXEL_SIZE),
                shape: VoxelBrushShape::Sphere {
                    radius: impact.radius * VOXEL_SIZE,
                },
                power: Some(impact.power.into()),
                scorch: Some(SCORCH * VOXEL_SIZE),
            })
            .collect();
        let edit = bodies.edit(
            id,
            &VoxelBodyBatch {
                brushes: &brushes,
                resistances: &resistances,
                scorches: &scorches,
                shatters: &[],
                jolts: &[],
                pieces: VoxelPieces::Keep,
                cells: &[],
            },
        );
        let expected = strike(&mut grid, batch, &[]);
        assert_eq!(edit.is_none(), expected.is_empty(), "batch {at}");
        let (vacated, repainted) =
            edit.map_or((0, 0), |edit| (edit.vacated.len(), edit.repainted.len()));
        assert_eq!(
            (vacated, repainted),
            (expected.removed.len(), expected.painted.len()),
            "batch {at}"
        );
        let body = bodies.get(id).unwrap();
        for (index, value) in values(&grid).into_iter().enumerate() {
            let [x, y, z] = grid.cell(index);
            let cell = core_space::LocalVoxelCoord::new(x, y, z);
            assert_eq!(body.value(cell), value, "batch {at}, {cell:?}");
        }
    }
}

#[test]
fn sustained_hits_scorch_and_cut_alike() {
    agree(sustained_room(), &sustained());
}

#[test]
fn a_perforated_block_is_cut_alike() {
    agree(block(), &[perforation()]);
}
