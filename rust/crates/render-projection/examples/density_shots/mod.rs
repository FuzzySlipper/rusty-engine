//! The scene the density edit exercises shoot at (#12177), the shots, and
//! their cases: `density_edit_cost` times them, and `render-wgpu`'s
//! `density_edit_draw` draws them.

#![allow(dead_code, reason = "each example uses a part")]

use std::collections::BTreeMap;

use engine_spatial::{
    MaterialSurface, MaterialVoxel, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions,
    SurfaceMode, VertexPlacement, VoxelCollisionScene, VoxelDensityEdit, VoxelDensityOperation,
    VoxelDensityShape,
};

pub const VOXEL: f64 = 0.125;
pub const CHUNK: u32 = 32;
pub const OCCLUSION: f32 = 0.42;
/// Rooms along x and z, each the campaign's corridor shell.
pub const ROOMS: [i64; 2] = [3, 2];
pub const ROOM: [i64; 3] = [48, 28, 64];
pub const FLOOR: u16 = 1;
pub const PANEL: u16 = 2;
pub const RIB: u16 = 3;
pub const CONCRETE: u16 = 4;
pub const SCORCH: u16 = 5;
pub const MATERIALS: [u16; 5] = [FLOOR, PANEL, RIB, CONCRETE, SCORCH];
/// Vertex bytes the renderer uploads: position, normal, uv and colour.
pub const VERTEX_BYTES: usize = 48;
pub const REPEATS: usize = 40;

/// A room's material at a cell: floor, ceiling, ribbed side walls, two
/// pillars and a low barricade.
pub fn cell(x: i64, y: i64, z: i64) -> Option<u16> {
    let [rx, rz] = [x.rem_euclid(ROOM[0]), z.rem_euclid(ROOM[2])];
    let within = |at: i64, low: i64, size: i64| (low..low + size).contains(&at);
    if y < 2 {
        return Some(FLOOR);
    }
    if y >= 26 {
        return Some(CONCRETE);
    }
    if !(4..44).contains(&rx) {
        return Some(if rz % 16 < 3 { RIB } else { PANEL });
    }
    let pillar =
        within(rx, 6, 10) && within(rz, 24, 10) || within(rx, 33, 10) && within(rz, 34, 10);
    if pillar {
        return Some(CONCRETE);
    }
    (within(rx, 16, 18) && y < 12 && within(rz, 16, 6)).then_some(RIB)
}

pub fn options() -> SurfaceMeshOptions {
    SurfaceMeshOptions {
        mode: SurfaceMode::DualContouring,
        vertex_occlusion: OCCLUSION,
        materials: SurfaceMaterials::new(MATERIALS.map(|slot| {
            let (crease_angle_degrees, roughness) = match slot {
                SCORCH => (50.0, 0.08),
                _ => (35.0, 0.0),
            };
            (
                slot,
                MaterialSurface {
                    mode: SurfaceMode::DualContouring,
                    character: SurfaceCharacter {
                        placement: VertexPlacement::Sharp,
                        crease_angle_degrees,
                        roughness,
                    },
                },
            )
        }))
        .expect("materials"),
        ..SurfaceMeshOptions::default()
    }
}

pub fn scene() -> VoxelCollisionScene {
    let [width, depth] = [ROOMS[0] * ROOM[0], ROOMS[1] * ROOM[2]];
    let voxels = (0..depth).flat_map(move |z| {
        (0..ROOM[1]).flat_map(move |y| {
            (0..width).filter_map(move |x| {
                cell(x, y, z).map(|material_slot| MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot,
                })
            })
        })
    });
    VoxelCollisionScene::from_material_voxels_with_mesh_options(VOXEL, CHUNK, voxels, options())
        .expect("scene")
}

pub fn brush(
    center: [f64; 3],
    radius: f64,
    operation: VoxelDensityOperation,
    slot: u16,
) -> VoxelDensityEdit {
    VoxelDensityEdit::Brush {
        shape: VoxelDensityShape::Sphere {
            center: center.map(|value| value * VOXEL),
            radius: radius * VOXEL,
        },
        operation,
        material_slot: slot,
    }
}

