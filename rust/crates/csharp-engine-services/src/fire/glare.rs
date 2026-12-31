//! The light a fire sheds at a point. Games ask for it at every cell they walk
//! on, thousands in a call, while tens of thousands of cells burn: what burns
//! is in groups, and one that is far off for its size is one light.

use std::ops::Range;

use flow_fire::{chunk_of, Cell, SIDE};

/// The share of a fire's watts that leaves it as light.
const SHINES: f32 = 0.3;
/// Cells along a side of the blocks a chunk's fires are in.
const BLOCK: usize = 4;
/// Cells to where a chunk is one light, and a block: what each is off by falls
/// with the square of its widths away, and blocks add less than a thousandth.
const CHUNK_FAR: f32 = (2 * SIDE) as f32;
const BLOCK_FAR: f32 = (4 * BLOCK) as f32;

/// Where it is, in cells, and its watts.
type Light = [f32; 4];

/// Lights as one, where most of theirs comes from, and which they are.
#[derive(Debug)]
struct Group {
    light: Light,
    of: Range<usize>,
}

impl Group {
    fn new(lights: impl Iterator<Item = Light>, of: Range<usize>) -> Self {
        let mut all = [0.0; 4];
        for [x, y, z, watts] in lights {
            for (sum, add) in all.iter_mut().zip([x * watts, y * watts, z * watts, watts]) {
                *sum += add;
            }
        }
        let [x, y, z, watts] = all;
        let [x, y, z] = [x, y, z].map(|along| along / watts.max(f32::MIN_POSITIVE));
        let light = [x, y, z, watts];
        Self { light, of }
    }

    /// Whether `at` is less than `far` cells away along each axis.
    fn near(&self, at: [f32; 3], far: f32) -> bool {
        (self.light.iter().zip(at)).all(|(light, at)| (light - at).abs() < far)
    }
}

/// All that burns.
#[derive(Debug, Default)]
pub(super) struct Lights {
    fires: Vec<Light>,
    /// Of fires, and of these blocks.
    blocks: Vec<Group>,
    chunks: Vec<Group>,
    /// The chunk that is being added, and its fires by the number of their block.
    chunk: Option<Cell>,
    added: Vec<(usize, Light)>,
}

impl Lights {
    /// Those of what burns in cells, given chunk by chunk.
    pub(super) fn of(burning: impl Iterator<Item = (Cell, [f32; 3], f32)>) -> Self {
        let mut lights = Self::default();
        for (cell, [x, y, z], watts) in burning {
            let chunk = chunk_of(cell);
            if lights.chunk.replace(chunk) != Some(chunk) {
                lights.end_chunk();
            }
            let block = cell.iter().fold(0, |block, along| {
                block * SIDE + along.rem_euclid(SIDE as i32) as usize / BLOCK
            });
            lights.added.push((block, [x, y, z, watts]));
        }
        lights.end_chunk();
        lights
    }

    fn end_chunk(&mut self) {
        if self.added.is_empty() {
            return;
        }
        self.added.sort_by_key(|(block, _)| *block);
        let first = self.blocks.len();
        for block in self.added.chunk_by(|(one, _), (other, _)| one == other) {
            let from = self.fires.len();
            self.fires.extend(block.iter().map(|(_, light)| *light));
            let lights = self.fires[from..].iter().copied();
            self.blocks.push(Group::new(lights, from..self.fires.len()));
        }
        let lights = self.blocks[first..].iter().map(|block| block.light);
        let chunk = Group::new(lights, first..self.blocks.len());
        self.chunks.push(chunk);
        self.added.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Watts of all of them.
    pub(super) fn watts(&self) -> f64 {
        (self.chunks.iter()).fold(0.0, |all, chunk| all + f64::from(chunk.light[3]))
    }

    /// Watts of light on a square metre at a point, in cells of `edge` metres.
    pub(super) fn glare(&self, at: [f64; 3], edge: f64) -> f32 {
        let at = at.map(|along| along as f32);
        let from = |[x, y, z, watts]: Light| {
            let [x, y, z] = [x - at[0], y - at[1], z - at[2]];
            watts / (x * x + y * y + z * z).max(1.0)
        };
        let mut all = 0.0;
        for chunk in &self.chunks {
            if !chunk.near(at, CHUNK_FAR) {
                all += from(chunk.light);
                continue;
            }
            for block in &self.blocks[chunk.of.clone()] {
                if block.near(at, BLOCK_FAR) {
                    let fires = &self.fires[block.of.clone()];
                    all += fires.iter().map(|fire| from(*fire)).sum::<f32>();
                } else {
                    all += from(block.light);
                }
            }
        }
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
        assert!(worst < 0.01, "{worst}");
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
