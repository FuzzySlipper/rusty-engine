use std::collections::BTreeMap;

use voxel_pockets::Pockets;

use crate::{
    rain::Rain,
    sources::{Outside, Spring},
    space::{Link, LinkId, Node, NodeId, Space},
    GRAVITY,
};

/// The share of a full node's volume that it takes in for each metre of head:
/// smaller is stiffer and needs a shorter step.
const GIVE: f32 = 0.004;
/// The share of its energy that a stream keeps where it turns.
const TURN: f32 = 0.8;
/// The fastest that water falls through air, m/s.
const FALL_LIMIT: f32 = 12.0;
/// The highest head a filled node presses with above its top, m, so that a
/// block pushed into water shoves it aside instead of blowing it up.
const PRESS_LIMIT: f32 = 20.0;
/// A sheet thinner than this over a sill does not flow, m.
pub(crate) const FILM: f32 = 1.0e-3;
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
/// The longest step, s.
const LONGEST_STEP: f32 = 1.0 / 60.0;
/// Manning's roughness of the beds, s/m^(1/3): between smooth concrete and
/// rough rock.
const ROUGHNESS: f32 = 0.02;

/// All the water a place has had, m³. What is in it is what was given less
/// the rest.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Account {
    /// Fed, poured, filled and brought back.
    pub given: f64,
    /// Drained by what the product takes.
    pub taken: f64,
    /// Gone out past the place's edge, less what came in there.
    pub left: f64,
    /// Shut into solid, with nowhere to go.
    pub lost: f64,
}

/// A node's water, to bring it back by.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Saved {
    pub cell: u32,
    /// One of its voxels, x fastest, then y, then z in the cell.
    pub voxel: u32,
    pub volume: f64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NodeState {
    pub(crate) volume: f64,
    /// How high it stands, and the height it presses like.
    pub(crate) level: f32,
    pub(crate) head: f32,
    /// The volume a metre of head takes, m².
    spread: f32,
    /// The share of its water that nothing carries.
    pub(crate) falling: f32,
    /// The mean speed of what flowed in, along each axis.
    pub(crate) through: [f32; 3],
    /// Water taken and given this step, m³.
    pub(crate) out: f32,
    into: f32,
    /// The share of what would flow in that it lets in.
    takes: f32,
    carried: [f32; 3],
    /// The volume at the last look at what rests.
    looked: f64,
    pub(crate) awake: bool,
    /// Kept at its head whatever flows through it: past the place's edge.
    pub(crate) held: bool,
    /// Whether what it stands for goes on, so that waves run out into it.
    pub(crate) goes_on: bool,
    /// The share of what was last asked of it in a step that it had not, if
    /// held.
    pub(crate) short: f32,
}

impl NodeState {
    /// Sets a held node's water; one that has none to give stands below what
    /// it presses at.
    pub(crate) fn hold(&mut self, head: f32, gives: bool) {
        self.head = head;
        self.level = if gives { head } else { f32::NEG_INFINITY };
    }

