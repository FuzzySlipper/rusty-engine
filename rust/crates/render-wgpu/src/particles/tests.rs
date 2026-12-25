//! The steps on a device, read back.

use render_presentation::{
    ParticleCollisionDescriptor, ParticleCollisionLimitBehavior, ParticleCollisionVolume,
    ParticleColorKey, ParticleEmitterHandle, ParticleEmitterPatch, ParticleMotion, ParticlePlace,
    ParticleScalarKey, ParticleVisual,
};

use super::*;
use crate::shaders::Shaders;
use crate::Gpu;
use render_model::FogStirrerDescriptor;

/// A living particle as the card has it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Living {
    position: Vec3,
    age: f32,
    velocity: Vec3,
    lifetime: f32,
    previous: Vec3,
    sleeping: bool,
}

/// Particles with a card of their own.
fn simulated(gpu: &Gpu) -> Particles {
    let mut shaders = Shaders::new();
    Particles {
        card: Some(Card::new(gpu, Pipelines::new(&gpu.device, &mut shaders))),
        ..Default::default()
    }
}

impl Particles {
    /// Takes the queued steps and reads the living particles, in the order
    /// of their places.
    fn living(&mut self, gpu: &Gpu) -> Vec<Living> {
        self.flush(gpu);
        let listed: Vec<(u32, u32)> = self.listed().collect();
        let card = self.card.as_ref().expect("simulated");
        let words = card.read_pool(gpu).expect("read back");
        let float = |word: u32| f32::from_bits(word);
        let vector = |at: &[u32]| Vec3::new(float(at[0]), float(at[1]), float(at[2]));
        (listed.iter())
            .flat_map(|(block, serial)| {
                (block * BLOCK..(block + 1) * BLOCK).map(move |place| (place, *serial))
            })
            .filter_map(|(place, serial)| {
                let words = &words[place as usize * 20..][..20];
                let (age, lifetime) = (float(words[3]), float(words[7]));
                (words[11] == serial && age < lifetime).then(|| Living {
                    position: vector(words),
                    age,
                    velocity: vector(&words[4..]),
                    lifetime,
                    previous: vector(&words[8..]),
                    sleeping: words[17] & 0x8000 != 0,
                })
            })
            .collect()
    }
}

fn burst(count: u32) -> ParticleEmitterDescriptor {
    ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World {
            position: [0.0, 1.0, 0.0],
        },
        visual: ParticleVisual::Cube,
        size_mode: Default::default(),
        blend: Default::default(),
        softness_metres: 0.0,
        lit: false,
        rate_per_second: 0.0,
        burst_count: count,
        lifetime_seconds: [1.0, 2.0],
        velocity_min: [-1.0, 2.0, -1.0],
        velocity_max: [1.0, 3.0, 1.0],
        acceleration: [0.0, -9.8, 0.0],
        size_curve: vec![
            ParticleScalarKey {
                age: 0.0,
                value: 0.2,
            },
            ParticleScalarKey {
                age: 1.0,
                value: 0.0,
            },
        ],
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: [1.0, 0.5, 0.0, 1.0],
        }],
        flipbook_frames_per_second: 0.0,
        seed: 7,
        max_particles: 64,
        visible: true,
        collision: None,
        backdrop: false,
        motion: Default::default(),
    }
}

const NO_ENTITIES: &dyn Fn(u64) -> Option<[f32; 3]> = &|_| None;

fn emit(
    particles: &mut Particles,
    descriptor: ParticleEmitterDescriptor,
) -> Result<(), ParticleIssue> {
    particles.apply(
        &ParticleProjectionOp::Emit {
            signal_id: "hit".to_owned(),
            descriptor,
        },
        None,
        NO_ENTITIES,
    )
}

fn create(
    particles: &mut Particles,
    handle: u64,
    descriptor: ParticleEmitterDescriptor,
    texture: Option<u32>,
) -> Result<(), ParticleIssue> {
    let handle = ParticleEmitterHandle::new(handle);
    particles.apply(
        &ParticleProjectionOp::Create { handle, descriptor },
        texture,
        NO_ENTITIES,
    )
}

fn destroy(particles: &mut Particles, handle: u64) -> Result<(), ParticleIssue> {
    let handle = ParticleEmitterHandle::new(handle);
    particles.apply(&ParticleProjectionOp::Destroy { handle }, None, NO_ENTITIES)
}

#[test]
fn a_burst_ages_only_on_engine_time_and_is_seeded() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    emit(&mut particles, burst(16)).unwrap();
    let first = particles.living(&gpu);
    assert_eq!((first.len(), particles.alive()), (16, 16));
    // Held: no Engine time passes, nothing moves.
    particles.advance(0.0, NO_ENTITIES);
    assert_eq!(particles.living(&gpu), first);
    for particle in &first {
        assert_eq!((particle.age, particle.position), (0.0, Vec3::Y));
        assert!((1.0..=2.0).contains(&particle.lifetime), "{particle:?}");
        let velocity = particle.velocity;
        assert!(velocity.x.abs() <= 1.0 && velocity.z.abs() <= 1.0);
        assert!((2.0..=3.0).contains(&velocity.y), "{particle:?}");
    }
    assert!(
        first[1..]
            .iter()
            .all(|other| other.velocity != first[0].velocity),
        "each its own"
    );
    particles.advance(0.1, NO_ENTITIES);
    let later = particles.living(&gpu);
    assert!(later
        .iter()
        .all(|p| p.position.y > 1.0 && (p.age - 0.1).abs() < 1e-5));
    // The same seed spawns the same burst.
    let mut again = simulated(&gpu);
    emit(&mut again, burst(16)).unwrap();
    assert_eq!(again.living(&gpu), first);
    // One of nothing is over at once, and lets the others live.
    emit(&mut particles, burst(0)).unwrap();
    assert_eq!((particles.emitters.len(), particles.alive()), (1, 16));
    // Past the longest lifetime the burst and its emitter are gone.
    particles.advance(2.5, NO_ENTITIES);
    assert!(particles.living(&gpu).is_empty());
    assert!(particles.emitters.is_empty() && particles.alive() == 0);
}

