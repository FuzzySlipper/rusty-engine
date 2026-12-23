//! Plays a scene with the water on one way of splitting its cells.

use std::time::{Duration, Instant};

use crate::space::{
    open_mask, open_masks, NodeId, Space, Split, CELL_METRES, CELL_VOXELS, VOXEL_METRES,
    VOXEL_VOLUME,
};
use svc_water::WaterGrid;
use voxel_bodies_fixture::Grid;

use crate::{
    scenes::{Act, Scene},
    Edited, Params, Water,
};

const NO_ROOM: u8 = u8::MAX;

/// Open ground beyond a space's high x edge: a column field that takes what
/// leaves the space there and gives back what flows in again.
#[derive(Debug, Clone)]
pub struct Beyond {
    pub field: WaterGrid,
    /// The space's nodes at that edge, by the field's row (z) they stand in.
    edge: Vec<Vec<NodeId>>,
    /// Water that crossed into the field, less what came back, m³.
    pub crossed: f64,
    /// What each row still owes its cell: the field keeps depths in f32, so
    /// it never takes quite what crossed.
    rest: Vec<f64>,
    owed: f32,
}

/// What a run has cost so far.
#[derive(Debug, Clone, Copy, Default)]
pub struct Cost {
    pub stepping: Duration,
    pub steps: u32,
    /// The most nodes and links awake at once.
    pub nodes: usize,
    pub links: usize,
    pub edits: u32,
    pub editing: Duration,
    pub slowest_edit: Duration,
}

/// A scene as it plays.
#[derive(Debug, Clone)]
pub struct Run {
    pub scene: Scene,
    pub grid: Grid,
    pub space: Space,
    pub water: Water,
    pub beyond: Option<Beyond>,
    pub cost: Cost,
    /// All the water it started with, m³.
    pub poured: f64,
    pub edited: Vec<(f64, Edited)>,
    dt: f32,
    next_act: usize,
    room: Vec<u8>,
}

/// The edge of the smallest node a split makes.
pub fn node_edge(split: Split) -> f32 {
    match split {
        Split::Blocks(edge) => f32::from(edge) * VOXEL_METRES,
        _ => CELL_METRES,
    }
}

impl Run {
    pub fn new(scene: &Scene, split: Split, params: Params) -> Self {
        let grid = scene.grid.clone();
        let cells = grid.dims.map(|edge| edge as usize / CELL_VOXELS);
        let open = |at: [usize; 3]| grid.get(at.map(|at| at as u32)) == 0;
        let space = Space::new(cells, open_masks(cells, open), split);
        let mut water = Water::new(&space, params);
        // The water goes where its voxels are, whatever the split makes of
        // them.
        let mut poured = 0.0;
        for body in &scene.water {
            for (id, node) in space.nodes().iter().enumerate() {
                let Some(node) = node else { continue };
                let corner = space
                    .cell_place(node.cell as usize)
                    .map(|at| at * CELL_VOXELS);
                let mut voxels = 0;
                for (y, &word) in node.voxels.iter().enumerate() {
                    for bit in bits(word) {
                        let at = [corner[0] + bit % 8, corner[1] + y, corner[2] + bit / 8];
                        voxels += u32::from(body.contains(at.map(|at| at as u32)));
                    }
                }
                let volume = f64::from(voxels) * f64::from(VOXEL_VOLUME);
                if volume > 0.0 {
                    water.add(id as u32, volume);
                    poured += volume;
                }
            }
        }
        let room = (0..grid.cells.len())
            .map(|index| {
                let at = grid.cell(index);
                let found = scene.rooms.iter().position(|(_, room)| room.contains(at));
                found.map_or(NO_ROOM, |at| at as u8)
            })
            .collect();
        let dt = water.stable_step(node_edge(split)).min(1.0 / 60.0);
        Self {
            scene: scene.clone(),
            grid,
            space,
            water,
            beyond: None,
            cost: Cost::default(),
            poured,
            edited: Vec::new(),
            dt,
            next_act: 0,
            room,
        }
    }

