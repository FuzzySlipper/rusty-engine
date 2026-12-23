//! Plays the cistern, or a tank with a hole, on particles and prints where
//! the water is.
use flow_water::{
    flip,
    scenes::{cistern, Scene},
};
use voxel_bodies_fixture::{CellBox, Grid};
fn main() {
    let what = std::env::args().nth(1).unwrap_or_default();
    if what == "tank" {
        std::thread::scope(|scope| {
            for side in [4_u32, 6, 8] {
                for floor in [true, false] {
                    scope.spawn(move || tank(floor, side));
                }
            }
        });
        return;
    }
    if what == "pool" {
        std::thread::scope(|scope| {
            for deep in [1, 2, 4, 8] {
                scope.spawn(move || pool(deep));
            }
        });
        return;
    }
    if what == "kerb" {
        return kerb();
    }
    let mut scene = cistern();
    if let Some(seconds) = std::env::args().nth(1) {
        scene.seconds = seconds.parse().unwrap();
    }
    println!(
        "   s{}       left",
        scene
            .rooms
            .iter()
            .map(|(name, _)| format!("{name:>11}"))
            .collect::<String>()
    );
    let start = std::time::Instant::now();
    flip::play(&scene, 1.0, |flip, _| {
        let mut rooms = vec![0; scene.rooms.len()];
        for place in flip.places() {
            let at = place.map(|k| k as u32);
            if let Some(room) = scene.rooms.iter().position(|(_, room)| room.contains(at)) {
                rooms[room] += 1;
            }
        }
        let line: String = rooms
            .iter()
            .map(|&n| format!("{:11.3}", f64::from(n) / 4096.0))
            .collect();
        println!(
            "{:4.0}{line}{:11.3}   {:.0} s",
            flip.time,
            flip.left_volume(),
            start.elapsed().as_secs_f64()
        );
    });
}
fn tank(floor: bool, side: u32) {
    let mut grid = Grid::filled([40, 32, 32], 1);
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
        seconds: 1.5,
    };
    let mut seen = Vec::new();
    flip::play(&scene, 0.7, |flip, _| {
        seen.push((flip.time, flip.volume(|[x, y, _]| y >= 11 && x < end)))
    });
    let ((from, before), (to, after)) = (seen[1], seen[2]);
    let deep = (before + after) / 2.0 / (f64::from(end * 32) / 64.0);
    let head = if floor {
        deep
    } else {
        deep - 0.25 - f64::from(side) / 16.0
    };
    println!(
        "{} {side}: {:.2}",
        if floor { "floor" } else { "wall" },
        (before - after)
            / (to - from)
            / (f64::from(side * side) / 64.0 * (2.0 * 9.81 * head).sqrt())
    );
}
/// Lets a column of water fall into a tank and settle: how many voxels it
/// takes up on each of the floor's, against how many it should.
fn pool(deep: u32) {
    let mut grid = Grid::filled([34, 64, 34], 1);
    grid.fill(CellBox::new([1, 1, 1], [33, 64, 33]), 0);
    let scene = Scene {
        name: "pool",
        grid,
        water: vec![CellBox::new([1, 1, 1], [17, 1 + deep * 2, 33])],
        acts: vec![],
        rooms: vec![],
        seconds: 9.0,
    };
    let mut line = format!("{deep:3} deep:");
    flip::play(&scene, 3.0, |flip, _| {
        let mut wet: Vec<_> = (flip.places().iter())
            .map(|place| place.map(|at| at as u32))
            .collect();
        wet.sort_unstable();
        wet.dedup();
        let stands = wet.len() as f32 / 1024.0;
        line += &format!("{stands:6.2}");
    });
    println!("{line}");
}
/// Water six voxels deep behind a kerb of three that a gate lets go of.
fn kerb() {
    let mut grid = Grid::filled([80, 24, 24], 1);
    grid.fill(CellBox::new([1, 1, 1], [79, 24, 23]), 0);
    grid.fill(CellBox::new([19, 1, 1], [20, 4, 23]), 1);
    let scene = Scene {
        name: "kerb",
        grid,
        water: vec![CellBox::new([20, 1, 1], [79, 7, 23])],
        acts: vec![],
        rooms: vec![],
        seconds: 6.0,
    };
    flip::play(&scene, 1.0, |flip, _| {
        let mut along = vec![0.0; 10];
        for place in flip.places() {
            along[place[0] as usize / 8] += 1.0 / 8.0 / (8.0 * 22.0);
        }
        println!("{:4.1} {along:5.2?}", flip.time);
    });
}
