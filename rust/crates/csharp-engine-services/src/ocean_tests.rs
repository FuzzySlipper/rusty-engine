use super::*;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};
use crate::operation_diagnostics::{empty_receipt, receipt_codes};
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use svc_ocean::{direct, SeaTable, BANDS, SHARED_REACH};

#[path = "ocean_float_tests.rs"]
mod float;

const STEP_HZ: u32 = 60;

pub(crate) fn services() -> EngineServiceSet {
    EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set")
}

pub(crate) fn binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

pub(crate) fn update(step: u64, steps: u32) -> NativeProductUpdateFacts {
    NativeProductUpdateFacts {
        lifecycle_state: NativeProductLifecycleState::Running,
        generation: 1,
        control_revision: 1,
        observed_host_time_nanoseconds: step * 1_000_000,
        simulation_step: step,
        fixed_step_hz: STEP_HZ,
        admitted_step_count: steps,
        dropped_step_count: 0,
        fixed_delta_seconds: 1.0 / f64::from(STEP_HZ),
        gameplay_time_selected: false,
        gameplay_rate: 1.0,
        gameplay_advance_remaining_steps: 0,
        host_elapsed_seconds: 0.0,
    }
}

const DEPTH: f32 = 60.0;
const SEED: u64 = 7;

pub(crate) fn create_request(conditions: NativeOceanConditions) -> NativeOceanCreateRequest {
    NativeOceanCreateRequest {
        seed: SEED,
        depth: DEPTH,
        conditions,
        start_seconds: 1_000.0,
        session: NativeOptionalSpatialSession::default(),
        anchor: NativeWorldOriginGlobalPosition::default(),
        origin: NativeVec3 {
            x: 100.0,
            y: 5.0,
            z: -40.0,
        },
    }
}

struct Sailing {
    services: EngineServiceSet,
    ocean: NativeOceanHandle,
    step: u64,
}

impl Sailing {
    fn new(conditions: NativeOceanConditions) -> Self {
        let mut services = services();
        services.begin_call(binding());
        let api = services.api().ocean;
        let mut ocean = NativeOceanHandle::default();
        let request = create_request(conditions);
        assert_eq!(
            unsafe { (api.create)(api.context, &request, &mut ocean, std::ptr::null_mut()) },
            ABI_OK
        );
        services.finish_call().expect("create call");
        Self {
            services,
            ocean,
            step: 0,
        }
    }

    /// An update that admits `steps`, with `act` as the product.
    fn update<T>(&mut self, steps: u32, act: impl FnOnce(&NativeOceanApi) -> T) -> T {
        self.step += u64::from(steps);
        self.services
            .begin_update_call(binding(), update(self.step, steps));
        let api = self.services.api().ocean;
        let result = act(&api);
        self.services.finish_call().expect("update");
        result
    }

    fn read(&mut self) -> NativeOceanReadout {
        let ocean = self.ocean;
        self.update(0, |api| read(api, ocean))
    }
}

fn read(api: &NativeOceanApi, ocean: NativeOceanHandle) -> NativeOceanReadout {
    let mut readout = NativeOceanReadout::default();
    assert_eq!(
        unsafe { (api.read)(api.context, ocean, &mut readout, std::ptr::null_mut()) },
        ABI_OK
    );
    readout
}

fn sample(
    api: &NativeOceanApi,
    ocean: NativeOceanHandle,
    points: &[NativeVec3],
    ahead: f32,
) -> Vec<NativeOceanSample> {
    let request = NativeOceanSampleRequest {
        ocean,
        points: points.as_ptr(),
        points_len: points.len(),
        ahead,
    };
    let mut result = NativeOceanSamplesResult {
        samples: std::ptr::null(),
        samples_len: 0,
    };
    assert_eq!(
        unsafe { (api.sample)(api.context, &request, &mut result, std::ptr::null_mut()) },
        ABI_OK
    );
    unsafe { std::slice::from_raw_parts(result.samples, result.samples_len) }.to_vec()
}

const POINTS: [NativeVec3; 3] = [
    NativeVec3 {
        x: 100.0,
        y: 0.0,
        z: -40.0,
    },
    NativeVec3 {
        x: 163.0,
        y: 30.0,
        z: 11.0,
    },
    NativeVec3 {
        x: -250.0,
        y: 5.0,
        z: 90.0,
    },
];

