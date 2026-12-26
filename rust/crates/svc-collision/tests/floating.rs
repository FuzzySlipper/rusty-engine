//! Bodies floating in Dynamics water (#9883): drafts against Archimedes,
//! tipping under an offset load and righting, and a current carrying a raft.

use std::f64::consts::PI;
use std::sync::Arc;
use svc_collision::{
    DynamicsAction, DynamicsBodyId, DynamicsBodyInput, DynamicsCompound, DynamicsFluid,
    DynamicsHull, DynamicsHullCell, DynamicsHullDrag, DynamicsMassProperties, DynamicsPart,
    DynamicsShape, DynamicsSolver, DynamicsTether, DynamicsTetherEndpoint, DynamicsWaterPlane,
    DynamicsWave, DynamicsWaves,
};

const GRAVITY: f64 = 9.81;
const WATER_DENSITY: f64 = 1000.0;
const STEP: f64 = 1.0 / 60.0;
const SURFACE: f64 = 2.0;
const DRAFT_TOLERANCE: f64 = 0.005;
/// Strong enough to settle a light raft's heave within a few seconds.
const DRAG: f64 = 4.0;

fn body(id: u64, shape: DynamicsShape, mass: f64, translation: [f64; 3]) -> DynamicsBodyInput {
    DynamicsBodyInput {
        id: DynamicsBodyId(id),
        translation,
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
        collision_groups: u32::MAX,
        collision_mask: u32::MAX,
        enabled: true,
        sleeping: false,
        continuous_collision: false,
        sleep: Default::default(),
    }
}

fn lake(current: [f64; 2]) -> DynamicsWaterPlane {
    DynamicsWaterPlane {
        min: [-1000.0, -1000.0],
        max: [1000.0, 1000.0],
        surface: SURFACE,
        current,
        density: WATER_DENSITY,
        linear_drag: DRAG,
        angular_drag: DRAG,
    }
}

fn world(bodies: &[DynamicsBodyInput], current: [f64; 2]) -> DynamicsSolver {
    let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
    for body in bodies {
        solver.insert_body(body.clone()).unwrap();
    }
    let ids: Vec<_> = bodies.iter().map(|body| body.id).collect();
    solver.set_water(vec![lake(current)], Some(&ids)).unwrap();
    solver
}

fn run(solver: &mut DynamicsSolver, seconds: f64, actions: &[DynamicsAction]) {
    for _ in 0..(seconds / STEP).round() as usize {
        solver.step(STEP, 1, actions).unwrap();
    }
}

/// The depth below the surface at which `volume` is displaced, by bisection
/// of a monotone submerged-volume function of depth.
fn depth_for(volume: f64, high: f64, submerged: impl Fn(f64) -> f64) -> f64 {
    let (mut low, mut high) = (0.0, high);
    for _ in 0..80 {
        let mid = 0.5 * (low + high);
        if submerged(mid) < volume {
            low = mid;
        } else {
            high = mid;
        }
    }
    0.5 * (low + high)
}

/// Area of a disk of radius `r` below a chord `d` above its lowest point.
fn segment(r: f64, d: f64) -> f64 {
    let t = d - r;
    r * r * (PI - (t / r).acos()) + t * (r * r - t * t).sqrt()
}

/// Volume of a sphere's cap of height `h`.
fn cap(r: f64, h: f64) -> f64 {
    PI * h * h * (3.0 * r - h) / 3.0
}

#[test]
fn a_box_raft_floats_at_the_archimedes_draft() {
    let half = [1.0, 0.15, 0.75];
    let mass = 180.0;
    let mut solver = world(
        &[body(
            1,
            DynamicsShape::Cuboid { half_extents: half },
            mass,
            [0.0, SURFACE + 0.5, 0.0],
        )],
        [0.0, 0.0],
    );
    run(&mut solver, 20.0, &[]);
    let raft = solver.body(DynamicsBodyId(1)).unwrap();
    let draft = SURFACE - (raft.translation[1] - half[1]);
    let expected = mass / (WATER_DENSITY * 4.0 * half[0] * half[2]);
    assert!(
        (draft - expected).abs() < DRAFT_TOLERANCE,
        "draft {draft}, Archimedes {expected}"
    );
    let water = solver.water_readout(DynamicsBodyId(1)).unwrap();
    assert!((water.submerged_fraction - expected / (2.0 * half[1])).abs() < 0.05);
    assert!(
        (water.buoyancy[1] - mass * GRAVITY).abs() < 0.02 * mass * GRAVITY,
        "{water:?}"
    );
}