    /// Joins a field to the space's high x edge. The field's row `z` meets
    /// the space's cells of that `z`; its beds are in the space's heights.
    pub fn join(&mut self, field: WaterGrid) {
        let [width, height, length] = self.space.cells();
        let edge = (0..length)
            .map(|z| {
                (0..height)
                    .flat_map(|y| {
                        self.space
                            .cell_nodes(self.space.cell_index([width - 1, y, z]))
                    })
                    .copied()
                    .collect()
            })
            .collect();
        self.beyond = Some(Beyond {
            field,
            edge,
            crossed: 0.0,
            rest: vec![0.0; length],
            owed: 0.0,
        });
        self.show();
    }

    pub fn dt(&self) -> f32 {
        self.dt
    }

    /// Plays on until `time`.
    pub fn advance(&mut self, time: f64) {
        while self.water.time() < time {
            while let Some((at, act)) = self.scene.acts.get(self.next_act) {
                if *at > self.water.time() {
                    break;
                }
                let act = act.clone();
                self.next_act += 1;
                self.perform(&act);
            }
            let start = Instant::now();
            for _ in 0..16 {
                self.water.step(&self.space, self.dt);
                self.exchange();
                self.cost.steps += 1;
                let next = self
                    .scene
                    .acts
                    .get(self.next_act)
                    .map_or(time, |act| act.0.min(time));
                if self.water.time() >= next {
                    break;
                }
            }
            self.cost.stepping += start.elapsed();
            let (nodes, links) = self.water.awake();
            self.cost.nodes = self.cost.nodes.max(nodes);
            self.cost.links = self.cost.links.max(links);
        }
    }

    /// Holds the space's edge at the heights the field stands at.
    fn show(&mut self) {
        let Some(beyond) = &self.beyond else { return };
        for (z, nodes) in beyond.edge.iter().enumerate() {
            let cell = beyond.field.index(0, z);
            let head = if beyond.field.is_wet(cell) {
                beyond.field.surface(cell).max(-1.0)
            } else {
                -1.0
            };
            for &node in nodes {
                self.water.hold(node, head);
            }
        }
    }

    /// Hands the field what crossed the edge in the last step, and moves it
    /// on.
    fn exchange(&mut self) {
        let Some(beyond) = &mut self.beyond else {
            return;
        };
        let area = f64::from(beyond.field.cell_size().powi(2));
        for (z, nodes) in beyond.edge.iter().enumerate() {
            let cell = beyond.field.index(0, z);
            let rest = &mut beyond.rest[z];
            *rest += (nodes.iter())
                .map(|&node| self.water.received(node))
                .sum::<f64>();
            if *rest != 0.0 {
                let before = beyond.field.depth()[cell];
                let after = (before + (*rest / area) as f32).max(0.0);
                beyond.field.depth_mut()[cell] = after;
                let took = (f64::from(after) - f64::from(before)) * area;
                *rest -= took;
                beyond.crossed += took;
            }
        }
        beyond.owed += self.dt;
        let step = beyond.field.stable_step(0.5).min(1.0 / 30.0);
        if beyond.owed >= step {
            beyond.field.step(step, 1);
            beyond.owed -= step;
        }
        self.show();
    }

    /// The water here and what crossed into the field, less all that was
    /// poured, m³.
    pub fn balance(&self) -> f64 {
        let beyond = self.beyond.as_ref();
        let crossed = beyond.map_or(0.0, |b| b.crossed + b.rest.iter().sum::<f64>());
        let lost: f64 = self.edited.iter().map(|(_, edited)| edited.lost).sum();
        self.water.volume() + crossed + lost - self.poured
    }

