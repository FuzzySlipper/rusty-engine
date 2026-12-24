//! What the water must do on the reading of the cells it is meant for, and on
//! what that is compared with.

use flow_water::{
    run::Run,
    scenes::{Act, Scene},
    space::Split,
    Params,
};
use svc_water::WaterGrid;
use voxel_bodies_fixture::{CellBox, Grid};

/// The coarse readings that know a cell's openings.
const COARSE: [Split; 2] = [Split::Parted, Split::Rooms];

/// Solid rock with boxes of air cut into it.
fn rock(dims: [u32; 3], open: &[([u32; 3], [u32; 3])], water: CellBox) -> Scene {
    let mut grid = Grid::filled(dims, 1);
    for (min, max) in open {
        grid.fill(CellBox::new(*min, *max), 0);
    }
    Scene {
        name: "test",
        grid,
        water: vec![water],
        acts: vec![],
        rooms: vec![],
        seconds: 1.0,
    }
}

/// The water, m³, in the voxels past `x`.
fn past(run: &Run, x: usize) -> f64 {
    let mut sum = 0.0;
    run.each_filled(|at, share| {
        if at[0] >= x {
            sum += f64::from(share);
        }
    });
    sum / 512.0
}

fn surface(run: &Run, voxel: [f32; 3]) -> f32 {
    let point = voxel.map(|at| (at + 0.5) * 0.125);
    let sample = run.water.sample(&run.space, point).expect("open");
    assert!(sample.wet, "{voxel:?} is dry");
    sample.surface.expect("wet")
}

#[test]
fn two_shafts_joined_under_a_wall_level_out() {
    // The wall between them hangs down to the fourth layer.
    let scene = rock(
        [24, 16, 8],
        &[
            ([1, 1, 1], [10, 16, 7]),
            ([10, 1, 1], [13, 5, 7]),
            ([13, 1, 1], [22, 16, 7]),
        ],
        CellBox::new([1, 1, 1], [10, 15, 7]),
    );
    for split in COARSE.into_iter().chain([Split::Blocks(4)]) {
        let mut run = Run::new(&scene, split, Params::default());
        run.advance(40.0);
        let [left, right] = [5.0, 17.0].map(|x| surface(&run, [x, 3.0, 3.0]));
        assert!((left - right).abs() < 0.04, "{split:?}: {left} {right}");
        assert!(run.balance().abs() < 1.0e-6, "{split:?}");
    }
}

#[test]
fn a_thin_wall_holds_and_a_hole_in_it_passes_what_it_is_wide_enough_for() {
    let tank = |hole: Option<u32>| {
        let mut scene = rock(
            [48, 16, 16],
            &[([1, 1, 1], [27, 16, 15]), ([28, 1, 1], [47, 16, 15])],
            CellBox::new([1, 1, 1], [27, 14, 15]),
        );
        if let Some(side) = hole {
            let cut = CellBox::new([27, 3, 6], [28, 3 + side, 6 + side]);
            scene.grid.fill(cut, 0);
        }
        scene
    };
    for split in COARSE {
        let mut sealed = Run::new(&tank(None), split, Params::default());
        sealed.advance(1.0);
        assert_eq!(past(&sealed, 28), 0.0, "{split:?}");
        for side in [2, 4] {
            let mut run = Run::new(&tank(Some(side)), split, Params::default());
            run.advance(0.2);
            let before = past(&run, 28);
            run.advance(1.0);
            let area = f64::from(side * side) / 64.0;
            let head = 11.0 / 8.0 - f64::from(side) / 16.0;
            let ideal = area * (2.0 * 9.81 * head).sqrt() * 0.8;
            let share = (past(&run, 28) - before) / ideal;
            assert!((0.45..0.75).contains(&share), "{split:?} {side}: {share}");
        }
    }
}

/// The plane cut that is enough for straight walls takes both sides of a
/// slanted one for one pocket as soon as there is a hole in it.
#[test]
fn a_hole_in_a_slanted_wall_is_as_small_as_it_is() {
    let mut scene = rock(
        [48, 16, 24],
        &[([1, 1, 1], [47, 16, 23])],
        CellBox::new([1, 1, 1], [6, 14, 23]),
    );
    for z in 1..23 {
        for y in 1..16 {
            for x in [z + 6, z + 7] {
                let hole = (3..5).contains(&y) && (11..13).contains(&z);
                scene.grid.set([x, y, z], u8::from(!hole));
            }
        }
    }
    let through = |split| {
        let mut run = Run::new(&scene, split, Params::default());
        run.advance(1.5);
        let mut sum = 0.0;
        run.each_filled(|[x, _, z], share| {
            if x > z + 7 {
                sum += share / 512.0;
            }
        });
        sum
    };
    let fine = through(Split::Blocks(2));
    let rooms = through(Split::Rooms);
    assert!((0.5..1.6).contains(&(rooms / fine)), "{rooms} of {fine}");
    assert!(through(Split::Parted) > 4.0 * fine);
}

