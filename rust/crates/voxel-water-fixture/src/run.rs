//! Plays a scene as a voxel place does: time in ticks, edits as they fall.

use std::time::{Duration, Instant};

use flow_water::{
    space::NodeId, Body, Displaced, Given, Mesh, Outside, Pool, Readings, Sheet, Tank, Walls, Water,
};
use svc_water::WaterGrid;
use voxel_bodies_fixture::Grid;
use voxel_pockets::{Pockets, Voxels, AIR};

use crate::{
    scenes::{Act, Scene, GLASS},
    SIDE, VOXEL,
};

/// Seconds between two looks at the story.
pub const TICK: f64 = 1.0 / 60.0;
const NO_ROOM: u8 = u8::MAX;

/// Open ground beyond a place's high x edge: a column field that takes what
/// leaves the place there and gives back what flows in again.
#[derive(Debug, Clone)]
struct Beyond {
    field: WaterGrid,
    /// Water that crossed into the field, less what came back, m³.
    crossed: f64,
    /// What each row's cell took of what crossed there: the field keeps
    /// depths in f32, so never quite all.
    took: Vec<f64>,
    owed: f64,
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
    /// Reading the voxels again, and taking the water over to that.
    pub reading: Duration,
    pub editing: Duration,
    pub pressing: Duration,
}

/// A scene as it plays.
#[derive(Debug, Clone)]
pub struct Run {
    pub scene: Scene,
    pub grid: Grid,
    voxels: Voxels,
    pub pockets: Pockets,
    pub water: Water,
    pub sheet: Sheet,
    /// What gives way under the water, which goes at once, and when it did.
    pub walls: Walls,
    pub given: Vec<(f64, Given)>,
    beyond: Option<Beyond>,
    pub cost: Cost,
    pub edited: Vec<(f64, Displaced)>,
    ticks: u32,
    next_act: usize,
    room: Vec<u8>,
}

impl Run {
    pub fn new(scene: &Scene) -> Self {
        Self::with(scene, SIDE)
    }

    /// With so many voxels along a cell.
    pub fn with(scene: &Scene, side: usize) -> Self {
        let grid = scene.grid.clone();
        let size = grid.dims.map(|edge| edge as usize);
        let mut voxels = Voxels::filled(size, 0);
        for (index, &material) in grid.cells.iter().enumerate() {
            voxels.set(grid.cell(index).map(|at| at as usize), material);
        }
        let pockets = Pockets::read(&voxels, side);
        let mut water = Water::new(&pockets, f64::from(VOXEL));
        let tanks: Vec<Tank> = (scene.water.iter())
            .map(|body| Tank {
                min: body.min.map(to_usize),
                max: body.max.map(to_usize),
                level: body.max[1] as f32 * VOXEL,
            })
            .collect();
        water.fill(&pockets, &tanks);
        let room = (0..grid.cells.len())
            .map(|index| {
                let at = grid.cell(index);
                let found = scene.rooms.iter().position(|(_, room)| room.contains(at));
                found.map_or(NO_ROOM, |at| at as u8)
            })
            .collect();
        let sheet = Sheet::new(&pockets, &water, clear());
        Self {
            scene: scene.clone(),
            grid,
            voxels,
            pockets,
            water,
            sheet,
            walls: Walls::new(f64::from(VOXEL)),
            given: Vec::new(),
            beyond: None,
            cost: Cost::default(),
            edited: Vec::new(),
            ticks: 0,
            next_act: 0,
            room,
        }
    }

    /// Joins a field to the place's high x edge. The field's row `z` meets
    /// the place's metre of that `z`; its beds are in the place's heights.
    pub fn join(&mut self, field: WaterGrid) {
        self.beyond = Some(Beyond {
            took: vec![0.0; field.length()],
            field,
            crossed: 0.0,
            owed: 0.0,
        });
        self.show();
    }

    /// The field past the edge, and what has crossed into it, m³.
    pub fn beyond(&self) -> Option<(&WaterGrid, f64)> {
        self.beyond
            .as_ref()
            .map(|beyond| (&beyond.field, beyond.crossed))
    }

    pub fn time(&self) -> f64 {
        f64::from(self.ticks) * TICK
    }

