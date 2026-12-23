//! One recorded run, for playing through any drawing path: the cells and
//! materials that changed, the bodies that came and went, and where each
//! stood, tick by tick. Nothing here says how a body is drawn.
//!
//! [`hero_replay`] plays the hero sequence with authored falls, which stand in
//! until physics records its own: a run recorded from the live scene is a
//! [`Replay`] too.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    corridor::{corridor, FLOOR_TOP},
    pose::turned,
    shots::{
        first_hit, hero, strike, Cue, Edit, Impact, BLAST_POWER, DOOR_TICK, HERO_TICKS, PILLAR_TICK,
    },
    staging::{panel_pose, CRATE, DRONE},
    CellBox, Grid, Pose, STEPS_PER_SECOND, VOXEL_SIZE,
};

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

/// The hero sequence with authored falls.
pub fn hero_replay() -> Replay {
    let mut run = Run::start();
    let cues = hero();
    let ticks = (0..HERO_TICKS)
        .map(|tick| {
            let mut events = if tick == 0 {
                run.stage().events()
            } else {
                Vec::new()
            };
            let now: Vec<_> = cues
                .iter()
                .filter(|(at, _)| *at == tick)
                .map(|(_, cue)| *cue)
                .collect();
            run.fire(tick, &now, &mut events);
            if tick > 0 {
                run.carry(tick, &mut events);
            }
            events
        })
        .collect();
    Replay {
        voxel_size: VOXEL_SIZE,
        steps_per_second: STEPS_PER_SECOND,
        ticks,
    }
}

struct Actor {
    id: u32,
    name: String,
    grid: Grid,
    pose: Pose,
    anchors: Vec<CellBox>,
    fixed: bool,
    carried: bool,
    fall: Option<Fall>,
}

/// What one tick does to one body, and which way it pushes what comes loose.
#[derive(Default)]
struct Batch {
    impacts: Vec<Impact>,
    boxes: Vec<CellBox>,
    push: [f64; 3],
}

struct Run {
    actors: Vec<Actor>,
    next_id: u32,
}

impl Run {
    fn start() -> Self {
        let actors: Vec<_> = (1..)
            .zip(corridor())
            .map(|(id, body)| Actor {
                id,
                name: body.name.to_owned(),
                grid: body.grid,
                pose: if body.carried {
                    panel_pose(0)
                } else {
                    Pose::at(body.origin.map(|edge| f64::from(edge) * VOXEL_SIZE))
                },
                fixed: !body.anchors.is_empty(),
                anchors: body.anchors,
                carried: body.carried,
                fall: None,
            })
            .collect();
        Self {
            next_id: actors.len() as u32 + 1,
            actors,
        }
    }

    fn stage(&self) -> Stage {
        Stage {
            bodies: self
                .actors
                .iter()
                .map(|actor| {
                    let staged = Staged {
                        name: actor.name.clone(),
                        grid: actor.grid.clone(),
                        pose: actor.pose,
                        fixed: actor.fixed,
                    };
                    (actor.id, staged)
                })
                .collect(),
            props: [CRATE, DRONE]
                .map(|prop| (prop.name.to_owned(), Pose::at(prop.position)))
                .into(),
        }
    }

    /// Every cue of a tick against the scene as the tick began, one batch a
    /// body.
    fn fire(&mut self, tick: u32, cues: &[Cue], events: &mut Vec<Event>) {
        let mut hits: BTreeMap<usize, Batch> = BTreeMap::new();
        for cue in cues {
            match cue {
                Cue::Shot(shot) => {
                    let nearest = self
                        .actors
                        .iter()
                        .enumerate()
                        .filter_map(|(index, actor)| {
                            let origin =
                                actor.pose.local(shot.origin.map(|edge| edge * VOXEL_SIZE));
                            let origin = origin.map(|edge| edge / VOXEL_SIZE);
                            let along = actor.pose.local_direction(shot.direction);
                            let (_, distance) = first_hit(&actor.grid, origin, along)?;
                            let deep = distance + shot.bite();
                            let centre =
                                std::array::from_fn(|axis| origin[axis] + along[axis] * deep);
                            Some((index, distance, centre))
                        })
                        .min_by(|a, b| a.1.total_cmp(&b.1));
                    if let Some((index, _, centre)) = nearest {
                        let batch = hits.entry(index).or_default();
                        batch.impacts.push(Impact {
                            centre,
                            radius: shot.radius,
                            power: shot.power,
                        });
                        batch.push = shot.direction;
                    }
                }
                Cue::Charge(charge) => {
                    let index = self
                        .actors
                        .iter()
                        .position(|actor| actor.name == charge.body)
                        .expect("a charge names a body");
                    let batch = hits.entry(index).or_default();
                    batch.impacts.push(Impact {
                        centre: charge.cut.centre,
                        radius: charge.cut.radius,
                        power: BLAST_POWER,
                    });
                    batch.boxes.extend(charge.boxes);
                    batch.push = charge.impulse.newton_seconds;
                }
            }
        }
        for (index, batch) in hits {
            self.hit(index, tick, &batch, events);
        }
    }

