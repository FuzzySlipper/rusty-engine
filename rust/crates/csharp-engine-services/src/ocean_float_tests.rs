//! Bodies on the ocean through the service table a product calls: a vessel's
//! draft, its time, a moved world origin, waters that overlap, and a hold.

use std::sync::Arc;

use engine_spatial::{
    DynamicsBodyId, DynamicsBodyInput, DynamicsFluid, DynamicsHull, DynamicsHullCell,
    DynamicsHullDrag, DynamicsShape, DynamicsSolver, DynamicsWave, DynamicsWaves,
};
use svc_ocean::{
    reference, surface::first_keyframe, waves::Workspace, Keyframe, Moment, SeaConditions,
    SeaState, SeaWaves,
};

use super::*;

const SEA: f32 = 1025.0;
const STEP: f32 = 1.0 / STEP_HZ as f32;
/// Half the vessel's beam, depth and length: 8 m by 4 m by 30 m.
const HALF: [f32; 3] = [4.0, 2.0, 15.0];
const DRAFT: f32 = 1.5;
/// The object the vessel is drawn as.
const DRAWN: u64 = 7;

fn vec3(x: f32, y: f32, z: f32) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

const UNTURNED: NativeQuat = NativeQuat {
    x: 0.0,
    y: 0.0,
    z: 0.0,
    w: 1.0,
};

/// The vessel's box cut in two across and `along` times along.
fn cells(along: usize) -> Vec<NativeDynamicsHullCell> {
    let half = HALF[2] / along as f32;
    (0..2 * along)
        .map(|index| NativeDynamicsHullCell {
            center: vec3(
                if index % 2 == 0 { -2.0 } else { 2.0 },
                0.0,
                half * (2 * (index / 2) + 1) as f32 - HALF[2],
            ),
            half_extents: vec3(2.0, HALF[1], half),
            rotation: UNTURNED,
        })
        .collect()
}

/// A 30 m vessel on an open swell, in a scene whose origin can move.
struct Voyage {
    sea: Sailing,
    session: NativeSpatialSessionHandle,
    world: NativeDynamicsWorldHandle,
    vessel: NativeDynamicsBodyHandle,
    fleet: Vec<NativeDynamicsBodyHandle>,
}

