use super::contact_manifolds_voxels_composite_shape::{
    goes_on, point_slack, voxels_under, NO_OVERLAP,
};
use crate::bounding_volume::{Aabb, BoundingVolume};
use crate::math::{IVector, Matrix, Pose, Real, Rotation, Vector};
use crate::query::contact_manifolds::{CanonicalVoxelShape, VoxelsShapeContactManifoldsWorkspace};
use crate::query::{
    ContactManifold, ContactManifoldsWorkspace, TrackedContact, TypedWorkspaceData, WorkspaceData,
};
use crate::shape::{AxisMask, Cuboid, PolygonalFeature, Shape, VoxelData, VoxelType, Voxels};
use crate::utils::hashmap::HashMap;
use alloc::{boxed::Box, vec::Vec};
use arrayvec::ArrayVec;

impl WorkspaceData for VoxelsShapeContactManifoldsWorkspace<4> {
    fn as_typed_workspace_data(&self) -> TypedWorkspaceData<'_> {
        TypedWorkspaceData::VoxelsVoxelsContactManifoldsWorkspace(self)
    }

    fn clone_dyn(&self) -> Box<dyn WorkspaceData> {
        Box::new(self.clone())
    }
}

/// How the second of two shapes moves past the first until contacts are looked for again, in the
/// first one's frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VoxelsMotion {
    /// How far what is at the frame's origin moves.
    pub linear: Vector,
    /// How far it turns.
    pub angular: Vector,
    /// How far turning takes any part of either shape at most.
    pub swing: Real,
    /// A contact matters if it is less than this wide after the motion.
    pub near: Real,
}

impl VoxelsMotion {
    /// How far what is at `point` moves.
    pub(super) fn at(&self, point: Vector) -> Vector {
        self.linear + self.angular.cross(point)
    }

    /// How much narrower a gap along `normal` at `point` may get, if what moves is turned aside by
    /// something else it meets on the way.
    ///
    /// Without friction it goes on by its motion `m` less the part along what it met. However that
    /// lies, it gets no farther along a direction `u` than `(|m| + m . u) / 2`.
    pub(super) fn aside(&self, point: Vector, normal: Vector) -> Real {
        let motion = self.at(point);
        0.5 * (motion.length() - motion.dot(normal))
    }
}

/// Where to look for contacts: across gaps that end in a ball.
///
/// A gap goes from a point on the first shape to the one facing it on the second, in the first
/// one's frame.
#[derive(Copy, Clone)]
pub(super) struct Reach {
    pub center: Vector,
    pub radius: Real,
}

impl Reach {
    /// All gaps up to `prediction` wide, but for those `motion` does not narrow to `near`.
    ///
    /// A gap `g` narrows by the part of the motion along it, so what matters is
    /// `|g| < near - motion . g / |g|`. Without `near` that is the ball which has `-motion` for a
    /// diameter (Thales), and `near` adds that much around it.
    pub fn new(prediction: Real, motion: Option<&VoxelsMotion>, middle: Vector) -> Self {
        let everywhere = Self {
            center: Vector::ZERO,
            radius: prediction,
        };
        everywhere.or_within(motion, middle, 0.5, 0.5)
    }

    /// All gaps up to `prediction` wide, but for those that stay wide however `motion` is turned
    /// [aside](VoxelsMotion::aside).
    pub fn aside(prediction: Real, motion: Option<&VoxelsMotion>, middle: Vector) -> Self {
        let everywhere = Self {
            center: Vector::ZERO,
            radius: prediction,
        };
        // The ends of the others fill a cardioid. This ball holds it.
        everywhere.or_within(motion, middle, 0.4, 0.66)
    }

    /// The ball about `along` of the way back along the motion, of `wide` times its length and what
    /// is near, if that is less.
    fn or_within(
        self,
        motion: Option<&VoxelsMotion>,
        middle: Vector,
        along: Real,
        wide: Real,
    ) -> Self {
        let Some(motion) = motion else {
            return self;
        };
        let linear = motion.at(middle);
        let radius = linear.length() * wide + motion.near + motion.swing;
        if radius < self.radius {
            let center = linear * -along;
            Self { center, radius }
        } else {
            self
        }
    }
}

