//! Narrow places between wider ones, which those who come from both sides go
//! through in turn.

use crate::ground::{Ground, NONE, WAYS};
use std::collections::{BTreeMap, BTreeSet};

/// Where the middles of bodies have less room than this across, two do not
/// pass one another.
const NARROW: f32 = 0.8;
/// What is longer is a lane, not a door: nobody waits for all of it to clear.
const LONGEST: f32 = 12.0;
/// How long one side goes on while the other waits, and how much longer for
/// each of its own who still want to come.
const TURN: f32 = 7.0;
const TURN_EACH: f32 = 0.08;
/// The most metres a queue makes a way longer.
pub const PRICE: f32 = 24.0;
/// The metres one who waits is worth going round for.
const EACH: f32 = 0.6;

#[derive(Debug, Clone, Copy, Default)]
pub struct Mouth {
    pub middle: [f32; 2],
    /// Out of the passage, of length one.
    pub out: [f32; 2],
}

#[derive(Debug, Clone, Default)]
pub struct Passage {
    pub mouths: [Mouth; 2],
    /// The side whose turn it is to come in.
    going: Option<u8>,
    since: f32,
    /// The other side is next: nobody more comes in.
    shut: bool,
    /// Counted anew each step, by the side they came from.
    pub inside: [u32; 2],
    pub want: [u32; 2],
    crowd: f32,
    price: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Passages {
    of: Vec<u32>,
    /// The mouth a cell before a passage belongs to.
    sides: BTreeMap<u32, (u32, u8)>,
    pub all: Vec<Passage>,
}

impl Passages {
    #[cfg(test)]
    pub fn none(ground: &Ground) -> Self {
        Self {
            of: vec![NONE; ground.len()],
            ..Self::default()
        }
    }

    pub fn new(ground: &Ground) -> Self {
        let count = ground.len();
        let narrow: Vec<bool> = (0..count as u32)
            .map(|cell| !ground.closed(cell) && ground.width(cell) < NARROW)
            .collect();
        let mut passages = Self {
            of: vec![NONE; count],
            ..Self::default()
        };
        let mut seen = vec![false; count];
        let beside = |cell: u32| {
            let steps = (0..WAYS.len())
                .flat_map(move |way| [ground.step(cell, way), ground.back(cell, way)]);
            steps.chain(ground.besides(cell).map(|(_, from)| from))
        };
        for start in 0..count as u32 {
            if seen[start as usize] || !narrow[start as usize] {
                continue;
            }
            seen[start as usize] = true;
            let (mut cells, mut edge) = (vec![start], BTreeSet::new());
            let mut done = 0;
            while done < cells.len() {
                let cell = cells[done];
                done += 1;
                for to in beside(cell).filter(|to| *to != NONE) {
                    if !narrow[to as usize] {
                        edge.insert(to);
                    } else if !seen[to as usize] {
                        seen[to as usize] = true;
                        cells.push(to);
                    }
                }
            }
            let long = |axis: usize| {
                let along = cells.iter().map(|cell| ground.middle(*cell)[axis]);
                along.clone().fold(f32::MIN, f32::max) - along.fold(f32::MAX, f32::min)
            };
            if long(0).max(long(2)) > LONGEST {
                continue;
            }
            // The cells before it, those together that touch.
            let mut groups: Vec<Vec<u32>> = Vec::new();
            let mut left: Vec<u32> = edge.into_iter().collect();
            while let Some(first) = left.pop() {
                let mut group = vec![first];
                let mut done = 0;
                while done < group.len() {
                    let cell = group[done];
                    done += 1;
                    for to in beside(cell) {
                        if let Some(at) = left.iter().position(|other| *other == to) {
                            group.push(left.swap_remove(at));
                        }
                    }
                }
                groups.push(group);
            }
            let [one, other] = &groups[..] else { continue };
            let index = passages.all.len() as u32;
            let middle = |cells: &mut dyn Iterator<Item = u32>| {
                let (mut sum, mut count) = ([0.0; 2], 0.0);
                for cell in cells {
                    let at = ground.middle(cell);
                    sum = [sum[0] + at[0], sum[1] + at[2]];
                    count += 1.0;
                }
                sum.map(|sum| sum / count)
            };
            let mouths = [one, other].map(|group| {
                let before = middle(&mut group.iter().copied());
                // What of the passage lies next to this mouth.
                let far = |cell: u32| {
                    let at = ground.middle(cell);
                    (at[0] - before[0]).hypot(at[2] - before[1])
                };
                let least = cells.iter().map(|cell| far(*cell)).fold(f32::MAX, f32::min);
                let beside = |cell: &u32| far(*cell) < least + 0.75;
                let within = middle(&mut cells.iter().copied().filter(beside));
                let way = [before[0] - within[0], before[1] - within[1]];
                let long = way[0].hypot(way[1]).max(1e-3);
                Mouth {
                    middle: before,
                    out: way.map(|along| along / long),
                }
            });
            for cell in cells {
                passages.of[cell as usize] = index;
            }
            for (side, group) in [one, other].into_iter().enumerate() {
                for cell in group {
                    passages.sides.insert(*cell, (index, side as u8));
                }
            }
            passages.all.push(Passage {
                mouths,
                ..Passage::default()
            });
        }
        passages
    }

