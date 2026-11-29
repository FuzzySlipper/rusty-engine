//! A part's texture-space origin kept small far from the world origin.
//!
//! A voxel chunk's or heightfield tile's texture space starts at its absolute
//! position in cells, and the shader builds `position * cells + origin` in f32
//! before each tile's `fract`: triplanar planes, and a heightfield's uvs
//! (`Features::PLANE_UVS`). At 110 km an f32 steps 0.0078 cells, two thirds
//! of a texel on a 6-cell, 512-texel tile, and texture edges comb. Every
//! coordinate a material samples repeats exactly over some period of texture
//! space (`render_model::TexturePeriod`), so a part's origin moves back by
//! whole periods to below one: the pattern is the same and stays continuous
//! across chunk borders, since neighbours differ by whole periods of every
//! tile they share.

use render_model::{wrap_by_period, TexturePeriod};

use crate::apply::MaterialParams;
use crate::glb::UvTransform;

/// The texture-space length every coordinate `params` samples from a part's
/// texture space repeats by exactly, or `None` when there is none to keep.
/// A voxel surface samples `fract((x - origin) / scale)` for its own and each
/// terrain layer's tile scales; a standard material samples each map through
/// its uv transform, repeating where the transform's linear terms carry whole
/// repeats and the texture's sampler repeats. Stochastic tiling and water are
/// not periodic. `repeats` says whether a retained texture's sampler repeats,
/// `None` for one that is not retained yet.
pub(crate) fn texture_period(
    base_texture: Option<&str>,
    params: &MaterialParams,
    repeats: impl Fn(&str) -> Option<bool>,
) -> Option<f64> {
    if params.stochastic_tiling.is_some() || params.water.is_some() {
        return None;
    }
    let mut period = TexturePeriod::default();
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
            period.repeat_every(*scale)?;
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
                period.repeat_times(linear)?;
            }
        }
    }
    period.length()
}

/// `origin` moved back by whole `period`s into `[0, period)`.
pub(crate) fn wrapped(origin: [f32; 3], period: f64) -> [f32; 3] {
    origin.map(|value| wrap_by_period(f64::from(value), period) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_far_origin_wraps_by_whole_periods() {
        // The #11246 canyon benches: a chunk at (110250, 0, -36920) cells.
        assert_eq!(
            wrapped([110_250.0, 64.0, -36_920.0], 24.0),
            [18.0, 16.0, 16.0]
        );
        assert_eq!(wrapped([12.0, 0.0, 23.5], 24.0), [12.0, 0.0, 23.5]);
    }
}
