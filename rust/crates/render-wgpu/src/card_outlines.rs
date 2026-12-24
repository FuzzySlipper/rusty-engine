//! The outlines a mesh's cards are drawn as (`rusty::card` `card_corner`): for
//! each side and height an eye looks from, corners that hold all of the mesh
//! seen from there and little else.

use std::f32::consts::{PI, TAU};

use glam::Vec3;

/// The sides of a mesh, and the bands of heights, that have an outline each
/// (`CARD_SIDES`, `CARD_BANDS`). Seen from below, a mesh shows the mirror of
/// what it does from the opposite direction above.
const SIDES: usize = 24;
const BANDS: usize = 8;
/// A side of an outline has four corners, bottom to top.
const CORNERS: usize = 4;
/// The widest a corner stands, in radii of its mesh (`CARD_WIDEST`).
const WIDEST: f32 = 2.0;
/// Heights and turns a mesh's points are gathered by.
const RINGS: usize = 64;
const TURNS: usize = 48;
/// The slopes a line of an outline may have.
const LINES: usize = 31;
/// The heights and turns tried in a band and a side.
const TRIED: usize = 5;
/// The table's size (`table`).
pub(crate) const SIZE: (u32, u32) = ((SIDES * CORNERS) as u32, (BANDS * 2) as u32);

/// What a mesh is measured by: the middle of its bounds, half their height,
/// and its radius about the middle's vertical.
#[derive(Clone, Copy)]
pub(crate) struct Measure {
    pub middle: Vec3,
    pub half_height: f32,
    pub radius: f32,
    /// How much wider than itself a mesh is held.
    pub margin: f32,
}

/// One side of an outline: how far out, in radii, and how far up, of what the
/// cylinder around the mesh reaches.
type Edge = [[f32; 2]; CORNERS];

