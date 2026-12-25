//! What becomes of smoke and heat when the voxels around them change, where
//! they may not go, and what the cells that sleep keep of them.

use flow_smoke::{Blow, Shaft, Shows, AIR_CAPACITY, STEP};
use voxel_pockets::{Node, Voxels, AIR};
use voxel_smoke_fixture::run::Coarse;
use voxel_smoke_fixture::scene::{
    Act, Scene, Span, Variant, BEND, FIRE_SMOKE, FIRE_WATTS, PASSAGE, ROOM, VOXEL,
};

const FIRE: Act = Act::Fire {
    watts: FIRE_WATTS,
    smoke: FIRE_SMOKE,
};

/// What is held is what the accounts say was put in and has not left.
fn balanced(coarse: &Coarse, when: &str) {
    let readings = &coarse.readings;
    let held = [
        readings.smoke,
        readings.heat,
        readings.burnt,
        readings.steam,
    ];
    let accounts = &readings.accounts;
    let accounts = [
        accounts.smoke,
        accounts.heat,
        accounts.burnt,
        accounts.steam,
    ];
    for kind in 0..4 {
        let account = accounts[kind];
        let owed = account.added - account.vented - account.removed;
        let whole = [FIRE_SMOKE, FIRE_WATTS, FIRE_WATTS, 0.01 * FIRE_SMOKE][kind] * 60.0;
        let off = (held[kind] - owed).abs();
        assert!(off < 1e-9 * whole, "{when}: held {held:?}, {accounts:?}");
    }
}

fn put(coarse: &mut Coarse, voxel: [usize; 3], joules: f64, grams: f64) {
    let air = coarse.pockets.pocket_at(voxel).expect("air");
    let airs = vec![(air, [joules, grams, 0.0, 0.0])];
    coarse.smoke.give(&coarse.pockets, airs, Vec::new());
    coarse.readings = coarse.smoke.readings();
}

/// The grams in some voxels of the box.
fn grams(coarse: &Coarse, Span(min, max): Span) -> f64 {
    coarse.readings.room(&coarse.pockets, min, max).smoke
}

/// A sealed box of air in the middle of a larger one, with smoke and heat in
/// it.
fn sealed(inner: Span) -> Coarse {
    let mut scene = Scene::still(Variant::default());
    scene.voxels = Voxels::filled([32, 32, 32], 1);
    scene.voxels.fill(inner.0, inner.1, AIR);
    let mut coarse = Coarse::new(scene, 8);
    put(&mut coarse, inner.0, 6000.0, 0.2);
    coarse
}

#[test]
fn a_sealed_pocket_that_shrinks_keeps_its_smoke_and_its_warmth() {
    let inner = Span([9, 9, 9], [15, 15, 15]);
    let mut coarse = sealed(inner);
    let before = coarse.read(inner.0);
    // Solid grows over its upper half.
    coarse.fill(Span([9, 12, 9], [15, 15, 15]), 1);
    let after = coarse.read(inner.0);
    let readings = &coarse.readings;
    let held = [readings.smoke, readings.heat];
    assert!(
        (held[0] - 0.2).abs() < 1e-12 && (held[1] - 6000.0).abs() < 1e-8,
        "{held:?}, {:?}",
        readings.accounts
    );
    // The same smoke in half the room, and no warmer.
    assert!(
        (after.smoke / before.smoke - 2.0).abs() < 1e-6,
        "{before:?} {after:?}"
    );
    assert!(
        (after.warmth / before.warmth - 1.0).abs() < 1e-6,
        "{before:?} {after:?}"
    );
}

