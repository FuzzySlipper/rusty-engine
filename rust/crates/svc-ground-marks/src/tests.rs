use std::sync::Arc;

use super::*;

const LEVEL: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

fn boxed(at: [f64; 3], half: [f32; 3], sink: f32) -> Press {
    Press {
        ground: 1,
        shape: Shape::Box,
        at,
        from: None,
        turn: LEVEL,
        half,
        normal: [0.0, 1.0, 0.0],
        sink,
    }
}

fn marks(rim: f32, slope: f32) -> GroundMarks {
    let mut marks = GroundMarks::new(Grid::default());
    marks.set_ground(1, Ground { rim, slope });
    marks
}

/// The volume pressed down and heaped up, cubic metres.
fn volumes(marks: &GroundMarks) -> (f64, f64) {
    let area = marks.grid.cell_size * marks.grid.cell_size;
    marks
        .read_area(0.0, [-400, -400], 800, 800)
        .iter()
        .fold((0.0, 0.0), |(down, up), mark| {
            let [pressed, rim] = [mark.pressed, mark.rim].map(|v| f64::from(v) * area);
            (down + pressed, up + rim)
        })
}

#[test]
fn a_box_goes_in_flat_and_its_sides_stand_as_steep_as_the_ground_does() {
    let mut marks = marks(0.0, 0.5);
    let pressed = marks
        .press(&boxed([0.0, 3.0, 0.0], [0.2, 0.1, 0.4], 0.1))
        .unwrap();
    assert!((marks.read(0.0, 3.0, 0.0).pressed - 0.1).abs() < 0.001);
    assert!((marks.read(0.15, 3.0, -0.35).pressed - 0.1).abs() < 0.001);
    // A tenth down over a fifth of a metre.
    let beside = marks.read(0.3, 3.0, 0.0).pressed;
    assert!((beside - 0.05).abs() < 0.015, "{beside}");
    assert_eq!(marks.read(0.45, 3.0, 0.0), Mark::default());
    assert_eq!(marks.read(0.0, 3.0, 0.0).ground, 1);
    let (down, up) = volumes(&marks);
    assert!((down - pressed.volume).abs() < 1e-4);
    assert_eq!(up, 0.0);
    // The same again presses nothing more.
    let again = marks
        .press(&boxed([0.0, 3.0, 0.0], [0.2, 0.1, 0.4], 0.1))
        .unwrap();
    assert!(again.volume < 1e-5, "{again:?}");
}

#[test]
fn what_is_pressed_out_heaps_up_beside_the_mark() {
    let mut marks = marks(0.5, 2.0);
    let pressed = marks
        .press(&boxed([0.0; 3], [0.15, 0.1, 0.3], 0.08))
        .unwrap();
    let (down, up) = volumes(&marks);
    assert!((down - pressed.volume).abs() < 1e-4);
    assert!(up > 0.35 * down && up < 0.55 * down, "{up} of {down}");
    let area = marks.read_area(0.0, [-40, -40], 80, 80);
    let highest = area.iter().fold(0.0_f32, |high, mark| high.max(mark.rim));
    assert!(highest > 0.01 && highest <= 0.08 * 0.6, "{highest}");
    // Nothing heaps up in the mark.
    assert_eq!(marks.read(0.0, 0.0, 0.0).rim, 0.0);
}

