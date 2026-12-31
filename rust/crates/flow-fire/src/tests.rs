//! What a fire does, on small ground. Each stands for a case of the chemistry
//! kernel this was ported from, or for a number the books give.

use std::sync::Arc;

use super::*;
use crate::cells::which;

const STONE: u8 = 1;
const GRASS: u8 = 2;
const TIMBER: u8 = 3;
const ASH: u8 = 4;
const OIL: u8 = 5;
const CHAR: u8 = 6;
const GLASS: u8 = 7;

fn grass() -> Matter {
    Matter {
        ignites: 300.0,
        skin: 110.0,
        sheds: 40.0,
        power: 350_000.0,
        seconds: 14.0,
        grows: 1.0,
        sustains: 1.2,
        creeps: 0.02,
        smoke: 5e-6,
        holds: 0.6,
        chars: None,
        remains: Remains::Kind(ASH),
        breaks: false,
    }
}

fn timber() -> Matter {
    Matter {
        ignites: 330.0,
        skin: 2_500.0,
        sheds: 10.0,
        power: 200_000.0,
        seconds: 120.0,
        grows: 8.0,
        sustains: 0.1,
        creeps: 0.0,
        smoke: 1.5e-6,
        holds: 1.0,
        chars: Some(CHAR),
        remains: Remains::Air,
        breaks: false,
    }
}

fn oil() -> Matter {
    Matter {
        ignites: 180.0,
        skin: 200.0,
        sheds: 10.0,
        power: 900_000.0,
        seconds: 40.0,
        grows: 1.0,
        sustains: 3.0,
        creeps: 0.1,
        smoke: 2e-5,
        holds: 0.0,
        chars: None,
        remains: Remains::Air,
        breaks: false,
    }
}

fn glass() -> Matter {
    Matter {
        ignites: 120.0,
        skin: 9_000.0,
        sheds: 20.0,
        breaks: true,
        ..Matter {
            power: 0.0,
            ..timber()
        }
    }
}

/// The airs of a chunk by those of its cells.
fn airs(air: &impl Fn(Cell) -> Air, chunk: Cell) -> Airs {
    let mut airs: Vec<Air> = Vec::new();
    let of = std::array::from_fn(|index| {
        let air = air(cell_of(chunk, index));
        let known = airs.iter().position(|known| *known == air);
        known.unwrap_or_else(|| {
            airs.push(air);
            airs.len() - 1
        }) as u16
    });
    Airs {
        of: Arc::new(of),
        airs,
    }
}

/// A step looks only where the rows of a chunk say something may be.
fn nothing_is_where_no_row_says(fire: &Fire) {
    for slot in fire.chunks.slots() {
        let plot = fire.chunks.get(slot);
        assert_eq!(plot.solid, rows(&plot.kinds, |kind| kind != 0));
        let Some(hot) = &plot.hot else { continue };
        let Hot {
            warm, gain, creep, ..
        } = &**hot;
        let of = [
            (&hot.stirred, vec![warm, gain, creep, &hot.fire]),
            (&hot.burning, vec![&hot.fire]),
        ];
        for (row, flame) in hot.flames.iter().enumerate() {
            let some = which(&flame.joules, |joules| joules != 0.0);
            assert_eq!((some | hot.came[row]) & !hot.flaming[row], 0);
        }
        for (says, all) in of {
            for some in all {
                let some = rows(some, |some| some != 0.0);
                assert!((0..some.len()).all(|row| some[row] & !says[row] == 0));
            }
        }
    }
}

/// A fire with its ground: cells by a rule, handed over as it asks.
struct World<G: Fn(Cell) -> u8> {
    fire: Fire,
    wind: [f32; 3],
    ground: G,
    log: Vec<(u64, Change)>,
}

impl<G: Fn(Cell) -> u8> World<G> {
    fn new(edge: f64, seed: u64, ground: G) -> Self {
        let mut fire = Fire::new(edge, seed);
        fire.set_matter(GRASS, Some(grass()));
        fire.set_matter(TIMBER, Some(timber()));
        fire.set_matter(
            CHAR,
            Some(Matter {
                chars: None,
                ..timber()
            }),
        );
        fire.set_matter(OIL, Some(oil()));
        fire.set_matter(GLASS, Some(glass()));
        Self {
            fire,
            wind: [0.0; 3],
            ground,
            log: Vec::new(),
        }
    }

    fn run(&mut self, seconds: f64) {
        let air = Air {
            wind: self.wind,
            ..Air::OUTSIDE
        };
        self.run_in(seconds, &|_| air);
    }

    fn run_in(&mut self, seconds: f64, air: &impl Fn(Cell) -> Air) {
        for _ in 0..(seconds / STEP).round() as u32 {
            let wants: Vec<Cell> = self.fire.wants().collect();
            for chunk in wants {
                let mut ground = Ground::air();
                for index in 0..CELLS {
                    ground.kinds[index] = (self.ground)(cell_of(chunk, index));
                }
                self.fire.ground(chunk, ground);
            }
            self.fire.run(STEP, &mut |chunk| airs(air, chunk));
            if self.fire.steps.is_multiple_of(16) {
                nothing_is_where_no_row_says(&self.fire);
            }
            if self.fire.rests() {
                break;
            }
            self.fire.take_given();
            let step = self.fire.steps;
            self.log.extend(
                self.fire
                    .take_changes()
                    .into_iter()
                    .map(|change| (step, change)),
            );
        }
    }

    fn count(&self, what: What) -> usize {
        self.log
            .iter()
            .filter(|(_, change)| change.what == what)
            .count()
    }

    /// Holds a torch to a cell for some seconds.
    fn light(&mut self, cells: &[Cell], watts: f32, seconds: f64) {
        for (id, cell) in cells.iter().enumerate() {
            let at = cell.map(|along| along as f32 + 0.5);
            self.fire.set_torch(id as u64, Some(Torch { at, watts }));
        }
        self.run(seconds);
        for id in 0..cells.len() as u64 {
            self.fire.set_torch(id, None);
        }
    }
}

/// Flat ground of a metre's cells: grass, but for what `other` says.
fn meadow(other: impl Fn(i32, i32) -> Option<u8>) -> impl Fn(Cell) -> u8 {
    move |[x, y, z]| match y {
        0 => other(x, z).unwrap_or(GRASS),
        ..0 => STONE,
        _ => 0,
    }
}

#[test]
fn a_fire_crosses_grass_and_stops_at_a_stone_path() {
    let path = meadow(|x, z| match (x, z) {
        (12..=14, _) => Some(STONE),
        (-4..30, -4..=4) => None,
        _ => Some(STONE),
    });
    let mut world = World::new(1.0, 7, path);
    world.light(&[[0, 1, 0]], 400_000.0, 8.0);
    world.run(1200.0);
    let burnt = |x: i32| {
        (-4..=4)
            .filter(|z| world.fire.kind([x, 0, *z]) == Some([ASH, 0]))
            .count()
    };
    let row: Vec<usize> = (-4..30).map(burnt).collect();
    println!("{row:?}");
    assert!(row[..16].iter().all(|count| *count == 9));
    assert_eq!(world.count(What::Caught), world.count(What::Burnt));
    assert_eq!((15..30).map(burnt).sum::<usize>(), 0);
    assert!(world.fire.rests());
}

#[test]
fn the_same_seed_gives_the_same_fire() {
    let story = |seed| {
        let mut world = World::new(1.0, seed, meadow(|_, _| None));
        world.wind = [2.0, 0.0, 1.0];
        world.light(&[[0, 1, 0]], 400_000.0, 8.0);
        world.run(20.0);
        world.log
    };
    assert_eq!(story(3), story(3));
    assert_ne!(story(3), story(4));
}

