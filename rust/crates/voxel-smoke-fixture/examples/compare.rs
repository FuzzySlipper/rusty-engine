//! Plays the scene on the reference and on coarse transports, and writes what
//! each read every second.
//!
//! ```text
//! cargo run --release -p voxel-smoke-fixture --example compare -- --out DIR
//!     [--models reference,fraction-8,faces-8,pockets-8,heights-8,necks-8,rooms-8]
//!     [--partition metal|insulation] [--vent yes|no] [--offset 3,3,3]
//!     [--radiant 0.3] [--scene sequence|wall|heaps|cut] [--askew yes|no]
//!     [--step 0.1] [--seconds 600] [--fields 0.5]
//! ```
//!
//! `wall` and `heaps` are the room filling for two minutes behind its wall,
//! and beside heaps of as many voxels in the same cells. `cut` is the room
//! filling for a minute and then a hole cut in the wall, whose end may run
//! askew to the cells.
//!
//! A model is `reference`, or how much geometry it knows and how many voxels
//! its cells have along an edge. Each writes `<model>.csv`, and with
//! `--fields` the smoke and warmth of every voxel of the place at that many
//! seconds apart: `<model>.fields`, two little-endian 16-bit numbers a voxel,
//! 0.00001 g/m³ and 0.001 K over -5 K a count.

use std::fmt::Write as _;
use std::time::Instant;

use voxel_smoke_fixture::network::Facts;
use voxel_smoke_fixture::reference::Reference;
use voxel_smoke_fixture::run::{Coarse, Player};
use voxel_smoke_fixture::scene::{
    Scene, Variant, BEND, INSULATION, PASSAGE, PLACE, ROOM, SHEET_METAL,
};

fn player(model: &str, scene: Scene) -> Player {
    if model == "reference" {
        return Player::Reference(Box::new(Reference::new(scene)));
    }
    let (facts, side) = model.split_once('-').expect("facts-side");
    let facts = Facts::ALL
        .into_iter()
        .find(|known| known.name() == facts)
        .unwrap_or_else(|| panic!("no facts {facts}"));
    let side = side.parse().expect("voxels along a cell");
    Player::Coarse(Box::new(Coarse::new(scene, facts, side)))
}

/// The place's voxels, x fastest, as two 16-bit counts each.
fn write_field(player: &Player, film: &mut impl std::io::Write) {
    let offset = player.scene().variant.offset;
    let mut bytes = Vec::with_capacity(PLACE.iter().product::<usize>() * 4);
    for z in 0..PLACE[2] {
        for y in 0..PLACE[1] {
            for x in 0..PLACE[0] {
                let reading = player.read([x + offset[0], y + offset[1], z + offset[2]]);
                let smoke = (reading.smoke * 1e5).round().clamp(0.0, 65535.0) as u16;
                let warmth = ((reading.warmth + 5.0) * 1e3).round().clamp(0.0, 65535.0) as u16;
                bytes.extend(smoke.to_le_bytes());
                bytes.extend(warmth.to_le_bytes());
            }
        }
    }
    film.write_all(&bytes).expect("writes");
}

