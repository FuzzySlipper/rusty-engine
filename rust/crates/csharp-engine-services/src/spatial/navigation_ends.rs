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
