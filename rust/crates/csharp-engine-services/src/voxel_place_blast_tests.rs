//! Charges in the house of the places' tests: two rooms of quarter-metre
//! voxels with a wall between them.

use super::*;

const TIMBER: u32 = 4;
const GLASS: u32 = 6;
const DOOR: u64 = 9;
/// The doorway's middle, on the floor of quarter-metre voxels.
const DOORWAY: NativeVec3 = NativeVec3 {
    x: 0.125,
    y: 1.25,
    z: 0.0,
};

macro_rules! ask {
    ($api:expr, $call:ident, $($given:expr),*) => {
        assert_eq!(
            unsafe { ($api.$call)($api.context, $($given,)* std::ptr::null_mut()) },
            ABI_OK
        )
    };
}

/// The house with a door in its wall and a window in the first room, and what
/// its product keeps of a blast there.
struct Struck {
    /// Charges so far: each has its number from this.
    charges: u64,
    house: House,
    blast: NativeBlastHandle,
    world: NativeDynamicsWorldHandle,
    breaks: Vec<NativeBlastBreak>,
    /// Whether the product takes away what broke.
    yields: bool,
    /// Where it looks, the first sample there after a front came, and the
    /// highest peak.
    point: NativeVec3,
    came: Option<NativeBlastSample>,
}

impl Struck {
    fn new(point: NativeVec3) -> Self {
        Self::with_sound(point, false)
    }

    fn with_sound(point: NativeVec3, silent: bool) -> Self {
        let mut house = House::new();
        let (mut blast, mut world) = Default::default();
        house.call(|house, api| {
            let doorway: Vec<_> = (1..9)
                .flat_map(|y| (-2..2).map(move |z| address(0, y, z)))
                .collect();
            house.edit(api, &doorway, 0);
            let pane: Vec<_> = (4..8)
                .flat_map(|y| (-8..-4).map(move |x| address(x, y, 7)))
                .collect();
            house.edit(api, &pane, GLASS);
            let gravity = at(0.0, 0.0, 0.0);
            let config = NativeDynamicsWorldConfig { gravity };
            ask!(api.dynamics, create_world, config, &mut world);
            let request = NativeBlastCreateRequest {
                place: house.place,
                world,
                throws: 0.0,
                cell_size: 0.0,
                silent,
                ..Default::default()
            };
            ask!(api.blast, create, &request, &mut blast);
            let matters = [(TIMBER, 5_000.0, 500.0), (GLASS, 2_000.0, 100.0)];
            let matters = matters.map(|(material_slot, pressure, density)| NativeBlastMatter {
                material_slot,
                pressure,
                density,
                dust: 5.0,
            });
            let request = NativeBlastMattersRequest {
                blast,
                matters: matters.as_ptr(),
                matters_len: matters.len(),
                removed: std::ptr::null(),
                removed_len: 0,
            };
            ask!(api.blast, set_matters, &request);
        });
        house.set_solids(&[Self::door()], &[]);
        house.read();
        Self {
            house,
            blast,
            world,
            breaks: Vec::new(),
            yields: true,
            point,
            came: None,
            charges: 0,
        }
    }

    fn door() -> NativeVoxelPlaceSolid {
        NativeVoxelPlaceSolid {
            id: DOOR,
            center: DOORWAY,
            rotation: UNTURNED,
            half_extents: at(0.05, 1.0, 0.5),
            material_slot: TIMBER,
        }
    }

    fn crate_at(&mut self, place: NativeVec3, half: f32, mass: f32) -> NativeDynamicsBodyHandle {
        let mut body = NativeDynamicsBodyHandle::default();
        let request = crate::water_field::tests::floating_box(self.world, place, half, mass);
        self.house
            .call(|_, api| ask!(api.dynamics, create_body, &request, &mut body));
        body
    }

