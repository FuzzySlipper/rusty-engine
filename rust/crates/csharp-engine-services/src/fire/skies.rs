//! Which body of air, or part of a wall, of which place each cell near a fire
//! is of: kept from run to run, for few of them ever change.

use std::{cell::RefCell, collections::BTreeMap, sync::Arc};

use flow_fire::{Air, Airs, Cell, Given, CELLS, SIDE};
use flow_smoke::BREATH;

use crate::voxel_place::{Gift, Part, PlaceAir};

/// The shares of the air's oxygen used up at which fire begins to choke and
/// goes out.
const CHOKES: [f32; 2] = [0.15, 0.4];

/// What a chunk's cells are of.
#[derive(Debug)]
struct Known {
    of: Arc<[u16; CELLS]>,
    /// By number: which place's part, or the outside.
    parts: Vec<Option<(usize, Part)>>,
    /// The fire asked for it in the last run.
    asked: bool,
}

/// The places a fire burns in, as it last heard of them, each with its number.
#[derive(Debug)]
pub(super) struct Skies {
    pub(super) places: Vec<(u64, PlaceAir)>,
    coarsen: u32,
    chunks: RefCell<BTreeMap<Cell, Known>>,
}

impl Default for Skies {
    fn default() -> Self {
        Self::new(1)
    }
}

impl Skies {
    pub(super) fn new(coarsen: u32) -> Self {
        Self {
            places: Vec::new(),
            coarsen: coarsen.max(1),
            chunks: RefCell::new(BTreeMap::new()),
        }
    }

    /// Forgets what is no longer so by the places as they are now.
    pub(super) fn change(&mut self, places: Vec<(u64, PlaceAir)>) {
        let chunks = self.chunks.get_mut();
        let was = std::mem::replace(&mut self.places, places);
        let same = was.len() == self.places.len();
        let pairs = was.iter().zip(&self.places);
        let mut parted = pairs.map(|(was, is)| {
            let since = is.1.parted_since(&was.1);
            since.filter(|_| was.0 == is.0)
        });
        let parted: Option<Vec<_>> = parted.by_ref().collect();
        let Some(parted) = parted.filter(|_| same) else {
            chunks.clear();
            return;
        };
        let span = SIDE as i64 * i64::from(self.coarsen);
        for corners in parted.into_iter().flatten() {
            let [low, high] = corners.map(|at| at.map(|along| along.div_euclid(span) as i32));
            for z in low[2]..=high[2] {
                for y in low[1]..=high[1] {
                    for x in low[0]..=high[0] {
                        chunks.remove(&[x, y, z]);
                    }
                }
            }
        }
    }

    /// The airs of a chunk, with the wind there is outside the places.
    pub(super) fn airs(&self, chunk: Cell, wind: [f32; 3]) -> Airs {
        let mut chunks = self.chunks.borrow_mut();
        let known = chunks.entry(chunk).or_insert_with(|| self.known(chunk));
        known.asked = true;
        let outside = Air {
            wind,
            ..Air::OUTSIDE
        };
        let air = |part: &Option<(usize, Part)>| {
            part.as_ref().map_or(outside, |(place, part)| {
                let air = self.places[*place].1.air_of(part);
                let spent = air.burnt / BREATH as f32;
                Air {
                    warmth: air.warmth,
                    smoke: air.smoke,
                    fresh: ((CHOKES[1] - spent) / (CHOKES[1] - CHOKES[0])).clamp(0.0, 1.0),
                    wind: air.flow,
                }
            })
        };
        Airs {
            of: known.of.clone(),
            airs: known.parts.iter().map(air).collect(),
        }
    }

    #[cfg(test)]
    pub(super) fn known_chunks(&self) -> usize {
        self.chunks.borrow().len()
    }

    fn known(&self, chunk: Cell) -> Known {
        let span = SIDE as i64 * i64::from(self.coarsen);
        let corner = chunk.map(|along| i64::from(along) * span);
        let mut numbers = [None; CELLS];
        let mut parts = Vec::new();
        for (place, (_, air)) in self.places.iter().enumerate() {
            air.number(corner, SIDE, self.coarsen as usize, &mut numbers, |part| {
                parts.push(Some((place, part)));
                parts.len() as u16 - 1
            });
        }
        let outside = parts.len() as u16;
        parts.push(None);
        Known {
            of: Arc::new(numbers.map(|number| number.unwrap_or(outside))),
            parts,
            asked: true,
        }
    }

    /// Adds up what the fire gave, for each place: once for each body of air
    /// and part of a wall in a chunk. Lets go of the chunks it did not ask for
    /// since this was last called.
    pub(super) fn gifts(&mut self, given: &Given) -> BTreeMap<u64, Vec<Gift>> {
        let chunks = self.chunks.get_mut();
        let mut gifts: BTreeMap<u64, Vec<Gift>> = BTreeMap::new();
        for (chunk, given) in &given.0 {
            let known = &chunks[chunk];
            for (part, given) in known.parts.iter().zip(given) {
                let (Some((place, part)), true) = (part, *given != [0.0; 4]) else {
                    continue;
                };
                let [joules, smoke, burnt, steam] = *given;
                gifts.entry(self.places[*place].0).or_default().push(Gift {
                    at: part.at,
                    joules,
                    smoke,
                    burnt,
                    steam,
                });
            }
        }
        chunks.retain(|_, known| std::mem::take(&mut known.asked));
        gifts
    }
}
