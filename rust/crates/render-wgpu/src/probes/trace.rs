//! Ray tracing for the probe bake: a tree over each mesh's triangles in the
//! mesh's own space, kept while a part draws the mesh, the cells of a mesh of
//! cubes (`cubes.rs`) and of a voxel volume (`cells.rs`), and a tree over the
//! parts of a batch; the sky a missed ray sees; and the direct light a hit receives through shadow rays.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::sync::Arc;

use glam::{Mat3, Mat4, Vec3, Vec3A};
use svc_cube_faces::{CubeShape, PackedFace};

use super::bake::parallel;
use super::cells::{self, Cells};
use super::cubes::{self, Cubes};
use super::{LEAF, LIGHT_ROW, SURFACE_OFFSET};
use crate::tables::{CellLook, Look};

#[derive(Clone, Copy)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// A leaf's first item, or an interior node's left child (the right
    /// follows it).
    start: u32,
    /// Items in a leaf; 0 for an interior node.
    count: u32,
}

/// Places a split may fall at, along an axis.
const BINS: usize = 12;
/// A node this deep splits its items in halves, so that no tree is deeper
/// than the walk's stack.
const DEEP: u32 = 32;
const STACK: usize = 64;

/// The bounds of some boxes.
#[derive(Clone, Copy)]
struct Extent {
    min: Vec3,
    max: Vec3,
}

impl Extent {
    const EMPTY: Self = Self {
        min: Vec3::splat(f32::MAX),
        max: Vec3::splat(f32::MIN),
    };

    fn include(&mut self, min: Vec3, max: Vec3) {
        self.min = self.min.min(min);
        self.max = self.max.max(max);
    }

    fn half_area(&self) -> f32 {
        let size = (self.max - self.min).max(Vec3::ZERO);
        size.x * size.y + size.y * size.z + size.z * size.x
    }
}

/// The nodes over `boxes`, the root first (none over none), and the boxes in the order the
/// leaves name them. A node splits where the two halves' areas, by the items
/// in each, promise a ray the least to visit.
fn tree_over(boxes: &[(Vec3, Vec3)], leaf: usize) -> (Vec<Node>, Vec<u32>) {
    let centre = |item: &u32| {
        let (min, max) = boxes[*item as usize];
        min + max
    };
    if boxes.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut order: Vec<u32> = (0..boxes.len() as u32).collect();
    let mut nodes = vec![Node {
        min: Vec3::ZERO,
        max: Vec3::ZERO,
        start: 0,
        count: 0,
    }];
    let mut pending = vec![(0_usize, 0..boxes.len(), 0_u32)];
    while let Some((node, range, depth)) = pending.pop() {
        let items = &mut order[range.clone()];
        let (mut bounds, mut centres) = (Extent::EMPTY, Extent::EMPTY);
        for item in items.iter() {
            let (min, max) = boxes[*item as usize];
            bounds.include(min, max);
            centres.include(min + max, min + max);
        }
        nodes[node].min = bounds.min;
        nodes[node].max = bounds.max;
        let size = centres.max - centres.min;
        if items.len() <= leaf || size.max_element() <= 0.0 {
            nodes[node].start = range.start as u32;
            nodes[node].count = items.len() as u32;
            continue;
        }
        let split = (depth < DEEP)
            .then(|| cheapest_split(items, boxes, &centres))
            .flatten();
        let left_items = match split {
            Some((axis, at)) => {
                let bin = bin_along(axis, &centres);
                let mut left = 0;
                for index in 0..items.len() {
                    if bin(centre(&items[index])) < at {
                        items.swap(left, index);
                        left += 1;
                    }
                }
                left
            }
            None => {
                let axis = size.max_position();
                let half = items.len() / 2;
                items.select_nth_unstable_by(half, |a, b| {
                    centre(a)[axis].total_cmp(&centre(b)[axis])
                });
                half
            }
        };
        let middle = range.start + left_items;
        let left = nodes.len();
        nodes.extend([nodes[node]; 2]);
        nodes[node].start = left as u32;
        nodes[node].count = 0;
        pending.push((left, range.start..middle, depth + 1));
        pending.push((left + 1, middle..range.end, depth + 1));
    }
    (nodes, order)
}

/// Which of the `BINS` along `axis` a centre falls in.
fn bin_along(axis: usize, centres: &Extent) -> impl Fn(Vec3) -> usize {
    let first = centres.min[axis];
    let scale = BINS as f32 / (centres.max[axis] - first);
    move |centre| (((centre[axis] - first) * scale) as usize).min(BINS - 1)
}