/// The box a voxel is tested as: it reaches on wherever the voxel has a neighbor.
struct CanonicalBox {
    center: Vector,
    half: Vector,
}

struct Cell {
    data: VoxelData,
    kind: VoxelType,
    /// Where its middle is in the other shape's frame, by the pose contacts are looked for with.
    there: Vector,
    /// How far the middle of a voxel of the other shape may be from its own, each way.
    low: Vector,
    high: Vector,
    /// Its box, in [`Side::boxes`], once that is asked for.
    canonical: usize,
}

/// The voxels of one shape that may touch the other.
struct Side<'a> {
    voxels: &'a Voxels,
    cells: Vec<Cell>,
    /// Their boxes, which end in `domain`.
    boxes: Vec<CanonicalBox>,
    /// Where each is in `boxes`, by its `workspace_key`.
    known: HashMap<[u32; 2], u32>,
    domain: Aabb,
    /// The range of the grid they are in, and where each row of it along X starts in `cells`.
    range: [IVector; 2],
    rows: Vec<u32>,
}

/// Where the other shape is, for the voxels of one.
struct Other {
    /// Takes the one's frame to the other's.
    pose: Pose,
    /// What of the other's frame the middle of a voxel must be in to touch it.
    middle: Vector,
    half: Vector,
    /// The sizes of a voxel of each, together, in the one's frame.
    sizes: Vector,
    slack: Real,
}

impl<'a> Side<'a> {
    /// The voxels in `window` with a free face and near the other shape.
    fn new(voxels: &'a Voxels, window: &Aabb, domain: Aabb, other: &Other) -> Self {
        let bounds = voxels.domain();
        let [mins, maxs] = voxels.voxel_range_intersecting_local_aabb(window);
        let (mins, maxs) = (mins.max(bounds[0]), maxs.min(bounds[1]));
        let mut cells = Vec::with_capacity(32);
        let chunks = voxels.chunks_in_range(mins, maxs);
        voxels.surface_in_chunks(&chunks, mins, maxs, |data| {
            let there = other.pose * data.center;
            if (there - other.middle).abs().cmple(other.half).all() {
                let (low, high) = open_ways(&data, other.sizes - other.slack);
                cells.push(Cell {
                    data,
                    kind: data.state.voxel_type(),
                    there,
                    low,
                    high,
                    canonical: usize::MAX,
                });
            }
        });
        if chunks.len() > 1 {
            cells.sort_unstable_by_key(|cell| {
                let at = cell.data.grid_coords;
                (at.z, at.y, at.x)
            });
        }
        let mut side = Self {
            voxels,
            cells,
            boxes: Vec::new(),
            known: HashMap::default(),
            domain,
            range: [mins, maxs],
            rows: Vec::new(),
        };
        let size = maxs - mins;
        side.rows.resize((size.y * size.z) as usize + 1, 0);
        for cell in &side.cells {
            let row = side.row(cell.data.grid_coords.y, cell.data.grid_coords.z);
            side.rows[row + 1] += 1;
        }
        for row in 1..side.rows.len() {
            side.rows[row] += side.rows[row - 1];
        }
        side
    }

    fn row(&self, y: i64, z: i64) -> usize {
        let [mins, maxs] = self.range;
        ((y - mins.y) + (z - mins.z) * (maxs.y - mins.y)) as usize
    }

    /// The box of a voxel, in [`Self::boxes`].
    fn canonical(&mut self, cell: usize) -> usize {
        let cell = &mut self.cells[cell];
        if cell.canonical == usize::MAX {
            let shape = CanonicalVoxelShape::from_voxel(self.voxels, &cell.data);
            let key = shape.workspace_key;
            cell.canonical = *self.known.entry(key).or_insert_with(|| {
                let (center, cuboid) = shape.cuboid(self.voxels, &cell.data, self.domain);
                self.boxes.push(CanonicalBox {
                    center,
                    half: cuboid.half_extents,
                });
                self.boxes.len() as u32 - 1
            }) as usize;
        }
        cell.canonical
    }
}

