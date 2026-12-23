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
                    let options = ShapeCastOptions {
                        max_time_of_impact: 1.0,
                        target_distance: skin,
                        ..ShapeCastOptions::default()
                    };
                    let (still, motion) = (Vector::ZERO, random.within(reach));
                    let cast = |at: Pose, target: &dyn Shape| {
                        cast_shapes(&pose, motion, &*shape, &at, still, target, options).unwrap()
                    };
                    wrong.count(
                        cast(Pose::IDENTITY, &voxels),
                        earliest(
                            cells
                                .iter()
                                .map(|at| cast(Pose::from_translation(*at), &cell)),
                        ),
                    );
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
            let mut wrong = Tally(0, 0);
            for shape in thrown() {
                for _ in 0..CASTS / 3 {
                    let place = if turned {
                        Pose::from_parts(random.within(5.0), random.turn())
                    } else {
                        Pose::IDENTITY
                    };
                    let motion = NonlinearRigidMotion::new(
                        place * Pose::from_parts(random.within(1.2), random.turn()),
                        random.within(0.3),
                        random.within(1.5),
                        random.within(spin),
                    );
                    let cast = |at: Pose, target: &dyn Shape| {
                        let at = NonlinearRigidMotion::constant_position(at);
                        cast_shapes_nonlinear(&motion, &*shape, &at, target, 0.0, 1.0, true)
                            .unwrap()
                    };
                    wrong.count(
                        cast(place, &voxels),
                        earliest(
                            cells
                                .iter()
                                .map(|at| cast(place * Pose::from_translation(*at), &cell)),
                        ),
                    );
                }
            }
            wrong.none(&format!("turned {turned}, spin {spin}"));
        }
    }
}
