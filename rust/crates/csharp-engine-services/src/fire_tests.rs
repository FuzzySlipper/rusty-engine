use super::{skies::Skies, *};
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};
use crate::voxel_place::RuntimeVoxelPlaceBridge;
use flow_fire::CELLS;
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use std::{ptr::null_mut, time::Duration};

const STONE: u32 = 3;
const TIMBER: u32 = 4;
const CHAR: u32 = 5;
const GRASS: u32 = 6;
const OIL: u32 = 7;
const GLASS: u32 = 8;
/// Looks at the worker, 1 ms apart.
const PATIENCE: u32 = 30_000;

fn timber() -> NativeFireMatter {
    NativeFireMatter {
        material_slot: TIMBER,
        ignites: 330.0,
        skin: 2_500.0,
        sheds: 10.0,
        power: 200_000.0,
        seconds: 120.0,
        grows: 8.0,
        sustains: 1.0,
        smoke: 1.5,
        holds: 1.0,
        chars: true,
        char_slot: CHAR,
        ..NativeFireMatter::default()
    }
}

fn grass() -> NativeFireMatter {
    NativeFireMatter {
        material_slot: GRASS,
        ignites: 300.0,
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
    }
}

fn oil() -> NativeFireMatter {
    NativeFireMatter {
        material_slot: OIL,
        ignites: 180.0,
        skin: 1_000.0,
        sheds: 10.0,
        power: 900_000.0,
        seconds: 40.0,
        grows: 1.0,
        sustains: 3.0,
        creeps: 0.1,
        smoke: 20.0,
        ..NativeFireMatter::default()
    }
}

fn glass() -> NativeFireMatter {
    NativeFireMatter {
        material_slot: GLASS,
        ignites: 120.0,
        skin: 9_000.0,
        sheds: 20.0,
        breaks: true,
        ..NativeFireMatter::default()
    }
}

/// A session with a fire in it, and a product that does what the fire says.
struct World {
    services: EngineServiceSet,
    session: NativeSpatialSessionHandle,
    fire: NativeFireHandle,
    step: u64,
    changes: Vec<NativeFireChange>,
    /// The ground of a tile, where the fire asks for any.
    tile: fn(NativeFireTile) -> [Vec<u32>; 2],
    /// Tiles given.
    tiles: usize,
    /// What broke off bodies.
    pieces: Vec<u64>,
}

fn at(x: f32, y: f32, z: f32) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

fn binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

macro_rules! ask {
    ($api:expr, $call:ident, $($given:expr),*) => {
        assert_eq!(unsafe { ($api.$call)($api.context, $($given,)* null_mut()) }, ABI_OK)
    };
}

