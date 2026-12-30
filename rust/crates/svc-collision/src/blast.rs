//! Blasts throw bodies: the front presses on them from one side before it does
//! from the other, and the air that comes with it blows on what it shows it.
//! What stands as solid in the blast's own voxels is pushed by what presses on
//! its faces.

use parry3d_f64::bounding_volume::{Aabb, BoundingVolume};
use rapier3d_f64::prelude::Vector;

use crate::{water::shape_volume, wind::Face, DynamicsSolver};

/// What a blast has done to the air in one spot since the solver was last
/// told.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DynamicsGust {
    /// N·s on a cubic metre of what is there, from the pressure about it.
    pub heave: [f64; 3],
    /// N·s on a square metre held against its wind, before what a shape makes
    /// of that, and how fast it went, m/s.
    pub wind: [f64; 3],
    pub speed: f64,
    /// N·s on a square metre of solid beside it.
    pub pressed: f64,
}

/// The solver's view of a blast.
pub trait DynamicsBlast {
    /// The lowest and highest corner of what it has come to, and how wide its
    /// voxels are.
    fn reach(&self) -> [[f64; 3]; 2];
    fn grain(&self) -> f64;
    /// None in solid.
    fn gust(&self, place: [f64; 3]) -> Option<DynamicsGust>;
}

/// The drag of a thing with edges.
const DRAG: f64 = 1.05;
/// Metres a second that a blast does not throw a body faster than, nor a
/// particle of a soft one, and radians a second it does not spin one faster
/// than.
const THROWS: f64 = 60.0;
const FLUTTERS: f64 = 20.0;
const SPINS: f64 = 25.0;
/// Metres a second under which it is not worth waking a body for.
const STIRS: f64 = 0.02;
/// The most spots a body is looked at in along each axis, and the voxels
/// between two.
const SPOTS: usize = 3;
const BETWEEN: f64 = 4.0;

/// Middles of the equal parts that a box is looked at in along an axis.
fn spots(bounds: &Aabb, axis: usize, grain: f64) -> impl Iterator<Item = f64> + Clone {
    let (min, size) = (bounds.mins[axis], bounds.extents()[axis]);
    let count = ((size / (BETWEEN * grain)).ceil() as usize).clamp(1, SPOTS);
    (0..count).map(move |at| min + size * (at as f64 + 0.5) / count as f64)
}

/// The part of a push that something takes which moves along with what pushes
/// it: `push` is what it would get if it stood, as a speed, and `past` how
/// much faster than itself the air goes.
fn carried(push: f64, past: f64) -> f64 {
    if past <= 0.0 || push <= 0.0 {
        return 0.0;
    }
    let much = push / past;
    if much < 1.0e-6 {
        1.0
    } else {
        -(-much).exp_m1() / much
    }
}

impl DynamicsSolver {
    /// Throws what a blast has come to, by what it did since the last call.
    pub fn blow(&mut self, blast: &dyn DynamicsBlast) {
        let [min, max] = blast.reach().map(Vector::from_array);
        let reach = Aabb::new(min, max);
        self.blow_bodies(blast, &reach);
        self.blow_soft_bodies(blast, &reach);
    }

    fn blow_bodies(&mut self, blast: &dyn DynamicsBlast, reach: &Aabb) {
        let grain = blast.grain();
        for (id, &handle) in &self.bodies {
            let body = &self.world.bodies[handle];
            if !body.is_dynamic() || !body.is_enabled() {
                continue;
            }
            let bounds = (body.colliders().iter())
                .map(|&part| self.world.colliders[part].compute_aabb())
                .reduce(|all, part| all.merged(&part));
            let Some(bounds) = bounds.filter(|bounds| bounds.intersects(reach)) else {
                continue;
            };
            let (face, volume) = match (self.shapes.get(id), self.voxels.get_mut(id)) {
                (Some(shape), _) => (Face::whole(shape), shape_volume(shape)),
                (None, Some(voxels)) => {
                    let volume = voxels.volume();
                    (voxels.face(&self.world, handle), volume)
                }
                (None, None) => continue,
            };
            let mut pushes = in_the_air(blast, body, &bounds, face, volume);
            if pushes.is_empty() {
                pushes = in_solid(blast, body, &bounds, face, grain);
            }
            let whole: Vector = pushes.iter().map(|(_, push)| *push).sum();
            if whole.length() < STIRS * body.mass() {
                continue;
            }
            let body = &mut self.world.bodies[handle];
            let (went, spun) = (body.linvel().length(), body.angvel().length());
            for (at, push) in pushes {
                body.apply_impulse_at_point(push, at, true);
            }
            let (goes, spins) = (body.linvel(), body.angvel());
            if goes.length() > THROWS.max(went) {
                body.set_linvel(goes * (THROWS.max(went) / goes.length()), true);
            }
            if spins.length() > SPINS.max(spun) {
                body.set_angvel(spins * (SPINS.max(spun) / spins.length()), true);
            }
            if body.linvel().length_squared() > 0.0 {
                self.pending_active.push(handle);
            }
        }
    }

