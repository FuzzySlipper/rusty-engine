//! A lighter mesh made of a plant's: a middle level of detail, or an opaque
//! stand-in that casts its shadow. Fewer, larger leaf cards cover what all of
//! them did, everywhere the plant has any, and its branches keep their courses
//! with fewer sides and joints.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use crate::{MeshBoundsDescriptor, MeshGroupDescriptor, MeshPayloadDescriptor, MeshPayloadSource};

/// How much lighter: the shares, 0 to 1, of the leaf cards and of the other
/// triangles kept (as near as each part of the plant allows).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LighterFoliage {
    pub leaves: f32,
    pub branches: f32,
    /// 0: the leaves stay cut out of their cards by their texture. Above 0,
    /// the share of a card that its leaves cover: the cards shrink to it, so
    /// a mesh drawn opaque shades as much, and it comes out as one group on
    /// the first slot that is not a leaf's.
    pub cover: f32,
}

/// Most a card grows to cover for those dropped around it.
const MOST_GROWTH: f32 = 2.5;
/// Most of the branches' surface that goes with the twigs dropped.
const TWIGS_DROPPED: f32 = 0.12;
/// How far a branch's surface may stray, in heights of the plant: under a
/// pixel at the sizes a lighter mesh draws at, so a trunk keeps its girth and
/// a twig is free to lose its sides.
const MOST_OFF: f64 = 1.0 / 500.0;
/// The cells that each keep a card, in widths of a usual card.
const CELL_CARDS: f32 = 2.5;

/// `mesh` with the groups on `leaf_slots` thinned card by card (a card is the
/// triangles that share vertices) and the others simplified. Positions,
/// normals, uvs, colours and product data are kept; the rest is left out.
pub fn lighter_foliage(
    mesh: &MeshPayloadDescriptor,
    leaf_slots: &[u16],
    lighter: LighterFoliage,
) -> Result<MeshPayloadDescriptor, &'static str> {
    let MeshPayloadSource::Inline {
        positions,
        normals,
        uvs,
        colors,
        indices,
    } = &mesh.source
    else {
        return Err("a lighter foliage mesh requires an inline mesh");
    };
    let at = |vertex: u32| -> [f32; 3] {
        std::array::from_fn(|axis| positions[vertex as usize * 3 + axis])
    };
    let mut out = Built::default();
    let opaque = lighter.cover > 0.0;
    let solid = (mesh.groups.iter())
        .map(|group| group.material_slot)
        .find(|slot| !leaf_slots.contains(slot))
        .or(mesh.groups.first().map(|group| group.material_slot))
        .unwrap_or(0);
    for group in &mesh.groups {
        let range = group.start as usize..(group.start + group.count) as usize;
        let triangles = indices[range].as_chunks::<3>().0;
        let slot = if opaque { solid } else { group.material_slot };
        if leaf_slots.contains(&group.material_slot) {
            let cover = if opaque { lighter.cover.min(1.0) } else { 1.0 };
            for (card, growth) in kept_cards(triangles, &at, lighter.leaves) {
                let scale = growth * cover.sqrt();
                let middle = middle_of(&card, &at);
                // A card's vertices are its own: each moves with it.
                let mut moved = HashMap::new();
                for vertex in card.iter().flatten() {
                    let index = *moved.entry(*vertex).or_insert_with(|| {
                        let point = at(*vertex);
                        out.vertex(
                            *vertex,
                            std::array::from_fn(|axis| {
                                middle[axis] + (point[axis] - middle[axis]) * scale
                            }),
                        )
                    });
                    out.index(slot, index);
                }
            }
        } else {
            let attributes = |vertex: u32| {
                let v = vertex as usize;
                let normal = [normals[v * 3], normals[v * 3 + 1], normals[v * 3 + 2]];
                let uv = uvs
                    .as_ref()
                    .map_or([0.0; 2], |uv| [uv[v * 2], uv[v * 2 + 1]]);
                (normal, uv)
            };
            let kept = simplified(triangles, &at, &attributes, lighter.branches);
            let mut moved = HashMap::new();
            for vertex in kept.iter().flatten() {
                let index = *moved
                    .entry(*vertex)
                    .or_insert_with(|| out.vertex(*vertex, at(*vertex)));
                out.index(slot, index);
            }
        }
    }
    if out.sources.is_empty() {
        return Err("a lighter foliage mesh kept no triangles");
    }
    let gather = |values: &[f32], stride: usize| -> Vec<f32> {
        (out.sources.iter())
            .flat_map(|vertex| &values[*vertex as usize * stride..(*vertex as usize + 1) * stride])
            .copied()
            .collect()
    };
    let mut bounds = MeshBoundsDescriptor {
        min: [f32::INFINITY; 3],
        max: [f32::NEG_INFINITY; 3],
    };
    for point in out.positions.as_chunks::<3>().0 {
        for axis in 0..3 {
            bounds.min[axis] = bounds.min[axis].min(point[axis]);
            bounds.max[axis] = bounds.max[axis].max(point[axis]);
        }
    }
    let mut groups = Vec::new();
    let mut drawn: Vec<u32> = Vec::new();
    for (slot, indices) in out.groups {
        groups.push(MeshGroupDescriptor {
            material_slot: slot,
            start: drawn.len() as u32,
            count: indices.len() as u32,
        });
        drawn.extend(indices);
    }
    let mut layout = mesh.layout.clone();
    layout.vertex_count = out.sources.len() as u32;
    layout.index_count = drawn.len() as u32;
    Ok(MeshPayloadDescriptor {
        texture_space: mesh.texture_space,
        distance_field: None,
        layout,
        groups,
        bounds,
        provenance: mesh.provenance,
        layer_weights: None,
        layer_palette: mesh.layer_palette.clone(),
        billboard: false,
        vertex_occlusion: mesh.vertex_occlusion,
        morph: None,
        product_data: (mesh.product_data.as_ref()).map(|data| gather(data, 4).into()),
        water_bed: None,
        source: MeshPayloadSource::Inline {
            normals: gather(normals, 3).into(),
            uvs: uvs.as_ref().map(|uvs| gather(uvs, 2).into()),
            colors: colors.as_ref().map(|colors| gather(colors, 4).into()),
            positions: out.positions.into(),
            indices: drawn.into(),
        },
    })
}

