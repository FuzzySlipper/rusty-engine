//! Where the smooth ground goes on level from one part to the next.
//!
//! A chunk's reconstructed surface collides in parts, each a mesh that knows
//! nothing of the ones around it. A voxel body that lies on level ground is
//! held by its corners, which is all the solver then looks for (#12312), but
//! at the end of a part the ground may as well stop or bend. [`SmoothGround`]
//! tells where it does neither.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use core_space::ChunkCoord;
use parry3d_f64::bounding_volume::{Aabb, BoundingVolume};
use parry3d_f64::math::{Pose, Real, Vector};
use parry3d_f64::partitioning::Bvh;
use parry3d_f64::query::details::NormalConstraints;
use parry3d_f64::shape::{CompositeShape, Shape, TriMesh, Triangle, TrianglePseudoNormals};

use crate::seams::address;
use crate::CollisionProjection;

/// How far the ground may turn, in radians, or step, in metres, and still go on
/// level. As far past an edge is looked for what goes on there.
const LEVEL: Real = 1.0e-4;

/// How far apart, in voxels, an edge is looked past: no gap in a surface made
/// of voxels is smaller.
const APART: Real = 1.0;

/// The parts of every chunk's reconstructed surface in the solver's scene.
#[derive(Default)]
pub(crate) struct SmoothGround {
    chunks: HashMap<ChunkCoord, Vec<Part>>,
    /// The chunk of each part and its place there, by where the part is in
    /// memory.
    places: HashMap<usize, (ChunkCoord, usize)>,
    voxel: Real,
}

struct Part {
    shape: Arc<TriMesh>,
    /// For each triangle, whether the ground goes on level all around it, from
    /// when a body first comes to the part.
    level: OnceLock<Box<[bool]>>,
}

impl SmoothGround {
    /// Follow `projection`, whose chunks differ from the last one's in
    /// `changed`.
    pub fn follow(&mut self, projection: &CollisionProjection, changed: &[ChunkCoord]) {
        self.voxel = projection.grid.voxel_size();
        for chunk in changed {
            let old = self.chunks.remove(chunk);
            let new = projection.chunks.get(chunk).map(|chunk| chunk.surfaces());
            let new = new.filter(|parts| !parts.is_empty());
            if old.is_none() && new.is_none() {
                continue;
            }
            for part in old.iter().flatten() {
                self.places.remove(&address(&*part.shape));
            }
            for near in around(*chunk) {
                for part in self.chunks.get_mut(&near).into_iter().flatten() {
                    part.level.take();
                }
            }
            let Some(new) = new else { continue };
            let parts = new.iter().map(|part| Part {
                shape: part.shape.clone(),
                level: OnceLock::new(),
            });
            let parts: Vec<_> = parts.collect();
            for (place, part) in parts.iter().enumerate() {
                self.places.insert(address(&*part.shape), (*chunk, place));
            }
            self.chunks.insert(*chunk, parts);
        }
    }

    /// `shape` as part of the ground, if it is one.
    pub fn part<'a>(&'a self, shape: &'a dyn Shape) -> Option<GroundPart<'a>> {
        let shape = shape.as_trimesh()?;
        let (chunk, place) = self.places.get(&address(shape))?;
        let part = &self.chunks[chunk][*place];
        let level = part.level.get_or_init(|| self.level(*chunk, shape));
        Some(GroundPart { shape, level })
    }

    fn level(&self, chunk: ChunkCoord, shape: &TriMesh) -> Box<[bool]> {
        let bounds = shape.local_aabb().loosened(self.voxel);
        let near: Vec<&TriMesh> = around(chunk)
            .filter_map(|chunk| self.chunks.get(&chunk))
            .flatten()
            .map(|part| &*part.shape)
            .filter(|part| !std::ptr::eq(*part, shape) && part.local_aabb().intersects(&bounds))
            .collect();
        let count = shape.indices().len() as u32;
        let level = (0..count).map(|triangle| {
            let normals = shape.triangle_normal_constraints(triangle);
            normals.is_some_and(|normals| {
                let bends = |edge: &Vector| edge.cross(normals.face).length() >= LEVEL;
                !normals.edges.iter().any(bends)
                    && self.goes_on(&near, &shape.triangle(triangle), &normals)
            })
        });
        level.collect()
    }

