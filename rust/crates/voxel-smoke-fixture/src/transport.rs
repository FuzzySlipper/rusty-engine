//! Air, smoke and heat over a [`Network`], a step at a time.
//!
//! Air moves because warm air is light: every link is pushed by the weight of
//! the air on its two sides at its own height, slowed by what it loses where
//! the way widens, and the pressures are solved so that no node gives more
//! than it gets. Smoke and heat go where the air goes, and mix a little.
//! Heat also crosses into solids by the surface they share with air, and
//! through them.
//!
//! Every exchange takes from one side what it gives the other, so the totals
//! change only by what the [`Accounts`] name.

use crate::network::{Carry, Network, OUTSIDE};
use crate::scene::AMBIENT;

/// Kilograms per cubic metre, and joules per kilogram and kelvin.
const AIR_DENSITY: f64 = 1.2;
const AIR_HEAT: f64 = 1005.0;
/// Joules per cubic metre of air and kelvin.
pub const AIR_CAPACITY: f64 = AIR_DENSITY * AIR_HEAT;
/// Metres per second squared for each kelvin over the outside.
const LIFT: f64 = 9.81 / (AMBIENT + 273.15);
/// What a sharp opening costs over what the widening behind it does: the jet
/// is narrower than its hole.
const CONTRACTION: f64 = 0.39;
/// How far air gives way before it is pushed on, as metres squared per
/// second squared for a whole volume. Real air is a hundred times stiffer: a
/// door pushed into a sealed room would whistle.
const STIFFNESS: f64 = 1000.0 / AIR_DENSITY;
/// Square metres a second: what still air mixes by its own small motions.
const MIXING: f64 = 0.004;
/// Watts per square metre and kelvin between air and a surface.
pub const SURFACE: f64 = 8.0;

/// What entered and left, for each amount.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Account {
    /// From fires.
    pub added: f64,
    /// Out through the box's edge, less what came in.
    pub vented: f64,
    /// With solid that was taken away, less what new solid brought; or with
    /// air that had nowhere to go.
    pub removed: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Accounts {
    /// Grams.
    pub smoke: Account,
    /// Joules over [`AMBIENT`].
    pub heat: Account,
    /// Grams and joules that crossed into air that sleeps, for when it wakes.
    pub lent: [f64; 2],
}

/// A fire or a heater: what it gives, shared over some air by volume.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    pub airs: Vec<(u32, f64)>,
    pub watts: f64,
    pub smoke: f64,
    /// Solids it shines on, and the watts each gets.
    pub shone_on: Vec<(u32, f64)>,
}

/// The amounts, by node, and the air's motion, by link.
#[derive(Debug, Clone, Default)]
pub struct Transport {
    /// Cubic metres of air in each node: its volume, but for what presses in.
    pub air: Vec<f64>,
    /// Grams of smoke in each node.
    pub smoke: Vec<f64>,
    /// Joules over [`AMBIENT`] in each node's air, and in each solid.
    pub heat: Vec<f64>,
    pub solid_heat: Vec<f64>,
    /// Metres a second along each link.
    pub speed: Vec<f64>,
    pub accounts: Accounts,
    pressure: Vec<f64>,
    /// Pressure iterations of the last step, and passes of the mixing.
    pub iterations: [u32; 2],
    work: Work,
}

#[derive(Debug, Clone, Default)]
struct Work {
    gain: Vec<f64>,
    diagonal: Vec<f64>,
    wanted: Vec<f64>,
    residual: Vec<f64>,
    search: Vec<f64>,
    image: Vec<f64>,
    stream: Vec<[[f64; 2]; 3]>,
    amounts: Vec<[f64; 2]>,
    level: Vec<[f64; 2]>,
    /// Each node's links, for the mixing.
    first: Vec<u32>,
    around: Vec<u32>,
}

