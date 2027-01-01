//! Cells that are cut (#13405) among cubes: what is meshed of them is the
//! whole side of one solid, without a hole or a face inside.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_space::{ChunkDims, GridId, LocalVoxelCoord, LocalVoxelRegion};
use core_voxel::{VoxelShape, VoxelState, VoxelValue};
use svc_cube_faces::CubeFace;
use svc_mesh::{
    mesh_cube_region, mesh_relief_region, CubeFaces, CubeRelief, Reliefs, SurfaceMeshOptions,
};
use svc_volume::VoxelChunk;

const EDGE: u32 = 12;

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// Cells of two materials, `cut` in ten of them cut.
fn cells(mut seed: u64, cut: u64) -> VoxelChunk {
    let shapes: Vec<VoxelShape> = VoxelShape::all().collect();
    let dims = ChunkDims::new(EDGE, EDGE, EDGE).unwrap();
    let values: Vec<VoxelValue> = (0..dims.volume())
        .map(|_| {
            if next(&mut seed).is_multiple_of(3) {
                return VoxelValue::EMPTY;
            }
            let value = VoxelValue::solid_raw(1 + (next(&mut seed) % 2) as u16);
            if next(&mut seed) % 10 >= cut {
                return value;
            }
            // Alike in rows, so that some come together.
            let shape = shapes[(next(&mut seed) % 4 * 7) as usize % shapes.len()];
            value.with_state(VoxelState::DEFAULT.with_shape(shape))
        })
        .collect();
    VoxelChunk::from_values(GridId::new(0), dims, &values).unwrap()
}

fn region(low: [u32; 3], high: [u32; 3]) -> LocalVoxelRegion {
    let at = |[x, y, z]: [u32; 3]| LocalVoxelCoord::new(x, y, z);
    LocalVoxelRegion::new(at(low), at(high))
}

/// Six times the volume the faces enclose, in their own cells, and every edge
/// that is not met from its other side.
fn closed(meshes: &[CubeFaces]) -> (i64, usize) {
    let mut edges: BTreeMap<([i64; 3], [i64; 3]), i64> = BTreeMap::new();
    let mut volume = 0;
    for mesh in meshes {
        for face in &mesh.faces {
            let corners = CubeFace::unpack(*face).corners().map(|corner| {
                std::array::from_fn::<_, 3, _>(|axis| {
                    i64::from(mesh.shape.base[axis]) + i64::from(corner[axis])
                })
            });
            let [a, b, c, d] = corners;
            for [a, b, c] in [[a, b, c], [a, c, d]] {
                volume += a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]);
            }
            for at in 0..4 {
                let (from, to) = (corners[at], corners[(at + 1) % 4]);
                let steps = (0..3)
                    .map(|axis| (to[axis] - from[axis]).abs())
                    .max()
                    .unwrap();
                for step in 0..steps {
                    let on = |step: i64| {
                        std::array::from_fn::<_, 3, _>(|axis| {
                            from[axis] + (to[axis] - from[axis]) / steps * step
                        })
                    };
                    let (one, other) = (on(step), on(step + 1));
                    let (edge, way) = if one < other {
                        ((one, other), 1)
                    } else {
                        ((other, one), -1)
                    };
                    *edges.entry(edge).or_default() += way;
                }
            }
        }
    }
    (volume, edges.values().filter(|ways| **ways != 0).count())
}

fn sixths(cells: &VoxelChunk) -> i64 {
    (cells.iter())
        .filter(|(_, value)| value.is_solid())
        .map(|(_, value)| {
            let shape = value.state().shape();
            match (
                shape.is_cube(),
                shape.is_inner(),
                shape.faces().contains(&0),
            ) {
                (true, ..) => 6,
                (_, true, _) => 5,
                (_, _, true) => 3,
                _ => 1,
            }
        })
        .sum()
}

#[test]
fn cut_cells_and_cubes_are_closed_together() {
    for (seed, cut) in (1..40_u64).zip([0, 2, 5, 10].into_iter().cycle()) {
        let cells = cells(seed * 0x9e37_79b9, cut);
        for shade in [0.0, 0.5] {
            let options = SurfaceMeshOptions {
                vertex_occlusion: shade,
                ..SurfaceMeshOptions::default()
            };
            let whole = region([0; 3], [EDGE; 3]);
            let mesh = mesh_cube_region(&cells, whole, 1.0, &options)
                .unwrap()
                .unwrap();
            assert_eq!(closed(std::slice::from_ref(&mesh)), (sixths(&cells), 0));
            // A group for a slot and a way to look, as of cubes.
            assert!(mesh.groups.len() <= 12, "{}", mesh.groups.len());
            // In two parts, neither knows of the other's faces.
            let parts = [
                region([0; 3], [5, EDGE, EDGE]),
                region([5, 0, 0], [EDGE; 3]),
            ];
            let parts = parts.map(|part| {
                mesh_cube_region(&cells, part, 1.0, &options)
                    .unwrap()
                    .unwrap()
            });
            assert_eq!(closed(&parts), (sixths(&cells), 0));
        }
    }
}

#[test]
fn cut_cells_are_closed_beside_relief() {
    let picture = [
        true, false, false, false, false, false, true, false, false, false, false, true,
    ];
    let relief = Arc::new(CubeRelief::new(4, picture.to_vec(), 0, 0.3).unwrap());
    let reliefs = Reliefs::of([(1, relief)]);
    let options = SurfaceMeshOptions::default();
    for (seed, cut) in (1..20_u64).zip([0, 3, 10].into_iter().cycle()) {
        let cells = cells(seed * 0x51_7cc1, cut);
        let whole = region([0; 3], [EDGE; 3]);
        let mesh = mesh_relief_region(&cells, whole, 1.0, [0; 3], &reliefs, &options)
            .unwrap()
            .unwrap();
        let halves = mesh.shape.cell_size < 1.0;
        let (volume, open) = closed(std::slice::from_ref(&mesh));
        assert_eq!(open, 0);
        let all = sixths(&cells) * if halves { 8 } else { 1 };
        assert!(volume <= all && volume * 10 > all * 6, "{volume} of {all}");
        assert!(cut == 10 || volume < all);
    }
}

#[test]
fn a_row_of_one_slope_is_one_face() {
    let dims = ChunkDims::new(9, 2, 2).unwrap();
    let slope = VoxelShape::toward([0, 1, 1], false).unwrap();
    let values: Vec<VoxelValue> = (0..dims.volume())
        .map(|_| VoxelValue::solid_raw(1).with_state(VoxelState::DEFAULT.with_shape(slope)))
        .enumerate()
        .map(|(at, value)| {
            if at / 9 == 2 {
                value
            } else {
                VoxelValue::EMPTY
            }
        })
        .collect();
    let cells = VoxelChunk::from_values(GridId::new(0), dims, &values).unwrap();
    let whole = region([0; 3], [9, 2, 2]);
    let options = SurfaceMeshOptions::default();
    let mesh = mesh_cube_region(&cells, whole, 1.0, &options)
        .unwrap()
        .unwrap();
    // The slope, its back and its foot, and a triangle at each end.
    assert_eq!(mesh.faces.len(), 5);
}
