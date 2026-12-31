//! Scaling tests for 3-4 cm sessions: fire coarsening, burn/char/crack
//! expansion back to session voxels, capture/restore (threaded & non-threaded),
//! coarser bodies, and incremental awake-body sync.

use super::{worker::fire_coarsen, *};
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use std::{ptr::null_mut, time::Duration};

const STONE: u32 = 3;
const TIMBER: u32 = 4;
const CHAR: u32 = 5;
const GLASS: u32 = 8;
const PATIENCE: u32 = 30_000;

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

macro_rules! ask {
    ($api:expr, $call:ident, $($given:expr),*) => {
        assert_eq!(unsafe { ($api.$call)($api.context, $($given,)* null_mut()) }, ABI_OK)
    };
}

fn quick_matters() -> [NativeFireMatter; 3] {
    let timber = NativeFireMatter {
        material_slot: TIMBER,
        ignites: 330.0,
        skin: 500.0,
        sheds: 10.0,
        power: 200_000.0,
        seconds: 10.0,
        grows: 1.5,
        sustains: 1.0,
        smoke: 1.5,
        holds: 1.0,
        chars: true,
        char_slot: CHAR,
        ..NativeFireMatter::default()
    };
    let char_matter = NativeFireMatter {
        material_slot: CHAR,
        chars: false,
        char_slot: 0,
        ..timber
    };
    let glass = NativeFireMatter {
        material_slot: GLASS,
        ignites: 120.0,
        skin: 1_200.0,
        sheds: 20.0,
        breaks: true,
        ..NativeFireMatter::default()
    };
    [timber, char_matter, glass]
}

struct FineWorld {
    services: EngineServiceSet,
    session: NativeSpatialSessionHandle,
    fire: NativeFireHandle,
    step: u64,
    changes: Vec<NativeFireChange>,
}

impl FineWorld {
    fn new(voxel: f64, chunk_size: u32, threads: bool) -> Self {
        Self::with_open_ground(voxel, chunk_size, threads, false)
    }

    fn with_open_ground(voxel: f64, chunk_size: u32, threads: bool, open_ground: bool) -> Self {
        let services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        let mut world = Self {
            services,
            session: NativeSpatialSessionHandle::default(),
            fire: NativeFireHandle::default(),
            step: 0,
            changes: Vec::new(),
        };
        let matters = quick_matters();
        world.call(|world, api| {
            let config = NativeSpatialSessionConfig {
                collision_voxel_size: voxel,
                collision_chunk_size: chunk_size,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            };
            ask!(api.spatial, create_session, config, &mut world.session);
            let request = NativeFireCreateRequest {
                session: world.session,
                seed: 7,
                open_ground,
                stepping: NativeFireStepping::Updates,
            };
            ask!(api.fire, create, &request, &mut world.fire);
        });
        if !threads {
            let coarsen = fire_coarsen(voxel, chunk_size);
            for fire in world.services.fire.fires.values_mut() {
                fire.coarsen = coarsen;
                fire.worker = Worker::new(false, voxel, i64::from(chunk_size), 7).unwrap();
            }
        }
        world.call(|world, api| {
            let request = NativeFireMattersRequest {
                fire: world.fire,
                matters: matters.as_ptr(),
                matters_len: matters.len(),
                removed: null_mut(),
                removed_len: 0,
            };
            ask!(api.fire, set_matters, &request);
        });
        world
    }

    fn call<R>(&mut self, calls: impl FnOnce(&mut Self, &NativeEngineApi) -> R) -> R {
        self.services.begin_call(binding());
        let api = self.services.api();
        let result = calls(self, &api);
        self.services.finish_call().expect("a call");
        result
    }

    fn edit(&self, api: &NativeEngineApi, cells: &[(NativeVoxelAddress, Option<u32>)]) {
        if cells.is_empty() {
            return;
        }
        let edits: Vec<_> = cells
            .iter()
            .map(|&(address, slot)| NativeVoxelEdit {
                state: 0,
                kind: if slot.is_some() {
                    NativeVoxelEditKind::Set
                } else {
                    NativeVoxelEditKind::Clear
                },
                address,
                material_slot: slot.unwrap_or(0),
            })
            .collect();
        let tx = NativeVoxelEditTransaction {
            session: self.session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            ..NativeVoxelEditTransaction::default()
        };
        let mut receipt = NativeVoxelEditReceipt::default();
        ask!(api.voxel, apply_edits, &tx, &mut receipt);
    }

    fn fill(&mut self, from: [i64; 3], to: [i64; 3], slot: Option<u32>) {
        let mut edits = Vec::new();
        for z in from[2]..to[2] {
            for y in from[1]..to[1] {
                for x in from[0]..to[0] {
                    edits.push((NativeVoxelAddress { x, y, z }, slot));
                }
            }
        }
        self.call(|world, api| world.edit(api, &edits));
    }

