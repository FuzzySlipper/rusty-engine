//! The texture-space length a material's sampled pattern repeats by exactly,
//! for keeping texture coordinates small far from the world origin.
//!
//! A voxel chunk's or heightfield tile's texture space is its absolute
//! position in cells, and f32 steps 0.0078 cells at 110 km: two thirds of a
//! texel on a 6-cell, 512-texel tile, so texture edges comb. Every
//! coordinate a material samples repeats over some period, so moving texture
//! coordinates back by whole periods leaves the pattern as it was, and
//! neighbouring chunks moved by different whole periods still meet.

use crate::{RenderMaterialDescriptor, VoxelSurfaceDescriptor, VoxelSurfaceMappingDescriptor};

/// The largest period worth wrapping by, in texture-space units: past it f32
/// no longer holds whole cells, and wrapping gains nothing.
const LONGEST_PERIOD: f64 = 16_777_216.0;

/// A period being found: `odd * 2^exponent`, the least such length that
/// every repeat so far divides into whole repeats. Every finite f32 is
/// `m * 2^e` with `m` odd, so the period is exact.
#[derive(Debug, Clone, Copy, Default)]
pub struct TexturePeriod {
    odd: Option<u64>,
    exponent: Option<i32>,
}

impl TexturePeriod {
    /// A coordinate `x / scale` repeats by whole units: the period is a
    /// multiple of `scale`. `None` when no period below the limit is.
    pub fn repeat_every(&mut self, scale: f32) -> Option<()> {
        let (odd, exponent) = dyadic(scale)?;
        let held = self.odd.unwrap_or(1);
        let lcm = held / gcd(held, odd) * odd;
        if lcm as f64 > LONGEST_PERIOD {
            return None;
        }
        self.odd = Some(lcm);
        self.raise(exponent);
        Some(())
    }

    /// A coordinate `x * linear` repeats by whole units: `linear` times the
    /// period is whole. A zero term repeats by anything.
    pub fn repeat_times(&mut self, linear: f32) -> Option<()> {
        if linear == 0.0 {
            return Some(());
        }
        let (_, exponent) = dyadic(linear)?;
        self.raise(-exponent);
        Some(())
    }

    /// The repeats of a voxel surface's tiles, `fract((x - origin) /
    /// scale)` on each axis whatever its texture's sampler.
    pub fn repeat_voxel_surface(&mut self, surface: &VoxelSurfaceDescriptor) -> Option<()> {
        let (VoxelSurfaceMappingDescriptor::Repeat {
            tile_scale_cells, ..
        }
        | VoxelSurfaceMappingDescriptor::Atlas {
            tile_scale_cells, ..
        }) = &surface.mapping;
        for scale in tile_scale_cells {
            self.repeat_every(*scale)?;
        }
        Some(())
    }

    fn raise(&mut self, exponent: i32) {
        self.exponent = Some(self.exponent.map_or(exponent, |held| held.max(exponent)));
    }

    /// The period, once a repeat is known and while it is below the limit.
    pub fn length(&self) -> Option<f64> {
        let exponent = self.exponent?;
        let length = self.odd.unwrap_or(1) as f64 * 2f64.powi(exponent);
        (length <= LONGEST_PERIOD).then_some(length)
    }
}

/// `value` moved back by whole `period`s into `[0, period)`.
pub fn wrap_by_period(value: f64, period: f64) -> f64 {
    value - (value / period).floor() * period
}

impl RenderMaterialDescriptor {
    /// The period a voxel surface material's tiles repeat by over a mesh's
    /// uvs: the least common multiple of its own and its terrain layers'
    /// tile scales. `None` for a material without a voxel surface (its maps'
    /// samplers decide whether it repeats), for stochastic tiling and water,
    /// which do not repeat, and past the limit.
    pub fn voxel_tile_period(&self) -> Option<f64> {
        if self.stochastic_tiling.is_some() || self.water.is_some() {
            return None;
        }
        let mut period = TexturePeriod::default();
        period.repeat_voxel_surface(self.voxel_surface.as_ref()?)?;
        for layer in self.terrain_layers.iter().flat_map(|layers| &layers.layers) {
            period.repeat_voxel_surface(&layer.voxel_surface)?;
        }
        period.length()
    }
}

/// A finite non-zero `value`'s magnitude as `odd * 2^exponent`.
fn dyadic(value: f32) -> Option<(u64, i32)> {
    if !value.is_finite() || value == 0.0 {
        return None;
    }
    let bits = value.abs().to_bits();
    let biased = (bits >> 23) as i32;
    let fraction = u64::from(bits & 0x007f_ffff);
    let (mantissa, exponent) = if biased == 0 {
        (fraction, -149)
    } else {
        (fraction | 0x0080_0000, biased - 150)
    };
    let zeros = mantissa.trailing_zeros();
    Some((mantissa >> zeros, exponent + zeros as i32))
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn period_of(scales: &[f32]) -> Option<f64> {
        let mut period = TexturePeriod::default();
        for scale in scales {
            period.repeat_every(*scale)?;
        }
        period.length()
    }

    #[test]
    fn tiles_repeat_by_their_least_common_multiple() {
        assert_eq!(period_of(&[6.0, 8.0, 12.0]), Some(24.0));
        assert_eq!(period_of(&[6.0]), Some(6.0));
        assert_eq!(period_of(&[0.5, 0.75]), Some(1.5));
        assert_eq!(period_of(&[7.0, 11.0, 13.0]), Some(1001.0));
        // 0.1 as an f32 is 13421773 * 2^-27: a whole multiple of it in cells
        // is far past what wrapping can use.
        assert_eq!(period_of(&[0.1, 3.0]), None);
    }

    #[test]
    fn uv_transforms_repeat_where_their_terms_carry_whole_repeats() {
        let mut period = TexturePeriod::default();
        for linear in [1.0, 0.0, 0.25, -0.5] {
            period.repeat_times(linear).unwrap();
        }
        assert_eq!(period.length(), Some(4.0));
        let mut period = TexturePeriod::default();
        period.repeat_times(2.0).unwrap();
        assert_eq!(period.length(), Some(0.5));
        // A third repeat per cell has no exact period below the limit.
        let mut period = TexturePeriod::default();
        period.repeat_times(1.0 / 3.0).unwrap();
        assert_eq!(period.length(), None);
    }

    #[test]
    fn a_far_value_wraps_by_whole_periods() {
        // The #11246 canyon benches: a chunk at (110250, 0, -36920) cells.
        for (value, kept) in [
            (110_250.0, 18.0),
            (64.0, 16.0),
            (-36_920.0, 16.0),
            (23.5, 23.5),
        ] {
            assert_eq!(wrap_by_period(value, 24.0), kept);
            let moved = (value - kept) / 24.0;
            assert_eq!(moved, moved.round(), "{value} moved by whole periods");
        }
    }

    #[test]
    fn every_tile_phase_survives_the_wrap() {
        // Each tile's repeat at a far point, in f64, is the same through the
        // wrapped value as through the absolute one.
        let period = period_of(&[6.0, 8.0, 12.0]).unwrap();
        for value in [195_000.0_f64, -12.0, -180_017.0] {
            let near = wrap_by_period(value, period);
            for scale in [6.0_f64, 8.0, 12.0] {
                let local = 3.25;
                let far = ((value + local) / scale).rem_euclid(1.0);
                let kept = ((near + local) / scale).rem_euclid(1.0);
                assert!((far - kept).abs() < 1e-9, "scale {scale} at {value}");
            }
        }
    }
}
