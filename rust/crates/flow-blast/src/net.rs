//! The cells of air a blast has come to, what they open to and the walls about
//! them. A cell of air is a pocket of [`voxel_pockets`]; it is given a place
//! here, a slot, when the first of the blast crosses to it.

use std::collections::HashMap;

use voxel_pockets::{Label, Node, Opening, Pockets, Voxels, AIR};

use crate::{
    gas::{Amounts, Gas, OUTSIDE},
    readings::Crossed,
    walls::{Strains, Wall, Ways},
    Felt, Way,
};

/// The slot of all that is past the place's edge.
pub(crate) const BEYOND: u32 = 0;
/// How many times faster than in a whole cell of air a sound may cross a
/// sliver: one so thin that it would take less counts as a little roomier.
const QUICK: f64 = 1.5;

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
    pub links: Vec<u32>,
    pub walls: Vec<Wall>,
    /// Its faces of solids that are one piece.
    pub leans: Vec<Leans>,
    /// The first of its voxels.
    pub first: [usize; 3],
    /// The fastest it went since it was last read, m/s.
    pub fastest: f32,
    pub amounts: Amounts,
    /// Whether it is stepped; it then has all of its links and walls.
    pub awake: bool,
    /// Its pressure when last looked at, and when it was last seen to stir.
    pub was: f32,
    pub stirred: f64,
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
    /// The air that crossed to the high side since that was last read, m³.
    pub crossed: f64,
    /// How fast the air before a hole in the place's edge has come to move
    /// along the axis, m/s; none where the edge is in the open.
    pub mouth: Option<f32>,
}

/// What crosses into a cell in a step: [`Amounts`], and the pressure's part of
/// the momentum.
pub(crate) type Gains = [f32; 8];

/// What flowing reads of a link, one for each that a stirring cell has: the
/// cells in a row across it and the square metres it is open.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Span {
    pub row: [u32; 4],
    pub area: f32,
    pub link: u32,
    /// Whether only its low cell stirs, or only its high.
    pub half: Option<bool>,
}

#[derive(Debug, Clone)]
pub(crate) struct Net {
    /// A fine voxel's edge, metres.
    pub edge: f64,
    pub airs: Vec<Air>,
    pub gas: Vec<Gas>,
    pub gains: Vec<Gains>,
    pub felt: Vec<Felt>,
    /// The cell beyond each side, across its widest opening; itself if none.
    pub beside: Vec<[u32; 6]>,
    pub links: Vec<Option<Link>>,
    /// The spans of each axis, found again when `stale`.
    pub spans: [Vec<Span>; 3],
    pub stale: bool,
    pub strains: Strains,
    /// What crossed openings that are there no more.
    crossed: Vec<Crossed>,
    slots: HashMap<Node, u32>,
    free: Vec<u32>,
    free_links: Vec<u32>,
}

impl Net {
    pub fn new(edge: f64) -> Self {
        let mut net = Self {
            edge,
            airs: Vec::new(),
            gas: Vec::new(),
            gains: Vec::new(),
            felt: Vec::new(),
            beside: Vec::new(),
            links: Vec::new(),
            spans: Default::default(),
            stale: false,
            strains: Strains::default(),
            crossed: Vec::new(),
            slots: HashMap::new(),
            free: Vec::new(),
            free_links: Vec::new(),
        };
        net.put(None, f64::INFINITY);
        net
    }

    pub fn slot(&self, node: Node) -> Option<u32> {
        self.slots.get(&node).copied()
    }