    /// Fills the house between two walls, up to a height.
    fn fill(&mut self, [west, east]: [f32; 2], top: f32) {
        self.house.call(|house, api| {
            let request = NativePlaceWaterFillRequest {
                place: house.place,
                boxes: &NativePlaceWaterBox {
                    center: at(0.5 * (west + east), 0.5 * top, 0.0),
                    half_extents: at(0.5 * (east - west), 0.5 * top, 1.9),
                },
                boxes_len: 1,
            };
            ask!(api.place_water, fill, &request);
        });
    }

    fn velocity(&mut self, body: NativeDynamicsBodyHandle) -> NativeVec3 {
        let mut readout = NativeDynamicsReadout::default();
        let request = NativeDynamicsReadRequest { body };
        self.house
            .call(|_, api| ask!(api.dynamics, read, request, &mut readout));
        readout.linear_velocity
    }

    fn charge(&mut self, position: NativeVec3, joules: f64) {
        self.charge_all(&[(position, joules)]);
    }

    /// Each on its own, in one call.
    fn charge_all(&mut self, charges: &[(NativeVec3, f64)]) {
        let blast = self.blast;
        self.house.call(|_, api| {
            for &(position, joules) in charges {
                self.charges += 1;
                let charge = NativeBlastCharge {
                    position,
                    joules,
                    smoke: 300.0,
                    flame: 0.0,
                    id: self.charges,
                };
                let request = NativeBlastChargesRequest {
                    blast,
                    charges: &charge,
                    charges_len: 1,
                };
                ask!(api.blast, detonate, &request);
            }
        });
    }

    fn sample(&self, api: &NativeEngineApi) -> NativeBlastSample {
        let request = NativeBlastSampleRequest {
            blast: self.blast,
            points: &self.point,
            points_len: 1,
        };
        let mut samples = NativeBlastSamplesResult {
            samples: std::ptr::null(),
            samples_len: 0,
        };
        ask!(api.blast, sample, &request, &mut samples);
        unsafe { *samples.samples }
    }

    /// Whether there is air where it looks, once the place is read.
    fn open(&mut self) -> bool {
        self.house.read();
        self.house.services.begin_call(binding());
        let api = self.house.services.api();
        let open = self.sample(&api).open;
        self.house.finish();
        open
    }

    /// What the product does in every call but step the bodies.
    fn follow(&mut self) -> NativeBlastReadout {
        let api = self.house.services.api();
        let mut broken = NativeBlastBreaksResult {
            breaks: std::ptr::null(),
            breaks_len: 0,
        };
        ask!(api.blast, read_breaks, self.blast, &mut broken);
        let broken = unsafe { borrowed_slice(broken.breaks, broken.breaks_len, "breaks") }.unwrap();
        let broken = broken.to_vec();
        if self.yields {
            let voxels = broken
                .iter()
                .filter(|b| b.kind == NativeBlastBreakKind::Voxel);
            let voxels: Vec<_> = voxels.map(|broken| broken.address).collect();
            if !voxels.is_empty() {
                self.house.edit(&api, &voxels, 0);
            }
            let solids = broken
                .iter()
                .filter(|b| b.kind == NativeBlastBreakKind::Solid);
            let solids: Vec<_> = solids.map(|broken| broken.id).collect();
            let request = NativeVoxelPlaceSolidsRequest {
                place: self.house.place,
                solids: std::ptr::null(),
                solids_len: 0,
                removed: solids.as_ptr(),
                removed_len: solids.len(),
            };
            ask!(api.voxel_place, set_solids, &request);
        }
        self.breaks.extend(broken);
        let sample = self.sample(&api);
        if sample.fronts > 0 {
            let came = self.came.get_or_insert(sample);
            came.front.peak = came.front.peak.max(sample.front.peak);
        }
        let mut readout = NativeBlastReadout::default();
        ask!(api.blast, read, self.blast, &mut readout);
        readout
    }

    /// The bodies' part of an update.
    fn step(&mut self) {
        self.house.services.begin_call(binding());
        let api = self.house.services.api();
        let step = NativeDynamicsStepRequest {
            world: self.world,
            step_seconds: 1.0 / 60.0,
            steps: 1,
            actions: std::ptr::null(),
            actions_len: 0,
        };
        let mut receipt = NativeDynamicsStepReceipt::default();
        ask!(api.dynamics, step, &step, &mut receipt);
        self.house.finish();
    }

