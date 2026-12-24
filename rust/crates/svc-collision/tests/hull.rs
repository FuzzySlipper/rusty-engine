//! Hulls made of displacement cells (#12190): a barge against the textbook's
//! hydrostatics, in still water and in waves.

use std::{
    cell::Cell,
    f64::consts::{FRAC_1_SQRT_2, TAU},
};

use svc_collision::{
    DynamicsBodyId, DynamicsBodyInput, DynamicsBodyOutput, DynamicsFluid, DynamicsHull,
    DynamicsHullCell, DynamicsHullDrag, DynamicsMassProperties, DynamicsShape,
    DynamicsSoftBodyCellModel, DynamicsSoftBodyId, DynamicsSoftBodyInput, DynamicsSoftBodySettings,
    DynamicsSoftBodyShape, DynamicsSoftBodySolver, DynamicsSolver, DynamicsTether,
    DynamicsTetherEndpoint, DynamicsWaterPlane, DynamicsWave, DynamicsWaves,
};

const GRAVITY: f64 = 9.81;
const SEA: f64 = 1025.0;
const STEP: f64 = 1.0 / 60.0;
const BARGE: DynamicsBodyId = DynamicsBodyId(1);
/// Beam, depth and length: x, y and z.
const SIZE: [f64; 3] = [8.0, 4.0, 30.0];
const DRAFT: f64 = 1.5;
/// Per second and per metre: along the hull it slips, across it the keel holds.
const DRAG: DynamicsHullDrag = DynamicsHullDrag {
    linear: [0.6, 0.8, 0.02],
    quadratic: [0.2, 0.1, 0.002],
};

fn mass() -> f64 {
    SEA * SIZE[0] * SIZE[2] * DRAFT
}

/// A small cloth far off.
fn pennant() -> DynamicsSoftBodyInput {
    DynamicsSoftBodyInput {
        id: DynamicsSoftBodyId(1),
        shape: DynamicsSoftBodyShape::Cloth {
            origin: [500.0, 60.0, 0.0],
            across: [0.1, 0.0, 0.0],
            down: [0.0, -0.1, 0.0],
            columns: 3,
            rows: 3,
        },
        mass: 1.0,
        particle_radius: None,
        linear_damping: 0.1,
        gravity_scale: 1.0,
        cell_model: DynamicsSoftBodyCellModel::Volume,
        solver: DynamicsSoftBodySolver::Constraints,
        material: Default::default(),
        volume_preservation: false,
        volume_factor: 1.0,
        shape_matching: false,
        self_contacts: false,
        collision_groups: u32::MAX,
        collision_mask: u32::MAX,
        friction: 0.5,
        restitution: 0.0,
        extra_substeps: 0,
        extra_iterations: 3,
        can_sleep: false,
        pinned: vec![0],
    }
}

/// The barge's box cut into this many cells along x, y and z.
fn cut(counts: [usize; 3]) -> Vec<DynamicsHullCell> {
    let half: [f64; 3] = std::array::from_fn(|a| SIZE[a] / (2 * counts[a]) as f64);
    let at = |axis: usize, i: usize| -SIZE[axis] / 2.0 + half[axis] * (2 * i + 1) as f64;
    let mut cells = Vec::new();
    for i in 0..counts[0] {
        for j in 0..counts[1] {
            for k in 0..counts[2] {
                cells.push(DynamicsHullCell {
                    center: [at(0, i), at(1, j), at(2, k)],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    half_extents: half,
                });
            }
        }
    }
    cells
}

struct Barge {
    solver: DynamicsSolver,
}

impl Barge {
    /// A barge at `translation`, its centre of mass at `com` in it and its
    /// inertia a box's, that floats by `cells`.
    fn new(cells: Vec<DynamicsHullCell>, com: [f64; 3], translation: [f64; 3]) -> Self {
        Self::turned(cells, com, translation, [0.0, 0.0, 0.0, 1.0])
    }

