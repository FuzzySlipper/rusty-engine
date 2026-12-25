//! How soon the front of a charge is known 5, 10 and 20 m away in a wide place
//! of halls and doors, by the machine's clock and by the air's.
//! `cargo run --release -p flow-blast --example front [voxels in half a metre]`

use std::time::Instant;

use core_threads::crew::Crew;
use flow_blast::{Blast, Holds, TNT};
use voxel_pockets::{Voxels, AIR};

const STONE: u8 = 1;
/// What a game reads at once: a hundred and twentieth of a second.
const BATCH: f64 = 1.0 / 120.0;

/// Two halls of 14 m with a passage and two doors between them, and rooms off
/// them, 4 m high: 1,040 m³ of air, `cut` voxels to half a metre.
fn sector(cut: usize) -> Voxels {
    let metres = |along: f64| (along * 2.0 * cut as f64).round() as usize;
    let mut voxels = Voxels::filled([58.0, 6.0, 32.0].map(metres), STONE);
    for (low, high) in [
        // The hall of the charge, the passage and the other hall.
        ([40.0, 1.0, 14.0], [54.0, 5.0, 26.0]),
        ([34.0, 1.0, 20.0], [39.0, 4.0, 23.0]),
        ([22.0, 1.0, 16.0], [33.0, 5.0, 27.0]),
        // Doors of 1 by 2 m.
        ([39.0, 1.0, 21.0], [40.0, 3.0, 22.0]),
        ([33.0, 1.0, 21.0], [34.0, 3.0, 22.0]),
        // A room off each hall, by doorways without doors.
        ([42.0, 1.0, 4.0], [50.0, 4.0, 12.0]),
        ([45.0, 1.0, 12.0], [47.0, 3.0, 14.0]),
        ([24.0, 1.0, 6.0], [32.0, 4.0, 14.0]),
        ([27.0, 1.0, 14.0], [29.0, 3.0, 16.0]),
    ] {
        voxels.fill(low.map(metres), high.map(metres), AIR);
    }
    // Pillars in the hall.
    for (x, z) in [(43.0, 17.0), (43.0, 23.0), (50.0, 17.0), (50.0, 23.0)] {
        voxels.fill(
            [x, 1.0, z].map(metres),
            [x + 1.0, 5.0, z + 1.0].map(metres),
            STONE,
        );
    }
    voxels
}

/// On as many threads as the Engine steps a blast on where it has 16 or more.
fn main() {
    Crew::start("blast", 3).lead(measure);
}

fn measure() {
    let cut = std::env::args()
        .nth(1)
        .map_or(4, |cut| cut.parse().expect("a number of voxels"));
    for (kilos, side) in [(0.4, cut), (1.0, cut), (0.4, 2 * cut)] {
        let edge = 0.5 / cut as f64;
        let voxel = |at: [f64; 3]| at.map(|along| along / edge);
        let mut blast = Blast::new(sector(cut), side, edge);
        let stone = Holds {
            pressure: 120_000.0,
            weight: 290.0,
        };
        blast.set_holds(STONE, stone);
        blast.charge(voxel([49.0, 1.6, 21.3]), kilos * TNT, 1);
        let marks = [44.0, 39.0, 29.0].map(|x| voxel([x, 1.6, 21.3]).map(|along| along as usize));
        let mut known: [Option<[f64; 5]>; 3] = [None; 3];
        let (started, mut line, mut worst, mut half) = (Instant::now(), String::new(), 0.0f64, 0.0);
        for batch in 0..120 {
            let began = Instant::now();
            let was = blast.steps();
            blast.run(BATCH);
            let readings = blast.readings();
            let took = began.elapsed().as_secs_f64() * 1e3;
            worst = worst.max(took);
            if batch < 8 {
                line += &format!(" {took:.1}/{}/{}", blast.steps() - was, blast.cells()[0]);
            }
            if batch == 59 {
                half = started.elapsed().as_secs_f64();
            }
            for (known, mark) in known.iter_mut().zip(marks) {
                let felt = readings.at(mark).map(|reading| reading.felt);
                let Some(felt) = felt.filter(|felt| felt.fronts > 0) else {
                    continue;
                };
                let front = if felt.fronts > 1 {
                    felt.before
                } else {
                    felt.front
                };
                let clock = started.elapsed().as_secs_f64() * 1e3;
                let [came, first, ..] = known.get_or_insert([
                    f64::from(front.came) * 1e3,
                    clock,
                    0.0,
                    f64::from(front.peak),
                    f64::from(front.push),
                ]);
                let _ = first;
                if blast.now() * 1e3 - *came < 30.0 + BATCH * 1e3 {
                    let known = known.as_mut().expect("set above");
                    known[2] = clock;
                    known[3] = f64::from(front.peak);
                    known[4] = f64::from(front.push);
                }
            }
        }
        println!(
            "{kilos} kg, cells of {} m: {:.0} ms for the first second of air, {:.0} for half of it, {} steps, worst batch {worst:.1} ms",
            blast.cell(),
            started.elapsed().as_secs_f64() * 1e3,
            half * 1e3,
            blast.steps(),
        );
        println!("  ms/steps/cells by batch{line}");
        for (far, known) in ["5 m", "10 m", "20 m"].into_iter().zip(known) {
            match known {
                Some([came, first, settled, peak, push]) => println!(
                    "  {far}: came at {came:.1} ms of the air's, known at {first:.0} ms of the clock's, settled at {settled:.0}: {peak:.0} Pa, {push:.1} Pa s"
                ),
                None => println!("  {far}: never"),
            }
        }
    }
}
