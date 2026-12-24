use super::contact_manifolds_voxels_voxels::{merge_same_points, Reach, VoxelsMotion, SAME_NORMAL};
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
        let near = voxels1
            .chunk_bvh()
            .leaves(|node| node.aabb().intersects(&aabb2_1))
            .map(|chunk_id| voxels1.chunk_ref(chunk_id))
            .filter(|chunk| {
                let chunk_aabb = chunk.local_aabb().transform_by(&pos21);
                bvh2.intersect_aabb(&chunk_aabb.loosened(near_by))
                    .next()
                    .is_some()
            });
        // The ways up from level ground near any of them.
        let mut normals = Vec::new();
        let mixed = near.filter(|chunk| {
            !lies_level(
                &chunk.local_aabb(),
                &pos21,
                sunk,
                shape2,
                ways,
                &mut normals,
            )
        });
        let mixed: Vec<_> = mixed.collect();
        // What only comes near once the body turns is still level ground.
        if mixed.is_empty() && normals.is_empty() {
            let under = aabb1.transform_by(&pos21).loosened(near_by);
            for leaf in bvh2.intersect_aabb(&under) {
                shape2.map_part_at(leaf, &mut |pose, part, constraints| {
                    let level = constraints.is_some_and(|constraints| constraints.is_level());
                    let triangle = part.as_triangle().filter(|_| level && pose.is_none());
                    if let Some(triangle) = triangle {
                        note_normal(&mut normals, triangle);
                    }
                });
            }
        }
        let voxels = (mixed.iter()).flat_map(|chunk| chunk.voxels_in_range(mins, maxs));
        for vox1 in voxels {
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
            let gaps = Reach::new(prediction, motion, vox1.center);
            let around1 = Aabb::from_half_extents(vox1.center, radius1 + ways(vox1.center, 0.0));
            let voxel_2 = TurnedBox::new(&pos21, vox1.center, held1);
            let gaps_2 = Reach {
                center: pos21.rotation * gaps.center,
                radius: gaps.radius,
            };

            let [low, high] = canon1.workspace_key;
            let mut meet = |met: &mut HashSet<[u32; 3]>,
                            leaf2: u32,
                            part_pos2: Option<&Pose>,
                            part_shape2: &dyn Shape,
                            normals2: Option<&dyn NormalConstraints>| {
                let triangle2 = part_shape2.as_triangle();
                // The bounds of a long triangle that leans hold much that is nowhere near it.
                if let (None, Some(triangle)) = (part_pos2, triangle2) {
                    let level = normals2.is_some_and(|normals| normals.is_level());
                    // What lies on a plane lies on its corners.
                    if level && voxel_2.is_over(triangle, sunk + held1.x - radius1.x) {
                        note_normal(&mut normals, triangle);
                        return;
                    }
                    if !voxel_2.is_near(triangle, level, &gaps_2, reach) {
                        return;
                    }
                }
                let _ = met.insert([low, high, leaf2]);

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
                found.points.retain_mut(|pt| {
                    let point = own(pt);
                    let is_own = voxels_at(voxels1, &vox1, point).any(|center| {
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
                if met.contains(&[low, high, leaf2]) {
                    continue;
                }
                shape2.map_part_at(leaf2, &mut |part_pos2, part_shape2, normals2| {
                    meet(&mut met, leaf2, part_pos2, part_shape2, normals2);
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

/// Whether all that a chunk of voxels can touch of `parts` is level triangles it is in front of, or
/// `sunk` into at most, and their `normals`: what lies on a plane lies on its corners.
fn lies_level(
    chunk: &Aabb,
    pos21: &Pose,
    sunk: Real,
    parts: &dyn CompositeShape,
    ways: impl Fn(Vector, Real) -> Vector,
    normals: &mut Vec<Vector>,
) -> bool {
    let (center, half) = (chunk.center(), chunk.half_extents());
    let around = Aabb::from_half_extents(center, half + ways(center, half.length()));
    let around = around.transform_by(pos21);
    let whole = TurnedBox::new(pos21, center, half);
    let mut level = true;
    for leaf in parts.bvh().intersect_aabb(&around) {
        parts.map_part_at(leaf, &mut |pose, part, constraints| {
            let triangle = part.as_triangle().filter(|triangle| {
                pose.is_none()
                    && constraints.is_some_and(|constraints| constraints.is_level())
                    && whole.is_over(triangle, sunk)
            });
            match triangle {
                Some(triangle) => note_normal(normals, triangle),
                None => level = false,
            }
        });
        if !level {
            break;
        }
    }
    level
}

/// Adds the normal of `triangle` to `normals`, if none is the same.
fn note_normal(normals: &mut Vec<Vector>, triangle: &Triangle) {
    if let Some(normal) = triangle.normal() {
        if !(normals.iter()).any(|other| other.dot(normal) > SAME_NORMAL) {
            normals.push(normal);
        }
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
        .filter(|key| voxels.voxel_state(*key).is_some_and(|state| !state.is_empty()))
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

    /// Whether `triangle` may have a contact here. In front of it that takes a gap out of `gaps`;
    /// behind it the box may have sunk in, or got there in one step, by twice `reach`. A contact
    /// goes from one to the other along the normal, or leans, and then ends beside the box: by the
    /// gap, or by half of `reach` at most where they overlap. A `level` triangle has only what is
    /// above it: what is beside it is above the next.
    fn is_near(&self, triangle: &Triangle, level: bool, gaps: &Reach, reach: Real) -> bool {
        let [a, b, c] = [triangle.a, triangle.b, triangle.c].map(|corner| corner - self.center);
        // How far the box goes along a direction, as long as that is.
        let along = |dir: Vector| {
            let sides = self.sides.map(|side| side.dot(dir).abs());
            sides[0] + sides[1] + sides[2]
        };
        let normal = (b - a).cross(c - a);
        let (size, length) = (along(normal), normal.length());
        let in_front = -a.dot(normal);
        let widest = gaps.radius * length - gaps.center.dot(normal);
        if in_front > size + widest || in_front < -size - 2.0 * reach * length {
            return false;
        }
        let overlaps = if in_front < size { reach * 0.5 } else { 0.0 };
        [(a, b), (b, c), (c, a)].into_iter().all(|(from, to)| {
            let inwards = normal.cross(to - from);
            let length = inwards.length();
            let gap = gaps.radius * length + gaps.center.dot(inwards);
            let beside = if level {
                LEVEL * length
            } else {
                gap.max(overlaps * length)
            };
            from.dot(inwards) <= along(inwards) + beside
        })
    }

    /// Whether the box is in front of `triangle`, but for `sunk` of it at most.
    fn is_over(&self, triangle: &Triangle, sunk: Real) -> bool {
        let normal = (triangle.b - triangle.a).cross(triangle.c - triangle.a);
        let half: Real = self.sides.iter().map(|side| side.dot(normal).abs()).sum();
        (self.center - triangle.a).dot(normal) > half - sunk * normal.length()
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