/// The new mesh's vertices, each with the one it was, and its triangles.
#[derive(Default)]
struct Built {
    sources: Vec<u32>,
    positions: Vec<f32>,
    groups: BTreeMap<u16, Vec<u32>>,
}

impl Built {
    fn vertex(&mut self, source: u32, at: [f32; 3]) -> u32 {
        self.sources.push(source);
        self.positions.extend(at);
        self.sources.len() as u32 - 1
    }

    fn index(&mut self, slot: u16, index: u32) {
        self.groups.entry(slot).or_default().push(index);
    }
}

type Triangle = [u32; 3];

fn sub(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| f64::from(a[axis]) - f64::from(b[axis]))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Its normal, twice its area long.
fn facing(corners: [[f32; 3]; 3]) -> [f64; 3] {
    cross(sub(corners[1], corners[0]), sub(corners[2], corners[0]))
}

fn area(card: &[Triangle], at: &impl Fn(u32) -> [f32; 3]) -> f32 {
    (card.iter())
        .map(|triangle| {
            let normal = facing(triangle.map(at));
            0.5 * dot(normal, normal).sqrt()
        })
        .sum::<f64>() as f32
}

fn middle_of(card: &[Triangle], at: &impl Fn(u32) -> [f32; 3]) -> [f32; 3] {
    let corners = (card.len() * 3) as f32;
    std::array::from_fn(|axis| {
        (card.iter().flatten())
            .map(|vertex| at(*vertex)[axis])
            .sum::<f32>()
            / corners
    })
}

