//! The light a fire sheds at a point. Games ask for it at every cell they walk
//! on, thousands in a call, while tens of thousands of cells burn: what burns
//! is in groups, and one that is far off for its size is one light.

use std::ops::Range;

use flow_fire::{chunk_of, Cell, SIDE};

/// The share of a fire's watts that leaves it as light.
const SHINES: f32 = 0.3;
/// Cells along a side of the blocks a chunk's fires are in.
const BLOCK: usize = 4;
/// What a group's glare is off by as one light, of all of it, along each of the
/// ways. Between two of them, and for what is not looked at, it can be twice
/// that and more, so this keeps it under a hundredth.
const OFF: f32 = 0.004;
/// Times as far as its furthest fire that a group is one light from, at least:
/// nearer, one small fire may outshine all the others.
const APART: f32 = 2.75;
/// Ways to look at a group from: along the axes, the diagonals of the faces
/// and those of the cube. x, y and z of them.
const WAYS: usize = 13;
const LOOKS: [[f32; WAYS]; 3] = {
    const A: f32 = std::f32::consts::FRAC_1_SQRT_2;
    const B: f32 = 0.577_350_26;
    [
        [1.0, 0.0, 0.0, A, A, A, A, 0.0, 0.0, B, B, B, B],
        [0.0, 1.0, 0.0, A, -A, 0.0, 0.0, A, A, B, B, -B, -B],
        [0.0, 0.0, 1.0, 0.0, 0.0, A, -A, A, -A, B, -B, B, -B],
    ]
};

/// Where it is, in cells, and its watts.
type Light = [f32; 4];

/// Lights as one, where most of theirs comes from.
#[derive(Debug, Clone, Copy, Default)]
struct Group {
    light: Light,
    /// How far they lie from there, in square cells: along x, y and z, and by
    /// two of these at once, xy, yz and zx.
    spread: [f32; 6],
    /// Square cells from there to where they are as good as one light.
    far: f32,
}

impl Group {
    fn new(lights: &[Light]) -> Self {
        let mut all = [0.0; 4];
        for [x, y, z, watts] in lights {
            for (sum, add) in all
                .iter_mut()
                .zip([x * watts, y * watts, z * watts, *watts])
            {
                *sum += add;
            }
        }
        let [x, y, z, watts] = all;
        let share = 1.0 / watts.max(f32::MIN_POSITIVE);
        let light = [x * share, y * share, z * share, watts];
        let mut spread = [0.0; 6];
        // What one light with this spread leaves out, by the cube and by the
        // fourth power of how far it is, for each way to look at it.
        let (mut cubes, mut fourths) = ([0.0_f32; WAYS], [0.0_f32; WAYS]);
        let mut furthest = 0.0_f32;
        for [x, y, z, watts] in lights {
            let [x, y, z] = [x - light[0], y - light[1], z - light[2]];
            let own = watts * share;
            for (sum, away) in spread
                .iter_mut()
                .zip([x * x, y * y, z * z, x * y, y * z, z * x])
            {
                *sum += away * own;
            }
            let square = x * x + y * y + z * z;
            furthest = furthest.max(square);
            for way in 0..WAYS {
                let along = x * LOOKS[0][way] + y * LOOKS[1][way] + z * LOOKS[2][way];
                let twice = 4.0 * along * along;
                cubes[way] += own * 2.0 * along * (twice - 2.0 * square);
                fourths[way] += own * (twice * (twice - 3.0 * square) + square * square);
            }
        }
        let most = |of: [f32; WAYS]| of.iter().fold(0.0_f32, |most, one| most.max(one.abs())) / OFF;
        let (cube, fourth) = (most(cubes), most(fourths));
        let least = cube.cbrt().max(fourth.sqrt().sqrt());
        let far = (cube + fourth / least.max(1.0)).cbrt();
        Self {
            light,
            spread,
            far: (far * far).max(APART * APART * furthest),
        }
    }
}

/// Groups that are looked at together.
const LANES: usize = 8;

/// So many of them, each number of all of them side by side, and what each is
/// made of: fires, or packs of blocks. One that is none has no watts.
#[derive(Debug, Default)]
struct Pack {
    lights: [[f32; LANES]; 4],
    spreads: [[f32; LANES]; 6],
    fars: [f32; LANES],
    of: [Range<usize>; LANES],
}

