use super::contact_manifolds_voxels_voxels::{merge_same_points, SAME_NORMAL};
use crate::bounding_volume::{Aabb, BoundingVolume};
use crate::math::{IVector, IVectorExt, Pose, Real, Vector};
use crate::query::details::{
    CanonicalVoxelShape, NormalConstraints, VoxelsShapeContactManifoldsWorkspace,
};
use crate::query::{
    ContactManifold, ContactManifoldsWorkspace, PersistentQueryDispatcher, TrackedContact,
    TypedWorkspaceData, WorkspaceData,
};
use crate::shape::{
    AxisMask, CompositeShape, Cuboid, Shape, SupportMap, Triangle, VoxelData, VoxelType, Voxels,
};
use crate::utils::hashset::HashSet;
use crate::utils::PoseOpt;
use alloc::{boxed::Box, vec::Vec};

impl WorkspaceData for VoxelsShapeContactManifoldsWorkspace<3> {
    fn as_typed_workspace_data(&self) -> TypedWorkspaceData<'_> {
        TypedWorkspaceData::VoxelsCompositeShapeContactManifoldsWorkspace(self)
    }

    fn clone_dyn(&self) -> Box<dyn WorkspaceData> {
        Box::new(self.clone())
    }
}

/// Computes the contact manifold between voxels and a composite shape, both represented as a `Shape` trait-object.
pub fn contact_manifolds_voxels_composite_shape_shapes<ManifoldData, ContactData>(
    dispatcher: &dyn PersistentQueryDispatcher<ManifoldData, ContactData>,
    pos12: &Pose,
    shape1: &dyn Shape,
    shape2: &dyn Shape,
    prediction: Real,
    manifolds: &mut Vec<ContactManifold<ManifoldData, ContactData>>,
    workspace: &mut Option<ContactManifoldsWorkspace>,
) where
    ManifoldData: Default + Clone,
    ContactData: Default + Copy,
{
    if let (Some(voxels1), Some(shape2)) = (shape1.as_voxels(), shape2.as_composite_shape()) {
        contact_manifolds_voxels_composite_shape(
            dispatcher, pos12, voxels1, shape2, prediction, manifolds, workspace, false,
        );
    } else if let (Some(shape1), Some(voxels2)) = (shape1.as_composite_shape(), shape2.as_voxels())
    {
        contact_manifolds_voxels_composite_shape(
            dispatcher,
            &pos12.inverse(),
            voxels2,
            shape1,
            prediction,
            manifolds,
            workspace,
            true,
        );
    }
}

