//! A mesh of cubes as its faces, eight bytes each, defined once (#12390):
//! where a face's corners are, the picture on it, the light at them and the
//! triangles between them. The mesher makes the faces, a scene keeps them,
//! and each reader that wants vertices expands them here as it goes: a face
//! as vertices is 216 bytes.
//!
//! A face lies on the cells of a grid, from one [`CubeMesh::base`] cell the
//! faces of a mesh share. What else they share, its cells' width and how a
//! corner's openness is lit, is the mesh's.

#![forbid(unsafe_code)]

pub mod texture_mapping;

use std::num::NonZeroU16;

use core_space::{Direction6, WorldVec};
use serde::{Deserialize, Serialize};
use texture_mapping::{project_voxel_surface_tile_point, voxel_tile_offset};

/// A [`CubeFace`] as it is kept, sent and uploaded: its first cell's low 8 bits
/// and its first side less one, a byte each, lowest first; then its second
/// side less one, its corners' levels at two bits each, its direction in three
/// bits ([`Direction6::ALL`]'s order), its quarter turns in two, and its first
/// cell's high 3 bits per axis in bits 21..30 (11 bits per axis, 0..=2047).
///
/// A [`Cut`] face has bit 31 set. Its first three corners, three bits each, lie
/// where the second side does and in bit 30, and its first byte is how many
/// cells it runs for, or 0 for a triangle.
pub type PackedFace = [u32; 2];

/// The most cells along an edge of the box a face's cells lie in.
/// Individual merged face sides remain capped at 256 (`u8 + 1`).
pub const MAX_EDGE: u32 = 2048;

/// Vertices and indices a face expands to.
pub const FACE_VERTICES: usize = 4;
pub const FACE_INDICES: usize = 6;

/// The corners of a face of a cell that is cut (`core_voxel::VoxelShape`): a
/// bit that is always set, whether it runs, and three corners of three bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut(NonZeroU16);

impl Cut {
    const IS: NonZeroU16 = NonZeroU16::new(1 << 10).unwrap();
    const RUNS: u16 = 1 << 9;

    /// A triangle, by three corners of its cell, a bit an axis, wound to face
    /// its way.
    pub fn triangle([a, b, c]: [u8; 3]) -> Self {
        let corners = u16::from(a) | u16::from(b) << 3 | u16::from(c) << 6;
        Self(Self::IS | corners)
    }

    /// A rectangle with a fourth corner across from the second. It runs on
    /// along the axis its first two corners lie on, the first the near one.
    pub fn running(corners: [u8; 3]) -> Self {
        Self(Self::triangle(corners).0 | Self::RUNS)
    }

    pub fn corners(self) -> [u8; 3] {
        [0, 3, 6].map(|at| (self.0.get() >> at & 7) as u8)
    }

    pub fn runs(self) -> bool {
        self.0.get() & Self::RUNS != 0
    }
}

const CUT: u32 = 1 << 31;
const CUT_CORNERS: u32 = 1 << 30;

/// A rectangle of cell faces alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CubeFace {
    /// Its cell nearest the grid's origin, from the mesh's base (0 to 2047).
    pub cell: [u16; 3],
    /// Cells along each of [`in_plane_axes`], 1 to 256.
    pub sides: [u16; 2],
    pub direction: Direction6,
    /// Quarter turns of its cells about the vertical, which their pictures
    /// go with: the low bits of a cell's state.
    pub turns: u8,
    /// How open each of its corners is, 0 to 3.
    pub levels: [u8; 4],
    /// Of a cell that is cut, where its corners are. `direction` is then the
    /// side its picture is laid on from, and `sides` the cells it runs along.
    pub cut: Option<Cut>,
}

impl CubeFace {
    #[inline]
    pub fn pack(self) -> PackedFace {
        let [x, y, z] = self.cell;
        let (first, second, cut) = match self.cut {
            None => ((self.sides[0] - 1) as u8, (self.sides[1] - 1) as u8, 0),
            Some(face) => {
                let bits = u32::from(face.0.get() & 0x1ff);
                let along = self.sides[0].max(self.sides[1]) as u8;
                let cut = CUT | ((bits >> 8) * CUT_CORNERS);
                (if face.runs() { along } else { 0 }, bits as u8, cut)
            }
        };
        let levels = (0..4).fold(0, |bits, corner| {
            bits | u32::from(self.levels[corner]) << (2 * corner)
        });
        let high_cell =
            u32::from(x >> 8 & 7) << 21 | u32::from(y >> 8 & 7) << 24 | u32::from(z >> 8 & 7) << 27;
        [
            u32::from_le_bytes([x as u8, y as u8, z as u8, first]),
            u32::from(second)
                | levels << 8
                | (self.direction as u32) << 16
                | u32::from(self.turns & 3) << 19
                | high_cell
                | cut,
        ]
    }