    /// Runs time an update at a time, waiting for the workers after each, up
    /// to when all is at rest. The bodies step once in each, after that: how
    /// far they fall does not go by how long it waited.
    fn run(&mut self, seconds: f64) -> NativeBlastReadout {
        let mut readout = NativeBlastReadout::default();
        for _ in 0..(seconds * 60.0).round() as u32 {
            self.house.step += 1;
            let facts = crate::ocean::tests::update(self.house.step, 1);
            self.house.services.begin_update_call(binding(), facts);
            self.follow();
            self.house.finish();
            let mut waited = 0;
            loop {
                self.house.services.begin_call(binding());
                readout = self.follow();
                self.house.finish();
                let reads = self.house.read().pending;
                if readout.at_rest || !reads && readout.pending_seconds < 1e-6 {
                    break;
                }
                assert!(waited < PATIENCE, "the blast never ran");
                std::thread::sleep(Duration::from_millis(1));
                waited += 1;
            }
            self.step();
            if readout.at_rest {
                break;
            }
        }
        readout
    }

    fn broke(&self, kind: NativeBlastBreakKind) -> Vec<&NativeBlastBreak> {
        let all = self.breaks.iter();
        all.filter(|broken| broken.kind == kind).collect()
    }
}

#[test]
fn a_charge_takes_the_door_and_the_window_and_reaches_the_next_room() {
    let mut struck = Struck::new(at(1.5, 1.0, 0.0));
    let near = struck.crate_at(at(-2.0, 1.5, -1.0), 0.15, 0.5);
    let beyond = struck.crate_at(at(1.0, 1.0, 0.0), 0.15, 0.5);
    let ready = struck.run(1.0 / 60.0);
    assert!(ready.at_rest && ready.charges == 0, "{ready:?}");

    // It lies on the floor, which its place is in.
    struck.charge(at(-1.5, 0.24, 0.0), 0.2 * flow_blast::TNT);
    // What comes back from the walls of so small a house takes most of it a
    // moment later.
    struck.run(1.0 / 60.0);
    let near = struck.velocity(near);
    assert!(near.y > 1.0, "{near:?}");
    struck.run(1.0 / 60.0);
    let beyond = struck.velocity(beyond);
    assert!(beyond.x > 0.2, "{beyond:?}");
    let after = struck.run(0.35);
    assert_eq!((after.charges, after.duds), (1, 0), "{after:?}");
    let door = struck.broke(NativeBlastBreakKind::Solid);
    assert_eq!(door.len(), 1, "{door:?}");
    assert_eq!((door[0].id, door[0].material_slot), (DOOR, TIMBER));
    assert!(door[0].velocity.x > 1.0, "{door:?}");
    assert!((door[0].position.y - DOORWAY.y).abs() < 1e-5);
    let voxels = struck.broke(NativeBlastBreakKind::Voxel);
    let unique: std::collections::BTreeSet<_> = (voxels.iter())
        .map(|broken| (broken.address.x, broken.address.y, broken.address.z))
        .collect();
    assert_eq!(unique.len(), voxels.len(), "one was told of twice");
    assert_eq!(voxels.len(), 16, "{voxels:?}");
    assert!(voxels.iter().all(|broken| {
        broken.material_slot == GLASS && broken.velocity.z > 1.0 && broken.size == 0.25
    }));

    // Someone in the next room feels it come through the door.
    let came = struck.came.expect("it came to the next room");
    assert!(came.open && came.front.direction.x > 0.7, "{came:?}");
    assert!((1_000.0..40_000.0).contains(&came.front.peak), "{came:?}");

    let smoke = struck.house.smoke();
    assert!(smoke.smoke > 300.0, "{smoke:?}");
    let (next, _) = struck.house.room(at(0.3, 0.3, -1.7), at(2.7, 2.7, 1.7));
    assert!(next.smoke > 0.0, "{next:?}");

    let rest = struck.run(20.0);
    assert!(rest.at_rest && rest.pending_seconds < 1e-6, "{rest:?}");
}

