//! A mesh of cubes as the probe bake traces it: a bit for each side of a cell
//! that has a face, which a ray looks at where it goes from one cell into the
//! next. A face takes a bit or a few, where two triangles and their share of
//! a tree take well over a hundred bytes, and no tree is built over them.

use std::cmp::Ordering;

use glam::Vec3;
use svc_cube_faces::{in_plane_axes, CubeFace, CubeShape, PackedFace};

use super::trace::NEAREST;
use crate::tables::CellLook;

/// Cells along a brick, and along a tile of bricks.
const BRICK: i32 = 4;
const TILE: i32 = 16;

/// The faces of a brick's cells.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Brick {
    /// The cells, X first, that have one toward each of `Direction6::ALL`.
    sides: [u64; 6],
    /// Where the run of the first is, those of a side after another's.
    first: u32,
}

impl Brick {
    /// Where the run of a face it has is.
    fn run(&self, side: usize, cell: u32) -> usize {
        let before: u32 = self.sides[..side]
            .iter()
            .map(|side| side.count_ones())
            .sum();
        let beside = (self.sides[side] & ((1 << cell) - 1)).count_ones();
        (self.first + before + beside) as usize
    }
}

/// The faces of a mesh of cubes.
pub(super) struct Cubes {
    cell_size: f32,
    /// The grid's cell its first tile starts at.
    base: Vec3,
    /// The box around the cells that have a face, from there.
    low: [i32; 3],
    high: [i32; 3],
    /// The box around the faces, in the mesh's own space.
    bounds: (Vec3, Vec3),
    /// Its tiles along x and along y.
    across: [usize; 2],
    /// The bricks of each tile that have a face, X first, and where the first
    /// of them is.
    tiles: Vec<(u64, u32)>,
    bricks: Vec<Brick>,
    /// The run of the mesh each side of a cell is of.
    runs: Vec<u16>,
    faces: usize,
}

/// Where a ray met a face.
pub(super) struct Met {
    pub distance: f32,
    /// The way the face looks, by its place in `Direction6::ALL`.
    side: usize,
    brick: usize,
    cell: u32,
}

impl Met {
    pub fn normal(&self) -> Vec3 {
        let axis = Vec3::AXES[self.side / 2];
        if self.side.is_multiple_of(2) {
            axis
        } else {
            -axis
        }
    }
}

impl Cubes {
    /// The faces of some runs of a mesh; `None` without one.
    pub fn of(shape: CubeShape, runs: &[&[PackedFace]]) -> Option<Self> {
        let faces = || runs.iter().copied().flatten();
        let (mut low, mut high) = ([i32::MAX; 3], [i32::MIN; 3]);
        let mut bounds = (Vec3::MAX, Vec3::MIN);
        for face in faces() {
            let face = CubeFace::unpack(*face);
            let (first, last) = cells_of(face);
            for axis in 0..3 {
                low[axis] = low[axis].min(first[axis]);
                high[axis] = high[axis].max(last[axis] + 1);
            }
            let corners = face.corners();
            for corner in [corners[0], corners[2]] {
                let at = Vec3::from_array(shape.position(corner));
                bounds = (bounds.0.min(at), bounds.1.max(at));
            }
        }
        faces().next()?;
        let start = low.map(|at| at & -TILE);
        let base = std::array::from_fn(|axis| (shape.base[axis] + start[axis]) as f32);
        for axis in 0..3 {
            low[axis] -= start[axis];
            high[axis] -= start[axis];
        }
        let [x, y, z] = high.map(|high| (high as usize).div_ceil(TILE as usize));
        let mut cubes = Self {
            cell_size: shape.cell_size as f32,
            base: Vec3::from_array(base),
            low,
            high,
            bounds,
            across: [x, y],
            tiles: vec![(0, 0); x * y * z],
            bricks: Vec::new(),
            runs: Vec::new(),
            faces: faces().count(),
        };
        let cells = |face: &[u32; 2]| {
            let (mut first, mut last) = cells_of(CubeFace::unpack(*face));
            for axis in 0..3 {
                first[axis] -= start[axis];
                last[axis] -= start[axis];
            }
            (first, last)
        };
        for face in faces() {
            let (first, last) = cells(face);
            let bricks = |axis: usize| first[axis] / BRICK..=last[axis] / BRICK;
            for z in bricks(2) {
                for y in bricks(1) {
                    for x in bricks(0) {
                        let (tile, bit) = cubes.place([x, y, z].map(|at| at * BRICK));
                        cubes.tiles[tile].0 |= 1 << bit;
                    }
                }
            }
        }
        let mut count = 0;
        for (held, first) in &mut cubes.tiles {
            *first = count;
            count += held.count_ones();
        }
        cubes.bricks = vec![Brick::default(); count as usize];
        let each = |cubes: &mut Self, face, visit: &dyn Fn(&mut Self, usize, u32)| {
            let (first, last) = cells(face);
            for z in first[2]..=last[2] {
                for y in first[1]..=last[1] {
                    for x in first[0]..=last[0] {
                        let (tile, bit) = cubes.place([x, y, z]);
                        visit(cubes, cubes.held(tile, bit), cell_in_brick([x, y, z]));
                    }
                }
            }
        };
        for face in faces() {
            let side = CubeFace::unpack(*face).direction as usize;
            each(&mut cubes, face, &|cubes, brick, cell| {
                cubes.bricks[brick].sides[side] |= 1 << cell;
            });
        }
        let mut count = 0;
        for brick in &mut cubes.bricks {
            brick.first = count;
            count += brick
                .sides
                .iter()
                .map(|side| side.count_ones())
                .sum::<u32>();
        }
        cubes.runs = vec![0; count as usize];
        for (run, faces) in runs.iter().enumerate() {
            for face in *faces {
                let side = CubeFace::unpack(*face).direction as usize;
                each(&mut cubes, face, &|cubes, brick, cell| {
                    let at = cubes.bricks[brick].run(side, cell);
                    cubes.runs[at] = run as u16;
                });
            }
        }
        Some(cubes)
    }

