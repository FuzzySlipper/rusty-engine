//! What crowds keep away from: the smoke and the water of voxel places and the
//! glare of fires (#12520). They are read from what those published as a call
//! settled, on the crowd's own threads: that costs the update nothing, and is
//! the same however fast a thread is.

use std::{collections::HashMap, sync::Mutex};

use csharp_engine_abi::NativeCrowdDangersRequest;
use svc_crowd::{dearer_by, DangerCell, DangerCosts, Feeling, Ground, Threads};

use crate::{fire::Blaze, voxel_place::PlaceMoment};

/// Metres over the feet at which water is looked for, and the parts of a body
/// at which it breathes and is shone on.
const OVER: f32 = 0.1;
const BREATHES: f32 = 0.88;
const SHONE_ON: f32 = 0.6;
/// Cells one thread looks at in one go.
const PIECE: usize = 2_048;

/// What each danger is worth to a crowd.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Worth {
    smoke: f32,
    glare: f32,
    water: f32,
    wades: f32,
}

impl Worth {
    pub(crate) fn of(request: &NativeCrowdDangersRequest) -> Self {
        Self {
            smoke: request.smoke_metres,
            glare: request.glare_metres * 1e-6,
            water: request.water_metres,
            wades: if request.wades_metres > 0.0 {
                request.wades_metres
            } else {
                f32::INFINITY
            },
        }
    }
}

/// The dangers of a crowd at one moment.
pub(crate) struct Dangers {
    pub(crate) worth: Worth,
    pub(crate) places: Vec<PlaceMoment>,
    pub(crate) fires: Vec<Blaze>,
}

