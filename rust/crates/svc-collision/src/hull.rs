//! Hulls (#12190): a body that floats by a set of cells instead of by its
//! collision shape.
//!
//! A cell is an oriented box in the body's own space. Together the cells are
//! the space the hull keeps water out of, up to the edge water would pour in
//! over: an open hold counts as hull. What the body weighs, what it collides
//! with and what is dry inside it are said elsewhere.
//!
//! As a step begins each cell takes the water over its own centre, as a plane
//! that moves on through the step's substeps. Every substep, the part of the box under that plane pushes at its centroid along the
//! plane's normal, and upward with the weight of the water it displaces. A
//! hull in still water therefore displaces exactly what its cells hold however
//! finely it is cut, and one on a wave is pushed as the water there is.
//!
//! Drag is the water's resistance to the hull's own axes, for each kilogram of
//! water displaced: a rate (per second) and, for a speed squared, a rate per
//! metre. It acts on each cell's velocity past the water there, the hull's
//! turning included. A cell also resists turning about its own centre as
//! smaller cells in its place would, so cutting it up changes little. The
//! substep's drag is solved for the whole hull at once, at the velocity the
//! substep ends with. It therefore only ever slows the hull toward the water,
//! at any rate and any step.

use rapier3d_f64::prelude::{RigidBody, Rotation, Vector};

use crate::{
    dynamics::{rotation, vector},
    water::{submerged_under, LocalWater, Substep},
    DynamicsShape, DynamicsWaterReadout,
};

/// A box of the space a hull keeps water out of, in the body's own space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsHullCell {
    pub center: [f64; 3],
    /// Quaternion in x/y/z/w order.
    pub rotation: [f64; 4],
    pub half_extents: [f64; 3],
}

/// How the water resists a hull moving along each of the body's own axes, for
/// each kilogram of water it displaces.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DynamicsHullDrag {
    /// Per second: the force grows with speed.
    pub linear: [f64; 3],
    /// Per metre: the force grows with speed squared.
    pub quadratic: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DynamicsHull {
    pub cells: Vec<DynamicsHullCell>,
    pub drag: DynamicsHullDrag,
}

impl DynamicsHull {
    /// Admits a trusted hull. It refuses only a value that is not finite,
    /// whose force would spread to every body the hull touches. Otherwise it
    /// returns whether the hull breaks another documented rule, going on with
    /// a negative extent or drag as its size.
    pub(crate) fn admit(&mut self) -> Result<bool, ()> {
        let mut perceived = false;
        let mut size = |value: &mut f64| {
            perceived |= *value < 0.0;
            *value = value.abs();
            value.is_finite()
        };
        let mut finite = true;
        for cell in &mut self.cells {
            finite &= cell.half_extents.iter_mut().all(&mut size);
            finite &= cell.center.iter().all(|value| value.is_finite());
            let length = rotation(cell.rotation).length();
            finite &= length.is_finite() && length > 0.0;
        }
        finite &= self.drag.linear.iter_mut().all(&mut size);
        finite &= self.drag.quadratic.iter_mut().all(&mut size);
        if finite {
            Ok(perceived)
        } else {
            Err(())
        }
    }
}

/// The forces the water puts on a body for one substep. The solver takes
/// them as forces, not as a push at the substep's start: it adds gravity
/// little by little, and a body whose weight they carry then stays at rest.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WaterLoad {
    /// The part of the body under water, 0 to 1.
    pub(crate) fraction: f64,
    /// How far under the surface its centre of mass is, in metres. Of a hull,
    /// which never sleeps, it is not kept.
    pub(crate) depth: f64,
    pub(crate) buoyancy: Vector,
    pub(crate) drag: Vector,
    /// About the centre of mass.
    pub(crate) torque: Vector,
}

/// A sleeping body wakes as the water's drag on it changes by this share of its
/// weight, or as the water about it has risen or fallen by about so many
/// metres. A ripple would wake small things: they and all that touches them
/// then stay awake for seconds.
const WAKES_AT_DRAG: f64 = 0.02;
const WAKES_AT_RISE: f64 = 0.02;
/// But at the latest as its lift has changed by this share of its weight, which
/// for one that floats is a share of its draught.
const WAKES_AT_LIFT: f64 = 0.1;
/// What lies on the ground, or is held under water, is pressed on what holds it
/// by its weight less its lift, and only a change of the load by this share of
/// that wakes it: friction holds it against less, and water that slops to and fro
/// would keep every brick on its ground awake. What floats is pressed on nothing.
const WAKES_AT_PRESS: f64 = 0.2;