#[test]
fn a_sphere_and_a_lying_capsule_float_at_their_drafts() {
    let radius = 0.3;
    let sphere_mass = 40.0;
    let (half_height, capsule_radius, capsule_mass) = (0.5, 0.2, 60.0);
    let mut solver = world(
        &[
            body(
                1,
                DynamicsShape::Sphere { radius },
                sphere_mass,
                [0.0, SURFACE + 0.4, 0.0],
            ),
            body(
                2,
                DynamicsShape::CapsuleY {
                    half_height,
                    radius: capsule_radius,
                },
                capsule_mass,
                [5.0, SURFACE + 0.3, 0.0],
            ),
        ],
        [0.0, 0.0],
    );
    // A capsule on end is unstable; tip it so it lies down.
    let tip = DynamicsAction {
        body: DynamicsBodyId(2),
        force: [0.0; 3],
        torque: [0.0; 3],
        impulse: [0.0; 3],
        torque_impulse: [0.0, 0.0, 2.0],
        wake: true,
    };
    solver.step(STEP, 1, &[tip]).unwrap();
    run(&mut solver, 30.0, &[]);

    let sphere = solver.body(DynamicsBodyId(1)).unwrap();
    let sphere_draft = SURFACE - (sphere.translation[1] - radius);
    let expected = depth_for(sphere_mass / WATER_DENSITY, 2.0 * radius, |h| {
        cap(radius, h)
    });
    assert!(
        (sphere_draft - expected).abs() < DRAFT_TOLERANCE,
        "sphere {sphere_draft} against {expected}"
    );

    let capsule = solver.body(DynamicsBodyId(2)).unwrap();
    let r = capsule_radius;
    let lying = |d: f64| 2.0 * half_height * segment(r, d) + cap(r, d);
    let expected = depth_for(capsule_mass / WATER_DENSITY, 2.0 * r, lying);
    let capsule_draft = SURFACE - (capsule.translation[1] - r);
    let [x, y, z, w] = capsule.rotation;
    let axis_y = 1.0 - 2.0 * (x * x + z * z);
    assert!(
        axis_y.abs() < 0.05,
        "the capsule lies down: axis y {axis_y}, rotation {:?}",
        [x, y, z, w]
    );
    assert!(
        (capsule_draft - expected).abs() < DRAFT_TOLERANCE,
        "capsule {capsule_draft} against {expected}"
    );
}

/// The raft's roll about z, from its rotation.
fn roll(solver: &DynamicsSolver) -> f64 {
    let [x, y, z, w] = solver.body(DynamicsBodyId(1)).unwrap().rotation;
    (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (z * z + x * x))
}

#[test]
fn an_offset_load_tips_the_raft_and_it_rights_itself() {
    let half = [1.0, 0.15, 0.75];
    let mass = 180.0;
    let load = 60.0;
    let arm = 0.8;
    let mut solver = world(
        &[body(
            1,
            DynamicsShape::Cuboid { half_extents: half },
            mass,
            [0.0, SURFACE + 0.1, 0.0],
        )],
        [0.0, 0.0],
    );
    run(&mut solver, 10.0, &[]);
    assert!(roll(&solver).abs() < 0.01);
    // The load's weight on the raft's +x side: a force at the centre and its
    // moment about z.
    let loaded = DynamicsAction {
        body: DynamicsBodyId(1),
        force: [0.0, -load * GRAVITY, 0.0],
        torque: [0.0, 0.0, -load * GRAVITY * arm],
        impulse: [0.0; 3],
        torque_impulse: [0.0; 3],
        wake: true,
    };
    run(&mut solver, 10.0, &[loaded]);
    let tipped = roll(&solver);
    // Hydrostatics: the loaded raft displaces (raft + load) / density, so
    // its metacentre stands BM = I / V above the centre of buoyancy, with I
    // the waterplane's second moment about z; the load's moment balances
    // W GM sin(roll).
    let displaced = (mass + load) / WATER_DENSITY;
    let draft = displaced / (4.0 * half[0] * half[2]);
    let second_moment = 2.0 * half[2] * (2.0 * half[0]).powi(3) / 12.0;
    let metacentric_height = second_moment / displaced + draft / 2.0 - half[1];
    let expected = -(load * arm / ((mass + load) * metacentric_height)).asin();
    assert!(
        (tipped - expected).abs() < 0.2 * expected.abs(),
        "roll {tipped}, hydrostatics {expected}"
    );
    let readout = solver.water_readout(DynamicsBodyId(1)).unwrap();
    assert!(readout.torque[2] > 0.0, "buoyancy pushes back: {readout:?}");
    run(&mut solver, 15.0, &[]);
    assert!(
        roll(&solver).abs() < 0.01,
        "unloaded, it rights itself: roll {}",
        roll(&solver)
    );
}

#[test]
fn a_current_carries_a_raft_downstream() {
    let half = [1.0, 0.15, 0.75];
    let current = [0.8, -0.3];
    let mut solver = world(
        &[body(
            1,
            DynamicsShape::Cuboid { half_extents: half },
            180.0,
            [0.0, SURFACE + 0.1, 0.0],
        )],
        current,
    );
    run(&mut solver, 30.0, &[]);
    let raft = solver.body(DynamicsBodyId(1)).unwrap();
    assert!(
        (raft.linear_velocity[0] - current[0]).abs() < 0.05,
        "{raft:?}"
    );
    assert!(
        (raft.linear_velocity[2] - current[1]).abs() < 0.05,
        "{raft:?}"
    );
}