#[test]
fn a_fire_is_the_same_by_one_thread_and_by_several() {
    let story = |helpers| {
        // Grass, and sheds of oily timber on it.
        let mut world = World::new(0.25, 11, |[x, y, z]: Cell| {
            let wall = x.rem_euclid(16) == 0 || z.rem_euclid(16) == 0;
            match y {
                ..0 => STONE,
                0 => GRASS,
                1..=12 if wall && x.rem_euclid(5) == 0 => OIL,
                1..=12 if wall => TIMBER,
                _ => 0,
            }
        });
        world.fire.most_helpers = helpers;
        world.fire.set_rain(0.0005);
        world.wind = [3.0, 0.0, 1.0];
        let lit: Vec<Cell> = (-2..=2)
            .flat_map(|x| (-2..=2).map(move |z| [x * 16 + 3, 1, z * 16 + 1]))
            .collect();
        world.light(&lit, 400_000.0, 8.0);
        world.run(12.0);
        assert!(world.fire.chunks.slots().len() > 8 * step::CHUNKS_A_THREAD);
        let looks: Vec<_> = (world.fire.looks())
            .flat_map(|look| (0..CELLS).map(move |index| look.at(index).map(f32::to_bits)))
            .collect();
        (world.log, looks, format!("{:?}", world.fire.account))
    };
    let alone = story(0);
    assert!(alone.0.len() > 1000);
    for helpers in [1, 3] {
        assert!(alone == story(helpers), "by {helpers} helpers");
    }
}

/// Small flames in the gaps between bales and crates, on three lofts: numbers
/// from pair b81924fe4b1e. A faster step that lets go of what such flames live
/// by, as one did, burns the same in the open and 24 here where 63 are to.
#[test]
fn a_fire_between_crates_spreads_as_wide_as_it_did() {
    let boards = Matter {
        skin: 1_700.0,
        seconds: 60.0,
        grows: 4.0,
        sustains: 1.0,
        ..timber()
    };
    let straw = Matter {
        ignites: 280.0,
        skin: 400.0,
        sheds: 25.0,
        power: 300_000.0,
        seconds: 50.0,
        grows: 3.0,
        sustains: 1.2,
        creeps: 0.002,
        holds: 2.0,
        ..timber()
    };
    let air = Air {
        wind: [1.5, 0.0, 0.0],
        warmth: 150.0,
        fresh: 0.8,
        ..Air::OUTSIDE
    };
    for (gap, caught) in [(1, 130), (2, 63), (3, 17)] {
        let [long, deep] = [5 + gap, 4 + gap];
        let mut world = World::new(0.125, 7, move |[x, y, z]: Cell| {
            let inside = (0..36).contains(&x) && (0..32).contains(&z) && y < 24;
            let stands = x % long < 5 && z % deep < 4 && y % 8 < 5;
            match y {
                ..0 => STONE,
                _ if inside && y % 8 == 7 => TIMBER,
                // Straw, for which oil's kind stands in.
                _ if inside && stands && (x / long + z / deep) % 2 == 0 => OIL,
                _ if inside && stands => TIMBER,
                _ => 0,
            }
        });
        let charred = Matter {
            chars: None,
            ..boards
        };
        world.fire.set_matter(OIL, Some(straw));
        world.fire.set_matter(TIMBER, Some(boards));
        world.fire.set_matter(CHAR, Some(charred));
        let at = [2 * long + 5, 3, 2 * deep + 2].map(|along| along as f32 + 0.5);
        let watts = 60_000.0;
        world.fire.set_torch(0, Some(Torch { at, watts }));
        world.run_in(6.0, &|_| air);
        world.fire.set_torch(0, None);
        world.run_in(48.0, &|_| air);
        let now = world.count(What::Caught);
        // Room for sums that round otherwise.
        let as_it_did = now.abs_diff(caught) <= caught / 10 + 1;
        assert!(as_it_did, "{gap} apart: {now} caught, {caught} did");
    }
}

/// Metres a second that a fire's front goes at down the wind, between two
/// rows of cells, or nothing if it never gets there.
fn front(wind: f32, wet: f32, rows: [i32; 2]) -> f32 {
    let mut world = World::new(1.0, 5, meadow(|_, z| (z.abs() > 6).then_some(STONE)));
    world.wind = [wind, 0.0, 0.0];
    if wet > 0.0 {
        world.fire.set_rain(wet / STEP as f32);
        world.fire.run(STEP, &mut |_| Airs::same(Air::OUTSIDE));
        world.fire.set_rain(0.0);
    }
    let line: Vec<Cell> = (-6..=6).map(|z| [0, 1, z]).collect();
    world.light(&line, 400_000.0, 8.0);
    // Half of a row burns or has burnt.
    let reached = |world: &World<_>, row: i32| {
        let caught = |z: &i32| {
            let cell = [row, 0, *z];
            world.fire.burning(cell) || world.fire.kind(cell) == Some([ASH, 0])
        };
        (-6..=6).filter(caught).count() > 6
    };
    let (mut time, mut near) = (0.0, None);
    while time < 200.0 && !world.fire.rests() {
        world.run(0.5);
        time += 0.5;
        if near.is_none() && reached(&world, rows[0]) {
            near = Some(time);
        }
        if let (Some(near), true) = (near, reached(&world, rows[1])) {
            return (rows[1] - rows[0]) as f32 / (time - near) as f32;
        }
    }
    0.0
}

fn fronts(cases: &[(f32, f32)], rows: [i32; 2]) -> Vec<f32> {
    std::thread::scope(|scope| {
        let runs: Vec<_> = (cases.iter().copied())
            .map(|(wind, wet)| scope.spawn(move || front(wind, wet, rows)))
            .collect();
        (runs.into_iter())
            .map(|run| run.join().expect("a front"))
            .collect()
    })
}

/// Rothermel's model gives short dry grass 0.02 m/s in still air, 0.1, 0.36,
/// 1.4 and some 3 in winds of 1, 2, 4 and 8 m/s at the height of the flames.
#[test]
fn a_front_in_grass_goes_as_fast_as_the_books_say() {
    let (slow, fast) = std::thread::scope(|scope| {
        let fast = scope.spawn(|| fronts(&[(2.0, 0.0), (4.0, 0.0), (8.0, 0.0)], [8, 38]));
        (
            fronts(&[(0.0, 0.0), (1.0, 0.0)], [2, 4]),
            fast.join().expect("fronts"),
        )
    });
    println!("wind 0 1: {slow:.3?}, 2 4 8: {fast:.3?}");
    let books = [0.02, 0.1, 0.36, 1.4, 3.0];
    for (speed, book) in slow.iter().chain(&fast).zip(books) {
        assert!(
            (book / 2.0..book * 2.0).contains(speed),
            "{speed} for {book}"
        );
    }
}

#[test]
fn damp_grass_slows_a_front_and_wet_grass_stops_it() {
    let speeds = fronts(&[(4.0, 0.0), (4.0, 0.03), (4.0, 0.2)], [8, 28]);
    println!("dry, damp, wet: {speeds:.3?}");
    assert!(speeds[0] > speeds[1] && speeds[1] > 0.0 && speeds[2] == 0.0);
}

/// A shed of timber on stone, 3 m a side on cells of an eighth of a metre, one
/// cell thick, with a doorway in its wall towards x.
fn shed([x, y, z]: Cell) -> u8 {
    let edge = |along: i32| along == 0 || along == 23;
    let inside = (0..24).contains(&x) && (0..24).contains(&z);
    let door = x == 23 && (8..15).contains(&z) && y < 16;
    match y {
        ..0 => STONE,
        0..18 if inside && (edge(x) || edge(z)) && !door => TIMBER,
        18 if inside => TIMBER,
        _ => 0,
    }
}