impl Pack {
    fn new(groups: &[(Group, Range<usize>)]) -> Self {
        let mut pack = Self::default();
        for (lane, (group, of)) in groups.iter().enumerate() {
            for (all, value) in pack.lights.iter_mut().zip(group.light) {
                all[lane] = value;
            }
            for (all, value) in pack.spreads.iter_mut().zip(group.spread) {
                all[lane] = value;
            }
            pack.fars[lane] = group.far;
            pack.of[lane] = of.clone();
        }
        pack
    }

    /// Watts over the square of how far each light of these groups is, all
    /// together: as from one a group, and what its spread adds or takes. None
    /// of a group that is nearer than it is one light from, which `near` is
    /// told instead.
    fn from(&self, at: [f32; 3], mut near: impl FnMut(Range<usize>)) -> f32 {
        let [xs, ys, zs, watts] = &self.lights;
        let [xx, yy, zz, xy, yz, zx] = &self.spreads;
        let mut is_near = [0_u32; LANES];
        let mut all = [0.0; LANES];
        for lane in 0..LANES {
            let [x, y, z] = [xs[lane] - at[0], ys[lane] - at[1], zs[lane] - at[2]];
            let square = x * x + y * y + z * z;
            let close = square < self.fars[lane];
            let share = 1.0 / square.max(1.0);
            let along = x * x * xx[lane] + y * y * yy[lane] + z * z * zz[lane];
            let across = x * y * xy[lane] + y * z * yz[lane] + z * x * zx[lane];
            let every = xx[lane] + yy[lane] + zz[lane];
            let spread = 4.0 * share * (along + 2.0 * across) - every;
            let light = watts[lane] * share * (1.0 + share * spread);
            is_near[lane] = u32::from(close);
            all[lane] = if close { 0.0 } else { light };
        }
        if is_near.iter().fold(0, |any, is| any | is) != 0 {
            for (of, _) in self.of.iter().zip(is_near).filter(|(_, is)| *is != 0) {
                near(of.clone());
            }
        }
        all.iter().sum()
    }
}

/// All that burns.
#[derive(Debug, Default)]
pub(super) struct Lights {
    fires: Vec<Light>,
    /// Of fires, the blocks of a chunk from a new one on, and of these packs.
    blocks: Vec<Pack>,
    chunks: Vec<Pack>,
    watts: f64,
}

impl Lights {
    /// Those of what burns in cells, given chunk by chunk.
    pub(super) fn of(burning: impl Iterator<Item = (Cell, [f32; 3], f32)>) -> Self {
        let mut lights = Self::default();
        let mut chunks = Vec::new();
        // The chunk that is being added, and its fires by the number of their
        // block.
        let mut open = None;
        let mut added: Vec<(usize, Light)> = Vec::new();
        for (cell, [x, y, z], watts) in burning {
            let chunk = chunk_of(cell);
            if open.replace(chunk) != Some(chunk) {
                chunks.extend(lights.end_chunk(&mut added));
            }
            let block = cell.iter().fold(0, |block, along| {
                block * SIDE + along.rem_euclid(SIDE as i32) as usize / BLOCK
            });
            added.push((block, [x, y, z, watts]));
        }
        chunks.extend(lights.end_chunk(&mut added));
        lights.watts = (chunks.iter()).fold(0.0, |all, (chunk, _)| all + f64::from(chunk.light[3]));
        lights.chunks = chunks.chunks(LANES).map(Pack::new).collect();
        lights
    }

    /// The group of a chunk's fires, and the packs of its blocks.
    fn end_chunk(&mut self, added: &mut Vec<(usize, Light)>) -> Option<(Group, Range<usize>)> {
        if added.is_empty() {
            return None;
        }
        added.sort_by_key(|(block, _)| *block);
        let begins = self.fires.len();
        let blocks: Vec<_> = (added.chunk_by(|(one, _), (other, _)| one == other))
            .map(|block| {
                let from = self.fires.len();
                self.fires.extend(block.iter().map(|(_, light)| *light));
                (Group::new(&self.fires[from..]), from..self.fires.len())
            })
            .collect();
        added.clear();
        let first = self.blocks.len();
        self.blocks.extend(blocks.chunks(LANES).map(Pack::new));
        let chunk = Group::new(&self.fires[begins..]);
        Some((chunk, first..self.blocks.len()))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.fires.is_empty()
    }

