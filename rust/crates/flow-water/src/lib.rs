//! Water that stands, falls and presses through a [`space::Space`].
//!
//! An experiment (#12263): the same water runs on every way of splitting a
//! cell into nodes, so that what differs between two runs is what the
//! geometry knew.
//!
//! # Model
//!
//! A node keeps a volume. How high it stands follows from the node's room at
//! each height, and a node filled past its volume presses with a head above
//! its top, [`Params::give`] of its volume for each metre, so connected
//! vessels level out without a global solve. A link keeps a speed:
//!
//! - **Side by side**, water over the opening's sill is driven by the level
//!   difference above it, layer by layer, held back by the speed it must gain
//!   (what arrives already moving that way is not made to gain it twice) and
//!   by Manning friction where it runs over a bed.
//! - **Downwards into air**, a pool drains at the rate its depth gives and a
//!   stream already falling goes on at its own speed. Water that rests on
//!   nothing presses on nothing beside it.
//! - **Between two full nodes one above the other**, it is driven by the
//!   difference of their heads, up or down.
//!
//! A step takes from one node exactly what it gives to another, and never more
//! than is there. Water enters and leaves only by [`Water::add`],
//! [`Water::take`] and the nodes [`Water::hold`] holds at a head.

#![forbid(unsafe_code)]

mod edit;
pub mod flip;
pub mod run;
pub mod scenes;
pub mod sheet;
pub mod skin;
pub mod space;

use space::{Link, LinkId, NodeId, Space, CELL_VOXELS, VOXEL_METRES};

pub use edit::Edited;

const LAYERS: usize = CELL_VOXELS;
const GRAVITY: f32 = 9.81;
/// How much of an opening a stream fills that comes to its sharp edges from
/// all round. The more of the way the opening takes up, the more it fills.
const SQUEEZE: f32 = 0.61;
/// The share of its energy that a stream keeps where it turns.
const TURN: f32 = 0.8;
/// The fastest that water falls through air, m/s.
const FALL_LIMIT: f32 = 12.0;
/// The highest head a filled node presses with above its top, m, so that a
/// block pushed into water shoves it aside instead of blowing it up.
const PRESS_LIMIT: f32 = 20.0;
/// A sheet thinner than this over a sill does not flow, m.
const FILM: f32 = 1.0e-3;
/// A node holding less than this share of its volume counts as dry.
const DRY: f64 = 1.0e-6;
/// The share of a head difference that one link may undo in a step.
const SWING: f32 = 0.3;
/// The most that a node's head may rise in a step from what flows in, m.
/// Water that closes the last air of a node would strike it like a hammer;
/// it is stopped as in a blow that nothing springs back from.
const BLOW: f32 = 0.5;
/// How much more than flows out may flow in besides: what streams through a
/// small node steadily is not stopped by its own unevenness.
const THROUGH: f32 = 1.3;
/// The share of a node under an opening that may be air when it counts as
/// full.
const NEARLY: f32 = 0.05;
/// Eddies smaller than a cell take the speed out of water that is slower than
/// this, m/s, or a flooded hall would swing to and fro for minutes.
const SLOW: f32 = 0.25;
/// How fast they do, for water that has all but stopped, 1/s.
const EDDIES: f32 = 0.1;
/// A node rests when less than this share of its volume passes through it in a
/// second and less than [`RISE`] stays: a centimetre and a fifth of a
/// millimetre a second in a cell a metre wide.
const PASS: f32 = 1.0e-2;
const RISE: f32 = 2.0e-4;
/// Steps between two looks at what has come to rest.
const REST_STEPS: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    /// The share of a full node's volume that it takes in for each metre of
    /// head: smaller is stiffer and needs a shorter step.
    pub give: f32,
    /// Manning roughness of the beds, s/m^(1/3).
    pub roughness: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            give: 0.004,
            roughness: 0.02,
        }
    }
}

