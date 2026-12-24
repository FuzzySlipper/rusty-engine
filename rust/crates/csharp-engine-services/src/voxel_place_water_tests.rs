//! Water in the house of the places' tests: two rooms of quarter-metre voxels
//! with a wall between them.

use super::*;

/// The floors' height, and their size: 11 and 10 voxels by 14.
const FLOOR: f32 = 0.25;
const ROOMS: [f32; 2] = [2.75 * 3.5, 2.5 * 3.5];
/// The room of low x, up to 1.25 m over its floor.
const TANK: NativePlaceWaterBox = NativePlaceWaterBox {
    center: NativeVec3 {
        x: -1.375,
        y: 0.75,
        z: 0.0,
    },
    half_extents: NativeVec3 {
        x: 1.5,
        y: 0.75,
        z: 1.9,
    },
};

fn none<T>() -> (*const T, usize) {
    (std::ptr::null(), 0)
}

impl House {
    /// One call to the water, which is to succeed.
    fn wet(&mut self, call: impl FnOnce(&NativePlaceWaterApi, NativeVoxelPlaceHandle) -> i32) {
        self.call(|house, api| assert_eq!(call(&api.place_water, house.place), ABI_OK));
    }

    fn fill(&mut self, tank: NativePlaceWaterBox) {
        self.wet(|water, place| {
            let request = NativePlaceWaterFillRequest {
                place,
                boxes: &tank,
                boxes_len: 1,
            };
            unsafe { (water.fill)(water.context, &request, std::ptr::null_mut()) }
        });
    }

    fn water(&mut self) -> NativePlaceWaterReadout {
        let mut readout = NativePlaceWaterReadout::default();
        self.wet(|water, place| unsafe {
            (water.read)(water.context, place, &mut readout, std::ptr::null_mut())
        });
        readout
    }

    /// Runs so many quarters of a second, or until nothing moves.
    fn run(&mut self, quarters: u32) -> NativePlaceWaterReadout {
        self.run_calls(quarters, 15)
    }

    /// Admits so many steps with each of so many calls, waiting for the
    /// worker after each, or until nothing moves.
    fn run_calls(&mut self, calls: u32, steps: u32) -> NativePlaceWaterReadout {
        self.read();
        for _ in 0..calls {
            self.step += u64::from(steps);
            let facts = crate::ocean::tests::update(self.step, steps);
            self.services.begin_update_call(binding(), facts);
            self.finish();
            let mut waited = 0;
            while self.water().pending_seconds > 0.0 || self.read().pending {
                assert!(waited < PATIENCE, "the water never ran");
                std::thread::sleep(Duration::from_millis(2));
                waited += 1;
            }
            if self.water().at_rest {
                break;
            }
        }
        self.water()
    }

    fn under(&mut self, point: NativeVec3) -> NativePlaceWaterSample {
        let mut sample = NativePlaceWaterSample::default();
        self.wet(|water, place| {
            let request = NativePlaceWaterSampleRequest {
                place,
                points: &point,
                points_len: 1,
            };
            let mut result = NativePlaceWaterSamplesResult {
                samples: std::ptr::null(),
                samples_len: 0,
            };
            let status = unsafe {
                (water.sample)(water.context, &request, &mut result, std::ptr::null_mut())
            };
            sample = unsafe { *result.samples };
            status
        });
        sample
    }

    /// The water of the house's rooms.
    fn rooms(&mut self) -> [NativePlaceWaterRoom; 2] {
        [(-2.75, 0.0), (0.25, 2.75)].map(|(low, high)| {
            let mut room = NativePlaceWaterRoom::default();
            self.wet(|water, place| {
                let request = NativePlaceWaterRoomRequest {
                    place,
                    min: at(low, 0.0, -2.0),
                    max: at(high, 3.0, 2.0),
                };
                unsafe {
                    (water.read_room)(water.context, &request, &mut room, std::ptr::null_mut())
                }
            });
            room
        })
    }

