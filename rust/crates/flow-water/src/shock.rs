//! What a shock reaches from a point: everything connected through water,
//! solids that conduct and gratings that do, and how far it goes to it.
//!
//! The solver's rooms are too coarse for that, as two puddles beside a kerb
//! may be one node: the voxels say what touches what. They are taken a cell
//! at a time, as bits, and only the cells the shock comes to. Those of one
//! cell that are connected inside it are a **lump**. The shock goes from lump
//! to lump, straight ahead through all that conducts and else round corners.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap},
    sync::Arc,
};

use voxel_pockets::{Label, Node, Pockets, MAX_SIDE};

use crate::{Readings, Wet};

/// Voxels that let water through and are something all the same, by cell: each
/// by its place in the cell, x fastest, then y, then z, and its material.
/// [`Pockets`] has them as air.
pub type Gratings = BTreeMap<u32, Arc<[(u16, u16)]>>;

/// What of a place conducts.
#[derive(Debug, Clone, Copy)]
pub struct Conductors<'a> {
    pub pockets: &'a Pockets,
    pub gratings: &'a Gratings,
    /// None in a place without any.
    pub water: Option<&'a Readings>,
    /// Which kinds of solid voxel do, and which materials of the gratings.
    pub solids: &'a [bool; 256],
    pub grates: &'a BTreeSet<u16>,
    /// A fine voxel's, m.
    pub edge: f32,
    /// Water must stand this deep in a voxel to carry it, m.
    pub depth: f32,
    /// How near a point must be to what conducts to touch it, m.
    pub touch: f32,
}

/// What of a lump there is to see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Through {
    /// No water in it.
    Solid,
    /// The surface of its water, which it is at.
    Surface,
    /// Water with more of it above.
    Depths,
}

/// A lump the shock came to, a cell across at most.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reached {
    /// By its middle.
    pub at: [f32; 3],
    /// How far the shock went to it, m.
    pub distance: f32,
    pub through: Through,
    middle: [f32; 3],
    /// Where it turned last on its way here.
    turn: Turn,
}

/// A place where a shock turns, and how far it went to there.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Turn {
    at: [f32; 3],
    distance: f32,
}

impl Turn {
    fn to(&self, at: [f32; 3]) -> f32 {
        self.distance + apart(self.at, at)
    }
}

/// Voxels of a cell: by `y + side * z` a row along x, its lowest bit first.
type Rows = [u16; MAX_SIDE * MAX_SIDE];

const NONE: Rows = [0; MAX_SIDE * MAX_SIDE];

/// A cell's voxels, each by itself.
#[derive(Debug, Clone, Copy)]
struct Stuff {
    air: Rows,
    water: Rows,
    metal: Rows,
}

#[derive(Debug, Clone)]
struct Lump {
    rows: Rows,
    /// The middle of the voxel nearest to its own.
    middle: [f32; 3],
    /// Its index in [`Shock::places`] once the shock came to it.
    place: Option<usize>,
}

/// The lumps of a cell.
#[derive(Debug, Clone, Default)]
struct Lumps {
    all: Vec<Lump>,
    /// By bit, the layers in which every voxel conducts.
    whole: u32,
}

/// A cell and which of its lumps.
type Id = (u32, usize);

/// What is known of the cells that were looked at.
#[derive(Debug, Clone, Default)]
struct Cells<T> {
    /// One more than where a cell's is in `all`, or 0.
    index: Vec<u32>,
    all: Vec<T>,
}

impl<T> Cells<T> {
    fn new(count: usize) -> Self {
        Self {
            index: vec![0; count],
            all: Vec::new(),
        }
    }

    fn get(&self, cell: u32) -> Option<&T> {
        let index = (*self.index.get(cell as usize)?).checked_sub(1)?;
        Some(&self.all[index as usize])
    }

    fn get_mut(&mut self, cell: u32) -> Option<&mut T> {
        let index = (*self.index.get(cell as usize)?).checked_sub(1)?;
        Some(&mut self.all[index as usize])
    }

    fn insert(&mut self, cell: u32, known: T) {
        self.all.push(known);
        self.index[cell as usize] = self.all.len() as u32;
    }
}

/// Where a shock went.
#[derive(Debug, Clone, Default)]
pub struct Shock {
    reach: f32,
    /// From near to far, the last ones a little too far.
    places: Vec<Reached>,
    lumps: Cells<Lumps>,
}

