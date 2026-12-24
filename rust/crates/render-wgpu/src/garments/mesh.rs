//! A garment's cloth: its drawn vertices welded where they meet, its rest
//! shape, and the tables the kernels read (`garments.wgsl`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::Vec3;

use super::{Tables, WORKGROUP};

/// Vertices nearer than this at rest are one (metres).
const WELD: f32 = 1e-5;
/// A vertex this far held follows the pose.
pub(super) const HELD: f32 = 0.5;
/// Held vertices this many edges from a loose one are solved with it: the
/// network reads one ring, a hinge two.
const RINGS: usize = 2;

/// A garment's words, and a body's after them (`garments.wgsl` `Garment`).
const GARMENT_WORDS: usize = 7;
/// The cloth: kilograms a square metre, its resistance to shear and stretch
/// and to a change of area (N/m), and to bending (N). The first three are the
/// tailored wool of Asset Studio's cloth tools; its bending of 0.001 bunches
/// at the hem.
const DENSITY: f32 = 0.36;
const STRETCH: f32 = 42.0;
const AREA: f32 = 84.0;
const BEND: f32 = 0.02;

/// A garment's loose part and the held rings round it, welded.
pub(super) struct GarmentMesh {
    /// At rest, in metres.
    pub positions: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    /// 1 follows the pose, 0 is loose, between is drawn to it.
    pub held: Vec<f32>,
    /// A drawn vertex that is each cloth vertex.
    pub drawn: Vec<u32>,
    /// Each drawn vertex's cloth vertex and one, or 0 when it stays skinned.
    pub samples: Vec<u32>,
}

impl GarmentMesh {
    /// The cloth of a primitive drawn at `size` whose vertices are held as
    /// `held` says.
    pub fn weld(positions: &[[f32; 3]], size: f32, indices: &[u32], held: &[f32]) -> Self {
        let mut places: HashMap<[i32; 3], u32> = HashMap::new();
        let mut welded = Vec::with_capacity(positions.len());
        let mut first = Vec::new();
        for (vertex, position) in positions.iter().enumerate() {
            let cell = position.map(|axis| (axis * size / WELD).round() as i32);
            welded.push(*places.entry(cell).or_insert_with(|| {
                first.push(vertex as u32);
                first.len() as u32 - 1
            }));
        }
        let mut hold = vec![0.0f32; first.len()];
        for (vertex, cloth) in welded.iter().enumerate() {
            hold[*cloth as usize] = hold[*cloth as usize].max(held[vertex]);
        }
        let mut seen = BTreeSet::new();
        let mut triangles: Vec<[u32; 3]> = Vec::new();
        for corners in indices.as_chunks::<3>().0 {
            let triangle = [0, 1, 2].map(|corner| welded[corners[corner] as usize]);
            let mut sorted = triangle;
            sorted.sort_unstable();
            if sorted[0] != sorted[1] && sorted[1] != sorted[2] && seen.insert(sorted) {
                triangles.push(triangle);
            }
        }
        // The loose vertices and the rings about them.
        let mut kept: Vec<bool> = hold.iter().map(|hold| *hold < HELD).collect();
        for _ in 0..RINGS {
            let ring: Vec<u32> = triangles
                .iter()
                .filter(|triangle| triangle.iter().any(|vertex| kept[*vertex as usize]))
                .flatten()
                .copied()
                .collect();
            for vertex in ring {
                kept[vertex as usize] = true;
            }
        }
        let mut number = vec![u32::MAX; kept.len()];
        let mut cloth = Vec::new();
        for (vertex, _) in kept.iter().enumerate().filter(|(_, kept)| **kept) {
            number[vertex] = cloth.len() as u32;
            cloth.push(vertex);
        }
        triangles.retain(|triangle| triangle.iter().all(|vertex| kept[*vertex as usize]));
        for triangle in &mut triangles {
            *triangle = triangle.map(|vertex| number[vertex as usize]);
        }
        let held: Vec<f32> = cloth
            .iter()
            .map(|vertex| match hold[*vertex] {
                hold if hold >= HELD => 1.0,
                hold => hold / HELD,
            })
            .collect();
        // The outer held ring's normals lack the triangles left out, and
        // held vertices are where the skinning puts them.
        let samples = welded
            .iter()
            .map(|vertex| match number[*vertex as usize] {
                u32::MAX => 0,
                cloth if held[cloth as usize] >= 1.0 => 0,
                cloth => cloth + 1,
            })
            .collect();
        Self {
            positions: cloth
                .iter()
                .map(|vertex| Vec3::from(positions[first[*vertex] as usize]) * size)
                .collect(),
            triangles,
            held,
            drawn: cloth.iter().map(|vertex| first[*vertex]).collect(),
            samples,
        }
    }

