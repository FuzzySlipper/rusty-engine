//! Who stands near a point.

/// Metres along a square of the grid people are sorted into.
const SQUARE: f32 = 2.0;

#[derive(Debug, Default)]
pub struct Squares {
    first: Vec<u32>,
    who: Vec<(u32, [i32; 2])>,
}

fn square(at: [f32; 2]) -> [i32; 2] {
    at.map(|along| (along / SQUARE).floor() as i32)
}

impl Squares {
    fn slot(&self, [x, z]: [i32; 2]) -> usize {
        let mixed = (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77);
        (mixed ^ (mixed >> 15)) as usize % (self.first.len() - 1)
    }

    /// Sorts everybody anew.
    pub fn sort(&mut self, at: impl ExactSizeIterator<Item = [f32; 2]> + Clone) {
        let slots = (at.len() * 2).next_power_of_two().max(2);
        self.first.clear();
        self.first.resize(slots + 1, 0);
        for at in at.clone() {
            let slot = self.slot(square(at));
            self.first[slot] += 1;
        }
        let mut sum = 0;
        for first in &mut self.first {
            sum += *first;
            *first = sum;
        }
        self.who.clear();
        self.who.resize(at.len(), (0, [0; 2]));
        for (index, at) in at.enumerate() {
            let square = square(at);
            let slot = self.slot(square);
            self.first[slot] -= 1;
            self.who[self.first[slot] as usize] = (index as u32, square);
        }
    }

    /// Shows whoever may stand within `reach` of a point, and some beyond.
    pub fn around(&self, at: [f32; 2], reach: f32, mut show: impl FnMut(u32)) {
        if self.who.is_empty() {
            return;
        }
        let low = square([at[0] - reach, at[1] - reach]);
        let high = square([at[0] + reach, at[1] + reach]);
        for x in low[0]..=high[0] {
            for z in low[1]..=high[1] {
                let slot = self.slot([x, z]);
                let among = self.first[slot] as usize..self.first[slot + 1] as usize;
                for (who, of) in &self.who[among] {
                    if *of == [x, z] {
                        show(*who);
                    }
                }
            }
        }
    }
}