/// A crater of `radius` voxels with its scorch one voxel farther out.
pub fn shot(center: [f64; 3], radius: f64) -> Vec<VoxelDensityEdit> {
    vec![
        brush(center, radius, VoxelDensityOperation::Subtract, SCORCH),
        brush(center, radius + 1.0, VoxelDensityOperation::Paint, SCORCH),
    ]
}

/// Deterministic values in 0..1.
pub struct Scatter(pub u64);
impl Scatter {
    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (value ^ (value >> 31)) as f64 / u64::MAX as f64
    }
}

/// The left wall's surface of the room the shots land in, well inside a
/// chunk: x = 52 is the face of the wall between rooms 0 and 1.
pub const WALL: [f64; 3] = [52.0, 14.0, 80.0];
/// Where four chunks meet on that wall is x = 64; the barricade's top there
/// crosses it, and the floor meets z = 64.
pub const CORNER: [f64; 3] = [64.0, 12.0, 80.0];

pub struct Case {
    pub name: &'static str,
    /// Batches run once before the timed ones.
    pub before: Vec<Vec<VoxelDensityEdit>>,
    pub batches: Vec<Vec<VoxelDensityEdit>>,
    /// Start every timed batch from the scene after `before`.
    pub fresh: bool,
}

pub fn cases() -> Vec<Case> {
    let mut random = Scatter(12177);
    let mut near = |center: [f64; 3], spread: f64| -> [f64; 3] {
        [
            center[0] + (random.next() - 0.5),
            center[1] + (random.next() - 0.5) * spread,
            center[2] + (random.next() - 0.5) * spread,
        ]
    };
    let mut small = |radius: f64, name| Case {
        name,
        before: Vec::new(),
        batches: (0..REPEATS)
            .map(|_| shot(near(WALL, 6.0), radius))
            .collect(),
        fresh: true,
    };
    let mut cases = vec![
        small(1.0, "hit r1"),
        small(2.0, "hit r2"),
        small(3.0, "hit r3"),
    ];
    cases.push(Case {
        name: "crater (same place)",
        before: Vec::new(),
        batches: (0..REPEATS).map(|_| shot(near(WALL, 5.0), 2.0)).collect(),
        fresh: false,
    });
    cases.push(Case {
        name: "chunk corner r2",
        before: Vec::new(),
        batches: (0..REPEATS)
            .map(|_| shot(near([64.0, 12.0, 80.0], 1.0), 2.0))
            .collect(),
        fresh: true,
    });
    cases.push(Case {
        name: "floor seam r3",
        before: Vec::new(),
        batches: (0..REPEATS)
            .map(|_| shot(near([64.0, 2.0, 64.0], 1.0), 3.0))
            .collect(),
        fresh: true,
    });
    // Ten shots over the wall in one batch, as sustained fire arrives.
    cases.push(Case {
        name: "sustained 10 shots",
        before: Vec::new(),
        batches: (0..REPEATS)
            .map(|_| (0..10).flat_map(|_| shot(near(WALL, 22.0), 2.0)).collect())
            .collect(),
        fresh: false,
    });
    cases.push(Case {
        name: "refill r3",
        before: vec![shot(WALL, 3.0)],
        batches: vec![vec![brush(WALL, 3.0, VoxelDensityOperation::Add, PANEL)]; REPEATS],
        fresh: true,
    });
    cases.push(Case {
        name: "paint r3",
        before: Vec::new(),
        batches: vec![vec![brush(WALL, 3.0, VoxelDensityOperation::Paint, SCORCH)]; REPEATS],
        fresh: true,
    });
    cases.push(Case {
        name: "blast r14",
        before: Vec::new(),
        batches: vec![shot(CORNER, 14.0); REPEATS],
        fresh: true,
    });
    cases
}

#[derive(Default)]
pub struct Samples(BTreeMap<&'static str, Vec<f64>>);
impl Samples {
    pub fn add(&mut self, name: &'static str, value: f64) {
        self.0.entry(name).or_default().push(value);
    }
    pub fn at(&self, name: &str, fraction: f64) -> f64 {
        let mut values = self.0[name].clone();
        values.sort_unstable_by(f64::total_cmp);
        values[((values.len() - 1) as f64 * fraction).round() as usize]
    }
}