#[test]
fn a_two_second_advance_ages_effects_fully() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    // A two-second advance arrives as 120 admitted 60 Hz steps (an
    // inspection advance, or a bounded gameplay advance) or as one long
    // update; either way every particle ages the full duration and a
    // continuous emitter spawns all through it.
    let run = |deltas: &[f32]| {
        let mut particles = simulated(&gpu);
        emit(&mut particles, burst(16)).unwrap();
        let mut descriptor = burst(0);
        descriptor.rate_per_second = 4.0;
        descriptor.lifetime_seconds = [10.0, 10.0];
        create(&mut particles, 5, descriptor, None).unwrap();
        for delta in deltas {
            particles.advance(*delta, NO_ENTITIES);
            if particles.steps_wait() {
                particles.flush(&gpu);
            }
        }
        assert_eq!(particles.alive(), 8);
        let mut ages: Vec<f32> = particles.living(&gpu).iter().map(|p| p.age).collect();
        ages.sort_by(f32::total_cmp);
        ages
    };
    // Every burst particle (lifetime at most 2 s) is gone in both, and the
    // emitter spawned its eight, a quarter of a second apart.
    for ages in [run(&[1.0 / 60.0; 120]), run(&[2.0])] {
        assert_eq!(ages.len(), 8, "{ages:?}");
        for (index, age) in ages.iter().enumerate() {
            let expected = index as f32 * 0.25;
            assert!((age - expected).abs() < 1e-3, "{ages:?}");
        }
    }
}

#[test]
fn creating_a_live_emitter_replaces_it_and_lets_go_of_its_state_once() {
    let mut particles = Particles::default();
    create(&mut particles, 4, burst(6), Some(1)).unwrap();
    // Another emitter shares slot 1 and keeps it alive.
    create(&mut particles, 9, burst(2), Some(1)).unwrap();
    assert_eq!(particles.alive(), 8);

    // Replacing with the same slot releases nothing.
    create(&mut particles, 4, burst(3), Some(1)).unwrap();
    assert!(particles.take_released_textures().is_empty());
    assert_eq!(particles.alive(), 5, "the old burst went with it");

    // Replacing with another slot: the old emitter's particles leave, slot 1
    // stays held by emitter 9, slot 2 is held by the new one.
    create(&mut particles, 4, burst(4), Some(2)).unwrap();
    assert!(particles.take_released_textures().is_empty());
    assert_eq!(particles.emitter_count(), 2);
    assert_eq!(particles.alive(), 6);
    assert!(particles.holds_texture(1) && particles.holds_texture(2));

    // Slot 1's last holder leaves: released once.
    destroy(&mut particles, 9).unwrap();
    assert_eq!(particles.take_released_textures(), vec![1]);
    destroy(&mut particles, 4).unwrap();
    assert_eq!(particles.take_released_textures(), vec![2]);
    assert_eq!(particles.alive(), 0);
    assert_eq!(
        destroy(&mut particles, 4),
        Err(ParticleIssue::UnknownHandle)
    );
    // Its blocks and descriptions are there to take again.
    assert_eq!(particles.blocks.take(2, 2), Some(0..2));
}

#[test]
fn continuous_emitters_spawn_on_their_rate_and_respect_their_bound() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let mut descriptor = burst(0);
    descriptor.rate_per_second = 10.0;
    descriptor.max_particles = 5;
    create(&mut particles, 3, descriptor, None).unwrap();
    particles.advance(0.25, NO_ENTITIES);
    assert_eq!(particles.living(&gpu).len(), 2);
    let issues = particles.advance(0.5, NO_ENTITIES);
    assert_eq!((particles.living(&gpu).len(), particles.alive()), (5, 5));
    assert_eq!(issues, vec![ParticleIssue::Dropped(2)]);
    destroy(&mut particles, 3).unwrap();
    assert!(particles.living(&gpu).is_empty());
}

/// An emitter spawning for longer than its places last goes round them, and
/// one whose rate rises goes on in more places while those in the old ones
/// live.
#[test]
fn a_stream_keeps_as_many_alive_as_its_rate_and_lifetime_make() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let mut descriptor = burst(0);
    descriptor.rate_per_second = 200.0;
    descriptor.lifetime_seconds = [0.5, 0.5];
    descriptor.max_particles = 10_000;
    create(&mut particles, 3, descriptor, None).unwrap();
    for _ in 0..180 {
        assert!(particles.advance(1.0 / 60.0, NO_ENTITIES).is_empty());
        if particles.steps_wait() {
            particles.flush(&gpu);
        }
    }
    let steady = particles.living(&gpu).len();
    assert!((99..=101).contains(&steady), "{steady} alive");
    assert_eq!(particles.blocks.end(), 3, "round and round in 192 places");
    let update = |particles: &mut Particles, patch| {
        let handle = ParticleEmitterHandle::new(3);
        particles
            .apply(
                &ParticleProjectionOp::Update { handle, patch },
                None,
                NO_ENTITIES,
            )
            .unwrap();
    };
    update(
        &mut particles,
        ParticleEmitterPatch {
            rate_per_second: Some(2000.0),
            ..Default::default()
        },
    );
    particles.advance(0.25, NO_ENTITIES);
    // Half of the hundred, and a quarter second of the new.
    let raised = particles.living(&gpu).len();
    assert!((548..=552).contains(&raised), "{raised} alive");
    particles.advance(1.0, NO_ENTITIES);
    let emitter = particles.emitters.values().next().unwrap();
    assert_eq!(emitter.segments.len(), 1, "the old places are given back");
    // A particle keeps what it was born with: the slow go on slowly beside
    // the fast, and the old description goes with the last of them.
    update(
        &mut particles,
        ParticleEmitterPatch {
            velocity_min: Some([100.0, 0.0, 0.0]),
            velocity_max: Some([100.0, 0.0, 0.0]),
            ..Default::default()
        },
    );
    particles.advance(0.1, NO_ENTITIES);
    let living = particles.living(&gpu);
    let fast = living.iter().filter(|p| p.velocity.x > 50.0).count();
    assert!((198..=202).contains(&fast), "{fast} fast");
    assert!(living.len() - fast > 700, "{} in all", living.len());
    particles.advance(1.0, NO_ENTITIES);
    let emitter = particles.emitters.values().next().unwrap();
    assert_eq!(emitter.looks.len(), 1);
}

