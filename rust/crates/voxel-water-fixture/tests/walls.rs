//! What gives way under the weight of water, and what does not.

use flow_water::{Outside, Piece, Source, Tank};
use voxel_bodies_fixture::{CellBox, Grid};
use voxel_water_fixture::{
    scenes::{Act, Scene},
    Run, VOXEL,
};

const ROCK: u8 = 1;
const GLASS: u8 = 2;
const BRICK: u8 = 3;
const DOOR: u8 = 4;

/// Two rooms of 2 m by 1.75 m and three high in rock, with a wall a voxel thick
/// between them at x 17 that has `set` in a box of it.
fn rooms(wall: u8, set: Option<(CellBox, u8)>, water: Option<CellBox>) -> Run {
    let mut grid = Grid::filled([40, 32, 16], ROCK);
    grid.fill(CellBox::new([1, 1, 1], [39, 25, 15]), 0);
    grid.fill(CellBox::new([17, 1, 1], [18, 25, 15]), wall);
    if let Some((within, kind)) = set {
        grid.fill(within, kind);
    }
    let mut run = Run::new(&Scene {
        name: "rooms",
        grid,
        water: water.into_iter().collect(),
        acts: vec![],
        rooms: vec![],
        seconds: 1.0,
    });
    let mut stands = [f32::INFINITY; 256];
    stands[usize::from(GLASS)] = 2_500.0;
    stands[usize::from(BRICK)] = 25_000.0;
    stands[usize::from(DOOR)] = 8_000.0;
    let pockets = &run.pockets;
    run.walls.set_stands(pockets, stands);
    run
}

/// A pane a metre square, half a metre over the floor.
const SILL: u32 = 5;
fn pane() -> (CellBox, u8) {
    (CellBox::new([17, SILL, 4], [18, SILL + 8, 12]), GLASS)
}

/// Lets the room at low x fill slowly.
fn feed(run: &mut Run) {
    let source = Source {
        min: [6, 1, 6],
        max: [8, 2, 8],
        rate: 0.05,
    };
    run.water.set_source(&run.pockets, 1, Some(source));
}

/// How high the water stands over the foot of the pane at low x, m.
fn over_sill(run: &mut Run) -> f32 {
    let point = [8.0 * VOXEL, 1.5 * VOXEL, 8.0 * VOXEL];
    let (_, readings) = run.read();
    let sample = readings.sample(&run.pockets, point).expect("open");
    sample.surface.map_or(0.0, |(height, _)| height) - SILL as f32 * VOXEL
}

#[test]
fn a_pane_goes_at_its_height_and_not_below() {
    let mut run = rooms(ROCK, Some(pane()), None);
    feed(&mut run);
    let mut highest = 0.0;
    while run.given.is_empty() {
        highest = over_sill(&mut run);
        assert!(highest < 1.2, "the pane still stands");
        run.advance(run.time() + 0.05);
    }
    // All of the water's push on the pane is then 2,500 Pa over its metre.
    let stands = (2.0 * 2_500.0 / (1_000.0 * 9.81_f32)).sqrt();
    assert!(highest > stands - 0.03, "{highest} against {stands}");
    assert!(highest < stands + 0.25, "{highest} against {stands}");
    let (_, first) = run.given[0].clone();
    assert!(first.voxels.iter().all(|gave| gave.kind == GLASS));
    // Towards the dry room, as fast as water comes through.
    let speeds = first.voxels.iter().map(|gave| gave.speed);
    for [x, y, z] in speeds {
        assert!((2.0..4.0).contains(&x), "{x}");
        assert_eq!((y, z), (0.0, 0.0));
    }
    run.advance(run.time() + 10.0);
    assert!(run.volume(|[x, _, _]| x > 17) > 0.2, "nothing came through");
    assert!(run.balance().abs() < 1.0e-6);
}

#[test]
fn a_pane_that_cracked_goes_whole_while_the_water_presses() {
    let mut run = rooms(
        ROCK,
        Some(pane()),
        Some(CellBox::new([1, 1, 1], [17, 12, 15])),
    );
    // A lake at the height of the pane's middle and more.
    let lake = Outside {
        min: [0.0; 3],
        max: [0.0, 4.0, 2.0],
        level: f64::from(12.0 * VOXEL),
        account: 0,
        pool: None,
        goes_on: false,
    };
    run.perform(&Act::Fill(CellBox::new([0, 1, 1], [1, 12, 15]), 0));
    run.water.set_outside(1, Some(lake));
    run.advance(0.5);
    let gone = |run: &Run| -> usize { run.given.iter().map(|(_, at)| at.voxels.len()).sum() };
    let first = gone(&run);
    assert!(0 < first && first < 64, "{first} at once");
    run.advance(4.0);
    assert!(gone(&run) > 48, "only {} went", gone(&run));
}