/// The water a sample reports is the sum of the ocean's waves at the time the
/// call commits, over the resting place that water came from.
#[test]
fn samples_are_of_the_time_a_call_commits() {
    let conditions = preset(NativeOceanPreset::RoughSea);
    let mut sailing = Sailing::new(conditions);
    let ocean = sailing.ocean;
    let sea = Sea {
        seed: SEED,
        depth: f64::from(DEPTH),
    };
    let table = SeaTable::new(sea, &SeaConditions::rough_sea(), 128);
    let mut time = 1_000.0;
    for steps in [1, 1, 3, 0, 40, 1] {
        time += f64::from(steps) / f64::from(STEP_HZ);
        let (samples, later) = sailing.update(steps, |api| {
            (
                sample(api, ocean, &POINTS, 0.0),
                sample(api, ocean, &POINTS, 2.5),
            )
        });
        for (samples, time) in [(samples, time), (later, time + 2.5)] {
            for (sample, point) in samples.iter().zip(POINTS) {
                assert!((sample.time - time).abs() < 1e-9);
                let water = direct_surface(&table, point, time);
                assert!(
                    (f64::from(sample.surface) - water).abs() < 0.06,
                    "{} against {water}",
                    sample.surface
                );
                assert_eq!(sample.submerged, point.y < sample.surface);
                assert!(sample.wet && !sample.bed_known && sample.residual < 1e-3);
                assert!((sample.surface - sample.bed - sample.depth).abs() < 1e-3);
            }
        }
    }
}

/// The surface over a scene point from the direct sum, by plain fixed-point
/// steps to the water that stands there.
fn direct_surface(table: &SeaTable, point: NativeVec3, time: f64) -> f64 {
    let place = [f64::from(point.x) - 100.0, f64::from(point.z) + 40.0];
    let mut rest = place;
    let mut surface = 0.0;
    for _ in 0..40 {
        let motion = direct::motion(
            table,
            0..BANDS,
            f64::from(DEPTH),
            1.0,
            SHARED_REACH,
            rest,
            time,
        );
        rest = [
            place[0] - motion.displacement[0],
            place[1] - motion.displacement[2],
        ];
        surface = motion.displacement[1] + 5.0;
    }
    surface
}

#[test]
fn a_held_world_holds_the_sea_and_a_stepped_one_does_not_wait() {
    let mut sailing = Sailing::new(preset(NativeOceanPreset::OpenSwell));
    let ocean = sailing.ocean;
    let before = sailing.update(5, |api| sample(api, ocean, &POINTS, 0.0));
    let held = sailing.update(0, |api| sample(api, ocean, &POINTS, 0.0));
    assert_eq!(before[1].surface, held[1].surface);
    let waited = sailing.read().waited_keyframes;
    for _ in 0..180 {
        sailing.services.wait_for_ocean_keyframes();
        sailing.update(1, |api| sample(api, ocean, &POINTS, 0.0));
    }
    let readout = sailing.read();
    assert_eq!(readout.waited_keyframes, waited);
    assert!(readout.keyframes > 20 && readout.keyframe_microseconds > 0);
    // Waves and at most a second of keyframes, not every one evaluated.
    assert!(
        readout.resident_bytes < 16 << 20,
        "{}",
        readout.resident_bytes
    );
}

