//! The Mars corridor: an airlock hall 6 m wide, 3.5 m high and 8 m long whose
//! far door holds back the daylight. Positions are in room cells from the
//! room's minimum corner, which stands at the world's origin.
//!
//! The room runs along +z and x grows to the left of someone walking in, so
//! the "left" pillar of the plan (low x) stands on their right.

use crate::{controls, material::*, CellBox, Grid};

/// The room in cells.
pub const ROOM: [u32; 3] = [48, 28, 64];
/// The first cell above the floor.
pub const FLOOR_TOP: u32 = 2;
/// The bulkhead between the hall and the bay behind the door.
pub const BULKHEAD: [u32; 2] = [49, 53];
/// The doorway through it, x then y.
pub const DOORWAY: [[u32; 2]; 2] = [[15, 33], [2, 24]];
/// The window in the far wall, x then y, that the sun shines through.
pub const WINDOW: [[u32; 2]; 2] = [[12, 36], [6, 22]];

pub const LEFT_PILLAR: [u32; 3] = [6, 2, 22];
pub const RIGHT_PILLAR: [u32; 3] = [33, 2, 34];
pub const DOOR_ORIGIN: [u32; 3] = [16, 2, 49];
pub const BARRICADE: [u32; 3] = [7, 2, 13];
pub const BARRICADE_DIMS: [u32; 3] = [18, 10, 6];
pub const PANEL_DIMS: [u32; 3] = [2, 10, 10];

/// The frame's lugs, across the gap to the door's four hinges.
pub const LUGS: &[CellBox] = &[
    CellBox::new([15, 5, 49], [16, 9, 52]),
    CellBox::new([32, 5, 49], [33, 9, 52]),
    CellBox::new([15, 15, 49], [16, 19, 52]),
    CellBox::new([32, 15, 49], [33, 19, 52]),
];

/// Where the lamp bars hang under the ceiling, along z.
pub const LAMP_BARS: [u32; 4] = [12, 28, 44, 58];

/// Cells between the middles of two ribs.
pub const BAY: u32 = 8;

/// Kilograms a cubic metre, uniform through every body.
pub const DENSITY: f64 = 1000.0;

/// One voxel body of the scene as it starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub name: &'static str,
    /// Where its minimum corner stands, in room cells.
    pub origin: [u32; 3],
    pub grid: Grid,
    /// Cells of its own that hold it fixed while any survives.
    pub anchors: Vec<CellBox>,
    /// It follows [`crate::staging::panel_pose`] instead of standing still.
    pub carried: bool,
}

impl Body {
    fn new(name: &'static str, origin: [u32; 3], grid: Grid, anchors: &[CellBox]) -> Self {
        Self {
            name,
            origin,
            grid,
            anchors: anchors.to_vec(),
            carried: false,
        }
    }
}

/// Every body of the undamaged corridor, the shell first.
pub fn corridor() -> Vec<Body> {
    vec![
        // The hull never breaks, so the shell always stands.
        Body::new(
            "shell",
            [0; 3],
            corridor_shell(),
            &[CellBox::new([0; 3], [ROOM[0], 1, ROOM[2]])],
        ),
        Body::new(
            "left pillar",
            LEFT_PILLAR,
            pillar(),
            controls::PILLAR.anchors,
        ),
        Body::new(
            "right pillar",
            RIGHT_PILLAR,
            pillar(),
            controls::PILLAR.anchors,
        ),
        Body::new("door", DOOR_ORIGIN, door(), controls::DOOR.anchors),
        Body::new(
            "barricade",
            BARRICADE,
            barricade(),
            &[
                CellBox::new([0, 0, 0], [4, 1, 6]),
                CellBox::new([14, 0, 0], [18, 1, 6]),
            ],
        ),
        Body {
            carried: true,
            ..Body::new("service panel", [40, 9, 17], panel(), &[])
        },
    ]
}

/// A room of any size with the corridor's floor, ribbed walls, ceiling and
/// closed ends: hull outside, two cells of insulation, a painted skin.
pub fn shell(dims: [u32; 3]) -> Grid {
    let mut grid = Grid::filled(dims, 0);
    for index in 0..grid.cells.len() {
        let cell = grid.cell(index);
        grid.cells[index] = shell_cell(dims, cell);
    }
    grid
}

fn shell_cell([width, height, length]: [u32; 3], [x, y, z]: [u32; 3]) -> u8 {
    let depth = x.min(width - 1 - x);
    let end = z.min(length - 1 - z);
    if y == 0 || y == height - 1 || depth == 0 || end == 0 {
        return HULL;
    }
    if y < FLOOR_TOP {
        return FLOOR;
    }
    let along = z % BAY;
    let rib = along == 0 || along == BAY - 1;
    if y >= height - 2 {
        return if rib { RIB } else { CEILING };
    }
    if end == 1 {
        return PAINT;
    }
    // A lamp recessed into every bay, above the stencils.
    let lamp = (22..24).contains(&y);
    match depth {
        1..=3 if rib => RIB,
        // The skirting and the ribs stand one cell proud of the panels.
        4 if rib || y == FLOOR_TOP => RIB,
        3 if lamp => 0,
        2 if lamp => LIGHT,
        3 => PAINT,
        1 | 2 => INSULATION,
        _ => 0,
    }
}

