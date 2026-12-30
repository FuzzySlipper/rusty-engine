//! What gives way under the weight of the water: a pane, a door, a wall of
//! boards with more water on one side than on the other.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use voxel_pockets::{uneven, Change, Label, Node, Pockets};

use crate::{space::NodeId, Water, DENSITY, GRAVITY};

/// Simulated seconds between two looks at what the water presses on. What gives
/// way was pressed too hard in two of them, one after the other: water that
/// closes the last air of a room knocks for a moment.
const LOOKS: f64 = 0.1;
/// How far a node's head moves until the walls about it are looked at, m.
const STIRS: f32 = 0.02;
/// The height that a wall bears its load over, m: what a matter stands is said
/// of whole panes and boards, and the foot of one is held by the rest.
const BEARS: f32 = 1.0;
/// How much more than it is said to stand its strongest voxels do. The weakest
/// stand just that, so a wall gives way there first.
const UNEVEN: f64 = 0.6;
/// What a voxel beside one that gave way stands of what it is said to: once a
/// pane has a hole, the rest of it goes while the water still presses.
const TORN: f32 = 0.6;
/// Maximum wall thickness in metres pushed out whole by water pressure.
/// At 0.25 m voxels this is 8 voxels.
const THROUGH_METRES: f32 = 2.0;
const MIN_THROUGH: usize = 8;
/// The fastest that a piece leaves at, m/s.
const FASTEST: f32 = 15.0;

/// A solid that is one piece, a door or a shutter, and goes as a whole.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// Which way its broad side looks, a metre long, and its square metres.
    pub normal: [f64; 3],
    pub area: f64,
    /// Pascals more on one side than on the other that it stands.
    pub stands: f32,
    /// The fine voxels it fills.
    pub voxels: Vec<[usize; 3]>,
}

/// A voxel that gave way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gave {
    pub voxel: [usize; 3],
    pub kind: u8,
    /// How it leaves, m/s: as the water does that comes after it.
    pub speed: [f32; 3],
}

/// A piece that gave way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Burst {
    pub piece: u64,
    pub speed: [f32; 3],
}

/// What gave way at one look.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Given {
    pub voxels: Vec<Gave>,
    pub pieces: Vec<Burst>,
}

impl Given {
    pub fn is_empty(&self) -> bool {
        self.voxels.is_empty() && self.pieces.is_empty()
    }
}

/// Faces of a wall at one height that bear the same load.
#[derive(Debug, Clone)]
struct Stretch {
    /// Which side of the air before it that it is on.
    side: usize,
    /// How many voxels through, and what so thick a wall of them stands, Pa.
    layers: usize,
    stands: f32,
    /// The height in voxels that it bears its load from, and the air before
    /// and behind it at each from there up.
    from: usize,
    bears: Vec<[Node; 2]>,
    /// The voxels it shows to the air before it.
    faces: Vec<[usize; 3]>,
}

/// What stands around the air of a cell and could give way.
#[derive(Debug, Clone, Default)]
struct Around {
    stretches: Vec<Stretch>,
    pieces: BTreeSet<u64>,
}

/// A face that gives way, by its voxel.
struct Over {
    voxel: [usize; 3],
    side: usize,
    layers: usize,
    net: f32,
}

/// What the water of a place presses on and what that stands. It takes no time
/// while the water rests and nothing is built or broken beside it.
#[derive(Debug, Clone)]
pub struct Walls {
    /// Metres along a voxel's side.
    edge: f32,
    /// What a wall one voxel thick of each kind stands, Pa. Infinite never
    /// gives way.
    stands: [f32; 256],
    weakest: f32,
    pieces: BTreeMap<u64, Piece>,
    /// Which piece a voxel is of.
    owner: HashMap<[usize; 3], u64>,
    /// What stands around the cells that were looked at, until it is another.
    around: HashMap<u32, Around>,
    /// The heads that nodes had when their walls were last looked at.
    looked: HashMap<NodeId, f32>,
    /// Cells to look at whatever their water does.
    again: BTreeSet<u32>,
    /// Voxels and pieces pressed too hard at the last look.
    strained: HashSet<([usize; 3], usize)>,
    bent: BTreeSet<u64>,
    /// What was told of, until it is something else.
    told: HashSet<[usize; 3]>,
    gone: BTreeSet<u64>,
    /// Solid voxels beside what gave way.
    torn: HashSet<[usize; 3]>,
    /// Seconds since the last look, and whether any passed that it is to see.
    since: f64,
    due: bool,
}