/// The directions two boxes can be apart in, whatever their sizes and places: it is
/// `contact_manifold_cuboid_cuboid` with everything that only depends on how they are turned
/// worked out once.
struct Axes {
    /// Takes the second one's frame to the first one's.
    turn: Matrix,
    turn_abs: Matrix,
    back_abs: Matrix,
    /// Directions across an edge of each, with what they are in size in each frame.
    edges: ArrayVec<[Vector; 3], 9>,
}

impl Axes {
    fn new(rotation: Rotation) -> Self {
        let turn = Matrix::from_quat(rotation);
        let mut edges = ArrayVec::new();
        for of_2 in [turn.x_axis, turn.y_axis, turn.z_axis] {
            for of_1 in [Vector::X, Vector::Y, Vector::Z] {
                let axis = of_1.cross(of_2);
                let length = axis.length();
                if length > Real::EPSILON {
                    let axis = axis / length;
                    edges.push([axis, axis.abs(), (turn.transpose() * axis).abs()]);
                }
            }
        }
        Self {
            turn,
            turn_abs: Matrix::from_cols(turn.x_axis.abs(), turn.y_axis.abs(), turn.z_axis.abs()),
            back_abs: {
                let back = turn.transpose();
                Matrix::from_cols(back.x_axis.abs(), back.y_axis.abs(), back.z_axis.abs())
            },
            edges,
        }
    }

    /// The normal two boxes are furthest apart along, out of the first and in its frame, and how
    /// far; `None` if that is more than `prediction`. `between` goes from the middle of the first
    /// to that of the second.
    fn separation(
        &self,
        half1: Vector,
        half2: Vector,
        between: Vector,
        prediction: Real,
    ) -> Option<(Real, Vector)> {
        let sides1 = by_sides(half1, self.turn_abs * half2, between, |dir| {
            half1.dot(dir.abs()) + half2.dot((self.turn.transpose() * dir).abs())
        });
        if sides1.0 > prediction {
            return None;
        }
        let between_2 = self.turn.transpose() * between;
        let sides2 = by_sides(half2, self.back_abs * half1, -between_2, |dir| {
            half2.dot(dir.abs()) + half1.dot((self.turn * dir).abs())
        });
        if sides2.0 > prediction {
            return None;
        }
        let mut across = (-Real::MAX, Vector::ZERO);
        for [axis, sizes1, sizes2] in &self.edges {
            let along = between.dot(*axis);
            let apart = along.abs() - half1.dot(*sizes1) - half2.dot(*sizes2);
            if apart > across.0 {
                across = (apart, if along < 0.0 { -*axis } else { *axis });
            }
        }
        if across.0 > prediction {
            return None;
        }
        Some(if sides2.0 > sides1.0 && sides2.0 > across.0 {
            (sides2.0, self.turn * -sides2.1)
        } else if across.0 > sides1.0 {
            across
        } else {
            sides1
        })
    }
}

/// `cuboid_cuboid_find_local_separating_normal_oneway`, with the size of the other box along the
/// sides of this one, and of both along any direction.
fn by_sides(
    half: Vector,
    other: Vector,
    between: Vector,
    along: impl Fn(Vector) -> Real,
) -> (Real, Vector) {
    let apart = between.abs() - half - other;
    let sign = Vector::ONE.copysign(between);
    let positive = apart.cmpge(Vector::ZERO);
    if positive.bitmask().count_ones() > 1 {
        let sum = Vector::select(
            positive,
            sign * apart.max(Vector::splat(Real::EPSILON)),
            Vector::ZERO,
        );
        let dir = sum.normalize();
        return (between.dot(dir) - along(dir), dir);
    }
    let axis = apart.max_position();
    let mut dir = Vector::ZERO;
    dir[axis] = sign[axis];
    (apart[axis], dir)
}

/// What two canonical boxes came to.
struct Meeting {
    apart: Real,
    normal: Vector,
    /// Their contact points, in the frames of the shapes, once they are asked for: where those
    /// start in the list of all, and how many. One that some voxels have claimed is not asked for
    /// again.
    points: Option<(usize, usize)>,
}

