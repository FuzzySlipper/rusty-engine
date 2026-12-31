//! Scaling tests for 3-4 cm voxel places, blasts, and water breaching:
//! physical wall-strength invariance across 0.25 m / 0.125 m / 0.0625 m / 0.03125 m,
//! auto-coarsen `subdivide == 1` & 4 cm power-of-two `side`, and coarsened
//! fireball ignition distribution into coarsened fire.

use super::*;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use std::{ptr::null_mut, time::Duration};

const STONE: u32 = 3;
const BRICK: u32 = 4;
const TIMBER: u32 = 6;
const GLASS: u32 = 7;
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

fn address(x: i64, y: i64, z: i64) -> NativeVoxelAddress {
    NativeVoxelAddress { x, y, z }
}

macro_rules! ask {
    ($api:expr, $call:ident, $($given:expr),*) => {
        assert_eq!(unsafe { ($api.$call)($api.context, $($given,)* null_mut()) }, ABI_OK)
    };
}

/// A two-room house with identical physical dimensions regardless of voxel size:
/// x in [-3.0, 3.0) m, y in [0.0, 3.0) m, z in [-2.0, 2.0) m, divided at
/// x in [0.0, 0.25) m by a 25 cm thick wall of `wall_slot`.
struct ScaledHouse {
    services: EngineServiceSet,
    session: NativeSpatialSessionHandle,
    place: NativeVoxelPlaceHandle,
    step: u64,
}