#[test]
fn bodies_out_of_the_water_or_not_named_fall() {
    let sphere = DynamicsShape::Sphere { radius: 0.3 };
    let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
    solver
        .insert_body(body(1, sphere.clone(), 10.0, [0.0, SURFACE, 0.0]))
        .unwrap();
    solver
        .insert_body(body(2, sphere.clone(), 10.0, [5000.0, SURFACE, 0.0]))
        .unwrap();
    solver
        .insert_body(body(3, sphere, 10.0, [3.0, SURFACE, 0.0]))
        .unwrap();
    solver
        .set_water(
            vec![lake([0.0, 0.0])],
            Some(&[DynamicsBodyId(1), DynamicsBodyId(2)]),
        )
        .unwrap();
    run(&mut solver, 2.0, &[]);
    let y = |id| solver.body(DynamicsBodyId(id)).unwrap().translation[1];
    assert!(y(1) > SURFACE - 0.3, "the named body in the lake floats");
    assert!(y(2) < SURFACE - 10.0, "outside every plane it falls");
    assert!(y(3) < SURFACE - 10.0, "an unnamed body falls");
    assert_eq!(
        solver
            .water_readout(DynamicsBodyId(2))
            .unwrap()
            .submerged_fraction,
        0.0
    );
    assert!(solver.water_readout(DynamicsBodyId(3)).is_none());
}

/// R9883-3: a spinning sphere held under water with no buoyant moment: the
/// reported torque is the angular drag slowing it, against its spin.
#[test]
fn angular_drag_shows_in_the_water_torque() {
    let radius = 0.3;
    let volume = 4.0 / 3.0 * PI * radius * radius * radius;
    let mass = WATER_DENSITY * volume;
    let spin = 3.0;
    let mut input = body(
        1,
        DynamicsShape::Sphere { radius },
        mass,
        [0.0, SURFACE - 2.0, 0.0],
    );
    input.angular_velocity = [0.0, spin, 0.0];
    let mut solver = world(&[input], [0.0, 0.0]);
    solver.step(STEP, 1, &[]).unwrap();
    let water = solver.water_readout(DynamicsBodyId(1)).unwrap();
    assert!((water.submerged_fraction - 1.0).abs() < 1.0e-12);
    let inertia = 0.4 * mass * radius * radius;
    let expected = -inertia * spin * (1.0 - (-DRAG * STEP).exp()) / STEP;
    assert!(
        (water.torque[1] - expected).abs() < 0.01 * expected.abs(),
        "{water:?} against {expected}"
    );
    assert!(water.torque[0].abs() < 1.0e-9 && water.torque[2].abs() < 1.0e-9);
}

/// A sea with no waves, at the lake's level.
struct Calm;

impl DynamicsWaves for Calm {
    fn advance(&mut self, _seconds: f64) {}

    fn water(
        &self,
        _index: usize,
        _place: [f64; 3],
        _span: f64,
        _rest: &mut Option<[f64; 2]>,
    ) -> Option<DynamicsWave> {
        Some(DynamicsWave {
            surface: SURFACE,
            normal: [0.0, 1.0, 0.0],
            velocity: [0.0; 3],
            surface_speed: 0.0,
        })
    }
}

/// The ways a box can float: by its shape or as a hull, in a lake or at sea,
/// alone or in a world that steps finely for a tether elsewhere.
#[derive(Debug, Clone, Copy)]
struct Way {
    hull: bool,
    sea: bool,
    tethered: bool,
}

const WAYS: [Way; 8] = {
    let mut ways = [Way {
        hull: false,
        sea: false,
        tethered: false,
    }; 8];
    let mut at = 0;
    while at < 8 {
        ways[at] = Way {
            hull: at & 1 != 0,
            sea: at & 2 != 0,
            tethered: at & 4 != 0,
        };
        at += 1;
    }
    ways
};

/// A box that floats one way, with this much drag.
struct Floats {
    solver: DynamicsSolver,
    half: [f64; 3],
    draft: f64,
    /// A force held on it, in newtons downward.
    load: f64,
}

impl Floats {
    fn new(way: Way, half: [f64; 3], mass: f64, drag: f64, above_draft: f64) -> Self {
        let id = DynamicsBodyId(1);
        let shape = DynamicsShape::Cuboid { half_extents: half };
        let draft = mass / (WATER_DENSITY * 4.0 * half[0] * half[2]);
        let start = [0.0, SURFACE + half[1] - draft + above_draft, 0.0];
        let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
        solver.insert_body(body(1, shape, mass, start)).unwrap();
        if way.hull {
            let cell = DynamicsHullCell {
                center: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                half_extents: half,
            };
            let drag = DynamicsHullDrag {
                linear: [drag; 3],
                quadratic: [0.0; 3],
            };
            let cells = vec![cell];
            solver
                .set_body_hull(id, Some(DynamicsHull { cells, drag }))
                .unwrap();
        }
        if way.tethered {
            let ball = DynamicsShape::Sphere { radius: 0.3 };
            solver
                .insert_body(body(2, ball, 10.0, [500.0, 50.0, 0.0]))
                .unwrap();
            let rope = DynamicsTether {
                id: 1,
                first: DynamicsTetherEndpoint::Fixed([500.0, 60.0, 0.0]),
                second: DynamicsTetherEndpoint::Body {
                    body: DynamicsBodyId(2),
                    local_anchor: [0.0; 3],
                },
                maximum_length: 12.0,
                target_length: 12.0,
                reel_speed: 0.0,
                contacts_enabled: false,
            };
            solver.set_tether(rope).unwrap();
        }
        let lake = DynamicsWaterPlane {
            linear_drag: drag,
            angular_drag: drag,
            ..lake([0.0; 2])
        };
        let planes = if way.sea { Vec::new() } else { vec![lake] };
        solver.set_water(planes, Some(&[id])).unwrap();
        if way.sea {
            let sea = DynamicsFluid {
                density: WATER_DENSITY,
                linear_drag: drag,
                angular_drag: drag,
            };
            solver.set_moving_water(&[], &[], &[sea]);
        }
        Self {
            solver,
            half,
            draft,
            load: 0.0,
        }
    }

