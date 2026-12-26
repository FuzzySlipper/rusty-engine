use std::ptr::null_mut;

use render_presentation::{ImpactPlace, PresentationOp};

use super::*;
use crate::composition::{EngineServiceSet, ABI_OK};
use crate::dynamics::tests::body_config;
use crate::ocean::tests::{binding, services, update};

const PLANKS: u32 = 7;
const FLAGSTONE: u32 = 12;
const PLANK_SLOT: u32 = 3;
const FLAG_SLOT: u32 = 4;
const TICK: f64 = 1.0 / 60.0;

/// A floor of half-metre voxels, planks where `x` is below 0 and flagstones
/// elsewhere, with its top at 0, and a world on it.
struct Room {
    services: EngineServiceSet,
    world: NativeDynamicsWorldHandle,
    step: u64,
    told: Vec<AudioProjectionOp>,
    most_places: u32,
    most_hits: u32,
}

fn at(x: f32, y: f32, z: f32) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

fn material(id: u32, sound: NativeImpactSound) -> NativeImpactMaterial {
    NativeImpactMaterial {
        id,
        sound,
        ..NativeImpactMaterial::default()
    }
}

impl Room {
    fn new() -> Self {
        let mut room = Self {
            services: services(),
            world: NativeDynamicsWorldHandle::default(),
            step: 0,
            told: Vec::new(),
            most_places: 0,
            most_hits: 0,
        };
        room.world = room.call(|api| {
            let config = NativeSpatialSessionConfig {
                collision_voxel_size: 0.5,
                collision_chunk_size: 16,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            };
            let mut session = NativeSpatialSessionHandle::default();
            let mut world = NativeDynamicsWorldHandle::default();
            let edits: Vec<_> = (-8..8)
                .flat_map(|x| (-8..8).map(move |z| (x, z)))
                .map(|(x, z)| NativeVoxelEdit {
                    state: 0,
                    kind: NativeVoxelEditKind::Set,
                    address: NativeVoxelAddress { x, y: -1, z },
                    material_slot: if x < 0 { PLANK_SLOT } else { FLAG_SLOT },
                })
                .collect();
            let mut receipt = NativeVoxelEditReceipt::default();
            let (spatial, dynamics, voxel) = (&api.spatial, &api.dynamics, &api.voxel);
            unsafe {
                let code =
                    (spatial.create_session)(spatial.context, config, &mut session, null_mut());
                assert_eq!(code, ABI_OK);
                let transaction = NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                };
                let code =
                    (voxel.apply_edits)(voxel.context, &transaction, &mut receipt, null_mut());
                assert_eq!(code, ABI_OK);
                let config = NativeDynamicsWorldConfig {
                    gravity: at(0.0, -9.81, 0.0),
                };
                let code =
                    (dynamics.create_world)(dynamics.context, config, &mut world, null_mut());
                assert_eq!(code, ABI_OK);
                let binding = NativeDynamicsWorldCollisionBindingRequest {
                    world,
                    spatial_session: session,
                };
                let code = (dynamics.bind_world_collision)(dynamics.context, binding, null_mut());
                assert_eq!(code, ABI_OK);
            }
            world
        });
        room.sounds(&[
            material(PLANKS, NativeImpactSound::Wood),
            material(FLAGSTONE, NativeImpactSound::Stone),
        ]);
        room.hear(true, 0, 0);
        room
    }

    /// One update of the product.
    fn call<R>(&mut self, act: impl FnOnce(&NativeEngineApi) -> R) -> R {
        self.step += 1;
        let facts = update(self.step, 1);
        self.services.begin_update_call(binding(), facts);
        let result = act(&self.services.api());
        let mut call = self.services.finish_call().expect("an update");
        let output = call.take_output();
        let ops = (output.presentation.into_iter()).flat_map(|frame| frame.ops);
        self.told.extend(ops.filter_map(|op| match op {
            PresentationOp::Audio { op, .. } => Some(op),
            _ => None,
        }));
        result
    }

    fn sounds(&mut self, materials: &[NativeImpactMaterial]) {
        self.sounds_with(materials, &[]);
    }

    fn sounds_with(&mut self, materials: &[NativeImpactMaterial], hits: &[NativeImpactHit]) {
        let voxels = [(PLANK_SLOT, PLANKS), (FLAG_SLOT, FLAGSTONE)].map(|(slot, material)| {
            NativeImpactVoxel {
                material_slot: slot,
                material,
            }
        });
        let request = NativeImpactSoundsRequest {
            materials: materials.as_ptr(),
            materials_len: materials.len(),
            voxels: voxels.as_ptr(),
            voxels_len: voxels.len(),
            hits: hits.as_ptr(),
            hits_len: hits.len(),
            bus: NativeAudioBus::Sfx,
            volume: 0.0,
            max_distance: 0.0,
            most_places: self.most_places,
            most_hits: self.most_hits,
        };
        self.call(|api| {
            let api = &api.impacts;
            let code = unsafe { (api.set_sounds)(api.context, &request, null_mut()) };
            assert_eq!(code, ABI_OK);
        });
    }

    fn hear(&mut self, heard: bool, environment: u32, bodies: u32) {
        let request = NativeImpactWorldRequest {
            world: self.world,
            heard,
            environment,
            bodies,
        };
        self.call(|api| {
            let api = &api.impacts;
            let code = unsafe { (api.set_world)(api.context, &request, null_mut()) };
            assert_eq!(code, ABI_OK);
        });
    }

    /// A box a decimetre high dropped from `height` over the floor.
    fn drop_box(&mut self, x: f32, height: f32, sounds: Option<u32>) -> u64 {
        let mut config = body_config(at(x, height, 0.25));
        config.half_extents = at(0.1, 0.05, 0.1);
        config.properties.gravity_scale = 1.0;
        let request = NativeDynamicsCreateBodyRequest {
            world: self.world,
            body: config,
        };
        self.call(|api| {
            let mut body = NativeDynamicsBodyHandle::default();
            let (dynamics, impacts) = (&api.dynamics, &api.impacts);
            unsafe {
                let code =
                    (dynamics.create_body)(dynamics.context, &request, &mut body, null_mut());
                assert_eq!(code, ABI_OK);
                if let Some(material) = sounds {
                    let request = NativeImpactBodyRequest {
                        body: NativeDynamicsBodyReference { value: body.value },
                        material,
                    };
                    let code = (impacts.set_body)(impacts.context, &request, null_mut());
                    assert_eq!(code, ABI_OK);
                }
            }
            body.value
        })
    }

    /// Steps the world for `seconds`, one step an update, and gives what the
    /// product reads of it.
    fn run(&mut self, seconds: f64) -> Vec<NativeImpact> {
        let world = self.world;
        let mut heard = Vec::new();
        for _ in 0..(seconds / TICK).round() as u32 {
            heard.extend(self.call(|api| {
                let request = NativeDynamicsStepRequest {
                    world,
                    step_seconds: TICK as f32,
                    steps: 1,
                    actions: std::ptr::null(),
                    actions_len: 0,
                };
                let (dynamics, impacts) = (&api.dynamics, &api.impacts);
                unsafe {
                    let mut receipt = std::mem::zeroed();
                    let code =
                        (dynamics.step)(dynamics.context, &request, &mut receipt, null_mut());
                    assert_eq!(code, ABI_OK);
                    let mut result = std::mem::zeroed();
                    let code = (impacts.read)(impacts.context, world, &mut result, null_mut());
                    assert_eq!(code, ABI_OK);
                    if result.impacts_len == 0 {
                        return Vec::new();
                    }
                    std::slice::from_raw_parts(result.impacts, result.impacts_len).to_vec()
                }
            }));
        }
        heard
    }

    fn strike(&mut self, strike: NativeImpactStrike) {
        let request = NativeImpactStrikesRequest {
            strikes: &strike,
            strikes_len: 1,
        };
        self.call(|api| {
            let api = &api.impacts;
            let code = unsafe { (api.strike)(api.context, &request, null_mut()) };
            assert_eq!(code, ABI_OK);
        });
    }

    /// The places the mixer was told of since the last time.
    fn places(&mut self) -> Vec<ImpactPlace> {
        std::mem::take(&mut self.told)
            .into_iter()
            .filter_map(|op| match op {
                AudioProjectionOp::Impacts { places, .. } => Some(places),
                _ => None,
            })
            .flatten()
            .collect()
    }
}

