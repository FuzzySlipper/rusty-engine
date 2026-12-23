//! One tile of heightfield terrain, defined once (#12193): the triangles its
//! heights stand for, its normals, where each vertex morphs to on the coarser
//! ring's surface, how far a place in it has morphed ([`Level`]), and where a
//! ray meets it. The picker reads it here, the CPU mesh path expands it here
//! ([`mesh`]), and render-wgpu's terrain shaders repeat it on the GPU from
//! the same numbers, so the drawn and the picked ground are one surface.
//!
//! Coordinates are tile-local, in the heightfield's own units: x right, z
//! down the rows, y up. A tile is `cells` cells a side. Its heights carry one
//! more sample on every side, for normals that match across tile edges.

mod error;
mod level;
mod mesh;
mod pick;

pub use error::{coarse_error, CoarseLimits, Look};
pub use level::{floor_steps, floors_within, Level, FLOOR_STEPS};
pub use mesh::{mesh, triangle_material, water_mesh, TileMesh, TileWater};
pub use pick::{intersect, TileHit};

/// The height of a sample with no surface. Finite, so a page keeps it through
/// JSON, and a shader can test for it (a NaN it could not).
pub const HOLE: f32 = f32::MIN;

/// Whether a height is no surface: [`HOLE`], or a product's NaN.
pub fn is_hole(height: f32) -> bool {
    height.is_nan() || height <= HOLE
}

/// Whether a cell of corners a (i, j), b (i+1, j), c (i, j+1), d (i+1, j+1)
/// is split along a–d: the diagonal whose ends are nearer in height, so a
/// ridge or a gully is not cut across. Chosen from the heights as sampled: a
/// morph moves the corners, never the diagonal.
pub fn falling_diagonal(a: f32, b: f32, c: f32, d: f32) -> bool {
    (a - d).abs() <= (b - c).abs()
}

/// The corners of a cell's two triangles, wound upward, by the cell's
/// corners a, b, c, d.
pub fn triangles<T: Copy>([a, b, c, d]: [T; 4], falling: bool) -> [[T; 3]; 2] {
    if falling {
        [[a, c, d], [a, d, b]]
    } else {
        [[a, c, b], [b, c, d]]
    }
}

/// The weights of a cell's corners a, b, c, d at (u, v) across it, 0 to 1:
/// the triangle the place falls in, as the GPU interpolates.
pub fn corner_weights(falling: bool, u: f32, v: f32) -> [f32; 4] {
    if falling {
        if v >= u {
            [1.0 - v, 0.0, v - u, u]
        } else {
            [1.0 - u, u - v, 0.0, v]
        }
    } else if u + v <= 1.0 {
        [1.0 - u - v, u, v, 0.0]
    } else {
        [0.0, 1.0 - v, 1.0 - u, u + v - 1.0]
    }
}

/// A place in a grid's cell: which cell, and how far across it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub cell: [usize; 2],
    pub across: [f32; 2],
}

/// A surface at a place: its height, and its normal, not of length 1.
pub type SurfacePoint = (f32, [f32; 3]);

/// A square of heights with one more sample on every side of its vertices:
/// `(cells + 3)²` from vertex (−1, −1), x fastest.
#[derive(Debug, Clone, Copy)]
pub struct Heights<'a> {
    pub cells: usize,
    /// A cell's width.
    pub cell: f64,
    pub values: &'a [f32],
}

