//! What a place keeps over an edit, held against what is found anew.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use voxel_pockets::{Node, Pockets, Voxels, AIR};

use crate::{
    asleep::Body,
    network::{State, DUCT, OUTSIDE},
    wind::Outdoors,
    Room, Smoke, Weather, STEP,
};

const SIZE: [usize; 3] = [80, 48, 80];
const EDGE: f64 = 0.125;

/// Numbers that are the same in every run.
struct Dice(u32);

impl Dice {
    fn below(&mut self, below: usize) -> usize {
        self.0 = (self.0.wrapping_mul(1_664_525)).wrapping_add(1_013_904_223);
        (self.0 >> 16) as usize % below
    }
}

/// Two houses of four rooms on two floors, and a yard between them.
fn houses() -> Voxels {
    let mut voxels = Voxels::filled(SIZE, AIR);
    voxels.fill([0, 0, 0], [80, 3, 80], 1);
    for x in [5, 45] {
        voxels.fill([x, 3, 10], [x + 30, 43, 70], 2);
        for floor in [3, 23] {
            for z in [12, 42] {
                let min = [x + 2, floor, z];
                voxels.fill(min, [x + 28, floor + 18, z + 26], AIR);
            }
            voxels.fill([x + 10, floor, 38], [x + 18, floor + 16, 42], AIR);
        }
        voxels.fill([x + 10, 21, 50], [x + 16, 23, 56], AIR);
        voxels.fill([x, 28, 20], [x + 2, 36, 28], AIR);
    }
    voxels
}

fn nodes(pockets: &Pockets) -> impl Iterator<Item = Node> + '_ {
    let cells = 0..pockets.cell_count() as u32;
    cells.flat_map(|cell| {
        let count = pockets.pockets(cell).len() as u16;
        (0..count).map(move |index| Node { cell, index })
    })
}

/// The sleeping air that hangs together, each pocket with the first of its
/// body, all of it out of doors with the first there.
fn bodies(smoke: &Smoke, pockets: &Pockets, sky: Option<&Outdoors>) -> BTreeMap<Node, Node> {
    let sleeps = |node: Node| !smoke.awake.has(node.cell);
    let lies_out = |node: Node| sky.is_some_and(|sky| sky.holds(pockets, node));
    let mut bodies: BTreeMap<Node, Node> = BTreeMap::new();
    let first_out = nodes(pockets).find(|node| sleeps(*node) && lies_out(*node));
    for first in nodes(pockets).filter(|node| sleeps(*node)) {
        if lies_out(first) {
            bodies.insert(first, first_out.expect("this one at least"));
        }
        if bodies.contains_key(&first) {
            continue;
        }
        bodies.insert(first, first);
        let mut next = vec![first];
        while let Some(node) = next.pop() {
            for opening in pockets.openings_of(node.cell) {
                let to = match (opening.low, opening.high) {
                    (Some(low), Some(high)) if low == node => high,
                    (Some(low), Some(high)) if high == node => low,
                    _ => continue,
                };
                if sleeps(to) && !lies_out(to) && bodies.insert(to, first).is_none() {
                    next.push(to);
                }
            }
        }
    }
    bodies
}