    #[inline]
    pub fn unpack([low, high]: PackedFace) -> Self {
        let [x, y, z, first] = low.to_le_bytes();
        let direction = Direction6::ALL[(high >> 16 & 7) as usize];
        let (mut sides, mut cut) = ([u16::from(first) + 1, (high & 0xff) as u16 + 1], None);
        if high & CUT != 0 {
            let bits = high & 0xff | (high & CUT_CORNERS) >> 22;
            let corners = [0, 3, 6].map(|at| (bits >> at & 7) as u8);
            sides = [1; 2];
            if first > 0 {
                let along = (corners[0] ^ corners[1]).trailing_zeros() as usize;
                sides[usize::from(in_plane_axes(direction).1 == along)] = u16::from(first);
            }
            cut = Some(match first {
                0 => Cut::triangle(corners),
                _ => Cut::running(corners),
            });
        }
        Self {
            cell: [
                u16::from(x) | ((high >> 21 & 7) as u16) << 8,
                u16::from(y) | ((high >> 24 & 7) as u16) << 8,
                u16::from(z) | ((high >> 27 & 7) as u16) << 8,
            ],
            sides,
            direction,
            turns: (high >> 19 & 3) as u8,
            levels: std::array::from_fn(|corner| (high >> (8 + 2 * corner) & 3) as u8),
            cut,
        }
    }

    #[cold]
    fn cut_corners(self, cut: Cut) -> [[u16; 3]; 4] {
        let corners = cut.corners();
        let [a, b, c] = corners.map(|corner| {
            std::array::from_fn(|axis| self.cell[axis] + u16::from(corner >> axis & 1))
        });
        if !cut.runs() {
            return [a, b, c, a];
        }
        let on = self.sides[0].max(self.sides[1]) - 1;
        let along = (corners[0] ^ corners[1]).trailing_zeros() as usize;
        let d = std::array::from_fn(|axis| a[axis] + c[axis] - b[axis]);
        let further = |mut corner: [u16; 3]| {
            corner[along] += on;
            corner
        };
        [a, further(b), further(c), d]
    }

    /// Its corners in the grid, from the mesh's base, wound to face its way.
    #[inline]
    pub fn corners(self) -> [[u16; 3]; 4] {
        if let Some(cut) = self.cut {
            return self.cut_corners(cut);
        }
        let (u_axis, v_axis) = in_plane_axes(self.direction);
        let mut first = self.cell;
        first[self.direction.axis().index()] += u16::from(self.direction.is_positive());
        let corner = |u: u16, v: u16| {
            let mut corner = first;
            corner[u_axis] += u;
            corner[v_axis] += v;
            corner
        };
        let [u, v] = self.sides;
        let (beside, over) = (corner(u, 0), corner(0, v));
        if self.direction.is_positive() {
            [first, beside, corner(u, v), over]
        } else {
            [first, over, corner(u, v), beside]
        }
    }
}

/// The faces of the grid's first cell, turned by so many quarters, in
/// [`Direction6::ALL`]'s order and lit whole.
pub fn cell_faces(turns: u8) -> [PackedFace; 6] {
    Direction6::ALL.map(|direction| {
        CubeFace {
            cell: [0; 3],
            sides: [1; 2],
            direction,
            turns,
            levels: [3; 4],
            cut: None,
        }
        .pack()
    })
}

/// The two axes in a face's plane, ordered so that u × v points along the
/// positive axis across it.
pub const fn in_plane_axes(direction: Direction6) -> (usize, usize) {
    match direction.axis().index() {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    }
}

/// The face of an unturned cell that a cell in `state` shows toward
/// `direction`: what its group's direction, and so its material and texture
/// axes, are looked up by. Its two low bits are quarter turns about the
/// vertical; the cube itself and its normals stay as they are.
pub fn state_direction(mut direction: Direction6, state: u16) -> Direction6 {
    for _ in 0..(state & 3) {
        direction = match direction {
            Direction6::PosX => Direction6::PosZ,
            Direction6::PosZ => Direction6::NegX,
            Direction6::NegX => Direction6::NegZ,
            Direction6::NegZ => Direction6::PosX,
            other => other,
        };
    }
    direction
}