#[test]
fn conditions_change_over_their_time_and_the_waves_stay_in_step() {
    let mut sailing = Sailing::new(preset(NativeOceanPreset::ShelteredBay));
    let ocean = sailing.ocean;
    let calm = sailing.read();
    assert!(calm.significant_height < 0.6 && calm.change == 1.0 && calm.revision == 0);
    let storm = NativeOceanConditions {
        level: 1.0,
        ..preset(NativeOceanPreset::RoughSea)
    };
    let (before, after) = sailing.update(1, |api| {
        let before = sample(api, ocean, &POINTS, 0.0);
        let mut readout = NativeOceanReadout::default();
        let request = NativeOceanConditionsRequest {
            ocean,
            conditions: storm,
            seconds: 10.0,
        };
        let status = unsafe {
            (api.set_conditions)(api.context, request, &mut readout, std::ptr::null_mut())
        };
        assert_eq!((status, readout.revision, readout.change), (ABI_OK, 1, 0.0));
        (before, sample(api, ocean, &POINTS, 0.0))
    });
    for (before, after) in before.iter().zip(&after) {
        assert!((before.surface - after.surface).abs() < 1e-3);
    }
    let mut last = after[0].surface;
    // It begins past the keyframes the worker had at hand, so it ends up to
    // 0.65 s later.
    for _ in 0..325 {
        let now = sailing.update(2, |api| sample(api, ocean, &POINTS, 0.0))[0];
        // No faster than its own velocity and slope allow, and no jump.
        assert!((now.surface - last).abs() < 0.35, "{} {last}", now.surface);
        last = now.surface;
    }
    let readout = sailing.read();
    assert_eq!((readout.change, readout.level), (1.0, 6.0));
    assert!(readout.significant_height > 5.0);
}

/// Weather that turns while a game runs costs no step the making of the new
/// waves, given a worker that is done with one call's keyframes by the next,
/// which has a head start on them. The sea it hands over has no seam in it.
#[test]
fn a_running_sea_changes_without_a_wait_or_a_seam() {
    let mut sailing = Sailing::new(preset(NativeOceanPreset::ShelteredBay));
    let ocean = sailing.ocean;
    let mut step = |ask: Option<NativeOceanPreset>| {
        sailing.services.wait_for_ocean_keyframes();
        sailing.update(1, |api| {
            if let Some(ask) = ask {
                let request = NativeOceanConditionsRequest {
                    ocean,
                    conditions: preset(ask),
                    seconds: 4.0,
                };
                let mut readout = NativeOceanReadout::default();
                let status = unsafe {
                    (api.set_conditions)(api.context, request, &mut readout, std::ptr::null_mut())
                };
                assert_eq!(status, ABI_OK);
            }
            (read(api, ocean), sample(api, ocean, &POINTS[1..2], 0.0)[0])
        })
    };
    let mut last = (0..60).map(|_| step(None)).last().expect("a start");
    let waited = last.0.waited_keyframes;
    // Calls read the first of the new waves two keyframes before they show.
    let head_start = 0.25 + 2.0 * svc_ocean::waves::KEYFRAME_SECONDS;
    let mut asked = 0;
    for at in 0..240 {
        let now = step(match at {
            0 => Some(NativeOceanPreset::RoughSea),
            100 => Some(NativeOceanPreset::OpenSwell),
            _ => None,
        });
        if matches!(at, 0 | 100) {
            asked = at;
        }
        assert!(
            now.0.change == 0.0 || f64::from(at - asked) >= head_start * f64::from(STEP_HZ),
            "the change asked for at step {asked} shows at {at}"
        );
        // The surface at a place moves as its water does and no faster.
        let speed = (now.1.surface - last.1.surface) * 60.0;
        let way = |sample: &NativeOceanSample| {
            let [along, up] = [sample.normal, sample.velocity].map(|v| [v.x, v.y, v.z]);
            (0..3).map(|axis| along[axis] * up[axis]).sum::<f32>() / along[1]
        };
        let expected = 0.5 * (way(&now.1) + way(&last.1));
        assert!(
            (speed - expected).abs() < 0.1,
            "step {at}: {speed}, not {expected}"
        );
        last = now;
    }
    assert_eq!((last.0.waited_keyframes, last.0.revision), (waited, 2));
}

