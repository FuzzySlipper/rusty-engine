//! Reading cells and the faces between them from the fine voxels.

use std::num::NonZero;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use crate::facts::{
    Cell, Change, Contact, Face, Label, Moved, Node, Opening, Part, Pocket, Totals,
};
use crate::rooms::{rooms, Open};
use crate::{shared::Shared, Parting, Pockets, Voxels, AIR, MAX_SIDE};

impl Pockets {
    /// Reads every cell of `voxels`, `side` fine voxels along each edge, and
    /// parts the air where it narrows, whichever way the walls run.
    ///
    /// # Panics
    /// If `side` is 0 or over [`MAX_SIDE`], or does not divide the box.
    pub fn read(voxels: &Voxels, side: usize) -> Self {
        Self::read_by(voxels, side, Parting::Rooms)
    }

    /// The same with the air of a cell parted by less. For comparison.
    pub fn read_by(voxels: &Voxels, side: usize, parting: Parting) -> Self {
        assert!((1..=MAX_SIDE).contains(&side), "a side of {side} voxels");
        let size = voxels.size();
        assert!(
            size.iter().all(|along| along % side == 0 && *along > 0),
            "{size:?} voxels are not whole cells of {side}"
        );
        let dims = size.map(|along| along / side);
        let mut space = Self {
            side,
            dims,
            parting,
            cells: Shared::default(),
            faces: Default::default(),
            totals: Totals::default(),
        };
        let cells = spread(dims.iter().product(), |cell| {
            Arc::new(space.read_cell(voxels, cell as u32))
        });
        space.cells = cells.into();
        for axis in 0..3 {
            let [across, up, deep] = space.face_dims(axis);
            let faces = spread(across * up * deep, |face| {
                let at = [face % across, face / across % up, face / (across * up)];
                Arc::new(space.read_face(axis, at))
            });
            space.faces[axis] = faces.into();
        }
        space.totals = space.add_up();
        space
    }

    /// Reads the cells an edit touched again, with their faces, and says how
    /// their old pockets and parts are shared among the new. Rooms are told
    /// apart with the cells about their own, so those are read again too; most
    /// of them are what they were, and are none of the change.
    pub fn edit(&mut self, voxels: &Voxels, touched: impl IntoIterator<Item = u32>) -> Change {
        self.edit_with(voxels, touched, true)
    }

    /// The same for the touched cells alone, which costs a tenth and leaves the
    /// rooms of those about them as they were. For whoever edits many times in a
    /// row and calls [`Self::edit`] with all of them in the end.
    pub fn edit_alone(
        &mut self,
        voxels: &Voxels,
        touched: impl IntoIterator<Item = u32>,
    ) -> Change {
        self.edit_with(voxels, touched, false)
    }

    fn edit_with(
        &mut self,
        voxels: &Voxels,
        touched: impl IntoIterator<Item = u32>,
        about: bool,
    ) -> Change {
        let mut cells: Vec<u32> = touched.into_iter().collect();
        if about && self.parting == Parting::Rooms {
            let own = cells.clone();
            for cell in own {
                let place = self.cell_place(cell);
                let low = place.map(|along| along.saturating_sub(1));
                let high = [0, 1, 2].map(|axis| (place[axis] + 2).min(self.dims[axis]));
                // A cell of nothing but solid is what it is.
                let about = self.cells_in(low, high).into_iter();
                cells.extend(about.filter(|about| !self.pockets(*about).is_empty()));
            }
        }
        cells.sort_unstable();
        cells.dedup();
        let mut change = Change::default();
        for cell in cells {
            let new = self.read_cell(voxels, cell);
            if new == self.cells[cell as usize] {
                continue;
            }
            change.cells.push(cell);
            self.totals.add(new.totals());
            let old = self.cells.replace(cell as usize, new);
            self.totals.take(old.totals());
            share(
                cell,
                &old,
                &self.cells[cell as usize],
                self.side.pow(3),
                &mut change.pockets,
                &mut change.parts,
            );
        }
        for &cell in &change.cells {
            let at = self.cell_place(cell);
            for axis in 0..3 {
                self.read_face_again(axis, at);
                let mut next = at;
                next[axis] += 1;
                let beyond = (next[axis] < self.dims[axis]).then(|| self.cell_at(next));
                // It is the low face of the cell beyond.
                if !beyond.is_some_and(|cell| change.cells.binary_search(&cell).is_ok()) {
                    self.read_face_again(axis, next);
                }
            }
        }
        change
    }

