//! The CPU evaluator against the direct sum of the waves.

use std::sync::Arc;

use svc_ocean::{
    direct,
    reference::{self, PLACES, SHARED_SEA, TIMES},
    surface::{first_keyframe, TOLERANCE},
    waves::Workspace,
    Coast, Moment, Motion, Sea, SeaConditions, SeaState, SeaTable, SeaWaves, BANDS, SHARED_REACH,
};

fn moment(waves: &SeaWaves, coast: Option<Arc<Coast>>, t: f64) -> Moment {
    let mut work = Workspace::default();
    let first = first_keyframe(t);
    let frames = std::array::from_fn(|i| Arc::new(waves.keyframe(first + i as i64, &mut work)));
    Moment::new(waves.state(), coast, t, frames)
}

/// Root mean square and largest error of displacement, velocity and normal.
#[derive(Default)]
struct Errors {
    sum: [f64; 3],
    most: [f64; 3],
    count: f64,
}

impl Errors {
    fn add(&mut self, a: &Motion, b: &Motion) {
        let apart =
            |a: [f64; 3], b: [f64; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
        let errors = [
            apart(a.displacement, b.displacement),
            apart(a.velocity, b.velocity),
            apart(a.normal(), b.normal()),
        ];
        for (i, error) in errors.into_iter().enumerate() {
            self.sum[i] += error * error;
            self.most[i] = self.most[i].max(error);
        }
        self.count += 1.0;
    }

    fn rms(&self) -> [f64; 3] {
        self.sum.map(|sum| (sum / self.count).sqrt())
    }
}

#[test]
fn it_agrees_with_the_sum_of_the_shared_waves() {
    let state = SeaState::new(SHARED_SEA, reference::shared_conditions());
    let table = SeaTable::new(SHARED_SEA, &reference::shared_conditions(), 128);
    let waves = SeaWaves::new(&state);
    let mut errors = Errors::default();
    for t in TIMES {
        let moment = moment(&waves, None, t);
        for (i, place) in PLACES.into_iter().enumerate() {
            for step in 0..4 {
                let q = [
                    place[0] + f64::from(step) * 1.37,
                    place[1] - f64::from(step) * 0.71 * i as f64,
                ];
                let sum = direct::motion(&table, 0..BANDS, 60.0, 1.0, SHARED_REACH, q, t);
                errors.add(&moment.motion(q), &sum);
            }
        }
    }
    let ([place, speed, normal], most) = (errors.rms(), errors.most);
    println!("rms {place:.5} m, {speed:.5} m/s, {normal:.5}; most {most:?}");
    // A 5.7 m sea: under 1 % of the surface's own 1.4 m.
    assert!(place < 0.014 && speed < 0.012 && normal < 0.005);
}

#[test]
fn it_agrees_with_the_single_crest() {
    let state = SeaState::new(reference::CREST_SEA, SeaConditions::default());
    let waves = SeaWaves::from_tables(&state, None, &reference::crest(128));
    for t in TIMES.into_iter().chain([reference::CREST_TIME]) {
        let moment = moment(&waves, None, t);
        for q in PLACES.into_iter().chain([reference::CREST_PLACE]) {
            let (read, exact) = (moment.motion(q), reference::crest_motion(q, t));
            for i in 0..3 {
                assert!((read.displacement[i] - exact.displacement[i]).abs() < 2e-3);
                assert!((read.velocity[i] - exact.velocity[i]).abs() < 2e-3);
                assert!((read.normal()[i] - exact.normal()[i]).abs() < 1e-3);
            }
        }
    }
}

#[test]
fn a_sample_is_the_water_over_the_place_asked_for() {
    let state = SeaState::new(SHARED_SEA, reference::shared_conditions());
    let waves = SeaWaves::new(&state);
    let (mut worst, mut folded) = (0.0f64, 0);
    for t in [3.0, 91.7] {
        let moment = moment(&waves, None, t);
        for i in 0..4_000 {
            let place = [f64::from(i % 80) * 1.9, f64::from(i / 80) * 2.3];
            let sample = moment.sample([place[0], 0.0, place[1]]);
            let motion = moment.motion(sample.rest);
            assert!((sample.surface - motion.displacement[1]).abs() < 1e-12);
            let off = (sample.rest[0] + motion.displacement[0] - place[0])
                .hypot(sample.rest[1] + motion.displacement[2] - place[1]);
            assert!((off - sample.residual).abs() < 1e-9);
            if sample.residual > TOLERANCE {
                folded += 1;
            }
            worst = worst.max(sample.residual);
        }
    }
    println!("worst residual {worst:.5} m, {folded} of 8000 past the tolerance");
    assert!(folded < 40 && worst < 0.2);
}

/// A hull's cell starts from the water it found a step ago, centimetres off,
/// and takes the surface beside it. That is the surface over the cell to a few
/// millimetres, and it does not stray from step to step.
#[test]
fn what_floats_reads_the_surface_beside_the_water_it_last_found() {
    const SPAN: f64 = 2.0;
    const STEP: f64 = 1.0 / 60.0;
    let waves = SeaWaves::new(&SeaState::new(SHARED_SEA, reference::shared_conditions()));
    let mut rests: Vec<Option<[f64; 2]>> = vec![None; 400];
    let (mut square, mut worst, mut leans, mut count) = (0.0f64, 0.0f64, 0.0f64, 0.0);
    for step in 0..60 {
        let t = 40.0 + f64::from(step) * STEP;
        let moment = moment(&waves, None, t);
        for (i, rest) in rests.iter_mut().enumerate() {
            // Under way at 8 m/s.
            let place = [(i % 20) as f64 * 11.3, 0.0, (i / 20) as f64 * 9.7 + 8.0 * t];
            let start = rest.unwrap_or([place[0], place[2]]);
            let near = moment.sample_near(place, start, SPAN);
            *rest = Some(near.rest);
            let exact = moment.sample(place);
            if exact.residual > TOLERANCE {
                continue;
            }
            let apart = (near.surface - exact.surface).abs();
            square += apart * apart;
            worst = worst.max(apart);
            let lean = (0..3).map(|i| (near.normal[i] - exact.normal[i]).powi(2));
            leans += lean.sum::<f64>();
            count += 1.0;
        }
    }
    let (rms, lean) = ((square / count).sqrt(), (leans / count).sqrt());
    println!("a floating cell's surface: rms {rms:.5} m, most {worst:.5} m, normal {lean:.4} rms");
    assert!(rms < 0.003 && worst < 0.03 && lean < 0.03);
}

#[test]
fn deep_water_moves_less_than_the_surface() {
    let waves = SeaWaves::new(&SeaState::new(SHARED_SEA, reference::shared_conditions()));
    let moment = moment(&waves, None, 12.0);
    let speed = |y: f64| {
        let square: f64 = (0..100)
            .flat_map(|i| {
                moment
                    .sample([f64::from(i % 10) * 31.0, y, f64::from(i / 10) * 27.0])
                    .velocity
            })
            .map(|v| v * v)
            .sum();
        (square / 100.0).sqrt()
    };
    let (surface, five, thirty) = (speed(20.0), speed(-5.0), speed(-30.0));
    assert!(surface > five && five > 2.0 * thirty && thirty > 0.0);
}

#[test]
fn a_ray_meets_the_surface_the_samples_report() {
    let waves = SeaWaves::new(&SeaState::new(SHARED_SEA, reference::shared_conditions()));
    let moment = moment(&waves, None, 40.0);
    let unit = |v: [f64; 3]| {
        let length = v.iter().map(|v| v * v).sum::<f64>().sqrt();
        v.map(|v| v / length)
    };
    for i in 0..60 {
        let angle = f64::from(i) * 0.4;
        let down = -0.05 - f64::from(i % 7) * 0.2;
        let direction = unit([angle.cos(), down, angle.sin()]);
        let hit = moment.ray([3.0, 14.0, -2.0], direction, 2_000.0).unwrap();
        assert!(!hit.from_below);
        let surface = moment.sample(hit.point).surface;
        assert!((surface - hit.point[1]).abs() < 5e-3, "{hit:?}");
        // Nothing before it.
        for part in 1..50 {
            let s = hit.distance * f64::from(part) / 51.0;
            let y = 14.0 + direction[1] * s;
            let over = moment
                .sample([3.0 + direction[0] * s, y, -2.0 + direction[2] * s])
                .surface;
            assert!(y > over - 0.02, "ray {i} missed a crest at {s}");
        }
    }
    let up = moment
        .ray([0.0, -20.0, 0.0], [0.0, 1.0, 0.0], 100.0)
        .unwrap();
    assert!(up.from_below);
    assert!(moment
        .ray([0.0, 20.0, 0.0], [0.0, 1.0, 0.0], 100.0)
        .is_none());
    assert!(moment
        .ray([0.0, 40.0, 0.0], [0.0, -1.0, 0.0], 5.0)
        .is_none());
}

#[test]
fn a_change_of_conditions_is_read_smoothly() {
    let mut state = SeaState::new(
        Sea {
            seed: 4,
            depth: 90.0,
        },
        SeaConditions::open_swell(),
    );
    let before = SeaWaves::new(&state);
    assert!(state.change(
        SeaConditions {
            level: 0.5,
            ..SeaConditions::rough_sea()
        },
        20.0,
        30.0,
    ));
    let after = SeaWaves::new(&state);
    let point = [30.0, 0.0, 12.0];
    let a = moment(&before, None, 20.0).sample(point);
    let b = moment(&after, None, 20.0).sample(point);
    assert!((a.surface - b.surface).abs() < 2e-3, "{a:?} {b:?}");
    // Along the change the surface moves at the speed it says it does.
    let step = 1.0 / 60.0;
    for i in 0..100 {
        let t = 30.0 + f64::from(i) * 0.31;
        let (a, b) = (moment(&after, None, t), moment(&after, None, t + step));
        let q = [30.0, 12.0];
        let rise = (b.motion(q).displacement[1] - a.motion(q).displacement[1]) / step;
        let said = 0.5 * (a.motion(q).velocity[1] + b.motion(q).velocity[1]);
        assert!((rise - said).abs() < 5e-3, "{rise} {said}");
    }
}

#[test]
fn a_bay_is_calm_and_its_beach_is_dry() {
    let waves = SeaWaves::new(&SeaState::new(
        Sea {
            seed: 4,
            depth: 40.0,
        },
        SeaConditions::rough_sea(),
    ));
    let coast = Arc::new(Coast::new(
        [0.0, 0.0],
        20.0,
        [21, 21],
        (0..441).map(|i| -40.0 + 2.2 * (i % 21) as f32).collect(),
        vec![0.9; 441],
    ));
    let open = moment(&waves, None, 33.0);
    let bay = moment(&waves, Some(coast), 33.0);
    let spread = |moment: &Moment, x: f64| {
        (0..200)
            .map(|i| {
                moment
                    .sample([x, 0.0, 20.0 + f64::from(i) * 1.8])
                    .surface
                    .powi(2)
            })
            .sum::<f64>()
            .sqrt()
    };
    assert!(spread(&bay, 200.0) < 0.3 * spread(&open, 200.0));
    let beach = bay.sample([399.0, 0.0, 200.0]);
    assert!(beach.depth < 0.0 && beach.bed.unwrap() > 3.0);
    let shallows = bay.sample([300.0, 0.0, 200.0]);
    assert!((shallows.depth - (shallows.surface - shallows.bed.unwrap())).abs() < 1e-9);
    // Off the map the sea is open again.
    let away = [-500.0, 0.0, 0.0];
    assert_eq!(bay.sample(away), open.sample(away));
    // A ray down onto the beach meets no water.
    assert!(bay
        .ray([399.0, 30.0, 200.0], [0.0, -1.0, 0.0], 100.0)
        .is_none());
    assert!(bay
        .ray([300.0, 30.0, 200.0], [0.0, -1.0, 0.0], 100.0)
        .is_some());
}

#[test]
fn outer_coast_and_clamp_edge_control_samples_and_rays_beyond_the_local_window() {
    use svc_ocean::CoastBeyond;
    let waves = SeaWaves::new(&SeaState::new(
        Sea {
            seed: 7,
            depth: 40.0,
        },
        SeaConditions::sheltered_bay(),
    ));
    // Local window [0, 100] x [-50, 50]: sea on x <= 50, inland (share = 0) on x > 50.
    let fine = Arc::new(Coast {
        share: (0..11 * 11)
            .map(|at| if at % 11 <= 5 { 1.0 } else { 0.0 })
            .collect(),
        ..Coast::new(
            [0.0, -50.0],
            10.0,
            [11, 11],
            (0..11 * 11)
                .map(|at| if at % 11 <= 5 { -15.0 } else { 10.0 })
                .collect(),
            vec![0.0; 11 * 11],
        )
    });
    // Coarse outer coast [-500, 1500] x [-500, 500] at 200 m: inland on 0 < x <= 700, bay at x >= 900.
    let outer = Arc::new(Coast {
        share: (0..11 * 6)
            .map(|at| {
                let x = -500.0 + (at % 11) as f64 * 200.0;
                if x > 0.0 && x <= 700.0 {
                    0.0
                } else {
                    1.0
                }
            })
            .collect(),
        ..Coast::new(
            [-500.0, -500.0],
            200.0,
            [11, 6],
            (0..11 * 6)
                .map(|at| {
                    let x = -500.0 + (at % 11) as f64 * 200.0;
                    if x > 0.0 && x <= 700.0 {
                        20.0
                    } else {
                        -12.0
                    }
                })
                .collect(),
            vec![0.0; 11 * 6],
        )
    });

    // Without outer coast, past the fine inland edge (x = 400) reverts to open sea.
    let fine_only = moment(&waves, Some(Arc::clone(&fine)), 20.0);
    let default_far = fine_only.sample([400.0, 0.0, 0.0]);
    assert!(default_far.depth > 30.0 && default_far.share == 1.0 && default_far.bed.is_none());
    assert!(fine_only
        .ray([400.0, 30.0, 0.0], [0.0, -1.0, 0.0], 100.0)
        .is_some());

    // With outer coast, x = 400 is inland (no water, no ray hit), while x = 1100 is a bay.
    let layered = moment(&waves, Some(Arc::clone(&fine)), 20.0).with_outer_coast(Some(outer));
    let inland = layered.sample([400.0, 0.0, 0.0]);
    assert_eq!(
        (inland.depth, inland.share, inland.bed),
        (0.0, 0.0, Some(20.0))
    );
    assert!(layered
        .ray([400.0, 30.0, 0.0], [0.0, -1.0, 0.0], 100.0)
        .is_none());

    let distant_bay = layered.sample([1100.0, 0.0, 0.0]);
    assert!(distant_bay.depth > 10.0 && distant_bay.share == 1.0 && distant_bay.bed == Some(-12.0));
    assert!(layered
        .ray([1100.0, 30.0, 0.0], [0.0, -1.0, 0.0], 100.0)
        .is_some());

    // With ClampEdge on fine alone, far inland stays dry and far seaward stays wet.
    let clamped = Arc::new(Coast {
        beyond: CoastBeyond::ClampEdge,
        ..(*fine).clone()
    });
    let clamped_moment = moment(&waves, Some(clamped), 20.0);
    let clamped_inland = clamped_moment.sample([50_000.0, 0.0, 0.0]);
    assert_eq!((clamped_inland.depth, clamped_inland.share), (0.0, 0.0));
    assert!(clamped_moment
        .ray([50_000.0, 30.0, 0.0], [0.0, -1.0, 0.0], 100.0)
        .is_none());
    assert!(clamped_moment
        .ray([-50_000.0, 30.0, 0.0], [0.0, -1.0, 0.0], 100.0)
        .is_some());
}

/// Across a fine-to-outer margin where a dry high-bed fine border meets a wet
/// shallow outer grid (and vice versa), `Sample` and `ray` agree with the
/// clamped water depth that `ocean.wgsl` blends and draws.
#[test]
fn mixed_dry_and_wet_fine_to_outer_margin_stays_consistent_for_samples_and_rays() {
    let calm = SeaConditions {
        level: 0.0,
        wind: [0.0, 0.0],
        fetch: 0.0,
        swell_height: 0.0,
        swell_period: 8.0,
        swell_direction: [1.0, 0.0],
        chop: 1.0,
    };
    let waves = SeaWaves::new(&SeaState::new(
        Sea {
            seed: 9,
            depth: 40.0,
        },
        calm,
    ));

    // Fine 8 m grid [-32, 0] x [-32, 0] whose border at x = 0 is dry land (bed +30, share 0),
    // over a fully covering outer grid [-100, 100]^2 that is shallow sea (bed -1, share 1).
    let dry_fine = Arc::new(Coast {
        share: vec![0.0; 25],
        ..Coast::new([-32.0, -32.0], 8.0, [5, 5], vec![30.0; 25], vec![0.0; 25])
    });
    let wet_outer = Arc::new(Coast {
        share: vec![1.0; 25],
        ..Coast::new(
            [-100.0, -100.0],
            50.0,
            [5, 5],
            vec![-1.0; 25],
            vec![0.0; 25],
        )
    });
    let dry_over_wet =
        moment(&waves, Some(Arc::clone(&dry_fine)), 10.0).with_outer_coast(Some(wet_outer));
    // 7.5 m beyond the 8 m fine grid -> fine weight = 1/16, outer weight = 15/16 = 0.9375.
    let sample = dry_over_wet.sample([7.5, -0.5, -16.0]);
    assert!((sample.depth - 0.9375).abs() < 1e-6, "{sample:?}");
    assert!((sample.share - 0.9375).abs() < 1e-6, "{sample:?}");
    assert!(sample.bed.is_none());
    let hit = dry_over_wet
        .ray([7.5, 10.0, -16.0], [0.0, -1.0, 0.0], 50.0)
        .expect("vertical ray hits sea across the wet side of the mixed margin");
    assert!((hit.distance - 10.0).abs() < 1e-3, "{hit:?}");

    // Reverse: wet shallow fine border (bed -1, share 1) over dry high-bed outer (bed +30, share 0),
    // 0.5 m past the 8 m fine grid -> fine weight = 15/16 = 0.9375.
    let wet_fine = Arc::new(Coast {
        share: vec![1.0; 25],
        ..Coast::new([-32.0, -32.0], 8.0, [5, 5], vec![-1.0; 25], vec![0.0; 25])
    });
    let dry_outer = Arc::new(Coast {
        share: vec![0.0; 25],
        ..Coast::new(
            [-100.0, -100.0],
            50.0,
            [5, 5],
            vec![30.0; 25],
            vec![0.0; 25],
        )
    });
    let wet_over_dry = moment(&waves, Some(wet_fine), 10.0).with_outer_coast(Some(dry_outer));
    let sample = wet_over_dry.sample([0.5, -0.5, -16.0]);
    assert!((sample.depth - 0.9375).abs() < 1e-6, "{sample:?}");
    assert!((sample.share - 0.9375).abs() < 1e-6, "{sample:?}");
    assert!(sample.bed.is_none());
    let hit = wet_over_dry
        .ray([0.5, 10.0, -16.0], [0.0, -1.0, 0.0], 50.0)
        .expect("vertical ray hits sea on the wet side of a wet-over-dry margin");
    assert!((hit.distance - 10.0).abs() < 1e-3, "{hit:?}");
}