/// Holds all that the smoke knows of a place against the place.
fn check(smoke: &Smoke, pockets: &Pockets, seen: &str) {
    let network = &smoke.network;
    if network.air_of.is_empty() {
        return;
    }
    let sky = smoke.outdoors.as_ref();
    let sky = sky.map(|own| Outdoors::read(pockets, EDGE, own.weather));
    let slot = |node: Node| network.air_of.slot(node).expect("all air has a slot") as u32;
    let near = |one: f64, other: f64| (one - other).abs() < 1e-9 * (1.0 + one.abs());

    // Its bodies of air.
    let mut used = BTreeSet::new();
    for node in nodes(pockets) {
        if let (Some(own), Some(sky)) = (&smoke.outdoors, &sky) {
            assert_eq!(
                own.holds(pockets, node),
                sky.holds(pockets, node),
                "{seen}: {node:?}"
            );
        }
        if smoke.awake.has(node.cell) {
            assert!(used.insert(slot(node)), "{seen}: two in a slot");
            let voxels = pockets.pockets(node.cell)[usize::from(node.index)].voxels;
            let air = &network.air[slot(node) as usize];
            assert!(
                air.state == State::Awake && near(air.volume, f64::from(voxels) * EDGE.powi(3))
            );
        }
    }
    let mut asleep: BTreeMap<u32, (Node, Body)> = BTreeMap::new();
    for (node, first) in bodies(smoke, pockets, sky.as_ref()) {
        let outdoors = sky.as_ref().is_some_and(|sky| sky.holds(pockets, node));
        let (known, body) = asleep.entry(slot(node)).or_insert((
            first,
            Body {
                outdoors,
                ..Body::default()
            },
        ));
        assert_eq!(*known, first, "{seen}: two bodies in a slot");
        body.add(Body::of(pockets, node));
    }
    let firsts: BTreeSet<Node> = asleep.values().map(|(first, _)| *first).collect();
    assert_eq!(firsts.len(), asleep.len(), "{seen}: a body in two slots");
    let known: BTreeMap<u32, Body> = asleep
        .iter()
        .map(|(slot, (_, body))| (*slot, *body))
        .collect();
    assert_eq!(known, smoke.asleep, "{seen}");
    for (slot, body) in &known {
        assert!(used.insert(*slot));
        let air = &network.air[*slot as usize];
        let open = body.outdoors || sky.is_none() && body.ways_out > 0;
        assert_eq!(air.state == State::Open, open, "{seen}");
        assert!(
            near(air.volume, body.voxels as f64 * EDGE.powi(3)),
            "{seen}"
        );
    }
    assert_eq!(used.len(), network.air.in_use(), "{seen}");

    // Its links, each air's list of them and how wide they are together.
    let mut lists: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut wide: HashMap<(u32, u8, usize), f64> = HashMap::new();
    let mut linked: BTreeMap<_, usize> = BTreeMap::new();
    for (index, link) in network
        .links
        .iter()
        .enumerate()
        .filter(|(_, link)| link.area > 0.0)
    {
        let ends = link.nodes.map(|node| node.map_or(OUTSIDE, slot));
        assert_eq!([link.low, link.high], ends, "{seen}");
        for (side, end) in ends.into_iter().enumerate() {
            lists.entry(end).or_default().push(index as u32);
            *wide.entry((end, link.axis, side)).or_default() += link.area;
        }
        if link.axis != DUCT {
            *linked.entry((link.nodes, link.axis)).or_default() += 1;
        }
        if let (Some(own), true) = (&smoke.outdoors, link.axis != DUCT) {
            let out = own.sides(pockets, link.nodes);
            assert_eq!(out, link.out, "{seen}");
            assert_eq!(link.drift.is_some(), out == [true; 2], "{seen}");
        }
    }
    for (air, links) in lists.iter_mut().filter(|(air, _)| **air != OUTSIDE) {
        links.dedup();
        let around = network.around[network.at(*air as usize)].iter().copied();
        let open = around.filter(|link| network.links[*link as usize].area > 0.0);
        assert_eq!(open.collect::<Vec<_>>(), links[..], "{seen}");
    }
    for link in network.links.iter().filter(|link| link.area > 0.0) {
        for (side, end) in [link.low, link.high].into_iter().enumerate() {
            if end != OUTSIDE {
                let all = link.own[side].max(wide[&(end, link.axis, side)]);
                assert!(
                    link.sections[side] == all || near(link.sections[side], all),
                    "{seen}"
                );
            }
        }
    }
    // Every way that wakes or leads from shelter into the weather has some.
    for opening in (0..pockets.seam_count() as u32).flat_map(|seam| pockets.openings_in(seam)) {
        let ends = [opening.low, opening.high];
        let wakes = ends
            .into_iter()
            .flatten()
            .any(|node| smoke.awake.has(node.cell));
        let leads_out = sky.as_ref().is_some_and(|sky| {
            let [low, high] = sky.sides(pockets, ends);
            low != high
        });
        let has = linked.contains_key(&(ends, opening.axis));
        // One under water is not open.
        let wet = (ends.into_iter().flatten()).any(|node| network.flood.share(node) > 0.0);
        assert!(
            has == (wakes || leads_out) || wet && !has,
            "{seen}: {opening:?}"
        );
    }
    for skin in network.skins.iter().filter(|skin| skin.area > 0.0) {
        assert_eq!(skin.air, slot(skin.pocket), "{seen}");
    }
    // Nothing goes by a way that stands full of water, and what is left of its
    // room is as much as is dry.
    for link in network.links.iter().filter(|link| link.axis != DUCT) {
        let mut ends = link.nodes.into_iter().flatten();
        let full = ends.any(|node| network.flood.is_full(node));
        assert!(!full || link.area == 0.0, "{seen}");
    }
    for (node, _) in network.flood.shares() {
        if smoke.awake.has(node.cell) {
            let air = &network.air[slot(node) as usize];
            let dry = (1.0 - network.flood.share(node)).max(0.02);
            assert!(near(air.room, air.volume * dry), "{seen}: {node:?}");
        }
    }

    // Nothing of what was given is lost, and there is no less than nothing.
    let held = smoke.readings();
    let sums = [
        (held.smoke, held.accounts.smoke),
        (held.heat, held.accounts.heat),
        (held.burnt, held.accounts.burnt),
    ];
    for (held, account) in sums {
        let left = account.added - account.vented - account.removed;
        assert!(
            (held - left).abs() < 1e-6 * account.added.max(1.0),
            "{seen}: {held} of {left}"
        );
    }
    let all = [
        &smoke.transport.smoke,
        &smoke.transport.heat,
        &smoke.transport.burnt,
    ];
    for held in all {
        let least = held.iter().copied().fold(0.0, f64::min);
        let most = held.iter().copied().fold(0.0, f64::max);
        assert!(least >= -1e-6 * most, "{seen}: {least} of {most}");
    }
}