#[test]
fn a_fire_in_a_corner_climbs_the_wall_and_opens_the_roof() {
    let mut world = World::new(0.125, 2, shed);
    world.light(&[[1, 0, 1], [2, 0, 1], [1, 0, 2]], 15_000.0, 60.0);
    let first = |world: &World<_>, holds: &dyn Fn(Cell) -> bool| {
        (world.log.iter())
            .find(|(_, change)| change.what == What::Caught && holds(change.cell))
            .map(|(step, _)| *step as f64 * STEP)
    };
    world.run(240.0);
    let foot = first(&world, &|[_, y, _]| y < 3);
    let top = first(&world, &|[_, y, _]| y == 18);
    let burnt = |holds: &dyn Fn(Cell) -> bool| {
        let gone = |(_, change): &&(u64, Change)| change.what == What::Burnt && holds(change.cell);
        world.log.iter().filter(gone).count()
    };
    println!("foot {foot:?}, roof {top:?}");
    println!(
        "gone: {} of the roof, {} of all; charred {}; awake {}",
        burnt(&|[_, y, _]| y == 18),
        burnt(&|_| true),
        world.count(What::Charred),
        world.fire.awake(),
    );
    assert!(foot < top);
    assert!(burnt(&|[_, y, _]| y == 18) > 10);
}

/// One log in the open goes out when the torch is gone; four that face each
/// other keep each other going.
#[test]
fn a_log_alone_goes_out_and_a_stack_burns_on() {
    let left = |stack: bool| {
        let mut world = World::new(0.125, 9, move |[x, y, z]| {
            let logs = |along: i32| matches!(along, 0 | 1 | 3 | 4);
            let more = stack && logs(y) && logs(z);
            let ends = stack && y == 2 && z < 5 && !(2..=9).contains(&x);
            match ((0..12).contains(&x) && y >= 0 && z >= 0, y) {
                (_, ..0) => STONE,
                (true, _) if (y < 2 && z < 2) || more || ends => TIMBER,
                _ => 0,
            }
        });
        // Heavy timber, that would not be burnt out before it goes out.
        for (kind, chars) in [(TIMBER, Some(CHAR)), (CHAR, None)] {
            let heavy = Matter {
                seconds: 400.0,
                chars,
                ..timber()
            };
            world.fire.set_matter(kind, Some(heavy));
        }
        world.light(&[[5, 0, 2], [6, 0, 2], [7, 0, 2]], 12_000.0, 40.0);
        world.run(150.0);
        let burning = world.fire.all_burning().count();
        (burning, world.count(What::Burnt), world.count(What::Caught))
    };
    let (alone, stack) = std::thread::scope(|scope| {
        let stack = scope.spawn(|| left(true));
        (left(false), stack.join().expect("a stack"))
    });
    println!("burning, burnt, caught: alone {alone:?}, stack {stack:?}");
    assert_eq!(alone.0, 0);
    assert!(stack.0 + stack.1 > 20);
}

#[test]
fn a_splash_puts_a_fire_out_and_wet_ground_does_not_catch() {
    let mut world = World::new(
        1.0,
        1,
        meadow(|x, z| (x.abs() > 6 || z.abs() > 6).then_some(STONE)),
    );
    world.light(&[[0, 1, 0]], 400_000.0, 8.0);
    assert!(!world.fire.all_burning().next().is_none());
    world.fire.wet([-7, 0, -7], [8, 3, 8], 0.5);
    world.run(5.0);
    assert_eq!(world.fire.all_burning().count(), 0);
    let green = |world: &World<_>| {
        (-6..=6)
            .filter(|x| world.fire.kind([*x, 0, 6]) == Some([GRASS, 0]))
            .count()
    };
    assert_eq!(green(&world), 13);
    world.light(&[[5, 1, 5]], 400_000.0, 5.0);
    world.run(5.0);
    assert_eq!(world.fire.all_burning().count(), 0);
}

#[test]
fn an_oil_trail_carries_fire_over_stone() {
    let mut world = World::new(0.125, 1, |[_, y, _]| if y < 0 { STONE } else { 0 });
    world.fire.cover([0, -1, 0], [40, 0, 2], OIL, 1.0);
    world.light(&[[0, 0, 0]], 5_000.0, 8.0);
    world.run(100.0);
    let bared = world.count(What::Bared);
    println!("{bared} of 80 cells of oil burnt");
    assert_eq!(bared, 80);
    assert!(world.fire.rests());
    assert_eq!(world.fire.kind([20, -1, 1]), Some([STONE, 0]));
}

/// Under a layer of hot smoke everything it hangs over goes up at once, and
/// what stands below it does not.
#[test]
fn hot_smoke_sets_a_whole_ceiling_alight() {
    let mut world = World::new(0.125, 2, shed);
    let layer = |[_, y, _]: Cell| match y {
        9.. => Air {
            warmth: 600.0,
            smoke: 2.0,
            ..Air::OUTSIDE
        },
        _ => Air::OUTSIDE,
    };
    // Something has to happen in a chunk for it to be looked at.
    world.fire.set_torch(
        1,
        Some(Torch {
            at: [12.5, 16.5, 12.5],
            watts: 20_000.0,
        }),
    );
    world.run_in(30.0, &layer);
    let burning: Vec<Burning> = world.fire.all_burning().collect();
    let roof = burning.iter().filter(|fire| fire.cell[1] == 18).count();
    let low = burning.iter().filter(|fire| fire.cell[1] < 8).count();
    println!("{roof} of 576 of the roof, {low} low");
    assert!(roof > 400 && low < 40);
}

/// A pane between a hot room and the cool outside falls out in pieces, one
/// after another, and one that is only warm stays.
#[test]
fn glass_falls_out_in_pieces_where_it_is_hot() {
    let window = |[x, y, z]: Cell| match (x, y, z) {
        (0, 1..15, 1..15) => GLASS,
        (0, ..) => STONE,
        _ => 0,
    };
    let broken = |warmth: f32, seconds: f64| {
        let mut world = World::new(0.125, 2, window);
        let room = |[x, ..]: Cell| match x {
            1.. => Air {
                warmth,
                smoke: 1.0,
                ..Air::OUTSIDE
            },
            _ => Air::OUTSIDE,
        };
        let torch = Torch {
            at: [8.5, 8.5, 8.5],
            watts: 100.0,
        };
        world.fire.set_torch(1, Some(torch));
        world.run_in(seconds, &room);
        world.log
    };
    assert!(broken(60.0, 60.0).is_empty());
    let log = broken(500.0, 150.0);
    assert!(log.iter().all(|(_, change)| change.what == What::Broke));
    let mut pieces: BTreeMap<u64, usize> = BTreeMap::new();
    for (step, _) in &log {
        *pieces.entry(*step).or_default() += 1;
    }
    println!("{} of 196 cells broke: {pieces:?}", log.len());
    assert_eq!(log.len(), 196);
    assert!(pieces.len() > 8 && *pieces.values().max().unwrap() < 60);
    let (first, last) = (pieces.keys().next(), pieces.keys().last());
    assert!(last.unwrap() - first.unwrap() > 30);
}

