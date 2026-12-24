//! Particles' descriptions as the card reads them (`particles.wgsl`
//! "Descriptions"), in one arena of vectors.

use std::ops::Range;

use glam::Vec3;
use render_presentation::{
    ParticleBlendMode, ParticleCollisionLimitBehavior, ParticleCollisionVolume,
    ParticleEmitterDescriptor, ParticleEmitterPatch, ParticleFacing, ParticleSizeMode,
    ParticleVisual,
};

use super::places::Most;
use super::ranges::Ranges;

/// Vectors of a description before its keys and volumes.
const ROW: u32 = 12;
const CUBE: u32 = 1;
const WORLD_SIZE: u32 = 2;
const ADDITIVE: u32 = 4;
const COLLIDES: u32 = 8;
const KILLED: u32 = 16;
const FACES_VELOCITY: u32 = 32;
const FACES_WORLD: u32 = 64;
const TURNED: u32 = 128;
const BALL: u32 = 256;
const BACKDROP: u32 = 512;
const MEETS_WORLD: u32 = 1024;
const ANY_FRAME: u32 = 2048;

pub(super) type Vector = [f32; 4];

/// Where a description stands: its vectors, and its number among the
/// descriptions held, by which a view's list finds its bucket.
#[derive(Debug, Clone)]
pub(super) struct Place {
    pub vectors: Range<u32>,
    pub slot: u32,
}

#[derive(Default)]
pub(super) struct Rows {
    ranges: Ranges,
    slots: Ranges,
    vectors: Vec<Vector>,
    /// The vectors the card has not been given.
    unsent: Option<Range<u32>>,
    /// Let go while steps that read them may still wait to be taken: their
    /// vectors, and a description's number.
    let_go: Vec<(Range<u32>, Option<u32>)>,
}

impl Rows {
    pub fn vectors(&self) -> &[Vector] {
        &self.vectors
    }

    /// The numbers descriptions have taken reach here.
    pub fn slots(&self) -> u32 {
        self.slots.end()
    }

    /// The vectors written since the last call, for the steps queued since:
    /// what was let go until now has its last readers among them, and others
    /// may take its room.
    pub fn take_unsent(&mut self) -> Option<Range<u32>> {
        for (vectors, slot) in self.let_go.drain(..) {
            if let Some(slot) = slot {
                self.slots.give(slot..slot + 1);
            }
            self.ranges.give(vectors);
        }
        self.unsent.take()
    }

    pub fn add(&mut self, descriptor: &ParticleEmitterDescriptor) -> Place {
        let vectors = self.ranges.take(length(descriptor), u32::MAX);
        let one = self.slots.take(1, u32::MAX).expect("no limit");
        let place = Place {
            vectors: vectors.expect("no limit"),
            slot: one.start,
        };
        self.write(place.vectors.clone(), &encoded(descriptor, &place));
        place
    }

    /// Vectors of a list's places (`places.rs`), to be let go with
    /// [`Self::remove_list`].
    pub fn add_list(&mut self, list: &[Vector]) -> Range<u32> {
        let vectors = self.ranges.take(list.len() as u32, u32::MAX);
        let vectors = vectors.expect("no limit");
        self.write(vectors.clone(), list);
        vectors
    }

    fn write(&mut self, Range { start, end }: Range<u32>, vectors: &[Vector]) {
        if self.vectors.len() < self.ranges.end() as usize {
            self.vectors.resize(self.ranges.end() as usize, [0.0; 4]);
        }
        self.vectors[start as usize..end as usize].copy_from_slice(vectors);
        self.unsent = Some(match self.unsent.take() {
            Some(unsent) => unsent.start.min(start)..unsent.end.max(end),
            None => start..end,
        });
    }

    /// Let a description go. All waiting steps are taken with the vectors as
    /// they are by then, so its room stays its own until they are: a step
    /// that found another's there would take its floats for counts.
    pub fn remove(&mut self, place: Place) {
        self.let_go.push((place.vectors, Some(place.slot)));
    }

    pub fn remove_list(&mut self, vectors: Range<u32>) {
        self.let_go.push((vectors, None));
    }
}

fn volumes(descriptor: &ParticleEmitterDescriptor) -> &[ParticleCollisionVolume] {
    (descriptor.collision.as_ref()).map_or(&[], |collision| &collision.volumes)
}

fn length(descriptor: &ParticleEmitterDescriptor) -> u32 {
    ROW + (descriptor.size_curve.len()
        + 2 * descriptor.color_curve.len()
        + 2 * volumes(descriptor).len()) as u32
}