/// The axis and bin to split at; `None` when every split leaves a side empty.
fn cheapest_split(
    items: &[u32],
    boxes: &[(Vec3, Vec3)],
    centres: &Extent,
) -> Option<(usize, usize)> {
    let mut best: Option<(f32, usize, usize)> = None;
    for axis in 0..3 {
        if centres.max[axis] <= centres.min[axis] {
            continue;
        }
        let bin = bin_along(axis, centres);
        let mut bins = [(Extent::EMPTY, 0_u32); BINS];
        for item in items {
            let (min, max) = boxes[*item as usize];
            let (extent, count) = &mut bins[bin(min + max)];
            extent.include(min, max);
            *count += 1;
        }
        // Each side's area by its items, from the far end and then the near.
        let mut beyond = [0.0_f32; BINS];
        let (mut extent, mut count) = (Extent::EMPTY, 0);
        for at in (1..BINS).rev() {
            extent.include(bins[at].0.min, bins[at].0.max);
            count += bins[at].1;
            beyond[at] = if count == 0 {
                f32::INFINITY
            } else {
                extent.half_area() * count as f32
            };
        }
        (extent, count) = (Extent::EMPTY, 0);
        for at in 1..BINS {
            extent.include(bins[at - 1].0.min, bins[at - 1].0.max);
            count += bins[at - 1].1;
            let cost = extent.half_area() * count as f32 + beyond[at];
            if count > 0 && cost.is_finite() && best.is_none_or(|(least, ..)| cost < least) {
                best = Some((cost, axis, at));
            }
        }
    }
    best.map(|(_, axis, at)| (axis, at))
}

/// Visit the leaves the ray enters before `nearest`, the nearer first.
/// `visit` shortens `nearest` to what it hits and answers whether the ray is
/// done.
fn walk(
    nodes: &[Node],
    origin: Vec3,
    direction: Vec3,
    nearest: &mut f32,
    mut visit: impl FnMut(Range<usize>, &mut f32) -> bool,
) {
    // Along an axis the ray does not move on, a box's faces are far away on
    // either side of it, or it runs in one.
    let (origin, direction) = (Vec3A::from(origin), Vec3A::from(direction));
    let inverse = (direction.abs().max(Vec3A::splat(1e-20)))
        .copysign(direction)
        .recip();
    let enter = |node: u32, nearest: f32| {
        let node = &nodes[node as usize];
        let a = (Vec3A::from(node.min) - origin) * inverse;
        let b = (Vec3A::from(node.max) - origin) * inverse;
        let near = a.min(b).max_element().max(0.0);
        let far = a.max(b).min_element().min(nearest);
        (near <= far).then_some(near)
    };
    let mut stack = [(0_u32, 0.0_f32); STACK];
    let mut depth = usize::from(!nodes.is_empty() && enter(0, *nearest).is_some());
    while depth > 0 {
        depth -= 1;
        let (node, entered) = stack[depth];
        if entered > *nearest {
            continue;
        }
        let Node { start, count, .. } = nodes[node as usize];
        if count > 0 {
            if visit(start as usize..(start + count) as usize, nearest) {
                return;
            }
            continue;
        }
        // The nearer child comes off the stack first.
        let (left, right) = (enter(start, *nearest), enter(start + 1, *nearest));
        let mut push = |node, entered: Option<f32>| {
            if let Some(entered) = entered {
                stack[depth] = (node, entered);
                depth += 1;
            }
        };
        if matches!((left, right), (Some(left), Some(right)) if left <= right) {
            push(start + 1, right);
            push(start, left);
        } else {
            push(start, left);
            push(start + 1, right);
        }
    }
}

/// A triangle: a corner and the two edges from it.
pub(super) type Corners = [Vec3; 3];

/// The tree over a mesh's triangles, in the mesh's own space.
pub(super) struct MeshTree {
    nodes: Vec<Node>,
    triangles: Vec<Corners>,
}

impl MeshTree {
    /// `None` without a triangle that has an area.
    pub fn over(triangles: impl Iterator<Item = [Vec3; 3]>) -> Option<Self> {
        let triangles: Vec<Corners> = triangles
            .map(|[a, b, c]| [a, b - a, c - a])
            .filter(|[_, e1, e2]| e1.cross(*e2).length_squared() > 0.0)
            .collect();
        if triangles.is_empty() {
            return None;
        }
        let boxes: Vec<_> = triangles
            .iter()
            .map(|[a, e1, e2]| {
                let (b, c) = (*a + *e1, *a + *e2);
                (a.min(b).min(c), a.max(b).max(c))
            })
            .collect();
        let (nodes, order) = tree_over(&boxes, LEAF);
        let triangles = order.iter().map(|item| triangles[*item as usize]).collect();
        Some(Self { nodes, triangles })
    }

    /// The same triangles moved by `model`.
    fn moved(&self, model: &Mat4) -> Option<Self> {
        Self::over(self.triangles.iter().map(|[a, e1, e2]| {
            [*a, *a + *e1, *a + *e2].map(|corner| model.transform_point3(corner))
        }))
    }
}

/// Nothing nearer to where a ray starts is met: a probe on a surface sees
/// what lies on either side of it, whichever side it rounds to.
pub(super) const NEAREST: f32 = 1e-4;

