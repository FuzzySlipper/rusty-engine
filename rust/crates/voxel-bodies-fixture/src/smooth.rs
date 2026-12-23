//! The smooth reference: wall impacts for a dual-contoured scene of the same
//! corridor, each a density subtraction with paint one voxel farther out in
//! the same transaction. Same places, same cameras; the surface and its
//! collision differ from discrete cells.

use crate::{corridor::corridor, material::CHARRED, staging::Camera, VOXEL_SIZE};

/// The chunk edge the smooth exercise uses, in cells.
pub const CHUNK: u32 = 32;
/// The material the paint leaves.
pub const PAINT_MATERIAL: u8 = CHARRED;

/// One transaction, in room cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallShot {
    pub centre: [f64; 3],
    pub radius: f64,
    /// Puts material back instead of taking it, with the wall's own
    /// material and no paint.
    pub refill: bool,
}

impl WallShot {
    /// How far the paint reaches: one voxel past the cut.
    pub fn paint_radius(&self) -> f64 {
        self.radius + 1.0
    }

    /// The centre in world metres.
    pub fn centre_metres(&self) -> [f64; 3] {
        self.centre.map(|edge| edge * VOXEL_SIZE)
    }
}

/// A named series, one refresh after each shot.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: &'static str,
    pub shots: Vec<WallShot>,
}

/// The skin of the low-x wall, where the shots land.
const SKIN: f64 = 4.0;

const fn cut(y: f64, z: f64, radius: f64) -> WallShot {
    WallShot {
        centre: [SKIN, y, z],
        radius,
        refill: false,
    }
}

/// Every series, each from a pristine corridor.
pub fn series() -> Vec<Series> {
    let named = |name, shots| Series { name, shots };
    vec![
        // One of each size, apart, well inside a chunk.
        named(
            "sizes",
            vec![
                cut(14.0, 37.0, 1.0),
                cut(14.0, 41.0, 2.0),
                cut(14.0, 46.0, 3.0),
            ],
        ),
        // Sustained fire into one crater.
        named(
            "crater",
            (0..12)
                .map(|shot| {
                    let turn = f64::from(shot) * 2.4;
                    cut(14.0 + 1.6 * turn.sin(), 43.0 + 1.6 * turn.cos(), 2.0)
                })
                .collect(),
        ),
        // Across the seam between two chunks. With the room moved by
        // CORNER_SHIFT the same shots straddle eight.
        named("seam", vec![cut(14.0, 32.0, 2.0), cut(14.0, 32.0, 3.0)]),
        // A cut, its refill, and a second cut across the mended wall.
        named(
            "refill",
            vec![
                cut(14.0, 41.0, 3.0),
                WallShot {
                    refill: true,
                    ..cut(14.0, 41.0, 3.0)
                },
                cut(15.0, 43.0, 2.0),
            ],
        ),
        // One large edit.
        named("large", vec![cut(14.0, 41.0, 8.0)]),
    ]
}

/// Add this many cells to the room to stand a corner of eight chunks on the
/// `seam` series' point of the wall.
pub const CORNER_SHIFT: [i64; 3] = [28, 18, 0];

/// The view the smooth and discrete walls are compared from.
pub const WALL_VIEW: Camera = crate::staging::WALL;

/// Every solid cell of the still corridor, with its material: the source of
/// a scene that holds all of it at once. The moving panel is left out.
pub fn solids() -> impl Iterator<Item = ([i64; 3], u8)> {
    corridor()
        .into_iter()
        .filter(|body| !body.carried)
        .flat_map(|body| {
            let origin = body.origin;
            let grid = body.grid;
            (0..grid.cells.len()).filter_map(move |index| {
                let material = grid.cells[index];
                let cell = grid.cell(index);
                (material != 0).then(|| {
                    let at = std::array::from_fn(|axis| i64::from(cell[axis] + origin[axis]));
                    (at, material)
                })
            })
        })
}