impl Transport {
    /// Still air and solid, all at the outside's temperature.
    pub fn still(network: &Network) -> Self {
        let mut transport = Self {
            air: network.air.iter().map(|air| air.volume).collect(),
            smoke: vec![0.0; network.air.len()],
            heat: vec![0.0; network.air.len()],
            solid_heat: vec![0.0; network.solid.len()],
            speed: vec![0.0; network.links.len()],
            pressure: vec![0.0; network.air.len()],
            ..Self::default()
        };
        transport.index(network);
        transport
    }

    fn index(&mut self, network: &Network) {
        let work = &mut self.work;
        work.first = vec![0; network.air.len() + 1];
        for link in &network.links {
            for end in [link.low, link.high] {
                if end != OUTSIDE {
                    work.first[end as usize + 1] += 1;
                }
            }
        }
        for node in 0..network.air.len() {
            work.first[node + 1] += work.first[node];
        }
        let mut next = work.first.clone();
        work.around = vec![0; next[network.air.len()] as usize];
        for (index, link) in network.links.iter().enumerate() {
            for end in [link.low, link.high] {
                if end != OUTSIDE {
                    let at = &mut next[end as usize];
                    work.around[*at as usize] = index as u32;
                    *at += 1;
                }
            }
        }
    }

    /// Moves everything over to the network an edit left.
    pub fn follow(&mut self, old: &Network, new: &Network, carry: &Carry) {
        let mut next = Self::still(new);
        next.air.fill(0.0);
        next.accounts = self.accounts;
        for share in &carry.air {
            let from = share.from as usize;
            let part = [self.air[from], self.smoke[from], self.heat[from]]
                .map(|amount| amount * share.part);
            let mut give = |to: u32, share: f64| {
                let to = to as usize;
                next.air[to] += part[0] * share;
                next.smoke[to] += part[1] * share;
                next.heat[to] += part[2] * share;
            };
            if let Some(to) = share.to {
                give(to, 1.0);
                continue;
            }
            // Its whole pocket was filled: what was there is pushed through
            // its openings to the air beyond, wherever that is now.
            let beyond: Vec<(u32, f64)> = old
                .links
                .iter()
                .filter_map(|link| {
                    let to = match (link.low, link.high) {
                        (low, high) if low == share.from => high,
                        (low, high) if high == share.from => low,
                        _ => return None,
                    };
                    let kept = carry
                        .air
                        .iter()
                        .find(|share| share.from == to && share.to.is_some())?;
                    Some((kept.to?, link.area))
                })
                .collect();
            let area: f64 = beyond.iter().map(|(_, area)| area).sum();
            for (to, opening) in &beyond {
                give(*to, opening / area);
            }
            if beyond.is_empty() {
                next.accounts.smoke.removed += part[1];
                next.accounts.heat.removed += part[2];
            }
        }
        for share in &carry.solid {
            let heat = self.solid_heat[share.from as usize] * share.part;
            match share.to {
                Some(to) => next.solid_heat[to as usize] += heat,
                None => next.accounts.heat.removed += heat,
            }
        }
        // The air's motion holds wherever the same two airs still meet.
        let mut renamed = vec![OUTSIDE; old.air.len()];
        for share in &carry.air {
            if let Some(to) = share.to {
                if share.part > 0.5 {
                    renamed[share.from as usize] = to;
                    next.pressure[to as usize] = self.pressure[share.from as usize];
                }
            }
        }
        let name = |end: u32| {
            if end == OUTSIDE {
                OUTSIDE
            } else {
                renamed[end as usize]
            }
        };
        let key = |low: u32, high: u32, axis: u8, height: f64| {
            (low, high, axis, (height * 1000.0) as i64)
        };
        let held: std::collections::HashMap<_, _> = old
            .links
            .iter()
            .zip(&self.speed)
            .map(|(link, speed)| {
                (
                    key(name(link.low), name(link.high), link.axis, link.height),
                    *speed,
                )
            })
            .collect();
        for (link, speed) in new.links.iter().zip(&mut next.speed) {
            if let Some(was) = held.get(&key(link.low, link.high, link.axis, link.height)) {
                *speed = *was;
            }
        }
        *self = next;
    }