    fn save(&mut self) -> Vec<NativePlaceWaterSaved> {
        let mut saved = Vec::new();
        self.wet(|water, place| {
            let mut result = NativePlaceWaterSavedResult {
                saved: std::ptr::null(),
                saved_len: 0,
            };
            let status =
                unsafe { (water.save)(water.context, place, &mut result, std::ptr::null_mut()) };
            saved = unsafe { std::slice::from_raw_parts(result.saved, result.saved_len) }.to_vec();
            status
        });
        saved
    }
}

fn close(a: f32, b: f32, by: f32) -> bool {
    (a - b).abs() < by
}

fn balance(water: &NativePlaceWaterReadout) -> f64 {
    water.volume + water.taken + water.left + water.lost - water.given
}

/// A room filled to a height stands still and costs nothing. Shot through, it
/// runs out into the next until both stand alike, and no litre is lost, saved
/// and brought back or not.
#[test]
fn a_flooded_room_shot_open_levels_out_with_the_next_and_comes_back_saved() {
    let mut house = House::new();
    house.fill(TANK);
    let still = house.run(40);
    assert!(still.at_rest, "{still:?}");
    let filled = ROOMS[0] * 1.25;
    // A little more than its room holds: the lower water stands pressed.
    assert!(close(still.volume as f32, filled, 0.03), "{still:?}");
    let deep = house.under(at(-1.4, 0.55, 0.1));
    assert!(deep.inside && deep.wet && deep.stands && !deep.solid);
    assert!(close(deep.surface, 1.5, 0.01), "{deep:?}");
    assert!(close(deep.depth, 0.95, 0.01) && close(deep.pressure, 0.95, 0.02));
    let over = house.under(at(-1.4, 1.7, 0.1));
    assert!(over.inside && !over.wet, "{over:?}");
    assert!(house.under(at(0.1, 0.55, 0.1)).solid, "the wall");
    let next = house.under(at(1.4, 0.55, 0.1));
    assert!(next.inside && !next.wet && !next.stands, "{next:?}");
    assert!(!house.under(at(30.0, 0.55, 0.1)).inside);
    let [full, dry] = house.rooms();
    assert!(close(full.volume, filled, 0.03) && close(full.surface, 1.5, 0.01));
    assert_eq!(dry, NativePlaceWaterRoom::default());
    // At rest, the time admitted is nobody's.
    house.run(4);
    assert_eq!(house.water().time, still.time);

    let hole: Vec<_> = (2..4)
        .flat_map(|y| (0..2).map(move |z| address(0, y, z)))
        .collect();
    house.call(|house, api| house.edit(api, &hole, 0));
    let shot = house.run(2);
    assert!(!shot.at_rest && shot.streams > 0, "{shot:?}");
    house.wet(|water, place| {
        let mut result = NativePlaceWaterStreamsResult {
            streams: std::ptr::null(),
            streams_len: 0,
        };
        let status = unsafe {
            (water.read_streams)(water.context, place, &mut result, std::ptr::null_mut())
        };
        let stream = unsafe { *result.streams };
        assert!(stream.strikes && stream.flow > 0.1, "{stream:?}");
        assert!(stream.to.x > stream.from.x && stream.to.y < stream.from.y);
        status
    });
    let level = house.run(1200);
    assert!(level.at_rest, "{level:?}");
    let stands = FLOOR + filled / (ROOMS[0] + ROOMS[1]);
    let rooms = house.rooms();
    for room in rooms {
        assert!(room.stands && close(room.surface, stands, 0.02), "{room:?}");
    }
    assert!(balance(&level).abs() < 1.0e-9, "{level:?}");
    assert_eq!((level.left, level.taken), (0.0, 0.0));

    // Poured and saved in the same breath, and unloaded.
    house.wet(|water, place| {
        let request = NativePlaceWaterPourRequest {
            place,
            pours: &NativePlaceWaterPour {
                center: at(1.4, 1.0, 0.0),
                half_extents: at(0.3, 0.3, 0.3),
                volume: 0.5,
            },
            pours_len: 1,
        };
        unsafe { (water.pour)(water.context, &request, std::ptr::null_mut()) }
    });
    let saved = house.save();
    let kept: f64 = saved.iter().map(|part| part.volume).sum();
    assert!((kept - level.volume - 0.5).abs() < 1.0e-9);
    let mut again = House::new();
    again.call(|house, api| house.edit(api, &hole, 0));
    again.wet(|water, place| {
        let request = NativePlaceWaterRestoreRequest {
            place,
            saved: saved.as_ptr(),
            saved_len: saved.len(),
        };
        unsafe { (water.restore)(water.context, &request, std::ptr::null_mut()) }
    });
    let back = again.run(400);
    assert!((back.volume - kept).abs() < 1.0e-9 && back.lost.abs() < 1.0e-9);
    for (was, is) in house.rooms().iter().zip(again.rooms()) {
        assert!(close(was.volume, is.volume, 0.6), "{was:?} {is:?}");
    }
}

