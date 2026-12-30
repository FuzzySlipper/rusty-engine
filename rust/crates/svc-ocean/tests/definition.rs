//! The sea's definition: what both observers rely on.

use std::f64::consts::TAU;

use svc_ocean::{
    band_energy, coast, direct, dispersion, frequency, orbit_width,
    reference::{self, PLACES, SHARED_SEA, TIMES},
    table::{band_turns, lattice, random_amplitude, texel},
    time32, turned, turns, wavenumber, Coast, Motion, Sea, SeaConditions, SeaState, SeaTable,
    BANDS, PATCH, PERIOD, SHARED_REACH,
};

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

fn assert_motion(a: &Motion, b: &Motion, tolerance: f64, what: &str) {
    let values = |m: &Motion| {
        let mut all = m.displacement.to_vec();
        all.extend(m.velocity);
        all.extend(m.slope);
        all.extend(m.squeeze);
        all
    };
    for (a, b) in values(a).into_iter().zip(values(b)) {
        assert!(close(a, b, tolerance), "{what}: {a} against {b}");
    }
}

#[test]
fn the_bands_share_every_wave_out_exactly_once() {
    let mut k = 0.001;
    while k < 40.0 {
        let total: f64 = (0..BANDS).map(|band| band_energy(band, k)).sum();
        assert!(close(total, 1.0, 1e-12), "k {k}: {total}");
        k *= 1.01;
    }
    // Past the shared reach a longer band carries nothing.
    for (band, patch) in PATCH.iter().enumerate().take(BANDS - 1) {
        let edge = TAU * SHARED_REACH as f64 / patch;
        assert!(band_energy(band, edge * 1.0001) == 0.0);
    }
}

#[test]
fn every_size_carries_the_shared_waves_to_the_bit() {
    let conditions = reference::shared_conditions();
    let small = SeaTable::new(SHARED_SEA, &conditions, 128);
    let large = SeaTable::new(SHARED_SEA, &conditions, 256);
    for band in 0..BANDS {
        for (n, m) in lattice(SHARED_REACH) {
            assert_eq!(small.bands[band].wave(n, m), large.bands[band].wave(n, m));
        }
        // Only the last band has more to add.
        let more = lattice(85)
            .filter(|&(n, m)| n * n + m * m > 42 * 42)
            .any(|(n, m)| large.bands[band].wave(n, m) != [0.0; 2]);
        assert_eq!(more, band == BANDS - 1);
    }
}

#[test]
fn a_fully_grown_sea_stands_as_high_as_observed() {
    // Pierson and Moskowitz: a fully developed sea stands 0.21 to 0.25 U²/g.
    for speed in [8.0, 12.0, 16.0] {
        let sea = Sea {
            seed: 3,
            depth: 2_000.0,
        };
        let conditions = SeaConditions {
            wind: [speed, 0.0],
            fetch: 2.0e6,
            ..SeaConditions::default()
        };
        let height = SeaTable::new(sea, &conditions, 256).significant_height();
        let scaled = height * 9.81 / (speed * speed);
        assert!((0.2..0.29).contains(&scaled), "{speed} m/s: {height} m");
    }
}

#[test]
fn a_short_fetch_keeps_the_sea_low_and_a_shallow_one_lower() {
    let height = |fetch, depth| {
        let conditions = SeaConditions {
            wind: [15.0, 0.0],
            fetch,
            ..SeaConditions::default()
        };
        SeaTable::new(Sea { seed: 8, depth }, &conditions, 128).significant_height()
    };
    assert!(height(5_000.0, 500.0) < 0.5 * height(100_000.0, 500.0));
    assert!(height(300_000.0, 8.0) < 0.6 * height(300_000.0, 500.0));
}

#[test]
fn a_swell_has_the_height_it_is_given_whatever_the_seed() {
    for seed in 0..12 {
        let conditions = SeaConditions {
            swell_height: 2.0,
            swell_period: 15.0,
            swell_direction: [0.3, -2.0],
            ..SeaConditions::default()
        };
        let table = SeaTable::new(Sea { seed, depth: 90.0 }, &conditions, 128);
        assert!(close(table.significant_height(), 2.0, 1e-4));
    }
}