/// Digs, builds and burns at random, and holds the smoke against the place
/// after each.
fn edit_at_random(weather: Option<Weather>, seed: u32, widest: usize, floods: bool) {
    let mut voxels = houses();
    let mut pockets = Pockets::read(&voxels, 8);
    let mut smoke = Smoke::new(EDGE);
    if let Some(weather) = weather {
        smoke.set_weather(&pockets, weather);
    }
    let mut dice = Dice(seed);
    for turn in 0..80 {
        let mut fires = Vec::new();
        for _ in 0..6 {
            let at = [dice.below(12) + 8, dice.below(30) + 4, dice.below(40) + 14];
            if let Some(node) = pockets.pocket_at(at) {
                fires.push((node, [4.0e3, 0.4, 4.0e3, 0.2]));
            }
        }
        smoke.give(&pockets, fires, Vec::new());
        let was = pockets.clone();
        let mut touched = Vec::new();
        for _ in 0..1 + dice.below(3) {
            let min = [0, 1, 2].map(|k| dice.below(SIZE[k] - 1));
            let max = [0, 1, 2].map(|k| (min[k] + 1 + dice.below(widest)).min(SIZE[k]));
            let kind = if dice.below(3) == 0 { 2 } else { AIR };
            voxels.fill(min, max, kind);
            touched.extend(pockets.cells_of(min, max));
        }
        let change = pockets.edit(&voxels, touched);
        smoke.edit(&was, &pockets, &change);
        if floods && turn % 3 == 0 {
            // Up to some height here and another there, as if it had come in.
            let tops = [dice.below(40) as f64, dice.below(40) as f64];
            let water = flooded(&pockets, |[x, ..]| tops[usize::from(x > 40)]);
            smoke.set_water(&pockets, water.into_iter(), &change.cells);
        }
        check(&smoke, &pockets, &format!("edit {turn}"));
        smoke.run(&pockets, 0.1 * (1 + dice.below(6)) as f64);
        check(&smoke, &pockets, &format!("after edit {turn}"));
    }
    println!("{} cells awake at the end", smoke.awake.iter().count());
}