    /// Whether some triangle of `near`, the parts around, goes on level past every edge of this one
    /// that none in its own part does.
    fn goes_on(
        &self,
        near: &[&TriMesh],
        triangle: &Triangle,
        normals: &TrianglePseudoNormals,
    ) -> bool {
        let normal = normals.face;
        let [a, b, c] = [triangle.a, triangle.b, triangle.c];
        let edges = [(a, b), (b, c), (c, a)].into_iter().zip(normals.level);
        let mut open = edges.filter(|(_, level)| !level);
        open.all(|((from, to), _)| {
            let along = to - from;
            let past = along.cross(normal).normalize_or_zero() * LEVEL;
            let count = (along.length() / (APART * self.voxel)).ceil().max(1.0);
            (0..count as u32).all(|at| {
                let point = from + along * ((Real::from(at) + 0.5) / count) + past;
                (near
                    .iter()
                    .filter(|part| part.local_aabb().contains_local_point(point)))
                .any(|part| holds(part, point, normal))
            })
        })
    }
}

/// Whether a triangle of `part` has `point` on it and faces along `normal`.
fn holds(part: &TriMesh, point: Vector, normal: Vector) -> bool {
    let around = Aabb::new(point, point).loosened(LEVEL);
    let mut leaves = part.bvh().intersect_aabb(&around);
    leaves.any(|leaf| {
        let triangle = part.triangle(leaf);
        let [a, b, c] = [triangle.a, triangle.b, triangle.c];
        triangle.normal().is_some_and(|own| {
            own.dot(normal) > 0.0
                && own.cross(normal).length() < LEVEL
                && (point - a).dot(own).abs() < LEVEL
                && [(a, b), (b, c), (c, a)]
                    .into_iter()
                    .all(|(from, to)| own.cross(to - from).dot(point - from) >= 0.0)
        })
    })
}

/// A chunk and the 26 around it.
fn around(chunk: ChunkCoord) -> impl Iterator<Item = ChunkCoord> {
    (0..27).map(move |at| {
        ChunkCoord::new(
            chunk.x + at % 3 - 1,
            chunk.y + at / 3 % 3 - 1,
            chunk.z + at / 9 - 1,
        )
    })
}

/// A part of the ground whose triangles know what is past its end.
pub(crate) struct GroundPart<'a> {
    shape: &'a TriMesh,
    level: &'a [bool],
}