    pub fn loose(&self) -> usize {
        self.held.iter().filter(|held| **held < 1.0).count()
    }
}

/// The kernels' tables as garments are added.
#[derive(Default)]
pub(super) struct Words {
    vertices: Vec<[u32; 2]>,
    corners: Vec<Vec<[u32; 8]>>,
    hinges: Vec<Vec<[u32; 6]>>,
    neighbors: Vec<BTreeSet<u32>>,
    /// Each workgroup's garment.
    groups: Vec<u32>,
    /// Each garment's first vertex, vertices, loose ones, and where its
    /// drawn vertices are in `lists`, and how many, and its cloth's; and how
    /// many of `body_triangles` it may rest on.
    garments: Vec<[u32; 7]>,
    lists: Vec<u32>,
    pub body_vertices: u32,
    pub body_triangles: Vec<u32>,
    /// The bone each triangle of a body follows most.
    pub limbs: Vec<usize>,
    /// For each of `body_triangles`, a bit for every garment worn round it.
    worn: Vec<u32>,
}

impl Words {
    pub fn vertices(&self) -> u32 {
        self.vertices.len() as u32
    }

    pub fn garment(&mut self, mesh: &GarmentMesh) {
        let first = self.vertices();
        let count = mesh.positions.len();
        let mut masses = vec![0.0f32; count];
        let mut corners = vec![Vec::new(); count];
        let mut edges: BTreeMap<[u32; 2], Vec<(u32, [u32; 2])>> = BTreeMap::new();
        for triangle in &mesh.triangles {
            for turn in 0..3 {
                let [i, j, k] = [0, 1, 2].map(|corner| triangle[(corner + turn) % 3]);
                let [p, q, r] = [i, j, k].map(|vertex| mesh.positions[vertex as usize]);
                let (a, b) = (q - p, r - p);
                // The rest shape in the triangle's plane, its first edge the
                // x axis: upper triangular, and so is its inverse.
                let along = a.length().max(1e-9);
                let x = a / along;
                let across = b.dot(x);
                let up = (b - x * across).length().max(1e-9);
                let area = 0.5 * along * up;
                masses[i as usize] += DENSITY * area / 3.0;
                corners[i as usize].push([
                    first + j,
                    first + k,
                    (1.0 / along).to_bits(),
                    (-across / (along * up)).to_bits(),
                    (1.0 / up).to_bits(),
                    area.to_bits(),
                    STRETCH.to_bits(),
                    (AREA + STRETCH).to_bits(),
                ]);
                edges
                    .entry([i.min(j), i.max(j)])
                    .or_default()
                    .push((k, [i, j]));
            }
        }
        let mut hinges = vec![Vec::new(); count];
        let mut neighbors: Vec<BTreeSet<u32>> = (0..count as u32)
            .map(|vertex| [first + vertex].into())
            .collect();
        for ([a, b], faces) in &edges {
            neighbors[*a as usize].insert(first + b);
            neighbors[*b as usize].insert(first + a);
            let [(far, [x2, x3]), (other, _)] = faces[..] else {
                continue;
            };
            let p = |vertex: u32| mesh.positions[vertex as usize];
            let stiffness = BEND * (p(x3) - p(x2)).length();
            let rest = hinge_angle(p(far), p(other), p(x2), p(x3));
            let mut add = |vertex: u32, others: [u32; 3], on_edge: u32| {
                hinges[vertex as usize].push([
                    first + others[0],
                    first + others[1],
                    first + others[2],
                    on_edge,
                    stiffness.to_bits(),
                    rest.to_bits(),
                ]);
            };
            // Turned about, the hinge is the same: every vertex is either
            // the first far corner or the edge's first end.
            add(far, [other, x2, x3], 0);
            add(other, [far, x3, x2], 0);
            add(x2, [far, other, x3], 1);
            add(x3, [other, far, x2], 1);
        }
        for vertex in 0..count {
            self.vertices.push([
                masses[vertex].max(1e-7).to_bits(),
                mesh.held[vertex].to_bits(),
            ]);
        }
        self.corners.extend(corners);
        self.hinges.extend(hinges);
        self.neighbors.extend(neighbors);
        // Whole workgroups to a garment, filled with held vertices alone.
        while !self.vertices.len().is_multiple_of(WORKGROUP as usize) {
            let vertex = self.vertices.len() as u32;
            self.vertices.push([0, 1.0f32.to_bits()]);
            self.corners.push(Vec::new());
            self.hinges.push(Vec::new());
            self.neighbors.push([vertex].into());
        }
        let index = self.garments.len() as u32;
        self.groups
            .resize(self.vertices.len() / WORKGROUP as usize, index);
        let samples = self.lists.len() as u32;
        self.lists.extend(&mesh.samples);
        let drawn = self.lists.len() as u32;
        self.lists.extend(&mesh.drawn);
        self.garments.push([
            first,
            count as u32,
            mesh.loose() as u32,
            samples,
            mesh.samples.len() as u32,
            drawn,
            0,
        ]);
    }