#[test]
fn random_parts_are_gaussian_and_differ_between_neighbours() {
    let (mut mean, mut square, mut count) = ([0.0; 2], 0.0, 0.0);
    for (n, m) in lattice(85) {
        let [re, im] = random_amplitude(77, 2, n, m);
        mean[0] += re;
        mean[1] += im;
        square += re * re + im * im;
        count += 1.0;
        assert_ne!([re, im], random_amplitude(77, 2, -n, -m));
        assert_ne!([re, im], random_amplitude(77, 1, n, m));
    }
    assert!((mean[0] / count).abs() < 0.02 && (mean[1] / count).abs() < 0.02);
    assert!(close(square / count, 1.0, 0.03), "{}", square / count);
}

#[test]
fn whole_turns_keep_the_speed_of_a_wave_and_its_phase_at_any_time() {
    for (band, patch) in PATCH.iter().enumerate() {
        for n in [5, 14, 42] {
            let k = TAU * f64::from(n) / patch;
            let exact = dispersion(k, 60.0);
            let whole = turns(k, 60.0);
            assert!((frequency(whole) / exact - 1.0).abs() < 0.002);
            for t in TIMES {
                let phase = turned(whole, time32(t));
                let straight = (frequency(whole) * t).rem_euclid(TAU);
                let error = (phase - straight + 0.5 * TAU).rem_euclid(TAU) - 0.5 * TAU;
                assert!(error.abs() < 1e-3, "{band} {n} at {t}: {error}");
            }
        }
    }
    assert_eq!(time32(0.0), 0);
    assert_eq!(time32(PERIOD), 0);
    assert_eq!(time32(-PERIOD / 4.0), 3 << 30);
}

#[test]
fn the_crest_matches_its_closed_form() {
    let table = reference::crest(128);
    for q in PLACES.into_iter().chain([reference::CREST_PLACE]) {
        for t in TIMES.into_iter().chain([reference::CREST_TIME]) {
            let summed = direct::motion(
                &table,
                0..BANDS,
                reference::CREST_SEA.depth,
                1.0,
                SHARED_REACH,
                q,
                t,
            );
            assert_motion(&summed, &reference::crest_motion(q, t), 5e-5, "crest");
        }
    }
    // A crest leans the water forward: at the top it moves the way the wave does.
    let top = reference::crest_motion([0.0, 0.0], 0.0);
    assert!(top.displacement[1] == 1.0 && top.velocity[0] > 0.0 && top.velocity[2] > 0.0);
}

/// The half-spectrum form in the crate's documentation, summed as an inverse
/// FFT sums it, gives the sum of plane waves at the texels.
#[test]
fn the_inverse_transform_is_the_sum_of_waves() {
    let size = 128;
    let table = SeaTable::new(SHARED_SEA, &reference::shared_conditions(), size);
    let t = TIMES[2];
    let clock = time32(t);
    let chop = 0.8;
    for band in 0..BANDS {
        let all = band_turns(SHARED_SEA, band, size);
        let half = |n: i32, m: i32| {
            // ½ (c_k e^{−iωt} + conj(c_{−k}) e^{+iωt})
            let angle = turned(all[texel(size, n, m)], clock);
            let (sin, cos) = angle.sin_cos();
            let [a, b] = table.bands[band].wave(n, m).map(f64::from);
            let [c, d] = table.bands[band].wave(-n, -m).map(f64::from);
            [
                0.5 * (a * cos + b * sin + c * cos + d * sin),
                0.5 * (b * cos - a * sin - d * cos + c * sin),
            ]
        };
        for (i, j) in [(0usize, 0usize), (7, 121), (64, 33)] {
            let mut displacement = [0.0; 3];
            for (n, m) in lattice(SHARED_REACH) {
                let turn = (n as i64 * i as i64 + m as i64 * j as i64).rem_euclid(size as i64);
                let (sin, cos) = (TAU * turn as f64 / size as f64).sin_cos();
                let [re, im] = half(n, m);
                // h̃ e^{ik·q} and i h̃ e^{ik·q}
                let (real, imaginary) = (re * cos - im * sin, re * sin + im * cos);
                let k = wavenumber(band, n, m);
                let length = k[0].hypot(k[1]);
                let sideways = -imaginary * chop * orbit_width(length, SHARED_SEA.depth);
                displacement[0] += sideways * k[0] / length;
                displacement[1] += real;
                displacement[2] += sideways * k[1] / length;
            }
            let q = [i, j].map(|v| v as f64 * PATCH[band] / size as f64);
            let summed = direct::band(&table, band, SHARED_SEA.depth, chop, SHARED_REACH, q, t);
            for (a, b) in displacement.iter().zip(&summed.displacement) {
                assert!(close(*a, *b, 1e-9), "band {band} ({i}, {j}): {a} {b}");
            }
        }
    }
}