    fn torch(&mut self, position: NativeVec3, watts: Option<f32>) {
        self.call(|world, api| {
            let torch = NativeFireTorch {
                id: 1,
                position,
                watts: watts.unwrap_or(0.0),
            };
            let removed = 1_u64;
            let request = if watts.is_some() {
                NativeFireTorchesRequest {
                    fire: world.fire,
                    torches: &torch,
                    torches_len: 1,
                    removed: null_mut(),
                    removed_len: 0,
                }
            } else {
                NativeFireTorchesRequest {
                    fire: world.fire,
                    torches: null_mut(),
                    torches_len: 0,
                    removed: &removed,
                    removed_len: 1,
                }
            };
            ask!(api.fire, set_torches, &request);
        });
    }

    fn read(&mut self) -> NativeFireReadout {
        self.call(|world, api| {
            let mut readout = NativeFireReadout::default();
            ask!(api.fire, read, world.fire, &mut readout);
            readout
        })
    }

    fn follow(&mut self, api: &NativeEngineApi) {
        let mut result = NativeFireChangesResult {
            changes: null_mut(),
            changes_len: 0,
        };
        ask!(api.fire, read_changes, self.fire, &mut result);
        let changes =
            unsafe { borrowed_slice(result.changes, result.changes_len, "changes") }.unwrap();
        let changes = changes.to_vec();
        let edits: Vec<_> = changes
            .iter()
            .filter(|c| {
                matches!(
                    c.event,
                    NativeFireEvent::Charred | NativeFireEvent::Burnt | NativeFireEvent::Broke
                ) && !c.ground
                    && c.body.value == 0
                    && c.panel.place == 0
            })
            .map(|c| (c.address, c.solid.then_some(c.material_slot)))
            .collect();
        self.edit(api, &edits);
        let mut burnt_bodies: BTreeMap<u64, Vec<NativeVoxelBodyCellEdit>> = BTreeMap::new();
        for change in &changes {
            if change.body.value != 0
                && matches!(
                    change.event,
                    NativeFireEvent::Charred | NativeFireEvent::Burnt | NativeFireEvent::Broke
                )
            {
                burnt_bodies
                    .entry(change.body.value)
                    .or_default()
                    .push(NativeVoxelBodyCellEdit {
                        cell: change.body_cell,
                        material_slot: if change.solid {
                            change.material_slot
                        } else {
                            0
                        },
                        state: 0,
                    });
            }
        }
        for (body, cells) in burnt_bodies {
            let (mut req, mut res): (NativeVoxelBodyEditRequest, NativeVoxelBodyEditResult) =
                unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
            req.body.value = body;
            req.cells = cells.as_ptr();
            req.cells_len = cells.len();
            req.split = false;
            ask!(api.voxel_bodies, edit, &req, &mut res);
        }
        self.changes.extend(changes);
    }

    fn run(&mut self, seconds: f64) -> NativeFireReadout {
        let mut readout = self.read();
        for _ in 0..(seconds * 10.0).round() as u32 {
            self.step += 6;
            let facts = crate::ocean::tests::update(self.step, 6);
            self.services.begin_update_call(binding(), facts);
            let api = self.services.api();
            self.follow(&api);
            self.services.finish_call().expect("a call");
            let mut waited = 0;
            readout = self.read();
            while !readout.at_rest && readout.pending_seconds > 1e-6 {
                assert!(waited < PATIENCE, "fire worker stalled");
                std::thread::sleep(Duration::from_millis(1));
                waited += 1;
                readout = self.read();
            }
            if readout.at_rest {
                break;
            }
        }
        readout
    }

    fn voxel_slot(&mut self, x: i64, y: i64, z: i64) -> Option<u32> {
        let scene = &self.services.spatial_bridge().sessions[&self.session.value].scene;
        let world = scene.voxel_world();
        let (chunk, local) = world.grid().voxel_to_chunk_local(VoxelCoord::new(x, y, z));
        world
            .get(chunk)
            .and_then(|c| c.get(local))
            .and_then(|v| v.material())
            .map(|m| u32::from(m.raw()))
    }

    fn body(&mut self, size: [u32; 3], cell_size: f64, pos: NativeVec3, slot: u32) -> u64 {
        let count = size.iter().product::<u32>() as usize;
        let slots = vec![slot; count];
        self.call(|_, api| {
            let mut handle = NativeVoxelBodyHandle::default();
            // SAFETY: zeroed NativeVoxelBodyCreateRequest has null optional slices.
            let mut request: NativeVoxelBodyCreateRequest = unsafe { std::mem::zeroed() };
            request.size = NativeVoxelBodyCell {
                x: size[0],
                y: size[1],
                z: size[2],
            };
            request.cell_size = cell_size;
            request.material_slots = slots.as_ptr();
            request.material_slots_len = slots.len();
            request.transform = NativeTransform {
                translation: pos,
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            };
            ask!(api.voxel_bodies, create, &request, &mut handle);
            handle.value
        })
    }

