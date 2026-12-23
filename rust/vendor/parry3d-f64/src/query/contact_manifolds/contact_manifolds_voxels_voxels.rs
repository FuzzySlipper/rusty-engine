use super::contact_manifolds_voxels_composite_shape::point_slack;
use crate::bounding_volume::{Aabb, BoundingVolume};
use crate::math::{IVector, Matrix, Pose, Real, Rotation, Vector};
use crate::query::contact_manifolds::{CanonicalVoxelShape, VoxelsShapeContactManifoldsWorkspace};
use crate::query::{
    ContactManifold, ContactManifoldsWorkspace, TrackedContact, TypedWorkspaceData, WorkspaceData,
};
use crate::shape::{AxisMask, Cuboid, PolygonalFeature, Shape, VoxelData, VoxelType, Voxels};
use alloc::{boxed::Box, vec, vec::Vec};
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
    fn at(&self, point: Vector) -> Vector {
        self.linear + self.angular.cross(point)
    }
}

/// Where to look for contacts: across gaps that end in a ball.
///
/// A gap goes from a point on the first shape to the one facing it on the second, in the first
/// one's frame.
struct Reach {
    center: Vector,
    radius: Real,
}

impl Reach {
    /// All gaps up to `prediction` wide, but for those `motion` does not narrow to `near`.
    ///
    /// A gap `g` narrows by the part of the motion along it, so what matters is
    /// `|g| < near - motion . g / |g|`. Without `near` that is the ball which has `-motion` for a
    /// diameter (Thales), and `near` adds that much around it.
    fn new(prediction: Real, motion: Option<&VoxelsMotion>, middle: Vector) -> Self {
        let everywhere = Self {
            center: Vector::ZERO,
            radius: prediction,
        };
        let Some(motion) = motion else {
            return everywhere;
        };
        let linear = motion.at(middle);
        let closing = Self {
            center: linear * -0.5,
            radius: linear.length() * 0.5 + motion.near + motion.swing,
        };
        if closing.radius < prediction {
            closing
        } else {
            everywhere
        }
    }
}

/// The box a voxel is tested as: it reaches on wherever the voxel has a neighbor.
struct CanonicalBox {
    key: [u32; 2],
    center: Vector,
    half: Vector,
}

struct Cell {
    data: VoxelData,
    kind: VoxelType,
    /// Its box, in [`Side::boxes`].
    canonical: usize,
}

/// The voxels of one shape that may touch the other.
struct Side {
    cells: Vec<Cell>,
    boxes: Vec<CanonicalBox>,
    /// The range of the grid they are in, and where each row of it along X starts in `cells`.
    range: [IVector; 2],
    rows: Vec<u32>,
}

