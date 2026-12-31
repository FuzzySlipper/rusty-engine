//! The cells walkers stand on, and moving over them.

use std::sync::Arc;

/// No cell.
pub const NONE: u32 = u32::MAX;

/// The eight ways to a neighbouring column, in the order edges are given in:
/// first those that share a side.
pub const WAYS: [(i32, i32); 8] = [
    (1, 0),
    (0, 1),
    (-1, 0),
    (0, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
    (1, -1),
];

/// How far beyond its middle one may stand in a cell towards a side that is
/// closed, in cells. The grid was derived for a body on the middles.
const LEAN: f32 = 0.25;

/// How far beside the way of a step one is still on it, in cells, and at least
/// in metres on one over a corner.
pub(crate) const BESIDE: f32 = 0.2;
const BESIDE_LEAST: f32 = 0.08;

/// Metres between two sides of a cell within which a line goes over their corner.
const AT_CORNER: f32 = 0.01;

/// Cells looked ahead for walls.
const FAR_WALL: u8 = 12;

/// The point nearest another that is clear of what stands in a cell, for who
/// comes there from a third, or is put there. All from the cell's middle.
pub type Clear<'a> = &'a dyn Fn(u32, Option<[f32; 2]>, [f32; 2]) -> [f32; 2];

/// One cell as given: its column, its level there, and the height of its floor.
#[derive(Debug, Clone, Copy)]
pub struct CellIn {
    pub at: [i32; 3],
    pub floor: f32,
    /// Where one stands in it, in metres from its middle: a step leads from
    /// there to where one stands in the next.
    pub stand: [f32; 2],
    /// What a metre over it costs, at least 1; infinite where it is closed.
    pub cost: f32,
    /// For each of [`WAYS`], how many levels up the neighbour lies that one
    /// may step to, if any.
    pub rises: [Option<i8>; 8],
}

/// A drop or a jump from one cell to another, as given.
#[derive(Debug, Clone, Copy)]
pub struct LeapIn {
    pub from: [i32; 3],
    pub to: [i32; 3],
    pub jump: bool,
    /// The metres of way it is worth going to walk round it instead, beside
    /// its own.
    pub cost: f32,
}

/// How bodies go through the air.
#[derive(Debug, Clone, Copy)]
pub struct Air {
    /// Metres a second, each second.
    pub gravity: f32,
    /// Metres a second a jump begins with.
    pub jump: f32,
}

impl Default for Air {
    fn default() -> Self {
        Self {
            gravity: 9.81,
            jump: 4.0,
        }
    }
}

/// A drop or a jump between two cells.
#[derive(Debug, Clone, Copy)]
pub struct Leap {
    pub from: u32,
    pub to: u32,
    pub jump: bool,
    /// The metres of way it counts for.
    pub far: f32,
}

/// The leaps of a ground: those of each cell lie together.
#[derive(Debug, Clone, Default)]
struct Leaps {
    air: Air,
    all: Vec<Leap>,
    /// The first leap from each cell, and the leaps by where they land.
    from: Vec<u32>,
    to: Vec<u32>,
    landing: Vec<u32>,
    longest: f32,
}

/// Steps and leaps of a ground that are closed between cells which are open:
/// what a thin door does that stands between two.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shut {
    /// From a cell, one of [`WAYS`], and the cell it leads to.
    steps: Vec<(u32, u8, u32)>,
    leaps: Vec<u32>,
}

/// Immutable geometry of a ground's cells, shared across views that leave out
/// different navigation areas.
#[derive(Debug, Default)]
struct Cells {
    size: f32,
    low: [i32; 2],
    span: [i32; 2],
    /// First cell and count of each column of the box.
    columns: Vec<(u32, u32)>,
    at: Vec<[i32; 3]>,
    floor: Vec<f32>,
    stand: Vec<[f32; 2]>,
    /// Given without steps over corners: it has them where both ways round one
    /// are open.
    square: bool,
}

/// Topology derived from which cells and steps are open, shared across views
/// whose open cells are the same.
#[derive(Debug, Clone, Default)]
struct Links {
    /// The cell one step on in each way, without the shut ones, and the one a
    /// step comes from.
    next: Vec<[u32; 8]>,
    back: Vec<[u32; 8]>,
    /// Steps to a cell from others of a column than `back` has: the cell, the
    /// way as in `back`, and from where, in order. On a stair a column has two
    /// cells where a tread is at the border of two levels, and both lead on to
    /// the next.
    besides: Vec<(u32, u8, u32)>,
    /// Steps to the last cell before a wall in each way, up to `FAR_WALL`.
    open: Vec<[u8; 8]>,
    /// Which cells steps join, either way.
    part: Vec<u32>,
    /// Which cells steps and leaps join, either way.
    leaps_part: Vec<u32>,
}

/// Walkable cells and the steps between them, for bodies of one size.
#[derive(Debug, Clone, Default)]
pub struct Ground {
    /// Where column 0, 0 begins and level 0 lies.
    origin: [f32; 3],
    cells: Arc<Cells>,
    cost: Vec<f32>,
    shut: Shut,
    links: Arc<Links>,
    dear: bool,
    leaps: Arc<Leaps>,
}

fn way_of(dx: i32, dz: i32) -> usize {
    match (dx, dz) {
        (1, 0) => 0,
        (0, 1) => 1,
        (-1, 0) => 2,
        (0, -1) => 3,
        (1, 1) => 4,
        (-1, 1) => 5,
        (-1, -1) => 6,
        _ => 7,
    }
}