/// A way on that waits to be gone, the shortest first. Its distance is never
/// below 0, so the bits of it are in order too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Way {
    distance: u32,
    to: Id,
    /// The turn it goes straight on from.
    turn: usize,
    /// The place before it, where it turns if something is in the way. None if
    /// that is known not to be.
    before: Option<usize>,
}

struct Walk<'a> {
    conductors: &'a Conductors<'a>,
    shock: Shock,
    stuff: Cells<Stuff>,
    turns: Vec<Turn>,
    next: BinaryHeap<Reverse<Way>>,
}

impl Shock {
    /// Runs one from a point, as far as `reach`. Nowhere, if the point touches
    /// nothing that conducts.
    pub fn from(conductors: &Conductors, point: [f32; 3], reach: f32) -> Self {
        let mut walk = Walk {
            conductors,
            shock: Self {
                reach,
                places: Vec::new(),
                lumps: Cells::new(conductors.pockets.cell_count()),
            },
            stuff: Cells::new(conductors.pockets.cell_count()),
            turns: vec![Turn {
                at: point,
                distance: 0.0,
            }],
            next: BinaryHeap::new(),
        };
        for lump in walk.near(point) {
            walk.add(lump, 0, None);
        }
        while let Some(Reverse(way)) = walk.next.pop() {
            walk.go(way);
        }
        walk.shock
    }

    /// Everything it reached, from near to far.
    pub fn places(&self) -> &[Reached] {
        let near = |place: &Reached| place.distance <= self.reach;
        &self.places[..self.places.partition_point(near)]
    }

    /// How far it went to a point that touches what it reached.
    pub fn at(&self, conductors: &Conductors, point: [f32; 3]) -> Option<f32> {
        let near = conductors.near(&self.lumps, point).into_iter();
        let reached = near.filter_map(|(cell, lump)| self.lumps.get(cell)?.all[lump].place);
        let ways = reached.map(|place| {
            let place = &self.places[place];
            if self.straight(conductors, place.turn.at, point) {
                place.turn.to(point)
            } else {
                place.distance + apart(place.middle, point)
            }
        });
        ways.min_by(f32::total_cmp)
            .filter(|distance| *distance <= self.reach)
    }

    /// Whether a line runs through what conducts all the way, but for its
    /// ends.
    fn straight(&self, conductors: &Conductors, from: [f32; 3], to: [f32; 3]) -> bool {
        let side = conductors.side() as f32;
        // In voxels, and a point for each at most.
        let [from, to] = [from, to].map(|end| end.map(|along| along / conductors.edge));
        let steps = apart(from, to).ceil();
        let by = [0, 1, 2].map(|k| (to[k] - from[k]) / steps);
        let at = |step: f32| [0, 1, 2].map(|k| from[k] + step * by[k]);
        let mut step = 1.0;
        while step < steps {
            let voxel = at(step).map(|along| along as usize);
            let Some((cell, _)) = conductors.cell_of(voxel) else {
                return false;
            };
            let Some(lumps) = self.lumps.get(cell) else {
                return false;
            };
            // The last step before it leaves the cell.
            let corner = conductors.corner(cell).map(|along| along as f32);
            let leaves = [0, 1, 2].map(|k| {
                let end = corner[k] + if by[k] > 0.0 { side } else { 0.0 };
                if by[k] == 0.0 {
                    f32::MAX
                } else {
                    (end - from[k]) / by[k]
                }
            });
            let leaves = leaves.into_iter().fold(steps - 1.0, f32::min);
            let last = (leaves.ceil() - 1.0).max(step);
            let layers = [step, last].map(|step| (at(step)[1] - corner[1]) as u32);
            let (low, high) = (layers[0].min(layers[1]), layers[0].max(layers[1]));
            let spans = (2_u32 << high) - (1 << low);
            if lumps.whole & spans != spans {
                while step <= last {
                    let voxel = at(step).map(|along| along as usize);
                    let live = conductors.cell_of(voxel).is_some_and(|(cell, voxel)| {
                        let lumps = self.lumps.get(cell);
                        lumps.is_some_and(|lumps| lumps.at(voxel, conductors.side()).is_some())
                    });
                    if !live {
                        return false;
                    }
                    step += 1.0;
                }
            }
            step = last + 1.0;
        }
        true
    }
}

fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    let squares = [0, 1, 2].map(|k| (a[k] - b[k]).powi(2));
    squares.iter().sum::<f32>().sqrt()
}

impl Lumps {
    /// Which one a voxel of the cell is in.
    fn at(&self, [x, y, z]: [usize; 3], side: usize) -> Option<usize> {
        let mut all = self.all.iter();
        all.position(|lump| lump.rows[y + side * z] >> x & 1 == 1)
    }
}