    /// The wind of it, on what each triangle of a soft body's surface shows.
    fn blow_soft_bodies(&mut self, blast: &dyn DynamicsBlast, reach: &Aabb) {
        for soft in self.soft_bodies.values_mut() {
            for handle in &soft.handles {
                let Some(body) = self.world.soft_bodies.get_mut(*handle) else {
                    continue;
                };
                let particles = body.particles();
                let mut gains = vec![Vector::ZERO; particles.len()];
                for triangle in body.boundary() {
                    let corners = triangle.map(|particle| &particles[particle as usize]);
                    let [a, b, c] = corners.map(|particle| particle.position());
                    let middle = (a + b + c) / 3.0;
                    if !reach.contains_local_point(middle) {
                        continue;
                    }
                    let Some(gust) = blast.gust(middle.to_array()) else {
                        continue;
                    };
                    // Its length is twice the area.
                    let cross = (b - a).cross(c - a);
                    let wind = Vector::from_array(gust.wind);
                    let strength = wind.length();
                    if strength <= 0.0 || cross.length() <= f64::EPSILON {
                        continue;
                    }
                    let normal = cross.normalize();
                    let along = (wind / strength).dot(normal);
                    let push = 0.5 * cross.length() * DRAG * strength * along * along.abs();
                    for (index, particle) in triangle.iter().zip(corners) {
                        if particle.is_pinned() || particle.mass() <= 0.0 {
                            continue;
                        }
                        let gain = push / 3.0 / particle.mass();
                        let goes = particle.velocity().dot(normal) * along.signum();
                        let past = gust.speed * along.abs() - goes;
                        gains[*index as usize] += normal * (gain * carried(gain.abs(), past));
                    }
                }
                let mut stirred = false;
                for (index, gain) in gains.into_iter().enumerate() {
                    if gain.length() < STIRS {
                        continue;
                    }
                    let went = body.particles()[index].velocity();
                    let goes = went + gain;
                    let most = FLUTTERS.max(went.length());
                    let slows = (most / goes.length().max(most)).min(1.0);
                    body.set_particle_velocity(index, goes * slows);
                    stirred = true;
                }
                if stirred {
                    body.wake_up();
                    soft.moved = true;
                }
            }
        }
    }
}

type Pushes = Vec<(Vector, Vector)>;

/// What a body gets that has air about it, and where.
fn in_the_air(
    blast: &dyn DynamicsBlast,
    body: &rapier3d_f64::prelude::RigidBody,
    bounds: &Aabb,
    face: Face,
    volume: f64,
) -> Pushes {
    let along = |axis| spots(bounds, axis, blast.grain());
    let mut gusts = Vec::new();
    for x in along(0) {
        for y in along(1) {
            for z in along(2) {
                if let Some(gust) = blast.gust([x, y, z]) {
                    gusts.push((Vector::new(x, y, z), gust));
                }
            }
        }
    }
    let count = gusts.len() as f64;
    if gusts.len() == 1 {
        // It has no lever on what it does not tell apart.
        gusts[0].0 = body.center_of_mass();
    }
    (gusts.into_iter())
        .map(|(at, gust)| {
            let wind = Vector::from_array(gust.wind);
            let strength = wind.length();
            let mut push = Vector::from_array(gust.heave) * volume;
            if strength > 0.0 {
                let way = wind / strength;
                let blown = face.force(*body.rotation(), way * strength.sqrt(), DRAG);
                let past = gust.speed - body.linvel().dot(way);
                push += blown * carried(blown.length() / body.mass(), past);
            }
            (at, push / count)
        })
        .collect()
}