    fn add_bodies(&mut self, bodies: &[u64]) -> i32 {
        let refs: Vec<_> = bodies
            .iter()
            .map(|&value| NativeVoxelBodyReference { value })
            .collect();
        self.call(|world, api| {
            let request = NativeFireBodiesRequest {
                fire: world.fire,
                bodies: refs.as_ptr(),
                bodies_len: refs.len(),
                removed: null_mut(),
                removed_len: 0,
            };
            unsafe { (api.fire.set_bodies)(api.fire.context, &request, null_mut()) }
        })
    }

    fn capture(&mut self, boxes: &[NativeFireVoxelBox]) -> Vec<(NativeFireCapturedPart, Vec<u8>)> {
        self.call(|world, api| {
            let request = NativeFireCaptureRequest {
                fire: world.fire,
                bodies: null_mut(),
                bodies_len: 0,
                boxes: boxes.as_ptr(),
                boxes_len: boxes.len(),
            };
            ask!(api.fire, begin_capture, &request);
            let read_req = NativeFireCaptureReadRequest {
                fire: world.fire,
                wait: true,
            };
            let mut result: NativeFireCaptureResult = unsafe { std::mem::zeroed() };
            ask!(api.fire, read_capture, &read_req, &mut result);
            assert!(result.ready);
            let parts = unsafe { borrowed_slice(result.parts, result.parts_len, "parts") }.unwrap();
            let bytes = unsafe { borrowed_slice(result.bytes, result.bytes_len, "bytes") }.unwrap();
            let out = parts
                .iter()
                .map(|part| {
                    let first = part.first as usize;
                    (*part, bytes[first..first + part.length as usize].to_vec())
                })
                .collect();
            world.follow(api);
            out
        })
    }

    fn restore(&mut self, corner: NativeVoxelAddress, bytes: &[u8]) -> NativeFireRestoreResult {
        self.call(|world, api| {
            let request = NativeFireRestoreRequest {
                fire: world.fire,
                body: NativeVoxelBodyReference::default(),
                corner,
                captured: NativeByteSlice {
                    bytes: bytes.as_ptr(),
                    len: bytes.len(),
                },
            };
            let mut result = NativeFireRestoreResult::default();
            ask!(api.fire, restore, &request, &mut result);
            result
        })
    }
}

/// A 3.125 cm session pools 4^3 voxels into 0.125 m fire cells, expands
/// char/burn/crack events back to the exact session voxels without harming
/// adjacent stone, and keeps fire chunks bounded.
#[test]
fn fine_session_coarsens_fire_and_expands_burn_char_and_crack() {
    assert_eq!(fire_coarsen(0.25, 16), 1);
    assert_eq!(fire_coarsen(0.125, 16), 1);
    assert_eq!(fire_coarsen(0.0625, 16), 2);
    assert_eq!(fire_coarsen(0.04, 16), 4);
    assert_eq!(fire_coarsen(0.03125, 16), 4);

    let mut world = FineWorld::new(0.03125, 16, true);
    let fire = world.services.fire.fires.get(&world.fire.value).unwrap();
    assert_eq!(fire.coarsen, 4);

    // Stone floor at y = -4..0; timber post at x = 0..4, y = 0..16, z = 0..4;
    // glass pane right beside the flame at x = 8..12, y = 4..12, z = 0..4;
    // stone pillar inside the same coarsened block next to timber at x = 0..2, y = 0..4, z = 4..8.
    world.fill([-16, -4, -16], [16, 0, 16], Some(STONE));
    world.fill([0, 0, 0], [4, 16, 4], Some(TIMBER));
    world.fill([4, 0, 0], [8, 4, 4], Some(STONE));
    world.fill([8, 4, 0], [12, 12, 4], Some(GLASS));

    // Torch in open air at fire cell [1, 1, 0] (0.125..0.25 m), right beside
    // timber [0, 1, 0] and glass [2, 1, 0], above stone [1, 0, 0].
    world.torch(at(0.18, 0.18, 0.06), Some(120_000.0));
    world.run(12.0);
    let readout = world.read();
    // Bounded chunks: 0.125 m * 16 = 2.0 m chunks -> ~O(100) chunks instead of
    // the 64x-512x explosion of uncoarsened 3.125 cm cells.
    assert!(
        readout.chunks < 160,
        "too many fire chunks at 3.125 cm: {}",
        readout.chunks
    );

    let charred = world
        .changes
        .iter()
        .filter(|c| c.event == NativeFireEvent::Charred)
        .count();
    let broke = world
        .changes
        .iter()
        .filter(|c| c.event == NativeFireEvent::Broke)
        .count();
    assert!(
        charred >= 64,
        "expected expanded timber char edits, got {charred}"
    );
    assert!(
        broke >= 16,
        "expected expanded glass crack edits, got {broke}"
    );
    // Stone beside the burning timber must remain untouched.
    assert_eq!(world.voxel_slot(4, 0, 0), Some(STONE));
    assert_eq!(world.voxel_slot(5, 1, 1), Some(STONE));
    // Burnt-out timber turns to air (keep running past char to burn).
    world.run(12.0);
    let burnt = world
        .changes
        .iter()
        .filter(|c| c.event == NativeFireEvent::Burnt)
        .count();
    assert!(
        burnt >= 64,
        "expected expanded timber burn edits, got {burnt}"
    );
    assert_eq!(world.voxel_slot(0, 4, 0), None);
    assert_eq!(world.voxel_slot(3, 7, 3), None);
    assert_eq!(world.voxel_slot(4, 0, 0), Some(STONE));
}

