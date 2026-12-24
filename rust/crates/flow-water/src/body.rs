//! Where a place's water stands, for what looks out from inside it.

use std::sync::Arc;

use crate::sheet::{Patch, FINE};

/// The water that stands in a place: every node with a surface over it, and
/// where in its cell that node is. Lengths are metres from the place's lowest
/// corner.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Body {
    /// A fine voxel's side, and how many a cell has.
    pub(crate) edge: f32,
    pub(crate) side: u32,
    /// Cells along x, y and z.
    pub(crate) dims: [u32; 3],
    /// By their cells.
    pub(crate) standing: Vec<Standing>,
}

/// One node of it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Standing {
    pub(crate) cell: u32,
    pub(crate) patch: Patch,
    /// Quads a side its surface is drawn in; 0 where another node draws the
    /// surface over it.
    pub(crate) quads: u32,
    /// Its voxels in the cell, a bit each, x fastest, then y, then z; none
    /// where all are.
    pub(crate) open: Option<Arc<[u32]>>,
}

impl Standing {
    /// Whether a voxel of its cell is its own.
    fn has(&self, side: u32, [x, y, z]: [u32; 3]) -> bool {
        let bit = x + side * (y + side * z);
        (self.open.as_ref()).is_none_or(|open| open[(bit / 32) as usize] >> (bit % 32) & 1 == 1)
    }

    /// How high its surface is drawn at a place in the cell, 0 to 1: on the
    /// triangles of [`crate::Mesh`].
    fn height(&self, at: [f32; 2]) -> f32 {
        if self.quads == 0 {
            return self.patch.at(at[0], at[1]).0;
        }
        let quads = self.quads as f32;
        let [x, z] = at.map(|along| (along * quads).clamp(0.0, quads));
        let [low_x, low_z] = [x, z].map(|along| along.floor().min(quads - 1.0));
        let [s, t] = [x - low_x, z - low_z];
        let corner = |x: f32, z: f32| self.patch.at((low_x + x) / quads, (low_z + z) / quads).0;
        let corners = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]].map(|[x, z]| corner(x, z));
        on_triangles(corners, [s, t])
    }
}

/// How high a quad is at a place in it, 0 to 1 along x and z, drawn as two
/// triangles that share the line from its lowest corner to its highest. Its
/// corners go `x + 2 * z`.
pub fn on_triangles([low, right, back, high]: [f32; 4], [s, t]: [f32; 2]) -> f32 {
    if t > s {
        low + t * (back - low) + s * (high - back)
    } else {
        low + s * (right - low) + t * (high - right)
    }
}

impl Body {
    pub fn is_empty(&self) -> bool {
        self.standing.is_empty()
    }

    /// A voxel's side: how finely the surface is drawn at most.
    pub fn edge(&self) -> f32 {
        self.edge
    }

    /// The box round the cells it stands in.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let (mut min, mut max) = ([u32::MAX; 3], [0; 3]);
        for standing in &self.standing {
            let place = self.place(standing.cell);
            min = [0, 1, 2].map(|k| min[k].min(place[k]));
            max = [0, 1, 2].map(|k| max[k].max(place[k] + 1));
        }
        let cell = self.cell();
        (
            min.map(|along| along as f32 * cell),
            max.map(|along| along as f32 * cell),
        )
    }

    /// How high the water stands at a point or under it in the same cell;
    /// none where no water stands and in solid.
    pub fn surface(&self, point: [f32; 3]) -> Option<f32> {
        let at = self.standing_at(point)?;
        Some(at.height(self.within(point)))
    }

    /// Whether a point is in the water.
    pub fn holds(&self, point: [f32; 3]) -> bool {
        self.surface(point).is_some_and(|height| height > point[1])
    }

    /// How high the surface is drawn at `x` and `z`, where it is nearest to the
    /// height `near`: a slope may reach out of the cell of the node it is.
    pub fn drawn(&self, x: f32, near: f32, z: f32) -> Option<f32> {
        // At a side of its cell it is either neighbour's.
        const ASIDE: f32 = 1.0e-3;
        let cell = self.cell();
        let mut nearest: Option<f32> = None;
        for [right, back] in [[1.0, 1.0], [-1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]] {
            for up in [-cell, 0.0, cell] {
                let Some((cell_at, [vx, _, vz])) =
                    self.voxel([x + right * ASIDE, near + up, z + back * ASIDE])
                else {
                    continue;
                };
                let place = self.place(cell_at);
                let at = [x / cell - place[0] as f32, z / cell - place[2] as f32];
                for standing in self.of(cell_at) {
                    let under = |y: u32| standing.has(self.side, [vx, y, vz]);
                    if standing.quads > 0 && (0..self.side).any(under) {
                        let height = standing.height(at);
                        if nearest.is_none_or(|other| (height - near).abs() < (other - near).abs())
                        {
                            nearest = Some(height);
                        }
                    }
                }
            }
        }
        nearest
    }

    fn cell(&self) -> f32 {
        self.edge * self.side as f32
    }

    fn place(&self, cell: u32) -> [u32; 3] {
        let [x, y, _] = self.dims;
        [cell % x, cell / x % y, cell / (x * y)]
    }

    fn within(&self, point: [f32; 3]) -> [f32; 2] {
        [point[0], point[2]].map(|along| (along / self.cell()).fract())
    }

    /// The cell of a point, and its voxel there.
    fn voxel(&self, point: [f32; 3]) -> Option<(u32, [u32; 3])> {
        let voxel = point.map(|along| (along / self.edge).floor());
        let last = self.dims.map(|cells| (cells * self.side) as f32);
        if !(0..3).all(|k| voxel[k] >= 0.0 && voxel[k] < last[k]) {
            return None;
        }
        let voxel = voxel.map(|along| along as u32);
        let place = voxel.map(|along| along / self.side);
        let cell = place[0] + self.dims[0] * (place[1] + self.dims[1] * place[2]);
        Some((cell, voxel.map(|along| along % self.side)))
    }

    /// The nodes in a cell.
    fn of(&self, cell: u32) -> impl Iterator<Item = &Standing> {
        let first = (self.standing).partition_point(|standing| standing.cell < cell);
        (self.standing[first..].iter()).take_while(move |standing| standing.cell == cell)
    }

    fn standing_at(&self, point: [f32; 3]) -> Option<&Standing> {
        let (cell, voxel) = self.voxel(point)?;
        self.of(cell)
            .find(|standing| standing.has(self.side, voxel))
    }
}

/// Quads a side a node's surface is drawn in, `side` voxels wide: `whole`
/// where it covers its cell.
pub(crate) fn quads(patch: &Patch, whole: bool, side: usize) -> usize {
    match (whole, patch.flat()) {
        (false, _) => side,
        (true, true) => 1,
        (true, false) => FINE,
    }
}
