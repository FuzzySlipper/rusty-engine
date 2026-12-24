use std::ptr::null_mut;

use svc_ground_marks::Marks as Drawn;

use super::*;
use crate::composition::{EngineServiceSet, ABI_OK};
use crate::heightfield::tests::material_from;
use crate::ocean::tests::{binding, services, update};
use crate::operation_diagnostics::{empty_receipt, receipt_codes};

/// Runs `act` as one update of the product, and says what it told the
/// renderer of the marks.
fn told(
    services: &mut EngineServiceSet,
    step: u64,
    act: impl FnOnce(&NativeEngineApi),
) -> Vec<EnvironmentOp> {
    services.begin_update_call(binding(), update(step, 1));
    let api = services.api();
    act(&api);
    let mut call = services.finish_call().expect("update");
    call.take_output()
        .frames
        .into_iter()
        .flat_map(|frame| frame.ops)
        .filter_map(|op| match op {
            RenderDiff::Environment(op) => Some(op),
            _ => None,
        })
        .collect()
}

fn at(x: f32, y: f32, z: f32) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

fn snow(marks: NativeGroundMarksHandle, api: &NativeGroundMarksApi) {
    soft(marks, api, 1);
}

fn soft(marks: NativeGroundMarksHandle, api: &NativeGroundMarksApi, id: u32) {
    let ground = NativeSoftGround {
        id,
        depth: 0.3,
        firm: 0.1,
        rim: 0.2,
        slope: 3.0,
        pressed_color: NativeColor {
            r: 0.8,
            g: 0.8,
            b: 0.9,
            a: 1.0,
        },
        pressed_roughness: 0.6,
        water: 0.0,
    };
    let request = NativeSoftGroundsRequest {
        marks,
        grounds: &ground,
        grounds_len: 1,
    };
    assert_eq!(
        unsafe { (api.set_grounds)(api.context, &request, null_mut()) },
        ABI_OK
    );
}

/// A box a decimetre a side, pressed 5 cm in.
fn boxed(position: NativeVec3) -> NativeGroundPress {
    NativeGroundPress {
        ground: 1,
        position,
        half_extents: at(0.05, 0.05, 0.05),
        sink: 0.05,
        ..NativeGroundPress::default()
    }
}

fn press(
    api: &NativeGroundMarksApi,
    marks: NativeGroundMarksHandle,
    presses: &[NativeGroundPress],
) -> Vec<NativeGroundPressed> {
    let request = NativeGroundPressesRequest {
        marks,
        presses: presses.as_ptr(),
        presses_len: presses.len(),
    };
    unsafe {
        let mut result = std::mem::zeroed();
        assert_eq!(
            (api.press)(api.context, &request, &mut result, null_mut()),
            ABI_OK
        );
        std::slice::from_raw_parts(result.pressed, result.pressed_len).to_vec()
    }
}

fn sample(
    api: &NativeGroundMarksApi,
    marks: NativeGroundMarksHandle,
    point: NativeVec3,
) -> NativeGroundMark {
    let request = NativeGroundMarksSampleRequest {
        marks,
        points: &point,
        points_len: 1,
    };
    unsafe {
        let mut result = std::mem::zeroed();
        assert_eq!(
            (api.sample)(api.context, &request, &mut result, null_mut()),
            ABI_OK
        );
        *result.marks
    }
}

fn create(
    api: &NativeGroundMarksApi,
    request: &NativeGroundMarksCreateRequest,
) -> NativeGroundMarksHandle {
    let mut marks = NativeGroundMarksHandle::default();
    assert_eq!(
        unsafe { (api.create)(api.context, request, &mut marks, null_mut()) },
        ABI_OK
    );
    marks
}

fn tiles(ops: &[EnvironmentOp]) -> (Vec<(TileKey, Arc<Drawn>)>, Vec<TileKey>) {
    let (mut set, mut removed) = (Vec::new(), Vec::new());
    for op in ops {
        match op {
            EnvironmentOp::SetMarkTile { id, tile } => set.push((*id, tile.clone())),
            EnvironmentOp::RemoveMarkTile { id } => removed.push(*id),
            _ => {}
        }
    }
    (set, removed)
}

