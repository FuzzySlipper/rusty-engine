//! What the land does to the air above it, worked out once: how the wind
//! bends round a ridge, what the ground upwind leaves of the rain, and how
//! deep cold air pools in the valleys on a clear night.

/// The least a hill leaves of the rain a front brings: what is said to come
/// does come.
const LEAST: f64 = 0.35;
const MOST: f64 = 2.5;
/// Metres of cold air a clear, still hour makes.
pub(crate) const COLD: f64 = 7.0;
/// Hours of cold after which the pooled air is kept.
const COLD_HOURS: f64 = 4.0;
const POOLS: usize = 3;
/// Times the cold air is let run each eighth of an hour.
const POURS: usize = 6;
/// The air's lid over the land. Air has to pass between it and the ground.
const LID: f32 = 1900.0;
const THINNEST: f32 = 260.0;
/// The most a slope or a pass speeds the wind up.
const FASTEST: f32 = 2.0;
/// Share of the air's water a metre of climb takes out.
const WRUNG: f64 = 6.5e-4;
/// How far the air goes before it has taken most of that up again.
const REFILL: f64 = 12_000.0;
/// How much harder it rains for each metre climbed a metre.
const CLIMB_RAIN: f64 = 4.0;
/// How far about a place the ground is looked at to tell a bowl from a crest.
const ABOUT: f64 = 3500.0;
/// The ways of the wind the rain left is kept for.
pub(crate) const WAYS: usize = 16;

/// The heights of a land on square cells, a row along x after another.
/// Beyond them is a flat sea.
#[derive(Clone, Debug, PartialEq)]
pub struct Land {
    /// The low corner of the first cell.
    pub corner: [f64; 2],
    pub cell: f64,
    pub size: [usize; 2],
    /// The mean height in each cell, metres above the world's zero.
    pub height: Vec<f32>,
}

impl Land {
    /// Half as many cells a side, each the mean of four.
    fn coarser(&self) -> Self {
        let [across, down] = self.size;
        let size = [across.div_ceil(2), down.div_ceil(2)];
        let mut height = Vec::with_capacity(size[0] * size[1]);
        for z in 0..size[1] {
            for x in 0..size[0] {
                let own = |i: usize, j: usize| {
                    let (x, z) = ((2 * x + i).min(across - 1), (2 * z + j).min(down - 1));
                    self.height[x + z * across]
                };
                height.push((own(0, 0) + own(1, 0) + own(0, 1) + own(1, 1)) / 4.0);
            }
        }
        Self {
            corner: self.corner,
            cell: self.cell * 2.0,
            size,
            height,
        }
    }
}

/// One cell of it.
#[derive(Clone, Copy, Debug, Default)]
struct Kept {
    height: f32,
    /// The rise along x and along z, metres a metre.
    slope: [f32; 2],
    /// The wind here for a wind of 1 along x over flat land, and along z.
    along: [[f32; 2]; 2],
    /// How far the ground about it stands over it.
    bowl: f32,
    /// How deep cold air lies after 4, 8 and 12 clear, still hours.
    pool: [f32; POOLS],
    /// What the ground upwind has left of the air's water, for a wind toward
    /// each way.
    left: [f32; WAYS],
}

/// The ground at one place.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Here(Kept);

/// What a [`Land`] does to the air above it.
#[derive(Clone, Debug)]
pub struct Ground {
    corner: [f64; 2],
    cell: f64,
    size: [usize; 2],
    cells: Vec<Kept>,
}

impl Ground {
    pub fn new(land: &Land) -> Self {
        let [across, down] = land.size;
        let Land { height, cell, .. } = land;
        let thick: Vec<f32> = (height.iter())
            .map(|height| (LID - height).max(THINNEST))
            .collect();
        let along = [[1.0, 0.0], [0.0, 1.0]].map(|blown| bend(&thick, land.size, blown));
        let mean = blurred(height, land.size, (ABOUT / cell).round().max(1.0) as usize);
        let mut cells: Vec<Kept> = (0..across * down)
            .map(|at| Kept {
                height: height[at],
                slope: slope(land, at),
                along: [along[0][at], along[1][at]],
                bowl: mean[at] - height[at],
                pool: [0.0; POOLS],
                left: [1.0; WAYS],
            })
            .collect();
        let mut pool = vec![0.0f32; cells.len()];
        for kept in 0..POOLS {
            for _ in 0..(COLD_HOURS * 8.0) as usize {
                pool.iter_mut().for_each(|deep| *deep += COLD as f32 / 8.0);
                pour(height, &mut pool, land);
            }
            for (cell, deep) in cells.iter_mut().zip(&pool) {
                cell.pool[kept] = *deep;
            }
        }
        for way in 0..WAYS {
            wring(&mut cells, land, way);
        }
        Self {
            corner: land.corner,
            cell: *cell,
            size: land.size,
            cells,
        }
    }