impl Walk<'_> {
    fn lump(&self, (cell, index): Id) -> &Lump {
        &self.shock.lumps.get(cell).expect("read before").all[index]
    }

    /// Adds a way straight on from a turn. It may be a little too long: of a
    /// lump whose middle is too far away, the near side may not be.
    fn add(&mut self, to: Id, turn: usize, before: Option<usize>) {
        let distance = self.turns[turn].to(self.lump(to).middle);
        let cell = self.conductors.edge * self.conductors.side() as f32;
        if distance <= self.shock.reach + 2.0 * cell {
            self.next.push(Reverse(Way {
                distance: distance.to_bits(),
                to,
                turn,
                before,
            }));
        }
    }

    fn go(&mut self, way: Way) {
        let (cell, index) = way.to;
        let lump = self.lump(way.to);
        if lump.place.is_some() {
            return;
        }
        let (rows, middle, turn) = (lump.rows, lump.middle, self.turns[way.turn]);
        if let Some(before) = way.before {
            if !(self.shock).straight(self.conductors, turn.at, middle) {
                let before = &self.shock.places[before];
                self.turns.push(Turn {
                    at: before.middle,
                    distance: before.distance,
                });
                return self.add(way.to, self.turns.len() - 1, None);
            }
        }
        let here = self.shock.places.len();
        let distance = f32::from_bits(way.distance);
        let (at, through) = self.show(cell, &rows, middle);
        self.shock.places.push(Reached {
            at,
            distance,
            through,
            middle,
            turn,
        });
        let lumps = self.shock.lumps.get_mut(cell).expect("read before");
        lumps.all[index].place = Some(here);
        for side in 0..6 {
            for other in self.beside(cell, &rows, side) {
                self.add(other, way.turn, Some(here));
            }
        }
    }

    /// The lumps of the cell beside one that touch a lump of it. Sides go by
    /// axis, the low one first.
    fn beside(&mut self, cell: u32, rows: &Rows, side: usize) -> Vec<Id> {
        let (axis, high) = (side / 2, side % 2 == 1);
        let own = self.face(rows, axis, high);
        if own == [0; MAX_SIDE] {
            return Vec::new();
        }
        let Some(next) = self.conductors.next(cell, axis, high) else {
            return Vec::new();
        };
        self.read(next);
        let lumps = self.shock.lumps.get(next).expect("just read");
        let touching = lumps.all.iter().enumerate().filter(|(_, lump)| {
            let other = self.face(&lump.rows, axis, !high);
            own.iter().zip(other).any(|(own, other)| own & other != 0)
        });
        touching.map(|(index, _)| (next, index)).collect()
    }

    /// The voxels of a cell at one of its faces, as rows.
    fn face(&self, rows: &Rows, axis: usize, high: bool) -> [u16; MAX_SIDE] {
        let side = self.conductors.side();
        let end = if high { side - 1 } else { 0 };
        let mut face = [0; MAX_SIDE];
        for (a, face) in face[..side].iter_mut().enumerate() {
            *face = match axis {
                0 => (0..side).fold(0, |row, y| row | (rows[y + side * a] >> end & 1) << y),
                1 => rows[end + side * a],
                _ => rows[a + side * end],
            };
        }
        face
    }

    /// What there is to see of a lump: the surface of its water that is
    /// nearest to its middle.
    fn show(&mut self, cell: u32, rows: &Rows, middle: [f32; 3]) -> ([f32; 3], Through) {
        let conductors = self.conductors;
        let side = conductors.side();
        let corner = conductors.corner(cell);
        let water = self.stuff(cell).water;
        let over = conductors.next(cell, 1, true);
        let over = over.map(|over| self.stuff(over).water);
        let (mut nearest, mut best, mut wet) = (f32::MAX, None, false);
        for z in 0..side {
            for y in 0..side {
                let own = water[y + side * z] & rows[y + side * z];
                wet |= own != 0;
                let above = if y + 1 < side {
                    water[y + 1 + side * z]
                } else {
                    over.map_or(0, |over| over[side * z])
                };
                let mut open = own & !above;
                while open != 0 {
                    let x = open.trailing_zeros() as usize;
                    open &= open - 1;
                    let voxel = [x, y, z];
                    let at = conductors.middle([0, 1, 2].map(|k| corner[k] + voxel[k]));
                    if apart(at, middle) < nearest {
                        (nearest, best) = (apart(at, middle), Some(at));
                    }
                }
            }
        }
        match best {
            None if wet => (middle, Through::Depths),
            None => (middle, Through::Solid),
            Some(at) => {
                let voxel = at.map(|along| (along / conductors.edge) as usize);
                let level = conductors.soaks(voxel).map_or(at[1], |(_, level)| level);
                let top = at[1] + 0.5 * conductors.edge;
                ([at[0], level.min(top), at[2]], Through::Surface)
            }
        }
    }

    /// The lumps that a point touches.
    fn near(&mut self, point: [f32; 3]) -> Vec<Id> {
        for voxel in self.conductors.about(point) {
            if let Some((cell, _)) = self.conductors.cell_of(voxel) {
                self.read(cell);
            }
        }
        self.conductors.near(&self.shock.lumps, point)
    }

    fn stuff(&mut self, cell: u32) -> &Stuff {
        if self.stuff.get(cell).is_none() {
            self.stuff.insert(cell, self.conductors.stuff(cell));
        }
        self.stuff.get(cell).expect("just read")
    }

    /// Finds the lumps of a cell, unless they are known.
    fn read(&mut self, cell: u32) {
        if self.shock.lumps.get(cell).is_some() {
            return;
        }
        let side = self.conductors.side();
        let Stuff { air, water, metal } = *self.stuff(cell);
        // Water that is a voxel higher than what is beside it runs over the
        // edge in one sheet. What falls further breaks up into drops, which
        // carry nothing.
        let faces = [(0, false), (0, true), (1, false), (2, false), (2, true)];
        let [west, east, below, north, south] = faces.map(|(axis, high)| {
            let next = self.conductors.next(cell, axis, high)?;
            let water = self.stuff(next).water;
            Some(self.face(&water, axis, !high))
        });
        let [west, east, below, north, south] =
            [west, east, below, north, south].map(|face| face.unwrap_or([0; MAX_SIDE]));
        let mut live = NONE;
        for z in 0..side {
            for y in 0..side {
                let row = y + side * z;
                let under = if y > 0 { water[row - 1] } else { below[z] };
                let beside = water[row] << 1
                    | water[row] >> 1
                    | (west[z] >> y & 1)
                    | (east[z] >> y & 1) << (side - 1)
                    | if z > 0 { water[row - side] } else { north[y] }
                    | if z + 1 < side {
                        water[row + side]
                    } else {
                        south[y]
                    };
                live[row] = water[row] | metal[row] | (air[row] & under & beside);
            }
        }
        let corner = self.conductors.corner(cell);
        let lumps = split(live, side).into_iter().map(|rows| Lump {
            middle: (self.conductors).middle_of(corner, &rows),
            rows,
            place: None,
        });
        let every = u16::MAX >> (MAX_SIDE - side);
        let whole = |y: &usize| (0..side).all(|z| live[y + side * z] == every);
        let lumps = Lumps {
            all: lumps.collect(),
            whole: (0..side).filter(whole).fold(0, |layers, y| layers | 1 << y),
        };
        self.shock.lumps.insert(cell, lumps);
    }
}

