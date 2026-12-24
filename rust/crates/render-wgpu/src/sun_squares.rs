//! A sun's shadows held to the world (`SunShadows::World`): up to five
//! square maps about the camera, each up to three times as wide as the one
//! before, the first 32 m across. A square looks along the sun and stands on
//! a grid fixed in the world, an eighth of half its side to a step, so it
//! keeps its map while the camera moves within a step and turning the camera
//! changes nothing. Receivers take the finest square that reaches them, by
//! their distance from the camera.
//!
//! A square whose step has come, or whose sun has turned, waits its turn: the
//! one that waited longest is drawn anew each frame. Until then its map still
//! holds, where and as it was drawn, and reaches a little less far. A square
//! that no longer reaches, or whose sun jumped, is drawn at once besides, and
//! every one for a still (`still.rs`).
//!
//! They wait for the frame's first world view. Another view has only those
//! drawn about itself that do not reach there, and the first takes them back
//! in the next frame: if each view waited for its own places, squares they
//! share would be drawn to and fro for ever.

use glam::{Mat4, Vec2, Vec3};

use crate::depth;
use crate::frame::casters::Changes;
use crate::shadow_area::Stale;
use crate::shadows::{self, Fit, LayerSource};
use crate::Renderer;

/// Half the first square's side, in metres.
const FIRST_HALF: f32 = 16.0;
/// At most how many times as wide as the last each next square is, while
/// there are squares left to add.
const RATIO: f32 = 3.0;
/// The squares a sun may have (`lighting.wgsl` `SQUARES`).
pub(crate) const SQUARES: usize = 5;
/// A step of the grid a square stands on, as a share of half its side.
const STEP: f32 = 0.125;
/// Texels at a square's edge its filter and normal offset may reach over.
const EDGE_TEXELS: f32 = 4.0;
/// A square reaching less than this share of what it does within its step is
/// drawn at once, however many wait.
const LEAST_REACH: f32 = 0.75;
/// So is one whose sun turned further than this since: the sun was set
/// elsewhere, not moved along. The cosine of five degrees.
const JUMP: f32 = 0.996_195;

/// How far about the camera a square `half` a side's half reaches while it is
/// within its step.
fn full_reach(half: f32, size: u32) -> f32 {
    half * (1.0 - 0.5 * STEP - 2.0 * EDGE_TEXELS / size as f32)
}

/// How many squares take a sun's shadows `distance` metres.
pub(crate) fn count(distance: f32, size: u32) -> u32 {
    let widest = distance / full_reach(1.0, size);
    let more = (widest / FIRST_HALF).log(RATIO).ceil().max(0.0);
    (1 + more as u32).min(SQUARES as u32)
}

/// Half the side of square `index` of `count`.
fn half(index: u32, count: u32, distance: f32, size: u32) -> f32 {
    let widest = distance / full_reach(1.0, size);
    if count < 2 {
        return widest;
    }
    FIRST_HALF * (widest / FIRST_HALF).powf(index as f32 / (count - 1) as f32)
}

/// A square's view-projection about `eye`: it looks along `direction`, its
/// centre on the grid and so on a whole texel, and takes casters from
/// `SHADOW_FAR` further toward the sun.
fn view(direction: Vec3, eye: Vec3, half: f32, size: u32) -> Mat4 {
    let light = shadows::look_at(Vec3::ZERO, direction);
    let texel = 2.0 * half / size as f32;
    let step = (half * STEP / texel).round().max(1.0) * texel;
    let [x, y, z] = light
        .transform_point3(eye)
        .to_array()
        .map(|along| (along / step).round() * step);
    depth::orthographic_around(
        Vec2::new(x, y),
        Vec2::splat(half),
        -(z + half + shadows::SHADOW_FAR),
        -(z - half),
    ) * light
}

/// How far about `eye` a square's map holds, as it was drawn; below 0 with
/// `eye` outside it.
fn reach(view_proj: &Mat4, eye: Vec3, size: u32) -> f32 {
    let at = view_proj.transform_point3(eye);
    let half = view_proj.row(0).truncate().length().recip();
    let depth = view_proj.row(2).truncate().length().recip();
    let aside = 1.0 - at.x.abs().max(at.y.abs()) - 2.0 * EDGE_TEXELS / size as f32;
    (half * aside).min(depth * at.z).min(depth * (1.0 - at.z))
}

/// What receivers read of a sun's squares, in its light row's
/// `position_range` and `extra.xyz` (`rusty::types::Light`): how far each of
/// `reaches` holds about the camera, and one more than how many there are,
/// which no view axis has.
fn row_parts(reaches: &[f32]) -> ([f32; 4], [f32; 3]) {
    let at = |index: usize| reaches.get(index).copied().unwrap_or(0.0);
    (
        std::array::from_fn(at),
        [1.0 + reaches.len() as f32, at(4), 0.0],
    )
}