#[test]
fn slopes_velocity_and_squeeze_are_the_derivatives_of_the_surface() {
    let table = SeaTable::new(SHARED_SEA, &reference::shared_conditions(), 128);
    let at = |q, t| direct::motion(&table, 0..BANDS, 60.0, 1.0, SHARED_REACH, q, t);
    let (q, t, step) = ([31.0, -8.0], 77.25, 1e-3);
    let here = at(q, t);
    let along = |axis: usize| {
        let mut ahead = q;
        ahead[axis] += step;
        let mut behind = q;
        behind[axis] -= step;
        let (a, b) = (at(ahead, t).displacement, at(behind, t).displacement);
        [0, 1, 2].map(|i| (a[i] - b[i]) / (2.0 * step))
    };
    let (x, z) = (along(0), along(1));
    assert!(close(here.slope[0], x[1], 1e-4) && close(here.slope[1], z[1], 1e-4));
    assert!(close(here.squeeze[0], x[0], 1e-4) && close(here.squeeze[1], z[2], 1e-4));
    assert!(close(here.squeeze[2], x[2], 1e-4) && close(here.squeeze[2], z[0], 1e-4));
    // Sea time counts in steps of 4 µs, so the time step is a coarse one.
    let step = PERIOD / 4_194_304.0;
    let (a, b) = (at(q, t + step).displacement, at(q, t - step).displacement);
    for i in 0..3 {
        assert!(close(here.velocity[i], (a[i] - b[i]) / (2.0 * step), 1e-2));
    }
    let up = here.normal();
    assert!(close(up.iter().map(|v| v * v).sum::<f64>(), 1.0, 1e-12) && up[1] > 0.0);
}

#[test]
fn waves_run_with_the_wind_and_the_swell_with_its_own_heading() {
    let conditions = SeaConditions {
        wind: [0.0, 12.0],
        ..SeaConditions::default()
    };
    let table = SeaTable::new(
        Sea {
            seed: 5,
            depth: 200.0,
        },
        &conditions,
        128,
    );
    let (mut with, mut against) = (0.0, 0.0);
    for band in &table.bands {
        for (n, m) in lattice(SHARED_REACH) {
            let [re, im] = band.wave(n, m);
            let energy = f64::from(re * re + im * im);
            *(if m > 0 { &mut with } else { &mut against }) += energy;
        }
    }
    assert!(with > 20.0 * against, "{with} {against}");
}