/// What a point in the space meets.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    /// The point is under standing water.
    pub wet: bool,
    /// The height of the water's free surface over the point, or below it
    /// where the point is in the air of a node that holds water; none where
    /// none stands here.
    pub surface: Option<f32>,
    /// How deep under the surface the water presses like, m of water; zero in
    /// the air.
    pub pressure: f32,
    /// The share of the space here that falling water takes, when it rests
    /// on nothing.
    pub falling: f32,
    pub velocity: [f32; 3],
}

/// A node's water while its space is not there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Saved {
    pub cell: u32,
    /// One of its voxels: bit and layer in the cell's mask, `bit + 64 * layer`.
    pub voxel: u16,
    pub volume: f64,
}

/// What a step reads of a node's shape.
#[derive(Debug, Clone, Copy, Default)]
struct Basin {
    base: f32,
    floor: f32,
    top: f32,
    areas: [f32; LAYERS],
    volume: f32,
    /// The area of its lowest layer, and the share of it that is solid.
    foot: f32,
    bed: f32,
    /// How far it reaches along each axis.
    reach: [f32; 3],
}

#[derive(Debug, Clone, Copy, Default)]
struct NodeState {
    volume: f64,
    level: f32,
    head: f32,
    /// The area its surface rises over, or for a full node what rises alike.
    spread: f32,
    /// The share of its water that nothing carries.
    falling: f32,
    /// The mean speed of what flowed in, along each axis.
    through: [f32; 3],
    /// Water taken and given this step, m³.
    out: f32,
    into: f32,
    /// The share of what would flow in that it lets in.
    takes: f32,
    carried: [f32; 3],
    /// The volume at the last look at what rests.
    looked: f64,
    awake: bool,
    held: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct LinkState {
    /// From the first node to the second, m/s and m³/s.
    speed: f32,
    flow: f32,
    awake: bool,
}

/// The water of one space.
#[derive(Debug, Clone)]
pub struct Water {
    params: Params,
    basins: Vec<Basin>,
    nodes: Vec<NodeState>,
    links: Vec<LinkState>,
    /// Each node's links.
    joins: Vec<Vec<LinkId>>,
    awake_links: Vec<LinkId>,
    awake_nodes: Vec<NodeId>,
    /// What each held node has taken in from the space, m³, by its id.
    held: std::collections::BTreeMap<NodeId, f64>,
    steps: u32,
    time: f64,
}

impl Water {
    /// A dry space.
    pub fn new(space: &Space, params: Params) -> Self {
        let mut water = Self {
            params,
            basins: Vec::new(),
            nodes: Vec::new(),
            links: Vec::new(),
            joins: Vec::new(),
            awake_links: Vec::new(),
            awake_nodes: Vec::new(),
            held: Default::default(),
            steps: 0,
            time: 0.0,
        };
        water.make_room(space);
        for id in 0..space.nodes().len() as u32 {
            if space.nodes()[id as usize].is_some() {
                water.read_node(space, id);
            }
        }
        for id in 0..space.links().len() as u32 {
            if space.links()[id as usize].is_some() {
                water.join(space, id);
            }
        }
        water
    }

    /// A dry one of another space, at the same time.
    pub fn dry(&self, space: &Space) -> Self {
        Self {
            time: self.time,
            ..Self::new(space, self.params)
        }
    }

    /// The longest step that keeps pressure waves within a node of `edge`
    /// metres.
    pub fn stable_step(&self, edge: f32) -> f32 {
        0.3 * edge / (GRAVITY / self.params.give).sqrt()
    }

    pub fn time(&self) -> f64 {
        self.time
    }

    /// The water in every node that is not held, m³.
    pub fn volume(&self) -> f64 {
        let free = self.nodes.iter().filter(|node| !node.held);
        free.map(|node| node.volume).sum()
    }

    pub fn node_volume(&self, node: NodeId) -> f64 {
        self.nodes[node as usize].volume
    }

