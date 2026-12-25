//! On which side of a thin wall what comes in stands (#12652).
//!
//! A wall can run through a cell in which a body fits on one side of it alone.
//! What is on its other side does not stand in that cell. The crowd's grid does
//! not say so: who has the walls is asked for each body, goal and point that
//! comes in, and answers with a [`Side`].

use super::*;
use std::collections::HashMap;

/// From where the cell of a point is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Side {
    /// From the point.
    #[default]
    Here,
    /// From there: a wall parts the point from the cell around it.
    There([f32; 3]),
    /// Walls part it from every cell near it.
    Nowhere,
}

/// Metres at which a body and a danger take a cell, and at which a goal does.
pub(super) const STANDS: f32 = 3.0;
pub(super) const LEADS: f32 = 2.0;

/// How many goals are asked for anew at once where a grid changed.
const AGAIN: usize = 100;

impl Side {
    pub(super) fn cell(
        self,
        ground: &Ground,
        point: [f32; 3],
        reach: f32,
        tall: f32,
    ) -> Option<u32> {
        match self {
            Self::Here => ground.nearest(point, reach, tall),
            Self::There(point) => ground.nearest(point, reach, tall),
            Self::Nowhere => None,
        }
    }

    pub(super) fn shift(&mut self, by: [f32; 3]) {
        if let Self::There(at) = self {
            *at = moved(*at, by);
        }
    }
}

/// When a goal's side is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) enum Asks {
    #[default]
    Never,
    /// It has an answer, from before its grid changed.
    Again,
    Now,
}

/// One of the points with a number, and its side on each ground.
#[derive(Debug, Clone)]
pub(super) struct Spot {
    pub(super) at: [f32; 3],
    sides: Vec<(u64, Side)>,
}

impl Spot {
    pub(super) fn new(at: [f32; 3]) -> Self {
        Self {
            at,
            sides: Vec::new(),
        }
    }

    pub(super) fn side(&self, ground: u64) -> Side {
        let known = self.sides.iter().find(|(of, _)| *of == ground);
        known.map_or(Side::Here, |(_, side)| *side)
    }

    /// The cell it is in, on a ground.
    pub(super) fn cell(&self, floor: &Floor) -> Option<u32> {
        let side = self.side(floor.id);
        side.cell(&floor.ground, self.at, LEADS, LEADS)
    }

    /// Whether a way that ends in a cell ends on its side.
    pub(super) fn has(&self, floor: &Floor, cell: u32) -> bool {
        self.side(floor.id) == Side::Here || self.cell(floor) == Some(cell)
    }

    pub(super) fn shift(&mut self, by: [f32; 3]) {
        self.at = moved(self.at, by);
        for (_, side) in &mut self.sides {
            side.shift(by);
        }
    }
}

impl Crowd {
    /// Finds the sides of what came in since the last time, and of the goals on
    /// the `changed` grounds. `side` says it for a ground's number, a point and
    /// how many metres off a cell may be.
    pub fn mind_walls(
        &mut self,
        changed: &[u64],
        side: &mut dyn FnMut(u64, [f32; 3], f32) -> Side,
    ) {
        // Many have the same goal.
        let mut known = HashMap::new();
        let mut side = |ground: u64, at: [f32; 3], reach: f32| {
            let key = (ground, at.map(f32::to_bits), reach.to_bits());
            *known.entry(key).or_insert_with(|| side(ground, at, reach))
        };
        let mut again = AGAIN;
        let grounds: Vec<u64> = self.floors.iter().map(|floor| floor.id).collect();
        for index in 0..self.walkers.len() {
            let walker = &mut self.walkers[index];
            let ground = walker.body.ground;
            if !grounds.contains(&ground) {
                continue;
            }
            if changed.contains(&ground) {
                if walker.asks == Asks::Never {
                    walker.asks = Asks::Again;
                }
                if walker.side == Side::Nowhere {
                    walker.lands = Some(walker.at);
                }
            }
            let asks = match walker.asks {
                Asks::Never => false,
                Asks::Now => true,
                Asks::Again => again > 0,
            };
            if asks {
                again -= usize::from(walker.asks == Asks::Again);
                walker.asks = Asks::Never;
                let of_goal = match walker.goal {
                    Goal::Go { to, .. } => side(ground, to, LEADS),
                    // Where it was put, as a rule: asked for in the same way.
                    Goal::Stand => side(ground, walker.spot, STANDS),
                    Goal::Flee {
                        from: Danger::At(at),
                        ..
                    } => side(ground, at, STANDS),
                    _ => Side::Here,
                };
                if of_goal != walker.goal_side {
                    walker.goal_side = of_goal;
                    walker.fresh = true;
                }
            }
            if let Some(at) = walker.lands.take() {
                let was = walker.side;
                walker.side = side(ground, at, STANDS);
                if walker.side != Side::Here || was != Side::Here {
                    walker.at = at;
                    walker.fresh = true;
                    if !walker.put {
                        self.locate(index);
                    }
                }
            }
        }
        for (id, spots) in &mut self.points {
            let mut others = false;
            for spot in spots {
                spot.sides.retain(|(of, _)| grounds.contains(of));
                for ground in &grounds {
                    let had = spot.sides.iter().position(|(of, _)| of == ground);
                    if had.is_some() && !changed.contains(ground) {
                        continue;
                    }
                    let now = side(*ground, spot.at, LEADS);
                    match had {
                        Some(had) => {
                            others |= spot.sides[had].1 != now;
                            spot.sides[had].1 = now;
                        }
                        None => {
                            others |= now != Side::Here;
                            spot.sides.push((*ground, now));
                        }
                    }
                }
            }
            if others {
                self.fields.retain(|shared| shared.goal != End::Any(*id));
            }
        }
    }

    /// Whether a body put at `at` goes on in the cell around it from where it
    /// stood, so that no wall can have come between.
    pub(super) fn goes_on(&self, index: usize, at: [f32; 3]) -> bool {
        let walker = &self.walkers[index];
        let Some(floor) = self
            .floor(walker.body.ground)
            .filter(|_| walker.cell != NONE)
        else {
            return false;
        };
        let ground = &floor.ground;
        let cell = ground.nearest(at, STANDS, walker.body.height.max(1.0));
        cell == Some(walker.cell)
            || cell.is_some()
                && ground.line(walker.cell, flat(walker.at), flat(at), |_| true) == cell
    }
}