#[test]
fn a_change_of_conditions_moves_every_wave_without_a_jump() {
    let sea = Sea {
        seed: 9,
        depth: 80.0,
    };
    let mut state = SeaState::new(sea, SeaConditions::open_swell());
    let height = |state: &SeaState, t: f64| {
        let (from, to) = SeaTable::of_state(state, 128);
        let q = [40.0, 17.0];
        let part = |table: &SeaTable| {
            direct::motion(
                table,
                0..BANDS,
                sea.depth,
                state.chop(t),
                SHARED_REACH,
                q,
                t,
            )
            .displacement[1]
        };
        let to = part(&to);
        let from = from.map_or(to, |table| part(&table));
        state.level(t) + from + (to - from) * state.blend(t)
    };
    let mut check = |at: f64, to: SeaConditions, over: f64| {
        let before = height(&state, at);
        assert!(state.change(to, at, over));
        let after = height(&state, at);
        assert!(close(before, after, 1e-4), "at {at}: {before} {after}");
    };
    let storm = SeaConditions {
        level: 1.5,
        ..SeaConditions::rough_sea()
    };
    check(10.0, storm, 60.0);
    check(35.0, SeaConditions::sheltered_bay(), 30.0);
    check(50.0, SeaConditions::open_swell(), 30.0);
    check(500.0, storm, 10.0);
    assert_eq!(state.from.len(), 1);
    assert!(state.level(510.0) == 1.5 && state.blend(510.0) == 1.0);
}

#[test]
fn a_change_too_many_is_not_taken_until_the_running_one_ends() {
    let sea = Sea {
        seed: 9,
        depth: 80.0,
    };
    let blowing = |wind: f64| SeaConditions {
        level: 2.0,
        wind: [wind, 0.0],
        ..SeaConditions::open_swell()
    };
    let mut state = SeaState::new(sea, SeaConditions::open_swell());
    for i in 0..4 {
        let at = 5.0 * f64::from(i);
        let level = state.level(at);
        assert!(state.change(blowing(10.0 + at), at, 10.0));
        assert!(close(state.level(at), level, 1e-12));
    }
    let full = state.clone();
    assert!(close(full.level(20.0), 1.875, 1e-12));
    assert!(!state.change(blowing(30.0), 20.0, 10.0));
    assert_eq!(state, full);
    assert_eq!((state.ends(), state.level(25.0)), (25.0, 2.0));
    assert!(state.change(blowing(30.0), 25.0, 10.0));
    assert_eq!(state.from, [(blowing(25.0), 1.0)]);
    assert!(SeaState::new(sea, blowing(1.0)).begun(-60.0));
    assert!(!state.begun(24.9) && state.begun(25.0));
    // At once is at once, however much is going on.
    assert!(state.change(blowing(5.0), 26.0, 0.0));
    assert_eq!((state.blend(26.0), state.from.len()), (1.0, 0));
}

#[test]
fn a_shore_calms_long_waves_first_and_leaves_open_water_alone() {
    let depth = 40.0;
    let coast = Coast::new(
        [-100.0, -50.0],
        10.0,
        [21, 11],
        // Rises from the sea's bed at x = -100 to 2 m above the level at +100.
        (0..21 * 11)
            .map(|i| -40.0 + 2.1 * (i % 21) as f32)
            .collect(),
        (0..21 * 11).map(|i| (i / 21) as f32 / 10.0).collect(),
    );
    assert!(coast.at([200.0, 0.0]).is_none());
    assert_eq!(coast.calm([500.0, 0.0], 0.0, depth), (depth, [1.0; BANDS]));
    let (water, open) = coast.calm([-100.0, -50.0], 0.0, depth);
    assert_eq!((water, open), (40.0, [1.0; BANDS]));
    let (water, near) = coast.calm([75.0, -50.0], 0.0, depth);
    assert!(close(water, 3.25, 1e-5), "{water}");
    assert!(near[0] < near[1] && near[1] < near[2] && near[2] < near[3]);
    let (water, dry) = coast.calm([100.0, 0.0], 0.0, depth);
    assert_eq!((water, dry), (0.0, [0.0; BANDS]));
    // A raised level floods the same bed.
    assert!(coast.calm([100.0, 0.0], 3.0, depth).0 > 0.9);
    let (_, behind) = coast.calm([-100.0, 50.0], 0.0, depth);
    for (left, expected) in behind.iter().zip(coast::SHELTERED) {
        assert!(close(*left, expected, 1e-6));
    }
}