impl Ground {
    /// Cells of `size` metres; column 0, 0 begins at 0, 0, 0.
    pub fn new(size: f32, mut cells: Vec<CellIn>) -> Self {
        // Blocks of 16 by 16 columns lie together, so that what is near is
        // near in memory; a column's cells lie side by side.
        cells.sort_unstable_by_key(|cell| {
            let [x, y, z] = cell.at;
            (x >> 4, z >> 4, x, z, y)
        });
        let count = cells.len();
        let low = [0, 2].map(|axis| cells.iter().map(|cell| cell.at[axis]).min().unwrap_or(0));
        let high = [0, 2].map(|axis| cells.iter().map(|cell| cell.at[axis]).max().unwrap_or(-1));
        let span = [high[0] - low[0] + 1, high[1] - low[1] + 1];
        let mut columns = vec![(0, 0); (span[0] as usize) * (span[1] as usize)];
        for (index, cell) in cells.iter().enumerate() {
            let slot = ((cell.at[0] - low[0]) as usize) * (span[1] as usize)
                + (cell.at[2] - low[1]) as usize;
            let column = &mut columns[slot];
            if column.1 == 0 {
                column.0 = index as u32;
            }
            column.1 += 1;
        }
        let geom = Arc::new(Cells {
            size,
            low,
            span,
            columns,
            at: cells.iter().map(|cell| cell.at).collect(),
            floor: cells.iter().map(|cell| cell.floor).collect(),
            stand: cells.iter().map(|cell| cell.stand).collect(),
            square: !(cells.iter()).any(|cell| cell.rises[4..].iter().any(Option::is_some)),
        });
        let mut ground = Self {
            origin: [0.0; 3],
            cells: geom,
            cost: vec![1.0; count],
            shut: Shut::default(),
            links: Arc::new(Links {
                next: vec![[NONE; 8]; count],
                back: vec![[NONE; 8]; count],
                besides: Vec::new(),
                open: vec![[0; 8]; count],
                part: vec![NONE; count],
                leaps_part: Vec::new(),
            }),
            dear: false,
            leaps: Arc::default(),
        };
        let mut next = vec![[NONE; 8]; count];
        for (index, cell) in cells.iter().enumerate() {
            let [x, y, z] = cell.at;
            for (way, rise) in cell.rises.iter().enumerate() {
                let Some(rise) = rise else { continue };
                let (dx, dz) = WAYS[way];
                let to = ground.cell_at(x + dx, y + i32::from(*rise), z + dz);
                if to != NONE {
                    next[index][way] = to;
                }
            }
        }
        Arc::make_mut(&mut ground.links).next = next;
        ground.price(cells.iter().map(|cell| cell.cost).collect());
        ground.settle();
        ground
    }

    /// With drops and jumps, for bodies that take them.
    pub fn with_leaps(mut self, air: Air, leaps: impl IntoIterator<Item = LeapIn>) -> Self {
        let cell = |[x, y, z]: [i32; 3]| self.cell_at(x, y, z);
        let size = self.cells.size;
        let mut all: Vec<Leap> = leaps
            .into_iter()
            .filter_map(|leap| {
                let (from, to) = (cell(leap.from), cell(leap.to));
                let across = |axis: usize| (leap.to[axis] - leap.from[axis]) as f32 * size;
                (from != NONE && to != NONE).then(|| Leap {
                    from,
                    to,
                    jump: leap.jump,
                    far: across(0).hypot(across(2)) + leap.cost.max(0.0),
                })
            })
            .collect();
        if all.is_empty() {
            return self;
        }
        all.sort_unstable_by_key(|leap| (leap.from, leap.to));
        let firsts = |of: &dyn Fn(&Leap) -> u32| {
            let mut first = vec![0u32; self.len() + 1];
            for leap in &all {
                first[of(leap) as usize + 1] += 1;
            }
            for cell in 1..first.len() {
                first[cell] += first[cell - 1];
            }
            first
        };
        let mut landing: Vec<u32> = (0..all.len() as u32).collect();
        landing.sort_by_key(|leap| all[*leap as usize].to);
        self.leaps = Arc::new(Leaps {
            air,
            from: firsts(&|leap| leap.from),
            to: firsts(&|leap| leap.to),
            landing,
            longest: all.iter().map(|leap| leap.far).fold(0.0, f32::max),
            all,
        });
        self.join();
        self
    }

    /// Whether it has any drop or jump.
    pub fn leaps(&self) -> bool {
        !self.leaps.all.is_empty()
    }

    pub fn leap(&self, index: u32) -> Leap {
        self.leaps.all[index as usize]
    }

    /// The most metres of way a leap counts for.
    pub fn longest_leap(&self) -> f32 {
        self.leaps.longest
    }

    pub fn air(&self) -> Air {
        self.leaps.air
    }

    fn may(&self, index: u32) -> bool {
        let leap = self.leap(index);
        !self.closed(leap.from)
            && !self.closed(leap.to)
            && self.shut.leaps.binary_search(&index).is_err()
    }