    /// The same over cells twice and more as wide, until they are at least
    /// `cell` across.
    pub fn coarse(land: &Land, cell: f64) -> Option<Self> {
        let mut land = land.clone();
        if land.cell >= cell {
            return None;
        }
        while land.cell < cell && land.size.iter().all(|&along| along > 8) {
            land = land.coarser();
        }
        Some(Self::new(&land))
    }

    pub fn bytes(&self) -> usize {
        self.cells.len() * size_of::<Kept>()
    }

    /// The ground at a place, between the four cells about it.
    pub(crate) fn here(&self, at: [f64; 2]) -> Here {
        let own = [0, 1].map(|axis| (at[axis] - self.corner[axis]) / self.cell - 0.5);
        if (0..2).any(|axis| own[axis] < -0.5 || own[axis] > self.size[axis] as f64 - 0.5) {
            return Here::flat();
        }
        let own = [0, 1].map(|axis| own[axis].clamp(0.0, self.size[axis] as f64 - 1.0));
        let low = [0, 1].map(|axis| (own[axis] as usize).min(self.size[axis].saturating_sub(2)));
        let part = [0, 1].map(|axis| (own[axis] - low[axis] as f64) as f32);
        let next = [0, 1].map(|axis| usize::from(self.size[axis] > 1));
        let first = low[0] + low[1] * self.size[0];
        let mut sum = Kept::default();
        for (cell, weight) in [
            (first, (1.0 - part[0]) * (1.0 - part[1])),
            (first + next[0], part[0] * (1.0 - part[1])),
            (first + next[1] * self.size[0], (1.0 - part[0]) * part[1]),
            (first + next[0] + next[1] * self.size[0], part[0] * part[1]),
        ] {
            let kept = &self.cells[cell];
            let add = |to: &mut [f32], from: &[f32]| {
                for (to, from) in to.iter_mut().zip(from) {
                    *to += from * weight;
                }
            };
            sum.height += kept.height * weight;
            sum.bowl += kept.bowl * weight;
            add(&mut sum.slope, &kept.slope);
            add(sum.along.as_flattened_mut(), kept.along.as_flattened());
            add(&mut sum.pool, &kept.pool);
            add(&mut sum.left, &kept.left);
        }
        Here(sum)
    }
}

impl Here {
    /// A flat sea.
    pub fn flat() -> Self {
        Self(Kept {
            along: [[1.0, 0.0], [0.0, 1.0]],
            left: [1.0; WAYS],
            ..Kept::default()
        })
    }

    pub fn height(&self) -> f64 {
        self.0.height.into()
    }

    pub fn bowl(&self) -> f64 {
        self.0.bowl.into()
    }

    /// The wind here when `blown` blows over flat land.
    pub fn wind(&self, blown: [f64; 2]) -> [f64; 2] {
        let [x, z] = self.0.along;
        [0, 1].map(|axis| f64::from(x[axis]) * blown[0] + f64::from(z[axis]) * blown[1])
    }

    /// How steeply air with this wind here climbs; less than 0, it sinks.
    pub fn climb(&self, wind: [f64; 2]) -> f64 {
        let fast = wind[0].hypot(wind[1]);
        let [x, z] = self.0.slope.map(f64::from);
        if fast > 0.0 {
            (wind[0] * x + wind[1] * z) / fast
        } else {
            0.0
        }
    }

    /// What the ground upwind has left of the air's water, 0 to 1, when
    /// `blown` blows over flat land.
    pub fn left(&self, blown: [f64; 2]) -> f64 {
        let turn = blown[1].atan2(blown[0]) / std::f64::consts::TAU;
        let along = turn.rem_euclid(1.0) * WAYS as f64;
        let part = along.fract();
        let at = |way: usize| f64::from(self.0.left[way % WAYS]);
        let low = along as usize;
        at(low) + (at(low + 1) - at(low)) * part
    }

    /// How deep the cold air lies after so many clear, still hours.
    pub fn pool(&self, cold: f64) -> f64 {
        let along = (cold / COLD_HOURS).clamp(0.0, POOLS as f64);
        let at = |kept: usize| match kept {
            0 => 0.0,
            kept => f64::from(self.0.pool[kept - 1]),
        };
        let low = (along as usize).min(POOLS - 1);
        at(low) + (at(low + 1) - at(low)) * (along - low as f64)
    }
}