impl Heights<'_> {
    /// The height at vertex (i, j), −1 to `cells + 1`.
    pub fn at(&self, i: i64, j: i64) -> f32 {
        self.values[(j + 1) as usize * (self.cells + 3) + (i + 1) as usize]
    }

    pub fn height(&self, i: usize, j: usize) -> f32 {
        self.at(i as i64, j as i64)
    }

    /// A vertex's normal: central differences of the heights about it,
    /// one-sided beside a hole.
    pub fn normal(&self, i: usize, j: usize) -> [f32; 3] {
        let (i, j) = (i as i64, j as i64);
        let here = self.at(i, j);
        if is_hole(here) {
            return [0.0, 1.0, 0.0];
        }
        let slope = |before: f32, after: f32| -> f32 {
            let rise = match (is_hole(before), is_hole(after)) {
                (false, false) => (after - before) / 2.0,
                (true, false) => after - here,
                (false, true) => here - before,
                (true, true) => 0.0,
            };
            rise / self.cell as f32
        };
        let sx = slope(self.at(i - 1, j), self.at(i + 1, j));
        let sz = slope(self.at(i, j - 1), self.at(i, j + 1));
        let length = (sx * sx + 1.0 + sz * sz).sqrt();
        [-sx / length, 1.0 / length, -sz / length]
    }

    /// The heights of cell (i, j)'s corners a, b, c, d.
    pub fn corners(&self, i: usize, j: usize) -> [f32; 4] {
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(di, dj)| self.height(i + di, j + dj))
    }

    /// Whether cell (i, j) splits along its a–d diagonal.
    pub fn falling(&self, i: usize, j: usize) -> bool {
        let [a, b, c, d] = self.corners(i, j);
        falling_diagonal(a, b, c, d)
    }

    /// The place `units` / `per_cell` cells from the first vertex on each
    /// axis, on a cell's near side where it falls between two. None outside.
    pub fn place(&self, units: [u32; 2], per_cell: u32) -> Option<Place> {
        let mut place = Place {
            cell: [0; 2],
            across: [0.0; 2],
        };
        for axis in 0..2 {
            let whole = (units[axis] / per_cell) as usize;
            let part = units[axis] % per_cell;
            (place.cell[axis], place.across[axis]) = if whole < self.cells {
                (whole, part as f32 / per_cell as f32)
            } else if whole == self.cells && part == 0 {
                (self.cells - 1, 1.0)
            } else {
                return None;
            };
        }
        Some(place)
    }

    /// The place at (x, z), or none outside; an edge may round a hair past.
    pub fn place_at(&self, x: f64, z: f64) -> Option<Place> {
        let limit = self.cells as f64;
        let slack = limit * 1e-9;
        let mut place = Place {
            cell: [0; 2],
            across: [0.0; 2],
        };
        for (axis, value) in [x / self.cell, z / self.cell].into_iter().enumerate() {
            if !(-slack..=limit + slack).contains(&value) {
                return None;
            }
            let value = value.clamp(0.0, limit);
            let whole = (value.floor() as usize).min(self.cells - 1);
            place.cell[axis] = whole;
            place.across[axis] = (value - whole as f64) as f32;
        }
        Some(place)
    }

    /// The drawn surface at a place on `ground`'s triangles (its own, or for
    /// water the ground beneath it). None where a corner that carries it is a
    /// hole: every corner within a cell, an edge's two ends on an edge, so two
    /// cells agree about the edge between them.
    pub fn surface(&self, ground: &Heights, place: Place) -> Option<SurfacePoint> {
        let [i, j] = place.cell;
        let [u, v] = place.across;
        let within = u > 0.0 && u < 1.0 && v > 0.0 && v < 1.0;
        let weights = corner_weights(ground.falling(i, j), u, v);
        let mut height = 0.0;
        let mut normal = [0.0; 3];
        for ((di, dj), weight) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().zip(weights) {
            if weight == 0.0 && !within {
                continue;
            }
            let (i, j) = (i + di, j + dj);
            let here = self.height(i, j);
            if is_hole(here) || is_hole(ground.height(i, j)) {
                return None;
            }
            height += here * weight;
            let n = self.normal(i, j);
            for axis in 0..3 {
                normal[axis] += n[axis] * weight;
            }
        }
        Some((height, normal))
    }
}

/// The coarser ring's samples beneath a tile, as much of them as its morph
/// reads: whole coarser cells covering it and the ring of samples about them.
#[derive(Debug, Clone, Copy)]
pub struct Coarser<'a> {
    /// The tile's cells across one coarser cell.
    pub ratio: u32,
    /// Where the tile's first vertex stands past the window's, in tile cells.
    pub offset: [u32; 2],
    pub heights: Heights<'a>,
    pub water: Option<Heights<'a>>,
}

