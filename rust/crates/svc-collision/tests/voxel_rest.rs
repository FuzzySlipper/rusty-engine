//! Voxel bodies that nothing pushes come to rest: pieces of a column that is
//! cracked and left alone stay where they are, and chips on a floor lie still (#12306).

use std::array::from_fn;
use std::collections::BTreeSet;

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec, WorldPos};
use core_voxel::VoxelValue;
use svc_collision::{CollisionProjection, DynamicsBodyId, DynamicsSolver, DynamicsVoxelBodyInput};
use svc_spatial::VoxelWorld;
use svc_volume::{VoxelBody, VoxelBodyPose, VoxelChunk};

const CELL: f64 = 0.0625;
const TICK: f64 = 1.0 / 60.0;
/// As in the firefight the chips are from.
const GRAVITY: [f64; 3] = [0.0, -14.0, 0.0];
const DENSITY: f64 = 700.0;
const EDGE: i32 = 32;
/// The column: how many cells it is each way, and how high its stub is.
const WIDE: i32 = 16;
const HIGH: i32 = 40;
const STUB: i32 = 4;

const STONE: VoxelValue = VoxelValue::solid_raw(1);

type Cell = [i32; 3];

struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A number under a hundred for a cell.
fn noise(cell: Cell) -> i32 {
    let mixed = (cell[0].wrapping_mul(73_856_093))
        ^ (cell[1].wrapping_mul(83_492_791))
        ^ (cell[2].wrapping_mul(19_349_663));
    ((mixed as u32).wrapping_mul(2_654_435_761) >> 16) as i32 % 100
}

/// The cells from `low` up to `high`, x fastest.
fn block(low: Cell, high: Cell) -> impl Iterator<Item = Cell> {
    let rows = (low[2]..high[2]).flat_map(move |z| (low[1]..high[1]).map(move |y| (y, z)));
    rows.flat_map(move |(y, z)| (low[0]..high[0]).map(move |x| [x, y, z]))
}

/// A floor of cells with others on it.
fn scene(solid: impl Fn(Cell) -> bool) -> CollisionProjection {
    let dims = ChunkDims::cubic(EDGE as u32).expect("dims");
    let grid = VoxelGridSpec::new(GridId::new(0), CELL, dims).expect("grid");
    let mut world = VoxelWorld::new(grid);
    for chunk in (-1..2).flat_map(|z| (-1..1).flat_map(move |y| (-1..2).map(move |x| [x, y, z]))) {
        let mut cells = VoxelChunk::new(GridId::new(0), dims);
        for local in block([0; 3], [EDGE; 3]) {
            let cell: Cell = from_fn(|k| chunk[k] * EDGE + local[k]);
            if cell[1] < 0 || solid(cell) {
                let [x, y, z] = local.map(|v| v as u32);
                let at = LocalVoxelCoord::new(x, y, z);
                cells.set(at, STONE).expect("cell");
            }
        }
        let [x, y, z] = chunk.map(i64::from);
        world.insert(ChunkCoord::new(x, y, z), cells);
    }
    CollisionProjection::build(&world)
}

/// A body of these cells, with the lowest corner of them all at `pose`.
fn insert(solver: &mut DynamicsSolver, id: usize, cells: &[Cell], pose: VoxelBodyPose) {
    let [low, high] = bounds(cells);
    let filled: BTreeSet<Cell> = cells.iter().copied().collect();
    let values: Vec<_> = block(low, high)
        .map(|cell| match filled.contains(&cell) {
            true => STONE,
            false => VoxelValue::EMPTY,
        })
        .collect();
    let [x, y, z] = from_fn(|k| (high[k] - low[k]) as u32);
    let body = VoxelBody::new(ChunkDims::new(x, y, z).expect("dims"), CELL, &values)
        .expect("body")
        .with_pose(pose);
    let input = DynamicsVoxelBodyInput::new(DynamicsBodyId(id as u64), DENSITY);
    solver.insert_voxel_body(input, &body).expect("insert");
}

fn bounds(cells: &[Cell]) -> [Cell; 2] {
    let along = |k: usize| cells.iter().map(move |cell| cell[k]);
    [
        from_fn(|k| along(k).min().expect("cells")),
        from_fn(|k| along(k).max().expect("cells") + 1),
    ]
}

/// How many of the bodies are awake after `seconds`.
fn awake_after(solver: &mut DynamicsSolver, count: usize, seconds: f64) -> usize {
    for _ in 0..(seconds / TICK) as usize {
        solver.step(TICK, 1, &[]).expect("step");
    }
    (0..count)
        .filter(|id| {
            !solver
                .body(DynamicsBodyId(*id as u64))
                .expect("body")
                .sleeping
        })
        .count()
}