    /// How high a node's water stands.
    pub fn level(&self, node: NodeId) -> f32 {
        self.nodes[node as usize].level
    }

    /// The height a node's water presses like: its level, or above its top.
    pub fn head(&self, node: NodeId) -> f32 {
        self.nodes[node as usize].head
    }

    /// The share of a node's water that falls through it.
    pub fn falling(&self, node: NodeId) -> f32 {
        self.nodes[node as usize].falling
    }

    /// The speed and discharge through a link, from its first node to its
    /// second.
    pub fn flow(&self, link: LinkId) -> (f32, f32) {
        let link = &self.links[link as usize];
        (link.speed, link.flow)
    }

    /// The links a node has.
    pub fn links_of(&self, node: NodeId) -> &[LinkId] {
        &self.joins[node as usize]
    }

    /// Nodes and links the next step works on.
    pub fn awake(&self) -> (usize, usize) {
        (self.awake_nodes.len(), self.awake_links.len())
    }

    /// Bytes the water holds beside the space's geometry.
    pub fn bytes(&self) -> usize {
        use std::mem::size_of_val;
        size_of_val(&*self.basins)
            + size_of_val(&*self.nodes)
            + size_of_val(&*self.links)
            + size_of_val(&*self.joins)
            + self.joins.iter().map(|j| size_of_val(&**j)).sum::<usize>()
            + size_of_val(&*self.awake_links)
            + size_of_val(&*self.awake_nodes)
    }

    /// Pours water into a node.
    pub fn add(&mut self, node: NodeId, volume: f64) {
        self.nodes[node as usize].volume += volume;
        self.look(node);
        self.wake(node);
    }

    /// Takes up to `volume` out of a node and says how much there was.
    pub fn take(&mut self, node: NodeId, volume: f64) -> f64 {
        let taken = volume.min(self.nodes[node as usize].volume);
        self.nodes[node as usize].volume -= taken;
        self.look(node);
        self.wake(node);
        taken
    }

    /// Fills a node to a height and returns what that took.
    pub fn fill_to(&mut self, node: NodeId, height: f32) -> f64 {
        let volume = f64::from(self.volume_under(node, height));
        let added = volume - self.nodes[node as usize].volume;
        self.add(node, added);
        added
    }

    /// What to keep of the water while its space is not there: for each node
    /// that holds some, its lowest voxel and the volume. What flows stops.
    pub fn save(&self, space: &Space) -> Vec<Saved> {
        (space.nodes().iter().zip(&self.nodes))
            .filter(|(_, state)| !state.held && state.volume > 0.0)
            .filter_map(|(node, state)| {
                let node = node.as_ref()?;
                let layer = node.voxels.iter().position(|&word| word != 0)?;
                let bit = node.voxels[layer].trailing_zeros();
                Some(Saved {
                    cell: node.cell,
                    voxel: (bit + layer as u32 * 64) as u16,
                    volume: state.volume,
                })
            })
            .collect()
    }

    /// Pours back what was saved, into a space read again from its voxels,
    /// and returns what found none: a node's voxel was filled in meanwhile
    /// and nothing of its cell is open.
    pub fn restore(&mut self, space: &Space, saved: &[Saved]) -> f64 {
        let mut lost = 0.0;
        for part in saved {
            let voxel = usize::from(part.voxel);
            let (layer, bit) = (voxel / 64, voxel % 64);
            let nodes = space.cell_nodes(part.cell as usize);
            let holds = |&&id: &&NodeId| space.node(id).voxels[layer] >> bit & 1 == 1;
            match nodes.iter().find(holds).or(nodes.first()) {
                Some(&node) => self.add(node, part.volume),
                None => lost += part.volume,
            }
        }
        lost
    }