/// The materials single blows sounded as, by their place in the request.
fn struck(places: &[ImpactPlace]) -> Vec<u32> {
    let hits = places.iter().flat_map(|place| &place.hits);
    let mut materials: Vec<_> = hits.map(|hit| hit.material).collect();
    materials.sort_unstable();
    materials.dedup();
    materials
}

#[test]
fn a_box_sounds_with_the_floor_it_lands_on() {
    for (x, floor, place) in [(-1.75, PLANKS, 0), (1.75, FLAGSTONE, 1)] {
        let mut room = Room::new();
        let body = room.drop_box(x, 1.0, None);
        let heard = room.run(1.0);
        let blow = heard.first().expect("it lands");
        assert_eq!(blow.kind, NativeImpactKind::Blow);
        let (box_at, floor_at) = if blow.first.value == body {
            (blow.first_material, blow.second_material)
        } else {
            (blow.second_material, blow.first_material)
        };
        assert_eq!((box_at, floor_at), (0, floor), "{blow:?}");
        // From a metre up: 4.3 m/s.
        assert!((3.5..5.0).contains(&blow.speed), "{blow:?}");
        assert!(blow.at.y.abs() < 0.1 && (blow.at.x - x).abs() < 0.2);
        assert_eq!(struck(&room.places()), [place]);
    }
}

