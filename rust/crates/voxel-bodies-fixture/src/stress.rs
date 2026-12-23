//! Fixed inputs that load one part of the system at a time. Everything here
//! is the same on every run; reset by asking for it again.

use crate::{
    corridor::{barricade, door, pillar, shell},
    replay::Event,
    shots::{strike, Impact, BLAST_POWER, PELLETS, PELLET_POWER, ROUND_POWER},
    staging::{Camera, Light, LightKind},
    Grid, Pose, Rng, STEPS_PER_SECOND, VOXEL_SIZE,
};

/// Sustained edits: impacts on the walls of a room, tick by tick.
pub const SUSTAINED_ROOM: [u32; 3] = [64, 32, 64];
pub const SUSTAINED_TICKS: u32 = 120;
pub const SUSTAINED_SEED: u64 = 0x5355_5354;
pub const SMALL_HITS_PER_TICK: u32 = 10;
pub const SPREAD_EVERY: u32 = 15;
pub const BLAST_EVERY: u32 = 30;

pub fn sustained_room() -> Grid {
    shell(SUSTAINED_ROOM)
}

/// Each tick's hits in the room's own cells: ten small ones, a seven-pellet
/// spread every fifteenth tick and a blast every thirtieth.
pub fn sustained() -> Vec<Vec<Impact>> {
    let mut rng = Rng(SUSTAINED_SEED);
    (1..=SUSTAINED_TICKS)
        .map(|tick| {
            let mut hits: Vec<_> = (0..SMALL_HITS_PER_TICK)
                .map(|_| Impact {
                    centre: on_wall(&mut rng, 6.0),
                    radius: 1.6,
                    power: PELLET_POWER,
                })
                .collect();
            if tick % SPREAD_EVERY == 0 {
                let middle = on_wall(&mut rng, 8.0);
                hits.extend((0..PELLETS).map(|_| Impact {
                    centre: middle.map(|edge| edge + rng.between(-2.5, 2.5)),
                    radius: 1.6,
                    power: PELLET_POWER,
                }));
            }
            if tick % BLAST_EVERY == 0 {
                hits.push(Impact {
                    centre: on_wall(&mut rng, 10.0),
                    radius: 5.5,
                    power: BLAST_POWER,
                });
            }
            hits
        })
        .collect()
}

/// A point one cell into the skin of one of the two long walls, `margin`
/// cells or more from its edges.
fn on_wall(rng: &mut Rng, margin: f64) -> [f64; 3] {
    let [width, height, length] = SUSTAINED_ROOM.map(f64::from);
    let x = if rng.below(2) == 0 { 3.0 } else { width - 3.0 };
    [
        x,
        rng.between(margin, height - margin),
        rng.between(margin, length - margin),
    ]
}

/// What a run of batches did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub hits: u32,
    /// Hits that on their own would have changed nothing when their batch
    /// began.
    pub idle_hits: u32,
    pub removed: u32,
    pub painted: u32,
}

/// Applies `batches` to `grid` with the reference rule and counts.
pub fn tally<'a>(grid: &mut Grid, batches: impl IntoIterator<Item = &'a [Impact]>) -> Tally {
    let mut total = Tally::default();
    for batch in batches {
        for impact in batch {
            let mut alone = Window::about(grid, impact);
            total.idle_hits += u32::from(alone.strike());
        }
        let edit = strike(grid, batch, &[]);
        total.hits += batch.len() as u32;
        total.removed += edit.removed.len() as u32;
        total.painted += edit.painted.len() as u32;
    }
    total
}

/// The few cells one impact can touch, copied out to try it on.
struct Window {
    grid: Grid,
    impact: Impact,
}

impl Window {
    fn about(grid: &Grid, impact: &Impact) -> Self {
        let reach = crate::Sphere::new(impact.centre, impact.radius + 1.0).reach(grid.dims);
        let dims = std::array::from_fn(|axis| reach.max[axis] - reach.min[axis]);
        let mut copy = Grid::filled(dims, 0);
        for index in 0..copy.cells.len() {
            let cell = copy.cell(index);
            copy.cells[index] = grid.get(std::array::from_fn(|axis| cell[axis] + reach.min[axis]));
        }
        let mut impact = *impact;
        for axis in 0..3 {
            impact.centre[axis] -= f64::from(reach.min[axis]);
        }
        Self { grid: copy, impact }
    }