impl Walls {
    /// Of voxels with an `edge` in metres, all of which stand whatever comes.
    pub fn new(edge: f64) -> Self {
        Self {
            edge: edge as f32,
            stands: [f32::INFINITY; 256],
            weakest: f32::INFINITY,
            pieces: BTreeMap::new(),
            owner: HashMap::new(),
            around: HashMap::new(),
            looked: HashMap::new(),
            again: BTreeSet::new(),
            strained: HashSet::new(),
            bent: BTreeSet::new(),
            told: HashSet::new(),
            gone: BTreeSet::new(),
            torn: HashSet::new(),
            since: 0.0,
            due: false,
        }
    }

    /// Says what a wall one voxel thick of each kind stands, Pa. One twice as
    /// thick stands four times that.
    pub fn set_stands(&mut self, pockets: &Pockets, stands: [f32; 256]) {
        if stands != self.stands {
            self.stands = stands;
            self.weakest = stands.into_iter().fold(f32::INFINITY, f32::min);
            self.around.clear();
            self.again.extend(0..pockets.cell_count() as u32);
        }
    }

    /// Sets a solid that goes as a whole, or none in its place. If another of
    /// its id went, this one can go again.
    pub fn set_piece(&mut self, pockets: &Pockets, id: u64, piece: Option<Piece>) {
        self.gone.remove(&id);
        self.bent.remove(&id);
        self.put_piece(pockets, id, piece);
    }

    /// Says anew what a solid is as it is pressed on, where only its matter
    /// stands more or less than before: one that went stays gone.
    pub fn rate_piece(&mut self, pockets: &Pockets, id: u64, piece: Option<Piece>) {
        if self.pieces.get(&id) != piece.as_ref() {
            self.put_piece(pockets, id, piece);
        }
    }

    fn put_piece(&mut self, pockets: &Pockets, id: u64, piece: Option<Piece>) {
        if let Some(was) = self.pieces.remove(&id) {
            self.owner.retain(|_, of| *of != id);
            self.look_about(pockets, &was);
        }
        if let Some(piece) = piece {
            self.look_about(pockets, &piece);
            self.owner.extend(piece.voxels.iter().map(|at| (*at, id)));
            self.pieces.insert(id, piece);
        }
    }

    pub fn piece(&self, id: u64) -> Option<&Piece> {
        self.pieces.get(&id)
    }

    /// Takes a piece as gone until it is set again. False if it was before.
    pub fn goes(&mut self, id: u64) -> bool {
        self.gone.insert(id)
    }

    fn look_about(&mut self, pockets: &Pockets, piece: &Piece) {
        let cells = piece.voxels.iter().map(|at| cell_of(pockets, *at));
        let cells: BTreeSet<u32> = cells.collect();
        self.forget(pockets, &cells);
        self.again.extend(cells);
    }

    /// Takes in that voxels of some cells are others.
    pub fn edit(&mut self, is: &Pockets, change: &Change) {
        let stays = |voxel: &[usize; 3]| {
            let changed = change.cells.binary_search(&cell_of(is, *voxel)).is_ok();
            !changed || is.part_at(*voxel).is_some()
        };
        self.told.retain(stays);
        self.torn.retain(stays);
        self.forget(is, &change.cells);
        self.again.extend(&change.cells);
    }

    /// Maximum voxels through that a wall is pushed out whole at this voxel edge.
    fn through(&self) -> usize {
        ((THROUGH_METRES / self.edge).round() as usize).max(MIN_THROUGH)
    }

    /// How many cells away what stands about one reaches: through a wall to the
    /// air behind it, and up and down it.
    fn reach(&self, pockets: &Pockets) -> usize {
        (self.through() + 1)
            .max(self.bears())
            .div_ceil(pockets.side())
    }

    /// The voxels up a wall that bear a load.
    fn bears(&self) -> usize {
        ((BEARS / self.edge).round() as usize).max(1)
    }

