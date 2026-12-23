//! Where a scene is sheltered: rays straight down find the gaps between what
//! stands over a place and its floor.

use std::collections::BTreeSet;

use glam::{IVec2, IVec3, Vec3};

use super::bake::{cells, Lattice, SIDE};
use super::trace::{fibonacci, Scene};

/// A gap lower than this is no place to be in.
const LOWEST: f32 = 1.5;
/// One higher than this is no shelter: under the ground there may be nothing
/// for kilometres.
const HIGHEST: f32 = 48.0;
/// How far past a surface the ray goes on.
const PAST: f32 = 0.01;
/// How far around a sheltered place light is kept too, in probes: the walls'
/// outer sides, and the cells the light fades over.
const AROUND: Vec3 = Vec3::new(2.0, 0.7, 2.0);
/// Rays from a floor to its sky, the more towards where the more light is
/// from.
const UP: u32 = 64;
/// More of them than this get out from under a wood's crowns or an awning,
/// which leave a good part of the open ground's light, but not from a room or
/// a hall that is open to one side.
const OUT: usize = 4;
/// Rays of a column that must find shelter, of the `SIDE` × `SIDE`: a branch
/// or a sill is none.
const LEAST: usize = 4;

/// The bricks that keep the light of what is sheltered in a column of them:
/// a ray goes down past each of its probes, and from each floor it finds
/// under something others go up.
pub(super) fn sheltered(scene: &Scene, lattice: Lattice, column: IVec2) -> Vec<IVec3> {
    let Some([low, high]) = scene.bounds() else {
        return Vec::new();
    };
    let first = IVec3::new(column.x, 0, column.y) * SIDE;
    let up: Vec<Vec3> = (fibonacci(UP).iter())
        .map(|direction| (Vec3::Y + direction).normalize())
        .collect();
    let dark = |floor: Vec3| {
        let from = floor + Vec3::Y * PAST;
        let out = |up: &&Vec3| {
            // A back is met from inside something, which is no place.
            let met = scene.trace(from, **up, HIGHEST, false);
            !met.is_some_and(|hit| hit.two_sided || hit.normal.dot(**up) < 0.0)
        };
        up.iter().filter(out).nth(OUT).is_none()
    };
    let mut found = Vec::new();
    let mut rays = 0;
    for place in cells([first, first + IVec3::new(SIDE - 1, 0, SIDE - 1)]) {
        let at = lattice.position(place);
        let before = found.len();
        gaps(
            scene,
            [at.x, at.z],
            [low.y - 1.0, high.y + 1.0],
            |floor, roof| {
                let floor = at.with_y(floor);
                if dark(floor) {
                    found.push([floor, at.with_y(roof)]);
                }
            },
        );
        rays += usize::from(found.len() > before);
    }
    if rays < LEAST {
        return Vec::new();
    }
    let around = AROUND * lattice.spacing;
    let bricks: BTreeSet<[i32; 3]> = (found.into_iter())
        .flat_map(|[floor, roof]| {
            cells([lattice.brick(floor - around), lattice.brick(roof + around)])
        })
        .map(|brick| brick.to_array())
        .collect();
    bricks.into_iter().map(IVec3::from_array).collect()
}

