//! A Gaussian's covariance, and what lies of it along a line.

/// Row and column of each of a covariance's six numbers.
pub const PLACES: [(usize, usize); 6] = [(0, 0), (1, 1), (2, 2), (0, 1), (0, 2), (1, 2)];

pub fn length(way: [f32; 3]) -> f32 {
    dot(way, way).sqrt()
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// xx, yy, zz, xy, xz, yz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spread(pub [f32; 6]);

impl Spread {
    /// The same `width` every way.
    pub fn ball(width: f32) -> Self {
        let square = width * width;
        Self([square, square, square, 0.0, 0.0, 0.0])
    }

    pub fn widen(&mut self, by: [f32; 3]) {
        for (side, by) in self.0.iter_mut().zip(by) {
            *side += by;
        }
    }

    pub fn stretch(&mut self, way: [f32; 3], by: f32) {
        for (side, (row, column)) in self.0.iter_mut().zip(PLACES) {
            *side += by * way[row] * way[column];
        }
    }

    /// Moves what is a metre higher `by` farther along x and z.
    pub fn lean(&mut self, by: [f32; 2]) {
        let [xx, yy, zz, xy, xz, yz] = self.0;
        let [x, z] = by;
        self.0 = [
            xx + 2.0 * x * xy + x * x * yy,
            yy,
            zz + 2.0 * z * yz + z * z * yy,
            xy + x * yy,
            xz + x * yz + z * xy + x * z * yy,
            yz + z * yy,
        ];
    }

    /// Two widths across it, the larger first: how wide it is along the
    /// ground, and tall, as deviations.
    pub fn widths(&self) -> [f32; 2] {
        let along = (0.5 * (self.0[0] + self.0[2])).max(1e-6).sqrt();
        [along, self.0[1].max(1e-6).sqrt()]
    }

    /// The inverse, and the determinant.
    pub fn inverse(&self) -> ([f32; 6], f32) {
        let [xx, yy, zz, xy, xz, yz] = self.0;
        let (a, b, c) = (yy * zz - yz * yz, xz * yz - xy * zz, xy * yz - xz * yy);
        let whole = (xx * a + xy * b + xz * c).max(1e-12);
        let sides = [
            a,
            xx * zz - xz * xz,
            xx * yy - xy * xy,
            b,
            c,
            xy * xz - xx * yz,
        ];
        (sides.map(|side| side / whole), whole)
    }
}

/// Farther than this many of its widths from its middle a Gaussian is nothing.
const NOTHING: f32 = 4.5;

/// The integral, along the way between two points, of the Gaussian of weight
/// one about `at`: per square metre.
pub fn along(at: [f32; 3], spread: &Spread, from: [f32; 3], to: [f32; 3]) -> f32 {
    let way = [0, 1, 2].map(|axis| to[axis] - from[axis]);
    let far = length(way);
    if far <= 1e-6 {
        return 0.0;
    }
    let way = way.map(|side| side / far);
    let start = [0, 1, 2].map(|axis| from[axis] - at[axis]);
    // None of it is that many of its widths off.
    let nearest = (-dot(start, way)).clamp(0.0, far);
    let gap = [0, 1, 2].map(|axis| start[axis] + way[axis] * nearest);
    let [wide, high, deep, ..] = spread.0;
    if dot(gap, gap) > NOTHING * NOTHING * (wide + high + deep) {
        return 0.0;
    }
    let ([xx, yy, zz, xy, xz, yz], whole) = spread.inverse();
    let turned = |v: [f32; 3]| {
        [
            xx * v[0] + xy * v[1] + xz * v[2],
            xy * v[0] + yy * v[1] + yz * v[2],
            xz * v[0] + yz * v[1] + zz * v[2],
        ]
    };
    let square = dot(way, turned(way)).max(1e-12);
    let middle = dot(way, turned(start)) / square;
    let off = dot(start, turned(start)) - middle * middle * square;
    let scale = (0.5 * square).sqrt();
    let share = 0.5 * (erf((far + middle) * scale) - erf(middle * scale));
    // Over the plane across the way.
    (-0.5 * off.max(0.0)).exp() * share / (std::f32::consts::TAU * (whole * square).sqrt())
}

/// Abramowitz and Stegun 7.1.26, within 1.5e-7.
fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let sum = t
        * (0.254_829_6
            + t * (-0.284_496_72 + t * (1.421_413_8 + t * (-1.453_152_1 + t * 1.061_405_4))));
    (1.0 - sum * (-x * x).exp()).copysign(x)
}