/// Rain for 1 on flat land, where the air has `left` of its water and climbs
/// at `climb`.
pub(crate) fn rain_share(left: f64, climb: f64) -> f64 {
    let made = 1.0 + CLIMB_RAIN * climb.clamp(-0.2, 0.5);
    (left.powf(1.5) * made.max(0.15)).clamp(LEAST, MOST)
}

/// The water left in the air after it has gone on `gone` metres at `climb`.
fn left_after(left: f64, climb: f64, gone: f64) -> f64 {
    let refilled = left + (1.0 - left) * (gone / REFILL).min(1.0);
    refilled * (-WRUNG * climb.max(0.0) * gone).exp()
}

fn slope(land: &Land, at: usize) -> [f32; 2] {
    let [across, down] = land.size;
    [(at % across, 1, across), (at / across, across, down)].map(|(own, stride, cells)| {
        let low = if own == 0 { at } else { at - stride };
        let high = if own + 1 == cells { at } else { at + stride };
        let run = land.cell as f32 * ((high - low) / stride).max(1) as f32;
        (land.height[high] - land.height[low]) / run
    })
}

/// Follows the air of one way of the wind over the land, a cell from those
/// upwind of it, and keeps what is left of its water.
fn wring(cells: &mut [Kept], land: &Land, way: usize) {
    let [across, down] = land.size;
    let angle = way as f64 / WAYS as f64 * std::f64::consts::TAU;
    let blown = [angle.cos(), angle.sin()];
    let forward = blown.map(|along| along >= 0.0);
    let mut left = vec![1.0f64; cells.len()];
    // The second time round takes in what bends back against the way.
    for _ in 0..2 {
        for row in 0..down {
            let z = if forward[1] { row } else { down - 1 - row };
            for turn in 0..across {
                let x = if forward[0] { turn } else { across - 1 - turn };
                let cell = x + z * across;
                let here = Here(cells[cell]);
                let wind = here.wind(blown);
                let most = wind[0].abs().max(wind[1].abs());
                if most < 1e-6 {
                    continue;
                }
                // Back to the line between the cells next to it.
                let back = wind.map(|along| -along / most);
                let there = [(x, back[0], across), (z, back[1], down)]
                    .map(|(own, back, cells)| (own as f64 + back, cells as f64 - 1.0));
                let from = if there.iter().any(|&(at, last)| at < 0.0 || at > last) {
                    1.0
                } else {
                    let [x, z] = there.map(|(at, _)| at);
                    let low = [x.floor() as usize, z.floor() as usize];
                    let part = [x.fract(), z.fract()];
                    let read = |i: usize, j: usize| {
                        let (x, z) = ((low[0] + i).min(across - 1), (low[1] + j).min(down - 1));
                        left[x + z * across]
                    };
                    let near = read(0, 0) + (read(1, 0) - read(0, 0)) * part[0];
                    let far = read(0, 1) + (read(1, 1) - read(0, 1)) * part[0];
                    near + (far - near) * part[1]
                };
                let gone = land.cell * back[0].hypot(back[1]);
                left[cell] = left_after(from, here.climb(wind), gone);
            }
        }
    }
    for (cell, left) in cells.iter_mut().zip(left) {
        cell.left[way] = left as f32;
    }
}

/// Lets cold air run downhill for an eighth of an hour and lie level.
fn pour(height: &[f32], pool: &mut [f32], land: &Land) {
    let [across, down] = land.size;
    // A cell gives no more than a share of what lies in it to each side.
    let ease = (0.9 * (512.0 / land.cell).powi(2)).min(0.22) as f32;
    let goes = |level: f32, beside: f32, own: f32, other: f32| {
        let drop = level - beside;
        let from = if drop > 0.0 { own } else { other };
        let most = from * 0.22;
        (drop * ease).clamp(-most, most)
    };
    let mut change = vec![0.0f32; pool.len()];
    for _ in 0..POURS {
        change.fill(0.0);
        for z in 0..down {
            let row = z * across;
            for cell in row..row + across - 1 {
                let beside = cell + 1;
                let (own, other) = (pool[cell], pool[beside]);
                let goes = goes(height[cell] + own, height[beside] + other, own, other);
                change[cell] -= goes;
                change[beside] += goes;
            }
        }
        for cell in 0..across * (down - 1) {
            let beside = cell + across;
            let (own, other) = (pool[cell], pool[beside]);
            let goes = goes(height[cell] + own, height[beside] + other, own, other);
            change[cell] -= goes;
            change[beside] += goes;
        }
        for (pool, change) in pool.iter_mut().zip(&change) {
            *pool += change;
        }
    }
}