#[test]
fn a_body_sounds_as_the_product_says_and_a_silent_one_is_still_read() {
    let mut room = Room::new();
    // The floor has a sound, but not where the silent box touches it.
    room.drop_box(1.75, 1.0, Some(0));
    let heard = room.run(1.0);
    assert!(!heard.is_empty(), "the product still reads the blow");
    assert_eq!(room.places(), []);
    // Now the flagstones have none.
    room.sounds(&[material(PLANKS, NativeImpactSound::Wood)]);
    room.places();
    room.drop_box(2.75, 1.0, Some(PLANKS));
    room.run(1.0);
    assert_eq!(struck(&room.places()), [0]);
}

#[test]
fn a_world_nobody_listens_to_makes_no_sound() {
    let mut room = Room::new();
    room.hear(false, 0, 0);
    room.drop_box(1.75, 1.0, Some(PLANKS));
    assert!(room.run(1.0).is_empty());
    assert_eq!(room.places(), []);
}

#[test]
fn a_strike_sounds_without_a_body_and_far_ones_and_broken_ones_do_not() {
    let mut room = Room::new();
    let footstep = NativeImpactStrike {
        at: at(1.0, 0.0, 2.0),
        material: PLANKS,
        against: FLAGSTONE,
        mass: 3.0,
        size: 0.0,
        speed: 2.0,
    };
    room.strike(footstep);
    let places = room.places();
    assert_eq!(struck(&places), [0, 1]);
    assert_eq!(places[0].at, [1.0, 0.0, 2.0]);
    room.strike(NativeImpactStrike {
        at: at(f32::NAN, 0.0, 0.0),
        ..footstep
    });
    room.strike(NativeImpactStrike {
        mass: 0.0,
        ..footstep
    });
    room.strike(NativeImpactStrike {
        material: 99,
        against: 0,
        ..footstep
    });
    assert_eq!(room.places(), []);
}

#[test]
fn the_sounds_are_told_once_and_again_to_whoever_comes_later() {
    let mut room = Room::new();
    let materials = [
        material(PLANKS, NativeImpactSound::Wood),
        material(FLAGSTONE, NativeImpactSound::Stone),
    ];
    room.sounds(&materials);
    room.sounds(&materials);
    let set = |told: &[AudioProjectionOp]| {
        let sets = |op: &&AudioProjectionOp| matches!(op, AudioProjectionOp::SetImpacts { .. });
        told.iter().filter(sets).count()
    };
    assert_eq!(set(&room.told), 1);
    let baseline = room.services.audio_snapshot_frame();
    let ops: Vec<_> = (baseline.ops.into_iter())
        .filter_map(|op| match op {
            PresentationOp::Audio { op, .. } => Some(op),
            _ => None,
        })
        .collect();
    assert_eq!(set(&ops), 1);
}