    /// The same box under a load of this many kilograms.
    fn loaded(self, mass: f64) -> Self {
        let deeper = mass / (WATER_DENSITY * 4.0 * self.half[0] * self.half[2]);
        Self {
            draft: self.draft + deeper,
            load: mass * GRAVITY,
            ..self
        }
    }

    /// The most it lies off its draft over so long, in drafts.
    fn heave(&mut self, seconds: f64) -> f64 {
        let mut most = 0.0_f64;
        let load = DynamicsAction {
            body: DynamicsBodyId(1),
            force: [0.0, -self.load, 0.0],
            torque: [0.0; 3],
            impulse: [0.0; 3],
            torque_impulse: [0.0; 3],
            wake: true,
        };
        for _ in 0..(seconds / STEP).round() as usize {
            self.solver
                .step_on(STEP, 1, &[load], Some(&mut Calm))
                .unwrap();
            let y = self.solver.body(DynamicsBodyId(1)).unwrap().translation[1];
            most = most.max((SURFACE + self.half[1] - y - self.draft).abs() / self.draft);
        }
        most
    }
}

#[test]
fn a_box_comes_to_rest_at_its_draft_whatever_slows_it() {
    for way in WAYS {
        for drag in [1.0, 3.0, 4.0, 10.0] {
            for load in [0.0, 400.0] {
                let floats = Floats::new(way, [1.0, 0.5, 1.0], 1600.0, drag, 0.1);
                let mut floats = floats.loaded(load);
                floats.heave(60.0);
                let off = floats.heave(1.0);
                assert!(off < 1.0e-5, "{way:?}, drag {drag}, {load} kg on it: {off}");
            }
        }
    }
}

/// How the solver steps neither feeds a bob nor eats it: with nothing to slow
/// it, it goes on as it began, however light the box and stiff its waterline.
#[test]
fn a_bob_goes_on_as_it_began_until_drag_ends_it() {
    let (raft, plank) = ([1.0, 0.15, 0.75], [0.6, 0.025, 0.15]);
    for way in WAYS {
        for (half, mass) in [([1.0, 0.5, 1.0], 1600.0), (raft, 180.0), (plank, 9.0)] {
            let draft = mass / (WATER_DENSITY * 4.0 * half[0] * half[2]);
            let mut free = Floats::new(way, half, mass, 0.0, 0.2 * draft);
            free.heave(60.0);
            let later = free.heave(5.0);
            assert!((later - 0.2).abs() < 0.005, "{way:?}, {mass} kg: {later}");

            let mut slowed = Floats::new(way, half, mass, 3.0, 0.2 * draft);
            slowed.heave(30.0);
            let later = slowed.heave(5.0);
            assert!(later < 1.0e-3, "{way:?}, {mass} kg with drag: {later}");
        }
    }
}

fn raft(id: u64, translation: [f64; 3]) -> DynamicsBodyInput {
    let half_extents = [0.5, 0.15, 0.4];
    body(
        id,
        DynamicsShape::Cuboid { half_extents },
        90.0,
        translation,
    )
}

/// The seconds until a body sleeps, or wakes.
fn until(solver: &mut DynamicsSolver, id: u64, asleep: bool, seconds: f64) -> f64 {
    for step in 0..(seconds / STEP) as usize {
        if solver.body(DynamicsBodyId(id)).unwrap().sleeping == asleep {
            return step as f64 * STEP;
        }
        solver.step(STEP, 1, &[]).unwrap();
    }
    panic!("body {id} was never {asleep} asleep");
}

