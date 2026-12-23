//! What hits the corridor: impacts, rays and placed charges, and the hero
//! sequence that fires them. Lengths are in cells.

use serde::{Deserialize, Serialize};

use crate::{controls, corridor::*, material::material, CellBox, Grid, Impulse, Rng, Sphere};

/// A round against walls and pillars.
pub const ROUND_POWER: u8 = 2;
/// One pellet of a spread: reinforcing bar stops it.
pub const PELLET_POWER: u8 = 1;
/// A charge takes everything but hull and floor.
pub const BLAST_POWER: u8 = 200;
/// How much farther out than a hit its scorch reaches.
pub const SCORCH: f64 = 1.0;

/// One spherical hit in a body's own cells: it removes the solid cells its
/// sphere holds whose resistance its power reaches, then scorches what is
/// left within [`SCORCH`] more.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Impact {
    pub centre: [f64; 3],
    pub radius: f64,
    pub power: u8,
}

/// What one batch changed: cell indices, ascending.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub removed: Vec<u32>,
    /// Cells that stay solid with a new material.
    pub painted: Vec<(u32, u8)>,
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.painted.is_empty()
    }
}

/// Applies `impacts` and removes `boxes` as one batch: every removal first,
/// so no hit scorches a cell another takes, then the scorch.
pub fn strike(grid: &mut Grid, impacts: &[Impact], boxes: &[CellBox]) -> Edit {
    let mut removed = Vec::new();
    for part in boxes {
        for cell in cells_of(*part) {
            take(grid, cell, u8::MAX, &mut removed);
        }
    }
    for impact in impacts {
        let sphere = Sphere::new(impact.centre, impact.radius);
        for cell in cells_of(sphere.reach(grid.dims)) {
            if sphere.contains(cell) {
                take(grid, cell, impact.power, &mut removed);
            }
        }
    }
    let mut painted = Vec::new();
    for impact in impacts {
        let sphere = Sphere::new(impact.centre, impact.radius + SCORCH);
        for cell in cells_of(sphere.reach(grid.dims)) {
            let index = grid.index(cell);
            let held = grid.cells[index];
            if held == 0 || !sphere.contains(cell) {
                continue;
            }
            let scorched = material(held).scorched;
            if scorched != held {
                grid.cells[index] = scorched;
                painted.push((index as u32, scorched));
            }
        }
    }
    removed.sort_unstable();
    painted.sort_unstable();
    Edit { removed, painted }
}

fn take(grid: &mut Grid, cell: [u32; 3], power: u8, removed: &mut Vec<u32>) {
    let index = grid.index(cell);
    let held = grid.cells[index];
    if held != 0 && power >= material(held).resistance {
        grid.cells[index] = 0;
        removed.push(index as u32);
    }
}

fn cells_of(part: CellBox) -> impl Iterator<Item = [u32; 3]> {
    let CellBox { min, max } = part;
    (min[2]..max[2]).flat_map(move |z| {
        (min[1]..max[1]).flat_map(move |y| (min[0]..max[0]).map(move |x| [x, y, z]))
    })
}

/// A bullet's path in room cells and the hit it makes where it lands.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    pub origin: [f64; 3],
    /// Of unit length.
    pub direction: [f64; 3],
    pub radius: f64,
    pub power: u8,
}

impl Shot {
    pub fn aimed(origin: [f64; 3], target: [f64; 3], radius: f64, power: u8) -> Self {
        let along: [f64; 3] = std::array::from_fn(|axis| target[axis] - origin[axis]);
        let length = along.iter().map(|part| part * part).sum::<f64>().sqrt();
        Self {
            origin,
            direction: along.map(|part| part / length),
            radius,
            power,
        }
    }

    /// How far past the surface the hit's centre lies: a round digs in.
    pub fn bite(&self) -> f64 {
        self.radius * 0.4
    }
}