    /// Kelvin over the outside.
    pub fn warmth(&self, air: usize) -> f64 {
        self.heat[air] / (AIR_CAPACITY * self.air[air].max(1e-9))
    }

    /// Grams of smoke in a cubic metre.
    pub fn density(&self, air: usize) -> f64 {
        self.smoke[air] / self.air[air].max(1e-9)
    }

    pub fn step(&mut self, network: &Network, sources: &[Source], seconds: f64) {
        for source in sources {
            for &(air, share) in &source.airs {
                self.smoke[air as usize] += source.smoke * share * seconds;
                self.heat[air as usize] += source.watts * share * seconds;
            }
            for &(solid, watts) in &source.shone_on {
                self.solid_heat[solid as usize] += watts * seconds;
                self.accounts.heat.added += watts * seconds;
            }
            let given: f64 = source.airs.iter().map(|(_, share)| share).sum();
            self.accounts.smoke.added += source.smoke * given * seconds;
            self.accounts.heat.added += source.watts * given * seconds;
        }
        self.push(network, seconds);
        self.settle(network, seconds);
        self.carry_along(network, seconds);
        self.warm_solids(network, seconds);
    }

    /// What the links would do on their own: the lift of warm air and the
    /// losses.
    fn push(&mut self, network: &Network, seconds: f64) {
        let work = &mut self.work;
        // What streams through each node along an axis past either of its two
        // sides, spread over all of the node.
        work.stream.clear();
        work.stream.resize(network.air.len(), [[0.0; 2]; 3]);
        for (link, speed) in network.links.iter().zip(&self.speed) {
            let ends = [(link.low, 1), (link.high, 0)];
            for ((end, side), section) in ends.into_iter().zip(link.sections) {
                if end != OUTSIDE {
                    work.stream[end as usize][usize::from(link.axis)][side] +=
                        speed * link.area / section;
                }
            }
        }
        work.gain.clear();
        for (link, speed) in network.links.iter().zip(&mut self.speed) {
            let axis = usize::from(link.axis);
            let lift = |end: u32| {
                if end == OUTSIDE {
                    return 0.0;
                }
                let end = end as usize;
                let warmth = self.heat[end] / (AIR_CAPACITY * self.air[end].max(1e-9));
                LIFT * warmth * (link.height - network.air[end].middle[1])
            };
            // Air that already streams this way keeps going; air that comes
            // round a corner into the opening has to be brought up to speed,
            // and that motion is lost beyond it.
            let (from, side) = if *speed >= 0.0 {
                (link.low, 0)
            } else {
                (link.high, 1)
            };
            let before = if from == OUTSIDE {
                0.0
            } else {
                work.stream[from as usize][axis][side]
            };
            let before = if *speed >= 0.0 {
                before.max(0.0)
            } else {
                before.min(0.0)
            };
            let turned = if *speed == 0.0 {
                0.0
            } else {
                (1.0 - before / *speed).max(0.0)
            };
            let loss = (1.0 + CONTRACTION * turned) * speed.abs() / link.length;
            let held = 1.0 + seconds * loss;
            let push = (lift(link.low) - lift(link.high)) / link.length;
            *speed = (*speed + seconds * (push + loss * before)) / held;
            work.gain.push(seconds / (link.length * held));
        }
    }

