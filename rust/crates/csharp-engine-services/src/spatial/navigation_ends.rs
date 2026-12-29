//! The cells a route between two positions begins and ends in (#12650).

use super::*;
use engine_spatial::CharacterControllerConfig;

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
    overlay: &NavTraversalOverlay,
    position: Vec3,
) -> VoxelCoord {
    let cell = navigation.world_cell(position);
    if !navigation.is_open_under(cell, overlay) {
        return cell;
    }
    beside_walls(session, navigation, grid_id, overlay, position, cell, None).unwrap_or(cell)
}

/// The nearest open cell that nothing parts from `position`, up to `reach` or
/// a cell away, if something parts it from the open `cell`. Where everything is
/// parted from it, as from inside a wall, there is none, and `cell` is as good
/// as any: who got into a wall is led out of it again.
fn beside_walls(
    session: &SpatialSession,
    navigation: &NavigationState,
    grid_id: u64,
    overlay: &NavTraversalOverlay,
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
            navigation.is_open_under(cell, overlay) && !is_parted(cell)
        })
    };
    // Each cell on the way to the nearest costs a sweep: as a rule one close
    // by is found with few.
    let size = session.grid_cache(grid_id)?.key().policy.cell_size;
    let near = nearest(size);
    let further = reach.filter(|reach| *reach > size && !navigation.is_open_under(near, overlay));
    Some(further.map_or(near, nearest)).filter(|cell| navigation.is_open_under(*cell, overlay))
}

