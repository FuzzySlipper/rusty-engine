use super::*;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use std::{ptr::null_mut, time::Duration};

const STONE: u32 = 3;
const TIMBER: u32 = 4;
const CHAR: u32 = 5;
const GRASS: u32 = 6;
const OIL: u32 = 7;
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
        let mut changes = NativeFireChangesResult {
            changes: std::ptr::null(),
            changes_len: 0,
        };
        ask!(api.fire, read_changes, self.fire, &mut changes);
        let changes = unsafe { borrowed_slice(changes.changes, changes.changes_len, "changes") };
        let changes = changes.unwrap().to_vec();
        let edits: Vec<_> = (changes.iter())
            .filter(|change| {
                let turned = [NativeFireEvent::Charred, NativeFireEvent::Burnt];
                turned.contains(&change.event) && !change.ground
            })
            .map(|change| (change.address, change.solid.then_some(change.material_slot)))
            .collect();
        self.edit(api, &edits);
        self.changes.extend(changes);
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
        };
        let mut receipt = NativeVoxelEditReceipt::default();
        ask!(api.voxel, apply_edits, &edits, &mut receipt);
    }

    fn read(&mut self) -> NativeFireReadout {
        self.call(|world, api| {
            let mut readout = NativeFireReadout::default();
            ask!(api.fire, read, world.fire, &mut readout);
            // What happened is told of once, in whichever call comes next.
            world.follow(api);
            readout
        })
    }

    /// A flame at a point, or none.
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

fn smoke(world: &mut World, place: NativeVoxelPlaceHandle) -> NativeSmokeReadout {
    world.call(|_, api| {
        let mut readout = NativeSmokeReadout::default();
        ask!(api.smoke, read, place, &mut readout);
        readout
    })
}

#[test]
fn a_wall_burns_through_and_its_smoke_fills_the_place() {
    let (mut world, place) = house(true);
    world.torch(at(0.4, 0.4, 0.4), Some(90_000.0));
    let lit = world.run(60.0);
    world.torch(at(0.0, 0.0, 0.0), None);
    let after = world.run(130.0);
    let smoke = smoke(&mut world, place);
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
        let (mut world, _) = house(open);
        world.call(|world, api| {
            let cover = NativeFireCover {
                center: at(2.75, 0.125, 2.25),
                half_extents: at(2.0, 0.125, 1.5),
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
        world.torch(at(2.75, 0.4, 2.25), Some(3_000.0));
        world.run(5.0);
        world.torch(at(0.0, 0.0, 0.0), None);
        let after = world.run(60.0);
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
        let mut blast = NativeBlastHandle::default();
        world.call(|_, api| {
            let request = NativeBlastCreateRequest {
                place,
                world: NativeDynamicsWorldHandle::default(),
                throws: 0.0,
                cell_size: 0.0,
            };
            ask!(api.blast, create, &request, &mut blast);
            let charge = NativeBlastCharge {
                position: at(1.5, 1.0, 1.5),
                joules: 0.2 * flow_blast::TNT,
                smoke: 0.0,
            };
            let request = NativeBlastChargesRequest {
                blast,
                charges: &charge,
                charges_len: usize::from(blasts),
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
        read(&mut world);
        for _ in 0..10 {
            world.run(0.1);
            read(&mut world);
        }
        assert_eq!(read(&mut world).charges, u64::from(blasts));
        (world.count(NativeFireEvent::Out), world.read().burning)
    };
    let (still, blown) = (went_out(false), went_out(true));
    assert!(still.1 > 0 && blown.0 > still.0, "{still:?} {blown:?}");
}