#[test]
fn a_voxel_body_sounds_as_the_cells_that_are_touched() {
    let mut room = Room::new();
    let world = room.world;
    // Planks below and flagstone above, dropped on the flagstones.
    let mut slots = vec![PLANK_SLOT; 4 * 4 * 4];
    for (index, slot) in slots.iter_mut().enumerate() {
        if (index / 4) % 4 >= 2 {
            *slot = FLAG_SLOT;
        }
    }
    room.call(|api| {
        let none = std::ptr::null();
        let cell = NativeVoxelBodyCell { x: 4, y: 4, z: 4 };
        let request = NativeVoxelBodyCreateRequest {
            size: cell,
            cell_size: 0.1,
            transform: body_config(at(1.55, 0.6, 0.05)).transform,
            material_slots: slots.as_ptr(),
            material_slots_len: slots.len(),
            states: std::ptr::null(),
            states_len: 0,
            support_cells: std::ptr::null(),
            support_cells_len: 0,
            protected_cells: std::ptr::null(),
            protected_cells_len: 0,
            texture_origin: NativeVoxelAddress::default(),
            surface_session: NativeOptionalSpatialSession::default(),
            densities: none,
            densities_len: 0,
            crossings: std::ptr::null(),
            crossings_len: 0,
        };
        let plain = body_config(at(0.0, 0.0, 0.0)).properties;
        let bodies = &api.voxel_bodies;
        unsafe {
            let mut body = NativeVoxelBodyHandle::default();
            let code = (bodies.create)(bodies.context, &request, &mut body, null_mut());
            assert_eq!(code, ABI_OK);
            let request = NativeVoxelBodyBindRequest {
                body: NativeVoxelBodyReference { value: body.value },
                world,
                properties: NativeVoxelBodyProperties {
                    density: 600.0,
                    linear_velocity: plain.linear_velocity,
                    angular_velocity: plain.angular_velocity,
                    axis_locks: plain.axis_locks,
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 1.0,
                    friction: 0.5,
                    restitution: 0.0,
                    collision_groups: u32::MAX,
                    collision_mask: u32::MAX,
                    enabled: true,
                    sleeping: false,
                    continuous_collision: false,
                    sleep: plain.sleep,
                },
                weights: std::ptr::null(),
                weights_len: 0,
            };
            let mut result = NativeDynamicsBodyHandle::default();
            let code = (bodies.bind)(bodies.context, &request, &mut result, null_mut());
            assert_eq!(code, ABI_OK);
        }
    });
    let heard = room.run(1.0);
    let blow = heard.first().expect("it lands");
    let mut materials = [blow.first_material, blow.second_material];
    materials.sort_unstable();
    assert_eq!(materials, [PLANKS, FLAGSTONE], "{blow:?}");
}

/// A column of boxes that is built, sleeps and is woken by a box that falls on
/// its top: it is heard as far down as the push goes, and the weight that lies
/// on the lowest is no blow.
#[test]
fn a_column_is_silent_as_it_is_built_and_as_it_wakes() {
    let mut room = Room::new();
    let stacked = 16;
    let column: Vec<_> = (0..stacked)
        .map(|at| room.drop_box(1.75, 0.05 + 0.1 * at as f32, Some(FLAGSTONE)))
        .collect();
    let joules = |heard: &[NativeImpact], of: &dyn Fn(u64) -> bool| -> f32 {
        heard
            .iter()
            .filter(|impact| of(impact.first.value) || of(impact.second.value))
            .map(|impact| impact.energy)
            .sum()
    };
    let all = |_| true;
    let built = room.run(3.0);
    assert!(joules(&built, &all) < 0.5, "{}", joules(&built, &all));
    let top = 0.1 * stacked as f32;
    let falling = room.drop_box(1.75, top + 0.3, Some(PLANKS));
    let woken = room.run(1.0);
    let struck = joules(&woken, &|body| body == falling);
    let lowest = joules(&woken, &|body| column[..5].contains(&body));
    assert!(struck > 1.0, "{struck}");
    assert!(lowest < 0.05 * struck, "{lowest} beside {struck}");
}

/// What touched is taken from the set as it stands when the call finishes,
/// not from where it stood when its call table was made.
#[test]
fn a_set_that_moved_before_its_call_finished_still_sounds() {
    let mut room = Room::new();
    room.drop_box(1.75, 0.5, Some(PLANKS));
    room.run(0.2);
    room.places();
    let mut elsewhere = Box::new(room);
    // The old place is another set's now.
    let _other = Room::new();
    elsewhere
        .services
        .begin_update_call(binding(), update(1000, 1));
    elsewhere.services.finish_call().expect("an update");
    elsewhere.run(0.5);
    assert!(!elsewhere.places().is_empty());
}

