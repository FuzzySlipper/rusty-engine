//! A part's texture-space origin kept small far from the world origin.
//!
//! A voxel chunk's or heightfield tile's texture space starts at its absolute
//! position in cells, and the shader builds `position * cells + origin` in f32
//! before each tile's `fract`. At 110 km an f32 steps 0.0078 cells, two
//! thirds of a texel on a 6-cell, 512-texel tile, and texture edges comb.
//! Every coordinate a triplanar material samples repeats exactly over some
//! period of texture space, so a part's origin moves back by whole periods to
//! below one: the pattern is the same and stays continuous across chunk
//! borders, since neighbours differ by whole periods of every tile they share.

use crate::apply::MaterialParams;
use crate::glb::UvTransform;

/// The largest period worth wrapping by, in texture-space units: past it f32
/// no longer holds whole cells, and wrapping gains nothing.
const LONGEST_PERIOD: f64 = 16_777_216.0;

/// The texture-space length every coordinate `params` samples from a part's
/// texture space repeats by exactly, or `None` when there is none to keep.
/// A voxel surface samples `fract((x - origin) / scale)` for its own and each
/// terrain layer's tile scales; a standard triplanar material samples each map
/// through its uv transform, repeating where the transform's linear terms
/// carry whole repeats and the texture's sampler repeats. Stochastic tiling
/// and water are not periodic. `repeats` says whether a retained texture's
/// sampler repeats, `None` for one that is not retained yet.
pub(crate) fn texture_period(
    base_texture: Option<&str>,
    params: &MaterialParams,
    repeats: impl Fn(&str) -> Option<bool>,
) -> Option<f64> {
    params.triplanar?;
    if params.stochastic_tiling.is_some() || params.water.is_some() {
        return None;
    }
    let mut period = Period::default();
    if let Some(surface) = &params.voxel_surface {
        let layers = params
            .terrain_layers
            .iter()
            .flat_map(|layers| &layers.layers);
        for scale in surface
            .tile_scale
            .iter()
            .chain(layers.flat_map(|layer| &layer.surface.tile_scale))
        {
            period.divided_by(*scale)?;
        }
    } else {
        let maps = &params.maps;
        let sampled = [
            (base_texture, maps.base),
            (
                maps.emissive.as_ref().map(|map| map.texture.as_str()),
                maps.emissive.as_ref().map(|map| map.transform),
            ),
            (
                maps.normal.as_ref().map(|(map, _)| map.texture.as_str()),
                maps.normal.as_ref().map(|(map, _)| map.transform),
            ),
            (
                maps.occlusion.as_ref().map(|(map, _)| map.texture.as_str()),
                maps.occlusion.as_ref().map(|(map, _)| map.transform),
            ),
        ];
        for (texture, transform) in sampled {
            let Some(texture) = texture else {
                continue;
            };
            if !repeats(texture)? {
                return None;
            }
            let [a, b, _, d, e, _] = transform.unwrap_or(UvTransform::IDENTITY).0;
            for linear in [a, b, d, e] {
                period.times(linear)?;
            }
        }
    }
    period.length()
}

/// `origin` moved back by whole `period`s into `[0, period)`.
pub(crate) fn wrapped(origin: [f32; 3], period: f64) -> [f32; 3] {
    origin.map(|value| {
        let value = f64::from(value);
        (value - (value / period).floor() * period) as f32
    })
}

/// A period being found: `odd * 2^exponent`, the least such length that
/// every constraint so far divides into whole repeats. Every finite f32 is
/// `m * 2^e` with `m` odd, so the period is exact.
#[derive(Default)]
struct Period {
    odd: Option<u64>,
    exponent: Option<i32>,
}

impl Period {
    /// A coordinate `x / scale` repeats by whole units: the period is a
    /// multiple of `scale`.
    fn divided_by(&mut self, scale: f32) -> Option<()> {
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
    fn times(&mut self, linear: f32) -> Option<()> {
        if linear == 0.0 {
            return Some(());
        }
        let (_, exponent) = dyadic(linear)?;
        self.raise(-exponent);
        Some(())
    }

    fn raise(&mut self, exponent: i32) {
        self.exponent = Some(self.exponent.map_or(exponent, |held| held.max(exponent)));
    }

    fn length(&self) -> Option<f64> {
        let exponent = self.exponent?;
        let length = self.odd.unwrap_or(1) as f64 * 2f64.powi(exponent);
        (length <= LONGEST_PERIOD).then_some(length)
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
        let mut period = Period::default();
        for scale in scales {
            period.divided_by(*scale)?;
        }
        period.length()
    }

    #[test]
    fn voxel_tiles_repeat_by_their_least_common_multiple() {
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
        let mut period = Period::default();
        for linear in [1.0, 0.0, 0.25, -0.5] {
            period.times(linear).unwrap();
        }
        assert_eq!(period.length(), Some(4.0));
        let mut period = Period::default();
        period.times(2.0).unwrap();
        assert_eq!(period.length(), Some(0.5));
        // A third repeat per cell has no exact period below the limit.
        let mut period = Period::default();
        period.times(1.0 / 3.0).unwrap();
        assert_eq!(period.length(), None);
    }

    #[test]
    fn a_far_origin_wraps_by_whole_periods() {
        // The #11246 canyon benches: a chunk at (110250, 0, -36920) cells.
        let far = wrapped([110_250.0, 64.0, -36_920.0], 24.0);
        assert_eq!(far, [18.0, 16.0, 16.0]);
        for (wrapped, origin) in far.iter().zip([110_250.0_f64, 64.0, -36_920.0]) {
            let moved = (origin - f64::from(*wrapped)) / 24.0;
            assert_eq!(moved, moved.round(), "{origin} moved by whole periods");
        }
        assert_eq!(wrapped([12.0, 0.0, 23.5], 24.0), [12.0, 0.0, 23.5]);
    }

    #[test]
    fn every_tile_phase_survives_the_wrap() {
        // Each tile's repeat at a far point, in f64, is the same through the
        // wrapped origin as through the absolute one.
        let origin = [195_000.0_f32, -12.0, -180_017.0];
        let period = period_of(&[6.0, 8.0, 12.0]).unwrap();
        let near = wrapped(origin, period);
        for scale in [6.0_f64, 8.0, 12.0] {
            for axis in 0..3 {
                let local = 3.25;
                let far = ((f64::from(origin[axis]) + local) / scale).rem_euclid(1.0);
                let kept = ((f64::from(near[axis]) + local) / scale).rem_euclid(1.0);
                assert!((far - kept).abs() < 1e-9, "scale {scale} axis {axis}");
            }
        }
    }
}