/// The first solid cell a ray meets in a grid's own cells, and how far along.
pub fn first_hit(grid: &Grid, origin: [f64; 3], direction: [f64; 3]) -> Option<([u32; 3], f64)> {
    let dims = grid.dims.map(f64::from);
    let (mut enter, mut leave) = (0.0f64, f64::INFINITY);
    for axis in 0..3 {
        if direction[axis] == 0.0 {
            if origin[axis] < 0.0 || origin[axis] >= dims[axis] {
                return None;
            }
            continue;
        }
        let ends = [0.0, dims[axis]].map(|edge| (edge - origin[axis]) / direction[axis]);
        enter = enter.max(ends[0].min(ends[1]));
        leave = leave.min(ends[0].max(ends[1]));
    }
    if enter >= leave {
        return None;
    }
    let mut cell: [i64; 3] = std::array::from_fn(|axis| {
        let at = origin[axis] + direction[axis] * enter;
        (at.floor() as i64).clamp(0, i64::from(grid.dims[axis]) - 1)
    });
    let mut at = enter;
    loop {
        let here = cell.map(|edge| edge as u32);
        if grid.get(here) != 0 {
            return Some((here, at));
        }
        let crossing = |axis: usize| {
            let edge = cell[axis] + i64::from(direction[axis] > 0.0);
            (edge as f64 - origin[axis]) / direction[axis]
        };
        // Equal crossings step x, then y, then z.
        let axis = (0..3)
            .filter(|&axis| direction[axis] != 0.0)
            .min_by(|&a, &b| crossing(a).total_cmp(&crossing(b)))?;
        at = crossing(axis);
        cell[axis] += if direction[axis] > 0.0 { 1 } else { -1 };
        if !(0..i64::from(grid.dims[axis])).contains(&cell[axis]) {
            return None;
        }
    }
}

/// A charge set in a body rather than fired at it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Charge {
    pub body: &'static str,
    /// In the body's own cells, as the boxes are.
    pub cut: Option<Sphere>,
    pub boxes: &'static [CellBox],
    /// On the piece it frees.
    pub impulse: Option<Impulse>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cue {
    Shot(Shot),
    Charge(Charge),
}

/// The seed of the hero sequence's spread.
pub const HERO_SEED: u64 = 0x4d61_7273;
/// Where every shot leaves from: just under the wide view's eye.
pub const MUZZLE: [f64; 3] = [36.0, 13.4, 4.0];
pub const RAKE_START: u32 = 30;
pub const RAKE_EVERY: u32 = 4;
pub const SPREAD_TICKS: [u32; 4] = [210, 235, 260, 285];
pub const PELLETS: u32 = 7;
/// When the left pillar is cut in two.
pub const PILLAR_TICK: u32 = 330;
/// When the door comes off: the first frame that daylight enters.
pub const DOOR_TICK: u32 = 450;
pub const HERO_TICKS: u32 = 600;

/// Of its control's push: under a ceiling the pillar's top has no room to tip
/// until it has dropped, and with less it settles upright on its stump.
const PILLAR_PUSH: f64 = 2.0;

const ROUND: f64 = 2.4;
const PELLET: f64 = 1.6;