    fn turned(
        cells: Vec<DynamicsHullCell>,
        com: [f64; 3],
        translation: [f64; 3],
        rotation: [f64; 4],
    ) -> Self {
        let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
        let square = |a: usize, b: usize| mass() * (SIZE[a] * SIZE[a] + SIZE[b] * SIZE[b]) / 12.0;
        let input = DynamicsBodyInput {
            id: BARGE,
            translation,
            rotation,
            shape: DynamicsShape::Cuboid {
                half_extents: SIZE.map(|side| side / 2.0),
            },
            mass: mass(),
            mass_properties: Some(DynamicsMassProperties {
                center_of_mass: com,
                principal_inertia: [square(1, 2), square(0, 2), square(0, 1)],
                principal_inertia_local_frame: [0.0, 0.0, 0.0, 1.0],
            }),
            ..plain()
        };
        solver.insert_body(input).unwrap();
        solver
            .set_body_hull(BARGE, Some(DynamicsHull { cells, drag: DRAG }))
            .unwrap();
        Self { solver }
    }

    fn in_harbour(mut self) -> Self {
        let harbour = DynamicsWaterPlane {
            min: [-1000.0; 2],
            max: [1000.0; 2],
            surface: 0.0,
            current: [0.0; 2],
            density: SEA,
            // A hull has its own drag.
            linear_drag: 50.0,
            angular_drag: 50.0,
        };
        self.solver
            .set_water(vec![harbour], Some(&[BARGE]))
            .unwrap();
        self
    }

    fn at_sea(mut self) -> Self {
        self.solver.set_water(Vec::new(), Some(&[BARGE])).unwrap();
        let sea = DynamicsFluid {
            density: SEA,
            ..Default::default()
        };
        self.solver.set_moving_water(&[], &[], &[sea]);
        self
    }

    fn run(&mut self, seconds: f64) {
        for _ in 0..(seconds / STEP).round() as usize {
            self.solver.step(STEP, 1, &[]).unwrap();
        }
    }

    fn body(&self) -> DynamicsBodyOutput {
        self.solver.body(BARGE).unwrap()
    }

    /// The angle the hull leans about its own length, z.
    fn list(&self) -> f64 {
        list(self.body().rotation)
    }
}

/// How far the hull's own x axis dips under the horizontal.
fn list([x, y, z, w]: [f64; 4]) -> f64 {
    (2.0 * (x * y + z * w)).asin()
}

fn turn_z(angle: f64) -> [f64; 4] {
    [0.0, 0.0, (angle / 2.0).sin(), (angle / 2.0).cos()]
}

/// The metacentre's height over the centre of mass, for a level box at its
/// draft with its centre of mass `com` above the box's centre.
fn metacentric_height(com: f64) -> f64 {
    let keel_to_mass = SIZE[1] / 2.0 + com;
    DRAFT / 2.0 + SIZE[0] * SIZE[0] / (12.0 * DRAFT) - keel_to_mass
}

const CUTS: [[usize; 3]; 3] = [[1, 1, 1], [2, 1, 4], [5, 2, 12]];

#[test]
fn a_barge_floats_at_its_mass_over_density_and_waterplane_however_it_is_cut() {
    for counts in CUTS {
        let mut barge = Barge::new(cut(counts), [0.0, -0.5, 0.0], [0.0, 1.0, 0.0]).in_harbour();
        barge.run(60.0);
        let body = barge.body();
        let draft = SIZE[1] / 2.0 - body.translation[1];
        assert!(
            (draft - DRAFT).abs() < 1.0e-6,
            "{counts:?}: draft {draft:.6}"
        );
        assert!(barge.list().abs() < 1.0e-6);
        let water = barge.solver.water_readout(BARGE).unwrap();
        let displaced = water.submerged_fraction * SIZE.iter().product::<f64>() * SEA;
        assert!((displaced / mass() - 1.0).abs() < 1.0e-6);
        assert!((water.buoyancy[1] / (mass() * GRAVITY) - 1.0).abs() < 1.0e-6);
        println!("{counts:?}: draft error {:.2e} m", draft - DRAFT);
    }
}

