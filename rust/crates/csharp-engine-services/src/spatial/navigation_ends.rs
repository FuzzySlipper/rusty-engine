//! The cells a route between two positions begins and ends in (#12650).

use super::*;
use engine_spatial::{CharacterControllerConfig, Surroundings};

/// How thick the post is that is moved to find a wall between two places:
/// thin, as a goal may lie closer to a wall than a body stands.
const POST_RADIUS: f64 = 0.02;
/// How far the post stays over what the body steps onto, and over the floor of
/// a body that does not step: over a steep one too.
const POST_CLEARANCE: f64 = 0.05;

/// The cell a route from or to `position` begins or ends in. A wall can run
/// through a cell in which a body fits on one side of it alone. From its other
/// side the nearest cell is taken that nothing parts from the position.
pub(super) fn route_end(
    session: &SpatialSession,
    navigation: &NavigationState,
    grid_id: u64,
    position: Vec3,
) -> VoxelCoord {
    let cell = navigation.world_cell(position);
    if !navigation.is_open(cell) {
        return cell;
    }
    beside_walls(session, navigation, grid_id, position, cell, None).unwrap_or(cell)
}

/// The nearest open cell that nothing parts from `position`, up to `reach` or
/// a cell away, if something parts it from the open `cell`. Where everything is
/// parted from it, as from inside a wall, there is none, and `cell` is as good
/// as any: who got into a wall is led out of it again.
fn beside_walls(
    session: &SpatialSession,
    navigation: &NavigationState,
    grid_id: u64,
    position: Vec3,
    cell: VoxelCoord,
    reach: Option<f64>,
) -> Option<VoxelCoord> {
    let walls = Walls::of(session, navigation, grid_id)?;
    let is_parted = |cell| walls.part(position, navigation.cell_center(cell));
    if !is_parted(cell) {
        return None;
    }
    let nearest = |reach| {
        navigation.nearest_support(position, Some(reach), |cell| {
            navigation.is_open(cell) && !is_parted(cell)
        })
    };
    // Each cell on the way to the nearest costs a sweep: as a rule one close
    // by is found with few.
    let size = session.grid_cache(grid_id)?.key().policy.cell_size;
    let near = nearest(size);
    let further = reach.filter(|reach| *reach > size && !navigation.is_open(near));
    Some(further.map_or(near, nearest)).filter(|cell| navigation.is_open(*cell))
}

impl RuntimeSpatialBridge {
    /// From where a crowd looks for the cell of what comes in at a point of one
    /// of its grids, no more than `reach` metres away.
    pub(crate) fn crowd_side(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
        at: [f32; 3],
        reach: f32,
    ) -> svc_crowd::Side {
        let session = self.sessions.get(&session.value);
        let grid = session.and_then(|session| Some((session, session.grid(grid_id)?)));
        let Some((session, navigation)) = grid else {
            return svc_crowd::Side::Here;
        };
        let (position, reach) = (Vec3::new(at[0], at[1], at[2]), f64::from(reach));
        let mut cell = navigation.world_cell(position);
        let closed = !navigation.is_open(cell);
        if closed {
            let is_open = |cell| navigation.is_open(cell);
            cell = navigation.nearest_support(position, Some(reach), is_open);
            if !navigation.is_open(cell) {
                return svc_crowd::Side::Here;
            }
        }
        let there = |cell| svc_crowd::Side::There(navigation.cell_center(cell).to_array());
        if let Some(cell) = beside_walls(session, navigation, grid_id, position, cell, Some(reach))
        {
            return there(cell);
        }
        // A position beside a wall that closes its cell has a side as well. One
        // inside something solid has none, and is come to from all round.
        let beside = closed
            && Walls::of(session, navigation, grid_id)
                .is_some_and(|walls| !walls.part(position, navigation.cell_center(cell)));
        if beside {
            there(cell)
        } else {
            svc_crowd::Side::Here
        }
    }
}

/// Metres by which a wall may be off a straight line and still go on.
const SAME_WALL: f64 = 0.03;