#[test]
fn the_sea_stays_out_of_a_hollow_until_it_rises_over_the_ground_around_it() {
    // A beach along x with a dike 3 m high at i = 6, broken down to 1 m at
    // one sample, and ground 2 m under the level behind it.
    let bed = |i: usize, j: usize| match i {
        0..=5 => -6.0 + i as f32,
        6 if j == 7 => 1.0,
        6 => 3.0,
        _ if i < 11 && j > 0 && j < 10 => -2.0,
        _ => 5.0,
    };
    let coast = Coast::new(
        [0.0, 0.0],
        10.0,
        [12, 11],
        (0..12 * 11).map(|at| bed(at % 12, at / 12)).collect(),
        vec![0.0; 12 * 11],
    );
    let at = |x: f64, z: f64| coast.at([x, z]).unwrap();
    // In the sea and on the dike's own top the sill is the bed.
    assert_eq!(at(20.0, 40.0).sill, at(20.0, 40.0).bed);
    assert_eq!((at(60.0, 40.0).sill, at(60.0, 70.0).sill), (3.0, 1.0));
    // Behind it the sill is the breach's.
    assert_eq!((at(80.0, 40.0).bed, at(80.0, 40.0).sill), (-2.0, 1.0));
    assert!(at(20.0, 40.0).sea(0.0) && at(60.0, 40.0).sea(0.0));
    assert!(!at(80.0, 40.0).sea(0.9) && at(80.0, 40.0).sea(1.1));
    assert_eq!(coast.calm([80.0, 40.0], 0.9, 40.0).0, 0.0);
    assert!(close(coast.calm([80.0, 40.0], 1.1, 40.0).0, 3.1, 1e-9));
}

