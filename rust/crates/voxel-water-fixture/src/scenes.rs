//! The places the water is tried in: grids of 12.5 cm voxels, what fills them
//! and what happens to them.

use voxel_bodies_fixture::{material::*, CellBox, Grid, Sphere};

/// Something that happens to a scene.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// A shot: every voxel of the sphere that is not glass goes.
    Carve(Sphere),
    /// A box of voxels becomes a material (0 for air).
    Fill(CellBox, u8),
}

/// A place, in voxels from its own corner.
#[derive(Debug, Clone)]
pub struct Scene {
    pub name: &'static str,
    pub grid: Grid,
    /// Boxes that start full of water.
    pub water: Vec<CellBox>,
    /// What happens, by the second it happens at.
    pub acts: Vec<(f64, Act)>,
    /// Where the water is counted, first match first.
    pub rooms: Vec<(&'static str, CellBox)>,
    pub seconds: f64,
}

/// What stands in front of the cistern's rooms, so that they can be seen
/// into. It holds water and is not drawn.
pub const GLASS: u8 = u8::MAX;

impl Scene {
    /// The scene moved by some voxels inside a grid of whole coarse cells, so
    /// that the same walls meet the cells elsewhere.
    pub fn shifted(&self, by: [u32; 3]) -> Self {
        let edge = |axis: usize| (self.grid.dims[axis] + by[axis]).next_multiple_of(8);
        let dims: [u32; 3] = std::array::from_fn(edge);
        let mut grid = Grid::filled(dims, HULL);
        for z in 0..self.grid.dims[2] {
            for y in 0..self.grid.dims[1] {
                for x in 0..self.grid.dims[0] {
                    let material = self.grid.get([x, y, z]);
                    grid.set([x + by[0], y + by[1], z + by[2]], material);
                }
            }
        }
        let moved = |cells: &CellBox| {
            let along = |at: [u32; 3]| std::array::from_fn(|axis| at[axis] + by[axis]);
            CellBox::new(along(cells.min), along(cells.max))
        };
        Self {
            name: self.name,
            grid,
            water: self.water.iter().map(moved).collect(),
            acts: (self.acts.iter())
                .map(|(time, act)| {
                    let act = match act {
                        Act::Carve(sphere) => Act::Carve(Sphere::new(
                            std::array::from_fn(|axis| sphere.centre[axis] + f64::from(by[axis])),
                            sphere.radius,
                        )),
                        Act::Fill(cells, material) => Act::Fill(moved(cells), *material),
                    };
                    (*time, act)
                })
                .collect(),
            rooms: (self.rooms.iter())
                .map(|(name, cells)| (*name, moved(cells)))
                .collect(),
            seconds: self.seconds,
        }
    }