/// The gaps, from their floor to what is over them, that a line straight down
/// at `x` and `z` crosses from `top` to `bottom`: past an underside, or either
/// side of a sheet, down to the next surface.
pub(super) fn gaps(
    scene: &Scene,
    [x, z]: [f32; 2],
    [bottom, top]: [f32; 2],
    mut found: impl FnMut(f32, f32),
) {
    let mut y = top;
    let mut roof = None;
    while let Some(hit) = scene.trace(Vec3::new(x, y, z), -Vec3::Y, y - bottom, false) {
        let at = y - hit.distance;
        if let Some(roof) = roof {
            if (LOWEST..HIGHEST).contains(&(roof - at)) {
                found(at, roof);
            }
        }
        roof = (hit.two_sided || hit.normal.y < 0.0).then_some(at);
        y = at - PAST;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::Mat4;

    use super::super::trace::{MeshTree, Placed, Solid};
    use super::*;
    use crate::tables::Look;

    /// A level sheet from `low` to `high`, seen from above or `below`.
    fn sheet(low: [f32; 2], high: [f32; 2], y: f32, below: bool) -> (Solid, Placed) {
        let corner = |x: f32, z: f32| Vec3::new(x, y, z);
        let mut corners = [
            corner(low[0], high[1]),
            corner(high[0], high[1]),
            corner(high[0], low[1]),
            corner(low[0], low[1]),
        ];
        if below {
            corners.reverse();
        }
        let [a, b, c, d] = corners;
        let tree = MeshTree::over([[a, b, c], [a, c, d]].into_iter()).expect("a sheet");
        let placed = Placed {
            model: Mat4::IDENTITY,
            two_sided: false,
        };
        (Solid::Mesh(Arc::new(tree), Look::default()), placed)
    }

    /// A roof `height` up from `low` to `high`, on walls seen from inside.
    fn hut(low: [f32; 2], high: [f32; 2], height: f32) -> Vec<(Solid, Placed)> {
        let corner = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
        let around = [
            [low[0], low[1]],
            [low[0], high[1]],
            [high[0], high[1]],
            [high[0], low[1]],
        ];
        let walls = (0..4).flat_map(|side| {
            let ([ax, az], [bx, bz]) = (around[side], around[(side + 1) % 4]);
            let (a, b) = (corner(ax, 0.0, az), corner(bx, 0.0, bz));
            let up = Vec3::Y * height;
            [[a, b + up, b], [a, a + up, b + up]]
        });
        let walls = MeshTree::over(walls).expect("walls");
        let placed = Placed {
            model: Mat4::IDENTITY,
            two_sided: false,
        };
        vec![
            (Solid::Mesh(Arc::new(walls), Look::default()), placed),
            sheet(low, high, height, true),
        ]
    }

    fn found(sheets: Vec<(Solid, Placed)>, column: [i32; 2]) -> Vec<[i32; 3]> {
        let ground = sheet([-200.0; 2], [200.0; 2], 0.0, false);
        let scene = Scene::new(sheets.into_iter().chain([ground]));
        let bricks = sheltered(
            &scene,
            Lattice {
                spacing: 2.0,
                from: IVec3::ZERO,
            },
            column.into(),
        );
        bricks.iter().map(|brick| brick.to_array()).collect()
    }

    #[test]
    fn a_hut_shelters_the_bricks_in_and_around_it() {
        // A hut 8 m wide and 3 m high, in the middle of a column's 16 m.
        let roof = || hut([4.0; 2], [12.0; 2], 3.0);
        // Its own brick, and the one below the ground that the light on the
        // floor fades into.
        assert_eq!(found(roof(), [0, 0]), [[0, -1, 0], [0, 0, 0]]);
        assert_eq!(found(roof(), [1, 0]), [[0; 3]; 0]);
        // Across the column's edge it takes the brick beside it too.
        let edge = hut([-6.0, 4.0], [6.0, 12.0], 3.0);
        assert_eq!(found(edge, [0, 0]).len(), 4);
    }

    #[test]
    fn a_crown_is_no_roof() {
        // Crowns 6 m wide and 3 m up, 8 m apart: a wood lets light in.
        let crown = |x: i32, z: i32| {
            let low = [x as f32 * 8.0, z as f32 * 8.0];
            sheet(low, low.map(|low| low + 6.0), 3.0, true)
        };
        let wood = (-6..6).flat_map(|x| (-6..6).map(move |z| crown(x, z)));
        assert!(found(wood.collect(), [0, 0]).is_empty());
    }

    #[test]
    fn neither_a_ledge_nor_the_underworld_is_shelter() {
        // Lower than a person, narrower than two probes' ground, or without a
        // floor for 60 m.
        for (low, high, y) in [
            ([0.0; 2], [16.0; 2], 1.0),
            ([0.0; 2], [2.0; 2], 5.0),
            ([0.0; 2], [16.0; 2], 60.0),
        ] {
            assert!(found(vec![sheet(low, high, y, true)], [0, 0]).is_empty());
        }
        // The front of a sheet that is open below is no roof.
        assert!(found(vec![sheet([0.0; 2], [16.0; 2], 5.0, false)], [0, 0]).is_empty());
    }
}