    fn read_face_again(&mut self, axis: usize, at: [usize; 3]) {
        let new = self.read_face(axis, at);
        self.totals.add(new.totals());
        let index = self.face_index(axis, at);
        let old = self.faces[axis].replace(index, new);
        self.totals.take(old.totals());
    }

    /// The cells whose voxels the box from `min` up to but not with `max`
    /// reaches: what to pass to [`Self::edit`] after changing it.
    pub fn cells_of(&self, min: [usize; 3], max: [usize; 3]) -> Vec<u32> {
        self.cells_in(
            min.map(|along| along / self.side),
            max.map(|along| along.div_ceil(self.side)),
        )
    }

    fn cells_in(&self, min: [usize; 3], max: [usize; 3]) -> Vec<u32> {
        let mut cells = Vec::new();
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                for x in min[0]..max[0] {
                    cells.push(self.cell_at([x, y, z]));
                }
            }
        }
        cells
    }

    fn read_cell(&self, voxels: &Voxels, cell: u32) -> Cell {
        let side = self.side;
        let corner = self.cell_place(cell).map(|along| along * side);
        let count = side.pow(3);
        let mut materials = [AIR; MAX_SIDE.pow(3)];
        for z in 0..side {
            for y in 0..side {
                let from = voxels.index([corner[0], corner[1] + y, corner[2] + z]);
                materials[side * (y + side * z)..][..side]
                    .copy_from_slice(&voxels.materials()[from..from + side]);
            }
        }
        let materials = &materials[..count];

        let mut read = Cell::default();
        let uniform = materials.iter().all(|material| *material == materials[0]);
        let around =
            (self.parting == Parting::Rooms && !(uniform && materials[0] != AIR)).then(|| {
                // Walls that reach the space's edge go on beyond it.
                let size = voxels.size();
                let inside = |axis: usize, along: i64| {
                    (along + corner[axis] as i64).clamp(0, size[axis] as i64 - 1) as usize
                };
                let across = corner[0].checked_sub(side).map(|low| low..low + 3 * side);
                let across = across.filter(|across| across.end <= size[0]);
                Open::read(side, |y, z| {
                    let row = voxels.index([0, inside(1, y), inside(2, z)]);
                    let row = &voxels.materials()[row..row + size[0]];
                    match across.clone() {
                        Some(across) => open_in(&row[across]),
                        None => {
                            let x = |bit| inside(0, bit as i64 - side as i64);
                            let run: [u8; 3 * MAX_SIDE] = std::array::from_fn(|bit| row[x(bit)]);
                            open_in(&run[..3 * side])
                        }
                    }
                })
            });
        // A cell with no solid in it can still be where a doorway is, between
        // two that have.
        if uniform && !around.as_ref().is_some_and(Open::between) {
            let middle = corner.map(|along| along as f32 + side as f32 * 0.5);
            let mut by_layer = [0; MAX_SIDE];
            by_layer[..side].fill((side * side) as u16);
            let voxels = count as u32;
            if materials[0] == AIR {
                read.pockets.push(Pocket {
                    voxels,
                    by_layer,
                    middle,
                });
            } else {
                read.parts.push(Part {
                    material: materials[0],
                    voxels,
                    middle,
                });
            }
            return read;
        }

        // Which body each voxel is in, first as connected, then as parted.
        let mut bodies = Bodies {
            side,
            of: vec![UNREAD; count],
            count: 0,
        };
        let all: Vec<u16> = (0..count as u16).collect();
        let rooms = around.map(rooms);
        let one_room = |a: usize, b: usize| rooms.as_ref().is_none_or(|rooms| rooms[a] == rooms[b]);
        let mut found = bodies.connect(&all, |a, b| materials[a] == materials[b] && one_room(a, b));
        let mut whole = Vec::with_capacity(found.len());
        while let Some(body) = found.pop() {
            let cut = (self.parting != Parting::Joined && materials[usize::from(body[0])] == AIR)
                .then(|| bodies.narrows(&body))
                .flatten();
            let Some((axis, plane)) = cut else {
                whole.push(body);
                continue;
            };
            let along = |voxel: usize| voxel / side.pow(axis as u32) % side;
            for voxel in &body {
                bodies.of[usize::from(*voxel)] = UNREAD;
            }
            let (low, high): (Vec<u16>, Vec<u16>) = body
                .iter()
                .partition(|voxel| along(usize::from(**voxel)) < plane);
            found.extend(bodies.connect(&low, |_, _| true));
            found.extend(bodies.connect(&high, |_, _| true));
        }
        // In the order of their first voxels, whatever the order of finding.
        for body in &mut whole {
            body.sort_unstable();
        }
        whole.sort_unstable_by_key(|body| body[0]);
        let mut labels = vec![0; count];
        for body in &whole {
            let material = materials[usize::from(body[0])];
            let label = if material == AIR {
                Label::Pocket(read.pockets.len() as u16)
            } else {
                Label::Part(read.parts.len() as u16)
            };
            let mut by_layer = [0; MAX_SIDE];
            let mut places = [0.0_f32; 3];
            for voxel in body.iter().map(|voxel| usize::from(*voxel)) {
                labels[voxel] = label.pack();
                let at = [voxel % side, voxel / side % side, voxel / (side * side)];
                by_layer[at[1]] += 1;
                for (sum, along) in places.iter_mut().zip(at) {
                    *sum += along as f32;
                }
            }
            let voxels = body.len() as u32;
            let middle =
                [0, 1, 2].map(|axis| corner[axis] as f32 + 0.5 + places[axis] / voxels as f32);
            match label {
                Label::Pocket(_) => read.pockets.push(Pocket {
                    voxels,
                    by_layer,
                    middle,
                }),
                Label::Part(_) => read.parts.push(Part {
                    material,
                    voxels,
                    middle,
                }),
            }
        }
        read.labels = Some(labels.into_boxed_slice());
        let mut met = Meetings::default();
        for (axis, stride) in [1, side, side * side].into_iter().enumerate() {
            for voxel in 0..count {
                let along = voxel / stride % side;
                if along + 1 == side {
                    continue;
                }
                let (low, high) = (read.label(voxel), read.label(voxel + stride));
                let plane = (corner[axis] + along + 1) as f32;
                if let (Label::Pocket(low), Label::Pocket(high)) = (low, high) {
                    if low != high {
                        let [low, high] = [low, high].map(|index| Some(Node { cell, index }));
                        let layer = (axis != 1).then_some(voxel / side % side);
                        open(&mut read.openings, axis, plane, [low, high], layer);
                    }
                } else if low != high {
                    met.add(low, high, axis, plane, [&read, &read]);
                }
            }
        }
        read.contacts = met.contacts([cell, cell]);
        face_squarely(&mut read.openings);
        read
    }

    fn read_face(&self, axis: usize, at: [usize; 3]) -> Face {
        let side = self.side;
        let stride = [1, side, side * side][axis];
        let low = (at[axis] > 0).then(|| {
            let mut low = at;
            low[axis] -= 1;
            self.cell_at(low)
        });
        let high = (at[axis] < self.dims[axis]).then(|| self.cell_at(at));
        let outside = Cell::default();
        let sides =
            [low, high].map(|cell| cell.map_or(&outside, |cell| &self.cells[cell as usize]));
        let plane = (at[axis] * side) as f32;
        let mut met = Meetings::default();
        let mut openings: Vec<Opening> = Vec::new();
        for voxel in 0..side.pow(3) {
            if !(voxel / stride).is_multiple_of(side) {
                continue;
            }
            // A side face's layer is its height; a floor has none.
            let layer = (axis != 1).then_some(voxel / side % side);
            let labels = [
                low.map(|_| sides[0].label(voxel + stride * (side - 1))),
                high.map(|_| sides[1].label(voxel)),
            ];
            let air = labels.map(|label| match label {
                Some(Label::Pocket(index)) => Some(index),
                _ => None,
            });
            let closed = labels
                .iter()
                .any(|label| matches!(label, Some(Label::Part(_))));
            if closed {
                if let [Some(low), Some(high)] = labels {
                    met.add(low, high, axis, plane, sides);
                }
                continue;
            }
            let [low, high] = [(low, air[0]), (high, air[1])].map(|(cell, index)| {
                Some(Node {
                    cell: cell?,
                    index: index?,
                })
            });
            open(&mut openings, axis, plane, [low, high], layer);
        }
        let contacts = match (low, high) {
            (Some(low), Some(high)) => met.contacts([low, high]),
            _ => Vec::new(),
        };
        Face { openings, contacts }
    }
}