struct Point<ContactData> {
    contact: TrackedContact<ContactData>,
    /// Neither one of these voxels' nor of any that share their boxes: some have claimed it, or it
    /// is not a contact.
    claimed: bool,
    /// How deep the voxels are in each other there, which may be less than their boxes are.
    depth: Real,
}

const APART: u32 = u32::MAX;

/// How alike two normals are that count as one, and how close two points.
pub(super) const SAME_NORMAL: Real = 1.0 - 1.0e-9;
const SAME_POINT: Real = 1.0e-3;

/// Computes the contact manifolds between two sets of voxels, both represented as a `Shape` trait-object.
pub fn contact_manifolds_voxels_voxels_shapes<ManifoldData, ContactData>(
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
    if let (Some(voxels1), Some(voxels2)) = (shape1.as_voxels(), shape2.as_voxels()) {
        contact_manifolds_voxels_voxels(
            pos12, voxels1, voxels2, prediction, None, manifolds, workspace,
        );
    }
}

/// Computes the contact manifolds between two sets of voxels, one for each normal there is.
///
/// They are made anew each time, in the frames of the two shapes. There are never fewer than two,
/// though the second may have no points: Rapier merges those of a pair with more than one, and
/// carries the impulses of what it merged over to the next step.
///
/// With `motion`, contacts that it does not bring or leave near are left out.
pub fn contact_manifolds_voxels_voxels<ManifoldData, ContactData>(
    pos12: &Pose,
    voxels1: &Voxels,
    voxels2: &Voxels,
    prediction: Real,
    motion: Option<&VoxelsMotion>,
    manifolds: &mut Vec<ContactManifold<ManifoldData, ContactData>>,
    workspace: &mut Option<ContactManifoldsWorkspace>,
) where
    ManifoldData: Default + Clone,
    ContactData: Default + Copy,
{
    manifolds.clear();

    let aabb1 = voxels1.local_aabb();
    let aabb2 = voxels2.local_aabb();
    let axes = Axes::new(pos12.rotation);

    // Where the second shape would be for the gaps looked for to be those up to `reach` wide.
    let middle = (aabb1.center() + pos12 * aabb2.center()) * 0.5;
    let Reach {
        center,
        radius: reach,
    } = Reach::aside(prediction, motion, middle);
    let mut near12 = *pos12;
    near12.translation -= center;
    let between = near12 * aabb2.center() - aabb1.center();
    let (half1, half2) = (aabb1.half_extents(), aabb2.half_extents());
    if axes.separation(half1, half2, between, reach).is_none() {
        return;
    }
    let near21 = near12.inverse();
    let Some((window1, window2)) = aabb1
        .intersection(&aabb2.transform_by(&near12).loosened(reach))
        .zip(aabb2.intersection(&aabb1.transform_by(&near21).loosened(reach)))
    else {
        return;
    };

    // Not used, but it is how Rapier knows that the manifolds are made anew each time.
    VoxelsShapeContactManifoldsWorkspace::<4>::ensure_exists(workspace);

    let pos21 = pos12.inverse();
    let radius1 = voxels1.voxel_size() / 2.0;
    let radius2 = voxels2.voxel_size() / 2.0;
    // Boxes end well past what they may touch.
    let margin = (radius1 + radius2) * 10.0;
    let domain = |other_here: Aabb, own: Aabb| {
        let other_here = other_here.add_half_extents(margin);
        let own = own.add_half_extents(margin + Vector::splat(prediction));
        other_here.intersection(&own).unwrap_or(other_here)
    };
    // Half the size of a voxel of one in the frame of the other, and with what counts as in it.
    let turned1 = axes.back_abs * radius1;
    let turned2 = axes.turn_abs * radius2;
    let (slack1, slack2) = (point_slack(radius1), point_slack(radius2));
    let (held1, held2) = (radius1 + slack1, radius2 + slack2);
    let slack = slack1.min(slack2).min_element();
    let held = held1 + axes.turn_abs * held2;

    let mut side1 = Side::new(
        voxels1,
        &window1,
        domain(aabb2.transform_by(pos12), aabb1),
        &Other {
            pose: near21,
            middle: aabb2.center(),
            half: half2 + turned1 + Vector::splat(reach),
            sizes: radius1 + turned2,
            slack,
        },
    );
    let mut side2 = Side::new(
        voxels2,
        &window2,
        domain(aabb1.transform_by(&pos21), aabb2),
        &Other {
            pose: near12,
            middle: aabb1.center(),
            half: half1 + turned2 + Vector::splat(reach),
            sizes: radius2 + turned1,
            slack,
        },
    );
    // Contacts are looked for with the shapes this much closer, in each one's frame.
    let closer1 = center;
    let closer2 = axes.turn.transpose() * center;

    let mut meetings: Vec<Meeting> = Vec::new();
    // Which of the meetings two boxes have, or that they are apart.
    let mut met: HashMap<[u32; 2], u32> = HashMap::default();
    let mut points: Vec<Point<ContactData>> = Vec::new();
    let mut clipped = ContactManifold::<(), ContactData>::new();

    for at1 in 0..side1.cells.len() {
        let cell1 = &side1.cells[at1];
        let (center1, there1, kind1) = (cell1.data.center, cell1.there, cell1.kind);
        let (low1, high1) = (cell1.low, cell1.high);
        let around = Aabb::from_half_extents(there1, turned1 + Vector::splat(reach));
        let [mins, maxs] = voxels2.voxel_range_intersecting_local_aabb(&around);
        let (mins, maxs) = (mins.max(side2.range[0]), maxs.min(side2.range[1]));
        let rows = (mins.z..maxs.z).flat_map(|z| (mins.y..maxs.y).map(move |y| (y, z)));
        for (y, z) in rows {
            let row = side2.row(y, z);
            for at2 in side2.rows[row] as usize..side2.rows[row + 1] as usize {
                let cell2 = &side2.cells[at2];
                // Two faces meet at the corners and edges around them, and an edge meets a face at
                // its ends or at the edges of the face.
                match (kind1, cell2.kind) {
                    (VoxelType::Vertex, _) | (_, VoxelType::Vertex) => {}
                    (VoxelType::Edge, VoxelType::Edge) => {}
                    _ => continue,
                }
                // One past a side of the other that has another voxel on it, or at most by the slack
                // not yet, has the points it would have with that neighbor.
                let near1 = cell2.there - center1;
                let between = near1 + closer1;
                if !(between.cmpgt(low1) & between.cmplt(high1)).all() {
                    continue;
                }
                let near2 = there1 - cell2.data.center;
                let between = near2 - closer2;
                if !(between.cmpgt(cell2.low) & between.cmplt(cell2.high)).all() {
                    continue;
                }
                let gap = |between: Vector, sizes: Vector| {
                    (between.abs() - sizes).max(Vector::ZERO).length_squared()
                };
                if gap(near2, radius2 + turned1) > reach * reach
                    || gap(near1, radius1 + turned2) > reach * reach
                {
                    continue;
                }

                let (canonical1, canonical2) = (side1.canonical(at1), side2.canonical(at2));
                let (cell1, cell2) = (&side1.cells[at1], &side2.cells[at2]);
                let (box1, box2) = (&side1.boxes[canonical1], &side2.boxes[canonical2]);
                let between = pos12 * cell2.data.center - center1;
                let met = *met
                    .entry([canonical1 as u32, canonical2 as u32])
                    .or_insert_with(|| {
                        let between = pos12 * box2.center - box1.center;
                        match axes.separation(box1.half, box2.half, between, prediction) {
                            Some((apart, normal)) => {
                                meetings.push(Meeting {
                                    apart,
                                    normal,
                                    points: None,
                                });
                                meetings.len() as u32 - 1
                            }
                            None => APART,
                        }
                    });
                if met == APART {
                    continue;
                }
                let Meeting {
                    apart,
                    normal,
                    points: found,
                } = &mut meetings[met as usize];
                let normal = *normal;

                // The points of a contact are `normal` times its width apart, and one is only of
                // these voxels if it goes from one to the other.
                if !crosses(between, held, normal, *apart) {
                    continue;
                }
                if let Some(motion) = motion {
                    let spread = motion.angular.length() * held1.length();
                    if *apart > motion.near + motion.aside(center1, normal) + spread {
                        continue;
                    }
                }

                let (start, count) = *found.get_or_insert_with(|| {
                    let start = points.len();
                    clip(&axes, pos12, box1, box2, normal, &mut clipped);
                    let count = clipped.points.len().max(1) as Real;
                    let middle = |of: fn(&TrackedContact<ContactData>) -> Vector| {
                        clipped.points.iter().map(of).sum::<Vector>() / count
                    };
                    let middle1 = middle(|point| point.local_p1) + box1.center;
                    let middle2 = middle(|point| point.local_p2) + box2.center;
                    let normal2 = axes.turn.transpose() * -normal;
                    points.extend(clipped.points.drain(..).map(|mut contact| {
                        contact.local_p1 += box1.center;
                        contact.local_p2 += box2.center;
                        let TrackedContact {
                            local_p1,
                            local_p2,
                            dist,
                            ..
                        } = contact;
                        let mut depth = -dist;
                        if !(goes_on(voxels1, local_p1, middle1, normal, dist)
                            && goes_on(voxels2, local_p2, middle2, normal2, dist))
                        {
                            depth = voxels_under(voxels1, local_p1, normal)
                                .flat_map(|center1| {
                                    voxels_under(voxels2, local_p2, normal2)
                                        .map(move |center2| pos12 * center2 - center1)
                                })
                                .filter_map(|between| {
                                    axes.separation(radius1, radius2, between, 0.0)
                                })
                                .map(|(apart, _)| -apart)
                                .fold(0.0, Real::max)
                                .min(depth);
                        }
                        Point {
                            claimed: dist < -NO_OVERLAP && depth < NO_OVERLAP
                                || motion.is_some_and(|motion| {
                                    let aside = motion.aside(contact.local_p1, normal);
                                    contact.dist > motion.near + aside
                                }),
                            depth,
                            contact,
                        }
                    }));
                    (start, points.len() - start)
                });
                for point in &mut points[start..start + count] {
                    let contact = &point.contact;
                    let in_voxels = !point.claimed
                        && (contact.local_p1 - center1).abs().cmple(held1).all()
                        && (contact.local_p2 - cell2.data.center)
                            .abs()
                            .cmple(held2)
                            .all();
                    if !in_voxels {
                        continue;
                    }
                    if contact.dist < 0.0 {
                        // If this is a penetration, double-check that we are not hitting the
                        // interior of the infinitely expanded canonical shape by checking if
                        // the opposite normal had led to a better vector.
                        let sizes = radius1.dot(normal.abs())
                            + radius2.dot((axes.turn.transpose() * normal).abs());
                        let other_way = -between.dot(normal) - sizes;
                        if other_way >= contact.dist {
                            continue;
                        }
                    }
                    let mut contact = *contact;
                    if -contact.dist > point.depth {
                        contact.dist = -point.depth;
                        contact.local_p2 =
                            pos12.inverse_transform_point(contact.local_p1 - normal * point.depth);
                    }
                    point.claimed = true;
                    add(
                        manifolds,
                        normal,
                        &axes,
                        &contact,
                        [&cell1.data, &cell2.data],
                    );
                }
            }
        }
    }
    let mut order = Vec::new();
    for manifold in manifolds.iter_mut() {
        merge_same_points(manifold, &mut order);
    }
    if manifolds.len() == 1 {
        manifolds.push(ContactManifold::new());
    }
}