impl CompositeShape for GroundPart<'_> {
    fn map_part_at(
        &self,
        triangle: u32,
        f: &mut dyn FnMut(Option<&Pose>, &dyn Shape, Option<&dyn NormalConstraints>),
    ) {
        let mut normals = self.shape.triangle_normal_constraints(triangle);
        if let Some(normals) = &mut normals {
            normals.level = [self.level[triangle as usize]; 3];
        }
        let normals = normals.as_ref().map(|normals| normals as _);
        f(None, &self.shape.triangle(triangle), normals);
    }

    fn bvh(&self) -> &Bvh {
        self.shape.bvh()
    }

    fn triangle_at(&self, triangle: u32) -> Option<Triangle> {
        Some(self.shape.triangle(triangle))
    }

    fn is_level(&self, triangle: u32) -> bool {
        self.level[triangle as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChunkSurfaceCollider, ChunkSurfaceParts, VoxelBox, VoxelWorld};
    use core_space::{ChunkDims, GridId, VoxelCoord, VoxelGridSpec};

    const EDGE: u32 = 4;

    /// The ground over the chunk at `x`, on a level but for what `up` adds as
    /// far as a place is past the chunk's near side.
    fn lay(projection: &mut CollisionProjection, x: i64, up: impl Fn(f64) -> f64) {
        let coord = ChunkCoord::new(x, 0, 0);
        let at = |ix: u32, iz: u32| {
            let past = f64::from(ix);
            let near = x as f64 * f64::from(EDGE);
            [near + past, 1.0 + up(past), f64::from(iz)]
        };
        let places = (0..=EDGE).flat_map(|ix| (0..=EDGE).map(move |iz| at(ix, iz)));
        let place = |ix: u32, iz: u32| ix * (EDGE + 1) + iz;
        let triangles = (0..EDGE).flat_map(|ix| {
            (0..EDGE).flat_map(move |iz| {
                let [a, b] = [place(ix, iz), place(ix, iz + 1)];
                let [c, d] = [place(ix + 1, iz), place(ix + 1, iz + 1)];
                [[a, b, c], [b, d, c]]
            })
        });
        let triangles: Vec<_> = triangles.collect();
        let cell = VoxelCoord::new(0, 0, 0);
        let surface = ChunkSurfaceCollider {
            positions: places.collect(),
            owners: vec![
                VoxelBox {
                    min: cell,
                    max: cell
                };
                triangles.len()
            ],
            triangles,
        };
        let key = projection.version + 1;
        projection.version = key;
        let parts = projection.prepare_chunk_parts(coord, &[], key, |_| {
            ChunkSurfaceParts::Whole(vec![(0, surface)])
        });
        projection.install_chunk_parts(coord, parts);
    }

    /// Which rows of the chunk at 0 go on level all round, by how far along
    /// they are: of the triangles that do not come to the sides, whose ground
    /// ends there.
    fn rows(ground: &SmoothGround, projection: &CollisionProjection) -> Vec<bool> {
        let shape = &projection.chunks[&ChunkCoord::new(0, 0, 0)].surfaces()[0].shape;
        let part = ground.part(&**shape).expect("it is a part of the ground");
        let row = |ix: u32| {
            let inner = (1..EDGE - 1).flat_map(move |iz| [0, 1].map(|half| (iz, half)));
            let mut inner =
                inner.map(|(iz, half)| part.level[((ix * EDGE + iz) * 2 + half) as usize]);
            inner.all(|level| level)
        };
        (0..EDGE).map(row).collect()
    }

    /// A corner is all that holds a body on level ground, so what is called
    /// level must go on past the end of a part, and be asked again when the
    /// next one changes (#12312).
    #[test]
    fn ground_goes_on_level_into_the_next_chunk_until_that_changes() {
        let grid =
            VoxelGridSpec::new(GridId::new(0), 1.0, ChunkDims::cubic(EDGE).unwrap()).unwrap();
        let mut projection = CollisionProjection::build(&VoxelWorld::new(grid));
        let mut ground = SmoothGround::default();
        let next = ChunkCoord::new(1, 0, 0);
        let here = ChunkCoord::new(0, 0, 0);
        lay(&mut projection, 0, |_| 0.0);
        lay(&mut projection, -1, |_| 0.0);
        ground.follow(&projection, &[here, ChunkCoord::new(-1, 0, 0)]);
        assert_eq!(rows(&ground, &projection), [true, true, true, false]);

        lay(&mut projection, 1, |_| 0.0);
        ground.follow(&projection, &[next]);
        assert_eq!(rows(&ground, &projection), [true; 4]);

        for (what, up) in [
            ("bends", (|past| past * 0.1) as fn(f64) -> f64),
            ("is a step down", |_| -0.01),
        ] {
            lay(&mut projection, 1, up);
            ground.follow(&projection, &[next]);
            let rows = rows(&ground, &projection);
            assert_eq!(rows, [true, true, true, false], "the next chunk {what}");
        }

        projection.remove_chunk(next);
        ground.follow(&projection, &[next]);
        assert_eq!(rows(&ground, &projection), [true, true, true, false]);
    }
}