#[test]
fn walls_as_warm_as_the_air_pressed_between_them_take_nothing_from_it() {
    let inner = Span([9, 9, 9], [15, 15, 15]);
    let mut coarse = sealed(inner);
    coarse.fill(Span([9, 12, 9], [15, 15, 15]), 1);
    let warmth = coarse.read(inner.0).warmth;
    let pockets = &coarse.pockets;
    let solids = (0..pockets.cell_count() as u32).flat_map(|cell| {
        let parts = pockets.parts(cell).iter().enumerate();
        parts.map(move |(index, part)| {
            let index = index as u16;
            (Node { cell, index }, f64::from(part.voxels) * VOXEL.powi(3))
        })
    });
    let capacity = coarse.scene.materials[1].capacity;
    let solids = solids.map(|(node, volume)| (node, volume * capacity * warmth));
    let solids: Vec<_> = solids.collect();
    coarse.smoke.give(&coarse.pockets, Vec::new(), solids);
    coarse.step(10.0);
    assert!((coarse.read(inner.0).warmth / warmth - 1.0).abs() < 1e-6);
}

/// Wherever the place stands in the cells, a wall in the middle of one
/// included.
#[test]
fn what_goes_through_the_door_is_seen_and_what_goes_round_the_place_is_not() {
    for x in 0..8 {
        let variant = Variant {
            offset: [x, 3, 3],
            ..Variant::default()
        };
        let mut coarse = Coarse::new(Scene::still(variant), 8);
        // Warm air outside, along one side of the place, and none inside.
        for z in [58, 62] {
            for cell in 0..26 {
                let voxel = [cell % 13 * 8 + 4, cell / 13 * 8 + 4, z];
                put(&mut coarse, voxel, 10.0 * AIR_CAPACITY, 0.0);
            }
        }
        coarse.step(2.0);
        let outside = coarse.readings.air(&coarse.pockets, [52, 12, 60]);
        assert!(outside.flow[1] > 0.1, "the air outside rises: {outside:?}");
        assert_eq!(coarse.through_partition(), [0.0; 2], "at {x}");

        let mut coarse = Coarse::new(Scene::still(variant), 8);
        coarse.act(Act::Door(8));
        coarse.act(FIRE);
        coarse.step(60.0);
        let flows = coarse.through_partition();
        println!("at {x}: {flows:.3?} m³/s");
        assert!(flows.iter().all(|flow| *flow > 0.05), "at {x}: {flows:?}");
    }
}

#[test]
fn a_pocket_that_shrinks_beside_an_opening_pushes_its_smoke_out() {
    let inner = Span([9, 9, 9], [15, 15, 15]);
    let mut coarse = sealed(inner);
    // A second room, and a hole of two by two voxels to it.
    coarse.fill(Span([17, 9, 9], [23, 15, 15]), AIR);
    coarse.fill(Span([15, 9, 9], [17, 11, 11]), AIR);
    coarse.fill(Span([9, 12, 9], [15, 15, 15]), 1);
    coarse.step(5.0);
    assert!((coarse.readings.smoke - 0.2).abs() < 1e-12);
    let beyond = grams(&coarse, Span([17, 9, 9], [23, 15, 15]));
    assert!(beyond > 0.02, "{beyond} g of 0.2 went through the hole");
}

#[test]
fn a_pocket_that_is_filled_gives_what_it_held_to_what_it_opened_on() {
    let mut scene = Scene::still(Variant::default());
    scene.voxels = Voxels::filled([32, 24, 24], AIR);
    let mut coarse = Coarse::new(scene, 8);
    put(&mut coarse, [4, 4, 4], 0.0, 0.2);
    coarse.fill(Span([0, 0, 0], [8, 8, 8]), 1);
    let smoke = coarse.readings.smoke;
    assert!((smoke - 0.2).abs() < 1e-12, "{smoke}");
    assert!(coarse.read([12, 4, 4]).smoke > 0.0);
}

/// One cell with a wall through its middle: two rooms that share no air.
#[test]
fn two_pockets_of_one_cell_share_heat_and_no_smoke() {
    let mut scene = Scene::still(Variant::default());
    scene.voxels = Voxels::filled([24, 24, 24], 1);
    scene.voxels.fill([8, 8, 8], [16, 16, 16], AIR);
    // Sheet metal a voxel thick.
    scene.voxels.fill([12, 8, 8], [13, 16, 16], 2);
    let mut coarse = Coarse::new(scene, 8);
    put(&mut coarse, [9, 12, 12], 20_000.0, 0.2);
    coarse.step(60.0);
    let beyond = coarse.read([15, 12, 12]);
    assert_eq!(beyond.smoke, 0.0);
    assert!(beyond.warmth > 0.05, "{beyond:?}");
}