/// A moving emitter leaves its particles along its way, not in a clump a
/// step, and each particle's previous place is where the last frame drew it.
#[test]
fn a_moving_emitter_spawns_along_its_way_and_frames_are_measured_between() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let mut descriptor = burst(0);
    descriptor.anchor = ParticleAnchor::EntityAttached {
        entity: 9,
        offset: [0.0; 3],
    };
    descriptor.rate_per_second = 1000.0;
    descriptor.lifetime_seconds = [10.0, 10.0];
    descriptor.max_particles = 1000;
    (descriptor.velocity_min, descriptor.velocity_max) = ([0.0; 3], [0.0; 3]);
    descriptor.acceleration = [0.0; 3];
    create(&mut particles, 3, descriptor, None).unwrap();
    particles.advance(0.001, &|_| Some([0.0; 3]));
    particles.advance(0.1, &|_| Some([10.0, 0.0, 0.0]));
    let mut along: Vec<f32> = (particles.living(&gpu).iter())
        .map(|p| p.position.x)
        .collect();
    along.sort_by(f32::total_cmp);
    assert_eq!(along.len(), 101);
    for pair in along.windows(2) {
        assert!((pair[1] - pair[0] - 0.1).abs() < 0.01, "{along:?}");
    }

    let mut particles = simulated(&gpu);
    let mut descriptor = burst(4);
    descriptor.acceleration = [0.0; 3];
    emit(&mut particles, descriptor).unwrap();
    particles.flush(&gpu);
    particles.drawn();
    // Two steps between frames: from the first's place, not the second's.
    particles.advance(0.01, NO_ENTITIES);
    particles.advance(0.01, NO_ENTITIES);
    for particle in particles.living(&gpu) {
        let way = particle.position - particle.previous;
        assert!((way - particle.velocity * 0.02).length() < 1e-4);
    }
    particles.drawn();
    assert!(particles.moved);
    particles.flush(&gpu);
    particles.drawn();
    assert!(!particles.moved, "held, they draw as standing still");
}

#[test]
fn entity_anchors_resolve_through_the_caller_and_planes_stop_particles() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let mut descriptor = burst(4);
    descriptor.anchor = ParticleAnchor::EntityAttached {
        entity: 9,
        offset: [0.0, 0.5, 0.0],
    };
    descriptor.collision = Some(ParticleCollisionDescriptor {
        world: false,
        radius: 0.0,
        restitution: 0.0,
        friction: 1.0,
        maximum_impacts: 1,
        sleep_speed: 0.1,
        limit_behavior: ParticleCollisionLimitBehavior::Sleep,
        volumes: vec![ParticleCollisionVolume::Plane {
            normal: [0.0, 1.0, 0.0],
            offset: -0.5,
        }],
    });
    assert_eq!(
        emit(&mut particles, descriptor.clone()),
        Err(ParticleIssue::AnchorMissing)
    );
    let emit_at = |particles: &mut Particles, descriptor| {
        particles
            .apply(
                &ParticleProjectionOp::Emit {
                    signal_id: "hit".to_owned(),
                    descriptor,
                },
                None,
                &|entity| (entity == 9).then_some([2.0, 0.0, 0.0]),
            )
            .unwrap();
    };
    emit_at(&mut particles, descriptor.clone());
    for _ in 0..18 {
        particles.advance(0.05, NO_ENTITIES);
    }
    // Relative to the spawn anchor (y 0.5), the plane sits at y -0.5.
    let living = particles.living(&gpu);
    assert_eq!(living.len(), 4);
    assert!(
        (living.iter()).all(|p| p.sleeping && p.position.y.abs() < 0.001),
        "{living:?}"
    );

    // One that dies at its first impact is gone when it lands.
    let mut particles = simulated(&gpu);
    descriptor.collision.as_mut().unwrap().limit_behavior = ParticleCollisionLimitBehavior::Kill;
    emit_at(&mut particles, descriptor.clone());
    particles.advance(0.9, NO_ENTITIES);
    assert!(particles.living(&gpu).is_empty());

    // Among boxes: thrown at a wall they come back at half the speed.
    let mut particles = simulated(&gpu);
    descriptor.acceleration = [0.0; 3];
    (descriptor.velocity_min, descriptor.velocity_max) = ([4.0, 0.0, 0.0], [4.0, 0.0, 0.0]);
    descriptor.collision = Some(ParticleCollisionDescriptor {
        world: false,
        radius: 0.1,
        restitution: 0.5,
        friction: 0.0,
        maximum_impacts: 10,
        sleep_speed: 0.1,
        limit_behavior: ParticleCollisionLimitBehavior::Sleep,
        volumes: vec![ParticleCollisionVolume::Aabb {
            minimum: [1.1, -1.0, -1.0],
            maximum: [2.0, 1.0, 1.0],
        }],
    });
    emit_at(&mut particles, descriptor);
    particles.advance(0.5, NO_ENTITIES);
    for particle in particles.living(&gpu) {
        // A metre there in a quarter of a second, half a metre back.
        assert!((particle.position.x - 2.5).abs() < 0.01, "{particle:?}");
        assert!((particle.velocity.x + 2.0).abs() < 1e-3, "{particle:?}");
    }
}