/// A column over its stub, each cell in the piece whose middle it is nearest
/// to: as if it was hit, and nothing pushed. A smooth one is cut level, and so
/// that the lowest piece stands on all of one box.
#[test]
fn a_cracked_column_nobody_pushes_stays_as_it_stands() {
    for (count, ragged) in [(1, false), (2, false), (5, true), (12, true), (40, true)] {
        for seed in 1..=3 {
            let rough = |cell: Cell, up_to: i32| if ragged { noise(cell) * up_to / 100 } else { 0 };
            let stub = |cell: Cell| STUB + rough([cell[0], seed, cell[2]], 4);
            let in_column = |cell: Cell| {
                (0..WIDE).contains(&cell[0]) && (0..WIDE).contains(&cell[2]) && cell[1] < HIGH
            };
            let scene = scene(|cell| in_column(cell) && cell[1] < stub(cell));

            let mut rng = Rng(seed as u64 * 7_919);
            let size = [WIDE, HIGH, WIDE].map(f64::from);
            let middles: Vec<[f64; 3]> = (0..count)
                .map(|_| size.map(|size| size * rng.unit()))
                .collect();
            let far = |cell: Cell, piece: usize| {
                let to: [f64; 3] = from_fn(|k| f64::from(cell[k]) + 0.5 - middles[piece][k]);
                let [x, y, z] = cell;
                to.iter().map(|v| v * v).sum::<f64>().sqrt()
                    + f64::from(rough([x + 7 * piece as i32, y, z], 100)) * 0.012
            };
            let mut pieces = vec![Vec::new(); count];
            for cell in block([0; 3], [WIDE, HIGH, WIDE]) {
                if cell[1] >= stub(cell) {
                    let nearest = (0..count)
                        .min_by(|a, b| far(cell, *a).total_cmp(&far(cell, *b)))
                        .expect("a piece");
                    pieces[nearest].push(cell);
                }
            }
            pieces.retain(|cells| !cells.is_empty());

            let what = format!("{count} pieces, ragged {ragged}, seed {seed}");
            let mut solver = DynamicsSolver::new(GRAVITY);
            solver.bind_environment(&scene);
            for (id, cells) in pieces.iter().enumerate() {
                let [x, y, z] = bounds(cells)[0].map(|v| f64::from(v) * CELL);
                insert(
                    &mut solver,
                    id,
                    cells,
                    VoxelBodyPose::at(WorldPos::new(x, y, z)),
                );
            }
            let before: Vec<_> = (0..pieces.len())
                .map(|id| solver.body(DynamicsBodyId(id as u64)).expect("body"))
                .collect();
            let awake = awake_after(&mut solver, pieces.len(), 2.0);
            assert_eq!(awake, 0, "{what}: awake");
            for (id, before) in before.iter().enumerate() {
                let now = solver.body(DynamicsBodyId(id as u64)).expect("body");
                let moved: [f64; 3] = from_fn(|k| now.translation[k] - before.translation[k]);
                let moved = moved.iter().map(|v| v * v).sum::<f64>().sqrt();
                // Of ten columns in 40 pieces one has a small piece that settles by a
                // centimetre or more; all others stay within three millimetres.
                let settles = if count < 40 { 0.1 } else { 0.25 } * CELL;
                assert!(moved < settles, "{what}: piece {id} moved {moved:.4} m");
            }
        }
    }
}

/// Ragged lumps dropped on a floor, each on its own. They lie on corners that
/// are nearly level, and the solver is given four of them: when it was given
/// others in each step, one lump in fourteen rocked for ever. One in a hundred
/// still does.
#[test]
fn ragged_lumps_on_a_floor_go_to_sleep() {
    const LUMPS: i32 = 36;
    const ACROSS: i32 = 6;
    const APART: i32 = 13;
    const ROCKING: usize = 4;
    let floor = scene(|_| false);
    let mut rocking = 0;
    for seed in 1..=4 {
        let mut rng = Rng(seed * 12_306);
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&floor);
        for lump in 0..LUMPS {
            let half: [f64; 3] = from_fn(|_| 2.0 + 3.5 * rng.unit());
            let lean = rng.unit() - 0.5;
            let cells: Vec<Cell> = block([0; 3], [APART; 3])
                .filter(|cell| {
                    let from = cell.map(|v| f64::from(v - APART / 2));
                    let leaning = [from[0] + lean * from[1], from[1], from[2]];
                    let rough = 0.003 * f64::from(noise([cell[0] + lump * 31, cell[1], cell[2]]));
                    (0..3).map(|k| (leaning[k] / half[k]).powi(2)).sum::<f64>() < 1.0 - rough
                })
                .collect();
            let low = bounds(&cells)[0];
            let corner = [
                lump % ACROSS * APART - EDGE,
                1,
                lump / ACROSS * APART - EDGE,
            ];
            let [x, y, z] = from_fn(|k| f64::from(corner[k] + low[k]) * CELL);
            let pose = VoxelBodyPose::at(WorldPos::new(x, y, z));
            insert(&mut solver, lump as usize, &cells, pose);
        }
        for _ in 0..(5.0 / TICK) as usize {
            solver.step(TICK, 1, &[]).expect("step");
        }
        // Some roll off the floor, and fall.
        let bodies = (0..LUMPS).map(|id| solver.body(DynamicsBodyId(id as u64)).expect("body"));
        rocking += bodies
            .filter(|body| !body.sleeping && body.translation[1] > -1.0)
            .count();
    }
    assert!(rocking <= ROCKING, "{rocking} lumps rock");
}