/// The outlines of `points` as `SIZE` texels of `card_corner`'s table: a row a
/// band, for a card of eight corners and then for one of four, a side's four
/// levels after another's; in a texel the right corner's two bytes and the
/// left's, rounded outward.
pub(crate) fn table(points: &[Vec3], measure: Measure) -> Vec<u8> {
    let points = extremes(points, measure);
    let mut texels = vec![0u8; (SIZE.0 * SIZE.1) as usize * 4];
    for band in 0..BANDS {
        for side in 0..SIDES {
            let kinds = outline(&points, measure, band, side);
            for (kind, edges) in kinds.iter().enumerate() {
                let row = (kind * BANDS + band) * SIZE.0 as usize;
                for level in 0..CORNERS {
                    let texel = (row + side * CORNERS + level) * 4;
                    for (edge, corners) in edges.iter().enumerate() {
                        let [out, up] = corners[level];
                        let up = (up * 0.5 + 0.5) * 255.0;
                        let up = if level < CORNERS / 2 {
                            up.floor()
                        } else {
                            up.ceil()
                        };
                        let out = (out / WIDEST * 255.0).ceil();
                        texels[texel + edge * 2] = out.clamp(0.0, 255.0) as u8;
                        texels[texel + edge * 2 + 1] = up.clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    texels
}

/// Few points that reach as far as `points` in every direction, from the
/// middle: the nearest and farthest of each ring and turn, taken over all of
/// it, and of those the ones that some direction meets first.
fn extremes(points: &[Vec3], measure: Measure) -> Vec<Vec3> {
    let tall = measure.half_height * 2.0 / RINGS as f32;
    // How near and far there; nothing where the far is below 0.
    let mut held = vec![[f32::MAX, -1.0]; RINGS * TURNS];
    for point in points {
        let from = *point - measure.middle;
        let ring = ((from.y + measure.half_height) / tall) as usize;
        let turn = (from.x.atan2(from.z) / TAU).rem_euclid(1.0) * TURNS as f32;
        let at = ring.min(RINGS - 1) * TURNS + (turn as usize).min(TURNS - 1);
        let out = from.x.hypot(from.z);
        held[at] = [held[at][0].min(out), held[at][1].max(out)];
    }
    // The middle is always held, so an outline goes around it.
    let mut corners = vec![Vec3::ZERO];
    let round = (PI / TURNS as f32).cos();
    for (at, [near, far]) in held.into_iter().enumerate() {
        if far < 0.0 {
            continue;
        }
        for (up, turn) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let up = (at / TURNS + up) as f32 * tall - measure.half_height;
            let (x, z) = ((at % TURNS + turn) as f32 / TURNS as f32 * TAU).sin_cos();
            for out in [near, far / round] {
                let out = out * measure.margin;
                corners.push(Vec3::new(x * out, up, z * out));
            }
        }
    }
    const ASKED: usize = 2048;
    let mut met: Vec<usize> = (0..ASKED)
        .map(|at| {
            let up = 1.0 - (at as f32 + 0.5) * 2.0 / ASKED as f32;
            let (x, z) = (at as f32 * 2.399_963).sin_cos();
            let level = (1.0 - up * up).sqrt();
            let along = Vec3::new(x * level, up, z * level);
            let first = |most: (f32, usize), (at, corner): (usize, &Vec3)| {
                let reach = corner.dot(along);
                if reach > most.0 {
                    (reach, at)
                } else {
                    most
                }
            };
            corners.iter().enumerate().fold((f32::MIN, 0), first).1
        })
        .collect();
    met.push(0);
    met.sort_unstable();
    met.dedup();
    met.into_iter().map(|at| corners[at]).collect()
}

/// The right and the left edge of what `points` show from `band` and `side`:
/// with three lines each, and with one.
fn outline(points: &[Vec3], measure: Measure, band: usize, side: usize) -> [[Edge; 2]; 2] {
    // The slopes: how far out and up a line's normal points.
    let slopes: [[f32; 2]; LINES] = std::array::from_fn(|at| {
        let (up, out) = (((at + 1) as f32 / (LINES + 1) as f32 - 0.5) * PI).sin_cos();
        [out, up]
    });
    let mut reaches = [[0f32; LINES]; 2];
    let [mut low, mut high] = [0f32; 2];
    let share = |at: usize| at as f32 / (TRIED - 1) as f32;
    for height in 0..TRIED {
        let height = (band as f32 + share(height)) / BANDS as f32;
        let level = (1.0 - height * height).max(0.0).sqrt();
        let tall = measure.radius * height + measure.half_height * level;
        for turn in 0..TRIED {
            let (x, z) = ((side as f32 + share(turn)) / SIDES as f32 * TAU).sin_cos();
            let right = Vec3::new(z, 0.0, -x) / measure.radius;
            let up = Vec3::new(-x * height, level, -z * height) / tall;
            for point in points {
                let (across, along) = (point.dot(right), point.dot(up));
                low = low.min(along);
                high = high.max(along);
                for (edge, across) in reaches.iter_mut().zip([across, -across]) {
                    for (reach, slope) in edge.iter_mut().zip(&slopes) {
                        *reach = reach.max(across * slope[0] + along * slope[1]);
                    }
                }
            }
        }
    }
    let edges = reaches.map(|reaches| edges(&slopes, &reaches, low, high));
    [0, 1].map(|kind| edges.map(|edge| edge[kind]))
}

/// The three lines, and the one, that between the levels `low` and `high` hold
/// the least of those with `slopes` and as far out as `reaches`.
fn edges(slopes: &[[f32; 2]; LINES], reaches: &[f32; LINES], low: f32, high: f32) -> [Edge; 2] {
    let level =
        |line: usize, up: f32| [(reaches[line] - slopes[line][1] * up) / slopes[line][0], up];
    let meet = |a: usize, b: usize| {
        let ([out_a, up_a], [out_b, up_b]) = (slopes[a], slopes[b]);
        level(
            a,
            (reaches[a] * out_b - reaches[b] * out_a) / (up_a * out_b - up_b * out_a),
        )
    };
    let mut least = [(f32::MAX, [[0.0; 2]; CORNERS]); 2];
    let mut hold = |kind: usize, corners: Edge| {
        let area = (corners.windows(2))
            .map(|pair| (pair[1][1] - pair[0][1]) * (pair[0][0] + pair[1][0]))
            .sum::<f32>();
        let turns = corners.windows(2).all(|pair| pair[1][1] >= pair[0][1]);
        let fits = corners.iter().all(|at| (0.0..=WIDEST).contains(&at[0]));
        if turns && fits && area < least[kind].0 {
            least[kind] = (area, corners);
        }
    };
    for lower in 0..LINES {
        let ends = [level(lower, low), level(lower, high)];
        for kind in 0..2 {
            hold(kind, [ends[0], ends[0], ends[1], ends[1]]);
        }
        for middle in lower + 1..LINES {
            let turn = meet(lower, middle);
            for upper in middle + 1..LINES {
                hold(0, [ends[0], turn, meet(middle, upper), level(upper, high)]);
            }
        }
    }
    least.map(|(_, corners)| corners)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `card_corner` reads of the table: `kind` 0 for eight corners.
    fn edge(table: &[u8], kind: usize, toward: Vec3, right: bool) -> Edge {
        let below = toward.y < 0.0;
        let flat = if below { -toward } else { toward };
        let side = (flat.x.atan2(flat.z) / TAU).rem_euclid(1.0) * SIDES as f32;
        let side = (side as usize).min(SIDES - 1);
        let band = ((toward.y.abs() * BANDS as f32) as usize).min(BANDS - 1);
        std::array::from_fn(|level| {
            let row = (kind * BANDS + band) * SIZE.0 as usize;
            let texel = (row + side * CORNERS + level) * 4 + usize::from(right == below) * 2;
            let byte = |at: usize| f32::from(table[texel + at]) / 255.0;
            [byte(0) * WIDEST, byte(1) * 2.0 - 1.0]
        })
    }

    /// The shares of its rectangle a mesh's outlines take from level, of eight
    /// corners and of four; fails where one leaves out a point.
    fn held(points: &[Vec3], half: Vec3) -> [f32; 2] {
        let measure = Measure {
            middle: Vec3::new(0.0, half.y, 0.0),
            half_height: half.y * 1.01,
            radius: half.x.max(half.z) * 1.01,
            margin: 1.01,
        };
        let table = table(points, measure);
        let mut shares = [0.0; 2];
        for (height, turn) in (-9..=9).flat_map(|height| (0..72).map(move |turn| (height, turn))) {
            let (y, level) = (height as f32 * 9.9).to_radians().sin_cos();
            let (x, z) = (turn as f32 * 5.0 + 0.7).to_radians().sin_cos();
            let toward = Vec3::new(x * level, y, z * level);
            let right = Vec3::new(z, 0.0, -x);
            let up = toward.cross(right);
            let tall = measure.radius * y.abs() + measure.half_height * level;
            for (kind, on_right) in [(0, true), (0, false), (1, true), (1, false)] {
                let corners = edge(&table, kind, toward, on_right);
                for point in points {
                    let from = *point - measure.middle;
                    let across = from.dot(right) / measure.radius;
                    let [out, at] = [if on_right { across } else { -across }, from.dot(up) / tall];
                    assert!(
                        at >= corners[0][1] && at <= corners[3][1],
                        "{height} {turn} {point} {corners:?}"
                    );
                    let pair = corners.windows(2).find(|pair| at <= pair[1][1]).unwrap();
                    let share = (at - pair[0][1]) / (pair[1][1] - pair[0][1]).max(1e-6);
                    let wide = pair[0][0] + (pair[1][0] - pair[0][0]) * share;
                    assert!(out <= wide + 1e-4, "{height} {turn} {point} {corners:?}");
                }
                if height == 0 {
                    shares[kind] += (corners.windows(2))
                        .map(|pair| (pair[1][1] - pair[0][1]) * (pair[0][0] + pair[1][0]) / 4.0)
                        .sum::<f32>()
                        / 144.0;
                }
            }
        }
        shares
    }

    #[test]
    fn an_outline_holds_all_of_a_mesh_from_every_side_and_little_else() {
        // A fir: a cone of a crown on a bare trunk.
        let fir: Vec<Vec3> = (0..4000)
            .map(|at| {
                let height = at as f32 / 200.0;
                let radius = if height < 3.0 {
                    0.2
                } else {
                    (20.0 - height) * 0.25
                };
                let (z, x) = (at as f32 * 2.4).sin_cos();
                Vec3::new(x * radius, height, z * radius)
            })
            .collect();
        let [eight, four] = held(&fir, Vec3::new(4.25, 10.0, 4.25));
        assert!(eight < 0.6 && four < 0.7, "{eight} {four}");
        // With one branch far out, it is wide on that side alone.
        let mut lopsided = fir.clone();
        lopsided.push(Vec3::new(12.0, 8.0, 0.0));
        let [eight, _] = held(&lopsided, Vec3::new(12.0, 10.0, 4.25));
        assert!(eight < 0.4, "{eight}");
    }

    #[test]
    fn an_outline_holds_a_tip_in_the_middle() {
        // A cone of five points, and a pole with no width at all.
        let tip = Vec3::new(0.0, 10.0, 0.0);
        let foot = [(2.0, 0.0), (0.0, 2.0), (-2.0, 0.0), (0.0, -2.0)];
        let mut cone = foot.map(|(x, z)| Vec3::new(x, 0.0, z)).to_vec();
        cone.push(tip);
        held(&cone, Vec3::new(2.0, 5.0, 2.0));
        held(&[Vec3::ZERO, tip], Vec3::new(1e-3, 5.0, 1e-3));
    }
}
