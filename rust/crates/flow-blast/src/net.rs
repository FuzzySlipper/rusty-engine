//! The cells of air a blast has come to, what they open to and the walls about
//! them. A cell of air is a pocket of [`voxel_pockets`]; it is given a place
//! here, a slot, when the first of the blast crosses to it.

use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
};

use core_threads::crew;
use voxel_pockets::{Label, Node, Opening, Pockets, Voxels, AIR};

use crate::{
    gas::{Amounts, Flux, Gas, GAMMA, OUTSIDE},
    readings::Crossed,
    walls::{Strains, Wall, Ways},
    Felt, Way, TOGETHER,
};

/// The slot of all that is past the place's edge.
pub(crate) const BEYOND: u32 = 0;
/// How many times faster than in a whole cell of air a sound may cross a
/// sliver: one so thin that it would take less counts as a little roomier.
const QUICK: f64 = 1.5;

/// Cells that find their walls on one thread, at least: some ten microseconds
/// of it, where there are walls about them.
const WIRED: usize = 2;

/// Mixes the two numbers of a node: they are looked up a thousand times a step
/// and nobody picks them to collide.
#[derive(Debug, Clone, Copy, Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }

    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|byte| self.write_u32((*byte).into()));
    }

    fn write_u16(&mut self, number: u16) {
        self.write_u32(number.into());
    }

    fn write_u32(&mut self, number: u32) {
        self.0 = (self.0.rotate_left(23) ^ u64::from(number)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

type Slots = HashMap<Node, u32, BuildHasherDefault<Mix>>;

/// What crossed a link, by a voxel on each of its sides.
fn tell(airs: &[Air], link: &Link, room: f64) -> Option<Crossed> {
    let end = |slot: u32| (slot != BEYOND).then(|| airs[slot as usize].first);
    (room != 0.0).then(|| Crossed {
        from: end(link.low),
        to: end(link.high),
        room,
    })
}

/// The sides of a cell: low and high along x, then y, then z.
pub(crate) const fn side(axis: usize, high: bool) -> usize {
    2 * axis + high as usize
}

/// One cell of air.
#[derive(Debug, Clone)]
pub(crate) struct Air {
    /// None for what is past the edge, and for a slot nothing is in.
    pub node: Option<Node>,
    /// Its room, m³.
    pub room: f64,
    /// What is open and what is wall on each side, m².
    pub open: [f32; 6],
    pub wall: [f32; 6],
    /// What is missing on the low side of each axis for the two to be alike.
    pub lean: [f32; 3],
    /// By axis and number.
    pub links: Vec<(u8, u32)>,
    pub walls: Vec<Wall>,
    /// Its faces of solids that are one piece.
    pub leans: Vec<Leans>,
    /// The first of its voxels.
    pub first: [usize; 3],
    /// Its pressure when last looked at, and when it was last seen to stir.
    pub was: f32,
    pub stirred: f64,
    /// Whether it stirred since all was last at rest.
    pub reached: bool,
    /// Whether it has all of its links and walls, as the place is now.
    pub laid: bool,
}

impl Air {
    /// From which pressure on the walls on each side do something.
    pub fn heeds(&self) -> [f32; 6] {
        let mut heeds = [f32::INFINITY; 6];
        for wall in &self.walls {
            heeds[wall.side] = heeds[wall.side].min(wall.heeds());
        }
        for leans in &self.leans {
            heeds[leans.side] = 0.0;
        }
        heeds
    }
}

/// What a step changes in a cell of air: a line of the processor's memory.
#[derive(Debug, Clone, Copy)]
#[repr(align(64))]
pub(crate) struct State {
    pub amounts: Amounts,
    /// As [`Felt::heave`].
    pub heave: [f64; 3],
}

impl State {
    const OUTSIDE: Self = Self {
        amounts: [
            OUTSIDE.density as f64,
            0.0,
            0.0,
            0.0,
            OUTSIDE.pressure as f64 / (GAMMA - 1.0),
        ],
        heave: [0.0; 3],
    };
}

/// What a step reads of how a cell of air lies, from [`Air`]: as much.
#[derive(Debug, Clone, Copy)]
#[repr(align(64))]
pub(crate) struct Shape {
    /// One over its room, m³.
    pub thinned: f64,
    pub wall: [f32; 6],
    pub lean: [f32; 3],
    /// How wide it is across each axis, m².
    pub wide: [f32; 3],
    /// All of its walls, m².
    pub walled: f32,
}

/// Where a cell of air touches a solid that is one piece.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Leans {
    pub kind: u8,
    pub side: usize,
    pub area: f32,
}

/// An opening between two cells of air, on the axis' low side and its high.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Link {
    pub low: u32,
    pub high: u32,
    pub axis: u8,
    pub plane: f32,
    pub area: f64,
    /// How fast the air before a hole in the place's edge has come to move
    /// along the axis, m/s; none where the edge is in the open.
    pub mouth: Option<f32>,
}

