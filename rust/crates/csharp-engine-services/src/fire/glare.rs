//! The light a fire sheds at a point. Games ask for it at every cell they walk
//! on, thousands in a call, while tens of thousands of cells burn: what burns
//! is in groups, and one that is far off for its size is one light.

use std::ops::Range;

use flow_fire::{chunk_of, Cell, SIDE};

/// The share of a fire's watts that leaves it as light.
const SHINES: f32 = 0.3;
/// Cells along a side of the blocks a chunk's fires are in.
const BLOCK: usize = 4;
/// Widths of a chunk or a block to where it is one light. What it is off by
/// falls with their cube, and is under a hundredth however its fires lie.
const FAR: f32 = 3.3;
const CHUNK_FAR: f32 = FAR * SIDE as f32;
const BLOCK_FAR: f32 = FAR * BLOCK as f32;

/// Where it is, in cells, and its watts.
type Light = [f32; 4];

/// Lights as one, where most of theirs comes from.
#[derive(Debug, Clone, Copy, Default)]
struct Group {
    light: Light,
    /// How far they lie from there, in square cells: along x, y and z, and by
    /// two of these at once, xy, yz and zx.
    spread: [f32; 6],
}

impl Group {
    fn new(lights: impl Iterator<Item = Group> + Clone) -> Self {
        let mut all = [0.0; 4];
        for [x, y, z, watts] in lights.clone().map(|group| group.light) {
            for (sum, add) in all.iter_mut().zip([x * watts, y * watts, z * watts, watts]) {
                *sum += add;
            }
        }
        let [x, y, z, watts] = all;
        let share = 1.0 / watts.max(f32::MIN_POSITIVE);
        let light = [x * share, y * share, z * share, watts];
        let mut spread = [0.0; 6];
        for group in lights {
            let [x, y, z, watts] = group.light;
            let [x, y, z] = [x - light[0], y - light[1], z - light[2]];
            let away = [x * x, y * y, z * z, x * y, y * z, z * x];
            for (sum, (away, own)) in spread.iter_mut().zip(away.iter().zip(group.spread)) {
                *sum += (away + own) * watts * share;
            }
        }
        Self { light, spread }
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
            pack.of[lane] = of.clone();
        }
        pack
    }

    /// Watts over the square of how far each light of these groups is, all
    /// together: as from one a group, and what its spread adds or takes. None
    /// of a group less than `far` cells away along each axis, which `near` is
    /// told instead.
    fn from(&self, at: [f32; 3], far: f32, mut near: impl FnMut(Range<usize>)) -> f32 {
        let [xs, ys, zs, watts] = &self.lights;
        let [xx, yy, zz, xy, yz, zx] = &self.spreads;
        let mut is_near = [0_u32; LANES];
        let mut all = [0.0; LANES];
        for lane in 0..LANES {
            let [x, y, z] = [xs[lane] - at[0], ys[lane] - at[1], zs[lane] - at[2]];
            let close = (x.abs() < far) & (y.abs() < far) & (z.abs() < far);
            let share = 1.0 / (x * x + y * y + z * z).max(1.0);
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
        let blocks: Vec<_> = (added.chunk_by(|(one, _), (other, _)| one == other))
            .map(|block| {
                let from = self.fires.len();
                self.fires.extend(block.iter().map(|(_, light)| *light));
                let fires = self.fires[from..].iter().map(|light| Group {
                    light: *light,
                    ..Group::default()
                });
                (Group::new(fires), from..self.fires.len())
            })
            .collect();
        added.clear();
        let first = self.blocks.len();
        self.blocks.extend(blocks.chunks(LANES).map(Pack::new));
        let chunk = Group::new(blocks.iter().map(|(block, _)| *block));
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
            chunks.from(at, CHUNK_FAR, |of| {
                for pack in &self.blocks[of] {
                    blocks += pack.from(at, BLOCK_FAR, |of| {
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