    /// Whether the impact finds nothing to do.
    fn strike(&mut self) -> bool {
        strike(&mut self.grid, &[self.impact], &[]).is_empty()
    }
}

/// `grid` standing at `pose` and struck batch by batch: tick 0 creates it, and
/// a tick whose hits change nothing is empty.
pub fn struck(
    mut grid: Grid,
    pose: Pose,
    batches: impl IntoIterator<Item = Vec<Impact>>,
) -> Vec<Vec<Event>> {
    let create = Event::Create {
        body: 0,
        name: "struck".to_owned(),
        grid: grid.clone(),
        pose,
        fixed: true,
        parent: None,
    };
    let mut ticks = vec![vec![create]];
    ticks.extend(batches.into_iter().map(|hits| {
        let edit = strike(&mut grid, &hits, &[]);
        if edit.is_empty() {
            return Vec::new();
        }
        vec![Event::Edit {
            body: 0,
            edit,
            rubble: 0,
        }]
    }));
    ticks
}

/// Perforation: a solid block and five hundred hits, every other one cut into
/// a face and the rest hollowed out inside.
pub const BLOCK: [u32; 3] = [64; 3];
pub const PERFORATIONS: u32 = 500;
pub const PERFORATION_SEED: u64 = 0x484f_4c45;

pub fn block() -> Grid {
    Grid::filled(BLOCK, crate::material::AGGREGATE)
}

pub fn perforation() -> Vec<Impact> {
    let mut rng = Rng(PERFORATION_SEED);
    let edge = f64::from(BLOCK[0]);
    (0..PERFORATIONS)
        .map(|index| {
            let mut centre: [f64; 3] = std::array::from_fn(|_| rng.between(8.0, edge - 8.0));
            if index % 2 == 0 {
                let face = rng.below(6) as usize;
                centre[face % 3] = if face < 3 { 0.0 } else { edge };
            }
            Impact {
                centre,
                radius: rng.between(2.0, 4.5),
                power: ROUND_POWER,
            }
        })
        .collect()
}

/// Overdraw and motion: how many bodies each step of the crowd shows.
pub const CROWD: [u32; 5] = [4, 32, 128, 384, 768];
pub const CROWD_SEED: u64 = 0x4352_4f57;

/// The three shapes a crowd repeats: a holed door, a holed pillar and the
/// cover. Body `index` draws shape `index % 3`.
pub fn crowd_shapes() -> [Grid; 3] {
    let mut shapes = [door(), pillar(), barricade()];
    for (shape, centre) in
        shapes
            .iter_mut()
            .zip([[8.0, 10.0, 1.5], [5.0, 12.0, 0.0], [9.0, 8.0, 3.0]])
    {
        let hole = Impact {
            centre,
            radius: 3.5,
            power: BLAST_POWER,
        };
        strike(shape, &[hole], &[]);
    }
    shapes
}

/// How the crowd fills the view: how far off its middle is and how wide it
/// spreads, in metres. The same bodies cover much of the screen or little.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coverage {
    pub name: &'static str,
    pub distance: f64,
    pub spread: [f64; 3],
}

pub const COVERAGES: [Coverage; 3] = [
    Coverage {
        name: "close",
        distance: 5.0,
        spread: [3.0, 1.8, 2.5],
    },
    Coverage {
        name: "middle",
        distance: 12.0,
        spread: [8.0, 4.0, 6.0],
    },
    Coverage {
        name: "far",
        distance: 40.0,
        spread: [16.0, 8.0, 14.0],
    },
];