/// A product whose weather drifts asks for another sea at every step: the
/// sea follows without a jump, and comes to the last one asked for.
#[test]
fn conditions_asked_for_at_every_step_are_followed_without_a_jump() {
    let mut sailing = Sailing::new(preset(NativeOceanPreset::ShelteredBay));
    let ocean = sailing.ocean;
    let steps = 240u16;
    let mut last = sailing.read().level;
    let mut follow = |step: u16| {
        let readout = sailing.update(1, |api| {
            if step < steps {
                let conditions = NativeOceanConditions {
                    level: 2.0 * f32::from(step + 1) / f32::from(steps),
                    ..preset(NativeOceanPreset::ShelteredBay)
                };
                let request = NativeOceanConditionsRequest {
                    ocean,
                    conditions,
                    seconds: 1.0,
                };
                let mut readout = NativeOceanReadout::default();
                let status = unsafe {
                    (api.set_conditions)(api.context, request, &mut readout, std::ptr::null_mut())
                };
                assert_eq!(status, ABI_OK);
            }
            read(api, ocean)
        });
        // The fastest a second's change of 2 m rises in a step.
        let rise = readout.level - last;
        assert!((-1e-4..0.051).contains(&rise), "step {step}: {rise}");
        last = readout.level;
        readout
    };
    let mut readout = follow(0);
    for step in 1..steps {
        readout = follow(step);
    }
    // It keeps up to within the three seconds a change, the next and their
    // start take.
    assert!(readout.level > 5.0 + 0.5, "{}", readout.level);
    for step in steps..steps + 180 {
        readout = follow(step);
    }
    assert_eq!((readout.change, readout.level), (1.0, 7.0));
}

#[test]
fn a_coast_gives_the_bed_and_dry_land() {
    let mut sailing = Sailing::new(preset(NativeOceanPreset::RoughSea));
    let ocean = sailing.ocean;
    // A beach rising along x, from 60 m deep to 4 m above the anchor.
    let (width, length) = (33u32, 5u32);
    let bed: Vec<f32> = (0..width * length)
        .map(|i| -60.0 + 2.0 * (i % width) as f32)
        .collect();
    let request = NativeOceanCoastRequest {
        ocean,
        corner: NativeVec2 { x: 0.0, y: -40.0 },
        spacing: 20.0,
        width,
        length,
        bed: bed.as_ptr(),
        bed_len: bed.len(),
        shelter: std::ptr::null(),
        shelter_len: 0,
        share: std::ptr::null(),
        share_len: 0,
        beyond: NativeOceanCoastBeyond::OpenSea,
    };
    let places = [
        NativeVec3 {
            x: 100.0 + 638.0,
            y: 9.5,
            z: -40.0,
        },
        NativeVec3 {
            x: 100.0 + 300.0,
            y: -10.0,
            z: -40.0,
        },
    ];
    let samples = sailing.update(1, |api| {
        let mut readout = NativeOceanReadout::default();
        let status =
            unsafe { (api.set_coast)(api.context, &request, &mut readout, std::ptr::null_mut()) };
        assert_eq!(status, ABI_OK);
        sample(api, ocean, &places, 0.0)
    });
    let [land, water] = samples[..] else {
        panic!("two samples")
    };
    assert!(!land.wet && !land.submerged && land.bed_known && land.depth == 0.0);
    assert!((land.bed - 8.8).abs() < 0.1, "{land:?}");
    assert!(water.wet && water.submerged && (water.bed - (5.0 - 30.0)).abs() < 0.01);

    // A ray down onto the sand meets no water; beside it one does.
    let ray = |api: &NativeOceanApi, x: f32| {
        let mut hit = NativeOceanRayHit::default();
        let request = NativeOceanRayRequest {
            ocean,
            origin: NativeVec3 {
                x,
                y: 50.0,
                z: -40.0,
            },
            direction: NativeVec3 {
                x: 0.0,
                y: -2.0,
                z: 0.0,
            },
            distance: 100.0,
            ahead: 0.0,
        };
        let status =
            unsafe { (api.cast_ray)(api.context, request, &mut hit, std::ptr::null_mut()) };
        assert_eq!(status, ABI_OK);
        hit
    };
    let (land, water) = sailing.update(0, |api| (ray(api, 738.0), ray(api, 400.0)));
    assert!(!land.hit && water.hit && !water.from_below);
    assert!((water.distance - (50.0 - water.point.y)).abs() < 1e-3);
}