    pub fn shift(&mut self, by: [f32; 2]) {
        for mouth in self.all.iter_mut().flat_map(|passage| &mut passage.mouths) {
            mouth.middle = [mouth.middle[0] + by[0], mouth.middle[1] + by[1]];
        }
    }

    /// The passage a cell lies in.
    pub fn of(&self, cell: u32) -> Option<u32> {
        let index = self.of[cell as usize];
        (index != NONE).then_some(index)
    }

    /// The side one comes into a passage from, by the cell before it or else
    /// by where one stands.
    pub fn side(&self, passage: u32, before: u32, at: [f32; 2]) -> u8 {
        match self.sides.get(&before) {
            Some((of, side)) if *of == passage => *side,
            _ => {
                let [one, other] = self.all[passage as usize]
                    .mouths
                    .map(|mouth| (mouth.middle[0] - at[0]).hypot(mouth.middle[1] - at[1]));
                u8::from(other < one)
            }
        }
    }

    /// The metres a queue adds to the step between two cells.
    pub fn price(&self, a: u32, b: u32) -> f32 {
        if self.all.is_empty() {
            return 0.0;
        }
        let (a, b) = (self.of[a as usize], self.of[b as usize]);
        if a == b {
            return 0.0;
        }
        let half = |at: u32| match at {
            NONE => 0.0,
            at => self.all[at as usize].price * 0.5,
        };
        half(a) + half(b)
    }

    pub fn dear(&self, passage: u32) -> bool {
        self.all[passage as usize].price > 0.0
    }

    /// Whether one from a side may come in now.
    pub fn lets(&self, passage: u32, side: u8) -> bool {
        let passage = &self.all[passage as usize];
        passage.going == Some(side) && !passage.shut
    }

    /// The side whose turn it is.
    pub fn going(&self, passage: u32) -> Option<u8> {
        self.all[passage as usize].going
    }

    /// Gives turns by who is counted inside and before each mouth. Says
    /// whether a queue grew or shrank so much that ways are worth finding
    /// anew.
    pub fn turn(&mut self, dt: f32) -> bool {
        let mut anew = false;
        for passage in &mut self.all {
            passage.since += dt;
            match passage.going {
                None => {
                    let [one, other] = passage.want;
                    if one + other > 0 {
                        passage.going = Some(u8::from(other > one));
                        passage.since = 0.0;
                        passage.shut = false;
                    }
                }
                Some(side) => {
                    let mine = passage.want[side as usize];
                    let others = passage.want[1 - side as usize];
                    if others > 0 && (passage.since > TURN + TURN_EACH * mine as f32 || mine == 0) {
                        passage.shut = true;
                    }
                    let [own, against] =
                        [side as usize, 1 - side as usize].map(|side| passage.inside[side]);
                    // Whoever was pushed in from the other side keeps coming:
                    // then it is their turn.
                    if own == 0 && (against == 0 || passage.shut) {
                        if passage.shut {
                            passage.going = Some(1 - side);
                            passage.since = 0.0;
                            passage.shut = false;
                        } else if mine + others == 0 {
                            passage.going = None;
                        }
                    }
                }
            }
            let queue = passage.want.iter().sum::<u32>() as f32;
            passage.crowd += (queue - passage.crowd) * (dt / 2.0).min(1.0);
            // The first few are no queue.
            let price = ((passage.crowd - 4.0).max(0.0) * EACH).min(PRICE);
            if (price - passage.price).abs() > 2.0 + 0.2 * passage.price
                || price == 0.0 && passage.price > 0.0
            {
                passage.price = price;
                anew = true;
            }
        }
        anew
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::plans::plan;

    #[test]
    fn a_door_has_two_mouths_and_a_wide_gate_is_none() {
        let wall = |gap: std::ops::Range<i32>| {
            plan(0.25, 60, 60, move |x, z| {
                (29..31).contains(&x) && !gap.contains(&z)
            })
        };
        let door = Passages::new(&wall(20..23));
        assert_eq!(door.all.len(), 1);
        let outs = door.all[0].mouths.map(|mouth| mouth.out[0]);
        assert!(outs == [1.0, -1.0] || outs == [-1.0, 1.0], "{outs:?}");
        assert!(Passages::new(&wall(20..26)).all.is_empty());
    }

    #[test]
    fn sides_go_in_turn_and_a_passage_clears_first() {
        let ground = plan(0.25, 60, 60, |x, z| x == 30 && !(20..22).contains(&z));
        let mut passages = Passages::new(&ground);
        passages.all[0].want = [3, 3];
        passages.turn(0.1);
        let first = passages.going(0).unwrap();
        passages.all[0].inside[first as usize] = 1;
        for _ in 0..90 {
            passages.turn(0.1);
        }
        assert!(!passages.lets(0, first) && !passages.lets(0, 1 - first));
        passages.all[0].inside = [0; 2];
        passages.turn(0.1);
        assert!(passages.lets(0, 1 - first));
    }
}
