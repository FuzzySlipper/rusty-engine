//! Air, smoke and heat over a [`Network`], a step at a time.
//!
//! Air moves because warm air is light: every link is pushed by the weight of
//! the air on its two sides at its own height, slowed by what it loses where
//! the way widens, and the pressures are solved so that no node gives more
//! than it gets. Smoke, heat and what was burnt in the air go where it goes,
//! and mix a little.
//! Heat also crosses into solids by the surface they share with air, and
//! through them.
//!
//! Every exchange takes from one side what it gives the other, so the totals
//! change only by what the [`Accounts`] name.

use crate::network::{Network, State, DUCT, OUTSIDE};

/// The outside's temperature that warm air's lift is reckoned from, in
/// degrees Celsius.
pub const AMBIENT: f64 = 15.0;
/// Kilograms per cubic metre, and joules per kilogram and kelvin.
const AIR_DENSITY: f64 = 1.2;
const AIR_HEAT: f64 = 1005.0;
/// Joules per cubic metre of air and kelvin.
pub const AIR_CAPACITY: f64 = AIR_DENSITY * AIR_HEAT;
/// Joules a cubic metre of fresh air can burn: 3 MJ a kilogram, whatever the
/// fuel. Most flames die long before all of it is used.
pub const BREATH: f64 = AIR_DENSITY * 3.0e6;
const GRAVITY: f64 = 9.81;
/// What a sharp opening costs over what the widening behind it does: the jet
/// is narrower than its hole.
const CONTRACTION: f64 = 0.39;
/// How far air gives way before it is pushed on, as metres squared per
/// second squared for a whole volume. Real air is a hundred times stiffer: a
/// door pushed into a sealed room would whistle.
const STIFFNESS: f64 = 1000.0 / AIR_DENSITY;
/// How little the pressure of air that reaches the open gives way.
const BOUNDLESS: f64 = 1e12;
/// Square metres a second: what still air mixes by its own small motions.
const MIXING: f64 = 0.004;
/// Seconds in which half the steam settles that air has too much of: droplets
/// run together, and wet what they touch.
const SETTLES: f64 = 3.0;
/// Air is not all alike within a pocket: how warm its colder parts are, where
/// steam shows first, as a share of the mean.
const COLDER: f64 = 0.5;
/// The share of the water it can hold that the air outside has in it already.
const DAMP: f64 = 0.7;
/// Kelvin that lift air as much as a gram of steam in a cubic metre does,
/// which is lighter than it; and the grams at which it is nothing else.
const LIFTS: f64 = 0.15;
const MOST_STEAM: f64 = 600.0;
/// How soon a fan has the air at its speed, per second. Where no air can come
/// from it gets it no further than a push of this times its speed and length.
const FAN: f64 = 10.0;
/// How soon air out of doors goes with the wind, per second.
const DRAG: f64 = 1.0;
/// Watts per square metre and kelvin between air and a surface.
pub const SURFACE: f64 = 8.0;

/// Metres per second squared that air so many kelvin over the outside is
/// lifted by, for being lighter: near 1 at 30 K, and never more than its
/// whole weight.
pub fn lift(warmth: f64) -> f64 {
    // A cold store can ask for air colder than there is.
    let absolute = (AMBIENT + 273.15 + warmth).max(100.0);
    GRAVITY * warmth / absolute
}

/// The part of its room by which air that water shuts in stays pressed or
/// thinned, and the part of the rest that gives way in a step.
const PRESSED: f64 = 0.01;
const GIVES: f64 = 0.3;

/// Grams of water a cubic metre of air can take in before it shows, over what
/// outside air has in it: 4 as cold as that, 40 when it is 25 K warmer, and
/// 590 where water boils.
pub fn holds(warmth: f64) -> f64 {
    const VAPOUR: f64 = 461.5;
    let most = |celsius: f64| {
        let pressure = 610.94 * (17.625 * celsius / (celsius + 243.04)).exp();
        1e3 * pressure / (VAPOUR * (celsius + 273.15))
    };
    let celsius = (AMBIENT + warmth).clamp(-100.0, 100.0);
    (most(celsius) - DAMP * most(AMBIENT)).max(0.0)
}