/// Capture and restore roundtrip on a coarsened 3.125 cm session (including
/// unaligned box corners) works in both threaded and non-threaded modes.
#[test]
fn fine_session_capture_and_restore_roundtrip_threaded_and_unthreaded() {
    for threads in [true, false] {
        let mut src = FineWorld::new(0.03125, 16, threads);
        src.fill([-16, -4, -16], [32, 0, 32], Some(STONE));
        src.fill([2, 0, 2], [18, 8, 10], Some(TIMBER));
        // Torch in open air right above the timber block (y = 8 * 0.03125 = 0.25 m).
        src.torch(at(0.25, 0.30, 0.18), Some(120_000.0));
        src.run(6.0);
        src.torch(at(0.0, 0.0, 0.0), None);
        src.run(0.2);
        assert!(
            src.read().burning > 0,
            "source fire never caught (threads={threads})"
        );

        let capture_box = NativeFireVoxelBox {
            corner: NativeVoxelAddress { x: 2, y: 0, z: 2 },
            size: NativeVoxelBodyCell { x: 16, y: 8, z: 8 },
        };
        let captured = src.capture(&[capture_box]);
        assert_eq!(
            captured.len(),
            1,
            "expected 1 captured box (threads={threads})"
        );
        let (part, bytes) = &captured[0];
        assert!(part.burning > 0 && !bytes.is_empty(), "{part:?}");

        let mut dst = FineWorld::new(0.03125, 16, threads);
        dst.fill([-16, -4, -16], [32, 0, 32], Some(STONE));
        // Restore at a shifted (different phase) corner to exercise Keepsake::by.
        dst.fill([5, 0, 3], [21, 8, 11], Some(TIMBER));
        let restored = dst.restore(NativeVoxelAddress { x: 5, y: 0, z: 3 }, bytes);
        assert!(
            restored.understood && restored.cells > 0 && restored.left_out == 0,
            "restore failed (threads={threads}): {restored:?}"
        );
        dst.run(0.5);
        assert!(
            dst.read().burning > 0,
            "restored coarsened fire did not keep burning (threads={threads})"
        );
    }
}

/// A 4 cm burnable body inside a 3.125 cm session is accepted (coarsened fire
/// cell edge is 0.125 m >= 0.04 m) and catches fire cleanly.
#[test]
fn four_cm_body_burns_in_three_cm_session() {
    let mut world = FineWorld::new(0.03125, 16, true);
    world.fill([-16, -4, -16], [16, 0, 16], Some(STONE));
    let body = world.body([6, 6, 6], 0.04, at(0.1, 0.02, 0.1), TIMBER);
    assert_eq!(
        world.add_bodies(&[body]),
        ABI_OK,
        "4 cm body should be accepted in a 3.125 cm coarsened fire session"
    );
    // Torch in open air right beside the 0.24 m body ([0.10..0.34, 0.02..0.26, 0.10..0.34]).
    world.torch(at(0.05, 0.12, 0.22), Some(120_000.0));
    world.run(6.0);
    assert!(
        world.read().burning > 0,
        "4 cm body in 3.125 cm session should catch fire"
    );
}