    /// The leaps from a cell to open ones.
    pub fn leaps_from(&self, cell: u32) -> impl Iterator<Item = (u32, Leap)> + '_ {
        let among = match self.leaps.from.get(cell as usize..cell as usize + 2) {
            Some(ends) => ends[0]..ends[1],
            None => 0..0,
        };
        among
            .filter(|index| self.may(*index))
            .map(|index| (index, self.leap(index)))
    }

    /// The leaps from open cells that land in one.
    pub fn leaps_to(&self, cell: u32) -> impl Iterator<Item = Leap> + '_ {
        let among = match self.leaps.to.get(cell as usize..cell as usize + 2) {
            Some(ends) => ends[0]..ends[1],
            None => 0..0,
        };
        among
            .map(|index| self.leaps.landing[index as usize])
            .filter(|index| self.may(*index))
            .map(|index| self.leap(index))
    }

    /// Puts the corner of column 0, 0 elsewhere.
    pub fn set_origin(&mut self, origin: [f32; 3]) {
        self.origin = origin;
    }

    pub fn origin(&self) -> [f32; 3] {
        self.origin
    }

    /// The steps and leaps from one cell to another that are to be closed; what
    /// is none is left out.
    pub fn shut(&self, ways: impl IntoIterator<Item = [[i32; 3]; 2]>) -> Shut {
        let mut shut = Shut::default();
        for [from, to] in ways {
            let cell = |[x, y, z]: [i32; 3]| self.cell_at(x, y, z);
            let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
            let (from, to) = (cell(from), cell(to));
            if from == NONE || to == NONE {
                continue;
            }
            if let Some(way) = WAYS.iter().position(|way| *way == (dx, dz)) {
                let step = (from, way as u8, to);
                if self.links.next[from as usize][way] == to || self.shut.steps.contains(&step) {
                    shut.steps.push(step);
                    continue;
                }
            }
            if let Some(ends) = self.leaps.from.get(from as usize..from as usize + 2) {
                shut.leaps
                    .extend((ends[0]..ends[1]).filter(|index| self.leap(*index).to == to));
            }
        }
        shut.steps.sort_unstable();
        shut.leaps.sort_unstable();
        shut
    }

    /// Whether this is what is closed and what each cell costs.
    pub fn has(&self, cost: &[f32], shut: &Shut) -> bool {
        self.shut == *shut && self.cost == cost
    }

    /// Whether each cell costs the same.
    pub(crate) fn same_costs(&self, cost: &[f32]) -> bool {
        self.cost == cost
    }

    /// Whether the same cells are open.
    pub(crate) fn same_open(&self, other: &Self) -> bool {
        self.cost.len() == other.cost.len()
            && self
                .cost
                .iter()
                .zip(&other.cost)
                .all(|(one, other)| one.is_infinite() == other.is_infinite())
    }

    /// Whether anything opened, in a cell or in one beside it, since the ground of
    /// the same cells it `was`: a wall that is gone may have reached into the cell.
    pub(crate) fn opened_about(&self, was: &Self, cell: u32) -> bool {
        let opened = |cell: u32| {
            let stood = was.stand(cell);
            was.closed(cell) && !self.closed(cell)
                || stood != [0.0; 2] && stood != self.stand(cell)
                || (0..WAYS.len()).any(|way| {
                    let to = self.step(cell, way);
                    to != NONE && to != was.step(cell, way)
                })
        };
        let [x, _, z] = self.cells.at[cell as usize];
        opened(cell) || (WAYS.iter()).any(|(dx, dz)| self.column(x + dx, z + dz).any(opened))
    }

    /// The same ground with other cell costs and the same shut steps. Says
    /// whether any cell opened or closed.
    pub(crate) fn with_costs(&self, cost: Vec<f32>) -> (Self, bool) {
        let mut ground = self.clone();
        let differs = |one: &f32, other: &f32| one.is_infinite() != other.is_infinite();
        let closed = (cost.iter().zip(&ground.cost)).any(|(one, was)| differs(one, was));
        ground.price(cost);
        if closed {
            ground.settle();
        }
        (ground, closed)
    }

    /// What a metre over each cell costs, in the order of [`Self::cells`],
    /// infinite for a closed one, and which steps are closed besides. Says
    /// whether others are closed now.
    pub fn set_costs(&mut self, cost: Vec<f32>, shut: Shut) -> bool {
        let differs = |one: &f32, other: &f32| one.is_infinite() != other.is_infinite();
        let cells = (cost.iter().zip(&self.cost)).any(|(one, was)| differs(one, was));
        let other = cells || self.shut != shut;
        self.price(cost);
        if other {
            let links = Arc::make_mut(&mut self.links);
            for (from, way, to) in std::mem::take(&mut self.shut).steps {
                links.next[from as usize][way as usize] = to;
            }
            for &(from, way, _) in &shut.steps {
                links.next[from as usize][way as usize] = NONE;
            }
            self.shut = shut;
            self.settle();
        }
        other
    }

    fn price(&mut self, cost: Vec<f32>) {
        self.dear = cost.iter().any(|cost| *cost > 1.0 && cost.is_finite());
        self.cost = cost;
    }

    /// Finds what follows from which cells are closed.
    fn settle(&mut self) {
        if self.cells.square {
            self.cut_corners();
            let links = Arc::make_mut(&mut self.links);
            for &(from, way, _) in &self.shut.steps {
                links.next[from as usize][way as usize] = NONE;
            }
        }
        let mut back = vec![[NONE; 8]; self.len()];
        let mut besides = Vec::new();
        for from in 0..self.len() {
            for way in 0..8 {
                let to = self.step(from as u32, way);
                if to != NONE {
                    let way = (way + 2) % 4 + way / 4 * 4;
                    let slot = &mut back[to as usize][way];
                    if *slot == NONE {
                        *slot = from as u32;
                    } else {
                        besides.push((to, way as u8, from as u32));
                    }
                }
            }
        }
        besides.sort_unstable();
        {
            let links = Arc::make_mut(&mut self.links);
            links.back = back;
            links.besides = besides;
        }
        self.join();
        self.look();
    }

    /// Steps over each corner that both ways round lead past, to one cell.
    /// Where a wall sitting at the corner pushed opposite standing places away
    /// from it, the two ways go round that wall while the straight corner cuts it.
    fn cut_corners(&mut self) {
        let away = |cell: u32, sx: i32, sz: i32| {
            let [x, z] = self.cells.stand[cell as usize];
            x * (sx as f32) + z * (sz as f32) < 0.0
        };
        let mut next = self.links.next.clone();
        for cell in 0..next.len() as u32 {
            for (way, &(dx, dz)) in WAYS.iter().enumerate().skip(4) {
                let (across, along) = (way_of(dx, 0), way_of(0, dz));
                let a = self.step(cell, across);
                let b = self.step(cell, along);
                let to = match (a, b) {
                    (NONE, _) | (_, NONE) => NONE,
                    (a, b) => {
                        let first = self.step(a, along);
                        if first != NONE
                            && first == self.step(b, across)
                            && !(away(cell, dx, dz) && away(first, -dx, -dz)
                                || away(a, -dx, dz) && away(b, dx, -dz))
                        {
                            first
                        } else {
                            NONE
                        }
                    }
                };
                next[cell as usize][way] = to;
            }
        }
        Arc::make_mut(&mut self.links).next = next;
    }

    /// Labels what steps join, and what steps and leaps do.
    fn join(&mut self) {
        let part = self.parts(false);
        let leaps_part = if self.leaps() {
            self.parts(true)
        } else {
            Vec::new()
        };
        let links = Arc::make_mut(&mut self.links);
        links.part = part;
        links.leaps_part = leaps_part;
    }

    fn parts(&self, leaps: bool) -> Vec<u32> {
        let mut part = vec![NONE; self.len()];
        let mut stack = Vec::new();
        for start in 0..self.len() as u32 {
            if part[start as usize] != NONE || self.closed(start) {
                continue;
            }
            part[start as usize] = start;
            stack.push(start);
            while let Some(cell) = stack.pop() {
                let mut join = |other: u32| {
                    if other != NONE && part[other as usize] == NONE {
                        part[other as usize] = start;
                        stack.push(other);
                    }
                };
                for way in 0..8 {
                    join(self.step(cell, way));
                    join(self.back(cell, way));
                }
                self.besides(cell).for_each(|(_, from)| join(from));
                if leaps {
                    self.leaps_from(cell).for_each(|(_, leap)| join(leap.to));
                    self.leaps_to(cell).for_each(|leap| join(leap.from));
                }
            }
        }
        part
    }

    /// Finds how far every cell is from a wall each way.
    fn look(&mut self) {
        const UNKNOWN: u8 = u8::MAX;
        let mut open = vec![[UNKNOWN; 8]; self.len()];
        let mut row = Vec::new();
        for way in 0..8 {
            for cell in 0..self.len() as u32 {
                // On to a wall or to one that is known, then back again.
                let mut at = cell;
                while at != NONE && open[at as usize][way] == UNKNOWN {
                    // Steps that lead in a ring come to no wall.
                    open[at as usize][way] = FAR_WALL;
                    row.push(at);
                    at = self.step(at, way);
                }
                let mut steps = match at {
                    NONE => 0,
                    at => (open[at as usize][way] + 1).min(FAR_WALL),
                };
                while let Some(at) = row.pop() {
                    open[at as usize][way] = steps;
                    steps = (steps + 1).min(FAR_WALL);
                }
            }
        }
        Arc::make_mut(&mut self.links).open = open;
    }

    pub fn len(&self) -> usize {
        self.cells.at.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.at.is_empty()
    }

    /// Metres along a cell's side.
    pub fn size(&self) -> f32 {
        self.cells.size
    }

    /// The columns and levels of the cells, in their own order.
    pub fn cells(&self) -> &[[i32; 3]] {
        &self.cells.at
    }

    fn slot(&self, x: i32, z: i32) -> Option<usize> {
        let (across, along) = (x - self.cells.low[0], z - self.cells.low[1]);
        (across >= 0 && along >= 0 && across < self.cells.span[0] && along < self.cells.span[1])
            .then(|| (across as usize) * (self.cells.span[1] as usize) + along as usize)
    }

    fn column(&self, x: i32, z: i32) -> std::ops::Range<u32> {
        self.slot(x, z).map_or(0..0, |slot| {
            let (first, count) = self.cells.columns[slot];
            first..first + count
        })
    }

    /// The cell of a column at a level.
    pub fn cell_at(&self, x: i32, y: i32, z: i32) -> u32 {
        self.column(x, z)
            .find(|cell| self.cells.at[*cell as usize][1] == y)
            .unwrap_or(NONE)
    }

    /// The cells of the columns from one to another, both with them.
    pub fn within_columns(&self, low: [i64; 2], high: [i64; 2]) -> impl Iterator<Item = u32> + '_ {
        let ends = |axis: usize| {
            let (first, count) = (
                i64::from(self.cells.low[axis]),
                i64::from(self.cells.span[axis]),
            );
            low[axis].max(first)..=high[axis].min(first + count - 1)
        };
        let rows = ends(1);
        ends(0).flat_map(move |x| (rows.clone()).flat_map(move |z| self.column(x as i32, z as i32)))
    }

    pub fn closed(&self, cell: u32) -> bool {
        self.cost[cell as usize].is_infinite()
    }

    pub fn cost(&self, cell: u32) -> f32 {
        self.cost[cell as usize]
    }

    /// Whether any open cell costs more than another.
    pub fn dear(&self) -> bool {
        self.dear
    }

    /// The cell a step in one of [`WAYS`] leads to, if it is open.
    pub fn step(&self, cell: u32, way: usize) -> u32 {
        let to = self.links.next[cell as usize][way];
        if to == NONE || self.closed(to) {
            NONE
        } else {
            to
        }
    }

    /// The cell from which a step the way opposite to `way` leads here, and
    /// [`Self::besides`] any others.
    pub fn back(&self, cell: u32, way: usize) -> u32 {
        self.links.back[cell as usize][way]
    }

    /// The other cells from which a step leads here, each with the way back.
    pub fn besides(&self, cell: u32) -> impl Iterator<Item = (usize, u32)> + '_ {
        let start = match self.links.besides.is_empty() {
            true => 0,
            false => self.links.besides.partition_point(|step| step.0 < cell),
        };
        let steps = self.links.besides[start..].iter();
        let steps = steps.take_while(move |step| step.0 == cell);
        steps.map(|(_, way, from)| (*way as usize, *from))
    }

    /// Whether any chain of steps, and of leaps if it may, joins two cells,
    /// whichever way it leads.
    pub fn joined(&self, a: u32, b: u32, leaps: bool) -> bool {
        let part = if leaps && self.leaps() {
            &self.links.leaps_part
        } else {
            &self.links.part
        };
        part[a as usize] == part[b as usize]
    }

    pub fn part(&self, cell: u32) -> u32 {
        self.links.part[cell as usize]
    }

    /// The middle of a cell, on its floor.
    pub fn middle(&self, cell: u32) -> [f32; 3] {
        let [x, _, z] = self.cells.at[cell as usize];
        let along = |axis: usize, at: i32| self.origin[axis] + (at as f32 + 0.5) * self.cells.size;
        [
            along(0, x),
            self.origin[1] + self.cells.floor[cell as usize],
            along(2, z),
        ]
    }

    /// Where one stands in a cell, from its middle.
    pub fn stand(&self, cell: u32) -> [f32; 2] {
        self.cells.stand[cell as usize]
    }

    /// The columns between two cells, along x and z.
    pub fn apart(&self, a: u32, b: u32) -> [u32; 2] {
        let (a, b) = (self.cells.at[a as usize], self.cells.at[b as usize]);
        [a[0].abs_diff(b[0]), a[2].abs_diff(b[2])]
    }

    /// The open cell nearest a point: the least away across within `reach`
    /// metres, then in height within `tall`.
    pub fn nearest(&self, point: [f32; 3], reach: f32, tall: f32) -> Option<u32> {
        let size = self.cells.size;
        let column = |axis: usize| ((point[axis] - self.origin[axis]) / size).floor() as i32;
        let (x, z) = (column(0), column(2));
        let ring = (reach / size).ceil() as i32;
        let mut best: Option<(f32, f32, u32)> = None;
        for round in 0..=ring {
            // Whatever lies in a further ring is at least this far off.
            let least = (round - 1).max(0) as f32 * size;
            if best.is_some_and(|(across, _, _)| across < least) {
                break;
            }
            for dx in -round..=round {
                let edge = dx.abs() == round;
                let mut dz = -round;
                while dz <= round {
                    for cell in self.column(x + dx, z + dz) {
                        if self.closed(cell) {
                            continue;
                        }
                        let [mx, floor, mz] = self.middle(cell);
                        let half = size * 0.5;
                        let off = |at: f32, middle: f32| ((at - middle).abs() - half).max(0.0);
                        let across = off(point[0], mx).hypot(off(point[2], mz));
                        let rise = (point[1] - floor).abs();
                        if across <= reach
                            && rise <= tall
                            && best.is_none_or(|(a, r, _)| (across, rise) < (a, r))
                        {
                            best = Some((across, rise, cell));
                        }
                    }
                    dz += if edge || round == 0 { 1 } else { 2 * round };
                }
            }
        }
        best.map(|(_, _, cell)| cell)
    }

    /// Where from a cell's middle one may stand, in cells, nearest to a point:
    /// over the side towards an open neighbour, a little past the middle towards
    /// a wall, or on the way of a step.
    fn held(&self, cell: u32, x: f32, z: f32) -> (f32, f32) {
        let within = self.within_sides(cell, x, z);
        if within == (x, z) {
            return within;
        }
        let off = |at: [f32; 2]| (at[0] - x).hypot(at[1] - z);
        let ways = (0..8).filter_map(|way| self.on_way(cell, way, [x, z], true));
        let [x, z] = (ways.map(|(_, at)| at)).fold(within.into(), |best, at| {
            if off(at) < off(best) {
                at
            } else {
                best
            }
        });
        (x, z)
    }

    /// Whether a step over a corner goes past a side that a wall closes. Between
    /// open sides it goes over one of those.
    fn past_a_side(&self, cell: u32, to: u32, way: usize) -> bool {
        let (dx, dz) = WAYS[way];
        let shut = |cell: u32, dx: i32, dz: i32| self.step(cell, way_of(dx, dz)) == NONE;
        shut(cell, dx, 0) || shut(cell, 0, dz) || shut(to, -dx, 0) || shut(to, 0, -dz)
    }

    /// The cell a step leads to, or comes from if that counts, and the point on
    /// that way nearest `at`, from the cell's middle in cells. Where walls are
    /// near, one may stand far from the middle, and a step may lead over a corner
    /// past a wall that closes a side: what is known to be clear there is the way
    /// itself, from where one stands to where one stands in the next.
    fn on_way(&self, cell: u32, way: usize, at: [f32; 2], back: bool) -> Option<(u32, [f32; 2])> {
        let mut to = self.step(cell, way);
        if to == NONE && back {
            to = self.back(cell, way);
        }
        if to == NONE || self.closed(to) || way >= 4 && !self.past_a_side(cell, to, way) {
            return None;
        }
        let (dx, dz) = WAYS[way];
        let size = self.cells.size;
        let [from, there] = [cell, to].map(|cell| self.stand(cell).map(|off| off / size));
        let along = [
            dx as f32 + there[0] - from[0],
            dz as f32 + there[1] - from[1],
        ];
        let off = [at[0] - from[0], at[1] - from[1]];
        let long = (along[0] * along[0] + along[1] * along[1]).max(1e-6);
        let share = ((off[0] * along[0] + off[1] * along[1]) / long).clamp(0.0, 1.0);
        let on = [0, 1].map(|axis| from[axis] + along[axis] * share);
        let far = (at[0] - on[0]).hypot(at[1] - on[1]);
        let least = if way < 4 { 0.0 } else { BESIDE_LEAST };
        let beside = BESIDE.max(least / size);
        if far <= beside {
            return Some((to, at));
        }
        let near = [0, 1].map(|axis| on[axis] + (at[axis] - on[axis]) * (beside / far));
        Some((to, near))
    }

    /// The step over a corner that one takes who comes over a side of a cell at
    /// `at`, where the cell beside does not lead there: the columns on, and the
    /// cell.
    fn past_corner(&self, cell: u32, at: [f32; 2], [ox, oz]: [i32; 2]) -> Option<([i32; 2], u32)> {
        (4..8).find_map(|way| {
            let (dx, dz) = WAYS[way];
            let (side, on) = match (ox == dx, oz == dz) {
                (true, false) if oz == 0 => (way_of(dx, 0), way_of(0, dz)),
                (false, true) if ox == 0 => (way_of(0, dz), way_of(dx, 0)),
                _ => return None,
            };
            let to = self.step(cell, way);
            let beside = self.step(cell, side);
            if to == NONE || beside != NONE && self.step(beside, on) == to {
                return None;
            }
            let on = self.on_way(cell, way, at, false);
            on.filter(|(_, near)| *near == at)
                .map(|(to, _)| ([dx, dz], to))
        })
    }

    /// Whether one who goes on a straight line from a point beyond a closed side of
    /// its cell to one on the edge of it stays on a way over that corner, both from
    /// the middle of the cell.
    pub(crate) fn comes_in(&self, cell: u32, line: [[f32; 2]; 2]) -> bool {
        let line = line.map(|at| at.map(|along| along / self.cells.size));
        let beyond = |axis: usize| {
            let off = line[0][axis];
            let side = if axis == 0 {
                (off.signum() as i32, 0)
            } else {
                (0, off.signum() as i32)
            };
            off.abs() > 0.501 && self.step(cell, way_of(side.0, side.1)) == NONE
        };
        !(beyond(0) || beyond(1))
            || (0..WAYS.len()).any(|way| {
                let on = |at| {
                    self.on_way(cell, way, at, true)
                        .is_some_and(|(_, near)| near == at)
                };
                line.into_iter().all(on)
            })
    }

    fn within_sides(&self, cell: u32, x: f32, z: f32) -> (f32, f32) {
        let open = |way: usize| self.step(cell, way) != NONE;
        let limit = |along: f32, up: usize, down: usize| {
            along.clamp(
                if open(down) { -0.5 } else { -LEAN },
                if open(up) { 0.5 } else { LEAN },
            )
        };
        let (mut x, mut z) = (limit(x, 0, 2), limit(z, 1, 3));
        // The corner of a wall between two open sides is cut off, so that who
        // walks against it slides round it.
        let over = [x.abs() - LEAN, z.abs() - LEAN];
        let deep = over[0] + over[1] - (0.5 - LEAN);
        if over[0] > 0.0 && over[1] > 0.0 && deep > 0.0 {
            let corner = way_of(x.signum() as i32, z.signum() as i32);
            if !open(corner) {
                let less = (deep * 0.5).min(over[0]).min(over[1]);
                x -= x.signum() * (deep - less).min(over[0]).max(less);
                z -= z.signum() * less;
            }
        }
        (x, z)
    }

    /// Where one may stand in a cell that is to be at `x`, `z` from its middle,
    /// in cells, and is no further than `clear` lets it. Says also over which
    /// sides that would hold it off.
    fn rests(
        &self,
        cell: u32,
        from: Option<[f32; 2]>,
        [x, z]: [f32; 2],
        clear: Clear,
    ) -> ([f32; 2], [i32; 2]) {
        let size = self.cells.size;
        let held = self.held(cell, x, z);
        let mut at = [held.0 * size, held.1 * size];
        if let Some(from) = from {
            // Who came in where the cell itself would not let it stand comes back
            // to where it may step by step.
            let step = (x * size - from[0]).hypot(z * size - from[1]);
            let far = (at[0] - from[0]).hypot(at[1] - from[1]);
            if far > step {
                at = [0, 1].map(|axis| from[axis] + (at[axis] - from[axis]) * (step / far));
            }
        }
        let off = clear(cell, from, at);
        if off == at {
            return (at, [0; 2]);
        }
        // Clear of the wall itself, however near that side of the cell is.
        let half = size * 0.5;
        let halves = at.map(|at| half.max(at.abs()));
        let over = [0, 1].map(|axis| match off[axis].abs() > halves[axis] {
            true => off[axis].signum() as i32,
            false => 0,
        });
        let at = [0, 1].map(|axis| off[axis].clamp(-halves[axis], halves[axis]));
        (at, over)
    }

    /// The point nearest another at which one may stand in a cell. `clear` says
    /// it for a cell and a point from its middle, in metres.
    pub fn within(&self, cell: u32, point: [f32; 2], clear: Clear) -> [f32; 2] {
        let [mx, _, mz] = self.middle(cell);
        let along = |at: f32, middle: f32| (at - middle) / self.cells.size;
        let to = [along(point[0], mx), along(point[1], mz)];
        let ([x, z], _) = self.rests(cell, None, to, clear);
        [mx + x, mz + z]
    }

    /// Goes from a point in a cell towards another, along walls where they
    /// are in the way. Says the cell and the point it comes to.
    pub fn go(&self, mut cell: u32, from: [f32; 2], to: [f32; 2], clear: Clear) -> (u32, [f32; 2]) {
        let size = self.cells.size;
        let (dx, dz) = (to[0] - from[0], to[1] - from[1]);
        let steps = ((dx.abs().max(dz.abs())) / (size * 0.45)).ceil().max(1.0);
        let mut at = from;
        for _ in 0..steps as u32 {
            let [mx, _, mz] = self.middle(cell);
            let (x, z) = (
                (at[0] + dx / steps - mx) / size,
                (at[1] + dz / steps - mz) / size,
            );
            let over = |along: f32, way: f32| {
                i32::from(along > 0.5 && way > 0.0) - i32::from(along < -0.5 && way < 0.0)
            };
            let (mut ox, mut oz) = (over(x, dx), over(z, dz));
            if (ox, oz) != (0, 0) {
                let mut to = self.step(cell, way_of(ox, oz));
                // Who is on that way and comes back stays in the cell it is in.
                let on = |(on, _): &([i32; 2], u32)| dx * on[0] as f32 + dz * on[1] as f32 >= 0.0;
                let past = self.past_corner(cell, [x, z], [ox, oz]);
                if let Some((on, past)) = past.filter(on) {
                    ([ox, oz], to) = (on, past);
                }
                if to == NONE && ox != 0 && oz != 0 {
                    // Not round the corner: along one side of it.
                    to = self.step(cell, way_of(ox, 0));
                    if to != NONE {
                        oz = 0;
                    } else {
                        to = self.step(cell, way_of(0, oz));
                        ox = 0;
                    }
                }
                if to != NONE {
                    cell = to;
                } else {
                    (ox, oz) = (0, 0);
                }
            }
            let [mx, _, mz] = self.middle(cell);
            let from = [at[0] - mx, at[1] - mz];
            let to = [x - ox as f32, z - oz as f32];
            let ([x, z], [ox, oz]) = self.rests(cell, Some(from), to, clear);
            at = [mx + x, mz + z];
            // A wall holds it off over an open side: it goes on from there.
            if (ox, oz) != (0, 0) {
                let to = self.step(cell, way_of(ox, oz));
                // Who is on a way over a corner may be past the other side.
                let there = [x - ox as f32 * size, z - oz as f32 * size];
                if to != NONE && there.iter().all(|at| at.abs() <= size * 0.501) {
                    cell = to;
                }
            }
        }
        (cell, at)
    }

    /// Follows the straight line from a point in a cell to another point over
    /// cells that steps join, showing each to `visit`, which may end it. The
    /// cell it ends in, if it came there.
    pub fn line(
        &self,
        mut cell: u32,
        from: [f32; 2],
        to: [f32; 2],
        mut visit: impl FnMut(u32) -> bool,
    ) -> Option<u32> {
        let size = self.cells.size;
        let [from, to] = [from, to].map(|at| [at[0] - self.origin[0], at[1] - self.origin[2]]);
        let way = [to[0] - from[0], to[1] - from[1]];
        let sign = way.map(|along| if along > 0.0 { 1 } else { -1 });
        let [x, _, z] = self.cells.at[cell as usize];
        let mut column = [x, z];
        let end = [(to[0] / size).floor() as i32, (to[1] / size).floor() as i32];
        // The share of the line at which it crosses into the next column.
        let cross = |axis: usize, column: i32| {
            if way[axis] == 0.0 {
                f32::INFINITY
            } else {
                ((column + i32::from(sign[axis] > 0)) as f32 * size - from[axis]) / way[axis]
            }
        };
        let mut share = [cross(0, column[0]), cross(1, column[1])];
        let most = (end[0] - x).unsigned_abs() + (end[1] - z).unsigned_abs();
        // Close by a corner the line may go over it.
        let close = 0.1 / most.max(1) as f32;
        for _ in 0..=most {
            let axis = usize::from(share[1] < share[0]);
            if column == end || share[axis] > 1.0 {
                return Some(cell);
            }
            let other = 1 - axis;
            let mut next = NONE;
            if share[other] - share[axis] < close && share[other] <= 1.0 {
                next = self.step(cell, way_of(sign[0], sign[1]));
                // Unless it goes over the very corner, it goes through a bit of the
                // cell between, which has to lead on.
                let one = |axis: usize| match axis {
                    0 => way_of(sign[0], 0),
                    _ => way_of(0, sign[1]),
                };
                let between = self.step(cell, one(axis));
                let on = between != NONE && self.step(between, one(other)) != NONE;
                let far = (share[other] - share[axis]) * way[0].hypot(way[1]);
                if between != NONE && !on && far > AT_CORNER {
                    next = NONE;
                }
            }
            if next == NONE && self.step(cell, way_of(sign[0], sign[1])) != NONE {
                let over = |share: f32| {
                    [0, 1].map(|at| {
                        let at = from[at] + way[at] * share - (column[at] as f32 + 0.5) * size;
                        at / size
                    })
                };
                let mut side = [0, 0];
                side[axis] = sign[axis];
                let past = self.past_corner(cell, over(share[axis]), side);
                // Past the corner it has to stay on that way.
                let on = over(share[other].min(1.0));
                let stays = || {
                    let on_way = self.on_way(cell, way_of(sign[0], sign[1]), on, false);
                    on_way.is_some_and(|(_, near)| near == on)
                };
                next = past
                    .filter(|(on, _)| *on == sign && stays())
                    .map_or(NONE, |(_, to)| to);
            }
            if next != NONE {
                column[other] += sign[other];
                share[other] = cross(other, column[other]);
            }
            if next == NONE {
                let (dx, dz) = if axis == 0 {
                    (sign[0], 0)
                } else {
                    (0, sign[1])
                };
                next = self.step(cell, way_of(dx, dz));
            }
            if next == NONE || !visit(next) {
                return None;
            }
            cell = next;
            column[axis] += sign[axis];
            share[axis] = cross(axis, column[axis]);
        }
        Some(cell)
    }

    /// The floor under a point in a cell: even between the middles of cells
    /// that steps join.
    pub fn floor(&self, cell: u32, at: [f32; 2]) -> f32 {
        let [mx, own, mz] = self.middle(cell);
        let (x, z) = (
            (at[0] - mx) / self.cells.size,
            (at[1] - mz) / self.cells.size,
        );
        let (sx, sz) = (if x < 0.0 { -1 } else { 1 }, if z < 0.0 { -1 } else { 1 });
        let beside = |dx: i32, dz: i32| {
            let to = self.links.next[cell as usize][way_of(dx, dz)];
            (to != NONE).then(|| self.origin[1] + self.cells.floor[to as usize])
        };
        let (x, z) = (x.abs().min(1.0), z.abs().min(1.0));
        let across = beside(sx, 0).unwrap_or(own);
        let along = beside(0, sz).unwrap_or(own);
        let corner = beside(sx, sz).unwrap_or(across + along - own);
        own * (1.0 - x) * (1.0 - z)
            + across * x * (1.0 - z)
            + along * (1.0 - x) * z
            + corner * x * z
    }

    /// Metres from a cell's middle to the wall in each eighth of a turn, from
    /// +x towards +z; what is further than it looks ahead is infinite.
    pub fn walls(&self, cell: u32) -> [f32; 8] {
        [0, 4, 1, 5, 2, 6, 3, 7].map(|way| self.wall_in(cell, way))
    }

    /// The metres in one of [`WAYS`].
    fn wall_in(&self, cell: u32, way: usize) -> f32 {
        let steps = self.links.open[cell as usize][way];
        if steps >= FAR_WALL {
            return f32::INFINITY;
        }
        let long = if way < 4 {
            1.0
        } else {
            std::f32::consts::SQRT_2
        };
        (f32::from(steps) + LEAN) * self.cells.size * long
    }

    /// The least room across a cell, from wall to wall over middles.
    pub fn width(&self, cell: u32) -> f32 {
        let open = &self.links.open[cell as usize];
        f32::from((open[0] + open[2]).min(open[1] + open[3])) * self.cells.size
    }
}