/// The pool grows with what it holds, and what is in it stays.
#[test]
fn a_hundred_thousand_live_together() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    emit(&mut particles, burst(16)).unwrap();
    let first = particles.living(&gpu);
    let mut many = burst(100_000);
    many.max_particles = 100_000;
    emit(&mut particles, many).unwrap();
    let living = particles.living(&gpu);
    assert_eq!(living.len(), 100_016);
    assert_eq!(living[..16], first[..]);
    // A software adapter's pool takes what it can move, and says so.
    let mut few = Particles::new(true);
    let mut many = burst(100_000);
    many.max_particles = 100_000;
    assert_eq!(
        emit(&mut few, many),
        Err(ParticleIssue::Full(100_000 - 65_536))
    );
    assert_eq!(few.alive(), 65_536);
}

/// A renderer built afresh and given another's living particles goes on as
/// the other does: a stream, a burst, and what an update left with an older
/// description, but nothing of an emitter it has not.
#[test]
fn carried_particles_go_on_as_they_would_have() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut stream = burst(0);
    stream.rate_per_second = 90.0;
    stream.max_particles = 1000;
    let mut old = simulated(&gpu);
    create(&mut old, 3, stream.clone(), None).unwrap();
    create(&mut old, 4, stream.clone(), None).unwrap();
    emit(&mut old, burst(48)).unwrap();
    old.advance(0.35, NO_ENTITIES);
    let update = |particles: &mut Particles| {
        let patch = ParticleEmitterPatch {
            acceleration: Some([1.0, 0.0, 0.0]),
            ..Default::default()
        };
        let handle = ParticleEmitterHandle::new(3);
        let op = ParticleProjectionOp::Update { handle, patch };
        particles.apply(&op, None, NO_ENTITIES).unwrap();
    };
    update(&mut old);
    old.advance(0.35, NO_ENTITIES);
    let read = old.read(&gpu);
    let mut living: LivingParticles =
        serde_json::from_str(&serde_json::to_string(&read).unwrap()).unwrap();
    living.particles = read.particles.clone();
    assert_eq!(living, read);

    let mut new = simulated(&gpu);
    create(&mut new, 3, stream, None).unwrap();
    update(&mut new);
    new.adopt(living, &mut |_| None);
    destroy(&mut old, 4).unwrap();
    for seconds in [0.0, 0.4, 0.8, 0.8] {
        old.advance(seconds, NO_ENTITIES);
        new.advance(seconds, NO_ENTITIES);
        assert_eq!(new.alive(), old.alive());
        let (new, old) = (new.living(&gpu), old.living(&gpu));
        assert_eq!(new.len(), old.len());
        assert!(!new.is_empty());
        let by_seed = |mut living: Vec<Living>| {
            living.sort_by_key(|of| (of.lifetime.to_bits(), of.age.to_bits()));
            living
        };
        for (new, old) in by_seed(new).iter().zip(&by_seed(old)) {
            assert!((new.position - old.position).length() < 1e-4);
            assert!((new.age - old.age).abs() < 1e-4);
        }
    }
}

/// Of `count` still particles in air, for a second.
fn in_air(gpu: &Gpu, air: Air, motion: ParticleMotion, falls: f32) -> Vec<Living> {
    let mut particles = simulated(gpu);
    particles.air = air;
    let mut descriptor = burst(64);
    descriptor.motion = motion;
    descriptor.lifetime_seconds = [10.0, 10.0];
    (descriptor.velocity_min, descriptor.velocity_max) = ([0.0; 3], [0.0; 3]);
    descriptor.acceleration = [0.0, -falls, 0.0];
    emit(&mut particles, descriptor).unwrap();
    for _ in 0..60 {
        particles.advance(1.0 / 60.0, NO_ENTITIES);
        particles.flush(gpu);
    }
    particles.living(gpu)
}

#[test]
fn air_takes_particles_along_by_their_drag() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let motion = ParticleMotion {
        drag: 5.0,
        wind: 1.0,
        ..Default::default()
    };
    let wind = || Air {
        wind: [0.6, 0.8, 2.0, 0.0],
        ..Default::default()
    };
    // Falling as fast as the air lets it, and along with the wind.
    for particle in in_air(&gpu, wind(), motion, 10.0) {
        let expected = Vec3::new(3.6, -2.0, 4.8);
        assert!(
            (particle.velocity - expected).length() < 0.1,
            "{particle:?}"
        );
    }
    // Nothing without drag.
    let heavy = ParticleMotion {
        drag: 0.0,
        ..motion
    };
    for particle in in_air(&gpu, wind(), heavy, 10.0) {
        assert!((particle.velocity - Vec3::new(0.0, -10.0, 0.0)).length() < 0.01);
    }
    // Eddies take each its own way, about as fast as told, and no way more
    // than another.
    let eddies = ParticleMotion {
        drag: 5.0,
        turbulence: 1.0,
        turbulence_metres: 0.5,
        spawn_half_extents: [4.0; 3],
        ..Default::default()
    };
    let drawn = in_air(&gpu, Air::default(), eddies, 0.0);
    let mean = drawn.iter().map(|of| of.velocity).sum::<Vec3>() / drawn.len() as f32;
    let speed = drawn.iter().map(|of| of.velocity.length()).sum::<f32>() / drawn.len() as f32;
    assert!((0.4..2.0).contains(&speed), "{speed}");
    assert!(mean.length() < 0.5, "{mean}");
}

