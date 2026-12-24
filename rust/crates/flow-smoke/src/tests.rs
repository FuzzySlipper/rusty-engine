//! What a place keeps over an edit, held against what is found anew.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use voxel_pockets::{Node, Pockets, Voxels, AIR};

use crate::{
    asleep::Body,
    network::{State, DUCT, OUTSIDE},
    wind::Outdoors,
    Smoke, Weather,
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
        assert_eq!(
            network.around[network.at(*air as usize)],
            links[..],
            "{seen}"
        );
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
        assert_eq!(has, wakes || leads_out, "{seen}: {opening:?}");
    }
    for skin in network.skins.iter().filter(|skin| skin.area > 0.0) {
        assert_eq!(skin.air, slot(skin.pocket), "{seen}");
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
fn edit_at_random(weather: Option<Weather>, seed: u32, widest: usize) {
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
                fires.push((node, [4.0e3, 0.4, 4.0e3]));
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
        check(&smoke, &pockets, &format!("edit {turn}"));
        smoke.run(&pockets, 0.1 * (1 + dice.below(6)) as f64);
        check(&smoke, &pockets, &format!("after edit {turn}"));
    }
    println!("{} cells awake at the end", smoke.awake.iter().count());
}

#[test]
fn a_place_edited_at_random_is_the_place_found_anew() {
    for (seed, widest) in [(12528, 4), (7, 12)] {
        edit_at_random(None, seed, widest);
    }
}

#[test]
fn so_is_one_with_weather_about_it() {
    let weather = Weather {
        wind: [4.0, 1.5],
        warmth: 8.0,
    };
    for (seed, widest) in [(12528, 4), (7, 12)] {
        edit_at_random(Some(weather), seed, widest);
    }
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
                fires.push((node, [1.0e4, 0.4, 1.0e4]));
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
