//! What a fire does, on small ground. Each stands for a case of the chemistry
//! kernel this was ported from, or for a number the books give.

use super::*;

const STONE: u8 = 1;
const GRASS: u8 = 2;
const TIMBER: u8 = 3;
const ASH: u8 = 4;
const OIL: u8 = 5;
const CHAR: u8 = 6;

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
            self.fire.run(STEP, air);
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

/// Metres a second that a fire's front goes at down the wind, between two
/// rows of cells, or nothing if it never gets there.
fn front(wind: f32, wet: f32, rows: [i32; 2]) -> f32 {
    let mut world = World::new(1.0, 5, meadow(|_, z| (z.abs() > 6).then_some(STONE)));
    world.wind = [wind, 0.0, 0.0];
    if wet > 0.0 {
        world.fire.set_rain(wet / STEP as f32);
        world.fire.run(STEP, &|_| Air::OUTSIDE);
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
        let burning = world.fire.all_burning().len();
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
    assert!(!world.fire.all_burning().is_empty());
    world.fire.wet([-7, 0, -7], [8, 3, 8], 0.5);
    world.run(5.0);
    assert_eq!(world.fire.all_burning(), []);
    let green = |world: &World<_>| {
        (-6..=6)
            .filter(|x| world.fire.kind([*x, 0, 6]) == Some([GRASS, 0]))
            .count()
    };
    assert_eq!(green(&world), 13);
    world.light(&[[5, 1, 5]], 400_000.0, 5.0);
    world.run(5.0);
    assert_eq!(world.fire.all_burning(), []);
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
    let burning = world.fire.all_burning();
    let roof = burning.iter().filter(|fire| fire.cell[1] == 18).count();
    let low = burning.iter().filter(|fire| fire.cell[1] < 8).count();
    println!("{roof} of 576 of the roof, {low} low");
    assert!(roof > 400 && low < 40);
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
    assert!(world.fire.all_burning().len() > 5);
    let used = Air {
        fresh: 0.0,
        ..Air::OUTSIDE
    };
    world.run_in(25.0, &|_| used);
    assert_eq!(world.fire.all_burning(), []);
}

/// What burning released is in what it went to.
#[test]
fn the_heat_adds_up() {
    let mut world = World::new(0.125, 2, shed);
    world.light(&[[1, 0, 1]], 20_000.0, 40.0);
    let all = world.fire.account();
    let went = all.to_air + all.to_solids + all.to_skins + all.away + world.fire.in_flames();
    println!("{all:?}");
    assert!(
        (went / all.released - 1.0).abs() < 1e-3,
        "{went} of {}",
        all.released
    );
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
        let burning = world.fire.all_burning();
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