#[test]
fn a_stirrer_takes_along_what_it_passes_through_and_sweeps_up_what_lies() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let stirrer = |x: f32| FogStirrerDescriptor {
        position: [x, 0.5, 0.0],
        velocity: [4.0, 0.0, 0.0],
        radius: 0.6,
        push: 1.0,
        clear: 0.0,
        outward: 0.0,
    };
    let mut particles = simulated(&gpu);
    let mut descriptor = burst(64);
    descriptor.motion = ParticleMotion {
        drag: 4.0,
        spawn_half_extents: [0.3, 0.0, 0.3],
        ..Default::default()
    };
    descriptor.lifetime_seconds = [20.0, 20.0];
    (descriptor.velocity_min, descriptor.velocity_max) = ([0.0; 3], [0.0; 3]);
    descriptor.collision = Some(ParticleCollisionDescriptor {
        world: false,
        radius: 0.0,
        restitution: 0.0,
        friction: 1.0,
        maximum_impacts: 1,
        sleep_speed: 0.1,
        limit_behavior: ParticleCollisionLimitBehavior::Sleep,
        volumes: vec![ParticleCollisionVolume::Aabb {
            minimum: [-20.0, -2.0, -20.0],
            maximum: [20.0, -1.0, 20.0],
        }],
    });
    emit(&mut particles, descriptor).unwrap();
    particles.advance(2.0, NO_ENTITIES);
    let lying = particles.living(&gpu);
    assert!(lying.iter().all(|of| of.sleeping));
    for frame in 0..60 {
        particles.air.stirrers = vec![stirrer(-2.0 + 4.0 * frame as f32 / 60.0)];
        particles.advance(1.0 / 60.0, NO_ENTITIES);
        particles.flush(&gpu);
    }
    let swept = particles.living(&gpu);
    let along = |of: &[Living]| of.iter().map(|of| of.position.x).sum::<f32>() / of.len() as f32;
    assert!(along(&swept) > along(&lying) + 0.3, "{}", along(&swept));
}

#[test]
fn a_blast_blows_away_what_is_round_it() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let mut descriptor = burst(64);
    descriptor.motion = ParticleMotion {
        drag: 4.0,
        spawn_half_extents: [1.0; 3],
        ..Default::default()
    };
    descriptor.lifetime_seconds = [20.0, 20.0];
    descriptor.acceleration = [0.0; 3];
    (descriptor.velocity_min, descriptor.velocity_max) = ([0.0; 3], [0.0; 3]);
    emit(&mut particles, descriptor).unwrap();
    particles.advance(0.01, NO_ENTITIES);
    let out = |of: &[Living]| of.iter().map(|of| of.position.length()).sum::<f32>() / 64.0;
    let before = out(&particles.living(&gpu));
    particles.air.stirrers = vec![FogStirrerDescriptor {
        position: [0.0; 3],
        velocity: [0.0; 3],
        radius: 3.0,
        push: 0.0,
        clear: 0.0,
        outward: 20.0,
    }];
    particles.advance(0.1, NO_ENTITIES);
    particles.flush(&gpu);
    particles.air.stirrers.clear();
    particles.advance(0.5, NO_ENTITIES);
    let after = particles.living(&gpu);
    assert_eq!(after.len(), 64);
    assert!(out(&after) > before + 1.0, "{before} to {}", out(&after));
}

#[test]
fn a_cone_a_ball_and_a_moving_anchor_set_particles_out() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let mut descriptor = burst(64);
    (descriptor.velocity_min, descriptor.velocity_max) = ([0.0; 3], [0.0; 3]);
    descriptor.acceleration = [0.0; 3];
    descriptor.motion = ParticleMotion {
        spawn_half_extents: [0.5; 3],
        spawn_ball: true,
        cone_direction: [3.0, 0.0, 0.0],
        cone_degrees: 20.0,
        cone_speed: [5.0, 6.0],
        ..Default::default()
    };
    emit(&mut particles, descriptor.clone()).unwrap();
    let born = particles.living(&gpu);
    assert_eq!(born.len(), 64);
    for of in &born {
        assert!((of.position - Vec3::Y).length() <= 0.501, "{of:?}");
        let speed = of.velocity.length();
        assert!((4.99..=6.01).contains(&speed), "{of:?}");
        assert!(of.velocity.x / speed >= 20f32.to_radians().cos() - 1e-4);
    }
    // Shaken off a thing that goes 3 m/s along z.
    descriptor.motion = ParticleMotion {
        anchor_velocity: 0.5,
        ..Default::default()
    };
    descriptor.anchor = ParticleAnchor::EntityAttached {
        entity: 9,
        offset: [0.0; 3],
    };
    (descriptor.rate_per_second, descriptor.burst_count) = (100.0, 0);
    let mut particles = simulated(&gpu);
    create(&mut particles, 2, descriptor, None).unwrap();
    for frame in 0..10 {
        let at = |_| Some([0.0, 0.0, 0.3 * frame as f32]);
        particles.advance(0.1, &at);
        particles.flush(&gpu);
    }
    let shaken = particles.living(&gpu);
    let moving = shaken.iter().filter(|of| of.age < 0.8);
    assert!(moving.clone().count() > 40);
    for of in moving {
        assert!(
            (of.velocity - Vec3::new(0.0, 0.0, 1.5)).length() < 1e-3,
            "{of:?}"
        );
    }
}