#[test]
fn an_outer_coast_and_edge_clamping_govern_the_sea_beyond_a_local_window() {
    use svc_ocean::CoastBeyond;
    let depth = 40.0;
    // Fine local window [0, 100] x [-50, 50]: sea on x <= 50, dry inland (share = 0) on x > 50.
    let fine = Coast {
        share: (0..11 * 11)
            .map(|at| if at % 11 <= 5 { 1.0 } else { 0.0 })
            .collect(),
        ..Coast::new(
            [0.0, -50.0],
            10.0,
            [11, 11],
            (0..11 * 11)
                .map(|at| if at % 11 <= 5 { -12.0 } else { 15.0 })
                .collect(),
            vec![0.4; 11 * 11],
        )
    };
    // Coarse outer coast [-500, 1000] x [-500, 500] at 100 m:
    // sea (share = 1, bed = -30) on x <= 0, inland (share = 0, bed = 30) on 100 <= x <= 600,
    // distant bay (share = 1, bed = -6) on x >= 700.
    let outer = Coast {
        share: (0..16 * 11)
            .map(|at| {
                let x = -500.0 + (at % 16) as f64 * 100.0;
                if (100.0..=600.0).contains(&x) {
                    0.0
                } else {
                    1.0
                }
            })
            .collect(),
        ..Coast::new(
            [-500.0, -500.0],
            100.0,
            [16, 11],
            (0..16 * 11)
                .map(|at| {
                    let x = -500.0 + (at % 16) as f64 * 100.0;
                    if (100.0..=600.0).contains(&x) {
                        30.0
                    } else if x >= 700.0 {
                        -6.0
                    } else {
                        -30.0
                    }
                })
                .collect(),
            vec![0.2; 16 * 11],
        )
    };

    // Inside fine window: fine wins completely over outer.
    let inside = coast::resolve(Some(&fine), Some(&outer), [20.0, 0.0], 0.0, depth);
    assert!(close(inside.water, 12.0, 1e-9) && close(inside.sea, 1.0, 1e-9));
    assert_eq!(inside.bed, Some(-12.0));

    // Across the inland 1-cell border of fine (x = 105, fine.mapped = 0.5): both fine and outer
    // have share = 0, so there is zero sea leak at the border.
    let inland_border = coast::resolve(Some(&fine), Some(&outer), [105.0, 0.0], 0.0, depth);
    assert_eq!(inland_border.sea, 0.0);
    assert_eq!(inland_border.share, 0.0);
    assert_eq!(inland_border.water, 0.0);
    assert_eq!(inland_border.calm, [0.0; BANDS]);
    assert!(inland_border.bed.is_none());

    // Across the seaward 1-cell border of fine (x = -5, fine.mapped = 0.5): depth blends smoothly
    // between fine (-12 -> 12 m) and outer (-30 -> 30 m) -> 21 m, with bed left unblended across
    // the mixed margin so Sample matches ocean.wgsl's clamped depth blend.
    let sea_border = coast::resolve(Some(&fine), Some(&outer), [-5.0, 0.0], 0.0, depth);
    assert!(close(sea_border.sea, 1.0, 1e-9));
    assert!(close(sea_border.water, 21.0, 1e-9), "{}", sea_border.water);
    assert!(sea_border.bed.is_none());

    // Far past fine's inland edge (x = 400): outer keeps inland completely dry.
    let inland_outer = coast::resolve(Some(&fine), Some(&outer), [400.0, 0.0], 0.0, depth);
    assert_eq!(inland_outer.sea, 0.0);
    assert_eq!(inland_outer.water, 0.0);
    assert_eq!(inland_outer.calm, [0.0; BANDS]);
    assert_eq!(inland_outer.bed, Some(30.0));

    // Distant outer bay (x = 900): outer restores sea with outer's shallow 6 m depth.
    let bay_outer = coast::resolve(Some(&fine), Some(&outer), [900.0, 0.0], 0.0, depth);
    assert!(close(bay_outer.sea, 1.0, 1e-9));
    assert!(close(bay_outer.water, 6.0, 1e-9));
    assert!(bay_outer.calm[0] < bay_outer.calm[3]);

    // Beyond an OpenSea outer coast (x = 1500): reverts to open sea.
    let open = coast::resolve(Some(&fine), Some(&outer), [1500.0, 0.0], 0.0, depth);
    assert_eq!((open.water, open.sea, open.bed), (depth, 1.0, None));
    assert_eq!(open.calm, [1.0; BANDS]);

    // Outer without fine governs directly.
    let outer_only = coast::resolve(None, Some(&outer), [400.0, 0.0], 0.0, depth);
    assert_eq!(outer_only, inland_outer);

    // ClampEdge on fine alone extends inland share = 0 and seaward share = 1 indefinitely.
    let clamped = Coast {
        beyond: CoastBeyond::ClampEdge,
        ..fine
    };
    let far_inland = coast::resolve(Some(&clamped), None, [500_000.0, 0.0], 0.0, depth);
    assert_eq!(far_inland.sea, 0.0);
    assert_eq!(far_inland.water, 0.0);
    assert_eq!(far_inland.calm, [0.0; BANDS]);

    let far_sea = coast::resolve(Some(&clamped), None, [-500_000.0, 0.0], 0.0, depth);
    assert!(close(far_sea.sea, 1.0, 1e-9));
    assert!(close(far_sea.water, 12.0, 1e-9));
}

/// Prints the shared sea's surface at the reference places and times:
/// `cargo test -p svc-ocean --test definition -- --nocapture --ignored`.
#[test]
#[ignore = "prints the reference values"]
fn print_reference() {
    let table = SeaTable::new(SHARED_SEA, &reference::shared_conditions(), 128);
    println!("significant height {:.4} m", table.significant_height());
    for t in TIMES {
        for q in PLACES {
            let motion = direct::motion(&table, 0..BANDS, 60.0, 1.0, SHARED_REACH, q, t);
            println!("t {t} q {q:?}: {:?}", motion.displacement);
        }
    }
    let crest = reference::crest_motion(reference::CREST_PLACE, reference::CREST_TIME);
    println!("crest {crest:?}");
}