/// The connected bodies among the voxels of a cell.
fn split(mut rest: Rows, side: usize) -> Vec<Rows> {
    let rows = side * side;
    let mut lumps = Vec::new();
    while let Some(first) = rest[..rows].iter().position(|row| *row != 0) {
        let mut lump = NONE;
        lump[first] = rest[first] & rest[first].wrapping_neg();
        let mut spread = |row: usize| {
            let (y, z) = (row % side, row / side);
            let mut now = lump[row];
            now |= if y > 0 { lump[row - 1] } else { 0 };
            now |= if y + 1 < side { lump[row + 1] } else { 0 };
            now |= if z > 0 { lump[row - side] } else { 0 };
            now |= if z + 1 < side { lump[row + side] } else { 0 };
            now &= rest[row];
            loop {
                let next = now | ((now << 1 | now >> 1) & rest[row]);
                if next == now {
                    break;
                }
                now = next;
            }
            std::mem::replace(&mut lump[row], now) != now
        };
        // There and back again, until it grows no more.
        while (0..rows).fold(false, |grew, row| spread(row) | grew)
            | (0..rows).rev().fold(false, |grew, row| spread(row) | grew)
        {}
        for (rest, lump) in rest.iter_mut().zip(&lump) {
            *rest &= !lump;
        }
        lumps.push(lump);
    }
    lumps
}