    fn hit(&mut self, index: usize, tick: u32, batch: &Batch, events: &mut Vec<Event>) {
        let actor = &mut self.actors[index];
        let mut edit = strike(&mut actor.grid, &batch.impacts, &batch.boxes);
        if edit.is_empty() {
            return;
        }
        let body = actor.id;
        if edit.removed.is_empty() {
            events.push(Event::Edit {
                body,
                edit,
                rubble: 0,
            });
            return;
        }

        let mut pieces = actor.grid.pieces();
        let anchored = |piece: &crate::Piece, actor: &Actor| {
            piece.cells.iter().any(|&index| {
                let cell = actor.grid.cell(index);
                actor.anchors.iter().any(|anchor| anchor.contains(cell))
            })
        };
        let supported = pieces.iter().any(|piece| anchored(piece, actor));
        if supported {
            pieces.retain(|piece| !anchored(piece, actor));
        } else {
            // The largest keeps the body; of equals, the lowest cell's. A
            // body with no more than rubble left is rubble itself.
            let largest = (0..pieces.len())
                .filter(|&at| pieces[at].cells.len() >= RUBBLE)
                .max_by_key(|&at| (pieces[at].cells.len(), std::cmp::Reverse(at)));
            if let Some(largest) = largest {
                pieces.remove(largest);
            }
        }
        let mut rubble = 0;
        let mut children = Vec::new();
        for piece in pieces {
            if piece.cells.len() < RUBBLE {
                rubble += piece.cells.len() as u32;
            } else {
                children.push((piece.bounds.min, crop(&actor.grid, &piece)));
            }
            for cell in piece.cells {
                actor.grid.cells[cell] = 0;
                edit.removed.push(cell as u32);
            }
        }
        edit.removed.sort_unstable();
        // A cell that left with a piece took its scorch along.
        edit.painted
            .retain(|(index, _)| actor.grid.cells[*index as usize] != 0);
        events.push(Event::Edit { body, edit, rubble });

        if actor.grid.solid_count() == 0 {
            events.push(Event::Destroy { body });
            self.actors.remove(index);
        } else if actor.fixed && !supported {
            actor.fixed = false;
            actor.fall = Some(Fall::new(
                &actor.name,
                tick,
                &actor.grid,
                &actor.pose,
                batch.push,
            ));
            events.push(Event::Freed { body });
        }
        let parent = events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::Edit { body, .. } => Some(*body),
                _ => None,
            })
            .expect("the edit above");
        let (name, pose) = self
            .actors
            .iter()
            .find(|actor| actor.id == parent)
            .map(|actor| (actor.name.clone(), actor.pose))
            .unwrap_or_default();
        for (offset, grid) in children {
            let corner = pose.point(offset.map(|edge| f64::from(edge) * VOXEL_SIZE));
            let pose = Pose {
                translation: corner,
                ..pose
            };
            let id = self.next_id;
            self.next_id += 1;
            let name = format!("{name} piece");
            events.push(Event::Create {
                body: id,
                name: name.clone(),
                grid: grid.clone(),
                pose,
                fixed: false,
                parent: Some((parent, offset)),
            });
            self.actors.push(Actor {
                id,
                fall: Some(Fall::new(&name, tick, &grid, &pose, batch.push)),
                name,
                grid,
                pose,
                anchors: Vec::new(),
                fixed: false,
                carried: false,
            });
        }
    }

    fn carry(&mut self, tick: u32, events: &mut Vec<Event>) {
        for actor in &mut self.actors {
            let pose = if actor.carried {
                panel_pose(tick)
            } else if let Some(fall) = &actor.fall {
                fall.pose(tick)
            } else {
                continue;
            };
            if pose != actor.pose {
                actor.pose = pose;
                events.push(Event::Move {
                    body: actor.id,
                    pose,
                });
            }
        }
        for (prop, keys) in [(CRATE, CRATE_KEYS), (DRONE, DRONE_KEYS)] {
            let start = keys[0].tick;
            let end = keys[keys.len() - 1].tick;
            if (start + 1..=end).contains(&tick) {
                let (centre, rotation) = Key::between(keys, tick, [0.0, 1.0, 0.0]);
                let pose = Pose {
                    translation: centre.map(|edge| edge * VOXEL_SIZE),
                    rotation,
                };
                events.push(Event::MoveProp {
                    name: prop.name.to_owned(),
                    pose,
                });
            }
        }
    }
}

