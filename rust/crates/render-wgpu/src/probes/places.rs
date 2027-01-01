//! Where the scene changed, as far as its light goes. A wall with a hole shot
//! into it comes as another mesh, of which all but the hole is as it was.

use glam::{Mat4, Vec3};
use svc_cube_faces::{in_plane_axes, CubeFace, CubeMesh};

use super::{glow_of, luminance_of};
use crate::ids::IdMap;
use crate::tables::{Aabb, Corners, Look, Reading, Shape};

/// Cells along a side of the box in which what differs is one place: a bit
/// each.
const TOGETHER: i32 = u32::BITS as i32;
/// With more faces than this the changes are taken by the parts' bounds: a
/// level that comes in has a million, and all of it is new.
const FACES: usize = 100_000;

/// Somewhere that rays meet something else now than they did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub at: Aabb,
    /// The luminance given off there, or that was, times the area it is from.
    pub glow: f32,
}

/// Where some parts that came or went are other than what they came or went
/// for: each reading in `changed` is of a part as it was or as it is.
pub(super) fn places(changed: &[Reading]) -> Vec<Place> {
    let cubes: Vec<Option<CubeMesh>> = changed.iter().map(cubes_of).collect();
    let faces: usize = cubes.iter().flatten().map(|mesh| mesh.faces.len()).sum();
    let mut places = Vec::new();
    let mut grids: Vec<Grid> = Vec::new();
    for (part, mesh) in changed.iter().zip(cubes) {
        match (mesh, &part.shape) {
            (Some(mesh), Shape::Mesh { look, .. }) if faces <= FACES => {
                let own = |grid: &Grid| {
                    grid.model == part.model && grid.cell_size == mesh.shape.cell_size
                };
                let at = grids.iter().position(own).unwrap_or_else(|| {
                    grids.push(Grid {
                        model: part.model,
                        cell_size: mesh.shape.cell_size,
                        looks: Vec::new(),
                        rows: IdMap::default(),
                    });
                    grids.len() - 1
                });
                grids[at].turn_over(mesh, (*look, part.two_sided));
            }
            _ => places.push(Place {
                at: part.reach,
                glow: glow_of(part),
            }),
        }
    }
    places.extend(grids.iter().flat_map(Grid::places));
    places
}

/// A part's faces, if it is of a mesh of cubes.
fn cubes_of(part: &Reading) -> Option<CubeMesh<'_>> {
    match &part.shape {
        Shape::Mesh {
            geometry,
            first,
            count,
            ..
        } if part.stand.is_none() => match geometry.corners(geometry.range(*first, *count)) {
            Corners::Cubes(mesh) => Some(mesh),
            Corners::Held { .. } => None,
        },
        _ => None,
    }
}

/// The faces of cells of one grid that were there before or are there now,
/// but not both.
struct Grid {
    model: Mat4,
    cell_size: f64,
    looks: Vec<(Look, bool)>,
    /// A bit for each cell along a row of [`TOGETHER`] of them, by the look
    /// and the direction of their faces and the row's place: its first cell's,
    /// in rows along that axis.
    rows: IdMap<(usize, usize, [i32; 3]), u32>,
}

impl Grid {
    /// Each face of `mesh` was not there and is, or the other way round. How
    /// its cells come together as faces counts for nothing.
    fn turn_over(&mut self, mesh: CubeMesh, look: (Look, bool)) {
        let look = (self.looks.iter().position(|held| *held == look)).unwrap_or_else(|| {
            self.looks.push(look);
            self.looks.len() - 1
        });
        for face in mesh.faces {
            let face = CubeFace::unpack(*face);
            let (along, across) = in_plane_axes(face.direction);
            let first: [i32; 3] =
                std::array::from_fn(|axis| mesh.shape.base[axis] + i32::from(face.cell[axis]));
            let end = first[along] + i32::from(face.sides[0]);
            for row in 0..i32::from(face.sides[1]) {
                let mut from = first[along];
                while from < end {
                    let place = from.div_euclid(TOGETHER);
                    let to = end.min((place + 1) * TOGETHER);
                    let bits = u32::MAX >> (TOGETHER - (to - from));
                    let mut at = first;
                    (at[along], at[across]) = (place, first[across] + row);
                    let row = (self.rows).entry((look, face.direction as usize, at));
                    *row.or_default() ^= bits << from.rem_euclid(TOGETHER);
                    from = to;
                }
            }
        }
    }