/// How many of each [`TOGETHER`] do something: most of a wide place is still,
/// and a step passes over that.
#[derive(Debug, Clone, Default)]
pub(crate) struct Busy(Vec<u32>);

impl Busy {
    /// Makes room for so many in all.
    fn hold(&mut self, all: usize) {
        self.0.resize(all.div_ceil(TOGETHER), 0);
    }

    fn change(&mut self, which: usize, was: bool, is: bool) {
        let count = &mut self.0[which / TOGETHER];
        *count = *count + u32::from(is) - u32::from(was);
    }

    pub fn is(&self, block: usize) -> bool {
        self.0[block] > 0
    }
}

/// What flowing reads of an opening: the cells in a row across it and the square
/// metres it is open, none while both of its cells are still.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Span {
    pub row: [u32; 4],
    pub area: f32,
    /// Whether it is among [`Spans::halves`].
    half: bool,
}

/// Marks a number in [`Spans::ends`] that is not the only one on its side.
const MORE: u32 = 1 << 31;

/// The openings on one axis, by a number that each has as long as it is there.
/// The first is none, and nothing ever crosses it.
#[derive(Debug, Clone)]
pub(crate) struct Spans {
    pub links: Vec<Option<Link>>,
    free: Vec<u32>,
    pub all: Vec<Span>,
    /// Those that something can cross.
    pub busy: Busy,
    /// Blocks of which something crossed one since that was last read.
    crossed: Vec<bool>,
    /// What crosses each in a step, and the air that did since that was last
    /// read, m³ to the high side.
    pub flux: Vec<Flux>,
    pub rooms: Vec<f64>,
    /// By slot: which comes in on its low side, and leaves on its high.
    pub ends: Vec<[u32; 2]>,
    /// The next on the same side of its low cell, and of its high.
    pub next: Vec<[u32; 2]>,
    /// Those of which one cell stirs, and some that were.
    halves: Vec<u32>,
    /// Those with a mouth, and some that had one.
    mouths: Vec<u32>,
}

impl Spans {
    const NONE: Span = Span {
        row: [BEYOND; 4],
        area: 0.0,
        half: false,
    };

    fn new() -> Self {
        Self {
            links: vec![None],
            free: Vec::new(),
            all: vec![Self::NONE],
            busy: Busy(vec![0]),
            crossed: vec![false],
            flux: vec![Flux::default()],
            rooms: vec![0.0],
            ends: Vec::new(),
            next: vec![[0; 2]],
            halves: Vec::new(),
            mouths: Vec::new(),
        }
    }

    fn put(&mut self, link: Link) -> u32 {
        let id = self.free.pop().unwrap_or_else(|| {
            self.links.push(None);
            self.all.push(Self::NONE);
            self.flux.push(Flux::default());
            self.rooms.push(0.0);
            self.next.push([0; 2]);
            self.busy.hold(self.links.len());
            self.crossed.resize(self.busy.0.len(), false);
            self.links.len() as u32 - 1
        });
        self.links[id as usize] = Some(link);
        self.all[id as usize].row = [link.low, link.low, link.high, link.high];
        id
    }