#[test]
fn what_stands_more_than_the_water_presses_stands() {
    // Two metres and a half of water: 24,500 Pa at the foot.
    let full = CellBox::new([1, 1, 1], [17, 21, 15]);
    let mut run = rooms(BRICK, None, Some(full));
    run.advance(20.0);
    assert!(run.given.is_empty());
    // Three voxels of glass stand nine times what one does.
    let thick = (CellBox::new([15, 1, 1], [18, 25, 15]), GLASS);
    let mut run = rooms(
        ROCK,
        Some(thick),
        Some(CellBox::new([1, 1, 1], [15, 17, 15])),
    );
    run.advance(20.0);
    assert!(run.given.is_empty());
    // Rock behind a pane bears it.
    let faced = (CellBox::new([38, 1, 1], [39, 25, 15]), GLASS);
    let low = CellBox::new([18, 1, 1], [38, 21, 15]);
    let mut run = rooms(ROCK, Some(faced), Some(low));
    run.advance(20.0);
    assert!(run.given.is_empty());
}

#[test]
fn a_pane_with_as_much_water_behind_it_stands_until_that_runs_out() {
    let low = CellBox::new([1, 1, 1], [17, 21, 15]);
    let high = CellBox::new([18, 1, 1], [39, 21, 15]);
    let mut run = rooms(ROCK, Some(pane()), Some(low));
    let tank = Tank {
        min: high.min.map(|at| at as usize),
        max: high.max.map(|at| at as usize),
        level: 21.0 * VOXEL,
    };
    run.water.fill(&run.pockets, &[tank]);
    run.advance(10.0);
    assert!(run.given.is_empty());
    assert!(run.water.rests() && !run.walls.waits());
    let drain = Source {
        min: [30, 1, 6],
        max: [32, 2, 8],
        rate: -0.5,
    };
    run.water.set_source(&run.pockets, 1, Some(drain));
    run.advance(30.0);
    let (_, given) = run.given.first().expect("nothing gave way");
    assert!(given.voxels.iter().all(|gave| gave.speed[0] > 0.0));
}

#[test]
fn a_wall_that_is_dug_thin_beside_still_water_gives_way() {
    let thick = (CellBox::new([14, 1, 1], [18, 25, 15]), GLASS);
    let mut run = rooms(
        ROCK,
        Some(thick),
        Some(CellBox::new([1, 1, 1], [14, 13, 15])),
    );
    run.advance(20.0);
    assert!(run.given.is_empty() && run.water.rests());
    let dug = CellBox::new([15, 1, 4], [18, 13, 12]);
    run.perform(&Act::Fill(dug, 0));
    run.advance(21.0);
    let (_, given) = run.given.first().expect("nothing gave way");
    let dug = |at: [usize; 3]| (4..12).contains(&at[2]) && at[1] < 13;
    assert!(given.voxels.iter().all(|gave| dug(gave.voxel)), "{given:?}");
}

#[test]
fn a_floor_gives_way_under_what_stands_on_it() {
    for (deep, goes) in [(2, false), (6, true)] {
        let mut run = rooms(0, None, None);
        run.perform(&Act::Fill(CellBox::new([1, 10, 1], [39, 11, 15]), GLASS));
        let tank = Tank {
            min: [1, 11, 1],
            max: [39, 11 + deep, 15],
            level: (11 + deep) as f32 * VOXEL,
        };
        run.water.fill(&run.pockets, &[tank]);
        run.advance(3.0);
        assert_eq!(!run.given.is_empty(), goes, "{deep}");
        let fell = run.given.iter().flat_map(|(_, given)| &given.voxels);
        for gave in fell {
            assert!(gave.speed[1] < 0.0);
        }
    }
}

#[test]
fn a_door_goes_whole_by_all_that_presses_on_it() {
    // A door of 1 m by 2 m that stands 8,000 Pa: 1.8 m of water, not 1.5.
    let within = CellBox::new([17, 1, 4], [18, 17, 12]);
    for (deep, goes) in [(12, false), (15, true)] {
        let water = CellBox::new([1, 1, 1], [17, 1 + deep, 15]);
        let mut run = rooms(ROCK, Some((within, DOOR)), Some(water));
        let voxels = (4..12).flat_map(|z| (1..17).map(move |y| [17, y, z]));
        let door = Piece {
            normal: [1.0, 0.0, 0.0],
            area: 2.0,
            stands: 8_000.0,
            voxels: voxels.collect(),
        };
        run.walls.set_piece(&run.pockets, 7, Some(door));
        run.advance(5.0);
        let burst: Vec<_> = (run.given.iter())
            .flat_map(|(_, given)| given.pieces.clone())
            .collect();
        assert_eq!(burst.len(), usize::from(goes), "{deep}");
        if goes {
            assert_eq!(burst[0].piece, 7);
            assert!(burst[0].speed[0] > 2.0, "{burst:?}");
        }
    }
}