#[test]
fn a_place_edited_at_random_is_the_place_found_anew() {
    for (seed, widest) in [(12528, 4), (7, 12)] {
        edit_at_random(None, seed, widest, false);
    }
}

#[test]
fn so_is_one_with_weather_about_it() {
    let weather = Weather {
        wind: [4.0, 1.5],
        warmth: 8.0,
    };
    for (seed, widest) in [(12528, 4), (7, 12)] {
        edit_at_random(Some(weather), seed, widest, false);
        edit_at_random(Some(weather), seed, widest, true);
    }
}

#[test]
fn so_is_one_that_floods_and_drains() {
    for (seed, widest) in [(12562, 4), (7, 12)] {
        edit_at_random(None, seed, widest, true);
    }
}

/// The share of each pocket that is under a height, by the voxel its cell
/// begins at.
fn flooded(pockets: &Pockets, top: impl Fn([usize; 3]) -> f64) -> Vec<(Node, f64)> {
    let side = pockets.side();
    let wet = nodes(pockets).filter_map(|node| {
        let corner = pockets.cell_place(node.cell).map(|along| along * side);
        let pocket = &pockets.pockets(node.cell)[usize::from(node.index)];
        let height = top(corner) - corner[1] as f64;
        let layers = pocket.by_layer[..side].iter().enumerate();
        let under = layers
            .map(|(layer, voxels)| (height - layer as f64).clamp(0.0, 1.0) * f64::from(*voxels));
        let under: f64 = under.sum();
        (under > 0.0).then(|| (node, under / f64::from(pocket.voxels)))
    });
    wet.collect()
}

/// A cellar 5 m by 3 m by 4 m under the ground, full of smoke, with a hole in
/// its ceiling or none, and a room over it, with a window if there is a hole.
fn cellar(hole: bool) -> (Smoke, Pockets) {
    let mut voxels = Voxels::filled([48, 64, 40], 1);
    voxels.fill([4, 4, 4], [44, 28, 36], AIR);
    voxels.fill([4, 32, 4], [44, 60, 36], AIR);
    if hole {
        voxels.fill([34, 28, 14], [42, 32, 22], AIR);
        voxels.fill([0, 40, 14], [4, 52, 26], AIR);
    }
    let pockets = Pockets::read(&voxels, 8);
    let mut smoke = Smoke::new(EDGE);
    let below = nodes(&pockets).filter(|node| {
        let pocket = &pockets.pockets(node.cell)[usize::from(node.index)];
        pocket.middle[1] < 28.0
    });
    let gives = below.map(|node| (node, [500.0, 1.0, 0.0, 0.0])).collect();
    smoke.give(&pockets, gives, Vec::new());
    (smoke, pockets)
}

/// Grams between two heights, by the readings.
fn between(smoke: &Smoke, pockets: &Pockets, low: usize, high: usize) -> f64 {
    smoke
        .readings()
        .room(pockets, [0, low, 0], [48, high, 40])
        .smoke
}

fn fastest(smoke: &Smoke) -> f64 {
    let speeds = smoke.transport.speed.iter();
    speeds.fold(0.0, |most, speed| most.max(speed.abs()))
}

