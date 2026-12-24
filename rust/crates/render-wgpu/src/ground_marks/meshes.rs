//! Marks in soft ground that is a mesh, as smooth voxel ground is
//! (`rusty::ground_patch` without TERRAIN_PAGE). Its triangles near a mark
//! draw as patches near the eye, each cut into as many a side as a patch of a
//! heightfield has squares, and the mesh is drawn without them: the runs of
//! its indices between them (`Renderer::draw_list_from`). Shadow maps and
//! rays have the whole mesh.
//!
//! A mesh stands where the top of its soft ground does, so marks go down
//! from it. A heightfield is drawn raised by its soft ground instead: a
//! voxel's floor in a cave would rise under snow that never fell there, and
//! where soft ground meets hard the raised sheet would stand open.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use render_model::{GroundMarksDescriptor, MeshPayloadDescriptor, MeshPayloadSource, MeshStream};

use super::{halvings, marked_within, take, tile_box, Run, Tiles, Writes};
use super::{MOST_PATCHES, PATCH_GRIDS, PATCH_WIDTH};
use crate::shaders::Features;
use crate::tables::{Aabb, GpuMesh};
use crate::terrain_pages::TerrainPages;
use crate::Gpu;

/// The texels of a corner, `rusty::ground_patch` `CORNER_TEXELS`, and of a
/// patch's three.
const CORNER_TEXELS: usize = 3;
const PIECE_TEXELS: u32 = 3 * CORNER_TEXELS as u32;
/// `rusty::ground_patch`: how far up a corner's colour goes.
const CORNER_BRIGHTEST: f32 = 4.0;
/// `rusty::ground_marks` `SOFT_FACES`: a triangle whose corners all rise less
/// has no soft ground.
const FACES: f32 = 0.25;
/// About how wide a patch is at most, metres: narrow, so little ground beside
/// a rut is drawn as finely as it is.
const WIDEST: f32 = 0.5;
/// How much longer than a patch is wide an edge of one may be: a quad's
/// diagonal, and what a voxel's vertices stray.
const LONGEST: f32 = 1.5;
/// The triangles whose edges say how wide a mesh's are.
const MEASURED: usize = 64;

/// What a patch's corners have besides their places, as the payload has it.
pub(crate) struct MeshCorners {
    normals: MeshStream<f32>,
    uvs: Option<MeshStream<f32>>,
    colors: Option<MeshStream<f32>>,
    /// Numbers a colour has: one is its alpha alone.
    color_components: usize,
    weights: Option<MeshStream<u8>>,
}

impl MeshCorners {
    /// Of a mesh whose streams stay in memory with the scene.
    pub fn of(payload: &MeshPayloadDescriptor) -> Option<Self> {
        let MeshPayloadSource::Inline {
            normals,
            uvs,
            colors,
            ..
        } = &payload.source
        else {
            return None;
        };
        Some(Self {
            normals: normals.clone(),
            uvs: uvs.clone(),
            colors: colors.clone(),
            color_components: payload.layout.color_components(),
            weights: payload.layer_weights.clone(),
        })
    }

    fn corner(&self, index: u32, place: Vec3, model: &Mat4) -> Corner {
        // What a stream that ends early leaves (`apply::stream_vertices`).
        fn read(stream: Option<&MeshStream<f32>>, at: usize, wide: usize) -> Option<&[f32]> {
            stream?.get(at * wide..(at + 1) * wide)
        }
        let at = index as usize;
        let color = match read(self.colors.as_ref(), at, self.color_components) {
            Some([alpha]) => [1.0, 1.0, 1.0, *alpha],
            Some([r, g, b, a]) => [*r, *g, *b, *a],
            _ => [1.0; 4],
        };
        let weights = (self.weights.as_ref())
            .and_then(|weights| weights.get(at * 16..(at + 1) * 16))
            .and_then(|weights| weights.try_into().ok());
        Corner {
            place,
            world: model.transform_point3(place),
            normal: read(Some(&self.normals), at, 3).map_or(Vec3::Y, Vec3::from_slice),
            uv: read(self.uvs.as_ref(), at, 2).map_or([0.0; 2], |uv| [uv[0], uv[1]]),
            color,
            weights: weights.unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy)]
struct Corner {
    place: Vec3,
    world: Vec3,
    normal: Vec3,
    uv: [f32; 2],
    color: [f32; 4],
    weights: [u8; 16],
}

impl Corner {
    fn between(&self, other: &Self, model: &Mat4) -> Self {
        let middle = |a: f32, b: f32| (a + b) * 0.5;
        let place = (self.place + other.place) * 0.5;
        Self {
            place,
            world: model.transform_point3(place),
            normal: self.normal + other.normal,
            uv: std::array::from_fn(|at| middle(self.uv[at], other.uv[at])),
            color: std::array::from_fn(|at| middle(self.color[at], other.color[at])),
            weights: std::array::from_fn(|at| self.weights[at].midpoint(other.weights[at])),
        }
    }

