//! The sea's mesh: square patches of a grid that stands still in the sea,
//! finer near the eye and twice as coarse at each level out, chosen anew for
//! every view. A vertex stands on lines whose spacing goes with its distance,
//! and slides onto the next level's lines before its own level ends
//! (`ocean_surface.wgsl` `vs_ocean`), so patches meet without cracks and
//! nothing jumps as the eye moves: the lines a vertex stands on are the
//! sea's, not the camera's.

use glam::{Mat4, Vec4};

/// Cells along a patch's side.
pub(crate) const CELLS: u32 = 16;
/// The finest level's spacing, metres.
pub(crate) const FINEST: f64 = 0.125;
/// Levels: the coarsest reaches past any horizon a ship sees.
const LEVELS: u32 = 14;
/// How far a level reaches, in its own spacings (`LEVEL_REACH` in
/// `ocean_surface.wgsl`).
const REACH: f64 = 160.0;
/// Past this the vertex stage stretches the grid outward
/// (`STRETCH_FROM`, `ocean_surface.wgsl`).
const STRETCH_FROM: f64 = 60_000.0;
/// The grid's own origin moves in steps of this: whole patches of every
/// level, so corners are exact in f32 whole numbers of their spacing.
const ORIGIN_STEP: f64 = FINEST * (CELLS as f64) * (1 << (LEVELS - 1)) as f64;

/// A patch: its corner from the grid's origin in spacings along x and z, and
/// its spacing.
pub(crate) type Patch = [f32; 4];

/// Every patch's vertices as triangles, facing up.
pub(crate) fn indices() -> Vec<u16> {
    let row = CELLS as u16 + 1;
    (0..CELLS as u16)
        .flat_map(|z| (0..CELLS as u16).map(move |x| z * row + x))
        .flat_map(|corner| {
            [
                corner,
                corner + row,
                corner + 1,
                corner + 1,
                corner + row,
                corner + row + 1,
            ]
        })
        .collect()
}

/// The grid's origin for an eye over `eye` (sea coordinates), and the eye
/// from it.
pub(crate) fn origin(eye: [f64; 2]) -> ([f64; 2], [f64; 2]) {
    let origin = eye.map(|v| (v / ORIGIN_STEP).floor() * ORIGIN_STEP);
    (origin, [eye[0] - origin[0], eye[1] - origin[1]])
}

struct Selection<'a> {
    /// The eye from the grid's origin, and how high it is over the surface.
    eye: [f64; 2],
    height: f64,
    /// Clip-space planes a visible patch crosses, for offsets from the eye.
    planes: [Vec4; 5],
    /// How far the waves take the surface sideways and up.
    margin: [f64; 2],
    patches: &'a mut Vec<Patch>,
}

/// The patches a view from `eye` (from the grid's origin), `height` metres
/// over the mean surface, draws under `clip`, which takes offsets from the
/// eye to clip space.
pub(crate) fn select(
    eye: [f64; 2],
    height: f64,
    clip: &Mat4,
    margin: [f64; 2],
    patches: &mut Vec<Patch>,
) {
    patches.clear();
    let [x, y, w] = [clip.row(0), clip.row(1), clip.row(3)];
    let mut selection = Selection {
        eye,
        height,
        planes: [w + x, w - x, w + y, w - y, w],
        margin,
        patches,
    };
    let top = LEVELS - 1;
    let tile = 2 * i64::from(CELLS);
    let size = spacing(top) * tile as f64;
    let reach = spacing(top) * REACH;
    let around = |axis: usize| {
        let from = ((eye[axis] - reach) / size).floor() as i64;
        let to = ((eye[axis] + reach) / size).floor() as i64;
        from..=to
    };
    for z in around(1) {
        for x in around(0) {
            selection.tile([x * tile, z * tile], top);
        }
    }
}

fn spacing(level: u32) -> f64 {
    FINEST * f64::from(1u32 << level)
}

