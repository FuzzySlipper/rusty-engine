//! What the water must do in the places it is meant for.

use std::collections::BTreeMap;

use flow_water::{space::Space, Source, Water};
use svc_water::WaterGrid;
use voxel_bodies_fixture::{CellBox, Grid};
use voxel_pockets::{Pockets, Voxels};
use voxel_water_fixture::{
    scenes::{cistern, cistern_times, Act, Scene},
    Run, VOXEL,
};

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

fn surface(run: &mut Run, voxel: [f32; 3]) -> f32 {
    let point = voxel.map(|at| (at + 0.5) * VOXEL);
    let (_, readings) = run.read();
    let sample = readings.sample(&run.pockets, point).expect("open");
    assert!(sample.wet, "{voxel:?} is dry");
    sample.surface.expect("wet").0
}

#[test]
fn two_shafts_joined_under_a_wall_level_out_in_cells_of_any_size() {
    // The wall between them hangs down to the fourth layer.
    let scene = rock(
        [32, 16, 16],
        &[
            ([1, 1, 1], [10, 16, 7]),
            ([10, 1, 1], [13, 5, 7]),
            ([13, 1, 1], [22, 16, 7]),
        ],
        CellBox::new([1, 1, 1], [10, 15, 7]),
    );
    for side in [4, 8, 16] {
        let mut run = Run::with(&scene, side);
        run.advance(40.0);
        let [left, right] = [5.0, 17.0].map(|x| surface(&mut run, [x, 3.0, 3.0]));
        assert!((left - right).abs() < 0.04, "{side}: {left} {right}");
        assert!(run.balance().abs() < 1.0e-6, "{side}");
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
    let past = |run: &Run| run.volume(|[x, _, _]| x >= 28);
    let mut sealed = Run::new(&tank(None));
    sealed.advance(1.0);
    assert_eq!(past(&sealed), 0.0);
    for side in [2, 4] {
        let mut run = Run::new(&tank(Some(side)));
        run.advance(0.2);
        let before = past(&run);
        run.advance(1.0);
        let area = f64::from(side * side) / 64.0;
        let head = 11.0 / 8.0 - f64::from(side) / 16.0;
        let ideal = area * (2.0 * 9.81 * head).sqrt() * 0.8;
        let share = (past(&run) - before) / ideal;
        assert!((0.45..0.75).contains(&share), "{side}: {share}");
    }
}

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
    let mut run = Run::new(&scene);
    run.advance(1.5);
    let through = run.volume(|[x, _, z]| x > z + 7);
    // By nodes of a quarter of a metre, which know the hole as it is: 0.12.
    assert!((0.05..0.2).contains(&through), "{through}");
}

/// The hole of 0.8 m in a slab, with the slab and the hole wherever a level's
/// grid happens to put them.
#[test]
fn a_hole_in_a_floor_drains_alike_wherever_it_lies_in_the_cells() {
    let through = |floor: u32, corner: [u32; 2]| {
        let mut scene = rock(
            [56, 40, 48],
            &[([8, 1, 8], [48, 40, 40])],
            CellBox::new([8, floor + 1, 8], [48, floor + 17, 40]),
        );
        let [x, z] = corner.map(|along| along + 8);
        let slab = CellBox::new([8, floor, 8], [48, floor + 1, 40]);
        scene.grid.fill(slab, 1);
        let hole = CellBox::new([x, floor, z], [x + 6, floor + 1, z + 6]);
        scene.grid.fill(hole, 0);
        let mut run = Run::new(&scene);
        run.advance(1.5);
        run.volume(|[_, y, _]| y < floor as usize)
    };
    let mut drained = Vec::new();
    for floor in [16, 17, 20, 22, 23] {
        for corner in [[13, 13], [17, 17], [16, 12]] {
            drained.push(through(floor, corner));
        }
    }
    let least = drained.iter().copied().fold(f64::MAX, f64::min);
    let most = drained.iter().copied().fold(0.0, f64::max);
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
    let mut run = Run::new(&scene);
    run.advance(1.5);
    let (_, displaced) = run.edited[0];
    assert!(displaced.aside > 0.0);
    assert_eq!(displaced.lost, 0.0);
    let above = |run: &Run| run.volume(|at| at[1] >= 13);
    let held = above(&run);
    run.advance(3.0);
    assert!((above(&run) - held).abs() < 2.0e-5);
    assert!(run.balance().abs() < 1.0e-6);
}

