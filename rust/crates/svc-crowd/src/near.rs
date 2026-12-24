//! Who stands near a point.

/// Metres along a square of the grid people are sorted into.
const SQUARE: f32 = 2.0;

/// One who is sorted in, with what tells whether it is near.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stood {
    pub who: u32,
    square: [i32; 2],
    pub at: [f32; 2],
    /// The height it stands at, infinite for one who is not to be met.
    pub y: f32,
    pub radius: f32,
}

#[derive(Debug, Default)]
pub struct Squares {
    first: Vec<u32>,
    who: Vec<Stood>,
}

fn square(at: [f32; 2]) -> [i32; 2] {
    at.map(|along| (along / SQUARE).floor() as i32)
}

impl Squares {
    fn slot(&self, [x, z]: [i32; 2]) -> usize {
        let mixed = (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77);
        (mixed ^ (mixed >> 15)) as usize % (self.first.len() - 1)
    }

    /// Sorts everybody anew, each with its height and radius.
    pub fn sort(&mut self, at: impl ExactSizeIterator<Item = ([f32; 2], f32, f32)> + Clone) {
        let slots = (at.len() * 2).next_power_of_two().max(2);
        self.first.clear();
        self.first.resize(slots + 1, 0);
        for (at, _, _) in at.clone() {
            let slot = self.slot(square(at));
            self.first[slot] += 1;
        }
        let mut sum = 0;
        for first in &mut self.first {
            sum += *first;
            *first = sum;
        }
        self.who.clear();
        self.who.resize(at.len(), Stood::default());
        for (index, (at, y, radius)) in at.enumerate() {
            let square = square(at);
            let slot = self.slot(square);
            self.first[slot] -= 1;
            self.who[self.first[slot] as usize] = Stood {
                who: index as u32,
                square,
                at,
                y,
                radius,
            };
        }
    }

    /// Shows whoever may stand within `reach` of a point, and some beyond.
    pub fn around(&self, at: [f32; 2], reach: f32, mut show: impl FnMut(&Stood)) {
        if self.who.is_empty() {
            return;
        }
        let low = square([at[0] - reach, at[1] - reach]);
        let high = square([at[0] + reach, at[1] + reach]);
        for x in low[0]..=high[0] {
            for z in low[1]..=high[1] {
                let slot = self.slot([x, z]);
                let among = self.first[slot] as usize..self.first[slot + 1] as usize;
                for stood in &self.who[among] {
                    if stood.square == [x, z] {
                        show(stood);
                    }
                }
            }
        }
    }
}