/// Where crowd body `index` is at `tick`, before a camera at the origin that
/// looks along −z. Hold `tick` still for the idle control; step it for the
/// pose-only run, which changes no cell.
pub fn crowd_pose(index: u32, tick: u32, coverage: Coverage) -> Pose {
    let mut rng = Rng(CROWD_SEED ^ (u64::from(index) << 20));
    let seconds = f64::from(tick) / f64::from(STEPS_PER_SECOND);
    let mut centre: [f64; 3] = coverage.spread.map(|half| rng.between(-half, half));
    centre[2] -= coverage.distance;
    let axis = {
        let raw: [f64; 3] = std::array::from_fn(|_| rng.between(-1.0, 1.0));
        let length = raw.iter().map(|part| part * part).sum::<f64>().sqrt();
        raw.map(|part| part / length)
    };
    let (phase, rate) = (rng.between(0.0, 6.0), rng.between(0.4, 1.6));
    centre[1] += 0.25 * (phase + rate * seconds).sin();
    let half = [[8.0, 10.0, 1.5], [5.0, 12.0, 5.0], [9.0, 5.0, 3.0]][index as usize % 3];
    Pose::about_centre(
        centre,
        half.map(|edge| edge * VOXEL_SIZE),
        axis,
        phase + rate * seconds,
    )
}

/// The first `count` bodies of the crowd as they appear at tick 0.
pub fn crowd(count: u32, coverage: Coverage) -> Vec<Event> {
    let shapes = crowd_shapes();
    (0..count)
        .map(|index| Event::Create {
            body: index,
            name: format!("crowd {index}"),
            grid: shapes[index as usize % 3].clone(),
            pose: crowd_pose(index, 0, coverage),
            fixed: false,
            parent: None,
        })
        .collect()
}

/// Every body of the crowd moved to where it is at `tick`.
pub fn crowd_moves(count: u32, tick: u32, coverage: Coverage) -> Vec<Event> {
    (0..count)
        .map(|index| Event::Move {
            body: index,
            pose: crowd_pose(index, tick, coverage),
        })
        .collect()
}

/// The crowd's view, from the origin along −z.
pub const CROWD_VIEW: Camera = Camera {
    name: "crowd",
    eye: [0.0; 3],
    target: [0.0, 0.0, -1.0],
    fov_y_degrees: 60.0,
};

/// The crowd's lights: draw with the first two alone, one of which casts
/// shadows, then with all.
pub const CROWD_LIGHTS: [Light; 5] = [
    Light {
        name: "crowd fill",
        kind: LightKind::Hemisphere {
            ground: [0.42, 0.30, 0.26],
        },
        color: [0.62, 0.58, 0.72],
        intensity: 1.2,
        shadow: false,
    },
    Light {
        name: "crowd sun",
        kind: LightKind::Directional {
            direction: [-0.4, -1.0, -0.6],
            range: 60.0,
        },
        color: [1.0, 0.92, 0.82],
        intensity: 3.0,
        shadow: true,
    },
    crowd_spot("crowd spot left", [-9.0, 7.0, -4.0], [0.6, -0.5, -0.6]),
    crowd_spot("crowd spot right", [9.0, 7.0, -4.0], [-0.6, -0.5, -0.6]),
    Light {
        name: "crowd lamp",
        kind: LightKind::Point {
            position: [0.0, 0.5, -9.0],
            range: 24.0,
        },
        color: [1.0, 0.6, 0.3],
        intensity: 20.0,
        shadow: true,
    },
];

const fn crowd_spot(name: &'static str, position: [f64; 3], direction: [f64; 3]) -> Light {
    Light {
        name,
        kind: LightKind::Spot {
            position,
            direction,
            range: 50.0,
            outer_angle_radians: 0.8,
            penumbra: 0.4,
        },
        color: [0.6, 0.75, 1.0],
        intensity: 60.0,
        shadow: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sustained_edits_repeat_from_a_reset() {
        let batches = sustained();
        let run = || {
            let mut room = sustained_room();
            let tally = tally(&mut room, batches.iter().map(Vec::as_slice));
            (room, tally)
        };
        let (room, first) = run();
        assert_eq!((room, first), run());
        assert_eq!(first, SUSTAINED_TALLY);
    }

    const SUSTAINED_TALLY: Tally = Tally {
        hits: 1260,
        idle_hits: 472,
        removed: 4341,
        painted: 1201,
    };

    #[test]
    fn perforation_opens_the_faces_and_hollows_the_inside() {
        let mut grid = block();
        let edit = strike(&mut grid, &perforation(), &[]);
        assert_eq!(edit.removed.len(), 50_782);
        // The faces alone would leave the block's middle whole.
        let hollowed = edit.removed.iter().any(|&index| {
            grid.cell(index as usize)
                .iter()
                .all(|part| (24..40).contains(part))
        });
        assert!(hollowed);
    }
}