    /// Takes it away, and says what crossed it.
    fn take(&mut self, id: u32) -> (Link, f64) {
        let which = id as usize;
        let Span { half, area, .. } = self.all[which];
        self.busy.change(which, area > 0.0, false);
        self.all[which] = Span { half, ..Self::NONE };
        self.flux[which] = Flux::default();
        self.free.push(id);
        let link = self.links[which].take().expect("a link in use");
        (link, std::mem::take(&mut self.rooms[which]))
    }

    /// Says whether anything can cross it.
    fn stir(&mut self, id: u32, stirs: &[bool]) {
        let link = self.links[id as usize].as_ref().expect("a link in use");
        let (low, high) = (stirs[link.low as usize], stirs[link.high as usize]);
        let span = &mut self.all[id as usize];
        let area = if low || high { link.area as f32 } else { 0.0 };
        self.busy.change(id as usize, span.area > 0.0, area > 0.0);
        self.crossed[id as usize / TOGETHER] |= area > 0.0;
        span.area = area;
        if area == 0.0 {
            // Nothing goes over it from now, and a cell that wakes may ask.
            self.flux[id as usize] = Flux::default();
        }
        if low != high && !std::mem::replace(&mut span.half, true) {
            self.halves.push(id);
        }
    }

    /// Those of which one cell stirs, and whether that is the low one.
    pub fn halves(&mut self, stirs: &[bool]) -> Vec<(u32, bool)> {
        let mut found = Vec::with_capacity(self.halves.len());
        let (links, all) = (&self.links, &mut self.all);
        self.halves.retain(|id| {
            let stir = links[*id as usize].as_ref().map(|link| {
                let (low, high) = (stirs[link.low as usize], stirs[link.high as usize]);
                (low != high, low)
            });
            let half = stir.is_some_and(|(half, _)| half);
            all[*id as usize].half = half;
            found.extend(stir.filter(|_| half).map(|(_, low)| (*id, low)));
            half
        });
        found
    }

    /// Those with a mouth.
    pub fn mouths(&mut self) -> Vec<u32> {
        let links = &self.links;
        let has = |id: &u32| links[*id as usize].is_some_and(|link| link.mouth.is_some());
        self.mouths.retain(has);
        self.mouths.clone()
    }

    /// What came in on the low side of a cell in the step, or left on its high.
    #[inline]
    pub fn sum(ends: &[u32; 2], high: bool, flux: &[Flux], next: &[[u32; 2]]) -> [f32; 8] {
        let end = ends[usize::from(high)];
        let mut at = (end & !MORE) as usize;
        let mut sum = flux[at].0;
        if end & MORE != 0 {
            // It is the high cell of those on its low side.
            loop {
                at = next[at][usize::from(!high)] as usize;
                if at == 0 {
                    break;
                }
                sum.iter_mut()
                    .zip(flux[at].0)
                    .for_each(|(sum, part)| *sum += part);
            }
        }
        sum
    }
}

/// The air of a cell that is no more.
pub(crate) struct Taken {
    pub awake: bool,
    pub amounts: Amounts,
    pub felt: Felt,
}

#[derive(Debug, Clone)]
pub(crate) struct Net {
    /// A fine voxel's edge, metres.
    pub edge: f64,
    pub airs: Vec<Air>,
    /// Whether each is stepped; it is then laid.
    pub stirs: Vec<bool>,
    pub busy: Busy,
    pub gas: Vec<Gas>,
    pub states: Vec<State>,
    pub shapes: Vec<Shape>,
    /// What pressed on each side of a cell in the last step, Pa, where it has a
    /// wall.
    pub presses: Vec<[f32; 6]>,
    /// From how many pascals on a wall doing something to one on that side.
    pub heeds: Vec<[f32; 6]>,
    pub felt: Vec<Felt>,
    /// The cell beyond each side, across its widest opening; itself if none.
    pub beside: Vec<[u32; 6]>,
    /// By axis.
    pub spans: [Spans; 3],
    pub strains: Strains,
    /// What crossed openings that are there no more.
    crossed: Vec<Crossed>,
    slots: Slots,
    /// The slots that a blast came to since all was last at rest.
    pub reached: Vec<u32>,
    /// The same in the order of their nodes, if it was found since any came or
    /// went.
    pub order: Vec<(Node, u32)>,
    ordered: bool,
    /// Cells whose openings are to be counted again.
    counts: Vec<u32>,
    free: Vec<u32>,
}