/// Water comes up in it by a centimetre and a half in a tenth of a second, and
/// goes down again.
#[test]
fn a_cellar_that_floods_gives_up_its_smoke_by_the_hole_in_its_ceiling() {
    let (mut smoke, pockets) = cellar(true);
    let given = smoke.readings().smoke;
    let below = |smoke: &Smoke| between(smoke, &pockets, 0, 28);
    let mut most = 0.0_f64;
    let mut water = |smoke: &mut Smoke, turn: u32| {
        let top = 4.0 + 0.12 * f64::from(turn);
        smoke.set_water(&pockets, flooded(&pockets, |_| top).into_iter(), &[]);
        smoke.run(&pockets, STEP);
        most = most.max(fastest(smoke));
    };
    for turn in 0..260 {
        water(&mut smoke, turn);
    }
    check(&smoke, &pockets, "flooded");
    let over = between(&smoke, &pockets, 32, 64) + smoke.readings().accounts.smoke.vented;
    println!("{given:.1} g given, {over:.1} g over it or out");
    assert_eq!(below(&smoke), 0.0);
    assert!(over > 0.95 * given);
    // It is no way for what is over it, however long.
    smoke.run(&pockets, 20.0);
    assert_eq!(below(&smoke), 0.0);
    let over = between(&smoke, &pockets, 32, 64);
    for turn in (0..260).rev() {
        water(&mut smoke, turn);
    }
    check(&smoke, &pockets, "drained");
    println!("{:.1} g below of {over:.1} g, {most:.1} m/s", below(&smoke));
    assert!(below(&smoke) > 0.2 * over);
    assert!(most < 8.0);
}

/// Water stands half as high as a cell. What is under it holds no smoke, no
/// warmth and no draught, in a box, on a line and in a picture; what is over it
/// holds all there is.
#[test]
fn a_cell_half_under_water_has_its_smoke_over_it() {
    let (mut smoke, pockets) = cellar(true);
    for _ in 0..30 {
        smoke.set_water(&pockets, flooded(&pockets, |_| 12.0).into_iter(), &[]);
        smoke.run(&pockets, STEP);
    }
    let readings = smoke.readings();
    let room = |low, high| readings.room(&pockets, [4, low, 4], [44, high, 36]);
    assert_eq!(room(8, 12), Room::default());
    let (over, both) = (room(12, 16), room(8, 16));
    assert!(over.smoke > 0.0 && over.warmth > 0.0 && over.voxels == 40.0 * 4.0 * 32.0);
    assert!((over.smoke - both.smoke).abs() < 1e-9 * both.smoke);
    let along = |y| readings.along(&pockets, [8.0, y, 20.0], [40.0, y, 20.0]);
    assert!(along(11.5)[0] == 0.0 && along(12.5)[0] > 0.0);
    // The hole and the window leave the cellar's cells of whole air.
    for per in [1, 2, 4] {
        let drawn = readings
            .drawn(&pockets, per, crate::Shows::Smoke)
            .expect("smoke");
        let [wide, high, _] = drawn.cells;
        let mut sum = 0.0;
        for (at, value) in drawn.values.iter().enumerate() {
            let y = at / wide % high * per;
            assert!(y >= 12 || *value == [0.0; 4], "{per}, {y}: {value:?}");
            sum += f64::from(value[3]) * (per as f64 * EDGE).powi(3);
        }
        assert!(
            (sum - readings.smoke).abs() < 1e-3 * readings.smoke,
            "{sum}"
        );
    }
}

/// The surface is in the middle of a layer of voxels. A line under it meets no
/// smoke, and one over it in the same layer as much as one higher up.
#[test]
fn a_line_is_over_the_water_in_a_voxel_or_under_it() {
    let (mut smoke, pockets) = cellar(true);
    for _ in 0..30 {
        smoke.set_water(&pockets, flooded(&pockets, |_| 12.5).into_iter(), &[]);
        smoke.run(&pockets, STEP);
    }
    let readings = smoke.readings();
    let along = |y| readings.along(&pockets, [8.0, y, 20.0], [40.0, y, 20.0])[0];
    assert_eq!(along(12.25), 0.0);
    assert!(along(12.75) > 0.0);
    assert_eq!(along(12.75), along(14.0));
    // Straight up through the surface: what is over it alone.
    let up = |from, to| readings.along(&pockets, [20.0, from, 20.0], [20.0, to, 20.0])[0];
    assert_eq!(up(9.0, 12.5), 0.0);
    assert!((up(10.0, 15.0) - up(12.5, 15.0)).abs() < 1e-9);
}