fn encoded(descriptor: &ParticleEmitterDescriptor, place: &Place) -> Vec<Vector> {
    let bits = |values: [u32; 4]| values.map(f32::from_bits);
    let with = |[x, y, z]: [f32; 3], w: f32| [x, y, z, w];
    let flag = |on: bool, bit: u32| if on { bit } else { 0 };
    let collision = descriptor.collision.as_ref();
    let motion = &descriptor.motion;
    let flags = flag(descriptor.visual == ParticleVisual::Cube, CUBE)
        | flag(descriptor.size_mode == ParticleSizeMode::World, WORLD_SIZE)
        | flag(descriptor.blend == ParticleBlendMode::Additive, ADDITIVE)
        | flag(collision.is_some(), COLLIDES)
        | flag(
            collision.is_some_and(|collision| {
                collision.limit_behavior == ParticleCollisionLimitBehavior::Kill
            }),
            KILLED,
        )
        | flag(motion.facing == ParticleFacing::Velocity, FACES_VELOCITY)
        | flag(motion.facing == ParticleFacing::World, FACES_WORLD)
        | flag(motion.turned, TURNED)
        | flag(
            motion.any_frame
                || matches!(descriptor.visual, ParticleVisual::Shape { shape } if !shape.plays()),
            ANY_FRAME,
        )
        | flag(motion.spawn_ball, BALL)
        | flag(descriptor.backdrop, BACKDROP)
        | flag(
            collision.is_some_and(|collision| collision.world) && !descriptor.backdrop,
            MEETS_WORLD,
        );
    let frames = match &descriptor.visual {
        ParticleVisual::Billboard { sprite } => f32::from(sprite.frame_count.max(1)),
        ParticleVisual::Cube => 1.0,
        ParticleVisual::Shape { shape } => f32::from(super::shapes::frames(*shape)),
    };
    let sizes = descriptor.size_curve.len() as u32;
    let colors = descriptor.color_curve.len() as u32;
    let volumes = volumes(descriptor);
    let first_size = place.vectors.start + ROW;
    let first_color = first_size + sizes;
    let first_volume = first_color + 2 * colors;
    let [low, high] = descriptor.lifetime_seconds;
    let mut row = vec![
        with(descriptor.acceleration, low),
        with(descriptor.velocity_min, high),
        with(descriptor.velocity_max, f32::from_bits(flags)),
        [
            descriptor.softness_metres.max(0.0),
            descriptor.flipbook_frames_per_second,
            frames,
            f32::from_bits(place.slot),
        ],
        bits([first_size, sizes, first_color, colors]),
        collision.map_or([0.0; 4], |collision| {
            [
                collision.radius,
                collision.restitution,
                collision.friction,
                collision.sleep_speed,
            ]
        }),
        bits([
            collision.map_or(0, |collision| u32::from(collision.maximum_impacts)),
            first_volume,
            volumes.len() as u32,
            0,
        ]),
        with(motion.spawn_half_extents, motion.anchor_velocity),
        with(
            crate::convert::vec3(motion.cone_direction)
                .try_normalize()
                .unwrap_or(Vec3::Y)
                .to_array(),
            motion.cone_degrees.clamp(0.0, 180.0).to_radians().cos(),
        ),
        [
            motion.cone_speed[0],
            motion.cone_speed[1],
            motion.drag.max(0.0),
            motion.wind,
        ],
        [
            motion.turbulence.max(0.0),
            motion.turbulence_metres.max(0.01),
            motion.stretch_seconds.max(0.0),
            motion.size_spread.clamp(0.0, 1.0),
        ],
        [
            motion.spin_degrees_per_second[0].to_radians(),
            motion.spin_degrees_per_second[1].to_radians(),
            motion.shade_spread.clamp(0.0, 1.0),
            0.0,
        ],
    ];
    row.extend((descriptor.size_curve.iter()).map(|key| [key.age, key.value, 0.0, 0.0]));
    for key in &descriptor.color_curve {
        row.extend([[key.age, 0.0, 0.0, 0.0], key.color]);
    }
    for volume in volumes {
        row.extend(match volume {
            ParticleCollisionVolume::Plane { normal, offset } => [with(*normal, *offset), [0.0; 4]],
            ParticleCollisionVolume::Aabb { minimum, maximum } => {
                [with(*minimum, 0.0), with(*maximum, 1.0)]
            }
        });
    }
    row
}

/// Whether particles born by either descriptor read the same description:
/// all but where, when and how many are born.
pub(super) fn same_row(a: &ParticleEmitterDescriptor, b: &ParticleEmitterDescriptor) -> bool {
    let born = ParticleEmitterDescriptor {
        anchor: a.anchor.clone(),
        rate_per_second: a.rate_per_second,
        burst_count: a.burst_count,
        max_particles: a.max_particles,
        visible: a.visible,
        seed: a.seed,
        ..b.clone()
    };
    born == *a
}

