//! What a Dynamics body collides as: one shape, or several placed in its
//! space (#12294).
//!
//! Each shape of a body made of several is a collider of its own in the
//! solver, all on one rigid body. So each meets voxels, meshes and other
//! bodies as it would alone, and only the ones near something cost anything.
//! They never meet each other.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use parry3d_f64::bounding_volume::BoundingVolume;
use parry3d_f64::query::Ray;
use parry3d_f64::shape::Shape;
use rapier3d_f64::prelude::{Pose, SharedShape, Vector};

use crate::dynamics::{rotation, unit_rotation, vector};

#[derive(Debug, Clone, PartialEq)]
pub enum DynamicsShape {
    Sphere {
        radius: f64,
    },
    Cuboid {
        half_extents: [f64; 3],
    },
    CapsuleY {
        half_height: f64,
        radius: f64,
    },
    /// Flat at both ends.
    CylinderY {
        half_height: f64,
        radius: f64,
    },
    Convex(Arc<DynamicsConvex>),
    Compound(Arc<DynamicsCompound>),
}

/// Several shapes, each at its place in the body's space. Where two overlap,
/// both count: for a mass spread over them, and for the water.
#[derive(Debug, Clone)]
pub struct DynamicsCompound {
    parts: Vec<DynamicsPart>,
    /// The area they show together along each of the body's axes. Measured
    /// when a wind first asks.
    shown: OnceLock<[f64; 3]>,
}

impl PartialEq for DynamicsCompound {
    fn eq(&self, other: &Self) -> bool {
        self.parts == other.parts
    }
}

impl DynamicsCompound {
    pub fn new(parts: Vec<DynamicsPart>) -> Self {
        Self {
            parts,
            shown: OnceLock::new(),
        }
    }

    pub fn parts(&self) -> &[DynamicsPart] {
        &self.parts
    }

    /// By a grid of rays along each axis: what stands behind something else
    /// does not count again.
    pub(crate) fn shown(&self) -> [f64; 3] {
        *self.shown.get_or_init(|| {
            let mut placed = Vec::new();
            for part in &self.parts {
                part.shape.each(part.pose(), &mut |at, shape| {
                    placed.push((at, shape.shared()))
                });
            }
            let bounds = (placed.iter())
                .map(|(at, shape)| shape.compute_aabb(at))
                .reduce(|all, part| all.merged(&part));
            let Some(bounds) = bounds else {
                return [0.0; 3];
            };
            let size = bounds.maxs - bounds.mins;
            std::array::from_fn(|axis| {
                let (across, up) = ((axis + 1) % 3, (axis + 2) % 3);
                let mut direction = Vector::ZERO;
                direction[axis] = 1.0;
                let meets = |sample: usize| {
                    let mut from = bounds.mins;
                    from[across] += size[across] * ((sample % RAYS) as f64 + 0.5) / RAYS as f64;
                    from[up] += size[up] * ((sample / RAYS) as f64 + 0.5) / RAYS as f64;
                    let ray = Ray::new(from, direction);
                    (placed.iter()).any(|(at, shape)| shape.intersects_ray(at, &ray, size[axis]))
                };
                let met = (0..RAYS * RAYS).filter(|&sample| meets(sample)).count();
                size[across] * size[up] * met as f64 / (RAYS * RAYS) as f64
            })
        })
    }
}

/// How many rays measure a body's outline each way.
const RAYS: usize = 48;

/// A shape at its place in a body's space.
#[derive(Debug, Clone, PartialEq)]
pub struct DynamicsPart {
    pub translation: [f64; 3],
    /// Quaternion in x/y/z/w order.
    pub rotation: [f64; 4],
    pub shape: DynamicsShape,
}

impl DynamicsPart {
    pub(crate) fn pose(&self) -> Pose {
        Pose::from_parts(vector(self.translation), rotation(self.rotation))
    }
}

/// The convex hull of some points.
#[derive(Clone)]
pub struct DynamicsConvex {
    shape: SharedShape,
    /// Its edges, each once.
    edges: Vec<[[f64; 3]; 2]>,
    /// It, cut up, for the water.
    pub(crate) tetrahedra: Vec<[Vector; 4]>,
    /// The area it shows along each axis.
    pub(crate) shown: [f64; 3],
}