impl Renderer {
    /// Bring the suns' squares toward a world view's camera, and tell the
    /// light rows how far each square reaches from it.
    pub(crate) fn fit_squares(&mut self, eye: Vec3) {
        let frame = self.shadow_frame;
        let first = self.squares_wait.is_none();
        let mut suns: Vec<(u32, Vec<f32>)> = Vec::new();
        let mut at_once = Vec::new();
        let mut longest: Option<(u64, usize)> = None;
        let wanted = |source: &LayerSource, size: u32| match *source {
            LayerSource::Cascade {
                direction,
                distance,
                index,
                fit: Fit::World { count },
                ..
            } => Some(view(
                direction,
                eye,
                half(index, count, distance, size),
                size,
            )),
            _ => None,
        };
        for (index, layer) in self.shadows.layers.iter_mut().enumerate() {
            let size = layer.tile.size;
            let Some(wanted) = wanted(&layer.source, size) else {
                continue;
            };
            if layer.view_proj == wanted {
                if first {
                    (layer.waits_since, layer.taken) = (None, false);
                }
                continue;
            }
            let half = wanted.row(0).truncate().length().recip();
            let toward = |view: &Mat4| view.row(2).truncate().normalize_or_zero();
            if self.still
                || !layer.has_view()
                || reach(&layer.view_proj, eye, size) < LEAST_REACH * full_reach(half, size)
                || toward(&layer.view_proj).dot(toward(&wanted)) < JUMP
                || (first && layer.taken)
            {
                at_once.push(index);
            } else if first {
                let since = *layer.waits_since.get_or_insert(frame);
                if longest.is_none_or(|(oldest, _)| since < oldest) {
                    longest = Some((since, index));
                }
            }
        }
        at_once.extend(longest.map(|(_, index)| index));
        for &index in &at_once {
            let layer = &mut self.shadows.layers[index];
            layer.view_proj = wanted(&layer.source, layer.tile.size).expect("a square");
            (layer.waits_since, layer.taken) = (None, !first);
            layer.stale = Stale::Whole;
            layer.refit = true;
            self.shadows.write_view(&self.gpu.queue, index);
        }
        let waits = (self.shadows.layers.iter()).any(|layer| layer.waits_since.is_some());
        self.squares_wait = Some(waits);
        for layer in &mut self.shadows.layers {
            let LayerSource::Cascade {
                distance,
                index,
                row,
                fit: Fit::World { count },
                ..
            } = layer.source
            else {
                continue;
            };
            let size = layer.tile.size;
            let half = half(index, count, distance, size);
            layer.end = reach(&layer.view_proj, eye, size)
                .min(full_reach(half, size))
                .min(distance);
            if index == 0 {
                suns.push((row, Vec::new()));
            }
            let (_, reaches) = suns.last_mut().expect("a sun's squares follow each other");
            reaches.push(layer.end);
        }
        for (row, reaches) in suns {
            let (ends, extra) = row_parts(&reaches);
            self.write_sun_row(row, ends, extra);
        }
        if !at_once.is_empty() {
            self.cull_casters(&Changes::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUN: Vec3 = Vec3::new(-0.45, -0.77, 0.45);

    #[test]
    fn squares_grow_from_the_first_to_the_suns_range() {
        for (distance, squares) in [(10.0, 1), (100.0, 3), (120.0, 3), (250.0, 4), (1000.0, 5)] {
            let size = 2048;
            assert_eq!(count(distance, size), squares, "{distance} m");
            let halves: Vec<f32> = (0..squares)
                .map(|index| half(index, squares, distance, size))
                .collect();
            let widest = *halves.last().unwrap();
            assert!((full_reach(widest, size) - distance).abs() < distance * 1e-3);
            for pair in halves.windows(2) {
                assert!(pair[1] > pair[0] && pair[1] <= pair[0] * RATIO * 1.001);
            }
        }
        // Past what five reach at that ratio, each is wider yet.
        assert_eq!(count(5000.0, 2048), 5);
    }

    #[test]
    fn a_square_holds_its_view_within_a_step_and_reaches_all_the_while() {
        let direction = SUN.normalize();
        let (half, size) = (45.0, 2048);
        let mut views = 0;
        let mut last = Mat4::ZERO;
        for centimetres in 0..5000 {
            let eye = Vec3::new(centimetres as f32 * 0.01, 1.7, -3.0);
            let now = view(direction, eye, half, size);
            assert!(reach(&now, eye, size) >= full_reach(half, size) - 1e-2);
            views += u32::from(now != last);
            last = now;
        }
        // 50 m across a grid of 5.6 m, on three axes.
        assert!((8..=30).contains(&views), "{views} views");
        // A texel holds its place in the world from step to step.
        let there = Vec3::new(12.3, 0.4, 5.6);
        let texel = |eye: Vec3| {
            let at = view(direction, eye, half, size).transform_point3(there);
            (at.truncate() * 0.5 * size as f32).fract_gl()
        };
        let (a, b) = (texel(Vec3::ZERO), texel(Vec3::new(20.0, 0.0, 7.0)));
        let apart = (a - b).abs();
        assert!(apart.min(1.0 - apart).max_element() < 0.02, "{a} and {b}");
    }

    #[test]
    fn a_square_left_behind_reaches_less_and_then_not_at_all() {
        let (half, size) = (16.0, 1024);
        let drawn = view(SUN.normalize(), Vec3::ZERO, half, size);
        let away = |metres: f32| reach(&drawn, Vec3::X * metres, size);
        assert!(away(0.0) > full_reach(half, size));
        assert!(away(4.0) < away(2.0) && away(4.0) > 0.0);
        assert!(away(100.0) < 0.0);
    }
}