impl World {
    fn new(voxel: f64, open_ground: bool, matters: &[NativeFireMatter]) -> Self {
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
            tile: |_| unreachable!("no open ground"),
            tiles: 0,
            pieces: Vec::new(),
        };
        world.call(|world, api| {
            let config = NativeSpatialSessionConfig {
                collision_voxel_size: voxel,
                collision_chunk_size: 32,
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
            let request = NativeFireMattersRequest {
                fire: world.fire,
                matters: matters.as_ptr(),
                matters_len: matters.len(),
                removed: std::ptr::null(),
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

    /// Runs time a tenth of a second a call, waiting for the worker after each.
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
                assert!(waited < PATIENCE, "the fire never ran");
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

    /// One step of the game's, too short for a step of the fire's.
    fn moment(&mut self) {
        self.step += 1;
        let facts = crate::ocean::tests::update(self.step, 1);
        self.services.begin_update_call(binding(), facts);
        self.services.finish_call().expect("a call");
        let mut waited = 0;
        while self.read().pending_seconds > 1e-6 {
            assert!(waited < PATIENCE, "the fire never ran");
            std::thread::sleep(Duration::from_millis(1));
            waited += 1;
        }
    }

    /// The same in a place, whose smoke has moved after each tenth of a second
    /// too: only then has the air what the fire gave it and used up.
    fn run_in(&mut self, place: NativeVoxelPlaceHandle, seconds: f64) -> NativeFireReadout {
        let mut readout = self.read();
        for _ in 0..(seconds * 10.0).round() as u32 {
            readout = self.run(0.1);
            moved_smoke(self, place);
        }
        readout
    }

    /// Lets weather go on over a fire that may be at rest, ten seconds a call.
    fn wait(&mut self, seconds: u64) {
        for _ in 0..seconds / 10 {
            self.step += 600;
            let facts = crate::ocean::tests::update(self.step, 600);
            self.services.begin_update_call(binding(), facts);
            self.services.finish_call().expect("a call");
            let mut waited = 0;
            while self.read().pending_seconds > 1e-6 {
                assert!(waited < PATIENCE, "the weather never went on");
                std::thread::sleep(Duration::from_millis(1));
                waited += 1;
            }
        }
    }

    /// Does what the fire asks for, and to its voxels what it says.
    fn follow(&mut self, api: &NativeEngineApi) {
        let mut wanted = NativeFireTilesResult {
            tiles: std::ptr::null(),
            tiles_len: 0,
        };
        ask!(api.fire, read_wanted, self.fire, &mut wanted);
        let wanted = unsafe { borrowed_slice(wanted.tiles, wanted.tiles_len, "tiles") }.unwrap();
        // Giving a tile takes the list back.
        let wanted = wanted.to_vec();
        for tile in wanted {
            let [slots, covers] = (self.tile)(tile);
            let heights = [0.0; COLUMNS];
            let request = NativeFireGroundRequest {
                fire: self.fire,
                tile,
                heights: heights.as_ptr(),
                heights_len: heights.len(),
                slots: slots.as_ptr(),
                slots_len: slots.len(),
                covers: covers.as_ptr(),
                covers_len: covers.len(),
            };
            ask!(api.fire, set_ground, &request);
            self.tiles += 1;
        }
        let changes = self.read_changes(api);
        let edits: Vec<_> = (changes.iter())
            .filter(|change| {
                let turned = [
                    NativeFireEvent::Charred,
                    NativeFireEvent::Burnt,
                    NativeFireEvent::Broke,
                ];
                let voxel = !change.ground && change.body.value == 0 && change.panel.place == 0;
                turned.contains(&change.event) && voxel
            })
            .map(|change| (change.address, change.solid.then_some(change.material_slot)))
            .collect();
        self.edit(api, &edits);
        let mut burnt: BTreeMap<u64, Vec<NativeVoxelBodyCellEdit>> = BTreeMap::new();
        for change in &changes {
            let turned = [NativeFireEvent::Charred, NativeFireEvent::Burnt];
            if change.body.value != 0 && turned.contains(&change.event) {
                let cells = burnt.entry(change.body.value).or_default();
                cells.push(NativeVoxelBodyCellEdit {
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
        for (body, cells) in burnt {
            self.burn_body(api, body, &cells);
        }
        self.changes.extend(changes);
    }

    fn burn_body(&mut self, api: &NativeEngineApi, body: u64, cells: &[NativeVoxelBodyCellEdit]) {
        // SAFETY: a zeroed request or result is one of null arrays and no body.
        let (mut request, mut result): (NativeVoxelBodyEditRequest, NativeVoxelBodyEditResult) =
            unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        request.body.value = body;
        request.cells = cells.as_ptr();
        request.cells_len = cells.len();
        request.split = true;
        ask!(api.voxel_bodies, edit, &request, &mut result);
        let pieces = unsafe { borrowed_slice(result.pieces, result.pieces_len, "pieces") };
        self.pieces
            .extend(pieces.unwrap().iter().map(|piece| piece.body.value));
    }

    /// A body of timber.
    fn beam(&mut self, size: [u32; 3], edge: f64, transform: NativeTransform) -> u64 {
        let slots = vec![TIMBER; size.iter().product::<u32>() as usize];
        self.body(size, edge, transform, &slots)
    }

    fn body(
        &mut self,
        size: [u32; 3],
        edge: f64,
        transform: NativeTransform,
        slots: &[u32],
    ) -> u64 {
        self.call(|_, api| {
            // SAFETY: as above.
            let mut request: NativeVoxelBodyCreateRequest = unsafe { std::mem::zeroed() };
            let [x, y, z] = size;
            request.size = NativeVoxelBodyCell { x, y, z };
            request.cell_size = edge;
            request.transform = transform;
            request.material_slots = slots.as_ptr();
            request.material_slots_len = slots.len();
            let mut body = NativeVoxelBodyHandle::default();
            ask!(api.voxel_bodies, create, &request, &mut body);
            body.value
        })
    }

    fn set_bodies(&mut self, body: u64) -> i32 {
        self.call(|world, api| {
            let body = NativeVoxelBodyReference { value: body };
            let request = NativeFireBodiesRequest {
                fire: world.fire,
                bodies: &body,
                bodies_len: 1,
                removed: std::ptr::null(),
                removed_len: 0,
            };
            unsafe { (api.fire.set_bodies)(api.fire.context, &request, null_mut()) }
        })
    }

    /// Where everything on fire is, and of what body.
    fn burning(&mut self) -> Vec<NativeFireSpot> {
        self.call(|world, api| {
            let mut burning = NativeFireSpotsResult {
                spots: std::ptr::null(),
                spots_len: 0,
            };
            ask!(api.fire, read_burning, world.fire, &mut burning);
            let spots = unsafe { borrowed_slice(burning.spots, burning.spots_len, "spots") };
            spots.unwrap().to_vec()
        })
    }

    fn edit(&self, api: &NativeEngineApi, voxels: &[(NativeVoxelAddress, Option<u32>)]) {
        if voxels.is_empty() {
            return;
        }
        let edits: Vec<_> = (voxels.iter())
            .map(|(address, slot)| NativeVoxelEdit {
                state: 0,
                kind: if slot.is_some() {
                    NativeVoxelEditKind::Set
                } else {
                    NativeVoxelEditKind::Clear
                },
                address: *address,
                material_slot: slot.unwrap_or_default(),
            })
            .collect();
        let edits = NativeVoxelEditTransaction {
            session: self.session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            ..Default::default()
        };
        let mut receipt = NativeVoxelEditReceipt::default();
        ask!(api.voxel, apply_edits, &edits, &mut receipt);
    }

    fn read(&mut self) -> NativeFireReadout {
        self.call(|world, api| {
            let mut readout = NativeFireReadout::default();
            ask!(api.fire, read, world.fire, &mut readout);
            readout
        })
    }

    fn read_changes(&self, api: &NativeEngineApi) -> Vec<NativeFireChange> {
        let mut changes = NativeFireChangesResult {
            changes: std::ptr::null(),
            changes_len: 0,
        };
        ask!(api.fire, read_changes, self.fire, &mut changes);
        let changes = unsafe { borrowed_slice(changes.changes, changes.changes_len, "changes") };
        changes.unwrap().to_vec()
    }

    /// A flame at a point, or none.
    fn set_matters(&mut self, matters: &[NativeFireMatter]) {
        self.call(|world, api| {
            let request = NativeFireMattersRequest {
                fire: world.fire,
                matters: matters.as_ptr(),
                matters_len: matters.len(),
                removed: std::ptr::null(),
                removed_len: 0,
            };
            ask!(api.fire, set_matters, &request);
        });
    }

    /// Sets a solid of a place, or takes the one with its id away.
    fn set_solid(&mut self, place: NativeVoxelPlaceHandle, solid: NativeVoxelPlaceSolid, is: bool) {
        self.call(|_, api| {
            let request = NativeVoxelPlaceSolidsRequest {
                place,
                solids: &solid,
                solids_len: usize::from(is),
                removed: &solid.id,
                removed_len: usize::from(!is),
            };
            ask!(api.voxel_place, set_solids, &request);
        });
    }

    fn air(&mut self, place: NativeVoxelPlaceHandle) -> PlaceAir {
        self.call(|_, api| {
            // SAFETY: the bridge outlives the call.
            let places = unsafe { &*api.voxel_place.context.cast::<RuntimeVoxelPlaceBridge>() };
            places.air(place.value).expect("the place")
        })
    }

    fn torch(&mut self, position: NativeVec3, watts: Option<f32>) {
        self.call(|world, api| {
            let torch = NativeFireTorch {
                id: 1,
                position,
                watts: watts.unwrap_or_default(),
            };
            let request = NativeFireTorchesRequest {
                fire: world.fire,
                torches: &torch,
                torches_len: usize::from(watts.is_some()),
                removed: &1,
                removed_len: usize::from(watts.is_none()),
            };
            ask!(api.fire, set_torches, &request);
        });
    }

    fn weather(&mut self, wind: NativeVec3, rain: f32) {
        self.call(|world, api| {
            let fire = world.fire;
            ask!(
                api.fire,
                set_weather,
                &NativeFireWeatherRequest { fire, wind, rain }
            );
        });
    }

    fn count(&self, event: NativeFireEvent) -> usize {
        let all = self.changes.iter();
        all.filter(|change| change.event == event).count()
    }
}

/// A house of quarter-metre voxels, 5 m by 3 m by 4 m, with a corner of timber
/// at one end and a doorway in the other, open or shut.
fn house(open: bool) -> (World, NativeVoxelPlaceHandle) {
    let mut world = World::new(
        0.25,
        false,
        &[
            oil(),
            timber(),
            NativeFireMatter {
                material_slot: CHAR,
                chars: false,
                ..timber()
            },
        ],
    );
    let mut place = NativeVoxelPlaceHandle::default();
    world.call(|world, api| {
        let mut voxels = Vec::new();
        for z in 0..18_i64 {
            for y in 0..14_i64 {
                for x in 0..22_i64 {
                    let shell =
                        [0, 21].contains(&x) || [0, 13].contains(&y) || [0, 17].contains(&z);
                    let door = open && x == 21 && (1..10).contains(&y) && (6..11).contains(&z);
                    let timber = (1..13).contains(&y) && (x == 0 || z == 0 && x < 8);
                    if shell && !door {
                        let slot = if timber { TIMBER } else { STONE };
                        voxels.push((NativeVoxelAddress { x, y, z }, Some(slot)));
                    }
                }
            }
        }
        world.edit(api, &voxels);
        let request = NativeVoxelPlaceCreateRequest {
            session: world.session,
            min: NativeVoxelAddress { x: -2, y: 0, z: -2 },
            size_x: 28,
            size_y: 16,
            size_z: 24,
            cell: 0,
            subdivide: 0,
            open_slots: std::ptr::null(),
            open_slots_len: 0,
        };
        ask!(api.voxel_place, create, &request, &mut place);
        let request = NativeFirePlacesRequest {
            fire: world.fire,
            places: &place,
            places_len: 1,
        };
        ask!(api.fire, set_places, &request);
    });
    (world, place)
}

impl World {
    /// Sets charges off in a place, once that has read what was set in it, and
    /// runs a second.
    fn blast(&mut self, place: NativeVoxelPlaceHandle, charges: &[NativeBlastCharge]) {
        for waited in 0.. {
            let mut readout = NativeVoxelPlaceReadout::default();
            self.call(|_, api| ask!(api.voxel_place, read, place, &mut readout));
            if readout.reads > 0 && !readout.pending {
                break;
            }
            assert!(waited < PATIENCE, "the place was never read");
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut blast = NativeBlastHandle::default();
        self.call(|_, api| {
            let request = NativeBlastCreateRequest {
                place,
                ..Default::default()
            };
            ask!(api.blast, create, &request, &mut blast);
            let request = NativeBlastChargesRequest {
                blast,
                charges: charges.as_ptr(),
                charges_len: charges.len(),
            };
            ask!(api.blast, detonate, &request);
        });
        // The place is read before its charge goes off.
        let mut waited = 0;
        let mut read = |world: &mut World| loop {
            let mut readout = NativeBlastReadout::default();
            world.call(|_, api| ask!(api.blast, read, blast, &mut readout));
            if readout.ready && readout.pending_seconds < 1e-6 {
                return readout;
            }
            assert!(waited < PATIENCE, "the blast never ran");
            std::thread::sleep(Duration::from_millis(1));
            waited += 1;
        };
        read(self);
        for _ in 0..10 {
            self.run(0.1);
            read(self);
        }
        assert_eq!(read(self).charges, charges.len() as u64);
    }

    /// Oil on the house's floor, 192 cells of it.
    fn spill(&mut self) {
        self.pour(at(2.75, 0.125, 2.25), at(2.0, 0.125, 1.5));
    }

    fn pour(&mut self, center: NativeVec3, half_extents: NativeVec3) {
        self.call(|world, api| {
            let cover = NativeFireCover {
                center,
                half_extents,
                material_slot: OIL,
                amount: 1.0,
            };
            let request = NativeFireCoversRequest {
                fire: world.fire,
                covers: &cover,
                covers_len: 1,
            };
            ask!(api.fire, cover, &request);
        });
    }
}

fn smoke(world: &mut World, place: NativeVoxelPlaceHandle) -> NativeSmokeReadout {
    world.call(|_, api| {
        let mut readout = NativeSmokeReadout::default();
        ask!(api.smoke, read, place, &mut readout);
        readout
    })
}

/// The same once its worker is through.
fn moved_smoke(world: &mut World, place: NativeVoxelPlaceHandle) -> NativeSmokeReadout {
    for _ in 0..PATIENCE {
        let readout = smoke(world, place);
        if readout.pending_seconds <= 1e-6 {
            return readout;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the smoke never ran")
}

#[test]
fn a_wall_burns_through_and_its_smoke_fills_the_place() {
    let (mut world, place) = house(true);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    let lit = world.run(60.0);
    world.torch(at(0.0, 0.0, 0.0), None);
    let after = world.run(130.0);
    // What the last step did is told in the next call.
    world.call(|world, api| world.follow(api));
    let smoke = moved_smoke(&mut world, place);
    println!("{lit:?}\n{after:?}\n{smoke:?}");
    assert!(lit.burning > 4, "{lit:?}");
    let [charred, burnt] =
        [NativeFireEvent::Charred, NativeFireEvent::Burnt].map(|event| world.count(event));
    println!("{charred} charred, {burnt} burnt");
    assert!(charred > 40 && burnt > 20 && charred >= burnt);
    // The cells of a kind it knows are its own: none burns twice.
    assert_eq!(burnt as u64, after.burnt);
    // All its smoke is in the place or on its way there; what went through the
    // hole it burnt is not.
    assert!(smoke.smoke_added > 0.7 * after.smoke, "{smoke:?}");
    assert!(smoke.smoke_added <= after.smoke * 1.001, "{smoke:?}");
    assert!(smoke.heat_added > 0.5 * after.to_air, "{smoke:?}");
}

#[test]
fn oil_in_a_shut_room_uses_up_its_air() {
    let burnt = |open: bool| {
        let (mut world, place) = house(open);
        world.spill();
        world.torch(at(2.75, 0.4, 2.25), Some(3_000.0));
        world.run_in(place, 5.0);
        world.torch(at(0.0, 0.0, 0.0), None);
        let after = world.run_in(place, 60.0);
        println!("{after:?}");
        (after.released, world.count(NativeFireEvent::Bared))
    };
    // 192 cells of oil have some 430 MJ in them, and 60 m³ of air burn no more
    // than 90 of it.
    let ((shut, left), (open, bared)) = std::thread::scope(|scope| {
        let shut = scope.spawn(|| burnt(false));
        let open = burnt(true);
        (shut.join().unwrap(), open)
    });
    println!("{shut} J shut, {open} J open");
    assert!(shut < 110e6 && left == 0, "{shut}, {left}");
    assert!(open > 1.5 * shut, "{open} {shut}, {bared}");
}

/// Grass on both sides of a path of stone.
fn meadow(tile: NativeFireTile) -> [Vec<u32>; 2] {
    let column = |index: usize| tile.x * SIDE as i32 + (index % SIDE) as i32;
    let covers = (0..COLUMNS).map(|index| {
        if (12..15).contains(&column(index)) {
            BARE
        } else {
            GRASS
        }
    });
    [vec![STONE], covers.collect()]
}

#[test]
fn a_field_is_asked_for_as_it_burns_and_a_path_stops_it() {
    let mut world = World::new(1.0, true, &[grass()]);
    world.tile = meadow;
    world.weather(at(1.5, 0.0, 0.0), 0.0);
    world.torch(at(0.5, 0.2, 0.5), Some(3_000.0));
    world.run(4.0);
    world.torch(at(0.0, 0.0, 0.0), None);
    let after = world.run(100.0);
    println!("{} tiles, {after:?}", world.tiles);
    let bared: Vec<_> = (world.changes.iter())
        .filter(|change| change.event == NativeFireEvent::Bared)
        .collect();
    assert!(bared.len() > 60, "{}", bared.len());
    assert!(bared.iter().all(|change| {
        change.ground
            && change.address.y == -1
            && change.address.x < 12
            && change.material_slot == GRASS
    }));
    assert!(world.tiles < 40, "{}", world.tiles);
}

/// The same, but nothing burns beyond one tile of it.
fn small_meadow(tile: NativeFireTile) -> [Vec<u32>; 2] {
    if tile.x == 0 && tile.z == 0 {
        meadow(tile)
    } else {
        [vec![STONE], vec![BARE; COLUMNS]]
    }
}

/// A field on fire, on a worker's thread or in the calls.
fn lit_field(threads: bool) -> World {
    let mut world = World::new(1.0, true, &[grass()]);
    world.tile = meadow;
    for fire in world.services.fire.fires.values_mut() {
        fire.worker = Worker::new(threads, 1.0, 32, 7).unwrap();
    }
    world.set_matters(&[grass()]);
    world.weather(at(1.5, 0.0, 0.0), 0.0);
    world.torch(at(0.5, 0.2, 0.5), Some(3_000.0));
    world
}

#[test]
fn a_fire_does_the_same_where_there_is_no_thread_to_run_it() {
    let burn = |threads: bool| {
        let mut world = lit_field(threads);
        world.tile = small_meadow;
        world.run(4.0);
        world.torch(at(0.0, 0.0, 0.0), None);
        let after = world.run(600.0);
        assert_eq!(after.dropped_seconds, 0.0);
        let bared = world.count(NativeFireEvent::Bared);
        assert!(bared > 60, "{bared} bared, {after:?}");
        // With its grass burnt it went out before the time was over, and stays
        // out.
        let out = |now: &NativeFireReadout| now.at_rest && now.burning == 0 && now.watts == 0.0;
        assert!(out(&after) && after.time < 600.0, "{after:?}");
        world.wait(20);
        assert!(out(&world.read()), "{:?}", world.read());
        println!("{after:?}");
        let ran = (after.time * 10.0).round();
        format!("{ran} {} {} {:?}", after.caught, after.burnt, world.changes)
    };
    assert_eq!(burn(true), burn(false));
}

#[test]
fn a_call_that_runs_a_fire_does_not_run_all_that_waits() {
    let mut world = lit_field(false);
    world.run(8.0);
    // A minute at once, which a call would be long over.
    world.step += 3_600;
    let facts = crate::ocean::tests::update(world.step, 3_600);
    world.services.begin_update_call(binding(), facts);
    world.services.finish_call().expect("a call");
    let after = world.read();
    println!("{after:?}");
    assert!(after.pending_seconds + after.dropped_seconds > 50.0);
    // It goes on with it in the calls that follow, whatever they are for.
    let later = world.run(0.1);
    assert!(later.time > after.time && later.pending_seconds < 1e-6);
}

#[test]
fn a_field_in_the_rain_does_not_catch() {
    let mut world = World::new(1.0, true, &[grass()]);
    world.tile = meadow;
    // Two minutes of a downpour with nothing burning.
    world.weather(at(0.0, 0.0, 0.0), 30.0);
    for _ in 0..12 {
        world.step += 600;
        let facts = crate::ocean::tests::update(world.step, 600);
        world.services.begin_update_call(binding(), facts);
        world.services.finish_call().expect("a call");
        std::thread::sleep(Duration::from_millis(5));
    }
    world.torch(at(0.5, 0.2, 0.5), Some(3_000.0));
    let after = world.run(15.0);
    println!("{after:?}");
    assert_eq!(after.caught, 0);
}

#[test]
fn it_is_hot_to_stand_by_a_fire() {
    let mut world = World::new(1.0, true, &[grass()]);
    world.tile = meadow;
    world.torch(at(0.5, 0.2, 0.5), Some(3_000.0));
    world.run(20.0);
    let samples = world.call(|world, api| {
        let points = [at(0.5, -0.5, 0.5), at(3.0, 1.5, 0.5), at(11.0, 1.5, 0.5)];
        let request = NativeFireSampleRequest {
            fire: world.fire,
            points: points.as_ptr(),
            points_len: points.len(),
        };
        let mut result = NativeFireSamplesResult {
            samples: std::ptr::null(),
            samples_len: 0,
        };
        ask!(api.fire, sample, &request, &mut result);
        unsafe { borrowed_slice(result.samples, result.samples_len, "samples") }
            .unwrap()
            .to_vec()
    });
    println!("{samples:?}");
    assert!(samples[0].burning && samples[0].warmth > 250.0);
    assert!(samples[1].glare > 800.0 && samples[2].glare < samples[1].glare / 5.0);
    assert!(!samples[2].burning);
}

/// A flame that has only just caught goes out as a blast blows over it. The
/// same without the blast burns on.
#[test]
fn a_blast_blows_out_what_has_just_caught() {
    let went_out = |blasts: bool| {
        let (mut world, place) = house(true);
        world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
        let mut lit = world.run(0.1);
        for _ in 0..600 {
            if lit.burning > 0 {
                break;
            }
            lit = world.run(0.1);
        }
        assert!(lit.burning > 0, "{lit:?}");
        world.torch(at(0.0, 0.0, 0.0), None);
        let charge = NativeBlastCharge {
            position: at(1.5, 1.0, 1.5),
            joules: 0.2 * flow_blast::TNT,
            ..Default::default()
        };
        world.blast(place, &[charge][..usize::from(blasts)]);
        (world.count(NativeFireEvent::Out), world.read().burning)
    };
    let (still, blown) = (went_out(false), went_out(true));
    assert!(still.1 > 0 && blown.0 > still.0, "{still:?} {blown:?}");
}

/// The flames of a charge light the straw about it and not that behind a wall,
/// where a charge without any goes off at the same time and lights none.
#[test]
fn a_charge_with_a_flame_lights_the_straw_on_its_side_of_a_wall() {
    let lit = |flame: f32| {
        let (mut world, place) = house(false);
        world.set_matters(&[grass()]);
        world.call(|world, api| {
            let wall = (1..13)
                .flat_map(|y| (1..17).map(move |z| (NativeVoxelAddress { x: 9, y, z }, STONE)));
            let straw = (5..14)
                .filter(|x| *x != 9)
                .flat_map(|x| (6..10).map(move |z| (NativeVoxelAddress { x, y: 1, z }, GRASS)));
            let voxels: Vec<_> = wall
                .chain(straw)
                .map(|(at, slot)| (at, Some(slot)))
                .collect();
            world.edit(api, &voxels);
        });
        let charge = NativeBlastCharge {
            id: 0,
            position: at(1.6, 1.0, 2.0),
            joules: 0.3 * flow_blast::TNT,
            smoke: 20.0,
            flame,
        };
        let without = NativeBlastCharge {
            position: at(3.4, 1.0, 2.0),
            flame: 0.0,
            ..charge
        };
        world.blast(place, &[charge, without]);
        world.run(2.0);
        let caught = (world.changes.iter()).filter(|told| told.event == NativeFireEvent::Caught);
        let behind = caught.clone().filter(|told| told.address.x > 9).count();
        (caught.count() - behind, behind, world.read().released)
    };
    let (with, without) = (lit(1.5e6), lit(0.0));
    println!("{with:?} with a flame, {without:?} without");
    assert!(with.0 > 8 && with.1 == 0, "{with:?}");
    assert_eq!((without.0, without.1), (0, 0));
}

/// Water thrown on a burning wall goes off as steam into the room, which shows
/// and is gone again, and leaves the room cooler than one whose wall burns on.
#[test]
fn water_thrown_on_a_burning_wall_steams_and_cools_the_room() {
    let after = |water: f32| {
        let (mut world, place) = house(true);
        world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
        world.run(30.0);
        world.torch(at(0.4, 0.4, 0.4), None);
        world.run(1.0);
        world.call(|world, api| {
            let splash = NativeFireSplash {
                center: at(0.8, 1.6, 0.8),
                half_extents: at(0.8, 1.6, 0.8),
                water,
            };
            let request = NativeFireSplashesRequest {
                fire: world.fire,
                splashes: &splash,
                splashes_len: 1,
            };
            ask!(api.fire, wet, &request);
        });
        let mut told = Vec::new();
        for seconds in [0.5, 1.5, 3.0, 5.0, 20.0] {
            let fire = world.run_in(place, seconds);
            let room = world.call(|_, api| {
                let request = NativeSmokeRoomRequest {
                    place,
                    min: at(0.25, 0.25, 0.25),
                    max: at(5.25, 3.25, 4.25),
                };
                let mut room = NativeSmokeRoom::default();
                ask!(api.smoke, read_room, &request, &mut room);
                room
            });
            told.push((room, fire));
        }
        told
    };
    let (wet, dry) = (after(0.5), after(0.0));
    for told in [&wet, &dry] {
        for (room, fire) in told {
            let NativeSmokeRoom { warmth, steam, .. } = room;
            println!("{warmth:.1} K, {steam:.0} g show, {} burn", fire.burning);
        }
        println!("steam {:.0} g", told[4].1.steam);
    }
    let (first, last) = (wet[0], wet[4]);
    assert!(first.1.steam > 300.0 && first.1.to_water > 3e4 && first.1.burning == 0);
    assert!(first.0.steam > 100.0 && wet[3].0.steam < first.0.steam / 10.0);
    assert!(last.0.steam < 1.0 && last.0.warmth < dry[4].0.warmth - 10.0);
    assert!(dry
        .iter()
        .all(|(room, fire)| room.steam == 0.0 && fire.steam == 0.0));
}

/// Calls that only look come between the worker's news and the product's
/// update, and an update may take several steps: the product hears of each
/// change, and hears of it once.
#[test]
fn every_change_is_told_of_once_whatever_calls_come_between() {
    let (mut world, _) = house(true);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    let mut lit = world.read();
    for _ in 0..600 {
        lit = world.run(0.1);
        if lit.caught > 0 {
            break;
        }
    }
    // `run` reads the fire after its last update, as a debug command does.
    for _ in 0..3 {
        world.read();
    }
    let told = world.call(|world, api| [world.read_changes(api), world.read_changes(api)]);
    let caught = |changes: &[NativeFireChange]| {
        let all = changes.iter();
        all.filter(|change| change.event == NativeFireEvent::Caught)
            .count() as u64
    };
    assert!(lit.caught > 0);
    assert_eq!(caught(&world.changes) + caught(&told[0]), lit.caught);
    assert!(told[1].is_empty());
}

/// A voxel the product took away after it charred, and before the product
/// heard of that, does not come back.
#[test]
fn a_change_to_a_voxel_that_is_gone_is_not_told_of() {
    let (mut world, _) = house(true);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    while world.run(0.1).caught == 0 {}
    let told = world.call(|world, api| {
        let mut wall = Vec::new();
        for y in 0..14 {
            for x in 0..22 {
                wall.extend((0..18).map(|z| (NativeVoxelAddress { x, y, z }, None)));
            }
        }
        world.edit(api, &wall);
        world.read_changes(api)
    });
    assert!(told.is_empty(), "{told:?}");
}

/// Rain on grass in the open and on the same under a roof more than a chunk of
/// the fire's above it, which is made or gone before the fire is lit.
#[test]
fn rain_wets_what_is_in_the_open_and_not_what_is_under_a_high_roof() {
    let caught = |[roof, later]: [bool; 2]| {
        let mut world = World::new(0.125, false, &[grass()]);
        world.call(|world, api| {
            let mut voxels = Vec::new();
            for z in 0..12 {
                for x in 0..12 {
                    let mut stands = |y, slot| {
                        voxels.push((NativeVoxelAddress { x, y, z }, Some(slot)));
                    };
                    (0..14).for_each(|y| stands(y, STONE));
                    stands(14, GRASS);
                    if roof {
                        stands(70, STONE);
                    }
                }
            }
            world.edit(api, &voxels);
        });
        // Something keeps it awake while it rains, and nothing before.
        let fire = |watts| (at(0.75, 1.94, 0.75), watts);
        if later {
            let (point, _) = fire(0.0);
            world.torch(point, Some(1.0));
            world.run(1.0);
        }
        world.weather(at(0.0, 0.0, 0.0), 60.0);
        world.wait(120);
        let (point, watts) = fire(12_000.0);
        world.torch(point, Some(watts));
        let after = world.run(8.0);
        println!("roof {roof}, awake {later}: {after:?}");
        after.caught
    };
    for later in [false, true] {
        assert_eq!(caught([false, later]), 0, "in the open");
        assert!(caught([true, later]) > 0, "under a roof");
    }
}

/// A strip of grass in a place, which hangs in the air, so that no water of the
/// place's stands on it.
fn strip() -> (World, NativeVoxelPlaceHandle) {
    let mut world = World::new(0.125, false, &[grass()]);
    let mut place = NativeVoxelPlaceHandle::default();
    world.call(|world, api| {
        let strip = (0..64).flat_map(|x| (0..8).map(move |z| (x, z)));
        let strip: Vec<_> = strip
            .map(|(x, z)| (NativeVoxelAddress { x, y: 14, z }, Some(GRASS)))
            .collect();
        world.edit(api, &strip);
        let request = NativeVoxelPlaceCreateRequest {
            session: world.session,
            min: NativeVoxelAddress { x: -8, y: 0, z: -8 },
            size_x: 80,
            size_y: 32,
            size_z: 24,
            cell: 0,
            subdivide: 0,
            open_slots: std::ptr::null(),
            open_slots_len: 0,
        };
        ask!(api.voxel_place, create, &request, &mut place);
        let request = NativeFirePlacesRequest {
            fire: world.fire,
            places: &place,
            places_len: 1,
        };
        ask!(api.fire, set_places, &request);
    });
    (world, place)
}

/// Rain that only the place is told of puts out grass that burns.
#[test]
fn a_fire_has_the_weather_of_its_place_until_it_is_given_its_own() {
    let burns = |rain: f32, own: Option<f32>| {
        let (mut world, place) = strip();
        if let Some(rain) = own {
            world.weather(at(0.0, 0.0, 0.0), rain);
        }
        world.torch(at(0.5, 1.94, 0.5), Some(12_000.0));
        world.run(6.0);
        world.torch(at(0.0, 0.0, 0.0), None);
        let lit = world.read();
        assert!(lit.burning > 4, "{lit:?}");
        world.call(|_, api| {
            let request = NativeVoxelPlaceWeatherRequest {
                place,
                rain,
                ..Default::default()
            };
            ask!(api.voxel_place, set_weather, &request);
        });
        let after = world.run(12.0);
        println!("rain {rain}, its own {own:?}: {lit:?}, then {after:?}");
        (after.burning, after.caught - lit.caught)
    };
    let (burning, dry) = burns(0.0, None);
    assert!(
        burning > 4 && dry > 20,
        "{burning} burn and {dry} caught in the dry"
    );
    let (burning, wet) = burns(600.0, None);
    assert!(
        burning == 0 && wet < dry / 2,
        "{burning} burn and {wet} caught in the rain"
    );
    let (burning, own) = burns(600.0, Some(0.0));
    assert!(
        burning > 4 && own > dry / 2,
        "{burning} burn and {own} caught in its own weather"
    );
}

/// Gusts told of a few times a second.
#[test]
fn wind_does_not_wake_a_fire_at_rest_and_rain_does() {
    let (mut world, place) = house(true);
    let blow = |world: &mut World, x: f32, rain: f32| {
        world.call(|_, api| {
            let request = NativeVoxelPlaceWeatherRequest {
                place,
                wind: at(x, 0.0, 0.0),
                rain,
                ..Default::default()
            };
            ask!(api.voxel_place, set_weather, &request);
        });
    };
    world.wait(20);
    let rest = world.read();
    assert!(rest.at_rest);
    // Its time stands still at rest, and goes on in rain, whenever its worker
    // comes to it.
    for gust in 1..5 {
        blow(&mut world, gust as f32, 0.0);
        world.wait(10);
        assert_eq!(world.read().time, rest.time, "gust {gust}");
    }
    blow(&mut world, 5.0, 10.0);
    world.wait(10);
    assert!(world.read().time > rest.time, "rain wets what it falls on");
}

/// Grass that rain of its place's has wet dries once the place is taken from
/// the fire, though it rains on there.
#[test]
fn a_fire_taken_out_of_its_place_is_out_of_its_rain() {
    let caught = |leaves: bool| {
        let (mut world, place) = strip();
        world.call(|_, api| {
            let request = NativeVoxelPlaceWeatherRequest {
                place,
                rain: 60.0,
                ..Default::default()
            };
            ask!(api.voxel_place, set_weather, &request);
        });
        world.wait(20);
        if leaves {
            world.call(|world, api| {
                let request = NativeFirePlacesRequest {
                    fire: world.fire,
                    places: std::ptr::null(),
                    places_len: 0,
                };
                ask!(api.fire, set_places, &request);
            });
        }
        world.wait(3_600);
        world.torch(at(0.5, 1.94, 0.5), Some(12_000.0));
        let after = world.run(6.0);
        println!("leaves {leaves}: {after:?}");
        after.caught
    };
    assert_eq!(caught(false), 0, "in the rain");
    assert!(caught(true) > 0, "out of it");
}

fn turned(position: NativeVec3, degrees: f32) -> NativeTransform {
    let (sin, cos) = (degrees.to_radians() / 2.0).sin_cos();
    NativeTransform {
        translation: position,
        rotation: NativeQuat {
            x: 0.0,
            y: 0.0,
            z: sin,
            w: cos,
        },
        scale: at(1.0, 1.0, 1.0),
    }
}

fn quick_timber() -> [NativeFireMatter; 2] {
    let quick = NativeFireMatter {
        seconds: 25.0,
        ..timber()
    };
    let char = NativeFireMatter {
        material_slot: CHAR,
        chars: false,
        ..quick
    };
    [quick, char]
}

/// A beam that is a body and leans, with a torch to its middle: it chars there,
/// burns through and is two, and both go on burning where they are.
#[test]
fn a_body_burns_through_and_its_pieces_burn_on() {
    burns_through(1);
}

/// It does so by blocks as large as the voxels where its cells are finer: each
/// cell of a block chars and goes, and one of them stands for its flame.
#[test]
fn a_body_of_finer_cells_burns_through_as_well() {
    burns_through(3);
}

fn burns_through(finer: u32) {
    let mut world = World::new(0.125, false, &quick_timber());
    let size = [24, 2, 2].map(|along| along * finer);
    let edge = 0.125 / f64::from(finer);
    let beam = world.beam(size, edge, turned(at(5.0, 3.0, 5.0), 40.0));
    assert_eq!(world.set_bodies(beam), ABI_OK);
    // The middle of it, from its corner.
    let middle = at(5.0 + 0.766 * 1.5, 3.0 + 0.643 * 1.5, 5.12);
    world.torch(middle, Some(60_000.0));
    for _ in 0..1200 {
        world.run(0.1);
        if !world.pieces.is_empty() {
            break;
        }
    }
    let cells = finer.pow(3) as usize;
    let charred = world.count(NativeFireEvent::Charred);
    assert!(charred > 0 && charred.is_multiple_of(cells), "{charred}");
    assert!((world.changes.iter()).all(|change| match change.event {
        NativeFireEvent::Charred | NativeFireEvent::Burnt => change.size == edge as f32,
        _ => (change.size - 0.125).abs() < 1e-6,
    }));
    let piece = *world.pieces.first().expect("it burns through");
    world.torch(middle, None);
    world.changes.clear();
    world.run(1.0);
    let burning = world.burning();
    let of = |body| {
        burning
            .iter()
            .filter(|spot| spot.body.value == body)
            .count()
    };
    println!(
        "{} of the beam burn and {} of the piece",
        of(beam),
        of(piece)
    );
    assert!(of(beam) > 0 && of(piece) > 0);
    // On the line it leans along.
    for spot in &burning {
        let (along, up) = (spot.position.x - 5.0, spot.position.y - 3.0);
        let off = up * 0.766 - along * 0.643;
        assert!((0.0..0.25).contains(&off), "{spot:?}");
    }
    assert!(world.changes.iter().all(|change| change.body.value != 0));
    // Moved, its fire goes along.
    world.call(|_, api| {
        let request = NativeVoxelBodyPoseRequest {
            body: NativeVoxelBodyReference { value: piece },
            transform: turned(at(40.0, 3.0, 5.0), 0.0),
        };
        let mut readout = NativeVoxelBodyReadout::default();
        ask!(api.voxel_bodies, set_pose, request, &mut readout);
    });
    world.run(1.0);
    let burning = world.burning();
    let mut there = burning.iter().filter(|spot| spot.body.value == piece);
    assert!(there.clone().count() > 0 && there.all(|spot| spot.position.x > 39.0));
}

/// An edit of a burning body leaves everything else of it on fire, before the
/// fire has made its next step too.
#[test]
fn a_body_burns_on_through_an_edit() {
    let mut world = World::new(0.125, false, &quick_timber());
    let beam = world.beam([24, 2, 2], 0.125, turned(at(5.0, 3.0, 5.0), 0.0));
    assert_eq!(world.set_bodies(beam), ABI_OK);
    world.torch(at(6.5, 2.95, 5.12), Some(60_000.0));
    while world.run(0.1).burning < 6 {
        assert!(world.step < 60 * 60, "the beam never burns");
    }
    let burning = |world: &mut World| -> Vec<_> {
        let spots = world.burning().into_iter();
        spots
            .map(|spot| {
                (
                    [spot.position.x, spot.position.y, spot.position.z],
                    spot.watts,
                )
            })
            .collect()
    };
    let before = burning(&mut world);
    let edit = |world: &mut World, x: u32, y: u32, z: u32, slot: u32| {
        let cell = NativeVoxelBodyCellEdit {
            cell: NativeVoxelBodyCell { x, y, z },
            material_slot: slot,
            state: 0,
        };
        world.call(|world, api| world.burn_body(api, beam, &[cell]));
        world.moment();
    };
    // The slot of a cell at its other end.
    edit(&mut world, 23, 1, 1, CHAR);
    assert_eq!(burning(&mut world), before);
    // And one that burns, taken away.
    let ([x, y, z], _) = before[0];
    let [x, y, z] = [x - 5.0, y - 3.0, z - 5.0].map(|along| (along * 8.0) as u32);
    edit(&mut world, x, y, z, 0);
    assert_eq!(burning(&mut world), before[1..]);
}

/// Burning timber cut out of the house burns on as the body it now is, and the
/// house has none of it.
#[test]
fn what_is_detached_burns_on() {
    let (mut world, _) = house(true);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    for _ in 0..600 {
        if world.run(0.1).burning > 20 {
            break;
        }
    }
    world.torch(at(0.0, 0.0, 0.0), None);
    let before = world.run(0.2).burning;
    assert!(before > 20);
    let body = world.call(cut_loose);
    world.moment();
    let at_once = world.read().burning;
    assert!(at_once * 10 > before * 7, "{at_once} of {before} at once");
    let after = world.run(0.2).burning;
    println!("{before} burnt, and {after} after it came loose");
    assert!(after * 10 > before * 7);
    assert!((world.burning().iter()).all(|spot| spot.body.value == body));
}

/// Has the timber of [`house`] come loose from it as one body.
fn cut_loose(world: &mut World, api: &NativeEngineApi) -> u64 {
    // SAFETY: as in `burn_body`.
    let mut request: NativeVoxelBodyDetachRequest = unsafe { std::mem::zeroed() };
    let region = NativeVoxelBodySceneRegion {
        min: NativeVoxelAddress { x: 0, y: 1, z: 0 },
        max: NativeVoxelAddress { x: 8, y: 13, z: 17 },
    };
    request.session = world.session;
    request.regions = &region;
    request.regions_len = 1;
    let slots = [TIMBER, CHAR];
    request.material_slots = slots.as_ptr();
    request.material_slots_len = slots.len();
    let mut receipt = NativeVoxelBodyDetachReceipt::default();
    ask!(api.voxel_bodies, detach, &request, &mut receipt);
    receipt.body.value
}

/// A worker that is at work while a call tells it of a piece that came loose,
/// of where that stands and of the ground it left, never finds it dark: not if
/// it looks for more to do after the first of them, nor after the second.
#[test]
fn what_is_detached_burns_on_whenever_the_worker_looks() {
    for told in [1, 2] {
        let (mut world, _) = house(true);
        world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
        while world.run(0.1).burning <= 20 {
            assert!(world.step < 60 * 60, "the house never burns");
        }
        world.torch(at(0.0, 0.0, 0.0), None);
        let before = world.run(0.2).burning;
        world.call(|world, api| {
            cut_loose(world, api);
            let services = &mut world.services;
            let bodies = services.fire.bodies().unwrap();
            services.fire.part(bodies);
            bodies.sync_place_bodies();
            let scene = services.fire.spatial.scene(world.session).unwrap();
            let frame = Frame::of(&scene);
            let fire = services.fire.fires.get_mut(&world.fire.value).unwrap();
            if told == 2 {
                fire.hand_over_bodies(bodies, &frame);
            }
            fire.worker.wake();
            for _ in 0..PATIENCE {
                if fire.worker.lane.queue().segments.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let revision = world.services.fire.fires[&world.fire.value].revision;
        while world.services.fire.fires[&world.fire.value].latest.revision < revision {
            std::thread::sleep(Duration::from_millis(1));
            world.read();
        }
        let at_once = world.read().burning;
        assert!(
            at_once * 10 > before * 7,
            "{at_once} of {before} at once, told {told}"
        );
    }
}

/// Bodies that nothing burns cost nothing, including ones with cells coarser
/// than the fire's.
#[test]
fn bodies_at_rest_cost_nothing() {
    let mut world = World::new(0.125, false, &quick_timber());
    let beam = world.beam([8, 2, 2], 0.125, turned(at(5.0, 3.0, 5.0), 20.0));
    assert_eq!(world.set_bodies(beam), ABI_OK);
    let coarse = world.beam([8, 2, 2], 0.25, turned(at(9.0, 3.0, 5.0), 20.0));
    assert_eq!(world.set_bodies(coarse), ABI_OK);
    let rests = world.run(3.0);
    assert!(rests.at_rest && rests.chunks == 0, "{rests:?}");
}

/// A room whose timber burns is flooded to its middle: what the water reached
/// is out, what is over it burns on, and a torch under it lights nothing.
#[test]
fn water_puts_out_what_it_reaches() {
    const LEVEL: f32 = 1.6;
    let (mut world, place) = house(false);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    let low = |spot: &NativeFireSpot| spot.position.y < LEVEL - 0.2;
    for _ in 0..900 {
        world.run(0.1);
        let burning = world.burning();
        let under = burning.iter().filter(|spot| low(spot)).count();
        if under > 3 && burning.len() > under + 3 {
            break;
        }
    }
    let caught = world.read().caught;
    world.call(|_, api| {
        let tank = NativePlaceWaterBox {
            center: at(2.75, LEVEL / 2.0, 2.25),
            half_extents: at(2.5, LEVEL / 2.0, 2.0),
        };
        let request = NativePlaceWaterFillRequest {
            place,
            boxes: &tank,
            boxes_len: 1,
        };
        ask!(api.place_water, fill, &request);
    });
    // The place reads it on a worker of its own.
    let mut under = usize::MAX;
    for _ in 0..200 {
        world.run(0.1);
        std::thread::sleep(Duration::from_millis(2));
        under = world.burning().iter().filter(|spot| low(spot)).count();
        if under == 0 {
            break;
        }
    }
    let burning = world.burning();
    println!(
        "{caught} caught, then {} burn over the water",
        burning.len()
    );
    assert_eq!(under, 0);
    assert!(!burning.is_empty());
    // The torch is still held where it was, and has nothing to light.
    world.run(5.0);
    assert!(!world.burning().iter().any(low));
}

/// Only cells by the water are asked whether it stands on them.
#[test]
fn a_cell_soaks_where_water_stands_against_it() {
    // Voxels from its middle to where water that wets it would be.
    const AGAINST: f32 = 0.58;
    let (mut world, place) = house(true);
    world.set_solid(place, door(STONE, 0.0), true);
    world.call(|_, api| {
        let tank = NativePlaceWaterBox {
            center: at(2.0, 0.7, 2.25),
            half_extents: at(1.0, 0.5, 2.0),
        };
        let request = NativePlaceWaterFillRequest {
            place,
            boxes: &tank,
            boxes_len: 1,
        };
        ask!(api.place_water, fill, &request);
    });
    let mut soaked = 0;
    for _ in 0..40 {
        world.run(0.1);
        std::thread::sleep(Duration::from_millis(5));
        let air = world.air(place);
        let wet = air.wet_cells();
        soaked = 0;
        for (x, y, z) in
            (-3..27).flat_map(|x| (-1..17).flat_map(move |y| (-3..23).map(move |z| (x, y, z))))
        {
            let by_water = (0..6).any(|face| {
                let mut point = [x, y, z].map(|along| along as f32 + 0.5);
                point[face / 2] += if face % 2 == 0 { AGAINST } else { -AGAINST };
                air.drowns(point)
            });
            assert_eq!(air.soaks(&wet, [x, y, z]), by_water, "{x} {y} {z}");
            soaked += usize::from(by_water);
        }
    }
    println!("{soaked} soak");
    assert!(soaked > 100, "{soaked}");
}

/// What a fire keeps of which air its cells are of is what it would find if it
/// looked again, whatever changed in the place.
#[test]
fn a_fire_knows_the_air_of_its_cells_as_the_place_changes() {
    const WIND: [f32; 3] = [3.0, 0.0, 1.0];
    let (mut world, place) = house(true);
    let mut kept = Skies::default();
    let (mut held, mut warm) = (0, 0);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    for turn in 0..24 {
        match turn {
            3 => world.set_solid(place, door(STONE, 0.0), true),
            6 => world.set_solid(place, door(STONE, 35.0), true),
            9 => world.set_solid(place, door(STONE, 0.0), false),
            // A wall across the room, and out again.
            12 | 15 => world.call(|world, api| {
                let wall = (1..13).flat_map(|y| (1..17).map(move |z| (y, z)));
                let slot = (turn == 12).then_some(STONE);
                let wall = wall.map(|(y, z)| (NativeVoxelAddress { x: 11, y, z }, slot));
                world.edit(api, &wall.collect::<Vec<_>>());
            }),
            _ => {}
        }
        world.run(6.0);
        std::thread::sleep(Duration::from_millis(20));
        let air = world.air(place);
        let mut found = Skies::default();
        found.change(vec![(place.value, air.clone())]);
        kept.change(vec![(place.value, air)]);
        held += kept.known_chunks();
        for chunk in
            (-1..2).flat_map(|x| (-1..2).flat_map(move |y| (-1..3).map(move |z| [x, y, z])))
        {
            let [kept, found] = [&kept, &found].map(|skies| skies.airs(chunk, WIND));
            for index in 0..CELLS {
                let [is, looked] =
                    [&kept, &found].map(|airs| &airs.airs[usize::from(airs.of[index])]);
                assert_eq!(is, looked, "turn {turn}, {chunk:?} {index}");
                warm += usize::from(is.warmth > 1.0);
            }
        }
    }
    println!("{held} chunks held, {warm} warm");
    assert!(held > 0 && warm > 1000);
}

/// What a fire looks like is not copied again until it burnt on.
#[test]
fn a_fire_looks_the_same_between_its_steps() {
    let (mut world, _) = house(true);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    world.run(5.0);
    let picture = |world: &mut World| {
        world.call(|world, api| {
            // SAFETY: the bridge outlives the call.
            let fires = unsafe { &*api.fire.context.cast::<RuntimeFireBridge>() };
            let latest = &fires.fires[&world.fire.value].latest;
            (latest.ran, latest.picture.clone())
        })
    };
    let (mut kept, mut copied) = (0, 0);
    let mut was = picture(&mut world);
    for _ in 0..60 {
        world.moment();
        let is = picture(&mut world);
        assert!(is.0 > was.0);
        let same = Arc::ptr_eq(&is.1, &was.1);
        *(if same { &mut kept } else { &mut copied }) += 1;
        was = is;
    }
    println!("{kept} kept, {copied} copied");
    assert!(kept > 45 && copied >= 9, "{kept} {copied}");
}

/// The leaf of the house's doorway, shut, or turned out of it by some degrees.
fn door(slot: u32, degrees: f32) -> NativeVoxelPlaceSolid {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (half_sin, half_cos) = (degrees.to_radians() / 2.0).sin_cos();
    NativeVoxelPlaceSolid {
        id: 40,
        center: at(5.375 + 0.625 * sin, 1.375, 1.55 + 0.625 * cos),
        rotation: NativeQuat {
            x: 0.0,
            y: half_sin,
            z: 0.0,
            w: half_cos,
        },
        half_extents: at(0.025, 1.125, 0.625),
        material_slot: slot,
    }
}

/// A fire behind a shut door reaches what is outside through the first hole in
/// the door, not long before it is told of as gone, and never gets through one
/// of stone.
/// What happens to the door is told of as a whole, and once.
#[test]
fn a_wooden_door_burns_through_and_one_of_stone_holds() {
    let burn = |slot: u32| {
        let (mut world, place) = house(true);
        world.set_matters(&quick_timber());
        world.set_matters(&[grass()]);
        // Straw on the step.
        world.call(|world, api| {
            let step =
                (1..8).flat_map(|y| (6..11).map(move |z| NativeVoxelAddress { x: 23, y, z }));
            let step: Vec<_> = step.map(|at| (at, Some(GRASS))).collect();
            world.edit(api, &step);
        });
        world.set_solid(place, door(slot, 0.0), true);
        world.torch(at(5.1, 0.4, 2.1), Some(90_000.0));
        let mut gone = None;
        let mut outside = None;
        for tenth in 0..1800 {
            world.run(0.1);
            let mut news = world.changes.drain(..);
            let ends = news.find(|change| change.panel.place != 0 && !change.solid);
            let ends = ends.is_some();
            drop(news);
            if ends {
                gone = gone.or(Some(tenth));
                world.set_solid(place, door(slot, 0.0), false);
            }
            if world.burning().iter().any(|spot| spot.position.x > 5.7) {
                outside = outside.or(Some(tenth));
            }
            if gone.is_some() && outside.is_some() {
                break;
            }
        }
        (gone, outside)
    };
    let (wood, stone) = std::thread::scope(|scope| {
        let stone = scope.spawn(|| burn(STONE));
        (burn(TIMBER), stone.join().unwrap())
    });
    println!("gone and outside, in tenths of a second: {wood:?}, of stone {stone:?}");
    assert_eq!(stone, (None, None));
    let (Some(gone), Some(outside)) = wood else {
        panic!("{wood:?}")
    };
    assert!(outside > 100 && gone > 100, "{wood:?}");
}

/// A door tells that it caught, charred and burnt out, in that order. It takes
/// its fire along as it swings, and another one hung in its place has none.
#[test]
fn a_burning_door_swings_and_a_new_one_does_not_burn() {
    let (mut world, place) = house(true);
    world.set_matters(&quick_timber());
    world.set_solid(place, door(TIMBER, 0.0), true);
    let torch = at(5.1, 0.4, 2.1);
    world.torch(torch, Some(90_000.0));
    let of_door = |world: &World| -> Vec<NativeFireChange> {
        let all = world.changes.iter();
        all.filter(|change| change.panel.id == 40)
            .copied()
            .collect()
    };
    let burning = |world: &mut World| -> Vec<NativeFireSpot> {
        let mut spots = world.burning();
        spots.retain(|spot| spot.panel.id == 40);
        spots
    };
    while burning(&mut world).len() < 8 {
        world.run(0.1);
        assert!(world.step < 6 * 1200, "it never caught");
    }
    assert!(burning(&mut world)
        .iter()
        .all(|spot| (spot.position.x - 5.375).abs() < 0.03));
    world.torch(torch, None);
    world.set_solid(place, door(TIMBER, 90.0), true);
    world.run(0.3);
    let swung = burning(&mut world);
    println!("{} burn on it, swung", swung.len());
    assert!(
        swung.len() > 3
            && swung
                .iter()
                .all(|spot| (spot.position.z - 1.55).abs() < 0.03)
    );
    assert!(swung.iter().any(|spot| spot.position.x > 5.6));

    world.torch(at(5.6, 0.4, 1.8), Some(90_000.0));
    while of_door(&world).last().is_some_and(|change| change.solid) {
        world.run(0.1);
        assert!(world.step < 6 * 2400, "it never burnt out");
    }
    let told = of_door(&world);
    let events: Vec<_> = told.iter().map(|change| change.event).collect();
    println!("{events:?}");
    let first = |event| {
        events
            .iter()
            .position(|told| *told == event)
            .expect("told of")
    };
    assert!(first(NativeFireEvent::Caught) == 0 && first(NativeFireEvent::Charred) > 0);
    assert_eq!(first(NativeFireEvent::Burnt), events.len() - 1);
    let charred = &told[first(NativeFireEvent::Charred)];
    assert_eq!(
        (charred.material_slot, charred.panel.place),
        (CHAR, place.value)
    );
    // Nobody took it away: it is told of no more.
    world.run(2.0);
    assert_eq!(of_door(&world).len(), told.len());

    world.torch(torch, None);
    world.set_solid(place, door(TIMBER, 0.0), false);
    world.set_solid(place, door(TIMBER, 0.0), true);
    world.run(0.3);
    assert!(burning(&mut world).is_empty());
}

/// The window of a burning shut room falls out, and with the air that comes in
/// by it more burns than behind bricks.
#[test]
fn a_fire_breaks_its_window_and_breathes() {
    let burn = |slot: u32| {
        let (mut world, _) = house(false);
        world.set_matters(&quick_timber());
        world.set_matters(&[glass()]);
        world.call(|world, api| {
            let wall = |x: i64| {
                (1..13).flat_map(move |y| (0..17).map(move |z| NativeVoxelAddress { x, y, z }))
            };
            // Its timber would burn through and let air in, too.
            let back = (1..13)
                .flat_map(|y| (0..8).map(move |x| NativeVoxelAddress { x, y, z: 0 }))
                .chain(wall(0))
                .map(|at| (at, Some(STONE)));
            let pane = wall(21)
                .filter(|at| (3..11).contains(&at.y) && (4..14).contains(&at.z))
                .map(|at| (at, Some(slot)));
            let voxels: Vec<_> = back.chain(pane).collect();
            world.edit(api, &voxels);
        });
        world.spill();
        world.torch(at(2.75, 0.4, 2.25), Some(3_000.0));
        world.run(5.0);
        world.torch(at(0.0, 0.0, 0.0), None);
        let after = world.run(100.0);
        let broke = world
            .changes
            .iter()
            .filter(|change| change.event == NativeFireEvent::Broke);
        assert!(broke
            .clone()
            .all(|change| change.material_slot == GLASS && !change.solid));
        (broke.count(), after.released)
    };
    let (glass, bricks) = std::thread::scope(|scope| {
        let bricks = scope.spawn(|| burn(STONE));
        (burn(GLASS), bricks.join().unwrap())
    });
    println!("broken and joules: {glass:?} behind glass, {bricks:?} behind bricks");
    assert!(glass.0 > 40 && bricks.0 == 0);
    assert!(glass.1 > 1.3 * bricks.1);
}

/// A crowd on the floor of a house, on a grid of quarter metres.
fn crowd(world: &mut World, bodies: &[NativeCrowdBody]) -> NativeCrowdHandle {
    world.call(|world, api| {
        let cells: Vec<_> = (1..21_i64)
            .flat_map(|x| (1..17_i64).map(move |z| NativePlanarNavCell { x, y: 1, z }))
            .collect();
        let request = NativeNavigationReplaceRequest {
            session: world.session,
            config: NativePlanarNavConfig {
                grid_id: 1,
                cell_size: 0.25,
                chunk_size: 16,
                max_step_cells: 1,
                steps: NativeNavigationSteps::Straight,
            },
            cells: cells.as_ptr(),
            cells_len: cells.len(),
            edges: std::ptr::null(),
            edges_len: 0,
        };
        let mut receipt = NativeNavigationReplaceReceipt::default();
        ask!(api.spatial, replace_navigation, &request, &mut receipt);
        let mut crowd = NativeCrowdHandle::default();
        let request = NativeCrowdCreateRequest {
            session: world.session,
            stepping: NativeCrowdStepping::Updates,
        };
        ask!(api.crowd, create, &request, &mut crowd);
        let request = NativeCrowdBodiesRequest {
            crowd,
            bodies: bodies.as_ptr(),
            bodies_len: bodies.len(),
            removed: std::ptr::null(),
            removed_len: 0,
        };
        ask!(api.crowd, set_bodies, &request);
        crowd
    })
}

fn walker(id: u64, x: f32, z: f32) -> NativeCrowdBody {
    NativeCrowdBody {
        id,
        position: at(x, 0.375, z),
        radius: 0.25,
        height: 1.75,
        speed: 1.4,
        weight: 1.0,
        ..NativeCrowdBody::default()
    }
}

fn heed(world: &mut World, crowd: NativeCrowdHandle, place: NativeVoxelPlaceHandle) {
    world.call(|world, api| {
        let request = NativeCrowdDangersRequest {
            crowd,
            places: &place,
            places_len: 1,
            fires: &world.fire,
            fires_len: 1,
            smoke_metres: 100.0,
            glare_metres: 15.0,
            water_metres: 20.0,
            wades_metres: 1.2,
        };
        ask!(api.crowd, set_dangers, &request);
    });
}

fn walkers(
    world: &mut World,
    crowd: NativeCrowdHandle,
) -> (Vec<NativeCrowdWalker>, NativeCrowdReadout) {
    world.call(|_, api| {
        let mut result = NativeCrowdWalkersResult {
            walkers: std::ptr::null(),
            walkers_len: 0,
        };
        ask!(api.crowd, read_walkers, crowd, &mut result);
        let all = unsafe { borrowed_slice(result.walkers, result.walkers_len, "walkers") };
        let all = all.unwrap().to_vec();
        let mut readout = NativeCrowdReadout::default();
        ask!(api.crowd, read, crowd, &mut readout);
        (all, readout)
    })
}

/// Of two ways out the nearer one leads past a fire.
#[test]
fn a_crowd_takes_the_way_that_does_not_burn() {
    let ends = [false, true].map(|burns| {
        let (mut world, place) = house(true);
        let crowd = crowd(&mut world, &[walker(1, 2.4, 1.6)]);
        heed(&mut world, crowd, place);
        if burns {
            world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
            for _ in 0..600 {
                world.run(0.1);
                if walkers(&mut world, crowd).0[0].glare > 300.0 {
                    break;
                }
            }
            // And the ways are priced by it.
            for _ in 0..30 {
                world.run(0.1);
            }
        }
        world.call(|_, api| {
            let points = [at(1.0, 0.375, 0.8), at(4.6, 0.375, 2.0)];
            let request = NativeCrowdPointsRequest {
                crowd,
                id: 3,
                points: points.as_ptr(),
                points_len: points.len(),
            };
            ask!(api.crowd, set_points, &request);
            let goal = NativeCrowdGoal {
                id: 1,
                aim: NativeCrowdAim::Nearest,
                whom: 3,
                distance: 0.3,
                ..NativeCrowdGoal::default()
            };
            let request = NativeCrowdGoalsRequest {
                crowd,
                goals: &goal,
                goals_len: 1,
            };
            ask!(api.crowd, set_goals, &request);
        });
        // A fire at rest ends a run, and the crowd still has to walk.
        for _ in 0..80 {
            world.run(0.1);
        }
        let (all, readout) = walkers(&mut world, crowd);
        println!("{burns}: {:?}\n{readout:?}", all[0]);
        assert_eq!(all[0].state, NativeCrowdState::Stands);
        assert_eq!(readout.danger_cells > 20, burns);
        assert_eq!(all[0].glare > 10.0, burns);
        all[0].position.x
    });
    assert!(ends[0] < 1.5 && ends[1] > 4.0, "{ends:?}");
}

#[test]
fn who_stands_in_a_flooded_house_is_afloat() {
    let (mut world, place) = house(false);
    let crowd = crowd(&mut world, &[walker(1, 2.4, 1.6), walker(2, 4.0, 3.0)]);
    heed(&mut world, crowd, place);
    world.run(0.3);
    let (all, _) = walkers(&mut world, crowd);
    assert!(all.iter().all(|one| one.water_depth == 0.0), "{all:?}");
    world.call(|_, api| {
        let tank = NativePlaceWaterBox {
            center: at(2.75, 1.0, 2.25),
            half_extents: at(2.5, 1.0, 2.0),
        };
        let request = NativePlaceWaterFillRequest {
            place,
            boxes: &tank,
            boxes_len: 1,
        };
        ask!(api.place_water, fill, &request);
    });
    // The place reads it on a worker of its own.
    for _ in 0..200 {
        world.run(0.1);
        std::thread::sleep(Duration::from_millis(2));
        if walkers(&mut world, crowd).0[0].state == NativeCrowdState::Afloat {
            break;
        }
    }
    let swims = at(2.6, 0.9, 1.6);
    world.call(|_, api| {
        let to = NativeCrowdPlace {
            id: 1,
            position: swims,
            ..NativeCrowdPlace::default()
        };
        let request = NativeCrowdPlacesRequest {
            crowd,
            places: &to,
            places_len: 1,
        };
        ask!(api.crowd, place, &request);
    });
    for _ in 0..5 {
        world.run(0.1);
    }
    let (all, readout) = walkers(&mut world, crowd);
    println!("{all:?}\n{readout:?}");
    // One was lifted, over its own depth still less than it wades in.
    assert_eq!(all[1].state, NativeCrowdState::Afloat);
    assert!(all[1].water_depth > 1.2, "{:?}", all[1]);
    assert_eq!((all[0].position.x, all[0].position.y), (swims.x, swims.y));
    assert!(readout.afloat >= 1);
}

#[test]
fn danger_surcharge_on_dear_cells_and_water_under_closed_areas_work_end_to_end() {
    // Part 1: A Dear(8) area covers the whole house while a fire burns beside
    // the nearer exit. With a modest glare weight (surcharge < 7), applying
    // danger BEFORE max(_, 8) would swallow the glare completely and send the
    // default walker to the burning near exit. Applying danger AFTER Dear(8)
    // raises the burning side above 8 so both the default walker and one
    // ignoring the Dear area pick the safe far exit.
    const AREA: u64 = 51;
    let (mut world, place) = house(true);
    let fire_crowd = crowd(&mut world, &[walker(1, 2.4, 1.6), walker(2, 2.4, 2.2)]);
    world.call(|world, api| {
        let dear = NativeNavigationArea {
            id: AREA,
            min: at(0.0, 0.0, 0.0),
            max: at(6.0, 3.0, 4.5),
            kind: NativeNavigationAreaKind::Dear,
            traversal_cost: 8,
            ..Default::default()
        };
        let request = NativeNavigationAreasRequest {
            session: world.session,
            areas: &dear,
            areas_len: 1,
            removed: std::ptr::null(),
            removed_len: 0,
            grid_id: 1,
        };
        ask!(api.spatial, set_navigation_areas, &request);
        let ignored = NativeCrowdIgnoredAreasRequest {
            crowd: fire_crowd,
            id: 1,
            areas: &AREA,
            areas_len: 1,
        };
        ask!(api.crowd, set_ignored_areas, &ignored);
        let dangers = NativeCrowdDangersRequest {
            crowd: fire_crowd,
            places: &place,
            places_len: 1,
            fires: &world.fire,
            fires_len: 1,
            smoke_metres: 40.0,
            glare_metres: 5.0,
            water_metres: 20.0,
            wades_metres: 1.2,
        };
        ask!(api.crowd, set_dangers, &dangers);
    });
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    for _ in 0..600 {
        world.run(0.1);
        if walkers(&mut world, fire_crowd).0[0].glare > 300.0 {
            break;
        }
    }
    for _ in 0..30 {
        world.run(0.1);
    }
    world.call(|_, api| {
        let points = [at(1.0, 0.375, 0.8), at(4.6, 0.375, 2.0)];
        let request = NativeCrowdPointsRequest {
            crowd: fire_crowd,
            id: 3,
            points: points.as_ptr(),
            points_len: points.len(),
        };
        ask!(api.crowd, set_points, &request);
        let goals = [1u64, 2].map(|id| NativeCrowdGoal {
            id,
            aim: NativeCrowdAim::Nearest,
            whom: 3,
            distance: 0.3,
            ..NativeCrowdGoal::default()
        });
        let request = NativeCrowdGoalsRequest {
            crowd: fire_crowd,
            goals: goals.as_ptr(),
            goals_len: goals.len(),
        };
        ask!(api.crowd, set_goals, &request);
    });
    for _ in 0..80 {
        world.run(0.1);
    }
    let (all, readout) = walkers(&mut world, fire_crowd);
    assert!(readout.danger_cells > 10, "{readout:?}");
    for one in &all {
        assert_eq!(one.state, NativeCrowdState::Stands, "{one:?}");
        assert!(
            one.position.x > 4.0,
            "walker {} went to the burning exit instead of the safe one: {one:?}",
            one.id
        );
    }

    // Part 2: Closed area across a house flooded to ~0.70 m with wades = 0.76 m
    // (inside the (0.85 * wades, wades] = (0.646, 0.76] hysteresis band).
    // The default walker is blocked by the Closed area, while a walker leaving
    // out the Closed area must NOT inherit default's INFINITY for the 0.85
    // threshold and must walk across to the far side.
    let (mut world, place) = house(false);
    let water_crowd = crowd(&mut world, &[walker(1, 1.2, 1.6), walker(2, 1.2, 2.4)]);
    world.call(|world, api| {
        let closed = NativeNavigationArea {
            id: AREA,
            min: at(2.0, 0.0, 0.0),
            max: at(3.8, 3.0, 4.5),
            kind: NativeNavigationAreaKind::Closed,
            traversal_cost: 1,
            ..Default::default()
        };
        let request = NativeNavigationAreasRequest {
            session: world.session,
            areas: &closed,
            areas_len: 1,
            removed: std::ptr::null(),
            removed_len: 0,
            grid_id: 1,
        };
        ask!(api.spatial, set_navigation_areas, &request);
        let ignored = NativeCrowdIgnoredAreasRequest {
            crowd: water_crowd,
            id: 1,
            areas: &AREA,
            areas_len: 1,
        };
        ask!(api.crowd, set_ignored_areas, &ignored);
        let dangers = NativeCrowdDangersRequest {
            crowd: water_crowd,
            places: &place,
            places_len: 1,
            fires: std::ptr::null(),
            fires_len: 0,
            smoke_metres: 0.0,
            glare_metres: 0.0,
            water_metres: 20.0,
            wades_metres: 0.76,
        };
        ask!(api.crowd, set_dangers, &dangers);
        let tank = NativePlaceWaterBox {
            center: at(2.75, 0.85, 2.25),
            half_extents: at(2.5, 0.475, 2.0),
        };
        let fill = NativePlaceWaterFillRequest {
            place,
            boxes: &tank,
            boxes_len: 1,
        };
        ask!(api.place_water, fill, &fill);
    });
    for _ in 0..200 {
        world.run(0.1);
        std::thread::sleep(Duration::from_millis(2));
        if walkers(&mut world, water_crowd).0[0].water_depth > 0.66 {
            break;
        }
    }
    let depth = walkers(&mut world, water_crowd).0[0].water_depth;
    assert!(
        (0.66..0.75).contains(&depth),
        "expected water depth inside (0.85 * 0.76, 0.76), got {depth}"
    );
    // Let danger pricing settle past LOOKS_OVER updates before walking.
    for _ in 0..25 {
        world.run(0.1);
    }
    world.call(|_, api| {
        let goals = [
            NativeCrowdGoal {
                id: 1,
                aim: NativeCrowdAim::Go,
                point: at(4.4, 0.375, 1.6),
                distance: 0.3,
                ..NativeCrowdGoal::default()
            },
            NativeCrowdGoal {
                id: 2,
                aim: NativeCrowdAim::Go,
                point: at(4.4, 0.375, 2.4),
                distance: 0.3,
                ..NativeCrowdGoal::default()
            },
        ];
        let request = NativeCrowdGoalsRequest {
            crowd: water_crowd,
            goals: goals.as_ptr(),
            goals_len: goals.len(),
        };
        ask!(api.crowd, set_goals, &request);
    });
    for _ in 0..100 {
        world.run(0.1);
    }
    let (all, _) = walkers(&mut world, water_crowd);
    assert_eq!(all[0].state, NativeCrowdState::Stands, "{:?}", all[0]);
    assert!(
        all[0].position.x > 4.0,
        "ignoring walker should wade through {depth:.2} m water: {:?}",
        all[0]
    );
    assert_eq!(all[1].state, NativeCrowdState::NoWay, "{:?}", all[1]);
    assert!(all[1].position.x < 2.2, "{:?}", all[1]);
}

impl World {
    /// Captures bodies and a box of voxels in one call, and does what the fire
    /// says happened up to then.
    fn capture(
        &mut self,
        bodies: &[u64],
        boxes: &[NativeFireVoxelBox],
    ) -> Vec<(NativeFireCapturedPart, Vec<u8>)> {
        self.call(|world, api| {
            let parts = world.look_at(api, bodies, boxes);
            world.follow(api);
            parts
        })
    }

    /// The capture alone.
    fn look_at(
        &self,
        api: &NativeEngineApi,
        bodies: &[u64],
        boxes: &[NativeFireVoxelBox],
    ) -> Vec<(NativeFireCapturedPart, Vec<u8>)> {
        let bodies: Vec<_> = (bodies.iter())
            .map(|body| NativeVoxelBodyReference { value: *body })
            .collect();
        {
            let request = NativeFireCaptureRequest {
                fire: self.fire,
                bodies: bodies.as_ptr(),
                bodies_len: bodies.len(),
                boxes: boxes.as_ptr(),
                boxes_len: boxes.len(),
            };
            ask!(api.fire, begin_capture, &request);
            let request = NativeFireCaptureReadRequest {
                fire: self.fire,
                wait: true,
            };
            // SAFETY: a zeroed result is one of null arrays.
            let mut result: NativeFireCaptureResult = unsafe { std::mem::zeroed() };
            ask!(api.fire, read_capture, &request, &mut result);
            assert!(result.ready);
            let parts = unsafe { borrowed_slice(result.parts, result.parts_len, "parts") };
            let bytes = unsafe { borrowed_slice(result.bytes, result.bytes_len, "bytes") }.unwrap();
            let own = |part: &NativeFireCapturedPart| {
                let first = part.first as usize;
                (*part, bytes[first..first + part.length as usize].to_vec())
            };
            let parts = parts.unwrap().iter().map(own).collect();
            // It is read once.
            ask!(api.fire, read_capture, &request, &mut result);
            assert!(!result.ready);
            parts
        }
    }

    fn restore(
        &mut self,
        body: u64,
        corner: NativeVoxelAddress,
        bytes: &[u8],
    ) -> NativeFireRestoreResult {
        self.call(|world, api| {
            let request = NativeFireRestoreRequest {
                fire: world.fire,
                body: NativeVoxelBodyReference { value: body },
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

    /// What a body's cells are of now.
    fn slots(&mut self, body: u64) -> Vec<u32> {
        self.call(|_, api| {
            // SAFETY: the bridge outlives the call.
            let bodies = unsafe { &*api.voxel_bodies.context.cast::<RuntimeVoxelBodiesBridge>() };
            let body = bodies.body(VoxelBodyId(body)).expect("the body");
            let [wide, high, deep] = body.dims().to_array();
            let rows = (0..deep).flat_map(|z| (0..high).map(move |y| [y, z]));
            rows.flat_map(|[y, z]| (0..wide).map(move |x| LocalVoxelCoord::new(x, y, z)))
                .map(|at| {
                    let slot = body.value(at).material();
                    slot.map_or(0, |slot| u32::from(slot.raw()))
                })
                .collect()
        })
    }

    /// On a worker's thread or in the calls.
    fn runs_on(&mut self, threads: bool, voxel: f64, matters: &[NativeFireMatter]) {
        for fire in self.services.fire.fires.values_mut() {
            fire.worker = Worker::new(threads, voxel, 32, 7).unwrap();
        }
        self.set_matters(matters);
    }
}

/// A beam that burns is captured, and its cells made a body again elsewhere,
/// turned another way, in a fire of its own: it burns there as here. Of one that
/// has lost a third of its cells what they had is left out.
#[test]
fn a_captured_body_burns_on_in_another_place() {
    for (threads, finer) in [(true, 3), (false, 1)] {
        let size = [24, 2, 2].map(|along| along * finer);
        let edge = 0.125 / f64::from(finer);
        let make = |slots: Option<&[u32]>, stands| {
            let mut world = World::new(0.125, false, &quick_timber());
            world.runs_on(threads, 0.125, &quick_timber());
            let beam = match slots {
                Some(slots) => world.body(size, edge, stands, slots),
                None => world.beam(size, edge, stands),
            };
            assert_eq!(world.set_bodies(beam), ABI_OK);
            (world, beam)
        };
        let (mut world, beam) = make(None, turned(at(5.0, 3.0, 5.0), 40.0));
        world.torch(
            at(5.0 + 0.766 * 1.5, 3.0 + 0.643 * 1.5, 5.12),
            Some(60_000.0),
        );
        while world.count(NativeFireEvent::Charred) == 0 {
            world.run(0.1);
        }
        world.torch(at(0.0, 0.0, 0.0), None);
        world.run(0.1);
        let captured = world.capture(&[beam, 99], &[]);
        let [(part, bytes)] = &captured[..] else {
            panic!("{} parts", captured.len());
        };
        assert_eq!(part.body.value, beam);
        assert!(part.burning > 8 && part.charred > 0 && part.cells > 90 && part.fuel > 0.0);
        assert_eq!(part.burning, world.read().burning);

        let slots = world.slots(beam);
        let there = turned(at(-40.0, 9.0, 2.0), 75.0);
        let (mut other, again) = make(Some(&slots), there);
        let put = other.restore(again, NativeVoxelAddress::default(), bytes);
        assert!(
            put.understood && put.cells > 10 && put.left_out == 0,
            "{put:?}"
        );
        other.run(0.1);
        // The same cells burn as here.
        let twin = &other.capture(&[again], &[])[0].0;
        println!("{part:?}\n{twin:?}\n{} bytes", bytes.len());
        assert!(twin.burning.abs_diff(part.burning) * 10 <= part.burning);
        assert_eq!(twin.charred, part.charred);
        assert!((twin.fuel / part.fuel - 1.0).abs() < 0.02);
        let mut go_on = [&mut world, &mut other].map(|world| {
            world.changes.clear();
            world.run(20.0);
            world.count(NativeFireEvent::Charred) as f64
        });
        go_on.sort_by(f64::total_cmp);
        println!("{go_on:?} cells charred in twenty seconds");
        assert!(go_on[0] > 0.0);

        // Its middle third is gone, and that is where it burnt.
        let mut fewer = slots;
        for (index, slot) in fewer.iter_mut().enumerate() {
            let x = index as u32 % size[0];
            if (size[0] / 3..2 * size[0] / 3).contains(&x) {
                *slot = 0;
            }
        }
        let (mut other, again) = make(Some(&fewer), there);
        let put = other.restore(again, NativeVoxelAddress::default(), bytes);
        println!("{put:?}");
        assert!(put.understood && put.left_out > 0 && put.left_out <= put.cells);
        // Of a version that is to come.
        let mut later = bytes.clone();
        later[0] += 1;
        let put = other.restore(again, NativeVoxelAddress::default(), &later);
        assert_eq!(put, NativeFireRestoreResult::default());
    }
}

/// A house of voxels burns on, captured as a box, in a session where nobody has
/// asked for its ground yet.
#[test]
fn captured_voxels_burn_on_in_another_session() {
    let (mut world, _) = house(true);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    while world.count(NativeFireEvent::Charred) < 10 {
        world.run(0.1);
    }
    world.torch(at(0.0, 0.0, 0.0), None);
    world.run(0.1);
    let all = NativeFireVoxelBox {
        corner: NativeVoxelAddress { x: 0, y: 0, z: 0 },
        size: NativeVoxelBodyCell {
            x: 22,
            y: 14,
            z: 18,
        },
    };
    let (part, bytes) = world.capture(&[], &[all]).remove(0);
    assert!(part.body.value == 0 && part.burning > 10 && part.charred >= 10);

    let (mut other, _) = house(true);
    let burnt: Vec<_> = (world.changes.iter())
        .filter(|change| [NativeFireEvent::Charred, NativeFireEvent::Burnt].contains(&change.event))
        .map(|change| (change.address, change.solid.then_some(change.material_slot)))
        .collect();
    other.call(|world, api| world.edit(api, &burnt));
    let put = other.restore(0, all.corner, &bytes);
    assert!(put.understood && put.left_out == 0, "{put:?}");
    // It asks for the ground first.
    while other.read().burning == 0 {
        assert!(other.step < 60, "it never burns");
        other.run(0.1);
    }
    let twin = other.capture(&[], &[all]).remove(0).0;
    println!("{part:?}\n{twin:?}\n{put:?} {} bytes", bytes.len());
    assert!(twin.burning.abs_diff(part.burning) * 5 <= part.burning);
    // It may have charred another while it waited for the ground.
    assert!((part.charred..part.charred + 3).contains(&twin.charred));

    // Where no house is nothing burns.
    let mut bare = World::new(0.25, false, &[timber()]);
    let put = bare.restore(0, all.corner, &bytes);
    assert_eq!(put.left_out, put.cells);
    assert!(bare.run(1.0).at_rest);
}

/// Oil that burns on a floor and on a slab, both of stone, burns on where it is
/// put back onto such, all that was left of it. What has lost its stone is left
/// out.
#[test]
fn oil_captured_on_stone_burns_on() {
    const LONG: i64 = 24;
    let make = |long: i64| {
        let mut world = World::new(0.25, false, &[oil(), timber()]);
        let floor: Vec<_> = (0..long)
            .flat_map(|x| [0, 1].map(|z| (NativeVoxelAddress { x, y: 0, z }, Some(STONE))))
            .collect();
        world.call(|world, api| world.edit(api, &floor));
        let slots: Vec<_> = (0..2 * LONG)
            .map(|at| if at % LONG < long { STONE } else { 0 })
            .collect();
        let slab = world.body(
            [LONG as u32, 1, 2],
            0.25,
            turned(at(0.0, 4.0, 4.0), 0.0),
            &slots,
        );
        assert_eq!(world.set_bodies(slab), ABI_OK);
        world.run(0.1);
        (world, slab)
    };
    let (mut world, slab) = make(LONG);
    let half = at(3.0, 0.12, 0.25);
    world.pour(at(3.0, 0.125, 0.25), half);
    world.pour(at(3.0, 4.125, 4.25), half);
    for lit in [at(0.1, 0.35, 0.25), at(0.1, 4.35, 4.25)] {
        world.torch(lit, Some(30_000.0));
        world.run(8.0);
    }
    world.torch(at(0.0, 0.0, 0.0), None);
    world.run(0.1);
    let all = NativeFireVoxelBox {
        corner: NativeVoxelAddress { x: 0, y: 0, z: 0 },
        size: NativeVoxelBodyCell { x: 24, y: 1, z: 2 },
    };
    let captured = world.capture(&[slab], &[all]);
    let gone = world.count(NativeFireEvent::Bared) as u32;
    for (part, bytes) in &captured {
        println!("{part:?} {} bytes", bytes.len());
        assert!(part.burning > 1 && part.fuel > 0.0);
    }

    for long in [LONG, LONG / 2] {
        let (mut other, again) = make(long);
        let put = [(again, &captured[0].1), (0, &captured[1].1)]
            .map(|(body, bytes)| other.restore(body, all.corner, bytes));
        println!("{put:?}");
        let [cells, out] = [0, 1].map(|of| {
            let counts = put.map(|put| [put.cells, put.left_out][of]);
            counts.iter().sum::<u32>()
        });
        assert_eq!(cells, 4 * LONG as u32 - gone);
        assert_eq!(out, 4 * (LONG - long) as u32);
        other.run(0.2);
        let twin = other.capture(&[again], &[all]);
        for ((was, _), (is, _)) in captured.iter().zip(&twin) {
            println!("{is:?}");
            assert!(is.burning.abs_diff(was.burning) <= 2);
        }
        other.run(150.0);
        let bared = other.count(NativeFireEvent::Bared) as u32;
        assert_eq!(bared, cells - out);
    }
}

/// How a game goes through its beats: how many of them a call makes at a time,
/// turn by turn, whether those calls are updates, how many `Step`s a beat takes,
/// and how long the machine is at something else after a call.
#[derive(Debug, Clone, Copy)]
struct Pace {
    beats: &'static [u32],
    updates: bool,
    steps: u32,
    away: fn(u32) -> u64,
    /// The seconds of a step are worked out in single precision, as `1f / 60`.
    single: bool,
}

impl World {
    /// Has its fire burn by `Step` from now on, with nothing set yet but its
    /// places.
    fn steps_itself(&mut self, threads: bool, voxel: f64, matters: &[NativeFireMatter]) {
        let fire = (self.services.fire.fires.get_mut(&self.fire.value)).expect("it lives");
        fire.stepped = Some(Default::default());
        let places = fire.places.clone();
        let all = self.services.fire.places().expect("a call bound them");
        all.run_with(self.fire.value, &places);
        self.runs_on(threads, voxel, matters);
    }

    /// Beats of a game, in each of which the fire burns on for so many seconds
    /// and the game does what `each` does and what the fire says. What there was
    /// to read after every one of them.
    fn play(
        &mut self,
        pace: Pace,
        beats: u32,
        seconds: f64,
        place: Option<NativeVoxelPlaceHandle>,
        each: impl Fn(&mut Self, &NativeEngineApi, u32),
    ) -> Vec<String> {
        let mut told = Vec::new();
        let mut beat = 0;
        for call in 0.. {
            let many = pace.beats[call % pace.beats.len()].min(beats - beat);
            if many == 0 {
                break;
            }
            if pace.updates {
                self.step += u64::from(many);
                let facts = crate::ocean::tests::update(self.step, many);
                self.services.begin_update_call(binding(), facts);
            } else {
                self.services.begin_call(binding());
            }
            let api = self.services.api();
            for _ in 0..many {
                each(self, &api, beat);
                let step = match pace.single {
                    true => f64::from(seconds as f32 / pace.steps as f32),
                    false => seconds / f64::from(pace.steps),
                };
                for _ in 0..pace.steps {
                    let request = NativeFireStepRequest {
                        fire: self.fire,
                        seconds: step,
                    };
                    ask!(api.fire, step, &request);
                }
                let mut burning = NativeFireSpotsResult {
                    spots: std::ptr::null(),
                    spots_len: 0,
                };
                ask!(api.fire, read_burning, self.fire, &mut burning);
                let spots = unsafe { borrowed_slice(burning.spots, burning.spots_len, "spots") };
                let spots: Vec<_> = (spots.unwrap().iter())
                    .map(|spot| (spot.position, spot.watts, spot.warmth))
                    .collect();
                let mut line = format!("beat {beat}: {spots:?}");
                if let Some(place) = place {
                    let mut smoke = NativeSmokeReadout::default();
                    ask!(api.smoke, read, place, &mut smoke);
                    line += &format!(" smoke {} joules {}", smoke.smoke, smoke.heat);
                }
                let known = self.changes.len();
                self.follow(&api);
                line += &format!(" {:?}", &self.changes[known..]);
                told.push(line);
                beat += 1;
            }
            self.services.finish_call().expect("a call");
            std::thread::sleep(Duration::from_micros((pace.away)(call as u32)));
        }
        told
    }

    fn hold_torch(&self, api: &NativeEngineApi, position: NativeVec3, watts: Option<f32>) {
        let torch = NativeFireTorch {
            id: 1,
            position,
            watts: watts.unwrap_or_default(),
        };
        let request = NativeFireTorchesRequest {
            fire: self.fire,
            torches: &torch,
            torches_len: usize::from(watts.is_some()),
            removed: &torch.id,
            removed_len: usize::from(watts.is_none()),
        };
        ask!(api.fire, set_torches, &request);
    }
}

fn assert_same(all: &[(Pace, Vec<String>)]) {
    let (_, first) = &all[0];
    for (pace, told) in &all[1..] {
        assert_eq!(told.len(), first.len());
        for (is, was) in told.iter().zip(first) {
            assert_eq!(is, was, "{pace:?}");
        }
    }
}

const ONE_BY_ONE: Pace = Pace {
    beats: &[1],
    updates: true,
    steps: 1,
    single: false,
    away: |_| 0,
};

/// The beats of a game come out the same one an update, twenty of them in one,
/// some of each, and in calls that are no updates; by a worker that has long
/// done them or is still at it. Here a beam that chars, falls in two and is
/// moved about, in a place whose air it warms and fills with smoke.
#[test]
fn a_stepped_fire_burns_the_same_however_many_steps_an_update_makes() {
    let burn = |threads: bool, pace: Pace| {
        let (mut world, place) = house(true);
        let [timber, char] = quick_timber();
        world.steps_itself(threads, 0.25, &[timber, char]);
        let beam = world.beam([10, 1, 1], 0.25, turned(at(1.0, 1.0, 1.0), 0.0));
        assert_eq!(world.set_bodies(beam), ABI_OK);
        let told = world.play(
            pace,
            60 * 60,
            1.0 / 60.0,
            Some(place),
            |world, api, beat| {
                match beat {
                    0 => world.hold_torch(api, at(0.4, 0.4, 0.4), Some(90_000.0)),
                    1200 => world.hold_torch(api, at(2.1, 0.9, 1.1), Some(150_000.0)),
                    _ => {}
                }
                if beat % 7 == 0 && beat > 1200 {
                    let along = 1.0 + (beat - 1200) as f32 * 0.0002;
                    let request = NativeVoxelBodyPoseRequest {
                        body: NativeVoxelBodyReference { value: beam },
                        transform: turned(at(along, 1.0, 1.0), 0.0),
                    };
                    let mut readout = NativeVoxelBodyReadout::default();
                    ask!(api.voxel_bodies, set_pose, request, &mut readout);
                }
            },
        );
        let readout = world.read();
        let smoke = smoke(&mut world, place);
        println!("{} pieces, {readout:?}\n{smoke:?}", world.pieces.len());
        assert_eq!(
            (readout.pending_seconds, readout.dropped_seconds),
            (0.0, 0.0)
        );
        assert!((readout.time - 60.0).abs() < 1e-3);
        let charred = world.count(NativeFireEvent::Charred);
        println!("{charred} charred");
        assert!(charred > 20 && !world.pieces.is_empty());
        assert!(smoke.smoke > 0.0);
        (pace, told)
    };
    let paces = [
        ONE_BY_ONE,
        Pace {
            beats: &[20],
            ..ONE_BY_ONE
        },
        Pace {
            beats: &[1, 4, 2, 3],
            updates: false,
            away: |call| u64::from(call % 5) * 700,
            ..ONE_BY_ONE
        },
    ];
    let mut all: Vec<_> = std::thread::scope(|scope| {
        let runs = paces.map(|pace| scope.spawn(move || burn(true, pace)));
        runs.map(|run| run.join().expect("it burns")).into()
    });
    all.push(burn(false, ONE_BY_ONE));
    assert_same(&all);
}

/// Half a second at a time is the same as thirty short steps of it, sixty or a
/// hundred and forty-four a second, and as sixtieths in single precision, whose
/// little too much is more than a sum may miss before the minute is over.
#[test]
fn a_stepped_fire_burns_the_same_in_long_steps_and_short_ones() {
    let burn = |pace: Pace| {
        let (mut world, place) = house(true);
        let [timber, char] = quick_timber();
        world.steps_itself(true, 0.25, &[oil(), timber, char]);
        world.spill();
        let told = world.play(pace, 120, 0.5, Some(place), |world, api, beat| match beat {
            0 => world.hold_torch(api, at(0.4, 0.4, 0.4), Some(90_000.0)),
            80 => world.hold_torch(api, at(0.0, 0.0, 0.0), None),
            _ => {}
        });
        let charred = world.count(NativeFireEvent::Charred);
        assert!(charred > 20, "{charred} charred, {:?}", world.read());
        (pace, told)
    };
    let all: Vec<_> = std::thread::scope(|scope| {
        let runs = [(1, false), (30, false), (7, false), (72, false), (30, true)];
        let runs = runs.map(|(steps, single)| {
            let pace = Pace {
                steps,
                single,
                ..ONE_BY_ONE
            };
            scope.spawn(move || burn(pace))
        });
        runs.map(|run| run.join().expect("it burns")).into()
    });
    assert_same(&all);
}

/// One that is stepped goes by nothing else, and one that isn't can't be.
#[test]
fn only_a_fire_of_the_products_stepping_is_stepped() {
    let mut world = World::new(0.25, false, &[timber()]);
    let step = |world: &mut World, fire, seconds| {
        world.call(|_, api| {
            let request = NativeFireStepRequest { fire, seconds };
            unsafe { (api.fire.step)(api.fire.context, &request, null_mut()) }
        })
    };
    let by_updates = world.fire;
    assert_ne!(step(&mut world, by_updates, 0.1), ABI_OK);
    world.call(|world, api| {
        let request = NativeFireCreateRequest {
            session: world.session,
            seed: 7,
            open_ground: false,
            stepping: NativeFireStepping::Product,
        };
        ask!(api.fire, create, &request, &mut world.fire);
    });
    let own = world.fire;
    for seconds in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_ne!(step(&mut world, own, seconds), ABI_OK);
    }
    world.torch(at(0.1, 0.1, 0.1), Some(3_000.0));
    world.run(1.0);
    assert_eq!(world.read().time, 0.0);
    assert_eq!(step(&mut world, own, 1.0), ABI_OK);
    assert!((world.read().time - 1.0).abs() < 1e-9);
}

/// To begin another tenth of a second in the call that ended one is to wait for
/// it there. What a step has left over then goes with the next.
#[test]
fn a_step_that_ends_a_tenth_of_a_second_begins_no_other() {
    let mut world = World::new(0.25, false, &[timber()]);
    world.steps_itself(true, 0.25, &[timber()]);
    world.torch(at(0.1, 0.1, 0.1), Some(3_000.0));
    let own = world.fire;
    let step = |world: &mut World, seconds| {
        world.call(|_, api| {
            let request = NativeFireStepRequest { fire: own, seconds };
            ask!(api.fire, step, &request);
        });
        world.read().time
    };
    for (seconds, time) in [
        (0.15, 0.1),
        (0.05, 0.2),
        (0.25, 0.4),
        (0.03, 0.48),
        (0.02, 0.5),
    ] {
        let burnt = step(&mut world, seconds);
        assert!((burnt - time).abs() < 1e-9, "{burnt} and not {time}");
    }
    // A sixtieth in single precision is a little long, which adds up.
    let mut before = 0.5;
    for _ in 0..60 * 40 {
        let burnt = step(&mut world, f64::from(1.0_f32 / 60.0));
        let tenth = (burnt * 10.0 + 1e-6).floor() / 10.0;
        assert!(
            tenth <= before || burnt - tenth < 1e-9,
            "{before} to {burnt}"
        );
        before = burnt;
    }
    assert!((before - 40.5).abs() < 0.02, "{before}");
}

/// Whoever captures only looks. Here a beam and a wall are cut and flames left
/// on what stands after it, before the next step, and the fire is captured in
/// between, once or in every beat: it burns on as without, and what was captured
/// is as it was cut.
#[test]
fn a_capture_changes_nothing_of_a_stepped_fire() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Looks {
        Never,
        Once,
        Always,
    }
    const CUT: u32 = 40;
    let burn = |looks: Looks, steps: u32| {
        let (mut world, place) = house(true);
        let [timber, char] = quick_timber();
        world.steps_itself(true, 0.25, &[timber, char]);
        let beam = world.beam([10, 2, 2], 0.25, turned(at(1.0, 1.0, 1.0), 0.0));
        assert_eq!(world.set_bodies(beam), ABI_OK);
        let all = NativeFireVoxelBox {
            corner: NativeVoxelAddress { x: 0, y: 0, z: 0 },
            size: NativeVoxelBodyCell {
                x: 22,
                y: 14,
                z: 18,
            },
        };
        let pace = Pace {
            steps,
            ..ONE_BY_ONE
        };
        let cells = std::cell::Cell::new(0);
        let told = world.play(pace, 350, 0.1, Some(place), |world, api, beat| {
            if beat == 0 {
                world.hold_torch(api, at(0.4, 0.4, 0.4), Some(90_000.0));
            }
            if beat == CUT {
                let cut: Vec<_> = (0..4)
                    .map(|at| NativeVoxelBodyCellEdit {
                        cell: NativeVoxelBodyCell {
                            x: 4,
                            y: at % 2,
                            z: at / 2,
                        },
                        material_slot: 0,
                        state: 0,
                    })
                    .collect();
                world.burn_body(api, beam, &cut);
                let hole: Vec<_> = (3..6)
                    .flat_map(|y| (3..6).map(move |z| (NativeVoxelAddress { x: 0, y, z }, None)))
                    .collect();
                world.edit(api, &hole);
                // The last where it has not asked for the ground yet.
                let flares =
                    [at(2.1, 1.2, 1.2), at(0.2, 1.1, 1.1), at(0.1, 1.5, 4.2)].map(|center| {
                        NativeFireFlare {
                            center,
                            half_extents: at(0.5, 0.5, 0.5),
                            joules: 6.0e7,
                        }
                    });
                let request = NativeFireFlaresRequest {
                    fire: world.fire,
                    flares: flares.as_ptr(),
                    flares_len: flares.len(),
                };
                ask!(api.fire, flare, &request);
            }
            if looks == Looks::Always || looks == Looks::Once && beat == CUT {
                let parts = world.look_at(api, &[beam], &[all]);
                if beat == CUT {
                    cells.set(parts[0].0.cells);
                }
            }
        });
        let caught = world.count(NativeFireEvent::Caught);
        println!("{looks:?} {steps}: {caught} caught");
        assert!(caught > 30, "{caught}");
        (cells.get(), (pace, told))
    };
    for steps in [1, 6] {
        let all: Vec<_> = std::thread::scope(|scope| {
            let runs = [Looks::Never, Looks::Once, Looks::Always]
                .map(|looks| scope.spawn(move || burn(looks, steps)));
            runs.map(|run| run.join().expect("it burns")).into()
        });
        let (cells, all): (Vec<_>, Vec<_>) = all.into_iter().unzip();
        assert_same(&all);
        // Of 40, 4 were cut away and 16 beyond them are a body of their own.
        assert_eq!(cells[1..], [20; 2]);
    }
}

/// A game that waits until its place is read before it steps the fire gets
/// there, and burns as one that begins at once.
#[test]
fn a_place_is_read_before_its_fire_is_stepped() {
    let burn = |waits: bool| {
        let (mut world, place) = house(true);
        let [timber, char] = quick_timber();
        world.steps_itself(true, 0.25, &[timber, char]);
        for waited in 0.. {
            let mut readout = NativeVoxelPlaceReadout::default();
            world.call(|_, api| ask!(api.voxel_place, read, place, &mut readout));
            if !waits || readout.reads > 0 && !readout.pending {
                break;
            }
            assert!(waited < PATIENCE, "the place was never read");
            std::thread::sleep(Duration::from_millis(1));
        }
        if waits {
            world.run(3.0);
            assert_eq!(smoke(&mut world, place).time, 0.0);
        }
        world.play(ONE_BY_ONE, 200, 0.1, Some(place), |world, api, beat| {
            if beat == 0 {
                world.hold_torch(api, at(0.4, 0.4, 0.4), Some(90_000.0));
            }
        })
    };
    assert_same(&[(ONE_BY_ONE, burn(true)), (ONE_BY_ONE, burn(false))]);
}