/// A torch heats a few hundredths of a square metre of a field, and that is
/// enough; not where the grass is wet.
#[test]
fn a_torch_lights_dry_grass_and_not_wet() {
    let caught = |water: f32| {
        let mut world = World::new(1.0, 2, meadow(|_, _| None));
        world.fire.wet([-3, 0, -3], [4, 1, 4], water);
        world.wind = [1.5, 0.0, 0.0];
        world.light(&[[0, 1, 0]], 3_000.0, 4.0);
        world.run(41.0);
        world.count(What::Caught)
    };
    let caught = [caught(0.0), caught(0.3)];
    println!("{caught:?} caught");
    assert!(caught[0] > 1 && caught[1] == 0);
}

#[test]
fn a_fire_with_no_air_goes_out() {
    let mut world = World::new(0.125, 2, shed);
    world.light(&[[1, 0, 1]], 20_000.0, 30.0);
    assert!(world.fire.all_burning().count() > 5);
    let used = Air {
        fresh: 0.0,
        ..Air::OUTSIDE
    };
    world.run_in(25.0, &|_| used);
    assert_eq!(world.fire.all_burning().count(), 0);
}

/// What burning released is in what it went to, water that was thrown on it
/// among that, and that goes off as steam.
#[test]
fn the_heat_adds_up() {
    let mut world = World::new(0.125, 2, shed);
    let adds_up = |world: &World<_>| {
        let all = world.fire.account();
        let went = [all.to_air, all.to_solids, all.to_skins, all.away];
        let went = went.iter().sum::<f64>() + all.to_water + world.fire.in_flames();
        println!("{all:?}");
        let released = all.released;
        assert!((went / released - 1.0).abs() < 1e-3, "{went} of {released}");
        all
    };
    world.light(&[[1, 0, 1]], 20_000.0, 40.0);
    assert_eq!(adds_up(&world).steam, 0.0);
    let hot = Air {
        warmth: 300.0,
        ..Air::OUTSIDE
    };
    world.fire.wet([0, 0, 0], [8, 4, 8], 0.4);
    world.run_in(STEP, &|_| hot);
    assert!(world.fire.steaming().count() > 0);
    world.run_in(2.0, &|_| hot);
    let all = adds_up(&world);
    // As much as can dry of 0.4 kg on each square metre there is.
    assert!(all.to_water > 1e4 && all.steam > 20.0 && all.steam < 400.0 * 6.0);
}

/// Ground that has not heard of a burnt cell yet does not bring it back, and
/// an edit does.
#[test]
fn ground_given_again_changes_only_what_was_edited() {
    let mut world = World::new(1.0, 1, meadow(|_, _| None));
    world.light(&[[3, 1, 3]], 400_000.0, 25.0);
    assert_eq!(world.fire.kind([3, 0, 3]), Some([ASH, 0]));
    let mut ground = Ground::air();
    for index in 0..CELLS {
        ground.kinds[index] = (world.ground)(cell_of([0, 0, 0], index));
    }
    world.fire.ground([0, 0, 0], ground.clone());
    assert_eq!(world.fire.kind([3, 0, 3]), Some([ASH, 0]));
    ground.kinds[cells::index_of([3, 0, 3])] = STONE;
    world.fire.ground([0, 0, 0], ground);
    assert_eq!(world.fire.kind([3, 0, 3]), Some([STONE, 0]));
}

/// A minute of a torch in a corner of boards 3 m high, and fire is at the top,
/// however many cells the boards are of.
#[test]
fn a_corner_burns_to_the_top_in_coarse_cells_and_fine() {
    let top = |edge: f64| {
        let high = (3.0 / edge) as i32;
        let mut world = World::new(edge, 7, move |[x, y, z]| match (x, y, z) {
            (_, ..0, _) => STONE,
            (-1, _, 0..=12) | (0..=12, _, -1) if y < high => TIMBER,
            _ if y == high => STONE,
            _ => 0,
        });
        let watts = 90_000.0 * (edge / 0.25).powi(2) as f32;
        world.light(&[[0, 0, 0]], watts, 60.0);
        let burning: Vec<Burning> = world.fire.all_burning().collect();
        let highest = burning.iter().map(|fire| fire.cell[1]).max();
        highest.map_or(0.0, |cell| (cell + 1) as f64 * edge)
    };
    let tops = std::thread::scope(|scope| {
        [0.25, 0.125]
            .map(|edge| scope.spawn(move || top(edge)))
            .map(|top| top.join().unwrap())
    });
    println!("up to {tops:?} m");
    assert!(tops.iter().all(|top| *top > 2.6), "{tops:?}");
}

/// A gust lays a fire that burns high, which comes back, and puts out one that
/// has only begun.
#[test]
fn a_gust_puts_out_what_has_just_caught_and_only_lays_what_burns_high() {
    let field = || meadow(|x, z| (!(0..6).contains(&x) || z != 0).then_some(STONE));
    let row: Vec<Cell> = (0..6).map(|x| [x, 0, 0]).collect();
    let after = |burns: f64| {
        let mut world = World::new(1.0, 7, field());
        let over: Vec<Cell> = row.iter().map(|cell| beside(*cell, UP)).collect();
        world.light(&over, 400_000.0, burns);
        let lit = row.iter().filter(|cell| world.fire.burning(**cell)).count();
        assert!(lit > 0, "nothing caught");
        world.fire.gust(row.iter().map(|cell| (*cell, 25.0)));
        world.run(3.0);
        let still = row.iter().filter(|cell| world.fire.burning(**cell)).count();
        (lit, still)
    };
    let mut young = 0.0;
    while {
        young += STEP;
        let mut world = World::new(1.0, 7, field());
        let over: Vec<Cell> = row.iter().map(|cell| beside(*cell, UP)).collect();
        world.light(&over, 400_000.0, young);
        !row.iter().any(|cell| world.fire.burning(*cell))
    } {}
    assert_eq!(after(young).1, 0);
    let (lit, still) = after(young + 3.0);
    assert!(still >= lit, "{still} of {lit}");
}

/// A roof that goes lets the rain in from then on, and one that comes keeps
/// off what falls after it, whether or not anything happens there.
#[test]
fn rain_falls_past_a_roof_only_while_it_is_not_there() {
    let wet = |awake: bool, roofs: [u16; 2]| {
        let mut world = World::new(1.0, 1, meadow(|_, _| None));
        let torch = Torch {
            at: [8.5, 5.5, 8.5],
            watts: 1.0,
        };
        let mut ground = Ground::air();
        for index in 0..CELLS {
            ground.kinds[index] = (world.ground)(cell_of([0, 0, 0], index));
        }
        world.fire.ground([0, 0, 0], ground);
        world.fire.set_rain(0.01);
        for roof in roofs {
            world.fire.roof([0, 0, 0], [roof; SIDE]);
            for _ in 0..100 {
                if awake {
                    world.fire.set_torch(1, Some(torch));
                }
                world.fire.run(STEP, &mut |_| Airs::same(Air::OUTSIDE));
            }
        }
        let slot = world.fire.chunks.slot([0, 0, 0]).expect("known");
        world.fire.catch_up(slot);
        world.fire.chunks.get(slot).wet[index_of([3, 0, 3])]
    };
    for awake in [false, true] {
        let wet = |roofs| wet(awake, roofs);
        assert!(wet([u16::MAX; 2]) < 1e-4);
        for half in [wet([u16::MAX, 0]), wet([0, u16::MAX])] {
            assert!((half - 0.1).abs() < 0.01, "{half}");
        }
        assert!((wet([0; 2]) - 0.2).abs() < 0.01);
    }
}

/// Standing as a scene's cells do, with its first cell at `corner`.
fn upright(corner: [f64; 3]) -> Stance {
    Stance {
        corner,
        axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    }
}