/// What entered and left, for each amount.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Account {
    /// From sources.
    pub added: f64,
    /// Out through the place's edge, less what came in.
    pub vented: f64,
    /// With solid that was taken away or air that had nowhere to go, or
    /// settled out of the air.
    pub removed: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Accounts {
    /// Grams.
    pub smoke: Account,
    /// Joules over the outside's temperature.
    pub heat: Account,
    /// Joules burnt in the air.
    pub burnt: Account,
    /// Grams.
    pub steam: Account,
}

/// What a source gives each second, by slot: watts, grams of smoke, watts
/// burnt and grams of steam to an air, and watts to a solid.
#[derive(Debug, Clone, Default)]
pub(crate) struct Feed {
    pub airs: Vec<(u32, [f64; 4])>,
    pub solids: Vec<(u32, f64)>,
}

/// The amounts, by slot, and the air's motion, by link.
#[derive(Debug, Clone, Default)]
pub(crate) struct Transport {
    /// Cubic metres of air in each node: its volume, but for what presses in.
    pub air: Vec<f64>,
    /// Grams of smoke in each node.
    pub smoke: Vec<f64>,
    /// Joules over the outside in each node's air, and in each solid.
    pub heat: Vec<f64>,
    pub solid_heat: Vec<f64>,
    /// Joules burnt in each node's air.
    pub burnt: Vec<f64>,
    /// Grams of water in each node's air, over what the outside has: what of
    /// it does not show, too.
    pub steam: Vec<f64>,
    pub pressure: Vec<f64>,
    /// Metres a second along each link.
    pub speed: Vec<f64>,
    pub accounts: Accounts,
    work: Work,
}

/// What the solving goes over many times a step of a link, a tenth of its size.
#[derive(Debug, Clone, Copy)]
struct Way {
    low: u32,
    high: u32,
    area: f64,
    /// Cubic metres that mix through it in a step.
    mixes: f64,
}

#[derive(Debug, Clone, Default)]
struct Work {
    /// By link, as `gain` is, and the cubic metres that go through it in a step.
    ways: Vec<Way>,
    moves: Vec<f64>,
    gain: Vec<f64>,
    /// The links between two airs: from which to which, and how much goes for
    /// each pascal between them.
    between: Vec<(u32, u32, f64)>,
    diagonal: Vec<f64>,
    wanted: Vec<f64>,
    residual: Vec<f64>,
    search: Vec<f64>,
    image: Vec<f64>,
    stream: Vec<[[f64; 2]; 3]>,
    level: Vec<[f64; 4]>,
    /// For each of [`Network::around`]: the air on its other side, and how
    /// much comes from there.
    comes: Vec<(u32, f64)>,
    /// Nodes whose level is to be found again: something beside them has
    /// another.
    due: Vec<bool>,
}

impl Transport {
    /// Room for what the network has slots for; new air slots hold what an
    /// idle one does.
    pub fn fit(&mut self, network: &Network) {
        self.air.resize(network.air.len(), 1.0);
        self.smoke.resize(network.air.len(), 0.0);
        self.heat.resize(network.air.len(), 0.0);
        self.burnt.resize(network.air.len(), 0.0);
        self.steam.resize(network.air.len(), 0.0);
        self.pressure.resize(network.air.len(), 0.0);
        self.solid_heat.resize(network.solid.len(), 0.0);
        self.speed.resize(network.links.len(), 0.0);
    }

    /// Kelvin over the outside.
    pub fn warmth(&self, air: usize) -> f64 {
        self.heat[air] / (AIR_CAPACITY * self.air[air].max(1e-9))
    }

