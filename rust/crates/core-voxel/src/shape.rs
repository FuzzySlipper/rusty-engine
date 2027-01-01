//! How a drawing cuts a cell (a trial, #13405): marching cubes' stepped shapes,
//! with every corner on a corner of the cell. The cell is solid all the same.

/// A cube, or a cube cut at 45 degrees: a slope takes an edge off it, an outer
/// corner leaves one corner of it, and an inner corner takes one off.
///
/// What is cut lies toward [`Self::faces`]: a step of -1 or 1 along each of two
/// axes for a slope, and of all three for a corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct VoxelShape(pub(crate) u8);

/// How much of a side of a cell its shape covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideCover {
    Whole,
    /// The half with these three corners of the cell.
    Half([u8; 3]),
    /// Nothing, or no more than an edge.
    Open,
}

const SLOPES: u8 = 1;
const OUTER: u8 = 13;
const INNER: u8 = 21;
const END: u8 = 29;

impl VoxelShape {
    pub const CUBE: Self = Self(0);

    /// All but the cube.
    pub fn all() -> impl Iterator<Item = Self> {
        (SLOPES..END).map(Self)
    }

    /// The slope or outer corner that looks along `faces`; `inner` for the
    /// inner corner. `None` unless two or three axes have a step, and three for
    /// an inner corner.
    pub fn toward(faces: [i8; 3], inner: bool) -> Option<Self> {
        let sign = |axis: usize| u8::from(faces[axis % 3] > 0);
        let level = faces.iter().filter(|step| **step == 0).count();
        match (level, inner) {
            (0, _) => {
                let corner = sign(0) | sign(1) << 1 | sign(2) << 2;
                Some(Self(if inner { INNER } else { OUTER } + corner))
            }
            (1, false) => {
                let along = faces.iter().position(|step| *step == 0)?;
                Some(Self(
                    SLOPES + 4 * along as u8 + (sign(along + 1) | sign(along + 2) << 1),
                ))
            }
            _ => None,
        }
    }

    pub const fn is_cube(self) -> bool {
        self.0 == 0 || self.0 >= END
    }

    pub const fn is_inner(self) -> bool {
        self.0 >= INNER && self.0 < END
    }

    /// Where the cut looks, by axis; no way for a cube.
    pub fn faces(self) -> [i8; 3] {
        let step = |bits: u8, at: u8| if bits >> at & 1 != 0 { 1 } else { -1 };
        match self.0 {
            SLOPES..OUTER => {
                let (along, bits) = ((self.0 - SLOPES) / 4, (self.0 - SLOPES) % 4);
                let mut faces = [0; 3];
                faces[(along as usize + 1) % 3] = step(bits, 0);
                faces[(along as usize + 2) % 3] = step(bits, 1);
                faces
            }
            OUTER..END => {
                let bits = (self.0 - OUTER) % 8;
                [step(bits, 0), step(bits, 1), step(bits, 2)]
            }
            _ => [0; 3],
        }
    }

    /// Turned with its cell: `axes[from]` is where the axis `from` comes to.
    pub fn turned(self, axes: [[i64; 3]; 3]) -> Self {
        let faces = self.faces();
        let turned = std::array::from_fn(|to| {
            (0..3)
                .map(|from| axes[from][to] as i8 * faces[from])
                .sum::<i8>()
        });
        Self::toward(turned, self.is_inner()).unwrap_or(Self::CUBE)
    }

    /// Along how many of its axes a corner of the cell, a bit an axis, lies on
    /// the side that is cut.
    fn outward(self, corner: u8) -> u32 {
        let faces = self.faces();
        (0..3)
            .filter(|&axis| faces[axis] != 0 && (faces[axis] > 0) == (corner >> axis & 1 != 0))
            .count() as u32
    }

    /// The steps outward at which the cut passes.
    fn cut_at(self) -> u32 {
        1 + u32::from(self.is_inner())
    }

    /// How much it covers of the side across `axis`, at that axis's far end or
    /// near one.
    pub fn side(self, axis: usize, far: bool) -> SideCover {
        if self.is_cube() {
            return SideCover::Whole;
        }
        let on = (0..8_u8).filter(|corner| (corner >> axis & 1 != 0) == far);
        let mut left = on.filter(|corner| self.outward(*corner) <= self.cut_at());
        match [left.next(), left.next(), left.next(), left.next()] {
            [Some(_), Some(_), Some(_), Some(_)] => SideCover::Whole,
            [Some(a), Some(b), Some(c), None] => SideCover::Half([a, b, c]),
            _ => SideCover::Open,
        }
    }

    /// The corners of the cut: four of a slope, three of a corner. In no order.
    pub fn cut(self) -> impl Iterator<Item = u8> {
        (0..8_u8).filter(move |corner| !self.is_cube() && self.outward(*corner) == self.cut_at())
    }

    /// What it is in one of the eight cells half as wide that make the cell up,
    /// a bit an axis; `None` where nothing is left. Together they have its shape.
    pub fn half(self, part: u8) -> Option<Self> {
        if self.is_cube() {
            return Some(self);
        }
        let faces = self.faces();
        let of = |inner| Self::toward(faces, inner);
        let is_slope = faces.contains(&0);
        match (is_slope, self.is_inner(), self.outward(part)) {
            (true, _, 0) | (false, true, 0 | 1) => Some(Self::CUBE),
            (true, _, 1) => Some(self),
            (false, false, 0) | (false, true, 2) => of(true),
            (false, false, 1) | (false, true, 3) => of(false),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_is_where_it_faces() {
        let mut seen = std::collections::HashSet::new();
        for shape in VoxelShape::all() {
            assert_eq!(
                VoxelShape::toward(shape.faces(), shape.is_inner()),
                Some(shape)
            );
            assert!(seen.insert((shape.faces(), shape.is_inner())));
        }
        assert_eq!(seen.len(), 28);
    }

    #[test]
    fn its_sides_and_halves_are_of_one_solid() {
        // Whether a point of the cell, in sixths, is left.
        let holds = |shape: VoxelShape, at: [f64; 3]| {
            let faces = shape.faces();
            let out: f64 = (0..3)
                .map(|axis| match faces[axis] {
                    0 => 0.0,
                    1 => at[axis],
                    _ => 1.0 - at[axis],
                })
                .sum();
            shape.is_cube() || out <= f64::from(shape.cut_at())
        };
        for shape in VoxelShape::all() {
            for part in 0..8_u8 {
                let corner = [0, 1, 2].map(|axis| f64::from(part >> axis & 1));
                for at in [
                    [0.1, 0.2, 0.3],
                    [0.9, 0.7, 0.8],
                    [0.5, 0.15, 0.25],
                    [0.6, 0.9, 0.2],
                ] {
                    let whole = std::array::from_fn(|axis| (at[axis] + corner[axis]) / 2.0);
                    let left = shape.half(part).is_some_and(|half| holds(half, at));
                    assert_eq!(left, holds(shape, whole), "{shape:?} {part} {at:?}");
                }
            }
        }
    }
}