/// All waiting steps are taken at once, with the descriptions as they are by
/// then: one born in the room of one that waiting steps still move would have
/// those read its floats as counts, and hang the card.
#[test]
fn a_description_keeps_its_room_while_steps_that_read_it_wait() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let mut short = burst(4);
    short.lifetime_seconds = [0.1, 0.1];
    let mut long = burst(4);
    long.color_curve = vec![long.color_curve[0].clone(); 3];
    let room = |particles: &Particles| {
        let looks = particles.emitters.values().flat_map(|of| &of.looks);
        looks.map(|look| look.place.vectors.clone()).next().unwrap()
    };
    emit(&mut particles, short.clone()).unwrap();
    let first = room(&particles);
    particles.advance(0.2, NO_ENTITIES);
    assert_eq!(particles.alive(), 0);
    emit(&mut particles, long).unwrap();
    assert!(room(&particles).start >= first.end);
    // Once they are taken it is anyone's.
    particles.advance(2.5, NO_ENTITIES);
    assert!(particles.living(&gpu).is_empty());
    emit(&mut particles, short).unwrap();
    assert_eq!(room(&particles), first);
}

#[test]
fn an_output_has_what_simulates_them_made_before_the_first() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    if gpu.is_software() || Card::refusal(&gpu).is_some() {
        crate::not_run::not_run("no particles are simulated on this device");
        return;
    }
    let mut renderer = crate::Renderer::new(&gpu, crate::RendererOptions::default());
    assert!(
        renderer.particles.coming.is_none(),
        "a reading makes its own"
    );
    renderer.name_world_targets();
    assert!(renderer.particles.coming.is_some());
    renderer.ready_particles().expect("simulated");
    assert!(renderer.particles.coming.is_none() && renderer.particles.card.is_some());
}

fn place(x: f32, weight: f32) -> ParticlePlace {
    ParticlePlace {
        position: [x, 0.0, 0.0],
        half_width: 0.5,
        weight,
        scale: 1.0,
        wind: [0.0; 2],
    }
}

fn set_places(particles: &mut Particles, places: &[ParticlePlace]) {
    let op = ParticleProjectionOp::SetPlaces {
        list: 9,
        places: places.into(),
    };
    particles.apply(&op, None, NO_ENTITIES).unwrap();
}

/// Things that stay where they are born, at the places of list 9.
fn at_places(count: u32, scaled: bool) -> ParticleEmitterDescriptor {
    ParticleEmitterDescriptor {
        anchor: ParticleAnchor::Places {
            list: 9,
            offset: [0.0, 0.25, 0.0],
            scaled,
        },
        velocity_min: [0.0; 3],
        velocity_max: [0.0; 3],
        acceleration: [0.0; 3],
        lifetime_seconds: [4.0, 4.0],
        max_particles: 100_000,
        ..burst(count)
    }
}

#[test]
fn births_follow_the_places_weights_and_the_living_stay_when_they_change() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    // None are born while there is no list.
    create(&mut particles, 1, at_places(50, false), None).unwrap();
    assert!(particles.living(&gpu).is_empty());

    // Each lies by its place, with the emitter's offset, and none by the
    // place without a weight.
    let shares = |living: &[Living]| {
        [0.0, 10.0, 20.0, 30.0].map(|x| {
            let by = |of: &&Living| (of.position.x - x).abs() <= 0.5;
            living.iter().filter(by).count()
        })
    };
    set_places(
        &mut particles,
        &[
            place(0.0, 1.0),
            place(10.0, 3.0),
            place(20.0, 0.0),
            place(30.0, 6.0),
        ],
    );
    emit(&mut particles, at_places(1000, false)).unwrap();
    let born = particles.living(&gpu);
    let by_place = shares(&born);
    assert_eq!(born.len(), 1000);
    for (count, share) in by_place.into_iter().zip([100, 300, 0, 600_usize]) {
        assert!(count.abs_diff(share) <= 6, "{by_place:?}");
    }
    assert!(born
        .iter()
        .all(|of| of.position.y == 0.25 && of.position.z.abs() <= 0.5));

    // A few in each step follow them as well.
    let mut stream = at_places(0, false);
    stream.rate_per_second = 600.0;
    let mut slow = simulated(&gpu);
    set_places(
        &mut slow,
        &[place(0.0, 1.0), place(10.0, 3.0), place(30.0, 6.0)],
    );
    create(&mut slow, 1, stream, None).unwrap();
    for _ in 0..60 {
        slow.advance(1.0 / 60.0, NO_ENTITIES);
    }
    let by_place = shares(&slow.living(&gpu));
    for (count, share) in by_place.into_iter().zip([60, 180, 0, 360_usize]) {
        assert!(count.abs_diff(share) <= 6, "{by_place:?}");
    }

    // The list is replaced, and what lives does not move; what is born next
    // is at the new places. Then it is taken away, and none are born.
    set_places(&mut particles, &[place(20.0, 1.0)]);
    let still = particles.living(&gpu);
    assert_eq!(still, born);
    emit(&mut particles, at_places(40, false)).unwrap();
    assert_eq!(shares(&particles.living(&gpu))[2], 40);
    set_places(&mut particles, &[]);
    emit(&mut particles, at_places(40, false)).unwrap();
    assert_eq!(particles.living(&gpu).len(), 1040);
}