/// Reads `count` things in order, a large space's by half of the machine's
/// threads: the first reading of a building of 60 by 60 m takes one thread
/// seconds, and nothing flows there until it is done.
fn spread<T: Send>(count: usize, read: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = thread::available_parallelism().map_or(1, NonZero::get) / 2;
    let threads = threads.min(count / BATCH);
    if threads < 2 {
        return (0..count).map(read).collect();
    }
    // Rock is read at once and rooms are not, so each thread takes a batch when
    // it is done with its last.
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let from = next.fetch_add(BATCH, Ordering::Relaxed);
            if from >= count {
                return done;
            }
            let batch: Vec<T> = (from..(from + BATCH).min(count)).map(&read).collect();
            done.push((from, batch));
        }
    };
    let mut batches = thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(work)).collect();
        let mut batches = work();
        for other in others {
            batches.extend(other.join().expect("a reader panicked"));
        }
        batches
    });
    batches.sort_unstable_by_key(|(from, _)| *from);
    batches.into_iter().flat_map(|(_, batch)| batch).collect()
}

/// Cells or faces a thread reads at a time.
const BATCH: usize = 256;

const UNREAD: u16 = u16::MAX;

/// Air is parted where a plane between two layers of voxels is open for at
/// most this share of what is open somewhere on either side of it.
const NARROW: f32 = 0.75;
/// And only between bodies this wide, as a share of the cell's face: the
/// crannies of a heap of rubble are not rooms.
const WIDE: f32 = 0.125;

