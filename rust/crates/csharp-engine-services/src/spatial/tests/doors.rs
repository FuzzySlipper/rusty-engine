//! What a product shuts beside a session's collision (#12847, #12848): boxes
//! light does not shine through, and boxes sound does not pass.

use super::*;
use crate::acoustics::{query, ArrivalPath};
use render_presentation::AudioRolloff;
use std::time::Duration;

const LEAF: u64 = 9;

/// Two rooms of 8 by 18 m in rock, and a doorway of 2 by 3 m through the 2 m
/// between them, at z 15 to 17.
fn rooms() -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
    let open = |x: i64, y: i64, z: i64| {
        let room = (1..5).contains(&y) && (1..19).contains(&z);
        let side = (1..9).contains(&x) || (11..19).contains(&x);
        let door = (9..11).contains(&x) && (15..17).contains(&z) && (1..4).contains(&y);
        room && (side || door)
    };
    let rock = (0..20)
        .flat_map(|x| (0..6).flat_map(move |y| (0..20).map(move |z| (x, y, z))))
        .filter(|(x, y, z)| !open(*x, *y, *z))
        .map(|(x, y, z)| [x, y, z]);
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, rock).unwrap();
    let mut bridge = RuntimeSpatialBridge::new();
    let session = create_session(&api(&mut bridge));
    let source = bridge.collision_source();
    let scene = Arc::new(scene);
    bridge.session_mut(session).unwrap().scene = Arc::clone(&scene);
    source.publish_scene(session, scene);
    (bridge, session)
}

fn at(x: f32, y: f32, z: f32) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

/// The door's leaf, 10 cm thick, as it is shut or turned open about its middle.
fn leaf(turn: f32) -> NativeSpatialBox {
    NativeSpatialBox {
        id: LEAF,
        min: at(9.95, 1.0, 15.0),
        max: at(10.05, 4.0, 17.0),
        turn,
    }
}

fn set(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    solids: &[NativeSpatialBox],
    removed: &[u64],
) {
    let api = api(bridge);
    let request = NativeSoundSolidsRequest {
        session,
        solids: solids.as_ptr(),
        solids_len: solids.len(),
        removed: removed.as_ptr(),
        removed_len: removed.len(),
    };
    let set = unsafe { (api.set_sound_solids)(api.context, &request, std::ptr::null_mut()) };
    assert_eq!(set, ABI_OK);
}

/// How a noise in one room is heard in the other once the air is built, and
/// its way in metres.
fn hear(
    bridge: &RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    moved: [f64; 3],
) -> (ArrivalPath, f64) {
    let source = bridge.collision_source();
    let [noise, ear] = [[5.0, 2.0, 3.0], [15.0, 2.0, 3.0]]
        .map(|point: [f64; 3]| std::array::from_fn(|axis| point[axis] + moved[axis]));
    let air = source.air(session).unwrap();
    air.focus(noise);
    assert!(air.wait_idle(Duration::from_secs(60)));
    let heard = query(
        source.walls(session).unwrap().read(),
        &air.latest(),
        noise,
        80.0,
        AudioRolloff::LinearDecibels,
        false,
        &[ear],
    );
    (heard.arrivals[0].0.path, heard.arrivals[0].0.metres)
}

