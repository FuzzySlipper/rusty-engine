//! Where a ray meets a tile's drawn surface, from its samples alone.

use crate::{falling_diagonal, triangles, Page};

/// Where a ray first meets a tile's drawn surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileHit {
    /// Along the ray, in units of its direction's length.
    pub distance: f64,
    /// Tile-local.
    pub point: [f64; 3],
    pub normal: [f64; 3],
}

impl Page<'_> {
    /// The first point along a tile-local ray where the drawn ground is met
    /// from above, its vertices raised by `share(x, z)` of the way to their
    /// targets ([`crate::Level::share`]). It reads the samples of the cells
    /// the ray crosses, and builds nothing.
    pub fn pick(
        &self,
        origin: [f64; 3],
        direction: [f64; 3],
        share: impl Fn(f64, f64) -> f64,
    ) -> Option<TileHit> {
        let (cells, cell) = (self.ground.cells, self.ground.cell);
        let extent = cells as f64 * cell;
        // The ray's span over the tile's square, in x and z.
        let (mut enter, mut leave) = (0.0_f64, f64::INFINITY);
        for axis in [0, 2] {
            if direction[axis].abs() < 1e-12 {
                if !(0.0..=extent).contains(&origin[axis]) {
                    return None;
                }
            } else {
                let a = (0.0 - origin[axis]) / direction[axis];
                let b = (extent - origin[axis]) / direction[axis];
                enter = enter.max(a.min(b));
                leave = leave.min(a.max(b));
            }
        }
        if enter > leave {
            return None;
        }
        let vertex = |i: usize, j: usize| -> [f64; 3] {
            let (x, z) = (i as f64 * cell, j as f64 * cell);
            let share = share(x, z);
            let rise = if share > 0.0 {
                f64::from(self.target(i, j).0) * share
            } else {
                0.0
            };
            [x, f64::from(self.ground.height(i, j)) + rise, z]
        };
        // Walk the cells the ray's shadow crosses, nearest first.
        let point =
            |t: f64| std::array::from_fn::<f64, 3, _>(|axis| origin[axis] + direction[axis] * t);
        let cell_of = |value: f64| ((value / cell).floor() as i64).clamp(0, cells as i64 - 1);
        let start = point(enter);
        let (mut i, mut j) = (cell_of(start[0]), cell_of(start[2]));
        let step = |axis: usize| if direction[axis] > 0.0 { 1 } else { -1 };
        let next_edge = |index: i64, axis: usize| -> f64 {
            if direction[axis].abs() < 1e-12 {
                return f64::INFINITY;
            }
            let edge = if direction[axis] > 0.0 {
                index + 1
            } else {
                index
            } as f64
                * cell;
            (edge - origin[axis]) / direction[axis]
        };
        loop {
            let (ci, cj) = (i as usize, j as usize);
            if self.solid(ci, cj) {
                let corners =
                    [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(di, dj)| vertex(ci + di, cj + dj));
                let [a, b, c, d] = self.ground.corners(ci, cj);
                let best = triangles(corners, falling_diagonal(a, b, c, d))
                    .iter()
                    .filter_map(|triangle| intersect(origin, direction, triangle))
                    .min_by(|x, y| x.distance.total_cmp(&y.distance));
                if best.is_some() {
                    return best;
                }
            }
            let (tx, tz) = (next_edge(i, 0), next_edge(j, 2));
            if tx.min(tz) > leave {
                return None;
            }
            if tx <= tz {
                i += step(0);
            } else {
                j += step(2);
            }
            if !(0..cells as i64).contains(&i) || !(0..cells as i64).contains(&j) {
                return None;
            }
        }
    }
}

/// Where a ray meets a triangle's upper face (Möller–Trumbore).
pub fn intersect(
    origin: [f64; 3],
    direction: [f64; 3],
    triangle: &[[f64; 3]; 3],
) -> Option<TileHit> {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let [p0, p1, p2] = *triangle;
    let (e1, e2) = (sub(p1, p0), sub(p2, p0));
    let normal = cross(e1, e2);
    // Only the upper face: the ray runs against the normal.
    if dot(normal, direction) >= 0.0 {
        return None;
    }
    let h = cross(direction, e2);
    let a = dot(e1, h);
    let f = 1.0 / a;
    let s = sub(origin, p0);
    let u = f * dot(s, h);
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = f * dot(direction, q);
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = f * dot(e2, q);
    if distance < 0.0 {
        return None;
    }
    let length = dot(normal, normal).sqrt();
    Some(TileHit {
        distance,
        point: std::array::from_fn(|axis| origin[axis] + direction[axis] * distance),
        normal: normal.map(|value| value / length),
    })
}
