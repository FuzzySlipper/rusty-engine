//! Shapes cast at a Parry `Voxels`, against casting at each of its cells
//! alone. Rapier sweeps a fast body at a voxel body with the turning cast.

use parry3d_f64::math::{IVector, Pose, Rotation, Vector};
use parry3d_f64::query::{
    cast_shapes, cast_shapes_nonlinear, NonlinearRigidMotion, ShapeCastHit, ShapeCastOptions,
};
use parry3d_f64::shape::{Ball, Capsule, Cuboid, Shape, Voxels};

const CELL: f64 = 0.125;
const CELLS: i32 = 7;
const CASTS: u32 = 300;
/// What the frame a cell is cast in changes the time of a hit by.
const ROUNDING: f64 = 1.0e-4;

/// xorshift64*, so a failure names the same cast on every run.
struct Random(u64);

impl Random {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn within(&mut self, reach: f64) -> Vector {
        Vector::new(self.unit(), self.unit(), self.unit()) * (2.0 * reach) - Vector::splat(reach)
    }

    fn turn(&mut self) -> Rotation {
        Rotation::from_scaled_axis(self.within(3.0))
    }
}

/// One cell in twenty of a cube about the origin.
fn scattered(random: &mut Random) -> (Voxels, Vec<Vector>) {
    let mut cells = Vec::new();
    for x in -CELLS..CELLS {
        for y in -CELLS..CELLS {
            for z in -CELLS..CELLS {
                if random.unit() < 0.05 {
                    cells.push(IVector::new(x as _, y as _, z as _));
                }
            }
        }
    }
    let shape = Voxels::new(Vector::splat(CELL), &cells);
    let centers = cells.iter().map(|cell| shape.voxel_center(*cell));
    let centers = centers.collect();
    (shape, centers)
}

fn thrown() -> [Box<dyn Shape>; 3] {
    [
        Box::new(Ball::new(0.1)),
        Box::new(Cuboid::new(Vector::new(0.05, 0.3, 0.1))),
        Box::new(Capsule::new(
            Vector::new(0.0, -0.2, 0.0),
            Vector::new(0.0, 0.5, 0.0),
            0.06,
        )),
    ]
}

/// How many casts differ from the first hit among the cells, and how many
/// there are to hit.
struct Tally(u32, u32);

impl Tally {
    fn count(&mut self, of: Option<ShapeCastHit>, cells: Option<f64>) {
        self.1 += u32::from(cells.is_some());
        let of = of.map(|hit| hit.time_of_impact);
        let same = match (of, cells) {
            (Some(of), Some(cells)) => (of - cells).abs() < ROUNDING,
            (None, None) => true,
            _ => false,
        };
        self.0 += u32::from(!same);
    }

    fn none(&self, casts: &str) {
        assert!(self.1 > CASTS / 4, "{casts}: only {} hits", self.1);
        assert_eq!(self.0, 0, "{casts}: wrong, of {} hits", self.1);
    }
}

fn earliest(hits: impl Iterator<Item = Option<ShapeCastHit>>) -> Option<f64> {
    hits.flatten()
        .map(|hit| hit.time_of_impact)
        .min_by(f64::total_cmp)
}

#[test]
fn a_cast_at_voxels_meets_the_cell_it_reaches_first() {
    let mut random = Random(12187);
    let (voxels, cells) = scattered(&mut random);
    let cell = Cuboid::new(Vector::splat(CELL / 2.0));
    for skin in [0.0, 0.01] {
        for reach in [0.1, 3.0] {
            let mut wrong = Tally(0, 0);
            for shape in thrown() {
                for _ in 0..CASTS / 3 {
                    let pose = Pose::from_parts(random.within(1.2), random.turn());
                    let (still, motion) = (Vector::ZERO, random.within(reach));
                    let cast = |at: Pose, target: &dyn Shape, max_time_of_impact: f64| {
                        let options = ShapeCastOptions {
                            max_time_of_impact,
                            target_distance: skin,
                            ..ShapeCastOptions::default()
                        };
                        cast_shapes(&pose, motion, &*shape, &at, still, target, options).unwrap()
                    };
                    let hit = cast(Pose::IDENTITY, &voxels, 1.0);
                    wrong.count(
                        hit,
                        earliest(
                            cells
                                .iter()
                                .map(|at| cast(Pose::from_translation(*at), &cell, 1.0)),
                        ),
                    );
                    if let Some(hit) = hit {
                        // And one that ends just as it hits still does.
                        let end = hit.time_of_impact;
                        let ending = cast(Pose::IDENTITY, &voxels, end);
                        assert_eq!(ending.map(|hit| hit.time_of_impact), Some(end));
                    }
                }
            }
            wrong.none(&format!("skin {skin}, moves of {reach}"));
        }
    }
}

#[test]
fn a_turning_cast_at_turned_voxels_meets_the_cell_it_reaches_first() {
    let mut random = Random(12187);
    let (voxels, cells) = scattered(&mut random);
    let cell = Cuboid::new(Vector::splat(CELL / 2.0));
    for turned in [false, true] {
        for spin in [0.0, 1.5] {
            // Whether the voxels move too, and when the cast starts.
            for (drift, start) in [(0.0, 0.0), (1.0, 0.5)] {
                let mut wrong = Tally(0, 0);
                for shape in thrown() {
                    for _ in 0..CASTS / 3 {
                        let place = if turned {
                            Pose::from_parts(random.within(5.0), random.turn())
                        } else {
                            Pose::IDENTITY
                        };
                        let (moves, drift) = (random.within(1.5), random.within(drift));
                        // Near the voxels by the time the cast starts.
                        let before = Pose::from_translation((drift - moves) * start);
                        let motion = NonlinearRigidMotion::new(
                            before * place * Pose::from_parts(random.within(1.2), random.turn()),
                            random.within(0.3),
                            moves,
                            random.within(spin),
                        );
                        let cast = |at: Vector, target: &dyn Shape| {
                            let at = place * Pose::from_translation(at);
                            let at =
                                NonlinearRigidMotion::new(at, Vector::ZERO, drift, Vector::ZERO);
                            let end = start + 1.0;
                            cast_shapes_nonlinear(&motion, &*shape, &at, target, start, end, true)
                                .unwrap()
                        };
                        wrong.count(
                            cast(Vector::ZERO, &voxels),
                            earliest(cells.iter().map(|at| cast(*at, &cell))),
                        );
                    }
                }
                wrong.none(&format!(
                    "turned {turned}, spin {spin}, drift {drift}, from {start}"
                ));
            }
        }
    }
}

/// The voxels and what is cast at them both move, and the cast starts late and
/// ends as they meet.
#[test]
fn a_late_cast_meets_a_moving_cell_where_it_is_by_then() {
    let along = |speed: f64| Vector::new(speed, 0.0, 0.0);
    let voxels = Voxels::new(Vector::splat(CELL), &[IVector::ZERO]);
    let cell = NonlinearRigidMotion::new(Pose::IDENTITY, Vector::ZERO, along(1.0), Vector::ZERO);
    let from = Pose::from_translation(Vector::new(-0.875, 0.0625, 0.0625));
    let ball = NonlinearRigidMotion::new(from, Vector::ZERO, along(2.0), Vector::ZERO);
    for end in [1.0, 0.75 + ROUNDING] {
        let hit = cast_shapes_nonlinear(&cell, &voxels, &ball, &Ball::new(0.125), 0.5, end, true);
        let hit = hit.unwrap().expect("they meet");
        assert!((hit.time_of_impact - 0.75).abs() < ROUNDING, "{hit:?}");
    }
}