#[test]
fn a_stream_over_places_is_born_there_after_a_shift_a_restore_and_a_new_anchor() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let one = |x| ParticlePlace {
        half_width: 0.0,
        ..place(x, 1.0)
    };
    // Two in each step.
    let stream = || ParticleEmitterDescriptor {
        rate_per_second: 120.0,
        ..at_places(0, false)
    };
    let update = |particles: &mut Particles, anchor| {
        let handle = ParticleEmitterHandle::new(1);
        let patch = ParticleEmitterPatch {
            anchor: Some(anchor),
            ..Default::default()
        };
        let op = ParticleProjectionOp::Update { handle, patch };
        particles.apply(&op, None, NO_ENTITIES).unwrap();
    };
    // Where along x each one lives, in order.
    let along = |particles: &mut Particles| {
        let mut along: Vec<f32> = (particles.living(&gpu).iter())
            .map(|of| of.position.x)
            .collect();
        along.sort_by(f32::total_cmp);
        along
    };
    set_places(&mut particles, &[one(100.0)]);
    create(&mut particles, 1, stream(), None).unwrap();
    particles.advance(1.0 / 60.0, NO_ENTITIES);
    assert_eq!(along(&mut particles), [100.0; 2]);

    // The world's origin moves, and the list is given anew: what lives is
    // moved, and what is born is at the new place.
    particles.shift(&gpu, Vec3::X * -100.0);
    set_places(&mut particles, &[one(0.0)]);
    particles.advance(1.0 / 60.0, NO_ENTITIES);
    assert_eq!(along(&mut particles), [0.0; 4]);

    // Another renderer goes on from there.
    let read = particles.read(&gpu);
    let mut restored = simulated(&gpu);
    set_places(&mut restored, &[one(0.0)]);
    create(&mut restored, 1, stream(), None).unwrap();
    restored.adopt(read, &mut |_| None);
    restored.advance(1.0 / 60.0, NO_ENTITIES);
    assert_eq!(along(&mut restored), [0.0; 6]);

    // To an anchor in the world and back leaves none on the way.
    let far = [40.0, 0.0, 0.0];
    update(&mut particles, ParticleAnchor::World { position: far });
    particles.advance(1.0 / 60.0, NO_ENTITIES);
    assert_eq!(along(&mut particles)[4..], [40.0; 2]);
    update(&mut particles, stream().anchor);
    particles.advance(1.0 / 60.0, NO_ENTITIES);
    assert_eq!(along(&mut particles)[..6], [0.0; 6]);
}

/// The world's origin moves with things alive in the world and in the
/// backdrop at once: the world's go along, the backdrop's stay, and so does
/// where the last frame drew each, from which the temporal stages take its
/// motion. So too in another renderer that takes them over.
#[test]
fn a_moved_origin_leaves_the_backdrops_where_they_are() {
    const OFFSET: Vec3 = Vec3::new(1024.0, 8.0, -512.0);
    const STEP: f32 = 1.0 / 60.0;
    const WORLD: Vec3 = Vec3::Y;
    /// The backdrop's stand apart, which tells them from the world's.
    const BACKDROP: Vec3 = Vec3::new(-100.0, 1.0, 0.0);
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let entity: EntityPositions<'_> = &|entity| {
        let place = if entity == 5 { WORLD } else { BACKDROP };
        Some((place + 7.0 * Vec3::X).to_array())
    };
    let kinds = [(1, 5, WORLD, false), (2, 6, BACKDROP, true)];
    let streams = kinds.map(|(handle, _, place, backdrop)| {
        let anchor = ParticleAnchor::World {
            position: place.to_array(),
        };
        let stream = ParticleEmitterDescriptor {
            anchor,
            rate_per_second: 120.0,
            max_particles: 500,
            backdrop,
            ..burst(20)
        };
        (handle, stream)
    });
    let bursts = kinds.map(|(_, entity, _, backdrop)| ParticleProjectionOp::Emit {
        signal_id: "hit".to_owned(),
        descriptor: ParticleEmitterDescriptor {
            anchor: ParticleAnchor::EntityAttached {
                entity,
                offset: [0.0; 3],
            },
            backdrop,
            ..burst(30)
        },
    });
    // Half a second of a stream and a burst of each kind, and what lives a
    // step later, here and in a renderer that took them over before the
    // move. No frame is drawn from ten steps before the move on, so that
    // what is read of the last one is what the move made of it.
    let play = |moves: bool| {
        let begun = || {
            let mut particles = simulated(&gpu);
            for (handle, stream) in &streams {
                create(&mut particles, *handle, stream.clone(), None).unwrap();
            }
            particles
        };
        let mut particles = begun();
        for step in 0..30 {
            particles.frame_drew = step <= 20;
            particles.advance(STEP, NO_ENTITIES);
        }
        let read = particles.read(&gpu);
        [(particles, None), (begun(), Some(read))].map(|(mut particles, read)| {
            // The call emits at entities, and then moves the origin.
            if moves {
                particles.coming_shifts.push_back(OFFSET);
            }
            if read.is_none() {
                for burst in &bursts {
                    particles.apply(burst, None, entity).unwrap();
                }
            }
            if moves {
                particles.shift(&gpu, OFFSET);
            }
            if let Some(read) = read {
                particles.adopt(read, &mut |_| None);
            }
            // The product gives what stands in the world its new place.
            if moves {
                let position = (WORLD + OFFSET).to_array();
                let handle = ParticleEmitterHandle::new(1);
                let patch = ParticleEmitterPatch {
                    anchor: Some(ParticleAnchor::World { position }),
                    ..Default::default()
                };
                let op = ParticleProjectionOp::Update { handle, patch };
                particles.apply(&op, None, NO_ENTITIES).unwrap();
            }
            particles.advance(STEP, NO_ENTITIES);
            let bounds: Vec<_> = (particles.emitters.values())
                .flat_map(|emitter| &emitter.looks)
                .filter(|look| look.descriptor.backdrop)
                .map(|look| (look.low, look.high))
                .collect();
            (particles.living(&gpu), bounds)
        })
    };
    let near = |a: Vec3, b: Vec3| (a - b).abs().max_element() < 1e-3;
    for ((stood, stood_in), (moved, moved_in)) in play(false).iter().zip(&play(true)) {
        assert_eq!(stood.len(), moved.len());
        // Of the world's and the backdrop's, those that a frame has drawn.
        let mut drawn = [0; 2];
        for (was, is) in stood.iter().zip(moved) {
            let backdrop = was.position.x < -50.0;
            let by = if backdrop { Vec3::ZERO } else { OFFSET };
            let off = is.position - was.position;
            // The entity's stand where the entity is after the call.
            let old = was.age > 12.0 * STEP;
            let at_entity = !old && near(off, Vec3::ZERO);
            assert!(near(off, by) || at_entity, "{was:?} came to {is:?}");
            assert!(near(is.previous - was.previous, off), "{was:?}, {is:?}");
            if old {
                assert!(!near(was.previous, was.position), "{was:?} moves");
                drawn[usize::from(backdrop)] += 1;
            }
        }
        assert!(drawn.into_iter().all(|count| count >= 30), "{drawn:?}");
        assert!(!stood_in.is_empty());
        assert_eq!(stood_in, moved_in);
    }
}

