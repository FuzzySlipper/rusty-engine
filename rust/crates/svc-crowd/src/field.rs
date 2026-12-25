//! How far every cell is from a goal, grown outwards from it only as far as
//! somebody asks and shared by all who go there.

use crate::ground::{Ground, Leap, NONE};
use crate::passage::Passages;

/// Cells whose values lie together; the ground puts near cells near.
const PAGE: usize = 256;
/// What a metre may cost at most, so that the queue stays short.
const DEAREST: f32 = 64.0;

#[derive(Debug, Clone)]
pub struct Field {
    pages: Vec<u32>,
    values: Vec<f32>,
    /// Cells to go on from, by their value in cell sizes, going round.
    queue: Vec<Vec<u32>>,
    /// The part of the queue that is next; all below it is settled.
    turn: usize,
    queued: usize,
    /// Grown along steps, as from a danger that comes, not against them.
    forward: bool,
    /// For those who take drops and jumps.
    leaps: bool,
    /// Whether its queue is long enough for dear ground.
    dear: bool,
}

/// What leads down a field.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Down {
    /// A step to a cell.
    Step(u32),
    /// The ground's leap of this number.
    Leap(u32),
}

impl Field {
    /// Grows from cells with the values they begin at.
    pub fn new(ground: &Ground, seeds: &[(u32, f32)], leaps: bool) -> Self {
        Self::with_dread(ground, seeds, false, leaps, 0.0)
    }

    /// One whose metres cost up to `dread` more for what lies near.
    fn with_dread(
        ground: &Ground,
        seeds: &[(u32, f32)],
        forward: bool,
        leaps: bool,
        dread: f32,
    ) -> Self {
        let leaps = leaps && ground.leaps();
        let dearest = if ground.dear() { DEAREST } else { 1.0 };
        let furthest = seeds.iter().map(|seed| seed.1).fold(0.0, f32::max);
        let longest = (std::f32::consts::SQRT_2 * ground.size() * (dearest + dread)
            + crate::passage::PRICE)
            .max(furthest)
            .max(if leaps { ground.longest_leap() } else { 0.0 });
        let mut field = Self {
            pages: vec![NONE; ground.len().div_ceil(PAGE)],
            values: Vec::new(),
            queue: vec![Vec::new(); (longest / ground.size()) as usize + 3],
            turn: 0,
            queued: 0,
            forward,
            leaps,
            dear: ground.dear(),
        };
        for (cell, value) in seeds {
            field.put(*cell, *value, ground.size());
        }
        field
    }

    fn put(&mut self, cell: u32, value: f32, size: f32) {
        let page = &mut self.pages[cell as usize / PAGE];
        if *page == NONE {
            *page = (self.values.len() / PAGE) as u32;
            self.values.resize(self.values.len() + PAGE, f32::INFINITY);
        }
        self.values[*page as usize * PAGE + cell as usize % PAGE] = value;
        let slot = ((value / size) as usize).max(self.turn);
        let slots = self.queue.len();
        self.queue[slot % slots].push(cell);
        self.queued += 1;
    }

    fn value(&self, cell: u32) -> f32 {
        match self.pages[cell as usize / PAGE] {
            NONE => f32::INFINITY,
            page => self.values[page as usize * PAGE + cell as usize % PAGE],
        }
    }

    /// The metres from a cell, infinite where none lead, or nothing while it
    /// has not grown so far.
    pub fn at(&self, cell: u32, ground: &Ground) -> Option<f32> {
        let value = self.value(cell);
        (value < self.turn as f32 * ground.size() || self.queued == 0).then_some(value)
    }

    /// The metres it has grown to.
    pub fn reach(&self, ground: &Ground) -> f32 {
        self.turn as f32 * ground.size()
    }

    /// Whether it can go on over a ground whose costs are others now: what it
    /// has grown so far still leads there, by a way that was the best.
    pub fn bears(&self, ground: &Ground) -> bool {
        self.dear || !ground.dear()
    }

    /// Whether it leads to all it can.
    pub fn done(&self) -> bool {
        self.queued == 0
    }

    /// Grows until the cells asked for are settled, up to `reach` metres and
    /// over about `most` cells. Says how many it went over.
    pub fn grow(
        &mut self,
        ground: &Ground,
        passages: &Passages,
        wanted: &[u32],
        reach: f32,
        most: usize,
    ) -> usize {
        self.grow_by(ground, passages, wanted, reach, most, |_| 0.0)
    }

