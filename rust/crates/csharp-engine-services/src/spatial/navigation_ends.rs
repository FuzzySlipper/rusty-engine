//! The cells a route between two positions begins and ends in (#12650).

use super::*;
use engine_spatial::CharacterControllerConfig;

/// How thick the post is that is moved to find a wall between two places:
/// thin, as a goal may lie closer to a wall than a body stands.
const POST_RADIUS: f64 = 0.02;

/// The cell a route from or to `position` begins or ends in. A wall can run
/// through a cell in which a body fits on one side of it alone. From its other
/// side the nearest cell is taken that nothing parts from the position, or
/// none.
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
/// a cell away, if something parts it from the open `cell`: one that no grid
/// holds if there is none.
fn beside_walls(
    session: &SpatialSession,
    navigation: &NavigationState,
    grid_id: u64,
    position: Vec3,
    cell: VoxelCoord,
    reach: Option<f64>,
) -> Option<VoxelCoord> {
    // Only a derived grid has a body and the collision it goes by.
    let policy = &session.grid_cache(grid_id)?.key().policy;
    let walls = Walls {
        scene: &session.scene,
        navigation,
        body: &policy.character,
    };
    let is_parted = |cell| walls.part(position, navigation.cell_center(cell));
    // What touches a wall already is on neither side of it.
    if !is_parted(cell) || walls.touch(position) {
        return None;
    }
    let nearest = |reach| {
        navigation.nearest_support(position, Some(reach), |cell| {
            navigation.is_open(cell) && !is_parted(cell)
        })
    };
    // Each cell on the way to the nearest costs a sweep: as a rule one close
    // by is found with few.
    let near = nearest(policy.cell_size);
    let further = reach.filter(|reach| *reach > policy.cell_size && !navigation.is_open(near));
    Some(further.map_or(near, nearest))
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
        if !navigation.is_open(cell) {
            let is_open = |cell| navigation.is_open(cell);
            cell = navigation.nearest_support(position, Some(reach), is_open);
            if !navigation.is_open(cell) {
                return svc_crowd::Side::Here;
            }
        }
        match beside_walls(session, navigation, grid_id, position, cell, Some(reach)) {
            None => svc_crowd::Side::Here,
            Some(cell) if navigation.is_open(cell) => {
                svc_crowd::Side::There(navigation.cell_center(cell).to_array())
            }
            Some(_) => svc_crowd::Side::Nowhere,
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

impl Walls<'_> {
    /// Whether something is in the way straight from one place to another.
    fn part(&self, from: Vec3, to: Vec3) -> bool {
        let [x, y, z] = (to - from).to_array().map(f64::from);
        let areas = self.navigation.solid_boxes([from, to], POST_RADIUS);
        CharacterGround::with_boxes(self.scene, &areas, |ground| {
            let way = core_space::WorldVec::new(x, y, z);
            ground.stops(self.post(from), way).unwrap_or(false)
        })
    }

    fn touch(&self, at: Vec3) -> bool {
        let areas = self.navigation.solid_boxes([at; 2], POST_RADIUS);
        CharacterGround::with_boxes(self.scene, &areas, |ground| {
            ground.intersects(self.post(at)).unwrap_or(false)
        })
    }

    /// A post over `feet`, from as high as the body steps to as far under its
    /// head, so that neither a stair nor a lintel is a wall.
    fn post(&self, feet: Vec3) -> CharacterCapsule {
        let height = f64::from(self.body.shape.standing_height);
        let step = f64::from(self.body.surface.maximum_step_height);
        let [x, y, z] = feet.to_array().map(f64::from);
        CharacterCapsule {
            center: core_space::WorldPos::new(x, y + height * 0.5, z),
            half_height: (height * 0.5 - step).max(0.0),
            radius: POST_RADIUS,
        }
    }
}