#[test]
fn the_sea_has_no_water_where_a_lake_does() {
    let mut sailing = Sailing::new(preset(NativeOceanPreset::RoughSea));
    let ocean = sailing.ocean;
    // A bed 20 m under the anchor whose far end is a lake's.
    let (width, length) = (9u32, 3u32);
    let bed = vec![-20.0f32; (width * length) as usize];
    let share: Vec<f32> = (0..width * length)
        .map(|i| [1.0, 0.5, 0.0][(i % width / 3) as usize])
        .collect();
    let request = NativeOceanCoastRequest {
        ocean,
        corner: NativeVec2 { x: 0.0, y: -40.0 },
        spacing: 40.0,
        width,
        length,
        bed: bed.as_ptr(),
        bed_len: bed.len(),
        shelter: std::ptr::null(),
        shelter_len: 0,
        share: share.as_ptr(),
        share_len: share.len(),
        beyond: NativeOceanCoastBeyond::OpenSea,
    };
    let at = |x: f32| NativeVec3 {
        x: 100.0 + x,
        y: -10.0,
        z: -40.0,
    };
    let samples = sailing.update(1, |api| {
        let mut readout = NativeOceanReadout::default();
        let status =
            unsafe { (api.set_coast)(api.context, &request, &mut readout, std::ptr::null_mut()) };
        assert_eq!(status, ABI_OK);
        sample(api, ocean, &[at(40.0), at(160.0), at(280.0)], 0.0)
    });
    let [sea, mouth, lake] = samples[..] else {
        panic!("three samples")
    };
    assert!(sea.wet && sea.submerged && sea.share == 1.0);
    assert!(mouth.wet && mouth.share == 0.5);
    assert!(!lake.wet && !lake.submerged && lake.share == 0.0 && lake.depth == 0.0);
    // Its waves die out toward the lake, which meets it at the mean level.
    assert!((lake.surface - 5.0).abs() < 1.0e-3, "{lake:?}");
    assert!([sea, mouth, lake]
        .iter()
        .all(|water| (water.bed + 15.0).abs() < 1.0e-3));
}

#[test]
fn a_nan_is_refused_and_other_values_are_brought_in() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api().ocean;
    let mut ocean = NativeOceanHandle::default();
    let mut receipt = empty_receipt();
    let request = create_request(NativeOceanConditions {
        fetch: f32::NAN,
        ..preset(NativeOceanPreset::OpenSwell)
    });
    let status = unsafe { (api.create)(api.context, &request, &mut ocean, &mut receipt) };
    assert_ne!(status, ABI_OK);
    assert_eq!(receipt_codes(&receipt), ["CSHARP_OCEAN"]);
    let request = NativeOceanCreateRequest {
        depth: 0.0,
        ..create_request(NativeOceanConditions {
            fetch: -1.0,
            chop: -1.0,
            swell_period: 0.0,
            ..preset(NativeOceanPreset::OpenSwell)
        })
    };
    let status = unsafe { (api.create)(api.context, &request, &mut ocean, &mut receipt) };
    assert_eq!(status, ABI_OK);
    for water in sample(&api, ocean, &POINTS, 0.0) {
        assert!(water.surface.is_finite() && water.velocity.x.is_finite());
    }
    assert_eq!(
        unsafe { (api.destroy)(api.context, ocean, std::ptr::null_mut()) },
        ABI_OK
    );
    services.finish_call().expect("call");
}

