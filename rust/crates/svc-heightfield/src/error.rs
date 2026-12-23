//! How far a tile's surface parts from its coarser ring's, for choosing which
//! ring draws a place.

use crate::{corner_weights, is_hole, Heights, Page, Place};

/// Past these a coarser surface is not worth drawing in the tile's place, and
/// the search for its error stops.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoarseLimits {
    /// The most the heights may part by, in the heightfield's units.
    pub height: f32,
    /// The most the normals may part by, as the length of their difference.
    pub normal: f32,
    /// The most a linear colour channel, or a layer's weight, may part by.
    pub look: f32,
}

/// What a tile's surface looks like beside its shape, for comparing it with
/// its coarser tile's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Look<'a> {
    pub cells: usize,
    /// Linear RGBA per vertex.
    pub colors: Option<&'a [f32]>,
    /// Unorm8 weights per vertex, one for each layer of the palette and then
    /// zeros to `width`.
    pub layer_weights: Option<(&'a [u8], usize)>,
    pub palette: &'a [u8],
    /// The one material the whole tile draws with, or none if it has several.
    pub material: Option<u32>,
}

/// The most the coarser surface parts in height from `page`'s anywhere on it,
/// or infinity past the limits: where it would look different, where either
/// has a hole, or where the tile has water, whose edge a small change of
/// height moves far. 0 where the two are the same surface.
///
/// `at` is where the tile's first vertex stands in its coarser tile, in the
/// tile's own cells.
pub fn coarse_error(
    page: &Page,
    look: Look,
    coarser_look: Look,
    at: [u32; 2],
    limits: CoarseLimits,
) -> f32 {
    let Some(coarser) = page.coarser else {
        return f32::INFINITY;
    };
    if page.water.is_some()
        || coarser.water.is_some()
        || look.material.is_none()
        || look.material != coarser_look.material
    {
        return f32::INFINITY;
    }
    // Both surfaces are flat over each half of a tile's cell, split at the
    // corners and, where their diagonals cross, at its middle: nowhere else
    // can they part by more.
    let cells = page.cells();
    let mut error = 0.0_f32;
    for j in 0..page.side() {
        for i in 0..page.side() {
            let here = page.ground.height(i, j);
            let Some((target, normal)) = coarser.ground(i, j) else {
                return f32::INFINITY;
            };
            if is_hole(here) {
                return f32::INFINITY;
            }
            error = error.max((target - here).abs());
            let length = (normal.iter().map(|n| n * n).sum::<f32>()).sqrt();
            let own = page.ground.normal(i, j);
            let turned: f32 = (0..3)
                .map(|axis| (normal[axis] / length - own[axis]).powi(2))
                .sum();
            if error > limits.height || turned > limits.normal * limits.normal {
                return f32::INFINITY;
            }
            if i < cells && j < cells {
                let [a, b, c, d] = page.ground.corners(i, j);
                let middle = if page.ground.falling(i, j) {
                    (a + d) / 2.0
                } else {
                    (b + c) / 2.0
                };
                let units = [i, j].map(|v| 2 * v as u32 + 1);
                let units = [0, 1].map(|axis| 2 * coarser.offset[axis] + units[axis]);
                let Some(target) = coarser
                    .heights
                    .place(units, 2 * coarser.ratio)
                    .and_then(|place| height_at(&coarser.heights, place))
                else {
                    return f32::INFINITY;
                };
                error = error.max((target - middle).abs());
            }
        }
    }
    if error > limits.height || !alike(page, look, coarser_look, at, limits.look) {
        return f32::INFINITY;
    }
    error
}

/// The surface's height alone at a place, or none in a hole.
fn height_at(heights: &Heights, place: Place) -> Option<f32> {
    let [i, j] = place.cell;
    let corners = heights.corners(i, j);
    if corners.into_iter().any(is_hole) {
        return None;
    }
    let weights = corner_weights(heights.falling(i, j), place.across[0], place.across[1]);
    Some(
        corners
            .into_iter()
            .zip(weights)
            .map(|(height, weight)| height * weight)
            .sum(),
    )
}

/// Whether the coarser tile's colours and layers, spread over its cells as it
/// draws them, are the tile's own within `limit` at each of its vertices.
fn alike(page: &Page, look: Look, coarser_look: Look, at: [u32; 2], limit: f32) -> bool {
    let Some(coarser) = page.coarser else {
        return false;
    };
    if look.colors.is_some() != coarser_look.colors.is_some()
        || look.layer_weights.is_some() != coarser_look.layer_weights.is_some()
    {
        return false;
    }
    if look.colors.is_none() && look.layer_weights.is_none() {
        return true;
    }
    let side = page.side();
    let across = coarser_look.cells + 1;
    // Where each of the tile's layers stands among the coarser tile's.
    let layers: Vec<Option<usize>> = look
        .palette
        .iter()
        .map(|layer| coarser_look.palette.iter().position(|other| other == layer))
        .collect();
    for j in 0..side {
        for i in 0..side {
            let spot = [at[0] + i as u32, at[1] + j as u32];
            let place = spot.map(|units| {
                let cell = (units / coarser.ratio).min(coarser_look.cells as u32 - 1);
                let part = (units - cell * coarser.ratio) as f32 / coarser.ratio as f32;
                (cell as usize, part)
            });
            let [(ci, u), (cj, v)] = place;
            // The window's cell under this vertex holds the diagonal.
            let Some(window) = coarser.place(i, j) else {
                return false;
            };
            let falling = coarser.heights.falling(window.cell[0], window.cell[1]);
            let weights = corner_weights(falling, u, v);
            let corners =
                [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(di, dj)| (cj + dj) * across + ci + di);
            let own = j * side + i;
            if let (Some(colors), Some(others)) = (look.colors, coarser_look.colors) {
                for channel in 0..4 {
                    let other: f32 = corners
                        .into_iter()
                        .zip(weights)
                        .map(|(corner, weight)| others[corner * 4 + channel] * weight)
                        .sum();
                    if (colors[own * 4 + channel] - other).abs() > limit {
                        return false;
                    }
                }
            }
            if let (Some((own_weights, width)), Some((others, other_width))) =
                (look.layer_weights, coarser_look.layer_weights)
            {
                let mut shared = 0.0;
                for (index, layer) in layers.iter().enumerate() {
                    let here = f32::from(own_weights[own * width + index]) / 255.0;
                    let other: f32 = layer.map_or(0.0, |layer| {
                        corners
                            .into_iter()
                            .zip(weights)
                            .map(|(corner, weight)| {
                                f32::from(others[corner * other_width + layer]) / 255.0 * weight
                            })
                            .sum()
                    });
                    shared += other;
                    if (here - other).abs() > limit {
                        return false;
                    }
                }
                // The rest of the coarser tile's weight is on layers the
                // tile has none of.
                if 1.0 - shared > limit {
                    return false;
                }
            }
        }
    }
    true
}