#[cfg(test)]
pub(crate) mod plans {
    use super::*;

    /// Ground from a drawing: rows go along z, letters along x. `#` is a wall,
    /// `~` costs five times as much, digits are floors that many levels up;
    /// a step goes up or down one level of 0.25 m.
    pub(crate) fn drawn(size: f32, rows: &[&str]) -> Ground {
        let level = |x: i32, z: i32| -> Option<i32> {
            let letter = *rows
                .get(usize::try_from(z).ok()?)?
                .as_bytes()
                .get(usize::try_from(x).ok()?)?;
            match letter {
                b'#' => None,
                b'0'..=b'9' => Some(i32::from(letter - b'0')),
                _ => Some(0),
            }
        };
        let mut cells = Vec::new();
        for z in 0..rows.len() as i32 {
            for x in 0..rows[z as usize].len() as i32 {
                let Some(y) = level(x, z) else { continue };
                let rises = std::array::from_fn(|way| {
                    let (dx, dz) = WAYS[way];
                    let to = level(x + dx, z + dz)?;
                    // Never over the corner of a wall.
                    level(x + dx, z)?;
                    level(x, z + dz)?;
                    ((to - y).abs() <= 1).then_some((to - y) as i8)
                });
                cells.push(CellIn {
                    at: [x, y, z],
                    floor: y as f32 * 0.25,
                    stand: [0.0; 2],
                    cost: if rows[z as usize].as_bytes()[x as usize] == b'~' {
                        5.0
                    } else {
                        1.0
                    },
                    rises,
                });
            }
        }
        Ground::new(size, cells)
    }