#[test]
fn a_mark_reads_back_in_its_call_and_fills_again() {
    let mut services = services();
    let mut marks = NativeGroundMarksHandle::default();
    told(&mut services, 1, |api| {
        let api = &api.ground_marks;
        marks = create(
            api,
            &NativeGroundMarksCreateRequest {
                origin: at(10.0, 2.0, -4.0),
                ..NativeGroundMarksCreateRequest::default()
            },
        );
        snow(marks, api);
        let here = at(12.0, 2.5, -1.0);
        let pressed = press(api, marks, &[boxed(here), boxed(here)]);
        // About 100 square centimetres by 5 cm, with its slumped sides, and
        // nothing the second time.
        assert!((4e-4..9e-4).contains(&pressed[0].volume), "{pressed:?}");
        assert_eq!(pressed[1], NativeGroundPressed::default());
        let mark = sample(api, marks, here);
        assert!((mark.pressed - 0.05).abs() < 1e-3, "{mark:?}");
        assert_eq!(mark.ground, 1);
        assert_eq!(
            sample(api, marks, at(20.0, 2.5, -1.0)),
            NativeGroundMark::default()
        );
        let fill = |metres| NativeGroundFillRequest {
            marks,
            ground: 1,
            metres,
        };
        assert_eq!(
            unsafe { (api.fill)(api.context, &fill(0.02), null_mut()) },
            ABI_OK
        );
        let mark = sample(api, marks, here);
        assert!((mark.pressed - 0.03).abs() < 1e-3, "{mark:?}");
        assert_eq!(
            unsafe { (api.fill)(api.context, &fill(0.04), null_mut()) },
            ABI_OK
        );
        assert_eq!(sample(api, marks, here), NativeGroundMark::default());
    });
}

#[test]
fn an_area_has_the_mark_that_a_point_has_in_every_cell() {
    let mut services = services();
    told(&mut services, 1, |api| {
        let api = &api.ground_marks;
        let marks = create(api, &NativeGroundMarksCreateRequest::default());
        snow(marks, api);
        soft(marks, api, 2);
        // As deep in either, over an edge between tiles.
        let mud = NativeGroundPress {
            ground: 2,
            ..boxed(at(1.9, 0.0, 0.5))
        };
        press(api, marks, &[boxed(at(1.5, 0.0, 0.5)), mud]);
        let (width, length) = (32_u32, 20_u32);
        let request = NativeGroundMarksAreaRequest {
            marks,
            corner: at(1.31, 0.0, 0.26),
            width,
            length,
        };
        let cells = unsafe {
            let mut result = std::mem::zeroed::<NativeGroundMarksSamplesResult>();
            assert_eq!(
                (api.sample_area)(api.context, &request, &mut result, null_mut()),
                ABI_OK
            );
            std::slice::from_raw_parts(result.marks, result.marks_len).to_vec()
        };
        assert_eq!(cells.len(), (width * length) as usize);
        for (cell, mark) in cells.iter().enumerate() {
            let (x, z) = (cell as u32 % width, cell as u32 / width);
            // The corner is in cell 52 by 10; a cell's own middle.
            let middle = [52 + x, 10 + z].map(|cell| (cell as f32 + 0.5) * 0.025);
            let point = sample(api, marks, at(middle[0], 0.0, middle[1]));
            assert_eq!(*mark, point, "{x} {z}");
        }
        for ground in [1, 2] {
            let own = || cells.iter().filter(|mark| mark.ground == ground);
            assert!(own().any(|mark| (mark.pressed - 0.05).abs() < 1e-3));
            assert!(own().any(|mark| mark.rim > 1e-3 && mark.pressed == 0.0));
        }
        assert!(cells.iter().any(|mark| mark.ground == 0));
    });
}

