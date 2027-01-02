use super::*;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};
use render_model::{EnvironmentOp, RenderDiff};
use render_presentation::{AudioProjectionOp, Bang, PresentationOp};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use std::time::Duration;

#[path = "voxel_place_blast_tests.rs"]
mod blast;
#[path = "voxel_place_shock_tests.rs"]
mod shock;
#[path = "voxel_place_water_tests.rs"]
mod water;

const STONE: u32 = 3;
/// What things go through as they do through air.
const GRATING: u32 = 5;
/// Calls a worker may take to publish, 2 ms apart.
const PATIENCE: u32 = 30_000;

/// A session of quarter-metre voxels with a hollow house of 24 by 12 by 16
/// about its origin, a wall across it, and a place around it.
struct House {
    services: EngineServiceSet,
    session: NativeSpatialSessionHandle,
    place: NativeVoxelPlaceHandle,
    step: u64,
    /// What its calls did to the scene.
    drawn: Vec<EnvironmentOp>,
    /// What went off in them, as told to what plays sounds.
    bangs: Vec<Bang>,
}

fn binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

fn at(x: f32, y: f32, z: f32) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

fn address(x: i64, y: i64, z: i64) -> NativeVoxelAddress {
    NativeVoxelAddress { x, y, z }
}

impl House {
    fn new() -> Self {
        let services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        let mut house = Self {
            services,
            session: NativeSpatialSessionHandle::default(),
            place: NativeVoxelPlaceHandle::default(),
            step: 0,
            drawn: Vec::new(),
            bangs: Vec::new(),
        };
        house.call(|house, api| {
            let config = NativeSpatialSessionConfig {
                collision_voxel_size: 0.25,
                collision_chunk_size: 16,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            };
            let error = std::ptr::null_mut();
            let spatial = &api.spatial;
            let status = unsafe {
                (spatial.create_session)(spatial.context, config, &mut house.session, error)
            };
            assert_eq!(status, ABI_OK);
            let mut walls = Vec::new();
            for z in -8..8 {
                for y in 0..12 {
                    for x in -12..12 {
                        let shell =
                            [-12, 11].contains(&x) || [0, 11].contains(&y) || [-8, 7].contains(&z);
                        if shell || x == 0 {
                            walls.push(address(x, y, z));
                        }
                    }
                }
            }
            house.edit(api, &walls, STONE);
            house.place = house.place_of(api);
        });
        house
    }

    /// Another place of the same voxels.
    fn place_of(&self, api: &NativeEngineApi) -> NativeVoxelPlaceHandle {
        let request = NativeVoxelPlaceCreateRequest {
            session: self.session,
            min: address(-14, 0, -10),
            size_x: 27,
            size_y: 14,
            size_z: 20,
            cell: 0,
            subdivide: 0,
            open_slots: &GRATING,
            open_slots_len: 1,
        };
        let (places, mut place) = (&api.voxel_place, NativeVoxelPlaceHandle::default());
        let status =
            unsafe { (places.create)(places.context, &request, &mut place, std::ptr::null_mut()) };
        assert_eq!(status, ABI_OK);
        place
    }

    fn call<R>(&mut self, calls: impl FnOnce(&mut Self, &NativeEngineApi) -> R) -> R {
        self.services.begin_call(binding());
        let api = self.services.api();
        let result = calls(self, &api);
        self.finish();
        result
    }

    fn finish(&mut self) {
        let mut call = self.services.finish_call().expect("a call");
        let output = call.take_output();
        let ops = output.presentation.into_iter().flat_map(|frame| frame.ops);
        self.bangs.extend(ops.flat_map(|op| match op {
            PresentationOp::Audio {
                op: AudioProjectionOp::Bangs { bangs, .. },
                ..
            } => bangs,
            _ => Vec::new(),
        }));
        let ops = output.frames.into_iter().flat_map(|frame| frame.ops);
        self.drawn.extend(ops.filter_map(|op| match op {
            RenderDiff::Environment(op) => Some(op),
            _ => None,
        }));
    }

    /// Admits a second at a time, waiting for the worker after each, and gives
    /// what is there at the end. What a busy machine drops of a second is
    /// admitted again.
    fn burn(&mut self, seconds: u64) -> NativeSmokeReadout {
        let mut readout = self.smoke();
        for _ in 0..seconds {
            let due = readout.time + 1.0;
            let mut waited = 0;
            loop {
                self.admit(((due - readout.time) * 60.0 - 1e-6).ceil() as u32);
                readout = self.smoke();
                while readout.pending_seconds > 0.0 {
                    assert!(waited < PATIENCE, "the smoke never ran");
                    std::thread::sleep(Duration::from_millis(2));
                    waited += 1;
                    readout = self.smoke();
                }
                if readout.at_rest || readout.time > due - 1e-6 {
                    break;
                }
            }
        }
        readout
    }

    /// Admits steps and does not wait for the workers.
    fn admit(&mut self, steps: u32) {
        self.step += u64::from(steps);
        let facts = crate::ocean::tests::update(self.step, steps);
        self.services.begin_update_call(binding(), facts);
        self.finish();
    }

    fn smoke(&mut self) -> NativeSmokeReadout {
        self.call(|house, api| {
            let mut readout = NativeSmokeReadout::default();
            let smoke = &api.smoke;
            let error = std::ptr::null_mut();
            let status = unsafe { (smoke.read)(smoke.context, house.place, &mut readout, error) };
            assert_eq!(status, ABI_OK);
            readout
        })
    }

    fn set_fire(&mut self, watts: f32, smoke: f32) {
        self.call(|house, api| {
            let fire = NativeSmokeSource {
                id: 1,
                center: at(-1.5, 0.6, 0.0),
                half_extents: at(0.3, 0.3, 0.3),
                watts,
                smoke,
                radiant: 0.0,
                steam: 0.0,
            };
            let request = NativeSmokeSourcesRequest {
                place: house.place,
                sources: &fire,
                sources_len: 1,
                removed: std::ptr::null(),
                removed_len: 0,
            };
            let smoke = &api.smoke;
            let error = std::ptr::null_mut();
            let status = unsafe { (smoke.set_sources)(smoke.context, &request, error) };
            assert_eq!(status, ABI_OK);
        });
    }

