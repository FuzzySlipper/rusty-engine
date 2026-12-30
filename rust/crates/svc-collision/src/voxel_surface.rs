//! Voxel bodies that collide as the surface they are drawn with.
//!
//! Such a body's cells still say what it weighs, how it floats and what an edit
//! takes. What it touches, and what a ray meets, is its surface, which its
//! caller meshes as it draws it and gives by blocks of
//! [`VOXEL_BODY_BLOCK`] cells: only the blocks an edit reached are given again.
//!
//! A block collides as the convex hull of its part of the surface and of the
//! cells in it, so the body rests where it is drawn to within the dents of a
//! block, and other bodies do not reach into a dent smaller than one; what that
//! means for the hole it came from is in [`nested`](crate::nested). A ray meets
//! the surface itself.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use core_space::LocalVoxelCoord;
use parry3d_f64::bounding_volume::Aabb;
use parry3d_f64::math::IVector;
use parry3d_f64::query::{Ray, RayCast};
use parry3d_f64::shape::{TriMesh, Voxels};
use rapier3d_f64::prelude::{Pose, SharedShape, Vector};

use crate::voxel_body::key;
use crate::{DynamicsBodyId, DynamicsError, DynamicsSolver};

/// Minimum cells along the edge of the blocks a body's surface is given by.
pub const VOXEL_BODY_BLOCK: u32 = 8;

/// Target collision-hull block edge in metres for surface voxel bodies, so
/// 3-4 cm bodies do not explode into hundreds of tiny hulls.
const SURFACE_BLOCK_METRES: f64 = 0.5;

/// Cells along the edge of a surface body's blocks, scaled to stay near
/// `0.5 m` (8 cells at 6.25 cm+, 12 at 4 cm, 16 at 3.125 cm).
pub fn voxel_body_block(cell_size: f64) -> u32 {
    if !cell_size.is_finite() || cell_size <= 0.0 {
        return VOXEL_BODY_BLOCK;
    }
    let scaled = (SURFACE_BLOCK_METRES / cell_size).round() as u32;
    ((scaled + 2) / 4 * 4).max(VOXEL_BODY_BLOCK)
}

/// One block of a body's surface, in metres in the body's frame.
pub struct VoxelBodyBlock {
    block: [u32; 3],
    part: Option<Part>,
}

impl VoxelBodyBlock {
    /// `positions` and `indices` are the surface of the solid cells in `block`,
    /// and `inside` the middles of those cells, or of enough of them to span
    /// them. A block without any is empty.
    pub fn new(
        block: [u32; 3],
        positions: &[f32],
        indices: &[u32],
        inside: impl IntoIterator<Item = [f64; 3]>,
    ) -> Self {
        let surface: Vec<Vector> = positions
            .as_chunks()
            .0
            .iter()
            .map(|at: &[f32; 3]| Vector::from(at.map(f64::from)))
            .collect();
        let points: Vec<_> = (surface.iter().copied())
            .chain(inside.into_iter().map(Vector::from))
            .collect();
        // Cells within a body may lie in one plane; what is around them holds.
        let hull = SharedShape::convex_hull(&points);
        let triangles = indices.as_chunks().0.iter().copied();
        let aabb = (!surface.is_empty()).then(|| {
            let (mut min, mut max) = (surface[0], surface[0]);
            for &pt in &surface[1..] {
                min = min.min(pt);
                max = max.max(pt);
            }
            Aabb::new(min, max)
        });
        let part = (!points.is_empty()).then(|| Part {
            hull,
            aabb,
            surface,
            triangles: triangles.collect(),
            for_rays: OnceLock::new(),
        });
        Self { block, part }
    }
}

struct Part {
    hull: Option<SharedShape>,
    /// Precomputed from `surface` so missed blocks never build `for_rays`.
    aabb: Option<Aabb>,
    surface: Vec<Vector>,
    triangles: Vec<[u32; 3]>,
    /// Built when a ray first enters `aabb`.
    for_rays: OnceLock<Option<TriMesh>>,
}

impl Part {
    fn for_rays(&self) -> Option<&TriMesh> {
        let build = || TriMesh::new(self.surface.clone(), self.triangles.clone()).ok();
        self.for_rays.get_or_init(build).as_ref()
    }
}

/// What a body with a surface keeps beside its collider.
pub(crate) struct BodySurface {
    /// Its cells, which nothing collides with.
    pub cells: Voxels,
    parts: BTreeMap<[u32; 3], Part>,
}

/// Where a ray meets a surface, in the body's frame.
pub(crate) struct SurfaceHit {
    pub distance: f64,
    /// Zero when the ray starts inside.
    pub normal: Vector,
    pub cell: LocalVoxelCoord,
}