    /// Plays on until `time`.
    pub fn advance(&mut self, time: f64) {
        while self.time() < time - 1.0e-6 {
            while let Some((at, act)) = self.scene.acts.get(self.next_act) {
                if *at > self.time() {
                    break;
                }
                let act = act.clone();
                self.next_act += 1;
                self.perform(&act);
            }
            self.ticks += 1;
            if self.water.rests() && self.beyond.is_none() && !self.walls.waits() {
                continue;
            }
            let start = Instant::now();
            self.cost.steps += self.water.run(TICK);
            self.cost.stepping += start.elapsed();
            let start = Instant::now();
            let given = self.walls.run(&self.pockets, &self.water, TICK);
            self.cost.pressing += start.elapsed();
            self.give_way(given);
            self.exchange();
            let (nodes, links) = self.water.awake();
            self.cost.nodes = self.cost.nodes.max(nodes);
            self.cost.links = self.cost.links.max(links);
        }
    }

    fn give_way(&mut self, given: Given) {
        if given.is_empty() {
            return;
        }
        let mut gone: Vec<[u32; 3]> = Vec::new();
        for gave in &given.voxels {
            gone.push(gave.voxel.map(|at| at as u32));
        }
        for burst in &given.pieces {
            let piece = self.walls.piece(burst.piece).expect("a piece that stood");
            gone.extend(piece.voxels.iter().map(|voxel| voxel.map(|at| at as u32)));
        }
        for at in &gone {
            self.grid.set(*at, AIR);
        }
        for burst in &given.pieces {
            self.walls.set_piece(&self.pockets, burst.piece, None);
        }
        self.given.push((self.time(), given));
        self.read_again(gone);
    }

    /// Holds the place's edge at the heights the field stands at.
    fn show(&mut self) {
        let Some(beyond) = &self.beyond else { return };
        let [width, height, _] = self.grid.dims.map(|edge| edge as f32 * VOXEL);
        for z in 0..beyond.field.length() {
            let cell = beyond.field.index(0, z);
            let area = f64::from(beyond.field.cell_size().powi(2));
            let outside = Outside {
                min: [width, 0.0, z as f32],
                max: [width, height, z as f32 + 0.999],
                level: beyond.field.surface(cell).into(),
                account: z as u64,
                pool: Some(Pool {
                    bed: beyond.field.bed()[cell],
                    area,
                    had: beyond.took[z],
                    most: f64::from(beyond.field.depth()[cell]) * area - beyond.took[z],
                }),
                goes_on: false,
            };
            self.water.set_outside(z as u64, Some(outside));
        }
    }

    /// Hands the field what crossed the edge, and moves it on.
    fn exchange(&mut self) {
        let Some(beyond) = &mut self.beyond else {
            return;
        };
        let area = f64::from(beyond.field.cell_size().powi(2));
        for (&z, crossed) in self.water.crossed() {
            let z = z as usize;
            let cell = beyond.field.index(0, z);
            let before = beyond.field.depth()[cell];
            let rest = crossed - beyond.took[z];
            let after = (before + (rest / area) as f32).max(0.0);
            beyond.field.depth_mut()[cell] = after;
            let took = (f64::from(after) - f64::from(before)) * area;
            beyond.took[z] += took;
            beyond.crossed += took;
        }
        beyond.owed += TICK;
        let step = beyond.field.stable_step(0.5).min(1.0 / 30.0);
        if beyond.owed >= f64::from(step) {
            beyond.field.step(step, 1);
            beyond.owed -= f64::from(step);
        }
        self.show();
    }

    /// The water here and what left it, less all that it was given, m³.
    pub fn balance(&self) -> f64 {
        let account = self.water.account();
        self.water.volume() + account.taken + account.left + account.lost - account.given
    }

    /// Lets go of the place and its water and brings them back from the
    /// voxels and what was saved, as when the area is unloaded and returns.
    /// The field beyond keeps what it holds and stays joined.
    pub fn unload_and_return(&mut self) {
        let (_, readings) = self.sheet.read(&self.pockets, &self.water);
        let saved = readings.save(&self.pockets);
        self.pockets = Pockets::read(&self.voxels, self.pockets.side());
        if let Some(beyond) = &mut self.beyond {
            // New water counts what crosses from nothing.
            for (&z, crossed) in self.water.crossed() {
                beyond.took[z as usize] -= crossed;
            }
        }
        self.water = Water::new(&self.pockets, f64::from(VOXEL));
        self.water.restore(&self.pockets, &saved);
        self.sheet = Sheet::new(&self.pockets, &self.water, clear());
        self.show();
    }

