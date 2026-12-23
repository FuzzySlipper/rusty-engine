//! Which ring draws each place of a heightfield, and how far each drawn tile
//! has morphed (#12193): a function of the focus, the eye's height and the
//! pages held, and of nothing else, so the picker and every reading of the
//! scene work out the same ground.
//!
//! A coarser tile gives way to the finer ones within it where they show:
//! they are all here, the focus is near enough, the eye is not far above
//! them, and the coarser surface would be seen to part from theirs. Each
//! reason eases off as it fades, as a floor under the finer tiles' morph at
//! the corners of the coarser tiles, spread evenly between them. Tiles that
//! share an edge share its corners, so they agree along it, and where a
//! coarser tile draws instead, its corners' floors are whole: the finer
//! tiles beside it lie on its surface along the edge between them.
//!
//! The coarser ring is itself unmorphed wherever a finer one draws. By
//! distance and by the eye's height the layout sees to it (a ring's morph
//! starts past the finer ring's end). By what shows, a tile that a finer one
//! needs drawn is needed twice as much, and so are the tiles about it.

use svc_heightfield::{floor_steps, floors_within, FLOOR_STEPS};

use crate::heightfield::{HeightfieldLayout, TileKey, TileRect, COARSE_ANGLE};

/// A coarser tile over a ring's region, by the ring's tiles within it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Within {
    /// Every one is meshed, or is a hole.
    pub ready: bool,
    /// The most the coarser tile's surface parts from any of theirs.
    pub error: f64,
}

/// One of a ring's tiles: where it stands and its lowest and highest ground.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ground {
    pub min: [f64; 2],
    pub max: [f64; 2],
    pub low: f64,
    pub high: f64,
}

impl Ground {
    /// How far `focus` stands outside it, by the larger axis.
    fn aside(&self, focus: [f64; 2]) -> f64 {
        aside(self.min, self.max, focus)
    }

    /// How far a height stands above or below it; 0 with no ground there.
    fn above(&self, eye: f64) -> f64 {
        if self.low > self.high {
            return 0.0;
        }
        (self.low - eye).max(eye - self.high).max(0.0)
    }
}

fn aside(min: [f64; 2], max: [f64; 2], focus: [f64; 2]) -> f64 {
    (0..2)
        .map(|axis| (min[axis] - focus[axis]).max(focus[axis] - max[axis]))
        .fold(0.0, f64::max)
}

/// One ring below the coarsest, by the coarser tiles over its region.
#[derive(Debug, Clone, Default)]
struct RingLevels {
    /// The coarser tiles.
    region: Option<TileRect>,
    across: usize,
    within: Vec<Within>,
    /// Each coarser tile's ground, from the ring's own.
    spans: Vec<Ground>,
    /// The ring's tiles that have ground.
    ground: Vec<Ground>,
    /// How much each coarser tile's finer ones are needed: from 1 on they
    /// draw whole, below a half not at all.
    needs: Vec<f64>,
    /// The floor at each corner of the coarser tiles, in [`FLOOR_STEPS`].
    floors: Vec<u32>,
    /// The coarser tiles that give way.
    handed: Vec<bool>,
}

impl RingLevels {
    fn index(&self, x: i64, z: i64) -> Option<usize> {
        let region = self.region.as_ref()?;
        region
            .contains(x, z)
            .then(|| (z - region.min[1]) as usize * self.across + (x - region.min[0]) as usize)
    }

    fn corners(&self, index: usize) -> [u32; 4] {
        let (column, row) = (index % self.across, index / self.across);
        let first = row * (self.across + 1) + column;
        [
            first,
            first + 1,
            first + self.across + 1,
            first + self.across + 2,
        ]
        .map(|corner| self.floors[corner])
    }
}

/// Every ring's levels.
#[derive(Debug, Clone, Default)]
pub(crate) struct Levels {
    rings: Vec<RingLevels>,
}

/// What changed in an evaluation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LevelsChanged {
    pub handed: bool,
    pub floors: bool,
}