/// How large a cell's air is, in voxels, and its first voxel.
#[derive(Debug, Clone, Copy)]
struct Size {
    voxels: f64,
    first: [usize; 3],
}

impl Size {
    fn of(pockets: &Pockets, node: Node) -> Self {
        let side = pockets.side();
        let corner = pockets.cell_place(node.cell).map(|along| along * side);
        let voxels = pockets.pockets(node.cell)[usize::from(node.index)].voxels;
        if voxels as usize == side.pow(3) {
            return Self {
                voxels: voxels.into(),
                first: corner,
            };
        }
        // How wide it is across each axis, in voxels: a whole cell as a face.
        let own = own(pockets, node);
        let widths = [1, side, side * side].map(|step| {
            let own_ones = (0..own.len()).filter(|at| own[*at]);
            let first = |at: &usize| (at / step).is_multiple_of(side) || !own[at - step];
            (own_ones.filter(first).count() * side) as f64
        });
        let least = widths.iter().sum::<f64>() / 3.0 / QUICK;
        let first = own.iter().position(|own| *own).expect("a voxel of air");
        let past = [first % side, first / side % side, first / (side * side)];
        Self {
            voxels: f64::from(voxels).max(least),
            first: [0, 1, 2].map(|k| corner[k] + past[k]),
        }
    }
}

/// Which voxels of its cell a pocket has.
fn own(pockets: &Pockets, node: Node) -> Vec<bool> {
    let labels = pockets.labels(node.cell);
    labels
        .map(|label| label == Label::Pocket(node.index))
        .collect()
}

/// What is about a cell's air: its openings, and the solid faces as [`Air`] has
/// them.
struct About {
    /// Each with how large the air beyond is, where that is not known yet.
    openings: Vec<(Opening, Option<Size>)>,
    wall: [f32; 6],
    walls: Vec<Wall>,
    leans: Vec<Leans>,
}

impl About {
    fn of(
        pockets: &Pockets,
        voxels: &Voxels,
        ways: &Ways,
        strains: &Strains,
        slots: &Slots,
        edge: f64,
        node: Node,
    ) -> Self {
        let cells = pockets.side();
        let cell = pockets.cell_place(node.cell);
        let corner = cell.map(|along| along * cells);
        let size = voxels.size();
        let face = (edge * edge) as f32;
        let has = |opening: &&Opening| opening.low == Some(node) || opening.high == Some(node);
        let openings = pockets.openings_of(node.cell).filter(has).map(|opening| {
            let other = if opening.low == Some(node) {
                opening.high
            } else {
                opening.low
            };
            let other = other.filter(|other| !slots.contains_key(other));
            (*opening, other.map(|other| Size::of(pockets, other)))
        });
        let mut about = Self {
            openings: openings.collect(),
            wall: [0.0; 6],
            walls: Vec::new(),
            leans: Vec::new(),
        };
        let mut meet = |past: [usize; 3], which: usize| {
            let (axis, high) = (which / 2, which % 2 == 1);
            let mut next = [0, 1, 2].map(|k| corner[k] + past[k]);
            if next[axis] == if high { size[axis] - 1 } else { 0 } {
                return;
            }
            next[axis] = if high { next[axis] + 1 } else { next[axis] - 1 };
            let kind = voxels.get(next);
            if kind == AIR {
                return;
            }
            about.wall[which] += face;
            if ways.at(voxels, next) == Way::Goes {
                let known = |leans: &&mut Leans| (leans.kind, leans.side) == (kind, which);
                match about.leans.iter_mut().find(known) {
                    Some(leans) => leans.area += face,
                    None => about.leans.push(Leans {
                        kind,
                        side: which,
                        area: face,
                    }),
                }
                return;
            }
            let bent = strains.of(voxels.index(next), which);
            Wall::meet(
                &mut about.walls,
                pockets,
                voxels,
                ways,
                which,
                next,
                bent,
                edge,
            );
        };
        let whole = |cell: u32| {
            let own = pockets.pockets(cell);
            own.len() == 1 && own[0].voxels as usize == cells.pow(3)
        };
        if whole(node.cell) {
            // Only its sides can be at a wall, and not where such air goes on.
            for which in 0..6 {
                let (axis, high) = (which / 2, which % 2 == 1);
                let mut next = cell;
                next[axis] = match high {
                    true => cell[axis] + 1,
                    false => cell[axis].wrapping_sub(1),
                };
                if next[axis] >= pockets.dims()[axis] || whole(pockets.cell_at(next)) {
                    continue;
                }
                for at in 0..cells * cells {
                    let mut past = [0; 3];
                    past[axis] = if high { cells - 1 } else { 0 };
                    past[(axis + 1) % 3] = at % cells;
                    past[(axis + 2) % 3] = at / cells;
                    meet(past, which);
                }
            }
            return about;
        }
        let own = own(pockets, node);
        let steps = [1, cells, cells * cells];
        for index in (0..own.len()).filter(|index| own[*index]) {
            let past = steps.map(|step| index / step % cells);
            for axis in 0..3 {
                // Most of what is beside it is the same air.
                if past[axis] == 0 || !own[index - steps[axis]] {
                    meet(past, side(axis, false));
                }
                if past[axis] + 1 == cells || !own[index + steps[axis]] {
                    meet(past, side(axis, true));
                }
            }
        }
        about
    }
}