impl RuntimeSpatialBridge {
    /// The walls in one of a crowd's cells towards its `shut` sides, as far as
    /// they are in the way of the grid's own body there.
    pub(crate) fn crowd_faces(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
        cell: [i32; 3],
        shut: [bool; 4],
        faces: &mut Vec<svc_crowd::Face>,
    ) {
        let session = self.sessions.get(&session.value);
        let grid = session.and_then(|session| Some((session, session.grid(grid_id)?)));
        let Some((session, navigation)) = grid else {
            return;
        };
        let [x, y, z] = cell.map(i64::from);
        let cell = VoxelCoord::new(x, y, z);
        let Some(walls) = Walls::of(session, navigation, grid_id) else {
            return;
        };
        if !navigation.is_open(cell) {
            return;
        }
        let size = navigation.projection.grid().voxel_size();
        let radius = f64::from(walls.body.shape.radius);
        let stand = navigation.standing_place(cell);
        let [ox, _, oz] = navigation.grid_origin;
        let middle = navigation.projection.grid().voxel_center_world(cell);
        let middle = [middle.x + ox, middle.z + oz];
        // Seen from the middle of the cell.
        let stand_at = [stand.x - middle[0], stand.z - middle[1]];
        let feet = Vec3::new(stand.x as f32, stand.y as f32, stand.z as f32);
        let reach = radius + 1.5 * size;
        let ends = [-reach, reach].map(|by| feet + Vec3::splat(by as f32));
        let areas = navigation.solid_boxes(ends, 0.0);
        let post = walls.post([feet; 2]);
        // All it may meet, gathered once.
        let tall = post.half_height + post.radius;
        let corner = |by: f64, up: f64| {
            core_space::WorldPos::new(middle[0] + by, post.center.y + up, middle[1] + by)
        };
        let near = Surroundings::new(corner(-reach, -tall), corner(reach, tall));
        CharacterGround::with_boxes(walls.scene, &areas, |ground| {
            let ground = ground.knowing(&near);
            // Where the post meets something on its way from one point to
            // another, if it is free at first.
            let meets = |from: [f64; 2], way: [f64; 2]| {
                let mut post = post;
                post.center.x = middle[0] + from[0];
                post.center.z = middle[1] + from[1];
                let way = core_space::WorldVec::new(way[0], 0.0, way[1]);
                let hit = ground.cast(post, way, 0.0).ok().flatten()?;
                (!hit.start_solid).then(|| [hit.point.x - middle[0], hit.point.z - middle[1]])
            };
            for (way, _) in shut.iter().enumerate().filter(|(_, shut)| **shut) {
                let (dx, dz) = svc_crowd::WAYS[way];
                let way = [f64::from(dx), f64::from(dz)];
                let side = [-way[1], way[0]];
                let along = |at: [f64; 2], way: [f64; 2]| at[0] * way[0] + at[1] * way[1];
                let to = |at: [f64; 2], far: f64, way: [f64; 2]| {
                    [at[0] + way[0] * far, at[1] + way[1] * far]
                };
                // From within the body, which is clear of everything, on past
                // the cell: a slanted wall is nearer elsewhere in it.
                let far = size + radius - along(stand_at, way);
                let within = radius - POST_RADIUS;
                let met = [-within, 0.0, within].map(|aside| {
                    let from = to(stand_at, aside, side);
                    meets(from, [way[0] * far, way[1] * far])
                });
                let mut met: Vec<[f64; 2]> = met.into_iter().flatten().collect();
                let (Some(&first), Some(&last)) = (met.first(), met.last()) else {
                    continue;
                };
                // The same wall on to the cell's sides, where it goes on.
                let long = along(last, side) - along(first, side);
                let slope = if long > SAME_WALL {
                    (along(last, way) - along(first, way)) / long
                } else {
                    0.0
                };
                for (end, edge) in [(first, -0.5 * size), (last, 0.5 * size)] {
                    let more = edge - along(end, side);
                    if more * edge <= 0.0 {
                        continue;
                    }
                    let there = to(to(end, more, side), more * slope, way);
                    let back = (radius * 0.5).min(0.1);
                    let from = to(there, -back, way);
                    let goes_on = meets(from, [way[0] * 2.0 * back, way[1] * 2.0 * back])
                        .filter(|at| (along(*at, way) - along(there, way)).abs() < SAME_WALL);
                    if let Some(at) = goes_on {
                        let place = if edge < 0.0 { 0 } else { met.len() };
                        met.insert(place, at);
                    }
                }
                let single = |at: [f64; 2]| at.map(|at| at as f32);
                let face =
                    |ends: [[f64; 2]; 2]| svc_crowd::Face::new(ends.map(single), single(stand_at));
                if let [only] = met[..] {
                    faces.push(face([only; 2]));
                }
                // Points of one wall are one stretch.
                let mut from = 0;
                for next in 1..met.len() {
                    let straight = met.get(next + 1).is_some_and(|after| {
                        let [a, b] = [met[from], *after];
                        let long = along(b, side) - along(a, side);
                        let share = (along(met[next], side) - along(a, side)) / long.max(1e-6);
                        let on = along(a, way) + (along(b, way) - along(a, way)) * share;
                        (on - along(met[next], way)).abs() < 0.01
                    });
                    if !straight {
                        faces.push(face([met[from], met[next]]));
                        from = next;
                    }
                }
            }
        });
    }
}

/// What can stand between two places of a grid: its session's collision, and
/// its own solid areas.
struct Walls<'a> {
    scene: &'a VoxelCollisionScene,
    navigation: &'a NavigationState,
    body: &'a CharacterControllerConfig,
}

impl<'a> Walls<'a> {
    /// Only a derived grid has a body and the collision it goes by.
    fn of(
        session: &'a SpatialSession,
        navigation: &'a NavigationState,
        grid_id: u64,
    ) -> Option<Self> {
        Some(Self {
            scene: &session.scene,
            navigation,
            body: &session.grid_cache(grid_id)?.key().policy.character,
        })
    }

    /// Whether something is in the way straight from one place to another.
    fn part(&self, from: Vec3, to: Vec3) -> bool {
        let across = core_space::WorldVec::new(
            f64::from(to.x) - f64::from(from.x),
            0.0,
            f64::from(to.z) - f64::from(from.z),
        );
        let areas = self.navigation.solid_boxes([from, to], POST_RADIUS);
        CharacterGround::with_boxes(self.scene, &areas, |ground| {
            let post = self.post([from, to]);
            ground.stops(post, across).unwrap_or(false)
        })
    }

    /// A post at the first of two places, over the higher floor of both. It
    /// goes from over what the body steps onto to as far under its head, so
    /// that neither the floor, a stair nor a lintel is a wall.
    fn post(&self, [from, to]: [Vec3; 2]) -> CharacterCapsule {
        let height = f64::from(self.body.shape.standing_height);
        let step = f64::from(self.body.surface.maximum_step_height);
        // Of the middles of its two round ends.
        let low = step + POST_CLEARANCE + POST_RADIUS;
        let high = (height - low).max(low);
        CharacterCapsule {
            center: core_space::WorldPos::new(
                f64::from(from.x),
                f64::from(from.y.max(to.y)) + (low + high) * 0.5,
                f64::from(from.z),
            ),
            half_height: (high - low) * 0.5,
            radius: POST_RADIUS,
        }
    }
}