/// The piece's cells in a grid of its own bounds.
fn crop(grid: &Grid, piece: &crate::Piece) -> Grid {
    let CellBox { min, max } = piece.bounds;
    let mut cropped = Grid::filled(std::array::from_fn(|axis| max[axis] - min[axis]), 0);
    for &index in &piece.cells {
        let cell = grid.cell(index);
        cropped.set(
            std::array::from_fn(|axis| cell[axis] - min[axis]),
            grid.cells[index],
        );
    }
    cropped
}

/// An authored fall.
enum Fall {
    /// Through keys, about one axis.
    Keyed {
        start: u32,
        keys: &'static [Key],
        axis: [f64; 3],
        half: [f64; 3],
    },
    /// Thrown clear, turning a quarter by the time it lands flat.
    Thrown {
        start: u32,
        /// Seconds from the throw to the floor.
        lands: f64,
        centre: [f64; 3],
        velocity: [f64; 3],
        axis: [f64; 3],
        turn: f64,
        from: [f64; 4],
        half: [f64; 3],
    },
}

/// Cells a second a second.
const GRAVITY: f64 = 9.81 / VOXEL_SIZE;
/// How fast a small piece is thrown, in cells a second.
const THROW: f64 = 11.0;

impl Fall {
    fn new(name: &str, start: u32, grid: &Grid, pose: &Pose, push: [f64; 3]) -> Self {
        let half = grid.dims.map(|edge| f64::from(edge) / 2.0);
        match (name, start) {
            ("left pillar piece", PILLAR_TICK) => {
                return Self::Keyed {
                    start,
                    keys: PILLAR_KEYS,
                    axis: [0.0, 0.0, 1.0],
                    half,
                }
            }
            ("door", DOOR_TICK) => {
                return Self::Keyed {
                    start,
                    keys: DOOR_KEYS,
                    axis: [1.0, 0.0, 0.0],
                    half,
                }
            }
            _ => {}
        }
        let centre = pose
            .point(half.map(|edge| edge * VOXEL_SIZE))
            .map(|edge| edge / VOXEL_SIZE);
        let length = push[0].hypot(push[2]).max(f64::MIN_POSITIVE);
        let along = [push[0] / length, push[2] / length];
        // Turn about the level axis nearest across the throw.
        let (axis, turn, rest) = if along[0].abs() > along[1].abs() {
            ([0.0, 0.0, 1.0], -along[0].signum(), half[0])
        } else {
            ([1.0, 0.0, 0.0], along[1].signum(), half[2])
        };
        let drop = centre[1] - (f64::from(FLOOR_TOP) + rest);
        // With no room to turn it only slides.
        let (turn, drop) = if drop > 0.0 {
            (turn * std::f64::consts::FRAC_PI_2, drop)
        } else {
            (0.0, (centre[1] - f64::from(FLOOR_TOP) - half[1]).max(0.0))
        };
        Self::Thrown {
            start,
            lands: (2.0 * drop / GRAVITY).sqrt(),
            centre,
            velocity: [along[0] * THROW, 0.0, along[1] * THROW],
            axis,
            turn,
            from: pose.rotation,
            half,
        }
    }