/// Light goes straight: the open door lets the fire shine on the passage's
/// far wall, and never round the bend, where its smoke gets to.
#[test]
fn the_fire_shines_through_the_door_and_not_round_the_bend() {
    let variant = Variant {
        radiant: 0.3,
        ..Variant::default()
    };
    let mut coarse = Coarse::new(Scene::still(variant), 8);
    coarse.act(Act::Door(8));
    coarse.act(FIRE);
    coarse.step(1.0);
    let [x, y, z] = variant.offset;
    // Over from the doorway, and the near wall round the bend.
    let facing = coarse.solid([x + PASSAGE.1[0], y + 6, z + 26]);
    let hidden = coarse.solid([x + 60, y + 6, z + BEND.0[2] - 1]);
    assert!(hidden < 1e-4 * facing, "{facing} K and {hidden} K");
    coarse.step(120.0);
    balanced(&coarse, "lit");
    assert!(coarse.read([x + 74, y + 22, z + 33]).smoke > 0.01);
}

#[test]
fn the_whole_sequence_loses_nothing() {
    let mut scene = Scene::sequence(Variant::default());
    // Every edit, sooner.
    for (when, _) in &mut scene.acts {
        *when /= 10.0;
    }
    let mut coarse = Coarse::new(scene, 8);
    let acts = coarse.scene.acts.clone();
    let mut acts = acts.into_iter().peekable();
    for turn in 0..600 {
        while let Some((_, act)) = acts.next_if(|(when, _)| *when <= f64::from(turn) * STEP) {
            coarse.act(act);
            balanced(&coarse, "after an act");
        }
        coarse.step(STEP);
    }
    balanced(&coarse, "at the end");
    assert!(acts.next().is_none());
}

/// Cells wake where something gets to and sleep once it is gone, and then a
/// place takes no time.
#[test]
fn a_place_wakes_as_far_as_something_happens_and_rests_after() {
    let mut coarse = Coarse::new(Scene::still(Variant::default()), 8);
    assert!(coarse.smoke.rests(&coarse.pockets));
    coarse.step(1.0);
    assert_eq!(coarse.readings.cells, 0);
    // Nothing is zero and not minus zero, which would print.
    let held = [coarse.readings.smoke, coarse.readings.heat];
    assert!(held.iter().all(|held| held.to_bits() == 0), "{held:?}");
    coarse.act(Act::Door(8));
    coarse.act(Act::Fire {
        watts: 600.0,
        smoke: 0.02,
    });
    coarse.step(2.0);
    let early = coarse.readings.cells;
    coarse.step(60.0);
    let late = coarse.readings.cells;
    println!(
        "{early} cells, then {late} of {}",
        coarse.pockets.cell_count()
    );
    assert!(early < late && (late as usize) < coarse.pockets.cell_count());
    balanced(&coarse, "awake");

    coarse.act(Act::Fire {
        watts: 0.0,
        smoke: 0.0,
    });
    // A fan clears the room through its roof.
    let [x, y, z] = coarse.scene.variant.offset.map(|along| along as f64);
    let shaft = |fan| Shaft {
        from: [x + 18.0, y + 22.0, z + 18.0],
        to: [x + 18.0, 60.0, z + 18.0],
        area: 0.25,
        fan: Some(fan),
    };
    coarse.smoke.set_shaft(1, Some(shaft(4.0)));
    let before = coarse.readings.smoke;
    coarse.step(30.0);
    let after = coarse.readings.smoke;
    assert!(
        after < before * 0.7,
        "{before} g before the fan, {after} g after"
    );
    coarse.step(900.0);
    balanced(&coarse, "cleared");
    coarse.smoke.set_shaft(1, None);
    coarse.step(120.0);
    println!(
        "{} cells and {:.2e} g of {before:.2e} g left",
        coarse.readings.cells, coarse.readings.smoke
    );
    assert!(coarse.smoke.rests(&coarse.pockets));
    balanced(&coarse, "at rest");
}