#[test]
fn a_contact_left_out_makes_no_sound_and_others_do() {
    let mut room = Room::new();
    let left_out = room.drop_box(1.75, 0.5, Some(PLANKS));
    room.drop_box(-1.75, 0.5, Some(FLAGSTONE));
    let world = room.world;
    for _ in 0..40 {
        room.call(|api| {
            let request = NativeDynamicsStepRequest {
                world,
                step_seconds: TICK as f32,
                steps: 1,
                actions: std::ptr::null(),
                actions_len: 0,
            };
            let (dynamics, impacts) = (&api.dynamics, &api.impacts);
            let leave_out = NativeImpactLeaveOutRequest {
                world,
                kind: NativeImpactKind::Blow,
                first: NativeDynamicsBodyReference { value: left_out },
                second: NativeDynamicsBodyReference::default(),
            };
            unsafe {
                let mut receipt = std::mem::zeroed();
                (dynamics.step)(dynamics.context, &request, &mut receipt, null_mut());
                let mut touched: NativeImpactsResult = std::mem::zeroed();
                (impacts.read)(impacts.context, world, &mut touched, null_mut());
                let code = (impacts.leave_out)(impacts.context, &leave_out, null_mut());
                assert_eq!(code, ABI_OK);
            }
        });
    }
    let places = room.places();
    assert!(!places.is_empty());
    assert!(places.iter().all(|place| place.at[0] < 0.0));
}

#[test]
fn a_clip_that_is_not_open_is_left_out_and_the_rest_sounds() {
    let mut room = Room::new();
    room.told.clear();
    let only = NativeImpactMaterial {
        own_hits_only: true,
        ..material(PLANKS, NativeImpactSound::Wood)
    };
    let gone = NativeImpactHit {
        material: PLANKS,
        clip: NativeAudioClipHandle { value: 99 },
    };
    room.sounds_with(&[only], &[gone]);
    let told = room.told.iter().find_map(|op| match op {
        AudioProjectionOp::SetImpacts { sounds } => sounds.clone(),
        _ => None,
    });
    let told = told.expect("the sounds");
    assert_eq!(told.materials[0].recordings, Recordings::Own);
    assert!(told.hits.is_empty());
    // The same again is nothing new.
    room.told.clear();
    room.sounds_with(&[only], &[gone]);
    assert!(room.told.is_empty());
}

fn set_materials(api: &NativeEngineApi, materials: &[NativeImpactMaterial]) {
    let request = NativeImpactSoundsRequest {
        materials: materials.as_ptr(),
        materials_len: materials.len(),
        // SAFETY: no pointers but null ones with no length, and zero is a
        // value of each of its enums.
        ..unsafe { std::mem::zeroed() }
    };
    let code = unsafe { (api.impacts.set_sounds)(api.impacts.context, &request, null_mut()) };
    assert_eq!(code, ABI_OK);
}

fn strike_all(api: &NativeEngineApi, strikes: &[NativeImpactStrike]) {
    let request = NativeImpactStrikesRequest {
        strikes: strikes.as_ptr(),
        strikes_len: strikes.len(),
    };
    let code = unsafe { (api.impacts.strike)(api.impacts.context, &request, null_mut()) };
    assert_eq!(code, ABI_OK);
}

fn blow(x: f32, material: u32) -> NativeImpactStrike {
    NativeImpactStrike {
        at: at(x, 0.0, 0.0),
        material,
        against: 0,
        mass: 3.0,
        size: 0.0,
        speed: 2.0,
    }
}

#[test]
fn a_strike_keeps_its_material_when_the_list_changes_before_it_sounds() {
    let mut room = Room::new();
    let planks = material(PLANKS, NativeImpactSound::Wood);
    let stone = material(FLAGSTONE, NativeImpactSound::Stone);
    room.call(|api| {
        strike_all(api, &[blow(0.0, PLANKS)]);
        set_materials(api, &[stone, planks]);
    });
    assert_eq!(struck(&room.places()), [1], "the planks come second now");
    room.call(|api| {
        strike_all(api, &[blow(0.0, PLANKS), blow(0.0, FLAGSTONE)]);
        set_materials(api, &[stone]);
    });
    assert_eq!(struck(&room.places()), [0], "only the stone is left");
}