    fn sample(&mut self, points: &[NativeVec3]) -> Vec<NativeSmokeSample> {
        self.call(|house, api| {
            let request = NativeSmokeSampleRequest {
                place: house.place,
                points: points.as_ptr(),
                points_len: points.len(),
            };
            let mut result = NativeSmokeSamplesResult {
                samples: std::ptr::null(),
                samples_len: 0,
            };
            let smoke = &api.smoke;
            let error = std::ptr::null_mut();
            let status = unsafe { (smoke.sample)(smoke.context, &request, &mut result, error) };
            assert_eq!(status, ABI_OK);
            unsafe { std::slice::from_raw_parts(result.samples, result.samples_len) }.to_vec()
        })
    }

    /// The smoke of a box, and the light that gets through it along x.
    fn room(&mut self, min: NativeVec3, max: NativeVec3) -> (NativeSmokeRoom, NativeSmokeLine) {
        self.call(|house, api| {
            let place = house.place;
            let (mut room, mut line) = Default::default();
            let smoke = &api.smoke;
            let error = std::ptr::null_mut();
            let box_request = NativeSmokeRoomRequest { place, min, max };
            let y = (min.y + max.y) * 0.5;
            let line_request = NativeSmokeLineRequest {
                place,
                from: at(min.x, y, 0.0),
                to: at(max.x, y, 0.0),
            };
            let statuses = unsafe {
                [
                    (smoke.read_room)(smoke.context, &box_request, &mut room, error),
                    (smoke.read_along)(smoke.context, &line_request, &mut line, error),
                ]
            };
            assert_eq!(statuses, [ABI_OK; 2]);
            (room, line)
        })
    }