    /// The faces it was made of.
    pub fn faces(&self) -> usize {
        self.faces
    }

    /// The box around them in its own space.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        self.bounds
    }

    /// The run a face a ray met is of.
    pub fn run(&self, met: &Met) -> usize {
        usize::from(self.runs[self.bricks[met.brick].run(met.side, met.cell)])
    }

    /// The tile a cell is in, and its brick's bit there.
    fn place(&self, cell: [i32; 3]) -> (usize, u32) {
        let [x, y, z] = cell.map(|at| (at / TILE) as usize);
        let [bx, by, bz] = cell.map(|at| (at % TILE / BRICK) as u32);
        let tile = x + (y + z * self.across[1]) * self.across[0];
        (tile, bx + by * 4 + bz * 16)
    }

    /// Where a brick its tile has is among the bricks.
    fn held(&self, tile: usize, bit: u32) -> usize {
        let (held, first) = self.tiles[tile];
        (first + (held & ((1 << bit) - 1)).count_ones()) as usize
    }

    /// The first non-blended face the ray meets before `limit`, from either
    /// side of it. A ray that runs along a plane between cells is in those
    /// after it, as in a voxel volume.
    pub fn trace(
        &self,
        origin: Vec3,
        direction: Vec3,
        limit: f32,
        looks: &[CellLook],
    ) -> Option<Met> {
        // In cells, and as long in time as it is in metres.
        let origin = (origin / self.cell_size - self.base).to_array();
        let direction = (direction / self.cell_size).to_array();
        let (low, high) = (self.low, self.high);
        let climbs = direction.map(|along| along > 0.0);
        let inverse = direction.map(f32::recip);
        // When the ray crosses a plane between cells; one that runs along it
        // never does.
        let crosses = |axis: usize, plane: i32| {
            if direction[axis] == 0.0 {
                f32::INFINITY
            } else {
                (plane as f32 - origin[axis]) * inverse[axis]
            }
        };
        // The cell it is in along an axis at `time`: on a plane, the one it
        // goes on into.
        let along = |axis: usize, time: f32| {
            let at = origin[axis] + direction[axis] * time;
            let whole = at as i32;
            if direction[axis] < 0.0 {
                whole - i32::from(whole as f32 >= at)
            } else {
                whole - i32::from(whole as f32 > at)
            }
        };
        // The sides of a cell it can come in and leave by, along each axis.
        let comes = [0, 1, 2].map(|axis| axis * 2 + usize::from(climbs[axis]));
        let goes = [0, 1, 2].map(|axis| axis * 2 + usize::from(!climbs[axis]));

        let mut time = NEAREST;
        let mut leaves = limit;
        let mut entered = None;
        for axis in 0..3 {
            if direction[axis] == 0.0 {
                if !(low[axis]..high[axis]).contains(&along(axis, time)) {
                    return None;
                }
                continue;
            }
            let (mut near, mut far) = (crosses(axis, low[axis]), crosses(axis, high[axis]));
            if !climbs[axis] {
                std::mem::swap(&mut near, &mut far);
            }
            if near > time {
                time = near;
                entered = Some(axis);
            }
            leaves = leaves.min(far);
        }
        // Faces on its box's far side are met where it leaves.
        if time > leaves || time >= limit {
            return None;
        }
        let mut cell = [0; 3];
        for axis in 0..3 {
            cell[axis] = match entered {
                Some(by) if by == axis && climbs[axis] => low[axis],
                Some(by) if by == axis => high[axis] - 1,
                _ => along(axis, time).clamp(low[axis], high[axis] - 1),
            };
        }
        loop {
            let (tile, bit) = self.place(cell);
            let tile_bricks = self.tiles[tile].0;
            if tile_bricks >> bit & 1 == 0 {
                // Over the block without a face it is in.
                let size = if tile_bricks == 0 { TILE } else { BRICK };
                let corner = cell.map(|at| at & -size);
                let mut out = [0.0; 3];
                for axis in 0..3 {
                    out[axis] = crosses(axis, corner[axis] + if climbs[axis] { size } else { 0 });
                }
                let axis = first_of(out);
                time = out[axis].max(time);
                if time >= limit {
                    return None;
                }
                for other in 0..3 {
                    // Never back, whatever the time rounds to.
                    let (first, last) = if climbs[other] {
                        (cell[other], corner[other] + size - 1)
                    } else {
                        (corner[other], cell[other])
                    };
                    cell[other] = if other != axis {
                        along(other, time).clamp(first, last)
                    } else if climbs[axis] {
                        corner[axis] + size
                    } else {
                        corner[axis] - 1
                    };
                }
                if !(low[axis]..high[axis]).contains(&cell[axis]) {
                    return None;
                }
                entered = Some(axis);
                continue;
            }
            // Through the cells of its brick.
            let brick = self.held(tile, bit);
            let sides = &self.bricks[brick].sides;
            let mut at = cell_in_brick(cell);
            let mut out = [0.0; 3];
            for axis in 0..3 {
                out[axis] = crosses(axis, cell[axis] + i32::from(climbs[axis]));
            }
            loop {
                let met = |side: usize, distance: f32| {
                    (sides[side] >> at & 1 != 0).then_some(Met {
                        distance,
                        side,
                        brick,
                        cell: at,
                    })
                };
                // The face of this cell it comes in by, and the one it
                // leaves by.
                if let Some(met) = entered
                    .and_then(|axis: usize| met(comes[axis], time))
                    .filter(|met| !looks[self.run(met)].blended)
                {
                    return Some(met);
                }
                let axis = first_of(out);
                time = out[axis].max(time);
                if time >= limit {
                    return None;
                }
                if let Some(met) = met(goes[axis], time).filter(|met| !looks[self.run(met)].blended)
                {
                    return Some(met);
                }
                entered = Some(axis);
                let (from, step) = (cell[axis], if climbs[axis] { 1 } else { -1 });
                cell[axis] += step;
                if from / BRICK != cell[axis] / BRICK || cell[axis] < 0 {
                    break;
                }
                at = at.wrapping_add_signed(step << (axis * 2));
                out[axis] = crosses(axis, cell[axis] + i32::from(climbs[axis]));
            }
            let axis = entered.unwrap_or_default();
            if !(low[axis]..high[axis]).contains(&cell[axis]) {
                return None;
            }
        }
    }

    /// Product of sunlight transmittance across every tinted-shadow blended
    /// cube face crossed before `limit`.
    pub fn trace_tint(
        &self,
        origin: Vec3,
        direction: Vec3,
        limit: f32,
        looks: &[CellLook],
    ) -> Vec3 {
        let origin = (origin / self.cell_size - self.base).to_array();
        let direction = (direction / self.cell_size).to_array();
        let (low, high) = (self.low, self.high);
        let climbs = direction.map(|along| along > 0.0);
        let inverse = direction.map(f32::recip);
        let crosses = |axis: usize, plane: i32| {
            if direction[axis] == 0.0 {
                f32::INFINITY
            } else {
                (plane as f32 - origin[axis]) * inverse[axis]
            }
        };
        let along = |axis: usize, time: f32| {
            let at = origin[axis] + direction[axis] * time;
            let whole = at as i32;
            if direction[axis] < 0.0 {
                whole - i32::from(whole as f32 >= at)
            } else {
                whole - i32::from(whole as f32 > at)
            }
        };
        let comes = [0, 1, 2].map(|axis| axis * 2 + usize::from(climbs[axis]));
        let goes = [0, 1, 2].map(|axis| axis * 2 + usize::from(!climbs[axis]));

        let mut time = NEAREST;
        let mut leaves = limit;
        let mut entered = None;
        for axis in 0..3 {
            if direction[axis] == 0.0 {
                if !(low[axis]..high[axis]).contains(&along(axis, time)) {
                    return Vec3::ONE;
                }
                continue;
            }
            let (mut near, mut far) = (crosses(axis, low[axis]), crosses(axis, high[axis]));
            if !climbs[axis] {
                std::mem::swap(&mut near, &mut far);
            }
            if near > time {
                time = near;
                entered = Some(axis);
            }
            leaves = leaves.min(far);
        }
        if time > leaves || time >= limit {
            return Vec3::ONE;
        }
        let mut cell = [0; 3];
        for axis in 0..3 {
            cell[axis] = match entered {
                Some(by) if by == axis && climbs[axis] => low[axis],
                Some(by) if by == axis => high[axis] - 1,
                _ => along(axis, time).clamp(low[axis], high[axis] - 1),
            };
        }
        let mut trans = Vec3::ONE;
        loop {
            let (tile, bit) = self.place(cell);
            let tile_bricks = self.tiles[tile].0;
            if tile_bricks >> bit & 1 == 0 {
                let size = if tile_bricks == 0 { TILE } else { BRICK };
                let corner = cell.map(|at| at & -size);
                let mut out = [0.0; 3];
                for axis in 0..3 {
                    out[axis] = crosses(axis, corner[axis] + if climbs[axis] { size } else { 0 });
                }
                let axis = first_of(out);
                time = out[axis].max(time);
                if time >= limit {
                    return trans;
                }
                for other in 0..3 {
                    let (first, last) = if climbs[other] {
                        (cell[other], corner[other] + size - 1)
                    } else {
                        (corner[other], cell[other])
                    };
                    cell[other] = if other != axis {
                        along(other, time).clamp(first, last)
                    } else if climbs[axis] {
                        corner[axis] + size
                    } else {
                        corner[axis] - 1
                    };
                }
                if !(low[axis]..high[axis]).contains(&cell[axis]) {
                    return trans;
                }
                entered = Some(axis);
                continue;
            }
            let brick = self.held(tile, bit);
            let sides = &self.bricks[brick].sides;
            let mut at = cell_in_brick(cell);
            let mut out = [0.0; 3];
            for axis in 0..3 {
                out[axis] = crosses(axis, cell[axis] + i32::from(climbs[axis]));
            }
            loop {
                let met = |side: usize, distance: f32| {
                    (sides[side] >> at & 1 != 0).then_some(Met {
                        distance,
                        side,
                        brick,
                        cell: at,
                    })
                };
                if let Some(met) = entered.and_then(|axis: usize| met(comes[axis], time)) {
                    let look = looks[self.run(&met)];
                    if look.two_sided && look.shadow_transmission.max_element() > 0.0 {
                        trans *= look.shadow_transmission;
                        if trans.max_element() <= 0.002 {
                            return Vec3::ZERO;
                        }
                    }
                }
                let axis = first_of(out);
                time = out[axis].max(time);
                if time >= limit {
                    return trans;
                }
                if let Some(met) = met(goes[axis], time) {
                    let look = looks[self.run(&met)];
                    if look.shadow_transmission.max_element() > 0.0 {
                        trans *= look.shadow_transmission;
                        if trans.max_element() <= 0.002 {
                            return Vec3::ZERO;
                        }
                    }
                }
                entered = Some(axis);
                let (from, step) = (cell[axis], if climbs[axis] { 1 } else { -1 });
                cell[axis] += step;
                if from / BRICK != cell[axis] / BRICK || cell[axis] < 0 {
                    break;
                }
                at = at.wrapping_add_signed(step << (axis * 2));
                out[axis] = crosses(axis, cell[axis] + i32::from(climbs[axis]));
            }
            let axis = entered.unwrap_or_default();
            if !(low[axis]..high[axis]).contains(&cell[axis]) {
                return trans;
            }
        }
    }

    /// An order by what they show.
    pub fn cmp(&self, other: &Self) -> Ordering {
        (self.cell_size.total_cmp(&other.cell_size))
            .then_with(|| {
                let (own, others) = (self.base.to_array(), other.base.to_array());
                own.map(|at| at as i64).cmp(&others.map(|at| at as i64))
            })
            .then_with(|| self.high.cmp(&other.high))
            .then_with(|| self.tiles.cmp(&other.tiles))
            .then_with(|| self.bricks.cmp(&other.bricks))
            .then_with(|| self.runs.cmp(&other.runs))
    }
}

