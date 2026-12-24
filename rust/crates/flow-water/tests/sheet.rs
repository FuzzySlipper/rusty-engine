//! The drawn surface against the water it is made from.

use std::collections::HashMap;

use flow_water::{run::Run, scenes::cistern, sheet::Sheet, skin::Mesh, space::Split, Params};

fn at(seconds: f64) -> (Run, Sheet, Mesh) {
    let mut run = Run::new(&cistern(), Split::Rooms, Params::default());
    run.advance(seconds);
    let mut sheet = Sheet::new(&run.space, &run.grid);
    let mesh = sheet.of(&run.space, &run.water);
    (run, sheet, mesh)
}

/// The level surface's triangles.
fn triangles(mesh: &Mesh) -> impl Iterator<Item = [[f32; 3]; 3]> + '_ {
    let point = |i: u32| std::array::from_fn(|k| mesh.positions[i as usize * 3 + k]);
    (mesh.indices[..mesh.surface].as_chunks::<3>().0.iter()).map(move |t| t.map(point))
}

#[test]
fn still_water_is_one_plane_as_wide_as_the_reservoir() {
    let (run, sheet, mesh) = at(0.5);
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
    // Nothing pours and the glass shows one side of it.
    assert!(sheet.splashes.is_empty());
    assert!(mesh.indices.len() > mesh.surface);
}

#[test]
fn moving_water_has_no_crack_between_two_cells() {
    for seconds in [3.0, 6.0, 12.0, 18.0] {
        let (run, _, mesh) = at(seconds);
        // Where cells meet, each draws its own points: those on one spot stand
        // on one height, or a wall or a fall is between them.
        let mut spots: HashMap<[i32; 2], Vec<f32>> = HashMap::new();
        for point in triangles(&mesh).flatten() {
            let spot = [point[0], point[2]].map(|at| (at * 1024.0).round() as i32);
            spots.entry(spot).or_default().push(point[1]);
        }
        let (mut met, mut apart) = (0, 0);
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
        let awake = run.water.awake().0;
        assert!(met > 1_000, "{met} at {seconds} with {awake} awake");
        assert!(apart * 200 < met, "{apart} of {met} apart at {seconds}");
    }
}

#[test]
fn a_point_is_under_the_drawn_water_where_the_water_says_so() {
    let (run, sheet, _) = at(18.0);
    let (mut asked, mut agreed) = (0, 0);
    for x in 0..150 {
        for y in 0..100 {
            let point = [0.05 + x as f32 * 0.1, 0.05 + y as f32 * 0.1, 1.7];
            let Some(sample) = run.water.sample(&run.space, point) else {
                continue;
            };
            asked += 1;
            agreed += usize::from(sample.wet == sheet.wets(&run.space, point));
        }
    }
    // They differ within the slope that a patch gives a level.
    assert!(agreed * 100 > asked * 98, "{agreed} of {asked}");
}