impl RuntimeSpatialBridge {
    /// From where a crowd looks for the cell of what comes in at a point of one
    /// of its grids, no more than `reach` metres away, leaving out the areas
    /// named in `ignored`.
    pub(crate) fn crowd_side(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
        at: [f32; 3],
        reach: f32,
        ignored: &[u64],
    ) -> svc_crowd::Side {
        let session = self.sessions.get(&session.value);
        let grid = session.and_then(|session| Some((session, session.grid(grid_id)?)));
        let Some((session, navigation)) = grid else {
            return svc_crowd::Side::Here;
        };
        let overlay = navigation.traversal_without(ignored);
        let (position, reach) = (Vec3::new(at[0], at[1], at[2]), f64::from(reach));
        let mut cell = navigation.world_cell(position);
        let closed = !navigation.is_open_under(cell, &overlay);
        if closed {
            let is_open = |cell| navigation.is_open_under(cell, &overlay);
            cell = navigation.nearest_support(position, Some(reach), is_open);
            if !navigation.is_open_under(cell, &overlay) {
                return svc_crowd::Side::Here;
            }
        }
        let there = |cell| svc_crowd::Side::There(navigation.cell_center(cell).to_array());
        if let Some(cell) = beside_walls(
            session,
            navigation,
            grid_id,
            &overlay,
            position,
            cell,
            Some(reach),
        ) {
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

/// Metres by which pieces of one wall may be off a straight line, and apart.
const SAME_WALL: f64 = 0.01;
/// Metres from another at which a piece of a wall is left out for it.
const COVERS: f64 = 0.02;
/// Walls kept for a cell, the nearest first: what is by a statue is many.
const CELL_WALLS: usize = 24;
/// How far out of its cell one may be who goes over a corner of it, in cells.
const OVER_CORNER: f64 = 0.3;

type Stretch = [[f64; 2]; 2];

impl RuntimeSpatialBridge {
    /// The walls in and by one of a crowd's cells, from which steps lead to
    /// those in `open`. Returns where a body stands in it, from its middle.
    pub(crate) fn crowd_faces(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
        cell: [i32; 3],
        open: &[[i32; 3]],
        faces: &mut Vec<svc_crowd::Face>,
    ) -> [f32; 2] {
        let session = self.sessions.get(&session.value);
        let grid = session.and_then(|session| Some((session, session.grid(grid_id)?)));
        let Some((session, navigation)) = grid else {
            return [0.0; 2];
        };
        let voxel = |cell: [i32; 3]| {
            let [x, y, z] = cell.map(i64::from);
            VoxelCoord::new(x, y, z)
        };
        let cell = voxel(cell);
        let Some(walls) = Walls::of(session, navigation, grid_id) else {
            return [0.0; 2];
        };
        if !navigation.projection.is_walkable(cell) {
            return [0.0; 2];
        }
        let grid = navigation.projection.grid();
        let [ox, _, oz] = navigation.grid_origin;
        let middle = grid.voxel_center_world(cell);
        let middle = [middle.x + ox, middle.z + oz];
        let from_middle =
            |at: core_space::WorldPos| [(at.x - middle[0]) as f32, (at.z - middle[1]) as f32];
        let stand = navigation.standing_place(cell);
        let stand_at = from_middle(stand);
        // What it steps onto from here is no wall: that is looked for over the
        // highest floor a step leads to.
        let mut feet = stand;
        let mut ways = vec![[stand_at; 2]];
        for to in open {
            let to = navigation.standing_place(voxel(*to));
            feet.y = feet.y.max(to.y);
            ways.push([stand_at, from_middle(to)]);
        }
        let reach = (0.5 + OVER_CORNER) * grid.voxel_size() + f64::from(walls.body.shape.radius);
        let feet = Vec3::new(middle[0] as f32, feet.y as f32, middle[1] as f32);
        let post = walls.post([feet; 2]);
        let tall = post.half_height + post.radius;
        let heights = [post.center.y - tall, post.center.y + tall];
        let mut found: Vec<Stretch> = Vec::new();
        let mut add = |wall: Stretch| {
            let wall = wall.map(|[x, z]| [x - middle[0], z - middle[1]]);
            let by = |axis: usize| {
                wall[0][axis].min(wall[1][axis]) < reach
                    && wall[0][axis].max(wall[1][axis]) > -reach
            };
            if by(0) && by(1) {
                join(&mut found, wall);
            }
        };
        let [min, max] = [(-reach, heights[0]), (reach, heights[1])]
            .map(|(by, y)| core_space::WorldPos::new(middle[0] + by, y, middle[1] + by));
        (walls.scene.near_collision(min, max)).walls(heights, &mut add);
        let around = [feet; 2];
        for area in navigation.solid_boxes(around, reach) {
            area.walls(heights).into_iter().flatten().for_each(&mut add);
        }
        // Pieces that others came between are joined now.
        let mut joined = Vec::with_capacity(found.len());
        found.into_iter().for_each(|wall| join(&mut joined, wall));
        faces.extend(joined.into_iter().map(|wall| {
            let ends = wall.map(|at| at.map(|at| at as f32));
            svc_crowd::Face::new(ends, &ways)
        }));
        if faces.len() > CELL_WALLS {
            faces.sort_by(|one, other| one.most().total_cmp(&other.most()));
            faces.truncate(CELL_WALLS);
        }
        stand_at
    }
}

/// Adds a stretch of a wall to others, to the one it goes on with if there is
/// one.
fn join(walls: &mut Vec<Stretch>, wall: Stretch) {
    let long = |[a, b]: Stretch| (b[0] - a[0]).hypot(b[1] - a[1]);
    let new = long(wall);
    for other in walls.iter_mut() {
        let old = long(*other);
        let (line, short, length) = match old < new {
            true => (wall, *other, new),
            false => (*other, wall, old),
        };
        if length < SAME_WALL {
            return;
        }
        let way = [0, 1].map(|axis| (line[1][axis] - line[0][axis]) / length);
        let on = |at: [f64; 2]| {
            let [x, z] = [at[0] - line[0][0], at[1] - line[0][1]];
            (x * way[0] + z * way[1], (z * way[0] - x * way[1]).abs())
        };
        let [(a, a_off), (b, b_off)] = short.map(on);
        let (low, high) = (a.min(b), a.max(b));
        let covered = a_off.max(b_off) < COVERS && low > -COVERS && high < length + COVERS;
        if covered && a_off.max(b_off) > SAME_WALL {
            *other = line;
            return;
        }
        if a_off.max(b_off) > SAME_WALL || low > length + SAME_WALL || high < -SAME_WALL {
            continue;
        }
        *other = [low.min(0.0), high.max(length)]
            .map(|far| [0, 1].map(|axis| line[0][axis] + way[axis] * far));
        return;
    }
    walls.push(wall);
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