/// Cargo shifted across lists the barge to the angle whose righting arm
/// carries it, which for a box is known at any angle short of the deck's edge
/// or the bilge leaving the water.
#[test]
fn cargo_moved_to_one_side_lists_the_barge_as_a_wall_sided_ship() {
    let low = -0.5;
    for across in [0.1, 0.3] {
        for counts in CUTS {
            let mut barge =
                Barge::new(cut(counts), [across, low, 0.0], [0.0, 0.5, 0.0]).in_harbour();
            barge.run(60.0);
            // Wall-sided: GZ = sin φ (GM + BM tan²φ / 2) = across · cos φ.
            let (gm, bm) = (metacentric_height(low), SIZE[0].powi(2) / (12.0 * DRAFT));
            let (mut near, mut far) = (0.0_f64, 1.0);
            for _ in 0..60 {
                let middle = 0.5 * (near + far);
                let arm = middle.sin() * (gm + 0.5 * bm * middle.tan().powi(2));
                if arm < across * middle.cos() {
                    near = middle;
                } else {
                    far = middle;
                }
            }
            // The heavy side is +x, so it goes down.
            let list = -barge.list();
            assert!(
                (list - near).abs() < 1.0e-4,
                "{counts:?}, cargo {across} m across: {list:.5} not {near:.5}"
            );
            println!(
                "{counts:?}, cargo {across} m across: list {:.3} deg, theory {:.3}",
                list.to_degrees(),
                near.to_degrees()
            );
        }
    }
}

/// The barge let go from a lean rolls at the period its inertia and
/// metacentric height give, and dies down the same however it is cut.
#[test]
fn a_released_roll_keeps_its_period_and_its_damping_however_the_hull_is_cut() {
    let low = -0.5;
    let start = 0.08;
    let mut damping = Vec::new();
    for counts in CUTS {
        let mut barge = Barge::turned(
            cut(counts),
            [0.0, low, 0.0],
            [0.0, SIZE[1] / 2.0 - DRAFT, 0.0],
            turn_z(start),
        )
        .in_harbour();
        let mut crossings = Vec::new();
        let mut peaks = Vec::new();
        let (mut before, mut peak) = (barge.list(), 0.0_f64);
        for step in 1..(30.0 / STEP) as usize {
            barge.run(STEP);
            let now = barge.list();
            peak = peak.max(now.abs());
            if before.signum() != now.signum() {
                crossings.push(step as f64 * STEP - STEP * now / (now - before));
                peaks.push(peak);
                peak = 0.0;
            }
            before = now;
        }
        let swings = 6;
        let period = 2.0 * (crossings[swings] - crossings[0]) / swings as f64;
        let decay = (peaks[1] / peaks[swings]).ln() / (crossings[swings] - crossings[1]);
        // About the length axis, with no water moving along.
        let inertia = mass() * (SIZE[0].powi(2) + SIZE[1].powi(2)) / 12.0;
        let free = TAU / (mass() * GRAVITY * metacentric_height(low) / inertia).sqrt();
        println!("{counts:?}: roll period {period:.3} s (free {free:.3}), decay {decay:.4} /s");
        assert!(
            (period / free - 1.0).abs() < 0.025,
            "{counts:?}: {period} s, not {free}"
        );
        damping.push(decay);
    }
    let finest = damping[CUTS.len() - 1];
    assert!(finest > 0.05, "the water slows the roll");
    for (counts, decay) in CUTS.iter().zip(&damping) {
        assert!(
            (decay / finest - 1.0).abs() < 0.02,
            "{counts:?} decays at {decay}, the finest cut at {finest}"
        );
    }
}

/// One wave on deep water, running along +z.
struct Swell {
    height: f64,
    length: f64,
    began: f64,
    seconds: f64,
    asked: Cell<usize>,
}

impl Swell {
    fn new(height: f64, length: f64) -> Self {
        Self {
            height,
            length,
            began: 0.0,
            seconds: 0.0,
            asked: Cell::new(0),
        }
    }

    fn number(&self) -> f64 {
        TAU / self.length
    }

    fn frequency(&self) -> f64 {
        (GRAVITY * self.number()).sqrt()
    }