/// Computes the contact manifold between voxels and a composite shape.
pub fn contact_manifolds_voxels_composite_shape<ManifoldData, ContactData>(
    dispatcher: &dyn PersistentQueryDispatcher<ManifoldData, ContactData>,
    pos12: &Pose,
    voxels1: &Voxels,
    shape2: &dyn CompositeShape,
    prediction: Real,
    manifolds: &mut Vec<ContactManifold<ManifoldData, ContactData>>,
    workspace: &mut Option<ContactManifoldsWorkspace>,
    flipped: bool,
) where
    ManifoldData: Default + Clone,
    ContactData: Default + Copy,
{
    // Not used, but it is how Rapier knows that the manifolds are made anew each time.
    VoxelsShapeContactManifoldsWorkspace::<3>::ensure_exists(workspace);
    manifolds.clear();

    // The canonical shapes and parts that have met: several voxels have the same shape.
    let mut met: HashSet<[u32; 3]> = HashSet::default();
    let mut found = ContactManifold::<ManifoldData, ContactData>::new();
    let bvh2 = shape2.bvh();
    let deformable = shape2.is_deformable();

    let radius1 = voxels1.voxel_size() / 2.0;

    let aabb1 = voxels1.local_aabb();
    let aabb2_1 = shape2
        .bvh()
        .root_aabb()
        .transform_by(pos12)
        .loosened(prediction);
    let domain2_1 = Aabb {
        mins: aabb2_1.mins - radius1 * 10.0,
        maxs: aabb2_1.maxs + radius1 * 10.0,
    };

    if let Some(intersection_aabb1) = aabb1.intersection(&aabb2_1) {
        // Only the chunks of voxels that some part of `shape2` is near. The far end of a face that
        // slaps down counts as near before `prediction` reaches it.
        let near_by = prediction + voxels1.voxel_size().max_element() * NEAR_VOXELS;
        let [mins, maxs] = voxels1.voxel_range_intersecting_local_aabb(&intersection_aabb1);
        let pos21 = pos12.inverse();
        let near = voxels1
            .chunk_bvh()
            .leaves(|node| node.aabb().intersects(&intersection_aabb1))
            .map(|chunk_id| voxels1.chunk_ref(chunk_id))
            .filter(|chunk| {
                let chunk_aabb = chunk.local_aabb().transform_by(&pos21);
                bvh2.intersect_aabb(&chunk_aabb.loosened(near_by))
                    .next()
                    .is_some()
            });
        for vox1 in near.flat_map(|chunk| chunk.voxels_in_range(mins, maxs)) {
            let vox_type1 = vox1.state.voxel_type();

            // TODO: would be nice to have a strategy to handle interior voxels for depenetration.
            if vox_type1 == VoxelType::Empty || vox_type1 == VoxelType::Interior {
                continue;
            }

            let canon1 = CanonicalVoxelShape::from_voxel(voxels1, &vox1);
            let (canonical_center1, canonical_shape1) = canon1.cuboid(voxels1, &vox1, domain2_1);
            let canonical_pose12 = Pose::from_translation(-canonical_center1) * pos12;

            // Only contact points in the voxel itself are kept, so only parts near it are looked at:
            // its canonical shape can be as long as all the voxels are, and reach every part there
            // is. A point is as far from its part as the gap or the overlap between them, so this
            // finds every gap within `prediction` and every overlap up to half a voxel. A deeper
            // one is found too unless its part is beside all the voxels the point can be in.
            let held1 = radius1 + point_slack(radius1);
            let reach = prediction.max(radius1.min_element());
            let around1 = Aabb::from_half_extents(vox1.center, held1).loosened(reach);
            let voxel_2 = TurnedBox::new(&pos21, vox1.center, held1);

            let mut meet = |leaf2: u32,
                            part_pos2: Option<&Pose>,
                            part_shape2: &dyn Shape,
                            normals2: Option<&dyn NormalConstraints>| {
                let triangle2 = part_shape2.as_triangle();
                // The bounds of a long triangle that leans hold much that is nowhere near it.
                if let (None, Some(triangle)) = (part_pos2, triangle2) {
                    if !voxel_2.is_near(triangle, prediction, reach) {
                        return;
                    }
                }
                let [low, high] = canon1.workspace_key;
                if !met.insert([low, high, leaf2]) {
                    return;
                }

                let relative_pos12 = part_pos2.prepend_to(&canonical_pose12);
                found.clear();
                let _ = if flipped {
                    dispatcher.contact_manifold_convex_convex(
                        &relative_pos12.inverse(),
                        part_shape2,
                        &canonical_shape1,
                        normals2,
                        None,
                        prediction,
                        &mut found,
                    )
                } else {
                    dispatcher.contact_manifold_convex_convex(
                        &relative_pos12,
                        &canonical_shape1,
                        part_shape2,
                        None,
                        normals2,
                        prediction,
                        &mut found,
                    )
                };
                if found.points.is_empty() {
                    return;
                }

                /*
                 * Filter-out points that don’t belong to a voxel of this canonical shape.
                 */
                let penetration_dir1 = if flipped {
                    found.local_n2
                } else {
                    found.local_n1
                };
                // How far a voxel is in the part along the opposite normal.
                let other_way = |center: Vector| {
                    let sp1 = Cuboid::new(radius1).local_support_point(-penetration_dir1);
                    let sp2 = part_shape2
                        .as_support_map()
                        .expect("Unsupported collision pair.")
                        .support_point(&relative_pos12, penetration_dir1);
                    (sp2 + canonical_center1 - sp1 - center).dot(-penetration_dir1)
                };
                // A surface has no thickness to tell which way is out, but its front does.
                let out_of_front = triangle2.is_some_and(|triangle| {
                    triangle.normal().is_some_and(|front| {
                        let front1 = relative_pos12.rotation * front;
                        front1.dot(penetration_dir1) < -FRONT
                    })
                });
                // From here on the points of the voxels are in the frame of all of them.
                for pt in &mut found.points {
                    *(if flipped {
                        &mut pt.local_p2
                    } else {
                        &mut pt.local_p1
                    }) += canonical_center1;
                }
                let own = |pt: &TrackedContact<ContactData>| {
                    if flipped {
                        pt.local_p2
                    } else {
                        pt.local_p1
                    }
                };
                let count = found.points.len() as Real;
                let middle = found.points.iter().map(own).sum::<Vector>() / count;
                found.points.retain(|pt| {
                    let point = own(pt);
                    voxels_at(voxels1, &vox1, point).any(|center| {
                        // If this is a penetration, double-check that we are not hitting the
                        // interior of the infinitely expanded canonical shape by checking if
                        // the opposite normal had led to a better vector.
                        pt.dist >= 0.0 || out_of_front || other_way(center) < pt.dist
                    }) && meets_voxels(voxels1, point, middle, penetration_dir1, pt.dist)
                });
                if found.points.is_empty() {
                    return;
                }

                // Triangles are small beside what they are parts of: those that face the same way
                // share a manifold, which Rapier would merge them into. A soft surface is solved
                // by its triangles, and of a box it matters which side is touched where.
                let same = (triangle2.is_some() && part_pos2.is_none() && !deformable)
                    .then(|| {
                        manifolds.iter().position(|manifold| {
                            manifold.local_n1.dot(found.local_n1) > SAME_NORMAL
                        })
                    })
                    .flatten();
                if let Some(same) = same {
                    manifolds[same].points.append(&mut found.points);
                    return;
                }
                let vox_id = vox1.linear_id.flat_id() as u32;
                let (id1, id2) = if flipped {
                    (leaf2, vox_id)
                } else {
                    (vox_id, leaf2)
                };
                let mut manifold = ContactManifold::with_data(id1, id2, ManifoldData::default());
                manifold.local_n1 = found.local_n1;
                manifold.local_n2 = found.local_n2;
                manifold.points.append(&mut found.points);
                if flipped {
                    manifold.set_subshape_pos1(part_pos2.copied());
                } else {
                    manifold.set_subshape_pos2(part_pos2.copied());
                }
                manifolds.push(manifold);
            };
            for leaf2 in bvh2.intersect_aabb(&around1.transform_by(&pos21)) {
                shape2.map_part_at(leaf2, &mut |part_pos2, part_shape2, normals2| {
                    meet(leaf2, part_pos2, part_shape2, normals2);
                });
            }
        }
    }

    let mut order = Vec::new();
    for manifold in manifolds.iter_mut() {
        merge_same_points(manifold, &mut order);
    }
    // With one manifold, Rapier would not carry its impulses over by where they are.
    if manifolds.len() == 1 {
        manifolds.push(ContactManifold::new());
    }
}