/// Adds one fine face to the opening between two pockets.
fn open(
    openings: &mut Vec<Opening>,
    axis: usize,
    plane: f32,
    [low, high]: [Option<Node>; 2],
    layer: Option<usize>,
) {
    let found = openings.iter_mut().position(|opening| {
        opening.low == low && opening.high == high && usize::from(opening.axis) == axis
    });
    let opening = match found {
        Some(found) => &mut openings[found],
        None => {
            openings.push(Opening {
                axis: axis as u8,
                plane,
                low,
                high,
                faces: 0,
                area: 0.0,
                by_layer: [0; MAX_SIDE],
            });
            openings.last_mut().expect("one was pushed")
        }
    };
    opening.faces += 1;
    opening.area += 1.0;
    opening.plane += (plane - opening.plane) / opening.faces as f32;
    if let Some(layer) = layer {
        opening.by_layer[layer] += 1;
    }
}

/// Which voxels of a run are air, as bits.
fn open_in(run: &[u8]) -> u64 {
    const LOW: u64 = u64::from_le_bytes([0x7f; 8]);
    const { assert!(AIR == 0) };
    let (eights, rest) = run.as_chunks::<8>();
    let mut open = 0;
    for (index, eight) in eights.iter().enumerate() {
        // The top bit of each byte that is 0, and those bits side by side.
        let eight = u64::from_le_bytes(*eight);
        let is_air = !(((eight & LOW) + LOW) | eight | LOW) >> 7;
        open |= (is_air.wrapping_mul(0x0102_0408_1020_4080) >> 56) << (8 * index);
    }
    let first = 8 * eights.len();
    for (index, &material) in rest.iter().enumerate() {
        open |= u64::from(material == AIR) << (first + index);
    }
    open
}