/// How far a voxel of the other shape may be from this one, each way, not to be past a side that
/// has another voxel on it: less than `sizes`, or as far as it likes.
pub(super) fn open_ways(voxel: &VoxelData, sizes: Vector) -> (Vector, Vector) {
    let free = voxel.state.free_faces();
    let end = |side: [AxisMask; 3]| {
        let [x, y, z] = side.map(|side| {
            if free.contains(side) {
                Real::INFINITY
            } else {
                1.0
            }
        });
        Vector::new(x, y, z) * sizes
    };
    (
        -end([AxisMask::X_NEG, AxisMask::Y_NEG, AxisMask::Z_NEG]),
        end([AxisMask::X_POS, AxisMask::Y_POS, AxisMask::Z_POS]),
    )
}

/// Whether `normal`, times at least `apart`, goes from some point of a box to one of another that
/// is `between` away and as large as it is in `sizes`, which is that of both.
fn crosses(between: Vector, sizes: Vector, normal: Vector, apart: Real) -> bool {
    let (mut least, mut most) = (apart, Real::MAX);
    for axis in 0..3 {
        let (low, high) = (between[axis] - sizes[axis], between[axis] + sizes[axis]);
        if normal[axis].abs() < 1.0e-9 {
            if low > 0.0 || high < 0.0 {
                return false;
            }
            continue;
        }
        let (one, two) = (low / normal[axis], high / normal[axis]);
        least = least.max(one.min(two));
        most = most.min(one.max(two));
    }
    // By a little more, as what `apart` came to is only right up to rounding.
    least <= most + 1.0e-9
}