    /// Keeps a node at a head whatever flows through it: a sea, a supply, a
    /// drain (a head below its floor), or a neighbour that keeps the water
    /// itself. What it takes in is counted for [`Water::received`].
    pub fn hold(&mut self, node: NodeId, head: f32) {
        self.held.entry(node).or_insert(0.0);
        let volume = f64::from(self.volume_under(node, head));
        let state = &mut self.nodes[node as usize];
        state.held = true;
        let moved = (state.volume - volume).abs() > 1.0e-9;
        state.volume = volume;
        self.look(node);
        if moved {
            self.wake(node);
        }
    }

    /// What a held node has taken in since it was last asked, m³: negative
    /// where it gave.
    pub fn received(&mut self, node: NodeId) -> f64 {
        self.held.get_mut(&node).map_or(0.0, std::mem::take)
    }

    /// What the water is at a point.
    pub fn sample(&self, space: &Space, point: [f32; 3]) -> Option<Sample> {
        let voxel = space.voxel_at(point)?;
        let node = space.node_at(voxel)?;
        let (state, basin) = (&self.nodes[node as usize], &self.basins[node as usize]);
        let falling = state.falling > 0.5;
        let share = (state.volume as f32 / basin.volume).min(1.0);
        let wet = !falling && point[1] < state.level;
        let stands = !falling && f64::from(share) > DRY;
        Some(Sample {
            wet,
            surface: stands.then(|| {
                if share >= 1.0 {
                    self.surface_over(space, voxel, node)
                } else {
                    state.level
                }
            }),
            pressure: if wet { state.head - point[1] } else { 0.0 },
            falling: if falling { share } else { 0.0 },
            velocity: state.through,
        })
    }

    /// The free surface over a full node: up the voxel's own column while
    /// what is above is full too.
    fn surface_over(&self, space: &Space, mut voxel: [usize; 3], mut node: NodeId) -> f32 {
        let height = space.cells()[1] * LAYERS;
        while voxel[1] + 1 < height {
            voxel[1] += 1;
            match space.node_at(voxel) {
                None => return voxel[1] as f32 * VOXEL_METRES,
                Some(above) if above == node => {}
                Some(above) => {
                    let state = &self.nodes[above as usize];
                    if state.falling > 0.5 || state.volume <= 0.0 {
                        break;
                    }
                    node = above;
                    if (state.volume as f32) < self.basins[above as usize].volume {
                        break;
                    }
                }
            }
        }
        self.nodes[node as usize].level
    }

    fn make_room(&mut self, space: &Space) {
        self.basins.resize(space.nodes().len(), Basin::default());
        self.nodes.resize(space.nodes().len(), NodeState::default());
        self.joins.resize(space.nodes().len(), Vec::new());
        self.links.resize(space.links().len(), LinkState::default());
    }

    fn read_node(&mut self, space: &Space, id: NodeId) {
        let node = space.node(id);
        let [_, y, _] = space.cell_place(node.cell as usize);
        self.basins[id as usize] = Basin {
            base: (y * LAYERS) as f32 * VOXEL_METRES,
            floor: node.floor,
            top: node.top,
            areas: node.areas,
            volume: node.volume,
            foot: node
                .areas
                .into_iter()
                .find(|&area| area > 0.0)
                .unwrap_or(0.0),
            bed: 1.0,
            reach: node.reach,
        };
        self.look(id);
    }

    fn join(&mut self, space: &Space, id: LinkId) {
        let link = space.link(id);
        for node in link.nodes {
            self.joins[node as usize].push(id);
        }
        self.read_bed(space, link.nodes[1]);
    }

    /// The share of a node's lowest layer that is solid.
    fn read_bed(&mut self, space: &Space, node: NodeId) {
        let floor = self.basins[node as usize].floor;
        let open: f32 = (self.joins[node as usize].iter())
            .map(|&id| space.link(id))
            .filter(|link| link.axis == 1 && link.nodes[1] == node && link.sill <= floor)
            .map(|link| link.area)
            .sum();
        let basin = &mut self.basins[node as usize];
        basin.bed = (1.0 - open / basin.foot).clamp(0.0, 1.0);
    }