/// The front of each of two charges is told of by the number of its charge, and
/// one behind the wall is not told of here.
#[test]
fn a_front_says_which_charge_it_is_of() {
    let mut struck = Struck::new(at(-1.0, 1.0, 1.0));
    // Too weak to break the door between the rooms.
    struck.charge(at(1.5, 1.0, -1.0), 200.0);
    struck.run(0.05);
    struck.charge(at(-2.5, 1.0, -1.0), 2.0e4);
    struck.run(0.1);
    struck.charge(at(-2.5, 1.0, 1.0), 4.0e4);
    struck.run(0.1);
    let mut felt = NativeBlastSample::default();
    struck.house.services.begin_call(binding());
    let api = struck.house.services.api();
    felt.clone_from(&struck.sample(&api));
    struck.house.finish();
    assert_eq!(felt.fronts, 2, "{felt:?}");
    assert_eq!((felt.before.charge, felt.front.charge), (2, 3), "{felt:?}");
    let later = felt.before.since - felt.front.since;
    assert!((later - 0.1).abs() < 0.01, "{felt:?}");
    assert!(
        felt.front.direction.x > 0.8 && felt.before.direction.z > 0.4,
        "{felt:?}"
    );
}

/// What broke and was left standing is there again for the next charge, and
/// what holds a blast in a shut room keeps it under pressure.
#[test]
fn what_a_product_leaves_standing_stands_again_and_a_weak_charge_breaks_nothing() {
    let mut struck = Struck::new(at(1.5, 1.0, 0.0));
    struck.yields = false;
    struck.charge(at(-1.5, 1.0, 0.0), 200.0);
    struck.run(20.0);
    assert!(struck.breaks.is_empty(), "{:?}", struck.breaks);
    for _ in 0..2 {
        struck.breaks.clear();
        struck.charge(at(-1.5, 1.0, 0.0), 0.2 * flow_blast::TNT);
        assert!(struck.run(20.0).at_rest);
        assert_eq!(struck.broke(NativeBlastBreakKind::Solid).len(), 1);
        assert_eq!(struck.broke(NativeBlastBreakKind::Voxel).len(), 16);
    }
    struck.charge(at(-3.4, 1.0, 0.0), 1.0e5);
    let readout = struck.run(0.1);
    assert_eq!((readout.charges, readout.duds), (4, 0), "outside is air");
    struck.charge(at(-3.0, -5.0, 0.0), 1.0e5);
    assert_eq!(struck.run(0.1).duds, 1);
}

/// What changes a place all the time, as a fire does, costs a blast at rest
/// nothing. Once the place stands, it is made ready for the next charge.
#[test]
fn a_place_is_made_ready_once_it_has_stood_a_while_and_not_at_every_change() {
    let mut struck = Struck::new(at(1.5, 1.0, 0.0));
    let ready = struck.run(1.0 / 60.0);
    assert!(ready.ready && ready.at_rest, "{ready:?}");
    let update = |struck: &mut Struck| {
        struck.run(1.0 / 60.0);
        struck.house.read();
        struck.run(1.0 / 60.0).work_microseconds
    };
    let mut work = ready.work_microseconds;
    for change in 0..60 {
        let slot = if change % 2 == 0 { 0 } else { GLASS };
        struck.house.call(|house, api| {
            house.edit(api, &[address(-8, 4, 7)], slot);
        });
        for _ in 0..5 {
            work = update(&mut struck);
        }
    }
    let changing = work - ready.work_microseconds;
    // Two updates each: a third of a second.
    for _ in 0..10 {
        work = update(&mut struck);
    }
    let once = work - ready.work_microseconds - changing;
    assert!(once > 0 && changing < 10 * once, "{changing} and {once} us");
}