/// The contact points of two boxes along `normal`, in the frame of each.
fn clip<ContactData: Default + Copy>(
    axes: &Axes,
    pos12: &Pose,
    box1: &CanonicalBox,
    box2: &CanonicalBox,
    normal: Vector,
    clipped: &mut ContactManifold<(), ContactData>,
) {
    let boxes12 = Pose::from_parts(pos12 * box2.center - box1.center, pos12.rotation);
    let boxes21 = boxes12.inverse();
    let normal2 = axes.turn.transpose() * -normal;
    let feature1 = Cuboid::new(box1.half).support_feature(normal);
    let feature2 = Cuboid::new(box2.half).support_feature(normal2);
    PolygonalFeature::contacts(
        &boxes12, &boxes21, normal, normal2, &feature1, &feature2, clipped, false,
    );
}

/// Adds a contact to the manifold of its normal.
fn add<ManifoldData: Default, ContactData: Default + Copy>(
    manifolds: &mut Vec<ContactManifold<ManifoldData, ContactData>>,
    normal: Vector,
    axes: &Axes,
    contact: &TrackedContact<ContactData>,
    cells: [&VoxelData; 2],
) {
    let same = manifolds
        .iter()
        .position(|manifold| manifold.local_n1.dot(normal) > SAME_NORMAL);
    let at = same.unwrap_or_else(|| {
        let [cell1, cell2] = cells.map(|cell| cell.linear_id.flat_id() as u32);
        let mut manifold = ContactManifold::with_data(cell1, cell2, ManifoldData::default());
        manifold.local_n1 = normal;
        manifold.local_n2 = axes.turn.transpose() * -normal;
        manifolds.push(manifold);
        manifolds.len() - 1
    });
    manifolds[at].points.push(*contact);
}