impl Dangers {
    /// Whether nothing at all is other than it was.
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.worth == other.worth
            && self.places.len() == other.places.len()
            && self.fires.len() == other.fires.len()
            && (self.places.iter().zip(&other.places)).all(|(one, other)| one.is(other))
            && (self.fires.iter().zip(&other.fires)).all(|(one, other)| one.is(other))
    }

    pub(crate) fn wades(&self) -> f32 {
        self.worth.wades
    }

    /// Grams of smoke in a cubic metre, and metres of water, where a body of
    /// some height stands.
    fn place(&self, feet: [f32; 3], tall: f32) -> (f32, f32) {
        let up = |by: f32| [feet[0], feet[1] + by, feet[2]].map(f64::from);
        let (head, foot) = (up(tall * BREATHES), up(OVER));
        let (mut smoke, mut water) = (0.0f32, 0.0f32);
        for place in &self.places {
            smoke = smoke.max(place.smoke(head));
            water = water.max(place.deep(foot).map_or(0.0, |deep| deep + OVER));
        }
        (smoke, water)
    }

    fn glare(&self, feet: [f32; 3], tall: f32) -> f32 {
        let chest = [feet[0], feet[1] + tall * SHONE_ON, feet[2]].map(f64::from);
        self.fires.iter().map(|fire| fire.glare(chest)).sum()
    }

    /// What it is like for a body where it stands.
    pub(crate) fn feel(&self, feet: [f32; 3], tall: f32) -> Feeling {
        let (smoke, water) = self.place(feet, tall);
        Feeling {
            smoke,
            glare: self.glare(feet, tall),
            water,
        }
    }

    /// What a metre over each cell of a ground costs, from what it costs
    /// without them, and how many cells they make dearer. It comes in steps,
    /// and one that is about right stays: ways are not to be found anew
    /// because a flame flickers.
    pub(crate) fn price(
        &self,
        ground: &Ground,
        mut cost: Vec<f32>,
        threads: &dyn Threads,
    ) -> (Vec<f32>, u32) {
        /// Of a grown person, for whom all are found.
        const TALL: f32 = 1.75;
        let pieces: Vec<Mutex<(&mut [f32], u32)>> = (cost.chunks_mut(PIECE))
            .map(|piece| Mutex::new((piece, 0)))
            .collect();
        threads.each(pieces.len(), &|index| {
            let mut piece = pieces[index].lock().unwrap_or_else(|bad| bad.into_inner());
            let (costs, dearer) = &mut *piece;
            // Glare is much the same half a metre on.
            let mut glares = HashMap::new();
            for (within, cost) in costs.iter_mut().enumerate() {
                if cost.is_infinite() {
                    continue;
                }
                let cell = (index * PIECE + within) as u32;
                let feet = ground.middle(cell);
                let (smoke, water) = self.place(feet, TALL);
                let was = ground.cost(cell);
                let least = if was.is_infinite() {
                    DangerCosts::OPENS
                } else {
                    1.0
                };
                if water > self.worth.wades * least {
                    *cost = f32::INFINITY;
                    *dearer += 1;
                    continue;
                }
                let glare = if self.fires.is_empty() {
                    0.0
                } else {
                    let near = feet.map(|along| (along * 2.0).floor() as i32);
                    *(glares.entry(near)).or_insert_with(|| self.glare(feet, TALL))
                };
                // Glare hurts far sooner the stronger it is.
                let more = smoke * self.worth.smoke
                    + glare * glare * self.worth.glare
                    + water * self.worth.water;
                if more > DangerCosts::NOTHING {
                    *cost = dearer_by(*cost, more, was);
                    *dearer += 1;
                }
            }
        });
        let count = |piece: &Mutex<(&mut [f32], u32)>| {
            piece.lock().unwrap_or_else(|bad| bad.into_inner()).1
        };
        let dearer = pieces.iter().map(count).sum();
        drop(pieces);
        (cost, dearer)
    }

    /// Samples danger readings over every cell not closed by `base` (rows and
    /// solid areas), so both the default view and any omitted-area view apply
    /// dangers on top of their own effective area costs and previous state.
    pub(crate) fn sample(
        &self,
        ground: &Ground,
        base: &[f32],
        threads: &dyn Threads,
    ) -> DangerCosts {
        /// Of a grown person, for whom all are found.
        const TALL: f32 = 1.75;
        let chunks: Vec<&[f32]> = base.chunks(PIECE).collect();
        let results: Vec<Mutex<Vec<DangerCell>>> =
            (0..chunks.len()).map(|_| Mutex::new(Vec::new())).collect();
        threads.each(chunks.len(), &|index| {
            let mut local = Vec::new();
            let mut glares = HashMap::new();
            for (within, &rule_cost) in chunks[index].iter().enumerate() {
                if rule_cost.is_infinite() {
                    continue;
                }
                let cell = (index * PIECE + within) as u32;
                let feet = ground.middle(cell);
                let (smoke, water) = self.place(feet, TALL);
                if water > self.worth.wades {
                    local.push(DangerCell {
                        cell,
                        water,
                        more: 0.0,
                    });
                    continue;
                }
                let glare = if self.fires.is_empty() {
                    0.0
                } else {
                    let near = feet.map(|along| (along * 2.0).floor() as i32);
                    *(glares.entry(near)).or_insert_with(|| self.glare(feet, TALL))
                };
                let more = smoke * self.worth.smoke
                    + glare * glare * self.worth.glare
                    + water * self.worth.water;
                if water > self.worth.wades * DangerCosts::OPENS || more > DangerCosts::NOTHING {
                    local.push(DangerCell { cell, water, more });
                }
            }
            *results[index].lock().unwrap_or_else(|bad| bad.into_inner()) = local;
        });
        let total: usize = results
            .iter()
            .map(|piece| piece.lock().unwrap_or_else(|bad| bad.into_inner()).len())
            .sum();
        let mut cells = Vec::with_capacity(total);
        for piece in results {
            cells.extend(piece.into_inner().unwrap_or_else(|bad| bad.into_inner()));
        }
        DangerCosts {
            wades: self.worth.wades,
            cells,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_danger_never_makes_a_cell_cheaper() {
        for cost in [1.0, 2.0, 9.0, 50.0, 64.0, 100.0, 1_000.0] {
            for more in [0.41, 1.0, 5.0, 80.0] {
                for was in [1.0, cost * 0.8, cost, cost + more, f32::INFINITY] {
                    let with = dearer_by(cost, more, was);
                    assert!(with >= cost, "{cost} and {more} make {with}, before {was}");
                }
            }
        }
    }

    #[test]
    fn a_cost_that_flickers_keeps_its_step() {
        let first = dearer_by(1.0, 8.0, 1.0);
        assert!((8.0..11.4).contains(&first));
        for more in [7.2, 8.9, 9.5, 6.9] {
            assert_eq!(dearer_by(1.0, more, first), first);
        }
        assert!(dearer_by(1.0, 19.0, first) > first && dearer_by(1.0, 2.0, first) < first);
    }
}