#[test]
fn a_door_that_went_goes_again_only_when_another_is_set() {
    let within = CellBox::new([17, 1, 4], [18, 17, 12]);
    let water = CellBox::new([1, 1, 1], [17, 16, 15]);
    let mut run = rooms(ROCK, Some((within, DOOR)), Some(water));
    let voxels = (4..12).flat_map(|z| (1..17).map(move |y| [17, y, z]));
    let door = |stands: f32| Piece {
        normal: [1.0, 0.0, 0.0],
        area: 2.0,
        stands,
        voxels: voxels.clone().collect(),
    };
    run.walls.set_piece(&run.pockets, 7, Some(door(8_000.0)));
    assert!(run.walls.goes(7));
    // Of a matter that stands less, and after its matter was not known.
    for rated in [Some(door(4_000.0)), None] {
        run.walls.rate_piece(&run.pockets, 7, rated);
        run.walls.rate_piece(&run.pockets, 7, Some(door(4_000.0)));
        run.advance(run.time() + 1.0);
        assert!(run.given.is_empty(), "{:?}", run.given);
    }
    run.walls.set_piece(&run.pockets, 7, Some(door(8_000.0)));
    run.advance(run.time() + 1.0);
    assert_eq!(run.given.len(), 1);
    assert_eq!(run.given[0].1.pieces[0].piece, 7);
}

/// A wall as thick as any that is pushed out, with a room behind it that
/// comes apart into others while the water stands before the wall.
#[test]
fn a_room_behind_a_thick_wall_can_change() {
    for from in [16, 17, 20, 23] {
        let mut grid = Grid::filled([48, 32, 16], ROCK);
        grid.fill(CellBox::new([1, 1, 1], [47, 25, 15]), 0);
        grid.fill(CellBox::new([from, 1, 1], [from + 8, 25, 15]), GLASS);
        // Shelves that part the air behind the wall into several rooms.
        for y in [4, 8, 12] {
            grid.fill(CellBox::new([from + 8, y, 1], [47, y + 1, 15]), ROCK);
        }
        let mut run = Run::new(&Scene {
            name: "thick",
            grid,
            water: vec![CellBox::new([1, 1, 1], [from, 20, 15])],
            acts: vec![],
            rooms: vec![],
            seconds: 1.0,
        });
        let mut stands = [f32::INFINITY; 256];
        stands[usize::from(GLASS)] = 2_500.0;
        run.walls.set_stands(&run.pockets, stands);
        run.advance(1.0);
        // The shelves go, but not beside the wall's own cells.
        run.perform(&Act::Fill(CellBox::new([from + 8, 1, 1], [47, 25, 15]), 0));
        feed(&mut run);
        run.advance(3.0);
    }
}

/// Boxes of glass, rock and air anywhere in a small place, with water let in
/// between: whatever changes, the water, its surface and what it presses on go
/// by the rooms there are.
#[test]
fn whatever_changes_the_water_goes_by_the_rooms_there_are() {
    // In 51 a wall was remembered with a room behind it that was gone, and in
    // 466 an opening lies right under the place's top.
    for run in [0, 1, 2, 51, 466] {
        let mut state = 0x9e37_79b9_u32.wrapping_mul(run + 1);
        let mut any = |below: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state % below
        };
        let mut place = Run::with(
            &Scene {
                name: "any",
                grid: Grid::filled([48, 32, 32], 0),
                water: vec![],
                acts: vec![],
                rooms: vec![],
                seconds: 1.0,
            },
            [4, 8, 16][run as usize % 3],
        );
        let mut stands = [f32::INFINITY; 256];
        stands[usize::from(GLASS)] = 2_500.0;
        stands[usize::from(BRICK)] = 25_000.0;
        place.walls.set_stands(&place.pockets, stands);
        for _ in 0..40 {
            // Half of them as thick and as they lie in most games.
            let step = [1, 4][any(2) as usize];
            let size = [0; 3].map(|_| (1 + any(12 / step)) * step);
            let min = [48, 32, 32].map(|edge| any(edge / step) * step);
            let max = [0, 1, 2].map(|k| (min[k] + size[k]).min([48, 32, 32][k]));
            let within = CellBox::new(min, max);
            let kind = [0, 0, ROCK, GLASS, GLASS, BRICK][any(6) as usize];
            place.perform(&Act::Fill(within, kind));
            if any(3) == 0 {
                let [min, max] = [min, max].map(|at| at.map(|along| along as usize));
                place.water.pour(&place.pockets, min, max, 1.5);
            }
            place.advance(place.time() + 0.15);
            place.read();
        }
        assert!(place.balance().abs() < 1.0e-5, "{run}: {}", place.balance());
    }
}