    /// Forgets what stands about some cells, which are others now.
    fn forget<'a>(&mut self, pockets: &Pockets, cells: impl IntoIterator<Item = &'a u32>) {
        if self.around.is_empty() {
            return;
        }
        let reach = self.reach(pockets);
        for cell in cells {
            let at = pockets.cell_place(*cell);
            let low = at.map(|along| along.saturating_sub(reach));
            let high = [0, 1, 2].map(|axis| (at[axis] + reach + 1).min(pockets.dims()[axis]));
            for z in low[2]..high[2] {
                for y in low[1]..high[1] {
                    for x in low[0]..high[0] {
                        self.around.remove(&pockets.cell_at([x, y, z]));
                    }
                }
            }
        }
    }

    /// Whether anything is to be looked at though no water moves.
    pub fn waits(&self) -> bool {
        self.weakest.is_finite() && (self.due || !self.again.is_empty())
    }

    /// Lets time pass, and says what gave way in it.
    pub fn run(&mut self, pockets: &Pockets, water: &Water, seconds: f64) -> Given {
        self.since += seconds;
        // Also water that came to rest is looked at only then: what it presses
        // on may have less on it again by the second look.
        self.due = self.since < LOOKS;
        if self.due {
            return Given::default();
        }
        self.since = 0.0;
        self.look(pockets, water)
    }

    fn look(&mut self, pockets: &Pockets, water: &Water) -> Given {
        let mut given = Given::default();
        let mut cells = std::mem::take(&mut self.again);
        let strained = std::mem::take(&mut self.strained);
        let bent = std::mem::take(&mut self.bent);
        if self.weakest.is_infinite() {
            self.looked.clear();
            return given;
        }
        self.stirred(water, &mut cells);
        if cells.is_empty() {
            return given;
        }
        // Nothing under this has more on it than the highest water there is.
        let wet = water.nodes.iter().filter(|node| node.volume > 0.0);
        let top = wet.map(|node| node.head).fold(f32::NEG_INFINITY, f32::max);
        let (mut over, mut pressed) = (Vec::new(), BTreeSet::new());
        for cell in self.beside(pockets, &cells) {
            let lowest = pockets.cell_place(cell)[1] * pockets.side();
            let lowest = lowest.saturating_sub(self.bears()) as f32 * self.edge;
            if (top - lowest) * DENSITY * GRAVITY <= self.weakest * TORN {
                continue;
            }
            let around = match self.around.remove(&cell) {
                Some(around) => around,
                None => self.stand_around(pockets, cell),
            };
            for stretch in &around.stretches {
                self.weigh(water, stretch, &mut over);
            }
            pressed.extend(&around.pieces);
            self.around.insert(cell, around);
        }
        for Over {
            voxel,
            side,
            layers,
            net,
        } in over
        {
            if !strained.contains(&(voxel, side)) {
                self.strained.insert((voxel, side));
                self.again.insert(cell_of(pockets, voxel));
                continue;
            }
            let axis = side / 2;
            let mut speed = [0.0; 3];
            speed[axis] = if side % 2 == 1 {
                rushes(net)
            } else {
                -rushes(net)
            };
            let mut next = Some(voxel);
            for _ in 0..layers {
                let Some(at) = next else { break };
                next = step(pockets, at, side);
                let kind = kind_at(pockets, at);
                if let (Some(kind), true) = (kind, self.told.insert(at)) {
                    let beside = (0..6).filter_map(|side| step(pockets, at, side));
                    (self.torn).extend(beside.filter(|at| pockets.part_at(*at).is_some()));
                    self.forget(pockets, &[cell_of(pockets, at)]);
                    given.voxels.push(Gave {
                        voxel: at,
                        kind,
                        speed,
                    });
                }
            }
        }
        for id in pressed.difference(&self.gone.clone()) {
            let piece = &self.pieces[id];
            let net = self.on(pockets, water, piece);
            if f64::from(piece.stands) >= net.abs() {
                continue;
            }
            if !bent.contains(id) {
                self.again.insert(cell_of(pockets, piece.voxels[0]));
                self.bent.insert(*id);
                continue;
            }
            let speed = f64::from(rushes(net as f32));
            self.gone.insert(*id);
            given.pieces.push(Burst {
                piece: *id,
                speed: piece.normal.map(|along| (along * speed) as f32),
            });
        }
        given
    }

    /// Adds the cells whose water stands otherwise than when it was last looked
    /// at.
    fn stirred(&mut self, water: &Water, cells: &mut BTreeSet<u32>) {
        let mut stirs = |id: NodeId, by: f32, looked: &mut HashMap<NodeId, f32>| {
            let Some(Some(node)) = water.space.nodes().get(id as usize) else {
                looked.remove(&id);
                return;
            };
            let Some(pocket) = node.pocket else { return };
            let state = &water.nodes[id as usize];
            let head = if state.volume > 0.0 {
                state.head
            } else {
                node.floor
            };
            let was = looked.get(&id).copied().unwrap_or(node.floor);
            if (head - was).abs() > by {
                cells.insert(pocket.cell);
                looked.insert(id, head);
            }
        };
        for &id in &water.awake_nodes {
            stirs(id, STIRS, &mut self.looked);
        }
        // What came to rest is looked at once more, as it stays.
        let rests = |id: &&NodeId| {
            let state = water.nodes.get(**id as usize);
            !state.is_some_and(|node| node.awake)
        };
        let resting: Vec<NodeId> = self.looked.keys().filter(rests).copied().collect();
        for id in resting {
            stirs(id, 0.0, &mut self.looked);
        }
    }

    /// Some cells and those whose walls may have their water before or behind
    /// them.
    fn beside(&self, pockets: &Pockets, cells: &BTreeSet<u32>) -> BTreeSet<u32> {
        let reach = self.reach(pockets);
        let mut near = cells.clone();
        for cell in cells {
            let at = pockets.cell_place(*cell);
            for axis in 0..3 {
                let high = (at[axis] + reach + 1).min(pockets.dims()[axis]);
                near.extend((at[axis].saturating_sub(reach)..high).map(|along| {
                    let mut next = at;
                    next[axis] = along;
                    pockets.cell_at(next)
                }));
            }
        }
        near
    }

    /// Finds the faces of a stretch that are pressed too hard from before it.
    fn weigh(&self, water: &Water, stretch: &Stretch, over: &mut Vec<Over>) {
        let edge = self.edge;
        let upright = stretch.side / 2 != 1;
        let load: f32 = if upright {
            let nets = stretch.bears.iter().zip(stretch.from..).map(|(air, y)| {
                let [before, behind] = air.map(|air| press(water, air, y as f32 * edge, edge));
                before - behind
            });
            nets.sum::<f32>() / stretch.bears.len() as f32
        } else {
            // Of a floor its top counts, and of a ceiling its underside.
            let near = (stretch.from + usize::from(stretch.side == 3)) as f32 * edge;
            let through = stretch.layers as f32 * edge;
            let far = if stretch.side == 3 {
                near + through
            } else {
                near - through
            };
            let [before, behind] = stretch.bears[0];
            press(water, before, near, 0.0) - press(water, behind, far, 0.0)
        };
        if load <= stretch.stands * TORN {
            return;
        }
        for voxel in &stretch.faces {
            let mut stands = f64::from(stretch.stands);
            stands *= 1.0 + 0.5 * UNEVEN * (1.0 + uneven(*voxel));
            if self.torn.contains(voxel) {
                stands *= f64::from(TORN);
            }
            if f64::from(load) > stands {
                over.push(Over {
                    voxel: *voxel,
                    side: stretch.side,
                    layers: stretch.layers,
                    net: load,
                });
            }
        }
    }

    /// What presses along a piece's normal, as pascals on all of it.
    fn on(&self, pockets: &Pockets, water: &Water, piece: &Piece) -> f64 {
        let edge = self.edge;
        let mut force = 0.0;
        for voxel in &piece.voxels {
            for side in 0..6 {
                let beside = step(pockets, *voxel, side);
                let air = beside.and_then(|at| Some((pockets.pocket_at(at)?, at[1])));
                let Some((air, y)) = air else { continue };
                let push = f64::from(press(water, air, y as f32 * edge, edge));
                let way = if side % 2 == 1 { -1.0 } else { 1.0 };
                force += push * way * piece.normal[side / 2];
            }
        }
        force * f64::from(edge * edge) / piece.area
    }

    /// Finds what stands around the air of a cell.
    fn stand_around(&self, pockets: &Pockets, cell: u32) -> Around {
        let side = pockets.side();
        let mut around = Around::default();
        // Few cells have a wall that could give way at all.
        let gives = pockets.seams_of(cell).into_iter().any(|seam| {
            pockets.contacts_in(seam).iter().any(|contact| {
                let part = &pockets.parts(contact.part.cell)[usize::from(contact.part.index)];
                !contact.other_is_part
                    && contact.other.cell == cell
                    && self.stands[usize::from(part.material)].is_finite()
            })
        });
        if !gives {
            return around;
        }
        let corner = pockets.cell_place(cell).map(|along| along * side);
        let whole = pockets.parts(cell).is_empty();
        type Alike = (usize, usize, usize, u32, Vec<[Node; 2]>);
        let mut stretches: BTreeMap<Alike, Vec<[usize; 3]>> = BTreeMap::new();
        // Upright walls, by the side and the column of the air before them.
        let mut columns: BTreeSet<(usize, usize, usize)> = BTreeSet::new();
        for (index, label) in pockets.labels(cell).enumerate() {
            if matches!(label, Label::Part(_)) {
                continue;
            }
            let past = [index % side, index / side % side, index / (side * side)];
            let at = [0, 1, 2].map(|k| corner[k] + past[k]);
            for face in 0..6 {
                let (axis, high) = (face / 2, face % 2 == 1);
                // In a cell of nothing but air only its sides can be at a wall.
                if whole && past[axis] != if high { side - 1 } else { 0 } {
                    continue;
                }
                let next = step(pockets, at, face);
                let next = next.and_then(|next| Some((next, kind_at(pockets, next)?)));
                let Some((next, kind)) = next else { continue };
                if self.stands[usize::from(kind)].is_infinite() {
                    continue;
                }
                if let Some(piece) = self.owner.get(&next) {
                    around.pieces.insert(*piece);
                } else if axis != 1 {
                    columns.insert((face, at[0], at[2]));
                } else if let Some((layers, stands, air)) = self.wall(pockets, at, face) {
                    let alike = (face, at[1], layers, stands.to_bits(), vec![air]);
                    stretches.entry(alike).or_default().push(next);
                }
            }
        }
        let bears = self.bears();
        let lowest = corner[1].saturating_sub(bears);
        let highest = (corner[1] + side + bears).min(pockets.dims()[1] * side);
        for (face, x, z) in columns {
            let walls: Vec<_> = (lowest..highest)
                .map(|y| self.wall(pockets, [x, y, z], face))
                .collect();
            for y in corner[1]..corner[1] + side {
                let here = y - lowest;
                let Some((layers, stands, _)) = walls[here] else {
                    continue;
                };
                let same = |at: &usize| {
                    let wall = walls[*at];
                    wall.is_some_and(|wall| (wall.0, wall.1) == (layers, stands))
                };
                let below = (here.saturating_sub(bears)..here).rev();
                let above = here + 1..(here + bears + 1).min(walls.len());
                let first = below.take_while(same).last().unwrap_or(here);
                let last = above.take_while(same).last().unwrap_or(here) + 1;
                // As much of the wall as bears it, with this in the middle, or
                // up to where the wall ends.
                let middle = here.saturating_sub(bears / 2);
                let first = middle.min(last.saturating_sub(bears)).max(first);
                let last = last.min(first + bears);
                let air = walls[first..last].iter().flatten().map(|wall| wall.2);
                let alike = (
                    face,
                    lowest + first,
                    layers,
                    stands.to_bits(),
                    air.collect(),
                );
                let next = step(pockets, [x, y, z], face).expect("a wall in the place");
                stretches.entry(alike).or_default().push(next);
            }
        }
        let stretches = stretches.into_iter();
        around.stretches = stretches
            .map(|((side, from, layers, stands, bears), faces)| Stretch {
                side,
                layers,
                stands: f32::from_bits(stands),
                from,
                bears,
                faces,
            })
            .collect();
        around
    }

    /// The wall on a side of a voxel of air: how many voxels through, what it
    /// stands, and the air before and behind it. None where there is none, or
    /// one that holds: with ground behind it, or with what is a piece of its own
    /// or gave way in it. So does what stands at the place's edge, since nobody
    /// knows what is behind that.
    fn wall(
        &self,
        pockets: &Pockets,
        at: [usize; 3],
        side: usize,
    ) -> Option<(usize, f32, [Node; 2])> {
        let before = pockets.pocket_at(at)?;
        let (mut stands, mut next) = (0.0, at);
        for layers in 0..=self.through() {
            next = step(pockets, next, side)?;
            let Some(kind) = kind_at(pockets, next) else {
                let behind = pockets.pocket_at(next)?;
                return (layers > 0).then_some((layers, stands * layers as f32, [before, behind]));
            };
            let own = self.stands[usize::from(kind)];
            if own.is_infinite() || self.owner.contains_key(&next) || self.told.contains(&next) {
                return None;
            }
            stands += own;
        }
        None
    }
}