impl Conductors<'_> {
    fn side(&self) -> usize {
        self.pockets.side()
    }

    /// A voxel's cell, and where it is in it; none past the place's edge.
    fn cell_of(&self, voxel: [usize; 3]) -> Option<(u32, [usize; 3])> {
        let side = self.side();
        let (cell, dims) = (voxel.map(|along| along / side), self.pockets.dims());
        let inside = (0..3).all(|k| cell[k] < dims[k]);
        inside.then(|| (self.pockets.cell_at(cell), voxel.map(|along| along % side)))
    }

    fn corner(&self, cell: u32) -> [usize; 3] {
        let side = self.side();
        self.pockets.cell_place(cell).map(|along| along * side)
    }

    fn next(&self, cell: u32, axis: usize, high: bool) -> Option<u32> {
        let mut at = self.pockets.cell_place(cell);
        at[axis] = if high {
            at[axis] + 1
        } else {
            at[axis].checked_sub(1)?
        };
        (at[axis] < self.pockets.dims()[axis]).then(|| self.pockets.cell_at(at))
    }

    fn middle(&self, voxel: [usize; 3]) -> [f32; 3] {
        voxel.map(|along| (along as f32 + 0.5) * self.edge)
    }

    /// The middle of the voxel that is nearest to the middle of all, in a cell
    /// with its corner there.
    fn middle_of(&self, corner: [usize; 3], rows: &Rows) -> [f32; 3] {
        let side = self.side();
        let rows = &rows[..side * side];
        let (mut sum, mut count) = ([0; 3], 0);
        for (row, bits) in rows.iter().enumerate() {
            let own = bits.count_ones() as usize;
            // Each binary digit of x by itself.
            let digits = [0xaaaa, 0xcccc, 0xf0f0, 0xff00_u16].into_iter().enumerate();
            sum[0] += digits
                .map(|(digit, ones)| ((bits & ones).count_ones() as usize) << digit)
                .sum::<usize>();
            sum[1] += own * (row % side);
            sum[2] += own * (row / side);
            count += own;
        }
        let [x, y, z] = sum.map(|sum| sum / count);
        let voxel = if rows[y + side * z] >> x & 1 == 1 {
            [x, y, z]
        } else {
            let voxels = rows.iter().enumerate().flat_map(|(row, bits)| {
                let xs = (0..side).filter(move |x| bits >> x & 1 == 1);
                xs.map(move |x| [x, row % side, row / side])
            });
            let far = |voxel: &[usize; 3]| -> usize {
                let apart = |k: usize| (voxel[k] * count).abs_diff(sum[k]).pow(2);
                (0..3).map(apart).sum()
            };
            voxels.min_by_key(far).expect("a voxel")
        };
        self.middle([0, 1, 2].map(|k| corner[k] + voxel[k]))
    }

    fn standing(&self, node: Node) -> Option<&Wet> {
        let all = self.water?.wet();
        let found = all.binary_search_by_key(&node, |wet| wet.node).ok()?;
        all[found].surface.is_some().then_some(&all[found])
    }

    /// How high a node's water stands over or under a voxel of its cell.
    fn level(&self, wet: &Wet, [x, z]: [usize; 2]) -> f32 {
        let [x, z] = [x, z].map(|along| (along as f32 + 0.5) / self.side() as f32);
        wet.surface.expect("standing water").at(x, z).0
    }

    /// The water in an air voxel, if it is deep enough there, and how high it
    /// stands.
    fn soaks(&self, voxel: [usize; 3]) -> Option<(Node, f32)> {
        let node = self.pockets.pocket_at(voxel)?;
        let [x, y, z] = voxel;
        let level = self.level(
            self.standing(node)?,
            [x, z].map(|along| along % self.side()),
        );
        (level >= y as f32 * self.edge + self.depth).then_some((node, level))
    }

    /// Whether a voxel of a cell is a grating that conducts.
    fn grated(&self, cell: u32, [x, y, z]: [usize; 3]) -> bool {
        let voxel = x + self.side() * (y + self.side() * z);
        let mut all = self.gratings.get(&cell).into_iter().flat_map(|all| &**all);
        all.any(|(at, material)| usize::from(*at) == voxel && self.grates.contains(material))
    }

    /// Reads a cell.
    fn stuff(&self, cell: u32) -> Stuff {
        let side = self.side();
        let foot = self.corner(cell)[1] as f32;
        let every = u16::MAX >> (MAX_SIDE - side);
        let mut stuff = Stuff {
            air: NONE,
            water: NONE,
            metal: NONE,
        };
        let conducts = |index: u16| {
            let part = self.pockets.parts(cell)[usize::from(index)];
            self.solids[usize::from(part.material)]
        };
        match (self.pockets.pockets(cell).len(), self.pockets.parts(cell)) {
            (0, [_]) => {
                if conducts(0) {
                    stuff.metal[..side * side].fill(every);
                }
                return stuff;
            }
            (1, []) => {
                stuff.air[..side * side].fill(every);
                self.fill(
                    cell,
                    0,
                    foot,
                    &[every; MAX_SIDE * MAX_SIDE],
                    &mut stuff.water,
                );
            }
            (pockets, parts) => {
                let mut nodes = vec![NONE; pockets + parts.len()];
                let (mut x, mut row) = (0, 0);
                for label in self.pockets.labels(cell) {
                    let node = match label {
                        Label::Pocket(index) => usize::from(index),
                        Label::Part(index) => pockets + usize::from(index),
                    };
                    nodes[node][row] |= 1 << x;
                    x += 1;
                    if x == side {
                        (x, row) = (0, row + 1);
                    }
                }
                for (index, rows) in nodes.iter().enumerate() {
                    if index < pockets {
                        (0..side * side).for_each(|row| stuff.air[row] |= rows[row]);
                        self.fill(cell, index as u16, foot, rows, &mut stuff.water);
                    } else if conducts((index - pockets) as u16) {
                        (0..side * side).for_each(|row| stuff.metal[row] |= rows[row]);
                    }
                }
            }
        }
        for (voxel, material) in self.gratings.get(&cell).map_or(&[][..], |all| all) {
            if self.grates.contains(material) {
                let voxel = usize::from(*voxel);
                stuff.metal[voxel / side] |= 1 << (voxel % side);
            }
        }
        stuff
    }

    /// Adds those voxels of a pocket that its water is deep enough in.
    fn fill(&self, cell: u32, index: u16, foot: f32, pocket: &Rows, water: &mut Rows) {
        let Some(wet) = self.standing(Node { cell, index }) else {
            return;
        };
        let side = self.side();
        // How many layers from the floor.
        let layers = |level: f32| {
            let above = (level - self.depth) / self.edge - foot;
            (above.floor() + 1.0).clamp(0.0, side as f32) as usize
        };
        if wet.surface.is_some_and(|surface| surface.flat()) {
            let layers = layers(self.level(wet, [side / 2; 2]));
            for z in 0..side {
                let from = side * z;
                (from..from + layers).for_each(|row| water[row] |= pocket[row]);
            }
            return;
        }
        for z in 0..side {
            for x in 0..side {
                for y in 0..layers(self.level(wet, [x, z])) {
                    water[y + side * z] |= pocket[y + side * z] & 1 << x;
                }
            }
        }
    }

    /// The voxels that a point may touch.
    fn about(&self, point: [f32; 3]) -> impl Iterator<Item = [usize; 3]> {
        let to = |along: f32| (along / self.edge).floor() as i64;
        let [low, high] = [-self.touch, self.touch].map(|by| point.map(|along| to(along + by)));
        let dims = self.pockets.dims();
        let along = |k: usize| low[k].max(0)..((dims[k] * self.side()) as i64).min(high[k] + 1);
        let (xs, ys, zs) = (along(0), along(1), along(2));
        zs.flat_map(move |z| {
            let xs = xs.clone();
            ys.clone()
                .flat_map(move |y| xs.clone().map(move |x| [x, y, z]))
        })
        .map(|voxel| voxel.map(|along| along as usize))
    }

    /// Those of the lumps so far known that a point touches.
    fn near(&self, lumps: &Cells<Lumps>, point: [f32; 3]) -> Vec<Id> {
        let mut found = Vec::new();
        for voxel in self.about(point) {
            let Some((cell, at)) = self.cell_of(voxel) else {
                continue;
            };
            let lump = (lumps.get(cell)).and_then(|lumps| lumps.at(at, self.side()));
            let Some(lump) = lump else {
                continue;
            };
            let low = voxel.map(|along| along as f32 * self.edge);
            let mut high = low.map(|along| along + self.edge);
            if let (Some((_, level)), false) = (self.soaks(voxel), self.grated(cell, at)) {
                high[1] = high[1].min(level);
            }
            let nearest = [0, 1, 2].map(|k| point[k].clamp(low[k], high[k]));
            if apart(point, nearest) <= self.touch && !found.contains(&(cell, lump)) {
                found.push((cell, lump));
            }
        }
        found
    }
}