impl Levels {
    /// Take up what is held: `regions`, and for each ring's tile its page's
    /// error and ground (`held`), or that it is a hole.
    pub fn rebuild(
        &mut self,
        layout: &HeightfieldLayout,
        regions: &[TileRect],
        held: impl Fn(TileKey) -> Held,
    ) {
        self.rings
            .resize_with(layout.rings.len() - 1, Default::default);
        for (ring, levels) in self.rings.iter_mut().enumerate() {
            let k = layout.rings[ring].per_parent;
            let size = layout.rings[ring].tile_size;
            let region = TileRect {
                min: regions[ring].min.map(|v| v.div_euclid(k)),
                max: regions[ring].max.map(|v| v.div_euclid(k)),
            };
            if levels.region != Some(region) {
                levels.across = (region.max[0] - region.min[0] + 1) as usize;
                levels.region = Some(region);
                levels.floors.clear();
                levels.handed.clear();
            }
            levels.within.clear();
            levels.spans.clear();
            levels.ground.clear();
            for (x, z) in region.tiles() {
                let mut within = Within {
                    ready: true,
                    error: 0.0,
                };
                let at = [x, z].map(|v| (v * k) as f64 * size);
                let mut span = Ground {
                    min: at,
                    max: at.map(|v| v + size * k as f64),
                    low: f64::INFINITY,
                    high: f64::NEG_INFINITY,
                };
                for index in 0..k * k {
                    let tile = [x * k + index % k, z * k + index / k];
                    let key = TileKey {
                        ring: ring as u8,
                        x: tile[0],
                        z: tile[1],
                    };
                    match held(key) {
                        Held::Waiting => within.ready = false,
                        // A coarser tile has nothing to match a hole with.
                        Held::Hole => within.error = f64::INFINITY,
                        Held::Page { error, range } => {
                            within.error = within.error.max(f64::from(error));
                            let [low, high] = range.map(f64::from);
                            span.low = span.low.min(low);
                            span.high = span.high.max(high);
                            let min = tile.map(|v| v as f64 * size);
                            levels.ground.push(Ground {
                                min,
                                max: min.map(|v| v + size),
                                low,
                                high,
                            });
                        }
                    }
                }
                levels.within.push(within);
                levels.spans.push(span);
            }
        }
    }