/// Turned by an angle round z.
fn leaning(corner: [f64; 3], turn: f64) -> Stance {
    let (sin, cos) = turn.sin_cos();
    Stance {
        corner,
        axes: [[cos, sin, 0.0], [-sin, cos, 0.0], [0.0, 0.0, 1.0]],
    }
}

fn of_body(log: &[(u64, Change)], id: u64, what: What) -> Vec<[u32; 3]> {
    let all = log.iter().filter(|(_, change)| change.what == what);
    all.filter_map(|(_, change)| change.body.filter(|(body, _)| *body == id))
        .map(|(_, own)| own)
        .collect()
}

/// A post that leans is no part of the ground, and chars and burns away over
/// the torch at its foot as a wall does. Each of its cells does so once.
#[test]
fn a_leaning_body_chars_and_burns_away() {
    let mut world = World::new(0.125, 3, |[_, y, _]| if y < 0 { STONE } else { 0 });
    let size = [3, 14, 3];
    let count = size.iter().product::<u32>() as usize;
    world
        .fire
        .set_body(9, size, vec![TIMBER; count], Origin::New);
    world.fire.stand(9, leaning([4.0, 0.4, 4.0], 0.35));
    world.light(&[[3, 0, 5], [4, 0, 3], [6, 0, 5]], 30_000.0, 100.0);
    world.run(120.0);
    let [charred, burnt] = [What::Charred, What::Burnt].map(|what| of_body(&world.log, 9, what));
    println!(
        "{} charred, {} burnt of {count}",
        charred.len(),
        burnt.len()
    );
    assert!(burnt.len() > count / 2 && charred.len() >= burnt.len());
    for mut cells in [charred, burnt] {
        cells.sort_unstable();
        assert!(cells.windows(2).all(|pair| pair[0] != pair[1]));
        assert!(cells.iter().any(|own| own[1] > 6) && cells.iter().any(|own| own[1] < 3));
    }
    // It was never in the ground, and leaves no trace there.
    assert!(world.log.iter().all(|(_, change)| change.body.is_some()));
    world.fire.remove_body(9);
    let kinds = (0..14).flat_map(|y| (0..12).map(move |x| [x, y, 5]));
    assert!(kinds
        .into_iter()
        .all(|cell| world.fire.kind(cell) == Some([0, 0])));
}

/// Of two posts over the same fire the one with a quarter of the wood in each
/// of its cells is burnt far sooner.
#[test]
fn what_is_thin_burns_out_sooner() {
    let burnt = |filled: f32| {
        let mut world = World::new(0.125, 3, |[_, y, _]| if y < 0 { STONE } else { 0 });
        let size = [3, 14, 3];
        let count = size.iter().product::<u32>() as usize;
        (world.fire).set_body(9, size, vec![TIMBER; count], Origin::New);
        world.fire.fill_body(9, vec![filled; count]);
        world.fire.stand(9, leaning([4.0, 0.4, 4.0], 0.35));
        world.light(&[[3, 0, 5], [4, 0, 3], [6, 0, 5]], 30_000.0, 100.0);
        world.run(20.0);
        of_body(&world.log, 9, What::Burnt).len()
    };
    let (whole, thin) = (burnt(1.0), burnt(0.25));
    println!("{whole} cells of the thick one are gone, {thin} of the thin one");
    assert!(thin > 10 && thin > 3 * whole);
}

/// A long pane over a fire at its one end is as large as it is, whether the
/// fire knows the ground all along it or not, and less what is in a wall.
#[test]
fn a_pane_is_as_large_as_it_is_however_much_the_fire_knows() {
    const SIZE: [u32; 3] = [160, 8, 1];
    let mut world = World::new(0.25, 6, |[x, y, _]| match y {
        ..0 if x < 14 => OIL,
        ..0 => STONE,
        _ if x >= 156 => STONE,
        _ => 0,
    });
    let cells = SIZE.iter().product::<u32>() as usize;
    world
        .fire
        .set_body(1, SIZE, vec![GLASS; cells], Origin::New);
    world.fire.stand(1, upright([0.0, 0.0, 4.0]));
    assert_eq!(world.fire.fills(1), cells);
    world.light(&[[2, 0, 3], [6, 0, 3]], 30_000.0, 5.0);
    world.run(20.0);
    let known = world.fire.kind([158, 1, 4]).is_some();
    let broke = of_body(&world.log, 1, What::Broke).len();
    println!("{broke} of {cells} broke, the far end known: {known}");
    assert!(broke > 0 && !known);
    assert_eq!(world.fire.fills(1), cells);
    // All of it known.
    world.light(
        &[[40, 0, 3], [75, 0, 3], [110, 0, 3], [150, 0, 3]],
        30_000.0,
        5.0,
    );
    assert!(world.fire.kind([158, 1, 4]).is_some());
    assert_eq!(world.fire.fills(1), cells - 4 * 8);
}

/// A burning log that rolls away goes on burning where it is, leaves the ground
/// where it was as it lay, and lights the grass it comes to.
#[test]
fn a_burning_body_takes_its_fire_with_it() {
    let mut world = World::new(0.25, 4, |[x, y, _]| match y {
        -1 if x > 30 => GRASS,
        ..0 => STONE,
        _ => 0,
    });
    let size = [2, 2, 6];
    let from = Matter {
        seconds: 300.0,
        power: 600_000.0,
        sustains: 1.0,
        ..timber()
    };
    world.fire.set_matter(TIMBER, Some(from));
    world.fire.set_body(1, size, vec![TIMBER; 24], Origin::New);
    world.fire.stand(1, upright([0.0, 0.0, 0.0]));
    world.light(&[[2, 0, 1], [2, 0, 3], [2, 0, 5]], 60_000.0, 25.0);
    let burns = |fire: &Fire| {
        let burning: Vec<Burning> = fire.all_burning().collect();
        burning.iter().filter(|cell| cell.body.is_some()).count()
    };
    let lit = burns(&world.fire);
    assert!(lit > 3, "{lit}");
    // Past what the fire knows of, in steps as a call each second would.
    for far in 1..=10 {
        // It ends as it began.
        let turn = f64::from(far) * 0.4 * std::f64::consts::PI;
        // As high as it takes for its lowest edge to lie on the ground.
        let (sin, cos) = turn.sin_cos();
        let up = 0.05 - 2.0 * (sin.min(0.0) + cos.min(0.0));
        world
            .fire
            .stand(1, leaning([f64::from(far) * 4.0, up, 0.0], turn));
        world.run(1.0);
        assert!(burns(&world.fire) > 0, "it went out at {far}");
    }
    assert_eq!(world.fire.kind([0, 0, 0]).unwrap_or_default(), [0, 0]);
    world.run(10.0);
    let grass = world.log.iter().filter(|(_, change)| change.body.is_none());
    let lit: Vec<Cell> = grass.map(|(_, change)| change.cell).collect();
    println!("{} of grass", lit.len());
    assert!(!lit.is_empty() && lit.iter().all(|[x, ..]| *x > 30));
}