    /// Pressures that leave every node with the air it has room for.
    fn settle(&mut self, network: &Network, seconds: f64) {
        let count = network.air.len();
        let work = &mut self.work;
        work.diagonal.clear();
        work.wanted.clear();
        for (air, held) in network.air.iter().zip(&self.air) {
            work.diagonal.push(air.volume / (STIFFNESS * seconds));
            work.wanted.push((held - air.volume) / seconds);
        }
        for ((link, speed), gain) in network.links.iter().zip(&self.speed).zip(&work.gain) {
            for (end, sign) in [(link.low, -1.0), (link.high, 1.0)] {
                if end != OUTSIDE {
                    work.diagonal[end as usize] += link.area * gain;
                    work.wanted[end as usize] += sign * link.area * speed;
                }
            }
        }
        // Conjugate gradients from the last step's pressures. What it leaves
        // undone stays as air too much or too little, and is asked for again
        // in the next step.
        let apply = |pressure: &[f64], image: &mut Vec<f64>, diagonal: &[f64], gain: &[f64]| {
            image.clear();
            image.extend(pressure.iter().zip(diagonal).map(|(p, d)| p * d));
            for (link, gain) in network.links.iter().zip(gain) {
                if link.low != OUTSIDE && link.high != OUTSIDE {
                    let (low, high) = (link.low as usize, link.high as usize);
                    let between = link.area * gain;
                    image[low] -= between * pressure[high];
                    image[high] -= between * pressure[low];
                }
            }
        };
        apply(&self.pressure, &mut work.image, &work.diagonal, &work.gain);
        work.residual.clear();
        work.residual
            .extend(work.wanted.iter().zip(&work.image).map(|(b, x)| b - x));
        work.search.clear();
        work.search
            .extend(work.residual.iter().zip(&work.diagonal).map(|(r, d)| r / d));
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let scaled = |residual: &[f64], diagonal: &[f64]| {
            residual
                .iter()
                .zip(diagonal)
                .map(|(r, d)| r * r / d)
                .sum::<f64>()
        };
        let mut size = scaled(&work.residual, &work.diagonal);
        let enough = 1e-6 * scaled(&work.wanted, &work.diagonal).max(1e-12);
        let mut iterations = 0;
        while size > enough && iterations < 200 {
            apply(&work.search, &mut work.image, &work.diagonal, &work.gain);
            let along = size / dot(&work.search, &work.image);
            for index in 0..count {
                self.pressure[index] += along * work.search[index];
                work.residual[index] -= along * work.image[index];
            }
            let next = scaled(&work.residual, &work.diagonal);
            let keep = next / size;
            for index in 0..count {
                work.search[index] =
                    work.residual[index] / work.diagonal[index] + keep * work.search[index];
            }
            size = next;
            iterations += 1;
        }
        self.iterations[0] = iterations;
        let pressure = |end: u32| {
            if end == OUTSIDE {
                0.0
            } else {
                self.pressure[end as usize]
            }
        };
        for ((link, speed), gain) in network.links.iter().zip(&mut self.speed).zip(&work.gain) {
            *speed += gain * (pressure(link.low) - pressure(link.high));
        }
    }