/// The mean over a square of `reach` cells to each side.
fn blurred(values: &[f32], [across, down]: [usize; 2], reach: usize) -> Vec<f32> {
    let mut from = values.to_vec();
    for (stride, cells, lines, line_stride) in
        [(1, across, down, across), (across, down, across, 1)]
    {
        let mut to = vec![0.0; from.len()];
        for line in 0..lines {
            let at = |own: usize| line * line_stride + own * stride;
            let mut sum = 0.0f64;
            let (mut low, mut high) = (0, 0);
            for own in 0..cells {
                while high < (own + reach + 1).min(cells) {
                    sum += f64::from(from[at(high)]);
                    high += 1;
                }
                while low + reach < own {
                    sum -= f64::from(from[at(low)]);
                    low += 1;
                }
                to[at(own)] = (sum / (high - low) as f64) as f32;
            }
        }
        from = to;
    }
    from
}

/// The wind over the land when `blown` blows over flat land: the least change
/// to it that piles no air up anywhere under the lid. `thick` is the air
/// between the ground and the lid.
fn bend(thick: &[f32], size: [usize; 2], blown: [f32; 2]) -> Vec<[f32; 2]> {
    let push = pushed(thick, size, blown);
    let [across, down] = size;
    let face = |a: usize, b: usize| (thick[a] + thick[b]) / 2.0;
    (0..thick.len())
        .map(|cell| {
            let own = [(cell % across, across, 1), (cell / across, down, across)];
            let mut wind = blown;
            for (axis, (own, cells, stride)) in own.into_iter().enumerate() {
                if own == 0 || own + 1 >= cells {
                    continue;
                }
                let (low, high) = (cell - stride, cell + stride);
                let into = face(cell, low) * (blown[axis] + push[cell] - push[low]);
                let out = face(cell, high) * (blown[axis] + push[high] - push[cell]);
                wind[axis] = (into + out) / (2.0 * thick[cell]);
            }
            let slower = (FASTEST / wind[0].hypot(wind[1])).min(1.0);
            wind.map(|along| along * slower)
        })
        .collect()
}

/// What pushes the air aside, a cell's worth at a time: first over a coarser
/// land, then here from there.
fn pushed(thick: &[f32], size: [usize; 2], blown: [f32; 2]) -> Vec<f32> {
    const TURNS: usize = 60;
    let [across, down] = size;
    let mut push = vec![0.0f32; thick.len()];
    if across.min(down) < 3 {
        return push;
    }
    if across.min(down) > 16 {
        let half = [across.div_ceil(2), down.div_ceil(2)];
        let coarse: Vec<f32> = (0..half[0] * half[1])
            .map(|at| {
                let (x, z) = (2 * (at % half[0]), 2 * (at / half[0]));
                let (right, below) = ((x + 1).min(across - 1), (z + 1).min(down - 1));
                let read = |x: usize, z: usize| thick[x + z * across];
                (read(x, z) + read(right, z) + read(x, below) + read(right, below)) / 4.0
            })
            .collect();
        let pushes = pushed(&coarse, half, blown);
        for (cell, push) in push.iter_mut().enumerate() {
            let own = [(cell % across, half[0]), (cell / across, half[1])];
            let [x, z] = own.map(|(own, cells)| {
                let at = ((own as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, cells as f32 - 1.0);
                let low = (at as usize).min(cells - 2);
                (low, at - low as f32)
            });
            let read = |i: usize, j: usize| pushes[x.0 + i + (z.0 + j) * half[0]];
            let near = read(0, 0) + (read(1, 0) - read(0, 0)) * x.1;
            let far = read(0, 1) + (read(1, 1) - read(0, 1)) * x.1;
            // Its cells are twice as wide.
            *push = 2.0 * (near + (far - near) * z.1);
        }
        for x in 0..across {
            push[x] = 0.0;
            push[x + (down - 1) * across] = 0.0;
        }
        for z in 0..down {
            push[z * across] = 0.0;
            push[across - 1 + z * across] = 0.0;
        }
    }
    // Red and black cells in turn, over-relaxed.
    for _ in 0..TURNS {
        for colour in 0..2 {
            for z in 1..down - 1 {
                for x in (1 + (z + colour) % 2..across - 1).step_by(2) {
                    let cell = x + z * across;
                    let own = thick[cell];
                    let faces = [
                        (cell + 1, blown[0]),
                        (cell - 1, -blown[0]),
                        (cell + across, blown[1]),
                        (cell - across, -blown[1]),
                    ];
                    let (mut sum, mut of) = (0.0, 0.0);
                    for (beside, way) in faces {
                        let open = own + thick[beside];
                        sum += open * (push[beside] + way);
                        of += open;
                    }
                    push[cell] += 1.7 * (sum / of - push[cell]);
                }
            }
        }
    }
    push
}