    fn surface(&self, z: f64, time: f64) -> f64 {
        self.height / 2.0 * (self.number() * z - self.frequency() * time).cos()
    }
}

impl DynamicsWaves for Swell {
    fn advance(&mut self, seconds: f64) {
        self.seconds = seconds;
    }

    fn water(
        &self,
        _index: usize,
        [_, y, z]: [f64; 3],
        _span: f64,
        _rest: &mut Option<[f64; 2]>,
    ) -> Option<DynamicsWave> {
        self.asked.set(self.asked.get() + 1);
        let time = self.began + self.seconds;
        let phase = self.number() * z - self.frequency() * time;
        let (amplitude, surface) = (self.height / 2.0, self.surface(z, time));
        let slope = -amplitude * self.number() * phase.sin();
        let under = (surface - y).max(0.0);
        let speed = amplitude * self.frequency() * (-self.number() * under).exp();
        let length = slope.hypot(1.0);
        Some(DynamicsWave {
            surface,
            normal: [0.0, 1.0 / length, -slope / length],
            velocity: [0.0, speed * phase.sin(), speed * phase.cos()],
            surface_speed: amplitude * self.frequency() * (phase.sin() - slope * phase.cos())
                / length,
        })
    }
}

/// Runs the barge in a swell and returns how far its middle rises and falls,
/// and how far it pitches, once it has settled into the waves.
fn ride(counts: [usize; 3], mut swell: Swell) -> (f64, f64) {
    let mut barge = Barge::new(
        cut(counts),
        [0.0, -0.5, 0.0],
        [0.0, SIZE[1] / 2.0 - DRAFT, 0.0],
    )
    .at_sea();
    let period = TAU / swell.frequency();
    let (mut heave, mut pitch) = ([f64::INFINITY, f64::NEG_INFINITY], 0.0_f64);
    let settled = 60.0;
    while swell.began < settled + 4.0 * period {
        barge
            .solver
            .step_on(STEP, 1, &[], Some(&mut swell))
            .unwrap();
        swell.began += STEP;
        if swell.began > settled {
            let body = barge.body();
            heave = [
                heave[0].min(body.translation[1]),
                heave[1].max(body.translation[1]),
            ];
            let [x, y, z, w] = body.rotation;
            pitch = pitch.max((2.0 * (w * x - y * z)).abs().asin());
        }
    }
    (heave[1] - heave[0], pitch)
}

/// A long swell carries the barge up and down with it; chop shorter than the
/// hull passes under it.
#[test]
fn a_long_swell_carries_the_barge_and_a_short_chop_passes_under_it() {
    let fine = [2, 1, 24];
    let (long, short) = (Swell::new(2.0, 250.0), Swell::new(0.5, 4.0));
    let slope = long.height / 2.0 * long.number();
    let (heave, pitch) = ride(fine, long);
    println!("250 m swell 2 m high: heave {heave:.3} m, pitch {pitch:.4} of slope {slope:.4}");
    assert!((heave / 2.0 - 1.0).abs() < 0.1, "{heave}");
    assert!((pitch / slope - 1.0).abs() < 0.25, "{pitch} of {slope}");
    let (heave, pitch) = ride(fine, short);
    println!("4 m chop 0.5 m high: heave {heave:.3} m, pitch {pitch:.4}");
    assert!(heave < 0.05 && pitch < 0.01, "{heave} {pitch}");
}

/// Waves push a hull along a little with every one that passes, and how far
/// that carries it is the sea's doing and not the step's.
#[test]
fn a_chop_carries_the_barge_as_far_at_any_step() {
    let carried = |finer: u32| {
        let mut barge = Barge::new(cut([2, 1, 12]), [0.0, -0.5, 0.0], [0.0, 0.5, 0.0]).at_sea();
        let mut chop = Swell::new(0.5, 4.0);
        let dt = STEP / f64::from(finer);
        while chop.began < 60.0 {
            barge.solver.step_on(dt, 1, &[], Some(&mut chop)).unwrap();
            chop.began += dt;
        }
        barge.body().translation[2]
    };
    let (coarse, fine) = (carried(1), carried(8));
    println!("carried {coarse:.3} m in a minute, {fine:.3} m at an eighth of the step");
    assert!((coarse / fine - 1.0).abs() < 0.02, "{coarse} m, {fine} m");
}