impl WaterLoad {
    /// Put the load on `body` as a force, or with a `sign` of -1 take it back.
    pub(crate) fn push(&self, body: &mut RigidBody, sign: f64, wake: bool) {
        body.add_force((self.buoyancy + self.drag) * sign, wake);
        body.add_torque(self.torque * sign, wake);
    }

    pub(crate) fn add_to(&self, sum: &mut DynamicsWaterReadout) {
        for (sum, part) in [
            (&mut sum.buoyancy, self.buoyancy),
            (&mut sum.drag, self.drag),
            (&mut sum.torque, self.torque),
        ] {
            *sum = (Vector::from(*sum) + part).to_array();
        }
    }

    /// Whether `other` moves a body that this one lets lie.
    pub(crate) fn differs(&self, other: &Self, body: &RigidBody, gravity: Vector) -> bool {
        const WATER_DENSITY: f64 = 1000.0;
        let inertia = body.mass_properties().local_mprops.principal_inertia();
        let mass = body.mass();
        let weight = mass * gravity.length();
        // As wide as the water that weighs what it does.
        let width = (mass / WATER_DENSITY).cbrt();
        let pressed = (mass * gravity + other.buoyancy).length();
        let least =
            (weight * (WAKES_AT_RISE / width).min(WAKES_AT_LIFT)).max(pressed * WAKES_AT_PRESS);
        // A current presses it too, on what is in its way.
        let jammed = (mass * gravity + self.buoyancy + self.drag).length();
        // About as far from its centre as its matter is.
        let arm = (inertia.max_element() / mass).sqrt();
        // One that is almost under, or stands out of the water with a thin end
        // only, gains hardly any lift as the water rises, and yet goes up with
        // it. What lies deep under water sleeps on.
        let risen = pressed < weight * WAKES_AT_LIFT
            && (self.depth - other.depth).abs() > WAKES_AT_RISE
            && (self.fraction - other.fraction).abs() > 1.0e-6;
        risen
            || (self.buoyancy - other.buoyancy).length() > least
            || (self.torque - other.torque).length() > least * arm
            || (self.drag - other.drag).length()
                > (weight * WAKES_AT_DRAG).max(jammed * WAKES_AT_PRESS)
    }
}

struct Cell {
    center: Vector,
    rotation: Rotation,
    half: [f64; 3],
    volume: f64,
    /// The mean of `r rᵀ` over the box about its centre, in the body's axes.
    spread: [[f64; 3]; 3],
    /// Its narrowest side: waves shorter than twice this pass it by.
    span: f64,
    /// Where the water over it was last found at rest.
    rest: Option<[f64; 2]>,
    /// The water over it as the step began.
    over: Option<LocalWater>,
}

pub(crate) struct SolverHull {
    cells: Vec<Cell>,
    volume: f64,
    drag: DynamicsHullDrag,
}

impl SolverHull {
    pub(crate) fn new(hull: &DynamicsHull) -> Self {
        let cells: Vec<Cell> = hull
            .cells
            .iter()
            .map(|cell| {
                let turn = rotation(cell.rotation).normalize();
                let half = cell.half_extents;
                let axes = [Vector::X, Vector::Y, Vector::Z].map(|axis| (turn * axis).to_array());
                let spread = std::array::from_fn(|a| {
                    std::array::from_fn(|b| {
                        (0..3)
                            .map(|side| {
                                axes[side][a] * axes[side][b] * half[side] * half[side] / 3.0
                            })
                            .sum()
                    })
                });
                Cell {
                    center: vector(cell.center),
                    rotation: turn,
                    half,
                    volume: 8.0 * half[0] * half[1] * half[2],
                    spread,
                    span: 2.0 * half.into_iter().fold(f64::INFINITY, f64::min),
                    rest: None,
                    over: None,
                }
            })
            .collect();
        Self {
            volume: cells.iter().map(|cell| cell.volume).sum(),
            cells,
            drag: hull.drag,
        }
    }

    /// The water the whole hull displaces, under water.
    pub(crate) fn volume(&self) -> f64 {
        self.volume
    }

    pub(crate) fn cells(&self) -> usize {
        self.cells.len()
    }

