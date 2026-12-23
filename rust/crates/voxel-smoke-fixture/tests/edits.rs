//! What becomes of smoke and heat when the voxels around them change, and
//! where they may not go.

use voxel_pockets::{Voxels, AIR};
use voxel_smoke_fixture::network::{Border, Facts};
use voxel_smoke_fixture::run::{Coarse, Player};
use voxel_smoke_fixture::scene::{Act, Scene, Span, Variant, BEND, FIRE_SMOKE, FIRE_WATTS, VOXEL};
use voxel_smoke_fixture::transport::AIR_CAPACITY;

const STEP: f64 = 0.1;
const FACTS: Facts = Facts::Rooms;

fn held(coarse: &Coarse) -> [f64; 2] {
    let (smoke, air, solid) = coarse.held();
    [smoke, air + solid]
}

/// What the accounts say was put in and has not left.
fn owed(coarse: &Coarse) -> [f64; 2] {
    let accounts = coarse.transport.accounts;
    [0, 1].map(|kind| {
        let account = [accounts.smoke, accounts.heat][kind];
        account.added - account.vented - account.removed - accounts.lent[kind]
    })
}

fn balanced(coarse: &Coarse, when: &str) {
    let (held, owed) = (held(coarse), owed(coarse));
    for kind in 0..2 {
        let whole = [FIRE_SMOKE, FIRE_WATTS][kind] * 60.0;
        let off = (held[kind] - owed[kind]).abs();
        assert!(off < 1e-9 * whole, "{when}: held {held:?}, owed {owed:?}");
    }
}

/// A sealed box of one metre of air in the middle of a larger one, with
/// smoke and heat in it.
fn sealed(inner: Span) -> Coarse {
    let mut scene = Scene::still(Variant::default());
    scene.voxels = Voxels::filled([32, 32, 32], 1);
    scene.voxels.fill(inner.0, inner.1, AIR);
    let mut coarse = Coarse::new(scene, FACTS, 8);
    let air = coarse.air_at(inner.0).expect("air") as usize;
    coarse.transport.smoke[air] = 0.2;
    coarse.transport.heat[air] = 6000.0;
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
    let (smoke, heat, _) = coarse.held();
    assert!((smoke - 0.2).abs() < 1e-12 && (heat - 6000.0).abs() < 1e-9);
    // The same smoke in half the room, and no warmer.
    assert!(
        (after.smoke / before.smoke - 2.0).abs() < 1e-9,
        "{before:?} {after:?}"
    );
    assert!(
        (after.warmth - before.warmth).abs() < 1e-9,
        "{before:?} {after:?}"
    );
}

#[test]
fn air_pressed_into_half_its_room_is_as_warm_to_a_wall_as_it_says() {
    let inner = Span([9, 9, 9], [15, 15, 15]);
    let mut coarse = sealed(inner);
    let left = Span([9, 9, 9], [15, 12, 15]);
    coarse.fill(Span([9, 12, 9], [15, 15, 15]), 1);
    let player = Player::Coarse(Box::new(coarse));
    let (smoke, heat) = player.within_box(&[left]);
    assert!((smoke - 0.2).abs() < 1e-12, "{smoke} g in all of it");
    assert!((heat - 6000.0).abs() < 1e-9, "{heat} J in all of it");
    let Player::Coarse(mut coarse) = player else {
        unreachable!()
    };
    // Walls as warm as the air says it is take nothing from it.
    let warmth = coarse.read(left.0).warmth;
    for (held, solid) in (coarse.transport.solid_heat.iter_mut()).zip(&coarse.network.solid) {
        *held = warmth * solid.capacity;
    }
    for _ in 0..100 {
        coarse.step(STEP);
    }
    let (_, air, _) = coarse.held();
    assert!((air - 6000.0).abs() < 1e-6, "{air} J of 6000 J left");
    assert!((coarse.read(left.0).warmth - warmth).abs() < 1e-9);
}

