//! What a shock reaches in the house of the places' tests: two puddles in one
//! of its rooms, with a kerb a voxel high between them.

use super::*;

const IRON: u32 = 4;
/// On the floor of the room of low x, to either side of the kerb.
const PUDDLES: [f32; 2] = [-2.0, -0.7];
/// Over the kerb and the water beside it.
const ACROSS: [i64; 3] = [-7, -6, -5];

impl House {
    fn with_puddles() -> Self {
        let mut house = Self::new();
        let kerb: Vec<_> = (-7..7).map(|z| address(-6, 1, z)).collect();
        house.call(|house, api| house.edit(api, &kerb, STONE));
        let boxes = [[-2.75, -1.5], [-1.25, 0.0]].map(|[min, max]| NativePlaceWaterBox {
            center: at((min + max) / 2.0, 0.35, 0.0),
            half_extents: at((max - min) / 2.0, 0.1, 1.75),
        });
        house.call(|house, api| {
            let request = NativePlaceWaterFillRequest {
                place: house.place,
                boxes: boxes.as_ptr(),
                boxes_len: boxes.len(),
            };
            let water = &api.place_water;
            let status = unsafe { (water.fill)(water.context, &request, std::ptr::null_mut()) };
            assert_eq!(status, ABI_OK);
        });
        house.read();
        house
    }

    /// Strikes the first puddle and says how far off it comes to the second,
    /// if it does, and all that it reaches.
    fn shock(&mut self, conducting: &[u32]) -> (Option<f32>, Vec<NativeVoxelPlaceShocked>) {
        self.read();
        let [struck, second] = PUDDLES.map(|x| at(x, 0.4, 0.0));
        let beyond_the_wall = at(1.5, 0.4, 0.0);
        let points = [struck, second, beyond_the_wall];
        self.call(|house, api| {
            let request = NativeVoxelPlaceShockRequest {
                place: house.place,
                from: struck,
                reach: 20.0,
                conducting_slots: conducting.as_ptr(),
                conducting_slots_len: conducting.len(),
                water_depth: 0.0,
                touch: 0.0,
                points: points.as_ptr(),
                points_len: points.len(),
            };
            let mut result = NativeVoxelPlaceShockResult {
                shocked: std::ptr::null(),
                shocked_len: 0,
                points: std::ptr::null(),
                points_len: 0,
            };
            let place = &api.voxel_place;
            let error = std::ptr::null_mut();
            let status =
                unsafe { (place.trace_shock)(place.context, &request, &mut result, error) };
            assert_eq!(status, ABI_OK);
            let points = unsafe { std::slice::from_raw_parts(result.points, result.points_len) };
            let shocked = unsafe { std::slice::from_raw_parts(result.shocked, result.shocked_len) };
            let [struck, second, beyond_the_wall] = points else {
                panic!("{points:?}")
            };
            assert!(struck.reached && struck.distance < 0.1, "{struck:?}");
            assert!(!beyond_the_wall.reached);
            (second.reached.then_some(second.distance), shocked.to_vec())
        })
    }
}

#[test]
fn a_puddle_is_struck_from_the_next_by_what_lies_across_the_kerb_and_conducts() {
    let mut house = House::with_puddles();
    let across = ACROSS.map(|x| address(x, 2, 0));
    let (second, alone) = house.shock(&[IRON, GRATING]);
    assert_eq!(second, None);
    // One puddle of 1.25 by 3.5 m, by the cell, on its water.
    assert!(alone.len() >= 4 && alone.is_sorted_by(|one, other| one.distance <= other.distance));
    for place in &alone {
        assert_eq!(place.kind, NativeVoxelPlaceShockedKind::Surface);
        assert!(
            place.at.x < -1.5 && (place.at.y - 0.45).abs() < 0.02,
            "{place:?}"
        );
    }
    // The grating is air to the water, and iron too when it is asked for.
    for (slot, conducts) in [(GRATING, true), (IRON, true), (STONE, false)] {
        house.call(|house, api| house.edit(api, &across, slot));
        let (second, all) = house.shock(&[IRON, GRATING]);
        assert_eq!(second.is_some(), conducts, "slot {slot}");
        if let Some(distance) = second {
            assert!((1.3..1.8).contains(&distance), "{distance}");
            assert!(all.len() > alone.len());
            assert_eq!(house.shock(&[]).0, None);
        }
        house.call(|house, api| house.edit(api, &across, 0));
        assert_eq!(house.shock(&[IRON, GRATING]).0, None);
    }
}

#[test]
fn an_iron_bar_set_across_the_kerb_carries_it_until_it_is_moved() {
    let mut house = House::with_puddles();
    for slot in [IRON, GRATING] {
        for (z, touches) in [(0.0, true), (4.0, false), (1.0, true)] {
            let bar = NativeVoxelPlaceSolid {
                id: 9,
                center: at(-1.375, 0.55, z),
                rotation: NativeQuat {
                    w: 1.0,
                    ..NativeQuat::default()
                },
                half_extents: at(0.4, 0.13, 0.13),
                material_slot: slot,
            };
            house.set_solids(&[bar], &[]);
            let (second, _) = house.shock(&[IRON, GRATING]);
            assert_eq!(second.is_some(), touches, "slot {slot} at {z}");
        }
        house.set_solids(&[], &[9]);
        assert_eq!(house.shock(&[IRON, GRATING]).0, None);
    }
}