/// Half of it every so often, and none of it unaccounted for.
#[test]
fn smoke_settles_in_a_room_it_cannot_leave() {
    let mut coarse = sealed(Span([9, 9, 9], [15, 15, 15]));
    coarse.smoke.set_half_life(Some(10.0));
    coarse.step(20.0);
    let left = coarse.readings.smoke;
    assert!(
        (left - 0.05).abs() < 1e-9,
        "{left} g of 0.2 after two halvings"
    );
    balanced(&coarse, "settling");
}

/// What a fire used of a shut room's air stays used once the smoke of it has
/// settled, until the door lets fresh air in.
#[test]
fn a_shut_room_keeps_its_used_up_air_until_its_door_opens() {
    let variant = Variant {
        vent: false,
        ..Variant::default()
    };
    let mut coarse = Coarse::new(Scene::still(variant), 8);
    coarse.smoke.set_half_life(Some(5.0));
    coarse.act(FIRE);
    coarse.step(30.0);
    coarse.act(Act::Fire {
        watts: 0.0,
        smoke: 0.0,
    });
    coarse.step(90.0);
    let burnt = |coarse: &Coarse| {
        let used = (ROOM.moved(variant.offset).voxels())
            .map(|voxel| f64::from(coarse.readings.air(&coarse.pockets, voxel).burnt));
        used.sum::<f64>() * VOXEL.powi(3) / (30.0 * FIRE_WATTS)
    };
    let shut = burnt(&coarse);
    assert!((shut - 1.0).abs() < 1e-3, "{shut} of it is there");
    assert!(coarse.readings.smoke < 1e-4 * 30.0 * FIRE_SMOKE);
    coarse.act(Act::Door(8));
    coarse.step(120.0);
    let open = burnt(&coarse);
    println!("{open} of it is left");
    // Only by the little warmth that is left in the walls.
    assert!(open < 0.9);
    balanced(&coarse, "aired");
}

/// A shut room that is colder than the outside throughout, and its air sinking.
#[test]
fn a_room_reads_as_warm_as_its_warmest_air_and_as_draughty_as_its_air_moves() {
    let room = Span([8, 8, 8], [24, 24, 24]);
    let mut scene = Scene::still(Variant::default());
    scene.voxels = Voxels::filled([32, 32, 32], 1);
    scene.voxels.fill(room.0, room.1, AIR);
    let mut coarse = Coarse::new(scene, 8);
    for (index, voxel) in Span([0; 3], [2; 3]).voxels().enumerate() {
        let joules = -2000.0 * (index + 1) as f64;
        put(&mut coarse, voxel.map(|cell| 8 + cell * 8), joules, 0.0);
    }
    coarse.step(1.0);
    let read = |Span(min, max): Span| coarse.readings.room(&coarse.pockets, min, max);
    let speed = |flow: [f64; 3]| flow.iter().map(|part| part * part).sum::<f64>().sqrt();

    // By its pockets, and by its voxels.
    for span in [room, Span([9, 9, 9], [22, 23, 24])] {
        let airs: Vec<_> = (span.voxels())
            .map(|voxel| coarse.readings.air(&coarse.pockets, voxel))
            .collect();
        let whole = read(span);
        let warmest = airs.iter().map(|air| air.warmth).fold(f32::MIN, f32::max);
        assert!(whole.warmest == warmest && warmest < 0.0, "{whole:?}");
        assert!(whole.warmth < f64::from(warmest), "{whole:?}");
        for axis in 0..3 {
            let sum: f64 = airs.iter().map(|air| f64::from(air.flow[axis])).sum();
            let mean = sum / airs.len() as f64;
            assert!((whole.flow[axis] - mean).abs() < 1e-9, "{whole:?} {mean}");
        }
        let speeds = airs.iter().map(|air| speed(air.flow.map(f64::from)));
        let fastest = speeds.fold(0.0, f64::max);
        assert!((f64::from(whole.fastest) - fastest).abs() < 1e-6);
        assert!(fastest > 0.01, "{whole:?}");
    }
    // The air of a shut room goes round and nowhere.
    let whole = read(room);
    assert!(speed(whole.flow) < 0.1 * f64::from(whole.fastest));

    // In one pocket, what a point of it says; in solid, nothing.
    let part = read(Span([9, 9, 9], [12, 12, 12]));
    let air = coarse.readings.air(&coarse.pockets, [10, 10, 10]);
    assert_eq!(part.warmest, air.warmth);
    assert_eq!(part.flow.map(|along| along as f32), air.flow);
    assert_eq!(read(Span([0; 3], [8; 3])), flow_smoke::Room::default());
}