    fn texels(&self) -> [[u32; 4]; CORNER_TEXELS] {
        let [x, y, z] = self.place.to_array().map(f32::to_bits);
        let unorm = |value: f32| ((value / CORNER_BRIGHTEST).clamp(0.0, 1.0) * 65535.0) as u32;
        let pair = |a: f32, b: f32| unorm(a) | unorm(b) << 16;
        let [r, g, b, a] = self.color;
        [
            [x, y, z, octahedral(self.normal)],
            [
                self.uv[0].to_bits(),
                self.uv[1].to_bits(),
                pair(r, g),
                pair(b, a),
            ],
            bytemuck::cast(self.weights),
        ]
    }
}

/// A normal as its place on an octahedron opened out over x and z, a snorm16
/// each (`rusty::ground_patch` `mesh_corner`).
fn octahedral(normal: Vec3) -> u32 {
    let whole = normal.abs().element_sum();
    if whole <= 0.0 {
        return 0;
    }
    let at = normal / whole;
    let (mut x, mut z) = (at.x, at.z);
    if at.y < 0.0 {
        (x, z) = (
            (1.0 - at.z.abs()) * at.x.signum(),
            (1.0 - at.x.abs()) * at.z.signum(),
        );
    }
    let snorm = |value: f32| (value.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
    u32::from(snorm(x)) | u32::from(snorm(z)) << 16
}

/// A patch: a marked triangle, or a piece of one too wide to be one.
pub(super) struct Piece {
    /// The box its ground stands in, with its marks.
    pub bounds: Aabb,
    /// How much narrower than `PATCH_WIDTH` it counts as, as a power of two;
    /// one with no marks is the last, a plain triangle.
    pub halvings: u32,
}

/// A shown part of a mesh whose ground is soft.
pub(super) struct MeshGround {
    pub mesh: Arc<GpuMesh>,
    pub model: Mat4,
    /// Its indices in the mesh.
    indices: Range<u32>,
    halvings: u32,
    /// An edge longer than this is halved, metres.
    longest: f32,
    /// Its triangles that are marked, and the patches they draw as.
    marked: BTreeSet<u32>,
    pieces: Vec<Piece>,
    /// The pieces with no mark in them, which are halved on when one comes.
    plain: Vec<(usize, [Corner; 3])>,
    /// Those patches' corners, how many of their texels are written there,
    /// and where that is.
    texels: Vec<[u32; 4]>,
    written: usize,
    /// The pieces before those that have other corners now.
    rewritten: Vec<usize>,
    corners: Option<Run>,
    /// The runs of its indices that are of no marked triangle.
    cut: Vec<Range<u32>>,
    changed: bool,
    /// The view last listed draws its patches.
    pub drawn: bool,
}

impl MeshGround {
    pub fn new(mesh: Arc<GpuMesh>, model: Mat4, first: u32, count: u32) -> Option<Self> {
        mesh.corners.as_ref()?;
        let indices = first..first + count;
        let wide = {
            let (positions, all) = (mesh.cpu.positions(), mesh.cpu.indices());
            let own = all.get(first as usize..indices.end as usize)?;
            let step = (own.len() / 3).div_ceil(MEASURED).max(1);
            let mut edges = (0.0, 0u32);
            for corners in own.as_chunks::<3>().0.iter().step_by(step) {
                let [a, b, c] =
                    corners.map(|corner| model.transform_vector3(positions[corner as usize]));
                edges.0 += a.distance(b) + b.distance(c) + c.distance(a);
                edges.1 += 3;
            }
            edges.0 / edges.1.max(1) as f32
        };
        let wide = wide.clamp(f32::EPSILON, WIDEST);
        let halvings = halvings(PATCH_WIDTH, wide).min(PATCH_GRIDS as u32 - 2);
        Some(Self {
            mesh,
            model,
            indices,
            halvings,
            longest: LONGEST * PATCH_WIDTH / (1 << halvings) as f32,
            marked: BTreeSet::new(),
            pieces: Vec::new(),
            plain: Vec::new(),
            texels: Vec::new(),
            written: 0,
            rewritten: Vec::new(),
            corners: None,
            cut: Vec::new(),
            changed: false,
            drawn: false,
        })
    }

    /// Whether some of it draws as patches, near enough the eye.
    pub fn is_cut(&self) -> bool {
        self.corners.is_some() && !self.marked.is_empty()
    }

    pub fn marked(&self) -> usize {
        self.marked.len()
    }

    pub fn pieces(&self) -> &[Piece] {
        &self.pieces
    }

    /// The runs of the mesh's indices that its patches do not draw.
    pub fn cut(&self) -> &[Range<u32>] {
        &self.cut
    }

    /// Where a patch's corners are.
    pub fn corners(&self, piece: usize) -> u32 {
        self.corners.map_or(0, |run| run.first) + piece as u32 * PIECE_TEXELS
    }

    /// Look again at its triangles about `keys`' tiles of marks: the part
    /// stands in `bounds`.
    pub fn look<'a>(
        &mut self,
        descriptor: &GroundMarksDescriptor,
        tiles: &Tiles,
        keys: impl Iterator<Item = &'a svc_ground_marks::TileKey>,
        bounds: &Aabb,
    ) {
        let mut about = Aabb::EMPTY;
        for key in keys {
            let tile = tile_box(descriptor, *key);
            if meets(&tile, bounds) {
                about = about.union(&tile);
            }
        }
        if about.is_empty() {
            return;
        }
        let mesh = self.mesh.clone();
        let (positions, all) = (mesh.cpu.positions(), mesh.cpu.indices());
        let own = all[self.indices.start as usize..self.indices.end as usize].as_chunks::<3>();
        let (mut gone, mut come) = (false, Vec::new());
        for (triangle, corners) in (0u32..).zip(own.0) {
            let worlds =
                corners.map(|corner| self.model.transform_point3(positions[corner as usize]));
            let around = box_of(&worlds);
            if !meets(&about, &around) {
                continue;
            }
            let marked = marked_within(descriptor, tiles, &around) && self.rises(corners);
            if marked && self.marked.insert(triangle) {
                come.push(triangle);
            } else if !marked {
                gone |= self.marked.remove(&triangle);
            }
        }
        if gone {
            self.pieces.clear();
            self.plain.clear();
            self.texels.clear();
            self.written = 0;
            come = self.marked.iter().copied().collect();
        }
        let reached: Vec<(usize, [Corner; 3])> = (self.plain)
            .extract_if(.., |(_, corners)| {
                let around = box_of(&corners.map(|corner| corner.world));
                meets(&about, &around) && marked_within(descriptor, tiles, &around)
            })
            .collect();
        if come.is_empty() && reached.is_empty() && !gone {
            return;
        }
        for (piece, corners) in reached {
            self.split(descriptor, tiles, corners, Some(piece));
        }
        if let Some(streams) = &mesh.corners {
            for triangle in come {
                let corners = own.0[triangle as usize]
                    .map(|at| streams.corner(at, positions[at as usize], &self.model));
                self.split(descriptor, tiles, corners, None);
            }
        }
        self.cut_out();
        self.changed = true;
    }

    /// Whether a triangle has a corner that faces up enough to be ground.
    fn rises(&self, corners: &[u32; 3]) -> bool {
        let Some(streams) = &self.mesh.corners else {
            return false;
        };
        let up = glam::Mat3::from_mat4(self.model).inverse().transpose();
        corners.iter().any(|corner| {
            let normal = streams.corner(*corner, Vec3::ZERO, &self.model).normal;
            (up * normal).normalize_or_zero().y > FACES
        })
    }

    /// Add the patches of a marked triangle, or of what was the one patch
    /// `piece`: edges too long are halved, each by its own length, so the
    /// triangles beside it halve theirs alike.
    fn split(
        &mut self,
        descriptor: &GroundMarksDescriptor,
        tiles: &Tiles,
        corners: [Corner; 3],
        mut piece: Option<usize>,
    ) {
        let deepest = descriptor.deepest();
        let mut left = vec![corners];
        while let Some(corners) = left.pop() {
            let mut bounds = box_of(&corners.map(|corner| corner.world));
            let marked = marked_within(descriptor, tiles, &bounds);
            let long = |edge: usize| {
                let [a, b] = [corners[edge], corners[(edge + 1) % 3]];
                a.world.distance(b.world)
            };
            let edge = (0..3)
                .max_by(|a, b| long(*a).total_cmp(&long(*b)))
                .unwrap_or(0);
            if marked && long(edge) > self.longest {
                let [a, b, c] = std::array::from_fn(|at| corners[(edge + at) % 3]);
                let middle = a.between(&b, &self.model);
                left.extend([[a, middle, c], [middle, b, c]]);
                continue;
            }
            bounds.min.y -= deepest;
            bounds.max.y += deepest;
            let patch = Piece {
                bounds,
                halvings: if marked {
                    self.halvings
                } else {
                    PATCH_GRIDS as u32 - 1
                },
            };
            let texels = corners.iter().flat_map(Corner::texels);
            let at = piece.take().unwrap_or(self.pieces.len());
            if !marked {
                self.plain.push((at, corners));
            }
            if at == self.pieces.len() {
                self.pieces.push(patch);
                self.texels.extend(texels);
            } else {
                self.pieces[at] = patch;
                let first = at * PIECE_TEXELS as usize;
                self.texels
                    .splice(first..first + PIECE_TEXELS as usize, texels);
                self.rewritten.push(at);
            }
        }
    }

    fn cut_out(&mut self) {
        self.cut.clear();
        let mut from = self.indices.start;
        for triangle in &self.marked {
            let first = self.indices.start + triangle * 3;
            if first > from {
                self.cut.push(from..first);
            }
            from = first + 3;
        }
        if from < self.indices.end {
            self.cut.push(from..self.indices.end);
        }
    }

    /// Write the corners of the patches that are new.
    pub(super) fn write(&mut self, gpu: &Gpu, pages: &mut TerrainPages, writes: &mut Writes) {
        if !std::mem::take(&mut self.changed) {
            return;
        }
        if self
            .corners
            .is_none_or(|run| (run.texels as usize) < self.texels.len())
        {
            self.release(pages);
            // More of them than a view draws are no use.
            if self.pieces.len() <= MOST_PATCHES {
                let room = (self.pieces.len() as u32).next_power_of_two().max(16);
                self.corners = take(gpu, pages, room * PIECE_TEXELS);
            }
        }
        for piece in std::mem::take(&mut self.rewritten) {
            let first = piece * PIECE_TEXELS as usize;
            if let Some(run) = self.corners.filter(|_| first < self.written) {
                let texels = self.texels[first..first + PIECE_TEXELS as usize].to_vec();
                writes.push(run.first + first as u32, texels);
            }
        }
        if let Some(run) = self.corners {
            let new = self.texels[self.written..].to_vec();
            writes.push(run.first + self.written as u32, new);
            self.written = self.texels.len();
        }
    }

    pub(super) fn release(&mut self, pages: &TerrainPages) {
        if let Some(run) = self.corners.take() {
            pages.give(run.first, run.texels);
        }
        self.written = 0;
    }

    /// The bits of a patch's entry that say how it is made
    /// (`rusty::ground_patch` `patch_vertex`).
    pub(super) fn entry(piece: &Piece, level: u32, features: Features) -> u32 {
        level << 20
            | piece.halvings << 23
            | u32::from(features.contains(Features::LAYER_WEIGHTS)) << 26
    }
}

fn box_of(places: &[Vec3; 3]) -> Aabb {
    let mut bounds = Aabb::EMPTY;
    places.iter().for_each(|place| bounds.include(*place));
    bounds
}

fn meets(a: &Aabb, b: &Aabb) -> bool {
    a.min.cmple(b.max).all() && b.min.cmple(a.max).all()
}