/// An answer that is not truncated is the one the air gives once it has
/// settled, however far the worker is when it is asked.
#[test]
fn a_query_says_when_the_air_is_behind_a_door() {
    let (mut bridge, session) = rooms();
    let ask = |bridge: &RuntimeSpatialBridge| {
        let source = bridge.collision_source();
        let air = source.air(session).unwrap();
        air.focus([5.0, 2.0, 3.0]);
        let heard = query(
            source.walls(session).unwrap().read(),
            &air.now(),
            [5.0, 2.0, 3.0],
            60.0,
            AudioRolloff::LinearDecibels,
            false,
            &[[15.0, 2.0, 3.0]],
        );
        let arrival = heard.arrivals[0].0;
        (heard.truncated, (arrival.path, arrival.metres))
    };
    let settled = |bridge: &RuntimeSpatialBridge| {
        let started = Instant::now();
        loop {
            let (truncated, heard) = ask(bridge);
            if !truncated {
                return heard;
            }
            assert!(started.elapsed() < Duration::from_secs(60));
            std::thread::yield_now();
        }
    };
    let at_rest = |bridge: &RuntimeSpatialBridge| {
        let air = bridge.collision_source().air(session).unwrap();
        assert!(air.wait_idle(Duration::from_secs(60)));
        ask(bridge)
    };
    let asked_soon = settled(&bridge);
    assert_eq!((false, asked_soon), at_rest(&bridge));
    for turn in 0..10 {
        if turn % 2 == 0 {
            set(&mut bridge, session, &[leaf(0.0)], &[]);
        } else {
            set(&mut bridge, session, &[], &[LEAF]);
        }
        let asked_soon = settled(&bridge);
        assert_eq!((false, asked_soon), at_rest(&bridge), "{turn}");
        let expected = [ArrivalPath::Occluded, ArrivalPath::Around][turn % 2];
        assert_eq!(asked_soon.0, expected, "{turn}");
    }
}

#[test]
fn sound_goes_round_by_a_door_until_it_is_shut() {
    const HERE: [f64; 3] = [0.0; 3];
    let (mut bridge, session) = rooms();
    let (path, metres) = hear(&bridge, session, HERE);
    assert_eq!(path, ArrivalPath::Around);
    let air = bridge.collision_source().air(session).unwrap();

    let before = air.stats();
    set(&mut bridge, session, &[leaf(0.0)], &[]);
    assert_eq!(hear(&bridge, session, HERE).0, ArrivalPath::Occluded);
    let shut = air.stats();
    assert!((1..=2).contains(&(shut.rebuilds - before.rebuilds)));
    assert_eq!(shut.builds, before.builds);
    // Told again, it is as it was.
    set(&mut bridge, session, &[leaf(0.0)], &[7]);
    hear(&bridge, session, HERE);
    assert_eq!(air.stats().rebuilds, shut.rebuilds);

    // Turned along the way through, it leaves the way beside it open.
    set(
        &mut bridge,
        session,
        &[leaf(std::f32::consts::FRAC_PI_2)],
        &[],
    );
    assert_eq!(hear(&bridge, session, HERE).0, ArrivalPath::Around);
    set(&mut bridge, session, &[leaf(0.0)], &[]);
    assert_eq!(hear(&bridge, session, HERE).0, ArrivalPath::Occluded);

    // It goes along when the world's origin moves.
    let moved = commit_world_origin(&mut bridge, session, [16, 0, -32]).map(f64::from);
    assert_ne!(moved, HERE);
    assert_eq!(hear(&bridge, session, moved).0, ArrivalPath::Occluded);

    set(&mut bridge, session, &[], &[LEAF]);
    let (path, again) = hear(&bridge, session, moved);
    assert_eq!(path, ArrivalPath::Around);
    assert!((again - metres).abs() < 1.0, "{again} {metres}");
}

#[test]
fn a_leaf_muffles_what_is_heard_straight_through_it_and_nothing_else_meets_it() {
    let (mut bridge, session) = rooms();
    set(&mut bridge, session, &[leaf(0.0)], &[]);
    let walls = bridge.collision_source().walls(session).unwrap();
    let (from, to) = ([8.0, 2.0, 16.0], [12.0, 2.0, 16.0]);
    assert!((walls.read().solid_metres(from, to) - 0.1).abs() < 1e-6);
    let scene = &bridge.session_mut(session).unwrap().scene;
    assert!(scene.raycast_world(from, [1.0, 0.0, 0.0], 4.0).is_none());
}

fn lamp(position: NativeVec3) -> NativeLightDescriptor {
    NativeLightDescriptor {
        kind: NativeLightKind::Point,
        color: at(1.0, 0.5, 0.25),
        intensity: 40.0,
        enabled: true,
        position,
        direction: at(0.0, 1.0, 0.0),
        has_range: true,
        range: 30.0,
        decay: 2.0,
        outer_angle_radians: 0.0,
        penumbra: 0.0,
        shadow_intent: NativeLightShadowIntent::Requested,
        shadow_resolution: 0,
        shadow_priority: 0,
        shadow_soft: false,
        ground_color: Default::default(),
    }
}