/// `triangles` in the pieces that share vertices, as `name` tells them apart,
/// in the order the mesh has them.
fn joined(triangles: &[Triangle], name: impl Fn(u32) -> u32) -> Vec<Vec<Triangle>> {
    let mut parent: HashMap<u32, u32> = HashMap::new();
    fn root(parent: &mut HashMap<u32, u32>, vertex: u32) -> u32 {
        let mut top = vertex;
        loop {
            let up = *parent.entry(top).or_insert(top);
            if up == top {
                break;
            }
            top = up;
        }
        parent.insert(vertex, top);
        top
    }
    for [a, b, c] in triangles.iter().map(|triangle| triangle.map(&name)) {
        let first = root(&mut parent, a);
        for other in [b, c] {
            let other = root(&mut parent, other);
            parent.insert(other, first);
        }
    }
    let mut order: HashMap<u32, usize> = HashMap::new();
    let mut pieces: Vec<Vec<Triangle>> = Vec::new();
    for triangle in triangles {
        let top = root(&mut parent, name(triangle[0]));
        let piece = *order.entry(top).or_insert_with(|| {
            pieces.push(Vec::new());
            pieces.len() - 1
        });
        pieces[piece].push(*triangle);
    }
    pieces
}

/// The cards kept, each with how much it grows. The plant is cut into cells
/// about as wide as a few cards, and each keeps its share of its cards, one
/// at least, spread evenly over them: a thin crown keeps its last cards, and
/// what is dropped is covered by its neighbours.
fn kept_cards(
    triangles: &[Triangle],
    at: &impl Fn(u32) -> [f32; 3],
    share: f32,
) -> Vec<(Vec<Triangle>, f32)> {
    let cards = joined(triangles, |vertex| vertex);
    let mut widths: Vec<f32> = cards.iter().map(|card| area(card, at).sqrt()).collect();
    widths.sort_by(f32::total_cmp);
    let usual = widths.get(widths.len() / 2).copied().unwrap_or(1.0);
    let cell = (usual * CELL_CARDS).max(1e-6);
    let mut cells: BTreeMap<[i32; 3], Vec<Vec<Triangle>>> = BTreeMap::new();
    for card in cards {
        let key = middle_of(&card, at).map(|value| (value / cell).floor() as i32);
        cells.entry(key).or_default().push(card);
    }
    let mut kept = Vec::new();
    for cards in cells.into_values() {
        let all: f32 = cards.iter().map(|card| area(card, at)).sum();
        let count = (cards.len() as f32 * share.clamp(0.0, 1.0)).round() as usize;
        let count = count.max(1);
        let total = cards.len();
        let chosen: Vec<_> = (cards.into_iter().enumerate())
            .filter(|(index, _)| (index + 1) * count / total > index * count / total)
            .map(|(_, card)| card)
            .collect();
        let covered: f32 = chosen.iter().map(|card| area(card, at)).sum();
        let growth = (all / covered.max(1e-12)).sqrt().min(MOST_GROWTH);
        kept.extend(chosen.into_iter().map(|card| (card, growth)));
    }
    kept
}

/// The squared distance to planes, summed by their triangles' area, and that
/// area last.
#[derive(Clone, Copy, Default)]
struct Quadric([f64; 11]);

impl Quadric {
    fn plane(normal: [f64; 3], point: [f32; 3], weight: f64) -> Self {
        let [a, b, c] = normal;
        let d = -dot(normal, point.map(f64::from));
        Self(
            [
                a * a,
                a * b,
                a * c,
                a * d,
                b * b,
                b * c,
                b * d,
                c * c,
                c * d,
                d * d,
                1.0,
            ]
            .map(|v| v * weight),
        )
    }

    fn add(&mut self, other: &Self) {
        for (value, more) in self.0.iter_mut().zip(other.0) {
            *value += more;
        }
    }

    /// How far `point` lies from the planes: the root of the mean square.
    fn off(&self, point: [f32; 3]) -> f64 {
        (self.at(point).max(0.0) / self.0[10].max(1e-12)).sqrt()
    }

    fn at(&self, point: [f32; 3]) -> f64 {
        let [x, y, z] = point.map(f64::from);
        let [aa, ab, ac, ad, bb, bc, bd, cc, cd, dd, _] = self.0;
        (aa * x * x + bb * y * y + cc * z * z + dd)
            + 2.0 * (ab * x * y + ac * x * z + bc * y * z + ad * x + bd * y + cd * z)
    }
}