fn cell_of(pockets: &Pockets, voxel: [usize; 3]) -> u32 {
    pockets.cell_at(voxel.map(|along| along / pockets.side()))
}

/// What a solid voxel is of.
fn kind_at(pockets: &Pockets, at: [usize; 3]) -> Option<u8> {
    let part = pockets.part_at(at)?;
    Some(pockets.parts(part.cell)[usize::from(part.index)].material)
}

/// The voxel on a side of another: low and high along x, then y, then z. None
/// past the place's edge.
fn step(pockets: &Pockets, mut at: [usize; 3], side: usize) -> Option<[usize; 3]> {
    let axis = side / 2;
    at[axis] = if side % 2 == 1 {
        at[axis] + 1
    } else {
        at[axis].checked_sub(1)?
    };
    (at[axis] < pockets.dims()[axis] * pockets.side()).then_some(at)
}

/// What the water in some air presses with on an upright face `tall` metres high
/// from `foot` up, or, if that is nothing, at that height, Pa.
fn press(water: &Water, air: Node, foot: f32, tall: f32) -> f32 {
    let node = &water.nodes[water.space.id(air) as usize];
    if node.volume <= 0.0 {
        return 0.0;
    }
    let deep = (node.head - foot).max(0.0);
    let mean = if deep >= tall {
        deep - 0.5 * tall
    } else {
        0.5 * deep * deep / tall
    };
    // What falls does not press on what is beside it.
    mean * (1.0 - node.falling).max(0.0) * DENSITY * GRAVITY
}