/// A pool behind a sill that runs out over open ground, unloaded in between.
#[test]
fn what_leaves_for_a_field_is_what_the_field_gains_unloaded_or_not() {
    let mut scene = rock(
        [24, 16, 16],
        &[([1, 1, 1], [24, 16, 15]), ([12, 1, 1], [13, 16, 15])],
        CellBox::new([1, 1, 1], [12, 14, 15]),
    );
    scene.grid.fill(CellBox::new([12, 1, 1], [13, 5, 15]), 1);
    let field = WaterGrid::new(6, 2, 1.0, vec![0.1; 12]);
    let mut run = Run::new(&scene);
    run.join(field);
    let had = run.water.volume();
    run.advance(0.8);
    run.unload_and_return();
    run.advance(12.0);
    let (field, crossed) = run.beyond().expect("joined");
    assert!(crossed > 0.5);
    assert!((run.water.volume() + crossed - had).abs() < 1.0e-5);
    assert!((field.total_volume() - crossed).abs() < 1.0e-3);
    // The pool still stands as high as the sill.
    let left = surface(&mut run, [5.0, 2.0, 7.0]);
    assert!((0.6..0.7).contains(&left), "{left}");
}

#[test]
fn a_sea_past_the_edge_comes_in_to_its_own_height_and_goes_out_again() {
    let scene = rock(
        [24, 16, 16],
        &[([1, 1, 1], [24, 16, 15])],
        CellBox::new([0; 3], [0; 3]),
    );
    let mut run = Run::new(&scene);
    let sea = |level| flow_water::Outside {
        min: [3.0, 0.0, 0.0],
        max: [3.0, 2.0, 2.0],
        level,
        account: 7,
        pool: None,
        goes_on: false,
    };
    run.water.set_outside(7, Some(sea(1.2)));
    run.advance(120.0);
    let level = surface(&mut run, [5.0, 2.0, 7.0]);
    assert!((level - 1.2).abs() < 0.01, "{level}");
    let came = -run.water.crossed()[&7];
    assert!((came - run.water.volume()).abs() < 1.0e-6);
    assert_eq!(run.water.awake().0, 0);
    run.water.set_outside(7, None);
    run.advance(160.0);
    assert!(run.water.volume() < 0.05 * came, "{}", run.water.volume());
    assert!(run.balance().abs() < 1.0e-6);
}

/// A wave in a canal of 40 m comes back from a level that stands past the edge,
/// and where the canal goes on it runs out as if the canal were longer.
#[test]
fn a_wave_runs_out_of_a_canal_that_goes_on() {
    const LEVEL: f32 = 1.5;
    // How high it stands 10 m from the edge, twice a second.
    let after = |cells: u32, goes_on| {
        let canal = CellBox::new([1, 1, 1], [8 * cells, 12, 15]);
        let open = [([1, 1, 1], [8 * cells, 24, 15])];
        let mut run = Run::new(&rock([8 * cells, 24, 16], &open, canal));
        let end = flow_water::Outside {
            min: [cells as f32, 0.0, 0.0],
            max: [cells as f32, 3.0, 2.0],
            level: LEVEL.into(),
            account: 0,
            pool: None,
            goes_on,
        };
        run.water.set_outside(1, Some(end));
        let hump = flow_water::Tank {
            min: [1, 1, 1],
            max: [17, 16, 15],
            level: 2.0,
        };
        run.water.fill(&run.pockets, &[hump]);
        let stands = (1..=50).map(|tick| {
            run.advance(f64::from(tick) * 0.5);
            surface(&mut run, [240.0, 5.0, 4.0])
        });
        stands.collect::<Vec<_>>()
    };
    let longer = after(120, false);
    let most = |stands: Vec<f32>| {
        let off = stands.iter().zip(&longer).map(|(one, other)| one - other);
        off.fold(0.0_f32, |most, off| most.max(off.abs()))
    };
    let (back, left) = (most(after(40, false)), most(after(40, true)));
    assert!(back > 0.08, "{back}");
    assert!(left < 0.25 * back, "{left} of {back}");
}