    /// Leaps from every cell along x and z over at most `across` columns: down
    /// what is more than one level lower, and with `jumps` up to three levels
    /// up and over walls.
    pub(crate) fn leaping(ground: Ground, across: i32, jumps: bool) -> Ground {
        let mut leaps = Vec::new();
        for [x, y, z] in ground.cells() {
            for (dx, dz) in &WAYS[..4] {
                for far in 1..=across {
                    let (tx, tz) = (x + dx * far, z + dz * far);
                    let Some(to) = ground.column(tx, tz).next() else {
                        continue;
                    };
                    let level = ground.cells()[to as usize][1];
                    let up = level - y;
                    let jump = up > -2;
                    if jump && !(jumps && up <= 3 && (up > 1 || far > 1)) {
                        break;
                    }
                    leaps.push(LeapIn {
                        from: [*x, *y, *z],
                        to: [tx, level, tz],
                        jump,
                        cost: if jump { 1.0 } else { 1.0 - up as f32 * 0.5 },
                    });
                    break;
                }
            }
        }
        ground.with_leaps(Air::default(), leaps)
    }

    /// `width` by `depth` cells, those `solid` says walls.
    pub(crate) fn plan(
        size: f32,
        width: i32,
        depth: i32,
        solid: impl Fn(i32, i32) -> bool,
    ) -> Ground {
        planned(size, [width, depth], true, solid)
    }