    /// The room under a height, and what presses above the top.
    fn volume_under(&self, node: NodeId, height: f32) -> f32 {
        let basin = &self.basins[node as usize];
        if height >= basin.top {
            return basin.volume * (1.0 + (height - basin.top) * self.params.give);
        }
        volume_below(basin, height)
    }

    /// Reads how high a node stands from what it holds.
    fn look(&mut self, node: NodeId) {
        let basin = &self.basins[node as usize];
        let state = &mut self.nodes[node as usize];
        let volume = state.volume as f32;
        if volume >= basin.volume {
            let over = (volume / basin.volume - 1.0) / self.params.give;
            state.level = basin.top;
            state.head = basin.top + over.min(PRESS_LIMIT);
            state.spread = basin.volume * self.params.give;
            return;
        }
        let mut left = volume;
        let mut height = basin.base;
        for area in basin.areas {
            let room = area * VOXEL_METRES;
            if area > 0.0 && left < room {
                state.level = height + left / area;
                state.head = state.level;
                state.spread = area;
                return;
            }
            left -= room;
            height += VOXEL_METRES;
        }
        state.level = basin.top;
        state.head = basin.top;
        state.spread = basin.foot;
    }

    fn wake(&mut self, node: NodeId) {
        let state = &mut self.nodes[node as usize];
        state.looked = f64::NEG_INFINITY;
        if !state.awake {
            state.awake = true;
            self.awake_nodes.push(node);
        }
        for at in 0..self.joins[node as usize].len() {
            self.wake_link(self.joins[node as usize][at]);
        }
    }

    fn wake_link(&mut self, link: LinkId) {
        let state = &mut self.links[link as usize];
        if !state.awake {
            state.awake = true;
            self.awake_links.push(link);
        }
    }

    /// Lets what has stopped moving rest, and wakes what it moves into.
    fn rest(&mut self, dt: f32) {
        let nodes = std::mem::take(&mut self.awake_nodes);
        for &link in &self.awake_links {
            self.links[link as usize].awake = false;
        }
        self.awake_links.clear();
        let mut moving = Vec::new();
        for &node in &nodes {
            let volume = self.basins[node as usize].volume;
            let state = &mut self.nodes[node as usize];
            state.awake = false;
            let moved = (state.volume - state.looked).abs();
            state.looked = state.volume;
            let still = moved <= f64::from(volume * RISE * REST_STEPS as f32 * dt)
                && state.into <= volume * PASS * dt;
            if !still && state.volume > 0.0 || moved.is_infinite() {
                moving.push(node);
            }
        }
        for node in moving {
            for at in 0..self.joins[node as usize].len() {
                self.wake_link(self.joins[node as usize][at]);
            }
            let state = &mut self.nodes[node as usize];
            if !state.awake {
                state.awake = true;
                self.awake_nodes.push(node);
            }
        }
    }