impl Net {
    pub fn new(edge: f64) -> Self {
        let mut net = Self {
            edge,
            airs: Vec::new(),
            stirs: Vec::new(),
            busy: Busy::default(),
            gas: Vec::new(),
            states: Vec::new(),
            shapes: Vec::new(),
            presses: Vec::new(),
            heeds: Vec::new(),
            felt: Vec::new(),
            beside: Vec::new(),
            spans: [Spans::new(), Spans::new(), Spans::new()],
            strains: Strains::default(),
            crossed: Vec::new(),
            slots: HashMap::default(),
            reached: Vec::new(),
            order: Vec::new(),
            ordered: false,
            counts: Vec::new(),
            free: Vec::new(),
        };
        net.put(None, f64::INFINITY);
        net
    }

    pub fn slot(&self, node: Node) -> Option<u32> {
        self.slots.get(&node).copied()
    }

    fn link_at(&self, (axis, id): (u8, u32)) -> &Link {
        let link = self.spans[usize::from(axis)].links[id as usize].as_ref();
        link.expect("a link in use")
    }

    /// Says whether a cell stirs.
    pub fn wake(&mut self, slot: u32, awake: bool) {
        let was = std::mem::replace(&mut self.stirs[slot as usize], awake);
        self.busy.change(slot as usize, was, awake);
        let air = &mut self.airs[slot as usize];
        if awake && !std::mem::replace(&mut air.reached, true) {
            self.reached.push(slot);
            self.ordered = false;
        }
        for (axis, id) in &self.airs[slot as usize].links {
            self.spans[usize::from(*axis)].stir(*id, &self.stirs);
        }
    }

    /// Has all air be as still as before any blast, and all walls unbent.
    pub fn calm(&mut self) {
        self.ordered = false;
        for slot in std::mem::take(&mut self.reached) {
            let slot = slot as usize;
            let air = &mut self.airs[slot];
            (air.reached, air.stirred, air.was) = (false, 0.0, OUTSIDE.pressure);
            self.gas[slot] = OUTSIDE;
            self.states[slot] = State::OUTSIDE;
            self.presses[slot] = [0.0; 6];
        }
        // Those beside them looked out for charges.
        self.felt.fill(Felt::NOTHING);
        self.unbend();
        for spans in &mut self.spans {
            for link in spans.links.iter_mut().flatten() {
                link.mouth = link.mouth.map(|_| 0.0);
            }
        }
    }

    /// Has walls stand as before anything bent them.
    pub fn unbend(&mut self) {
        self.strains = Strains::default();
        for (air, heeds) in self.airs.iter_mut().zip(&mut self.heeds) {
            if air.walls.iter().any(Wall::is_bent) {
                air.walls.iter_mut().for_each(Wall::unbend);
                *heeds = air.heeds();
            }
        }
    }