    /// Watts of all of them.
    pub(super) fn watts(&self) -> f64 {
        self.watts
    }

    /// Watts of light on a square metre at a point, in cells of `edge` metres.
    pub(super) fn glare(&self, at: [f64; 3], edge: f64) -> f32 {
        let at = at.map(|along| along as f32);
        let from = |[x, y, z, watts]: &Light| {
            let [x, y, z] = [x - at[0], y - at[1], z - at[2]];
            watts / (x * x + y * y + z * z).max(1.0)
        };
        let (mut blocks, mut fires) = (0.0, 0.0);
        let chunks = self.chunks.iter().map(|chunks| {
            chunks.from(at, |of| {
                for pack in &self.blocks[of] {
                    blocks += pack.from(at, |of| {
                        fires += self.fires[of].iter().map(from).sum::<f32>();
                    });
                }
            })
        });
        let all = chunks.sum::<f32>() + blocks + fires;
        all * SHINES / (4.0 * std::f32::consts::PI * (edge * edge) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Houses along a street, `HOUSE` cells wide and as high, their walls and
    /// roofs on fire here and there.
    fn street(houses: i32) -> Vec<(Cell, [f32; 3], f32)> {
        const HOUSE: i32 = 56;
        let mut number = 7_u32;
        let mut random = || {
            number = number.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (number >> 8) as f32 / (1 << 24) as f32
        };
        let mut burning = Vec::new();
        for house in 0..houses {
            let corner = [house / 2 * (HOUSE + 20), 0, house % 2 * (HOUSE + 48)];
            for x in 0..HOUSE {
                for y in 0..HOUSE {
                    for z in 0..HOUSE {
                        let wall = [x, z]
                            .iter()
                            .any(|along| *along == 0 || *along == HOUSE - 1);
                        if (wall || y == HOUSE - 1) && random() < 0.35 {
                            let cell = [corner[0] + x, y, corner[2] + z];
                            let at = cell.map(|along| along as f32 + 0.5);
                            burning.push((cell, at, 500.0 + 9_000.0 * random()));
                        }
                    }
                }
            }
        }
        burning.sort_by_key(|(cell, ..)| chunk_of(*cell));
        burning
    }

    /// Of every fire by itself.
    fn whole(burning: &[(Cell, [f32; 3], f32)], at: [f64; 3], edge: f64) -> f64 {
        let from = |(_, fire, watts): &(Cell, [f32; 3], f32)| {
            let square: f64 = (0..3)
                .map(|axis| (f64::from(fire[axis]) - at[axis]).powi(2))
                .sum();
            f64::from(*watts) / square.max(1.0)
        };
        let all: f64 = burning.iter().map(from).sum();
        all * f64::from(SHINES) / (4.0 * std::f64::consts::PI * edge * edge)
    }

    #[test]
    fn a_streets_glare_is_that_of_its_every_fire() {
        let (burning, edge) = (street(4), 0.125);
        let lights = Lights::of(burning.iter().copied());
        let watts: f64 = burning.iter().map(|fire| f64::from(fire.2)).sum();
        assert!((lights.watts() / watts - 1.0).abs() < 1e-4);
        let mut worst = 0.0_f64;
        for x in (-60..200).step_by(5) {
            for z in (-40..210).step_by(5) {
                let at = [f64::from(x) + 0.3, 9.2, f64::from(z) + 0.7];
                let whole = whole(&burning, at, edge);
                let off = f64::from(lights.glare(at, edge)) / whole - 1.0;
                worst = worst.max(off.abs());
            }
        }
        assert!(worst < 0.001, "{worst}");
    }

    /// As near as a group is one light, and seen along what burns in it, which
    /// is where it is least like one.
    #[test]
    fn a_beams_glare_is_that_of_its_every_fire() {
        let beams: [&[i32]; 7] = [
            &[0, 1, 2, 3],
            &[0, 3],
            &[0, 1, 3],
            &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
            &[0, 15],
            &[0, 1, 2, 3, 15],
            &[0, 12, 13, 14, 15],
        ];
        let edge = 0.125;
        for beam in beams {
            for axis in 0..3 {
                let mut burning = Vec::new();
                for along in beam {
                    let mut cell = [0; 3];
                    cell[axis] = *along;
                    burning.push((cell, cell.map(|along| along as f32 + 0.5), 5_000.0));
                }
                let lights = Lights::of(burning.iter().copied());
                let mut worst = 0.0_f64;
                for away in (-300..320).filter(|away| !(-1..17).contains(away)) {
                    let mut at = [0.5; 3];
                    at[axis] = f64::from(away) + 0.5;
                    let whole = whole(&burning, at, edge);
                    let off = f64::from(lights.glare(at, edge)) / whole - 1.0;
                    worst = worst.max(off.abs());
                }
                assert!(worst < 0.01, "{beam:?} along {axis}: {worst}");
            }
        }
    }

    /// Fires in the corners of a chunk or a block, seen from all round: the
    /// arrangements a search found furthest off for one light.
    #[test]
    fn a_groups_glare_is_that_of_its_every_fire_from_all_round() {
        type Fires = &'static [([i32; 3], f32)];
        let groups: [Fires; 9] = [
            &[
                ([0, 0, 0], 1.0),
                ([0, 0, 1], 1.0),
                ([1, 0, 0], 1.0),
                ([1, 0, 1], 1.0),
                ([15, 0, 15], 1.0),
            ],
            &[([15, 0, 15], 0.2), ([0, 15, 0], 0.8)],
            &[([15, 0, 0], 0.39), ([15, 15, 15], 0.37), ([0, 6, 7], 0.24)],
            &[([15, 7, 7], 0.24), ([0, 15, 0], 0.37), ([0, 0, 15], 0.39)],
            &[([15, 15, 15], 0.38), ([0, 0, 15], 0.39), ([8, 8, 0], 0.23)],
            &[([0, 10, 6], 0.976), ([15, 15, 0], 0.024)],
            &[([0, 5, 0], 0.972), ([2, 15, 4], 0.028)],
            &[([0, 3, 0], 0.2), ([3, 0, 3], 0.8)],
            &[([3, 3, 0], 0.32), ([1, 0, 2], 0.25), ([0, 3, 3], 0.43)],
        ];
        let edge = 0.125;
        for fires in groups {
            let burning: Vec<_> = (fires.iter())
                .map(|(cell, watts)| (*cell, cell.map(|along| along as f32 + 0.5), watts * 5_000.0))
                .collect();
            let lights = Lights::of(burning.iter().copied());
            let mut worst = 0.0_f64;
            let along = || (-90..=105).step_by(3).map(|along| f64::from(along) + 0.5);
            for at in
                along().flat_map(|x| along().flat_map(move |y| along().map(move |z| [x, y, z])))
            {
                let whole = whole(&burning, at, edge);
                worst = worst.max((f64::from(lights.glare(at, edge)) / whole - 1.0).abs());
            }
            assert!(worst < 0.01, "{fires:?}: {worst}");
        }
    }

    #[test]
    #[ignore = "a timing: run it by itself with --release"]
    fn what_a_glare_costs() {
        for houses in [2, 8, 20] {
            let burning = street(houses);
            let start = std::time::Instant::now();
            let lights = Lights::of(burning.iter().copied());
            let made = start.elapsed();
            let points: Vec<_> = (0..80 * 80)
                .map(|point| [point % 80, point / 80].map(|along| f64::from(along) * 4.0))
                .map(|[x, z]| [x, 9.2, z])
                .collect();
            let start = std::time::Instant::now();
            let all: f32 = points.iter().map(|at| lights.glare(*at, 0.125)).sum();
            let each = start.elapsed() / points.len() as u32;
            let start = std::time::Instant::now();
            let whole: f64 = points
                .iter()
                .step_by(16)
                .map(|at| whole(&burning, *at, 0.125))
                .sum();
            println!(
                "{houses} houses, {} fires, grouped in {made:?}: {each:?} a point, each by itself {:?} ({all} {whole})",
                burning.len(),
                start.elapsed() / (points.len() / 16) as u32
            );
        }
    }
}