/// The centers of the voxels `point` is in, up to [`point_slack`], out of those with the canonical
/// shape of `voxel`: they have the same free faces, and are beside it only where it has neighbors
/// both ways.
fn voxels_at<'a>(
    voxels: &'a Voxels,
    voxel: &VoxelData,
    point: Vector,
) -> impl Iterator<Item = Vector> + 'a {
    let radius = voxels.voxel_size() / 2.0;
    let held = radius + point_slack(radius);
    let mut mins = voxels.voxel_at_point(point - (held - radius));
    let mut maxs = voxels.voxel_at_point(point + (held - radius));
    let sides = [
        AxisMask::X_POS | AxisMask::X_NEG,
        AxisMask::Y_POS | AxisMask::Y_NEG,
        AxisMask::Z_POS | AxisMask::Z_NEG,
    ];
    let free = voxel.state.free_faces();
    for (axis, sides) in sides.into_iter().enumerate() {
        if free.intersects(sides) {
            let own = voxel.grid_coords.ivget(axis);
            mins.ivset(axis, own);
            maxs.ivset(axis, own);
        }
    }
    (mins.z..=maxs.z)
        .flat_map(move |z| (mins.y..=maxs.y).map(move |y| (y, z)))
        .flat_map(move |(y, z)| (mins.x..=maxs.x).map(move |x| IVector::new(x, y, z)))
        .filter(move |key| {
            voxels
                .voxel_state(*key)
                .is_some_and(|state| !state.is_empty() && state.free_faces() == free)
        })
        .map(|key| voxels.voxel_center(key))
        .filter(move |center| (point - *center).abs().cmple(held).all())
}