    fn put(&mut self, node: Option<Node>, room: f64) -> u32 {
        let air = Air {
            node,
            room,
            open: [0.0; 6],
            wall: [0.0; 6],
            lean: [0.0; 3],
            links: Vec::new(),
            walls: Vec::new(),
            leans: Vec::new(),
            first: [0; 3],
            stirred: 0.0,
            was: OUTSIDE.pressure,
            reached: false,
            laid: false,
        };
        let shape = Shape {
            thinned: 1.0 / room,
            wall: [0.0; 6],
            lean: [0.0; 3],
            wide: [0.0; 3],
            walled: 0.0,
        };
        let slot = self.free.pop().unwrap_or_else(|| {
            self.airs.push(air.clone());
            self.stirs.push(false);
            self.busy.hold(self.stirs.len());
            self.gas.push(OUTSIDE);
            self.states.push(State::OUTSIDE);
            self.shapes.push(shape);
            self.presses.push([0.0; 6]);
            self.heeds.push([f32::INFINITY; 6]);
            self.felt.push(Felt::NOTHING);
            self.beside.push([0; 6]);
            self.spans
                .iter_mut()
                .for_each(|spans| spans.ends.push([0; 2]));
            self.airs.len() as u32 - 1
        });
        let at = slot as usize;
        self.airs[at] = air;
        self.gas[at] = OUTSIDE;
        self.states[at] = State::OUTSIDE;
        self.shapes[at] = shape;
        self.heeds[at] = [f32::INFINITY; 6];
        self.felt[at] = Felt::NOTHING;
        self.beside[at] = [slot; 6];
        if let Some(node) = node {
            self.slots.insert(node, slot);
        }
        slot
    }

    /// The slot of a pocket, given to it now if it had none.
    pub fn slot_for(&mut self, pockets: &Pockets, node: Node) -> u32 {
        if let Some(slot) = self.slot(node) {
            return slot;
        }
        let size = Size::of(pockets, node);
        self.slot_of_size(node, size)
    }

    fn slot_of_size(&mut self, node: Node, size: Size) -> u32 {
        let slot = self.put(Some(node), size.voxels * self.edge.powi(3));
        self.airs[slot as usize].first = size.first;
        slot
    }

    /// Finds [`Self::order`] again if it has changed.
    pub fn put_in_order(&mut self) {
        if !self.ordered {
            self.order.clear();
            let node = |slot: &u32| self.airs[*slot as usize].node.expect("air in the place");
            self.order
                .extend(self.reached.iter().map(|slot| (node(slot), *slot)));
            crew::sort(&mut self.order);
            self.ordered = true;
        }
    }

    /// What crossed each opening since this was last asked.
    pub fn take_crossed(&mut self) -> Vec<Crossed> {
        let mut crossed = std::mem::take(&mut self.crossed);
        for spans in &mut self.spans {
            let blocks = (spans.links.chunks(TOGETHER)).zip(spans.rooms.chunks_mut(TOGETHER));
            for (block, (links, rooms)) in blocks.enumerate() {
                if !std::mem::replace(&mut spans.crossed[block], spans.busy.is(block)) {
                    continue;
                }
                for (link, room) in links.iter().zip(rooms) {
                    let room = std::mem::take(room);
                    let link = link.as_ref();
                    crossed.extend(link.and_then(|link| tell(&self.airs, link, room)));
                }
            }
        }
        crossed
    }

    /// Gives cells all of their links and walls.
    pub fn wire(&mut self, pockets: &Pockets, voxels: &Voxels, ways: &Ways, slots: &[u32]) {
        let (airs, strains, known, edge) = (&self.airs, &self.strains, &self.slots, self.edge);
        let node = |slot: u32| airs[slot as usize].node.expect("air in the place");
        let about = crew::build(slots, WIRED, |slot| {
            About::of(pockets, voxels, ways, strains, known, edge, node(*slot))
        });
        for (&slot, about) in slots.iter().zip(about) {
            let air = &mut self.airs[slot as usize];
            for wall in &about.walls {
                self.strains.forget(voxels, wall);
            }
            (air.wall, air.walls, air.leans) = (about.wall, about.walls, about.leans);
            air.laid = true;
            self.heeds[slot as usize] = air.heeds();
            self.counts.push(slot);
            for (opening, size) in &about.openings {
                self.link(opening, *size);
            }
        }
        self.count();
        for slot in slots {
            self.mouths(*slot);
        }
    }