/// A canal of 24 m from edge to edge, still, and after a wave of 2 m3 was let in.
#[test]
fn a_canal_between_two_outsides_rests_with_the_water_it_was_given() {
    const LEVEL: f32 = 1.5;
    for goes_on in [false, true] {
        let canal = CellBox::new([0, 1, 1], [192, 12, 15]);
        let open = [([0, 1, 1], [192, 24, 15])];
        let mut run = Run::new(&rock([192, 24, 16], &open, canal));
        for (id, x) in [(1, 0.0), (2, 24.0)] {
            let end = flow_water::Outside {
                min: [x, 0.0, 0.0],
                max: [x, 3.0, 2.0],
                level: LEVEL.into(),
                account: 0,
                pool: None,
                goes_on,
            };
            run.water.set_outside(id, Some(end));
        }
        let given = run.water.volume();
        run.advance(10.0);
        assert_eq!(run.water.awake().0, 0, "still, goes on: {goes_on}");
        assert!((run.water.volume() - given).abs() < 1.0e-3 * given);

        let wave = flow_water::Tank {
            min: [88, 1, 1],
            max: [104, 16, 15],
            level: 2.0,
        };
        run.water.fill(&run.pockets, &[wave]);
        assert!(run.water.volume() > given + 1.0);
        run.advance(180.0);
        assert_eq!(run.water.awake().0, 0, "after a wave, goes on: {goes_on}");
        let left = run.water.volume();
        assert!((left - given).abs() < 0.01 * given, "{given} {left}");
        assert!(run.balance().abs() < 1.0e-6);
    }
}

#[test]
fn a_puddle_past_the_edge_gives_what_it_has_and_no_more() {
    let scene = rock(
        [24, 16, 16],
        &[([1, 1, 1], [24, 16, 15])],
        CellBox::new([0; 3], [0; 3]),
    );
    let mut run = Run::new(&scene);
    // A quarter of a cubic metre behind an opening of 1.75 m by 1.9 m.
    let (bed, area, has) = (0.5, 0.25, 0.25);
    let pool = flow_water::Pool {
        bed,
        area,
        had: 0.0,
        most: has,
    };
    let puddle = flow_water::Outside {
        min: [3.0, 0.0, 0.0],
        max: [3.0, 2.0, 2.0],
        level: f64::from(bed) + has / area,
        account: 3,
        pool: Some(pool),
        goes_on: false,
    };
    run.water.set_outside(7, Some(puddle));
    for tick in 1..=600 {
        run.advance(f64::from(tick) / 60.0);
        let came = -run.water.crossed()[&3];
        assert!(came < has + 1.0e-6, "{came} at tick {tick}");
    }
    assert!(run.water.volume() > 0.9 * has, "{}", run.water.volume());
}