#[test]
fn a_wheel_rolled_in_steps_leaves_one_even_rut() {
    // Lying on its side: its axle along x.
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let wheel = |from: f64, to: f64| Press {
        ground: 1,
        shape: Shape::Cylinder,
        at: [0.0125, 0.0, to],
        from: Some([0.0125, 0.0, from]),
        turn: [0.0, 0.0, half, half],
        half: [0.5, 0.05, 0.5],
        normal: [0.0, 1.0, 0.0],
        sink: 0.06,
    };
    let mut stepped = marks(0.3, 2.0);
    for step in 0..120 {
        stepped
            .press(&wheel(f64::from(step) * 0.025, f64::from(step + 1) * 0.025))
            .unwrap();
    }
    let along: Vec<f32> = (20..100)
        .map(|z| stepped.read(0.0125, 0.0, f64::from(z) * 0.025).pressed)
        .collect();
    let (low, high) = along
        .iter()
        .fold((f32::MAX, 0.0_f32), |(l, h), v| (l.min(*v), h.max(*v)));
    assert!(low > 0.058 && high < 0.061, "{low} to {high}");
    // As one sweep over the same way does.
    let mut once = marks(0.3, 2.0);
    once.press(&wheel(0.0, 3.0)).unwrap();
    for x in -8..8 {
        let at = f64::from(x) * 0.025 + 0.01;
        let (a, b) = (stepped.read(at, 0.0, 1.5), once.read(at, 0.0, 1.5));
        assert!((a.pressed - b.pressed).abs() < 0.003, "{x}: {a:?} {b:?}");
    }
    // Its rims stand on both sides and none lies in it.
    let rim = |x: f64| {
        (0..12)
            .map(|i| stepped.read(x * (0.07 + f64::from(i) * 0.01), 0.0, 1.5).rim)
            .fold(0.0_f32, f32::max)
    };
    assert!(rim(1.0) > 0.005 && rim(-1.0) > 0.005);
    assert_eq!(stepped.read(0.0125, 0.0, 1.5).rim, 0.0);
}

#[test]
fn a_stamp_leaves_its_relief_turned_as_it_is() {
    // A sole with a gap across its middle.
    let stamp = Arc::new(Stamp {
        across: 1,
        along: 3,
        relief: vec![0.0, f32::NAN, 0.0],
    });
    let press = |turn| Press {
        shape: Shape::Stamp(stamp.clone()),
        turn,
        ..boxed([0.0; 3], [0.1, 0.0, 0.3], 0.05)
    };
    let mut marks = marks(0.0, 4.0);
    marks.press(&press(LEVEL)).unwrap();
    assert!(marks.read(0.0, 0.0, 0.2).pressed > 0.049);
    assert_eq!(marks.read(0.0, 0.0, 0.01).pressed, 0.0);
    // A quarter turn about the vertical lays its length along x.
    marks.clear();
    let half = std::f32::consts::FRAC_1_SQRT_2;
    marks.press(&press([0.0, half, 0.0, half])).unwrap();
    assert!(marks.read(0.2, 0.0, 0.0).pressed > 0.049);
    assert_eq!(marks.read(0.0, 0.0, 0.2).pressed, 0.0);
}

#[test]
fn a_sole_s_toe_and_its_left_side_lie_where_it_faces() {
    // Only the left half of its toe touches.
    let mut relief = vec![f32::NAN; 2 * 4];
    relief[0] = 0.0;
    let stamp = Arc::new(Stamp {
        across: 2,
        along: 4,
        relief,
    });
    let mut marks = marks(0.0, 8.0);
    for degrees in [0.0_f64, 35.0, 90.0, 160.0, 215.0, 270.0, 340.0] {
        // Turned about the vertical, its toe at −z before.
        let (sin, cos) = degrees.to_radians().sin_cos();
        let half = (degrees as f32).to_radians() / 2.0;
        let (toward, left) = ([-sin, -cos], [-cos, sin]);
        marks.clear();
        marks
            .press(&Press {
                shape: Shape::Stamp(stamp.clone()),
                turn: [0.0, half.sin(), 0.0, half.cos()],
                ..boxed([0.0; 3], [0.2, 0.0, 0.4], 0.05)
            })
            .unwrap();
        let pressed = |toe: f64, side: f64| {
            let at = [0, 1].map(|axis| toward[axis] * toe + left[axis] * side);
            marks.read(at[0], 0.0, at[1]).pressed
        };
        assert!(pressed(0.3, 0.1) > 0.049, "{degrees}");
        for (toe, side) in [(0.3, -0.1), (-0.3, 0.1), (-0.3, -0.1)] {
            assert_eq!(pressed(toe, side), 0.0, "{degrees}: {toe} {side}");
        }
    }
}