    /// After every garment and body: each garment rests on the bodies and on
    /// the loose cloth of those before it, whose vertices follow the bodies'.
    /// Answers the first of them, or none with one garment.
    pub fn layers(&mut self, meshes: &[GarmentMesh]) -> Option<u32> {
        let layers = self.body_vertices;
        for (mesh, garment) in meshes.iter().zip(&mut self.garments) {
            garment[6] = (self.body_triangles.len() / 3) as u32;
            if meshes.len() > 1 {
                let loose = |vertex: &u32| mesh.held[*vertex as usize] < 1.0;
                let triangles = mesh.triangles.iter().filter(|one| one.iter().any(loose));
                self.body_triangles.extend(
                    triangles
                        .flatten()
                        .map(|vertex| layers + garment[0] + vertex),
                );
            }
        }
        (meshes.len() > 1).then(|| {
            self.body_vertices += self.vertices.len() as u32;
            layers
        })
    }

    /// Each garment's limbs, by bone; after [`Self::layers`].
    pub fn wear(&mut self, garments: &[BTreeSet<usize>]) {
        let round = |limb: &usize| {
            let garments = garments.iter().enumerate();
            garments.fold(0, |bits, (garment, bones)| {
                bits | u32::from(bones.contains(limb)) << garment
            })
        };
        self.worn = self.limbs.iter().map(round).collect();
        self.worn.resize(self.body_triangles.len() / 3, 0);
    }

    /// Adds a body's triangles; answers its first body vertex.
    pub fn body(&mut self, vertices: u32, indices: &[u32]) -> u32 {
        let first = self.body_vertices;
        self.body_triangles
            .extend(indices.iter().map(|index| first + index));
        self.body_vertices += vertices;
        first
    }

    /// The tables in one buffer, and where each starts.
    /// `bodies` are each body's first vertex and how many.
    pub fn tables(&self, bodies: &[[u32; 2]]) -> (Vec<u32>, Tables) {
        fn starts<const N: usize>(rest: &mut Vec<u32>, rows: &[Vec<[u32; N]>]) -> u32 {
            let first = rest.len() as u32;
            let mut at = rows.len() as u32 + 1;
            rest.push(at);
            for row in rows {
                at += (row.len() * N) as u32;
                rest.push(at);
            }
            rest.extend(rows.iter().flatten().flatten());
            first
        }
        let mut rest: Vec<u32> = self.vertices.iter().flatten().copied().collect();
        let corners = starts(&mut rest, &self.corners);
        let hinges = starts(&mut rest, &self.hinges);
        let rows: Vec<Vec<[u32; 1]>> = self
            .neighbors
            .iter()
            .map(|row| row.iter().map(|vertex| [*vertex]).collect())
            .collect();
        let neighbors = starts(&mut rest, &rows);
        let groups = rest.len() as u32;
        rest.extend(&self.groups);
        let lists = rest.len() as u32;
        rest.extend(&self.lists);
        let bodies_at = rest.len() as u32;
        rest.extend(&self.body_triangles);
        rest.extend(&self.worn);
        let garments = rest.len() as u32;
        for [first, count, loose, samples, drawn_count, drawn, rests] in &self.garments {
            let words: [u32; GARMENT_WORDS] = [
                *first,
                *count,
                *loose,
                lists + samples,
                *drawn_count,
                lists + drawn,
                *rests,
            ];
            rest.extend(words);
        }
        for [first, count] in bodies {
            let words: [u32; GARMENT_WORDS] = [*first, *count, 0, 0, 0, 0, 0];
            rest.extend(words);
        }
        let tables = Tables {
            vertices: 0,
            corners,
            hinges,
            neighbors,
            groups,
            garments,
            bodies: bodies_at,
            ..Tables::default()
        };
        (rest, tables)
    }
}