    /// Smoke and heat go with the air: each node ends at the level its own
    /// and what arrives make together, so no step is too long for a small
    /// pocket.
    fn carry_along(&mut self, network: &Network, seconds: f64) {
        let work = &mut self.work;
        let count = network.air.len();
        let flow = |link: usize, speed: &[f64]| speed[link] * network.links[link].area * seconds;
        let mixed =
            |link: usize| network.links[link].area * MIXING / network.links[link].length * seconds;
        // By node: its air after the step, and all that leaves or mixes.
        work.diagonal.clear();
        work.diagonal.extend_from_slice(&self.air);
        for (index, link) in network.links.iter().enumerate() {
            let moved = flow(index, &self.speed);
            for (end, out) in [(link.low, moved), (link.high, -moved)] {
                if end != OUTSIDE {
                    self.air[end as usize] -= out;
                    // Room for what comes in, as a share of the end's level.
                    work.diagonal[end as usize] += (-out).max(0.0) + mixed(index);
                }
            }
        }
        // A pocket just opened holds no air yet.
        work.diagonal
            .iter_mut()
            .for_each(|held| *held = held.max(1e-12));
        work.amounts.clear();
        work.amounts.extend(
            self.smoke
                .iter()
                .zip(&self.heat)
                .map(|(smoke, heat)| [*smoke, *heat]),
        );
        work.level.clear();
        work.level.extend(
            work.amounts
                .iter()
                .zip(&work.diagonal)
                .map(|(amounts, held)| amounts.map(|a| a / held)),
        );
        let mut passes = 0;
        loop {
            let mut change = [0.0_f64; 2];
            let mut most = [1e-12_f64; 2];
            let forward = passes % 2 == 0;
            for turn in 0..count {
                let node = if forward { turn } else { count - 1 - turn };
                let mut sum = work.amounts[node];
                for &link in &work.around[work.first[node] as usize..work.first[node + 1] as usize]
                {
                    let ends = &network.links[link as usize];
                    let moved = flow(link as usize, &self.speed);
                    let (other, arrives) = if ends.low == node as u32 {
                        (ends.high, -moved)
                    } else {
                        (ends.low, moved)
                    };
                    if other != OUTSIDE {
                        let weight = arrives.max(0.0) + mixed(link as usize);
                        for (sum, level) in sum.iter_mut().zip(work.level[other as usize]) {
                            *sum += weight * level;
                        }
                    }
                }
                for kind in 0..2 {
                    let level = sum[kind] / work.diagonal[node];
                    change[kind] = change[kind].max((level - work.level[node][kind]).abs());
                    most[kind] = most[kind].max(level.abs());
                    work.level[node][kind] = level;
                }
            }
            passes += 1;
            if (change[0] <= 1e-6 * most[0] && change[1] <= 1e-6 * most[1]) || passes == 60 {
                break;
            }
        }
        self.iterations[1] = passes;
        // The exchange itself, link by link: what one side loses the other
        // gains, however well the levels were found.
        for (index, link) in network.links.iter().enumerate() {
            let moved = flow(index, &self.speed);
            let level = |end: u32| {
                if end == OUTSIDE {
                    [0.0; 2]
                } else {
                    work.level[end as usize]
                }
            };
            let (low, high) = (level(link.low), level(link.high));
            let carried = [0, 1].map(|kind| {
                moved.max(0.0) * low[kind]
                    + moved.min(0.0) * high[kind]
                    + mixed(index) * (low[kind] - high[kind])
            });
            for (end, sign) in [(link.low, -1.0), (link.high, 1.0)] {
                if end == OUTSIDE && link.lends {
                    self.accounts.lent[0] += sign * carried[0];
                    self.accounts.lent[1] += sign * carried[1];
                } else if end == OUTSIDE {
                    let account = &mut self.accounts;
                    account.smoke.vented += sign * carried[0];
                    account.heat.vented += sign * carried[1];
                } else {
                    self.smoke[end as usize] += sign * carried[0];
                    self.heat[end as usize] += sign * carried[1];
                }
            }
        }
    }

    /// Heat between air and solid, and through solid.
    fn warm_solids(&mut self, network: &Network, seconds: f64) {
        // Two bodies alone would end at one temperature; they get as far
        // towards it as the time allows.
        let exchange = |from: &mut f64, to: &mut f64, held: [f64; 2], conductance: f64| {
            let together = held[0] * held[1] / (held[0] + held[1]);
            let gap = *from / held[0] - *to / held[1];
            let moved = gap * together * (1.0 - (-conductance * seconds / together).exp());
            *from -= moved;
            *to += moved;
        };
        for skin in &network.skins {
            let (air, solid) = (skin.air as usize, skin.solid as usize);
            // All the air that is in there, pressed or not, as `warmth` says.
            let held = [
                AIR_CAPACITY * self.air[air].max(1e-9),
                network.solid[solid].capacity,
            ];
            let conductance = skin.area / (1.0 / SURFACE + skin.resistance);
            exchange(
                &mut self.heat[air],
                &mut self.solid_heat[solid],
                held,
                conductance,
            );
        }
        for bridge in &network.bridges {
            let [a, b] = bridge.solids.map(|solid| solid as usize);
            let held = [network.solid[a].capacity, network.solid[b].capacity];
            let (mut from, mut to) = (self.solid_heat[a], self.solid_heat[b]);
            exchange(&mut from, &mut to, held, bridge.conductance);
            (self.solid_heat[a], self.solid_heat[b]) = (from, to);
        }
    }

    /// The bytes a node's and a link's amounts hold between steps.
    pub fn bytes(&self) -> usize {
        8 * (self.air.len() * 4 + self.solid_heat.len() + self.speed.len())
    }
}
