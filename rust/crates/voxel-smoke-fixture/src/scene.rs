//! The place, its materials and what happens in it.
//!
//! A room with a fire, 4 by 2.75 by 4 m inside, shares a partition one voxel
//! thick with a passage 2 m wide. The passage bends and opens to the outside
//! at its far end. The partition has a doorway with a sliding door, lower
//! than the ceiling, and the room's outer wall a vent just under it.

use voxel_pockets::{Voxels, AIR};

/// Metres along a voxel's edge.
pub const VOXEL: f64 = 0.125;
/// Outside air, and what the place starts at, in degrees Celsius.
pub const AMBIENT: f64 = 15.0;

pub const STONE: u8 = 1;
/// The partition: sheet metal or insulation, by the scene.
pub const PARTITION: u8 = 2;
pub const DOOR: u8 = 3;
pub const RUBBLE: u8 = 4;

/// What a voxel of a material does with heat. The values are a voxel's as a
/// whole: a sheet metal wall drawn one voxel thick is mostly hollow, so it
/// holds little heat and still conducts it straight through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thermal {
    /// Watts per metre and kelvin.
    pub conductivity: f64,
    /// Joules per cubic metre and kelvin.
    pub capacity: f64,
}

pub const STONE_HEAT: Thermal = Thermal {
    conductivity: 1.5,
    capacity: 2.0e6,
};
pub const SHEET_METAL: Thermal = Thermal {
    conductivity: 45.0,
    capacity: 9.0e4,
};
pub const INSULATION: Thermal = Thermal {
    conductivity: 0.04,
    capacity: 9.0e4,
};
pub const WOOD: Thermal = Thermal {
    conductivity: 0.15,
    capacity: 8.0e5,
};

/// The place's own size in voxels, before it is moved into its box.
pub const PLACE: [usize; 3] = [92, 26, 50];
/// The box: the place, moved by up to a cell of 8 voxels along each axis.
pub const BOX: [usize; 3] = [104, 40, 64];

pub const ROOM: Span = Span([2, 2, 2], [34, 24, 34]);
pub const PASSAGE: Span = Span([35, 2, 2], [51, 24, 48]);
pub const BEND: Span = Span([51, 2, 32], [92, 24, 48]);
pub const WALL: Span = Span([34, 2, 2], [35, 24, 34]);
const DOORWAY: Span = Span([34, 2, 22], [35, 18, 30]);
const VENT: Span = Span([0, 20, 14], [2, 23, 20]);
const BREACH: Span = Span([34, 7, 7], [35, 12, 12]);
/// The fire: the air it heats, over the middle of the room's floor.
const FIRE: Span = Span([15, 2, 15], [19, 6, 19]);
/// How many columns of the partition can run askew.
const ASKEW: usize = 12;
/// The cells [`Act::Heap`] keeps as full as they were.
const HEAP_CELL: usize = 8;

/// A box of the place's voxels: from the first corner up to the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span(pub [usize; 3], pub [usize; 3]);

impl Span {
    pub fn moved(self, by: [usize; 3]) -> Self {
        Self(
            [0, 1, 2].map(|axis| self.0[axis] + by[axis]),
            [0, 1, 2].map(|axis| self.1[axis] + by[axis]),
        )
    }

    pub fn voxels(self) -> impl Iterator<Item = [usize; 3]> {
        (self.0[2]..self.1[2]).flat_map(move |z| {
            (self.0[1]..self.1[1]).flat_map(move |y| (self.0[0]..self.1[0]).map(move |x| [x, y, z]))
        })
    }

    pub fn count(self) -> usize {
        (0..3).map(|axis| self.1[axis] - self.0[axis]).product()
    }
}

/// How a scene differs from the usual one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Variant {
    pub partition: Thermal,
    pub vent: bool,
    /// The share of the fire's heat that leaves it as light and warms the
    /// first solid it meets, not the air.
    pub radiant: f64,
    /// The end of the partition runs askew, one voxel along for one across,
    /// and the hole is cut there.
    pub askew: bool,
    /// How far the place is moved in its box, in voxels.
    pub offset: [usize; 3],
}

impl Default for Variant {
    fn default() -> Self {
        Self {
            partition: SHEET_METAL,
            vent: true,
            radiant: 0.0,
            askew: false,
            offset: [3, 3, 3],
        }
    }
}

/// One thing done to the place at a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    /// Slides the door so that this many of its 8 columns stand open.
    Door(usize),
    /// Cuts the hole in the partition.
    Cut,
    /// Fills it with the partition's material.
    Plug,
    /// Takes the whole partition and its door out of every cell of 8 voxels
    /// and leaves as many voxels there, heaped in the cell's low corner: no
    /// cell is any fuller or emptier than it was.
    Heap,
    /// The fire's heat in watts and its smoke in grams a second.
    Fire { watts: f64, smoke: f64 },
}

/// The scene: its voxels, its materials and what happens when.
#[derive(Debug, Clone)]
pub struct Scene {
    pub variant: Variant,
    pub voxels: Voxels,
    /// By material byte; air's is not read.
    pub materials: [Thermal; 5],
    /// Seconds and what happens then, in order.
    pub acts: Vec<(f64, Act)>,
    pub seconds: f64,
}