#[test]
fn a_contact_that_was_read_keeps_its_materials_when_the_list_changes() {
    let mut room = Room::new();
    let planks = material(PLANKS, NativeImpactSound::Wood);
    let stone = material(FLAGSTONE, NativeImpactSound::Stone);
    room.drop_box(1.0, 1.0, Some(PLANKS));
    let world = room.world;
    let mut landed = false;
    for _ in 0..120 {
        landed |= room.call(|api| {
            let request = NativeDynamicsStepRequest {
                world,
                step_seconds: TICK as f32,
                steps: 1,
                actions: std::ptr::null(),
                actions_len: 0,
            };
            let read = || unsafe {
                let mut result = std::mem::zeroed();
                let api = &api.impacts;
                let code = (api.read)(api.context, world, &mut result, null_mut());
                assert_eq!(code, ABI_OK);
                if result.impacts_len == 0 {
                    return Vec::new();
                }
                let impacts = std::slice::from_raw_parts(result.impacts, result.impacts_len);
                let materials = impacts.iter().flat_map(|impact| {
                    [impact.first_material, impact.second_material]
                        .into_iter()
                        .filter(|material| *material != 0)
                });
                let mut materials: Vec<_> = materials.collect();
                materials.sort_unstable();
                materials.dedup();
                materials
            };
            let dynamics = &api.dynamics;
            unsafe {
                let mut receipt = std::mem::zeroed();
                let code = (dynamics.step)(dynamics.context, &request, &mut receipt, null_mut());
                assert_eq!(code, ABI_OK);
            }
            if read().is_empty() {
                return false;
            }
            assert_eq!(read(), [PLANKS, FLAGSTONE]);
            set_materials(api, &[stone, planks]);
            assert_eq!(read(), [PLANKS, FLAGSTONE]);
            set_materials(api, &[stone]);
            assert_eq!(read(), [FLAGSTONE]);
            true
        });
        if landed {
            break;
        }
    }
    assert!(landed);
    assert_eq!(struck(&room.places()), [0]);
}

#[test]
fn a_place_without_a_solver_is_free_again_after_a_while() {
    let mut room = Room::new();
    room.hear(false, 0, 0);
    room.most_places = 1;
    room.sounds(&[material(PLANKS, NativeImpactSound::Wood)]);
    room.strike(blow(-20.0, PLANKS));
    let first = room.places();
    for _ in 0..180 {
        room.call(|_| ());
    }
    room.strike(blow(20.0, PLANKS));
    let second = room.places();
    assert_eq!(first[0].at, [-20.0, 0.0, 0.0]);
    assert_eq!(second[0].at, [20.0, 0.0, 0.0]);
    assert_ne!(first[0].id, second[0].id);
}

#[test]
fn strikes_past_the_most_hits_are_heard_together_without_a_solver() {
    let mut room = Room::new();
    room.hear(false, 0, 0);
    room.most_hits = 1;
    room.sounds(&[material(PLANKS, NativeImpactSound::Wood)]);
    room.told.clear();
    room.call(|api| strike_all(api, &[blow(0.0, PLANKS); 12]));
    let told = std::mem::take(&mut room.told);
    let [AudioProjectionOp::Impacts { seconds, places }] = &told[..] else {
        panic!("one call of blows, not {told:?}");
    };
    let mut place = places[0].clone();
    assert_eq!((place.hits.len(), place.beds.len()), (1, 1));
    // Only what the others make together.
    place.hits.clear();
    place.crumbs.clear();
    place.ground = 0.0;
    let wood = ImpactMaterial::WOOD;
    let banks = svc_impact::SoundBanks::new(vec![(wood, Vec::new())], &Default::default());
    while banks.make_next() {}
    let mut voice = svc_impact::PlaceVoice::new(banks.into(), 1);
    voice.play(&place, 0.0, *seconds);
    let mut out = [0.0; 2400];
    voice.render(&mut out, 1.0 / 48_000.0);
    let loudest = out.iter().fold(0.0f32, |most, value| most.max(value.abs()));
    assert!(loudest > 0.02, "{loudest}");
}