/// How fast water comes through a hole that so many pascals press on, m/s.
fn rushes(net: f32) -> f32 {
    let speed = (2.0 * net.abs() / DENSITY).sqrt().min(FASTEST);
    speed.copysign(net)
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_pockets::{Pockets, Voxels};

    #[test]
    fn through_scales_with_physical_edge_and_recognizes_fine_walls() {
        assert_eq!(Walls::new(0.25).through(), 8);
        assert_eq!(Walls::new(0.125).through(), 16);
        assert_eq!(Walls::new(0.0625).through(), 32);
        assert_eq!(Walls::new(0.03125).through(), 64);

        // A 10-layer (0.625 m) wall at 6.25 cm edge exceeds the old hardcoded
        // THROUGH = 8, yet is recognized as a free wall separating two pockets.
        let mut voxels = Voxels::filled([48, 16, 16], 0);
        voxels.fill([0, 0, 0], [48, 1, 16], 1);
        voxels.fill([0, 15, 0], [48, 16, 16], 1);
        voxels.fill([0, 0, 0], [1, 16, 16], 1);
        voxels.fill([47, 0, 0], [48, 16, 16], 1);
        voxels.fill([0, 0, 0], [48, 16, 1], 1);
        voxels.fill([0, 0, 15], [48, 16, 16], 1);
        voxels.fill([19, 1, 1], [29, 15, 15], 2);
        let pockets = Pockets::read_with_widest(&voxels, 8, 8);
        let mut walls = Walls::new(0.0625);
        let mut stands = [f32::INFINITY; 256];
        stands[2] = 100.0;
        walls.set_stands(&pockets, stands);
        let found = walls.wall(&pockets, [18, 4, 8], 1);
        let Some((layers, stands, [before, behind])) = found else {
            panic!("10-layer wall at 6.25 cm edge should be detected as a free wall");
        };
        assert_eq!(layers, 10);
        assert_eq!(stands, 100.0 * 10.0 * 10.0);
        assert_ne!(before, behind);
    }
}