    pub fn step(&mut self, network: &Network, feeds: &[Feed], seconds: f64) {
        for feed in feeds {
            for &(air, [watts, smoke, burnt, steam]) in &feed.airs {
                self.heat[air as usize] += watts * seconds;
                self.smoke[air as usize] += smoke * seconds;
                self.accounts.heat.added += watts * seconds;
                self.burnt[air as usize] += burnt * seconds;
                self.accounts.smoke.added += smoke * seconds;
                self.accounts.burnt.added += burnt * seconds;
                self.steam[air as usize] += steam * seconds;
                self.accounts.steam.added += steam * seconds;
            }
            for &(solid, watts) in &feed.solids {
                self.solid_heat[solid as usize] += watts * seconds;
                self.accounts.heat.added += watts * seconds;
            }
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
        work.ways.clear();
        work.ways.extend(network.links.iter().map(|link| Way {
            low: link.low,
            high: link.high,
            area: link.area,
            mixes: link.area * MIXING / link.length * seconds,
        }));
        // What streams through each node along an axis past either of its two
        // sides, spread over all of the node.
        work.stream.clear();
        work.stream.resize(network.air.len(), [[0.0; 2]; 3]);
        for (link, speed) in network.links.iter().zip(&self.speed) {
            if link.axis == DUCT {
                continue;
            }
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
            if link.area == 0.0 {
                // Under water, or not in use.
                *speed = 0.0;
                work.gain.push(0.0);
                continue;
            }
            let axis = usize::from(link.axis);
            let warmth = |end: u32| match end {
                OUTSIDE => 0.0,
                end if network.air[end as usize].state != State::Awake => 0.0,
                end => {
                    let end = end as usize;
                    let air = self.air[end].max(1e-9);
                    let steam = (self.steam[end] / air).clamp(0.0, MOST_STEAM);
                    self.heat[end] / (AIR_CAPACITY * air) + LIFTS * steam
                }
            };
            let raised = |end: u32, height: f64| match end {
                OUTSIDE => 0.0,
                inside => lift(warmth(inside)) * (height - network.air[inside as usize].middle[1]),
            };
            // Air that already streams this way keeps going; air that comes
            // round a corner into the opening has to be brought up to speed,
            // and that motion is lost beyond it.
            let (from, side) = if *speed >= 0.0 {
                (link.low, 0)
            } else {
                (link.high, 1)
            };
            // What the wind has for speed is in what it presses with.
            let before = if from == OUTSIDE || link.axis == DUCT || link.out[side] {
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
            let loss = if link.drift.is_some() {
                0.0
            } else {
                (1.0 + CONTRACTION * turned) * speed.abs() / link.length
            };
            let fan = if link.fan.is_some() { FAN } else { 0.0 };
            let drag = if link.drift.is_some() { DRAG } else { 0.0 };
            let held = 1.0 + seconds * (loss + fan + drag);
            let [low, high] = link.heights;
            // The air standing in a duct is as warm as where it comes from.
            let standing = lift(warmth(from)) * (high - low);
            let push = (raised(link.low, low) + standing - raised(link.high, high) + link.push)
                / link.length;
            let driven = fan * link.fan.unwrap_or(0.0) + drag * link.drift.unwrap_or(0.0);
            *speed = (*speed + seconds * (push + loss * before + driven)) / held;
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
            work.diagonal.push(if air.state == State::Open {
                BOUNDLESS
            } else {
                air.room / (STIFFNESS * seconds)
            });
            work.wanted.push((held - air.room) / seconds);
        }
        for ((link, speed), gain) in work.ways.iter().zip(&self.speed).zip(&work.gain) {
            for (end, sign) in [(link.low, -1.0), (link.high, 1.0)] {
                if end != OUTSIDE {
                    work.diagonal[end as usize] += link.area * gain;
                    work.wanted[end as usize] += sign * link.area * speed;
                }
            }
        }
        work.between.clear();
        let inner = work.ways.iter().zip(&work.gain);
        let inner = inner.filter(|(link, _)| link.low != OUTSIDE && link.high != OUTSIDE);
        (work.between).extend(inner.map(|(link, gain)| (link.low, link.high, link.area * gain)));
        // Conjugate gradients from the last step's pressures. What it leaves
        // undone stays as air too much or too little, and is asked for again
        // in the next step.
        let between = &work.between;
        let apply = |pressure: &[f64], image: &mut Vec<f64>, diagonal: &[f64]| {
            image.clear();
            image.extend(pressure.iter().zip(diagonal).map(|(p, d)| p * d));
            for &(low, high, between) in between {
                let (low, high) = (low as usize, high as usize);
                image[low] -= between * pressure[high];
                image[high] -= between * pressure[low];
            }
        };
        apply(&self.pressure, &mut work.image, &work.diagonal);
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
            apply(&work.search, &mut work.image, &work.diagonal);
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
        let pressure = |end: u32| {
            if end == OUTSIDE {
                0.0
            } else {
                self.pressure[end as usize]
            }
        };
        for ((link, speed), gain) in work.ways.iter().zip(&mut self.speed).zip(&work.gain) {
            *speed += gain * (pressure(link.low) - pressure(link.high));
        }
    }

    /// What the air holds goes with it: each node ends at the level its own
    /// and what arrives make together, so no step is too long for a small
    /// pocket.
    fn carry_along(&mut self, network: &Network, seconds: f64) {
        let work = &mut self.work;
        let count = network.air.len();
        work.moves.clear();
        let speeds = work.ways.iter().zip(&self.speed);
        (work.moves).extend(speeds.map(|(link, speed)| speed * link.area * seconds));
        // By node: its air after the step, and all that leaves or mixes.
        work.diagonal.clear();
        work.diagonal.extend_from_slice(&self.air);
        for (link, &moved) in work.ways.iter().zip(&work.moves) {
            for (end, out) in [(link.low, moved), (link.high, -moved)] {
                if end != OUTSIDE {
                    self.air[end as usize] -= out;
                    // Room for what comes in, as a share of the end's level.
                    work.diagonal[end as usize] += (-out).max(0.0) + link.mixes;
                }
            }
        }
        // The pressures are found only so well, and a small pocket may give
        // more air than there is: what it holds is then spread over all that
        // leaves, for no more to go than it has. One just opened holds none
        // yet.
        for (held, air) in work.diagonal.iter_mut().zip(&self.air) {
            *held = (*held - air.min(0.0)).max(1e-12);
        }
        work.level.clear();
        work.level.extend(
            (self.smoke.iter().zip(&self.heat))
                .zip(self.burnt.iter().zip(&self.steam))
                .zip(&work.diagonal)
                .map(|(((smoke, heat), (burnt, steam)), held)| {
                    [smoke, heat, burnt, steam].map(|all| all / held)
                }),
        );
        work.comes.resize(network.around.len(), (0, 0.0));
        for node in 0..count {
            for at in network.at(node) {
                let index = network.around[at] as usize;
                let (link, moved) = (&work.ways[index], work.moves[index]);
                let (other, arrives) = if link.low == node as u32 {
                    (link.high, -moved)
                } else {
                    (link.low, moved)
                };
                work.comes[at] = if other == OUTSIDE {
                    (node as u32, 0.0)
                } else {
                    (other, arrives.max(0.0) + link.mixes)
                };
            }
        }
        work.due.clear();
        work.due.resize(count, true);
        let mut most = [1e-12_f64; 4];
        for pass in 0..60 {
            let mut goes_on = false;
            for turn in 0..count {
                let node = if pass % 2 == 0 {
                    turn
                } else {
                    count - 1 - turn
                };
                if !std::mem::take(&mut work.due[node]) {
                    continue;
                }
                let comes = &work.comes[network.at(node)];
                let mut sum = [
                    self.smoke[node],
                    self.heat[node],
                    self.burnt[node],
                    self.steam[node],
                ];
                for &(other, share) in comes {
                    for (sum, level) in sum.iter_mut().zip(work.level[other as usize]) {
                        *sum += share * level;
                    }
                }
                let mut other = false;
                for kind in 0..4 {
                    let level = sum[kind] / work.diagonal[node];
                    most[kind] = most[kind].max(level.abs());
                    other |= (level - work.level[node][kind]).abs() > 1e-6 * most[kind];
                    work.level[node][kind] = level;
                }
                if other {
                    goes_on = true;
                    for &(other, _) in comes {
                        work.due[other as usize] = true;
                    }
                    work.due[node] = false;
                }
            }
            if !goes_on {
                break;
            }
        }
        for (held, air) in self.air.iter_mut().zip(network.air.iter()) {
            if air.state == State::Open {
                *held = air.volume;
            }
        }
        // The exchange itself, link by link: what one side loses the other
        // gains, however well the levels were found.
        for (link, &moved) in work.ways.iter().zip(&work.moves) {
            let level = |end: u32| {
                if end == OUTSIDE {
                    [0.0; 4]
                } else {
                    work.level[end as usize]
                }
            };
            let (low, high) = (level(link.low), level(link.high));
            let carried = [0, 1, 2, 3].map(|kind| {
                moved.max(0.0) * low[kind]
                    + moved.min(0.0) * high[kind]
                    + link.mixes * (low[kind] - high[kind])
            });
            for (end, sign) in [(link.low, -1.0), (link.high, 1.0)] {
                if end == OUTSIDE {
                    let account = &mut self.accounts;
                    account.smoke.vented += sign * carried[0];
                    account.heat.vented += sign * carried[1];
                    account.burnt.vented += sign * carried[2];
                    account.steam.vented += sign * carried[3];
                } else {
                    self.smoke[end as usize] += sign * carried[0];
                    self.heat[end as usize] += sign * carried[1];
                    self.burnt[end as usize] += sign * carried[2];
                    self.steam[end as usize] += sign * carried[3];
                }
            }
        }
    }

    /// Lets air that water has shut in give way: what of it is too much, with
    /// its heat, and what is missing as the water falls.
    pub fn ease(&mut self, network: &Network) {
        for (slot, air) in network.air.iter().enumerate() {
            let held = self.air[slot];
            let slack = PRESSED * air.room;
            let more = (held - air.room).clamp(-slack, slack) + air.room;
            if air.state == State::Open || held == more {
                continue;
            }
            let goes = GIVES * (held - more);
            self.air[slot] = held - goes;
            if goes > 0.0 {
                let share = goes / held;
                for (all, account) in [
                    (&mut self.heat[slot], &mut self.accounts.heat),
                    (&mut self.burnt[slot], &mut self.accounts.burnt),
                ] {
                    let gone = *all * share;
                    *all -= gone;
                    account.removed += gone;
                }
            }
        }
    }

    /// What came to the air that stands out of doors is gone with the wind.
    pub fn blow_away(&mut self, network: &Network, asleep: impl Iterator<Item = u32>) {
        for slot in asleep.map(|slot| slot as usize) {
            if network.air[slot].state == State::Open {
                let accounts = &mut self.accounts;
                accounts.smoke.vented += std::mem::take(&mut self.smoke[slot]);
                accounts.heat.vented += std::mem::take(&mut self.heat[slot]);
                accounts.burnt.vented += std::mem::take(&mut self.burnt[slot]);
                accounts.steam.vented += std::mem::take(&mut self.steam[slot]);
            }
        }
    }

    /// Smoke that settles on what it touches, half of it every `half_life`
    /// seconds.
    pub fn thin(&mut self, seconds: f64, half_life: f64) {
        let settles = 1.0 - (-seconds / half_life).exp2();
        for smoke in &mut self.smoke {
            let gone = *smoke * settles;
            *smoke -= gone;
            self.accounts.smoke.removed += gone;
        }
    }

    /// Grams of steam that show in a node: what its colder air cannot hold.
    pub fn mist(&self, air: usize) -> f64 {
        if self.steam[air] <= 0.0 {
            return 0.0;
        }
        let holds = holds(COLDER * self.warmth(air).max(0.0));
        (self.steam[air] - holds * self.air[air].max(0.0)).max(0.0)
    }

    /// What shows of the steam settles.
    pub fn settle_steam(&mut self, seconds: f64) {
        let settles = 1.0 - (-seconds / SETTLES).exp2();
        for air in 0..self.steam.len() {
            let gone = self.mist(air) * settles;
            self.steam[air] -= gone;
            self.accounts.steam.removed += gone;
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
        for skin in network.skins.iter().filter(|skin| skin.area > 0.0) {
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
        for bridge in (network.bridges.iter()).filter(|bridge| bridge.conductance > 0.0) {
            let [a, b] = bridge.solids.map(|solid| solid as usize);
            let held = [network.solid[a].capacity, network.solid[b].capacity];
            let (mut from, mut to) = (self.solid_heat[a], self.solid_heat[b]);
            exchange(&mut from, &mut to, held, bridge.conductance);
            (self.solid_heat[a], self.solid_heat[b]) = (from, to);
        }
    }
}