/// A total order for a collapse's cost.
#[derive(PartialEq)]
struct Cost(f64);
impl Eq for Cost {}
impl PartialOrd for Cost {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Cost {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// `triangles` with edges collapsed, cheapest first, until `share` of them is
/// left or no more can go without straying [`MOST_OFF`]. A collapse moves one corner onto its neighbour, so
/// every vertex left is one of the mesh's own; it never turns a triangle over
/// nor flattens a tube below three sides. Then the smallest pieces go.
fn simplified(
    triangles: &[Triangle],
    at: &impl Fn(u32) -> [f32; 3],
    attributes: &impl Fn(u32) -> ([f32; 3], [f32; 2]),
    share: f32,
) -> Vec<Triangle> {
    let wanted = (triangles.len() as f32 * share.clamp(0.0, 1.0)).ceil() as usize;
    if wanted >= triangles.len() {
        return triangles.to_vec();
    }
    // Vertices at one place are one corner: a seam in the uvs is no edge.
    let mut place: HashMap<[u32; 3], usize> = HashMap::new();
    let mut corner_of: HashMap<u32, usize> = HashMap::new();
    let mut points: Vec<[f32; 3]> = Vec::new();
    let mut wedges: Vec<Vec<u32>> = Vec::new();
    for vertex in triangles.iter().flatten() {
        corner_of.entry(*vertex).or_insert_with(|| {
            let point = at(*vertex);
            let corner = *place.entry(point.map(f32::to_bits)).or_insert_with(|| {
                points.push(point);
                wedges.push(Vec::new());
                points.len() - 1
            });
            wedges[corner].push(*vertex);
            corner
        });
    }
    let mut live: Vec<Option<Triangle>> = triangles.iter().copied().map(Some).collect();
    let mut around: Vec<Vec<usize>> = vec![Vec::new(); points.len()];
    let mut quadrics = vec![Quadric::default(); points.len()];
    let mut edges: HashMap<(usize, usize), (u32, [f64; 3])> = HashMap::new();
    let mut left = 0;
    for (index, triangle) in triangles.iter().enumerate() {
        let corners = triangle.map(|vertex| corner_of[&vertex]);
        let normal = facing(triangle.map(at));
        let double = dot(normal, normal).sqrt();
        if double <= 0.0
            || corners[0] == corners[1]
            || corners[1] == corners[2]
            || corners[2] == corners[0]
        {
            live[index] = None;
            continue;
        }
        left += 1;
        let normal = normal.map(|value| value / double);
        let quadric = Quadric::plane(normal, points[corners[0]], double);
        for side in 0..3 {
            let (a, b) = (corners[side], corners[(side + 1) % 3]);
            around[a].push(index);
            quadrics[a].add(&quadric);
            let edge = edges.entry((a.min(b), a.max(b))).or_insert((0, normal));
            edge.0 += 1;
        }
    }
    // An open end holds its place by a wall along its edge, and its corners
    // move along that edge alone, so a tube is never pinched shut.
    let mut open = vec![false; points.len()];
    for ((a, b), (uses, normal)) in &edges {
        if *uses == 1 {
            let along = sub(points[*b], points[*a]);
            let wall = cross(along, *normal);
            let length = dot(wall, wall).sqrt().max(1e-12);
            let quadric = Quadric::plane(
                wall.map(|value| value / length),
                points[*a],
                length * length,
            );
            quadrics[*a].add(&quadric);
            quadrics[*b].add(&quadric);
            open[*a] = true;
            open[*b] = true;
        }
    }
    let (low, high) = points
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), point| {
            (low.min(point[1]), high.max(point[1]))
        });
    let most = f64::from(high - low) * MOST_OFF;
    let mut stamps = vec![0u32; points.len()];
    let mut heap = BinaryHeap::new();
    let cost = |quadrics: &[Quadric], from: usize, onto: usize| {
        let mut both = quadrics[from];
        both.add(&quadrics[onto]);
        let length = sub(points[from], points[onto]);
        // Among flat neighbours, the shortest edge goes first.
        Cost(both.at(points[onto]).max(0.0) + 1e-6 * dot(length, length).powi(2))
    };
    let mut offered: Vec<_> = edges.keys().copied().collect();
    offered.sort_unstable();
    for (a, b) in offered {
        heap.push(Reverse((cost(&quadrics, a, b), a, b, 0, 0)));
        heap.push(Reverse((cost(&quadrics, b, a), b, a, 0, 0)));
    }
    let neighbours = |around: &[Vec<usize>], live: &[Option<Triangle>], corner: usize| {
        let mut found: Vec<usize> = (around[corner].iter())
            .filter_map(|triangle| live[*triangle])
            .flatten()
            .map(|vertex| corner_of[&vertex])
            .filter(|other| *other != corner)
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    };
    while left > wanted {
        let Some(Reverse((_, from, onto, from_stamp, onto_stamp))) = heap.pop() else {
            break;
        };
        if stamps[from] != from_stamp || stamps[onto] != onto_stamp {
            continue;
        }
        let mut both = quadrics[from];
        both.add(&quadrics[onto]);
        if both.off(points[onto]) > most {
            continue;
        }
        let of = neighbours(&around, &live, from);
        let beside = neighbours(&around, &live, onto);
        let shared = (around[from].iter())
            .filter_map(|triangle| live[*triangle])
            .filter(|triangle| triangle.iter().any(|vertex| corner_of[vertex] == onto))
            .count();
        // The two corners share the far corners of the triangles between
        // them and no other: a three-sided tube keeps its sides. One
        // triangle between them makes theirs an open edge.
        let common = of.iter().filter(|other| beside.contains(other)).count();
        if shared == 0 || common != shared || (open[from] && shared != 1) {
            continue;
        }
        let turns = (around[from].iter())
            .filter_map(|triangle| live[*triangle])
            .any(|triangle| {
                let corners = triangle.map(|vertex| corner_of[&vertex]);
                if corners.contains(&onto) {
                    return false;
                }
                let before = facing(corners.map(|corner| points[corner]));
                let after = facing(
                    corners.map(|corner| points[if corner == from { onto } else { corner }]),
                );
                dot(before, after) <= 0.2 * (dot(before, before) * dot(after, after)).sqrt()
            });
        if turns {
            continue;
        }
        for triangle in std::mem::take(&mut around[from]) {
            let Some(corners) = live[triangle] else {
                continue;
            };
            if corners.iter().any(|vertex| corner_of[vertex] == onto) {
                live[triangle] = None;
                left -= 1;
                continue;
            }
            // Its corner becomes the one there that looks most like it.
            live[triangle] = Some(corners.map(|vertex| {
                if corner_of[&vertex] != from {
                    return vertex;
                }
                let (normal, uv) = attributes(vertex);
                let unlike = |other: &u32| {
                    let (other_normal, other_uv) = attributes(*other);
                    (0..3)
                        .map(|axis| (normal[axis] - other_normal[axis]).powi(2))
                        .sum::<f32>()
                        + (0..2)
                            .map(|axis| (uv[axis] - other_uv[axis]).powi(2))
                            .sum::<f32>()
                };
                (wedges[onto].iter().copied())
                    .min_by(|a, b| unlike(a).total_cmp(&unlike(b)))
                    .unwrap_or(vertex)
            }));
            around[onto].push(triangle);
        }
        let moved = quadrics[from];
        quadrics[onto].add(&moved);
        stamps[from] += 1;
        stamps[onto] += 1;
        for other in neighbours(&around, &live, onto) {
            let (a, b) = (stamps[onto], stamps[other]);
            heap.push(Reverse((cost(&quadrics, onto, other), onto, other, a, b)));
            heap.push(Reverse((cost(&quadrics, other, onto), other, onto, b, a)));
        }
    }
    // Still more than wanted: the least twigs go, among the leaves that hide
    // them.
    let kept: Vec<Triangle> = live.into_iter().flatten().collect();
    let mut pieces = joined(&kept, |vertex| corner_of[&vertex] as u32);
    let mut areas: Vec<(f32, usize)> = (pieces.iter().enumerate())
        .map(|(piece, triangles)| (area(triangles, at), piece))
        .collect();
    areas.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut spare = areas.iter().map(|(area, _)| area).sum::<f32>() * TWIGS_DROPPED;
    for (area, piece) in areas {
        spare -= area;
        if left <= wanted || spare < 0.0 {
            break;
        }
        left -= std::mem::take(&mut pieces[piece]).len();
    }
    pieces.into_iter().flatten().collect()
}

#[cfg(test)]
#[path = "foliage_mesh_tests.rs"]
mod tests;