impl BodySurface {
    /// Take away a cell that an edit took.
    pub fn clear(&mut self, cell: LocalVoxelCoord) {
        self.cells.set_voxel(key(cell), false);
    }

    fn shape(&self) -> Option<SharedShape> {
        let hulls = self.parts.values().filter_map(|part| part.hull.clone());
        let hulls: Vec<_> = hulls.map(|hull| (Pose::IDENTITY, hull)).collect();
        (!hulls.is_empty()).then(|| SharedShape::compound(hulls))
    }

    pub fn cast_ray(&self, ray: &Ray, distance: f64) -> Option<SurfaceHit> {
        let (mut reach, mut nearest) = (distance, None);
        for part in self.parts.values() {
            let Some(aabb) = part.aabb else {
                continue;
            };
            if !aabb.intersects_local_ray(ray, reach) {
                continue;
            }
            let Some(mesh) = part.for_rays() else {
                continue;
            };
            if let Some(hit) = mesh.cast_local_ray_and_get_normal(ray, reach, false) {
                reach = hit.time_of_impact;
                let triangle = mesh.triangle(hit.subshape % mesh.indices().len() as u32);
                nearest = triangle.normal();
            }
        }
        let out = nearest?;
        let leaving = out.dot(ray.dir) > 0.0;
        let (distance, normal) = if leaving {
            (0.0, Vector::ZERO)
        } else {
            (reach, out)
        };
        Some(SurfaceHit {
            distance,
            normal,
            cell: self.cell_under(ray.point_at(distance), normal)?,
        })
    }

    /// The solid cell whose surface `point` is on, `out` of it.
    fn cell_under(&self, point: Vector, out: Vector) -> Option<LocalVoxelCoord> {
        let size = self.cells.voxel_size();
        let inward = point - out * size.x * 0.5;
        let at = self.cells.voxel_at_point(inward);
        let near = |span: i64| {
            let cells = self
                .cells
                .voxels_in_range(at - IVector::splat(span), at + IVector::splat(span + 1));
            let solid = cells.filter(|voxel| !voxel.state.is_empty());
            solid.min_by(|a, b| {
                let far = |center: Vector| (center - inward).length_squared();
                far(a.center).total_cmp(&far(b.center))
            })
        };
        let cell = near(1).or_else(|| near(2))?.grid_coords;
        Some(LocalVoxelCoord::new(
            cell.x as u32,
            cell.y as u32,
            cell.z as u32,
        ))
    }
}

impl DynamicsSolver {
    /// Have a voxel body collide as its surface, or as the surface an edit left
    /// it: `blocks` replace the ones it has, and all of a body's are given the
    /// first time. Follows [`insert_voxel_body`](Self::insert_voxel_body), and
    /// [`edit_voxel_body`](Self::edit_voxel_body) for the body and for each
    /// piece, before the next step.
    pub fn set_voxel_body_surface(
        &mut self,
        id: DynamicsBodyId,
        blocks: impl IntoIterator<Item = VoxelBodyBlock>,
    ) -> Result<(), DynamicsError> {
        let handle = self.handle(id)?;
        let body = (self.voxels.get_mut(&id)).ok_or(DynamicsError::InvalidBody { body: id })?;
        self.still.change(handle);
        let rigid = &mut self.world.bodies[handle];
        let collider = &mut self.world.colliders[rigid.colliders()[0]];
        let new = body.surface.is_none();
        let surface = body.surface.get_or_insert_with(|| BodySurface {
            cells: (collider.shape().as_voxels())
                .expect("a voxel body's collider is its voxels")
                .clone(),
            parts: BTreeMap::new(),
        });
        if new {
            self.surface_body_count += 1;
        }
        for VoxelBodyBlock { block, part } in blocks {
            match part {
                Some(part) => surface.parts.insert(block, part),
                None => surface.parts.remove(&block),
            };
        }
        if let Some(shape) = surface.shape() {
            let hulls = surface.parts.iter().filter(|(_, part)| part.hull.is_some());
            let mut nested = self.nested.write().expect("the nested bodies");
            if new {
                nested.insert(handle, body.cell_size);
            }
            nested.set_blocks(handle, hulls.map(|(block, _)| *block));
            collider.set_shape(shape);
            collider.set_mass_properties(body.mass_properties());
        }
        // Rapier sweeps hulls, so nothing has to be predicted for them.
        rigid.set_soft_ccd_prediction(0.0);
        self.sync_body_bvh(handle, false);
        Ok(())
    }
}