    fn grow_by(
        &mut self,
        ground: &Ground,
        passages: &Passages,
        wanted: &[u32],
        reach: f32,
        most: usize,
        dread: impl Fn(u32) -> f32,
    ) -> usize {
        let (size, forward) = (ground.size(), self.forward);
        let mut over = 0;
        let mut wanted = wanted.iter();
        let mut next = wanted.next();
        while self.queued > 0 && over < most && self.turn as f32 * size <= reach {
            if !wanted.as_slice().is_empty() || next.is_some() {
                while next.is_some_and(|cell| self.at(*cell, ground).is_some()) {
                    next = wanted.next();
                }
                if next.is_none() {
                    break;
                }
            }
            let slot = self.turn % self.queue.len();
            let mut cells = std::mem::take(&mut self.queue[slot]);
            self.queued -= cells.len();
            self.turn += 1;
            for cell in cells.drain(..) {
                let value = self.value(cell);
                // Reached again by a shorter way since it was put here.
                if ((value / size) as usize) + 1 < self.turn {
                    continue;
                }
                over += 1;
                let dear = ground.cost(cell).min(DEAREST) + 2.0 * dread(cell);
                let mut reach = |way: usize, to: u32| {
                    let long = if way < 4 {
                        size
                    } else {
                        size * std::f32::consts::SQRT_2
                    };
                    let through = value
                        + long * 0.5 * (dear + ground.cost(to).min(DEAREST))
                        + passages.price(cell, to);
                    if through + 1e-4 < self.value(to) {
                        self.put(to, through, size);
                    }
                };
                for way in 0..8 {
                    let to = match forward {
                        true => ground.step(cell, way),
                        false => ground.back(cell, way),
                    };
                    if to != NONE {
                        reach(way, to);
                    }
                }
                if !forward {
                    ground
                        .besides(cell)
                        .for_each(|(way, from)| reach(way, from));
                }
                if !self.leaps {
                    continue;
                }
                let mut reach = |to: u32, far: f32| {
                    let through = value + far;
                    if through + 1e-4 < self.value(to) {
                        self.put(to, through, size);
                    }
                };
                if forward {
                    (ground.leaps_from(cell)).for_each(|(_, leap)| reach(leap.to, leap.far));
                } else {
                    (ground.leaps_to(cell)).for_each(|leap| reach(leap.from, leap.far));
                }
            }
            self.queue[slot] = cells;
        }
        over
    }

    /// The step from a cell that leads down the field the most, or the leap
    /// that does.
    pub fn down(&self, cell: u32, ground: &Ground, passages: &Passages) -> Option<Down> {
        let here = self.value(cell);
        if self.leaps {
            let mut best = (here + 0.01, None);
            for (index, leap) in ground.leaps_from(cell) {
                let through = self.value(leap.to) + leap.far;
                if through < best.0 {
                    best = (through, Some(Down::Leap(index)));
                }
            }
            if best.1.is_some() {
                return best.1;
            }
        }
        let mut best = (here, NONE);
        for way in 0..8 {
            let to = ground.step(cell, way);
            if to == NONE {
                continue;
            }
            let value = self.value(to);
            if value >= here {
                continue;
            }
            let long = if way < 4 {
                1.0
            } else {
                std::f32::consts::SQRT_2
            };
            let through = value + long * ground.size() * 0.5 + passages.price(to, cell);
            if best.1 == NONE || through < best.0 {
                best = (through, to);
            }
        }
        (best.1 != NONE).then_some(Down::Step(best.1))
    }
}

/// Ways to flee from a danger: to the nearest place it has far enough to come
/// to, rather not past it. Where there is none, away from it into a corner.
#[derive(Debug, Clone)]
pub struct Flight {
    danger: Field,
    away: Field,
}

/// What a metre right beside the danger costs more than one far from it.
const DREAD: f32 = 6.0;

impl Flight {
    /// Safe is who the danger has `distance` metres to, over drops and jumps
    /// if it `comes` over them; those who flee take them if they may.
    pub fn new(
        ground: &Ground,
        passages: &Passages,
        from: u32,
        distance: f32,
        leaps: bool,
        comes: bool,
    ) -> Self {
        let reach = distance + 4.0 * ground.size();
        let mut danger = Field::with_dread(ground, &[(from, 0.0)], true, comes, 0.0);
        danger.grow(ground, passages, &[], reach, usize::MAX);
        let mut seeds = Vec::new();
        for (page, at) in danger.pages.iter().enumerate() {
            if *at == NONE {
                continue;
            }
            for within in 0..PAGE {
                let value = danger.values[*at as usize * PAGE + within];
                if value.is_finite() {
                    let cell = (page * PAGE + within) as u32;
                    let short = (distance - value).max(0.0);
                    let corner = if short > 0.0 { distance * 3.0 } else { 0.0 };
                    seeds.push((cell, corner + short * 1.2));
                    if leaps && !comes {
                        // Down where it does not come is safe.
                        let beyond = |leap: &Leap| danger.value(leap.to) == f32::INFINITY;
                        let down = ground.leaps_from(cell).map(|(_, leap)| leap);
                        seeds.extend(down.filter(beyond).map(|leap| (leap.to, 0.0)));
                    }
                }
            }
        }
        let mut away = Field::with_dread(ground, &seeds, false, leaps, DREAD);
        away.grow_by(
            ground,
            passages,
            &[],
            f32::INFINITY,
            seeds.len() * 4,
            |cell| {
                let near = (1.0 - danger.value(cell) / distance).max(0.0);
                DREAD * 0.5 * near * near
            },
        );
        Self { danger, away }
    }

