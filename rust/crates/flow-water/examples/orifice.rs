//! The discharge coefficient of a hole in a tank's floor and wall, on each
//! way of splitting the cells: 0.61 for a sharp edge.
use flow_water::space::Split;
use flow_water::{run::Run, scenes::Scene, Params};
use voxel_bodies_fixture::{CellBox, Grid};
fn main() {
    let splits: Vec<Split> = if std::env::args().nth(1).is_some() {
        vec![Split::Rooms, Split::Parted, Split::Pockets]
    } else {
        vec![
            Split::Rooms,
            Split::Blocks(4),
            Split::Blocks(2),
            Split::Blocks(1),
        ]
    };
    std::thread::scope(|scope| {
        for split in splits {
            scope.spawn(move || {
                let mut line = format!("{split:?}");
                for (floor, side) in [
                    (true, 2),
                    (true, 4),
                    (true, 6),
                    (true, 8),
                    (false, 2),
                    (false, 4),
                    (false, 6),
                    (false, 8),
                ] {
                    // A tank 4 x 3 x 4 m, the slab 1 voxel thick inside a cell.
                    let dims = [32 + 8, 32, 32];
                    let mut grid = Grid::filled(dims, 1);
                    let mid = 16 - side / 2;
                    grid.fill(CellBox::new([0, 11, 0], [32, 32, 32]), 0);
                    if floor {
                        grid.fill(
                            CellBox::new([mid, 10, mid], [mid + side, 11, mid + side]),
                            0,
                        );
                        grid.fill(CellBox::new([0, 0, 0], [32, 10, 32]), 0);
                    } else {
                        grid.fill(CellBox::new([32, 0, 0], [40, 32, 32]), 0);
                        grid.fill(CellBox::new([35, 0, 0], [36, 32, 32]), 1);
                        grid.fill(CellBox::new([32, 11, 0], [35, 32, 32]), 0);
                        grid.fill(CellBox::new([35, 13, mid], [36, 13 + side, mid + side]), 0);
                    }
                    let end = if floor { 32 } else { 35 };
                    let scene = Scene {
                        name: "tank",
                        grid,
                        water: vec![CellBox::new([0, 11, 0], [end, 28, 32])],
                        acts: vec![],
                        rooms: vec![],
                        seconds: 2.0,
                    };
                    let params = if split == Split::Blocks(1) {
                        Params {
                            give: 0.012,
                            ..Params::default()
                        }
                    } else {
                        Params::default()
                    };
                    let mut run = Run::new(&scene, split, params);
                    let tank = |run: &Run| {
                        let mut sum = 0.0;
                        run.each_filled(|[x, y, _], share| {
                            if y >= 11 && x < end as usize {
                                sum += f64::from(share)
                            }
                        });
                        sum / 512.0
                    };
                    let area = f64::from(side * side) / 64.0;
                    let surface = f64::from(end * 32) / 64.0;
                    run.advance(0.7);
                    let (before, start) = (tank(&run), run.water.time());
                    run.advance(1.5);
                    let (after, stop) = (tank(&run), run.water.time());
                    let deep = (before + after) / 2.0 / surface;
                    let head = if floor {
                        deep
                    } else {
                        deep - 0.25 - f64::from(side) / 16.0
                    };
                    let q = (before - after) / (stop - start);
                    line += &format!(
                        "  {}{side}: {:.2}",
                        if floor { "floor" } else { "wall" },
                        q / (area * (2.0 * 9.81 * head).sqrt())
                    );
                }
                println!("{line}");
            });
        }
    });
}