/// The bodies of a cell's voxels while they are found.
struct Bodies {
    side: usize,
    /// Each voxel's body, or [`UNREAD`].
    of: Vec<u16>,
    count: u16,
}

impl Bodies {
    /// Splits some voxels, all unread, into connected bodies.
    fn connect(&mut self, voxels: &[u16], same: impl Fn(usize, usize) -> bool) -> Vec<Vec<u16>> {
        // Marks the voxels that may be reached, so a body stays among them.
        const OURS: u16 = UNREAD - 1;
        for voxel in voxels {
            self.of[usize::from(*voxel)] = OURS;
        }
        let side = self.side;
        let mut bodies = Vec::new();
        for &seed in voxels {
            if self.of[usize::from(seed)] != OURS {
                continue;
            }
            let body = self.count;
            self.count += 1;
            self.of[usize::from(seed)] = body;
            let mut found = vec![seed];
            let mut next = 0;
            while let Some(&voxel) = found.get(next) {
                next += 1;
                let voxel = usize::from(voxel);
                for stride in [1, side, side * side] {
                    let along = voxel / stride % side;
                    for to in [
                        (along > 0).then(|| voxel - stride),
                        (along + 1 < side).then(|| voxel + stride),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if self.of[to] == OURS && same(voxel, to) {
                            self.of[to] = body;
                            found.push(to as u16);
                        }
                    }
                }
            }
            bodies.push(found);
        }
        bodies
    }

    /// The axis and plane where a body of air is narrowest, if it is narrow
    /// there: the first layer past the plane.
    fn narrows(&self, body: &[u16]) -> Option<(usize, usize)> {
        let side = self.side;
        let own = self.of[usize::from(body[0])];
        let mut best = None;
        let mut least = NARROW;
        for (axis, stride) in [1, side, side * side].into_iter().enumerate() {
            // The body's cross-section in each layer, and the faces it has
            // open from each layer to the next.
            let mut wide = [0_u16; MAX_SIDE];
            let mut faces = [0_u16; MAX_SIDE];
            for voxel in body.iter().map(|voxel| usize::from(*voxel)) {
                let along = voxel / stride % side;
                wide[along] += 1;
                if along + 1 < side && self.of[voxel + stride] == own {
                    faces[along] += 1;
                }
            }
            for plane in 1..side {
                let most = |layers: &[u16]| layers.iter().copied().max().unwrap_or(0);
                let around = most(&wide[..plane]).min(most(&wide[plane..side]));
                if f32::from(around) < WIDE * (side * side) as f32 {
                    continue;
                }
                let share = f32::from(faces[plane - 1]) / f32::from(around);
                if share < least || (share == least && best.is_none()) {
                    least = share;
                    best = Some((axis, plane));
                }
            }
        }
        best
    }
}

/// Gives the openings between two pockets of a cell the area they have
/// together: one that runs askew shows its faces along more than one axis.
fn face_squarely(openings: &mut [Opening]) {
    for index in 0..openings.len() {
        let pair = [openings[index].low, openings[index].high];
        let mut faces = [0.0_f32; 3];
        let mut all = 0.0;
        for opening in openings.iter() {
            let sign = match [opening.low, opening.high] {
                same if same == pair => 1.0,
                [low, high] if [high, low] == pair => -1.0,
                _ => continue,
            };
            faces[usize::from(opening.axis)] += sign * opening.faces as f32;
            all += opening.faces as f32;
        }
        let across = faces.iter().map(|along| along * along).sum::<f32>().sqrt();
        openings[index].area = openings[index].faces as f32 * across / all;
    }
}

/// The fine faces where solid meets something else, by pair.
#[derive(Default)]
struct Meetings {
    pairs: Vec<Meeting>,
}

struct Meeting {
    low: Label,
    high: Label,
    faces: u32,
    depths: [f32; 2],
}