/// A swell much slower than its roll takes a ship with it: the push of the
/// water on a wave's face is square to that face, so a ship leans as far as
/// the wave does, stiff or tender.
#[test]
fn a_beam_swell_leans_a_tender_ship_no_further_than_a_stiff_one() {
    for com in [-1.0, 0.5, 1.3] {
        let mut swell = Swell::new(4.0, 500.0);
        let slope = swell.height / 2.0 * swell.number();
        let mut barge = Barge::turned(
            cut([6, 1, 1]),
            [0.0, com, 0.0],
            [0.0, SIZE[1] / 2.0 - DRAFT, 0.0],
            [0.0, FRAC_1_SQRT_2, 0.0, FRAC_1_SQRT_2],
        )
        .at_sea();
        let turning = (SIZE[0] * SIZE[0] + SIZE[1] * SIZE[1]) / 12.0;
        let own = (GRAVITY * metacentric_height(com) / turning).sqrt();
        let expected = slope / (1.0 - (swell.frequency() / own).powi(2));
        let mut most = 0.0_f64;
        while swell.began < 160.0 {
            barge
                .solver
                .step_on(STEP, 1, &[], Some(&mut swell))
                .unwrap();
            swell.began += STEP;
            if swell.began > 100.0 {
                most = most.max(barge.list().abs());
            }
        }
        println!(
            "metacentre {:.2} m up: leans {most:.4} on a slope of {slope:.4}, {expected:.4} expected",
            metacentric_height(com)
        );
        assert!((most / expected - 1.0).abs() < 0.1, "{most} of {expected}");
    }
}

/// Soft bodies may have the world step in substeps. The sea is read once a step
/// then, and its waves move on between: the barge rides as it does where the
/// sea is read afresh each time. (Over minutes a swell as long as the barge
/// carries it off by how the solver steps, whichever way it is read.)
#[test]
fn the_substeps_of_a_step_share_one_reading_of_the_sea() {
    const SUBSTEPS: u32 = 4;
    let counts = [2, 1, 12];
    let barge = || Barge::new(cut(counts), [0.0, -0.5, 0.0], [0.0, 0.5, 0.0]).at_sea();
    let (mut afresh, mut carried) = (barge(), barge());
    carried.solver.insert_soft_body(pennant()).unwrap();
    let settings = DynamicsSoftBodySettings {
        substeps: SUBSTEPS,
        ..carried.solver.soft_body_settings()
    };
    carried.solver.configure_soft_bodies(settings).unwrap();
    // Steep, and as long as the barge.
    let (mut fine, mut coarse) = (Swell::new(2.0, 40.0), Swell::new(2.0, 40.0));
    let (mut apart, mut turned) = (0.0_f64, 0.0_f64);
    while coarse.began < 10.0 {
        for _ in 0..SUBSTEPS {
            let dt = STEP / f64::from(SUBSTEPS);
            afresh.solver.step_on(dt, 1, &[], Some(&mut fine)).unwrap();
            fine.began += dt;
        }
        coarse.asked.set(0);
        let sea: &mut dyn DynamicsWaves = &mut coarse;
        carried.solver.step_on(STEP, 1, &[], Some(sea)).unwrap();
        coarse.began += STEP;
        // Each cell, and what the barge as a whole stands in.
        assert_eq!(coarse.asked.get(), counts.iter().product::<usize>() + 1);
        let (a, b) = (afresh.body(), carried.body());
        for axis in 0..3 {
            apart = apart.max((a.translation[axis] - b.translation[axis]).abs());
        }
        for part in 0..4 {
            turned = turned.max(2.0 * (a.rotation[part] - b.rotation[part]).abs());
        }
    }
    println!("within {apart:.5} m and {turned:.6} rad of a sea read every substep");
    assert!(apart < 0.04 && turned < 0.001, "{apart} m, {turned} rad");
}