impl DynamicsConvex {
    /// `None` where the points lie on one line, or one is not finite.
    pub fn of(points: &[[f64; 3]]) -> Option<Self> {
        if !points.iter().flatten().all(|value| value.is_finite()) {
            return None;
        }
        let points: Vec<_> = points.iter().copied().map(vector).collect();
        let shape = SharedShape::convex_hull(&points)?;
        let hull = shape.as_convex_polyhedron()?;
        let corner = |index: u32| hull.points()[index as usize];
        // Those within a face are listed too, but no face has them.
        let edges = (hull.edges_adj_to_face().iter().collect::<BTreeSet<_>>())
            .into_iter()
            .map(|&edge| hull.edges()[edge as usize].vertices)
            .map(|ends| ends.map(|index| corner(index).to_array()))
            .collect();
        let middle = hull.points().iter().sum::<Vector>() / hull.points().len() as f64;
        let (mut tetrahedra, mut shown) = (Vec::new(), [0.0; 3]);
        for face in hull.faces() {
            let from = face.first_vertex_or_edge as usize;
            let around =
                &hull.vertices_adj_to_face()[from..][..face.num_vertices_or_edges as usize];
            for pair in around[1..].windows(2) {
                let [a, b, c] = [around[0], pair[0], pair[1]].map(corner);
                tetrahedra.push([middle, a, b, c]);
                // Both faces across an axis show the same.
                let across = (b - a).cross(c - a).abs() * 0.25;
                shown = std::array::from_fn(|axis| shown[axis] + across[axis]);
            }
        }
        Some(Self {
            shape,
            edges,
            tetrahedra,
            shown,
        })
    }

    pub fn edges(&self) -> &[[[f64; 3]; 2]] {
        &self.edges
    }
}

impl PartialEq for DynamicsConvex {
    fn eq(&self, other: &Self) -> bool {
        self.edges == other.edges
    }
}

impl std::fmt::Debug for DynamicsConvex {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "DynamicsConvex({} edges)", self.edges.len())
    }
}

impl DynamicsShape {
    /// Admits a trusted shape. It refuses a size or place that is not finite,
    /// a rotation of zero and a body made of nothing: the solver would hold a
    /// NaN pose or mass. Otherwise it returns whether a size breaks the
    /// documented rule of being positive, going on with a negative one as its
    /// magnitude and with rotations normalized.
    pub(crate) fn admit(&mut self) -> Result<bool, ()> {
        let sizes: &mut [f64] = match self {
            Self::Sphere { radius } => std::slice::from_mut(radius),
            Self::Cuboid { half_extents } => half_extents,
            Self::CapsuleY {
                half_height,
                radius,
            }
            | Self::CylinderY {
                half_height,
                radius,
            } => {
                let mut perceived = false;
                for size in [half_height, radius] {
                    perceived |= admit_size(size)?;
                }
                return Ok(perceived);
            }
            Self::Convex(_) => return Ok(false),
            Self::Compound(compound) if compound.parts.is_empty() => return Err(()),
            Self::Compound(compound) => {
                let mut perceived = false;
                for part in &mut Arc::make_mut(compound).parts {
                    if !part.translation.iter().all(|value| value.is_finite()) {
                        return Err(());
                    }
                    part.rotation = unit_rotation(part.rotation).ok_or(())?;
                    perceived |= part.shape.admit()?;
                }
                return Ok(perceived);
            }
        };
        let mut perceived = false;
        for size in sizes {
            perceived |= admit_size(size)?;
        }
        Ok(perceived)
    }

    /// Itself, or each shape it is made of, with its place.
    pub(crate) fn each(&self, at: Pose, take: &mut impl FnMut(Pose, &Self)) {
        match self {
            Self::Compound(compound) => {
                for part in &compound.parts {
                    part.shape.each(at * part.pose(), take);
                }
            }
            _ => take(at, self),
        }
    }

    /// Where each shape it is made of is, when the body is at `translation`,
    /// turned by `rotation` (x/y/z/w).
    pub fn placed(
        &self,
        translation: [f64; 3],
        turn: [f64; 4],
        mut take: impl FnMut(&Self, [f64; 3], [f64; 4]),
    ) {
        let at = Pose::from_parts(vector(translation), rotation(turn));
        self.each(at, &mut |at, shape| {
            take(shape, at.translation.to_array(), at.rotation.to_array());
        });
    }

    pub(crate) fn count(&self) -> usize {
        let mut count = 0;
        self.each(Pose::IDENTITY, &mut |_, _| count += 1);
        count
    }

    /// One of [`Self::each`], as the solver has it.
    pub(crate) fn shared(&self) -> SharedShape {
        match self {
            Self::Sphere { radius } => SharedShape::ball(*radius),
            Self::Cuboid {
                half_extents: [x, y, z],
            } => SharedShape::cuboid(*x, *y, *z),
            Self::CapsuleY {
                half_height,
                radius,
            } => SharedShape::capsule_y(*half_height, *radius),
            Self::CylinderY {
                half_height,
                radius,
            } => SharedShape::cylinder(*half_height, *radius),
            Self::Convex(convex) => convex.shape.clone(),
            Self::Compound(_) => unreachable!("each shape of it is taken by itself"),
        }
    }
}

fn admit_size(size: &mut f64) -> Result<bool, ()> {
    if !size.is_finite() {
        return Err(());
    }
    let perceived = *size <= 0.0;
    *size = size.abs();
    Ok(perceived)
}

/// What a round shape rolls on.
pub(crate) fn rolling_radius(shape: &dyn Shape) -> Option<f64> {
    (shape.as_ball().map(|ball| ball.radius))
        .or_else(|| shape.as_capsule().map(|capsule| capsule.radius))
        .or_else(|| shape.as_cylinder().map(|cylinder| cylinder.radius))
}