/// The first and the last of the cells a face is on.
fn cells_of(face: CubeFace) -> ([i32; 3], [i32; 3]) {
    let first = face.cell.map(i32::from);
    let mut last = first;
    let (u, v) = in_plane_axes(face.direction);
    last[u] += i32::from(face.sides[0]) - 1;
    last[v] += i32::from(face.sides[1]) - 1;
    (first, last)
}

/// The axis whose plane the ray crosses first.
fn first_of(out: [f32; 3]) -> usize {
    let axis = usize::from(out[1] < out[0]);
    if out[2] < out[axis] {
        2
    } else {
        axis
    }
}

/// A cell's place in its brick.
fn cell_in_brick(cell: [i32; 3]) -> u32 {
    let [x, y, z] = cell.map(|at| (at & (BRICK - 1)) as u32);
    x + y * 4 + z * 16
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use core_space::Direction6;
    use glam::{EulerRot, Mat4, Quat};

    use super::super::trace::{fibonacci, Mesh, Placed, Scene};
    use super::*;
    use crate::tables::CellLook;

    const SHAPE: CubeShape = CubeShape {
        base: [-40, 8, 96],
        cell_size: 0.25,
        tile_scale: 1.0,
        corner_light: None,
        brighter_diagonal: false,
    };

    /// The faces of a floor, walls and scattered cells, some of them left
    /// out as those of another material are; and faces of many cells.
    fn faces() -> Vec<PackedFace> {
        let dims = [37, 21, 26];
        let solid = |cell: [i32; 3]| {
            let [x, y, z] = cell;
            let within = (0..3).all(|axis| (0..dims[axis]).contains(&cell[axis]));
            let mixed = (x * 7349 + y * 9151 + z * 6793) as u32;
            let scattered = mixed.wrapping_mul(2_654_435_769) >> 16 < 1200;
            within && (y == 0 || x == 0 || x == 20 && !(9..14).contains(&z) || scattered)
        };
        let mut faces = Vec::new();
        for at in 0..dims.iter().product::<i32>() {
            let cell = [at % dims[0], at / dims[0] % dims[1], at / dims[0] / dims[1]];
            for direction in Direction6::ALL {
                let offset = direction.offset();
                let beside = std::array::from_fn(|axis| cell[axis] + offset[axis]);
                if solid(cell) && !solid(beside) && (at + direction as i32) % 9 != 0 {
                    faces.push(face(cell.map(|at| at as u16 + 5), [1, 1], direction));
                }
            }
        }
        faces.push(face([7, 30, 9], [22, 17], Direction6::NegY));
        faces.push(face([50, 5, 3], [30, 41], Direction6::PosX));
        faces
    }

    fn face(cell: [u16; 3], sides: [u16; 2], direction: Direction6) -> PackedFace {
        CubeFace {
            cell,
            sides,
            direction,
            turns: 0,
            levels: [3; 4],
            cut: None,
        }
        .pack()
    }

    /// The faces as they are and as the triangles they stand for.
    fn both(faces: &[PackedFace], model: Mat4) -> [Scene; 2] {
        let triangles = faces.iter().flat_map(|face| {
            let [a, b, c, d] = SHAPE.positions(*face).map(Vec3::from_array);
            [[a, b, c], [a, c, d]]
        });
        [Mesh::cubes(SHAPE, &[faces]), Mesh::over(triangles)].map(|mesh| {
            let looks: Arc<[CellLook]> = Arc::new([CellLook::default()]);
            let solid = mesh.expect("faces").solid(&looks);
            let two_sided = false;
            Scene::new(std::iter::once((solid, Placed { model, two_sided })))
        })
    }

    fn assert_met_alike(scenes: &[Scene; 2], origin: Vec3, direction: Vec3, limit: f32) -> bool {
        let [cubes, triangles] = scenes.each_ref().map(|scene| {
            let hit = scene.trace(origin, direction, limit, false);
            hit.map(|hit| (hit.distance, hit.normal))
        });
        match (cubes, triangles) {
            (Some((a, normal)), Some((b, other))) => {
                assert!((a - b).abs() < 1e-3, "{origin} {direction}: {a} {b}");
                // Of two faces met at an edge either will do.
                let alike = normal.dot(other) > 0.999;
                assert!(alike || (a - b).abs() < 1e-5, "{origin} {direction}");
                true
            }
            (None, None) => false,
            _ => panic!("{origin} {direction}: {cubes:?} {triangles:?}"),
        }
    }

    #[test]
    fn faces_are_met_where_their_triangles_are() {
        let faces = faces();
        let turn = Quat::from_euler(EulerRot::YXZ, 0.7, -0.4, 1.1);
        for (scale, turn) in [
            (Vec3::ONE, Quat::IDENTITY),
            (Vec3::splat(1.3), turn),
            (Vec3::new(-1.0, 0.7, 2.0), turn),
        ] {
            let at = Vec3::new(9.0, -4.0, 2.0);
            let model = Mat4::from_scale_rotation_translation(scale, turn, at);
            let scenes = both(&faces, model);
            assert_eq!(scenes[0].triangles(), scenes[1].triangles());
            let [a, b] = scenes.each_ref().map(|scene| scene.bounds().expect("one"));
            assert!((a[0] - b[0]).abs().max_element() < 1e-4);
            assert!((a[1] - b[1]).abs().max_element() < 1e-4);
            let mut met = 0;
            for (index, direction) in fibonacci(6000).into_iter().enumerate() {
                let cell = Vec3::new(
                    (index * 7 % 53) as f32 - 2.37,
                    (index * 5 % 41) as f32 - 3.59,
                    (index * 3 % 47) as f32 - 5.44,
                );
                let at = (cell + Vec3::from_array(SHAPE.base.map(|at| at as f32))) * 0.25;
                let origin = model.transform_point3(at);
                for limit in [100.0, 1.7] {
                    met += usize::from(assert_met_alike(&scenes, origin, direction, limit));
                }
            }
            assert!(met > 2500, "{met}");
        }
    }

    /// A probe often stands where cells meet, and looks for walls along the
    /// axes: it sees those of the cells after the planes it is on.
    #[test]
    fn a_ray_along_a_plane_between_cells_is_in_those_after_it() {
        let faces = faces();
        let [cubes, triangles] = both(&faces, Mat4::IDENTITY);
        let mut met = 0;
        for at in 0..56 * 36 * 48 {
            let cell = Vec3::new(
                (at % 56) as f32,
                (at / 56 % 36) as f32,
                (at / 56 / 36) as f32,
            );
            let origin = (cell + Vec3::from_array(SHAPE.base.map(|at| at as f32))) * 0.25;
            for axis in Vec3::AXES {
                for direction in [axis, -axis] {
                    let after = origin + (Vec3::ONE - axis) * 0.01;
                    let hits = [(&cubes, origin), (&triangles, after)].map(|(scene, from)| {
                        let hit = scene.trace(from, direction, 4.0, false);
                        hit.map(|hit| (hit.distance, hit.normal))
                    });
                    assert_eq!(hits[0], hits[1], "{origin} {direction}");
                    met += usize::from(hits[0].is_some());
                }
            }
        }
        assert!(met > 50_000, "{met}");
    }
}