/// A shaft between two rooms: the warm one below sends its smoke up it.
#[test]
fn a_shaft_draws_warm_air_up_and_one_that_is_shut_draws_none() {
    for shut in [false, true] {
        let mut scene = Scene::still(Variant::default());
        scene.voxels = Voxels::filled([32, 40, 32], 1);
        scene.voxels.fill([8, 8, 8], [24, 16, 24], AIR);
        scene.voxels.fill([8, 24, 8], [24, 32, 24], AIR);
        // Two ways between them: the shafts at either end.
        let mut coarse = Coarse::new(scene, 8);
        for (id, x) in [(1, 10.5), (2, 21.5)] {
            let to = if shut { 20.0 } else { 25.0 };
            let shaft = Shaft {
                from: [x, 15.0, 16.0],
                to: [x, to, 16.0],
                area: 0.2,
                fan: None,
            };
            coarse.smoke.set_shaft(id, Some(shaft));
        }
        put(&mut coarse, [10, 12, 12], 60_000.0, 1.0);
        coarse.step(60.0);
        let above = grams(&coarse, Span([8, 24, 8], [24, 32, 24]));
        println!("shut {shut}: {above:.3} g of 1 g above");
        assert!(if shut { above == 0.0 } else { above > 0.1 });
        balanced(&coarse, "by the shafts");
    }
}

/// Grams on a drawing's grid whose cells are `per` voxels a side, and the
/// lowest and highest of them that hold any.
fn drawn(coarse: &Coarse, per: usize) -> (f64, [usize; 3], [usize; 3]) {
    let drawn = coarse
        .readings
        .drawn(&coarse.pockets, per, Shows::Smoke)
        .expect("smoke");
    let volume = (per as f64 * VOXEL).powi(3);
    let (mut grams, mut low, mut high) = (0.0, drawn.cells, [0; 3]);
    for (index, value) in drawn.values.iter().enumerate() {
        if value[3] > 0.0 {
            grams += f64::from(value[3]) * volume;
            let [nx, ny, _] = drawn.cells;
            let at = [index % nx, index / nx % ny, index / (nx * ny)];
            low = [0, 1, 2].map(|axis| low[axis].min(at[axis]));
            high = [0, 1, 2].map(|axis| high[axis].max(at[axis]));
        }
    }
    (grams, low, high)
}