#[test]
fn a_scene_is_told_of_the_marks_it_shows_as_they_change() {
    let mut services = services();
    let mut marks = [NativeGroundMarksHandle::default(); 2];
    let here = at(0.4, 0.0, 0.4);
    let material = &mut String::new();
    let ops = told(&mut services, 1, |api| {
        let handle = material_from(api, |_| {});
        let api = &api.ground_marks;
        for marks in &mut marks {
            *marks = create(api, &NativeGroundMarksCreateRequest::default());
            snow(*marks, api);
        }
        press(api, marks[0], &[boxed(here)]);
        press(api, marks[1], &[boxed(here), boxed(at(5.0, 0.0, 0.4))]);
        let surface = NativeSoftSurface {
            material: handle,
            layer: 2,
            ground: 1,
        };
        let request = NativeSoftSurfacesRequest {
            marks: marks[0],
            surfaces: &surface,
            surfaces_len: 1,
            snow: 1,
            texels_per_metre: 32.0,
        };
        assert_eq!(
            unsafe { (api.set_surfaces)(api.context, &request, null_mut()) },
            ABI_OK
        );
        *material = format!("{}", handle.value);
    });
    assert_eq!(ops, [], "marks nobody shows are gameplay's alone");

    let show = |marks: NativeGroundMarksHandle| {
        move |api: &NativeEngineApi| {
            let api = &api.ground_marks;
            assert_eq!(
                unsafe { (api.show)(api.context, marks, null_mut()) },
                ABI_OK
            );
        }
    };
    let ops = told(&mut services, 2, show(marks[0]));
    let [EnvironmentOp::SetGroundMarks { marks: Some(shown) }, EnvironmentOp::SetMarkTile { tile, .. }] =
        ops.as_slice()
    else {
        panic!("{ops:?}");
    };
    assert_eq!((shown.grounds[0].depth, shown.snow), (0.3, 1));
    let (id, layers) = shown.surfaces.first_key_value().expect("a soft material");
    assert!(id.ends_with(material.as_str()), "{id}");
    assert_eq!((layers[1], layers[2]), (0, 1));
    assert!(tile.0.iter().any(|cell| *cell != 0));

    // What stands still is not told again, and a press only of its tile.
    assert_eq!(told(&mut services, 3, |_| {}), []);
    let ops = told(&mut services, 4, |api| {
        press(&api.ground_marks, marks[0], &[boxed(at(3.0, 0.0, 0.4))]);
    });
    assert_eq!(ops.len(), 1, "{ops:?}");
    let (first, second) = (id_of(0), id_of(1));
    assert_eq!(tiles(&ops).0[0].0, second);

    // Others in their place: the tiles of the first go, and theirs come.
    let ops = told(&mut services, 5, show(marks[1]));
    let (set, removed) = tiles(&ops);
    assert_eq!(removed, [first, second]);
    let set: Vec<TileKey> = set.into_iter().map(|(id, _)| id).collect();
    assert_eq!(set, [first, id_of(3)]);

    let ops = told(&mut services, 6, |api| {
        let api = &api.ground_marks;
        assert_eq!(
            unsafe { (api.destroy)(api.context, marks[1], null_mut()) },
            ABI_OK
        );
    });
    assert_eq!(tiles(&ops).1, [first, id_of(3)]);
    assert!(ops.contains(&EnvironmentOp::SetGroundMarks { marks: None }));
}

fn id_of(x: i32) -> TileKey {
    TileKey { level: 0, z: 0, x }
}

#[test]
fn marks_are_saved_and_come_back_and_stamps_press_their_own_shape() {
    let mut services = services();
    told(&mut services, 1, |api| {
        let api = &api.ground_marks;
        let request = NativeGroundMarksCreateRequest::default();
        let marks = create(api, &request);
        snow(marks, api);
        // Its left half stands 3 cm higher than its right.
        let relief: Vec<f32> = (0..64)
            .map(|cell| if cell % 8 < 4 { 0.03 } else { 0.0 })
            .collect();
        let stamp = NativeGroundStampRequest {
            marks,
            id: 4,
            across: 8,
            along: 8,
            relief: relief.as_ptr(),
            relief_len: relief.len(),
        };
        assert_eq!(
            unsafe { (api.set_stamp)(api.context, &stamp, null_mut()) },
            ABI_OK
        );
        let stamped = NativeGroundPress {
            shape: NativeGroundPressShape::Stamp,
            stamp: 4,
            half_extents: at(0.2, 0.0, 0.2),
            ..boxed(at(1.0, 0.0, 1.0))
        };
        press(api, marks, &[stamped]);
        let deep = |marks, x| sample(api, marks, at(x, 0.0, 1.0)).pressed;
        assert!(
            (deep(marks, 0.88) - 0.02).abs() < 2e-3,
            "{}",
            deep(marks, 0.88)
        );
        assert!(
            (deep(marks, 1.12) - 0.05).abs() < 2e-3,
            "{}",
            deep(marks, 1.12)
        );

        let captured = unsafe {
            let mut result = std::mem::zeroed::<NativeByteResult>();
            assert_eq!(
                (api.capture)(api.context, marks, &mut result, null_mut()),
                ABI_OK
            );
            std::slice::from_raw_parts(result.bytes, result.len).to_vec()
        };
        let restore = |marks| {
            let request = NativeGroundMarksRestoreRequest {
                marks,
                captured: NativeByteSlice {
                    bytes: captured.as_ptr(),
                    len: captured.len(),
                },
            };
            let mut receipt = empty_receipt();
            let answer = unsafe { (api.restore)(api.context, &request, &mut receipt) };
            (answer, receipt_codes(&receipt))
        };
        let again = create(api, &request);
        assert_eq!(restore(again), (ABI_OK, vec![]));
        assert_eq!(deep(again, 1.12), deep(marks, 1.12));
        let coarse = create(
            api,
            &NativeGroundMarksCreateRequest {
                cell_size: 0.05,
                ..request
            },
        );
        assert_eq!(restore(coarse), (0, vec!["CSHARP_GROUND_MARKS".to_owned()]));
    });
}