/// The hero sequence as `(tick, cue)`, in tick order: forty rounds across the
/// side wall, the bulkhead and the right pillar, four spreads into the
/// barricade, then the two structural controls.
pub fn hero() -> Vec<(u32, Cue)> {
    let mut rng = Rng(HERO_SEED);
    let mut cues = Vec::new();
    let mut round = |cues: &mut Vec<(u32, Cue)>, target: [f64; 3]| {
        let target = target.map(|edge| edge + rng.between(-0.6, 0.6));
        let tick = RAKE_START + RAKE_EVERY * cues.len() as u32;
        let shot = Shot::aimed(MUZZLE, target, ROUND, ROUND_POWER);
        cues.push((tick, Cue::Shot(shot)));
    };
    let share = |index: u32, count: u32| f64::from(index) / f64::from(count - 1);
    // Along the wall beside the pillar, rising and falling.
    for index in 0..12 {
        let along = share(index, 12);
        let height = 16.5 + 2.2 * (along * 9.0).sin();
        round(&mut cues, [4.0, height, 9.0 + 12.0 * along]);
    }
    // Across the bulkhead and back over its middle, so some go through.
    for index in 0..14 {
        let along = share(index, 14);
        let across = 5.5 + 7.0 * (1.0 - (2.0 * along - 1.0).abs());
        round(&mut cues, [across, 11.0 + 8.0 * along, 49.0]);
    }
    // Up and down the right pillar's near face.
    for index in 0..14 {
        let along = share(index, 14);
        let across = 38.0 + 3.2 * (along * 14.0).sin();
        round(&mut cues, [across, 6.0 + 17.0 * along, 34.0]);
    }
    for (spread, tick) in SPREAD_TICKS.into_iter().enumerate() {
        let middle = [13.5 + 2.6 * spread as f64, 8.6, 13.0];
        for pellet in 0..PELLETS {
            let turn = std::f64::consts::TAU * f64::from(pellet) / f64::from(PELLETS - 1);
            let out = if pellet == PELLETS - 1 { 0.0 } else { 2.3 };
            let target = [
                middle[0] + out * turn.cos() + rng.between(-0.5, 0.5),
                middle[1] + out * turn.sin() + rng.between(-0.5, 0.5),
                middle[2],
            ];
            let shot = Shot::aimed(MUZZLE, target, PELLET, PELLET_POWER);
            cues.push((tick, Cue::Shot(shot)));
        }
    }
    for (tick, body, control, push) in [
        (PILLAR_TICK, "left pillar", controls::PILLAR, PILLAR_PUSH),
        (DOOR_TICK, "door", controls::DOOR, 1.0),
    ] {
        let impulse = Impulse {
            newton_seconds: control.impulse.newton_seconds.map(|part| part * push),
            ..control.impulse
        };
        let charge = Charge {
            body,
            cut: Some(control.cut),
            boxes: control.removed_boxes,
            impulse: Some(impulse),
        };
        cues.push((tick, Cue::Charge(charge)));
    }
    // The door's charge takes the frame's lugs with its hinges.
    let lugs = Charge {
        body: "shell",
        cut: None,
        boxes: LUGS,
        impulse: None,
    };
    cues.push((DOOR_TICK, Cue::Charge(lugs)));
    cues
}

/// Down the hall at the middle of the door: the intact door stops it, and it
/// flies on through the hole the door control leaves.
pub fn door_probe() -> Shot {
    let middle =
        std::array::from_fn(|axis| f64::from(DOOR_ORIGIN[axis]) + controls::DOOR.cut.centre[axis]);
    Shot::aimed([24.0, 14.0, 24.0], middle, ROUND, ROUND_POWER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_passes_the_hole_where_the_door_stopped_it() {
        let probe = door_probe();
        let origin = std::array::from_fn(|axis| probe.origin[axis] - f64::from(DOOR_ORIGIN[axis]));
        let mut grid = door();
        let (cell, _) = first_hit(&grid, origin, probe.direction).expect("the door stops it");
        assert_eq!(cell[2], 0);
        let cut = controls::DOOR.cut;
        let impact = Impact {
            centre: cut.centre,
            radius: cut.radius,
            power: BLAST_POWER,
        };
        let edit = strike(&mut grid, &[impact], controls::DOOR.removed_boxes);
        assert_eq!(edit.removed.len(), controls::DOOR.expected.removed);
        assert_eq!(first_hit(&grid, origin, probe.direction), None);
    }

    #[test]
    fn a_scorch_keeps_every_cell_it_paints() {
        let mut grid = pillar();
        let solid = grid.solid_count();
        let impact = Impact {
            centre: [5.0, 12.0, 0.0],
            radius: 2.4,
            power: ROUND_POWER,
        };
        let edit = strike(&mut grid, &[impact], &[]);
        assert!(!edit.painted.is_empty());
        assert_eq!(grid.solid_count(), solid - edit.removed.len());
        // The same hit again finds nothing to take and nothing to darken.
        assert!(strike(&mut grid, &[impact], &[]).is_empty());
    }
}
