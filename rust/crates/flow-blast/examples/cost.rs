//! What a blast costs: a room, a house of rooms, and the open.
//! `cargo run --release -p flow-blast --example cost`

use std::time::Instant;

use core_threads::crew::Crew;
use flow_blast::{Blast, Holds, TNT};
use voxel_pockets::{Voxels, AIR};

const STONE: u8 = 1;
const BOARD: u8 = 2;
const GLASS: u8 = 3;
const EDGE: f64 = 0.125;

/// Open ground 50 m wide.
fn field() -> Voxels {
    let mut voxels = Voxels::filled([400, 160, 400], AIR);
    voxels.fill([0; 3], [400, 8, 400], STONE);
    voxels
}

/// So many rooms of 5 by 3 by 5 m on a floor, floors on each other, a door
/// between any two and a window in each outer wall.
fn house(rooms: [usize; 3]) -> Voxels {
    const ROOM: [usize; 3] = [40, 24, 40];
    const WALL: usize = 2;
    let size = [0, 1, 2].map(|k| (rooms[k] * (ROOM[k] + WALL) + WALL + 16).next_multiple_of(8));
    let mut voxels = Voxels::filled(size, AIR);
    let end = [0, 1, 2].map(|k| 8 + rooms[k] * (ROOM[k] + WALL) + WALL);
    voxels.fill([0, 0, 0], [size[0], 8, size[2]], STONE);
    voxels.fill([8, 8, 8], end, STONE);
    let corner = |at: [usize; 3]| [0, 1, 2].map(|k| 8 + WALL + at[k] * (ROOM[k] + WALL));
    for x in 0..rooms[0] {
        for y in 0..rooms[1] {
            for z in 0..rooms[2] {
                let low = corner([x, y, z]);
                voxels.fill(low, [0, 1, 2].map(|k| low[k] + ROOM[k]), AIR);
                let (outer, kind) = if x == 0 {
                    (true, GLASS)
                } else {
                    (false, BOARD)
                };
                let sill = if outer { low[1] + 7 } else { low[1] };
                voxels.fill(
                    [low[0] - WALL, sill, low[2] + 16],
                    [low[0], low[1] + 17, low[2] + 24],
                    AIR,
                );
                voxels.fill(
                    [low[0] - 1, sill, low[2] + 16],
                    [low[0], low[1] + 17, low[2] + 24],
                    kind,
                );
            }
        }
    }
    voxels
}

/// A house of two rooms with eight metres of ground about it and six of air above.
fn yard() -> Voxels {
    let house = house([2, 1, 1]);
    let size = house.size();
    let wide = [size[0] + 128, size[1] + 48, size[2] + 128];
    let mut voxels = Voxels::filled(wide, AIR);
    voxels.fill([0; 3], [wide[0], 8, wide[2]], STONE);
    for x in 0..size[0] {
        for y in 8..size[1] {
            for z in 0..size[2] {
                voxels.set([x + 64, y, z + 64], house.get([x, y, z]));
            }
        }
    }
    voxels
}

/// On as many threads as the Engine steps a blast on where it has 16 or more.
fn main() {
    Crew::start("blast", 3).lead(measure);
}

fn measure() {
    let two = [30.0, 14.0, 30.0];
    let about = [94.0, 14.0, 94.0];
    for (name, voxels, at, kilos, side) in [
        (
            "two rooms, a grenade of 0.2 kg",
            house([2, 1, 1]),
            two,
            0.2,
            2,
        ),
        ("two rooms, 1 kg", house([2, 1, 1]), two, 1.0, 4),
        (
            "two rooms, 1 kg, in cells half as wide",
            house([2, 1, 1]),
            two,
            1.0,
            2,
        ),
        ("the two rooms in a yard, 1 kg", yard(), about, 1.0, 4),
        ("the two rooms in a yard, 6 kg", yard(), about, 6.0, 4),
        (
            "12 rooms on two floors, 1 kg",
            house([3, 2, 2]),
            two,
            1.0,
            4,
        ),
        (
            "12 rooms on two floors, 10 kg",
            house([3, 2, 2]),
            two,
            10.0,
            8,
        ),
        ("open ground, 0.2 kg", field(), [200.0, 10.0, 200.0], 0.2, 2),
        ("open ground, 1 kg", field(), [200.0, 10.0, 200.0], 1.0, 4),
        ("open ground, 10 kg", field(), [200.0, 10.0, 200.0], 10.0, 8),
    ] {
        let started = Instant::now();
        let mut blast = Blast::new(voxels, side, EDGE);
        let read = started.elapsed();
        blast.set_holds(
            BOARD,
            Holds {
                pressure: 5_000.0,
                weight: 25.0,
            },
        );
        blast.set_holds(
            GLASS,
            Holds {
                pressure: 3_000.0,
                weight: 12.0,
            },
        );
        blast.set_holds(
            STONE,
            Holds {
                pressure: 15_000.0,
                weight: 280.0,
            },
        );
        blast.charge(at, kilos * TNT, 1);
        let (mut all, mut most, mut worst, mut broke) = (0.0, 0, 0.0f64, 0);
        let mut line = String::new();
        for frame in 0..240 {
            let started = Instant::now();
            blast.run(1.0 / 60.0);
            let took = started.elapsed().as_secs_f64() * 1e3;
            all += took;
            worst = worst.max(took);
            most = most.max(blast.cells()[0]);
            broke += blast.take_broken().len();
            if frame < 12 {
                line += &format!(" {took:.1}/{}", blast.cells()[0]);
            }
            if blast.rests() {
                break;
            }
        }
        println!("{name}: read {read:.1?}, {broke} voxels broke, {all:.0} ms in all to {:.1} s, {} steps, worst frame {worst:.1} ms, most cells {most}\n  ms/cells by frame{line}", blast.now(), blast.steps());
    }
}