    /// Fills voxels with `material_slot`, or clears them where it is 0.
    fn edit(&self, api: &NativeEngineApi, voxels: &[NativeVoxelAddress], material_slot: u32) {
        let edits: Vec<_> = voxels
            .iter()
            .map(|address| NativeVoxelEdit {
                state: 0,
                kind: if material_slot == 0 {
                    NativeVoxelEditKind::Clear
                } else {
                    NativeVoxelEditKind::Set
                },
                address: *address,
                material_slot,
            })
            .collect();
        let transaction = NativeVoxelEditTransaction {
            session: self.session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            ..Default::default()
        };
        let mut receipt = NativeVoxelEditReceipt::default();
        let voxel = &api.voxel;
        let status = unsafe {
            (voxel.apply_edits)(
                voxel.context,
                &transaction,
                &mut receipt,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, ABI_OK);
    }

    fn set_solids(&mut self, solids: &[NativeVoxelPlaceSolid], removed: &[u64]) {
        self.call(|house, api| {
            let request = NativeVoxelPlaceSolidsRequest {
                place: house.place,
                solids: solids.as_ptr(),
                solids_len: solids.len(),
                removed: removed.as_ptr(),
                removed_len: removed.len(),
            };
            let place = &api.voxel_place;
            let status =
                unsafe { (place.set_solids)(place.context, &request, std::ptr::null_mut()) };
            assert_eq!(status, ABI_OK);
        });
    }

    /// The place once every change so far is read.
    fn read(&mut self) -> NativeVoxelPlaceReadout {
        for _ in 0..PATIENCE {
            let readout = self.call(|house, api| {
                let mut readout = NativeVoxelPlaceReadout::default();
                let place = &api.voxel_place;
                let error = std::ptr::null_mut();
                let status =
                    unsafe { (place.read)(place.context, house.place, &mut readout, error) };
                assert_eq!(status, ABI_OK);
                readout
            });
            if !readout.pending {
                return readout;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("the place was never read");
    }
}

#[test]
fn a_place_reads_its_sessions_voxels_and_only_what_an_edit_or_a_door_changed_after() {
    let mut house = House::new();
    let first = house.read();
    // Metre cells of four voxels, the box grown to whole ones.
    assert_eq!(
        (first.cells_x, first.cells_y, first.cells_z, first.cell_size),
        (7, 4, 5, 1.0)
    );
    assert_eq!((first.size_x, first.size_y, first.size_z), (28, 16, 20));
    assert_eq!((first.reads, first.cells_read), (1, 7 * 4 * 5));

    // Nothing is read while nothing changes there.
    house.call(|house, api| house.edit(api, &[address(200, 0, 0)], STONE));
    assert_eq!(house.read().reads, 1);

    // A doorway in the wall opens a way, a door of a few centimetres shuts it.
    let doorway: Vec<_> = (1..9)
        .flat_map(|y| (-2..2).map(move |z| address(0, y, z)))
        .collect();
    house.call(|house, api| house.edit(api, &doorway, 0));
    let open = house.read();
    assert_eq!(open.reads, 2);
    assert!(open.cells_read < first.cells_read, "{open:?}");
    assert!(open.openings > first.openings, "{open:?}");

    let door = NativeVoxelPlaceSolid {
        id: 1,
        center: NativeVec3 {
            x: 0.125,
            y: 1.25,
            z: 0.0,
        },
        rotation: NativeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        half_extents: NativeVec3 {
            x: 0.02,
            y: 1.0,
            z: 0.5,
        },
        material_slot: STONE,
    };
    house.set_solids(&[door], &[]);
    let shut = house.read();
    assert_eq!((shut.reads, shut.openings), (3, first.openings));
    house.set_solids(&[], &[1]);
    let again = house.read();
    assert_eq!(
        (again.pockets, again.openings),
        (open.pockets, open.openings)
    );
}

#[test]
fn a_cold_store_reads_colder_than_the_outside_everywhere_and_its_draught() {
    let mut house = House::new();
    house.read();
    house.set_fire(-2000.0, 0.0);
    house.burn(20);
    let room = house.room(at(-2.75, 0.25, -1.75), at(0.0, 2.75, 1.75)).0;
    assert!(room.warmest < 0.0 && room.warmth < room.warmest, "{room:?}");
    assert!(room.fastest > 0.01, "{room:?}");

    let point = at(-1.4, 0.4, 0.6);
    let air = house.sample(&[point])[0];
    let near = |by: f32| at(point.x + by, point.y + by, point.z + by);
    let part = house.room(near(-0.05), near(0.05)).0;
    let flow = |flow: NativeVec3| [flow.x, flow.y, flow.z];
    assert_eq!(
        (part.warmest, flow(part.flow)),
        (air.warmth, flow(air.flow))
    );
    assert!(part.volume > 0.0 && part.fastest > 0.0);
}

/// The house is two rooms of 2.5 by 2.5 by 3.5 m with a wall a voxel thick
/// between them, a fire in the one to the west.
#[test]
fn a_fire_fills_its_room_and_the_next_one_once_a_wall_is_shot_through() {
    let mut house = House::new();
    house.read();
    let east = (at(0.25, 0.25, -1.75), at(2.75, 2.75, 1.75));
    let west = (at(-2.75, 0.25, -1.75), at(0.0, 2.75, 1.75));

    // No smoke, no time.
    let still = house.burn(3);
    assert!(still.at_rest);
    assert_eq!((still.time, still.cells), (0.0, 0));

    house.set_fire(3000.0, 0.05);
    let filled = house.burn(30);
    assert!((filled.smoke_added - 1.5).abs() < 1e-6, "{filled:?}");
    assert!(filled.time >= 30.0 - 1e-6 && filled.load > 0.0);
    let (room, line) = house.room(west.0, west.1);
    assert!(
        (f64::from(room.smoke) - filled.smoke).abs() < 1e-3,
        "{room:?}"
    );
    assert!((room.volume - 2.75 * 2.5 * 3.5).abs() < 0.01, "{room:?}");
    assert!(room.warmest > room.warmth && room.warmth > 2.0, "{room:?}");
    assert!(line.smoke > 0.05 && line.seen < 0.7, "{line:?}");
    assert_eq!(house.room(east.0, east.1).0.smoke, 0.0);
    let [ceiling, floor, wall, beyond, outside] = house.sample(&[
        at(-1.5, 2.6, 0.0),
        at(-1.5, 0.3, 1.5),
        at(0.125, 1.5, 0.0),
        at(0.4, 1.5, 0.0),
        at(50.0, 1.5, 0.0),
    ])[..] else {
        panic!("five samples");
    };
    assert!(ceiling.smoke > floor.smoke && ceiling.warmth > floor.warmth);
    assert!(wall.solid && wall.warmth > 0.0 && wall.warmth < ceiling.warmth);
    assert!(beyond.inside && !beyond.solid && beyond.smoke == 0.0);
    assert!(!outside.inside);

    // Shot through under the ceiling.
    let hole: Vec<_> = (8..11)
        .flat_map(|y| (-1..2).map(move |z| address(0, y, z)))
        .collect();
    house.call(|house, api| house.edit(api, &hole, 0));
    let after = house.burn(30);
    let through = house.room(east.0, east.1).0;
    assert!(through.smoke > 0.03, "{through:?} of {after:?}");
    let held = after.smoke + after.smoke_vented + after.smoke_removed;
    assert!((held - after.smoke_added).abs() < 1e-9, "{after:?}");

    let cells = house.call(|house, api| {
        let mut result = NativeSmokeCellsResult {
            cells: std::ptr::null(),
            cells_len: 0,
        };
        let smoke = &api.smoke;
        let error = std::ptr::null_mut();
        let status = unsafe { (smoke.read_cells)(smoke.context, house.place, &mut result, error) };
        assert_eq!(status, ABI_OK);
        unsafe { std::slice::from_raw_parts(result.cells, result.cells_len) }.to_vec()
    });
    assert_eq!(cells.len(), 7 * 4 * 5);
    let all: f64 = (cells.iter())
        .map(|cell| f64::from(cell.air) * f64::from(cell.smoke))
        .sum();
    assert!(
        (all - after.smoke).abs() < 1e-3,
        "{all} g of {}",
        after.smoke
    );
}

impl House {
    /// A voxel body of so many quarter-metre cells of stone from a corner, held
    /// in place by its foot or loose.
    fn body(&mut self, corner: NativeVec3, size: [u32; 3], held: bool) -> NativeVoxelBodyHandle {
        self.call(|_, api| {
            let slots = vec![STONE; size.iter().product::<u32>() as usize];
            let [x, y, z] = size;
            let foot = NativeVoxelBodyRegion {
                min: NativeVoxelBodyCell::default(),
                max: NativeVoxelBodyCell { x, y: 1, z },
            };
            let request = NativeVoxelBodyCreateRequest {
                size: NativeVoxelBodyCell { x, y, z },
                cell_size: 0.25,
                transform: NativeTransform {
                    translation: corner,
                    rotation: UNTURNED,
                    ..Default::default()
                },
                material_slots: slots.as_ptr(),
                material_slots_len: slots.len(),
                states: std::ptr::null(),
                states_len: 0,
                support_cells: &foot,
                support_cells_len: usize::from(held),
                protected_cells: std::ptr::null(),
                protected_cells_len: 0,
                texture_origin: address(0, 0, 0),
                surface_session: NativeOptionalSpatialSession::default(),
                densities: std::ptr::null(),
                densities_len: 0,
                crossings: std::ptr::null(),
                crossings_len: 0,
            };
            let mut body = NativeVoxelBodyHandle::default();
            let bodies = &api.voxel_bodies;
            let error = std::ptr::null_mut();
            let status = unsafe { (bodies.create)(bodies.context, &request, &mut body, error) };
            assert_eq!(status, ABI_OK);
            body
        })
    }

    /// Shoots a ball of so wide a radius out of a body.
    fn shoot(&mut self, body: NativeVoxelBodyHandle, center: NativeVec3, radius: f32) {
        self.call(|_, api| {
            let brush = NativeVoxelBodyBrush {
                space: NativeVoxelBodySpace::World,
                shape: NativeVoxelBodyBrushShape::Sphere,
                center,
                radius,
                half_extents: at(0.0, 0.0, 0.0),
                rotation: UNTURNED,
                power: 1.0,
                scorch: 0.0,
            };
            let request = NativeVoxelBodyEditRequest {
                body: NativeVoxelBodyReference { value: body.value },
                brushes: &brush,
                brushes_len: 1,
                resistances: std::ptr::null(),
                resistances_len: 0,
                scorches: std::ptr::null(),
                scorches_len: 0,
                impulses: std::ptr::null(),
                impulses_len: 0,
                cells: std::ptr::null(),
                cells_len: 0,
                shatters: std::ptr::null(),
                shatters_len: 0,
                jolts: std::ptr::null(),
                jolts_len: 0,
                burst: 0.0,
                split: true,
                rubble_below: 0,
                ..Default::default()
            };
            let mut result = std::mem::MaybeUninit::uninit();
            let bodies = &api.voxel_bodies;
            let error = std::ptr::null_mut();
            let status =
                unsafe { (bodies.edit)(bodies.context, &request, result.as_mut_ptr(), error) };
            assert_eq!(status, ABI_OK);
            assert!(unsafe { result.assume_init() }.changed);
        });
    }
}

const UNTURNED: NativeQuat = NativeQuat {
    x: 0.0,
    y: 0.0,
    z: 0.0,
    w: 1.0,
};

#[test]
fn a_wall_that_is_a_voxel_body_holds_smoke_until_it_is_shot_through() {
    let mut house = House::new();
    let whole = house.read();
    // The wall between the rooms is taken out of the voxels and put back as a
    // body.
    let wall: Vec<_> = (1..11)
        .flat_map(|y| (-7..7).map(move |z| address(0, y, z)))
        .collect();
    house.call(|house, api| house.edit(api, &wall, 0));
    assert_ne!(house.read().pockets, whole.pockets);
    let wall = house.body(at(0.0, 0.25, -1.75), [1, 10, 14], true);
    let shut = house.read();
    assert_eq!(
        (shut.reads, shut.pockets, shut.openings),
        (3, whole.pockets, whole.openings)
    );

    let east = (at(0.25, 0.25, -1.75), at(2.75, 2.75, 1.75));
    house.set_fire(3000.0, 0.05);
    house.burn(30);
    assert_eq!(house.room(east.0, east.1).0.smoke, 0.0);

    house.shoot(wall, at(0.125, 2.25, 0.0), 0.5);
    let shot = house.read();
    assert_eq!(shot.reads, 4);
    assert!(shot.cells_read <= 5 * 4 * 3, "{shot:?}");
    house.burn(30);
    assert!(house.room(east.0, east.1).0.smoke > 0.03);
}

#[test]
fn shown_smoke_fills_a_fog_region_while_there_is_any() {
    let mut house = House::new();
    house.read();
    let place = house.place;
    let show = |house: &mut House, cell_size| {
        house.call(|_, api| {
            let request = NativeSmokeShowRequest {
                place,
                fog_region: 5,
                cell_size,
                look: NativeSmokeLook::default(),
            };
            let smoke = &api.smoke;
            let error = std::ptr::null_mut();
            let status = unsafe { (smoke.show)(smoke.context, &request, error) };
            assert_eq!(status, ABI_OK);
        });
    };
    house.drawn.clear();
    show(&mut house, 0.0);
    house.burn(1);
    // Clean air is no picture.
    assert!(house.drawn.is_empty(), "{:?}", house.drawn);
    house.set_fire(3000.0, 0.05);
    let burnt = house.burn(20);
    let regions = house
        .drawn
        .iter()
        .filter(|op| matches!(op, EnvironmentOp::SetFogRegion { .. }));
    assert_eq!(regions.count(), 1);
    let EnvironmentOp::SetFogRegion { id: 5, region } = &house.drawn[0] else {
        panic!("{:?}", house.drawn[0]);
    };
    // Whole voxels, the finest there are: a quarter of a metre.
    let fields: Vec<_> = (house.drawn.iter())
        .filter_map(|op| match op {
            EnvironmentOp::SetFogField { id: 5, field } => Some(field),
            _ => None,
        })
        .collect();
    assert!((19..=81).contains(&fields.len()), "{}", fields.len());
    let last = fields.last().expect("a picture");
    assert_eq!(region.cells(), last.cells);
    assert_eq!(burnt.drawn_cells, last.cells.iter().product::<u32>());
    let volume = f64::from(region.half_extents[0] * 2.0 / last.cells[0] as f32).powi(3);
    let grams: f64 = (last.rest.0.iter()).map(|cell| f64::from(cell[3])).sum();
    let share = grams * volume / burnt.smoke;
    assert!((0.95..1.001).contains(&share), "{share} of the smoke");
    // Coarser cells, asked for as it stands.
    house.drawn.clear();
    show(&mut house, 0.5);
    house.burn(1);
    let coarser = house.drawn.iter().find_map(|op| match op {
        EnvironmentOp::SetFogField { field, .. } => Some(field.cells),
        _ => None,
    });
    let cells = coarser.expect("another picture");
    assert!(
        cells.iter().product::<u32>() * 6 < burnt.drawn_cells,
        "{cells:?}"
    );
    // Hidden, and with its place gone.
    let gone = [
        EnvironmentOp::RemoveFogField { id: 5 },
        EnvironmentOp::RemoveFogRegion { id: 5 },
    ];
    for hide in [true, false] {
        house.drawn.clear();
        house.call(|_, api| {
            let error = std::ptr::null_mut();
            let status = if hide {
                unsafe { (api.smoke.hide)(api.smoke.context, place, error) }
            } else {
                unsafe { (api.voxel_place.destroy)(api.voxel_place.context, place, error) }
            };
            assert_eq!(status, ABI_OK);
        });
        assert_eq!(house.drawn, gone);
        if hide {
            show(&mut house, 0.0);
            house.burn(1);
        }
    }
}

impl House {
    /// Draws every material with one kind of surface.
    fn draw_with(&mut self, mode: NativeVoxelSurfaceMode) {
        self.call(|house, api| {
            let request = NativeVoxelMaterialSurfaceRequest {
                session: house.session,
                mode,
                materials: std::ptr::null(),
                materials_len: 0,
            };
            let mut readout = NativeVoxelSceneReadout::default();
            let (voxel, error) = (&api.voxel, std::ptr::null_mut());
            let configure = voxel.configure_material_surfaces;
            let status = unsafe { configure(voxel.context, &request, &mut readout, error) };
            assert_eq!(status, ABI_OK);
        });
    }

    /// Streams chunks out of the session.
    fn evict(&mut self, chunks: &[NativeVoxelChunkIdentity]) {
        self.call(|house, api| {
            let evict = |chunk: &NativeVoxelChunkIdentity| NativeVoxelResidencyOperation {
                kind: NativeVoxelResidencyOperationKind::Evict,
                chunk: *chunk,
                ..Default::default()
            };
            let operations: Vec<_> = chunks.iter().map(evict).collect();
            let transaction = NativeVoxelResidencyTransaction {
                states: std::ptr::null(),
                states_len: 0,
                session: house.session,
                operations: operations.as_ptr(),
                operations_len: operations.len(),
                material_slots: std::ptr::null(),
                material_slots_len: 0,
                densities: std::ptr::null(),
                densities_len: 0,
                deferred: false,
                crossings: std::ptr::null(),
                crossings_len: 0,
                cells: std::ptr::null(),
                cells_len: 0,
            };
            let mut receipt = NativeVoxelResidencyReceipt::default();
            let (voxel, error) = (&api.voxel, std::ptr::null_mut());
            let apply = voxel.apply_residency;
            let status = unsafe { apply(voxel.context, &transaction, &mut receipt, error) };
            assert_eq!(status, ABI_OK);
            assert_eq!(receipt.evicted_count, chunks.len() as u32);
        });
    }
}

#[test]
fn a_room_keeps_its_walls_and_its_smoke_while_its_chunks_are_away() {
    let mut house = House::new();
    house.set_fire(3000.0, 0.05);
    let before = house.burn(30);
    let read = house.read();
    house.evict(&[-1, 0].map(|z| NativeVoxelChunkIdentity { x: -1, y: 0, z }));
    let away = house.burn(1);
    assert_eq!(house.read().reads, read.reads);
    assert!(away.smoke > before.smoke, "{away:?}");
    // What changes there while they are away is not the place's to see, and
    // an edit elsewhere is.
    house.call(|house, api| house.edit(api, &[address(0, 5, 0)], 0));
    assert_eq!(house.read().reads, read.reads + 1);
}

#[test]
fn a_place_goes_by_how_its_session_draws_the_ground() {
    let mut house = House::new();
    house.call(|house, api| {
        let request = NativeVoxelPlaceCreateRequest {
            session: house.session,
            min: address(-14, 0, -10),
            size_x: 28,
            size_y: 14,
            size_z: 20,
            cell: 8,
            subdivide: 4,
            open_slots: std::ptr::null(),
            open_slots_len: 0,
        };
        let (place, error) = (&api.voxel_place, std::ptr::null_mut());
        let status = unsafe { (place.create)(place.context, &request, &mut house.place, error) };
        assert_eq!(status, ABI_OK);
    });
    let cubes = house.read();
    assert_eq!(cubes.reads, 1);
    house.draw_with(NativeVoxelSurfaceMode::DualContouring);
    let smooth = house.read();
    // The edges of the house are rounder, and nothing else is read.
    assert_eq!(smooth.reads, 2);
    assert!(smooth.cells_read < smooth.cells_x * smooth.cells_y * smooth.cells_z);
    house.draw_with(NativeVoxelSurfaceMode::GreedyCubes);
    let again = house.read();
    assert_eq!(
        (again.reads, again.pockets, again.openings),
        (3, cubes.pockets, cubes.openings)
    );
}

/// A wind through two holes of the house airs it past its other wall, and rain
/// comes in where its roof is shot.
#[test]
fn the_weather_outside_airs_a_house_and_rains_through_its_roof() {
    let mut house = House::new();
    let weather = |house: &mut House, wind: f32, rain: f32| {
        house.call(|house, api| {
            let request = NativeVoxelPlaceWeatherRequest {
                place: house.place,
                wind: at(wind, 0.0, 0.0),
                warmth: 0.0,
                rain,
            };
            let place = &api.voxel_place;
            let error = std::ptr::null_mut();
            let status = unsafe { (place.set_weather)(place.context, &request, error) };
            assert_eq!(status, ABI_OK);
        });
    };
    let leaving = |house: &mut House| {
        house.call(|house, api| {
            let mut result = NativeSmokeLeavingResult {
                leaving: std::ptr::null(),
                leaving_len: 0,
            };
            let smoke = &api.smoke;
            let error = std::ptr::null_mut();
            let status =
                unsafe { (smoke.read_leaving)(smoke.context, house.place, &mut result, error) };
            assert_eq!(status, ABI_OK);
            unsafe { std::slice::from_raw_parts(result.leaving, result.leaving_len) }.to_vec()
        })
    };
    // A hole of half a metre through all three walls across x.
    let holes: Vec<_> = [-12, 0, 11]
        .into_iter()
        .flat_map(|x| (4..6).flat_map(move |y| (-1..1).map(move |z| address(x, y, z))))
        .collect();
    house.call(|house, api| house.edit(api, &holes, 0));
    weather(&mut house, 6.0, 0.0);
    assert!(house.smoke().at_rest);
    house.set_fire(0.0, 0.2);
    let burnt = house.burn(300);
    // Half a cubic metre a second through 140, well mixed, takes a third of it.
    let gone = burnt.smoke_vented / burnt.smoke_added;
    assert!((0.28..0.42).contains(&gone), "{burnt:?}");
    let out = leaving(&mut house);
    assert!(!out.is_empty() && out.iter().all(|out| out.at.x > 2.9 && out.velocity.x > 0.0));
    let grams: f32 = out.iter().map(|out| out.smoke).sum();
    assert!((0.1..0.25).contains(&grams), "{grams} g a second");

    // Nothing holds rain until the roof is open.
    weather(&mut house, 6.0, 36.0);
    house.burn(5);
    let water = |house: &mut House| {
        house.call(|house, api| {
            let mut readout = NativePlaceWaterReadout::default();
            let water = &api.place_water;
            let error = std::ptr::null_mut();
            let status = unsafe { (water.read)(water.context, house.place, &mut readout, error) };
            assert_eq!(status, ABI_OK);
            readout
        })
    };
    assert_eq!(water(&mut house).given, 0.0);
    let roof: Vec<_> = (4..8)
        .flat_map(|x| (-2..2).map(move |z| address(x, 11, z)))
        .collect();
    house.call(|house, api| house.edit(api, &roof, 0));
    house.run_calls(1, 1);
    let given = house.run_calls(60, 60).given;
    // 10 g a square metre each second.
    assert!((0.5e-3..0.65e-3).contains(&given), "{given} m³");
}

#[test]
fn auto_coarsens_three_centimetre_places_and_aligns_min() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    services.begin_call(binding());
    let api = services.api();
    let config = NativeSpatialSessionConfig {
        collision_voxel_size: 0.03,
        collision_chunk_size: 32,
        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
    };
    let mut session = NativeSpatialSessionHandle::default();
    let status = unsafe {
        (api.spatial.create_session)(
            api.spatial.context,
            config,
            &mut session,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    let request = NativeVoxelPlaceCreateRequest {
        session,
        min: address(1, 3, -5),
        size_x: 64,
        size_y: 64,
        size_z: 64,
        cell: 0,
        subdivide: 0,
        open_slots: std::ptr::null(),
        open_slots_len: 0,
    };
    let mut place = NativeVoxelPlaceHandle::default();
    let status = unsafe {
        (api.voxel_place.create)(
            api.voxel_place.context,
            &request,
            &mut place,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    let mut readout = NativeVoxelPlaceReadout::default();
    let status = unsafe {
        (api.voxel_place.read)(
            api.voxel_place.context,
            place,
            &mut readout,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    // 0.03 m auto-coarsens by 2 to 0.06 m fine voxels, side = 16 -> 0.96 m cells,
    // and aligns `min` down to an even voxel boundary.
    assert!((readout.cell_size - 0.96).abs() < 1e-4, "{readout:?}");
    assert_eq!(
        (readout.min.x, readout.min.y, readout.min.z),
        (0, 2, -6),
        "{readout:?}"
    );
    assert_eq!(readout.size_x % 32, 0);
    assert_eq!(readout.size_y % 32, 0);
    assert_eq!(readout.size_z % 32, 0);

    // Bug #1 regression: sampling between 1x and 2x the coarsened place width
    // must report `inside == false` rather than panicking in `part_at`.
    let far_x = (readout.min.x as f64 + readout.size_x as f64 * 1.5) as f32 * 0.03;
    let point = at(far_x, 0.2, 0.0);
    let sample_req = NativeSmokeSampleRequest {
        place,
        points: &point,
        points_len: 1,
    };
    let mut sample_res = NativeSmokeSamplesResult {
        samples: std::ptr::null(),
        samples_len: 0,
    };
    let status = unsafe {
        (api.smoke.sample)(
            api.smoke.context,
            &sample_req,
            &mut sample_res,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    let samples = unsafe { std::slice::from_raw_parts(sample_res.samples, sample_res.samples_len) };
    assert_eq!(samples.len(), 1);
    assert!(!samples[0].inside);
    let _ = services.finish_call();
}

#[test]
fn auto_coarsen_caps_at_max_coarsen_for_one_centimetre_voxels() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    services.begin_call(binding());
    let api = services.api();
    let config = NativeSpatialSessionConfig {
        collision_voxel_size: 0.01,
        collision_chunk_size: 32,
        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
    };
    let mut session = NativeSpatialSessionHandle::default();
    let status = unsafe {
        (api.spatial.create_session)(
            api.spatial.context,
            config,
            &mut session,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    let edit = NativeVoxelEdit {
        state: 0,
        kind: NativeVoxelEditKind::Set,
        address: address(2, 2, 2),
        material_slot: STONE,
    };
    let transaction = NativeVoxelEditTransaction {
        session,
        edits: &edit,
        edits_len: 1,
        ..Default::default()
    };
    let status = unsafe {
        (api.voxel.apply_edits)(
            api.voxel.context,
            &transaction,
            &mut NativeVoxelEditReceipt::default(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    let request = NativeVoxelPlaceCreateRequest {
        session,
        min: address(0, 0, 0),
        size_x: 64,
        size_y: 64,
        size_z: 64,
        cell: 0,
        subdivide: 0,
        open_slots: std::ptr::null(),
        open_slots_len: 0,
    };
    let mut place = NativeVoxelPlaceHandle::default();
    let status = unsafe {
        (api.voxel_place.create)(
            api.voxel_place.context,
            &request,
            &mut place,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    let mut readout = NativeVoxelPlaceReadout::default();
    let status = unsafe {
        (api.voxel_place.read)(
            api.voxel_place.context,
            place,
            &mut readout,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    // 0.01 m caps at MAX_COARSEN = 4 (0.04 m fine, side = 16 -> 0.64 m cell),
    // never 8 (which would overflow pool_block's 4^3 buffer).
    assert!((readout.cell_size - 0.64).abs() < 1e-4, "{readout:?}");
    let _ = services.finish_call();
    // Force a reading on the worker so pool_block actually executes on the edit.
    for _ in 0..PATIENCE {
        services.begin_call(binding());
        let api = services.api();
        let status = unsafe {
            (api.voxel_place.read)(
                api.voxel_place.context,
                place,
                &mut readout,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, ABI_OK);
        let _ = services.finish_call();
        if readout.reads > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(readout.reads > 0, "{readout:?}");
}

/// After initial reconciliation, consecutive idle due settlements with many
/// sleeping rubble bodies visit zero bodies in both `VoxelBodies` and
/// `VoxelPlace`, while edits, moves, removals, and wake/rest transitions visit
/// only the affected body.
#[test]
fn idle_settlements_visit_zero_sleeping_bodies_and_changes_reconcile_incrementally() {
    let mut house = House::new();
    const SLEEPING: usize = 64;
    let mut rubble = Vec::with_capacity(SLEEPING);
    let mut world = NativeDynamicsWorldHandle::default();
    let mut dyn_body = NativeDynamicsBodyHandle::default();
    let props = |sleeping: bool, linear_velocity: NativeVec3| NativeVoxelBodyProperties {
        density: 1000.0,
        linear_velocity,
        angular_velocity: at(0.0, 0.0, 0.0),
        axis_locks: NativeAxisLocks::default(),
        linear_damping: 0.0,
        angular_damping: 0.0,
        gravity_scale: 0.0,
        friction: 0.5,
        restitution: 0.0,
        collision_groups: 1,
        collision_mask: 1,
        enabled: true,
        sleeping,
        continuous_collision: false,
        sleep: NativeDynamicsSleepThresholds::default(),
    };
    // Create all 64 rubble bodies and bind one sleeping body in one call.
    house.call(|_, api| {
        let slots = [STONE; 8];
        let foot = NativeVoxelBodyRegion {
            min: NativeVoxelBodyCell::default(),
            max: NativeVoxelBodyCell { x: 2, y: 1, z: 2 },
        };
        let bodies = &api.voxel_bodies;
        let err = std::ptr::null_mut();
        for i in 0..SLEEPING {
            let x = -2.0 + (i % 8) as f32 * 0.5;
            let z = -1.5 + (i / 8) as f32 * 0.35;
            let req = NativeVoxelBodyCreateRequest {
                size: NativeVoxelBodyCell { x: 2, y: 2, z: 2 },
                cell_size: 0.25,
                transform: NativeTransform {
                    translation: at(x, 0.25, z),
                    rotation: UNTURNED,
                    ..Default::default()
                },
                material_slots: slots.as_ptr(),
                material_slots_len: slots.len(),
                states: std::ptr::null(),
                states_len: 0,
                support_cells: &foot,
                support_cells_len: 0,
                protected_cells: std::ptr::null(),
                protected_cells_len: 0,
                texture_origin: address(0, 0, 0),
                surface_session: NativeOptionalSpatialSession::default(),
                densities: std::ptr::null(),
                densities_len: 0,
                crossings: std::ptr::null(),
                crossings_len: 0,
            };
            let mut body = NativeVoxelBodyHandle::default();
            assert_eq!(
                unsafe { (bodies.create)(bodies.context, &req, &mut body, err) },
                ABI_OK
            );
            rubble.push(body);
        }
        let dyn_api = &api.dynamics;
        let cfg = NativeDynamicsWorldConfig {
            gravity: at(0.0, 0.0, 0.0),
        };
        assert_eq!(
            unsafe { (dyn_api.create_world)(dyn_api.context, cfg, &mut world, err) },
            ABI_OK
        );
        let weight = NativeVoxelBodyWeight {
            material_slot: STONE,
            density: 1000.0,
        };
        let bind_req = NativeVoxelBodyBindRequest {
            world,
            body: NativeVoxelBodyReference {
                value: rubble[0].value,
            },
            properties: props(true, at(0.0, 0.0, 0.0)),
            weights: &weight,
            weights_len: 1,
        };
        assert_eq!(
            unsafe { (bodies.bind)(bodies.context, &bind_req, &mut dyn_body, err) },
            ABI_OK
        );
    });
    let watched = rubble[0];
    let step_world = |house: &mut House| {
        house.call(|_, api| {
            let dyn_api = &api.dynamics;
            let step = NativeDynamicsStepRequest {
                world,
                step_seconds: 1.0 / 60.0,
                steps: 4,
                actions: std::ptr::null(),
                actions_len: 0,
            };
            let mut receipt = NativeDynamicsStepReceipt::default();
            assert_eq!(
                unsafe {
                    (dyn_api.step)(dyn_api.context, &step, &mut receipt, std::ptr::null_mut())
                },
                ABI_OK
            );
        });
    };
    let wait_ready = |house: &mut House| {
        for _ in 0..PATIENCE {
            let r = house.read();
            if !r.pending {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("voxel place worker did not settle");
    };
    // Initial reconciliation settles and drains the worker queue.
    step_world(&mut house);
    wait_ready(&mut house);
    house.admit(12);
    wait_ready(&mut house);

    let (looks_before, sync_before, rec_before) = house.services.voxel_place_body_visits();
    // 10 consecutive due settlements (`12 * 1/60 = 0.2s > BETWEEN_READINGS`):
    // `look_over` runs all 10 times, yet visits 0 bodies in both VoxelBodies
    // and VoxelPlace.
    for _ in 0..10 {
        house.admit(12);
    }
    let (looks_after, sync_after, rec_after) = house.services.voxel_place_body_visits();
    assert_eq!(
        looks_after - looks_before,
        10,
        "all 10 idle settlements must be due and invoke look_over"
    );
    assert_eq!(
        (sync_after - sync_before, rec_after - rec_before),
        (0, 0),
        "10 idle due settlements with {SLEEPING} sleeping bodies must visit 0 bodies"
    );

    // Edit one sleeping body: only that 1 body is reconciled.
    let edited = rubble[1];
    let (_, _, rec_before) = house.services.voxel_place_body_visits();
    house.shoot(edited, at(-1.5, 0.35, -1.5), 0.2);
    house.admit(12);
    let (_, _, rec_after) = house.services.voxel_place_body_visits();
    assert_eq!(
        rec_after - rec_before,
        1,
        "editing 1 sleeping body must reconcile only 1 body, not all {SLEEPING}"
    );
    wait_ready(&mut house);

    // Destroy one sleeping body: only that 1 body is reconciled.
    let gone = rubble[2];
    let (_, _, rec_before) = house.services.voxel_place_body_visits();
    house.call(|_, api| {
        let bodies = &api.voxel_bodies;
        assert_eq!(
            unsafe { (bodies.destroy)(bodies.context, gone, std::ptr::null_mut()) },
            ABI_OK
        );
    });
    house.admit(12);
    let (_, _, rec_after) = house.services.voxel_place_body_visits();
    assert_eq!(
        rec_after - rec_before,
        1,
        "destroying 1 sleeping body must reconcile only 1 body"
    );
    wait_ready(&mut house);

    // Move one sleeping body via set_pose: only that 1 body is reconciled.
    let moved = rubble[3];
    let (_, _, rec_before) = house.services.voxel_place_body_visits();
    house.call(|_, api| {
        let bodies = &api.voxel_bodies;
        let req = NativeVoxelBodyPoseRequest {
            body: NativeVoxelBodyReference { value: moved.value },
            transform: NativeTransform {
                translation: at(0.0, 0.5, 0.0),
                rotation: UNTURNED,
                ..Default::default()
            },
        };
        let mut readout = NativeVoxelBodyReadout::default();
        assert_eq!(
            unsafe { (bodies.set_pose)(bodies.context, req, &mut readout, std::ptr::null_mut()) },
            ABI_OK
        );
    });
    house.admit(12);
    let (_, _, rec_after) = house.services.voxel_place_body_visits();
    assert_eq!(
        rec_after - rec_before,
        1,
        "moving 1 sleeping body must reconcile only 1 body"
    );
    wait_ready(&mut house);

    // Wake the 1 Dynamics-bound body, step, and verify only that 1 body is
    // followed and reconciled while the remaining sleeping bodies stay unvisited.
    let (_, sync_before, rec_before) = house.services.voxel_place_body_visits();
    house.call(|_, api| {
        let bodies = &api.voxel_bodies;
        let req = NativeVoxelBodyPropertiesRequest {
            body: NativeVoxelBodyReference {
                value: watched.value,
            },
            properties: props(false, at(1.0, 0.0, 0.0)),
        };
        assert_eq!(
            unsafe { (bodies.set_properties)(bodies.context, &req, std::ptr::null_mut()) },
            ABI_OK
        );
    });
    step_world(&mut house);
    house.admit(12);
    let (_, sync_after, rec_after) = house.services.voxel_place_body_visits();
    assert!(
        // `house.call`, `step_world`, and `house.admit` each settle once while
        // the single watched body is awake, so O(awake) visits 1 body per settle.
        (1..=3).contains(&(sync_after - sync_before))
            && (1..=3).contains(&(rec_after - rec_before)),
        "waking 1 body must visit O(1) bodies, not all {SLEEPING}: sync={}, rec={}",
        sync_after - sync_before,
        rec_after - rec_before
    );
    wait_ready(&mut house);

    // Put the watched body back to sleep: once settled, idle visits return to 0.
    house.call(|_, api| {
        let bodies = &api.voxel_bodies;
        let req = NativeVoxelBodyPropertiesRequest {
            body: NativeVoxelBodyReference {
                value: watched.value,
            },
            properties: props(true, at(0.0, 0.0, 0.0)),
        };
        assert_eq!(
            unsafe { (bodies.set_properties)(bodies.context, &req, std::ptr::null_mut()) },
            ABI_OK
        );
    });
    step_world(&mut house);
    house.admit(12);
    wait_ready(&mut house);
    let (looks_before, sync_before, rec_before) = house.services.voxel_place_body_visits();
    for _ in 0..5 {
        house.admit(12);
    }
    let (looks_after, sync_after, rec_after) = house.services.voxel_place_body_visits();
    assert_eq!(looks_after - looks_before, 5);
    assert_eq!(
        (sync_after - sync_before, rec_after - rec_before),
        (0, 0),
        "after watched body returns to sleep, idle settlements visit 0 bodies again"
    );
}

#[test]
fn destroying_a_stationary_body_during_a_world_origin_rebase_clears_its_cast() {
    let mut house = House::new();
    let whole = house.read();
    // Replace the divider wall with a stationary voxel body.
    let wall_cells: Vec<_> = (1..11)
        .flat_map(|y| (-7..7).map(move |z| address(0, y, z)))
        .collect();
    house.call(|house, api| house.edit(api, &wall_cells, 0));
    let open = house.read();
    assert_ne!(open.pockets, whole.pockets);

    let wall = house.body(at(0.0, 0.25, -1.75), [1, 10, 14], true);
    let shut = house.read();
    assert_eq!(
        (shut.pockets, shut.openings),
        (whole.pockets, whole.openings),
        "stationary body must separate the two rooms before rebase"
    );

    // Destroy the body AND rebase the session origin in one call before the
    // next due place reading so the changed corner routes through `look_all`.
    let session = house.session;
    house.call(|_, api| {
        assert_eq!(
            unsafe {
                (api.voxel_bodies.destroy)(api.voxel_bodies.context, wall, std::ptr::null_mut())
            },
            ABI_OK
        );
        let req = NativeWorldOriginPrepareRequest {
            session,
            target_cell_x: 16,
            target_cell_y: 0,
            target_cell_z: 0,
            entities: std::ptr::null(),
            entities_len: 0,
            exclude_outside_envelope: false,
        };
        let mut prepared = NativeWorldOriginPreparedHandle::default();
        assert_eq!(
            unsafe {
                (api.world_origin.prepare)(
                    api.world_origin.context,
                    &req,
                    &mut prepared,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut receipt = NativeWorldOriginCommitReceipt::default();
        assert_eq!(
            unsafe {
                (api.world_origin.commit)(
                    api.world_origin.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
    });

    // Next due reading must reconcile the missing body ID and clear its old
    // solid cast so the two rooms merge back into one pocket.
    let cleared = house.read();
    assert_eq!(
        cleared.pockets, open.pockets,
        "destroyed body must not remain solid in the place after a world-origin rebase"
    );
}
