//! The drawn surface against the water it is made from.

use std::collections::HashMap;

use flow_water::{Mesh, Readings, Source};
use voxel_bodies_fixture::{CellBox, Grid};
use voxel_water_fixture::{
    scenes::{cistern, Scene},
    Run, VOXEL,
};

fn at(seconds: f64) -> (Run, Readings, Mesh) {
    let mut run = Run::new(&cistern());
    run.advance(seconds);
    let (mesh, readings) = run.read();
    (run, readings, mesh)
}

/// The level surface's triangles.
fn triangles(mesh: &Mesh) -> impl Iterator<Item = [[f32; 3]; 3]> + '_ {
    let point = |i: u32| mesh.positions[i as usize];
    (mesh.indices[..mesh.surface].as_chunks::<3>().0.iter()).map(move |t| t.map(point))
}

#[test]
fn still_water_is_one_plane_as_wide_as_the_reservoir() {
    let (run, readings, mesh) = at(0.5);
    let mut area = 0.0;
    let mut heights = (f32::MAX, f32::MIN);
    for [a, b, c] in triangles(&mesh) {
        area += 0.5 * ((b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]));
        for [_, y, _] in [a, b, c] {
            heights = (heights.0.min(y), heights.1.max(y));
        }
    }
    assert!(heights.1 - heights.0 < 1.0e-3, "{heights:?}");
    let under = run.water.volume() as f32 / area;
    // Straight walls and a flat floor at 7.75 m.
    assert!(
        (heights.0 - 7.75 - under).abs() < 0.01,
        "{heights:?} over {under}"
    );
    // Nothing streams and the glass shows one side of it.
    assert!(readings.streams.is_empty());
    assert!(mesh.sides > mesh.surface);
    assert_eq!(mesh.indices.len(), mesh.sides);
}

#[test]
fn moving_water_has_no_crack_between_two_cells() {
    let (mut met, mut apart) = (0, 0);
    for seconds in 3..28 {
        let (_, _, mesh) = at(f64::from(seconds));
        // Where cells meet, each draws its own points: those on one spot stand
        // on one height, or a wall or a fall is between them.
        let mut spots: HashMap<[i32; 2], Vec<f32>> = HashMap::new();
        for point in triangles(&mesh).flatten() {
            let spot = [point[0], point[2]].map(|at| (at * 1024.0).round() as i32);
            spots.entry(spot).or_default().push(point[1]);
        }
        for heights in spots.values_mut() {
            heights.sort_unstable_by(f32::total_cmp);
            for pair in heights.windows(2) {
                // Another water of the same column.
                if pair[1] - pair[0] > 0.5 {
                    continue;
                }
                met += 1;
                apart += usize::from(pair[1] - pair[0] > 0.01);
            }
        }
    }
    // For a moment more are, where a front goes over an edge.
    assert!(met > 200_000 && apart * 250 < met, "{apart} of {met} apart");
}

#[test]
fn a_point_is_under_water_where_the_nodes_say_so() {
    let (run, readings, _) = at(18.0);
    let space = run.water.space();
    let (mut asked, mut agreed) = (0, 0);
    for x in 0..150 {
        for y in 0..100 {
            let point = [0.05 + x as f32 * 0.1, 0.05 + y as f32 * 0.1, 1.7];
            let Some(sample) = readings.sample(&run.pockets, point) else {
                continue;
            };
            let voxel = space.voxel_at(point).expect("in the place");
            let node = space.id(run.pockets.pocket_at(voxel).expect("open"));
            let wet = run.water.falling(node) <= 0.5 && point[1] < run.water.level(node);
            asked += 1;
            agreed += usize::from(sample.wet == wet);
        }
    }
    // They differ within the slope that a patch gives a level.
    assert!(agreed * 100 > asked * 98, "{agreed} of {asked}");
}

#[test]
fn what_pours_is_told_with_where_it_strikes() {
    let (_, readings, mesh) = at(3.0);
    assert!(mesh.indices.len() > mesh.sides);
    // Through the reservoir's floor, down to the passage's.
    let most = (readings.streams.iter()).max_by(|a, b| a.flow.total_cmp(&b.flow));
    let most = most.expect("a breach");
    println!("{:?}", readings.streams);
    assert!(most.strikes && most.flow > 1.0, "{most:?}");
    assert!((7.4..7.8).contains(&most.from[1]), "{most:?}");
    assert!((4.8..5.6).contains(&most.to[1]), "{most:?}");
    assert!((4.0..9.0).contains(&most.speed), "{most:?}");
}

