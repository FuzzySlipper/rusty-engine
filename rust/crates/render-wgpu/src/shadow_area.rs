//! What of a shadow layer's map no longer agrees with its casters: nothing,
//! a rectangle of its tile, or the whole. A caster that moved or was edited
//! shades no further than its bounds do, seen from the light, so only that
//! rectangle is cleared and drawn again, through a scissor.

use glam::{Mat4, Vec3, Vec4};

use crate::batch::{self, Frustum};
use crate::tables::Aabb;

/// Nearer a lamp than its near view begins (`shadows.rs`) nothing casts.
const NEAREST: f32 = 0.01;

/// A rectangle of texels from its tile's corner, `max` exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Area {
    pub min: [u32; 2],
    pub max: [u32; 2],
}

impl Area {
    pub fn size(&self) -> [u32; 2] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1]]
    }

    /// What of `view_proj`, drawn over `side` texels, falls within it.
    pub fn frustum(&self, view_proj: &Mat4, side: u32) -> Frustum {
        let at = |texel: u32| 2.0 * texel as f32 / side as f32 - 1.0;
        let (low, high) = (self.min.map(at), self.max.map(at));
        // Texels count down, clip space up.
        let (low, high) = ([low[0], -high[1]], [high[0], -low[1]]);
        let scale = |axis: usize| 2.0 / (high[axis] - low[axis]);
        let shift = |axis: usize| -0.5 * (high[axis] + low[axis]) * scale(axis);
        let narrowed = Mat4::from_cols(
            Vec4::new(scale(0), 0.0, 0.0, 0.0),
            Vec4::new(0.0, scale(1), 0.0, 0.0),
            Vec4::Z,
            Vec4::new(shift(0), shift(1), 0.0, 1.0),
        );
        Frustum::shadow(&(narrowed * *view_proj))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stale {
    #[default]
    No,
    Within(Area),
    Whole,
}

impl Stale {
    pub fn any(&self) -> bool {
        *self != Self::No
    }

    pub fn add(&mut self, other: Self) {
        *self = match (*self, other) {
            (Self::Whole, _) | (_, Self::Whole) => Self::Whole,
            (Self::No, stale) | (stale, Self::No) => stale,
            (Self::Within(a), Self::Within(b)) => Self::Within(Area {
                min: std::array::from_fn(|axis| a.min[axis].min(b.min[axis])),
                max: std::array::from_fn(|axis| a.max[axis].max(b.max[axis])),
            }),
        };
    }

    /// Where `bounds` may shade a map of `side` texels a side, drawn with
    /// `view_proj`.
    pub fn under(bounds: &Aabb, view_proj: &Mat4, side: u32) -> Self {
        let rows = [0, 1, 3].map(|row| view_proj.row(row));
        let [across, up, deep] = rows;
        if bounds.is_empty()
            || !Frustum::sides(across, up, deep)
                .iter()
                .all(|plane| batch::reaches(plane, bounds))
        {
            return Self::No;
        }
        let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
        for corner in 0..8u32 {
            let at = Vec3::select(
                glam::BVec3::new(corner & 1 != 0, corner & 2 != 0, corner & 4 != 0),
                bounds.max,
                bounds.min,
            )
            .extend(1.0);
            let depth = deep.dot(at);
            if depth < NEAREST {
                return Self::Whole;
            }
            let point = [across.dot(at) / depth, -up.dot(at) / depth];
            for axis in 0..2 {
                low[axis] = low[axis].min(point[axis]);
                high[axis] = high[axis].max(point[axis]);
            }
        }
        // A texel more on every side, for rounding.
        let texel = |at: f32| (0.5 * at + 0.5) * side as f32;
        let min = low.map(|at| (texel(at).floor() - 1.0).max(0.0) as u32);
        let max = high.map(|at| (texel(at).ceil() + 1.0).clamp(0.0, side as f32) as u32);
        if min == [0; 2] && max == [side; 2] {
            Self::Whole
        } else if min[0] >= max[0] || min[1] >= max[1] {
            Self::No
        } else {
            Self::Within(Area { min, max })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(at: [f32; 3], half: f32) -> Aabb {
        Aabb {
            min: Vec3::from(at) - half,
            max: Vec3::from(at) + half,
        }
    }

    #[test]
    fn a_box_shades_the_rectangle_it_covers() {
        // 16 m a side over 64 texels, from above: +x right, -z up.
        let light = glam::camera::rh::view::look_to_mat4(Vec3::Y * 10.0, Vec3::NEG_Y, Vec3::NEG_Z);
        let view =
            glam::camera::rh::proj::directx::orthographic(-8.0, 8.0, -8.0, 8.0, 0.0, 20.0) * light;
        let under = |bounds: &Aabb| Stale::under(bounds, &view, 64);
        let Stale::Within(area) = under(&cube([4.0, 0.0, -2.0], 1.0)) else {
            panic!("a rectangle");
        };
        assert_eq!((area.min, area.max), ([43, 19], [53, 29]));
        assert_eq!(under(&cube([20.0, 0.0, 0.0], 1.0)), Stale::No);
        assert_eq!(under(&cube([0.0; 3], 40.0)), Stale::Whole);
        let frustum = area.frustum(&view, 64);
        assert!(frustum.intersects(&cube([4.0, 0.0, -2.0], 0.1)));
        assert!(frustum.intersects(&cube([5.1, 0.0, -2.0], 0.1)));
        assert!(!frustum.intersects(&cube([5.7, 0.0, -2.0], 0.1)));
        assert!(!frustum.intersects(&cube([4.0, 0.0, 2.0], 0.5)));
    }

    #[test]
    fn a_box_beside_a_lamp_shades_only_the_faces_it_is_before() {
        let face = glam::camera::rh::proj::directx::perspective(90f32.to_radians(), 1.0, 0.5, 20.0);
        let under = |at| Stale::under(&cube(at, 0.5), &face, 512);
        assert!(matches!(under([0.0, 0.0, -5.0]), Stale::Within(_)));
        assert_eq!(under([0.0, 0.0, 5.0]), Stale::No);
        assert_eq!(under([4.0, 0.0, 0.0]), Stale::No);
        // Around the lamp itself.
        assert_eq!(under([0.0, 0.0, 0.0]), Stale::Whole);
    }

    #[test]
    fn what_is_stale_adds_up() {
        let area = |min, max| Stale::Within(Area { min, max });
        let mut stale = Stale::No;
        stale.add(area([2, 3], [4, 5]));
        stale.add(Stale::No);
        assert_eq!(stale, area([2, 3], [4, 5]));
        stale.add(area([1, 4], [3, 9]));
        assert_eq!(stale, area([1, 3], [4, 9]));
        stale.add(Stale::Whole);
        assert_eq!(stale, Stale::Whole);
    }
}
