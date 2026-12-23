//! A garment's cloth: its drawn vertices welded where they meet, its rest
//! shape, and the tables the kernels read (`garments.wgsl`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::Vec3;

use super::{Tables, WORKGROUP};

/// Vertices nearer than this at rest are one (metres).
const WELD: f32 = 1e-5;
/// A vertex this far held follows the pose.
const HELD: f32 = 0.5;
/// Held vertices this many edges from a loose one are solved with it: the
/// network reads one ring, a hinge two.
const RINGS: usize = 2;

/// What the cloth is made of, in the units NeDO's energies take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fabric {
    /// Kilograms a square metre.
    pub density: f32,
    /// Resistance to shear and stretch, and to a change of area (N/m).
    pub stretch: f32,
    pub area: f32,
    /// Resistance to bending (N).
    pub bend: f32,
}

impl Default for Fabric {
    /// The tailored wool Asset Studio's cloth tools use.
    fn default() -> Self {
        Self {
            density: 0.36,
            stretch: 42.0,
            area: 84.0,
            bend: 0.001,
        }
    }
}

/// A garment's loose part and the held rings round it, welded.
pub struct GarmentMesh {
    /// At rest, in the character's space.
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
    /// The cloth of a primitive whose vertices are held as `held` says.
    pub fn weld(positions: &[[f32; 3]], indices: &[u32], held: &[f32]) -> Self {
        let mut places: HashMap<[i32; 3], u32> = HashMap::new();
        let mut welded = Vec::with_capacity(positions.len());
        let mut first = Vec::new();
        for (vertex, position) in positions.iter().enumerate() {
            let cell = position.map(|axis| (axis / WELD).round() as i32);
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
                .map(|vertex| Vec3::from(positions[first[*vertex] as usize]))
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
    vertices: Vec<[u32; 5]>,
    corners: Vec<Vec<[u32; 9]>>,
    hinges: Vec<Vec<[u32; 6]>>,
    neighbors: Vec<BTreeSet<u32>>,
    /// Each workgroup's garment.
    groups: Vec<u32>,
    /// Each garment's first vertex, vertices, loose ones, and where its
    /// drawn vertices are in `lists`, and how many, and its cloth's.
    garments: Vec<[u32; 6]>,
    lists: Vec<u32>,
    pub body_vertices: u32,
    pub body_triangles: Vec<u32>,
}

impl Words {
    pub fn vertices(&self) -> u32 {
        self.vertices.len() as u32
    }

    /// Adds a garment; answers its first vertex.
    pub fn garment(&mut self, mesh: &GarmentMesh, fabric: &Fabric) -> u32 {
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
                masses[i as usize] += fabric.density * area / 3.0;
                corners[i as usize].push([
                    first + j,
                    first + k,
                    (1.0 / along).to_bits(),
                    (-across / (along * up)).to_bits(),
                    (1.0 / up).to_bits(),
                    area.to_bits(),
                    fabric.stretch.to_bits(),
                    (fabric.area + fabric.stretch).to_bits(),
                    first + i,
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
            let stiffness = fabric.bend * (p(x3) - p(x2)).length();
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
            let at = mesh.positions[vertex];
            self.vertices.push([
                masses[vertex].max(1e-7).to_bits(),
                mesh.held[vertex].to_bits(),
                at.x.to_bits(),
                at.y.to_bits(),
                at.z.to_bits(),
            ]);
        }
        self.corners.extend(corners);
        self.hinges.extend(hinges);
        self.neighbors.extend(neighbors);
        // Whole workgroups to a garment, filled with held vertices alone.
        while !self.vertices.len().is_multiple_of(WORKGROUP as usize) {
            let vertex = self.vertices.len() as u32;
            self.vertices.push([0, 1.0f32.to_bits(), 0, 0, 0]);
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
        ]);
        first
    }

    /// Adds a body's triangles; answers its first body vertex.
    pub fn body(&mut self, vertices: usize, indices: &[u32]) -> u32 {
        let first = self.body_vertices;
        self.body_triangles
            .extend(indices.iter().map(|index| first + index));
        self.body_vertices += vertices as u32;
        first
    }

    /// The tables in one buffer, and where each starts.
    pub fn tables(
        &self,
        cones: &[usize],
        mut first_cone: u32,
        bodies: &[[u32; 3]],
    ) -> (Vec<u32>, Tables) {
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
        let garments = rest.len() as u32;
        for ([first, count, loose, samples, drawn_count, drawn], cones) in
            self.garments.iter().zip(cones)
        {
            rest.extend([
                *first,
                *count,
                *loose,
                lists + samples,
                *drawn_count,
                lists + drawn,
                *cones as u32,
                first_cone,
            ]);
            first_cone += *cones as u32 * 4;
        }
        for [first, count, garment] in bodies {
            rest.extend([*first, *count, *garment, 0, 0, 0, 0, 0]);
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