impl Coarser<'_> {
    /// Where vertex (i, j) of the tile stands in the window.
    pub fn place(&self, i: usize, j: usize) -> Option<Place> {
        self.heights.place(
            [self.offset[0] + i as u32, self.offset[1] + j as u32],
            self.ratio,
        )
    }

    pub fn ground(&self, i: usize, j: usize) -> Option<SurfacePoint> {
        self.heights.surface(&self.heights, self.place(i, j)?)
    }

    pub fn water(&self, i: usize, j: usize) -> Option<SurfacePoint> {
        self.water?.surface(&self.heights, self.place(i, j)?)
    }
}

/// How many coarser cells a window needs for a tile of `cells` cells whose
/// first vertex stands `offset` tile cells past the window's.
pub fn window_cells(cells: u32, ratio: u32, offset: [u32; 2]) -> u32 {
    (offset[0].max(offset[1]) + cells).div_ceil(ratio)
}

/// One tile's samples, borrowed from whoever holds them.
#[derive(Debug, Clone, Copy)]
pub struct Page<'a> {
    pub ground: Heights<'a>,
    /// How far a skirt hangs below the tile's edges.
    pub skirt: f32,
    /// Linear RGBA per vertex, `(cells + 1)²`.
    pub colors: Option<&'a [f32]>,
    /// Unorm8 terrain layer weights, `width` per vertex.
    pub layer_weights: Option<(&'a [u8], usize)>,
    /// A material index per vertex; all 0 without.
    pub materials: Option<&'a [u32]>,
    /// The water's level over each height sample; a hole is dry.
    pub water: Option<Heights<'a>>,
    /// Four values per vertex for the water material's shade stage.
    pub water_data: Option<&'a [f32]>,
    /// None for the coarsest ring, which does not morph.
    pub coarser: Option<Coarser<'a>>,
}

impl Page<'_> {
    pub fn cells(&self) -> usize {
        self.ground.cells
    }

    /// Vertices along a side.
    pub fn side(&self) -> usize {
        self.ground.cells + 1
    }

    /// Vertex (i, j)'s height change by the morph's end and its normal there,
    /// or no change where the coarser surface has a hole.
    pub fn target(&self, i: usize, j: usize) -> (f32, [f32; 3]) {
        let height = self.ground.height(i, j);
        morph_target(
            self.coarser.and_then(|coarser| coarser.ground(i, j)),
            height,
            || self.ground.normal(i, j),
        )
    }

    /// The water's, as [`Self::target`]; it stays put where the coarser ring
    /// has no water.
    pub fn water_target(&self, i: usize, j: usize) -> (f32, [f32; 3]) {
        let Some(water) = &self.water else {
            return (0.0, [0.0, 1.0, 0.0]);
        };
        morph_target(
            self.coarser.and_then(|coarser| coarser.water(i, j)),
            water.height(i, j),
            || water.normal(i, j),
        )
    }

    pub fn material(&self, i: usize, j: usize) -> u32 {
        self.materials
            .map_or(0, |materials| materials[j * self.side() + i])
    }

    /// Whether cell (i, j) draws ground: no corner is a hole.
    pub fn solid(&self, i: usize, j: usize) -> bool {
        !self.ground.corners(i, j).into_iter().any(is_hole)
    }

    /// Whether cell (i, j) draws water: its ground draws, and every corner
    /// has a level.
    pub fn wet(&self, i: usize, j: usize) -> bool {
        self.water
            .is_some_and(|water| !water.corners(i, j).into_iter().any(is_hole))
            && self.solid(i, j)
    }
}

fn morph_target(
    target: Option<SurfacePoint>,
    height: f32,
    normal: impl FnOnce() -> [f32; 3],
) -> (f32, [f32; 3]) {
    match target {
        Some((target, n)) => {
            let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            (target - height, n.map(|value| value / length))
        }
        None => (0.0, normal()),
    }
}