/// A wall that burns is taken out of the ground as a body, and then falls in
/// two: every cell goes on from where it was, and what the fire did to one that
/// nobody had heard of yet is told of its new owner.
#[test]
fn what_breaks_off_goes_on_burning_as_it_was() {
    let wall = |[x, y, z]: Cell| match (x, y, z) {
        (_, ..0, _) => STONE,
        (0..12, 0..12, 4) => TIMBER,
        _ => 0,
    };
    let mut world = World::new(0.125, 5, wall);
    // Thin boards.
    for (kind, chars) in [(TIMBER, Some(CHAR)), (CHAR, None)] {
        let boards = Matter {
            seconds: 40.0,
            chars,
            ..timber()
        };
        world.fire.set_matter(kind, Some(boards));
    }
    world.light(
        &[[5, 0, 5], [6, 0, 5], [4, 0, 5], [7, 0, 5]],
        25_000.0,
        75.0,
    );
    // The product heard of nothing yet: it takes out sound timber.
    let state = |fire: &Fire, cell| {
        (
            fire.kind(cell),
            fire.warmth(cell),
            fire.left(cell),
            fire.burning(cell),
        )
    };
    let cells: Vec<Cell> = (0..12)
        .flat_map(|y| (0..12).map(move |x| [x, y, 4]))
        .collect();
    let before: Vec<_> = cells.iter().map(|cell| state(&world.fire, *cell)).collect();
    let is = |kind| {
        before
            .iter()
            .filter(|(is, ..)| *is == Some([kind, 0]))
            .count()
    };
    let (charred, burnt) = (is(CHAR), is(0));
    println!("{charred} charred, {burnt} burnt");
    assert!(charred > 5 && burnt > 0);
    world.log.clear();
    world
        .fire
        .set_body(1, [12, 12, 1], vec![TIMBER; 144], Origin::Ground([0, 0, 4]));
    world.fire.ground([0, 0, 0], Ground::air());
    assert!(cells
        .iter()
        .all(|cell| world.fire.kind(*cell) == Some([0, 0])));
    world.fire.stand(1, upright([0.0, 0.0, 4.0]));
    world.fire.stand_bodies();
    let after: Vec<_> = cells.iter().map(|cell| state(&world.fire, *cell)).collect();
    assert_eq!(before, after);
    // Its upper half breaks off and falls to one side.
    let half = |rows: std::ops::Range<u32>| {
        let row = |y| vec![if rows.contains(&y) { TIMBER } else { 0 }; 12];
        (0..12).flat_map(row).collect::<Vec<u8>>()
    };
    let upper = Origin::Body(1, [0, 6, 0]);
    world.fire.set_body(2, [12, 6, 1], vec![TIMBER; 72], upper);
    world.fire.set_body(1, [12, 12, 1], half(0..6), Origin::New);
    world.fire.stand(2, upright([0.0, 0.0, 8.0]));
    world.fire.stand_bodies();
    for (cell, was) in cells.iter().zip(&before) {
        let [x, y, _] = *cell;
        let now = if y < 6 { *cell } else { [x, y - 6, 8] };
        if was.0 != Some([0, 0]) {
            assert_eq!(state(&world.fire, now), *was, "{cell:?}");
        }
    }
    let told = world.fire.take_changes();
    let told = |id, what| {
        let all = told.iter().filter(|change| change.what == what);
        all.filter(|change| change.body.is_some_and(|(body, _)| body == id))
            .count()
    };
    assert_eq!(
        [told(1, What::Charred), told(1, What::Burnt)],
        [charred, burnt]
    );
    assert!(told(2, What::Charred) <= charred);
    let burning: Vec<Burning> = world.fire.all_burning().collect();
    assert!(burning
        .iter()
        .any(|cell| cell.body.is_some_and(|(id, _)| id == 1)));
    world.run(5.0);
}

/// Cells said to be char are new, though that is what timber chars to, unless
/// the voxel they stand for became it: those burn on.
#[test]
fn a_burning_cell_said_to_be_char_goes_out() {
    let burning = |became: bool| {
        let mut world = World::new(0.125, 6, |[_, y, _]| if y < 0 { STONE } else { 0 });
        let size = [4, 4, 4];
        world.fire.set_body(1, size, vec![TIMBER; 64], Origin::New);
        world.fire.stand(1, upright([4.0, 0.0, 4.0]));
        world.light(&[[3, 0, 5], [8, 0, 5], [5, 0, 3]], 25_000.0, 70.0);
        assert!(world.fire.all_burning().count() > 8);
        if became {
            world.fire.retell_body(1, [[0; 3], size], CHAR, true);
        }
        world.fire.set_body(1, size, vec![CHAR; 64], Origin::New);
        world.run(1.0);
        world.fire.all_burning().count()
    };
    assert_eq!(burning(false), 0);
    assert!(burning(true) > 8);
}

/// Something put down where it lay, as cells of the ground, burns on as ground.
#[test]
fn a_body_put_back_into_the_ground_stays_as_burnt_as_it_was() {
    let mut world = World::new(0.125, 6, |[_, y, _]| if y < 0 { STONE } else { 0 });
    world
        .fire
        .set_body(1, [4, 4, 4], vec![TIMBER; 64], Origin::New);
    world.fire.stand(1, upright([4.0, 0.0, 4.0]));
    world.light(&[[3, 0, 5], [8, 0, 5], [5, 0, 3]], 25_000.0, 70.0);
    let state = |fire: &Fire| {
        let cells = (0..64).map(|at| [4 + at % 4, at / 4 % 4, 4 + at / 16]);
        cells
            .map(|cell| (fire.kind(cell), fire.warmth(cell), fire.left(cell)))
            .collect::<Vec<_>>()
    };
    let before = state(&world.fire);
    let mut ground = Ground::air();
    for index in 0..CELLS {
        let cell = cell_of([0, 0, 0], index);
        ground.kinds[index] = world.fire.kind(cell).expect("known")[0];
    }
    world.fire.ground([0, 0, 0], ground);
    world.fire.remove_body(1);
    assert_eq!(state(&world.fire), before);
    let burning: Vec<Burning> = world.fire.all_burning().collect();
    assert!(!burning.is_empty() && burning.iter().all(|cell| cell.body.is_none()));
}

#[test]
fn a_body_that_nothing_happens_to_costs_nothing() {
    let mut world = World::new(0.125, 6, |_| 0);
    world
        .fire
        .set_body(1, [4, 4, 4], vec![TIMBER; 64], Origin::New);
    for far in 0..10 {
        world.fire.stand(1, upright([f64::from(far), 0.0, 4.0]));
        assert_eq!(world.fire.run(STEP, &mut |_| Airs::same(Air::OUTSIDE)), 0);
    }
    assert!(world.fire.rests() && world.fire.known() == 0);
}

#[test]
fn a_burning_cell_closed_in_on_every_side_goes_out() {
    let closed = std::cell::Cell::new(false);
    let mut world = World::new(1.0, 7, |cell: Cell| match cell {
        [4, 4, 4] => GRASS,
        [_, ..4, _] => STONE,
        [3..=5, 4..=5, 3..=5] if closed.get() => STONE,
        _ => 0,
    });
    world.light(&[[4, 5, 4]], 400_000.0, 8.0);
    assert!(world.fire.burning([4, 4, 4]));
    closed.set(true);
    let mut ground = Ground::air();
    for index in 0..CELLS {
        ground.kinds[index] = (world.ground)(cell_of([0, 0, 0], index));
    }
    world.fire.ground([0, 0, 0], ground);
    world.run(1.0);
    assert!(!world.fire.burning([4, 4, 4]));
    assert_eq!(world.count(What::Out), 1);
    assert_eq!(world.fire.kind([4, 4, 4]), Some([GRASS, 0]));
}

#[test]
fn rows_know_what_is_across_each_face() {
    let some = |seed: usize| {
        let mut row = seed;
        std::array::from_fn::<u16, { SIDE * SIDE }, _>(|_| {
            row = row.wrapping_mul(25_173).wrapping_add(13_849);
            (row >> 5) as u16
        })
    };
    let (own, next) = (some(3), some(8));
    let has = |rows: &Rows, index: usize| rows[index / SIDE] >> (index % SIDE) & 1;
    for face in 0..FACES {
        let across = cells::across(&own, &next, face);
        for index in 0..CELLS {
            let (at, leaves) = cells::beyond(index, face);
            let is = has(if leaves { &next } else { &own }, at);
            assert_eq!(has(&across, index), is, "face {face}, cell {index}");
        }
    }
}