/// Wherever the place stands in the cells, a wall in the middle of one
/// included.
#[test]
fn what_goes_through_the_door_is_seen_and_what_goes_round_the_place_is_not() {
    for facts in [Facts::Faces, Facts::Pockets, FACTS] {
        for x in 0..8 {
            let variant = Variant {
                offset: [x, 3, 3],
                ..Variant::default()
            };
            let mut coarse = Coarse::new(Scene::still(variant), facts, 8);
            // Warm air outside, along one side of the place, and none inside.
            for voxel in Span([0, 0, 56], [104, 16, 64]).voxels() {
                let air = coarse.air_at(voxel).expect("air") as usize;
                coarse.transport.heat[air] = 20.0 * AIR_CAPACITY * coarse.transport.air[air];
            }
            for _ in 0..20 {
                coarse.step(STEP);
            }
            assert!(coarse.fastest() > 0.1, "the air outside moves");
            if facts != Facts::Faces {
                assert_eq!(coarse.through_partition(), [0.0; 2], "{facts:?} at {x}");
            }
            let mut coarse = Coarse::new(Scene::still(variant), facts, 8);
            coarse.act(Act::Door(8));
            coarse.act(Act::Fire {
                watts: FIRE_WATTS,
                smoke: FIRE_SMOKE,
            });
            for _ in 0..600 {
                coarse.step(STEP);
            }
            let flows = coarse.through_partition();
            println!("{facts:?} at {x}: {flows:.3?} m³/s");
            // Cells that are one body of air let it through one way only.
            let ways = if facts == Facts::Faces { 1 } else { 2 };
            let seen = flows.iter().filter(|flow| **flow > 0.05).count();
            assert!(seen >= ways, "{facts:?} at {x}: {flows:?}");
        }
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
    for _ in 0..50 {
        coarse.step(STEP);
    }
    let [smoke, _] = held(&coarse);
    assert!((smoke - 0.2).abs() < 1e-12);
    let beyond = coarse.read([20, 12, 12]).smoke * 6.0_f64.powi(3) * VOXEL.powi(3);
    assert!(beyond > 0.02, "{beyond} g of 0.2 went through the hole");
}

#[test]
fn a_pocket_that_is_filled_gives_what_it_held_to_what_it_opened_on() {
    let mut scene = Scene::still(Variant::default());
    scene.voxels = Voxels::filled([32, 24, 24], AIR);
    let mut coarse = Coarse::new(scene, FACTS, 8);
    let air = coarse.air_at([4, 4, 4]).expect("air") as usize;
    coarse.transport.smoke[air] = 0.2;
    coarse.fill(Span([0, 0, 0], [8, 8, 8]), 1);
    let [smoke, _] = held(&coarse);
    assert!((smoke - 0.2).abs() < 1e-12, "{smoke}");
    assert!(coarse.read([12, 4, 4]).smoke > 0.0);
}

/// One cell with a wall through its middle: two rooms that share no air.
#[test]
fn two_pockets_of_one_cell_share_heat_and_no_smoke() {
    let beyond = |facts| {
        let mut scene = Scene::still(Variant::default());
        scene.voxels = Voxels::filled([24, 24, 24], 1);
        scene.voxels.fill([8, 8, 8], [16, 16, 16], AIR);
        // Sheet metal a voxel thick.
        scene.voxels.fill([12, 8, 8], [13, 16, 16], 2);
        let mut coarse = Coarse::new(scene, facts, 8);
        let air = coarse.air_at([9, 12, 12]).expect("air") as usize;
        coarse.transport.smoke[air] = 0.2;
        coarse.transport.heat[air] = 20_000.0;
        for _ in 0..600 {
            coarse.step(STEP);
        }
        coarse.read([15, 12, 12])
    };
    let kept_apart = beyond(FACTS);
    assert_eq!(kept_apart.smoke, 0.0);
    assert!(kept_apart.warmth > 0.05, "{kept_apart:?}");
    // By what fills the cell the wall is not there at all.
    let by_faces = beyond(Facts::Faces);
    assert!(by_faces.smoke > 0.1, "{by_faces:?}");
}

/// The door open and the fire burning; from the bend on, the place sleeps.
#[test]
fn what_crosses_into_sleeping_air_comes_back_when_it_wakes() {
    let mut passages = Vec::new();
    for border in [None, Some(Border::Open), Some(Border::Shut)] {
        let mut coarse = Coarse::new(Scene::still(Variant::default()), FACTS, 8);
        coarse.act(Act::Door(8));
        coarse.act(Act::Fire {
            watts: FIRE_WATTS,
            smoke: FIRE_SMOKE,
        });
        if let Some(border) = border {
            coarse.sleep(7, border);
        }
        for _ in 0..1200 {
            coarse.step(STEP);
        }
        balanced(&coarse, "asleep");
        let lent = coarse.transport.accounts.lent;
        let before = held(&coarse);
        coarse.wake();
        balanced(&coarse, "awake");
        let after = held(&coarse);
        for kind in 0..2 {
            assert!((after[kind] - before[kind] - lent[kind]).abs() < 1e-9 * after[kind]);
        }
        let place = Span([0; 3], [56, 40, 64]);
        let near: f64 = place
            .voxels()
            .map(|voxel| coarse.read(voxel).smoke * VOXEL.powi(3))
            .sum();
        println!("{border:?}: {near:.3} g this side of the bend, {lent:?} lent");
        passages.push((near, lent[0]));
    }
    assert_eq!(passages[0].1, 0.0);
    assert!(passages[1].1 > 0.1, "smoke went into the sleeping bend");
    assert_eq!(passages[2].1, 0.0);
}

/// Light goes straight: the open door lets the fire shine on the passage's
/// far wall, and never round the bend, where its smoke gets to.
#[test]
fn the_fire_shines_through_the_door_and_not_round_the_bend() {
    let variant = Variant {
        radiant: 0.3,
        ..Variant::default()
    };
    let mut coarse = Coarse::new(Scene::still(variant), FACTS, 8);
    coarse.act(Act::Door(8));
    coarse.act(Act::Fire {
        watts: FIRE_WATTS,
        smoke: FIRE_SMOKE,
    });
    let shone_on = coarse.scene.shone_on(&coarse.scene.voxels);
    let [x, y, z] = variant.offset;
    let share = |lit: &dyn Fn([usize; 3]) -> bool| -> f64 {
        let lit = shone_on.iter().filter(|(voxel, _)| lit(*voxel));
        lit.map(|(_, share)| share).sum()
    };
    let beyond = share(&|voxel| voxel[0] >= x + 35);
    assert!(beyond > 0.005, "{beyond} of it goes through the door");
    // The bend's near wall cannot be seen from the fire.
    let near_wall = share(&|voxel| voxel[0] >= x + 52 && voxel[2] < z + BEND.0[2]);
    assert_eq!(near_wall, 0.0);
    for _ in 0..1200 {
        coarse.step(STEP);
    }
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
    let mut coarse = Coarse::new(scene, FACTS, 8);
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
