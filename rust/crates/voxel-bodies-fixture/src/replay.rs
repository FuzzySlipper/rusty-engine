//! One recorded run, for playing through any drawing path: the cells and
//! materials that changed, the bodies that came and went, and where each
//! stood, tick by tick. Nothing here says how a body is drawn.
//!
//! [`hero_replay`] is the hero sequence, recorded from the real edit and solver.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{shots::Edit, Grid, Pose};

/// A detached piece with fewer cells than this is rubble: it goes with its
/// parent's removed cells and becomes no body.
pub const RUBBLE: usize = 8;

/// One change. Within a tick they apply in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Event {
    /// A body appears, whole.
    Create {
        body: u32,
        name: String,
        grid: Grid,
        pose: Pose,
        /// It stands by its anchors and does not move.
        fixed: bool,
        /// The body it broke off, with its minimum corner in that body's
        /// cells. The parent's edit of the same tick removed its cells.
        parent: Option<(u32, [u32; 3])>,
    },
    /// Cells left a body or changed material. `rubble` of the removed cells
    /// were pieces too small to become bodies.
    Edit {
        body: u32,
        #[serde(flatten)]
        edit: Edit,
        rubble: u32,
    },
    /// A fixed body lost its last support.
    Freed {
        body: u32,
    },
    Move {
        body: u32,
        pose: Pose,
    },
    Destroy {
        body: u32,
    },
    /// An ordinary mesh of [`staging::PROPS`](crate::staging::PROPS) moved;
    /// the pose is its centre's.
    MoveProp {
        name: String,
        pose: Pose,
    },
}

/// A run: each tick's changes, tick 0 creating the scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Replay {
    pub voxel_size: f64,
    pub steps_per_second: u32,
    pub ticks: Vec<Vec<Event>>,
}

/// One body as a run has it at some tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Staged {
    pub name: String,
    pub grid: Grid,
    pub pose: Pose,
    pub fixed: bool,
}

/// The whole scene of a run at some tick: what a viewer that joins then, or a
/// renderer rebuilt then, starts from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    pub bodies: BTreeMap<u32, Staged>,
    pub props: BTreeMap<String, Pose>,
}

impl Stage {
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::Create {
                body,
                name,
                grid,
                pose,
                fixed,
                ..
            } => {
                let staged = Staged {
                    name: name.clone(),
                    grid: grid.clone(),
                    pose: *pose,
                    fixed: *fixed,
                };
                self.bodies.insert(*body, staged);
            }
            Event::Edit { body, edit, .. } => {
                let cells = &mut self.body(*body).grid.cells;
                for &index in &edit.removed {
                    cells[index as usize] = 0;
                }
                for &(index, material) in &edit.painted {
                    cells[index as usize] = material;
                }
            }
            Event::Freed { body } => self.body(*body).fixed = false,
            Event::Move { body, pose } => self.body(*body).pose = *pose,
            Event::Destroy { body } => {
                self.bodies.remove(body);
            }
            Event::MoveProp { name, pose } => {
                self.props.insert(name.clone(), *pose);
            }
        }
    }

    fn body(&mut self, id: u32) -> &mut Staged {
        self.bodies.get_mut(&id).expect("a body of the run")
    }

    /// The scene after `ticks` ticks of `replay`.
    pub fn after(replay: &Replay, ticks: u32) -> Self {
        let mut stage = Self::default();
        for event in replay.ticks.iter().take(ticks as usize).flatten() {
            stage.apply(event);
        }
        stage
    }

    /// The events that make this scene of an empty one.
    pub fn events(&self) -> Vec<Event> {
        let bodies = self.bodies.iter().map(|(&body, staged)| Event::Create {
            body,
            name: staged.name.clone(),
            grid: staged.grid.clone(),
            pose: staged.pose,
            fixed: staged.fixed,
            parent: None,
        });
        let props = self.props.iter().map(|(name, pose)| Event::MoveProp {
            name: name.clone(),
            pose: *pose,
        });
        bodies.chain(props).collect()
    }
}

/// The hero sequence as the real edit and solver played it, recorded by
/// `svc-collision`'s `voxel_corridor_run` example. Record it again after a
/// change to the corridor or its shots.
pub fn hero_replay() -> Replay {
    serde_json::from_str(include_str!("../hero.json")).expect("the recorded run")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        controls::{DOOR, PILLAR},
        shots::{DOOR_TICK, HERO_TICKS, PILLAR_TICK},
        VOXEL_SIZE,
    };

    fn named<'a>(stage: &'a Stage, name: &str) -> &'a Staged {
        let mut bodies = stage.bodies.values();
        bodies.find(|body| body.name == name).expect(name)
    }

    #[test]
    fn the_run_repeats_and_survives_writing() {
        let replay = hero_replay();
        assert_eq!(replay.ticks.len(), HERO_TICKS as usize);
        assert_eq!(replay, hero_replay());
        let written = serde_json::to_string(&replay).unwrap();
        assert_eq!(replay, serde_json::from_str(&written).unwrap());
    }

    #[test]
    fn a_viewer_that_joins_late_sees_the_same_scene() {
        let replay = hero_replay();
        for tick in [1, 200, PILLAR_TICK + 20, DOOR_TICK + 1] {
            let stage = Stage::after(&replay, tick);
            let mut joined = Stage::default();
            for event in stage.events() {
                joined.apply(&event);
            }
            assert_eq!(joined, stage);
            for event in replay.ticks[tick as usize..].iter().flatten() {
                joined.apply(event);
            }
            assert_eq!(joined, Stage::after(&replay, HERO_TICKS));
        }
    }

    #[test]
    fn every_cell_is_removed_once_or_moves_to_one_piece() {
        let mut stage = Stage::default();
        for events in &hero_replay().ticks {
            for event in events {
                if let Event::Edit { body, edit, rubble } = event {
                    let cells = &stage.bodies[body].grid.cells;
                    assert!(edit.removed.iter().all(|&at| cells[at as usize] != 0));
                    assert!(edit.painted.iter().all(|&(at, _)| cells[at as usize] != 0));
                    assert!(*rubble as usize <= edit.removed.len());
                }
                if let Event::Create {
                    grid,
                    pose,
                    parent: Some((parent, offset)),
                    ..
                } = event
                {
                    // A piece starts exactly where its cells were, in cells
                    // its parent has just given up.
                    let staged = &stage.bodies[parent];
                    let corner = staged
                        .pose
                        .point(offset.map(|edge| f64::from(edge) * VOXEL_SIZE));
                    assert_eq!(pose.translation, corner);
                    for index in (0..grid.cells.len()).filter(|&index| grid.cells[index] != 0) {
                        let cell = grid.cell(index);
                        let was = std::array::from_fn(|axis| cell[axis] + offset[axis]);
                        assert_eq!(staged.grid.get(was), 0);
                    }
                }
                stage.apply(event);
            }
        }
    }

    #[test]
    fn the_keyed_cuts_end_as_their_controls_state() {
        let replay = hero_replay();
        let pillar = Stage::after(&replay, PILLAR_TICK + 1);
        let top = named(&pillar, "left pillar piece");
        let stump = named(&pillar, "left pillar");
        for (body, expected) in [(stump, 0), (top, 1)] {
            assert_eq!(
                body.grid.solid_count(),
                PILLAR.expected.pieces[expected].cells
            );
        }
        assert!(stump.fixed && !top.fixed);
        let door = Stage::after(&replay, DOOR_TICK + 1);
        let door = named(&door, "door");
        assert_eq!(door.grid.solid_count(), DOOR.expected.pieces[0].cells);
        assert!(!door.fixed);
    }
}