fn light(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    points: &[NativeSpatialLightPoint],
    lights: &[NativeLightDescriptor],
    blockers: &[NativeSpatialBox],
) -> Vec<NativeSpatialLightSample> {
    let api = api(bridge);
    let request = NativeSpatialLightRequest {
        session,
        points: points.as_ptr(),
        points_len: points.len(),
        lights: lights.as_ptr(),
        lights_len: lights.len(),
        blockers: blockers.as_ptr(),
        blockers_len: blockers.len(),
        directional_distance: 50.0,
    };
    let mut result = NativeSpatialLightResult {
        samples: std::ptr::null(),
        samples_len: 0,
    };
    let sampled =
        unsafe { (api.sample_light)(api.context, &request, &mut result, std::ptr::null_mut()) };
    assert_eq!(sampled, ABI_OK);
    assert_eq!(result.samples_len, points.len());
    if points.is_empty() {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(result.samples, result.samples_len) }.to_vec()
}

#[test]
fn light_on_many_points_is_what_the_voxel_call_gives_at_each() {
    let (mut bridge, session) = rooms();
    let sun = NativeLightDescriptor {
        kind: NativeLightKind::Directional,
        direction: at(0.3, -1.0, 0.1),
        ..lamp(at(0.0, 0.0, 0.0))
    };
    let lights = [lamp(at(5.0, 3.0, 16.0)), lamp(at(14.0, 2.5, 4.0)), sun];
    let normals = [at(0.0, 0.0, 0.0), at(0.0, 2.0, 0.0), at(-1.0, 0.0, 1.0)];
    let points: Vec<_> = (1..19)
        .flat_map(|x| [2, 9, 16].map(|z| (x, z)))
        .flat_map(|(x, z)| {
            normals.map(|normal| NativeSpatialLightPoint {
                position: at(x as f32 + 0.5, 1.5, z as f32 + 0.5),
                normal,
            })
        })
        .chain([NativeSpatialLightPoint {
            position: at(5.0, 40.0, 5.0),
            normal: at(0.0, 1.0, 0.0),
        }])
        .collect();
    let many = light(&mut bridge, session, &points, &lights, &[]);
    let voxel = crate::voxel::api(&mut bridge);
    let mut lit = 0;
    for (point, sample) in points.iter().zip(&many) {
        let request = NativeVoxelLightSampleRequest {
            session,
            address: NativeVoxelAddress { x: 0, y: 0, z: 0 },
            offset: point.position,
            normal: point.normal,
            directional_distance: 50.0,
            lights: lights.as_ptr(),
            lights_len: lights.len(),
        };
        let mut one: NativeVoxelLightSample = unsafe { std::mem::zeroed() };
        let sampled = unsafe {
            (voxel.sample_direct_lighting)(voxel.context, &request, &mut one, std::ptr::null_mut())
        };
        assert_eq!(sampled, ABI_OK);
        assert_eq!(sample.luminance, one.luminance, "{point:?}");
        assert_eq!(
            native_array(sample.irradiance),
            native_array(one.irradiance)
        );
        assert_eq!(sample.contributing_lights, one.contributing_lights);
        assert_eq!(sample.occluded_lights, one.occluded_lights);
        lit += usize::from(sample.luminance > 0.0);
    }
    assert!(lit > 10 && lit < points.len(), "{lit}");
}