#[test]
fn outer_coast_and_clamp_edge_control_samples_and_rays_via_abi() {
    let mut sailing = Sailing::new(preset(NativeOceanPreset::ShelteredBay));
    let ocean = sailing.ocean;
    // Fine local coast [0, 100] x [-50, 50]: sea on x <= 50, inland (share = 0) on x > 50.
    let fine_bed: Vec<f32> = (0..11 * 11)
        .map(|i| if i % 11 <= 5 { -15.0 } else { 10.0 })
        .collect();
    let fine_share: Vec<f32> = (0..11 * 11)
        .map(|i| if i % 11 <= 5 { 1.0 } else { 0.0 })
        .collect();
    let fine_req = NativeOceanCoastRequest {
        ocean,
        corner: NativeVec2 { x: 0.0, y: -50.0 },
        spacing: 10.0,
        width: 11,
        length: 11,
        bed: fine_bed.as_ptr(),
        bed_len: fine_bed.len(),
        shelter: std::ptr::null(),
        shelter_len: 0,
        share: fine_share.as_ptr(),
        share_len: fine_share.len(),
        beyond: NativeOceanCoastBeyond::OpenSea,
    };
    // Coarse outer coast [-500, 1500] x [-500, 500]: inland on 0 < x <= 700, bay at x >= 900.
    let outer_bed: Vec<f32> = (0..11 * 6)
        .map(|i| {
            let x = -500.0 + (i % 11) as f32 * 200.0;
            if x > 0.0 && x <= 700.0 {
                20.0
            } else {
                -12.0
            }
        })
        .collect();
    let outer_share: Vec<f32> = (0..11 * 6)
        .map(|i| {
            let x = -500.0 + (i % 11) as f32 * 200.0;
            if x > 0.0 && x <= 700.0 {
                0.0
            } else {
                1.0
            }
        })
        .collect();
    let outer_req = NativeOceanCoastRequest {
        ocean,
        corner: NativeVec2 {
            x: -500.0,
            y: -500.0,
        },
        spacing: 200.0,
        width: 11,
        length: 6,
        bed: outer_bed.as_ptr(),
        bed_len: outer_bed.len(),
        shelter: std::ptr::null(),
        shelter_len: 0,
        share: outer_share.as_ptr(),
        share_len: outer_share.len(),
        beyond: NativeOceanCoastBeyond::OpenSea,
    };
    let at = |x: f32| NativeVec3 {
        x: 100.0 + x,
        y: 4.0,
        z: -40.0,
    };
    let ray_down = |api: &NativeOceanApi, x: f32| {
        let mut hit = NativeOceanRayHit::default();
        let req = NativeOceanRayRequest {
            ocean,
            origin: NativeVec3 {
                x: 100.0 + x,
                y: 50.0,
                z: -40.0,
            },
            direction: NativeVec3 {
                x: 0.0,
                y: -1.0,
                z: 0.0,
            },
            distance: 100.0,
            ahead: 0.0,
        };
        assert_eq!(
            unsafe { (api.cast_ray)(api.context, req, &mut hit, std::ptr::null_mut()) },
            ABI_OK
        );
        hit.hit
    };

    let (before_bytes, with_outer_bytes, samples, hits) = sailing.update(1, |api| {
        let mut r_fine = NativeOceanReadout::default();
        let mut r_outer = NativeOceanReadout::default();
        assert_eq!(
            unsafe { (api.set_coast)(api.context, &fine_req, &mut r_fine, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.set_outer_coast)(api.context, &outer_req, &mut r_outer, std::ptr::null_mut())
            },
            ABI_OK
        );
        let samples = sample(api, ocean, &[at(400.0), at(1100.0), at(2500.0)], 0.0);
        let hits = [ray_down(api, 400.0), ray_down(api, 1100.0)];
        (r_fine.resident_bytes, r_outer.resident_bytes, samples, hits)
    });
    let expected_outer_bytes = (4 * outer_bed.len() * std::mem::size_of::<f32>()) as u64;
    assert_eq!(with_outer_bytes - before_bytes, expected_outer_bytes);
    let [inland, bay, beyond] = samples[..] else {
        panic!("three samples")
    };
    assert!(!inland.wet && inland.depth == 0.0 && inland.share == 0.0 && inland.bed_known);
    assert!(bay.wet && bay.share == 1.0 && bay.bed_known);
    assert!(beyond.wet && beyond.share == 1.0 && !beyond.bed_known);
    assert_eq!(hits, [false, true]);

    // Clear outer coast and switch fine coast to ClampEdge.
    let (before_clear_bytes, cleared_bytes, clamped_samples, clamped_hits) =
        sailing.update(1, |api| {
            let before_clear = read(api, ocean).resident_bytes;
            let clear = NativeOceanCoastRequest {
                width: 0,
                length: 0,
                bed: std::ptr::null(),
                bed_len: 0,
                share: std::ptr::null(),
                share_len: 0,
                ..outer_req
            };
            let mut r_clear = NativeOceanReadout::default();
            assert_eq!(
                unsafe {
                    (api.set_outer_coast)(api.context, &clear, &mut r_clear, std::ptr::null_mut())
                },
                ABI_OK
            );
            let clamped_req = NativeOceanCoastRequest {
                beyond: NativeOceanCoastBeyond::ClampEdge,
                ..fine_req
            };
            let mut r_clamp = NativeOceanReadout::default();
            assert_eq!(
                unsafe {
                    (api.set_coast)(
                        api.context,
                        &clamped_req,
                        &mut r_clamp,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            let samples = sample(api, ocean, &[at(5000.0), at(-5000.0)], 0.0);
            let hits = [ray_down(api, 5000.0), ray_down(api, -5000.0)];
            (before_clear, r_clear.resident_bytes, samples, hits)
        });
    assert_eq!(before_clear_bytes - cleared_bytes, expected_outer_bytes);
    assert!(!clamped_samples[0].wet && clamped_samples[0].share == 0.0);
    assert!(clamped_samples[1].wet && clamped_samples[1].share == 1.0);
    assert_eq!(clamped_hits, [false, true]);

    // Mixed fine-to-outer margin: dry high-bed fine border (+30, share 0) over wet shallow outer
    // (-1, share 1) at 7.5 m beyond an 8 m fine grid (fine weight 1/16, outer weight 15/16).
    let calm_conditions = NativeOceanConditions {
        level: 0.0,
        wind: NativeVec2 { x: 0.0, y: 0.0 },
        fetch: 0.0,
        swell_height: 0.0,
        swell_period: 8.0,
        swell_direction: NativeVec2 { x: 1.0, y: 0.0 },
        chop: 1.0,
    };
    let dry_fine_bed = [30.0f32; 25];
    let dry_fine_share = [0.0f32; 25];
    let wet_outer_bed = [-1.0f32; 25];
    let wet_outer_share = [1.0f32; 25];
    let dry_fine_req = NativeOceanCoastRequest {
        ocean,
        corner: NativeVec2 { x: -32.0, y: -32.0 },
        spacing: 8.0,
        width: 5,
        length: 5,
        bed: dry_fine_bed.as_ptr(),
        bed_len: dry_fine_bed.len(),
        shelter: std::ptr::null(),
        shelter_len: 0,
        share: dry_fine_share.as_ptr(),
        share_len: dry_fine_share.len(),
        beyond: NativeOceanCoastBeyond::OpenSea,
    };
    let wet_outer_req = NativeOceanCoastRequest {
        ocean,
        corner: NativeVec2 {
            x: -100.0,
            y: -100.0,
        },
        spacing: 50.0,
        width: 5,
        length: 5,
        bed: wet_outer_bed.as_ptr(),
        bed_len: wet_outer_bed.len(),
        shelter: std::ptr::null(),
        shelter_len: 0,
        share: wet_outer_share.as_ptr(),
        share_len: wet_outer_share.len(),
        beyond: NativeOceanCoastBeyond::OpenSea,
    };
    let (mixed_sample, mixed_hit) = sailing.update(1, |api| {
        let mut readout = NativeOceanReadout::default();
        let cond_req = NativeOceanConditionsRequest {
            ocean,
            conditions: calm_conditions,
            seconds: 0.0,
        };
        assert_eq!(
            unsafe {
                (api.set_conditions)(api.context, cond_req, &mut readout, std::ptr::null_mut())
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.set_coast)(
                    api.context,
                    &dry_fine_req,
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.set_outer_coast)(
                    api.context,
                    &wet_outer_req,
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let point = NativeVec3 {
            x: 100.0 + 7.5,
            y: 5.0 - 0.5,
            z: -40.0 - 16.0,
        };
        let s = sample(api, ocean, &[point], 0.0)[0];
        let mut hit = NativeOceanRayHit::default();
        let ray_req = NativeOceanRayRequest {
            ocean,
            origin: NativeVec3 {
                x: 100.0 + 7.5,
                y: 5.0 + 10.0,
                z: -40.0 - 16.0,
            },
            direction: NativeVec3 {
                x: 0.0,
                y: -1.0,
                z: 0.0,
            },
            distance: 50.0,
            ahead: 0.0,
        };
        assert_eq!(
            unsafe { (api.cast_ray)(api.context, ray_req, &mut hit, std::ptr::null_mut()) },
            ABI_OK
        );
        (s, hit.hit)
    });
    assert!(
        mixed_sample.wet
            && mixed_sample.submerged
            && !mixed_sample.bed_known
            && (mixed_sample.depth - 0.9375).abs() < 1e-4
            && (mixed_sample.share - 0.9375).abs() < 1e-4,
        "{mixed_sample:?}"
    );
    assert!(mixed_hit, "vertical ray hits sea across the mixed margin");
}