    /// Work out every floor and which coarser tiles give way, for a focus
    /// and the height of the eye over it, if there is one.
    pub fn evaluate(
        &mut self,
        layout: &HeightfieldLayout,
        focus: [f64; 2],
        eye: Option<f64>,
    ) -> LevelsChanged {
        for (ring, levels) in self.rings.iter_mut().enumerate() {
            let cell = layout.rings[ring].cell_size;
            levels.needs.clear();
            levels.needs.extend(
                levels
                    .within
                    .iter()
                    .zip(&levels.spans)
                    .map(|(within, span)| {
                        if within.error == 0.0 {
                            return 0.0;
                        }
                        let above = eye.map_or(0.0, |eye| span.above(eye));
                        let away = span.aside(focus).max(above).max(cell);
                        within.error / (away * COARSE_ANGLE)
                    }),
            );
        }
        // A tile about to give way needs its own ring whole about it.
        for ring in 1..self.rings.len() {
            let (finer, coarser) = self.rings.split_at_mut(ring);
            let (finer, coarser) = (&finer[ring - 1], &mut coarser[0]);
            let Some(region) = finer.region else {
                continue;
            };
            let k = layout.rings[ring].per_parent;
            for ((x, z), need) in region.tiles().zip(&finer.needs) {
                if *need <= 0.0 {
                    continue;
                }
                let own = [x.div_euclid(k), z.div_euclid(k)];
                for dz in [-1, 1] {
                    for dx in [-1, 1] {
                        // The coarser tiles it touches, its own among them.
                        let touched = [(x + dx).div_euclid(k), (z + dz).div_euclid(k)];
                        for (tx, tz) in [
                            (touched[0], touched[1]),
                            (touched[0], own[1]),
                            (own[0], touched[1]),
                        ] {
                            if let Some(index) = coarser.index(tx, tz) {
                                coarser.needs[index] = coarser.needs[index].max(2.0 * need);
                            }
                        }
                    }
                }
            }
        }
        let mut changed = LevelsChanged::default();
        // How far the eye stands from the ground the finer rings know.
        let mut nearest = f64::INFINITY;
        for (ring, levels) in self.rings.iter_mut().enumerate() {
            let Some((start, end)) = layout.rings[ring].morph else {
                continue;
            };
            let high_above = eye.map_or(0.0, |eye| {
                let away = levels
                    .ground
                    .iter()
                    .map(|ground| ground.aside(focus).max(ground.above(eye)))
                    .fold(f64::INFINITY, f64::min);
                let away = away.min(nearest);
                if away < end {
                    nearest = away;
                }
                // Without any ground yet the eye is near none of it.
                if away.is_finite() {
                    ((away - start) / (end - start)).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            });
            let across = levels.across;
            let down = levels.within.len() / across;
            let mut floors = Vec::with_capacity((across + 1) * (down + 1));
            for row in 0..=down {
                for column in 0..=across {
                    // The coarser tiles about the corner.
                    let mut floor = 1.0_f64;
                    for z in row.saturating_sub(1)..=row.min(down - 1) {
                        for x in column.saturating_sub(1)..=column.min(across - 1) {
                            let need = levels.needs[z * across + x];
                            floor = floor.min((2.0 - 2.0 * need).clamp(0.0, 1.0));
                        }
                    }
                    let whole = (row.saturating_sub(1)..=row.min(down - 1)).any(|z| {
                        (column.saturating_sub(1)..=column.min(across - 1))
                            .any(|x| !levels.within[z * across + x].ready)
                    });
                    floors.push(if whole {
                        FLOOR_STEPS as u32
                    } else {
                        floor_steps(floor.max(high_above))
                    });
                }
            }
            changed.floors |= floors != levels.floors;
            levels.floors = floors;
        }
        // Coarsest first: a tile gives way only where the one above it has.
        for ring in (0..self.rings.len()).rev() {
            let (finer, coarser) = self.rings.split_at_mut(ring + 1);
            let levels = &mut finer[ring];
            let above = coarser.first();
            let (Some((_, end)), Some(region)) = (layout.rings[ring].morph, levels.region) else {
                continue;
            };
            let k = layout.rings[ring + 1].per_parent;
            let handed: Vec<bool> = region
                .tiles()
                .enumerate()
                .map(|(index, (x, z))| {
                    levels.within[index].ready
                        && levels.spans[index].aside(focus) < end
                        && levels.corners(index) != [FLOOR_STEPS as u32; 4]
                        && above.is_none_or(|above| {
                            above
                                .index(x.div_euclid(k), z.div_euclid(k))
                                .is_some_and(|index| above.handed[index])
                        })
                })
                .collect();
            changed.handed |= handed != levels.handed;
            levels.handed = handed;
        }
        changed
    }

    /// Whether `key` gives way to the finer tiles within it.
    pub fn hands_down(&self, key: TileKey) -> bool {
        usize::from(key.ring)
            .checked_sub(1)
            .and_then(|finer| self.rings.get(finer))
            .is_some_and(|levels| {
                levels
                    .index(key.x, key.z)
                    .is_some_and(|index| levels.handed[index])
            })
    }

    /// The floors at `key`'s corners, in [`FLOOR_STEPS`].
    pub fn floors(&self, layout: &HeightfieldLayout, key: TileKey) -> [u32; 4] {
        let Some(levels) = self.rings.get(usize::from(key.ring)) else {
            return [0; 4];
        };
        let k = layout.rings[usize::from(key.ring)].per_parent;
        let (x, z) = (key.x.div_euclid(k), key.z.div_euclid(k));
        let Some(index) = levels.index(x, z) else {
            return [0; 4];
        };
        let corners = levels.corners(index);
        if corners.iter().all(|floor| *floor == corners[0]) {
            return corners;
        }
        let steps = f64::from(FLOOR_STEPS);
        floors_within(
            corners.map(|floor| f64::from(floor) / steps),
            key.x.rem_euclid(k),
            key.z.rem_euclid(k),
            k,
        )
        .map(floor_steps)
    }
}

/// What a ring holds of one of its tiles.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Held {
    /// No page yet.
    Waiting,
    /// Samples that draw nothing.
    Hole,
    Page {
        error: f32,
        range: [f32; 2],
    },
}