pub const FIRE_WATTS: f64 = 6000.0;
pub const FIRE_SMOKE: f64 = 0.05;

/// The moments of the usual scene, for the pictures and the tables.
pub const DOOR_OPENS: f64 = 120.0;
pub const DOOR_SHUTS: f64 = 240.0;
pub const WALL_CUT: f64 = 330.0;
pub const WALL_PLUGGED: f64 = 420.0;
pub const FIRE_OUT: f64 = 480.0;
pub const END: f64 = 600.0;

impl Scene {
    /// The place with its door shut and nothing happening.
    pub fn still(variant: Variant) -> Self {
        let mut voxels = Voxels::filled(BOX, AIR);
        let mut fill = |span: Span, material| {
            let Span(min, max) = span.moved(variant.offset);
            voxels.fill(min, max, material);
        };
        fill(Span([0; 3], [53, PLACE[1], PLACE[2]]), STONE);
        fill(Span([53, 0, 30], [92, PLACE[1], PLACE[2]]), STONE);
        fill(ROOM, AIR);
        fill(PASSAGE, AIR);
        fill(BEND, AIR);
        fill(WALL, PARTITION);
        if variant.askew {
            let Span(min, _) = WALL;
            fill(Span(min, [WALL.1[0], WALL.1[1], min[2] + ASKEW]), AIR);
            for column in 0..ASKEW {
                fill(askew(column, [WALL.0[1], WALL.1[1]]), PARTITION);
            }
        }
        fill(DOORWAY, DOOR);
        if variant.vent {
            fill(VENT, AIR);
        }
        Self {
            variant,
            voxels,
            materials: [WOOD, STONE_HEAT, variant.partition, WOOD, variant.partition],
            acts: Vec::new(),
            seconds: 0.0,
        }
    }

    /// The whole sequence: the fire is lit, the door opens and shuts, the
    /// partition is cut and plugged, the fire goes out.
    pub fn sequence(variant: Variant) -> Self {
        let mut scene = Self::still(variant);
        let fire = Act::Fire {
            watts: FIRE_WATTS,
            smoke: FIRE_SMOKE,
        };
        scene.acts.push((0.0, fire));
        // The door takes 1.6 s, a voxel at a time.
        for column in 1..=8 {
            scene
                .acts
                .push((DOOR_OPENS + 0.2 * column as f64, Act::Door(column)));
        }
        for column in 1..=8 {
            scene
                .acts
                .push((DOOR_SHUTS + 0.2 * column as f64, Act::Door(8 - column)));
        }
        scene.acts.push((WALL_CUT, Act::Cut));
        scene.acts.push((WALL_PLUGGED, Act::Plug));
        scene.acts.push((
            FIRE_OUT,
            Act::Fire {
                watts: 0.0,
                smoke: 0.0,
            },
        ));
        scene.seconds = END;
        scene
    }

    /// The room fills with its vent shut; then the partition is replaced by
    /// heaps of as many voxels, or stays.
    pub fn heaps(variant: Variant, heaped: bool) -> Self {
        let mut scene = Self::still(variant);
        scene.acts.push((
            0.0,
            Act::Fire {
                watts: FIRE_WATTS,
                smoke: FIRE_SMOKE,
            },
        ));
        if heaped {
            scene.acts.push((0.0, Act::Heap));
        }
        scene.seconds = DOOR_OPENS;
        scene
    }

    /// The room fills and a hole is cut in the partition after a minute.
    pub fn cut(variant: Variant) -> Self {
        let mut scene = Self::still(variant);
        scene.acts.push((
            0.0,
            Act::Fire {
                watts: FIRE_WATTS,
                smoke: FIRE_SMOKE,
            },
        ));
        scene.acts.push((60.0, Act::Cut));
        scene.seconds = 180.0;
        scene
    }

    fn breach(&self, material: u8) -> Vec<(Span, u8)> {
        let at = self.variant.offset;
        if !self.variant.askew {
            return vec![(BREACH.moved(at), material)];
        }
        let Span(min, max) = BREACH;
        (min[2]..max[2])
            .map(|z| (askew(z - WALL.0[2], [min[1], max[1]]).moved(at), material))
            .collect()
    }

    /// Which voxels the fire shines on, and with what share of its light.
    pub fn shone_on(&self, voxels: &Voxels) -> Vec<([usize; 3], f64)> {
        const RAYS: usize = 4096;
        let Span(min, max) = self.fire();
        let from = [0, 1, 2].map(|axis| (min[axis] + max[axis]) as f64 * 0.5);
        let mut met: std::collections::BTreeMap<[usize; 3], f64> = Default::default();
        for ray in 0..RAYS {
            // Directions spread evenly over a sphere, along a spiral.
            let up = 1.0 - (2 * ray + 1) as f64 / RAYS as f64;
            let turn = ray as f64 * 2.399_963_229_728_653;
            let out = (1.0 - up * up).sqrt();
            let direction = [out * turn.cos(), up, out * turn.sin()];
            if let Some(voxel) = first_solid(voxels, from, direction) {
                *met.entry(voxel).or_default() += 1.0 / RAYS as f64;
            }
        }
        met.into_iter().collect()
    }