/// Sleeping unchanged bodies are not walked every tick while a fire burns;
/// moving one body reconciles only that body.
#[test]
fn sleeping_bodies_are_not_walked_every_frame() {
    let mut world = FineWorld::new(0.125, 16, true);
    world.fill([-8, -1, -8], [8, 0, 8], Some(STONE));
    world.fill([0, 0, 0], [2, 2, 2], Some(TIMBER));
    let mut body_ids = Vec::new();
    for i in 0..32 {
        let id = world.body(
            [2, 2, 2],
            0.125,
            at(2.0 + (i as f32) * 0.5, 0.5, 2.0),
            TIMBER,
        );
        body_ids.push(id);
    }
    assert_eq!(world.add_bodies(&body_ids), ABI_OK);
    world.torch(at(0.12, 0.2, 0.12), Some(90_000.0));
    world.run(0.3);
    assert!(world.read().burning > 0 || !world.read().at_rest);

    let visits_after_init = world.services.fire.fires[&world.fire.value].body_reconcile_visits;
    assert_eq!(
        visits_after_init, 32,
        "initial sync reconciles all 32 bodies once"
    );

    // Step 10 frames with all 32 bodies asleep and untouched: zero visits.
    world.run(1.0);
    let visits_after_sleep = world.services.fire.fires[&world.fire.value].body_reconcile_visits;
    assert_eq!(
        visits_after_sleep, visits_after_init,
        "sleeping bodies should not be walked on idle frames"
    );

    // Move exactly 1 body: reconciles only that 1 body (not all 32).
    let moved = body_ids[0];
    world.call(|_, api| {
        let req = NativeVoxelBodyPoseRequest {
            body: NativeVoxelBodyReference { value: moved },
            transform: NativeTransform {
                translation: at(2.25, 0.75, 2.0),
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
        };
        let mut readout = NativeVoxelBodyReadout::default();
        ask!(api.voxel_bodies, set_pose, req, &mut readout);
    });
    world.run(0.2);
    let visits_after_move = world.services.fire.fires[&world.fire.value].body_reconcile_visits;
    assert_eq!(
        visits_after_move - visits_after_sleep,
        1,
        "moving 1 body should reconcile only 1 body, not all 32"
    );
}

/// R13270-3: At 3.125 cm (`k = 4`), fire chunk `x = 1` covers session voxels
/// `64..128` (`x = 2.0..4.0 m`). `read_wanted` requests session tiles `4..8`
/// (starting at tile 4, not tile 1), a distinct height and burning cover placed
/// at session voxel 64 (tile 4, col 0) arrive at world `x ≈ 2.0 m` (not tile 1),
/// and later updates to tile 4 re-pool and ignite at the updated location.
#[test]
fn open_ground_coarsening_maps_session_tiles_and_updates_at_voxel_64() {
    const GRASS: u32 = 6;
    let mut world = FineWorld::with_open_ground(0.03125, 16, true, true);
    assert_eq!(world.services.fire.fires[&world.fire.value].coarsen, 4);

    let grass = NativeFireMatter {
        material_slot: GRASS,
        ignites: 220.0,
        skin: 110.0,
        sheds: 40.0,
        power: 350_000.0,
        seconds: 14.0,
        grows: 1.0,
        sustains: 1.2,
        creeps: 0.04,
        smoke: 5.0,
        holds: 0.6,
        ..NativeFireMatter::default()
    };
    world.call(|world, api| {
        let req = NativeFireMattersRequest {
            fire: world.fire,
            matters: &grass,
            matters_len: 1,
            removed: null_mut(),
            removed_len: 0,
        };
        ask!(api.fire, set_matters, &req);
    });

    // Torch at world x = 2.06 m (session voxel 66 -> fire chunk fx = 1, cell 16),
    // y = 0.56 m (just above the 0.50 m mound placed at voxel 64 in tile (4, 0)),
    // z = 0.06 m (session voxel 2 -> fire chunk fz = 0, cell 0).
    world.torch(at(2.06, 0.56, 0.06), Some(120_000.0));
    world.run(0.2);

    let wanted = world.call(|world, api| {
        let mut res = NativeFireTilesResult {
            tiles: null_mut(),
            tiles_len: 0,
        };
        ask!(api.fire, read_wanted, world.fire, &mut res);
        unsafe { borrowed_slice(res.tiles, res.tiles_len, "tiles") }
            .unwrap()
            .to_vec()
    });
    assert!(
        wanted.contains(&NativeFireTile { x: 4, z: 0 }),
        "fire chunk fx=1 (voxel 64) must request session tile (4, 0), got {wanted:?}"
    );
    assert!(
        !wanted.contains(&NativeFireTile { x: 1, z: 0 }),
        "fire chunk fx=1 must NOT mistakenly request session tile (1, 0), got {wanted:?}"
    );

    let give_tile = |world: &mut FineWorld,
                     tile: NativeFireTile,
                     heights: &[f32; COLUMNS],
                     slots: &[u32; COLUMNS],
                     covers: &[u32; COLUMNS]| {
        world.call(|world, api| {
            let req = NativeFireGroundRequest {
                fire: world.fire,
                tile,
                heights: heights.as_ptr(),
                heights_len: heights.len(),
                slots: slots.as_ptr(),
                slots_len: slots.len(),
                covers: covers.as_ptr(),
                covers_len: covers.len(),
            };
            ask!(api.fire, set_ground, &req);
        });
    };

    // Provide all wanted tiles (and also supply tile (1, 0) as flat bare stone to
    // prove tile (1, 0) has no effect at voxel 64).
    let mut all_tiles = wanted;
    all_tiles.push(NativeFireTile { x: 1, z: 0 });
    for tile in all_tiles {
        let mut heights = [0.0_f32; COLUMNS];
        let slots = [STONE; COLUMNS];
        let mut covers = [BARE; COLUMNS];
        if tile == (NativeFireTile { x: 4, z: 0 }) {
            // Distinct 0.50 m mound and burning grass cover ONLY at voxel (64, 0)
            // (column (0, 0) of tile (4, 0)).
            heights[0] = 0.50;
            covers[0] = GRASS;
        }
        give_tile(&mut world, tile, &heights, &slots, &covers);
    }

    // Step until the grass cover at voxel 64 catches fire.
    let mut caught_at_64 = None;
    for _ in 0..30 {
        world.run(0.2);
        // Feed any newly wanted neighbouring chunks as flat bare stone so rays/flames progress.
        let more = world.call(|world, api| {
            let mut res = NativeFireTilesResult {
                tiles: null_mut(),
                tiles_len: 0,
            };
            ask!(api.fire, read_wanted, world.fire, &mut res);
            unsafe { borrowed_slice(res.tiles, res.tiles_len, "tiles") }
                .unwrap()
                .to_vec()
        });
        let flat = [0.0_f32; COLUMNS];
        let stone = [STONE; COLUMNS];
        let bare = [BARE; COLUMNS];
        for tile in more {
            give_tile(&mut world, tile, &flat, &stone, &bare);
        }
        if let Some(change) = world.changes.iter().find(|c| {
            c.ground && c.event == NativeFireEvent::Caught && c.address.x == 64 && c.address.z == 0
        }) {
            caught_at_64 = Some(*change);
            break;
        }
    }
    let change = caught_at_64.expect("cover at session voxel 64 (tile 4) should catch fire");
    assert!(
        (change.position.x - 2.0625).abs() < 0.01,
        "voxel 64 ground fire should sit at x ≈ 2.0625 m, got {:?}",
        change.position
    );
    assert!(
        change.position.y > 0.35 && change.position.y < 0.55,
        "0.50 m mound at voxel 64 should burn near y ≈ 0.44 m (not y ≈ 0 m), got {:?}",
        change.position
    );

    // Now update tile (4, 0) in place: add a 0.75 m mound + grass cover at
    // column (4, 0) -> session voxel 68 (x = 2.125..2.25 m) and move torch there.
    let mut updated_heights = [0.0_f32; COLUMNS];
    let updated_slots = [STONE; COLUMNS];
    let mut updated_covers = [BARE; COLUMNS];
    updated_heights[0] = 0.50;
    updated_heights[4] = 0.75;
    updated_covers[4] = GRASS;
    give_tile(
        &mut world,
        NativeFireTile { x: 4, z: 0 },
        &updated_heights,
        &updated_slots,
        &updated_covers,
    );
    world.torch(at(2.18, 0.82, 0.06), Some(120_000.0));
    let mut caught_at_68 = None;
    for _ in 0..30 {
        world.run(0.2);
        if let Some(change) = world.changes.iter().find(|c| {
            c.ground && c.event == NativeFireEvent::Caught && c.address.x == 68 && c.address.z == 0
        }) {
            caught_at_68 = Some(*change);
            break;
        }
    }
    let updated = caught_at_68.expect("updated tile (4, 0) column at voxel 68 should catch fire");
    assert!(
        (updated.position.x - 2.1875).abs() < 0.01 && updated.position.y > 0.60,
        "updated mound at voxel 68 should burn near (2.1875, 0.6875), got {:?}",
        updated.position
    );
}

/// R13270-2: A 0.25 m body inside a 0.03125 m session (pooled fire edge 0.125 m,
/// split = 2) is accepted, covers its full physical 1.0 m × 0.5 m × 0.5 m extent,
/// ignites at its far end, emits valid char & burn body-cell edits, and
/// roundtrips capture/restore cleanly.
#[test]
fn coarse_body_covers_physical_extent_ignites_and_emits_body_edits() {
    let mut world = FineWorld::new(0.03125, 16, true);
    world.fill([-16, -4, -16], [64, 0, 32], Some(STONE));

    // 4×2×2 body of 0.25 m cells -> physical extent [0.0..1.0, 0.25..0.75, 0.0..0.5] m.
    // Pooled fire cell edge is 0.125 m -> split = 2 (8×4×4 fire-body cells).
    let body = world.body([4, 2, 2], 0.25, at(0.0, 0.25, 0.0), TIMBER);
    assert_eq!(
        world.add_bodies(&[body]),
        ABI_OK,
        "0.25 m body must be accepted in a 0.03125 m session (pooled 0.125 m fire)"
    );
    assert_eq!(
        world.services.fire.fires[&world.fire.value].bodies[&body]
            .blocks
            .split,
        2
    );

    // Place torch right under the FAR end of the body (x = 0.88 m -> cell x = 3
    // of [0..4), y = 0.12 m below the beam at y = 0.25..0.75 m, z = 0.35 m ->
    // cell z = 1). If the body did not span its full 1.0 m extent, nothing
    // would be above x = 0.88 m to ignite.
    world.torch(at(0.88, 0.12, 0.35), Some(120_000.0));
    world.run(8.0);
    assert!(
        world.read().burning > 0,
        "0.25 m coarse body should ignite at its far 0.88 m end"
    );

    // Capture & restore the burning coarse body into a second 3.125 cm world.
    let captured = world.call(|world, api| {
        let body_ref = NativeVoxelBodyReference { value: body };
        let req = NativeFireCaptureRequest {
            fire: world.fire,
            bodies: &body_ref,
            bodies_len: 1,
            boxes: null_mut(),
            boxes_len: 0,
        };
        ask!(api.fire, begin_capture, &req);
        let read_req = NativeFireCaptureReadRequest {
            fire: world.fire,
            wait: true,
        };
        let mut res: NativeFireCaptureResult = unsafe { std::mem::zeroed() };
        ask!(api.fire, read_capture, &read_req, &mut res);
        assert!(res.ready);
        let parts = unsafe { borrowed_slice(res.parts, res.parts_len, "parts") }.unwrap();
        let bytes = unsafe { borrowed_slice(res.bytes, res.bytes_len, "bytes") }.unwrap();
        let part = parts[0];
        let first = part.first as usize;
        (part, bytes[first..first + part.length as usize].to_vec())
    });
    assert!(captured.0.burning > 0 && !captured.1.is_empty());
    let mut other = FineWorld::new(0.03125, 16, true);
    let twin = other.body([4, 2, 2], 0.25, at(0.0, 0.25, 0.0), TIMBER);
    assert_eq!(other.add_bodies(&[twin]), ABI_OK);
    let restored = other.call(|other, api| {
        let req = NativeFireRestoreRequest {
            fire: other.fire,
            body: NativeVoxelBodyReference { value: twin },
            corner: NativeVoxelAddress::default(),
            captured: NativeByteSlice {
                bytes: captured.1.as_ptr(),
                len: captured.1.len(),
            },
        };
        let mut res = NativeFireRestoreResult::default();
        ask!(api.fire, restore, &req, &mut res);
        res
    });
    assert!(
        restored.understood && restored.cells > 0 && restored.left_out == 0,
        "coarse body restore failed: {restored:?}"
    );
    other.run(0.5);
    assert!(
        other.read().burning > 0,
        "restored 0.25 m coarse body did not keep burning"
    );

    // Continue burning original coarse body until the far cell (x = 3) chars and burns out.
    world.run(18.0);
    let body_charred: Vec<_> = world
        .changes
        .iter()
        .copied()
        .filter(|c| c.body.value == body && c.event == NativeFireEvent::Charred)
        .collect();
    let body_burnt: Vec<_> = world
        .changes
        .iter()
        .copied()
        .filter(|c| c.body.value == body && c.event == NativeFireEvent::Burnt)
        .collect();
    assert!(
        body_charred.iter().any(|c| c.body_cell.x == 3),
        "expected Charred event on far x=3 cell of 0.25 m body, got {body_charred:?}"
    );
    assert!(
        body_burnt.iter().any(|c| c.body_cell.x == 3),
        "expected Burnt event on far x=3 cell of 0.25 m body, got {body_burnt:?}"
    );
    for c in body_charred.iter().chain(body_burnt.iter()) {
        assert!(
            c.body_cell.x < 4 && c.body_cell.y < 2 && c.body_cell.z < 2,
            "body_cell out of bounds: {:?}",
            c.body_cell
        );
        assert!(
            (c.size - 0.25).abs() < 1e-5,
            "expected coarse body cell size 0.25 m, got {}",
            c.size
        );
    }
    // Verify the applied Burnt edit actually cleared the far cell in the VoxelBody.
    let cleared = world.call(|_, api| {
        let bodies = unsafe {
            &*api
                .voxel_bodies
                .context
                .cast::<crate::voxel_bodies::RuntimeVoxelBodiesBridge>()
        };
        let b = bodies.body(VoxelBodyId(body)).expect("body alive");
        body_burnt.iter().filter(|c| c.body_cell.x == 3).all(|c| {
            b.value(LocalVoxelCoord::new(
                c.body_cell.x,
                c.body_cell.y,
                c.body_cell.z,
            ))
            .material()
            .is_none()
        })
    });
    assert!(
        cleared,
        "burnt cells of coarse body should be cleared to air"
    );
}

impl FineWorld {
    fn burning(&mut self) -> Vec<NativeFireSpot> {
        self.call(|world, api| {
            let mut burning = NativeFireSpotsResult {
                spots: null_mut(),
                spots_len: 0,
            };
            ask!(api.fire, read_burning, world.fire, &mut burning);
            unsafe { borrowed_slice(burning.spots, burning.spots_len, "spots") }
                .unwrap()
                .to_vec()
        })
    }

    fn edit_body(&mut self, body: u64, cells: &[[u32; 3]], slot: u32) {
        let cells: Vec<_> = (cells.iter())
            .map(|&[x, y, z]| NativeVoxelBodyCellEdit {
                cell: NativeVoxelBodyCell { x, y, z },
                material_slot: slot,
                state: 0,
            })
            .collect();
        self.call(|_, api| {
            // SAFETY: a zeroed request or result is one of null arrays.
            let (mut request, mut result): (NativeVoxelBodyEditRequest, NativeVoxelBodyEditResult) =
                unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
            request.body.value = body;
            request.cells = cells.as_ptr();
            request.cells_len = cells.len();
            ask!(api.voxel_bodies, edit, &request, &mut result);
        });
    }
}

/// Burning voxels that the product makes char go out, whether the fire's cells
/// are as large as theirs or they are several each. Those the fire told of as
/// charred burn on where they had not charred yet.
#[test]
fn a_burning_voxel_goes_out_when_the_product_chars_it() {
    for (voxel, split) in [(0.25, 1), (0.03125, 2)] {
        let mut world = FineWorld::new(voxel, 16, true);
        let body = world.body([3, 3, 3], 0.25, at(0.0, 0.0, 0.0), TIMBER);
        assert_eq!(world.add_bodies(&[body]), ABI_OK);
        assert_eq!(
            world.services.fire.fires[&world.fire.value].bodies[&body]
                .blocks
                .split,
            split
        );
        let cells: Vec<_> = (0..27).map(|at| [at % 3, at / 3 % 3, at / 9]).collect();
        world.torch(at(0.375, 0.1, 0.85), Some(120_000.0));

        let voxel_of = |at: NativeVec3| [at.x, at.y, at.z].map(|along| (along / 0.25) as u32);

        let charred = |world: &FineWorld| -> Vec<[u32; 3]> {
            (world.changes.iter())
                .filter(|change| change.event == NativeFireEvent::Charred)
                .map(|change| [change.body_cell.x, change.body_cell.y, change.body_cell.z])
                .collect()
        };

        // Until one that charred as a whole has timber that still burns.
        let mut burns_on = false;
        for _ in 0..200 {
            world.run(0.1);
            let told = charred(&world);
            burns_on |= world.burning().iter().any(|spot| {
                spot.material_slot == TIMBER && told.contains(&voxel_of(spot.position))
            });
            if !told.is_empty() && (burns_on || split == 1) {
                break;
            }
        }
        assert_eq!(burns_on, split > 1);
        world.torch(at(0.0, 0.0, 0.0), None);
        // Some charred before the edit and are told of after it.
        let others = |world: &mut FineWorld| {
            let mut burning = world.burning();
            let told = charred(world);
            burning.retain(|spot| !told.contains(&voxel_of(spot.position)));
            burning.len()
        };
        assert!(others(&mut world) > 3);

        world.edit_body(body, &cells, CHAR);
        world.run(1.0);
        assert_eq!(others(&mut world), 0, "{voxel}");

        // Built anew, it catches, chars and is told of again.
        world.edit_body(body, &cells, TIMBER);
        world.changes.clear();
        world.torch(at(0.375, 0.1, 0.85), Some(120_000.0));
        for _ in 0..120 {
            world.run(0.5);
            if !charred(&world).is_empty() {
                break;
            }
        }
        let told: Vec<_> = world.changes.iter().map(|change| change.event).collect();
        for event in [NativeFireEvent::Caught, NativeFireEvent::Charred] {
            assert!(told.contains(&event), "{voxel}, {event:?}: {told:?}");
        }
    }
}