#[test]
fn a_pump_fills_a_pit_and_a_drain_empties_it_and_both_are_counted() {
    let scene = rock(
        [16, 24, 16],
        &[([1, 1, 1], [15, 24, 15])],
        CellBox::new([0; 3], [0; 3]),
    );
    let mut run = Run::new(&scene);
    let source = |rate| {
        Some(Source {
            min: [6, 2, 6],
            max: [8, 4, 8],
            rate,
        })
    };
    run.water.set_source(&run.pockets, 1, source(0.25));
    run.advance(8.0);
    assert!((run.water.account().given - 2.0).abs() < 1.0e-3);
    assert!((run.water.volume() - 2.0).abs() < 1.0e-3);
    let level = surface(&mut run, [4.0, 1.0, 4.0]);
    // Fourteen by fourteen voxels over a floor at 0.125 m.
    assert!((level - 0.125 - 2.0 / 3.0625).abs() < 0.02, "{level}");
    run.water.set_source(&run.pockets, 1, source(-0.25));
    run.advance(20.0);
    // It takes no more than reaches its foot, and then rests.
    let left = run.water.volume();
    assert!((0.2..0.45).contains(&left), "{left}");
    assert!((run.water.account().taken - 2.0 + left).abs() < 1.0e-3);
    run.advance(60.0);
    assert!(run.water.rests());
}

/// A tank 2 m deep, filled in one piece, in slices, and by two boxes that
/// overlap.
#[test]
fn a_tank_filled_by_many_boxes_is_the_tank_filled_by_one() {
    let whole = CellBox::new([1, 1, 1], [23, 17, 23]);
    let mut scene = rock([24, 24, 24], &[([1, 1, 1], [23, 24, 23])], whole);
    let slices = (1..23).map(|z| CellBox::new([1, 1, z], [23, 17, z + 1]));
    let lapped = [[1, 15], [9, 23]].map(|[from, to]| CellBox::new([from, 1, 1], [to, 17, 23]));
    let fills = [vec![whole], slices.collect(), lapped.to_vec()];
    let mut stood = Vec::new();
    for water in fills {
        scene.water = water;
        let mut run = Run::new(&scene);
        run.advance(1.0);
        assert!(run.water.rests(), "stirs");
        stood.push(run.water.volume());
    }
    let open = 22.0 * 22.0 * 16.0 * 0.125_f64.powi(3);
    println!("{stood:?} of {open}");
    assert!((stood[0] / open - 1.0).abs() < 0.01, "{stood:?}");
    for other in &stood[1..] {
        assert!((other - stood[0]).abs() < 1.0e-3, "{stood:?}");
    }
}

/// Two pits and the flooded tunnel between them, each its own box: the tunnel
/// is pressed by what stands in the pits, however low its own box ends.
#[test]
fn a_flooded_tunnel_filled_box_by_box_is_at_rest() {
    let open = [
        ([1, 17, 1], [15, 40, 15]),
        ([1, 1, 1], [47, 17, 15]),
        ([33, 17, 1], [47, 40, 15]),
    ];
    let mut scene = rock([48, 40, 16], &open, CellBox::new([1, 17, 1], [15, 30, 15]));
    scene.water.push(CellBox::new(open[1].0, open[1].1));
    scene.water.push(CellBox::new([33, 17, 1], [47, 30, 15]));
    let mut run = Run::new(&scene);
    run.advance(1.0);
    assert_eq!(run.water.awake(), (0, 0));
}

#[test]
fn still_water_sleeps_until_something_is_cut() {
    let mut scene = rock(
        [32, 16, 8],
        &[([1, 1, 1], [15, 16, 7]), ([17, 1, 1], [31, 16, 7])],
        CellBox::new([1, 1, 1], [15, 9, 7]),
    );
    scene.acts = vec![(3.0, Act::Fill(CellBox::new([15, 2, 2], [17, 5, 5]), 0))];
    let past = |run: &Run| run.volume(|[x, _, _]| x >= 17);
    let mut run = Run::new(&scene);
    run.advance(2.9);
    assert_eq!(run.water.awake(), (0, 0));
    assert_eq!(past(&run), 0.0);
    run.advance(4.0);
    assert!(run.water.awake().0 > 0);
    assert!(past(&run) > 0.1);
    // What it stirred up dies down, level on both sides.
    run.advance(120.0);
    assert_eq!(run.water.awake(), (0, 0));
    let [left, right] = [[4.0, 3.0, 4.0], [24.0, 3.0, 4.0]].map(|at| surface(&mut run, at));
    assert!((left - right).abs() < 0.005, "{left} {right}");
}