impl Voyage {
    fn new() -> Self {
        let mut services = services();
        services.begin_call(binding());
        let api = services.api();
        let mut session = NativeSpatialSessionHandle::default();
        let config = NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 16,
            voxel_surface_mode: Default::default(),
        };
        let mut ocean = NativeOceanHandle::default();
        let mut world = NativeDynamicsWorldHandle::default();
        unsafe {
            assert_eq!(
                (api.spatial.create_session)(
                    api.spatial.context,
                    config,
                    &mut session,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
            let request = NativeOceanCreateRequest {
                session: NativeOptionalSpatialSession { session },
                ..create_request(preset(NativeOceanPreset::OpenSwell))
            };
            assert_eq!(
                (api.ocean.create)(
                    api.ocean.context,
                    &request,
                    &mut ocean,
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            assert_eq!(
                (api.dynamics.create_world)(
                    api.dynamics.context,
                    NativeDynamicsWorldConfig {
                        gravity: vec3(0.0, -9.81, 0.0),
                    },
                    &mut world,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
        }
        services.finish_call().expect("made");
        let mut voyage = Self {
            sea: Sailing {
                services,
                ocean,
                step: 0,
            },
            session,
            world,
            vessel: NativeDynamicsBodyHandle::default(),
            fleet: Vec::new(),
        };
        voyage.vessel = voyage.launch(0.0, &cells(8));
        voyage.set_water(&[]);
        voyage
    }

    /// Puts another vessel at its draft `x` metres off, floating by `cells`.
    fn launch(&mut self, x: f32, cells: &[NativeDynamicsHullCell]) -> NativeDynamicsBodyHandle {
        let request = NativeDynamicsCreateBodyRequest {
            world: self.world,
            body: NativeDynamicsBodyConfig {
                transform: NativeTransform {
                    translation: vec3(x, HALF[1] - DRAFT, 0.0),
                    rotation: UNTURNED,
                    scale: vec3(1.0, 1.0, 1.0),
                },
                half_extents: vec3(HALF[0], HALF[1], HALF[2]),
                properties: properties(SEA * 4.0 * HALF[0] * HALF[2] * DRAFT),
            },
        };
        let vessel = self.call(0, |api| {
            let dynamics = &api.dynamics;
            let mut vessel = NativeDynamicsBodyHandle::default();
            let status = unsafe {
                (dynamics.create_body)(
                    dynamics.context,
                    &request,
                    &mut vessel,
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(status, ABI_OK);
            let hull = set_hull(dynamics, vessel, cells).expect("a hull");
            assert_eq!(hull.cells as usize, cells.len());
            assert!((hull.volume - 960.0).abs() < 0.01);
            vessel
        });
        self.fleet.push(vessel);
        vessel
    }

    fn set_water(&mut self, planes: &[NativeDynamicsWaterPlane]) {
        let oceans = [NativeDynamicsOceanEntry {
            ocean: self.sea.ocean,
            density: SEA,
            linear_drag: 0.0,
            angular_drag: 0.0,
        }];
        let bodies: Vec<_> = (self.fleet.iter())
            .map(|body| NativeDynamicsBodyReference { value: body.value })
            .collect();
        let request = NativeDynamicsWaterRequest {
            world: self.world,
            planes: planes.as_ptr(),
            planes_len: planes.len(),
            fields: std::ptr::null(),
            fields_len: 0,
            oceans: oceans.as_ptr(),
            oceans_len: oceans.len(),
            places: std::ptr::null(),
            places_len: 0,
            all_bodies: false,
            bodies: bodies.as_ptr(),
            bodies_len: bodies.len(),
        };
        let mut receipt = NativeDynamicsWaterReceipt::default();
        self.call(0, |api| {
            let dynamics = &api.dynamics;
            assert_eq!(
                unsafe {
                    (dynamics.set_water)(
                        dynamics.context,
                        &request,
                        &mut receipt,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
        });
        assert_eq!(
            (receipt.oceans, receipt.bodies as usize),
            (1, self.fleet.len())
        );
    }

    /// An update that admits `steps`, with `act` as the product.
    fn call<T>(&mut self, steps: u32, act: impl FnOnce(&NativeEngineApi) -> T) -> T {
        self.sea.step += u64::from(steps);
        self.sea
            .services
            .begin_update_call(binding(), update(self.sea.step, steps));
        let api = self.sea.services.api();
        let result = act(&api);
        self.sea.services.finish_call().expect("update");
        result
    }

    /// An update that admits `admitted` steps and steps the world `steps`.
    /// Returns the vessel after them and how far ahead its water is.
    fn sail(&mut self, admitted: u32, steps: u32) -> (NativeDynamicsReadout, f32) {
        let (world, body) = (self.world, self.vessel);
        self.call(admitted, |api| {
            let dynamics = &api.dynamics;
            let request = NativeDynamicsStepRequest {
                world,
                step_seconds: STEP,
                steps,
                actions: std::ptr::null(),
                actions_len: 0,
            };
            let mut stepped = NativeDynamicsStepReceipt::default();
            let mut readout = NativeDynamicsReadout::default();
            unsafe {
                assert_eq!(
                    (dynamics.step)(
                        dynamics.context,
                        &request,
                        &mut stepped,
                        std::ptr::null_mut()
                    ),
                    ABI_OK
                );
                assert_eq!(
                    (dynamics.read)(
                        dynamics.context,
                        NativeDynamicsReadRequest { body },
                        &mut readout,
                        std::ptr::null_mut(),
                    ),
                    ABI_OK
                );
            }
            (readout, stepped.water_ahead)
        })
    }

    /// Moors the vessel to a point over it by a slack line. With a tether in it
    /// the world steps in substeps.
    fn moor(&mut self) {
        let request = NativeDynamicsFixedTetherRequest {
            world: self.world,
            body: self.fleet[0],
            local_anchor: NativeVec3::default(),
            world_anchor: vec3(40.0, 50.0, 0.0),
            config: NativeDynamicsTetherConfig {
                id: 1,
                maximum_length: 500.0,
                target_length: 500.0,
                reel_speed: 0.0,
                contacts_enabled: false,
            },
        };
        let status = self.call(0, |api| unsafe {
            let dynamics = &api.dynamics;
            (dynamics.set_fixed_tether)(dynamics.context, request, std::ptr::null_mut())
        });
        assert_eq!(status, ABI_OK);
    }

    /// Moves the scene's origin to a cell, the vessel's world with it.
    fn move_origin(&mut self, cell: [i64; 3]) {
        let (world, session) = (self.world, self.session);
        self.call(0, |api| unsafe {
            let origin = &api.world_origin;
            let request = NativeWorldOriginPrepareRequest {
                session,
                target_cell_x: cell[0],
                target_cell_y: cell[1],
                target_cell_z: cell[2],
                entities: std::ptr::null(),
                entities_len: 0,
                exclude_outside_envelope: false,
            };
            let mut prepared = NativeWorldOriginPreparedHandle::default();
            let mut receipt = NativeWorldOriginCommitReceipt::default();
            let error = std::ptr::null_mut();
            assert_eq!(
                (origin.prepare)(origin.context, &request, &mut prepared, error),
                ABI_OK
            );
            assert_eq!(
                (origin.commit)(
                    origin.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut receipt,
                    error,
                ),
                ABI_OK
            );
            assert_eq!(
                (api.dynamics.rebase_world_origin)(
                    api.dynamics.context,
                    NativeDynamicsRebaseWorldOriginRequest {
                        world,
                        spatial_session: session,
                        receipt,
                    },
                    error,
                ),
                ABI_OK
            );
        });
    }
}

fn properties(mass: f32) -> NativeDynamicsBodyProperties {
    NativeDynamicsBodyProperties {
        mass,
        mass_policy: NativeDynamicsMassPolicy::default(),
        linear_velocity: NativeVec3::default(),
        angular_velocity: NativeVec3::default(),
        axis_locks: NativeAxisLocks::default(),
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

fn set_hull(
    dynamics: &NativeDynamicsApi,
    body: NativeDynamicsBodyHandle,
    cells: &[NativeDynamicsHullCell],
) -> Result<NativeDynamicsHullReceipt, Vec<String>> {
    let request = NativeDynamicsHullRequest {
        body,
        cells: cells.as_ptr(),
        cells_len: cells.len(),
        drag: NativeDynamicsHullDrag {
            linear: vec3(0.6, 0.8, 0.02),
            quadratic: vec3(0.2, 0.1, 0.002),
        },
    };
    let mut receipt = NativeDynamicsHullReceipt::default();
    let mut refusal = empty_receipt();
    let status =
        unsafe { (dynamics.set_hull)(dynamics.context, &request, &mut receipt, &mut refusal) };
    if status == ABI_OK {
        Ok(receipt)
    } else {
        Err(receipt_codes(&refusal))
    }
}

fn place(readout: &NativeDynamicsReadout) -> [f64; 3] {
    let at = readout.transform.translation;
    [at.x, at.y, at.z].map(f64::from)
}

#[test]
fn a_vessel_displaces_its_weight_and_its_water_keeps_the_calls_time() {
    let mut voyage = Voyage::new();
    let (mut under, mut count, mut most) = (0.0, 0.0, 0.0_f32);
    for step in 0..40 * STEP_HZ {
        let (vessel, ahead) = voyage.sail(1, 1);
        assert!(ahead.abs() < 1.0e-4, "{ahead} s ahead");
        assert!(vessel.water.floating);
        if step >= 10 * STEP_HZ {
            under += f64::from(vessel.water.submerged_fraction);
            count += 1.0;
            most = most.max((vessel.transform.translation.y - (HALF[1] - DRAFT)).abs());
        }
    }
    let weight = f64::from(DRAFT / (2.0 * HALF[1]));
    let mean = under / count;
    println!("under water {mean:.4} of {weight:.4}; heave up to {most:.2} m");
    assert!((mean - weight).abs() < 0.02 * weight, "{mean} of {weight}");
    assert!(most > 0.3, "a swell lifts the vessel: {most}");
}

#[test]
fn a_jump_in_time_takes_the_water_with_it() {
    let mut voyage = Voyage::new();
    for _ in 0..STEP_HZ {
        voyage.sail(1, 1);
    }
    // The product skips ten minutes and steps its world once.
    let (_, ahead) = voyage.sail(600 * STEP_HZ, 1);
    assert!((ahead + 600.0 - STEP).abs() < 1.0e-3, "{ahead}");
    let (_, ahead) = voyage.sail(1, 1);
    assert!(ahead.abs() < 1.0e-3, "{ahead}");
    // A world stepped on within one call runs ahead by what it was stepped.
    let (_, ahead) = voyage.sail(0, 30);
    assert!((ahead - 0.5).abs() < 1.0e-3, "{ahead}");
}

#[test]
fn a_moved_origin_changes_nothing_a_vessel_feels() {
    let (mut kept, mut moved) = (Voyage::new(), Voyage::new());
    for _ in 0..2 * STEP_HZ {
        kept.sail(1, 1);
        moved.sail(1, 1);
    }
    let cell = [40_960, 0, -8_192];
    moved.move_origin(cell);
    let mut apart = 0.0_f64;
    for _ in 0..20 * STEP_HZ {
        let (a, b) = (kept.sail(1, 1).0, moved.sail(1, 1).0);
        let (a, b) = (place(&a), place(&b));
        for axis in 0..3 {
            apart = apart.max((a[axis] - b[axis] - cell[axis] as f64).abs());
        }
    }
    println!("20 s after the origin moved, {apart:.5} m apart");
    // f32 readouts 40 km out resolve 4 mm.
    assert!(apart < 0.01, "{apart} m apart");
}

#[test]
fn a_vessel_floats_in_one_water_where_they_overlap() {
    const LOCK: f32 = 9.0;
    let mut voyage = Voyage::new();
    voyage.set_water(&[NativeDynamicsWaterPlane {
        min_x: -100.0,
        min_z: -100.0,
        max_x: 100.0,
        max_z: 100.0,
        surface: LOCK,
        current_x: 0.0,
        current_z: 0.0,
        density: SEA,
        linear_drag: 0.0,
        angular_drag: 0.0,
    }]);
    let mut vessel = NativeDynamicsReadout::default();
    for _ in 0..60 * STEP_HZ {
        vessel = voyage.sail(1, 1).0;
    }
    // In a lock 9 m over the sea it lies at the lock's level, at its draft.
    let height = vessel.transform.translation.y;
    let expected = LOCK - DRAFT + HALF[1];
    assert!((height - expected).abs() < 0.02, "{height}, not {expected}");
}

#[test]
fn a_hull_is_finite_and_can_be_taken_away() {
    let mut voyage = Voyage::new();
    let vessel = voyage.vessel;
    voyage.call(0, |api| {
        let broken = NativeDynamicsHullCell {
            center: vec3(f32::NAN, 0.0, 0.0),
            ..cells(1)[0]
        };
        assert_eq!(
            set_hull(&api.dynamics, vessel, &[broken]).unwrap_err(),
            ["CSHARP_DYNAMICS_HULL"]
        );
        let gone = set_hull(&api.dynamics, vessel, &[]).unwrap();
        assert_eq!((gone.cells, gone.volume), (0, 0.0));
    });
}

fn dry(api: &NativeOceanApi, object: Option<u64>, volumes: &[NativeOceanDryVolume]) -> i32 {
    let request = NativeOceanDryVolumesRequest {
        has_object: object.is_some(),
        object_id: object.unwrap_or(0),
        volumes: volumes.as_ptr(),
        volumes_len: volumes.len(),
    };
    unsafe { (api.set_dry_volumes)(api.context, &request, std::ptr::null_mut()) }
}

#[test]
fn a_hold_is_dry_where_its_hull_is_drawn() {
    let mut voyage = Voyage::new();
    let ocean = voyage.sea.ocean;
    let hold = NativeOceanDryVolume {
        center: vec3(0.0, 0.2, 0.0),
        rotation: UNTURNED,
        half_extents: vec3(3.8, 1.8, 14.8),
        ends: NativeVec2 { x: 1.0, y: 1.0 },
        floor: 1.0,
    };
    // A place in the stern of the vessel at (300, 0), its middle level with
    // the water there.
    let level = voyage.call(1, |api| {
        sample(&api.ocean, ocean, &[vec3(300.0, 0.0, 10.0)], 0.0)[0].surface
    });
    let stern = |x: f32, y: f32| vec3(300.0 + x, level + y, 10.0);
    let publish = |api: &NativeEngineApi, x: f32| unsafe {
        let mut appearance = NativeAppearanceHandle::default();
        assert_eq!(
            (api.graphics.create_primitive)(
                api.graphics.context,
                crate::appearance::tests::primitive_request(),
                &mut appearance,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
        let mut fact = crate::appearance::tests::appearance_fact(appearance);
        assert_eq!(fact.object_id, DRAWN);
        fact.transform.translation = vec3(x, level, 0.0);
        assert_eq!(
            (api.graphics.publish_snapshot)(api.graphics.context, &fact, 1, std::ptr::null_mut()),
            ABI_OK
        );
    };
    let look = |api: &NativeEngineApi| {
        let samples = sample(
            &api.ocean,
            ocean,
            &[stern(0.0, -1.0), stern(5.0, -1.0)],
            0.0,
        );
        samples
            .iter()
            .map(|sample| (sample.dry, sample.wet, sample.submerged))
            .collect::<Vec<_>>()
    };
    const OPEN: (bool, bool, bool) = (false, true, true);
    const HOLD: (bool, bool, bool) = (true, false, false);
    voyage.call(0, |api| {
        assert_eq!(dry(&api.ocean, Some(DRAWN), &[hold]), ABI_OK);
        // Nothing is drawn there yet.
        assert_eq!(look(api), [OPEN, OPEN]);
        publish(api, 300.0);
    });
    voyage.call(1, |api| {
        assert_eq!(look(api), [HOLD, OPEN]);
        // A ray down the hold finds no water in it; one beside the hull does.
        let ray = |x: f32| {
            let request = NativeOceanRayRequest {
                ocean,
                origin: stern(x, 1.5),
                direction: vec3(0.0, -1.0, 0.0),
                distance: 3.0,
                ahead: 0.0,
            };
            let mut hit = NativeOceanRayHit::default();
            assert_eq!(
                unsafe {
                    (api.ocean.cast_ray)(api.ocean.context, request, &mut hit, std::ptr::null_mut())
                },
                ABI_OK
            );
            hit.hit
        };
        assert!(!ray(0.0) && ray(5.0));
        publish(api, 500.0);
    });
    voyage.call(1, |api| {
        // The hull has gone, and its dry space with it.
        assert_eq!(look(api), [OPEN, OPEN]);
        let broken = NativeOceanDryVolume {
            floor: f32::NAN,
            ..hold
        };
        assert_ne!(dry(&api.ocean, Some(DRAWN), &[broken]), ABI_OK);
        // A dock stands in the scene itself.
        let dock = NativeOceanDryVolume {
            center: stern(0.0, -1.0),
            half_extents: vec3(1.0, 1.0, 1.0),
            ..hold
        };
        assert_eq!(dry(&api.ocean, None, &[dock]), ABI_OK);
        assert_eq!(look(api), [HOLD, OPEN]);
        assert_eq!(dry(&api.ocean, None, &[]), ABI_OK);
        assert_eq!(look(api), [OPEN, OPEN]);
    });
}

/// What fleets cost, and the clock their water keeps:
/// `cargo test --release -p csharp-engine-services --lib -- --ignored measure_fleets --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn measure_fleets_on_the_sea() {
    let lock = NativeDynamicsWaterPlane {
        min_x: -10_000.0,
        min_z: -10_000.0,
        max_x: 10_000.0,
        max_z: 10_000.0,
        surface: 0.0,
        current_x: 0.0,
        current_z: 0.0,
        density: SEA,
        linear_drag: 0.0,
        angular_drag: 0.0,
    };
    for (vessels, along, moored) in [
        (0, 8, false),
        (1, 8, false),
        (1, 32, false),
        (4, 32, false),
        (16, 32, false),
        (1, 32, true),
        (16, 32, true),
    ] {
        for (water, planes) in [("level water", &[lock][..]), ("the sea", &[])] {
            let mut voyage = Voyage::new();
            voyage.fleet.clear();
            for index in 0..vessels {
                voyage.launch(40.0 * (index + 1) as f32, &cells(along));
            }
            voyage.set_water(planes);
            if moored {
                voyage.moor();
            }
            // At a product's own pace, so the ocean's worker has the time it
            // has there.
            let begun = std::time::Instant::now();
            let mut times: Vec<f64> = (0..15 * STEP_HZ)
                .filter_map(|step| {
                    let due = std::time::Duration::from_secs_f64(f64::from(step) * f64::from(STEP));
                    std::thread::sleep(due.saturating_sub(begun.elapsed()));
                    let start = std::time::Instant::now();
                    let (_, ahead) = voyage.sail(1, 1);
                    let took = start.elapsed().as_secs_f64() * 1.0e6;
                    assert!(ahead.abs() < 1.0e-3);
                    (step >= 5 * STEP_HZ).then_some(took)
                })
                .collect();
            times.sort_by(f64::total_cmp);
            let sea = voyage.sea.read();
            println!(
                "{vessels} vessels of {} cells{} on {water}: update {:.1} us median, {:.1} p99; keyframe {} us, {} waited of {}, {:.1} MB",
                2 * along,
                if moored { ", one moored," } else { "" },
                times[times.len() / 2],
                times[times.len() * 99 / 100],
                sea.keyframe_microseconds,
                sea.waited_keyframes,
                sea.keyframes,
                sea.resident_bytes as f64 / 1.0e6,
            );
        }
    }
}

/// The analytic crest as Dynamics water.
struct Crest {
    state: SeaState,
    waves: SeaWaves,
    work: Workspace,
    frames: BTreeMap<i64, Arc<Keyframe>>,
    now: f64,
    moment: Option<OceanMoment>,
}

impl DynamicsWaves for Crest {
    fn advance(&mut self, seconds: f64) {
        let time = self.now + seconds;
        let first = first_keyframe(time);
        let frames = std::array::from_fn(|i| {
            let index = first + i as i64;
            self.frames
                .entry(index)
                .or_insert_with(|| Arc::new(self.waves.keyframe(index, &mut self.work)))
                .clone()
        });
        self.moment = Some(OceanMoment {
            moment: Moment::new(&self.state, None, time, frames),
            placement: [0.0; 3],
        });
    }

    fn water(
        &self,
        _: usize,
        place: [f64; 3],
        span: f64,
        rest: &mut Option<[f64; 2]>,
    ) -> Option<DynamicsWave> {
        self.moment.as_ref()?.wave(place, span, rest)
    }
}

/// A buoy moored where the analytic crest stood at time 0 rises to each crest
/// when the closed form says it passes.
#[test]
fn a_moored_buoy_follows_the_analytic_crest() {
    const STEP: f64 = 1.0 / 60.0;
    const HALF: f64 = 0.3;
    let buoy = DynamicsBodyId(1);
    let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
    solver
        .insert_body(DynamicsBodyInput {
            id: buoy,
            translation: [0.0, 1.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            shape: DynamicsShape::Cuboid {
                half_extents: [HALF; 3],
            },
            // Half under at rest: its middle lies on the surface.
            mass: 0.5 * 1025.0 * 8.0 * HALF * HALF * HALF,
            mass_properties: None,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            locked_translation_axes: [true, false, true],
            locked_rotation_axes: [true; 3],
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
        })
        .unwrap();
    solver
        .set_body_hull(
            buoy,
            Some(DynamicsHull {
                cells: vec![DynamicsHullCell {
                    center: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    half_extents: [HALF; 3],
                }],
                drag: DynamicsHullDrag {
                    linear: [4.0; 3],
                    quadratic: [0.0; 3],
                },
            }),
        )
        .unwrap();
    solver.set_water(Vec::new(), None).unwrap();
    solver.set_moving_water(
        &[],
        &[],
        &[DynamicsFluid {
            density: 1025.0,
            ..Default::default()
        }],
    );
    let state = SeaState::new(reference::CREST_SEA, SeaConditions::default());
    let mut crest = Crest {
        waves: SeaWaves::from_tables(&state, None, &reference::crest(128)),
        state,
        work: Workspace::default(),
        frames: BTreeMap::new(),
        now: 0.0,
        moment: None,
    };
    // The surface over the mooring in closed form, and the wave's period.
    let surface = |t: f64| {
        let mut q = [0.0; 2];
        for _ in 0..40 {
            let moved = reference::crest_motion(q, t).displacement;
            q = [-moved[0], -moved[2]];
        }
        reference::crest_motion(q, t).displacement[1]
    };
    let k = std::f64::consts::TAU * 15.0 / svc_ocean::PATCH[reference::CREST_BAND];
    let omega = svc_ocean::frequency(svc_ocean::turns(k, reference::CREST_SEA.depth));
    let period = std::f64::consts::TAU / omega;
    let (mut heights, mut squares, mut most) = (Vec::new(), 0.0, 0.0_f64);
    for _ in 0..(5.0 * period / STEP) as usize {
        solver.step_on(STEP, 1, &[], Some(&mut crest)).unwrap();
        crest.now += STEP;
        let height = solver.body(buoy).unwrap().translation[1];
        if crest.now > 1.5 * period {
            let error = height - surface(crest.now);
            squares += error * error;
            most = most.max(error.abs());
            heights.push((crest.now, height));
        }
    }
    let rms = (squares / heights.len() as f64).sqrt();
    println!("the buoy is {rms:.4} m from the crest's surface, at most {most:.4}");
    // It feels the wave's own 0.12 g, which moves its draft by 0.04 m.
    assert!(most < 0.08, "{most} m off the surface");
    let mut crests = 0;
    for three in heights.windows(3) {
        let [(_, before), (time, height), (_, after)] = [three[0], three[1], three[2]];
        if height > 0.5 && height >= before && height > after {
            crests += 1;
            let late = (time / period - (time / period).round()) * period;
            println!("crest {crests}: {late:+.3} s from the closed form's");
            assert!(late.abs() < 0.06, "a crest {late} s late");
        }
    }
    assert_eq!(crests, 3);
}