/// What a body gets that is solid in the blast's voxels: what presses on each
/// side of it.
fn in_solid(
    blast: &dyn DynamicsBlast,
    body: &rapier3d_f64::prelude::RigidBody,
    bounds: &Aabb,
    face: Face,
    grain: f64,
) -> Pushes {
    let mut pushes = Vec::new();
    for axis in 0..3 {
        let [a, b] = [(axis + 1) % 3, (axis + 2) % 3];
        let mut normal = Vector::ZERO;
        normal[axis] = 1.0;
        let area = face.shown(*body.rotation(), normal);
        let (across, down) = (spots(bounds, a, grain), spots(bounds, b, grain));
        let count = (across.clone().count() * down.clone().count()) as f64;
        for (side, sign) in [(bounds.mins[axis], 1.0), (bounds.maxs[axis], -1.0)] {
            for a_at in across.clone() {
                for b_at in down.clone() {
                    let mut at = Vector::ZERO;
                    (at[axis], at[a], at[b]) = (side - sign * 0.5 * grain, a_at, b_at);
                    let pressed = blast.gust(at.to_array()).map_or(0.0, |gust| gust.pressed);
                    if pressed != 0.0 {
                        pushes.push((at, normal * (sign * pressed * area / count)));
                    }
                }
            }
        }
    }
    pushes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DynamicsBodyId, DynamicsBodyInput, DynamicsShape, DynamicsSleep};

    /// Air to the right of a wall at x = 0, that a blast went through.
    struct Blown(DynamicsGust);

    impl DynamicsBlast for Blown {
        fn reach(&self) -> [[f64; 3]; 2] {
            [[-5.0; 3], [5.0; 3]]
        }

        fn grain(&self) -> f64 {
            0.125
        }

        fn gust(&self, place: [f64; 3]) -> Option<DynamicsGust> {
            (place[0] > 0.0).then_some(self.0)
        }
    }

    fn crate_at(x: f64, half: f64, mass: f64) -> DynamicsSolver {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        let shape = DynamicsShape::Cuboid {
            half_extents: [half; 3],
        };
        solver
            .insert_body(DynamicsBodyInput {
                id: DynamicsBodyId(1),
                translation: [x, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                shape,
                mass,
                mass_properties: None,
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                locked_translation_axes: [false; 3],
                locked_rotation_axes: [false; 3],
                linear_damping: 0.0,
                angular_damping: 0.0,
                gravity_scale: 1.0,
                friction: 0.5,
                restitution: 0.0,
                collision_groups: 1,
                collision_mask: u32::MAX,
                enabled: true,
                sleeping: false,
                continuous_collision: false,
                sleep: DynamicsSleep::default(),
            })
            .unwrap();
        solver
    }

    fn speed(solver: &DynamicsSolver) -> Vector {
        solver.world.bodies[solver.bodies[&DynamicsBodyId(1)]].linvel()
    }

    #[test]
    fn a_heavy_thing_gets_the_whole_push_and_a_light_one_goes_with_the_wind() {
        let blown = Blown(DynamicsGust {
            heave: [40.0, 0.0, 0.0],
            wind: [50.0, 0.0, 0.0],
            speed: 30.0,
            pressed: 0.0,
        });
        let mut heavy = crate_at(2.0, 0.25, 100.0);
        heavy.blow(&blown);
        // 0.125 m³ of the pressure, a quarter of a square metre of the wind.
        let whole = (0.125 * 40.0 + 0.25 * DRAG * 50.0) / 100.0;
        assert!((speed(&heavy).x - whole).abs() < 1.0e-3, "{whole}");
        let mut light = crate_at(2.0, 0.25, 0.2);
        light.blow(&blown);
        let gone = speed(&light).x;
        assert!((40.0..=60.0).contains(&gone), "{gone}");
        // Far off nothing wakes.
        let mut away = crate_at(20.0, 0.25, 1.0);
        away.blow(&blown);
        assert_eq!(speed(&away), Vector::ZERO);
    }

    #[test]
    fn what_stands_as_solid_is_pushed_from_the_side_that_was_pressed() {
        let blown = Blown(DynamicsGust {
            pressed: 200.0,
            ..DynamicsGust::default()
        });
        // Its middle and its other side are in the wall.
        let mut door = crate_at(-0.25, 0.25, 10.0);
        door.blow(&blown);
        let gone = speed(&door);
        assert!((gone.x + 200.0 * 0.25 / 10.0).abs() < 1.0e-9, "{gone:?}");
        assert!(gone.y.abs() + gone.z.abs() < 1.0e-9, "{gone:?}");
    }
}