#[test]
fn what_floats_still_sleeps_until_its_water_moves() {
    let height = |solver: &DynamicsSolver| solver.body(DynamicsBodyId(1)).unwrap().translation[1];
    let mut solver = world(&[raft(1, [0.0, SURFACE + 0.1, 0.0])], [0.0; 2]);
    let ids = [DynamicsBodyId(1)];
    until(&mut solver, 1, true, 20.0);
    let rest = height(&solver);
    let draft = 90.0 / (WATER_DENSITY * 0.8);
    assert!(
        (SURFACE - (rest - 0.15) - draft).abs() < DRAFT_TOLERANCE,
        "{rest}"
    );
    run(&mut solver, 5.0, &[]);
    assert!(solver.body(ids[0]).unwrap().sleeping && height(&solver) == rest);
    let water = solver.water_readout(ids[0]).unwrap();
    assert!(
        (water.buoyancy[1] - 90.0 * GRAVITY).abs() < 0.02 * 90.0 * GRAVITY,
        "{water:?}"
    );
    assert!(water.submerged_fraction > 0.3);

    // The level rises by a centimetre a second, and it goes with it.
    let mut surface = SURFACE;
    let mut furthest = 0.0_f64;
    for _ in 0..600 {
        surface += 0.01 * STEP;
        solver
            .set_water(
                vec![DynamicsWaterPlane {
                    surface,
                    ..lake([0.0; 2])
                }],
                Some(&ids),
            )
            .unwrap();
        solver.step(STEP, 1, &[]).unwrap();
        furthest = furthest.max((height(&solver) - rest - (surface - SURFACE)).abs());
    }
    assert!(furthest < 0.01, "{furthest} from where the level had it");
    until(&mut solver, 1, true, 20.0);

    // Then a current sets in, and then the water is gone.
    solver
        .set_water(
            vec![DynamicsWaterPlane {
                surface,
                ..lake([0.5, 0.0])
            }],
            Some(&ids),
        )
        .unwrap();
    assert!(until(&mut solver, 1, false, 1.0) < 0.15);
    run(&mut solver, 2.0, &[]);
    assert!(solver.body(ids[0]).unwrap().linear_velocity[0] > 0.4);
    solver.set_water(vec![lake([0.0; 2])], Some(&ids)).unwrap();
    until(&mut solver, 1, true, 20.0);
    solver.set_water(Vec::new(), Some(&ids)).unwrap();
    run(&mut solver, 0.5, &[]);
    let falls = solver.body(ids[0]).unwrap().linear_velocity[1];
    assert!(
        (falls + GRAVITY * 0.5).abs() < 0.15 * GRAVITY,
        "it falls at {falls}"
    );
}