fn corridor_shell() -> Grid {
    let mut grid = shell(ROOM);
    let [width, height, length] = ROOM;
    let ceiling = height - 2;

    // Warm bars under the ceiling, a dark cap at each end.
    for middle in LAMP_BARS {
        let bar = |x: [u32; 2]| {
            CellBox::new([x[0], ceiling - 1, middle - 1], [x[1], ceiling, middle + 1])
        };
        // Clear of the pillars, so the left one's top can tip.
        grid.fill(bar([18, 30]), RIB);
        grid.fill(bar([19, 29]), LIGHT);
    }

    // The bulkhead: painted skins about insulation, then a steel surround
    // with a striped face, and the doorway through it.
    let [front, back] = BULKHEAD;
    let [[x0, x1], [y0, y1]] = DOORWAY;
    let wall = CellBox::new([4, y0, front], [width - 4, ceiling, back]);
    grid.fill(wall, PAINT);
    grid.fill(
        CellBox::new([4, y0, front + 1], [width - 4, ceiling, back - 1]),
        INSULATION,
    );
    let surround = CellBox::new([x0 - 2, y0, front], [x1 + 2, ceiling, back]);
    grid.fill(surround, RIB);
    grid.fill(
        CellBox::new(surround.min, [x1 + 2, ceiling, front + 1]),
        HAZARD,
    );
    grid.fill(CellBox::new([x0, y0, front], [x1, y1, back]), 0);
    for lug in LUGS {
        grid.fill(*lug, HINGE);
    }
    // The lock lamps: one over the door and one at each side.
    grid.fill(
        CellBox::new([21, y1, front - 1], [27, y1 + 1, front]),
        AMBER,
    );
    for x in [x0 - 2, x1 + 1] {
        grid.fill(CellBox::new([x, 13, front - 1], [x + 1, 16, front]), AMBER);
    }

    // The window and its mullions.
    let [[x0, x1], [y0, y1]] = WINDOW;
    grid.fill(
        CellBox::new([x0 - 1, y0 - 1, length - 2], [x1 + 1, y1 + 1, length]),
        RIB,
    );
    grid.fill(CellBox::new([x0, y0, length - 2], [x1, y1, length]), 0);
    grid.fill(CellBox::new([23, y0, length - 1], [25, y1, length]), RIB);
    grid.fill(CellBox::new([x0, 15, length - 1], [x1, 16, length]), RIB);
    grid
}

/// The pillar control, solid throughout: concrete about pale aggregate about
/// an iron core, with a steel collar at its foot and head.
pub fn pillar() -> Grid {
    let dims = controls::PILLAR.dims;
    let mut grid = Grid::filled(dims, CONCRETE);
    for collar in [[0, 2], [dims[1] - 2, dims[1]]] {
        grid.fill(
            CellBox::new([0, collar[0], 0], [dims[0], collar[1], dims[2]]),
            RIB,
        );
    }
    grid.fill(CellBox::new([1, 0, 1], [9, dims[1], 9]), AGGREGATE);
    grid.fill(CellBox::new([3, 0, 3], [7, dims[1], 7]), IRON);
    grid
}

/// The door control, solid throughout: two painted steel skins about a bright
/// core, on four hinges with an amber lamp in each.
pub fn door() -> Grid {
    let [width, height, depth] = controls::DOOR.dims;
    let mut grid = Grid::filled([width, height, depth], DOOR);
    grid.fill(
        CellBox::new([0, 0, 1], [width, height, depth - 1]),
        DOOR_CORE,
    );
    for hinge in controls::DOOR.anchors {
        grid.fill(*hinge, HINGE);
        let [x, y, _] = hinge.min;
        grid.fill(CellBox::new([x, y + 1, 0], [x + 2, y + 3, 1]), AMBER);
    }
    grid
}

/// The low cover: a striped skin over aggregate, reinforcing bars that small
/// hits cannot cut, and two feet with a gap between.
pub fn barricade() -> Grid {
    let [width, height, depth] = BARRICADE_DIMS;
    let mut grid = Grid::filled(BARRICADE_DIMS, STRIPE);
    grid.fill(
        CellBox::new([1, 1, 1], [width - 1, height - 1, depth - 1]),
        AGGREGATE,
    );
    for y in [4, 7] {
        for z in [1, depth - 2] {
            grid.fill(CellBox::new([1, y, z], [width - 1, y + 1, z + 1]), IRON);
        }
    }
    grid.fill(CellBox::new([4, 0, 0], [14, 2, depth]), 0);
    grid
}

/// The service panel that slides along the wall.
pub fn panel() -> Grid {
    Grid::filled(PANEL_DIMS, PANEL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controls_stand_solid_in_the_corridor() {
        assert_eq!(
            pillar().solid_count(),
            controls::PILLAR.expected.solid_before
        );
        assert_eq!(door().solid_count(), controls::DOOR.expected.solid_before);
    }

    #[test]
    fn bodies_share_no_cell_and_each_is_whole() {
        let bodies = corridor();
        let room = &bodies[0].grid;
        let mut taken: Vec<bool> = room.cells.iter().map(|&cell| cell != 0).collect();
        for body in &bodies {
            assert_eq!(body.grid.pieces().len(), 1, "{}", body.name);
        }
        for body in &bodies[1..] {
            for (index, &material) in body.grid.cells.iter().enumerate() {
                if material == 0 {
                    continue;
                }
                let local = body.grid.cell(index);
                let at = room.index(std::array::from_fn(|axis| local[axis] + body.origin[axis]));
                assert!(!taken[at], "{} at {local:?}", body.name);
                taken[at] = true;
            }
        }
    }
}