/// A field past the edge comes in through a hole in the wall, and what the
/// place has the field has not. Then a drain takes both down.
#[test]
fn a_field_past_the_edge_floods_the_house_and_loses_what_it_gives() {
    const DEEP: f32 = 1.0;
    let mut house = House::new();
    // Ground outside the house up to the edge, walled in on both sides.
    let mut ground: Vec<_> = (-10..10).map(|z| address(12, 0, z)).collect();
    ground.extend((-10..10).map(|z| address(13, 0, z)));
    for x in 12..14 {
        ground.extend((1..8).flat_map(|y| [address(x, y, -9), address(x, y, 8)]));
    }
    let hole: Vec<_> = (1..4)
        .flat_map(|y| (-1..2).map(move |z| address(11, y, z)))
        .collect();
    house.call(|house, api| {
        house.edit(api, &ground, STONE);
        house.edit(api, &hole, 0);
    });
    let mut field = NativeWaterFieldHandle::default();
    let read = |house: &mut House, field| {
        house.call(|_, api| {
            let mut readout = NativeWaterFieldReadout::default();
            let water = &api.water_field;
            let error = std::ptr::null_mut();
            let status = unsafe { (water.read)(water.context, field, &mut readout, error) };
            assert_eq!(status, ABI_OK);
            readout
        })
    };
    house.call(|house, api| {
        let (bed, depth) = ([FLOOR; 20], [DEEP; 20]);
        let request = NativeWaterFieldCreateRequest {
            width: 5,
            length: 4,
            cell_size: 1.0,
            bed: bed.as_ptr(),
            bed_len: bed.len(),
            depth: depth.as_ptr(),
            depth_len: depth.len(),
            session: NativeOptionalSpatialSession::default(),
            anchor: NativeWorldOriginGlobalPosition::default(),
            origin: at(3.5, 0.0, -2.0),
            policy: NativeWaterFieldPolicy::default(),
        };
        let (water, place) = (&api.water_field, &api.place_water);
        let error = std::ptr::null_mut();
        let (removed, removed_len) = none();
        assert_eq!(
            unsafe { (water.create)(water.context, &request, &mut field, error) },
            ABI_OK
        );
        let request = NativePlaceWaterOutsidesRequest {
            place: house.place,
            outsides: &NativePlaceWaterOutside {
                id: 7,
                center: at(3.5, 1.0, 0.0),
                half_extents: at(0.6, 2.0, 2.2),
                field: NativeOptionalWaterField { field },
                ..NativePlaceWaterOutside::default()
            },
            outsides_len: 1,
            removed,
            removed_len,
        };
        assert_eq!(
            unsafe { (place.set_outsides)(place.context, &request, error) },
            ABI_OK
        );
    });
    let all = f64::from(DEEP) * 20.0;
    // Each side has the other's water some steps late, and yet they settle.
    let mut water = house.run_calls(1, 5);
    for _ in 0..480 {
        water = house.run_calls(1, 5);
        while read(&mut house, field).pending_seconds > 1.0e-6 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let beyond = read(&mut house, field);
    // What crossed last is on its way for a call.
    assert!(
        (beyond.volume + water.volume - all).abs() < 0.05,
        "{water:?} {beyond:?}"
    );
    assert!((water.volume + water.left).abs() < 1.0e-6, "{water:?}");
    let [_, room] = house.rooms();
    let level = f64::from(FLOOR) + beyond.volume / 20.0;
    assert!(close(room.surface, level as f32, 0.04), "{room:?} {level}");
    assert!(room.volume > 3.0);
}

fn material(api: &NativeEngineApi) -> NativeMaterialHandle {
    crate::water_field::tests::material(api)
}

/// Its water is one mesh at the place's corner, the level part with the
/// surface's material and what falls with its own, and goes with it.
#[test]
fn a_presented_place_draws_its_water_and_takes_it_out_again() {
    let mut house = House::new();
    house.fill(TANK);
    house.run(40);
    house.services.begin_call(binding());
    let api = house.services.api();
    let (surface, falls) = (material(&api), material(&api));
    let (clear_slots, clear_slots_len) = none();
    let place = house.place;
    let present = |material, falls_material| NativePlaceWaterPresentRequest {
        place,
        material: NativeOptionalMaterial { material },
        falls_material: NativeOptionalMaterial {
            material: falls_material,
        },
        clear_slots,
        clear_slots_len,
        side_material: NativeOptionalMaterial::default(),
    };
    let water = &api.place_water;
    let error = std::ptr::null_mut();
    let request = present(surface, falls);
    assert_eq!(
        unsafe { (water.present)(water.context, &request, error) },
        ABI_OK
    );
    let mut ops = Vec::new();
    let take = |house: &mut House, ops: &mut Vec<RenderDiff>| {
        let output = house.services.finish_call().unwrap().take_output();
        let early = output.appearance.into_iter().filter_map(|item| match item {
            crate::composition::CsharpAppearanceCallOutput::Frame(frame) => Some(frame),
            _ => None,
        });
        ops.extend(early.chain(output.frames).flat_map(|frame| frame.ops));
    };
    take(&mut house, &mut ops);
    let mesh = |ops: &[RenderDiff]| {
        ops.iter().rev().find_map(|op| match op {
            RenderDiff::DefineStaticMesh { asset } => Some(asset.clone()),
            _ => None,
        })
    };
    for _ in 0..PATIENCE {
        if mesh(&ops).is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
        house.services.begin_call(binding());
        take(&mut house, &mut ops);
    }
    let still = mesh(&ops).expect("the water is drawn");
    assert_eq!(
        still.asset,
        format!("mesh/place-water-{}", house.place.value)
    );
    assert_eq!(still.material_slots.len(), 1, "nothing falls");
    assert!(close(still.payload.bounds.max[1], 1.5, 0.01));
    assert!(ops.iter().any(|op| matches!(
        op,
        RenderDiff::CreateStaticMeshInstance { instance, .. }
            if instance.transform.translation == [-3.5, 0.0, -2.5]
    )));

    house.call(|house, api| house.edit(api, &[address(0, 3, 0)], 0));
    house.run(2);
    house.services.begin_call(binding());
    let api = house.services.api();
    let water = &api.place_water;
    let mut readout = NativePlaceWaterReadout::default();
    assert_eq!(
        unsafe { (water.read)(water.context, house.place, &mut readout, error) },
        ABI_OK
    );
    assert!(readout.streams > 0 && readout.triangles > 0, "{readout:?}");
    let request = present(
        NativeMaterialHandle::default(),
        NativeMaterialHandle::default(),
    );
    assert_eq!(
        unsafe { (water.present)(water.context, &request, error) },
        ABI_OK
    );
    ops.clear();
    take(&mut house, &mut ops);
    let released = format!("mesh/place-water-{}", house.place.value);
    assert!(
        ops.iter()
            .any(|op| matches!(op, RenderDiff::ReleaseStaticMesh { asset } if *asset == released)),
        "{ops:?}"
    );
}

/// A crate floats in the flooded room at its draft, though a sea is said to
/// stand over everything; in the dry room it lies on the floor.
#[test]
fn a_crate_floats_in_the_water_of_its_room_and_in_no_other() {
    const HALF: f32 = 0.25;
    const MASS: f32 = 50.0;
    let mut house = House::new();
    house.fill(TANK);
    house.run(40);
    let mut world = NativeDynamicsWorldHandle::default();
    let mut crates = [NativeDynamicsBodyHandle::default(); 2];
    let error = std::ptr::null_mut();
    house.call(|house, api| {
        let dynamics = &api.dynamics;
        let config = NativeDynamicsWorldConfig {
            gravity: at(0.0, -9.81, 0.0),
        };
        let mut statuses =
            vec![unsafe { (dynamics.create_world)(dynamics.context, config, &mut world, error) }];
        for (body, x) in crates.iter_mut().zip([-1.4, 1.4]) {
            let mut request =
                crate::water_field::tests::floating_box(world, at(x, 1.6, 0.0), HALF, MASS);
            request.body.properties.gravity_scale = if x < 0.0 { 1.0 } else { 0.0 };
            statuses
                .push(unsafe { (dynamics.create_body)(dynamics.context, &request, body, error) });
        }
        let sea = NativeDynamicsWaterPlane {
            min_x: -100.0,
            min_z: -100.0,
            max_x: 100.0,
            max_z: 100.0,
            surface: 50.0,
            density: 1000.0,
            linear_drag: 3.0,
            angular_drag: 3.0,
            ..NativeDynamicsWaterPlane::default()
        };
        let (fields, fields_len) = none();
        let (oceans, oceans_len) = none();
        let request = NativeDynamicsWaterRequest {
            world,
            planes: &sea,
            planes_len: 1,
            fields,
            fields_len,
            oceans,
            oceans_len,
            places: &NativeDynamicsPlaceWaterEntry {
                place: house.place,
                density: 1000.0,
                linear_drag: 3.0,
                angular_drag: 3.0,
            },
            places_len: 1,
            bodies: crates.as_ptr(),
            bodies_len: crates.len(),
        };
        let mut receipt = NativeDynamicsWaterReceipt::default();
        statuses
            .push(unsafe { (dynamics.set_water)(dynamics.context, &request, &mut receipt, error) });
        assert_eq!((receipt.places, receipt.planes), (1, 1));
        assert!(statuses.iter().all(|&status| status == ABI_OK));
    });
    let readouts = house.call(|_, api| {
        let dynamics = &api.dynamics;
        let step = NativeDynamicsStepRequest {
            world,
            step_seconds: 1.0 / 60.0,
            steps: 600,
            actions: std::ptr::null(),
            actions_len: 0,
        };
        let mut receipt = NativeDynamicsStepReceipt::default();
        let status = unsafe { (dynamics.step)(dynamics.context, &step, &mut receipt, error) };
        assert_eq!(status, ABI_OK);
        crates.map(|body| {
            let mut readout = NativeDynamicsReadout::default();
            let request = NativeDynamicsReadRequest { body };
            let status = unsafe { (dynamics.read)(dynamics.context, request, &mut readout, error) };
            assert_eq!(status, ABI_OK);
            readout
        })
    });
    let [afloat, dry] = readouts;
    // A cube so light floats aslant; how much of it is under does not change.
    let share = MASS / (1000.0 * (2.0 * HALF).powi(3));
    assert!(
        close(afloat.water.submerged_fraction, share, 0.01),
        "{afloat:?}"
    );
    assert!(close(afloat.transform.translation.y, 1.5, HALF));
    assert_eq!(dry.water.submerged_fraction, 0.0);
    assert!(close(dry.transform.translation.y, 1.6, 1.0e-4), "{dry:?}");
}

/// A crate at rest is solid until the water comes to it. Then the water stands
/// where it was, for Dynamics to float it in, and one held in place stays.
#[test]
fn water_stands_where_a_loose_body_lay_and_not_where_one_is_held() {
    let mut house = House::new();
    house.body(at(-2.0, FLOOR, -0.5), [2; 3], false);
    house.body(at(-1.0, FLOOR, -0.5), [2; 3], true);
    house.read();
    let middles = [at(-1.75, 0.5, -0.25), at(-0.75, 0.5, -0.25)];
    assert!(middles.iter().all(|middle| house.under(*middle).solid));

    house.fill(TANK);
    let full = house.run(40);
    assert!(balance(&full).abs() < 1e-9, "{full:?}");
    let [loose, held] = middles.map(|middle| house.under(middle));
    assert!(loose.wet && !loose.solid, "{loose:?}");
    assert!(held.solid, "{held:?}");
}
