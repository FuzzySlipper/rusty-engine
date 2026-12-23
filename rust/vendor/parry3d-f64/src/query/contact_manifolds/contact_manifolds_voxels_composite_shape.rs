use crate::bounding_volume::{Aabb, BoundingVolume};
use crate::math::{IVector, IVectorExt, Pose, Real, Vector};
use crate::query::details::{
    CanonicalVoxelShape, VoxelsShapeContactManifoldsWorkspace, VoxelsShapeSubDetector,
};
use crate::query::{
    ContactManifold, ContactManifoldsWorkspace, PersistentQueryDispatcher, TypedWorkspaceData,
    WorkspaceData,
};
use crate::shape::{
    AxisMask, CompositeShape, Cuboid, Shape, SupportMap, VoxelData, VoxelType, Voxels,
};
use crate::utils::hashmap::Entry;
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
    VoxelsShapeContactManifoldsWorkspace::<3>::ensure_exists(workspace);
    let workspace: &mut VoxelsShapeContactManifoldsWorkspace<3> =
        workspace.as_mut().unwrap().0.downcast_mut().unwrap();
    let new_timestamp = !workspace.timestamp;
    workspace.timestamp = new_timestamp;

    // TODO: avoid reallocating the new `manifolds` vec at each step.
    let mut old_manifolds = core::mem::take(manifolds);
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

            let mut detect_hit = |leaf2: u32| {
                let key = [canon1.workspace_key[0], canon1.workspace_key[1], leaf2];

                // TODO: could we refactor the workspace system between Voxels, HeightField, and CompoundShape?
                //       (and maybe TriMesh too but it's using a different approach).
                let sub_detector = match workspace.sub_detectors.entry(key.into()) {
                    Entry::Occupied(entry) => {
                        let sub_detector = entry.into_mut();

                        if sub_detector.timestamp == new_timestamp {
                            // Another voxel of the same canonical shape has met this part.
                            return;
                        }
                        let manifold = old_manifolds[sub_detector.manifold_id].take();
                        *sub_detector = VoxelsShapeSubDetector {
                            manifold_id: manifolds.len(),
                            timestamp: new_timestamp,
                            selected_contacts: 0,
                        };

                        manifolds.push(manifold);
                        sub_detector
                    }
                    Entry::Vacant(entry) => {
                        let sub_detector = VoxelsShapeSubDetector {
                            manifold_id: manifolds.len(),
                            selected_contacts: 0,
                            timestamp: new_timestamp,
                        };

                        let vox_id = vox1.linear_id.flat_id() as u32;
                        let (id1, id2) = if flipped {
                            (leaf2, vox_id)
                        } else {
                            (vox_id, leaf2)
                        };
                        manifolds.push(ContactManifold::with_data(
                            id1,
                            id2,
                            ManifoldData::default(),
                        ));

                        entry.insert(sub_detector)
                    }
                };

                /*
                 * Update the contact manifold.
                 */
                let manifold = &mut manifolds[sub_detector.manifold_id];

                shape2.map_part_at(leaf2, &mut |part_pos2, part_shape2, normals2| {
                    let relative_pos12 = part_pos2.prepend_to(&canonical_pose12);

                    if deformable {
                        manifold.mark_shapes_deformed();
                    }

                    // If we already computed contacts in the previous simulation step, their
                    // local points are relative to the previously calculated canonical shape
                    // which might not have the same local center as the one computed in this
                    // step (because it’s based on the position of shape2 relative to voxels1).
                    // So we need to adjust the local points to account for the position difference
                    // and keep the point at the same "canonical-shape-space" location as in the previous frame.
                    let prev_center = if flipped {
                        manifold
                            .subshape_pos2()
                            .as_ref()
                            .map(|p| p.translation)
                            .unwrap_or_default()
                    } else {
                        manifold
                            .subshape_pos1()
                            .as_ref()
                            .map(|p| p.translation)
                            .unwrap_or_default()
                    };
                    let delta_center = canonical_center1 - prev_center;

                    if flipped {
                        for pt in &mut manifold.points {
                            pt.local_p2 -= delta_center;
                        }
                    } else {
                        for pt in &mut manifold.points {
                            pt.local_p1 -= delta_center;
                        }
                    }

                    // Update contacts.
                    if flipped {
                        manifold.set_subshape_pos1(part_pos2.copied());
                        manifold.set_subshape_pos2(Some(Pose::from_translation(canonical_center1)));
                        let _ = dispatcher.contact_manifold_convex_convex(
                            &relative_pos12.inverse(),
                            part_shape2,
                            &canonical_shape1,
                            normals2,
                            None,
                            prediction,
                            manifold,
                        );
                    } else {
                        manifold.set_subshape_pos1(Some(Pose::from_translation(canonical_center1)));
                        manifold.set_subshape_pos2(part_pos2.copied());
                        let _ = dispatcher.contact_manifold_convex_convex(
                            &relative_pos12,
                            &canonical_shape1,
                            part_shape2,
                            None,
                            normals2,
                            prediction,
                            manifold,
                        );
                    }

                    /*
                     * Filter-out points that don’t belong to a voxel of this canonical shape.
                     */
                    let penetration_dir1 = if flipped {
                        manifold.local_n2
                    } else {
                        manifold.local_n1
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
                    let out_of_front = part_shape2.as_triangle().is_some_and(|triangle| {
                        triangle.normal().is_some_and(|front| {
                            let front1 = relative_pos12.rotation * front;
                            front1.dot(penetration_dir1) < -FRONT
                        })
                    });
                    let subshape1 = if flipped {
                        manifold.subshape_pos2().copied()
                    } else {
                        manifold.subshape_pos1().copied()
                    };

                    manifold.points.retain(|pt| {
                        let local = if flipped { pt.local_p2 } else { pt.local_p1 };
                        voxels_at(voxels1, &vox1, subshape1.transform_point(local)).any(|center| {
                            // If this is a penetration, double-check that we are not hitting the
                            // interior of the infinitely expanded canonical shape by checking if
                            // the opposite normal had led to a better vector.
                            pt.dist >= 0.0 || out_of_front || other_way(center) < pt.dist
                        })
                    });
                });
            };

            // Only contact points in the voxel itself are kept, so only parts near it are looked at:
            // its canonical shape can be as long as all the voxels are, and reach every part there
            // is. A point is as far from its part as the gap or the overlap between them, so this
            // finds every gap within `prediction` and every overlap up to half a voxel. A deeper
            // one is found too unless its part is beside all the voxels the point can be in.
            let around1 = Aabb::from_half_extents(vox1.center, radius1 + point_slack(radius1))
                .loosened(prediction.max(radius1.min_element()));

            for leaf_id in bvh2.intersect_aabb(&around1.transform_by(&pos21)) {
                detect_hit(leaf_id);
            }
        }
    }

    // Remove detectors which no longer index a valid manifold.
    workspace
        .sub_detectors
        .retain(|_, detector| detector.timestamp == new_timestamp);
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