    /// Every slot with air in it, but for [`BEYOND`].
    pub fn slots(&self) -> impl Iterator<Item = u32> + '_ {
        (1..self.airs.len() as u32).filter(|slot| self.airs[*slot as usize].node.is_some())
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
            fastest: 0.0,
            amounts: OUTSIDE.amounts(),
            awake: false,
            stirred: 0.0,
            was: OUTSIDE.pressure,
        };
        self.stale = true;
        let slot = self.free.pop().unwrap_or_else(|| {
            self.airs.push(air.clone());
            self.gas.push(OUTSIDE);
            self.gains.push([0.0; 8]);
            self.felt.push(Felt::NOTHING);
            self.beside.push([0; 6]);
            self.airs.len() as u32 - 1
        });
        let at = slot as usize;
        self.airs[at] = air;
        self.gas[at] = OUTSIDE;
        self.gains[at] = [0.0; 8];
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
        let side = pockets.side();
        let corner = pockets.cell_place(node.cell).map(|along| along * side);
        let voxels = pockets.pockets(node.cell)[usize::from(node.index)].voxels;
        if voxels as usize == side.pow(3) {
            let slot = self.put(Some(node), f64::from(voxels) * self.edge.powi(3));
            self.airs[slot as usize].first = corner;
            return slot;
        }
        // How wide it is along each axis, in voxels: a whole cell is as wide as
        // this for each of its voxels.
        let own: Vec<bool> = (pockets.labels(node.cell))
            .map(|label| label == Label::Pocket(node.index))
            .collect();
        let widths = (own.iter().enumerate()).filter(|(_, own)| **own);
        let widths: usize = widths
            .map(|(at, _)| {
                [1, side, side * side]
                    .into_iter()
                    .filter(|step| at / step % side == 0 || !own[at - step])
                    .count()
            })
            .sum();
        let least = (widths * side) as f64 / 3.0 / QUICK;
        let slot = self.put(Some(node), f64::from(voxels).max(least) * self.edge.powi(3));
        let first = own.iter().position(|own| *own).expect("a voxel of air");
        let past = [first % side, first / side % side, first / (side * side)];
        self.airs[slot as usize].first = [0, 1, 2].map(|k| corner[k] + past[k]);
        slot
    }

    /// What crossed each opening since this was last asked.
    pub fn take_crossed(&mut self) -> Vec<Crossed> {
        let mut crossed = std::mem::take(&mut self.crossed);
        for link in self.links.iter_mut().flatten() {
            let room = std::mem::take(&mut link.crossed);
            crossed.extend(tell(&self.airs, link, room));
        }
        crossed
    }

    /// Gives a cell all of its links and walls.
    pub fn wire(&mut self, pockets: &Pockets, voxels: &Voxels, ways: &Ways, slot: u32) {
        let node = self.airs[slot as usize].node.expect("air in the place");
        for opening in pockets.openings_of(node.cell) {
            if opening.low == Some(node) || opening.high == Some(node) {
                self.link(pockets, opening);
            }
        }
        self.wall_in(pockets, voxels, ways, slot, node);
        self.tally(slot);
        self.mouths(slot);
    }

    fn link(&mut self, pockets: &Pockets, opening: &Opening) {
        let mut ends = [opening.low, opening.high]
            .map(|node| node.map_or(BEYOND, |node| self.slot_for(pockets, node)));
        let (axis, plane) = (opening.axis, opening.plane);
        let known = if ends[0] == BEYOND { ends[1] } else { ends[0] };
        let there = self.airs[known as usize].links.iter().any(|link| {
            self.links[*link as usize].is_some_and(|link| {
                link.axis == axis && link.plane == plane && [link.low, link.high] == ends
            })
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
            crossed: 0.0,
            mouth: None,
        };
        let id = self.free_links.pop().unwrap_or_else(|| {
            self.links.push(None);
            self.links.len() as u32 - 1
        });
        self.links[id as usize] = Some(link);
        ends.sort_unstable();
        for end in ends.into_iter().filter(|end| *end != BEYOND) {
            self.airs[end as usize].links.push(id);
            self.tally(end);
        }
    }

    /// Finds the spans of all links that a stirring cell has.
    pub fn span(&mut self) {
        self.stale = false;
        self.spans.iter_mut().for_each(Vec::clear);
        for (id, link) in self.links.iter().enumerate() {
            let Some(link) = link else { continue };
            let (low, high) = (link.low as usize, link.high as usize);
            let (stirs, answers) = (self.airs[low].awake, self.airs[high].awake);
            if !stirs && !answers {
                continue;
            }
            let axis = usize::from(link.axis);
            self.spans[axis].push(Span {
                row: [
                    self.beside[low][side(axis, false)],
                    link.low,
                    link.high,
                    self.beside[high][side(axis, true)],
                ],
                area: link.area as f32,
                link: id as u32,
                half: (stirs != answers).then_some(stirs),
            });
        }
    }

    /// Counts what is open on each side from the links.
    fn tally(&mut self, slot: u32) {
        self.stale = true;
        let air = &mut self.airs[slot as usize];
        let mut widest = [0.0; 6];
        let beside = &mut self.beside[slot as usize];
        (air.open, *beside) = ([0.0; 6], [slot; 6]);
        for link in &air.links {
            let link = self.links[*link as usize].expect("a link in use");
            let high = link.low == slot;
            let side = side(link.axis.into(), high);
            air.open[side] += link.area as f32;
            if link.area > widest[side] {
                widest[side] = link.area;
                beside[side] = if high { link.high } else { link.low };
            }
        }
        air.lean = [0, 1, 2].map(|axis| {
            let [low, high] = [side(axis, false), side(axis, true)];
            air.open[high] + air.wall[high] - air.open[low] - air.wall[low]
        });
    }

    /// Tells the holes in the place's edge from the open: a hole has walls
    /// about it, and open ground only the ground.
    fn mouths(&mut self, slot: u32) {
        let air = &self.airs[slot as usize];
        for id in &air.links {
            let link = self.links[*id as usize].as_mut().expect("a link in use");
            if link.low == BEYOND || link.high == BEYOND {
                let across = (0..6).filter(|side| side / 2 != usize::from(link.axis));
                let walls = across.filter(|side| air.wall[*side] > 0.0).count();
                link.mouth = (walls > 1).then(|| link.mouth.unwrap_or(0.0));
            }
        }
    }

    /// Finds the solid faces about a cell's air.
    fn wall_in(&mut self, pockets: &Pockets, voxels: &Voxels, ways: &Ways, slot: u32, node: Node) {
        let cells = pockets.side();
        let corner = pockets.cell_place(node.cell).map(|along| along * cells);
        let size = voxels.size();
        let face = (self.edge * self.edge) as f32;
        let mut wall = [0.0; 6];
        let mut walls: Vec<Wall> = Vec::new();
        let mut leans: Vec<Leans> = Vec::new();
        let own = &pockets.pockets(node.cell)[usize::from(node.index)];
        let whole = own.voxels as usize == cells.pow(3);
        for (index, label) in pockets.labels(node.cell).enumerate() {
            if label != Label::Pocket(node.index) {
                continue;
            }
            let past = [
                index % cells,
                index / cells % cells,
                index / (cells * cells),
            ];
            let at = [0, 1, 2].map(|k| corner[k] + past[k]);
            for (which, wall) in wall.iter_mut().enumerate() {
                let (axis, high) = (which / 2, which % 2 == 1);
                // In a cell of nothing but air only its sides can be at a wall.
                if whole && past[axis] != if high { cells - 1 } else { 0 } {
                    continue;
                }
                if at[axis] == if high { size[axis] - 1 } else { 0 } {
                    continue;
                }
                let mut next = at;
                next[axis] = if high { at[axis] + 1 } else { at[axis] - 1 };
                let kind = voxels.get(next);
                if kind == AIR {
                    continue;
                }
                *wall += face;
                if ways.at(voxels, next) == Way::Goes {
                    let known = |leans: &&mut Leans| (leans.kind, leans.side) == (kind, which);
                    match leans.iter_mut().find(known) {
                        Some(leans) => leans.area += face,
                        None => leans.push(Leans {
                            kind,
                            side: which,
                            area: face,
                        }),
                    }
                    continue;
                }
                let bent = self.strains.take(voxels.index(next), which);
                Wall::meet(&mut walls, pockets, voxels, ways, which, next, bent);
            }
        }
        let air = &mut self.airs[slot as usize];
        (air.wall, air.walls, air.leans) = (wall, walls, leans);
    }

    /// Takes a cell's links and walls away.
    fn unwire(&mut self, voxels: &Voxels, slot: u32) {
        let walls = std::mem::take(&mut self.airs[slot as usize].walls);
        for wall in walls {
            self.strains.keep(voxels, wall);
        }
        for id in std::mem::take(&mut self.airs[slot as usize].links) {
            let link = self.links[id as usize].take().expect("a link in use");
            self.crossed.extend(tell(&self.airs, &link, link.crossed));
            self.free_links.push(id);
            for end in [link.low, link.high] {
                if end != slot && end != BEYOND {
                    self.airs[end as usize].links.retain(|other| *other != id);
                    self.tally(end);
                }
            }
        }
    }

    /// Lets a cell be still, whose walls stay as they are bent. One that rests
    /// `alone` is as pressed as the outside from now: gives the joules it had
    /// more.
    pub fn rest(&mut self, voxels: &Voxels, slot: u32, alone: bool) -> f64 {
        let air = &mut self.airs[slot as usize];
        air.awake = false;
        air.amounts[1..4].fill(0.0);
        let had = air.amounts[4];
        if alone {
            air.amounts[4] = OUTSIDE.amounts()[4];
        }
        let more = (had - air.amounts[4]) * air.room;
        self.gas[slot as usize] = Gas::of(&air.amounts);
        for wall in std::mem::take(&mut air.walls) {
            self.strains.keep(voxels, wall);
        }
        self.stale = true;
        more
    }

    /// Takes a cell of air out as its pocket is read again.
    pub fn take(&mut self, voxels: &Voxels, node: Node) -> Option<(Air, Felt)> {
        let slot = self.slots.remove(&node)?;
        self.unwire(voxels, slot);
        self.free.push(slot);
        let air = &mut self.airs[slot as usize];
        air.node = None;
        let was = air.clone();
        air.awake = false;
        Some((was, self.felt[slot as usize]))
    }

    /// The cells that one opens to.
    pub fn beside(&self, slot: u32) -> Vec<u32> {
        let links = self.airs[slot as usize].links.iter();
        (links.filter_map(|link| self.links[*link as usize].as_ref()))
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

    /// Finds the links and walls of a cell of air again.
    pub fn rewire(&mut self, pockets: &Pockets, voxels: &Voxels, ways: &Ways, slot: u32) {
        self.unwire(voxels, slot);
        self.wire(pockets, voxels, ways, slot);
    }
}