#[test]
fn a_long_body_presses_its_whole_length_however_it_is_turned() {
    // Its length, y, comes to lie along x: about x + y − z by 120 degrees.
    let half = [0.1, 0.6, 0.1];
    let turn = [0.5, 0.5, -0.5, 0.5];
    for shape in [
        Shape::Box,
        Shape::Cylinder,
        Shape::Capsule,
        Shape::Ellipsoid,
    ] {
        let mut marks = marks(0.0, 8.0);
        marks
            .press(&Press {
                shape: shape.clone(),
                turn,
                ..boxed([0.0; 3], half, 0.05)
            })
            .unwrap();
        for x in [-0.4, 0.0, 0.4] {
            assert!(marks.read(x, 0.0, 0.0).pressed > 0.01, "{shape:?} {x}");
        }
        assert_eq!(marks.read(0.0, 0.0, 0.4).pressed, 0.0, "{shape:?}");
    }
}

#[test]
fn a_ball_and_a_lying_capsule_go_in_by_their_undersides() {
    let mut marks = marks(0.0, 4.0);
    let ball = Press {
        shape: Shape::Ellipsoid,
        ..boxed([0.0; 3], [0.5; 3], 0.1)
    };
    marks.press(&ball).unwrap();
    // The cap of a ball of radius 0.5 a tenth deep is 0.3 out.
    assert!((marks.read(0.0, 0.0, 0.0).pressed - 0.1).abs() < 0.002);
    let part = marks.read(0.2, 0.0, 0.0).pressed;
    let truth = 0.1 - (0.5 - (0.25_f32 - 0.2 * 0.2).sqrt());
    assert!((part - truth).abs() < 0.012, "{part} {truth}");
    marks.clear();
    // Its axis along z: a body lying.
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let lying = Press {
        shape: Shape::Capsule,
        turn: [half, 0.0, 0.0, half],
        ..boxed([0.0; 3], [0.2, 0.6, 0.2], 0.1)
    };
    marks.press(&lying).unwrap();
    assert!((marks.read(0.0, 0.0, 0.5).pressed - 0.1).abs() < 0.002);
    assert_eq!(marks.read(0.5, 0.0, 0.0).pressed, 0.0);
}

#[test]
fn a_box_lying_on_a_slope_goes_in_evenly() {
    // Turned a quarter radian about z, on ground that rises as it does.
    let angle = 0.25_f32;
    let mut marks = marks(0.0, 4.0);
    marks
        .press(&Press {
            turn: [0.0, 0.0, (angle / 2.0).sin(), (angle / 2.0).cos()],
            normal: [-angle.sin(), angle.cos(), 0.0],
            ..boxed([0.0; 3], [0.4, 0.1, 0.2], 0.05)
        })
        .unwrap();
    for x in [-0.3, 0.0, 0.3] {
        let pressed = marks.read(x, 0.0, 0.0).pressed;
        assert!((pressed - 0.05).abs() < 0.003, "{x}: {pressed}");
    }
}

#[test]
fn a_mark_fills_with_what_is_laid_in_its_own_ground() {
    let mut marks = marks(0.2, 2.0);
    marks
        .press(&boxed([0.0; 3], [0.15, 0.1, 0.3], 0.08))
        .unwrap();
    marks.fill(2, 1.0);
    assert!((marks.read(0.0, 0.0, 0.0).pressed - 0.08).abs() < 0.001);
    marks.fill(1, 0.03);
    // Read at once, and the same worked out.
    assert!((marks.read(0.0, 0.0, 0.0).pressed - 0.05).abs() < 0.001);
    marks.changes();
    assert!(!marks.settle(usize::MAX));
    assert!((marks.read(0.0, 0.0, 0.0).pressed - 0.05).abs() < 0.001);
    assert!(!marks.changes().is_empty());
    marks.fill(1, 0.06);
    marks.settle(usize::MAX);
    assert_eq!(marks.tiles(), 0);
    // The tiles it had are said to be gone.
    assert!(marks.changes().iter().all(|(_, tile)| tile.is_none()));
}