    /// Lets go of the space and its water and brings them back from the
    /// voxels and what was saved, as when the area is unloaded and returns.
    /// The field beyond keeps what it holds and stays joined. Says how many
    /// bytes were kept.
    pub fn unload_and_return(&mut self) -> usize {
        let saved = self.water.save(&self.space);
        let (cells, split) = (self.space.cells(), self.space.split());
        let grid = &self.grid;
        let open = |at: [usize; 3]| grid.get(at.map(|at| at as u32)) == 0;
        self.space = Space::new(cells, open_masks(cells, open), split);
        let time = self.water.time();
        self.water = self.water.dry(&self.space);
        self.water.restore(&self.space, &saved);
        debug_assert_eq!(time, self.water.time());
        if let Some(beyond) = self.beyond.take() {
            self.join(beyond.field);
            let joined = self.beyond.as_mut().expect("joined");
            (joined.crossed, joined.rest, joined.owed) = (beyond.crossed, beyond.rest, beyond.owed);
        }
        std::mem::size_of_val(&*saved)
    }

    /// Does an act to the voxels, the space and the water.
    pub fn perform(&mut self, act: &Act) -> Edited {
        let changed = Scene::perform(&mut self.grid, act);
        let mut cells: Vec<usize> = (changed.iter())
            .map(|at| {
                self.space
                    .cell_index(at.map(|at| at as usize / CELL_VOXELS))
            })
            .collect();
        cells.sort_unstable();
        cells.dedup();
        let start = Instant::now();
        let grid = &self.grid;
        let open = |at: [usize; 3]| grid.get(at.map(|at| at as u32)) == 0;
        let masks: Vec<_> = (cells.into_iter())
            .map(|cell| (cell, open_mask(self.space.cell_place(cell), open)))
            .collect();
        let edited = self.water.edit(&mut self.space, masks);
        let took = start.elapsed();
        self.cost.edits += 1;
        self.cost.editing += took;
        self.cost.slowest_edit = self.cost.slowest_edit.max(took);
        self.edited.push((self.water.time(), edited));
        edited
    }

    /// The water in each room, m³, from the voxels it stands in.
    pub fn rooms(&self) -> Vec<f64> {
        let mut rooms = vec![0.0; self.scene.rooms.len()];
        let [width, height, _] = self.grid.dims.map(|edge| edge as usize);
        self.each_filled(|[x, y, z], share| {
            let room = self.room[x + width * (y + height * z)];
            if room != NO_ROOM {
                rooms[usize::from(room)] += f64::from(share) * f64::from(VOXEL_VOLUME);
            }
        });
        rooms
    }

    /// Every voxel that holds water and the share of it that is full, from
    /// the bottom of each node up.
    pub fn each_filled(&self, each: impl FnMut([usize; 3], f32)) {
        self.each_filled_by(|node| self.water.node_volume(node), each);
    }

    /// The same without what is falling through the air.
    pub fn each_standing(&self, each: impl FnMut([usize; 3], f32)) {
        let stands = |node| {
            let falling = f64::from(self.water.falling(node));
            self.water.node_volume(node) * (1.0 - falling)
        };
        self.each_filled_by(stands, each);
    }

    fn each_filled_by(
        &self,
        volume: impl Fn(NodeId) -> f64,
        mut each: impl FnMut([usize; 3], f32),
    ) {
        for (id, node) in self.space.nodes().iter().enumerate() {
            let Some(node) = node else { continue };
            let mut left = volume(id as u32) as f32 / VOXEL_VOLUME;
            if left <= 1.0e-4 {
                continue;
            }
            let corner = self
                .space
                .cell_place(node.cell as usize)
                .map(|at| at * CELL_VOXELS);
            let all: u32 = node.voxels.iter().map(|word| word.count_ones()).sum();
            // What a full node holds under pressure is still where it is.
            let over = (left / all as f32).max(1.0);
            for (y, &word) in node.voxels.iter().enumerate() {
                let count = word.count_ones() as f32;
                if count == 0.0 {
                    continue;
                }
                let share = (left / count).min(over);
                for bit in bits(word) {
                    each(
                        [corner[0] + bit % 8, corner[1] + y, corner[2] + bit / 8],
                        share,
                    );
                }
                left -= share * count;
                if left <= 0.0 {
                    break;
                }
            }
        }
    }
}

fn bits(mut word: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let bit = (word != 0).then(|| word.trailing_zeros() as usize)?;
        word &= word - 1;
        Some(bit)
    })
}
