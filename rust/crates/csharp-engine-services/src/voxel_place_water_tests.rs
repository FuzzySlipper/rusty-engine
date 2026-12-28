//! Water in the house of the places' tests: two rooms of quarter-metre voxels
//! with a wall between them.

use super::*;
use render_model::WaterBodyId;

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
    /// worker after each, or until nothing moves. What a busy machine drops of
    /// them is admitted again.
    pub(super) fn run_calls(&mut self, calls: u32, steps: u32) -> NativePlaceWaterReadout {
        self.read();
        let mut readout = self.water();
        for _ in 0..calls {
            let mut due = steps;
            while due > 0 {
                let dropped = readout.dropped_seconds;
                self.admit(due);
                let mut waited = 0;
                while self.water().pending_seconds > 0.0 || self.read().pending {
                    assert!(waited < PATIENCE, "the water never ran");
                    std::thread::sleep(Duration::from_millis(2));
                    waited += 1;
                }
                readout = self.water();
                if readout.at_rest {
                    return readout;
                }
                due = ((readout.dropped_seconds - dropped) * 60.0).round() as u32;
            }
        }
        readout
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

/// A house in whose wall a hole was shot between two readings, a tenth of a
/// second apart, and where `put` was called in the same update for that hole.
/// All workers look for something to do before the update goes on with `then`.
fn put_in_a_new_hole(
    put: impl FnOnce(&NativeEngineApi, NativeVoxelPlaceHandle, [NativeVec3; 2]) -> i32,
    then: impl FnOnce(&NativeEngineApi, NativeVoxelPlaceHandle),
) -> House {
    let mut house = House::new();
    let other = house.call(|house, api| house.place_of(api));
    house.run(1);
    // A change that is read at once: the next is not due for a while.
    house.call(|house, api| house.edit(api, &[address(-5, 5, 5)], STONE));
    house.admit(1);
    house.step += 1;
    let facts = crate::ocean::tests::update(house.step, 1);
    house.services.begin_update_call(binding(), facts);
    let api = house.services.api();
    let hole: Vec<_> = (2..4)
        .flat_map(|y| (0..2).map(move |z| address(0, y, z)))
        .collect();
    house.edit(&api, &hole, 0);
    let within = [at(0.125, 0.75, 0.25), at(0.1, 0.2, 0.2)];
    assert_eq!(put(&api, house.place, within), ABI_OK);
    // A place that goes wakes them.
    let places = &api.voxel_place;
    let status = unsafe { (places.destroy)(places.context, other, std::ptr::null_mut()) };
    assert_eq!(status, ABI_OK);
    std::thread::sleep(Duration::from_millis(20));
    then(&api, house.place);
    house.finish();
    house.run(4);
    house
}

/// What a hole a voxel deep and two wide and high takes of it.
const POURED: f32 = 0.0625;

fn pour(
    api: &NativeEngineApi,
    place: NativeVoxelPlaceHandle,
    [center, half_extents]: [NativeVec3; 2],
) -> i32 {
    let pour = NativePlaceWaterPour {
        center,
        half_extents,
        volume: POURED,
    };
    let request = NativePlaceWaterPourRequest {
        place,
        pours: &pour,
        pours_len: 1,
    };
    let water = &api.place_water;
    unsafe { (water.pour)(water.context, &request, std::ptr::null_mut()) }
}

#[test]
fn water_poured_where_a_wall_just_went_is_not_lost() {
    let mut house = put_in_a_new_hole(pour, |_, _| {});
    let water = house.water();
    assert_eq!(water.lost, 0.0, "{water:?}");
    let volume = f64::from(POURED);
    assert!((water.volume - volume).abs() < 1.0e-9, "{water:?}");
}

#[test]
fn water_poured_where_a_wall_just_went_is_saved_by_the_same_update() {
    let mut kept = 0.0;
    put_in_a_new_hole(pour, |api, place| {
        let mut result = NativePlaceWaterSavedResult {
            saved: std::ptr::null(),
            saved_len: 0,
        };
        let water = &api.place_water;
        let status =
            unsafe { (water.save)(water.context, place, &mut result, std::ptr::null_mut()) };
        assert_eq!(status, ABI_OK);
        let saved = unsafe { std::slice::from_raw_parts(result.saved, result.saved_len) };
        kept = saved.iter().map(|part| part.volume).sum();
    });
    assert!((kept - f64::from(POURED)).abs() < 1.0e-9, "{kept}");
}

#[test]
fn smoke_puffed_where_a_wall_just_went_is_not_lost() {
    const GRAMS: f32 = 20.0;
    let puff = |api: &NativeEngineApi, place, [center, half_extents]: [NativeVec3; 2]| {
        let puff = NativeSmokePuff {
            center,
            half_extents,
            smoke: GRAMS,
            joules: 0.0,
            steam: 0.0,
        };
        let request = NativeSmokePuffsRequest {
            place,
            puffs: &puff,
            puffs_len: 1,
        };
        let smoke = &api.smoke;
        unsafe { (smoke.puff)(smoke.context, &request, std::ptr::null_mut()) }
    };
    let mut house = put_in_a_new_hole(puff, |_, _| {});
    let smoke = house.smoke();
    assert!(close(smoke.smoke_added as f32, GRAMS, 0.01), "{smoke:?}");
}

/// Smoke in a room that floods goes by the hole under its ceiling into the next:
/// none is under water, and what the water pushed out is there.
#[test]
fn a_room_that_floods_gives_its_smoke_to_the_next() {
    let mut house = House::new();
    house.call(|house, api| {
        let hole: Vec<_> = (8..10)
            .flat_map(|y| (-2..2).map(move |z| address(0, y, z)))
            .collect();
        house.edit(api, &hole, 0);
    });
    house.read();
    house.set_fire(2_000.0, 1.0);
    house.burn(20);
    house.set_fire(0.0, 0.0);
    let before = house.burn(1);
    let next = |house: &mut House| house.room(at(0.3, 0.3, -1.7), at(2.7, 2.7, 1.7)).0.smoke;
    let was = next(&mut house);
    let mut tank = TANK;
    (tank.center.y, tank.half_extents.y) = (1.0, 1.0);
    house.fill(tank);
    // The smoke and the water each have a worker: first until the water is
    // there, then until the smoke has run on with it.
    house.run(4);
    assert!(house.under(at(-1.5, 1.0, 0.0)).wet);
    house.burn(4);
    let under = house.sample(&[at(-1.5, 0.5, 0.0), at(-1.5, 1.6, 0.0)]);
    assert!(
        under.iter().all(|air| air.inside && air.smoke == 0.0),
        "{under:?}"
    );
    let (room, _) = house.room(at(-2.7, 0.3, -1.7), at(-0.1, 1.7, 1.7));
    assert_eq!(room.smoke, 0.0);
    let (after, is) = (house.smoke(), next(&mut house));
    println!("{was} g next door, {is} g after, of {before:?}");
    assert!(is > was + 0.3 * (before.smoke as f32 - was), "{after:?}");
    let held = after.smoke + after.smoke_vented + after.smoke_removed;
    assert!((held - after.smoke_added).abs() < 1e-6, "{after:?}");
}

/// A house by the water: a hole in the wall of its second room, and past it
/// ground up to the place's edge, walled in on both sides.
fn house_on_the_shore() -> House {
    let mut house = House::new();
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
    house
}

/// A field past the place's edge, up to so far out of it and between two
/// heights.
fn outside(
    id: u64,
    field: NativeWaterFieldHandle,
    out: f32,
    [low, high]: [f32; 2],
) -> NativePlaceWaterOutside {
    /// Just within the edge: beside the house the place is open below.
    const NEAR: f32 = 3.3;
    NativePlaceWaterOutside {
        id,
        center: at((NEAR + 3.5 + out) / 2.0, (low + high) / 2.0, 0.0),
        half_extents: at((3.5 + out - NEAR) / 2.0, (high - low) / 2.0, 2.2),
        field: NativeOptionalWaterField { field },
        ..NativePlaceWaterOutside::default()
    }
}

impl House {
    /// A field at the place's edge, 5 m out and 4 along it, whose rows along
    /// the edge have these heights and depths.
    fn field(&mut self, bed: [f32; 5], depth: [f32; 5]) -> NativeWaterFieldHandle {
        let rows = |of: [f32; 5]| [of; 4].concat();
        let (bed, depth) = (rows(bed), rows(depth));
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
        self.call(|_, api| {
            let water = &api.water_field;
            let (mut field, error) = (NativeWaterFieldHandle::default(), std::ptr::null_mut());
            let status = unsafe { (water.create)(water.context, &request, &mut field, error) };
            assert_eq!(status, ABI_OK);
            field
        })
    }

    /// Joins the place to a field up to so far out of its edge, by an outside
    /// of one id, or parts it from any.
    fn join(&mut self, field: Option<(NativeWaterFieldHandle, f32)>) {
        const ID: u64 = 7;
        let outside = field.map(|(field, out)| outside(ID, field, out, [-1.0, 3.0]));
        self.set_outsides(outside.as_slice(), &[ID][usize::from(outside.is_some())..]);
    }

    fn set_outsides(&mut self, outsides: &[NativePlaceWaterOutside], removed: &[u64]) {
        self.wet(|water, place| {
            let request = NativePlaceWaterOutsidesRequest {
                place,
                outsides: outsides.as_ptr(),
                outsides_len: outsides.len(),
                removed: removed.as_ptr(),
                removed_len: removed.len(),
            };
            unsafe { (water.set_outsides)(water.context, &request, std::ptr::null_mut()) }
        });
    }

    /// Rains on a field for so many metres of depth a second.
    fn rain(&mut self, field: NativeWaterFieldHandle, rate: f32) {
        self.call(|_, api| {
            let request = NativeWaterFieldSourcesRequest {
                field,
                uniform_rate: rate,
                cells: std::ptr::null(),
                cells_len: 0,
            };
            let (water, error) = (&api.water_field, std::ptr::null_mut());
            let mut readout = NativeWaterFieldReadout::default();
            let status =
                unsafe { (water.set_sources)(water.context, &request, &mut readout, error) };
            assert_eq!(status, ABI_OK);
        });
    }

    /// A field once it has done all it was given.
    fn beyond(&mut self, field: NativeWaterFieldHandle) -> NativeWaterFieldReadout {
        loop {
            let readout = self.call(|_, api| {
                let mut readout = NativeWaterFieldReadout::default();
                let water = &api.water_field;
                let error = std::ptr::null_mut();
                let status = unsafe { (water.read)(water.context, field, &mut readout, error) };
                assert_eq!(status, ABI_OK);
                readout
            });
            if readout.pending_seconds < 1.0e-6 {
                return readout;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Runs five steps more, saves the place's water and unloads the place in
    /// one call, and gives what was saved, m³, once the fields have run on.
    /// What crossed in those steps is not the field's yet: the worker tells of
    /// it just before that call, or `within` it.
    fn unload(&mut self, within: bool) -> f64 {
        const RUN: Duration = Duration::from_millis(40);
        self.admit(5);
        if !within {
            std::thread::sleep(RUN);
        }
        let saved = self.call(|house, api| {
            if within {
                std::thread::sleep(RUN);
            }
            let (water, places) = (&api.place_water, &api.voxel_place);
            let mut result = NativePlaceWaterSavedResult {
                saved: std::ptr::null(),
                saved_len: 0,
            };
            let error = std::ptr::null_mut();
            let status = unsafe { (water.save)(water.context, house.place, &mut result, error) };
            assert_eq!(status, ABI_OK);
            let saved = unsafe { std::slice::from_raw_parts(result.saved, result.saved_len) };
            let saved = saved.iter().map(|saved| saved.volume).sum();
            let status = unsafe { (places.destroy)(places.context, house.place, error) };
            assert_eq!(status, ABI_OK);
            saved
        });
        self.admit(1);
        saved
    }
}

/// A field past the edge comes in through a hole in the wall, and what the
/// place has the field has not. Then a drain takes both down.
#[test]
fn a_field_past_the_edge_floods_the_house_and_loses_what_it_gives() {
    const DEEP: f32 = 1.0;
    let mut house = house_on_the_shore();
    let field = house.field([FLOOR; 5], [DEEP; 5]);
    house.join(Some((field, 0.6)));
    let all = f64::from(DEEP) * 20.0;
    // Each side has the other's water some steps late, and yet they settle.
    let mut water = house.run_calls(1, 5);
    for _ in 0..480 {
        water = house.run_calls(1, 5);
        house.beyond(field);
    }
    let beyond = house.beyond(field);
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

/// How near the sum of a place's water and its fields' is to what there was:
/// their depths are f32.
const EXACT: f64 = 1.0e-4;

/// Half of what the outside covers is a bank that stands clear of the water.
#[test]
fn a_bank_beside_the_water_gives_none_and_does_not_raise_it() {
    const BANK: f32 = 3.0;
    let mut house = house_on_the_shore();
    let field = house.field([FLOOR, BANK, BANK, BANK, BANK], [1.5, 0.0, 0.0, 0.0, 0.0]);
    house.join(Some((field, 1.6)));
    for _ in 0..240 {
        house.run_calls(1, 5);
        house.beyond(field);
    }
    let level = f64::from(FLOOR) + house.beyond(field).volume / 4.0;
    let [_, room] = house.rooms();
    assert!(close(room.surface, level as f32, 0.04), "{room:?} {level}");
    assert!(room.volume > 2.0, "{room:?}");
    let saved = house.unload(false);
    let beyond = house.beyond(field);
    let sum = saved + beyond.volume;
    assert!((sum - 6.0).abs() < EXACT, "{sum} {saved} {beyond:?}");
    assert_eq!(beyond.wet_cells, 4);
}

#[test]
fn a_place_that_unloads_as_it_floods_leaves_the_field_what_it_did_not_save() {
    for (calls, within) in [(1, false), (1, true), (4, false), (4, true), (12, true)] {
        let mut house = house_on_the_shore();
        let field = house.field([FLOOR; 5], [1.0; 5]);
        house.join(Some((field, 0.6)));
        for _ in 0..calls {
            house.run_calls(1, 5);
        }
        let saved = house.unload(within);
        let sum = saved + house.beyond(field).volume;
        assert!(saved > 0.0 && (sum - 20.0).abs() < EXACT, "{sum} {saved}");
    }
}

/// The opening's lower half and its upper one, each an outside of its own over
/// the same cells of a field that stands above the opening, and is nearly
/// empty.
#[test]
fn openings_over_the_same_water_share_it() {
    /// Its fullest stays well under the walls beside the opening, 2 m high.
    const HIGH: f32 = 1.25;
    for (depth, rate) in [(0.01, 0.0), (0.05, 0.0), (0.4, 0.0), (0.01, 0.1)] {
        let mut house = house_on_the_shore();
        let field = house.field([HIGH; 5], [depth, 0.0, 0.0, 0.0, 0.0]);
        let halves = [(1, [0.0, 1.0]), (2, [1.0, 2.0])];
        let outsides = halves.map(|(id, heights)| outside(id, field, 0.6, heights));
        house.set_outsides(&outsides, &[]);
        // Before it rains, both have come to rest for want of water.
        for rate in [0.0, rate, 0.0] {
            house.rain(field, rate);
            for _ in 0..60 {
                house.run_calls(1, 5);
                house.beyond(field);
            }
        }
        let came = house.water().volume;
        let saved = house.unload(true);
        let beyond = house.beyond(field);
        let all = 4.0 * f64::from(depth) + beyond.source_volume;
        assert!(came > 0.8 * all, "{came} of {all}");
        let sum = saved + beyond.volume;
        assert!(
            (sum - all).abs() < EXACT,
            "{sum} of {all}: {saved} {beyond:?}"
        );
    }
}

/// A field that drains away while a place fills from it: what the place has, the
/// drain has not had.
#[test]
fn an_opening_and_a_drain_do_not_take_the_same_water() {
    for (depth, rate) in [(0.01, -1.0), (0.1, -0.05), (0.4, -0.2)] {
        let mut house = house_on_the_shore();
        let field = house.field([1.25; 5], [depth, 0.0, 0.0, 0.0, 0.0]);
        house.join(Some((field, 0.6)));
        house.run_calls(1, 5);
        house.rain(field, rate);
        for _ in 0..30 {
            house.run_calls(1, 5);
        }
        let saved = house.unload(true);
        let beyond = house.beyond(field);
        let sum = saved + beyond.volume + beyond.sink_volume;
        let all = 4.0 * f64::from(depth);
        assert!(saved > 0.0, "{saved} {beyond:?}");
        assert!(
            (sum - all).abs() < EXACT,
            "{sum} of {all}: {saved} {beyond:?}"
        );
    }
}

/// One field's place is taken by another's while the worker runs, and then by
/// none.
#[test]
fn an_outside_that_changes_hands_pays_each_field_its_own() {
    let mut house = house_on_the_shore();
    let fields = [1.0, 1.4].map(|depth| house.field([FLOOR; 5], [depth; 5]));
    for field in fields {
        house.join(Some((field, 0.6)));
        for _ in 0..4 {
            house.run_calls(1, 5);
        }
        house.admit(5);
    }
    house.join(None);
    while house.read().pending {
        std::thread::sleep(Duration::from_millis(1));
    }
    let kept = house.water().volume;
    // The fields take what came to them last as they run on.
    house.admit(1);
    let [first, second] = fields.map(|field| house.beyond(field).volume);
    assert!(first < 19.9 && second < 27.9, "{first} {second}");
    let sum = kept + first + second;
    assert!((sum - 48.0).abs() < EXACT, "{sum} {kept} {first} {second}");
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
    let place = WaterBodyId::Place(house.place.value);
    let body_of = |ops: &[RenderDiff]| {
        ops.iter().rev().find_map(|op| match op {
            RenderDiff::Environment(EnvironmentOp::SetWaterBody { id, body }) => {
                assert_eq!(*id, place);
                Some(body.clone())
            }
            _ => None,
        })
    };
    let body = body_of(&ops).expect("an eye in it is told where it stands");
    assert_eq!(body.origin, [-3.5, 0.0, -2.5]);
    // The two rooms, below the water of the first, above it and in the wall.
    let points = [
        [1.5, 0.7, 2.5],
        [5.5, 0.7, 2.5],
        [1.5, 1.7, 2.5],
        [3.5, 0.7, 2.5],
    ];
    let held = points.map(|point| body.water.holds(point));
    assert_eq!(held, [true, false, false, false]);
    assert!(close(body.water.drawn(1.5, 1.5, 2.5).unwrap(), 1.5, 0.01));

    house.call(|house, api| house.edit(api, &[address(0, 3, 0)], 0));
    house.run(2);
    // As it runs out, an eye in it finds the surface where the mesh has it.
    ops.clear();
    house.admit(15);
    for _ in 0..PATIENCE {
        house.services.begin_call(binding());
        take(&mut house, &mut ops);
        if mesh(&ops).is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let moving = mesh(&ops).expect("the water is drawn anew");
    let body = body_of(&ops).expect("with where it stands").water;
    let render_model::MeshPayloadSource::Inline {
        positions, indices, ..
    } = &moving.payload.source
    else {
        panic!("the mesh is not inline");
    };
    // What falls is the second part.
    let level = &moving.payload.groups[0];
    let indices = &indices[level.start as usize..][..level.count as usize];
    let (mut compared, mut slopes) = (0, false);
    for corners in indices.as_chunks::<3>().0 {
        let [a, b, c] = corners.map(|corner| &positions[3 * corner as usize..][..3]);
        let [ab, ac] = [b, c].map(|to| [0, 1, 2].map(|axis| to[axis] - a[axis]));
        let normal = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let up = normal[1] / normal.iter().map(|along| along * along).sum::<f32>().sqrt();
        // Not the skirts at its edges.
        if up > 0.3 {
            let [x, y, z] = [0, 1, 2].map(|axis| (a[axis] + b[axis] + c[axis]) / 3.0);
            let drawn = body.drawn(x, y, z).expect("the surface is found");
            assert!(close(drawn, y, 0.001), "{drawn} for {y} at {x}, {z}");
            compared += 1;
            slopes |= up < 0.999;
        }
    }
    assert!(compared > 50 && slopes, "{compared} compared, {slopes}");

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
    let gone = EnvironmentOp::RemoveWaterBody {
        id: WaterBodyId::Place(house.place.value),
    };
    assert!(ops.contains(&RenderDiff::Environment(gone)), "{ops:?}");
}

/// A room full to its ceiling has no surface to draw, and an eye in it is told
/// of its water all the same, until the last of it is gone, whatever it is
/// drawn with by then.
#[test]
fn a_room_full_to_its_ceiling_is_told_of_without_a_mesh() {
    let whole = NativePlaceWaterBox {
        center: at(-1.375, 1.5, 0.0),
        half_extents: at(1.5, 1.5, 1.9),
    };
    let mut house = House::new();
    let present = |house: &mut House| {
        house.call(|house, api| {
            let request = NativePlaceWaterPresentRequest {
                place: house.place,
                material: NativeOptionalMaterial {
                    material: material(api),
                },
                falls_material: NativeOptionalMaterial::default(),
                clear_slots: std::ptr::null(),
                clear_slots_len: 0,
                side_material: NativeOptionalMaterial::default(),
            };
            let water = &api.place_water;
            let error = std::ptr::null_mut();
            assert_eq!(
                unsafe { (water.present)(water.context, &request, error) },
                ABI_OK
            );
        });
    };
    present(&mut house);
    house.fill(whole);
    let full = house.run(40);
    assert_eq!(full.triangles, 0, "{full:?}");
    let eye = at(-1.4, 2.0, 0.0);
    assert!(house.under(eye).wet, "{full:?}");
    let told = house.drawn.iter().rev().find_map(|op| match op {
        EnvironmentOp::SetWaterBody { body, .. } => Some(body.clone()),
        EnvironmentOp::RemoveWaterBody { .. } => panic!("it is still there"),
        _ => None,
    });
    let told = told.expect("an eye in it is told");
    let at_eye = [eye.x + 3.5, eye.y, eye.z + 2.5];
    assert!(told.water.holds(at_eye));

    // With another material, and no water by the time that is drawn.
    present(&mut house);
    house.wet(|water, place| {
        let pour = NativePlaceWaterPour {
            center: whole.center,
            half_extents: whole.half_extents,
            volume: -100.0,
        };
        let request = NativePlaceWaterPourRequest {
            place,
            pours: &pour,
            pours_len: 1,
        };
        unsafe { (water.pour)(water.context, &request, std::ptr::null_mut()) }
    });
    let gone = house.run(40);
    assert!(gone.volume < 1e-6, "{gone:?}");
    house.read();
    let last = house.drawn.iter().rev().find(|op| {
        matches!(
            op,
            EnvironmentOp::SetWaterBody { .. } | EnvironmentOp::RemoveWaterBody { .. }
        )
    });
    assert!(
        matches!(last, Some(EnvironmentOp::RemoveWaterBody { .. })),
        "{last:?}"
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
            all_bodies: true,
            bodies: std::ptr::null(),
            bodies_len: 0,
        };
        let mut receipt = NativeDynamicsWaterReceipt::default();
        statuses
            .push(unsafe { (dynamics.set_water)(dynamics.context, &request, &mut receipt, error) });
        assert_eq!((receipt.places, receipt.planes, receipt.bodies), (1, 1, 0));
        // It takes those that come later too.
        for (body, x) in crates.iter_mut().zip([-1.4, 1.4]) {
            let mut request =
                crate::water_field::tests::floating_box(world, at(x, 1.6, 0.0), HALF, MASS);
            request.body.properties.gravity_scale = if x < 0.0 { 1.0 } else { 0.0 };
            statuses
                .push(unsafe { (dynamics.create_body)(dynamics.context, &request, body, error) });
        }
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

/// Another material than the house's, in its wall.
const GLASS: u32 = 7;
/// The voxels of a way through the wall, a metre wide and two high.
fn doorway() -> Vec<NativeVoxelAddress> {
    (1..9)
        .flat_map(|y| (-2..2).map(move |z| address(0, y, z)))
        .collect()
}

impl House {
    /// Says what a wall a voxel thick of a material stands against the water.
    fn stands(&mut self, material_slot: u32, pressure: f32) {
        self.wet(|water, place| {
            let matter = NativeBlastMatter {
                material_slot,
                pressure,
                ..NativeBlastMatter::default()
            };
            let request = NativePlaceWaterMattersRequest {
                place,
                matters: &matter,
                matters_len: 1,
                removed: std::ptr::null(),
                removed_len: 0,
            };
            unsafe { (water.set_matters)(water.context, &request, std::ptr::null_mut()) }
        });
    }

    fn breaks(&mut self) -> Vec<NativeBlastBreak> {
        let mut breaks = Vec::new();
        self.wet(|water, place| {
            let mut result = NativeBlastBreaksResult {
                breaks: std::ptr::null(),
                breaks_len: 0,
            };
            let error = std::ptr::null_mut();
            let status = unsafe { (water.read_breaks)(water.context, place, &mut result, error) };
            if result.breaks_len > 0 {
                let read = unsafe { std::slice::from_raw_parts(result.breaks, result.breaks_len) };
                breaks = read.to_vec();
            }
            status
        });
        breaks
    }
}

/// A pane in the wall gives way to the water of the one room, voxel by voxel,
/// and the water goes through as the product takes them away.
#[test]
fn a_pane_gives_way_to_the_water_behind_it_and_lets_it_through() {
    let mut house = House::new();
    house.call(|house, api| house.edit(api, &doorway(), GLASS));
    house.fill(TANK);
    let still = house.run(40);
    assert!(still.at_rest && still.broken == 0, "{still:?}");
    assert!(house.breaks().is_empty());

    // Said while the water has long stood there, it is told at once.
    house.stands(GLASS, 2_500.0);
    let broke = house.run(40);
    let breaks = house.breaks();
    assert!(broke.at_rest, "{broke:?}");
    assert!(!breaks.is_empty() && breaks.len() < 32, "{}", breaks.len());
    assert_eq!(broke.broken, breaks.len() as u64);
    for of in &breaks {
        assert_eq!(of.kind, NativeBlastBreakKind::Voxel);
        assert_eq!((of.material_slot, of.address.x, of.size), (GLASS, 0, 0.25));
        assert!(doorway().contains(&of.address), "{of:?}");
        assert_eq!(of.position.x, 0.125);
        assert!(of.velocity.x > 1.0 && of.velocity.y == 0.0, "{of:?}");
    }
    // Each once, and nothing is spent on it after.
    house.run(4);
    assert_eq!(house.water().time, broke.time);
    assert!(house.breaks().is_empty());

    let gone: Vec<_> = breaks.iter().map(|of| of.address).collect();
    house.call(|house, api| house.edit(api, &gone, 0));
    house.run(20);
    let [full, next] = house.rooms();
    assert!(
        next.volume > 0.5 && full.volume < still.volume as f32,
        "{next:?}"
    );
    assert!(balance(&house.water()).abs() < 1.0e-9);
}

/// A place goes while its water moves and the room behind a thick wall has just
/// changed. The next one, on the same worker, gets its water all the same.
#[test]
fn a_place_that_replaces_one_whose_water_moves_gets_its_own() {
    // Glass eight voxels thick, behind which a shelf parts the air in two. Its
    // sides are three cells apart.
    let block = |x: std::ops::Range<i64>, y: std::ops::Range<i64>| -> Vec<NativeVoxelAddress> {
        let across = x.flat_map(|x| y.clone().map(move |y| (x, y)));
        (across.flat_map(|(x, y)| (-7..7).map(move |z| address(x, y, z)))).collect()
    };
    let shelf = block(6..11, 5..6);
    let mut house = House::new();
    house.call(|house, api| {
        house.edit(api, &block(-2..6, 1..11), GLASS);
        house.edit(api, &shelf, STONE);
    });
    house.stands(GLASS, 1_000.0);
    house.fill(TANK);
    let still = house.run(40);
    assert!(still.at_rest && still.broken == 0, "{still:?}");

    house.call(|house, api| {
        house.edit(api, &shelf, 0);
        let more = [at(-1.5, 1.7, 0.0), at(0.5, 0.1, 0.5)];
        assert_eq!(pour(api, house.place, more), ABI_OK);
    });
    house.admit(15);
    // Time for the worker to begin with it, though not always to end.
    std::thread::sleep(Duration::from_millis(20));
    house.call(|house, api| {
        let places = &api.voxel_place;
        let error = std::ptr::null_mut();
        let status = unsafe { (places.destroy)(places.context, house.place, error) };
        assert_eq!(status, ABI_OK);
        house.place = house.place_of(api);
    });
    house.fill(TANK);
    let water = house.run(40);
    assert!(water.at_rest && water.time > 0.0, "{water:?}");
    // The room is nine voxels by fourteen now.
    let filled = 2.25 * 3.5 * 1.25;
    assert!(close(water.volume as f32, filled, 0.03), "{water:?}");
}

/// A shut door is pressed on as a whole, tells of itself once, and a new one in
/// its place stands or goes by itself.
#[test]
fn a_door_goes_whole_under_the_water_against_it() {
    let mut house = House::new();
    house.call(|house, api| house.edit(api, &doorway(), 0));
    let door = NativeVoxelPlaceSolid {
        id: 7,
        center: at(0.125, 1.25, 0.0),
        rotation: UNTURNED,
        half_extents: at(0.02, 1.0, 0.5),
        material_slot: GLASS,
    };
    house.set_solids(&[door], &[]);
    // 1.25 m of water against a door two metres high: 3,800 Pa on all of it.
    house.stands(GLASS, 4_500.0);
    house.fill(TANK);
    let still = house.run(40);
    assert!(still.at_rest && still.broken == 0, "{still:?}");
    // Too weak for a moment only: two looks a tenth of a second apart decide,
    // also where the water rests.
    house.stands(GLASS, 3_000.0);
    house.run_calls(8, 1);
    house.stands(GLASS, 4_500.0);
    let still = house.run(40);
    assert!(still.at_rest && still.broken == 0, "{still:?}");
    // To say the same again in every step takes nothing back.
    for _ in 0..20 {
        house.stands(GLASS, 3_000.0);
        house.run_calls(1, 1);
    }
    let breaks = house.breaks();
    assert_eq!(breaks.len(), 1, "{breaks:?}");
    // It went, whatever is said of its matter until another stands there.
    for stands in [3_000.0, 2_000.0, 3_000.0] {
        house.stands(GLASS, stands);
        house.run(40);
    }
    assert!(house.breaks().is_empty());
    assert_eq!(house.water().broken, 1);
    let NativeBlastBreak {
        kind,
        id,
        size,
        position,
        velocity,
        ..
    } = breaks[0];
    assert_eq!((kind, id, size), (NativeBlastBreakKind::Solid, 7, 0.0));
    assert!(
        close(position.y, 1.25, 0.001) && velocity.x > 1.0,
        "{velocity:?}"
    );

    house.set_solids(&[], &[7]);
    house.run(400);
    let [one, other] = house.rooms();
    assert!(close(one.surface, other.surface, 0.05), "{one:?} {other:?}");
    // Between two waters that stand alike it stands.
    house.set_solids(&[door], &[]);
    house.run(40);
    assert!(house.breaks().is_empty());
    assert_eq!(house.water().broken, 1);
}

/// A voxel body that stands as a wall is pressed on as the session's voxels are.
#[test]
fn a_body_in_a_doorway_gives_way_too() {
    let mut house = House::new();
    house.call(|house, api| house.edit(api, &doorway(), 0));
    let wall = house.body(at(0.0, 0.25, -0.5), [1, 8, 4], true);
    house.stands(STONE, 2_500.0);
    house.fill(TANK);
    house.run(8);
    let breaks = house.breaks();
    let of_wall = |of: &&NativeBlastBreak| of.kind == NativeBlastBreakKind::Body;
    let bodies: Vec<_> = breaks.iter().filter(of_wall).collect();
    assert!(!bodies.is_empty(), "{breaks:?}");
    for of in bodies {
        assert_eq!(
            (of.id, of.size, of.material_slot),
            (wall.value, 0.25, STONE)
        );
    }
}