/// Where on its pictures a cell in `state` has the grid point `point` of its
/// face toward `direction`.
pub fn state_tile_point(direction: Direction6, mut point: [i64; 3], state: u16) -> [f32; 2] {
    for _ in 0..(state & 3) {
        point = [-point[2], point[1], point[0]];
    }
    project_voxel_surface_tile_point(state_direction(direction, state), point, [0; 3])
}

/// A mesh's faces with what they share.
#[derive(Debug, Clone, Copy)]
pub struct CubeMesh<'a> {
    pub faces: &'a [PackedFace],
    pub shape: CubeShape,
}

/// What the faces of one mesh share.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CubeShape {
    /// The cell their cells count from: positions are from the grid's own
    /// origin.
    pub base: [i32; 3],
    pub cell_size: f64,
    /// How many cells of its pictures a cell covers along each side: 1, more
    /// for the wider cells a scene is drawn with far away, and a half for
    /// those relief is cut from, so a picture is as large on them all. A power
    /// of two.
    pub tile_scale: f64,
    /// The light at a corner of each level, for a mesh that shades them.
    pub corner_light: Option<[f32; 4]>,
    /// Split a face between its brighter pair of opposing corners, and not
    /// always between its first and third. When the pairs are equal the
    /// shade is flat across the face and either split draws the same.
    pub brighter_diagonal: bool,
}

/// One corner of a face as a vertex.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    /// Where it is on its picture, in the picture's cells.
    pub tile: [f32; 2],
    /// Its light, 1 in a mesh that does not shade corners.
    pub light: f32,
}

impl CubeShape {
    /// Where the grid point `corner` cells from the base is.
    #[inline]
    pub fn position(&self, corner: [u16; 3]) -> [f32; 3] {
        std::array::from_fn(|axis| {
            let cell = i64::from(self.base[axis]) + i64::from(corner[axis]);
            (cell as f64 * self.cell_size) as f32
        })
    }

    pub fn positions(&self, face: PackedFace) -> [[f32; 3]; 4] {
        CubeFace::unpack(face)
            .corners()
            .map(|corner| self.position(corner))
    }

    /// The corners of a face, whose picture is placed from the grid point
    /// `tile_origin` of its cells before the grid's own origin.
    #[inline]
    pub fn vertices(&self, face: PackedFace, tile_origin: [f64; 3]) -> [Vertex; 4] {
        let face = CubeFace::unpack(face);
        let corners = face.corners();
        let turns = u16::from(face.turns);
        let direction = state_direction(face.direction, turns);
        std::array::from_fn(|at| {
            let corner = corners[at];
            let point = std::array::from_fn(|axis| {
                let cell = i64::from(self.base[axis]) + i64::from(corner[axis]);
                cell as f64 * self.tile_scale + tile_origin[axis]
            });
            Vertex {
                position: self.position(corner),
                tile: voxel_tile_offset(direction, turns, point).map(|at| at as f32),
                light: self
                    .corner_light
                    .map_or(1.0, |light| light[usize::from(face.levels[at])]),
            }
        })
    }

    /// The corners of a face's two triangles, wound as it is. A face split
    /// the other way counts them from its second, as the vertex shader does
    /// (`rusty::cubes`): the order decides how a rasterizer rounds.
    #[inline]
    pub fn triangles(&self, face: PackedFace) -> [u32; FACE_INDICES] {
        let level = |corner: u32| face[1] >> (8 + 2 * corner) & 3;
        if self.brighter_diagonal && face[1] & CUT == 0 && level(1) + level(3) > level(0) + level(2)
        {
            [1, 2, 3, 1, 3, 0]
        } else {
            [0, 1, 2, 0, 2, 3]
        }
    }
}

/// The way a face looks, as its vertices carry it.
pub fn normal(face: PackedFace) -> [f32; 3] {
    let face = CubeFace::unpack(face);
    if let Some(cut) = face.cut {
        let at = |corner: u8, axis: usize| f32::from(corner >> axis & 1);
        let [a, b, c] = cut.corners();
        let across: [f32; 3] = std::array::from_fn(|axis| {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            (at(b, u) - at(a, u)) * (at(c, v) - at(b, v))
                - (at(b, v) - at(a, v)) * (at(c, u) - at(b, u))
        });
        let length = across.iter().map(|part| part * part).sum::<f32>().sqrt();
        return across.map(|part| part / length);
    }
    let WorldVec { x, y, z } = face.direction.normal();
    [x as f32, y as f32, z as f32]
}

/// The faces as vertex and index streams.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Streams {
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    /// [`Vertex::tile`].
    pub tiles: Vec<f32>,
    /// [`Vertex::light`]; empty in a mesh that does not shade corners.
    pub light: Vec<f32>,
    pub indices: Vec<u32>,
}