    /// Moves the water on by `dt` seconds, no longer than
    /// [`Water::stable_step`].
    pub fn step(&mut self, space: &Space, dt: f32) {
        if self.steps.is_multiple_of(REST_STEPS) {
            self.rest(dt);
        }
        self.steps += 1;
        self.time += f64::from(dt);
        // What rests on nothing.
        for at in 0..self.awake_links.len() {
            let id = self.awake_links[at];
            let link = space.link(id);
            for node in link.nodes {
                if !self.nodes[node as usize].awake {
                    self.nodes[node as usize].awake = true;
                    self.awake_nodes.push(node);
                }
            }
        }
        for &node in &self.awake_nodes {
            let state = &mut self.nodes[node as usize];
            state.falling = 0.0;
            state.out = 0.0;
            state.into = 0.0;
            state.carried = [0.0; 3];
        }
        for &id in &self.awake_links {
            let link = space.link(id);
            if link.axis != 1 {
                continue;
            }
            let [below, above] = link.nodes.map(|node| node as usize);
            if link.sill <= self.basins[above].floor && !self.reaches(below, link.sill) {
                self.nodes[above].falling += link.area / self.basins[above].foot;
            }
        }
        for at in 0..self.awake_links.len() {
            let id = self.awake_links[at];
            let link = space.link(id);
            let (speed, flow) = if link.axis == 1 {
                self.vertical(link, self.links[id as usize].speed, dt)
            } else {
                self.sideways(link, self.links[id as usize].speed, dt)
            };
            let state = &mut self.links[id as usize];
            state.speed = speed;
            state.flow = flow;
            let from = link.nodes[usize::from(flow < 0.0)];
            self.nodes[from as usize].out += flow.abs() * dt;
        }
        for &id in &self.awake_links {
            let link = space.link(id);
            let state = &mut self.links[id as usize];
            if state.flow == 0.0 {
                continue;
            }
            let back = usize::from(state.flow < 0.0);
            let (from, to) = (link.nodes[back] as usize, link.nodes[1 - back] as usize);
            let giver = &mut self.nodes[from];
            if !giver.held && f64::from(giver.out) > giver.volume {
                state.flow *= (giver.volume / f64::from(giver.out)) as f32;
            }
            let moved = state.flow.abs() * dt;
            // It brings the speed it came with, along the link and across it.
            let mut brought = giver.through;
            brought[link.axis as usize] = state.speed;
            let taker = &mut self.nodes[to];
            taker.into += moved;
            for (sum, speed) in taker.carried.iter_mut().zip(brought) {
                *sum += moved * speed;
            }
        }
        for &node in &self.awake_nodes {
            let full = self.basins[node as usize].volume;
            let state = &mut self.nodes[node as usize];
            let room = (full - state.volume as f32).max(0.0) + THROUGH * state.out;
            let takes = room + BLOW * self.params.give * full;
            state.takes = if state.held || state.into <= takes {
                1.0
            } else {
                takes / state.into
            };
        }
        // The volumes, in one place, so each gives exactly what the other
        // takes.
        for &id in &self.awake_links {
            let link = space.link(id);
            let state = &mut self.links[id as usize];
            if state.flow == 0.0 {
                continue;
            }
            let back = usize::from(state.flow < 0.0);
            let share = self.nodes[link.nodes[1 - back] as usize].takes;
            if share < 1.0 {
                self.nodes[link.nodes[back] as usize].out -= (1.0 - share) * state.flow.abs() * dt;
                state.flow *= share;
                state.speed *= share;
            }
            let moved = f64::from(state.flow) * f64::from(dt);
            for (node, moved) in [(link.nodes[0], -moved), (link.nodes[1], moved)] {
                let state = &mut self.nodes[node as usize];
                if state.held {
                    *self.held.get_mut(&node).expect("held") += moved;
                } else {
                    state.volume += moved;
                }
            }
        }
        for at in 0..self.awake_nodes.len() {
            let node = self.awake_nodes[at];
            let state = &mut self.nodes[node as usize];
            state.volume = state.volume.max(0.0);
            state.into *= state.takes;
            state.carried = state.carried.map(|sum| sum * state.takes);
            let turned = state.into.max(state.out);
            for axis in 0..3 {
                state.through[axis] = if turned > 0.0 {
                    state.carried[axis] / turned
                } else {
                    0.0
                };
            }
            let dry = state.volume <= f64::from(self.basins[node as usize].volume) * DRY;
            let first = !dry && state.looked <= 0.0;
            let gained = state.into - state.out;
            self.look(node);
            let full = self.basins[node as usize].volume;
            let state = &mut self.nodes[node as usize];
            if state.volume as f32 >= full {
                // Heads that swing from step to step die down.
                state.head = (state.head + 0.8 * gained / state.spread).max(state.level);
            }
            if first {
                self.nodes[node as usize].looked = f64::MIN_POSITIVE;
                for at in 0..self.joins[node as usize].len() {
                    self.wake_link(self.joins[node as usize][at]);
                }
            }
        }
    }