    /// Counts what is open where links came or went.
    fn count(&mut self) {
        let mut counts = std::mem::take(&mut self.counts);
        counts.sort_unstable();
        counts.dedup();
        counts.drain(..).for_each(|slot| self.tally(slot));
        self.counts = counts;
    }

    /// `size` is that of the end which may not have a slot yet.
    fn link(&mut self, opening: &Opening, size: Option<Size>) {
        let mut ends = [opening.low, opening.high].map(|node| {
            let Some(node) = node else { return BEYOND };
            self.slot(node).unwrap_or_else(|| {
                self.slot_of_size(node, size.expect("found as it was not known"))
            })
        });
        let (axis, plane) = (opening.axis, opening.plane);
        let known = if ends[0] == BEYOND { ends[1] } else { ends[0] };
        let there = self.airs[known as usize].links.iter().any(|link| {
            let link = self.link_at(*link);
            link.axis == axis && link.plane == plane && [link.low, link.high] == ends
        });
        if there {
            return;
        }
        let link = Link {
            low: ends[0],
            high: ends[1],
            axis,
            plane,
            area: f64::from(opening.area) * self.edge * self.edge,
            mouth: None,
        };
        let spans = &mut self.spans[usize::from(axis)];
        let id = spans.put(link);
        spans.stir(id, &self.stirs);
        ends.sort_unstable();
        for end in ends.into_iter().filter(|end| *end != BEYOND) {
            self.airs[end as usize].links.push((axis, id));
            self.counts.push(end);
        }
    }

    /// Counts what is open on each side from the links.
    fn tally(&mut self, slot: u32) {
        let air = &mut self.airs[slot as usize];
        let mut widest = [0.0; 6];
        let beside = &mut self.beside[slot as usize];
        (air.open, *beside) = ([0.0; 6], [slot; 6]);
        for spans in &mut self.spans {
            spans.ends[slot as usize] = [0; 2];
        }
        for (axis, id) in &air.links {
            let axis = usize::from(*axis);
            let spans = &mut self.spans[axis];
            let link = spans.links[*id as usize].as_ref().expect("a link in use");
            let high = link.low == slot;
            let end = &mut spans.ends[slot as usize][usize::from(high)];
            spans.next[*id as usize][usize::from(!high)] = *end & !MORE;
            *end = if *end == 0 { *id } else { *id | MORE };
            let side = side(axis, high);
            air.open[side] += link.area as f32;
            if link.area > widest[side] {
                widest[side] = link.area;
                beside[side] = if high { link.high } else { link.low };
            }
        }
        for (axis, id) in &air.links {
            let axis = usize::from(*axis);
            let row = &mut self.spans[axis].all[*id as usize].row;
            // Behind it, as seen from the opening.
            if row[1] == slot {
                row[0] = beside[side(axis, false)];
            } else {
                row[3] = beside[side(axis, true)];
            }
        }
        air.lean = [0, 1, 2].map(|axis| {
            let [low, high] = [side(axis, false), side(axis, true)];
            air.open[high] + air.wall[high] - air.open[low] - air.wall[low]
        });
        let shape = &mut self.shapes[slot as usize];
        (shape.wall, shape.lean) = (air.wall, air.lean);
        shape.walled = air.wall.iter().sum();
        shape.wide = [0, 1, 2].map(|axis| {
            let wide = |side: usize| air.open[side] + air.wall[side];
            wide(side(axis, false)).max(wide(side(axis, true)))
        });
    }