impl Selection<'_> {
    /// The square from `corner` (in `spacing`s), `cells` to a side.
    fn nearest(&self, corner: [i64; 2], cells: i64, spacing: f64) -> f64 {
        let off = |axis: usize| {
            let low = corner[axis] as f64 * spacing - self.eye[axis];
            let high = low + cells as f64 * spacing;
            low.max(-high).max(0.0)
        };
        (off(0).powi(2) + off(1).powi(2) + self.height.powi(2)).sqrt()
    }

    /// Draw the tile from `corner` at `level`, or finer where the finer
    /// levels reach; whether this level reaches it at all.
    fn tile(&mut self, corner: [i64; 2], level: u32) -> bool {
        let half = i64::from(CELLS);
        let step = spacing(level);
        let near = self.nearest(corner, 2 * half, step);
        if near > step * REACH {
            return false;
        }
        let splits = level > 0 && near <= spacing(level - 1) * REACH;
        for quarter in 0..4 {
            let at = [
                corner[0] + (quarter & 1) * half,
                corner[1] + (quarter >> 1) * half,
            ];
            // In the finer level's spacings the quarter is a whole tile.
            if !splits || !self.tile(at.map(|v| 2 * v), level - 1) {
                self.patch(at, step);
            }
        }
        true
    }

    fn patch(&mut self, corner: [i64; 2], spacing: f64) {
        let low = [0, 1].map(|axis| corner[axis] as f64 * spacing - self.eye[axis]);
        let side = f64::from(CELLS) * spacing;
        let [sideways, up] = self.margin;
        let outside = self.planes.iter().any(|plane| {
            (0..8).all(|index| {
                let pick = |bit: u32, low: f64, high: f64| {
                    if index & bit == 0 {
                        low
                    } else {
                        high
                    }
                };
                let x = low[0] + pick(1, -sideways, side + sideways);
                let z = low[1] + pick(2, -sideways, side + sideways);
                let y = -self.height + pick(4, -up, up);
                let far = |stretch: f64| {
                    plane.dot(Vec4::new(
                        (x * stretch) as f32,
                        y as f32,
                        (z * stretch) as f32,
                        1.0,
                    )) < 0.0
                };
                far(1.0) && (x.hypot(z) < STRETCH_FROM || far(100.0))
            })
        });
        if !outside {
            self.patches
                .push([corner[0] as f32, corner[1] as f32, spacing as f32, 0.0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Sees everything: no plane cuts.
    fn everything() -> Mat4 {
        Mat4::from_cols(Vec4::ZERO, Vec4::ZERO, Vec4::ZERO, Vec4::W)
    }

    fn selected(eye: [f64; 2], height: f64) -> Vec<Patch> {
        let mut patches = Vec::new();
        select(eye, height, &everything(), [0.0; 2], &mut patches);
        patches
    }

    /// Where the vertex stage puts node (`x`, `z`) of `patch`, from the
    /// grid's origin (`vs_ocean`).
    fn vertex(patch: &Patch, node: [u32; 2], eye: [f64; 2], height: f64) -> [f64; 2] {
        let spacing = f64::from(patch[2]);
        let at = [0, 1].map(|a| (f64::from(patch[a]) + f64::from(node[a])) * spacing);
        let far = ((at[0] - eye[0]).powi(2) + (at[1] - eye[1]).powi(2) + height.powi(2)).sqrt();
        let reach = REACH * spacing;
        let morph = ((far - 0.7 * reach) / (0.28 * reach)).clamp(0.0, 1.0);
        [0, 1].map(|a| at[a] - f64::from(node[a] % 2) * spacing * morph)
    }

    /// The patches cover the sea once: each patch's area adds to the whole
    /// reach's, and no place near the eye is covered twice or missed.
    #[test]
    fn the_patches_cover_the_sea_once() {
        for (eye, height) in [
            ([0.0, 0.0], 2.0),
            ([1234.5, 20_000.25], 18.0),
            ([77.7, 3.0], 900.0),
        ] {
            let patches = selected(eye, height);
            assert!(patches.len() < 6000, "{}", patches.len());
            for step in 0..4000 {
                // Places spread over directions and distances out to 100 km.
                let turn = f64::from(step) * 2.399_963;
                let far = 0.3 * 1.0032f64.powi(step);
                let at = [eye[0] + far * turn.cos(), eye[1] + far * turn.sin()];
                let covering = patches
                    .iter()
                    .filter(|patch| {
                        let [x, z, spacing] = [patch[0], patch[1], patch[2]].map(f64::from);
                        let side = f64::from(CELLS) * spacing;
                        (0.0..side).contains(&(at[0] - x * spacing))
                            && (0.0..side).contains(&(at[1] - z * spacing))
                    })
                    .count();
                assert_eq!(covering, 1, "at {far} m from {eye:?}, {height} m up");
            }
        }
    }

    /// Where patches of two levels meet, every vertex of the finer one's
    /// edge stands on one of the coarser's or is drawn onto it.
    #[test]
    fn patches_meet_without_cracks() {
        for (eye, height) in [
            ([0.0, 0.0], 2.0),
            ([1234.5, 20_000.25], 18.0),
            ([77.7, 3.0], 60.0),
        ] {
            let patches = selected(eye, height);
            let mut corners: HashMap<[i64; 2], ()> = HashMap::new();
            let key = |at: [f64; 2]| at.map(|v| (v * 1024.0).round() as i64);
            for patch in &patches {
                for z in 0..=CELLS {
                    for x in 0..=CELLS {
                        corners.insert(key(vertex(patch, [x, z], eye, height)), ());
                    }
                }
            }
            // Every patch's edge, walked at its neighbour's spacing: each
            // neighbour's vertices on the shared line are its own too.
            for patch in &patches {
                let spacing = f64::from(patch[2]);
                let side = f64::from(CELLS) * spacing;
                let low = [f64::from(patch[0]) * spacing, f64::from(patch[1]) * spacing];
                for other in &patches {
                    let step = f64::from(other[2]);
                    if step >= spacing {
                        continue;
                    }
                    assert!(
                        step * 2.0 >= spacing || {
                            // Two levels apart they never touch.
                            let other_low =
                                [f64::from(other[0]) * step, f64::from(other[1]) * step];
                            let other_side = f64::from(CELLS) * step;
                            (0..2).any(|a| {
                                other_low[a] > low[a] + side || other_low[a] + other_side < low[a]
                            })
                        }
                    );
                    let x = f64::from(other[0]) * step;
                    let z0 = f64::from(other[1]) * step;
                    let touches = |edge: f64| edge == x && z0 >= low[1] && z0 < low[1] + side;
                    if !touches(low[0] + side) {
                        continue;
                    }
                    for z in 0..=CELLS {
                        let at = vertex(other, [0, z], eye, height);
                        let along = (at[1] - low[1]) / spacing;
                        assert!(
                            (along - along.round()).abs() < 1e-6,
                            "a finer vertex stands off the coarser edge: {at:?}"
                        );
                        // And the coarser patch has not begun to slide there.
                        let node = along.round() as u32;
                        let own = vertex(patch, [CELLS, node], eye, height);
                        assert_eq!(key(own), key(at));
                    }
                }
            }
        }
    }

    /// A view draws a part of the sea; the horizon stays in it.
    #[test]
    fn a_view_draws_what_it_sees() {
        let view = glam::camera::rh::view::look_to_mat4(
            glam::Vec3::ZERO,
            glam::Vec3::NEG_Z,
            glam::Vec3::Y,
        );
        let clip =
            glam::camera::rh::proj::directx::perspective(1.0, 16.0 / 9.0, 0.1, 5_000.0) * view;
        let mut patches = Vec::new();
        select([10.0, 20.0], 3.0, &clip, [2.0, 2.0], &mut patches);
        let all = selected([10.0, 20.0], 3.0).len();
        assert!(patches.len() * 2 < all, "{} of {all}", patches.len());
        assert!(patches
            .iter()
            .any(|patch| f64::from(patch[1]) * f64::from(patch[2]) < -90_000.0));
    }
}
