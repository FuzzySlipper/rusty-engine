//! The air that nothing happens in, by the bodies it is connected in.
//!
//! A place has far more of it than of air that is awake, and an edit parts or
//! joins little of it. So a body keeps its number for as long as there is any
//! of it, and only what may no longer hang together is gone over: from each
//! side of what was touched at once, until all but one side of it have met or
//! run out. That one is as large as it may be and is left as it is.

use std::collections::{BTreeMap, HashMap, VecDeque};

use voxel_pockets::{Node, Pockets};

use crate::{
    cells::Cells,
    network::{Index, NONE},
    wind::Outdoors,
};

/// What a body of sleeping air is made of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Body {
    pub voxels: u64,
    /// The openings it has past the place's edge.
    pub ways_out: u32,
    /// It lies out of doors, as does all that does in one body: the wind is
    /// everywhere there.
    pub outdoors: bool,
}

impl Body {
    pub fn add(&mut self, of: Self) {
        self.voxels += of.voxels;
        self.ways_out += of.ways_out;
    }

    pub fn take(&mut self, of: Self) {
        self.voxels -= of.voxels;
        self.ways_out -= of.ways_out;
    }

    /// What one pocket adds to a body.
    pub fn of(pockets: &Pockets, node: Node) -> Self {
        let past = ways(pockets, node.cell)
            .into_iter()
            .skip(1)
            .filter(|(_, beyond)| beyond.is_none())
            .flat_map(|(seam, _)| pockets.openings_in(seam))
            .filter(|opening| [opening.low, opening.high].contains(&Some(node)));
        Self {
            voxels: pockets.pockets(node.cell)[usize::from(node.index)]
                .voxels
                .into(),
            ways_out: past.count() as u32,
            outdoors: false,
        }
    }
}

/// Sleeping air that hangs together, as far as it was gone over.
#[derive(Debug, Default)]
pub(crate) struct Front {
    pub nodes: Vec<Node>,
    /// Those of them not gone on from yet, by the body they were in. Where
    /// there are any once all is found, the rest of that body belongs here.
    next: BTreeMap<u32, VecDeque<Node>>,
}

impl Front {
    /// The body it goes on in without having been gone over.
    pub fn goes_on(&self) -> Option<u32> {
        self.next.keys().next().copied()
    }
}

/// How many pockets are gone on from at a time.
const STRIDE: usize = 16;

/// Finds what sleeping air hangs together about an edit, out of doors apart.
pub(crate) struct Joining<'a> {
    pockets: &'a Pockets,
    awake: &'a Cells,
    outdoors: Option<&'a Outdoors>,
    /// The bodies as they were, none for what was touched.
    air_of: &'a Index,
    fronts: Vec<Front>,
    /// The front that each went into, itself while it is one.
    into: Vec<usize>,
    found: HashMap<Node, usize>,
}

impl<'a> Joining<'a> {
    pub fn new(
        pockets: &'a Pockets,
        awake: &'a Cells,
        outdoors: Option<&'a Outdoors>,
        air_of: &'a Index,
    ) -> Self {
        Self {
            pockets,
            awake,
            outdoors,
            air_of,
            fronts: Vec::new(),
            into: Vec::new(),
            found: HashMap::new(),
        }
    }

    /// `loose` are the pockets that are in no body, `beside` those of bodies
    /// that may have been held together by them.
    pub fn find(
        mut self,
        loose: impl IntoIterator<Item = Node>,
        beside: impl IntoIterator<Item = Node>,
    ) -> Vec<Front> {
        for node in loose {
            let Some(mut front) = self.start(node) else {
                continue;
            };
            while let Some(node) = self.next_of(front, NONE) {
                front = self.go_on(front, node);
            }
        }
        for node in beside {
            self.start(node);
        }
        loop {
            let mut in_body: BTreeMap<u32, u32> = BTreeMap::new();
            for front in &self.fronts {
                for body in front.next.keys() {
                    *in_body.entry(*body).or_default() += 1;
                }
            }
            // Those that may yet meet in a body, and those that join two.
            let open: Vec<(usize, u32)> = (self.fronts.iter().enumerate())
                .flat_map(|(at, front)| front.next.keys().map(move |body| (at, front, *body)))
                .filter(|(_, front, body)| front.next.len() > 1 || in_body[body] > 1)
                .map(|(at, _, body)| (at, body))
                .collect();
            if open.is_empty() {
                return self.fronts;
            }
            for (mut front, body) in open {
                for _ in 0..STRIDE {
                    front = self.at(front);
                    let Some(node) = self.next_of(front, body) else {
                        break;
                    };
                    front = self.go_on(front, node);
                }
            }
        }
    }