impl Meetings {
    /// Adds the fine face at `plane` between two different nodes, unless
    /// both are air.
    fn add(&mut self, low: Label, high: Label, axis: usize, plane: f32, cells: [&Cell; 2]) {
        let depth = |label: Label, cell: &Cell| match label {
            Label::Part(index) => (cell.parts[usize::from(index)].middle[axis] - plane).abs(),
            Label::Pocket(_) => 0.0,
        };
        let depths = [depth(low, cells[0]), depth(high, cells[1])];
        let found = self
            .pairs
            .iter_mut()
            .find(|pair| pair.low == low && pair.high == high);
        match found {
            Some(pair) => {
                pair.faces += 1;
                pair.depths[0] += depths[0];
                pair.depths[1] += depths[1];
            }
            None => self.pairs.push(Meeting {
                low,
                high,
                faces: 1,
                depths,
            }),
        }
    }

    fn contacts(self, cells: [u32; 2]) -> Vec<Contact> {
        let mut contacts: Vec<Contact> = Vec::with_capacity(self.pairs.len());
        for pair in self.pairs {
            let area = pair.faces as f32;
            let [low, high] = [(pair.low, cells[0]), (pair.high, cells[1])];
            let depths = pair.depths.map(|depth| depth / area);
            let node = |(label, cell): (Label, u32)| match label {
                Label::Pocket(index) | Label::Part(index) => Node { cell, index },
            };
            let (part, other, depths) = match (low.0, high.0) {
                (Label::Part(_), _) => (low, high, depths),
                (_, Label::Part(_)) => (high, low, [depths[1], depths[0]]),
                _ => continue,
            };
            let contact = Contact {
                part: node(part),
                other: node(other),
                other_is_part: matches!(other.0, Label::Part(_)),
                faces: pair.faces,
                part_depth: depths[0],
                other_depth: depths[1],
            };
            // Inside a cell the same two meet from both sides.
            let same = contacts.iter_mut().find(|held| {
                held.other_is_part == contact.other_is_part
                    && ((held.part == contact.part && held.other == contact.other)
                        || (contact.other_is_part
                            && held.part == contact.other
                            && held.other == contact.part))
            });
            match same {
                Some(held) => {
                    let turned = held.part != contact.part;
                    let more = if turned {
                        [contact.other_depth, contact.part_depth]
                    } else {
                        [contact.part_depth, contact.other_depth]
                    };
                    let (old, new) = (held.faces as f32, contact.faces as f32);
                    let blend = |a: f32, b: f32| (a * old + b * new) / (old + new);
                    held.part_depth = blend(held.part_depth, more[0]);
                    held.other_depth = blend(held.other_depth, more[1]);
                    held.faces += contact.faces;
                }
                None => contacts.push(contact),
            }
        }
        contacts
    }
}

/// Counts the voxels every old node of a cell shares with every new one.
fn share(
    cell: u32,
    old: &Cell,
    new: &Cell,
    voxels: usize,
    pockets: &mut Vec<Moved>,
    parts: &mut Vec<Moved>,
) {
    let mut pairs: Vec<(Label, Label, u32)> = Vec::new();
    for voxel in 0..voxels {
        let (from, to) = (old.label(voxel), new.label(voxel));
        match pairs.iter_mut().find(|(a, b, _)| *a == from && *b == to) {
            Some((_, _, count)) => *count += 1,
            None => pairs.push((from, to, 1)),
        }
    }
    for (from, to, voxels) in pairs {
        let pocket = |label| match label {
            Label::Pocket(index) => Some(Node { cell, index }),
            Label::Part(_) => None,
        };
        let part = |label| match label {
            Label::Part(index) => Some(Node { cell, index }),
            Label::Pocket(_) => None,
        };
        for (moved, from, to) in [
            (&mut *pockets, pocket(from), pocket(to)),
            (&mut *parts, part(from), part(to)),
        ] {
            if from.is_some() || to.is_some() {
                moved.push(Moved { from, to, voxels });
            }
        }
    }
}