/// A cube whose top is a centimetre over the water, and a raft with a mast
/// that alone stands out of it, gain hardly any lift as the water rises.
#[test]
fn what_is_almost_under_wakes_as_its_water_rises() {
    let part = |half_extents: [f64; 3], up: f64| DynamicsPart {
        shape: DynamicsShape::Cuboid { half_extents },
        translation: [0.0, up, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };
    let cube = |id: u64, mass: f64, at: [f64; 3]| {
        let half_extents = [0.1; 3];
        body(id, DynamicsShape::Cuboid { half_extents }, mass, at)
    };
    let mut masted = body(
        3,
        DynamicsShape::Compound(Arc::new(DynamicsCompound::new(vec![
            part([0.5, 0.05, 0.5], 0.0),
            part([0.04, 0.5, 0.04], 0.55),
        ]))),
        // The raft's own water, and that of 30 cm of the mast.
        100.0 + 1.92,
        [6.0, SURFACE - 0.35, 0.0],
    );
    // Its weight hangs low, so that it stands upright.
    masted.mass_properties = Some(DynamicsMassProperties {
        center_of_mass: [0.0, -0.5, 0.0],
        principal_inertia: [10.0; 3],
        principal_inertia_local_frame: [0.0, 0.0, 0.0, 1.0],
    });
    for rise in [0.5, 0.01 * STEP] {
        // The second is heavier than its water and lies deep down.
        let mut solver = world(
            &[
                cube(1, 7.6, [0.0, SURFACE, 0.0]),
                cube(2, 9.0, [3.0, SURFACE - 1.0, 0.0]),
                masted.clone(),
            ],
            [0.0; 2],
        );
        let mut floor = body(
            9,
            DynamicsShape::Cuboid {
                half_extents: [10.0, 0.5, 10.0],
            },
            1.0e6,
            [0.0, SURFACE - 2.5, 0.0],
        );
        floor.locked_translation_axes = [true; 3];
        floor.locked_rotation_axes = [true; 3];
        solver.insert_body(floor).unwrap();
        let height =
            |solver: &DynamicsSolver, id| solver.body(DynamicsBodyId(id)).unwrap().translation[1];
        let floats = [1, 2, 3].map(DynamicsBodyId);
        for id in 1..4 {
            until(&mut solver, id, true, 60.0);
        }
        let rest = [1, 2, 3].map(|id| height(&solver, id));
        let mut surface = SURFACE;
        while surface < SURFACE + 0.5 {
            surface += rise;
            let water = DynamicsWaterPlane {
                surface,
                ..lake([0.0; 2])
            };
            solver.set_water(vec![water], Some(&floats)).unwrap();
            solver.step(STEP, 1, &[]).unwrap();
            let deep = solver.body(DynamicsBodyId(2)).unwrap();
            assert!(deep.sleeping && deep.translation[1] == rest[1], "{deep:?}");
        }
        run(&mut solver, 60.0, &[]);
        for (id, rest) in [(1, rest[0]), (3, rest[2])] {
            // It sleeps on for the water's last 2 cm, and falls asleep a little
            // before it has come to its draught.
            let off = height(&solver, id) - rest - (surface - SURFACE);
            assert!(off.abs() < 0.04, "{id}: {off} from where the level has it");
        }
    }
}

#[test]
fn what_the_water_no_longer_acts_on_falls_though_it_slept() {
    let mut solver = world(&[raft(1, [0.0, SURFACE + 0.1, 0.0])], [0.0; 2]);
    until(&mut solver, 1, true, 20.0);
    solver.set_water(vec![lake([0.0; 2])], Some(&[])).unwrap();
    run(&mut solver, 0.5, &[]);
    let falls = solver.body(DynamicsBodyId(1)).unwrap().linear_velocity[1];
    assert!((falls + GRAVITY * 0.5).abs() < 0.05, "it falls at {falls}");
}

#[test]
fn what_sleeps_dry_wakes_as_water_comes_to_it() {
    let half_extents = [5.0, 0.5, 5.0];
    let mut floor = body(
        9,
        DynamicsShape::Cuboid { half_extents },
        1.0e6,
        [0.0, -0.5, 0.0],
    );
    floor.locked_translation_axes = [true; 3];
    floor.locked_rotation_axes = [true; 3];
    let mut solver = world(&[raft(1, [0.0, 0.16, 0.0]), floor], [0.0; 2]);
    let ids = [DynamicsBodyId(1)];
    solver.set_water(Vec::new(), Some(&ids)).unwrap();
    until(&mut solver, 1, true, 20.0);
    solver
        .set_water(
            vec![DynamicsWaterPlane {
                surface: 0.25,
                ..lake([0.0; 2])
            }],
            Some(&ids),
        )
        .unwrap();
    assert!(until(&mut solver, 1, false, 1.0) < 0.15);
    run(&mut solver, 5.0, &[]);
    assert!(solver.body(ids[0]).unwrap().translation[1] > 0.25);
}

/// One that sleeps is carried in the very step it is woken in, and a push that
/// does not wake it takes nothing of that.
#[test]
fn what_wakes_afloat_does_not_drop_first() {
    let mut solver = world(&[raft(1, [0.0, SURFACE + 0.1, 0.0])], [0.0; 2]);
    let id = DynamicsBodyId(1);
    until(&mut solver, 1, true, 20.0);
    let quiet = DynamicsAction {
        force: [0.0, 1.0, 0.0],
        wake: false,
        ..DynamicsAction::impulse(id, [0.0; 3])
    };
    solver.step(STEP, 1, &[quiet]).unwrap();
    let rest = solver.body(id).unwrap();
    assert!(rest.sleeping);
    // From the side, so that its height says only whether its water carries it.
    let mut ball = raft(2, [-0.7, rest.translation[1], 0.0]);
    ball.shape = DynamicsShape::Sphere { radius: 0.1 };
    ball.mass = 20.0;
    ball.gravity_scale = 0.0;
    ball.linear_velocity = [4.0, 0.0, 0.0];
    solver.insert_body(ball).unwrap();
    until(&mut solver, 1, false, 1.0);
    for _ in 0..30 {
        let speed = solver.body(id).unwrap().linear_velocity[1];
        // A step without its water would have it fall at 0.16 m/s.
        assert!(speed.abs() < 0.02, "{speed}");
        solver.step(STEP, 1, &[]).unwrap();
    }
}

/// Rapier's own speeds would let these fall asleep.
#[test]
fn what_drifts_or_rises_slowly_stays_awake() {
    let mut rises = raft(2, [5.0, SURFACE - 1.5, 0.0]);
    // Hardly lighter than its water.
    rises.mass = 0.24 * WATER_DENSITY * 0.98;
    let mut solver = world(&[raft(1, [0.0, SURFACE + 0.1, 0.0]), rises], [0.04, 0.0]);
    run(&mut solver, 20.0, &[]);
    let drifts = solver.body(DynamicsBodyId(1)).unwrap();
    assert!(
        !drifts.sleeping && drifts.translation[0] > 0.7,
        "{drifts:?}"
    );
    let risen = solver.body(DynamicsBodyId(2)).unwrap();
    assert!(risen.translation[1] > SURFACE - 0.7, "{risen:?}");
}

/// Water that rises and falls as a whole, and flows. It counts how often it is
/// read.
struct Tide {
    began: f64,
    seconds: f64,
    flows: f64,
    read: std::cell::Cell<u32>,
}

impl DynamicsWaves for Tide {
    fn advance(&mut self, seconds: f64) {
        self.seconds = seconds;
    }

    fn plane_span(&self, _index: usize) -> f64 {
        0.5
    }

    fn decides(&self, _index: usize, _place: [f64; 3]) -> bool {
        true
    }

    fn water(
        &self,
        _index: usize,
        _place: [f64; 3],
        _span: f64,
        _rest: &mut Option<[f64; 2]>,
    ) -> Option<DynamicsWave> {
        self.read.set(self.read.get() + 1);
        let at = (self.began + self.seconds) * PI;
        Some(DynamicsWave {
            surface: SURFACE + 0.1 * at.sin(),
            normal: [0.0, 1.0, 0.0],
            velocity: [self.flows, 0.0, 0.0],
            surface_speed: 0.1 * PI * at.cos(),
        })
    }
}

/// A chip that hardly gets on reads the water in every other step, however many
/// a call has, and rides it as one that reads it in each. A fast one reads it in
/// each.
#[test]
fn what_drifts_slowly_reads_the_water_every_other_step() {
    let chip = |flows: f64| {
        let mut chip = raft(1, [0.0, SURFACE, 0.0]);
        chip.shape = DynamicsShape::Cuboid {
            half_extents: [0.1, 0.05, 0.1],
        };
        chip.mass = 1.0;
        chip.linear_velocity[0] = flows;
        chip
    };
    let ride = |steps: u32, flows: f64, each: bool| {
        let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
        solver.insert_body(chip(flows)).unwrap();
        solver.set_water(Vec::new(), None).unwrap();
        let sea = DynamicsFluid {
            density: WATER_DENSITY,
            linear_drag: DRAG,
            angular_drag: DRAG,
        };
        solver.set_moving_water(&[], &[], &[sea]);
        let mut tide = Tide {
            began: 0.0,
            seconds: 0.0,
            flows,
            read: Default::default(),
        };
        let mut heights = Vec::new();
        for _ in 0..240 / steps {
            if each {
                // Where a shift of the world sets everything, all is read anew.
                solver.translate([0.0; 3]);
            }
            solver.step_on(STEP, steps, &[], Some(&mut tide)).unwrap();
            tide.began += f64::from(steps) * STEP;
            heights.push(solver.body(DynamicsBodyId(1)).unwrap().translation[1]);
        }
        (heights, tide.read.get())
    };
    let (each, read) = ride(1, 0.3, true);
    assert_eq!(read, 240);
    for steps in [1, 2, 3] {
        let (other, read) = ride(steps, 0.3, false);
        assert_eq!(read, 120, "{steps} steps a call");
        let steps = steps as usize;
        for (each, other) in each.iter().skip(steps - 1).step_by(steps).zip(&other) {
            assert!((each - other).abs() < 0.0005, "{each} against {other}");
        }
    }
    assert_eq!(ride(1, 6.0, false).1, 240);
    assert_eq!(ride(2, 6.0, false).1, 240);
}

/// Bricks on the ground sleep on while the water slops to and fro over them, and
/// go once it pulls them along, but for the one behind a post, which goes once
/// the post is gone.
#[test]
fn what_lies_on_the_ground_sleeps_on_as_water_slops_over_it() {
    const SLOPS: f64 = 0.04;
    const PULLS: f64 = 3.0;
    const POST: DynamicsBodyId = DynamicsBodyId(8);
    let mut floor = body(
        9,
        DynamicsShape::Cuboid {
            half_extents: [20.0, 0.5, 20.0],
        },
        1.0e6,
        [0.0, SURFACE - 2.5, 0.0],
    );
    floor.locked_translation_axes = [true; 3];
    floor.locked_rotation_axes = [true; 3];
    let mut post = floor.clone();
    post.id = POST;
    post.shape = DynamicsShape::Cuboid {
        half_extents: [0.1, 0.5, 0.5],
    };
    post.translation = [0.2, SURFACE - 1.5, 0.0];
    let brick = |id: u64, x: f64, z: f64| {
        let shape = DynamicsShape::Cuboid {
            half_extents: [0.1; 3],
        };
        body(
            id,
            shape,
            1.7 * 0.008 * WATER_DENSITY,
            [x, SURFACE - 1.9, z],
        )
    };
    let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
    for one in [floor, post, brick(1, 0.0, 0.0), brick(2, 0.0, 2.0)] {
        solver.insert_body(one).unwrap();
    }
    let bricks = [1, 2].map(DynamicsBodyId);
    solver.set_water(Vec::new(), Some(&bricks)).unwrap();
    let sea = DynamicsFluid {
        density: WATER_DENSITY,
        linear_drag: 10.0,
        angular_drag: DRAG,
    };
    solver.set_moving_water(&[], &[], &[sea]);
    // Where they are after so many steps, and how many of those they slept.
    let flow = |solver: &mut DynamicsSolver, steps: u32, flows: &dyn Fn(f64) -> f64| {
        let mut slept = [0; 2];
        for step in 0..steps {
            let mut water = Level {
                surface: SURFACE,
                flows: flows(f64::from(step) * STEP),
            };
            solver.step_on(STEP, 1, &[], Some(&mut water)).unwrap();
            for (id, slept) in bricks.into_iter().zip(&mut slept) {
                *slept += u32::from(solver.body(id).unwrap().sleeping);
            }
        }
        let at = bricks.map(|id| solver.body(id).unwrap().translation[0]);
        (at, slept)
    };
    let slops = |seconds: f64| SLOPS * (seconds * PI).sin();
    let (lay, _) = flow(&mut solver, 240, &slops);
    let (lie, slept) = flow(&mut solver, 600, &slops);
    assert_eq!((lie, slept), (lay, [600; 2]));
    // What sleeps still says what the water does to it.
    let said = solver.water_readout(bricks[0]).unwrap();
    let lift = 0.008 * WATER_DENSITY * GRAVITY;
    assert!((said.buoyancy[1] - lift).abs() < 1.0e-6, "{said:?}");

    let (went, _) = flow(&mut solver, 180, &|_| PULLS);
    assert!((went[0] - lie[0]).abs() < 0.02, "{went:?} from {lie:?}");
    assert!(went[1] > lie[1] + 0.3, "{went:?} from {lie:?}");
    // It lies on at the post in a strong pull that wavers.
    let wavers = |seconds: f64| PULLS * (1.0 + 0.04 * (seconds * PI).sin());
    flow(&mut solver, 360, &wavers);
    let (_, slept) = flow(&mut solver, 240, &wavers);
    assert_eq!(slept[0], 240);
    solver.remove_body(POST);
    let (goes, _) = flow(&mut solver, 60, &|_| PULLS);
    assert!(goes[0] > went[0] + 0.1, "{goes:?} from {went:?}");
}

/// What is put elsewhere, or shifted with the world, floats by the water there
/// from its first step on.
#[test]
fn what_is_put_elsewhere_does_not_keep_the_water_it_knew() {
    for shifts in [false, true] {
        let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
        let mut lies = raft(1, [0.0, SURFACE, 0.0]);
        lies.sleep.seconds = 1.0e6;
        solver.insert_body(lies).unwrap();
        solver.set_water(Vec::new(), None).unwrap();
        let sea = DynamicsFluid {
            density: WATER_DENSITY,
            linear_drag: DRAG,
            angular_drag: DRAG,
        };
        solver.set_moving_water(&[], &[], &[sea]);
        let mut water = Level {
            surface: SURFACE,
            flows: 0.0,
        };
        for _ in 0..900 {
            solver.step_on(STEP, 1, &[], Some(&mut water)).unwrap();
        }
        let up = 20.0;
        let lay = solver.body(DynamicsBodyId(1)).unwrap();
        water.surface += up;
        if shifts {
            solver.translate([0.0, up, 0.0]);
        } else {
            let [x, y, z] = lay.translation;
            let still = [0.0; 3];
            solver
                .set_body_motion(
                    DynamicsBodyId(1),
                    [x, y + up, z],
                    lay.rotation,
                    still,
                    still,
                    false,
                )
                .unwrap();
        }
        solver.step_on(STEP, 1, &[], Some(&mut water)).unwrap();
        let lies = solver.body(DynamicsBodyId(1)).unwrap();
        assert!(lies.linear_velocity[1].abs() < 0.001, "{shifts}: {lies:?}");
    }
}

/// Level water that says how it slopes.
struct Level {
    surface: f64,
    flows: f64,
}

impl DynamicsWaves for Level {
    fn advance(&mut self, _seconds: f64) {}

    fn plane_span(&self, _index: usize) -> f64 {
        0.5
    }

    fn decides(&self, _index: usize, _place: [f64; 3]) -> bool {
        true
    }

    fn water(
        &self,
        _index: usize,
        _place: [f64; 3],
        _span: f64,
        _rest: &mut Option<[f64; 2]>,
    ) -> Option<DynamicsWave> {
        Some(DynamicsWave {
            surface: self.surface,
            normal: [0.0, 1.0, 0.0],
            velocity: [self.flows, 0.0, 0.0],
            surface_speed: 0.0,
        })
    }
}

/// Water that is not there yet. It counts how often it is asked for.
struct Dry {
    comes: bool,
    read: std::cell::Cell<u32>,
}

impl DynamicsWaves for Dry {
    fn advance(&mut self, _seconds: f64) {}

    fn plane_span(&self, _index: usize) -> f64 {
        0.5
    }

    fn decides(&self, _index: usize, _place: [f64; 3]) -> bool {
        true
    }

    fn water(
        &self,
        _index: usize,
        _place: [f64; 3],
        _span: f64,
        _rest: &mut Option<[f64; 2]>,
    ) -> Option<DynamicsWave> {
        self.read.set(self.read.get() + 1);
        self.comes.then_some(DynamicsWave {
            surface: SURFACE,
            normal: [0.0, 1.0, 0.0],
            velocity: [0.0; 3],
            surface_speed: 0.0,
        })
    }
}

/// Rubble on a dry street asks for the water now and then, awake or asleep,
/// and floats once it is there.
#[test]
fn what_lies_in_the_dry_seldom_asks_for_water() {
    let floor_top = SURFACE - 1.0;
    let mut floor = body(
        9,
        DynamicsShape::Cuboid {
            half_extents: [5.0, 0.5, 5.0],
        },
        1.0e6,
        [0.0, floor_top - 0.5, 0.0],
    );
    floor.locked_translation_axes = [true; 3];
    floor.locked_rotation_axes = [true; 3];
    for asleep in [true, false] {
        let mut lies = raft(1, [0.0, floor_top + 0.15, 0.0]);
        if !asleep {
            lies.sleep.seconds = 1.0e6;
        }
        let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
        solver.insert_body(lies).unwrap();
        solver.insert_body(floor.clone()).unwrap();
        solver
            .set_water(Vec::new(), Some(&[DynamicsBodyId(1)]))
            .unwrap();
        let sea = DynamicsFluid {
            density: WATER_DENSITY,
            linear_drag: DRAG,
            angular_drag: DRAG,
        };
        solver.set_moving_water(&[], &[], &[sea]);
        let mut water = Dry {
            comes: false,
            read: Default::default(),
        };
        for _ in 0..300 {
            solver.step_on(STEP, 1, &[], Some(&mut water)).unwrap();
        }
        assert_eq!(solver.body(DynamicsBodyId(1)).unwrap().sleeping, asleep);
        water.read.set(0);
        for _ in 0..80 {
            solver.step_on(STEP, 1, &[], Some(&mut water)).unwrap();
        }
        // At four places each time.
        assert_eq!(water.read.get(), 40, "asleep: {asleep}");
        water.comes = true;
        for _ in 0..120 {
            solver.step_on(STEP, 1, &[], Some(&mut water)).unwrap();
        }
        let height = solver.body(DynamicsBodyId(1)).unwrap().translation[1];
        assert!(height > SURFACE - 0.2, "asleep: {asleep}, at {height}");
    }
}
