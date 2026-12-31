//! On which side of a thin wall what comes in stands (#12652).
//!
//! A wall can run through a cell in which a body fits on one side of it alone.
//! What is on its other side does not stand in that cell. The crowd's grid does
//! not say so: who has the walls is asked for each body, goal and point that
//! comes in, and answers with a [`Side`].

use super::*;

/// From where the cell of a point is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Side {
    /// From the point.
    #[default]
    Here,
    /// From there: a wall parts the point from the cell around it.
    There([f32; 3]),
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
    pub(super) fn cell(&self, floor: FloorView<'_>) -> Option<u32> {
        let side = self.side(floor.id);
        side.cell(floor.ground, self.at, LEADS, LEADS)
    }

    /// Whether a way that ends in a cell ends on its side.
    pub(super) fn has(&self, floor: FloorView<'_>, cell: u32) -> bool {
        self.side(floor.id) == Side::Here || self.cell(floor) == Some(cell)
    }

    pub(super) fn shift(&mut self, by: [f32; 3]) {
        self.at = moved(self.at, by);
        for (_, side) in &mut self.sides {
            side.shift(by);
        }
    }
}

/// What a crowd asks of what stands on its grounds.
pub trait Collision {
    /// From where the cell is looked for around a point of a ground, no more
    /// than `reach` metres away, leaving out `ignored` navigation areas.
    fn side(&mut self, ground: u64, at: [f32; 3], reach: f32, ignored: &[u64]) -> Side;

    /// The walls in and by a cell from which steps lead to those in `open`.
    /// Returns where the ground's own body stands in it, from its middle.
    fn faces(
        &mut self,
        ground: u64,
        cell: [i32; 3],
        open: &[[i32; 3]],
        faces: &mut Vec<Face>,
    ) -> [f32; 2];
}

impl Crowd {
    /// Finds the sides of what came in since the last time, and of the goals on
    /// the `changed` grounds, and the walls of cells somebody has come into.
    pub fn mind_walls(&mut self, changed: &[u64], walls: &mut dyn Collision) {
        // Many have the same goal.
        let mut known_default = HashMap::new();
        let mut known_ignored = HashMap::new();
        let mut side = |ground: u64, at: [f32; 3], reach: f32, ignored: &[u64]| {
            if ignored.is_empty() {
                let key = (ground, at.map(f32::to_bits), reach.to_bits());
                *known_default
                    .entry(key)
                    .or_insert_with(|| walls.side(ground, at, reach, &[]))
            } else {
                let key = (
                    ground,
                    at.map(f32::to_bits),
                    reach.to_bits(),
                    Box::<[u64]>::from(ignored),
                );
                *known_ignored
                    .entry(key)
                    .or_insert_with(|| walls.side(ground, at, reach, ignored))
            }
        };
        let mut again = AGAIN;
        let grounds: Vec<u64> = self.floors.iter().map(|floor| floor.id).collect();
        for index in 0..self.walkers.len() {
            let walker = &mut self.walkers[index];
            let ground = walker.body.ground;
            if !grounds.contains(&ground) {
                continue;
            }
            if changed.contains(&ground) && walker.asks == Asks::Never {
                walker.asks = Asks::Again;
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
                    Goal::Go { to, .. } => side(ground, to, LEADS, &walker.ignored),
                    // Where it was put, as a rule: asked for in the same way.
                    Goal::Stand => side(ground, walker.spot, STANDS, &walker.ignored),
                    Goal::Flee {
                        from: Danger::At(at),
                        ..
                    } => side(ground, at, STANDS, &walker.ignored),
                    _ => Side::Here,
                };
                if of_goal != walker.goal_side {
                    walker.goal_side = of_goal;
                    walker.fresh = true;
                }
            }
            if let Some(at) = walker.lands.take() {
                let was = walker.side;
                walker.side = side(ground, at, STANDS, &walker.ignored);
                if walker.side != Side::Here || was != Side::Here {
                    walker.at = at;
                    walker.fresh = true;
                    if walker.pressed {
                        self.relocate(index);
                    } else if !walker.put {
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
                    let now = side(*ground, spot.at, LEADS, &[]);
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
        self.mind_faces(walls);
    }

    /// Whether a body put at `at` is on the side of every wall it was on: it is
    /// in the same cell, and moved by less than its radius, by which nothing that
    /// keeps clear of a wall comes to it.
    pub(super) fn goes_on(&self, index: usize, at: [f32; 3]) -> bool {
        let walker = &self.walkers[index];
        let far = apart(flat(walker.at), flat(at));
        let floor = self.view_of(walker);
        let floor = floor.filter(|_| walker.cell != NONE && far < walker.body.radius);
        let tall = walker.body.height.max(1.0);
        floor.is_some_and(|floor| floor.ground.nearest(at, STANDS, tall) == Some(walker.cell))
    }

    /// Whether nothing is between a walker and a point: it can go straight
    /// there, or nobody can stand there, so that it is only gone up to.
    pub(super) fn comes_to(&self, floor: FloorView<'_>, walker: &Walker, to: Toward) -> bool {
        let ground = floor.ground;
        let point = flat(to.point);
        let end = match to.side {
            Side::Here => ground.nearest(to.point, 0.0, LEADS).map(|cell| {
                let (over, end) = floor.end(walker, cell, point);
                (if over == cell { point } else { end }, end)
            }),
            side => (side.cell(ground, to.point, LEADS, LEADS))
                .map(|cell| floor.end(walker, cell, point).1)
                .map(|end| (end, end)),
        };
        end.is_none_or(|(to, end)| {
            let at = flat(walker.at);
            // The steps of the grid may lead round a wall that is between.
            let free = |cell: u32| !floor.parts(cell, [at, end]);
            free(walker.cell) && ground.line(walker.cell, at, to, free).is_some()
        })
    }
}