/// Both sides of a sill a voxel over the floor of its cell are one node, whose
/// water leaves by that floor.
#[test]
fn water_over_a_sill_falls_from_the_sill() {
    for (sill, rate) in [(8, 1.0), (9, 0.3), (9, 1.0), (9, 2.0), (10, 1.0), (12, 1.0)] {
        let mut grid = Grid::filled([48, 32, 32], 1);
        grid.fill(CellBox::new([1, 1, 1], [47, 25, 31]), 0);
        grid.fill(CellBox::new([12, 1, 1], [13, 25, 31]), 1);
        grid.fill(CellBox::new([12, sill, 4], [13, 20, 28]), 0);
        let mut run = Run::new(&Scene {
            name: "sill",
            grid,
            water: vec![CellBox::new([1, 1, 1], [12, sill, 31])],
            acts: vec![],
            rooms: vec![],
            seconds: 1.0,
        });
        let source = Source {
            min: [2, sill as usize, 6],
            max: [4, sill as usize + 2, 26],
            rate,
        };
        run.water.set_source(&run.pockets, 1, Some(source));
        for tick in 0..60 {
            run.advance(2.0 + f64::from(tick) * 0.05);
            let (_, readings) = run.read();
            let streams = &readings.streams;
            let from_sill = |at: f32| (0.0..0.4).contains(&(at - sill as f32 * VOXEL));
            assert!(
                !streams.is_empty() && streams.iter().all(|stream| from_sill(stream.from[1])),
                "{rate} m3/s over a sill at {sill}: {streams:?}"
            );
            // To the floor outside, or to the water on it. Trickles aside.
            let mut falls = streams.iter().filter(|stream| stream.flow > 0.02);
            assert!(
                falls.all(|fall| fall.strikes && fall.to[0] > 13.0 * VOXEL && fall.to[1] < 0.8),
                "{rate} m3/s over a sill at {sill}, {:.2} s: {streams:?}",
                run.time()
            );
        }
    }
}

#[test]
fn water_out_of_part_of_a_window_falls_from_its_sill() {
    // Beside the opening the wall goes on, so what runs out also runs along it
    // in the air, from cell to cell.
    for sill in [9u32, 10, 11] {
        for wall in [10u32, 12, 14] {
            for (from, to) in [(4u32, 28u32), (2, 11), (8, 16), (9, 13), (12, 30)] {
                let mut grid = Grid::filled([48, 32, 32], 1);
                grid.fill(CellBox::new([1, 1, 1], [47, 25, 31]), 0);
                grid.fill(CellBox::new([wall, 1, 1], [wall + 1, 25, 31]), 1);
                grid.fill(CellBox::new([wall, sill, from], [wall + 1, 20, to]), 0);
                let mut run = Run::new(&Scene {
                    name: "window",
                    grid,
                    water: vec![CellBox::new([1, 1, 1], [wall, sill, 31])],
                    acts: vec![],
                    rooms: vec![],
                    seconds: 1.0,
                });
                let source = Source {
                    min: [2, sill as usize, 6],
                    max: [4, sill as usize + 2, 26],
                    rate: 0.8,
                };
                run.water.set_source(&run.pockets, 1, Some(source));
                for tick in 0..12 {
                    run.advance(2.0 + f64::from(tick) * 0.25);
                    let (_, readings) = run.read();
                    let at = format!(
                        "sill {sill}, wall {wall}, {from}..{to}, {:.2} s",
                        run.time()
                    );
                    assert!(!readings.streams.is_empty(), "nothing falls: {at}");
                    for stream in readings.streams.iter().filter(|it| it.flow > 0.02) {
                        let low = sill as f32 * VOXEL - 0.01;
                        assert!(
                            stream.from[1] >= low,
                            "hangs loose: {at}, {:?}",
                            stream.from
                        );
                    }
                }
            }
        }
    }
}