/// What a space says, whatever numbers its nodes and links have.
fn told(space: &Space) -> BTreeMap<String, usize> {
    let mut told = BTreeMap::new();
    let name = |id: u32| {
        let node = space.node(id);
        format!("{:?} {:.3?} {:.4}", node.pocket, node.centre, node.volume)
    };
    for id in 0..space.nodes().len() as u32 {
        if space.nodes()[id as usize].is_some() {
            let bed = space.node(id).bed;
            *told.entry(format!("{} {bed:.3}", name(id))).or_default() += 1;
        }
    }
    for link in space.links().iter().flatten() {
        let ends = link.nodes.map(name);
        let line = format!(
            "{ends:?} {} {:.4} {:.3} {:.3} {:.3?}",
            link.axis, link.area, link.sill, link.lintel, link.entry
        );
        *told.entry(line).or_default() += 1;
    }
    told
}

#[test]
fn a_place_that_was_edited_is_the_place_read_again() {
    let mut run = Run::new(&cistern());
    run.advance(28.0);
    assert_eq!(run.edited.len(), 5);
    let again = read_again(&run);
    let (edited, again) = (told(run.water.space()), told(&again));
    for line in edited
        .keys()
        .filter(|line| !again.contains_key(*line))
        .take(4)
    {
        println!("only edited {line}");
    }
    for line in again
        .keys()
        .filter(|line| !edited.contains_key(*line))
        .take(4)
    {
        println!("only again  {line}");
    }
    assert!(edited == again);
}

/// The voxels of a run, read as if for the first time.
fn read_again(run: &Run) -> Space {
    let size = run.grid.dims.map(|edge| edge as usize);
    let mut voxels = Voxels::filled(size, 0);
    for (index, &material) in run.grid.cells.iter().enumerate() {
        voxels.set(run.grid.cell(index).map(|at| at as usize), material);
    }
    let pockets = Pockets::read(&voxels, run.pockets.side());
    Water::new(&pockets, f64::from(VOXEL)).space().clone()
}

/// What an opening's stream pays hangs on walls some way off: a chamber dug
/// about the mouth of a tunnel changes the tunnel, though none of the
/// tunnel's own cells do.
#[test]
fn digging_beside_an_opening_changes_what_it_takes_from_its_stream() {
    let water = CellBox::new([0, 8, 8], [8, 9, 16]);
    let mut run = Run::new(&rock([32, 24, 24], &[([0, 8, 8], [32, 16, 16])], water));
    let mouth = |space: &Space| {
        let links = space.links().iter().flatten();
        let mut at = links.filter(|link| link.axis == 0 && link.min == [2.0, 1.0, 1.0]);
        at.next()
            .expect("an opening from the second cell to the third")
            .entry
    };
    assert_eq!(mouth(run.water.space()), [0.5, 0.5]);
    let (dug, cross) = ([8, 0, 8], [8, 8, 0]);
    run.perform(&Act::Fill(CellBox::new(dug, [16, 24, 16]), 0));
    run.perform(&Act::Fill(CellBox::new(cross, [16, 16, 24]), 0));
    let entry = mouth(run.water.space());
    assert!(entry[0] > 0.6, "{entry:?}");
    assert_eq!(told(run.water.space()), told(&read_again(&run)));
}