    /// The same, with steps over corners or without.
    pub(crate) fn planned(
        size: f32,
        [width, depth]: [i32; 2],
        corners: bool,
        solid: impl Fn(i32, i32) -> bool,
    ) -> Ground {
        let open = |x: i32, z: i32| x >= 0 && z >= 0 && x < width && z < depth && !solid(x, z);
        let mut cells = Vec::new();
        for x in 0..width {
            for z in 0..depth {
                if open(x, z) {
                    cells.push(CellIn {
                        at: [x, 0, z],
                        floor: 0.0,
                        stand: [0.0; 2],
                        cost: 1.0,
                        rises: std::array::from_fn(|way| {
                            let (dx, dz) = WAYS[way];
                            let open = open(x + dx, z + dz) && open(x + dx, z) && open(x, z + dz);
                            (open && (corners || way < 4)).then_some(0)
                        }),
                    });
                }
            }
        }
        Ground::new(size, cells)
    }

    /// Two storeys of `width` by `depth` quarter-metre cells, the upper eight
    /// levels up. It has a hole of `wide` by eight cells from row `foot` on, with
    /// a stair in it that comes down towards row 0.
    pub(crate) fn storeys(width: i32, depth: i32, wide: i32, foot: i32) -> Ground {
        const LEVELS: i32 = 8;
        let floor = |x: i32, z: i32, upper: bool| -> Option<i32> {
            if !(0..width).contains(&x) || !(0..depth).contains(&z) {
                return None;
            }
            if x < wide && (foot..foot + LEVELS).contains(&z) {
                return (!upper).then_some(z - foot + 1);
            }
            Some(if upper { LEVELS } else { 0 })
        };
        let joins = |y: i32, x: i32, z: i32| {
            let floors = [floor(x, z, false), floor(x, z, true)];
            let near = floors.into_iter().flatten().find(|to| (to - y).abs() <= 1);
            near.map(|to| (to - y) as i8)
        };
        let mut cells = Vec::new();
        for (x, z) in (0..width).flat_map(|x| (0..depth).map(move |z| (x, z))) {
            for y in [false, true]
                .into_iter()
                .filter_map(|upper| floor(x, z, upper))
            {
                cells.push(CellIn {
                    at: [x, y, z],
                    floor: y as f32 * 0.25,
                    stand: [0.0; 2],
                    cost: 1.0,
                    rises: std::array::from_fn(|way| {
                        let (dx, dz) = WAYS[way];
                        joins(y, x + dx, z)?;
                        joins(y, x, z + dz)?;
                        joins(y, x + dx, z + dz)
                    }),
                });
            }
        }
        Ground::new(0.25, cells)
    }
}