    /// One substep of water on the hull's body. As a step begins `water`
    /// answers for a cell's centre in the world, the span waves must exceed to
    /// matter to it, and where its water was last found.
    pub(crate) fn float(
        &mut self,
        body: &RigidBody,
        gravity: Vector,
        density: f64,
        substep: Substep,
        mut water: impl FnMut(Vector, f64, &mut Option<[f64; 2]>) -> Option<LocalWater>,
    ) -> WaterLoad {
        let dt = substep.dt;
        let (pose, com) = substep.place(body);
        // Everything about drag is in the body's own axes.
        let into = pose.rotation.inverse();
        let (velocity, spin) = (into * body.linvel(), into * body.angvel());
        let mut resistance = Resistance::default();
        let (mut under, mut buoyancy, mut moment) = (0.0, Vector::ZERO, Vector::ZERO);
        for cell in &mut self.cells {
            let center = pose.transform_point(cell.center);
            if substep.since == 0.0 {
                cell.over = water(center, cell.span, &mut cell.rest);
            }
            let Some(over) = cell.over else {
                continue;
            };
            let surface = over.after(substep.since);
            let part = submerged_under(
                &DynamicsShape::Cuboid {
                    half_extents: cell.half,
                },
                center,
                pose.rotation * cell.rotation,
                &surface,
            );
            if part.volume <= 0.0 {
                continue;
            }
            under += part.volume;
            let push = surface.lift(gravity) * (density * part.volume);
            buoyancy += push;
            let arm = part.centroid - com;
            moment += arm.cross(push);
            let arm = into * arm;
            let flow = into * over.velocity;
            let past = (velocity + spin.cross(arm) - flow).to_array();
            let displaced = density * part.volume;
            let spread = under_spread(
                &cell.spread,
                (into * surface.normal).to_array(),
                part.volume / cell.volume,
            );
            for (axis, past) in past.into_iter().enumerate() {
                let rate = self.drag.linear[axis] + self.drag.quadratic[axis] * past.abs();
                resistance.add(
                    axis,
                    displaced * rate,
                    arm.to_array(),
                    flow.to_array()[axis],
                    &spread,
                );
            }
        }
        let mut load = WaterLoad {
            fraction: if self.volume > 0.0 {
                (under / self.volume).min(1.0)
            } else {
                0.0
            },
            depth: 0.0,
            buoyancy,
            drag: Vector::ZERO,
            torque: moment,
        };
        if under <= 0.0 {
            return load;
        }
        let mass = body.mass();
        let properties = &body.mass_properties().local_mprops;
        let inertia = turning_mass(
            properties.principal_inertia_local_frame,
            properties.principal_inertia().to_array(),
        );
        // The velocity the substep would end with but for drag: a hull at rest
        // has its weight, its load and its buoyancy cancel, and no drag.
        let falling = gravity * body.gravity_scale() + (buoyancy + body.user_force()) / mass;
        let velocity = velocity + into * falling * dt;
        let spin = spin + against_inertia(&inertia, into * (moment + body.user_torque())) * dt;
        let (push, turn) = resistance.solve(mass, &inertia, (velocity, spin), dt);
        load.drag = pose.rotation * push;
        load.torque += pose.rotation * turn;
        load
    }
}

/// The spread of the `under` part of a box below a surface with this unit
/// normal: what is left of it along the normal, and all of it across.
fn under_spread(spread: &[[f64; 3]; 3], normal: [f64; 3], under: f64) -> [[f64; 3]; 3] {
    let lost = 1.0 - under;
    if lost <= 0.0 {
        return *spread;
    }
    // N S N with N = 1 - lost · n nᵀ.
    let along: [f64; 3] =
        std::array::from_fn(|a| (0..3).map(|b| spread[a][b] * normal[b]).sum::<f64>());
    let whole: f64 = along.iter().zip(normal).map(|(s, n)| s * n).sum();
    std::array::from_fn(|a| {
        std::array::from_fn(|b| {
            spread[a][b] - lost * (normal[a] * along[b] + along[a] * normal[b])
                + lost * lost * whole * normal[a] * normal[b]
        })
    })
}

/// A body's inertia in its own axes.
fn turning_mass(frame: Rotation, principal: [f64; 3]) -> [[f64; 3]; 3] {
    let axes = [Vector::X, Vector::Y, Vector::Z].map(|axis| (frame * axis).to_array());
    std::array::from_fn(|a| {
        std::array::from_fn(|b| (0..3).map(|i| axes[i][a] * axes[i][b] * principal[i]).sum())
    })
}

/// The turning a torque speeds up by, a second.
fn against_inertia(inertia: &[[f64; 3]; 3], torque: Vector) -> Vector {
    vector(cholesky(*inertia, torque.to_array()))
}