    fn at(&self, mut front: usize) -> usize {
        while self.into[front] != front {
            front = self.into[front];
        }
        front
    }

    /// A front at a pocket that none has found yet and that lies in shelter,
    /// if there is any.
    fn start(&mut self, node: Node) -> Option<usize> {
        if self.found.contains_key(&node) || self.lies_out(node) {
            return None;
        }
        let front = self.fronts.len();
        self.fronts.push(Front::default());
        self.into.push(front);
        self.add(front, node);
        Some(front)
    }

    fn lies_out(&self, node: Node) -> bool {
        (self.outdoors).is_some_and(|outdoors| outdoors.holds(self.pockets, node))
    }

    fn add(&mut self, front: usize, node: Node) {
        self.found.insert(node, front);
        let body = self.air_of.cell(node.cell)[usize::from(node.index)];
        let front = &mut self.fronts[front];
        front.nodes.push(node);
        front.next.entry(body).or_default().push_back(node);
    }

    fn next_of(&mut self, front: usize, body: u32) -> Option<Node> {
        let next = &mut self.fronts[front].next;
        let node = next.get_mut(&body)?.pop_front();
        if node.is_none() {
            next.remove(&body);
        }
        node
    }

    /// Finds what a pocket opens on, and gives the front it is in then.
    fn go_on(&mut self, mut front: usize, node: Node) -> usize {
        for (seam, beyond) in ways(self.pockets, node.cell) {
            if beyond.is_some_and(|cell| self.awake.has(cell)) {
                continue;
            }
            for opening in self.pockets.openings_in(seam) {
                let to = match [opening.low, opening.high] {
                    [Some(low), Some(high)] if low == node => high,
                    [Some(low), Some(high)] if high == node => low,
                    _ => continue,
                };
                match self.found.get(&to) {
                    Some(other) => front = self.meet(front, *other),
                    None if self.lies_out(to) => {}
                    None => self.add(front, to),
                }
            }
        }
        front
    }

    fn meet(&mut self, one: usize, other: usize) -> usize {
        let (mut to, mut from) = (self.at(one), self.at(other));
        if to == from {
            return to;
        }
        if self.fronts[to].nodes.len() < self.fronts[from].nodes.len() {
            (to, from) = (from, to);
        }
        let gone = std::mem::take(&mut self.fronts[from]);
        self.into[from] = to;
        self.fronts[to].nodes.extend(gone.nodes);
        for (body, next) in gone.next {
            self.fronts[to].next.entry(body).or_default().extend(next);
        }
        to
    }
}

/// A cell's seams, each with the cell beyond it: none for what meets inside
/// the cell, which is the first, and past the place's edge.
pub(crate) fn ways(pockets: &Pockets, cell: u32) -> [(u32, Option<u32>); 7] {
    let (dims, place) = (pockets.dims(), pockets.cell_place(cell));
    let seams = pockets.seams_of(cell);
    let mut ways = [(seams[0], None); 7];
    let mut step = 1;
    for axis in 0..3 {
        let low = (place[axis] > 0).then(|| cell - step);
        let high = (place[axis] + 1 < dims[axis]).then(|| cell + step);
        ways[1 + 2 * axis] = (seams[1 + 2 * axis], low);
        ways[2 + 2 * axis] = (seams[2 + 2 * axis], high);
        step *= dims[axis] as u32;
    }
    ways
}