    /// What an act changes in the voxels, as spans and what they become.
    pub fn changes(&self, act: Act) -> Vec<(Span, u8)> {
        let at = self.variant.offset;
        match act {
            Act::Door(open) => {
                let Span(min, max) = DOORWAY.moved(at);
                let edge = min[2] + open;
                let mut parts = Vec::new();
                if open > 0 {
                    parts.push((Span(min, [max[0], max[1], edge]), AIR));
                }
                if edge < max[2] {
                    parts.push((Span([min[0], min[1], edge], max), DOOR));
                }
                parts
            }
            Act::Cut => self.breach(AIR),
            Act::Plug => self.breach(PARTITION),
            Act::Heap => {
                let wall = WALL.moved(at);
                let mut changes = vec![(wall, AIR)];
                let mut owed: std::collections::BTreeMap<[usize; 3], usize> = Default::default();
                for voxel in wall.voxels() {
                    *owed
                        .entry(voxel.map(|along| along / HEAP_CELL))
                        .or_default() += 1;
                }
                for (cell, count) in owed {
                    let min = cell.map(|along| along * HEAP_CELL);
                    let heap = Span(min, min.map(|along| along + HEAP_CELL))
                        .voxels()
                        .filter(|voxel| self.voxels.is_air(*voxel) || within(wall, *voxel));
                    // Low and to one side first, so that it lies as a heap.
                    let mut heap: Vec<_> = heap.collect();
                    heap.sort_by_key(|voxel| {
                        let [x, y, z] = voxel.map(|along| along % HEAP_CELL);
                        (x * x + y * y + z * z, y, x, z)
                    });
                    changes.extend(
                        heap.into_iter()
                            .take(count)
                            .map(|voxel| (Span(voxel, voxel.map(|along| along + 1)), RUBBLE)),
                    );
                }
                changes
            }
            Act::Fire { .. } => Vec::new(),
        }
    }

    /// The air the fire heats.
    pub fn fire(&self) -> Span {
        FIRE.moved(self.variant.offset)
    }

    /// Air that belongs to the place: not what lies around it in its box.
    pub fn inside(&self, voxel: [usize; 3]) -> bool {
        [ROOM, PASSAGE, BEND, WALL, VENT]
            .iter()
            .any(|span| within(span.moved(self.variant.offset), voxel))
    }

    /// Where the readings are taken.
    pub fn probes(&self) -> Vec<Probe> {
        let probe = |name, x: usize, metres: f64, z: usize| {
            let by = self.variant.offset;
            // The floor's top is at voxel 2.
            let y = 2 + (metres / VOXEL) as usize;
            Probe {
                name,
                voxel: [x + by[0], y + by[1], z + by[2]],
            }
        };
        vec![
            probe("room ceiling", 26, 2.6, 10),
            probe("room breathing", 26, 1.5, 10),
            probe("room floor", 26, 0.3, 10),
            probe("passage ceiling", 43, 2.6, 26),
            probe("passage breathing", 43, 1.5, 26),
            probe("beyond wall ceiling", 43, 2.6, 9),
            probe("beyond wall breathing", 43, 1.5, 9),
            probe("round the bend ceiling", 74, 2.6, 40),
            probe("round the bend breathing", 74, 1.5, 40),
        ]
    }
}

/// One column of the partition's askew end, between two heights.
fn askew(column: usize, [low, high]: [usize; 2]) -> Span {
    let Span(min, _) = WALL;
    let (x, z) = (min[0] - ASKEW + column, min[2] + column);
    Span([x, low, z], [x + 1, high, z + 1])
}

fn within(Span(min, max): Span, voxel: [usize; 3]) -> bool {
    (0..3).all(|axis| (min[axis]..max[axis]).contains(&voxel[axis]))
}

/// The first solid voxel along a ray through the box, in voxels.
fn first_solid(voxels: &Voxels, from: [f64; 3], direction: [f64; 3]) -> Option<[usize; 3]> {
    let size = voxels.size();
    let mut cell = from.map(|along| along as i64);
    let mut next = [0, 1, 2].map(|axis| {
        let ahead = if direction[axis] > 0.0 {
            cell[axis] + 1
        } else {
            cell[axis]
        };
        (ahead as f64 - from[axis]) / direction[axis]
    });
    loop {
        let axis = (0..3).min_by(|a, b| next[*a].total_cmp(&next[*b]))?;
        cell[axis] += direction[axis].signum() as i64;
        next[axis] += 1.0 / direction[axis].abs();
        if cell[axis] < 0 || cell[axis] >= size[axis] as i64 {
            return None;
        }
        let voxel = cell.map(|along| along as usize);
        if !voxels.is_air(voxel) {
            return Some(voxel);
        }
    }
}

/// A place a reading is taken: smoke and temperature as a player there would
/// have them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    pub name: &'static str,
    pub voxel: [usize; 3],
}