#[cfg(test)]
mod tests {
    use super::{plans::drawn, *};

    fn cell(ground: &Ground, x: f32, z: f32) -> u32 {
        ground.nearest([x, 0.0, z], 0.0, 10.0).unwrap()
    }

    #[test]
    fn nobody_goes_through_a_wall_or_round_its_corner() {
        let ground = drawn(0.5, &["......", "..##..", "..##..", "......"]);
        let from = [0.75, 0.75];
        let (at, point) = ground.go(
            cell(&ground, 0.75, 0.75),
            from,
            [2.75, 0.75],
            &|_, _, at| at,
        );
        assert_eq!(at, cell(&ground, 0.75, 0.75));
        assert!(point[0] <= 0.75 + 0.25 * 0.5 + 1e-5, "{point:?}");
        // Along the wall it slides on.
        let (_, point) = ground.go(at, from, [1.25, 1.75], &|_, _, at| at);
        assert!(point[1] > 1.5, "{point:?}");
        assert!(ground.line(at, from, [2.75, 0.75], |_| true).is_none());
        assert!(ground.line(at, from, [0.75, 1.9], |_| true).is_some());
    }

    #[test]
    fn stairs_rise_evenly_and_a_ledge_does_not_join() {
        let ground = drawn(0.5, &["01234", "0####", "00009"]);
        let start = cell(&ground, 0.25, 0.25);
        let (top, point) = ground.go(start, [0.25, 0.25], [2.25, 0.25], &|_, _, at| at);
        assert_eq!(ground.floor(top, point), 1.0);
        let (half, point) = ground.go(start, [0.25, 0.25], [1.0, 0.25], &|_, _, at| at);
        assert!((ground.floor(half, point) - 0.375).abs() < 1e-3);
        assert!(!ground.joined(start, cell(&ground, 2.25, 1.25), false));
    }

