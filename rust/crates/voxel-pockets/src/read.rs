//! Reading cells and the faces between them from the fine voxels.

use crate::facts::{Cell, Change, Contact, Face, Label, Moved, Node, Opening, Part, Pocket};
use crate::{Pockets, Voxels, AIR, MAX_SIDE};

impl Pockets {
    /// Reads every cell of `voxels`, `side` fine voxels along each edge.
    ///
    /// # Panics
    /// If `side` is 0 or over [`MAX_SIDE`], or does not divide the box.
    pub fn read(voxels: &Voxels, side: usize) -> Self {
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
            cells: Vec::new(),
            faces: [0, 1, 2].map(|axis| {
                let mut faces = dims;
                faces[axis] += 1;
                vec![Face::default(); faces.iter().product()]
            }),
        };
        space.cells = (0..dims.iter().product::<usize>())
            .map(|cell| space.read_cell(voxels, cell as u32))
            .collect();
        for axis in 0..3 {
            let mut last = dims;
            last[axis] += 1;
            for z in 0..last[2] {
                for y in 0..last[1] {
                    for x in 0..last[0] {
                        space.read_face(axis, [x, y, z]);
                    }
                }
            }
        }
        space
    }

    /// Reads the cells an edit touched again, with their faces, and says how
    /// their old pockets and parts are shared among the new.
    pub fn edit(&mut self, voxels: &Voxels, touched: impl IntoIterator<Item = u32>) -> Change {
        let mut cells: Vec<u32> = touched.into_iter().collect();
        cells.sort_unstable();
        cells.dedup();
        let mut change = Change {
            cells,
            ..Change::default()
        };
        for &cell in &change.cells {
            let new = self.read_cell(voxels, cell);
            let old = std::mem::replace(&mut self.cells[cell as usize], new);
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
                self.read_face(axis, at);
                let mut next = at;
                next[axis] += 1;
                self.read_face(axis, next);
            }
        }
        change
    }

    /// The cells whose voxels the box from `min` up to but not with `max`
    /// reaches: what to pass to [`Self::edit`] after changing it.
    pub fn cells_of(&self, min: [usize; 3], max: [usize; 3]) -> Vec<u32> {
        let mut cells = Vec::new();
        let range = |axis: usize| min[axis] / self.side..max[axis].div_ceil(self.side);
        for z in range(2) {
            for y in range(1) {
                for x in range(0) {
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
        let whole = materials.iter().all(|material| *material == materials[0]);
        let mut labels = vec![UNREAD; if whole { 0 } else { count }];
        let mut stack = Vec::new();
        for seed in 0..if whole { 1 } else { count } {
            if !whole && labels[seed] != UNREAD {
                continue;
            }
            let material = materials[seed];
            let label = if material == AIR {
                Label::Pocket(read.pockets.len() as u16)
            } else {
                Label::Part(read.parts.len() as u16)
            };
            let mut found = Sum::default();
            if whole {
                found.by_layer[..side].fill((side * side) as u16);
                found.voxels = count as u32;
                found.places = [count as f32 * (side - 1) as f32 * 0.5; 3];
            } else {
                labels[seed] = label.pack();
                stack.push(seed);
                while let Some(voxel) = stack.pop() {
                    let at = [voxel % side, voxel / side % side, voxel / (side * side)];
                    found.add(at);
                    for (axis, stride) in [1, side, side * side].into_iter().enumerate() {
                        if at[axis] > 0 {
                            visit(
                                voxel - stride,
                                material,
                                materials,
                                &mut labels,
                                label,
                                &mut stack,
                            );
                        }
                        if at[axis] + 1 < side {
                            visit(
                                voxel + stride,
                                material,
                                materials,
                                &mut labels,
                                label,
                                &mut stack,
                            );
                        }
                    }
                }
            }
            let middle = [0, 1, 2]
                .map(|axis| corner[axis] as f32 + 0.5 + found.places[axis] / found.voxels as f32);
            match label {
                Label::Pocket(_) => read.pockets.push(Pocket {
                    voxels: found.voxels,
                    by_layer: found.by_layer,
                    middle,
                }),
                Label::Part(_) => read.parts.push(Part {
                    material,
                    voxels: found.voxels,
                    middle,
                }),
            }
        }
        if whole {
            return read;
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
                if low != high {
                    met.add(
                        low,
                        high,
                        axis,
                        (corner[axis] + along + 1) as f32,
                        [&read, &read],
                    );
                }
            }
        }
        read.contacts = met.contacts([cell, cell]);
        read
    }

    fn read_face(&mut self, axis: usize, at: [usize; 3]) {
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
            let layer = if axis == 1 { 0 } else { voxel / side % side };
            let labels = [
                low.map(|_| sides[0].label(voxel + stride * (side - 1))),
                high.map(|_| sides[1].label(voxel)),
            ];
            let open = labels.map(|label| match label {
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
            let [low, high] = [(low, open[0]), (high, open[1])].map(|(cell, index)| {
                Some(Node {
                    cell: cell?,
                    index: index?,
                })
            });
            let opening = match openings
                .iter_mut()
                .position(|opening| opening.low == low && opening.high == high)
            {
                Some(found) => &mut openings[found],
                None => {
                    openings.push(Opening {
                        axis: axis as u8,
                        low,
                        high,
                        faces: 0,
                        by_layer: [0; MAX_SIDE],
                    });
                    openings.last_mut().expect("one was pushed")
                }
            };
            opening.faces += 1;
            if axis != 1 {
                opening.by_layer[layer] += 1;
            }
        }
        let contacts = match (low, high) {
            (Some(low), Some(high)) => met.contacts([low, high]),
            _ => Vec::new(),
        };
        let index = self.face_index(axis, at);
        self.faces[axis][index] = Face { openings, contacts };
    }
}

const UNREAD: u16 = u16::MAX / 2;

fn visit(
    next: usize,
    material: u8,
    materials: &[u8],
    labels: &mut [u16],
    label: Label,
    stack: &mut Vec<usize>,
) {
    if labels[next] == UNREAD && materials[next] == material {
        labels[next] = label.pack();
        stack.push(next);
    }
}

#[derive(Default)]
struct Sum {
    voxels: u32,
    by_layer: [u16; MAX_SIDE],
    places: [f32; 3],
}

impl Sum {
    fn add(&mut self, at: [usize; 3]) {
        self.voxels += 1;
        self.by_layer[at[1]] += 1;
        for (sum, along) in self.places.iter_mut().zip(at) {
            *sum += along as f32;
        }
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