    /// Does an act to a grid and returns the voxels it changed.
    pub fn perform(grid: &mut Grid, act: &Act) -> Vec<[u32; 3]> {
        let (reach, material) = match act {
            Act::Carve(sphere) => (sphere.reach(grid.dims), 0),
            Act::Fill(cells, material) => (*cells, *material),
        };
        let mut changed = Vec::new();
        for z in reach.min[2]..reach.max[2] {
            for y in reach.min[1]..reach.max[1] {
                for x in reach.min[0]..reach.max[0] {
                    let at = [x, y, z];
                    let was = grid.get(at);
                    let inside = match act {
                        Act::Carve(sphere) => sphere.contains(at),
                        Act::Fill(..) => true,
                    };
                    if inside && was != material && was != GLASS {
                        grid.set(at, material);
                        changed.push(at);
                    }
                }
            }
        }
        changed
    }
}

/// Smooth noise from 0 to 1 over a lattice of `scale` voxels.
fn noise([x, y, z]: [f64; 3], scale: f64) -> f64 {
    let at = [x / scale, y / scale, z / scale];
    let base = at.map(f64::floor);
    let share: [f64; 3] = std::array::from_fn(|axis| {
        let t = at[axis] - base[axis];
        t * t * (3.0 - 2.0 * t)
    });
    let corner = |dx: i64, dy: i64, dz: i64| {
        let key = (base[0] as i64 + dx).wrapping_mul(73_856_093)
            ^ (base[1] as i64 + dy).wrapping_mul(19_349_663)
            ^ (base[2] as i64 + dz).wrapping_mul(83_492_791);
        let mixed = (key as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        ((mixed ^ mixed >> 31).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> 40) as f64
            / f64::from(1_u32 << 24)
    };
    let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let row = |dy, dz| mix(corner(0, dy, dz), corner(1, dy, dz), share[0]);
    let sheet = |dz| mix(row(0, dz), row(1, dz), share[1]);
    mix(sheet(0), sheet(1), share[2])
}

/// Seconds at which the cistern's story moves on.
pub mod cistern_times {
    /// The reservoir's floor is shot through, over the dry passage.
    pub const BREACH: f64 = 2.0;
    /// The foot of the partition is shot out, and the store behind it floods.
    pub const PARTITION: f64 = 9.0;
    /// The passage's thin floor goes, over the cave.
    pub const SECOND_BREACH: f64 = 13.0;
    /// The hole in the reservoir's floor is plugged.
    pub const PLUG: f64 = 20.0;
    /// The cave's wall is cut through, into the gully outside.
    pub const DRAIN: f64 = 27.0;
    pub const END: f64 = 46.0;
}

/// Voxels of the cistern along x, y and z.
pub const CISTERN: [u32; 3] = [136, 88, 32];
/// Where the cistern's gully ends and the ground outside begins, along x.
pub const CISTERN_EDGE: u32 = 128;
/// The gully's bed at that edge.
pub const GULLY_BED: u32 = 4;

/// A reservoir over a dry passage over a cave, seen through a glass front.
/// The rock between the passage and the cave is two voxels thick in one
/// place, and so is the reservoir's floor.
pub fn cistern() -> Scene {
    use cistern_times::*;
    let [width, height, depth] = CISTERN;
    let glass = depth - 1;
    let mut grid = Grid::filled(CISTERN, AGGREGATE);
    let mut fill = |min: [u32; 3], max: [u32; 3], material| {
        grid.fill(CellBox::new(min, max), material);
    };
    // Outside, to the right: open air over a gully.
    fill([112, GULLY_BED, 2], [width, height - 2, glass], 0);
    // The passage: a concrete lining, painted walls, a floor of plates.
    fill([0, 36, 0], [112, 62, depth], CONCRETE);
    fill([2, 40, 2], [110, 60, glass], 0);
    fill([2, 39, 2], [110, 40, glass], FLOOR);
    fill([2, 44, 1], [110, 52, 2], PAINT);
    for x in (10..110).step_by(16) {
        fill([x, 40, 2], [x + 2, 60, 3], RIB);
    }
    fill([110, 40, 0], [112, 62, depth], HULL);
    // A kerb three voxels high and one thick, and past it the west end.
    fill([19, 40, 2], [20, 43, glass], HAZARD);
    // A partition one voxel thick with a vent under the ceiling. What stands
    // behind it stays dry until the water is as high as the vent.
    fill([91, 40, 2], [92, 60, glass], DOOR);
    fill([91, 53, 12], [92, 58, 20], 0);
    // The reservoir on top, its floor two voxels thick.
    fill([34, 62, 0], [86, 84, depth], HULL);
    fill([36, 62, 2], [84, 84, glass], 0);
    for x in (40..84).step_by(8) {
        fill([x, 64, 2], [x + 1, 82, 3], RIB);
    }
    // Two voxels of floor: the passage's ceiling lies under it.
    fill([36, 60, 2], [84, 62, glass], CONCRETE);
    fill([36, 61, 2], [84, 62, glass], RIB);
    // The cave: a chamber under the thin floor, a sill, and a lower chamber.
    for z in 2..glass {
        for y in 3..38 {
            for x in 6..108 {
                let at = [f64::from(x), f64::from(y), f64::from(z)];
                let bump = noise(at, 11.0) * 0.7 + noise(at, 5.0) * 0.3;
                let ball = |c: [f64; 3], r: [f64; 3]| {
                    let sum: f64 = (0..3).map(|k| ((at[k] - c[k]) / r[k]).powi(2)).sum();
                    sum.sqrt()
                };
                let shape = ball([44.0, 20.0, 19.0], [34.0, 17.0, 24.0])
                    .min(ball([84.0, 14.0, 18.0], [23.0, 12.0, 24.0]));
                if shape + (bump - 0.5) * 0.34 < 0.93 {
                    fill([x, y, z], [x + 1, y + 1, z + 1], 0);
                }
            }
        }
    }
    // The sill between them: water passes only over it.
    for z in 2..glass {
        for x in 60..72 {
            let rise = 3.0 - (f64::from(x) - 66.0).abs() * 0.5;
            let top = 5.0 + rise + noise([f64::from(x), 0.0, f64::from(z)], 6.0) * 2.0;
            fill([x, 3, z], [x + 1, top as u32, z + 1], AGGREGATE);
        }
    }
    // The thin floor: the cave's ceiling reaches up to the plates.
    fill([44, 30, 8], [60, 38, 26], 0);
    fill([0, 0, glass], [width, height, depth], GLASS);

    Scene {
        name: "cistern",
        grid,
        water: vec![CellBox::new([36, 62, 2], [84, 78, glass])],
        acts: vec![
            (BREACH, Act::Carve(Sphere::new([68.0, 61.0, 17.0], 3.3))),
            (PARTITION, Act::Carve(Sphere::new([91.5, 41.0, 16.0], 2.6))),
            (
                SECOND_BREACH,
                Act::Carve(Sphere::new([52.0, 39.0, 17.0], 3.6)),
            ),
            (
                PLUG,
                Act::Fill(CellBox::new([64, 60, 13], [72, 62, 21]), CONCRETE),
            ),
            // A tunnel through the rock from the lower chamber's foot.
            (DRAIN, Act::Fill(CellBox::new([96, 4, 14], [112, 9, 19]), 0)),
        ],
        rooms: vec![
            ("reservoir", CellBox::new([34, 60, 0], [86, 88, depth])),
            ("passage", CellBox::new([20, 38, 0], [91, 60, depth])),
            ("west end", CellBox::new([0, 38, 0], [20, 60, depth])),
            ("store", CellBox::new([91, 38, 0], [112, 60, depth])),
            ("cave", CellBox::new([0, 0, 0], [66, 38, depth])),
            ("lower cave", CellBox::new([66, 0, 0], [112, 38, depth])),
            ("gully", CellBox::new([112, 0, 0], [width, height, depth])),
        ],
        seconds: END,
    }
}