/// The hole of 0.8 m in a slab, with the slab and the hole wherever a level's
/// grid happens to put them.
#[test]
fn a_hole_in_a_floor_drains_alike_wherever_it_lies_in_the_cells() {
    let through = |floor: u32, corner: [u32; 2]| {
        let mut scene = rock(
            [40, 40, 32],
            &[([0, 0, 0], [40, 40, 32])],
            CellBox::new([0, floor + 1, 0], [40, floor + 17, 32]),
        );
        let hole = CellBox::new(
            [corner[0], floor, corner[1]],
            [corner[0] + 6, floor + 1, corner[1] + 6],
        );
        scene
            .grid
            .fill(CellBox::new([0, floor, 0], [40, floor + 1, 32]), 1);
        scene.grid.fill(hole, 0);
        let mut run = Run::new(&scene, Split::Rooms, Params::default());
        run.advance(1.5);
        let mut sum = 0.0;
        run.each_filled(|[_, y, _], share| {
            if y < floor as usize {
                sum += share / 512.0;
            }
        });
        sum
    };
    let mut drained = Vec::new();
    for floor in [16, 17, 20, 22, 23] {
        for corner in [[13, 13], [17, 17], [16, 12]] {
            drained.push(through(floor, corner));
        }
    }
    let least = drained.iter().copied().fold(f32::MAX, f32::min);
    let most = drained.iter().copied().fold(0.0, f32::max);
    assert!(least > 1.0 && most < 1.25 * least, "{drained:.2?}");
}

#[test]
fn a_plug_pushes_water_aside_and_loses_none() {
    let mut scene = rock(
        [16, 24, 16],
        &[([1, 1, 1], [15, 11, 15]), ([1, 13, 1], [15, 24, 15])],
        CellBox::new([1, 13, 1], [15, 20, 15]),
    );
    scene.grid.fill(CellBox::new([5, 11, 5], [9, 13, 9]), 0);
    scene.acts = vec![(1.0, Act::Fill(CellBox::new([5, 11, 5], [9, 13, 9]), 1))];
    for split in COARSE {
        let mut run = Run::new(&scene, split, Params::default());
        run.advance(1.5);
        let (_, edited) = run.edited[0];
        assert!(edited.displaced > 0.0, "{split:?}");
        assert_eq!(edited.lost, 0.0, "{split:?}");
        let above = |run: &Run| {
            let mut sum = 0.0;
            run.each_filled(|at, share| sum += if at[1] >= 13 { share } else { 0.0 });
            sum
        };
        let held = above(&run);
        run.advance(3.0);
        assert!((above(&run) - held).abs() < 0.01, "{split:?}");
        assert!(run.balance().abs() < 1.0e-6, "{split:?}");
    }
}

/// A pool behind a sill that runs out over open ground, unloaded in between.
#[test]
fn what_leaves_for_a_field_is_what_the_field_gains_unloaded_or_not() {
    let scene = rock(
        [24, 16, 16],
        &[([1, 1, 1], [24, 16, 15]), ([12, 1, 1], [13, 16, 15])],
        CellBox::new([1, 1, 1], [12, 14, 15]),
    );
    let mut scene = scene;
    scene.grid.fill(CellBox::new([12, 1, 1], [13, 5, 15]), 1);
    let field = WaterGrid::new(6, 2, 1.0, vec![0.1; 12]);
    let mut run = Run::new(&scene, Split::Rooms, Params::default());
    run.join(field);
    run.advance(0.8);
    let before = run.balance();
    run.unload_and_return();
    assert!((run.balance() - before).abs() < 1.0e-9);
    run.advance(12.0);
    assert!(run.balance().abs() < 1.0e-6);
    let beyond = run.beyond.as_ref().expect("joined");
    assert!(beyond.crossed > 0.5);
    assert!((beyond.field.total_volume() - beyond.crossed).abs() < 1.0e-3);
    // The pool still stands as high as the sill.
    let left = surface(&run, [5.0, 2.0, 7.0]);
    assert!((0.6..0.7).contains(&left), "{left}");
}

#[test]
fn still_water_sleeps_until_something_is_cut() {
    let mut scene = rock(
        [32, 16, 8],
        &[([1, 1, 1], [15, 16, 7]), ([17, 1, 1], [31, 16, 7])],
        CellBox::new([1, 1, 1], [15, 9, 7]),
    );
    scene.acts = vec![(3.0, Act::Fill(CellBox::new([15, 2, 2], [17, 5, 5]), 0))];
    let mut run = Run::new(&scene, Split::Rooms, Params::default());
    run.advance(2.9);
    assert_eq!(run.water.awake(), (0, 0));
    assert_eq!(past(&run, 17), 0.0);
    run.advance(4.0);
    assert!(run.water.awake().0 > 0);
    assert!(past(&run, 17) > 0.1);
    // What it stirred up dies down, level on both sides.
    run.advance(120.0);
    assert_eq!(run.water.awake(), (0, 0));
    let [left, right] = [[4.0, 3.0, 4.0], [24.0, 3.0, 4.0]].map(|at| surface(&run, at));
    assert!((left - right).abs() < 0.005, "{left} {right}");
}