/// A door that is shut or opened between two blasts is so for whoever asks,
/// though the worker last read the place with its doorway open.
#[test]
fn a_door_between_blasts_is_open_or_shut_as_it_stands() {
    let mut struck = Struck::new(DOORWAY);
    struck.house.set_solids(&[], &[DOOR]);
    struck.house.read();
    struck.charge(at(-1.5, 1.0, 0.0), 0.2 * flow_blast::TNT);
    assert!(struck.run(20.0).at_rest);
    let came = struck.came.expect("it came through the doorway");
    assert!(came.open, "{came:?}");
    for _ in 0..2 {
        assert!(struck.open(), "taken out");
        struck.house.set_solids(&[Struck::door()], &[]);
        assert!(!struck.open(), "shut");
        struck.house.set_solids(&[], &[DOOR]);
    }
}

/// The place's edge is at -3.5 m, and there is air on both sides of it.
#[test]
fn a_charge_goes_off_only_inside_its_place() {
    let mut struck = Struck::new(at(1.5, 1.0, 0.0));
    struck.charge(at(-3.51, 1.0, 0.0), 1.0e5);
    let readout = struck.run(0.1);
    assert_eq!((readout.charges, readout.duds), (0, 1), "{readout:?}");
    assert_eq!(readout.joules, 0.0);
    assert!(struck.house.bangs.is_empty());
    struck.charge(at(-3.49, 1.0, 0.0), 1.0e5);
    let readout = struck.run(0.1);
    assert_eq!((readout.charges, readout.duds), (1, 1), "{readout:?}");
    let [bang] = struck.house.bangs[..] else {
        panic!("{:?}", struck.house.bangs);
    };
    assert_eq!(bang.joules, 1.0e5);
    assert!((bang.at[0] + 3.49).abs() < 0.2, "{bang:?}");
}

/// Charges side by side are one bang, and a silent blast has none.
#[test]
fn what_goes_off_at_once_is_one_bang() {
    for silent in [false, true] {
        let mut struck = Struck::with_sound(at(1.5, 1.0, 0.0), silent);
        struck.charge_all(&[(at(-2.0, 1.0, 0.0), 1.0e4), (at(-1.0, 1.0, 0.0), 3.0e4)]);
        let readout = struck.run(0.1);
        assert_eq!(readout.charges, 2, "{readout:?}");
        let bangs: Vec<_> = struck.house.bangs.iter().map(|bang| bang.joules).collect();
        assert_eq!(bangs, if silent { vec![] } else { vec![4.0e4] });
    }
}

/// Behind a wall it is fainter than as far off in the open, and it comes as
/// late as it has to go.
#[test]
fn a_charge_is_heard_by_whoever_is_near() {
    let mut struck = Struck::new(at(1.5, 1.0, 0.0));
    let position = at(-2.0, 1.0, -1.5);
    let ears = [
        at(-2.0, 1.0, 1.5),
        at(1.0, 1.0, -1.5),
        at(-1300.0, 1.0, 0.0),
    ];
    let request = NativeBlastHearRequest {
        blast: struck.blast,
        charge: NativeBlastCharge {
            id: 0,
            position,
            joules: 4.2e6,
            smoke: 0.0,
            flame: 0.0,
        },
        points: ears.as_ptr(),
        points_len: ears.len(),
    };
    let heard = struck.house.call(|_, api| {
        let mut result = NativeBlastHeardResult {
            heard: std::ptr::null(),
            heard_len: 0,
        };
        ask!(api.blast, hear, &request, &mut result);
        unsafe { borrowed_slice(result.heard, result.heard_len, "heard") }
            .unwrap()
            .to_vec()
    });
    let [open, walled, far] = heard[..] else {
        panic!("{heard:?}");
    };
    assert!(open.loudness > 0.9 && (open.seconds - 3.0 / 340.0).abs() < 1e-4);
    assert!(walled.loudness > 0.0 && walled.loudness < 0.6 * open.loudness);
    assert_eq!(far.loudness, 0.0, "{far:?}");
}

