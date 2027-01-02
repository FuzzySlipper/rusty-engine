//! Cells that are cut among cubes: what is meshed of them is the
//! whole side of one solid, without a hole or a face inside.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{
    ChunkCoord, ChunkDims, Direction6, GridId, LocalVoxelCoord, LocalVoxelRegion, VoxelGridSpec,
};
use core_voxel::{SideCover, VoxelShape, VoxelState, VoxelValue};
use svc_cube_faces::CubeFace;
use svc_mesh::{
    mesh_cube_region, mesh_relief_chunk, mesh_relief_region, mesh_voxel_chunk, CubeFaces,
    CubeRelief, MaterialSurface, Reliefs, SurfaceMaterials, SurfaceMeshOptions, SurfaceMode,
    VoxelMesh,
};
use svc_spatial::VoxelWorld;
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

/// A reconstructed surface goes round a cut cell as round a whole cube, so one
/// that is open toward it is whole: else there is a hole beside it.
#[test]
fn a_cut_cell_open_toward_soil_is_whole() {
    const SOIL: u16 = 2;
    let smooth = MaterialSurface {
        mode: SurfaceMode::DualContouring,
        character: Default::default(),
    };
    let options = SurfaceMeshOptions {
        materials: SurfaceMaterials::new([(SOIL, smooth)]).unwrap(),
        ..SurfaceMeshOptions::default()
    };
    let cut = vec![true, false, false, false];
    let relief = Arc::new(CubeRelief::new(2, cut, 0, 0.0).unwrap());
    let reliefs = Reliefs::of([(1, relief)]);
    for (seed, cut) in (1..20_u64).zip([2, 5, 10].into_iter().cycle()) {
        let cells = cells(seed * 0x1_3464, cut);
        let slot = |at: [i64; 3]| {
            let at = LocalVoxelCoord::new(
                u32::try_from(at[0]).ok()?,
                u32::try_from(at[1]).ok()?,
                u32::try_from(at[2]).ok()?,
            );
            cells.get(at)?.material().map(|slot| slot.raw())
        };
        let mut wanted = VoxelChunk::new(cells.grid_id(), cells.dims());
        for (at, value) in cells.iter().filter(|(_, value)| value.is_solid()) {
            let cell = at.to_array().map(i64::from);
            if slot(cell) == Some(SOIL) {
                continue;
            }
            let shape = value.state().shape();
            let is_open = Direction6::ALL.into_iter().any(|side| {
                let step = side.offset();
                let beside = std::array::from_fn(|axis| cell[axis] + i64::from(step[axis]));
                shape.side(side.axis().index(), side.is_positive()) != SideCover::Whole
                    && slot(beside) == Some(SOIL)
            });
            let state = value.state();
            let state = if is_open { state.plain() } else { state };
            wanted.set(at, value.with_state(state)).unwrap();
        }
        let spec = VoxelGridSpec::new(cells.grid_id(), 1.0, cells.dims()).unwrap();
        let mut world = VoxelWorld::new(spec);
        world.insert(ChunkCoord::ORIGIN, cells.clone());
        let mesh = mesh_voxel_chunk(&world, ChunkCoord::ORIGIN, &options)
            .unwrap()
            .unwrap();
        let VoxelMesh::Cubes(cubes) = mesh.mesh else {
            panic!("cubes apart from soil")
        };
        assert!(mesh.smooth.is_some());
        assert_eq!(closed(std::slice::from_ref(&cubes)), (sixths(&wanted), 0));
        // With relief no half of it is missing either.
        let carved = mesh_relief_chunk(&world, ChunkCoord::ORIGIN, &reliefs, &options)
            .unwrap()
            .unwrap()
            .mesh
            .unwrap();
        let (volume, open) = closed(std::slice::from_ref(&carved));
        let halves = carved.shape.cell_size < 1.0;
        assert!(halves || cut == 10);
        let all = sixths(&wanted) * if halves { 8 } else { 1 };
        assert_eq!(open, 0, "{seed} {cut}: {volume} of {all}");
        assert!(volume <= all && volume * 10 > all * 6, "{volume} of {all}");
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

const WOOD: u16 = 1;
const GLASS: u16 = 2;

/// Relief on the wood, and glass that is seen through.
fn carved_wood_and_glass() -> (Reliefs, SurfaceMeshOptions) {
    let picture = (0..16).map(|at| at % 3 == 0).collect();
    let relief = Arc::new(CubeRelief::new(4, picture, 0, 0.0).unwrap());
    let options = SurfaceMeshOptions {
        non_occluding: BTreeSet::from([GLASS]),
        ..SurfaceMeshOptions::default()
    };
    (Reliefs::of([(WOOD, relief)]), options)
}

#[test]
fn a_cut_cell_of_glass_is_as_whole_beside_relief_as_without() {
    let (reliefs, options) = carved_wood_and_glass();
    let dims = ChunkDims::new(7, 4, 4).unwrap();
    let whole = region([0; 3], [7, 4, 4]);
    for shape in VoxelShape::all() {
        // A wall of wood, and a cell of glass away from it.
        let values: Vec<VoxelValue> = (0..dims.volume() as u32)
            .map(|at| match [at % 7, at / 7 % 4, at / 28] {
                [5, 1, 1] => {
                    VoxelValue::solid_raw(GLASS).with_state(VoxelState::DEFAULT.with_shape(shape))
                }
                [0 | 1, ..] => VoxelValue::solid_raw(WOOD),
                _ => VoxelValue::EMPTY,
            })
            .collect();
        let cells = VoxelChunk::from_values(GridId::new(0), dims, &values).unwrap();
        let glass = |mut mesh: CubeFaces| {
            let of_glass = mesh
                .groups
                .iter()
                .filter(|group| group.material_slot == GLASS);
            let faces = of_glass.flat_map(|group| {
                let [start, count] = [group.start, group.count].map(|at| at as usize / 6);
                mesh.faces[start..start + count].to_vec()
            });
            mesh.faces = faces.collect();
            (mesh.shape.cell_size, closed(&[mesh]))
        };
        let plain = mesh_cube_region(&cells, whole, 1.0, &options);
        assert_eq!(glass(plain.unwrap().unwrap()), (1.0, (6, 0)), "{shape:?}");
        // In half cells, of which a cube has eight.
        let carved = mesh_relief_region(&cells, whole, 1.0, [0; 3], &reliefs, &options);
        assert_eq!(glass(carved.unwrap().unwrap()), (0.5, (48, 0)), "{shape:?}");
    }
}

#[test]
fn cut_cells_of_glass_are_meshed_as_cubes_of_it() {
    let (reliefs, options) = carved_wood_and_glass();
    let whole = region([0; 3], [EDGE; 3]);
    for seed in 1..20_u64 {
        let cut = cells(seed * 0x2_545f, 6);
        let values: Vec<VoxelValue> = (cut.iter())
            .map(|(_, value)| match value.material() {
                Some(slot) if slot.raw() == GLASS => value.with_state(value.state().plain()),
                _ => value,
            })
            .collect();
        let cubes = VoxelChunk::from_values(GridId::new(0), cut.dims(), &values).unwrap();
        let [cut, cubes] = [cut, cubes].map(|cells| {
            let carved = mesh_relief_region(&cells, whole, 1.0, [0; 3], &reliefs, &options);
            let carved = carved.unwrap().unwrap();
            assert_eq!(carved.shape.cell_size, 0.5);
            let plain = mesh_cube_region(&cells, whole, 1.0, &options);
            [carved, plain.unwrap().unwrap()].map(|mesh| (mesh.faces, mesh.groups))
        });
        assert_eq!(cut, cubes);
    }
}
