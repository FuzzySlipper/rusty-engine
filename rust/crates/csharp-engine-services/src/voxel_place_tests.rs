use super::*;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use std::time::Duration;

const STONE: u32 = 3;
/// Calls a worker may take to publish, 2 ms apart.
const PATIENCE: u32 = 30_000;

/// A session of quarter-metre voxels with a hollow house of 24 by 12 by 16
/// about its origin, a wall across it, and a place around it.
struct House {
    services: EngineServiceSet,
    session: NativeSpatialSessionHandle,
    place: NativeVoxelPlaceHandle,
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
            let request = NativeVoxelPlaceCreateRequest {
                session: house.session,
                min: address(-14, 0, -10),
                size_x: 27,
                size_y: 14,
                size_z: 20,
                cell: 0,
                subdivide: 0,
                open_slots: std::ptr::null(),
                open_slots_len: 0,
            };
            let place = &api.voxel_place;
            let status =
                unsafe { (place.create)(place.context, &request, &mut house.place, error) };
            assert_eq!(status, ABI_OK);
        });
        house
    }

    fn call<R>(&mut self, calls: impl FnOnce(&mut Self, &NativeEngineApi) -> R) -> R {
        self.services.begin_call(RuntimeUiRuntimeBinding::new(
            RuntimeInstanceId::new(1),
            RuntimeGeneration::new(1),
            RuntimeControlRevision::new(1),
        ));
        let api = self.services.api();
        let result = calls(self, &api);
        self.services.finish_call().expect("a call");
        result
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