/// A wall that is a voxel body of its own breaks in pieces with its name on.
#[test]
fn a_blast_eats_into_a_voxel_body() {
    let mut struck = Struck::new(at(1.5, 1.0, 0.0));
    let body = struck.house.body(at(-2.0, FLOOR, -1.75), [1, 6, 14], true);
    let stone = NativeBlastMatter {
        material_slot: STONE,
        pressure: 5_000.0,
        density: 200.0,
        dust: 0.0,
    };
    let request = NativeBlastMattersRequest {
        blast: struck.blast,
        matters: &stone,
        matters_len: 1,
        removed: std::ptr::null(),
        removed_len: 0,
    };
    struck
        .house
        .call(|_, api| ask!(api.blast, set_matters, &request));
    struck.house.read();
    struck.charge(at(-1.4, 1.0, 0.0), 0.2 * flow_blast::TNT);
    struck.run(0.2);
    let pieces = struck.broke(NativeBlastBreakKind::Body);
    assert!(!pieces.is_empty());
    assert!(pieces
        .iter()
        .all(|piece| { piece.id == body.value && (-2.0..-1.75).contains(&piece.position.x) }));
}

const FLOOR: f32 = 0.25;

/// A charge over one end of a flooded room sends its water to the other.
#[test]
fn a_blast_shoves_the_water_it_is_over() {
    let mut struck = Struck::new(at(1.5, 1.0, 0.0));
    struck.fill([-2.875, 0.125], 1.0);
    struck.run(1.0 / 60.0);
    struck.charge(at(-2.6, 1.5, 0.0), 0.5 * flow_blast::TNT);
    struck.run(0.5);
    let mut readout = NativePlaceWaterReadout::default();
    struck
        .house
        .call(|house, api| ask!(api.place_water, read, house.place, &mut readout));
    assert!(!readout.at_rest, "{readout:?}");
}

/// With water over the top of the doorway there is no way for a front from room
/// to room, nor to the window; with less there is.
#[test]
fn a_blast_does_not_come_through_a_flooded_doorway() {
    let under_the_ceiling = at(1.5, 2.65, 0.0);
    // However many kinds of voxel the house has.
    for (top, comes, kinds) in [(1.0, true, 0), (2.5, false, 0), (2.5, false, 255)] {
        let mut struck = Struck::new(under_the_ceiling);
        struck.house.set_solids(&[], &[DOOR]);
        struck.house.call(|house, api| {
            for kind in 0..kinds {
                let tile = address(kind % 22 - 11, 0, kind / 22 - 7);
                house.edit(api, &[tile], 100 + kind as u32);
            }
        });
        struck.house.read();
        struck.fill([-2.875, 2.875], top);
        struck.run(1.0 / 60.0);
        // One under water goes off at its surface.
        for y in [0.6, 2.65] {
            struck.came = None;
            struck.charge(at(-1.5, y, 0.0), 0.05 * flow_blast::TNT);
            let after = struck.run(0.3);
            assert_eq!(after.duds, 0, "{after:?}");
            assert_eq!(
                struck.came.is_some(),
                comes,
                "{top} m of water, {kinds} kinds: {:?}",
                struck.came
            );
            let panes = struck.broke(NativeBlastBreakKind::Voxel).len();
            assert_eq!(panes > 0, comes, "{top} m of water: {panes} panes");
        }
    }
}

/// There is no air for a front to run in.
#[test]
fn a_charge_in_a_house_full_of_water_does_nothing() {
    let mut struck = Struck::new(at(-2.0, 1.0, 0.0));
    struck.fill([-2.875, 2.875], 2.875);
    struck.run(1.0 / 60.0);
    struck.charge(at(-1.5, 1.0, 0.0), 0.2 * flow_blast::TNT);
    let after = struck.run(0.3);
    assert_eq!((after.charges, after.duds), (0, 1), "{after:?}");
    assert!(struck.came.is_none() && struck.breaks.is_empty());
}