/// Whether two shapes that overlap by `-dist` at `point` do so where there are voxels.
///
/// The box a voxel is tested as reaches on past its neighbors, and so over what is empty beyond
/// their corners. What sits in there touches the voxel along an edge at most, yet it is as deep in
/// the box as it is long. The two faces meet around `middle`: going there from the point by as much
/// as they overlap, there is a voxel under a contact, and none under such a corner.
pub(super) fn meets_voxels(
    voxels: &Voxels,
    point: Vector,
    middle: Vector,
    normal: Vector,
    dist: Real,
) -> bool {
    let step = (-dist).min(voxels.voxel_size().min_element() * 0.5);
    if step < NO_OVERLAP {
        return true;
    }
    let inside = Vector::splat(step);
    let probe = point + (middle - point).clamp(-inside, inside) - normal * (step * 0.5);
    let around = inside * 0.25;
    let mins = voxels.voxel_at_point(probe - around);
    let maxs = voxels.voxel_at_point(probe + around);
    (mins.z..=maxs.z).any(|z| {
        (mins.y..=maxs.y).any(|y| {
            (mins.x..=maxs.x).any(|x| {
                voxels
                    .voxel_state(IVector::new(x, y, z))
                    .is_some_and(|state| !state.is_empty())
            })
        })
    })
}

/// An overlap this small is no overlap.
const NO_OVERLAP: Real = 1.0e-6;

/// A box in the frame of a shape it is turned to.
struct TurnedBox {
    center: Vector,
    /// From the center to the middle of three of its sides.
    sides: [Vector; 3],
}

impl TurnedBox {
    fn new(pose: &Pose, center: Vector, half: Vector) -> Self {
        Self {
            center: pose * center,
            sides: [
                pose.rotation * Vector::new(half.x, 0.0, 0.0),
                pose.rotation * Vector::new(0.0, half.y, 0.0),
                pose.rotation * Vector::new(0.0, 0.0, half.z),
            ],
        }
    }

    /// Whether `triangle` may have a contact here. In front of it that takes a gap of `prediction`
    /// at most; behind it the box may have sunk in, or got there in one step, by twice `reach`. A
    /// contact goes from one to the other along the normal, or leans, and then ends beside the box
    /// by half of `reach` at most.
    fn is_near(&self, triangle: &Triangle, prediction: Real, reach: Real) -> bool {
        let [a, b, c] = [triangle.a, triangle.b, triangle.c].map(|corner| corner - self.center);
        // How far the box goes along a direction, as long as that is.
        let along = |dir: Vector| {
            let sides = self.sides.map(|side| side.dot(dir).abs());
            sides[0] + sides[1] + sides[2]
        };
        let normal = (b - a).cross(c - a);
        let (size, length) = (along(normal), normal.length());
        let in_front = -a.dot(normal);
        if in_front > size + prediction * length || in_front < -size - 2.0 * reach * length {
            return false;
        }
        let beside = prediction.max(reach * 0.5);
        [(a, b), (b, c), (c, a)].into_iter().all(|(from, to)| {
            let inwards = normal.cross(to - from);
            from.dot(inwards) <= along(inwards) + beside * inwards.length()
        })
    }
}

/// How many voxels away the other shape may be from a chunk that is looked at.
pub(super) const NEAR_VOXELS: Real = 4.0;

/// How far outside a voxel a contact point still belongs to it: a centimetre,
/// or a quarter of a voxel where that is less. The shape a voxel is tested as
/// reaches a voxel past the grid, and a point down there is no contact of it.
pub(super) fn point_slack(radius: Vector) -> Vector {
    Vector::splat(1.0e-2).min(radius * 0.5)
}

/// How far a contact normal leans to a triangle's front, as the cosine between them, for the
/// contact to come out of the front. One along the surface comes out of neither side.
const FRONT: Real = 1.0e-3;