/// It has nowhere to go, and is there again when the water went.
#[test]
fn a_sealed_room_that_floods_and_drains_has_the_smoke_it_had() {
    let (mut smoke, pockets) = cellar(false);
    let given = smoke.readings().smoke;
    let mut most = 0.0_f64;
    let mut hottest = 0.0_f32;
    for turn in 0..700 {
        let turn = if turn < 350 { turn } else { 699 - turn };
        let top = 4.0 + 0.12 * f64::from(turn);
        smoke.set_water(&pockets, flooded(&pockets, |_| top).into_iter(), &[]);
        smoke.run(&pockets, STEP);
        most = most.max(fastest(&smoke));
        let room = smoke.readings().room(&pockets, [0; 3], [48, 28, 40]);
        hottest = hottest.max(room.warmest);
        if turn == 349 {
            assert_eq!(room.smoke, 0.0);
        }
    }
    check(&smoke, &pockets, "drained");
    let below = between(&smoke, &pockets, 0, 28);
    println!("{given:.2} g given, {below:.2} g after, {most:.1} m/s, {hottest:.1} K");
    assert!((below - given).abs() < 1e-3 * given);
    assert!(most < 8.0);
    assert!(hottest < 10.0);
    smoke.set_half_life(Some(5.0));
    smoke.run(&pockets, 200.0);
    assert!(smoke.rests(&pockets));
}

/// Single voxels burn out of the walls of a hot room: small pockets that open
/// with a rush, and are pressed until there is less than no air in them.
#[test]
fn small_pockets_by_a_fire_hold_no_less_than_nothing() {
    let mut voxels = Voxels::filled([40, 48, 48], AIR);
    voxels.fill([0, 0, 0], [40, 3, 48], 1);
    voxels.fill([5, 3, 6], [35, 43, 44], 2);
    voxels.fill([7, 3, 8], [33, 21, 42], AIR);
    voxels.fill([7, 23, 8], [33, 41, 42], AIR);
    voxels.fill([5, 8, 20], [7, 16, 28], AIR);
    let mut pockets = Pockets::read(&voxels, 8);
    let mut smoke = Smoke::new(EDGE);
    let mut dice = Dice(1);
    let mut least = 0.0_f64;
    for _ in 0..100 {
        let mut fires = Vec::new();
        for _ in 0..30 {
            let at = [dice.below(30) + 5, dice.below(18) + 3, dice.below(28) + 10];
            if let Some(node) = pockets.pocket_at(at) {
                fires.push((node, [1.0e4, 0.4, 1.0e4, 50.0]));
            }
        }
        smoke.give(&pockets, fires, Vec::new());
        let was = pockets.clone();
        let mut touched = Vec::new();
        for _ in 0..40 {
            let at = [dice.below(32) + 5, dice.below(20) + 1, dice.below(30) + 10];
            if voxels.set(at, AIR) {
                touched.extend(pockets.cells_of(at, at.map(|along| along + 1)));
            }
        }
        let change = pockets.edit(&voxels, touched);
        smoke.edit(&was, &pockets, &change);
        smoke.run(&pockets, 0.1);
        for (air, held) in smoke.network.air.iter().zip(&smoke.transport.air) {
            least = least.min(held / air.volume);
        }
    }
    let held = smoke.readings();
    let left = held.accounts.heat.added - held.accounts.heat.vented - held.accounts.heat.removed;
    println!("{:.1} % of a pocket's air short at most", -100.0 * least);
    println!("{:.4e} J held of {left:.4e}", held.heat);
    assert!((held.heat - left).abs() < 1e-6 * left);
    assert!(least > -0.2);
    assert!(smoke.transport.heat.iter().all(|heat| *heat > -1.0));
}