impl ScaledHouse {
    fn new(voxel: f64, wall_slot: u32, subdivide: u32) -> Self {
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
        };
        let n = (0.25 / voxel).round() as i64;
        assert!((f64::from(n as i32) * voxel - 0.25).abs() < 1e-6);
        let x_min = -12 * n;
        let x_max = 12 * n;
        let y_max = 12 * n;
        let z_min = -8 * n;
        let z_max = 8 * n;
        let chunk_size = if voxel <= 0.0625 { 32 } else { 16 };
        house.call(|house, api| {
            let config = NativeSpatialSessionConfig {
                collision_voxel_size: voxel,
                collision_chunk_size: chunk_size,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            };
            ask!(api.spatial, create_session, config, &mut house.session);
            let mut stone = Vec::new();
            let mut wall = Vec::new();
            for z in z_min..z_max {
                for y in 0..y_max {
                    for x in x_min..x_max {
                        let shell = x < x_min + n
                            || x >= x_max - n
                            || y < n
                            || y >= y_max - n
                            || z < z_min + n
                            || z >= z_max - n;
                        if shell {
                            stone.push(address(x, y, z));
                        } else if (0..n).contains(&x) {
                            wall.push(address(x, y, z));
                        }
                    }
                }
            }
            house.edit(api, &stone, STONE);
            house.edit(api, &wall, wall_slot);
            let pad = 2 * n;
            let request = NativeVoxelPlaceCreateRequest {
                session: house.session,
                min: address(x_min - pad, 0, z_min - pad),
                size_x: (x_max - x_min + 2 * pad) as u32,
                size_y: (y_max + pad) as u32,
                size_z: (z_max - z_min + 2 * pad) as u32,
                cell: 0,
                subdivide,
                open_slots: null_mut(),
                open_slots_len: 0,
            };
            ask!(api.voxel_place, create, &request, &mut house.place);
        });
        house.wait_place();
        house
    }

    fn call<R>(&mut self, calls: impl FnOnce(&mut Self, &NativeEngineApi) -> R) -> R {
        self.services.begin_call(binding());
        let api = self.services.api();
        let result = calls(self, &api);
        self.services.finish_call().expect("a call");
        result
    }

    fn edit(&self, api: &NativeEngineApi, cells: &[NativeVoxelAddress], slot: u32) {
        if cells.is_empty() {
            return;
        }
        let edits: Vec<_> = cells
            .iter()
            .map(|&address| NativeVoxelEdit {
                state: 0,
                kind: if slot == 0 {
                    NativeVoxelEditKind::Clear
                } else {
                    NativeVoxelEditKind::Set
                },
                address,
                material_slot: slot,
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

    fn wait_place(&mut self) -> NativeVoxelPlaceReadout {
        let mut waited = 0;
        loop {
            let readout = self.call(|house, api| {
                let mut r = NativeVoxelPlaceReadout::default();
                ask!(api.voxel_place, read, house.place, &mut r);
                r
            });
            if !readout.pending {
                return readout;
            }
            assert!(waited < PATIENCE, "voxel place never settled");
            std::thread::sleep(Duration::from_millis(2));
            waited += 1;
        }
    }

    fn step_frames(&mut self, frames: u32) {
        self.step += u64::from(frames);
        let facts = crate::ocean::tests::update(self.step, frames);
        self.services.begin_update_call(binding(), facts);
        self.services.finish_call().expect("a call");
    }
}

/// `subdivide == 1` auto-coarsens identically to `subdivide == 0` at 3.125 cm,
/// and 4 cm voxels select a power-of-two `side` (16) instead of prime 13.
#[test]
fn voxel_place_auto_coarsen_subdivide_one_and_4cm_power_of_two_side() {
    let mut house_zero = ScaledHouse::new(0.03125, BRICK, 0);
    let mut house_one = ScaledHouse::new(0.03125, BRICK, 1);
    let (coarsen0, fine0, side0) = house_zero.call(|h, api| {
        let vp = unsafe { &*api.voxel_place.context.cast::<RuntimeVoxelPlaceBridge>() };
        let area = &vp.places[&h.place.value].area;
        (area.coarsen, area.fine(), area.side)
    });
    let (coarsen1, fine1, _side1) = house_one.call(|h, api| {
        let vp = unsafe { &*api.voxel_place.context.cast::<RuntimeVoxelPlaceBridge>() };
        let area = &vp.places[&h.place.value].area;
        (area.coarsen, area.fine(), area.side)
    });
    assert_eq!(coarsen0, 2);
    assert_eq!(coarsen1, 2);
    assert!((fine0 - 0.0625).abs() < 1e-9);
    assert!((fine1 - 0.0625).abs() < 1e-9);
    assert!(side0.is_power_of_two(), "side={side0}");

    // 4 cm session with chunk_size = 16 -> coarsen = 2 -> fine = 0.08 m -> side = 16 (not 13).
    let mut s = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    s.begin_call(binding());
    let api = s.api();
    let mut session = NativeSpatialSessionHandle::default();
    let config = NativeSpatialSessionConfig {
        collision_voxel_size: 0.04,
        collision_chunk_size: 16,
        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
    };
    ask!(api.spatial, create_session, config, &mut session);
    let mut place = NativeVoxelPlaceHandle::default();
    let request = NativeVoxelPlaceCreateRequest {
        session,
        min: address(0, 0, 0),
        size_x: 64,
        size_y: 64,
        size_z: 64,
        cell: 0,
        subdivide: 1,
        open_slots: null_mut(),
        open_slots_len: 0,
    };
    ask!(api.voxel_place, create, &request, &mut place);
    let (coarsen4, side4) = {
        let vp = unsafe { &*api.voxel_place.context.cast::<RuntimeVoxelPlaceBridge>() };
        let area = &vp.places[&place.value].area;
        (area.coarsen, area.side)
    };
    s.finish_call().expect("call");
    assert_eq!(coarsen4, 2);
    assert!(
        side4.is_power_of_two(),
        "4 cm place chose non-power-of-two side {side4}"
    );
}

/// The same 25 cm brick wall breaks under a breaching charge and holds under a
/// weak charge consistently at 0.25 m, 0.125 m, 0.0625 m, and 0.03125 m.
#[test]
fn blast_breaks_25cm_wall_consistently_across_voxel_sizes() {
    let run_blast = |voxel: f64, charge_joules: f64| -> usize {
        let mut house = ScaledHouse::new(voxel, BRICK, 1);
        let (mut blast, mut world) = Default::default();
        house.call(|house, api| {
            let config = NativeDynamicsWorldConfig {
                gravity: at(0.0, 0.0, 0.0),
            };
            ask!(api.dynamics, create_world, config, &mut world);
            let req = NativeBlastCreateRequest {
                place: house.place,
                world,
                throws: 0.0,
                cell_size: 0.0,
                silent: true,
                ..Default::default()
            };
            ask!(api.blast, create, &req, &mut blast);
            let matter = NativeBlastMatter {
                material_slot: BRICK,
                pressure: 25_000.0,
                density: 1_800.0,
                dust: 2.0,
            };
            let mreq = NativeBlastMattersRequest {
                blast,
                matters: &matter,
                matters_len: 1,
                removed: null_mut(),
                removed_len: 0,
            };
            ask!(api.blast, set_matters, &mreq);
            let charge = NativeBlastCharge {
                position: at(-1.25, 1.5, 0.0),
                joules: charge_joules,
                smoke: 0.0,
                flame: 0.0,
                id: 1,
            };
            let creq = NativeBlastChargesRequest {
                blast,
                charges: &charge,
                charges_len: 1,
            };
            ask!(api.blast, detonate, &creq);
        });
        let mut total_breaks = 0;
        for _ in 0..25 {
            house.step_frames(3);
            let mut waited = 0;
            loop {
                let mut r = NativeBlastReadout::default();
                let mut broken_now = Vec::new();
                house.call(|house, api| {
                    ask!(api.blast, read, blast, &mut r);
                    let mut bres = NativeBlastBreaksResult {
                        breaks: null_mut(),
                        breaks_len: 0,
                    };
                    ask!(api.blast, read_breaks, blast, &mut bres);
                    let slice =
                        unsafe { borrowed_slice(bres.breaks, bres.breaks_len, "breaks") }.unwrap();
                    broken_now.extend_from_slice(slice);
                    let voxels: Vec<_> = slice
                        .iter()
                        .filter(|b| b.kind == NativeBlastBreakKind::Voxel)
                        .map(|b| b.address)
                        .collect();
                    if !voxels.is_empty() {
                        house.edit(api, &voxels, 0);
                    }
                });
                total_breaks += broken_now.len();
                if r.at_rest || r.pending_seconds < 1e-6 {
                    break;
                }
                assert!(waited < PATIENCE, "blast never settled at voxel={voxel}");
                std::thread::sleep(Duration::from_millis(2));
                waited += 1;
            }
            if total_breaks > 0 {
                break;
            }
        }
        total_breaks
    };

    for voxel in [0.25, 0.125, 0.0625, 0.03125] {
        let weak = run_blast(voxel, 10_000.0);
        assert_eq!(
            weak, 0,
            "25 cm brick wall should hold under weak charge at voxel={voxel}"
        );
        let strong = run_blast(voxel, 4_000_000.0);
        assert!(
            strong > 0,
            "25 cm brick wall should breach under strong charge at voxel={voxel}"
        );
    }
}

/// The same 25 cm glass wall holds back water at high strength and breaks under
/// the same hydrostatic head at comparable strength at 0.25 m, 0.0625 m, and 0.03125 m.
#[test]
fn water_breaks_25cm_wall_consistently_across_voxel_sizes() {
    let run_water = |voxel: f64, wall_strength: f32| -> usize {
        let mut house = ScaledHouse::new(voxel, GLASS, 1);
        let tank = NativePlaceWaterBox {
            center: at(-1.375, 0.9, 0.0),
            half_extents: at(1.3, 0.65, 1.7),
        };
        house.call(|house, api| {
            let matter = NativeBlastMatter {
                material_slot: GLASS,
                pressure: wall_strength,
                ..NativeBlastMatter::default()
            };
            let mreq = NativePlaceWaterMattersRequest {
                place: house.place,
                matters: &matter,
                matters_len: 1,
                removed: null_mut(),
                removed_len: 0,
            };
            ask!(api.place_water, set_matters, &mreq);
            let freq = NativePlaceWaterFillRequest {
                place: house.place,
                boxes: &tank,
                boxes_len: 1,
            };
            ask!(api.place_water, fill, &freq);
        });
        let mut total_breaks = 0;
        for _ in 0..20 {
            house.step_frames(15);
            let mut waited = 0;
            loop {
                let mut r = NativePlaceWaterReadout::default();
                let mut p = NativeVoxelPlaceReadout::default();
                house.call(|house, api| {
                    ask!(api.place_water, read, house.place, &mut r);
                    ask!(api.voxel_place, read, house.place, &mut p);
                });
                if r.pending_seconds == 0.0 && !p.pending {
                    break;
                }
                assert!(waited < PATIENCE, "water never settled at voxel={voxel}");
                std::thread::sleep(Duration::from_millis(2));
                waited += 1;
            }
            house.call(|house, api| {
                let mut bres = NativeBlastBreaksResult {
                    breaks: null_mut(),
                    breaks_len: 0,
                };
                ask!(api.place_water, read_breaks, house.place, &mut bres);
                let slice =
                    unsafe { borrowed_slice(bres.breaks, bres.breaks_len, "breaks") }.unwrap();
                total_breaks += slice.len();
            });
            if total_breaks > 0 {
                break;
            }
        }
        total_breaks
    };

    for voxel in [0.25, 0.0625, 0.03125] {
        let held = run_water(voxel, 40_000.0);
        assert_eq!(
            held, 0,
            "strong 25 cm glass wall should hold at voxel={voxel}"
        );
        let broke = run_water(voxel, 2_500.0);
        assert!(
            broke > 0,
            "25 cm glass wall (2.5 kPa) should break under 1.3 m water head at voxel={voxel}"
        );
    }
}

/// A blast fireball in an auto-coarsened 3.125 cm place distributes ignition
/// energy across the pooled block and ignites a paired coarsened fire cleanly.
#[test]
fn coarsened_blast_fireball_ignites_coarsened_fire() {
    let mut house = ScaledHouse::new(0.03125, STONE, 1);
    let (mut blast, mut world, mut fire) = Default::default();
    house.call(|house, api| {
        // Lay combustible timber/straw on the floor of the west room (y = 8..12 = 0.25..0.375 m).
        let mut straw = Vec::new();
        for z in -16..16 {
            for y in 8..12 {
                for x in -40..-4 {
                    straw.push(address(x, y, z));
                }
            }
        }
        house.edit(api, &straw, TIMBER);
        let config = NativeDynamicsWorldConfig {
            gravity: at(0.0, 0.0, 0.0),
        };
        ask!(api.dynamics, create_world, config, &mut world);
        let freq = NativeFireCreateRequest {
            session: house.session,
            seed: 11,
            open_ground: false,
            stepping: NativeFireStepping::Updates,
        };
        ask!(api.fire, create, &freq, &mut fire);
        let timber = NativeFireMatter {
            material_slot: TIMBER,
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
        let mreq = NativeFireMattersRequest {
            fire,
            matters: &timber,
            matters_len: 1,
            removed: null_mut(),
            removed_len: 0,
        };
        ask!(api.fire, set_matters, &mreq);
        let preq = NativeFirePlacesRequest {
            fire,
            places: &house.place,
            places_len: 1,
        };
        ask!(api.fire, set_places, &preq);
        let breq = NativeBlastCreateRequest {
            place: house.place,
            world,
            throws: 0.0,
            cell_size: 0.0,
            silent: true,
            ..Default::default()
        };
        ask!(api.blast, create, &breq, &mut blast);
    });
    house.wait_place();
    house.call(|_, api| {
        // Incendiary blast over the straw floor (`flame` is in Joules).
        let charge = NativeBlastCharge {
            position: at(-0.7, 0.65, 0.0),
            joules: 0.3 * flow_blast::TNT,
            smoke: 20.0,
            flame: 2_000_000.0,
            id: 1,
        };
        let creq = NativeBlastChargesRequest {
            blast,
            charges: &charge,
            charges_len: 1,
        };
        ask!(api.blast, detonate, &creq);
    });
    let mut lit = false;
    let mut released = 0.0_f64;
    for _ in 0..30 {
        house.step_frames(6);
        let mut waited = 0;
        loop {
            let mut br = NativeBlastReadout::default();
            let mut fr = NativeFireReadout::default();
            house.call(|_, api| {
                ask!(api.blast, read, blast, &mut br);
                ask!(api.fire, read, fire, &mut fr);
            });
            released = released.max(fr.released);
            if fr.burning > 0 {
                lit = true;
                break;
            }
            if (br.at_rest || br.pending_seconds < 1e-6)
                && (fr.at_rest || fr.pending_seconds < 1e-6)
            {
                break;
            }
            assert!(waited < PATIENCE, "blast/fire never settled");
            std::thread::sleep(Duration::from_millis(2));
            waited += 1;
        }
        if lit {
            break;
        }
    }
    assert!(
        lit,
        "fireball in auto-coarsened 3.125 cm place should ignite paired coarsened fire (released={released} J)"
    );
}