/// Möller–Trumbore, both faces. An edge-on triangle divides by zero, and
/// what comes of that is within no bounds.
fn intersect([a, e1, e2]: &Corners, origin: Vec3, direction: Vec3) -> Option<f32> {
    let p = direction.cross(*e2);
    let inverse = 1.0 / e1.dot(p);
    let s = origin - *a;
    let u = s.dot(p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(*e1);
    let v = direction.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = e2.dot(q) * inverse;
    (distance > NEAREST).then_some(distance)
}

/// A mesh as rays meet it.
#[derive(Clone)]
pub(super) enum Mesh {
    Tree(Arc<MeshTree>),
    Cubes(Arc<Cubes>),
}

impl Mesh {
    /// `None` without a triangle that has an area.
    pub fn over(triangles: impl Iterator<Item = [Vec3; 3]>) -> Option<Self> {
        MeshTree::over(triangles).map(|tree| Self::Tree(Arc::new(tree)))
    }

    /// `None` without a face.
    pub fn cubes(shape: CubeShape, runs: &[&[PackedFace]]) -> Option<Self> {
        Cubes::of(shape, runs).map(|cubes| Self::Cubes(Arc::new(cubes)))
    }

    /// What a part of it is, given the look of each of its runs.
    pub fn solid(self, looks: &Arc<[CellLook]>) -> Solid {
        match self {
            Self::Tree(tree) if looks[0].blended => {
                Solid::TintedMesh(tree, looks[0].shadow_transmission)
            }
            Self::Tree(tree) => Solid::Mesh(tree, looks[0].look),
            Self::Cubes(cubes) => Solid::Cubes(cubes, looks.clone()),
        }
    }
}

/// The meshes the last batch read, by what names a mesh's ranges of
/// triangles. One no part draws any more goes with the next batch.
pub(super) struct MeshTrees<K>(HashMap<K, Option<Mesh>>);

impl<K> Default for MeshTrees<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: Clone + Eq + Hash + Send> MeshTrees<K> {
    /// Keep the trees `parts` draw and forget the others. Returns the first
    /// part of each mesh that has none yet.
    pub fn keep<'a, P>(
        &mut self,
        parts: impl Iterator<Item = &'a P>,
        key: impl Fn(&P) -> K,
    ) -> Vec<(K, &'a P)> {
        let mut had = std::mem::take(&mut self.0);
        let mut missing = HashMap::new();
        for part in parts {
            let key = key(part);
            if let Some(tree) = had.remove(&key) {
                self.0.insert(key, tree);
            } else if !self.0.contains_key(&key) {
                missing.entry(key).or_insert(part);
            }
        }
        missing.into_iter().collect()
    }

    pub fn insert(&mut self, key: K, mesh: Option<Mesh>) {
        self.0.insert(key, mesh);
    }

    /// Build what is `missing` on the bake's threads.
    pub fn build<P: Sync>(
        &mut self,
        missing: Vec<(K, &P)>,
        read: impl Fn(&P) -> Option<Mesh> + Sync,
    ) {
        let mut built: Vec<_> = missing
            .into_iter()
            .map(|(key, part)| (key, part, None))
            .collect();
        parallel(&mut built, |(_, part, built)| *built = read(part));
        for (key, _, mesh) in built {
            self.insert(key, mesh);
        }
    }

    pub fn get(&self, key: &K) -> Option<Mesh> {
        self.0.get(key)?.clone()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// What a ray meets of a part, in the part's own space.
#[derive(Clone)]
pub(super) enum Solid {
    /// Triangles of one look.
    Mesh(Arc<MeshTree>, Look),
    /// Blended stained-glass triangles that transmit coloured sunlight without
    /// blocking opaque or bounce rays.
    TintedMesh(Arc<MeshTree>, Vec3),
    /// A mesh of cubes' faces, and the look of each of its runs.
    Cubes(Arc<Cubes>, Arc<[CellLook]>),
    /// A voxel volume's cells, and the look of each of its materials.
    Cells(Arc<Cells>, Arc<[CellLook]>),
}

/// Where a part is.
#[derive(Clone, Copy)]
pub(super) struct Placed {
    pub model: Mat4,
    /// Of a mesh of one look.
    pub two_sided: bool,
}

struct Part {
    solid: Solid,
    placed: Placed,
    /// The box around it in its own space.
    local: (Vec3, Vec3),
    /// From the world into its own space.
    inverse: Mat4,
    mirrored: bool,
}

/// What of a part a ray met.
enum Side<'a> {
    Triangle(&'a Corners, Look),
    Face(cubes::Met, CellLook),
    Cell(cells::Met, CellLook),
}

impl Part {
    /// `None` where nothing of it has an area.
    fn new(solid: Solid, mut placed: Placed) -> Option<Self> {
        let mut inverse = placed.model.inverse();
        let mut solid = solid;
        if !inverse.is_finite() {
            // A part scaled flat has no way back into its own space: a mesh's
            // triangles are placed instead. Cubes and volumes are not scaled
            // flat.
            solid = match solid {
                Solid::Mesh(tree, look) => Solid::Mesh(Arc::new(tree.moved(&placed.model)?), look),
                Solid::TintedMesh(tree, tint) => {
                    Solid::TintedMesh(Arc::new(tree.moved(&placed.model)?), tint)
                }
                _ => return None,
            };
            placed.model = Mat4::IDENTITY;
            inverse = Mat4::IDENTITY;
        }
        let local = match &solid {
            Solid::Mesh(tree, _) | Solid::TintedMesh(tree, _) => {
                (tree.nodes[0].min, tree.nodes[0].max)
            }
            Solid::Cubes(cubes, _) => cubes.bounds(),
            Solid::Cells(cells, _) => cells.bounds()?,
        };
        Some(Self {
            mirrored: placed.model.determinant() < 0.0,
            solid,
            placed,
            local,
            inverse,
        })
    }

    /// Its world box.
    fn bounds(&self) -> (Vec3, Vec3) {
        let (min, max) = self.local;
        let centre = (self.placed.model).transform_point3((min + max) * 0.5);
        let half = (max - min) * 0.5;
        let axes = Mat3::from_mat4(self.placed.model);
        let half =
            axes.x_axis.abs() * half.x + axes.y_axis.abs() * half.y + axes.z_axis.abs() * half.z;
        // What rounding may have taken.
        let half = half + (centre.abs() + half) * 1e-6;
        (centre - half, centre + half)
    }

    /// An order by what the parts are. Those it calls equal are alike in all
    /// a ray can meet.
    fn cmp(&self, other: &Self) -> Ordering {
        let cmp_look = |a: &Look, b: &Look| {
            by_value(
                a.albedo.to_array().into_iter().chain(a.emission.to_array()),
                b.albedo.to_array().into_iter().chain(b.emission.to_array()),
            )
        };
        let cmp_cells = |a: &[CellLook], b: &[CellLook]| {
            a.len().cmp(&b.len()).then_with(|| {
                for (a, b) in a.iter().zip(b.iter()) {
                    let order = cmp_look(&a.look, &b.look)
                        .then_with(|| {
                            by_value(
                                a.shadow_transmission.to_array().into_iter(),
                                b.shadow_transmission.to_array().into_iter(),
                            )
                        })
                        .then_with(|| a.blended.cmp(&b.blended))
                        .then_with(|| a.two_sided.cmp(&b.two_sided));
                    if order.is_ne() {
                        return order;
                    }
                }
                Ordering::Equal
            })
        };
        let rank = |s: &Solid| match s {
            Solid::Mesh(..) => 0u8,
            Solid::TintedMesh(..) => 1,
            Solid::Cubes(..) => 2,
            Solid::Cells(..) => 3,
        };
        by_value(
            self.placed.model.to_cols_array().into_iter(),
            other.placed.model.to_cols_array().into_iter(),
        )
        .then_with(|| self.placed.two_sided.cmp(&other.placed.two_sided))
        .then_with(|| rank(&self.solid).cmp(&rank(&other.solid)))
        .then_with(|| match (&self.solid, &other.solid) {
            (Solid::Mesh(own, own_look), Solid::Mesh(others, other_look)) => {
                cmp_look(own_look, other_look).then_with(|| {
                    if Arc::ptr_eq(own, others) {
                        return Ordering::Equal;
                    }
                    let (own, others) = (&own.triangles, &others.triangles);
                    (own.len().cmp(&others.len()))
                        .then_with(|| by_value(numbers(own), numbers(others)))
                })
            }
            (Solid::TintedMesh(own, own_tint), Solid::TintedMesh(others, other_tint)) => by_value(
                own_tint.to_array().into_iter(),
                other_tint.to_array().into_iter(),
            )
            .then_with(|| {
                if Arc::ptr_eq(own, others) {
                    return Ordering::Equal;
                }
                let (own, others) = (&own.triangles, &others.triangles);
                (own.len().cmp(&others.len())).then_with(|| by_value(numbers(own), numbers(others)))
            }),
            (Solid::Cubes(own, own_looks), Solid::Cubes(others, other_looks)) => {
                cmp_cells(own_looks, other_looks).then_with(|| {
                    if Arc::ptr_eq(own, others) {
                        return Ordering::Equal;
                    }
                    own.cmp(others)
                })
            }
            (Solid::Cells(own, own_looks), Solid::Cells(others, other_looks)) => {
                cmp_cells(own_looks, other_looks).then_with(|| {
                    if Arc::ptr_eq(own, others) {
                        return Ordering::Equal;
                    }
                    own.cmp(others)
                })
            }
            _ => unreachable!("variants already ordered by rank"),
        })
    }

    fn is_tinted(&self) -> bool {
        match &self.solid {
            Solid::Mesh(..) => false,
            Solid::TintedMesh(_, tint) => tint.max_element() > 0.0,
            Solid::Cubes(_, looks) | Solid::Cells(_, looks) => looks
                .iter()
                .any(|cell| cell.shadow_transmission.max_element() > 0.0),
        }
    }

    /// The nearest it is met before `nearest`, which becomes the distance
    /// there, or with `any` one place.
    fn trace(
        &self,
        origin: Vec3,
        direction: Vec3,
        nearest: &mut f32,
        any: bool,
    ) -> Option<Side<'_>> {
        // Not made a unit vector again, so a distance in its own space is one
        // in the world.
        let origin = self.inverse.transform_point3(origin);
        let direction = self.inverse.transform_vector3(direction);
        match &self.solid {
            Solid::Mesh(tree, look) => {
                let mut best = None;
                walk(&tree.nodes, origin, direction, nearest, |leaf, nearest| {
                    for triangle in &tree.triangles[leaf] {
                        if let Some(distance) = intersect(triangle, origin, direction) {
                            if distance < *nearest {
                                *nearest = distance;
                                best = Some(triangle);
                                if any {
                                    return true;
                                }
                            }
                        }
                    }
                    false
                });
                best.map(|triangle| Side::Triangle(triangle, *look))
            }
            Solid::TintedMesh(..) => None,
            Solid::Cubes(cubes, looks) => {
                let met = cubes.trace(origin, direction, *nearest, looks)?;
                *nearest = met.distance;
                let look = looks[cubes.run(&met)];
                Some(Side::Face(met, look))
            }
            Solid::Cells(cells, looks) => {
                let met = cells.trace(origin, direction, *nearest, looks)?;
                *nearest = met.distance;
                let look = cells.look(&met, looks);
                Some(Side::Cell(met, look))
            }
        }
    }

    /// Product of sunlight transmittance across every tinted-shadow face of
    /// this part crossed within `limit`.
    fn trace_tint(&self, origin: Vec3, direction: Vec3, limit: f32) -> Vec3 {
        let origin = self.inverse.transform_point3(origin);
        let direction = self.inverse.transform_vector3(direction);
        match &self.solid {
            Solid::Mesh(..) => Vec3::ONE,
            Solid::TintedMesh(tree, tint) => {
                if tint.max_element() <= 0.0 {
                    return Vec3::ONE;
                }
                let mut trans = Vec3::ONE;
                let mut lim = limit;
                walk(&tree.nodes, origin, direction, &mut lim, |leaf, _| {
                    for triangle in &tree.triangles[leaf] {
                        if let Some(distance) = intersect(triangle, origin, direction) {
                            if distance < limit {
                                let outward = triangle[1].cross(triangle[2]);
                                let outward = if self.mirrored { -outward } else { outward };
                                if self.placed.two_sided || outward.dot(direction) > 0.0 {
                                    trans *= *tint;
                                    if trans.max_element() <= 0.002 {
                                        trans = Vec3::ZERO;
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                    false
                });
                trans
            }
            Solid::Cubes(cubes, looks) => cubes.trace_tint(origin, direction, limit, looks),
            Solid::Cells(cells, looks) => cells.trace_tint(origin, direction, limit, looks),
        }
    }

    /// A direction out of it, in the world.
    fn outward(&self, normal: Vec3) -> Vec3 {
        Mat3::from_mat4(self.inverse).transpose() * normal
    }

    /// Its hit where a ray met `side` of it at `distance`.
    fn hit(&self, side: &Side, distance: f32) -> Hit {
        let (normal, look, two_sided) = match side {
            Side::Triangle([_, e1, e2], look) => {
                let model = &self.placed.model;
                let normal = (model.transform_vector3(*e1)).cross(model.transform_vector3(*e2));
                // A mirrored part winds the other way.
                let normal = if self.mirrored { -normal } else { normal };
                (normal, look, self.placed.two_sided)
            }
            Side::Face(met, look) => (self.outward(met.normal()), &look.look, look.two_sided),
            Side::Cell(met, look) => (self.outward(met.normal()), &look.look, look.two_sided),
        };
        Hit {
            distance,
            normal: normal.normalize_or_zero(),
            albedo: look.albedo,
            emission: look.emission,
            two_sided,
        }
    }
}

fn numbers(triangles: &[Corners]) -> impl Iterator<Item = f32> + '_ {
    (triangles.iter().flatten()).flat_map(|corner| corner.to_array())
}

/// The order of two lists of as many numbers.
fn by_value(a: impl Iterator<Item = f32>, b: impl Iterator<Item = f32>) -> Ordering {
    (a.zip(b))
        .map(|(a, b)| a.total_cmp(&b))
        .find(|order| order.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// What a ray met.
pub(super) struct Hit {
    pub distance: f32,
    /// Unit normal of the side the surface faces.
    pub normal: Vec3,
    pub albedo: Vec3,
    pub emission: Vec3,
    pub two_sided: bool,
}

/// What a batch traces: the parts, and the tree over their boxes.
pub(super) struct Scene {
    nodes: Vec<Node>,
    parts: Vec<Part>,
    has_tinted: bool,
}

impl Scene {
    /// The parts may come in any order: of two surfaces in one place the
    /// tree's order decides which a ray meets, and that is by what they are,
    /// so that a scene bakes the same however it was put together.
    pub fn new(parts: impl Iterator<Item = (Solid, Placed)>) -> Self {
        let mut parts: Vec<Part> = parts
            .filter_map(|(solid, placed)| Part::new(solid, placed))
            .collect();
        parts.sort_unstable_by(Part::cmp);
        let boxes: Vec<_> = parts.iter().map(Part::bounds).collect();
        let (nodes, order) = tree_over(&boxes, 1);
        let mut parts: Vec<_> = parts.into_iter().map(Some).collect();
        let parts: Vec<Part> = (order.iter())
            .filter_map(|item| parts[*item as usize].take())
            .collect();
        let has_tinted = parts.iter().any(Part::is_tinted);
        Self {
            nodes,
            parts,
            has_tinted,
        }
    }

    /// The triangles of every mesh's part.
    pub fn triangles(&self) -> usize {
        (self.parts.iter())
            .map(|part| match &part.solid {
                Solid::Mesh(tree, _) | Solid::TintedMesh(tree, _) => tree.triangles.len(),
                Solid::Cubes(cubes, _) => cubes.faces() * 2,
                Solid::Cells(..) => 0,
            })
            .sum()
    }

    /// The box around every part, if there is one.
    pub fn bounds(&self) -> Option<[Vec3; 2]> {
        self.nodes.first().map(|root| [root.min, root.max])
    }

    /// A ray can leave everything behind within this distance.
    pub fn horizon(&self) -> f32 {
        (self.nodes.first()).map_or(0.0, |root| (root.max - root.min).length() * 2.0) + 1.0
    }

    /// The nearest hit along the ray before `limit`, or with `any` one hit.
    pub fn trace(&self, origin: Vec3, direction: Vec3, limit: f32, any: bool) -> Option<Hit> {
        let mut nearest = limit;
        let mut best: Option<(&Part, Side)> = None;
        walk(
            &self.nodes,
            origin,
            direction,
            &mut nearest,
            |parts, nearest| {
                for part in &self.parts[parts] {
                    if let Some(side) = part.trace(origin, direction, nearest, any) {
                        best = Some((part, side));
                        if any {
                            return true;
                        }
                    }
                }
                false
            },
        );
        best.map(|(part, side)| part.hit(&side, nearest))
    }

    /// Sunlight transmittance along the ray before `limit`: zero if any opaque
    /// surface blocks it, else the product of every tinted-shadow caster
    /// crossed.
    pub fn sun_transmittance(&self, origin: Vec3, direction: Vec3, limit: f32) -> Vec3 {
        if self.trace(origin, direction, limit, true).is_some() {
            return Vec3::ZERO;
        }
        if !self.has_tinted {
            return Vec3::ONE;
        }
        let mut trans = Vec3::ONE;
        let mut lim = limit;
        walk(&self.nodes, origin, direction, &mut lim, |parts, _| {
            for part in &self.parts[parts] {
                if part.is_tinted() {
                    trans *= part.trace_tint(origin, direction, limit);
                    if trans.max_element() <= 0.002 {
                        trans = Vec3::ZERO;
                        return true;
                    }
                }
            }
            false
        });
        trans
    }
}

/// The sky's radiance along a direction: the ambient and hemisphere rows,
/// and the sky light's harmonics as radiance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sky {
    pub uniform: Vec3,
    /// Hemisphere: radiance a + b·y.
    pub a: Vec3,
    pub b: Vec3,
    /// The sky light's nine irradiance coefficients divided by the band
    /// factors, so their sum is radiance, scaled by its intensity.
    pub harmonics: Option<[Vec3; 9]>,
}

impl Sky {
    pub const NONE: Self = Self {
        uniform: Vec3::ZERO,
        a: Vec3::ZERO,
        b: Vec3::ZERO,
        harmonics: None,
    };

    pub fn radiance(&self, d: Vec3) -> Vec3 {
        let mut radiance = self.uniform + self.a + self.b * d.y;
        if let Some(c) = &self.harmonics {
            radiance += c[0] * 0.282_095
                + c[1] * (0.488_603 * d.y)
                + c[2] * (0.488_603 * d.z)
                + c[3] * (0.488_603 * d.x)
                + c[4] * (1.092_548 * d.x * d.y)
                + c[5] * (1.092_548 * d.y * d.z)
                + c[6] * (0.315_392 * (3.0 * d.z * d.z - 1.0))
                + c[7] * (1.092_548 * d.x * d.z)
                + c[8] * (0.546_274 * (d.x * d.x - d.y * d.y));
        }
        radiance.max(Vec3::ZERO)
    }
}

fn distance_attenuation(distance: f32, range: f32, decay: f32) -> f32 {
    let mut falloff = 1.0 / distance.powf(decay).max(0.01);
    if range > 0.0 {
        let ratio = distance / range;
        let window = (1.0 - ratio.powi(4)).clamp(0.0, 1.0);
        falloff *= window * window;
    }
    falloff
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What of a directional, point or spot row's light arrives somewhere: the
/// direction it is from, how far off its lamp is, and the irradiance of a
/// surface there that faces it. `None` out of its reach.
pub(super) fn arriving(
    row: &[f32; LIGHT_ROW],
    horizon: f32,
    position: Vec3,
) -> Option<(Vec3, f32, Vec3)> {
    let kind = row[3] as u32;
    let color = Vec3::new(row[0], row[1], row[2]);
    match kind {
        2 => {
            let direction = -Vec3::new(row[8], row[9], row[10]).normalize_or_zero();
            Some((direction, horizon, color))
        }
        3 | 4 => {
            let to_light = Vec3::new(row[4], row[5], row[6]) - position;
            let distance = to_light.length();
            let range = row[7];
            if range > 0.0 && distance >= range {
                return None;
            }
            let direction = to_light / distance.max(1e-6);
            let mut attenuation = distance_attenuation(distance, range, row[11]);
            if kind == 4 {
                let axis = Vec3::new(row[8], row[9], row[10]).normalize_or_zero();
                attenuation *= smoothstep(row[12], row[13], (-direction).dot(axis));
            }
            (attenuation > 0.0).then_some((direction, distance, color * attenuation))
        }
        _ => None,
    }
}

/// Direct irradiance at a surface from the directional, point and spot rows,
/// each through a shadow ray.
pub(super) fn direct(
    scene: &Scene,
    rows: &[f32],
    horizon: f32,
    position: Vec3,
    normal: Vec3,
) -> Vec3 {
    let origin = position + normal * SURFACE_OFFSET;
    let mut sum = Vec3::ZERO;
    for row in rows.as_chunks::<LIGHT_ROW>().0 {
        let Some((direction, distance, light)) = arriving(row, horizon, position) else {
            continue;
        };
        let facing = normal.dot(direction);
        if facing <= 0.0 {
            continue;
        }
        let between = distance - SURFACE_OFFSET;
        let kind = row[3] as u32;
        if kind == 2 {
            let vis = scene.sun_transmittance(origin, direction, between);
            if vis.max_element() > 0.0 {
                sum += light * vis * facing;
            }
        } else if scene.trace(origin, direction, between, true).is_none() {
            sum += light * facing;
        }
    }
    sum
}

/// `count` directions spread evenly over the sphere.
pub(super) fn fibonacci(count: u32) -> Vec<Vec3> {
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    (0..count)
        .map(|i| {
            let y = 1.0 - (i as f32 + 0.5) * 2.0 / count as f32;
            let r = (1.0 - y * y).max(0.0).sqrt();
            let phi = i as f32 * golden;
            Vec3::new(phi.cos() * r, y, phi.sin() * r)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use glam::{EulerRot, Quat};

    use super::*;

    /// A lopsided shape, so that a side taken for another shows.
    fn shape() -> Vec<[Vec3; 3]> {
        let corners = [
            Vec3::new(-1.0, -0.5, -1.0),
            Vec3::new(1.5, -0.5, -0.5),
            Vec3::new(0.0, -0.5, 2.0),
            Vec3::new(0.25, 1.5, 0.0),
        ];
        // Each side wound to face outwards.
        [[0, 1, 2], [0, 3, 1], [1, 3, 2], [2, 3, 0]]
            .map(|side| side.map(|corner| corners[corner]))
            .to_vec()
    }

    fn scene(triangles: Vec<[Vec3; 3]>, model: Mat4) -> Scene {
        let tree = MeshTree::over(triangles.into_iter()).map(Arc::new);
        let look = Look {
            albedo: Vec3::ONE,
            emission: Vec3::ZERO,
        };
        let placed = Placed {
            model,
            two_sided: false,
        };
        Scene::new((tree.into_iter()).map(|tree| (Solid::Mesh(tree, look), placed)))
    }

    /// Where rays towards the shape from all around it hit, and what they hit
    /// faces, the part placed by its model and its triangles placed instead.
    fn assert_hits_as_placed(model: Mat4) -> usize {
        let mirrored = model.determinant() < 0.0;
        let placed = (shape().into_iter())
            .map(|side| side.map(|corner| model.transform_point3(corner)))
            .map(|[a, b, c]| if mirrored { [a, c, b] } else { [a, b, c] })
            .collect();
        let placed = scene(placed, Mat4::IDENTITY);
        let part = scene(shape(), model);
        let centre = model.transform_point3(Vec3::ZERO);
        let mut hits = 0;
        for from in fibonacci(200) {
            for aside in [Vec3::ZERO, Vec3::X * 0.3, Vec3::new(-0.2, 0.4, 0.1)] {
                let origin = centre + from * 20.0 + aside;
                let direction = -from;
                let (a, b) = (
                    part.trace(origin, direction, 100.0, false),
                    placed.trace(origin, direction, 100.0, false),
                );
                assert_eq!(a.is_some(), b.is_some(), "{model} from {from}");
                let any = part.trace(origin, direction, 100.0, true);
                assert_eq!(any.is_some(), a.is_some());
                if let (Some(a), Some(b)) = (a, b) {
                    assert!((a.distance - b.distance).abs() < 1e-3, "{model} {from}");
                    assert!(a.normal.dot(b.normal) > 0.999, "{model} {from}");
                    // A closed shape shows its outside, however it is placed.
                    assert!(a.normal.dot(direction) <= 0.0, "{model} {from}");
                    let before = part.trace(origin, direction, a.distance - 0.01, true);
                    assert!(before.is_none(), "{model} {from}");
                    hits += 1;
                }
            }
        }
        hits
    }

    #[test]
    fn a_part_is_hit_where_its_triangles_are_however_it_is_scaled_turned_or_mirrored() {
        let turn = Quat::from_euler(EulerRot::YXZ, 0.7, -0.4, 1.1);
        let at = Vec3::new(30.0, -4.0, 12.0);
        for scale in [
            Vec3::ONE,
            Vec3::splat(0.01),
            Vec3::new(4.0, 0.3, 1.5),
            Vec3::new(-1.0, 1.0, 1.0),
            Vec3::new(-2.0, 0.5, -1.0),
            Vec3::new(-0.4, -3.0, -1.0),
        ] {
            let model = Mat4::from_scale_rotation_translation(scale, turn, at);
            let hits = assert_hits_as_placed(model);
            assert!(hits > 60 || scale.x == 0.01, "{scale}: {hits}");
            // Stretched by its parent after it was turned, so sheared.
            let sheared = Mat4::from_scale(Vec3::new(1.0, 2.5, 0.6)) * model;
            assert_hits_as_placed(sheared);
        }
    }

    /// Two surfaces in one place, a part that is there twice, and a mesh that
    /// differs from another in one corner only.
    #[test]
    fn what_a_ray_meets_does_not_depend_on_the_order_of_the_parts() {
        let tree = |tip: f32| {
            let mut sides = shape();
            sides[3][2].y += tip;
            MeshTree::over(sides.into_iter())
                .map(Arc::new)
                .expect("a shape")
        };
        let same = tree(0.0);
        let trees = [same.clone(), same, tree(0.0), tree(0.0), tree(0.01)];
        let parts: Vec<_> = (trees.iter().enumerate())
            .flat_map(|(at, tree)| {
                let look = Look {
                    albedo: Vec3::splat(if at == 1 || at == 2 { 0.7 } else { 0.2 }),
                    emission: Vec3::X * (at / 4) as f32,
                };
                let placed = move |x: f32| Placed {
                    model: Mat4::from_translation(Vec3::X * x),
                    two_sided: at == 1,
                };
                [0.0, 1.0, 5.0].map(|x| (Solid::Mesh(tree.clone(), look), placed(x)))
            })
            .collect();
        let met = |step: usize, reversed: bool| {
            let mut mixed: Vec<_> = (0..parts.len())
                .map(|at| parts[at * step % parts.len()].clone())
                .collect();
            if reversed {
                mixed.reverse();
            }
            let scene = Scene::new(mixed.into_iter());
            (fibonacci(400).into_iter())
                .map(|direction| {
                    let hit = scene.trace(-direction * 9.0, direction, 50.0, false);
                    hit.map(|hit| {
                        let Hit {
                            distance,
                            normal,
                            albedo,
                            emission,
                            two_sided,
                        } = hit;
                        (distance, normal, albedo, emission, two_sided)
                    })
                })
                .collect::<Vec<_>>()
        };
        let first = met(1, false);
        assert!(first.iter().flatten().count() > 20);
        for (step, reversed) in [(1, true), (2, false), (4, true), (7, false)] {
            assert!(met(step, reversed) == first, "{step} {reversed}");
        }
    }

    #[test]
    fn a_part_scaled_flat_is_hit_where_it_still_has_an_area() {
        let floor = || {
            vec![
                [Vec3::ZERO, Vec3::Z, Vec3::X],
                [Vec3::X, Vec3::Z, Vec3::X + Vec3::Z],
            ]
        };
        let flat = |scale: Vec3| {
            let at = Vec3::new(0.0, 2.0, 0.0);
            scene(
                floor(),
                Mat4::from_translation(at) * Mat4::from_scale(scale),
            )
        };
        let down = |scene: &Scene| {
            (scene.trace(Vec3::new(0.4, 5.0, 0.3), Vec3::NEG_Y, 100.0, false))
                .map(|hit| (hit.distance, hit.normal))
        };
        assert_eq!(down(&flat(Vec3::new(1.0, 0.0, 1.0))), Some((3.0, Vec3::Y)));
        let edge_on = flat(Vec3::new(0.0, 1.0, 1.0));
        assert_eq!(down(&edge_on), None);
        assert_eq!((edge_on.triangles(), edge_on.horizon()), (0, 1.0));
    }

    #[test]
    fn the_nearest_of_many_parts_is_hit_and_a_tree_keeps_no_mesh_undrawn() {
        let tree = MeshTree::over(shape().into_iter()).map(Arc::new);
        let tree = tree.expect("a shape");
        let parts = (0..500).map(|at| {
            let at = Vec3::new((at % 10) as f32, (at / 100) as f32, (at / 10 % 10) as f32);
            let placed = Placed {
                model: Mat4::from_scale_rotation_translation(
                    Vec3::splat(0.6),
                    Quat::from_rotation_y(at.x + at.z),
                    at * 2.0,
                ),
                two_sided: false,
            };
            let look = Look {
                albedo: at,
                emission: Vec3::ZERO,
            };
            (Solid::Mesh(tree.clone(), look), placed)
        });
        let alone: Vec<Scene> = (parts.clone())
            .map(|part| Scene::new(std::iter::once(part)))
            .collect();
        let all = Scene::new(parts);
        assert_eq!(all.triangles(), 500 * 4);
        for direction in fibonacci(200) {
            let origin = Vec3::new(9.1, 5.2, 8.9);
            let nearest = (alone.iter())
                .filter_map(|part| part.trace(origin, direction, 50.0, false))
                .min_by(|a, b| a.distance.total_cmp(&b.distance))
                .map(|hit| (hit.distance, hit.albedo));
            let hit = all.trace(origin, direction, 50.0, false);
            assert_eq!(hit.map(|hit| (hit.distance, hit.albedo)), nearest);
        }

        let mut trees = MeshTrees::default();
        let build = |parts: &[u32], trees: &mut MeshTrees<u32>| {
            let missing = trees.keep(parts.iter(), |mesh| *mesh);
            let built = missing.len();
            trees.build(missing, |_| Mesh::over(shape().into_iter()));
            (built, trees.len())
        };
        assert_eq!(build(&[1, 2, 2, 1], &mut trees), (2, 2));
        let tree = |mesh: Option<Mesh>| match mesh {
            Some(Mesh::Tree(tree)) => tree,
            _ => panic!("a tree"),
        };
        let first = tree(trees.get(&2));
        assert_eq!(build(&[2, 3], &mut trees), (1, 2));
        assert!(Arc::ptr_eq(&first, &tree(trees.get(&2))));
        assert!(trees.get(&1).is_none());
    }
}