    /// Does an act to the voxels, the place and the water.
    pub fn perform(&mut self, act: &Act) -> Displaced {
        let changed = Scene::perform(&mut self.grid, act);
        self.read_again(changed)
    }

    /// Takes changed voxels of the grid over to the place and the water.
    fn read_again(&mut self, changed: Vec<[u32; 3]>) -> Displaced {
        let mut cells = Vec::with_capacity(changed.len());
        for at in changed {
            let material = self.grid.get(at);
            let at = at.map(to_usize);
            self.voxels.set(at, material);
            cells.push(self.pockets.cell_at(at.map(|at| at / self.pockets.side())));
        }
        cells.sort_unstable();
        cells.dedup();
        let start = Instant::now();
        let was = self.pockets.clone();
        let change = self.pockets.edit(&self.voxels, cells);
        self.cost.reading += start.elapsed();
        let start = Instant::now();
        let displaced = self.water.edit(&was, &self.pockets, &change);
        self.sheet.edit(&self.pockets, &self.water, &change);
        self.walls.edit(&self.pockets, &change);
        self.cost.editing += start.elapsed();
        self.cost.edits += 1;
        self.edited.push((self.time(), displaced));
        displaced
    }

    /// The water as it is drawn, and as calls read it.
    pub fn read(&mut self) -> (Mesh, Readings) {
        self.sheet.read(&self.pockets, &self.water)
    }

    /// Where the water stands, by the sheet that went over every edit and by
    /// one made of the place as it is.
    pub fn bodies(&mut self) -> [Body; 2] {
        let mut anew = Sheet::new(&self.pockets, &self.water, clear());
        [&mut self.sheet, &mut anew].map(|sheet| {
            sheet.read(&self.pockets, &self.water);
            sheet.body(&self.pockets, &self.water)
        })
    }

    /// The water in each room, m³, from the voxels it stands in.
    pub fn rooms(&self) -> Vec<f64> {
        let mut rooms = vec![0.0; self.scene.rooms.len()];
        self.each_filled(|at, share| {
            let room = self.room[self.voxels.index(at)];
            if room != NO_ROOM {
                rooms[usize::from(room)] += f64::from(share) * f64::from(VOXEL).powi(3);
            }
        });
        rooms
    }

    /// The water in the voxels `inside`, m³.
    pub fn volume(&self, inside: impl Fn([usize; 3]) -> bool) -> f64 {
        let mut sum = 0.0;
        self.each_filled(|at, share| sum += if inside(at) { f64::from(share) } else { 0.0 });
        sum * f64::from(VOXEL).powi(3)
    }

    /// Every voxel that holds water and the share of it that is full, from
    /// the bottom of each node up.
    pub fn each_filled(&self, mut each: impl FnMut([usize; 3], f32)) {
        let side = self.pockets.side();
        for id in 0..self.water.space().nodes().len() as NodeId {
            let Some(node) = &self.water.space().nodes()[id as usize] else {
                continue;
            };
            let Some(pocket) = node.pocket else { continue };
            let mut left = self.water.node_volume(id) as f32 / VOXEL.powi(3);
            if left <= 1.0e-4 {
                continue;
            }
            let shape = &self.pockets.pockets(pocket.cell)[usize::from(pocket.index)];
            let corner = self.pockets.cell_place(pocket.cell).map(|at| at * side);
            // What a full node holds under pressure is still where it is.
            let over = (left / shape.voxels as f32).max(1.0);
            for (y, &count) in shape.by_layer[..side].iter().enumerate() {
                if count == 0 || left <= 0.0 {
                    continue;
                }
                let share = (left / f32::from(count)).min(over);
                for z in 0..side {
                    for x in 0..side {
                        let at = [corner[0] + x, corner[1] + y, corner[2] + z];
                        if self.pockets.pocket_at(at) == Some(pocket) {
                            each(at, share);
                        }
                    }
                }
                left -= share * f32::from(count);
            }
        }
    }
}

fn clear() -> [bool; 256] {
    let mut clear = [false; 256];
    clear[usize::from(GLASS)] = true;
    clear
}

fn to_usize(along: u32) -> usize {
    along as usize
}