    /// Whether it is held and has nothing to give.
    fn spent(&self) -> bool {
        self.held && self.level < self.head
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct LinkState {
    /// From the first node to the second, m/s and m³/s.
    pub(crate) speed: f32,
    pub(crate) flow: f32,
    pub(crate) awake: bool,
}

/// The water of one place.
#[derive(Debug, Clone)]
pub struct Water {
    pub(crate) space: Space,
    pub(crate) nodes: Vec<NodeState>,
    pub(crate) links: Vec<LinkState>,
    pub(crate) awake_links: Vec<LinkId>,
    pub(crate) awake_nodes: Vec<NodeId>,
    pub(crate) springs: BTreeMap<u64, Spring>,
    pub(crate) rain: Option<Rain>,
    pub(crate) outsides: BTreeMap<u64, Outside>,
    /// What ever went out on each account of an outside, m³.
    pub(crate) crossed: BTreeMap<u64, f64>,
    /// The nodes past the edge, and whose outside each is.
    pub(crate) past: BTreeMap<NodeId, Option<u64>>,
    pub(crate) account: Account,
    steps: u32,
    time: f64,
    owed: f64,
}

impl Water {
    /// A dry place. `edge` is a fine voxel's, in metres.
    pub fn new(pockets: &Pockets, edge: f64) -> Self {
        let mut water = Self {
            space: Space::new(pockets, edge as f32),
            nodes: Vec::new(),
            links: Vec::new(),
            awake_links: Vec::new(),
            awake_nodes: Vec::new(),
            springs: BTreeMap::new(),
            rain: None,
            outsides: BTreeMap::new(),
            crossed: BTreeMap::new(),
            past: BTreeMap::new(),
            account: Account::default(),
            steps: 0,
            time: 0.0,
            owed: 0.0,
        };
        water.make_room();
        for id in 0..water.space.nodes().len() as u32 {
            water.read_node(id);
        }
        water
    }

    pub fn space(&self) -> &Space {
        &self.space
    }

    /// Seconds in a step: the longest that keeps pressure waves within a
    /// cell.
    pub fn step_seconds(&self) -> f32 {
        let wave = (GRAVITY / GIVE).sqrt();
        (0.3 * self.space.cell() / wave).min(LONGEST_STEP)
    }

    /// Runs admitted time in whole steps, the rest waiting for the next call,
    /// and says how many.
    pub fn run(&mut self, seconds: f64) -> u32 {
        let dt = f64::from(self.step_seconds());
        self.owed += seconds;
        let steps = (self.owed / dt + 1.0e-6) as u32;
        for _ in 0..steps {
            self.step(dt as f32);
        }
        self.owed -= f64::from(steps) * dt;
        steps
    }

    /// Whether nothing moves and nothing is fed or drained.
    pub fn rests(&self) -> bool {
        self.awake_nodes.is_empty()
            && !self.rained_on()
            && !self.springs.values().any(|spring| spring.runs)
    }

    /// Seconds it has run.
    pub fn time(&self) -> f64 {
        self.time
    }

    pub fn account(&self) -> Account {
        self.account
    }

    /// The water in the place, m³.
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

    /// Nodes and links the next step works on.
    pub fn awake(&self) -> (usize, usize) {
        (self.awake_nodes.len(), self.awake_links.len())
    }

    /// Bytes the water and its geometry hold.
    pub fn bytes(&self) -> usize {
        use std::mem::size_of_val;
        self.space.bytes()
            + size_of_val(&*self.nodes)
            + size_of_val(&*self.links)
            + size_of_val(&*self.awake_links)
            + size_of_val(&*self.awake_nodes)
    }

    /// Puts water into a node.
    pub(crate) fn add(&mut self, node: NodeId, volume: f64) {
        self.nodes[node as usize].volume += volume;
        self.look(node);
        self.wake(node);
    }

    /// Takes up to `volume` out of a node and says how much there was.
    pub(crate) fn take(&mut self, node: NodeId, volume: f64) -> f64 {
        let taken = volume.min(self.nodes[node as usize].volume);
        self.add(node, -taken);
        taken
    }

    /// Pours back what was saved. What finds its cell filled in meanwhile is
    /// counted as lost.
    pub fn restore(&mut self, pockets: &Pockets, saved: &[Saved]) {
        let side = self.space.side();
        for part in saved {
            self.account.given += part.volume;
            if part.cell as usize >= pockets.cell_count() || part.voxel as usize >= side.pow(3) {
                self.account.lost += part.volume;
                continue;
            }
            let voxel = part.voxel as usize;
            let at = [voxel % side, voxel / side % side, voxel / (side * side)];
            let corner = self.space.cell_place(part.cell).map(|along| along * side);
            let pocket = pockets.pocket_at([0, 1, 2].map(|k| corner[k] + at[k]));
            let node = pocket.map(|pocket| self.space.id(pocket));
            match node.or(self.space.cell_nodes(part.cell).first().copied()) {
                Some(node) => self.add(node, part.volume),
                None => self.account.lost += part.volume,
            }
        }
    }

    pub(crate) fn make_room(&mut self) {
        let (nodes, links) = (self.space.nodes().len(), self.space.links().len());
        self.nodes.resize(nodes, NodeState::default());
        self.links.resize(links, LinkState::default());
    }

    /// Starts a node that was just read, dry; one past the edge is held.
    pub(crate) fn read_node(&mut self, id: NodeId) {
        let Some(node) = &self.space.nodes()[id as usize] else {
            return;
        };
        self.nodes[id as usize] = NodeState::default();
        if node.pocket.is_none() {
            self.read_outside(id);
        } else {
            self.look(id);
        }
    }

    /// The room under a height, and what presses above the top.
    pub(crate) fn volume_under(&self, node: NodeId, height: f32) -> f32 {
        let node = self.space.node(node);
        if height >= node.top {
            return node.volume * (1.0 + (height - node.top) * GIVE);
        }
        node.volume_below(height)
    }

    /// Reads how high a node stands from what it holds.
    pub(crate) fn look(&mut self, id: NodeId) {
        let node = self.space.node(id);
        let state = &mut self.nodes[id as usize];
        let volume = state.volume as f32;
        if volume >= node.volume {
            let over = (volume / node.volume - 1.0) / GIVE;
            state.level = node.top;
            state.head = node.top + over.min(PRESS_LIMIT);
            state.spread = node.volume * GIVE;
        } else {
            (state.level, state.spread) = node.level_of(volume);
            state.head = state.level;
        }
    }

    pub(crate) fn wake(&mut self, node: NodeId) {
        let state = &mut self.nodes[node as usize];
        state.looked = f64::NEG_INFINITY;
        if !state.awake {
            state.awake = true;
            self.awake_nodes.push(node);
        }
        self.wake_links_of(node);
    }

    fn wake_links_of(&mut self, node: NodeId) {
        for &link in self.space.links_of(node) {
            let state = &mut self.links[link as usize];
            if !state.awake {
                state.awake = true;
                self.awake_links.push(link);
            }
        }
    }

    /// Lets what has stopped moving rest, and wakes what it moves into.
    fn rest(&mut self, dt: f32) {
        let nodes = std::mem::take(&mut self.awake_nodes);
        for &link in &self.awake_links {
            self.links[link as usize].awake = false;
        }
        let was = std::mem::take(&mut self.awake_links);
        let mut moving = Vec::new();
        for &node in &nodes {
            let volume = self.space.node(node).volume;
            let state = &mut self.nodes[node as usize];
            state.awake = false;
            if state.held {
                // What stands past the edge moves on its own account only
                // when it was just set.
                if std::mem::take(&mut state.looked).is_infinite() {
                    moving.push(node);
                }
                continue;
            }
            let moved = (state.volume - state.looked).abs();
            state.looked = state.volume;
            let still = moved <= f64::from(volume * RISE * REST_STEPS as f32 * dt)
                && state.into <= volume * PASS * dt;
            if !still && state.volume > 0.0 || moved.is_infinite() {
                moving.push(node);
            }
        }
        for node in moving {
            self.wake_links_of(node);
            let state = &mut self.nodes[node as usize];
            if !state.awake {
                state.awake = true;
                self.awake_nodes.push(node);
            }
        }
        // What rests does not flow, for those who ask.
        for link in was {
            let state = &mut self.links[link as usize];
            if !state.awake {
                *state = LinkState::default();
            }
        }
    }

    /// Moves the water on by `dt` seconds.
    fn step(&mut self, dt: f32) {
        self.time += f64::from(dt);
        self.run_springs(dt);
        self.run_rain(dt);
        if self.steps.is_multiple_of(REST_STEPS) {
            self.rest(dt);
        }
        self.steps = self.steps.wrapping_add(1);
        self.move_pools();
        for at in 0..self.awake_links.len() {
            for node in self.space.link(self.awake_links[at]).nodes {
                let state = &mut self.nodes[node as usize];
                if !state.awake {
                    state.awake = true;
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
        // What rests on nothing.
        for &id in &self.awake_links {
            let link = self.space.link(id);
            if link.axis != 1 {
                continue;
            }
            let [below, above] = link.nodes;
            let node = self.space.node(above);
            if link.sill <= node.floor && !self.reaches(below, link.sill) {
                self.nodes[above as usize].falling += link.area / node.foot;
            }
        }
        for at in 0..self.awake_links.len() {
            let id = self.awake_links[at];
            let link = self.space.link(id);
            let was = self.links[id as usize].speed;
            let (speed, flow) = if link.axis == 1 {
                self.vertical(link, was, dt)
            } else {
                self.sideways(link, was, dt)
            };
            let from = link.nodes[usize::from(flow < 0.0)];
            let state = &mut self.links[id as usize];
            state.speed = speed;
            state.flow = flow;
            self.nodes[from as usize].out += flow.abs() * dt;
        }
        self.share_pools();
        for &id in &self.awake_links {
            let link = self.space.link(id);
            let state = &mut self.links[id as usize];
            if state.flow == 0.0 {
                continue;
            }
            let back = usize::from(state.flow < 0.0);
            let (from, to) = (link.nodes[back] as usize, link.nodes[1 - back] as usize);
            let giver = &self.nodes[from];
            if giver.held {
                state.flow *= 1.0 - giver.short;
            } else if f64::from(giver.out) > giver.volume {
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
            let full = self.space.node(node).volume;
            let state = &mut self.nodes[node as usize];
            let room = (full - state.volume as f32).max(0.0) + THROUGH * state.out;
            let takes = room + BLOW * GIVE * full;
            state.takes = if state.held || state.into <= takes {
                1.0
            } else {
                takes / state.into
            };
        }
        // The volumes, in one place, so each gives exactly what the other
        // takes.
        for &id in &self.awake_links {
            let nodes = self.space.link(id).nodes;
            let state = &mut self.links[id as usize];
            if state.flow == 0.0 {
                continue;
            }
            let back = usize::from(state.flow < 0.0);
            let share = self.nodes[nodes[1 - back] as usize].takes;
            if share < 1.0 {
                self.nodes[nodes[back] as usize].out -= (1.0 - share) * state.flow.abs() * dt;
                state.flow *= share;
                state.speed *= share;
            }
            let moved = f64::from(state.flow) * f64::from(dt);
            for (node, moved) in [(nodes[0], -moved), (nodes[1], moved)] {
                let state = &mut self.nodes[node as usize];
                if !state.held {
                    state.volume += moved;
                    continue;
                }
                self.account.left += moved;
                let outside = self.past.get(&node).copied().flatten();
                if let Some(outside) = outside.and_then(|id| self.outsides.get(&id)) {
                    *self.crossed.entry(outside.account).or_default() += moved;
                }
            }
        }
        for at in 0..self.awake_nodes.len() {
            let id = self.awake_nodes[at];
            let full = self.space.node(id).volume;
            let state = &mut self.nodes[id as usize];
            if state.held {
                continue;
            }
            if state.volume < 0.0 {
                // The last bit of what it gave was not there.
                self.account.lost += state.volume;
                state.volume = 0.0;
            }
            state.into *= state.takes;
            let turned = state.into.max(state.out);
            state.through = state.carried.map(|sum| {
                if turned > 0.0 {
                    sum * state.takes / turned
                } else {
                    0.0
                }
            });
            let dry = state.volume <= f64::from(full) * DRY;
            let first = !dry && state.looked <= 0.0;
            let gained = state.into - state.out;
            self.look(id);
            let state = &mut self.nodes[id as usize];
            if state.volume as f32 >= full {
                // Heads that swing from step to step die down.
                state.head = (state.head + 0.8 * gained / state.spread).max(state.level);
            }
            if first {
                state.looked = f64::MIN_POSITIVE;
                self.wake_links_of(id);
            }
        }
    }

    /// Whether a node's water stands up to a height, or as good as: a little
    /// air under an opening neither starts a waterfall nor stops a stream.
    fn reaches(&self, node: NodeId, height: f32) -> bool {
        let floor = self.space.node(node).floor;
        self.nodes[node as usize].head >= height - NEARLY * (height - floor)
    }

    fn vertical(&self, link: &Link, speed: f32, dt: f32) -> (f32, f32) {
        let [low, high] = link.nodes.map(|node| self.space.node(node));
        let [below, above] = link.nodes.map(|node| &self.nodes[node as usize]);
        let height = link.sill;
        let depth = (above.head - height).max(0.0);
        if self.reaches(link.nodes[0], height) {
            // Water on both sides, or pressing up into air.
            let drive = below.head - height.max(above.head);
            let up = drive > 0.0 || speed > 0.0;
            let from = if up { below } else { above };
            if depth <= 0.0 && drive <= 0.0 || from.spent() {
                return (0.0, 0.0);
            }
            let over = self.answer(link.area, link.length, below, above, dt) / link.length;
            let entry = link.entry[usize::from(!up)];
            let room = if up { low } else { high };
            let had = brings(from, room, link, entry);
            let drag = eddies(speed, dt);
            let gain = GRAVITY * drive * over;
            let next = carry(speed, gain, from.through[1], had, entry, drag, over);
            return (next, next * link.area);
        }
        let held = match above.held {
            // A sea over the place never runs out.
            true if depth > 0.0 && !above.spent() => f32::MAX,
            true => 0.0,
            false => (above.volume as f32 - high.volume_below(height)).max(0.0),
        };
        if held <= 0.0 {
            return (0.0, 0.0);
        }
        // A pool drains as its depth drives it, and what already falls takes
        // the time its speed gives it.
        let arrives = (-above.through[1]).max(0.0);
        let drop = high.top - height;
        let entry = link.entry[1];
        let drains = (brings(above, high, link, entry) + GRAVITY * depth / entry).sqrt();
        // A small full node's head falls so fast as it drains that the drain
        // must come to its speed over some steps, or the two swing about.
        let swing = if above.held {
            0.0
        } else {
            link.area * drains * dt / (2.0 * depth.max(FILM) * above.spread)
        };
        let drains = speed.abs() + (drains - speed.abs()) * SWING / swing.max(SWING);
        let falls = (arrives * arrives + 2.0 * GRAVITY * drop).sqrt();
        let falls = falls.max(drains).min(FALL_LIMIT);
        let drains = drains.min(FALL_LIMIT);
        let pool = drains * link.area;
        let stream = held / drop * falls + 0.01 * link.area;
        let room = if below.held {
            f32::MAX
        } else {
            let passes = below.falling * (-below.through[1]).max(0.0) * low.foot;
            (low.volume_below(height) - below.volume as f32).max(0.0) / dt
                + passes * below.volume as f32 / low.volume
        };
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
        let forward = ends[0].head >= ends[1].head;
        let (from, to) = if forward {
            (ends[0], ends[1])
        } else {
            (ends[1], ends[0])
        };
        let upper = from.head;
        if upper - link.sill <= FILM || from.spent() {
            return (0.0, 0.0);
        }
        // What falls past the opening does not press back through it, and
        // water that falls does not press on what is beside it.
        let (wet, widest, drive) = link.press(upper, to.head, (1.0 - to.falling).max(0.0));
        if wet <= 0.0 {
            return (0.0, 0.0);
        }
        let drive = drive * (1.0 - from.falling).max(0.0) / wet;
        let sign = if forward { 1.0 } else { -1.0 };
        let axis = link.axis as usize;
        let [a, b] = link.nodes.map(|node| self.space.node(node).bed);
        let depth = wet / widest;
        let rough = GRAVITY * ROUGHNESS * ROUGHNESS * a.max(b) / depth.powf(4.0 / 3.0);
        let side = usize::from(speed < 0.0);
        let (source, room) = (ends[side], self.space.node(link.nodes[side]));
        let step = self.answer(wet, link.length, from, to, dt);
        let over = step / link.length;
        let gain = sign * GRAVITY * drive * over;
        let entry = link.entry[side];
        let had = brings(source, room, link, entry);
        let mut drag = rough * step * speed.abs() + eddies(speed, dt);
        if ends[0].goes_on || ends[1].goes_on {
            // Water that goes on gives way to a wave as fast as one runs in it,
            // which is what the wave needs to run on.
            drag += over * (GRAVITY * depth).sqrt();
        }
        let next = carry(speed, gain, source.through[axis], had, entry, drag, over);
        (next, next * wet)
    }

    /// How far a link's speed goes on in a step of `dt`. Where the nodes at
    /// its ends are so small that their heads would swing about within the
    /// step, it goes a shorter way towards the same speed.
    fn answer(&self, area: f32, length: f32, a: &NodeState, b: &NodeState, dt: f32) -> f32 {
        let rise = |node: &NodeState| if node.held { 0.0 } else { 1.0 / node.spread };
        let swing = GRAVITY * dt / length * dt * area * (rise(a) + rise(b));
        dt * SWING / swing.max(SWING)
    }
}

/// The square of the speed that the water in a node brings to one of its
/// openings.
///
/// Where the opening goes on as wide as the node, as down a shaft or through
/// one plate read as two, the water has paid for that speed and keeps it. A
/// wide node's water has not: it comes to the hole's edges like any other. Of
/// its speed sideways the energy counts, since its level fell for it; how fast
/// it sinks between far walls moved no level and counts for nothing.
fn brings(state: &NodeState, node: &Node, link: &Link, entry: f32) -> f32 {
    let axis = usize::from(link.axis);
    let all: f32 = state.through.iter().map(|way| way * way).sum();
    let along = state.through[axis] * state.through[axis];
    let high = node.top - node.floor;
    let (section, wide) = if axis == 1 {
        (node.volume / high, 0.0)
    } else {
        ((node.volume * high).sqrt(), 0.5 / entry)
    };
    let fills = (link.area / section).min(1.0);
    (along + TURN * (all - along)) * (wide + (1.0 - wide) * fills)
}

/// A link's speed a step on, given what the heads add to it, how fast its
/// water came along its axis and the square of the speed it [`brings`].
///
/// Water that must speed up to get through pays for the speed it has not got
/// yet, whichever way it came; water that slows down pushes on what is ahead
/// of it with the speed it had that way.
fn carry(speed: f32, gain: f32, along: f32, had: f32, entry: f32, drag: f32, over: f32) -> f32 {
    let fast = speed.abs();
    let sign = if speed >= 0.0 { 1.0 } else { -1.0 };
    let along = (along * sign).max(0.0);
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