/// The angle a hinge is folded by, as `garments.wgsl` `bend` reads it.
fn hinge_angle(x0: Vec3, x1: Vec3, x2: Vec3, x3: Vec3) -> f32 {
    let n1 = (x2 - x0).cross(x3 - x0).normalize_or_zero();
    let n2 = (x3 - x1).cross(x2 - x1).normalize_or_zero();
    let tangent = (x3 - x2).normalize_or_zero();
    tangent.dot(n1.cross(n2)).atan2(n1.dot(n2))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sheet of 4 by 6 vertices, 10 cm apart, its two halves meeting along
    /// a seam of doubled vertices and its first row held.
    #[test]
    fn a_seam_is_welded_and_the_held_part_stays_with_the_pose() {
        let mut positions = Vec::new();
        let mut held = Vec::new();
        let mut indices = Vec::new();
        for half in 0..2 {
            let first = positions.len() as u32;
            for down in 0..6 {
                for across in 0..3 {
                    positions.push([(half * 2 + across) as f32 * 0.1, down as f32 * -0.1, 0.0]);
                    held.push(if down == 0 { 1.0 } else { 0.0 });
                }
            }
            for down in 0..5 {
                for across in 0..2 {
                    let at = first + down * 3 + across;
                    indices.extend([at, at + 3, at + 1, at + 1, at + 3, at + 4]);
                }
            }
        }
        let mesh = GarmentMesh::weld(&positions, 2.0, &indices, &held);
        assert_eq!(mesh.positions.len(), 30, "36 with the seam's 6 twice");
        assert_eq!(mesh.triangles.len(), 40);
        assert_eq!(mesh.loose(), 25);
        for (vertex, sample) in mesh.samples.iter().enumerate() {
            assert_eq!(*sample == 0, held[vertex] == 1.0, "{vertex}");
        }
        let far = mesh.positions[0].distance(mesh.positions[1]);
        assert!((far - 0.2).abs() < 1e-6, "drawn at twice its size: {far}");
    }

    /// Two triangles held along one edge.
    fn flap() -> GarmentMesh {
        let positions = [
            [0.0; 3],
            [0.1, 0.0, 0.0],
            [0.0, -0.1, 0.0],
            [0.1, -0.1, 0.0],
        ];
        GarmentMesh::weld(&positions, 1.0, &[0, 2, 1, 1, 2, 3], &[1.0, 1.0, 0.0, 0.0])
    }

    #[test]
    fn a_garment_rests_on_the_bodies_and_on_the_garments_before_it() {
        let meshes = [flap(), flap()];
        let mut words = Words::default();
        meshes.iter().for_each(|mesh| words.garment(mesh));
        words.body(5, &[0, 1, 2]);
        assert_eq!(words.layers(&meshes), Some(5));
        assert_eq!(words.garments[0][6], 1, "the body alone");
        assert_eq!(words.garments[1][6], 3, "the body and the first's two");
        // The first's triangles count from where its vertices follow the
        // body's, the second's from its own first vertex, a workgroup on.
        assert_eq!(words.body_triangles[3..6], [5, 7, 6]);
        assert_eq!(words.body_triangles[9..12], [69, 71, 70]);
        assert_eq!(words.body_vertices, 5 + 2 * WORKGROUP);

        let mut alone = Words::default();
        alone.garment(&meshes[0]);
        assert_eq!(alone.layers(&meshes[..1]), None);
        assert!(alone.body_triangles.is_empty());
    }
}
