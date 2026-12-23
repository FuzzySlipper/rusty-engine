//! Airflow on the voxels themselves: what the coarse transports are compared
//! with. It shares nothing with them but the scene and the way heat enters a
//! surface.
//!
//! Incompressible air on a staggered grid of 12.5 cm: MacCormack advection of
//! momentum, a Smagorinsky viscosity that stable layers damp, lift by warmth,
//! and pressures by conjugate gradients with an incomplete Cholesky
//! preconditioner. Smoke and heat move as volumes with van Leer's limiter, so
//! they are conserved and a layer stays a layer. Outside is still air at no
//! pressure. A voxel is too coarse for a real fire's plume; it is eight times
//! finer than the cells it judges.

use voxel_pockets::AIR;

use crate::scene::{Act, Scene, AMBIENT, BOX, VOXEL};
use crate::transport::{Accounts, AIR_CAPACITY, SURFACE};

const SIZE: [usize; 3] = [BOX[0] + 2, BOX[1] + 2, BOX[2] + 2];
const STRIDE: [usize; 3] = [1, SIZE[0], SIZE[0] * SIZE[1]];
const CELLS: usize = SIZE[0] * SIZE[1] * SIZE[2];
const LIFT: f64 = 9.81 / (AMBIENT + 273.15);
const CELL_VOLUME: f64 = VOXEL * VOXEL * VOXEL;
const CELL_CAPACITY: f64 = CELL_VOLUME * AIR_CAPACITY;
/// The share of a cell air may cross in a step, over all axes.
const COURANT: f64 = 0.8;
const LONGEST: f64 = 0.04;
const SMAGORINSKY: f64 = 0.17;
/// Seconds between passes of heat through the solids.
const SOLID_EVERY: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Outside,
    Air,
    Solid,
}

pub struct Reference {
    scene: Scene,
    kind: Vec<Kind>,
    /// Air cells of the place, in order.
    air: Vec<usize>,
    /// Speed through each cell's low face, by axis.
    speed: [Vec<f64>; 3],
    /// Grams a cubic metre and kelvin over the outside; a solid's kelvin.
    smoke: Vec<f64>,
    warmth: Vec<f64>,
    solid: Vec<f64>,
    solids: Vec<(usize, usize, f64)>,
    skins: Vec<(usize, usize, f64)>,
    capacity: Vec<f64>,
    /// By place in `air`: the pressures, with one more that stays nothing for
    /// whatever is no air; the preconditioner; each cell's neighbours, low
    /// and high by axis; and how many of them are not solid.
    pressure: Vec<f64>,
    precondition: Vec<f64>,
    beside: Vec<[u32; 6]>,
    open: Vec<f64>,
    /// Buffers of a step: the viscosity, the speeds to come and those traced
    /// back, and what each amount gains.
    viscosity: Vec<f64>,
    next: [Vec<f64>; 3],
    traced: Vec<f64>,
    change: [Vec<f64>; 2],
    fire: (f64, f64),
    /// Solids the fire shines on, and the share of all its heat each gets.
    shone_on: Vec<(usize, f64)>,
    since_solids: f64,
    pub accounts: Accounts,
    pub iterations: u32,
    pub steps: u64,
}

fn index(voxel: [usize; 3]) -> usize {
    (voxel[0] + 1) * STRIDE[0] + (voxel[1] + 1) * STRIDE[1] + (voxel[2] + 1) * STRIDE[2]
}