    fn pose(&self, tick: u32) -> Pose {
        let (centre, rotation, half) = match self {
            Self::Keyed {
                start,
                keys,
                axis,
                half,
            } => {
                let (centre, rotation) = Key::between(keys, tick - start, *axis);
                (centre, rotation, half)
            }
            Self::Thrown {
                start,
                lands,
                centre,
                velocity,
                axis,
                turn,
                from,
                half,
            } => {
                let seconds = f64::from(tick - start) / f64::from(STEPS_PER_SECOND);
                let seconds = seconds.min(*lands);
                let share = if *lands > 0.0 { seconds / lands } else { 0.0 };
                let mut centre: [f64; 3] =
                    std::array::from_fn(|axis| centre[axis] + velocity[axis] * seconds);
                centre[1] -= 0.5 * GRAVITY * seconds * seconds;
                (centre, turned(*from, *axis, turn * share), half)
            }
        };
        Pose::centred(
            centre.map(|edge| edge * VOXEL_SIZE),
            half.map(|edge| edge * VOXEL_SIZE),
            rotation,
        )
    }
}

/// A moment of an authored motion, in ticks from its start (props: of the
/// run).
struct Key {
    tick: u32,
    /// Room cells.
    centre: [f64; 3],
    degrees: f64,
}

const fn key(tick: u32, centre: [f64; 3], degrees: f64) -> Key {
    Key {
        tick,
        centre,
        degrees,
    }
}

impl Key {
    /// Where `keys` are at `tick`, held at the ends.
    fn between(keys: &[Self], tick: u32, axis: [f64; 3]) -> ([f64; 3], [f64; 4]) {
        let next = keys
            .iter()
            .position(|key| key.tick > tick)
            .unwrap_or(keys.len() - 1)
            .max(1);
        let (from, to) = (&keys[next - 1], &keys[next]);
        let share = f64::from(tick.saturating_sub(from.tick)) / f64::from(to.tick - from.tick);
        let share = share.min(1.0);
        let mix = |a: f64, b: f64| a + (b - a) * share;
        let centre = std::array::from_fn(|axis| mix(from.centre[axis], to.centre[axis]));
        let radians = mix(from.degrees, to.degrees).to_radians();
        (centre, turned([0.0, 0.0, 0.0, 1.0], axis, radians))
    }
}

/// The pillar's top drops onto its stump, tips toward the hall's middle and
/// ends on its side against the crate.
const PILLAR_KEYS: &[Key] = &[
    key(0, [11.0, 20.5, 27.0], 0.0),
    key(8, [11.5, 19.6, 27.0], -4.0),
    key(18, [12.9, 18.7, 27.0], -14.0),
    key(29, [15.8, 18.0, 27.0], -36.0),
    key(40, [19.4, 15.4, 27.0], -62.0),
    key(49, [22.0, 10.8, 27.0], -82.0),
    key(54, [22.8, 7.2, 27.0], -91.0),
    key(60, [23.3, 7.7, 27.0], -93.0),
    key(68, [23.6, 7.0, 27.0], -90.0),
];

/// The door kicks its foot back through the doorway and slams down flat.
const DOOR_KEYS: &[Key] = &[
    key(0, [24.0, 12.0, 50.5], 0.0),
    key(10, [24.0, 11.95, 49.9], -5.0),
    key(22, [24.0, 11.6, 48.3], -20.0),
    key(33, [24.0, 10.3, 46.0], -42.0),
    key(42, [24.0, 7.9, 43.8], -65.0),
    key(49, [24.0, 4.6, 42.5], -85.0),
    key(52, [24.0, 3.5, 42.2], -90.0),
    key(57, [24.0, 4.0, 42.0], -88.6),
    key(62, [24.0, 3.5, 42.0], -90.0),
];

/// Shoved aside as the pillar comes down.
const CRATE_KEYS: &[Key] = &[
    key(PILLAR_TICK + 44, [26.0, 4.0, 26.0], 0.0),
    key(PILLAR_TICK + 52, [30.2, 4.0, 25.6], -9.0),
    key(PILLAR_TICK + 66, [32.0, 4.0, 25.3], -17.0),
    key(PILLAR_TICK + 80, [32.4, 4.0, 25.2], -19.0),
];

/// Up and out through the open doorway, over the fallen door.
const DRONE_KEYS: &[Key] = &[
    key(DOOR_TICK + 60, [24.0, 13.0, 59.0], 0.0),
    key(DOOR_TICK + 90, [24.2, 14.2, 55.5], -6.0),
    key(DOOR_TICK + 120, [25.6, 16.6, 50.5], -18.0),
    key(HERO_TICKS - 1, [27.0, 18.6, 47.0], -24.0),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{DOOR, PILLAR};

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