const CORNER: [u32; 3] = [10, 12, 10];

/// Two walls of timber that meet, as a body on stone.
fn corner(seed: u64) -> World<fn(Cell) -> u8> {
    let floor: fn(Cell) -> u8 = |[_, y, _]| if y < 0 { STONE } else { 0 };
    let mut world = World::new(0.25, seed, floor);
    let quick = |matter: Matter| Matter {
        seconds: 40.0,
        power: 400_000.0,
        sustains: 1.1,
        skin: 800.0,
        ..matter
    };
    world.fire.set_matter(TIMBER, Some(quick(timber())));
    let char = Matter {
        chars: None,
        ..quick(timber())
    };
    world.fire.set_matter(CHAR, Some(char));
    let [wide, high, deep] = CORNER;
    let kind = |[x, y, z]: [u32; 3]| match y {
        _ if x > 0 && z > 0 => 0,
        // Straw at their foot.
        0..2 => GRASS,
        _ => TIMBER,
    };
    let rows = (0..deep).flat_map(|z| (0..high).map(move |y| [y, z]));
    let cells = rows.flat_map(|[y, z]| (0..wide).map(move |x| [x, y, z]));
    let kinds = cells.map(kind).collect();
    world.fire.set_body(1, CORNER, kinds, Origin::New);
    world.fire.stand(1, upright([2.0, 0.0, 2.0]));
    world
}

/// The same walls as `was` has them now, in a new fire that is given what was
/// kept, without those cells that are `gone`.
fn put_back(was: &Fire, seed: u64, gone: impl Fn([u32; 3]) -> bool) -> World<fn(Cell) -> u8> {
    let (size, skins) = was.body_cells(1).unwrap();
    let own = |index: usize| {
        let index = index as u32;
        [
            index % size[0],
            index / size[0] % size[1],
            index / (size[0] * size[1]),
        ]
    };
    let cells: Vec<_> = skins
        .iter()
        .enumerate()
        .map(|(at, skin)| (own(at), *skin))
        .collect();
    let kinds = (cells.iter())
        .map(|(own, skin)| if gone(*own) { 0 } else { skin.kind })
        .collect();
    let mut world = corner(seed);
    world.fire.set_body(1, size, kinds, Origin::New);
    let touched = cells.into_iter().filter(|(_, skin)| !skin.is_new());
    world.fire.put_body(1, touched);
    world
}

/// Half of a ball of fire at the foot of the walls.
fn bomb(fire: &mut Fire) {
    let ball = (0..125).map(|at| [3 + at % 5, at / 5 % 5, 3 + at / 25]);
    for cell in ball {
        fire.put(vec![cell], Put::Flame(600_000.0, 5));
    }
}

/// Cells burnt out within a minute, all of them, and the seconds until it was
/// out for good.
fn goes_on(world: &mut World<impl Fn(Cell) -> u8>) -> [f64; 3] {
    world.log.clear();
    let (mut soon, mut out, mut second) = (0, 0, 0);
    while second < 60 || out == second {
        world.run(1.0);
        second += 1;
        if world.fire.all_burning().next().is_some() {
            out = second;
        }
        if second == 60 {
            soon = world.count(What::Burnt);
        }
    }
    [soon, world.count(What::Burnt), out].map(|of| of as f64)
}

fn mean(runs: &[[f64; 3]]) -> [f64; 3] {
    [0, 1, 2].map(|of| runs.iter().map(|run| run[of]).sum::<f64>() / runs.len() as f64)
}

/// A fire that is kept, and put back into a new one with other chances, goes on
/// much as one left alone: as it spreads, and with half a bomb's heat in it and
/// nothing on fire yet. So does one put into walls that have lost the cells of
/// their top, as one where they went from under it.
#[test]
fn a_fire_put_back_goes_on_as_it_was() {
    const SEEDS: u64 = 20;
    for lit in [5.0, 0.0] {
        let one = |seed: u64| {
            let mut world = corner(seed);
            if lit > 0.0 {
                world.light(&[[3, 0, 3]], 90_000.0, 15.0);
            } else {
                bomb(&mut world.fire);
            }
            world.run(if lit > 0.0 { lit } else { 0.5 });
            assert_eq!(world.fire.all_burning().next().is_some(), lit > 0.0);
            let gone = |own: [u32; 3]| own[1] >= 9;
            let back = put_back(&world.fire, seed + 100, |_| false);
            let less = put_back(&world.fire, seed + 100, gone);
            let mut cut = corner(seed);
            cut.fire = world.fire.clone();
            let (size, mut skins) = cut.fire.body_cells(1).unwrap();
            for (at, skin) in skins.iter_mut().enumerate() {
                if gone([0, at as u32 / size[0] % size[1], 0]) {
                    skin.kind = 0;
                }
            }
            let kinds = skins.iter().map(|skin| skin.kind).collect();
            cut.fire.set_body(1, size, kinds, Origin::New);
            let mut all = [world, back, cut, less];
            if lit == 0.0 {
                // The other half is for whoever threw it to give again.
                all.iter_mut().for_each(|world| bomb(&mut world.fire));
            }
            all.each_mut().map(goes_on)
        };
        let runs: Vec<[[f64; 3]; 4]> = std::thread::scope(|scope| {
            let runs: Vec<_> = (0..SEEDS)
                .map(|seed| scope.spawn(move || one(seed)))
                .collect();
            runs.into_iter().map(|run| run.join().unwrap()).collect()
        });
        let [alone, back, cut, less] =
            [0, 1, 2, 3].map(|of| mean(&runs.iter().map(|run| run[of]).collect::<Vec<_>>()));
        println!("{alone:.0?} alone, {back:.0?} put back");
        println!("{cut:.0?} alone with cells gone, {less:.0?} put back");
        for (alone, back) in [(alone, back), (cut, less)] {
            for (of, most) in [(0, 0.06), (1, 0.1), (2, 0.3)] {
                let off = (back[of] / alone[of] - 1.0).abs();
                println!("{of}: {off:.3}");
                assert!(off < most, "{of}: {off}");
            }
        }
    }
}

/// Oil that burns on stone is put back onto stone, of a body and of the ground,
/// and burns on there. Without a solid under it there is none.
#[test]
fn oil_put_back_burns_on_over_stone() {
    const LONG: u32 = 30;
    let fresh = |seed, long: u32| {
        let floor = move |[x, y, _]: Cell| if y < 0 && x < long as i32 { STONE } else { 0 };
        let mut world = World::new(0.125, seed, floor);
        let slab = (0..2 * LONG).map(|at| if at % LONG < long { STONE } else { 0 });
        (world.fire).set_body(1, [LONG, 1, 2], slab.collect(), Origin::New);
        world.fire.stand(1, upright([0.0, 6.0, 8.0]));
        world
    };
    let mut world = fresh(1, LONG);
    world.run(STEP);
    world.fire.cover([0, -1, 0], [30, 0, 2], OIL, 1.0);
    world.fire.cover([0, 6, 8], [30, 7, 10], OIL, 1.0);
    world.light(&[[0, 0, 0], [0, 7, 8]], 5_000.0, 20.0);
    let gone = world.count(What::Bared);
    let burning = world.fire.all_burning().count();
    let (size, skins) = world.fire.body_cells(1).unwrap();
    let ground = world.fire.ground_cells([0, -1, 0], [30, 0, 2]);
    for (long, left) in [(LONG, 120 - gone), (0, 0)] {
        let mut back = fresh(2, long);
        let own = |at: usize| {
            let at = at as u32;
            [
                at % size[0],
                at / size[0] % size[1],
                at / (size[0] * size[1]),
            ]
        };
        let slab = skins.iter().enumerate().map(|(at, skin)| (own(at), *skin));
        back.fire.put_body(1, slab);
        back.fire.put_ground(ground.clone());
        back.run(2.0 * STEP);
        let now = back.fire.all_burning().count();
        back.run(100.0);
        let bared = back.count(What::Bared);
        println!("{burning} burning, {gone} gone: {now} put back, {bared} burnt later");
        assert!(burning > 10 && bared == left);
        assert!(if left > 0 {
            now.abs_diff(burning) < 5
        } else {
            now == 0
        });
    }
}