impl Reference {
    pub fn new(scene: Scene) -> Self {
        let mut reference = Self {
            scene,
            kind: vec![Kind::Outside; CELLS],
            air: Vec::new(),
            speed: [(); 3].map(|()| vec![0.0; CELLS]),
            smoke: vec![0.0; CELLS],
            warmth: vec![0.0; CELLS],
            solid: vec![0.0; CELLS],
            solids: Vec::new(),
            skins: Vec::new(),
            capacity: vec![0.0; CELLS],
            pressure: Vec::new(),
            precondition: Vec::new(),
            beside: Vec::new(),
            open: Vec::new(),
            viscosity: vec![0.0; CELLS],
            next: [(); 3].map(|()| vec![0.0; CELLS]),
            traced: vec![0.0; CELLS],
            change: [(); 2].map(|()| vec![0.0; CELLS]),
            fire: (0.0, 0.0),
            shone_on: Vec::new(),
            since_solids: 0.0,
            accounts: Accounts::default(),
            iterations: 0,
            steps: 0,
        };
        reference.survey();
        reference
    }

    /// Reads which cells are air, and what touches what.
    fn survey(&mut self) {
        let voxels = &self.scene.voxels;
        let was: std::collections::HashMap<usize, f64> = self
            .air
            .iter()
            .copied()
            .zip(self.pressure.iter().copied())
            .collect();
        self.air.clear();
        for z in 0..BOX[2] {
            for y in 0..BOX[1] {
                for x in 0..BOX[0] {
                    let at = index([x, y, z]);
                    let material = voxels.get([x, y, z]);
                    self.kind[at] = if material != AIR {
                        self.capacity[at] =
                            self.scene.materials[usize::from(material)].capacity * CELL_VOLUME;
                        Kind::Solid
                    } else if self.scene.inside([x, y, z]) {
                        self.air.push(at);
                        Kind::Air
                    } else {
                        Kind::Outside
                    };
                }
            }
        }
        self.solids.clear();
        self.skins.clear();
        let into = |x: usize, y: usize, z: usize| {
            let material = voxels.get([x, y, z]);
            VOXEL * 0.5 / self.scene.materials[usize::from(material)].conductivity
        };
        for z in 0..BOX[2] {
            for y in 0..BOX[1] {
                for x in 0..BOX[0] {
                    let at = index([x, y, z]);
                    for axis in 0..3 {
                        let mut next = [x, y, z];
                        next[axis] += 1;
                        if next[axis] == BOX[axis] {
                            continue;
                        }
                        let to = index(next);
                        let face = VOXEL * VOXEL;
                        match (self.kind[at], self.kind[to]) {
                            (Kind::Solid, Kind::Solid) => {
                                let through = into(x, y, z) + into(next[0], next[1], next[2]);
                                self.solids.push((at, to, face / through));
                            }
                            (Kind::Air, Kind::Solid) => self.skins.push((
                                at,
                                to,
                                face / (1.0 / SURFACE + into(next[0], next[1], next[2])),
                            )),
                            (Kind::Solid, Kind::Air) => {
                                self.skins
                                    .push((to, at, face / (1.0 / SURFACE + into(x, y, z))));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        for axis in 0..3 {
            for at in STRIDE[axis]..CELLS {
                if !self.flows(axis, at) {
                    self.speed[axis][at] = 0.0;
                    self.next[axis][at] = 0.0;
                }
            }
        }
        self.pressure = self
            .air
            .iter()
            .map(|at| was.get(at).copied().unwrap_or(0.0))
            .collect();
        self.pressure.push(0.0);
        self.viscosity.fill(0.0);
        let radiant = self.scene.variant.radiant;
        if radiant > 0.0 {
            let shone_on = self.scene.shone_on(&self.scene.voxels);
            self.shone_on = shone_on
                .into_iter()
                .map(|(voxel, share)| (index(voxel), share * radiant))
                .collect();
        }
        self.factor();
    }

    /// Whether air crosses the low face of `at` along `axis`.
    fn flows(&self, axis: usize, at: usize) -> bool {
        let ends = (self.kind[at - STRIDE[axis]], self.kind[at]);
        ends.0 != Kind::Solid
            && ends.1 != Kind::Solid
            && (ends.0 == Kind::Air || ends.1 == Kind::Air)
    }

    pub fn act(&mut self, act: Act) {
        if let Act::Fire { watts, smoke } = act {
            self.fire = (watts, smoke);
            return;
        }
        for (span, material) in self.scene.changes(act) {
            for voxel in span.voxels() {
                let was = self.scene.voxels.get(voxel);
                if was == material {
                    continue;
                }
                let at = index(voxel);
                if was != AIR {
                    self.accounts.heat.removed += self.solid[at] * self.capacity[at];
                    self.solid[at] = 0.0;
                }
                if material != AIR && was == AIR {
                    // What was in the voxel is squeezed out into the air
                    // around it that stays.
                    let beside: Vec<usize> = (0..3)
                        .flat_map(|axis| [at - STRIDE[axis], at + STRIDE[axis]])
                        .filter(|to| self.kind[*to] == Kind::Air)
                        .collect();
                    let share = 1.0 / beside.len().max(1) as f64;
                    for &to in &beside {
                        self.smoke[to] += self.smoke[at] * share;
                        self.warmth[to] += self.warmth[at] * share;
                    }
                    if beside.is_empty() {
                        self.accounts.smoke.removed += self.smoke[at] * CELL_VOLUME;
                        self.accounts.heat.removed += self.warmth[at] * CELL_CAPACITY;
                    }
                    self.smoke[at] = 0.0;
                    self.warmth[at] = 0.0;
                    self.kind[at] = Kind::Solid;
                }
                self.scene.voxels.set(voxel, material);
            }
        }
        self.survey();
    }

    pub fn advance(&mut self, seconds: f64) {
        let mut left = seconds;
        while left > 1e-9 {
            let mut fastest = 1e-6_f64;
            for &at in &self.air {
                let through: f64 = (0..3)
                    .map(|axis| {
                        let speed = &self.speed[axis];
                        speed[at].abs().max(speed[at + STRIDE[axis]].abs())
                    })
                    .sum();
                fastest = fastest.max(through);
            }
            let step = (COURANT * VOXEL / fastest).min(LONGEST).min(left);
            self.step(step);
            left -= step;
        }
    }

    fn step(&mut self, seconds: f64) {
        self.steps += 1;
        let fire = self.scene.fire();
        let share = 1.0 / fire.count() as f64;
        let (all, smoke) = self.fire;
        let mut watts = all * (1.0 - self.scene.variant.radiant);
        for &(at, share) in &self.shone_on {
            self.solid[at] += all * share * seconds / self.capacity[at];
        }
        for voxel in fire.voxels() {
            let at = index(voxel);
            self.warmth[at] += watts * share * seconds / CELL_CAPACITY;
            self.smoke[at] += smoke * share * seconds / CELL_VOLUME;
        }
        watts += self
            .shone_on
            .iter()
            .map(|(_, share)| share * all)
            .sum::<f64>();
        self.accounts.heat.added += watts * seconds;
        self.accounts.smoke.added += smoke * seconds;

        let viscosity = self.viscosity();
        self.move_momentum(seconds, &viscosity);
        for turn in 0..self.air.len() {
            let at = self.air[turn];
            // Lift on a cell's floor and ceiling, half each.
            let lift = 0.5 * seconds * LIFT * self.warmth[at];
            for face in [at, at + STRIDE[1]] {
                if self.flows(1, face) {
                    self.speed[1][face] += lift;
                }
            }
        }
        self.settle(seconds);
        self.move_amounts(seconds, &viscosity);
        self.viscosity = viscosity;

        for &(air, solid, conductance) in &self.skins {
            let held = [CELL_CAPACITY, self.capacity[solid]];
            exchange(
                &mut self.warmth[air],
                &mut self.solid[solid],
                held,
                conductance * seconds,
            );
        }
        self.since_solids += seconds;
        if self.since_solids >= SOLID_EVERY {
            for &(a, b, conductance) in &self.solids {
                let held = [self.capacity[a], self.capacity[b]];
                let (mut from, mut to) = (self.solid[a], self.solid[b]);
                exchange(&mut from, &mut to, held, conductance * self.since_solids);
                (self.solid[a], self.solid[b]) = (from, to);
            }
            self.since_solids = 0.0;
        }
    }

    /// Square metres a second of small motions, by cell.
    fn viscosity(&mut self) -> Vec<f64> {
        let middle = |axis: usize, at: usize| {
            0.5 * (self.speed[axis][at] + self.speed[axis][at + STRIDE[axis]])
        };
        let found = spread(&self.air, |at| {
            // Change of the speed along `of` for a step along `along`.
            let mut slopes = [[0.0; 3]; 3];
            for (along, stride) in STRIDE.into_iter().enumerate() {
                let (up, down) = (at + stride, at - stride);
                if self.kind[up] == Kind::Air && self.kind[down] == Kind::Air {
                    for (of, slopes) in slopes.iter_mut().enumerate() {
                        slopes[along] = (middle(of, up) - middle(of, down)) / (2.0 * VOXEL);
                    }
                }
            }
            let mut strain = 0.0;
            for along in 0..3 {
                for of in 0..3 {
                    strain += 0.5 * (slopes[of][along] + slopes[along][of]).powi(2);
                }
            }
            let (up, down) = (at + STRIDE[1], at - STRIDE[1]);
            let layered = if self.kind[up] == Kind::Air && self.kind[down] == Kind::Air {
                LIFT * (self.warmth[up] - self.warmth[down]) / (2.0 * VOXEL)
            } else {
                0.0
            };
            (SMAGORINSKY * VOXEL).powi(2) * (strain - layered / 0.7).max(0.0).sqrt()
        });
        let mut viscosity = std::mem::take(&mut self.viscosity);
        for (at, found) in self.air.iter().zip(found) {
            viscosity[*at] = found;
        }
        viscosity
    }

    /// The speed along `axis` anywhere, in cells from the grid's corner.
    fn sample(field: &[f64], axis: usize, at: [f64; 3]) -> (f64, f64, f64) {
        let mut base = 0;
        let mut part = [0.0; 3];
        for along in 0..3 {
            let place = at[along] - if along == axis { 0.0 } else { 0.5 };
            let place = place.clamp(0.0, SIZE[along] as f64 - 1.001);
            base += place as usize * STRIDE[along];
            part[along] = place.fract();
        }
        let (mut value, mut least, mut most) = (0.0, f64::INFINITY, f64::NEG_INFINITY);
        for corner in 0..8 {
            let mut to = base;
            let mut weight = 1.0;
            for along in 0..3 {
                if corner >> along & 1 == 1 {
                    to += STRIDE[along];
                    weight *= part[along];
                } else {
                    weight *= 1.0 - part[along];
                }
            }
            let there = field[to];
            value += weight * there;
            least = least.min(there);
            most = most.max(there);
        }
        (value, least, most)
    }

    fn move_momentum(&mut self, seconds: f64, viscosity: &[f64]) {
        let across = seconds / VOXEL;
        let mut next = std::mem::take(&mut self.next);
        let old = &self.speed;
        let mut faces: [Vec<usize>; 3] = Default::default();
        for (axis, faces) in faces.iter_mut().enumerate() {
            for &at in &self.air {
                if self.flows(axis, at) {
                    faces.push(at);
                }
                let far = at + STRIDE[axis];
                if self.kind[far] == Kind::Outside {
                    faces.push(far);
                }
            }
        }
        let place = |axis: usize, at: usize| {
            let cell = [
                at % SIZE[0],
                at / SIZE[0] % SIZE[1],
                at / (SIZE[0] * SIZE[1]),
            ];
            let mut place = cell.map(|along| along as f64 + 0.5);
            place[axis] -= 0.5;
            place
        };
        let stream = |at: [f64; 3]| [0, 1, 2].map(|axis| Self::sample(&old[axis], axis, at).0);
        // Where each face's air was, where it will be, and what it brings.
        let traced: Vec<Vec<([f64; 3], [f64; 3])>> = (0..3)
            .map(|axis| {
                spread(&faces[axis], |at| {
                    let from = place(axis, at);
                    let speed = stream(from);
                    let back = [0, 1, 2].map(|along| from[along] - speed[along] * across);
                    let ahead = [0, 1, 2].map(|along| from[along] + speed[along] * across);
                    (
                        <[f64; 3]>::from(Self::sample(&old[axis], axis, back)),
                        ahead,
                    )
                })
            })
            .collect();
        // Faces no air crosses stay at rest in every one of them.
        for axis in 0..3 {
            let mut there = std::mem::take(&mut self.traced);
            there.copy_from_slice(&old[axis]);
            for (at, (brought, _)) in faces[axis].iter().zip(&traced[axis]) {
                there[*at] = brought[0];
            }
            let turns: Vec<usize> = (0..faces[axis].len()).collect();
            let moved = spread(&turns, |turn| {
                let at = faces[axis][turn];
                let ([brought, least, most], ahead) = traced[axis][turn];
                let again = Self::sample(&there, axis, ahead).0;
                let moved = (brought + 0.5 * (old[axis][at] - again)).clamp(least, most);
                // What small motions rub off between neighbouring speeds.
                let rub = 0.5 * (viscosity[at] + viscosity[at - STRIDE[axis]]);
                let mut pull = 0.0;
                for stride in STRIDE {
                    for beside in [at + stride, at - stride] {
                        if self.kind[beside] == Kind::Air {
                            pull += old[axis][beside] - old[axis][at];
                        }
                    }
                }
                moved + rub * pull * seconds / (VOXEL * VOXEL)
            });
            for (at, moved) in faces[axis].iter().zip(moved) {
                next[axis][*at] = moved;
            }
            self.traced = there;
        }
        std::mem::swap(&mut self.speed, &mut next);
        self.next = next;
    }

    /// The neighbours and the preconditioner, once for each shape of the
    /// place.
    fn factor(&mut self) {
        let none = self.air.len() as u32;
        let mut turn_of = vec![none; CELLS];
        for (turn, at) in self.air.iter().enumerate() {
            turn_of[*at] = turn as u32;
        }
        let around = |at: usize| {
            [
                at - STRIDE[0],
                at + STRIDE[0],
                at - STRIDE[1],
                at + STRIDE[1],
                at - STRIDE[2],
                at + STRIDE[2],
            ]
        };
        self.beside = self
            .air
            .iter()
            .map(|at| around(*at).map(|to| turn_of[to]))
            .collect();
        self.open = self
            .air
            .iter()
            .map(|at| {
                let open = around(*at)
                    .iter()
                    .filter(|to| self.kind[**to] != Kind::Solid)
                    .count();
                // A little give, so a sealed room has one answer.
                open as f64 + 1e-6
            })
            .collect();
        self.precondition = vec![0.0; self.air.len() + 1];
        for turn in 0..self.air.len() {
            let mut value = self.open[turn];
            for axis in 0..3 {
                let low = self.beside[turn][2 * axis];
                if low == none {
                    continue;
                }
                let factor = self.precondition[low as usize].powi(2);
                let others = (0..3)
                    .filter(|other| {
                        *other != axis && self.beside[low as usize][2 * other + 1] != none
                    })
                    .count();
                value -= factor * (1.0 + 0.97 * others as f64);
            }
            self.precondition[turn] = 1.0 / value.max(0.25 * self.open[turn]).sqrt();
        }
    }

    fn settle(&mut self, seconds: f64) {
        let count = self.air.len();
        let scale = VOXEL / seconds;
        let (beside, open, factor) = (&self.beside, &self.open, &self.precondition);
        // One place more than there are cells stays nothing throughout.
        let apply = |of: &[f64], image: &mut [f64]| {
            for turn in 0..count {
                let around: f64 = beside[turn].iter().map(|to| of[*to as usize]).sum();
                image[turn] = open[turn] * of[turn] - around;
            }
        };
        let precondition = |residual: &[f64], out: &mut [f64], half: &mut [f64]| {
            for turn in 0..count {
                let mut value = residual[turn];
                for axis in 0..3 {
                    let low = beside[turn][2 * axis] as usize;
                    value += factor[low] * half[low];
                }
                half[turn] = value * factor[turn];
            }
            for turn in (0..count).rev() {
                let around: f64 = (0..3)
                    .map(|axis| out[beside[turn][2 * axis + 1] as usize])
                    .sum();
                out[turn] = (half[turn] + factor[turn] * around) * factor[turn];
            }
        };
        let dot = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(a, b)| a * b).sum() };

        let mut image = vec![0.0; count + 1];
        apply(&self.pressure, &mut image);
        let mut residual: Vec<f64> = self
            .air
            .iter()
            .zip(&image)
            .map(|(&at, image)| {
                let out: f64 = (0..3)
                    .map(|axis| self.speed[axis][at + STRIDE[axis]] - self.speed[axis][at])
                    .sum();
                -out * scale - image
            })
            .collect();
        residual.push(0.0);
        let mut half = vec![0.0; count + 1];
        let mut shaped = vec![0.0; count + 1];
        precondition(&residual, &mut shaped, &mut half);
        let mut search = shaped.clone();
        let mut size = dot(&residual, &shaped);
        self.iterations = 0;
        // Millimetres a second through a voxel's face.
        let enough = 1e-3 * scale;
        while self.iterations < 400 {
            let worst = residual
                .iter()
                .fold(0.0, |most: f64, left| most.max(left.abs()));
            if worst < enough {
                break;
            }
            apply(&search, &mut image);
            let along = size / dot(&search, &image);
            for turn in 0..count {
                self.pressure[turn] += along * search[turn];
                residual[turn] -= along * image[turn];
            }
            precondition(&residual, &mut shaped, &mut half);
            let next = dot(&residual, &shaped);
            let keep = next / size;
            for turn in 0..count {
                search[turn] = shaped[turn] + keep * search[turn];
            }
            size = next;
            self.iterations += 1;
        }
        let scale = seconds / VOXEL;
        for turn in 0..count {
            let at = self.air[turn];
            for axis in 0..3 {
                let low = at - STRIDE[axis];
                if self.kind[low] != Kind::Solid {
                    let beyond = self.pressure[self.beside[turn][2 * axis] as usize];
                    self.speed[axis][at] -= scale * (self.pressure[turn] - beyond);
                }
                let high = at + STRIDE[axis];
                if self.kind[high] == Kind::Outside {
                    self.speed[axis][high] += scale * self.pressure[turn];
                }
            }
        }
    }

    fn move_amounts(&mut self, seconds: f64, viscosity: &[f64]) {
        let across = seconds / VOXEL;
        let mut change = std::mem::take(&mut self.change);
        let mut vented = [0.0; 2];
        for axis in 0..3 {
            let stride = STRIDE[axis];
            let mut face = |this: &Self, at: usize| {
                let low = at - stride;
                let share = this.speed[axis][at] * across;
                let both = this.kind[low] == Kind::Air && this.kind[at] == Kind::Air;
                let mix = if both {
                    0.5 * (viscosity[low] + viscosity[at]) / 0.7 * seconds / (VOXEL * VOXEL)
                } else {
                    0.0
                };
                for (kind, of) in [&this.smoke, &this.warmth].into_iter().enumerate() {
                    let (from, to, before) = if share >= 0.0 {
                        (low, at, low.wrapping_sub(stride))
                    } else {
                        (at, low, at + stride)
                    };
                    let mut carried = of[from];
                    let step = of[to] - of[from];
                    if both && this.kind[before] == Kind::Air && step != 0.0 {
                        let ratio = (of[from] - of[before]) / step;
                        let limited = (ratio + ratio.abs()) / (1.0 + ratio.abs());
                        carried += 0.5 * limited * (1.0 - share.abs()) * step;
                    }
                    let moved = share * carried + mix * (of[low] - of[at]);
                    change[kind][low] -= moved;
                    change[kind][at] += moved;
                    if this.kind[low] == Kind::Outside {
                        vented[kind] -= moved;
                    }
                    if this.kind[at] == Kind::Outside {
                        vented[kind] += moved;
                    }
                }
            };
            for &at in &self.air {
                if self.flows(axis, at) {
                    face(self, at);
                }
                if self.kind[at + stride] == Kind::Outside {
                    face(self, at + stride);
                }
            }
        }
        for &at in &self.air {
            self.smoke[at] += change[0][at];
            self.warmth[at] += change[1][at];
        }
        for change in &mut change {
            change.fill(0.0);
        }
        self.change = change;
        self.accounts.smoke.vented += vented[0] * CELL_VOLUME;
        self.accounts.heat.vented += vented[1] * CELL_CAPACITY;
    }

    /// Grams a cubic metre and kelvin over the outside at a voxel.
    pub fn read(&self, voxel: [usize; 3]) -> (f64, f64) {
        let at = index(voxel);
        (self.smoke[at], self.warmth[at])
    }

    /// Metres a second along each axis in the middle of a voxel.
    pub fn flow(&self, voxel: [usize; 3]) -> [f64; 3] {
        let at = index(voxel);
        [0, 1, 2].map(|axis| 0.5 * (self.speed[axis][at] + self.speed[axis][at + STRIDE[axis]]))
    }

    /// Kelvin over the outside of a solid voxel.
    pub fn solid(&self, voxel: [usize; 3]) -> f64 {
        self.solid[index(voxel)]
    }

    /// Grams and joules held: in air, and in solid.
    pub fn held(&self) -> (f64, f64, f64) {
        let smoke: f64 = self.air.iter().map(|at| self.smoke[*at]).sum();
        let heat: f64 = self.air.iter().map(|at| self.warmth[*at]).sum();
        let solid: f64 = self
            .kind
            .iter()
            .enumerate()
            .filter(|(_, kind)| **kind == Kind::Solid)
            .map(|(at, _)| self.solid[at] * self.capacity[at])
            .sum();
        (smoke * CELL_VOLUME, heat * CELL_CAPACITY, solid)
    }

    /// Cubic metres a second through the partition's plane, each way: out of
    /// the room and into it.
    pub fn through_partition(&self) -> [f64; 2] {
        let plane = self.scene.variant.offset[0] + 34;
        let mut flows = [0.0; 2];
        for z in 0..BOX[2] {
            for y in 0..BOX[1] {
                let at = index([plane, y, z]);
                if self.kind[at] == Kind::Air {
                    let flow = self.speed[0][at] * VOXEL * VOXEL;
                    flows[usize::from(flow < 0.0)] += flow.abs();
                }
            }
        }
        flows
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn cells(&self) -> usize {
        self.air.len()
    }
}

/// `of` for each item, in order, over a few threads.
fn spread<T: Send>(items: &[usize], of: impl Fn(usize) -> T + Sync) -> Vec<T> {
    const THREADS: usize = 4;
    std::thread::scope(|scope| {
        let parts: Vec<_> = items
            .chunks(items.len().div_ceil(THREADS).max(1))
            .map(|part| scope.spawn(|| part.iter().map(|item| of(*item)).collect::<Vec<T>>()))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("a part of the reference failed"))
            .collect()
    })
}

/// Heat between two bodies of some capacity, as far as the time takes it.
fn exchange(from: &mut f64, to: &mut f64, held: [f64; 2], conducted: f64) {
    let together = held[0] * held[1] / (held[0] + held[1]);
    let moved = (*from - *to) * together * (1.0 - (-conducted / together).exp());
    *from -= moved / held[0];
    *to += moved / held[1];
}