    #[test]
    fn a_doorway_is_as_wide_as_its_middles_are_apart() {
        let ground = drawn(
            0.25,
            &["........", "........", "###...##", "........", "........"],
        );
        assert_eq!(ground.width(cell(&ground, 1.0, 0.6)), 0.5);
        assert!(ground.width(cell(&ground, 1.0, 0.1)) > 0.9);
    }

    #[test]
    fn a_corner_whose_standing_places_shift_away_from_it_gets_no_diagonal_step() {
        // Four open 1 m cells around (1, 1) with cardinal steps only: their standing
        // places are pushed away from the shared corner by a wall sitting on it.
        let mut cells = Vec::new();
        for x in 0..2 {
            for z in 0..2 {
                let stand = [
                    if x == 0 { -0.375 } else { 0.375 },
                    if z == 0 { -0.25 } else { 0.25 },
                ];
                let rises = std::array::from_fn(|way| {
                    let (dx, dz) = WAYS[way];
                    let (nx, nz) = (x + dx, z + dz);
                    (way < 4 && (0..2).contains(&nx) && (0..2).contains(&nz)).then_some(0)
                });
                cells.push(CellIn {
                    at: [x, 0, z],
                    floor: 0.0,
                    stand,
                    cost: 1.0,
                    rises,
                });
            }
        }
        let ground = Ground::new(1.0, cells);
        let sw = ground.cell_at(0, 0, 0);
        let ne = ground.cell_at(1, 0, 1);
        assert_eq!(ground.step(sw, way_of(1, 1)), NONE);
        assert_eq!(ground.step(ne, way_of(-1, -1)), NONE);
        // The cardinal steps round the wall stay open.
        assert_ne!(ground.step(sw, way_of(1, 0)), NONE);
        assert_ne!(ground.step(sw, way_of(0, 1)), NONE);

        // An external wall shifts all four standing places in the same direction,
        // never pushing opposite corners apart, so the diagonal step stays open.
        let mut outside = Vec::new();
        for x in 0..2 {
            for z in 0..2 {
                let rises = std::array::from_fn(|way| {
                    let (dx, dz) = WAYS[way];
                    let (nx, nz) = (x + dx, z + dz);
                    (way < 4 && (0..2).contains(&nx) && (0..2).contains(&nz)).then_some(0)
                });
                outside.push(CellIn {
                    at: [x, 0, z],
                    floor: 0.0,
                    stand: [-0.25, -0.25],
                    cost: 1.0,
                    rises,
                });
            }
        }
        let open = Ground::new(1.0, outside);
        let sw = open.cell_at(0, 0, 0);
        let ne = open.cell_at(1, 0, 1);
        assert_eq!(open.step(sw, way_of(1, 1)), ne);
        assert_eq!(open.step(ne, way_of(-1, -1)), sw);
    }

    #[test]
    fn walking_inward_from_beyond_an_open_side_does_not_step_back_out() {
        // Two open 1 m cells side by side along x: starting slightly beyond the
        // east edge of cell 0 while moving west stays in cell 0.
        let ground = drawn(1.0, &[".."]);
        let west = ground.cell_at(0, 0, 0);
        let from = [1.05, 0.5];
        let to = [1.02, 0.5];
        let (cell, _) = ground.go(west, from, to, &|_, _, at| at);
        assert_eq!(cell, west);
    }
}