/// A slack rope has the solver move the barge in more, smaller steps. The
/// water is read as far ahead as suits them, so it rides as it does without.
#[test]
fn a_moored_hull_rides_as_a_free_one_while_its_rope_is_slack() {
    let barge = || Barge::new(cut([2, 1, 12]), [0.0, -0.5, 0.0], [0.0, 0.5, 0.0]).at_sea();
    let (mut free, mut moored) = (barge(), barge());
    let rope = DynamicsTether {
        id: 1,
        first: DynamicsTetherEndpoint::Fixed([0.0, 20.0, 0.0]),
        second: DynamicsTetherEndpoint::Body {
            body: BARGE,
            local_anchor: [0.0; 3],
        },
        maximum_length: 100.0,
        target_length: 100.0,
        reel_speed: 0.0,
        contacts_enabled: false,
    };
    moored.solver.set_tether(rope).unwrap();
    let (mut one, mut other) = (Swell::new(2.0, 40.0), Swell::new(2.0, 40.0));
    let mut apart = 0.0_f64;
    while one.began < 10.0 {
        for (barge, swell) in [(&mut free, &mut one), (&mut moored, &mut other)] {
            barge.solver.step_on(STEP, 1, &[], Some(swell)).unwrap();
            swell.began += STEP;
        }
        let (a, b) = (free.body().translation, moored.body().translation);
        apart = (0..3).fold(apart, |apart, axis| apart.max((a[axis] - b[axis]).abs()));
    }
    println!("within {apart:.5} m of the free one");
    assert!(apart < 0.04, "{apart} m");
}

/// Upside down the barge displaces what it did, and stays that way: a box is
/// as steady on its deck. Its low cargo is now high, so from on its side it
/// comes to rest upright instead.
#[test]
fn an_inverted_hull_floats_and_one_on_its_side_comes_back_to_its_keel() {
    let (over, side) = (std::f64::consts::PI, 1.45);
    let com = [0.0, -0.5, 0.0];
    let mut barge =
        Barge::turned(cut([4, 2, 10]), com, [0.0, 0.5, 0.0], turn_z(over - 0.05)).in_harbour();
    barge.run(120.0);
    let body = barge.body();
    // The box is its own mirror image, so its middle floats as high.
    assert!(
        (body.translation[1] - (SIZE[1] / 2.0 - DRAFT)).abs() < 1.0e-3,
        "{body:?}"
    );
    let up = 1.0 - 2.0 * (body.rotation[0].powi(2) + body.rotation[2].powi(2));
    assert!(up < -0.9999, "it lies on its deck: {up}");

    let mut barge = Barge::turned(cut([4, 2, 10]), com, [0.0, 0.5, 0.0], turn_z(side)).in_harbour();
    barge.run(120.0);
    assert!(
        barge.list().abs() < 1.0e-3,
        "it is upright again: {}",
        barge.list()
    );
    let speed = barge.body().linear_velocity.map(f64::abs);
    assert!(speed.into_iter().fold(0.0, f64::max) < 1.0e-3, "{speed:?}");
}

/// The keel: pushed across, the barge drifts far less than pushed along.
#[test]
fn the_hull_slips_along_its_keel_and_not_across_it() {
    let drift = |velocity: [f64; 3]| {
        let mut barge = Barge::new(
            cut([2, 1, 4]),
            [0.0, -0.5, 0.0],
            [0.0, SIZE[1] / 2.0 - DRAFT, 0.0],
        )
        .in_harbour();
        let body = barge.body();
        barge
            .solver
            .set_body_motion(
                BARGE,
                body.translation,
                body.rotation,
                velocity,
                [0.0; 3],
                false,
            )
            .unwrap();
        barge.run(20.0);
        let [x, _, z] = barge.body().translation;
        x.hypot(z)
    };
    let (across, along) = (drift([3.0, 0.0, 0.0]), drift([0.0, 0.0, 3.0]));
    println!("in 20 s from 3 m/s: {along:.1} m along, {across:.1} m across");
    assert!(along > 40.0 && across < 5.0);
}