/// Whatever is dug and built where, one edit after another.
#[test]
fn a_place_edited_at_random_is_the_place_read_again() {
    let mut run = Run::new(&rock(
        [40, 32, 40],
        &[([4, 4, 4], [30, 14, 36]), ([12, 14, 12], [20, 30, 20])],
        CellBox::new([4, 4, 4], [30, 8, 36]),
    ));
    let mut seed = 12302_u32;
    let mut next = |below: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) % below
    };
    for turn in 0..60 {
        let min = [next(38), next(30), next(38)];
        let max = [40, 32, 40];
        let max = std::array::from_fn(|k| (min[k] + 1 + next(10)).min(max[k]));
        let material = u8::from(next(3) == 0);
        run.perform(&Act::Fill(CellBox::new(min, max), material));
        assert!(
            told(run.water.space()) == told(&read_again(&run)),
            "after edit {turn}, {min:?} to {max:?} of {material}"
        );
        run.advance(run.time() + 0.05);
        let [edited, anew] = run.bodies();
        assert!(edited == anew, "where water stands after edit {turn}");
    }
}

/// A large place's openings are read by many threads, and those of an edit by
/// one.
#[test]
fn a_place_set_up_by_many_threads_is_as_one_sets_it_up() {
    const SIDE: usize = 4;
    let size = [20 * SIDE, 4 * SIDE, 20 * SIDE];
    let mut voxels = Voxels::filled(size, 0);
    let dry = Pockets::read(&voxels, SIDE);
    let mut by_one = Water::new(&dry, f64::from(VOXEL));
    for at in 0..size.iter().product() {
        let [x, y, z] = voxels.place(at);
        if x % 11 == 0 && z % 7 > 1 || y == 9 && x * z % 5 != 0 {
            voxels.set([x, y, z], 1);
        }
    }
    let mut pockets = dry.clone();
    let change = pockets.edit(&voxels, 0..dry.cell_count() as u32);
    by_one.edit(&dry, &pockets, &change);
    let by_many = Water::new(&pockets, f64::from(VOXEL));
    assert!(told(by_many.space()) == told(by_one.space()));
}

/// The same shot through the floor of the same reservoir, wherever the
/// building stands in the cells.
#[test]
fn the_reservoir_drains_alike_wherever_the_building_stands() {
    let moved = (0..8).map(|by| [by, by * 3 % 8, by * 5 % 8]);
    let moved = moved.chain([[4, 0, 0], [0, 4, 0], [0, 1, 0], [0, 6, 0]]);
    let drained: Vec<f64> = std::thread::scope(|scope| {
        let runs: Vec<_> = moved
            .map(|by| {
                scope.spawn(move || {
                    let mut run = Run::new(&cistern().shifted(by));
                    run.advance(cistern_times::BREACH - 0.05);
                    let before = run.rooms()[0];
                    run.advance(cistern_times::PLUG);
                    before - run.rooms()[0]
                })
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("a run"))
            .collect()
    });
    let least = drained.iter().copied().fold(f64::MAX, f64::min);
    let most = drained.iter().copied().fold(0.0, f64::max);
    assert!(least > 27.0 && most < least * 1.15, "{drained:.2?}");
}

/// What presses on a pool from one end more than from the other shoves it that
/// way, and none of it is lost.
#[test]
fn a_shove_sends_a_pool_to_its_far_end() {
    let scene = rock(
        [48, 24, 16],
        &[([1, 1, 1], [47, 24, 15])],
        CellBox::new([1, 1, 1], [47, 9, 15]),
    );
    let mut run = Run::new(&scene);
    run.advance(1.0);
    let ends = |run: &mut Run| [3.0, 43.0].map(|x| surface(run, [x, 2.0, 7.0]));
    let [near, far] = ends(&mut run);
    assert!((near - far).abs() < 0.01, "{near} {far}");
    let pushes: Vec<_> = (1..47).map(|x| ([x, 2, 7], [1500.0, 0.0, 0.0])).collect();
    run.water.shove(&run.pockets, &pushes);
    run.advance(1.7);
    let [near, far] = ends(&mut run);
    assert!(far - near > 0.2, "{near} {far}");
    assert!(run.balance().abs() < 1.0e-6);
}