#[test]
fn a_press_after_snow_fell_does_not_fill_the_marks_beside_it_twice() {
    let mut marks = marks(0.0, 4.0);
    marks
        .press(&boxed([0.3, 0.0, 0.3], [0.1, 0.1, 0.1], 0.08))
        .unwrap();
    marks.fill(1, 0.03);
    marks
        .press(&boxed([1.0, 0.0, 1.0], [0.1, 0.1, 0.1], 0.08))
        .unwrap();
    assert!((marks.read(0.3, 0.0, 0.3).pressed - 0.05).abs() < 0.001);
    assert!((marks.read(1.0, 0.0, 1.0).pressed - 0.08).abs() < 0.001);
}

#[test]
fn marks_on_a_bridge_and_under_it_are_apart() {
    let mut marks = GroundMarks::new(Grid {
        level_height: 4.0,
        ..Grid::default()
    });
    let half = [0.1, 0.1, 0.1];
    marks.press(&boxed([0.0, 1.0, 0.0], half, 0.02)).unwrap();
    marks.press(&boxed([0.0, 6.0, 0.0], half, 0.05)).unwrap();
    assert!((marks.read(0.0, 1.2, 0.0).pressed - 0.02).abs() < 0.001);
    assert!((marks.read(0.0, 5.5, 0.0).pressed - 0.05).abs() < 0.001);
    // One pressed by the edge of a level is on both.
    marks.press(&boxed([5.0, 3.9, 0.0], half, 0.03)).unwrap();
    assert_eq!(marks.read(5.0, 3.8, 0.0), marks.read(5.0, 4.1, 0.0));
}

#[test]
fn the_tiles_pressed_longest_ago_go_first() {
    let mut marks = GroundMarks::new(Grid {
        most_tiles: 3,
        ..Grid::default()
    });
    for tile in 0..5 {
        let x = (f64::from(tile) + 0.5) * marks.grid().tile_size();
        marks
            .press(&boxed([x, 0.0, 0.8], [0.1, 0.1, 0.1], 0.05))
            .unwrap();
    }
    assert_eq!(marks.tiles(), 3);
    assert_eq!(marks.read(0.8, 0.0, 0.8), Mark::default());
    assert!(marks.read(4.5 * 1.6, 0.0, 0.8).pressed > 0.04);
}

#[test]
fn a_capture_brings_every_mark_back() {
    let mut marks = marks(0.3, 1.0);
    marks
        .press(&boxed([-0.1, 0.0, 0.1], [0.3, 0.1, 0.5], 0.09))
        .unwrap();
    marks.fill(1, 0.0105);
    let bytes = marks.capture();
    let mut other = GroundMarks::new(Grid::default());
    assert!(other.restore(&bytes));
    let area = |marks: &GroundMarks| marks.read_area(0.0, [-64, -64], 128, 128);
    assert_eq!(area(&marks), area(&other));
    assert_eq!(other.changes().len(), other.tiles());
    // Not another grid's, nor part of one.
    let mut coarse = GroundMarks::new(Grid {
        cell_size: 0.05,
        ..Grid::default()
    });
    assert!(!coarse.restore(&bytes));
    assert!(!other.restore(&bytes[..bytes.len() - 8]));
    assert_eq!(area(&marks), area(&other));
}

#[test]
fn marks_run_on_across_tiles_far_from_the_grid_s_origin() {
    let far = 3_000_000.0 * 1.6;
    let mut marks = marks(0.2, 2.0);
    marks
        .press(&boxed([far, 0.0, -far], [0.2, 0.1, 0.2], 0.05))
        .unwrap();
    for (x, z) in [(-0.1, -0.1), (0.1, -0.1), (-0.1, 0.1), (0.1, 0.1)] {
        let pressed = marks.read(far + x, 0.0, -far + z).pressed;
        assert!((pressed - 0.05).abs() < 0.001, "{pressed}");
    }
    assert_eq!(marks.tiles(), 4);
}
