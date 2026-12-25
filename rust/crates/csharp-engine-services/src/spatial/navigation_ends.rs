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
    let rules = navigation.traversal();
    let is_open = |cell| navigation.projection.is_walkable(cell) && rules.is_allowed(cell);
    // Only a derived grid has a body and the collision it goes by.
    let Some(cache) = session.grid_cache(grid_id).filter(|_| is_open(cell)) else {
        return cell;
    };
    let policy = &cache.key().policy;
    let walls = Walls {
        scene: &session.scene,
        navigation,
        body: &policy.character,
    };
    let is_parted = |cell| walls.part(position, navigation.cell_center(cell));
    // What touches a wall already is on neither side of it.
    if !is_parted(cell) || walls.touch(position) {
        return cell;
    }
    navigation.nearest_support(position, Some(policy.cell_size), |cell| {
        is_open(cell) && !is_parted(cell)
    })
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