#[test]
fn a_list_replaced_while_steps_wait_gives_them_the_places_they_were_queued_with() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    set_places(&mut particles, &[place(0.0, 1.0)]);
    emit(&mut particles, at_places(30, false)).unwrap();
    particles.advance(1.0 / 60.0, NO_ENTITIES);
    set_places(&mut particles, &[place(50.0, 1.0), place(60.0, 1.0)]);
    // Its room may be another's only after the steps are taken.
    emit(&mut particles, burst(5)).unwrap();
    let near = (particles.living(&gpu).iter())
        .filter(|of| of.position.x.abs() <= 0.5 && of.position.y == 0.25)
        .count();
    assert_eq!(near, 30);
}

#[test]
fn what_is_born_at_a_larger_place_is_the_same_thing_larger() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let sized = |x, scale| ParticlePlace {
        half_width: 0.0,
        scale,
        ..place(x, 1.0)
    };
    set_places(&mut particles, &[sized(0.0, 1.0), sized(100.0, 4.0)]);
    let rising = |scaled| ParticleEmitterDescriptor {
        velocity_min: [0.0, 1.0, 0.0],
        velocity_max: [0.0, 1.0, 0.0],
        acceleration: [0.0, 2.0, 0.0],
        lifetime_seconds: [1.0, 1.0],
        motion: ParticleMotion {
            drag: 1.0,
            ..Default::default()
        },
        ..at_places(2, scaled)
    };
    emit(&mut particles, rising(true)).unwrap();
    let at = |particles: &mut Particles, x: f32| {
        let living = particles.living(&gpu);
        *(living.iter().find(|of| (of.position.x - x).abs() < 1.0)).expect("one there")
    };
    let (small, large) = (at(&mut particles, 0.0), at(&mut particles, 100.0));
    assert_eq!((small.position.y, large.position.y), (0.25, 1.0));
    assert_eq!((small.velocity.y, large.velocity.y), (1.0, 2.0));
    assert_eq!((small.lifetime, large.lifetime), (1.0, 2.0));
    // Half a second of the small one is a whole one of the large: it is then
    // four times as far on, and twice as fast.
    for _ in 0..30 {
        particles.advance(1.0 / 60.0, NO_ENTITIES);
    }
    let small = at(&mut particles, 0.0);
    for _ in 0..30 {
        particles.advance(1.0 / 60.0, NO_ENTITIES);
    }
    let large = at(&mut particles, 100.0);
    let far = |of: Living, from: f32| of.position.y - from;
    assert!((far(large, 1.0) / far(small, 0.25) - 4.0).abs() < 0.05);
    assert!((large.velocity.y / small.velocity.y - 2.0).abs() < 0.02);
    // The small one has died, and an emitter that does not ask for it has
    // all alike.
    particles.advance(1.0 / 60.0, NO_ENTITIES);
    assert_eq!(particles.living(&gpu).len(), 1);
    emit(&mut particles, rising(false)).unwrap();
    let living = particles.living(&gpu);
    let fresh: Vec<_> = living.iter().filter(|of| of.age == 0.0).collect();
    assert_eq!(fresh.len(), 2);
    assert!(fresh.iter().all(|of| of.lifetime == 1.0));
}

#[test]
fn each_place_has_a_wind_of_its_own() {
    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut particles = simulated(&gpu);
    let windy = |x, wind| ParticlePlace {
        wind,
        ..place(x, 1.0)
    };
    set_places(
        &mut particles,
        &[windy(0.0, [0.0; 2]), windy(100.0, [2.0, -4.0])],
    );
    let motion = ParticleMotion {
        drag: 50.0,
        wind: 0.5,
        ..Default::default()
    };
    emit(
        &mut particles,
        ParticleEmitterDescriptor {
            motion,
            ..at_places(20, false)
        },
    )
    .unwrap();
    // A list that has gone takes nothing from what was born by it.
    set_places(&mut particles, &[]);
    for _ in 0..30 {
        particles.advance(1.0 / 60.0, NO_ENTITIES);
    }
    for of in particles.living(&gpu) {
        let blown = if of.position.x > 50.0 {
            Vec3::new(1.0, 0.0, -2.0)
        } else {
            Vec3::ZERO
        };
        assert!(of.velocity.distance(blown) < 0.01, "{of:?}");
    }
}
