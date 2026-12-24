//! Rain through a hole in a roof, and none on what runs off.

use flow_water::Water;
use voxel_pockets::{Pockets, Voxels, AIR};

const EDGE: f64 = 0.125;
/// 36 mm an hour: 10 g on a square metre each second.
const RATE: f64 = 1.0e-5;

/// A shut house of 4 by 4 m, 3 m high, on open ground of 10 by 10 m.
fn house() -> Voxels {
    let mut voxels = Voxels::filled([80, 40, 80], AIR);
    voxels.fill([0, 0, 0], [80, 3, 80], 1);
    voxels.fill([22, 3, 22], [58, 29, 58], 2);
    voxels.fill([24, 5, 24], [56, 27, 56], AIR);
    voxels
}

#[test]
fn rain_comes_through_a_hole_in_a_roof_and_gathers_under_it() {
    let mut voxels = house();
    let mut pockets = Pockets::read(&voxels, 8);
    let mut water = Water::new(&pockets, EDGE);
    water.set_rain(&pockets, RATE);
    assert!(water.rests(), "nothing there holds rain");
    water.run(60.0);
    assert_eq!(water.volume(), 0.0);
    // A square metre of the roof is shot out.
    let was = pockets.clone();
    voxels.fill([36, 27, 36], [44, 29, 44], AIR);
    let change = pockets.edit(&voxels, pockets.cells_of([36, 27, 36], [44, 29, 44]));
    water.edit(&was, &pockets, &change);
    assert!(water.rained_on() && !water.rests());
    let mut awake = 0;
    for _ in 0..600 {
        water.run(1.0);
        awake += water.awake().0;
    }
    let account = water.account();
    println!(
        "{:.4} l in, {:.4} l there, {:.1} nodes awake of {}",
        account.given * 1000.0,
        water.volume() * 1000.0,
        awake as f64 / 600.0,
        water.space().nodes().len()
    );
    let expected = RATE * 600.0;
    assert!((account.given / expected - 1.0).abs() < 0.02);
    assert!((water.volume() / account.given - 1.0).abs() < 1e-6);
    // Mended, it is dry over it again.
    let was = pockets.clone();
    voxels.fill([36, 27, 36], [44, 29, 44], 2);
    let change = pockets.edit(&voxels, pockets.cells_of([36, 27, 36], [44, 29, 44]));
    water.edit(&was, &pockets, &change);
    assert!(!water.rained_on());
    water.run(600.0);
    assert_eq!(water.account().given, account.given);
    assert!(water.rests());
}

/// A crater holds rain, a dip of a hand's breadth and a flat roof do not, and
/// a yard with a doorway in its wall lets it run out again.
#[test]
fn rain_stays_where_a_basin_keeps_it() {
    let rained = |change: &dyn Fn(&mut Voxels)| {
        let mut voxels = house();
        change(&mut voxels);
        let pockets = Pockets::read(&voxels, 8);
        let mut water = Water::new(&pockets, EDGE);
        water.set_rain(&pockets, RATE);
        water.run(3600.0);
        let floor = pockets.cells_of([24, 5, 24], [56, 8, 56]).into_iter();
        let nodes = floor.flat_map(|cell| water.space().cell_nodes(cell).to_vec());
        let within: f64 = nodes.map(|node| water.node_volume(node)).sum();
        (water.account(), water.volume(), within)
    };
    let raise = |voxels: &mut Voxels| voxels.fill([0, 3, 0], [20, 12, 80], 1);
    let (dip, _, _) = rained(&|voxels| {
        raise(voxels);
        voxels.fill([6, 10, 30], [14, 12, 38], AIR);
    });
    assert_eq!(dip.given, 0.0);
    let (crater, holds, _) = rained(&|voxels| {
        raise(voxels);
        voxels.fill([6, 4, 30], [14, 12, 38], AIR);
    });
    assert!((crater.given / (RATE * 3600.0) - 1.0).abs() < 0.01);
    assert!((holds - crater.given).abs() < 1e-6);
    let (yard, _, holds) = rained(&|voxels| {
        voxels.fill([24, 27, 24], [56, 29, 56], AIR);
        voxels.fill([22, 5, 36], [24, 21, 44], AIR);
    });
    println!("a yard got {:.3} m³ and holds {holds:.3}", yard.given);
    assert!((yard.given / (16.0 * RATE * 3600.0) - 1.0).abs() < 0.01);
    // A film that runs too slowly to be moved is left: a centimetre.
    assert!(holds < 16.0 * 0.01);
}
