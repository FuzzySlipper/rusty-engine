use super::contact_manifolds_voxels_voxels::{
    merge_same_points, open_ways, Reach, VoxelsMotion, SAME_NORMAL,
};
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
    AxisMask, CompositeShape, Cuboid, PackedFeatureId, Shape, SupportMap, Triangle, VoxelData,
    VoxelType, Voxels,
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
            dispatcher, pos12, voxels1, shape2, prediction, None, manifolds, workspace, false,
        );
    } else if let (Some(shape1), Some(voxels2)) = (shape1.as_composite_shape(), shape2.as_voxels())
    {
        contact_manifolds_voxels_composite_shape(
            dispatcher,
            &pos12.inverse(),
            voxels2,
            shape1,
            prediction,
            None,
            manifolds,
            workspace,
            true,
        );
    }
}

/// Computes the contact manifold between voxels and a composite shape.
///
/// With `motion`, which is how `shape2` moves past the voxels, gaps that it does not narrow to
/// `motion.near` are left out.
pub fn contact_manifolds_voxels_composite_shape<ManifoldData, ContactData>(
    dispatcher: &dyn PersistentQueryDispatcher<ManifoldData, ContactData>,
    pos12: &Pose,
    voxels1: &Voxels,
    shape2: &dyn CompositeShape,
    prediction: Real,
    motion: Option<&VoxelsMotion>,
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

    // The far end of a face that slaps down counts as near before `prediction` reaches it.
    let near_by = prediction + voxels1.voxel_size().max_element() * NEAR_VOXELS;
    let around1 = aabb2_1.loosened(near_by);
    if aabb1.intersects(&around1) {
        // Only the chunks of voxels that some part of `shape2` is near.
        let [mins, maxs] = voxels1.voxel_range_intersecting_local_aabb(&aabb2_1);
        let pos21 = pos12.inverse();
        // How deep in a corner still counts as on level ground.
        let sunk = radius1.min_element() * 0.5;
        let reach = prediction.max(radius1.min_element());
        // How far beside the voxels within `half` of `middle` a contact with them can be.
        let ways = |middle: Vector, half: Real| {
            let gaps = Reach::new(prediction, motion, middle);
            let turns = motion.map_or(0.0, |motion| motion.angular.length() * half);
            // What moves in this step came from the other way in the last.
            let ways = gaps.center.abs() + Vector::splat(gaps.radius + turns);
            ways.max(radius1).min(Vector::splat(reach)) + point_slack(radius1)
        };
        // The ways up from level ground near any of them.
        let mut normals = Vec::new();
        // The triangles near each chunk, and the chunks with other parts near them.
        let mut triangles: Vec<FoundTriangle> = Vec::new();
        let mut others = Vec::new();
        for chunk in (voxels1.chunk_bvh()).leaves(|node| node.aabb().intersects(&aabb2_1)) {
            let bounds = voxels1.chunk_ref(chunk).local_aabb();
            let (center, half) = (bounds.center(), bounds.half_extents());
            let ways = ways(center, half.length());
            let around = Aabb::from_half_extents(center, half + ways);
            let whole = TurnedBox::new(&pos21, center, half);
            let first = triangles.len();
            for leaf in bvh2.intersect_aabb(&around.transform_by(&pos21)) {
                let Some(triangle) = shape2.triangle_at(leaf) else {
                    triangles.truncate(first);
                    others.push(chunk);
                    break;
                };
                let level = shape2.is_level(leaf);
                // What lies on a plane lies on its corners.
                if level && whole.is_over(&triangle, sunk) {
                    if let Some(normal) = triangle.normal() {
                        note_normal(&mut normals, normal);
                    }
                    continue;
                }
                let corners = [triangle.a, triangle.b, triangle.c].map(|corner| pos12 * corner);
                let bounds = Aabb::from_points(corners);
                if bounds.intersects(&around) {
                    triangles.push(FoundTriangle {
                        leaf,
                        chunk,
                        level,
                        corners,
                        around: Aabb::new(bounds.mins - ways, bounds.maxs + ways),
                    });
                }
            }
        }
        // What only comes near once the body turns is still level ground.
        if triangles.is_empty() && others.is_empty() && normals.is_empty() {
            let under = aabb1.transform_by(&pos21).loosened(near_by);
            for leaf in bvh2.intersect_aabb(&under) {
                if shape2.is_level(leaf) {
                    shape2.map_part_at(leaf, &mut |_, part, _| {
                        let normal = part.as_triangle().and_then(|triangle| triangle.normal());
                        if let Some(normal) = normal {
                            note_normal(&mut normals, normal);
                        }
                    });
                }
            }
        }

        // Finds the contacts of a voxel's canonical shape with a part near it, of those that are in
        // a voxel of that shape.
        let mut meet = |vox1: &VoxelData,
                        canon1: &CanonicalVoxelShape,
                        leaf2: u32,
                        part_pos2: Option<&Pose>,
                        part_shape2: &dyn Shape,
                        normals2: Option<&dyn NormalConstraints>| {
            let (canonical_center1, canonical_shape1) = canon1.cuboid(voxels1, vox1, domain2_1);
            let canonical_pose12 = Pose::from_translation(-canonical_center1) * pos12;
            let triangle2 = part_shape2.as_triangle();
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

            if let Some(motion) = motion.filter(|_| part_shape2.as_cuboid().is_some()) {
                let may_close = |pt: &TrackedContact<ContactData>| {
                    let (point, normal) = if flipped {
                        (pt.local_p2, found.local_n2)
                    } else {
                        (pt.local_p1, found.local_n1)
                    };
                    pt.dist <= motion.near + motion.aside(point + canonical_center1, normal)
                };
                if !found.points.iter().any(may_close) {
                    return;
                }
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
            found.points.retain_mut(|pt| {
                let point = own(pt);
                let is_own = voxels_at(voxels1, vox1, point).any(|center| {
                    // If this is a penetration, double-check that we are not hitting the
                    // interior of the infinitely expanded canonical shape by checking if
                    // the opposite normal had led to a better vector.
                    pt.dist >= 0.0 || out_of_front || other_way(center) < pt.dist
                });
                if !is_own || goes_on(voxels1, point, middle, penetration_dir1, pt.dist) {
                    return is_own;
                }
                let depth = voxels_under(voxels1, point, penetration_dir1)
                    .map(|center| {
                        let aside = Pose::from_translation(canonical_center1 - center);
                        let voxel = Cuboid::new(radius1);
                        let pos12 = aside * relative_pos12;
                        let hit = dispatcher.contact(&pos12, &voxel, part_shape2, 0.0);
                        hit.ok().flatten().map_or(0.0, |hit| hit.dist)
                    })
                    .fold(0.0, Real::min);
                if depth > -NO_OVERLAP {
                    return false;
                }
                pt.dist = pt.dist.max(depth);
                let part = point + penetration_dir1 * pt.dist - canonical_center1;
                *(if flipped {
                    &mut pt.local_p1
                } else {
                    &mut pt.local_p2
                }) = relative_pos12.inverse_transform_point(part);
                true
            });
            if found.points.is_empty() {
                return;
            }

            // Triangles are small beside what they are parts of: those that face the same way
            // share a manifold, which Rapier would merge them into. A soft surface is solved
            // by its triangles, and of a box it matters which side is touched where.
            let same = (triangle2.is_some() && part_pos2.is_none() && !deformable)
                .then(|| {
                    manifolds
                        .iter()
                        .position(|manifold| manifold.local_n1.dot(found.local_n1) > SAME_NORMAL)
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

        let domain1 = voxels1.domain();
        // Only contact points in the voxel itself are kept, so only parts near it are looked at:
        // its canonical shape can be as long as all the voxels are, and reach every part there
        // is. A point is as far from its part as the gap or the overlap between them, so this
        // finds every gap within `prediction` and every overlap up to half a voxel. A deeper
        // one is found too unless its part is beside all the voxels the point can be in.
        //
        // Several voxels have the same canonical shape, which meets a part once.
        //
        // Triangles are small: the voxels near one are looked up, not the triangles near a voxel.
        // Those that more than one chunk found come together, to meet a shape once.
        if triangles.first().map(|first| first.chunk) != triangles.last().map(|last| last.chunk) {
            triangles.sort_unstable_by_key(|triangle| (triangle.leaf, triangle.chunk));
        }
        let held1 = radius1 + point_slack(radius1);
        let mut meets: Vec<(VoxelData, CanonicalVoxelShape)> = Vec::new();
        for found in triangles.chunk_by(|one, other| one.leaf == other.leaf) {
            meets.clear();
            let leaf2 = found[0].leaf;
            let mut over = false;
            for one in found {
                // Whichever voxel near it is asked of, it moves like this, but for what it turns.
                let far = one.around.half_extents().length();
                let turns = motion.map_or(0.0, |motion| motion.angular.length() * far);
                let mut gaps = Reach::new(prediction, motion, one.around.center());
                gaps.radius += turns;
                let triangle =
                    NearTriangle::new(one, held1, &gaps, reach, sunk + held1.x - radius1.x);
                let low = voxels1.voxel_at_point(one.around.mins).max(mins);
                let high = (voxels1.voxel_at_point(one.around.maxs) + IVector::ONE).min(maxs);
                voxels1.surface_in_chunks(&[one.chunk], low, high, |vox1| {
                    if one.level && triangle.is_below(vox1.center) {
                        over = true;
                        return;
                    }
                    if !triangle.is_near(vox1.center) {
                        return;
                    }
                    let canon1 = CanonicalVoxelShape::in_domain(domain1, &vox1);
                    let key = canon1.workspace_key;
                    if !(meets.iter()).any(|(_, other)| other.workspace_key == key) {
                        meets.push((vox1, canon1));
                    }
                });
            }
            if !meets.is_empty() || over {
                shape2.map_part_at(leaf2, &mut |part_pos2, part_shape2, normals2| {
                    for (vox1, canon1) in &meets {
                        meet(vox1, canon1, leaf2, part_pos2, part_shape2, normals2);
                    }
                    let normal = part_shape2
                        .as_triangle()
                        .and_then(|triangle| triangle.normal());
                    if let Some(normal) = normal.filter(|_| over) {
                        note_normal(&mut normals, normal);
                    }
                });
            }
        }

        // Of parts that are no triangles, which can be large, those near each voxel are looked up.
        let mut met: HashSet<[u32; 3]> = HashSet::default();
        let near = (others.iter())
            .flat_map(|chunk| voxels1.chunk_ref(*chunk).voxels_in_range(mins, maxs))
            .filter(|vox1| vox1.state.voxel_type() != VoxelType::Interior);
        for vox1 in near {
            let canon1 = CanonicalVoxelShape::in_domain(domain1, &vox1);
            let [low, high] = canon1.workspace_key;
            let near1 = NearVoxel::new(&vox1, radius1, prediction, motion);
            for leaf2 in bvh2.intersect_aabb(&near1.around().transform_by(&pos21)) {
                let key = [low, high, leaf2];
                if met.contains(&key) {
                    continue;
                }
                shape2.map_part_at(leaf2, &mut |part_pos2, part_shape2, normals2| {
                    if let Some(part) = part_shape2.as_cuboid() {
                        let pose = part_pos2.prepend_to(pos12);
                        if !near1.may_meet(&TurnedBox::new(&pose, Vector::ZERO, part.half_extents))
                        {
                            return;
                        }
                    }
                    let _ = met.insert(key);
                    meet(&vox1, &canon1, leaf2, part_pos2, part_shape2, normals2);
                });
            }
        }

        // A corner that hits turns the body, and brings the far ones down faster than they move now.
        let [mins, maxs] = voxels1.voxel_range_intersecting_local_aabb(&around1);
        for normal in &normals {
            let chunks = voxels1.chunk_bvh().intersect_aabb(&around1);
            let voxels = chunks.map(|chunk| voxels1.chunk_ref(chunk));
            let voxels = voxels.flat_map(|chunk| chunk.voxels_in_range(mins, maxs));
            for vox1 in voxels.filter(|voxel| voxel.state.voxel_type() == VoxelType::Vertex) {
                for corner1 in facing_corners(radius1, &vox1, pos12.rotation * -*normal) {
                    let corner2 = pos21 * corner1;
                    let column = [corner2 + *normal * sunk, corner2 - *normal * near_by];
                    let column = Aabb::from_points(column).loosened(LEVEL);
                    for leaf2 in bvh2.intersect_aabb(&column) {
                        shape2.map_part_at(leaf2, &mut |part_pos2, part_shape2, normals2| {
                            let level = normals2.is_some_and(|normals| normals.is_level());
                            let triangle = part_shape2.as_triangle();
                            let triangle = triangle.filter(|_| level && part_pos2.is_none());
                            let Some(triangle) = triangle else { return };
                            meet_corner(
                                pos12,
                                (&vox1, corner1, corner2),
                                (triangle, leaf2),
                                *normal,
                                near_by,
                                manifolds,
                                flipped,
                            );
                        });
                    }
                }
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

/// Adds `normal` to `normals`, if none is the same.
fn note_normal(normals: &mut Vec<Vector>, normal: Vector) {
    if !(normals.iter()).any(|other| other.dot(normal) > SAME_NORMAL) {
        normals.push(normal);
    }
}

/// The corners of `voxel`, of those where three of its free faces meet, on the side that faces along
/// `normal`. Of all the points of a manifold Rapier solves four, and the far side's have no part in
/// it.
fn facing_corners(
    radius: Vector,
    voxel: &VoxelData,
    normal: Vector,
) -> impl Iterator<Item = Vector> {
    let free = voxel.state.free_faces();
    let center = voxel.center;
    let facing = normal.abs().max_position();
    (0..8).filter_map(move |corner| {
        let side = |axis: u32, below: AxisMask, above: AxisMask| {
            if corner >> axis & 1 == 0 {
                (below, -1.0)
            } else {
                (above, 1.0)
            }
        };
        let (x, at_x) = side(0, AxisMask::X_NEG, AxisMask::X_POS);
        let (y, at_y) = side(1, AxisMask::Y_NEG, AxisMask::Y_POS);
        let (z, at_z) = side(2, AxisMask::Z_NEG, AxisMask::Z_POS);
        let out = Vector::new(at_x, at_y, at_z);
        (free.contains(x | y | z) && out[facing] * normal[facing] >= 0.0)
            .then(|| center + out * radius)
    })
}

/// Finds the contact of a voxel's corner, the same place in both frames, with a triangle that is
/// level with those around it and has this `normal`, if it is over that and at most `far` from it.
fn meet_corner<ManifoldData, ContactData>(
    pos12: &Pose,
    (voxel, corner1, corner2): (&VoxelData, Vector, Vector),
    (triangle, leaf2): (&Triangle, u32),
    normal: Vector,
    far: Real,
    manifolds: &mut Vec<ContactManifold<ManifoldData, ContactData>>,
    flipped: bool,
) where
    ManifoldData: Default + Clone,
    ContactData: Default + Copy,
{
    let same = triangle
        .normal()
        .filter(|own| own.dot(normal) > SAME_NORMAL);
    let Some(normal) = same else { return };
    let height = (corner2 - triangle.a).dot(normal);
    if height > far || !is_above(triangle, normal, corner2) {
        return;
    }
    let normal1 = pos12.rotation * -normal;
    let (local_n1, local_n2) = if flipped {
        (normal, normal1)
    } else {
        (normal1, normal)
    };
    let same = (manifolds.iter()).position(|other| other.local_n1.dot(local_n1) > SAME_NORMAL);
    let at = same.unwrap_or_else(|| {
        let voxel = voxel.linear_id.flat_id() as u32;
        let (id1, id2) = if flipped {
            (leaf2, voxel)
        } else {
            (voxel, leaf2)
        };
        let mut manifold = ContactManifold::with_data(id1, id2, ManifoldData::default());
        manifold.local_n1 = local_n1;
        manifold.local_n2 = local_n2;
        manifolds.push(manifold);
        manifolds.len() - 1
    });
    let unknown = PackedFeatureId::UNKNOWN;
    let on_triangle = corner2 - normal * height;
    manifolds[at].points.push(TrackedContact::flipped(
        corner1,
        on_triangle,
        unknown,
        unknown,
        height,
        flipped,
    ));
}

/// Whether `point` is straight above or below `triangle`, or [`LEVEL`] beside that.
fn is_above(triangle: &Triangle, normal: Vector, point: Vector) -> bool {
    let [a, b, c] = [triangle.a, triangle.b, triangle.c];
    [(a, b), (b, c), (c, a)].into_iter().all(|(from, to)| {
        let inwards = normal.cross(to - from);
        (point - from).dot(inwards) >= -LEVEL * inwards.length()
    })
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

/// Whether what overlaps the box of a voxel by `-dist` at `point` is over voxels for some way.
///
/// That box reaches on past the voxel's neighbors, and so over what is empty beyond their corners.
/// What sits in there is over the voxel by little or nothing, yet it is as deep in the box as it is
/// long. The two faces meet around `middle`: there is a voxel a little way on from the point
/// towards it, though it may end further along; or, for a point just past the voxel's edge, as far
/// on as the two overlap.
///
/// Where there is none the overlap is no deeper than that with one of [`voxels_under`] it alone.
pub(super) fn goes_on(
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
    [1.0, WIDTH].into_iter().any(|share| {
        let inside = Vector::splat(step * share);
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
    })
}

/// The centers of all voxels `point` is on, up to [`point_slack`], with `normal` out of them.
pub(super) fn voxels_under(
    voxels: &Voxels,
    point: Vector,
    normal: Vector,
) -> impl Iterator<Item = Vector> + '_ {
    let slack = point_slack(voxels.voxel_size() / 2.0);
    let mins = voxels.voxel_at_point(point - slack);
    let maxs = voxels.voxel_at_point(point + slack);
    (mins.z..=maxs.z)
        .flat_map(move |z| (mins.y..=maxs.y).map(move |y| (y, z)))
        .flat_map(move |(y, z)| (mins.x..=maxs.x).map(move |x| IVector::new(x, y, z)))
        .filter(|key| {
            voxels
                .voxel_state(*key)
                .is_some_and(|state| !state.is_empty())
        })
        .map(|key| voxels.voxel_center(key))
        .filter(move |center| (point - *center).dot(normal) > 0.0)
}

/// How wide an overlap with a voxel is at least, as a share of its depth, to be as deep as the box
/// says.
const WIDTH: Real = 0.25;

/// An overlap this small is no overlap.
pub(super) const NO_OVERLAP: Real = 1.0e-6;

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

    /// Whether the box is in front of `triangle`, but for `sunk` of it at most.
    fn is_over(&self, triangle: &Triangle, sunk: Real) -> bool {
        let normal = (triangle.b - triangle.a).cross(triangle.c - triangle.a);
        let half: Real = self.sides.iter().map(|side| side.dot(normal).abs()).sum();
        (self.center - triangle.a).dot(normal) > half - sunk * normal.length()
    }
}

/// What a voxel may touch, before its contacts are looked for.
struct NearVoxel {
    center: Vector,
    radius: Vector,
    gaps: Reach,
    /// How far beside the voxel what a point in it overlaps may be.
    beside: Real,
    /// How near is as good as touching.
    near: Real,
    /// How far a box may be each way, not to be past a side that has another voxel on it.
    low: Vector,
    high: Vector,
}

impl NearVoxel {
    fn new(
        voxel: &VoxelData,
        radius: Vector,
        prediction: Real,
        motion: Option<&VoxelsMotion>,
    ) -> Self {
        // What is over the voxel by a sliver is held by it.
        let (low, high) = open_ways(voxel, radius - NO_OVERLAP);
        Self {
            center: voxel.center,
            radius,
            gaps: Reach::aside(prediction, motion, voxel.center),
            beside: radius.min_element(),
            near: motion.map_or(prediction, |motion| motion.near),
            low,
            high,
        }
    }

    /// What all that it may touch reaches into.
    fn around(&self) -> Aabb {
        let Reach { center, radius } = self.gaps;
        let (gaps, beside) = (Vector::splat(radius), Vector::splat(self.beside));
        let held = self.radius + point_slack(self.radius);
        Aabb::new(
            self.center - held - (gaps - center).max(beside),
            self.center + held + (gaps + center).max(beside),
        )
    }

    /// Not where the box is past a side that has another voxel on it, which has the points it would
    /// have with this one, and not where every gap between the two is one that is not looked for.
    ///
    /// A box that touches the voxel, or as good as, may be a little past such a side: without those
    /// contacts more of the ragged pieces that stand on each other settle by centimeters.
    fn may_meet(&self, part: &TurnedBox) -> bool {
        let between = part.center - self.center;
        let [x, y, z] = part.sides;
        let half = x.abs() + y.abs() + z.abs();
        let apart = between.abs() - half - self.radius;
        let touches = apart.max_element() <= self.near;
        let past = half + if touches { self.near } else { 0.0 };
        if !((between - past).cmplt(self.high) & (between + past).cmpgt(self.low)).all() {
            return false;
        }
        let Reach { center, radius } = self.gaps;
        // A gap is as wide as the two are apart along any direction, or wider.
        let gaps = center * between.signum() + radius;
        if !apart.cmple(gaps.max(Vector::splat(self.beside))).all() {
            return false;
        }
        part.sides.iter().all(|side| {
            let length = side.length();
            let along = between.dot(*side);
            let apart = along.abs() - length * length - self.radius.dot(side.abs());
            let gap = center.dot(*side) * along.signum() + radius * length;
            apart <= gap.max(self.beside * length)
        })
    }
}

/// A triangle near a chunk of voxels, in their frame.
struct FoundTriangle {
    leaf: u32,
    chunk: u32,
    /// Whether the ground goes on level all round it.
    level: bool,
    corners: [Vector; 3],
    /// Where the voxels that may touch it are.
    around: Aabb,
}

/// Where the middle of a voxel must be to touch a triangle: how far along some directions.
struct NearTriangle {
    /// Out of the triangle's front, at least and at most, and from where it overlaps no more.
    front: Vector,
    behind: Real,
    ahead: Real,
    clear: Real,
    /// Below this it is not over the triangle.
    over: Real,
    /// Inwards from each edge, at least, where it overlaps the triangle and where it does not.
    inwards: [(Vector, Real, Real); 3],
}

impl NearTriangle {
    /// For a voxel of `half` its size. In front of the triangle a contact takes a gap out of
    /// `gaps`; behind it the voxel may have sunk in, or got there in one step, by twice `reach`. A
    /// contact goes from one to the other along the normal, or leans, and then ends beside the
    /// voxel: by the gap, or by half of `reach` at most where they overlap. A level triangle has
    /// only what is above it: what is beside it is above the next.
    fn new(found: &FoundTriangle, half: Vector, gaps: &Reach, reach: Real, sunk: Real) -> Self {
        let [a, b, c] = found.corners;
        let front = (b - a).cross(c - a);
        let (at, size, length) = (a.dot(front), half.dot(front.abs()), front.length());
        let inwards = [(a, b), (b, c), (c, a)].map(|(from, to)| {
            let inwards = front.cross(to - from);
            let length = inwards.length();
            let edge = from.dot(inwards) - half.dot(inwards.abs());
            if found.level {
                let least = edge - LEVEL * length;
                return (inwards, least, least);
            }
            let gap = gaps.radius * length + gaps.center.dot(inwards);
            (
                inwards,
                edge - gap.max(reach * 0.5 * length),
                edge - gap.max(0.0),
            )
        });
        Self {
            front,
            behind: at - size - 2.0 * reach * length,
            ahead: at + size + gaps.radius * length - gaps.center.dot(front),
            clear: at + size,
            over: at + size - sunk * length,
            inwards,
        }
    }

    fn is_near(&self, center: Vector) -> bool {
        let along = center.dot(self.front);
        along >= self.behind
            && along <= self.ahead
            && self.inwards.iter().all(|(inwards, overlapping, clear)| {
                let least = if along < self.clear {
                    overlapping
                } else {
                    clear
                };
                center.dot(*inwards) >= *least
            })
    }

    /// Whether a voxel is over the triangle, but for as much as it may be sunk in.
    fn is_below(&self, center: Vector) -> bool {
        center.dot(self.front) > self.over
    }
}

/// How far, in metres, a contact may be beside a triangle that goes on level.
const LEVEL: Real = 1.0e-3;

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