    /// Whether a node's water stands up to a height, or as good as: a little
    /// air under an opening neither starts a waterfall nor stops a stream.
    fn reaches(&self, node: usize, height: f32) -> bool {
        self.nodes[node].head >= height - NEARLY * (height - self.basins[node].floor)
    }

    /// What a metre of head a stream pays for the square of the speed it
    /// takes on through an opening of `area` out of a node: a half where the
    /// opening is as wide as the node's water, and more the more it squeezes.
    fn entry(&self, node: usize, axis: usize, area: f32) -> f32 {
        let basin = &self.basins[node];
        // A side opening meets the water that stands there, one in the floor
        // all that is above it.
        let held = if axis == 1 {
            basin.volume
        } else {
            (self.nodes[node].volume as f32).min(basin.volume)
        };
        let share = (area * basin.reach[axis] / held.max(f32::MIN_POSITIVE)).min(1.0);
        let fills = SQUEEZE + (1.0 - SQUEEZE) * share * share * share;
        0.5 / (fills * fills)
    }

    fn vertical(&self, link: &Link, speed: f32, dt: f32) -> (f32, f32) {
        let [low, high] = link.nodes.map(|node| node as usize);
        let (below, above) = (&self.nodes[low], &self.nodes[high]);
        let height = link.sill;
        let depth = (above.head - height).max(0.0);
        if self.reaches(low, height) {
            // Water on both sides, or pressing up into air.
            let drive = below.head - height.max(above.head);
            let up = drive > 0.0 || speed > 0.0;
            let from = if up { below } else { above };
            if depth <= 0.0 && drive <= 0.0 {
                return (0.0, 0.0);
            }
            let over = answer(link.area, link.length, below, above, dt) / link.length;
            let entry = self.entry(if up { low } else { high }, 1, link.area);
            let next = carry(
                speed,
                GRAVITY * drive * over,
                from,
                1,
                entry,
                eddies(speed, dt),
                over,
            );
            return (next, next * link.area);
        }
        let basin = &self.basins[high];
        let held = (above.volume as f32 - volume_below(basin, height)).max(0.0);
        if held <= 0.0 {
            return (0.0, 0.0);
        }
        // A pool drains as its depth drives it, and what already falls takes
        // the time its speed gives it.
        let arrives = (-above.through[1]).max(0.0);
        let drop = basin.top - height;
        let entry = self.entry(high, 1, link.area);
        let drains = (energy(above, 1) + GRAVITY * depth / entry).sqrt();
        let falls = (arrives * arrives + 2.0 * GRAVITY * drop).sqrt();
        let falls = falls.max(drains).min(FALL_LIMIT);
        let drains = drains.min(FALL_LIMIT);
        let pool = drains * link.area;
        let stream = held / drop * falls + 0.01 * link.area;
        let room = (volume_below(&self.basins[low], height) - below.volume as f32).max(0.0) / dt;
        let (falls, wants) = if pool < stream {
            (drains, pool)
        } else {
            (falls, stream)
        };
        let flow = wants.min(held / dt).min(room);
        let speed = if room < wants {
            // What finds little room keeps the speed it had and gains none.
            falls.min(speed.abs()).max(flow / link.area)
        } else {
            falls
        };
        (-speed, -flow)
    }