/// The wind `reach` reckons with at a share of 1, in metres per second.
const FASTEST_AIR: f32 = 20.0;

/// How far from where it was born a particle of `descriptor` may be within
/// `seconds`, at most its lifetime: the box's low and high corners, with its
/// size. `most` is of the places it may have been born at.
pub(super) fn reach(
    descriptor: &ParticleEmitterDescriptor,
    seconds: f32,
    most: Most,
) -> (Vec3, Vec3) {
    let vector = crate::convert::vec3;
    let root = most.scale.sqrt();
    let time = seconds.min(longest(descriptor) * root).max(0.0);
    let (slow, fast) = (
        vector(descriptor.velocity_min) * root,
        vector(descriptor.velocity_max) * root,
    );
    let fallen = vector(descriptor.acceleration) * (0.5 * time * (time + super::MAX_STEP));
    let low = (slow.min(fast) * time + fallen).min(slow.min(fast) * time);
    let high = (slow.max(fast) * time + fallen).max(slow.max(fast) * time);
    let (mut low, mut high) = (low.min(Vec3::ZERO), high.max(Vec3::ZERO));
    if descriptor.collision.is_some() {
        // A bounce turns it any way, at most as fast.
        let far = low.abs().max(high.abs());
        let far = Vec3::splat(far.length());
        (low, high) = (-far, far);
    }
    let motion = &descriptor.motion;
    let cone = motion.cone_speed[0].abs().max(motion.cone_speed[1].abs()) * root;
    let air = if motion.drag > 0.0 {
        (FASTEST_AIR + most.wind) * motion.wind.abs() + 2.0 * motion.turbulence * root
    } else {
        0.0
    };
    let born = vector(motion.spawn_half_extents).abs() * most.scale;
    let away = born + Vec3::splat((cone + air) * time);
    (low, high) = (low - away, high + away);
    let size = largest(descriptor) * most.scale + motion.stretch_seconds * cone * root;
    (low - size, high + size)
}

/// The longest a particle lives.
pub(super) fn longest(descriptor: &ParticleEmitterDescriptor) -> f32 {
    let [low, high] = descriptor.lifetime_seconds;
    low.max(high)
}

/// The largest size a particle has.
fn largest(descriptor: &ParticleEmitterDescriptor) -> f32 {
    (descriptor.size_curve.iter()).fold(0.0_f32, |largest, key| largest.max(key.value))
}

pub(super) fn patched(
    descriptor: &ParticleEmitterDescriptor,
    patch: &ParticleEmitterPatch,
) -> ParticleEmitterDescriptor {
    let visual = match (&patch.visual, &patch.sprite) {
        (Some(visual), _) => visual.clone(),
        (None, Some(sprite)) => ParticleVisual::Billboard {
            sprite: sprite.clone(),
        },
        (None, None) => descriptor.visual.clone(),
    };
    ParticleEmitterDescriptor {
        anchor: patch
            .anchor
            .clone()
            .unwrap_or_else(|| descriptor.anchor.clone()),
        visual,
        size_mode: patch.size_mode.unwrap_or(descriptor.size_mode),
        blend: patch.blend.unwrap_or(descriptor.blend),
        softness_metres: patch.softness_metres.unwrap_or(descriptor.softness_metres),
        lit: patch.lit.unwrap_or(descriptor.lit),
        rate_per_second: patch.rate_per_second.unwrap_or(descriptor.rate_per_second),
        burst_count: patch.burst_count.unwrap_or(descriptor.burst_count),
        lifetime_seconds: patch
            .lifetime_seconds
            .unwrap_or(descriptor.lifetime_seconds),
        velocity_min: patch.velocity_min.unwrap_or(descriptor.velocity_min),
        velocity_max: patch.velocity_max.unwrap_or(descriptor.velocity_max),
        acceleration: patch.acceleration.unwrap_or(descriptor.acceleration),
        size_curve: patch
            .size_curve
            .clone()
            .unwrap_or_else(|| descriptor.size_curve.clone()),
        color_curve: patch
            .color_curve
            .clone()
            .unwrap_or_else(|| descriptor.color_curve.clone()),
        flipbook_frames_per_second: patch
            .flipbook_frames_per_second
            .unwrap_or(descriptor.flipbook_frames_per_second),
        seed: descriptor.seed,
        max_particles: patch.max_particles.unwrap_or(descriptor.max_particles),
        visible: patch.visible.unwrap_or(descriptor.visible),
        collision: match &patch.collision {
            Some(collision) => collision.clone(),
            None => descriptor.collision.clone(),
        },
        motion: patch.motion.unwrap_or(descriptor.motion),
        // An emitter keeps its layer: the patch moves it within it.
        backdrop: descriptor.backdrop,
    }
}