#[test]
fn a_shut_door_keeps_light_out_as_it_is_turned() {
    let (mut bridge, session) = rooms();
    let point = |x, z| NativeSpatialLightPoint {
        position: at(x, 2.0, z),
        normal: at(0.0, 0.0, 0.0),
    };
    // Beyond the door in the lamp's line, and beside the lamp.
    let points = [point(14.0, 16.0), point(4.0, 14.0)];
    let lights = [lamp(at(5.0, 2.0, 16.0))];
    let mut lit = |blockers: &[_]| {
        light(&mut bridge, session, &points, &lights, blockers)
            .iter()
            .map(|sample| sample.luminance > 0.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(lit(&[]), [true, true]);
    assert_eq!(lit(&[leaf(0.0)]), [false, true]);
    // Askew it stands 8 cm beside the line; upright in the middle, across it.
    let mut aside = leaf(std::f32::consts::FRAC_PI_2);
    for corner in [&mut aside.min, &mut aside.max] {
        corner.z += 0.13;
    }
    assert_eq!(lit(&[aside]), [true, true]);
    assert_eq!(lit(&[leaf(1.2)]), [false, true]);
}

#[test]
fn a_point_that_is_nowhere_is_dark() {
    let (mut bridge, session) = rooms();
    let points = [NativeSpatialLightPoint {
        position: at(f32::NAN, 0.0, 0.0),
        normal: at(0.0, 0.0, 0.0),
    }];
    let lights = [lamp(at(5.0, 2.0, 16.0))];
    let dark = light(&mut bridge, session, &points, &lights, &[]);
    assert_eq!(dark[0].luminance, 0.0);
    assert!(light(&mut bridge, session, &[], &lights, &[]).is_empty());
}

/// What a frame's light and a door's swing cost.
/// `cargo test -p csharp-engine-services --release --lib door_costs -- --ignored --nocapture`
#[test]
#[ignore = "measurement; run in release"]
fn door_costs() {
    let (mut bridge, session) = rooms();
    let points: Vec<_> = (0..500)
        .map(|index| NativeSpatialLightPoint {
            position: at(1.5 + (index % 17) as f32, 1.5, 1.5 + (index / 30) as f32),
            normal: at(0.0, 0.0, 0.0),
        })
        .collect();
    let lights: Vec<_> = (0..8)
        .map(|index| lamp(at(5.0, 3.0, 2.0 + 2.0 * index as f32)))
        .collect();
    let doors: Vec<_> = (0..200)
        .map(|index| NativeSpatialBox {
            id: index,
            ..NativeSpatialBox {
                min: at(100.0 + index as f32, 0.0, 0.0),
                max: at(101.0 + index as f32, 2.0, 0.1),
                turn: 0.3,
                id: 0,
            }
        })
        .collect();
    // As many within reach of every lamp, out of the way of none.
    let near: Vec<_> = (0..20)
        .map(|index| NativeSpatialBox {
            id: index,
            min: at(5.0, 0.0, index as f32),
            max: at(6.0, 1.0, index as f32 + 0.1),
            turn: 0.3,
        })
        .collect();
    for blockers in [&[][..], &near[..], &doors[..]] {
        let started = Instant::now();
        for _ in 0..20 {
            light(&mut bridge, session, &points, &lights, blockers);
        }
        let ms = started.elapsed().as_secs_f64() * 1e3 / 20.0;
        println!("500 points, 8 lights, {} doors: {ms:.2} ms", blockers.len());
    }
    hear(&bridge, session, [0.0; 3]);
    let air = bridge.collision_source().air(session).unwrap();
    for others in [&[][..], &doors[..]] {
        set(&mut bridge, session, others, &[]);
        assert!(air.wait_idle(Duration::from_secs(10)));
        for shut in [true, false, true, false] {
            let before = air.stats();
            let started = Instant::now();
            if shut {
                set(&mut bridge, session, &[leaf(0.0)], &[]);
            } else {
                set(&mut bridge, session, &[], &[LEAF]);
            }
            let call = started.elapsed().as_secs_f64() * 1e6;
            assert!(air.wait_idle(Duration::from_secs(10)));
            let shown = started.elapsed().as_secs_f64() * 1e3;
            let after = air.stats();
            println!(
                "{} others, shut {shut}: call {call:.0} us, {} chunks again in {:.1} ms, shown in {shown:.1} ms",
                others.len(),
                after.rebuilds - before.rebuilds,
                (after.rebuild_seconds_total - before.rebuild_seconds_total) * 1e3,
            );
        }
    }
}