    fn sideways(&self, link: &Link, speed: f32, dt: f32) -> (f32, f32) {
        let ends = link.nodes.map(|node| &self.nodes[node as usize]);
        // A node that falls through does not press on what is beside it.
        let press = |node: &NodeState| node.head;
        let forward = press(ends[0]) >= press(ends[1]);
        let (from, to) = if forward {
            (ends[0], ends[1])
        } else {
            (ends[1], ends[0])
        };
        let upper = press(from);
        if upper - link.sill <= FILM {
            return (0.0, 0.0);
        }
        let base = self.basins[link.nodes[0] as usize].base;
        let (mut wet, mut drive, mut widest) = (0.0_f32, 0.0_f32, 0.0_f32);
        for (layer, &area) in link.areas.iter().enumerate() {
            if area <= 0.0 {
                continue;
            }
            let foot = base + layer as f32 * VOXEL_METRES;
            let share = ((upper - foot) / VOXEL_METRES).min(1.0);
            if share <= 0.0 {
                break;
            }
            wet += area * share;
            widest = widest.max(area);
            let middle = foot + 0.5 * share * VOXEL_METRES;
            drive += area * share * (upper - press(to).max(middle));
        }
        if wet <= 0.0 {
            return (0.0, 0.0);
        }
        drive *= (1.0 - from.falling).max(0.0) / wet;
        let sign = if forward { 1.0 } else { -1.0 };
        let axis = link.axis as usize;
        let bed =
            (self.basins[link.nodes[0] as usize].bed).max(self.basins[link.nodes[1] as usize].bed);
        let depth = wet * VOXEL_METRES / widest;
        let rough =
            GRAVITY * self.params.roughness * self.params.roughness * bed / depth.powf(4.0 / 3.0);
        let source = if speed >= 0.0 { ends[0] } else { ends[1] };
        let step = answer(wet, link.length, from, to, dt);
        let over = step / link.length;
        let gain = sign * GRAVITY * drive * over;
        let entry = self.entry(link.nodes[usize::from(speed < 0.0)] as usize, axis, wet);
        let drag = rough * step * speed.abs() + eddies(speed, dt);
        let next = carry(speed, gain, source, axis, entry, drag, over);
        (next, next * wet)
    }
}

/// The square of the speed that what flows into a node brings with it, as far
/// as it keeps it where it leaves along an axis.
fn energy(node: &NodeState, axis: usize) -> f32 {
    let all: f32 = node.through.iter().map(|way| way * way).sum();
    let along = node.through[axis] * node.through[axis];
    along + TURN * (all - along)
}

/// A link's speed a step on, given what the heads add to it.
///
/// Water that must speed up to get through pays for the speed it has not got
/// yet, whichever way it came; water that slows down pushes on what is ahead
/// of it with the speed it had that way.
fn carry(
    speed: f32,
    gain: f32,
    from: &NodeState,
    axis: usize,
    entry: f32,
    drag: f32,
    over: f32,
) -> f32 {
    let fast = speed.abs();
    let sign = if speed >= 0.0 { 1.0 } else { -1.0 };
    let along = (from.through[axis] * sign).max(0.0);
    let had = energy(from, axis);
    let (kept, paid) = if fast * fast > had {
        (entry * had, entry * fast)
    } else if fast < along {
        (fast * along, fast)
    } else {
        (0.0, 0.0)
    };
    (speed + gain + sign * kept * over) / (1.0 + paid * over + drag)
}

/// The share of its speed that slow water loses in a step to what turns
/// within its cell.
fn eddies(speed: f32, dt: f32) -> f32 {
    EDDIES * (1.0 - speed.abs() / SLOW).max(0.0) * dt
}

/// How far a link's speed goes on in a step of `dt`. Where the nodes at its
/// ends are so small that their heads would swing about within the step, it
/// goes a shorter way towards the same speed.
fn answer(area: f32, length: f32, a: &NodeState, b: &NodeState, dt: f32) -> f32 {
    let rise = |node: &NodeState| if node.held { 0.0 } else { 1.0 / node.spread };
    let swing = GRAVITY * dt / length * dt * area * (rise(a) + rise(b));
    dt * SWING / swing.max(SWING)
}

fn volume_below(basin: &Basin, height: f32) -> f32 {
    let mut sum = 0.0;
    for (layer, area) in basin.areas.iter().enumerate() {
        let share = (height - basin.base) / VOXEL_METRES - layer as f32;
        if share <= 0.0 {
            break;
        }
        sum += area * VOXEL_METRES * share.min(1.0);
    }
    sum
}