fn main() {
    let mut out = std::path::PathBuf::from(".");
    let mut models = "reference,fraction-8,faces-8,pockets-8,heights-8,necks-8,rooms-8".to_owned();
    let mut variant = Variant::default();
    let mut step = 0.1_f64;
    let mut seconds = None;
    let mut fields = None;
    let mut played = "sequence".to_owned();
    let mut arguments = std::env::args().skip(1);
    while let Some(flag) = arguments.next() {
        let value = arguments
            .next()
            .unwrap_or_else(|| panic!("{flag} takes a value"));
        match flag.as_str() {
            "--out" => out = value.into(),
            "--models" => models = value,
            "--partition" => {
                variant.partition = if value == "metal" {
                    SHEET_METAL
                } else {
                    INSULATION
                };
            }
            "--vent" => variant.vent = value == "yes",
            "--offset" => {
                let mut parts = value.split(',').map(|part| part.parse().expect("voxels"));
                variant.offset = [(); 3].map(|()| parts.next().expect("three offsets"));
            }
            "--radiant" => variant.radiant = value.parse().expect("a share"),
            "--scene" => played = value,
            "--askew" => variant.askew = value == "yes",
            "--step" => step = value.parse().expect("seconds"),
            "--seconds" => seconds = Some(value.parse::<f64>().expect("seconds")),
            "--fields" => fields = Some(value.parse::<f64>().expect("seconds")),
            _ => panic!("unknown {flag}"),
        }
    }
    std::fs::create_dir_all(&out).expect("the directory is writable");
    std::thread::scope(|scope| {
        for model in models.split(',') {
            let (out, played) = (out.clone(), played.clone());
            scope.spawn(move || {
                let mut scene = match played.as_str() {
                    "sequence" => Scene::sequence(variant),
                    "wall" | "heaps" => Scene::heaps(variant, played == "heaps"),
                    "cut" => Scene::cut(variant),
                    other => panic!("no scene {other}"),
                };
                if let Some(seconds) = seconds {
                    scene.seconds = seconds;
                }
                let probes = scene.probes();
                let wall = {
                    let [x, y, z] = scene.variant.offset;
                    [x + 34, y + 16, z + 9]
                };
                let mut player = player(model, scene);
                let mut table = String::from("seconds");
                for probe in &probes {
                    let name = probe.name.replace(' ', "-");
                    write!(table, ",{name}-smoke,{name}-warmth").expect("writes");
                }
                table.push_str(
                    ",room-smoke,room-heat,passage-smoke,passage-heat,smoke-held,smoke-added,smoke-vented,smoke-removed,air-heat,solid-heat,\
                     heat-added,heat-vented,heat-removed,out-of-room,into-room,partition-warmth,\
                     ms-a-second,iterations,fastest\n",
                );
                let every = (1.0 / step).round() as usize;
                let (mut turn, mut since) = (0, Instant::now());
                let started = Instant::now();
                let mut film = fields.map(|_| {
                    let file = std::fs::File::create(out.join(format!("{model}.fields")));
                    std::io::BufWriter::new(file.expect("creates"))
                });
                player.play(step, |player, now| {
                    turn += 1;
                    if let (Some(film), Some(apart)) = (&mut film, fields) {
                        if turn % (apart / step).round() as usize == 0 {
                            write_field(player, film);
                        }
                    }
                    if turn % every != 0 {
                        return;
                    }
                    let spent = since.elapsed().as_secs_f64() * 1000.0;
                    write!(table, "{now:.2}").expect("writes");
                    for probe in &probes {
                        let reading = player.read(probe.voxel);
                        write!(table, ",{:.6},{:.4}", reading.smoke, reading.warmth).expect("writes");
                    }
                    for spans in [&[ROOM][..], &[PASSAGE, BEND]] {
                        let (smoke, heat) = player.within(spans);
                        write!(table, ",{smoke:.6},{heat:.1}").expect("writes");
                    }
                    let (smoke, air, solid) = player.held();
                    let accounts = player.accounts();
                    let through = player.through_partition();
                    let (iterations, fastest) = match player {
                        Player::Coarse(coarse) => (
                            f64::from(coarse.transport.iterations[0])
                                + f64::from(coarse.transport.iterations[1]) / 1000.0,
                            coarse.fastest(),
                        ),
                        Player::Reference(reference) => {
                            (f64::from(reference.iterations), reference.steps as f64)
                        }
                    };
                    writeln!(
                        table,
                        ",{smoke:.9},{:.9},{:.9},{:.9},{air:.3},{solid:.3},{:.3},{:.3},{:.3},{:.4},{:.4},{:.4},{spent:.3},{iterations},{fastest:.3}",
                        accounts.smoke.added,
                        accounts.smoke.vented,
                        accounts.smoke.removed,
                        accounts.heat.added,
                        accounts.heat.vented,
                        accounts.heat.removed,
                        through[0],
                        through[1],
                        player.solid(wall),
                    )
                    .expect("writes");
                    since = Instant::now();
                });
                let (smoke, air, solid) = player.held();
                let accounts = player.accounts();
                let smoke_off = smoke + accounts.smoke.vented + accounts.smoke.removed
                    - accounts.smoke.added;
                let heat_off = air + solid + accounts.heat.vented + accounts.heat.removed
                    - accounts.heat.added;
                println!(
                    "{model}: {:.1} s, smoke off by {smoke_off:.2e} of {:.1} g, heat by {heat_off:.2e} of {:.2e} J",
                    started.elapsed().as_secs_f64(),
                    accounts.smoke.added,
                    accounts.heat.added,
                );
                std::fs::write(out.join(format!("{model}.csv")), table).expect("writes");
            });
        }
    });
}