/// Drag at any strength only slows a hull toward the water, at a long step.
#[test]
fn heavy_drag_at_a_long_step_stays_steady() {
    let mut barge = Barge::new(cut([4, 2, 10]), [0.0, -0.5, 0.0], [0.0, 6.0, 0.0]).in_harbour();
    let drag = DynamicsHullDrag {
        linear: [400.0; 3],
        quadratic: [100.0; 3],
    };
    let cells = cut([4, 2, 10]);
    barge
        .solver
        .set_body_hull(BARGE, Some(DynamicsHull { cells, drag }))
        .unwrap();
    for _ in 0..600 {
        barge.solver.step(0.1, 1, &[]).unwrap();
        let speed = barge.body().linear_velocity.map(f64::abs);
        assert!(speed.into_iter().fold(0.0, f64::max) < 20.0, "{speed:?}");
    }
    assert!(barge.list().abs() < 1.0e-6);
}

/// Small bodies without a hull float by their own shapes: a buoy keeps its
/// draft through every crest that passes, a raft leans as the wave under it
/// does, and both are carried round as the water is.
#[test]
fn a_buoy_and_a_raft_ride_every_crest_at_their_own_draft() {
    let mut swell = Swell::new(1.0, 60.0);
    // The water rises and falls faster or slower than gravity pulls, by this
    // share, and a body on it weighs as much more or less.
    let heavier = swell.height / 2.0 * swell.frequency().powi(2) / GRAVITY;
    let mut solver = DynamicsSolver::new([0.0, -GRAVITY, 0.0]);
    let bodies = [
        (DynamicsShape::Sphere { radius: 0.4 }, 0.5),
        (
            DynamicsShape::Cuboid {
                half_extents: [1.5, 0.2, 1.5],
            },
            0.5,
        ),
        (
            DynamicsShape::CapsuleY {
                half_height: 0.5,
                radius: 0.3,
            },
            0.7,
        ),
    ];
    for (index, (shape, sunk)) in bodies.clone().into_iter().enumerate() {
        let volume = svc_collision::shape_volume(&shape);
        solver
            .insert_body(DynamicsBodyInput {
                id: DynamicsBodyId(index as u64),
                translation: [10.0 * index as f64, swell.height / 2.0, 0.0],
                shape,
                mass: SEA * volume * sunk,
                mass_properties: None,
                ..plain()
            })
            .unwrap();
    }
    solver.set_water(Vec::new(), None).unwrap();
    solver.set_moving_water(
        &[],
        &[],
        &[DynamicsFluid {
            density: SEA,
            linear_drag: 3.0,
            angular_drag: 3.0,
        }],
    );
    let (mut deepest, mut drift) = (0.0_f64, 0.0_f64);
    while swell.began < 60.0 {
        solver.step_on(STEP, 1, &[], Some(&mut swell)).unwrap();
        swell.began += STEP;
        if swell.began < 20.0 {
            continue;
        }
        for (index, (_, sunk)) in bodies.iter().enumerate() {
            let id = DynamicsBodyId(index as u64);
            let water = solver.water_readout(id).unwrap();
            deepest = deepest.max((water.submerged_fraction / sunk - 1.0).abs());
        }
        let raft = solver.body(DynamicsBodyId(1)).unwrap();
        let slope = -swell.height / 2.0
            * swell.number()
            * (swell.number() * raft.translation[2] - swell.frequency() * swell.began).sin();
        let [x, y, z, w] = raft.rotation;
        let lean = -(2.0 * (w * x - y * z)).asin().tan();
        drift = drift.max((lean - slope).abs());
    }
    println!("under water within {deepest:.3} of {heavier:.3}, lean within {drift:.4}");
    assert!(deepest < 1.6 * heavier, "{deepest}");
    assert!(drift < 0.01, "{drift}");
}

fn plain() -> DynamicsBodyInput {
    DynamicsBodyInput {
        id: DynamicsBodyId(0),
        translation: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        shape: DynamicsShape::Sphere { radius: 1.0 },
        mass: 1.0,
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