/// What burnt out stays so, and is not wood again.
#[test]
fn walls_that_burnt_out_do_not_burn_again_as_they_are_put_back() {
    let mut world = corner(5);
    world.light(&[[3, 0, 3]], 90_000.0, 15.0);
    goes_on(&mut world);
    let fuel = |fire: &Fire| fire.fuel_of(1, &fire.body_cells(1).unwrap().1);
    let mut back = put_back(&world.fire, 6, |_| false);
    let [was, is, new] = [&world.fire, &back.fire, &corner(6).fire].map(fuel);
    println!("{was} J left, {is} J put back, of {new} J");
    assert!((is / was - 1.0).abs() < 1e-3 && was < 0.7 * new);
    back.run(20.0);
    assert_eq!(back.log.len(), 0);
}

/// Neither a body's cells nor the ground's are any other for being read, rain
/// that a chunk slept through included.
#[test]
fn a_fire_that_is_read_burns_as_one_that_is_not() {
    let burns = |read: bool| {
        let mut world = World::new(0.25, 3, meadow(|_, _| None));
        world
            .fire
            .set_body(1, [2, 3, 2], vec![TIMBER; 12], Origin::New);
        world.fire.stand(1, upright([3.0, 1.0, 0.0]));
        world.light(&[[0, 1, 0]], 400_000.0, 8.0);
        let mut most = 0;
        for second in 0..40 {
            world
                .fire
                .set_rain(if second % 10 < 3 { 0.002 } else { 0.0 });
            world.run(1.0);
            if read {
                let (_, skins) = world.fire.body_cells(1).unwrap();
                most = most.max(skins.iter().filter(|skin| !skin.is_new()).count());
                let ground = world.fire.ground_cells([-40, 0, -40], [40, 1, 40]);
                most = most.max(ground.len());
            }
        }
        assert!(!read || most > 30, "{most}");
        format!("{:?} {:?}", world.log, world.fire.account())
    };
    assert_eq!(burns(true), burns(false));
}

/// Ground takes back what was kept of it once it is known, however late.
#[test]
fn ground_put_back_burns_on_where_it_did() {
    let bare: fn(i32, i32) -> Option<u8> = |_, _| None;
    let mut world = World::new(0.25, 3, meadow(bare));
    world.wind = [3.0, 0.0, 0.0];
    world.light(&[[0, 1, 0]], 400_000.0, 8.0);
    world.run(10.0);
    let kept = world.fire.ground_cells([-40, 0, -40], [40, 1, 40]);
    let burning = world.fire.all_burning().count();
    let mut back = World::new(0.25, 4, meadow(bare));
    back.wind = world.wind;
    back.fire.put_ground(kept);
    assert!(!back.fire.rests() && back.fire.wants().next().is_some());
    back.run(0.1);
    let now = back.fire.all_burning().count();
    println!("{burning} burning, {now} put back");
    assert!(burning > 10 && now.abs_diff(burning) < burning / 4);
    let mut runs = [&mut world, &mut back].map(|world| {
        world.run(10.0);
        world.fire.all_burning().count() as f64
    });
    runs.sort_by(f64::total_cmp);
    println!("{runs:?} ten seconds later");
    assert!(runs[1] < 1.3 * runs[0]);
}

/// Fine cells (3-4 cm) still rise at physical flame speed (~2 m/s) instead of
/// clamping to 1 cell/step (0.31 m/s).
#[test]
fn fine_cells_rise_at_physical_speed() {
    let reach = |edge: f64| {
        let mut world = World::new(edge, 7, |[_x, y, _z]| if y < 0 { STONE } else { 0 });
        // Steady 120 kW torch sitting on stone floor at x=0, z=0.
        world.fire.set_torch(
            1,
            Some(Torch {
                at: [0.5, 0.5, 0.5],
                watts: 120_000.0,
            }),
        );
        world.run(1.0);
        let mut highest = 0.0_f64;
        for y in 0..((3.0 / edge) as i32) {
            if world.fire.flame([0, y, 0]) > 0.0 {
                highest = (y + 1) as f64 * edge;
            }
        }
        highest
    };
    let coarse = reach(0.25);
    let fine_3cm = reach(0.03125);
    let fine_4cm = reach(0.04);
    assert!(
        fine_3cm > 1.0 && fine_4cm > 1.0,
        "fine flames stalled: coarse={coarse} m, 3.125cm={fine_3cm} m, 4cm={fine_4cm} m"
    );
    assert!(
        (fine_3cm - coarse).abs() < 0.8 && (fine_4cm - coarse).abs() < 0.8,
        "fine flame height drifted far from coarse: coarse={coarse} m, 3.125cm={fine_3cm} m, 4cm={fine_4cm} m"
    );
}

/// A partially filled pooled ground cell (e.g. a 3.125 cm board inside a
/// 0.125 m fire cell) burns through proportionally faster than a solid block.
#[test]
fn ground_filled_scales_burn_through_time() {
    let burn_time = |filled_byte: Option<u8>| {
        let mut fire = Fire::new(0.125, 7);
        fire.set_matter(TIMBER, Some(timber()));
        fire.set_matter(
            CHAR,
            Some(Matter {
                chars: None,
                ..timber()
            }),
        );
        let mut ground = Ground::air();
        let mut fills = [255_u8; CELLS];
        for z in 0..SIDE as i32 {
            for x in 0..SIDE as i32 {
                let idx = cells::index_of([x, 0, z]);
                ground.kinds[idx] = STONE;
            }
        }
        for x in 2..=6 {
            let idx = cells::index_of([x, 1, 4]);
            ground.kinds[idx] = TIMBER;
            if let Some(byte) = filled_byte {
                fills[idx] = byte;
            }
        }
        if filled_byte.is_some() {
            ground.filled = Some(Box::new(fills));
        }
        fire.ground([0, 0, 0], ground);
        // Keep a strong torch on the middle block until it burns through.
        fire.set_torch(
            1,
            Some(Torch {
                at: [4.5, 2.5, 4.5],
                watts: 60_000.0,
            }),
        );
        let mut burnt_at = None;
        for step in 0..2000 {
            fire.run(STEP, &mut |chunk| airs(&|_| Air::OUTSIDE, chunk));
            if fire
                .take_changes()
                .into_iter()
                .any(|c| c.cell == [4, 1, 4] && c.what == What::Burnt)
            {
                burnt_at = Some(step as f64 * STEP);
                break;
            }
        }
        burnt_at.expect("timber cell should burn out")
    };
    let solid = burn_time(None);
    let quarter = burn_time(Some(64));
    assert!(
        quarter < solid * 0.5,
        "thin pooled board ({quarter:.1} s) did not burn out much faster than full block ({solid:.1} s)"
    );
}