#[test]
fn a_drawing_holds_the_smoke_there_is_and_none_of_it_in_or_past_walls() {
    // Shut in, over the sides of two cells, on a grid that does not fit it.
    let coarse = sealed(Span([5, 9, 9], [13, 15, 15]));
    let (grams, low, high) = drawn(&coarse, 3);
    assert!((grams - 0.2).abs() < 1e-6, "{grams}");
    // It is in the first cell yet, and goes over into the second up to the
    // drawn cell that is partly wall.
    assert_eq!((low, high), ([1, 3, 3], [3, 4, 4]));
    // Along the way from one cell to the next it thins evenly.
    let fine = coarse
        .readings
        .drawn(&coarse.pockets, 1, Shows::Smoke)
        .expect("smoke");
    let row: Vec<_> = (5..13)
        .map(|x| fine.values[x + 32 * (12 + 32 * 12)][3])
        .collect();
    assert!(row.windows(2).all(|pair| pair[0] >= pair[1]), "{row:?}");
    // On cells wider than a wall, wherever the wall lies in them.
    for span in [
        Span([9, 9, 9], [15, 15, 15]),
        Span([10, 10, 10], [16, 16, 16]),
    ] {
        let coarse = sealed(span);
        let (grams, low, high) = drawn(&coarse, 2);
        assert!((grams - 0.2).abs() < 1e-6, "{grams}");
        assert_eq!(low, span.0.map(|along| along / 2));
        assert_eq!(high, span.1.map(|along| (along - 1) / 2));
    }
    // In a niche with its open side on the place's, it thins to nothing there
    // and nowhere else.
    let niche = sealed(Span([24, 9, 9], [32, 15, 15]));
    let open = niche
        .readings
        .drawn(&niche.pockets, 1, Shows::Smoke)
        .expect("smoke");
    let row: Vec<_> = (24..32)
        .map(|x| open.values[x + 32 * (12 + 32 * 12)][3])
        .collect();
    assert!(row.windows(2).all(|pair| pair[0] > pair[1]), "{row:?}");
    assert!((row[7] / row[0] - 1.0 / 15.0).abs() < 1e-3, "{row:?}");
    // A burning building: nearly all of it, less what hardly shows and what
    // thins out where it is open.
    let mut coarse = Coarse::new(Scene::still(Variant::default()), 8);
    assert!(coarse
        .readings
        .drawn(&coarse.pockets, 2, Shows::Smoke)
        .is_none());
    coarse.act(FIRE);
    for _ in 0..60 {
        coarse.step(1.0);
    }
    let (grams, ..) = drawn(&coarse, 2);
    let held = coarse.readings.smoke;
    assert!(
        held > 1.0 && (0.99..1.0).contains(&(grams / held)),
        "{grams} of {held}"
    );
}

/// Air that a blast drives from one room to the next takes the smoke along,
/// and what it drives outside is counted as gone there.
#[test]
fn smoke_goes_where_something_drives_the_air() {
    let inner = Span([1, 1, 1], [31, 31, 31]);
    let mut coarse = sealed(inner);
    coarse.fill(Span([15, 1, 1], [17, 31, 31]), 1);
    coarse.fill(Span([15, 1, 9], [17, 15, 23]), AIR);
    let held = |coarse: &Coarse| {
        let readings = &coarse.readings;
        [Span([1; 3], [15, 31, 31]), Span([17, 1, 1], [31; 3])]
            .map(|room| grams(coarse, room))
            .into_iter()
            .chain([readings.smoke, readings.heat])
            .collect::<Vec<f64>>()
    };
    let blow = |coarse: &mut Coarse, room: f64, ends: [Option<[usize; 3]>; 2]| {
        let blows = [Blow {
            from: ends[0],
            to: ends[1],
            room,
        }];
        coarse.smoke.blow(&coarse.pockets, &blows);
        coarse.readings = coarse.smoke.readings();
    };
    // Into the way through, on into the next room, and nothing of it from
    // where there was none.
    let way = [[2, 2, 2], [10, 2, 10], [16, 2, 10], [26, 2, 10]];
    for ends in way.windows(2) {
        blow(&mut coarse, 1.0, [Some(ends[0]), Some(ends[1])]);
        blow(&mut coarse, 1.0, [Some([26, 26, 26]), Some([26, 26, 10])]);
    }
    let [here, there, smoke, heat] = held(&coarse)[..] else {
        unreachable!()
    };
    assert!(there > 0.05 && here < 0.15, "{here} {there}");
    assert!((smoke - 0.2).abs() < 1e-12 && (heat - 6000.0).abs() < 1e-8);
    // Backwards is the same way round.
    blow(&mut coarse, -1.0e6, [None, Some([26, 2, 10])]);
    let left = grams(&coarse, Span([24, 1, 8], [31, 8, 16]));
    assert!(left < 1e-3 * there, "{left} of {there}");
    let vented = coarse.readings.accounts.smoke.vented;
    assert!((coarse.readings.smoke + vented - 0.2).abs() < 1e-12);
}