    /// Tells the holes in the place's edge from the open: a hole has walls
    /// about it, and open ground only the ground.
    fn mouths(&mut self, slot: u32) {
        let air = &self.airs[slot as usize];
        for (axis, id) in &air.links {
            let spans = &mut self.spans[usize::from(*axis)];
            let link = spans.links[*id as usize].as_mut().expect("a link in use");
            if link.low == BEYOND || link.high == BEYOND {
                let across = (0..6).filter(|side| side / 2 != usize::from(link.axis));
                let walls = across.filter(|side| air.wall[*side] > 0.0).count();
                link.mouth = (walls > 1).then(|| link.mouth.unwrap_or(0.0));
                if link.mouth.is_some() && !spans.mouths.contains(id) {
                    spans.mouths.push(*id);
                }
            }
        }
    }

    /// Takes a cell's links and walls away.
    fn unwire(&mut self, voxels: &Voxels, slot: u32) {
        let air = &mut self.airs[slot as usize];
        air.laid = false;
        for wall in std::mem::take(&mut air.walls) {
            self.strains.keep(voxels, wall);
        }
        for own in std::mem::take(&mut self.airs[slot as usize].links) {
            let (link, room) = self.spans[usize::from(own.0)].take(own.1);
            self.crossed.extend(tell(&self.airs, &link, room));
            for end in [link.low, link.high] {
                if end != slot && end != BEYOND {
                    self.airs[end as usize].links.retain(|other| *other != own);
                    self.counts.push(end);
                }
            }
        }
        self.count();
    }

    /// Lets a cell be still, whose walls stay as they are bent. One that rests
    /// `alone` is as pressed as the outside from now: gives the joules it had
    /// more.
    pub fn rest(&mut self, slot: u32, alone: bool) -> f64 {
        self.wake(slot, false);
        let air = &mut self.airs[slot as usize];
        let amounts = &mut self.states[slot as usize].amounts;
        amounts[1..4].fill(0.0);
        let had = amounts[4];
        if alone {
            amounts[4] = OUTSIDE.amounts()[4];
        }
        let more = (had - amounts[4]) * air.room;
        self.gas[slot as usize] = Gas::of(amounts);
        more
    }

    /// Takes a cell of air out as its pocket is read again. None if no blast had
    /// come to it.
    pub fn take(&mut self, voxels: &Voxels, node: Node) -> Option<Taken> {
        let slot = self.slots.remove(&node)?;
        self.unwire(voxels, slot);
        self.free.push(slot);
        let air = &mut self.airs[slot as usize];
        air.node = None;
        let reached = std::mem::take(&mut air.reached);
        let taken = Taken {
            awake: self.stirs[slot as usize],
            amounts: self.states[slot as usize].amounts,
            felt: self.felt(slot),
        };
        self.wake(slot, false);
        if !reached {
            return None;
        }
        self.reached.retain(|other| *other != slot);
        self.ordered = false;
        Some(taken)
    }

    /// What a cell has felt.
    pub fn felt(&self, slot: u32) -> Felt {
        Felt {
            heave: self.states[slot as usize].heave,
            ..self.felt[slot as usize]
        }
    }

    /// The cells that one opens to.
    pub fn beside(&self, slot: u32) -> Vec<u32> {
        let links = self.airs[slot as usize].links.iter();
        (links.map(|link| self.link_at(*link)))
            .map(|link| {
                if link.low == slot {
                    link.high
                } else {
                    link.low
                }
            })
            .filter(|beside| *beside != BEYOND)
            .collect()
    }

    /// Finds the links and walls of cells of air again.
    pub fn rewire(&mut self, pockets: &Pockets, voxels: &Voxels, ways: &Ways, slots: &[u32]) {
        for slot in slots {
            self.unwire(voxels, *slot);
        }
        self.wire(pockets, voxels, ways, slots);
    }

    /// Has the links and walls of still cells be found again before they next
    /// stir. The openings that are there stay: the air beyond may stir.
    pub fn unlay(&mut self, voxels: &Voxels, slots: &[u32]) {
        for slot in slots {
            let air = &mut self.airs[*slot as usize];
            air.laid = false;
            for wall in std::mem::take(&mut air.walls) {
                self.strains.keep(voxels, wall);
            }
        }
    }
}