/// Keeps the closest of the points that count as one, in the place of the first.
pub(super) fn merge_same_points<ManifoldData, ContactData: Copy>(
    manifold: &mut ContactManifold<ManifoldData, ContactData>,
    order: &mut Vec<usize>,
) {
    // Along an axis the contact spreads out in, those that may be the same are next to each other.
    let axis = manifold.local_n1.abs().min_position();
    let points = &mut manifold.points;
    let along = |point: &TrackedContact<ContactData>| point.local_p1[axis];
    order.clear();
    order.extend(0..points.len());
    order.sort_unstable_by(|a, b| {
        let places = along(&points[*a]).total_cmp(&along(&points[*b]));
        places.then(a.cmp(b))
    });
    const GONE: Real = Real::MAX;
    for i in 1..order.len() {
        let at = order[i];
        for &other in order[..i].iter().rev() {
            if along(&points[at]) - along(&points[other]) >= SAME_POINT {
                break;
            }
            let apart = points[at].local_p1.distance_squared(points[other].local_p1);
            if points[other].dist == GONE || apart >= SAME_POINT * SAME_POINT {
                continue;
            }
            let (first, second) = (at.min(other), at.max(other));
            if points[second].dist < points[first].dist {
                points[first] = points[second];
            }
            points[second].dist = GONE;
            if second == at {
                break;
            }
        }
    }
    points.retain(|point| point.dist != GONE);
}