impl Side {
    /// The voxels in `window` with a free face, with boxes that end in `domain`.
    fn new(voxels: &Voxels, window: &Aabb, domain: Aabb) -> Self {
        let bounds = voxels.domain();
        let [mins, maxs] = voxels.voxel_range_intersecting_local_aabb(window);
        let (mins, maxs) = (mins.max(bounds[0]), maxs.min(bounds[1]));
        let mut boxes: Vec<CanonicalBox> = Vec::new();
        let mut cells = Vec::new();
        let chunks = voxels.chunks_in_range(mins, maxs);
        voxels.surface_in_chunks(&chunks, mins, maxs, |data| {
            let shape = CanonicalVoxelShape::in_domain(bounds, &data);
            let known = boxes.iter().position(|a| a.key == shape.workspace_key);
            let canonical = known.unwrap_or_else(|| {
                let (center, cuboid) = shape.cuboid(voxels, &data, domain);
                boxes.push(CanonicalBox {
                    key: shape.workspace_key,
                    center,
                    half: cuboid.half_extents,
                });
                boxes.len() - 1
            });
            cells.push(Cell {
                data,
                kind: data.state.voxel_type(),
                canonical,
            });
        });
        if chunks.len() > 1 {
            cells.sort_unstable_by_key(|cell| {
                let at = cell.data.grid_coords;
                (at.z, at.y, at.x)
            });
        }
        let mut side = Self {
            cells,
            boxes,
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

    /// The voxels whose rows and place in them are in the (semi-open) range of the grid.
    fn within(&self, mins: IVector, maxs: IVector) -> impl Iterator<Item = &Cell> {
        let (mins, maxs) = (mins.max(self.range[0]), maxs.min(self.range[1]));
        (mins.z..maxs.z)
            .flat_map(move |z| (mins.y..maxs.y).map(move |y| (y, z)))
            .flat_map(move |(y, z)| {
                let row = self.row(y, z);
                &self.cells[self.rows[row] as usize..self.rows[row + 1] as usize]
            })
            .filter(move |cell| (mins.x..maxs.x).contains(&cell.data.grid_coords.x))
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
    claimed: bool,
}

const NOT_YET: u32 = u32::MAX;
const APART: u32 = u32::MAX - 1;

/// How alike two normals are that count as one, and how close two points.
const SAME_NORMAL: Real = 1.0 - 1.0e-9;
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
    } = Reach::new(prediction, motion, middle);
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
    let side1 = Side::new(voxels1, &window1, domain(aabb2.transform_by(pos12), aabb1));
    let side2 = Side::new(voxels2, &window2, domain(aabb1.transform_by(&pos21), aabb2));

    // Half the size of a voxel of one in the frame of the other, and with what counts as in it.
    let turned1 = axes.back_abs * radius1;
    let turned2 = axes.turn_abs * radius2;
    let (slack1, slack2) = (point_slack(radius1), point_slack(radius2));
    let (held1, held2) = (radius1 + slack1, radius2 + slack2);
    let slack = slack1.min(slack2).min_element();
    let held = held1 + axes.turn_abs * held2;

    let mut meetings: Vec<Meeting> = Vec::new();
    let mut met = vec![NOT_YET; side1.boxes.len() * side2.boxes.len()];
    let mut points: Vec<Point<ContactData>> = Vec::new();
    let mut clipped = ContactManifold::<(), ContactData>::new();

    for cell1 in &side1.cells {
        let center1 = cell1.data.center;
        let near1_2 = near21 * center1;
        let around = Aabb::from_half_extents(near1_2, turned1 + Vector::splat(reach));
        let [mins, maxs] = voxels2.voxel_range_intersecting_local_aabb(&around);
        for cell2 in side2.within(mins, maxs) {
            // Two faces meet at the corners and edges around them, and an edge meets a face at
            // its ends or at the edges of the face.
            match (cell1.kind, cell2.kind) {
                (VoxelType::Vertex, _) | (_, VoxelType::Vertex) => {}
                (VoxelType::Edge, VoxelType::Edge) => {}
                _ => continue,
            }
            let near = cell2.data.center - near1_2;
            let gap = |between: Vector, sizes: Vector| {
                (between.abs() - sizes).max(Vector::ZERO).length_squared()
            };
            if gap(near, radius2 + turned1) > reach * reach
                || gap(axes.turn * near, radius1 + turned2) > reach * reach
            {
                continue;
            }

            let center2 = pos12 * cell2.data.center;
            let between = center2 - center1;
            let between_2 = axes.turn.transpose() * between;
            if is_beside(&cell1.data, between, radius1 + turned2, slack)
                || is_beside(&cell2.data, -between_2, radius2 + turned1, slack)
            {
                continue;
            }

            let (box1, box2) = (&side1.boxes[cell1.canonical], &side2.boxes[cell2.canonical]);
            let met = &mut met[cell1.canonical * side2.boxes.len() + cell2.canonical];
            if *met == NOT_YET {
                let between = pos12 * box2.center - box1.center;
                *met = match axes.separation(box1.half, box2.half, between, prediction) {
                    Some((apart, normal)) => {
                        meetings.push(Meeting {
                            apart,
                            normal,
                            points: None,
                        });
                        meetings.len() as u32 - 1
                    }
                    None => APART,
                };
            }
            if *met == APART {
                continue;
            }
            let Meeting {
                apart,
                normal,
                points: found,
            } = &mut meetings[*met as usize];
            let normal = *normal;

            // The points of a contact are `normal` times its width apart, and one is only of
            // these voxels if it goes from one to the other.
            if !crosses(between, held, normal, *apart) {
                continue;
            }
            if let Some(motion) = motion {
                let spread = motion.angular.length() * held1.length();
                if *apart + motion.at(center1).dot(normal) - spread > motion.near {
                    continue;
                }
            }

            let (start, count) = *found.get_or_insert_with(|| {
                let start = points.len();
                clip(&axes, pos12, box1, box2, normal, &mut clipped);
                points.extend(clipped.points.drain(..).map(|mut contact| {
                    contact.local_p1 += box1.center;
                    contact.local_p2 += box2.center;
                    Point {
                        claimed: motion.is_some_and(|motion| {
                            let closing = motion.at(contact.local_p1).dot(normal);
                            contact.dist + closing > motion.near
                        }),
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
                point.claimed = true;
                add(
                    manifolds,
                    normal,
                    &axes,
                    contact,
                    [&cell1.data, &cell2.data],
                );
            }
        }
    }
    if manifolds.len() == 1 {
        manifolds.push(ContactManifold::new());
    }
}

/// Whether a voxel of the other shape, `between` away, is past a side of this one that has another
/// voxel on it, or at most by `slack` not yet. The points it would have with this one it has with
/// that neighbor. `sizes` are those of both.
fn is_beside(voxel: &VoxelData, between: Vector, sizes: Vector, slack: Real) -> bool {
    let free = voxel.state.free_faces();
    let sides = [
        (AxisMask::X_POS, AxisMask::X_NEG),
        (AxisMask::Y_POS, AxisMask::Y_NEG),
        (AxisMask::Z_POS, AxisMask::Z_NEG),
    ];
    let overlap = sizes - between.abs();
    (0..3).any(|axis| {
        let (up, down) = sides[axis];
        let side = if between[axis] > 0.0 { up } else { down };
        overlap[axis].abs() <= slack && !free.contains(side)
    })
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
    let points = &mut manifolds[at].points;
    let known = points
        .iter_mut()
        .find(|point| point.local_p1.distance_squared(contact.local_p1) < SAME_POINT * SAME_POINT);
    match known {
        Some(point) if contact.dist < point.dist => *point = *contact,
        Some(_) => {}
        None => points.push(*contact),
    }
}