/// The water's resistance to a body's six ways of moving: the force and torque
/// `pull - hold · velocity`, in the body's axes about its centre of mass.
#[derive(Default)]
struct Resistance {
    hold: [[f64; 6]; 6],
    pull: [f64; 6],
}

impl Resistance {
    /// Resistance `strength` (newtons for a metre a second) along the body's
    /// `axis`, at `arm` from the centre of mass, in water moving at `flow`
    /// along it. `spread` is the box's own, which resists turning about
    /// its centre.
    fn add(
        &mut self,
        axis: usize,
        strength: f64,
        arm: [f64; 3],
        flow: f64,
        spread: &[[f64; 3]; 3],
    ) {
        // The speed along `axis` at r is v[axis] + ω · (r × axis).
        let (j, k) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut along = [0.0; 6];
        along[axis] = 1.0;
        along[3 + j] = arm[k];
        along[3 + k] = -arm[j];
        for (row, &a) in along.iter().enumerate() {
            self.pull[row] += strength * a * flow;
            for (column, &b) in along.iter().enumerate() {
                self.hold[row][column] += strength * a * b;
            }
        }
        self.hold[3 + j][3 + j] += strength * spread[k][k];
        self.hold[3 + k][3 + k] += strength * spread[j][j];
        self.hold[3 + j][3 + k] -= strength * spread[j][k];
        self.hold[3 + k][3 + j] -= strength * spread[j][k];
    }

    /// The force and torque over `dt` seconds that leave a body at the
    /// velocity they are the resistance to: (M + dt·hold)·a = pull − hold·v.
    fn solve(
        &self,
        mass: f64,
        inertia: &[[f64; 3]; 3],
        (velocity, spin): (Vector, Vector),
        dt: f64,
    ) -> (Vector, Vector) {
        let (v, w) = (velocity.to_array(), spin.to_array());
        let moving = [v[0], v[1], v[2], w[0], w[1], w[2]];
        let mut left = self.hold.map(|row| row.map(|value| value * dt));
        for axis in 0..3 {
            left[axis][axis] += mass;
            for other in 0..3 {
                left[3 + axis][3 + other] += inertia[axis][other];
            }
        }
        let right = std::array::from_fn(|row| {
            let held: f64 = self.hold[row].iter().zip(moving).map(|(h, v)| h * v).sum();
            self.pull[row] - held
        });
        let gained = cholesky(left, right);
        let turned: [f64; 3] = std::array::from_fn(|row| {
            (0..3)
                .map(|column| inertia[row][column] * gained[3 + column])
                .sum()
        });
        (
            Vector::new(gained[0], gained[1], gained[2]) * mass,
            vector(turned),
        )
    }
}

/// Solves a symmetric positive definite system. A row the body cannot move
/// in (no mass, or none against turning) stays still.
fn cholesky<const N: usize>(mut a: [[f64; N]; N], mut x: [f64; N]) -> [f64; N] {
    for column in 0..N {
        let pivot = a[column][column]
            - a[column][..column]
                .iter()
                .map(|value| value * value)
                .sum::<f64>();
        let pivot = if pivot > 0.0 {
            pivot.sqrt()
        } else {
            f64::INFINITY
        };
        a[column][column] = pivot;
        for row in column + 1..N {
            let shared: f64 = (0..column).map(|i| a[row][i] * a[column][i]).sum();
            a[row][column] = (a[row][column] - shared) / pivot;
        }
    }
    for row in 0..N {
        let known: f64 = (0..row).map(|i| a[row][i] * x[i]).sum();
        x[row] = (x[row] - known) / a[row][row];
    }
    for row in (0..N).rev() {
        let known: f64 = (row + 1..N).map(|i| a[i][row] * x[i]).sum();
        x[row] = (x[row] - known) / a[row][row];
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_solve_is_the_systems_solution() {
        // A = L Lᵀ + I for an arbitrary L.
        let l: [[f64; 6]; 6] = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                if j <= i {
                    ((i * 7 + j * 3) % 5) as f64
                } else {
                    0.0
                }
            })
        });
        let a: [[f64; 6]; 6] = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                (0..6).map(|k| l[i][k] * l[j][k]).sum::<f64>() + f64::from(u8::from(i == j))
            })
        });
        let expected = [1.0, -2.0, 0.5, 3.0, -1.5, 0.25];
        let right =
            std::array::from_fn(|i| a[i].iter().zip(expected).map(|(a, x)| a * x).sum::<f64>());
        for (found, expected) in cholesky(a, right).into_iter().zip(expected) {
            assert!((found - expected).abs() < 1.0e-9, "{found} not {expected}");
        }
    }
}