    /// Metres the danger has to come.
    pub fn danger(&self, cell: u32) -> f32 {
        self.danger.value(cell)
    }

    pub fn away(&self) -> &Field {
        &self.away
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::plans::{drawn, leaping, plan};

    #[test]
    fn a_field_grows_only_as_far_as_asked_and_goes_on_from_there() {
        let ground = plan(0.5, 200, 200, |x, z| x == 100 && z != 5);
        let passages = Passages::none(&ground);
        let cell = |x: f32, z: f32| ground.nearest([x, 0.0, z], 0.0, 1.0).unwrap();
        let mut field = Field::new(&ground, &[(cell(49.0, 90.0), 0.0)], false);
        let near = field.grow(
            &ground,
            &passages,
            &[cell(45.0, 90.0)],
            f32::INFINITY,
            usize::MAX,
        );
        assert!(near < 1_000, "{near}");
        assert!(field.at(cell(55.0, 90.0), &ground).is_none());
        field.grow(
            &ground,
            &passages,
            &[cell(55.0, 90.0)],
            f32::INFINITY,
            usize::MAX,
        );
        let through = field.at(cell(55.0, 90.0), &ground).unwrap();
        assert!((174.0..182.0).contains(&through), "{through}");
    }

    #[test]
    fn a_way_goes_round_dear_ground() {
        let ground = drawn(0.5, &["........", ".~~~~~~.", ".~~~~~~.", "........"]);
        let passages = Passages::none(&ground);
        let cell = |x: f32, z: f32| ground.nearest([x, 0.0, z], 0.0, 1.0).unwrap();
        let mut field = Field::new(&ground, &[(cell(3.75, 0.75), 0.0)], false);
        field.grow(&ground, &passages, &[], f32::INFINITY, usize::MAX);
        let mut at = cell(0.25, 0.75);
        while let Some(Down::Step(next)) = field.down(at, &ground, &passages) {
            at = next;
            assert_eq!(ground.cost(at), 1.0);
        }
        assert_eq!(at, cell(3.75, 0.75));
    }

    #[test]
    fn who_flees_leaves_a_corner_by_the_door() {
        // A room with its only door near the danger, a yard beyond.
        let ground = plan(0.5, 60, 60, |x, z| x == 20 && z != 12);
        let passages = Passages::none(&ground);
        let cell = |x: f32, z: f32| ground.nearest([x, 0.0, z], 0.0, 1.0).unwrap();
        let flight = Flight::new(&ground, &passages, cell(2.0, 20.0), 20.0, false, false);
        let mut at = cell(5.0, 12.0);
        for _ in 0..200 {
            match flight.away().down(at, &ground, &passages) {
                Some(Down::Step(next)) => at = next,
                _ => break,
            }
        }
        assert!(ground.middle(at)[0] > 10.0, "{:?}", ground.middle(at));
    }

    #[test]
    fn who_drops_takes_the_ledge_and_others_the_stairs() {
        // A terrace four levels up, with stairs at its far end.
        let ground = leaping(
            drawn(
                0.5,
                &["4444444444", "44444444#3", "########02", "0000000001"],
            ),
            2,
            false,
        );
        let passages = Passages::none(&ground);
        let cell = |x: f32, z: f32| ground.nearest([x, 0.0, z], 0.0, 9.0).unwrap();
        let (top, under) = (cell(0.25, 0.75), cell(0.25, 1.75));
        let far = |to: u32, from: u32, leaps: bool| {
            let mut field = Field::new(&ground, &[(to, 0.0)], leaps);
            field.grow(&ground, &passages, &[], f32::INFINITY, usize::MAX);
            (field.at(from, &ground).unwrap(), field)
        };
        let (round, field) = far(under, top, false);
        assert!(round > 9.0, "{round}");
        assert!(matches!(
            field.down(top, &ground, &passages),
            Some(Down::Step(_))
        ));
        let (over, field) = far(under, top, true);
        assert_eq!(over, 4.0);
        let Some(Down::Leap(leap)) = field.down(top, &ground, &passages) else {
            panic!("no leap");
        };
        assert_eq!(ground.leap(leap).to, under);
        // Nobody drops upwards.
        assert_eq!(far(top, under, true).0, far(top, under, false).0);
    }
}