impl CubeMesh<'_> {
    pub fn indices(&self) -> Vec<u32> {
        let faces = self.faces.iter().enumerate();
        faces
            .flat_map(|(at, face)| {
                let first = (at * FACE_VERTICES) as u32;
                self.shape.triangles(*face).map(|corner| first + corner)
            })
            .collect()
    }

    pub fn streams(&self) -> Streams {
        let vertices = self.faces.len() * FACE_VERTICES;
        let mut streams = Streams {
            positions: Vec::with_capacity(vertices * 3),
            normals: Vec::with_capacity(vertices * 3),
            tiles: Vec::with_capacity(vertices * 2),
            light: Vec::new(),
            indices: self.indices(),
        };
        let lit = self.shape.corner_light.is_some();
        for face in self.faces {
            for vertex in self.shape.vertices(*face, [0.0; 3]) {
                streams.positions.extend_from_slice(&vertex.position);
                streams.tiles.extend_from_slice(&vertex.tile);
                streams.light.extend(lit.then_some(vertex.light));
            }
            let normals = [normal(*face); FACE_VERTICES];
            streams.normals.extend_from_slice(normals.as_flattened());
        }
        streams
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn faces() -> impl Iterator<Item = CubeFace> {
        Direction6::ALL
            .into_iter()
            .enumerate()
            .flat_map(|(at, direction)| {
                (0..4_u8).map(move |turns| CubeFace {
                    cell: [0, 1025, 2047 - 7 * at as u16],
                    sides: [1 + 85 * u16::from(turns), 256 - at as u16],
                    direction,
                    turns,
                    levels: [turns, 3, 0, (at % 4) as u8],
                    cut: None,
                })
            })
    }

    #[test]
    fn a_face_is_what_it_was_packed_from() {
        for face in faces() {
            assert_eq!(CubeFace::unpack(face.pack()), face);
        }
    }

    #[test]
    fn a_cut_face_is_what_it_was_packed_from() {
        // A slope that looks south and up, five cells from west to east.
        let slope = CubeFace {
            cell: [300, 2, 9],
            sides: [1, 5],
            direction: Direction6::PosY,
            turns: 2,
            levels: [3, 2, 1, 0],
            cut: Some(Cut::running([0b100, 0b101, 0b011])),
        };
        assert_eq!(CubeFace::unpack(slope.pack()), slope);
        let corners = [[300, 2, 10], [305, 2, 10], [305, 3, 9], [300, 3, 9]];
        assert_eq!(slope.corners(), corners);
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(normal(slope.pack()), [0.0, half, half]);
        // An outer corner's, with a high third corner.
        let corner = CubeFace {
            sides: [1; 2],
            cut: Some(Cut::triangle([0b001, 0b010, 0b100])),
            ..slope
        };
        assert_eq!(CubeFace::unpack(corner.pack()), corner);
        assert_eq!(corner.corners()[3], corner.corners()[0]);
        assert!(normal(corner.pack()).iter().all(|part| *part > 0.5));
    }

    #[test]
    fn a_faces_triangles_face_its_way_and_cover_it() {
        let shape = CubeShape {
            base: [-3, 40, 0],
            cell_size: 0.5,
            tile_scale: 1.0,
            corner_light: Some([0.25, 0.5, 0.75, 1.0]),
            brighter_diagonal: true,
        };
        for face in faces() {
            let packed = face.pack();
            let corners = shape.positions(packed).map(|at| at.map(f64::from));
            let mut area = [0.0; 3];
            let triangles = shape.triangles(packed);
            for triangle in triangles.as_chunks::<3>().0 {
                let [a, b, c] = triangle.map(|at| corners[at as usize]);
                let [ab, ac]: [[f64; 3]; 2] =
                    [b, c].map(|end| std::array::from_fn(|axis| end[axis] - a[axis]));
                for (axis, area) in area.iter_mut().enumerate() {
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    *area += (ab[u] * ac[v] - ab[v] * ac[u]) / 2.0;
                }
            }
            let whole = 0.25 * f64::from(face.sides[0]) * f64::from(face.sides[1]);
            assert_eq!(area, normal(packed).map(|along| f64::from(along) * whole));
            // Its split joins the brighter pair of corners.
            let [a, b, c, d] = shape.vertices(packed, [0.0; 3]).map(|vertex| vertex.light);
            assert_eq!(triangles == [1, 2, 3, 1, 3, 0], b + d > a + c, "{face:?}");
        }
    }
}