    fn places(&self) -> Vec<Place> {
        let mut boxes: IdMap<[i32; 3], (Aabb, f32)> = IdMap::default();
        for ((look, direction, place), bits) in &self.rows {
            if *bits == 0 {
                continue;
            }
            // `in_plane_axes`' first.
            let along = (direction / 2 + 1) % 3;
            let mut low = *place;
            low[along] = place[along] * TOGETHER + bits.trailing_zeros() as i32;
            let mut high = place.map(|at| at + 1);
            high[along] = (place[along] + 1) * TOGETHER - bits.leading_zeros() as i32;
            let mut around = place.map(|at| at.div_euclid(TOGETHER));
            around[along] = place[along];
            let (at, glow) = (boxes.entry(around)).or_insert((Aabb::EMPTY, 0.0));
            for corner in [low, high] {
                at.include(Vec3::from(corner.map(|cell| cell as f32)));
            }
            *glow += luminance_of(self.looks[*look].0.emission) * bits.count_ones() as f32;
        }
        let cell = self.cell_size as f32;
        let side = self.model.determinant().abs().cbrt() * cell;
        let place = |(at, glow): (Aabb, f32)| {
            let at = Aabb {
                min: at.min * cell,
                max: at.max * cell,
            };
            Place {
                at: at.transformed(&self.model),
                glow: glow * side * side,
            }
        };
        boxes.into_values().map(place).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use core_space::Direction6;
    use render_model::CubeFacesPayload;
    use svc_cube_faces::CubeShape;

    use super::*;
    use crate::tables::CpuGeometry;

    const SIDE: f64 = 0.125;

    /// A part of cells of [`SIDE`] metres with these faces, from `base` on.
    fn part(base: [i32; 3], faces: &[CubeFace], look: Look) -> Reading {
        let shape = CubeShape {
            base,
            cell_size: SIDE,
            tile_scale: 1.0,
            corner_light: None,
            brighter_diagonal: false,
        };
        let faces: Vec<_> = faces.iter().map(|face| face.pack()).collect();
        let count = faces.len() as u32 * 6;
        let whole = Aabb {
            min: Vec3::from(base.map(|at| at as f32)) * SIDE as f32,
            max: Vec3::from(base.map(|at| (at + 32) as f32)) * SIDE as f32,
        };
        Reading {
            stand: None,
            shape: Shape::Mesh {
                geometry: Arc::new(CpuGeometry::Cubes(CubeFacesPayload {
                    faces: faces.into(),
                    shape,
                    runs: Vec::new(),
                })),
                first: 0,
                count,
                look,
                blended: false,
                shadow_transmission: Vec3::ZERO,
            },
            model: Mat4::IDENTITY,
            two_sided: false,
            bounds: whole,
            reach: whole,
        }
    }

    fn face(cell: [u16; 3], sides: [u16; 2], direction: Direction6) -> CubeFace {
        CubeFace {
            cell,
            sides,
            direction,
            turns: 0,
            levels: [3; 4],
            cut: None,
        }
    }

    /// A wall of 32 by 32 cells one cell thick, seen from in front.
    fn wall() -> Vec<CubeFace> {
        vec![face([0; 3], [32, 32], Direction6::PosZ)]
    }

    /// The same with a hole of 4 by 2 cells through it, as the mesher cuts it.
    fn shot() -> Vec<CubeFace> {
        vec![
            face([0, 0, 0], [32, 10], Direction6::PosZ),
            face([0, 10, 0], [20, 2], Direction6::PosZ),
            face([24, 10, 0], [8, 2], Direction6::PosZ),
            face([0, 12, 0], [32, 20], Direction6::PosZ),
            face([19, 10, 0], [2, 1], Direction6::PosX),
            face([24, 10, 0], [2, 1], Direction6::NegX),
        ]
    }

    #[test]
    fn a_hole_is_all_that_differs_of_a_wall_that_comes_anew() {
        let grey = Look::default();
        let base = [-16, 40, 7];
        let [before, after] = [wall(), shot()].map(|faces| part(base, &faces, grey));
        let found = places(&[before.clone(), after]);
        let [place] = found[..] else {
            panic!("{found:?}");
        };
        // The cells whose faces went, and those whose sides came.
        let low = Vec3::new(3.0, 50.0, 7.0) * SIDE as f32;
        assert_eq!(
            (place.at.min, place.at.max),
            (low, low + Vec3::new(6.0, 2.0, 1.0) * SIDE as f32)
        );
        assert_eq!(place.glow, 0.0);
        // The same wall cut into faces another way is the same wall.
        let halves = [
            face([0; 3], [32, 7], Direction6::PosZ),
            face([0, 7, 0], [32, 25], Direction6::PosZ),
        ];
        assert_eq!(places(&[before.clone(), part(base, &halves, grey)]), []);
        // From another first cell as well.
        let mut beside = wall();
        beside[0].cell = [4, 0, 1];
        assert_eq!(places(&[before, part([-20, 40, 6], &beside, grey)]), []);
    }

    #[test]
    fn a_lamp_among_the_cells_that_goes_out_is_a_place_with_its_glow() {
        let lit = Look {
            emission: Vec3::splat(2.0),
            ..Look::default()
        };
        let lamp = [face([31, 0, 0], [2, 1], Direction6::PosZ)];
        let [on, off] = [lit, Look::default()].map(|look| part([0; 3], &lamp, look));
        let found = places(&[on, off]);
        // Its two cells are on both sides of a line between places.
        assert_eq!(found.len(), 2);
        for place in found {
            assert!(
                (place.glow - 2.0 * (SIDE * SIDE) as f32).abs() < 1e-6,
                "{place:?}"
            );
        }
    }

    #[test]
    fn a_place_stands_where_its_part_does_and_grows_with_it() {
        let grey = Look::default();
        let faces = [face([0; 3], [8, 8], Direction6::PosZ)];
        let mut stands = part([0; 3], &faces, grey);
        stands.model = Mat4::from_translation(Vec3::X * 100.0) * Mat4::from_scale(Vec3::splat(2.0));
        let found = places(&[stands]);
        assert_eq!(found[0].at.min, Vec3::X * 100.0);
        assert_eq!(found[0].at.max, Vec3::new(102.0, 2.0, 0.25));
    }

    #[test]
    fn a_part_that_is_no_mesh_of_cubes_changed_as_far_as_it_reaches() {
        let mut one = part([0; 3], &[], Look::default());
        let corners = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
        one.shape = Shape::Mesh {
            geometry: Arc::new(CpuGeometry::new(corners, vec![0, 1, 2])),
            first: 0,
            count: 3,
            look: Look::default(),
            blended: false,
            shadow_transmission: Vec3::ZERO,
        };
        one.reach.max.x += 8.0;
        let found = places(std::slice::from_ref(&one));
        assert_eq!(found[0].at, one.reach);
    }
}
