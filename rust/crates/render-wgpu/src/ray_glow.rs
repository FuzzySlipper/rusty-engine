//! What gives off light for rays to be aimed at: the shown parts with
//! emission, a mesh by its triangles and a voxel volume by the open faces of
//! its glowing cells. Before global illumination's paths (`ray_gi.wgsl`) or
//! the traced direct light (`ray_direct.wgsl`) aim at them, a pass
//! (`ray_glow.wgsl`) picks points of them from this list into tiles
//! ([`RayGlow::pick`]), and each path and pixel chooses among a few of a
//! tile's. It picks:
//!
//! - **A source**, a mesh or a volume's faces of one material and axis, half by the
//!   light it gives off and half by its part being one of so many: a candle
//!   beside a lake of lava is still found.
//! - **A piece of it** by its area in the world: a triangle by where its share
//!   of the mesh's area starts ([`Shares`]), a face as any other, all being one
//!   size.
//!
//! A path that meets a glowing face weighs it by how likely this list aims at
//! it, which its part's row says ([`Aimed`]).

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use glam::{DMat3, DVec3, Mat3, Vec3};

use crate::tables::{Aabb, CpuGeometry, DrawnMesh, PartId};
use crate::volumes::{FaceLamp, GlowingFace};

/// `GlowSource` in `ray_lights.wgsl`: seven vectors.
const SOURCE_WORDS: usize = 28;
/// `GLOW_TILES`, `GLOW_TILE_SAMPLES` and `GlowSample` there.
pub(crate) const TILES: u32 = 128;
const TILE_SAMPLES: u32 = 1024;
const SAMPLE_WORDS: usize = 8;
const WORKGROUP: u32 = 256;
/// The share of the aim that goes by how many parts glow, the rest by the
/// light each gives off.
const EVEN: f64 = 0.5;
/// How far from closed a mesh's triangles may be to count as closed: the
/// length of their areas' sum, as vectors, over the sum of their lengths.
const CLOSED: f64 = 1e-3;
/// Two corners are one where they are this near, of so many steps along the
/// mesh's longest side: as wide a gap shows next to nothing of the inside.
const STEPS: f32 = 4096.0;

/// A part that gives off light.
pub(crate) struct EmissivePart {
    pub part: PartId,
    /// Into the world, by rows: from a mesh's own space, or a volume's cells.
    pub rows: [[f32; 4]; 3],
    /// The box it is in, in the world: a closed mesh's faces show their far
    /// side to what is in there with them.
    pub bounds: Aabb,
    /// Its material is cut out: the inside shows through the holes.
    pub cut_out: bool,
    pub lamp: Lamp,
}

/// What of an emissive part gives its light.
pub(crate) enum Lamp {
    /// Its triangles, and the luminance they leave with.
    Triangles(Arc<Shares>, f32),
    /// The faces of a voxel volume's cells, by material and axis.
    Faces(Arc<[GlowingFace]>, Arc<[FaceLamp]>),
}

/// How a part stretches its own space, however it is turned and as large as it
/// is: its axes over the longest one's length, turned so that the first is along
/// x and the second in the plane of x and y. Rounded, so that a part that turns
/// or slowly changes keeps the shares it has, but no area by more than some
/// hundredths, not even that of a sheet drawn out askew to a thin strip. Held as
/// the numbers' bits, to be looked up by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Stretch([u64; 9]);

impl Stretch {
    /// To a doubling, and to an axis' height over those before it.
    const STEPS: f64 = 64.0;

    /// Of a part's `rows`.
    fn of(rows: &[[f32; 4]; 3]) -> Self {
        let axes = axes(rows);
        let long = f64::from(longest(axes).max(f32::MIN_POSITIVE));
        let [a, b, c] = axes.map(|axis| axis.as_dvec3() / long);
        let ratio = |of: f64, to: f64| if to > 0.0 { of / to } else { 0.0 };
        let rounded = |length: f64| {
            if length > 0.0 {
                ((length.log2() * Self::STEPS).round() / Self::STEPS).exp2()
            } else {
                0.0
            }
        };
        let x = a.normalize_or_zero();
        let b_past = b - x * b.dot(x);
        let y = b_past.normalize_or_zero();
        let c_past = c - x * c.dot(x) - y * c.dot(y);
        let [along, wide, deep] = [a, b_past, c_past].map(|axis| rounded(axis.length()));

        // How far an axis reaches along one before it, in steps of its height:
        // coarser ones would change the areas of what stands nearly in both.
        let reach = |far: f64, axis: DVec3, height: f64| {
            let whole = if height > 0.0 {
                height
            } else {
                rounded(axis.length()) / Self::STEPS
            };
            let step = whole / Self::STEPS;
            // Never -0, whose bits are others.
            ratio(far, step).round() * step + 0.0
        };
        // Each row grows as the axis it is of was rounded, and the first leans
        // as far into the second as the second axis' reach was.
        let [grown, widened] = [ratio(along, a.length()), ratio(wide, b_past.length())];
        let b_along = reach(b.dot(x) * grown, b, wide);
        let lean = ratio(b_along - b.dot(x) * grown, b_past.length());
        let c_along = reach(c.dot(x) * grown + c.dot(y) * lean, c, deep);
        let c_wide = reach(c.dot(y) * widened, c, deep);
        let own = [along, 0.0, 0.0, b_along, wide, 0.0, c_along, c_wide, deep];
        Self(own.map(f64::to_bits))
    }

    /// What an area, as a vector, becomes.
    fn areas(self) -> DMat3 {
        let own = DMat3::from_cols_array(&self.0.map(f64::from_bits));
        let [a, b, c] = [own.x_axis, own.y_axis, own.z_axis];
        DMat3::from_cols(b.cross(c), c.cross(a), a.cross(b))
    }
}

/// What `rows` makes of a space's own three axes.
fn axes(rows: &[[f32; 4]; 3]) -> [Vec3; 3] {
    std::array::from_fn(|axis| Vec3::from(rows.map(|row| row[axis])))
}

fn longest(axes: [Vec3; 3]) -> f32 {
    axes.map(Vec3::length).into_iter().fold(0.0, f32::max)
}

/// How a mesh's triangles share its area, in parts of one [`Stretch`].
pub(crate) struct Shares {
    /// Where each triangle's share starts, of 2^32.
    starts: Arc<[u32]>,
    /// The area of them all, in a part whose longest axis is 1 long.
    area: f64,
    /// Where the triangles of a mesh that closes on itself face, as they are
    /// wound: 1 out of it, -1 into it. 0 for one that does not close, which
    /// is seen from both sides.
    facing: f32,
    /// It closes with no gap at all: each edge of a triangle is another's,
    /// the other way around.
    sealed: bool,
}

impl Shares {
    fn of(positions: &[Vec3], indices: &[u32], stretch: Stretch) -> Self {
        let corner = |index: u32| positions[index as usize].as_dvec3();
        let areas = stretch.areas();
        let (mut area, mut own, mut sum, mut volume) = (0.0, 0.0, DVec3::ZERO, 0.0);
        let mut ends = Vec::with_capacity(indices.len() / 3);
        let used = || indices.iter().map(|at| positions[*at as usize]);
        let low = used().fold(Vec3::INFINITY, Vec3::min);
        let long = (used().fold(Vec3::NEG_INFINITY, Vec3::max) - low).max_element();
        let step = STEPS / long.max(f32::MIN_POSITIVE);
        let placed = |index: u32| {
            let steps = ((positions[index as usize] - low) * step).round();
            mixed(steps.to_array().map(|along| along as u64))
        };
        // What an edge adds, the same edge the other way around takes away.
        let mut edges = 0u64;
        let edge = |from: [u64; 2], to: [u64; 2]| {
            (from[0].wrapping_mul(to[1])).wrapping_sub(to[0].wrapping_mul(from[1]))
        };
        for triangle in indices.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(corner);
            let wide = (b - a).cross(c - a) / 2.0;
            area += (areas * wide).length();
            own += wide.length();
            sum += wide;
            volume += a.dot(wide);
            ends.push(area);
            let [a, b, c] = triangle.map(placed);
            for turn in [edge(a, b), edge(b, c), edge(c, a)] {
                edges = edges.wrapping_add(turn);
            }
        }
        let share = |end: f64| (end / area.max(f64::MIN_POSITIVE) * 2.0f64.powi(32)) as u32;
        let starts = std::iter::once(0.0).chain(ends).take(indices.len() / 3);
        Self {
            starts: starts.map(share).collect(),
            area,
            facing: if sum.length() <= CLOSED * own {
                volume.signum() as f32
            } else {
                0.0
            },
            sealed: edges == 0,
        }
    }

    pub fn triangles(&self) -> u32 {
        self.starts.len() as u32
    }
}

/// Two numbers of a place, which no other place is likely to have.
fn mixed(place: [u64; 3]) -> [u64; 2] {
    [1, 2].map(|seed: u64| {
        place.into_iter().fold(seed, |mix, axis| {
            let mix = (mix ^ axis).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            mix ^ (mix >> 29)
        })
    })
}

/// How likely a point of a part is aimed at among all that glows, per square
/// metre: this much, and this much for each unit of its luminance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Aimed {
    pub even: f32,
    pub by_light: f32,
}

impl Aimed {
    /// As the part's row holds it.
    pub fn words(self) -> [u32; 2] {
        [self.even, self.by_light].map(f32::to_bits)
    }
}

/// What a source's pieces are chosen by.
#[derive(Clone)]
enum Pieces {
    Triangles(Arc<[u32]>),
    Faces(Arc<[GlowingFace]>),
}

impl Pieces {
    fn words(&self) -> &[u32] {
        match self {
            Pieces::Triangles(starts) => starts,
            Pieces::Faces(faces) => bytemuck::cast_slice(faces),
        }
    }

    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Pieces::Triangles(own), Pieces::Triangles(other)) => Arc::ptr_eq(own, other),
            (Pieces::Faces(own), Pieces::Faces(other)) => Arc::ptr_eq(own, other),
            _ => false,
        }
    }
}

/// A mesh's range of triangles.
type Range = (DrawnMesh, u32, u32);

/// The list, on the device.
pub(crate) struct RayGlow {
    /// What glows, for [`RayGlow::list`] to list.
    pub parts: Vec<EmissivePart>,
    /// The sources as last written, and how many.
    words: Vec<u32>,
    count: u32,
    sources: wgpu::Buffer,
    /// Their pieces, one source's after another's, and what is written there.
    pieces: wgpu::Buffer,
    held: Vec<Pieces>,
    /// The points picked of them, of room for all once something glows.
    tiles: wgpu::Buffer,
    /// Counts the changes of what is bound: what binds it is made again.
    pub made: u64,
    layout: wgpu::BindGroupLayout,
    group: Option<(u64, wgpu::BindGroup)>,
    pipeline: Option<wgpu::ComputePipeline>,
    /// The shares of the meshes that glow, with whose geometry they are of.
    shares: HashMap<(Range, Stretch), (Weak<CpuGeometry>, Arc<Shares>)>,
}

impl RayGlow {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            parts: Vec::new(),
            words: Vec::new(),
            count: 0,
            sources: buffer(device, "render-wgpu ray glow sources", SOURCE_WORDS),
            pieces: buffer(device, "render-wgpu ray glow pieces", 1),
            held: Vec::new(),
            tiles: buffer(device, "render-wgpu ray glow tiles", SAMPLE_WORDS),
            made: 0,
            layout: layout(device),
            group: None,
            pipeline: None,
            shares: HashMap::new(),
        }
    }

    /// How many sources there are to choose from.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// How the triangles of `range`, a range of indices of `geometry`, share
    /// their area in a part of these `rows`.
    pub fn shares(
        &mut self,
        range: Range,
        rows: &[[f32; 4]; 3],
        geometry: &Arc<CpuGeometry>,
    ) -> Arc<Shares> {
        let stretch = Stretch::of(rows);
        let end = geometry.indices.len();
        let first = (range.1 as usize).min(end);
        let last = (first + range.2 as usize).min(end);
        let key = (range, stretch);
        if let Some((of, shares)) = self.shares.get(&key) {
            if std::ptr::eq(of.as_ptr(), Arc::as_ptr(geometry)) {
                return shares.clone();
            }
        }
        let shares = Arc::new(Shares::of(
            &geometry.positions,
            &geometry.indices[first..last],
            stretch,
        ));
        let held = (Arc::downgrade(geometry), shares.clone());
        self.shares.insert(key, held);
        shares
    }

    /// List `parts` as they are now, and say of each how likely it is aimed
    /// at.
    pub fn list(&mut self, gpu: &crate::Gpu) -> Vec<(PartId, Aimed)> {
        // The same picture however they came to be listed.
        self.parts.sort_unstable_by_key(|part| part.part);
        let (words, held, aimed) = listed(&self.parts);
        // Those of meshes that no longer glow go.
        self.shares
            .retain(|_, (_, shares)| Arc::strong_count(shares) > 1);
        let count = (words.len() / SOURCE_WORDS) as u32;
        if count != self.count {
            self.count = count;
            self.made += 1;
        }
        if count > 0 && self.tiles.size() == SAMPLE_WORDS as u64 * 4 {
            let room = (TILES * TILE_SAMPLES) as usize * SAMPLE_WORDS;
            self.tiles = buffer(&gpu.device, "render-wgpu ray glow tiles", room);
            self.made += 1;
        }
        let same = self.held.len() == held.len()
            && (self.held.iter().zip(&held)).all(|(own, other)| own.is(other));
        if !same {
            let pieces: Vec<u32> = (held.iter())
                .flat_map(|pieces| pieces.words().iter().copied())
                .collect();
            if pieces.len() as u64 * 4 > self.pieces.size() {
                let room = pieces.len().next_power_of_two();
                self.pieces = buffer(&gpu.device, "render-wgpu ray glow pieces", room);
                self.made += 1;
            }
            (gpu.queue).write_buffer(&self.pieces, 0, bytemuck::cast_slice(&pieces));
            self.held = held;
        }
        if words != self.words {
            if words.len() as u64 * 4 > self.sources.size() {
                let room = words.len().next_power_of_two();
                self.sources = buffer(&gpu.device, "render-wgpu ray glow sources", room);
                self.made += 1;
            }
            (gpu.queue).write_buffer(&self.sources, 0, bytemuck::cast_slice(&words));
            self.words = words;
        }
        aimed
    }

    /// What a pass that aims at the points binds: the tiles, and the sources
    /// there are, or room for one.
    pub fn bound(&self) -> [wgpu::BindingResource<'_>; 2] {
        [self.tiles.as_entire_binding(), self.listed_sources()]
    }

    /// The shader counts the sources by the size bound.
    fn listed_sources(&self) -> wgpu::BindingResource<'_> {
        let bytes = u64::from(self.count.max(1)) * SOURCE_WORDS as u64 * 4;
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.sources,
            offset: 0,
            size: wgpu::BufferSize::new(bytes),
        })
    }

    /// Pick the points the pass's own dispatches read next, with the frame's
    /// group 0 and the rays' group 4: other points each frame.
    pub fn pick(
        &self,
        pass: &mut wgpu::ComputePass<'_>,
        frame: &wgpu::BindGroup,
        rays: &wgpu::BindGroup,
    ) {
        let (Some(pipeline), Some((_, group))) = (&self.pipeline, &self.group) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(2, group, &[]);
        pass.set_bind_group(4, rays, &[]);
        pass.dispatch_workgroups(TILE_SAMPLES / WORKGROUP, TILES, 1);
    }
}

/// Group 2 of `ray_glow.wgsl`.
fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entries =
        [(2, true), (3, true), (4, false)].map(|(binding, read_only)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray glow"),
        entries: &entries,
    })
}

impl crate::Renderer {
    /// Ready the pass that picks points of what glows, for whoever aims at
    /// them this frame.
    pub(crate) fn prepare_ray_glow(&mut self) {
        let Some(glow) = (self.ray_shadows.as_mut()).map(|shadows| &mut shadows.glow) else {
            return;
        };
        if glow.count == 0 {
            return;
        }
        let device = &self.gpu.device;
        if glow
            .group
            .as_ref()
            .is_none_or(|(made, _)| *made != glow.made)
        {
            let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ray glow"),
                layout: &glow.layout,
                entries: &[
                    entry(2, glow.listed_sources()),
                    entry(3, glow.pieces.as_entire_binding()),
                    entry(4, glow.tiles.as_entire_binding()),
                ],
            });
            glow.group = Some((glow.made, group));
        }
        if glow.pipeline.is_none() {
            let module = self
                .layouts
                .shaders
                .module(
                    device,
                    crate::shaders::Entry::RayGlow,
                    crate::shaders::Features::RAY_TRACE,
                )
                .expect("the picking of what glows composes");
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu ray glow"),
                bind_group_layouts: &[
                    Some(&self.layouts.frame),
                    None,
                    Some(&glow.layout),
                    None,
                    self.layouts.ray.as_ref(),
                ],
                immediate_size: 0,
            });
            glow.pipeline = Some(device.create_compute_pipeline(
                &wgpu::ComputePipelineDescriptor {
                    label: Some("render-wgpu ray glow"),
                    layout: Some(&layout),
                    module: &module,
                    entry_point: Some("pick_glow"),
                    compilation_options: Default::default(),
                    cache: None,
                },
            ));
        }
    }
}

/// The sources of `parts` (`GlowSource`), their pieces, and how likely each
/// part is aimed at.
fn listed(parts: &[EmissivePart]) -> (Vec<u32>, Vec<Pieces>, Vec<(PartId, Aimed)>) {
    struct Source {
        /// The place of its part, its pieces: how many, of which the first
        /// is a place in the pieces' words.
        part: usize,
        count: u32,
        first: u32,
        luminance: f64,
        area: f64,
        facing: f32,
        sealed: bool,
    }
    let mut sources = Vec::new();
    let mut held = Vec::new();
    let mut first = 0u32;
    for (at, part) in parts.iter().enumerate() {
        let pieces = match &part.lamp {
            Lamp::Triangles(shares, luminance) => {
                let axes = axes(&part.rows);
                let [x, y, z] = axes;
                sources.push(Source {
                    part: at,
                    count: shares.triangles(),
                    first,
                    luminance: f64::from(*luminance),
                    area: shares.area * f64::from(longest(axes)).powi(2),
                    // A mirrored part's triangles are wound the other way.
                    facing: shares.facing * Mat3::from_cols(x, y, z).determinant().signum(),
                    sealed: shares.sealed && !part.cut_out,
                });
                Pieces::Triangles(shares.starts.clone())
            }
            Lamp::Faces(faces, lamps) => {
                let [x, y, z] = axes(&part.rows);
                let face = [y.cross(z), z.cross(x), x.cross(y)].map(Vec3::length);
                sources.extend(lamps.iter().map(|lamp| Source {
                    part: at,
                    count: lamp.count,
                    first: first + lamp.first * 2,
                    luminance: f64::from(lamp.luminance),
                    area: f64::from(lamp.count) * f64::from(face[lamp.axis]),
                    facing: 1.0,
                    sealed: true,
                }));
                Pieces::Faces(faces.clone())
            }
        };
        first += pieces.words().len() as u32;
        held.push(pieces);
    }
    sources.retain(|source| source.area > 0.0);
    let mut areas = vec![0.0; parts.len()];
    for source in &sources {
        areas[source.part] += source.area;
    }
    let light: f64 = (sources.iter())
        .map(|source| source.luminance * source.area)
        .sum();
    let glowing = areas.iter().filter(|area| **area > 0.0).count() as f64;
    if light <= 0.0 {
        return (Vec::new(), held, Vec::new());
    }
    let even = |part: usize| EVEN / (glowing * areas[part]);
    let by_light = (1.0 - EVEN) / light;
    let mut words = Vec::with_capacity(sources.len() * SOURCE_WORDS);
    let mut end = 0.0;
    for (at, source) in sources.iter().enumerate() {
        let start = end;
        end += (even(source.part) + by_light * source.luminance) * source.area;
        let part = &parts[source.part];
        let next = if at + 1 == sources.len() { 1.0 } else { end };
        words.extend([
            part.part,
            source.count,
            source.first,
            u32::from(matches!(part.lamp, Lamp::Faces(..))),
        ]);
        let start = start as f32;
        let sealed = f32::from(source.sealed);
        words.extend([start, next as f32 - start, source.facing, sealed].map(f32::to_bits));
        let Aabb { min, max } = part.bounds;
        words.extend(
            (min.extend(0.0)
                .to_array()
                .iter()
                .chain(&max.extend(0.0).to_array()))
            .map(|value| value.to_bits()),
        );
        words.extend(part.rows.iter().flatten().map(|value| value.to_bits()));
    }
    let aimed = (parts.iter().enumerate())
        .filter(|(at, _)| areas[*at] > 0.0)
        .map(|(at, part)| {
            let aimed = Aimed {
                even: even(at) as f32,
                by_light: by_light as f32,
            };
            (part.part, aimed)
        })
        .collect();
    (words, held, aimed)
}

/// A buffer of room for `words` of them.
fn buffer(device: &wgpu::Device, label: &str, words: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: words.max(1) as u64 * 4,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box of these edges, wound to face out.
    fn boxed([x, y, z]: [f32; 3]) -> (Vec<Vec3>, Vec<u32>) {
        let corners = (0..8u32).map(|at| {
            let of = |bit: u32, edge: f32| if at & bit == 0 { 0.0 } else { edge };
            Vec3::new(of(1, x), of(2, y), of(4, z))
        });
        let quads = [
            [0, 4, 6, 2],
            [1, 3, 7, 5],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 2, 3, 1],
            [4, 5, 7, 6],
        ];
        let indices = quads
            .into_iter()
            .flat_map(|[a, b, c, d]| [a, b, c, a, c, d]);
        (corners.collect(), indices.collect())
    }

    fn scaled(scale: [f32; 3]) -> [[f32; 4]; 3] {
        std::array::from_fn(|row| {
            let mut own = [0.0; 4];
            own[row] = scale[row];
            own
        })
    }

    /// The shares of a mesh in a part of this scale.
    fn shares_of(corners: &[Vec3], indices: &[u32], scale: [f32; 3]) -> Shares {
        Shares::of(corners, indices, Stretch::of(&scaled(scale)))
    }

    fn part(at: PartId, scale: [f32; 3], lamp: Lamp) -> EmissivePart {
        EmissivePart {
            part: at,
            rows: scaled(scale),
            bounds: Aabb {
                min: -Vec3::ONE,
                max: Vec3::ONE,
            },
            cut_out: false,
            lamp,
        }
    }

    #[test]
    fn a_triangle_is_picked_by_its_area() {
        let (corners, indices) = boxed([4.0, 2.0, 1.0]);
        let shares = shares_of(&corners, &indices, [1.0; 3]);
        assert_eq!(shares.area, 28.0);
        let ends = (shares.starts.iter().skip(1).copied()).chain([0]);
        let picked: Vec<f64> = (shares.starts.iter().zip(ends))
            .map(|(start, end)| f64::from(end.wrapping_sub(*start)) / 2.0f64.powi(32) * 28.0)
            .collect();
        let areas = [1.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 2.0, 4.0, 4.0, 4.0, 4.0];
        for (picked, area) in picked.iter().zip(areas) {
            assert!((picked - area).abs() < 1e-6, "{picked} of {area}");
        }
    }

    /// A cube stretched to a thin panel, or a sheet to a long strip, shares its
    /// aim as the same shape modelled at that size does, however it is turned.
    #[test]
    fn a_stretched_mesh_shares_its_area_as_it_stands_in_the_world() {
        let (unit, indices) = boxed([1.0; 3]);
        let cube = shares_of(&unit, &indices, [1.0; 3]);
        for size in [[4.0, 0.04, 4.0], [0.5, 8.0, 2.0], [-3.0, 3.0, 3.0]] {
            let stretched = Arc::new(shares_of(&unit, &indices, size));
            let (corners, _) = boxed(size.map(f32::abs));
            let modelled = Arc::new(shares_of(&corners, &indices, [1.0; 3]));
            for (own, other) in stretched.starts.iter().zip(modelled.starts.iter()) {
                let apart = (f64::from(*own) - f64::from(*other)) / 2.0f64.powi(32);
                assert!(apart.abs() < 0.01, "{size:?}: {apart}");
            }
            assert!(stretched.facing == cube.facing && stretched.sealed);

            let area = |scale, shares: Arc<Shares>| {
                let lamp = part(0, scale, Lamp::Triangles(shares, 1.0));
                let (_, _, aimed) = listed(&[lamp]);
                1.0 / (aimed[0].1.even + aimed[0].1.by_light)
            };
            let [x, y, z] = size.map(f32::abs);
            let all = 2.0 * (x * y + y * z + z * x);
            for shown in [area(size, stretched), area([1.0; 3], modelled)] {
                assert!((shown / all - 1.0).abs() < 0.02, "{shown} of {all}");
            }
        }
        // The broad faces of the panel, those along y, are nearly all of it.
        let panel = shares_of(&unit, &indices, [4.0, 0.04, 4.0]);
        let broad = f64::from(panel.starts[8] - panel.starts[4]) / 2.0f64.powi(32);
        assert!((broad - 32.0 / 32.64).abs() < 1e-3, "{broad}");

        // Turned about, it is stretched alike.
        let turn = Mat3::from_axis_angle(Vec3::new(0.6, 0.0, 0.8), 1.1);
        let long = turn * Mat3::from_diagonal(Vec3::new(4.0, 0.04, 4.0));
        let rows = std::array::from_fn(|row| long.row(row).extend(0.0).to_array());
        assert_eq!(Stretch::of(&rows), Stretch::of(&scaled([4.0, 0.04, 4.0])));
    }

    /// Whatever a part's parents make of it, each of its triangles takes its
    /// share by its area in the world: a sheet that a parent draws out askew to
    /// a thin strip too, whose sides are nearly one line.
    #[test]
    fn a_mesh_stretched_askew_keeps_every_area() {
        let rows = |own: Mat3| std::array::from_fn(|row| own.row(row).extend(0.0).to_array());
        let turn = |x: f32, y: f32, z: f32| Mat3::from_euler(glam::EulerRot::XYZ, x, y, z);
        let scale = |x, y, z| Mat3::from_diagonal(Vec3::new(x, y, z));
        let (unit, _) = boxed([1.0; 3]);
        let sheet = [0, 1, 3, 0, 3, 2];
        let strip = scale(4.0, 0.16, 4.0) * turn(0.0, 0.0, std::f32::consts::FRAC_PI_4);
        let shares = Arc::new(Shares::of(&unit, &sheet, Stretch::of(&rows(strip))));
        let mut shown = part(0, [1.0; 3], Lamp::Triangles(shares, 1.0));
        shown.rows = rows(strip);
        let (words, _, aimed) = listed(&[shown]);
        assert_eq!(words.len(), SOURCE_WORDS);
        let area = 1.0 / (aimed[0].1.even + aimed[0].1.by_light);
        assert!((area / 0.64 - 1.0).abs() < 0.03, "{area}");
        let turned = Stretch::of(&rows(turn(0.4, 1.3, 2.1) * strip));
        assert_eq!(turned, Stretch::of(&rows(strip)));

        // Triangles that face every way, in parts of every shape.
        let mut worst = 0.0f64;
        for step in 0..4000 {
            let part = |of: f32| (step as f32 * of).fract();
            let thin = |of: f32| 0.5f32.powf(part(of) * 9.0);
            let around = |of: f32| turn(part(of) * 6.0, part(of * 1.7) * 6.0, part(of * 2.3) * 6.0);
            let askew = around(0.317)
                * scale(thin(0.618), -3.0 * thin(0.755), thin(0.57))
                * around(0.413)
                * scale(thin(0.271), thin(0.839), thin(0.467));
            let corners = [0.0, 0.29, 0.73].map(|own| {
                let at = |of: f32| part(of + own) - 0.5;
                Vec3::new(at(0.181), at(0.523), at(0.347))
            });
            let [a, b, c] = corners.map(|corner| askew.as_dmat3() * corner.as_dvec3());
            let real = (b - a).cross(c - a).length() / 2.0;
            let shares = Shares::of(&corners, &[0, 1, 2], Stretch::of(&rows(askew)));
            let own = shares.area * f64::from(longest(axes(&rows(askew)))).powi(2);
            worst = worst.max((own / real - 1.0).abs());
        }
        assert!(worst < 0.03, "{worst}");

        // Laid flat by a parent of no height, the sides that stand still have
        // their area, and what is seen on edge none.
        let flat = scale(1.0, 0.0, 1.0) * turn(0.0, 0.0, std::f32::consts::FRAC_PI_4);
        let area = |of: &[u32]| Shares::of(&unit, of, Stretch::of(&rows(flat))).area;
        assert_eq!(area(&sheet), 0.0);
        let side = area(&[0, 4, 6, 0, 6, 2]);
        assert!((side - 0.5f64.sqrt()).abs() < 0.02, "{side}");
    }

    #[test]
    fn a_closed_mesh_faces_out_however_it_is_wound() {
        let (corners, mut indices) = boxed([4.0, 2.0, 1.0]);
        let shares = Arc::new(shares_of(&corners, &indices, [1.0; 3]));
        assert!(shares.facing == 1.0 && shares.sealed);
        let open = shares_of(&corners, &indices[..30], [1.0; 3]);
        assert!(open.facing == 0.0 && !open.sealed);
        indices.reverse();
        let turned = shares_of(&corners, &indices, [1.0; 3]);
        assert!(turned.facing == -1.0 && turned.sealed);
        // A sleeve's areas cancel, and its inside shows at both ends.
        let sleeve = shares_of(&corners, &indices[12..], [1.0; 3]);
        assert!(sleeve.facing == -1.0 && !sleeve.sealed);
        // A corner given again for each triangle, to a rounding, is one corner.
        let near = |at: usize| Vec3::splat((at % 3) as f32 * 2e-7);
        let apart: Vec<Vec3> = (indices.iter().enumerate())
            .map(|(at, corner)| corners[*corner as usize] + near(at))
            .collect();
        let each: Vec<u32> = (0..apart.len() as u32).collect();
        assert!(shares_of(&apart, &each, [1.0; 3]).sealed);

        let scales = [[1.0; 3], [-1.0, 1.0, 1.0], [-1.0, 2.0, -1.0]];
        let parts: Vec<EmissivePart> = (scales.into_iter().enumerate())
            .map(|(at, scale)| part(at as PartId, scale, Lamp::Triangles(shares.clone(), 1.0)))
            .collect();
        let (words, ..) = listed(&parts);
        let facing = words.chunks(SOURCE_WORDS).map(|row| f32::from_bits(row[6]));
        assert_eq!(facing.collect::<Vec<_>>(), [1.0, -1.0, 1.0]);
    }

    /// A small bright lamp, a wide dim one, and a volume of two materials:
    /// each takes its share of the aim, all of it goes to them, and a point's
    /// chance is what its part's row says.
    #[test]
    fn each_source_takes_the_share_its_light_and_its_part_are_due() {
        let (corners, indices) = boxed([1.0, 1.0, 1.0]);
        let cube = Arc::new(shares_of(&corners, &indices, [1.0; 3]));
        let faces: Arc<[GlowingFace]> = vec![[0, 0]; 10].into();
        let lamp = |first, count, axis, luminance| FaceLamp {
            first,
            count,
            axis,
            luminance,
        };
        let lamps = [lamp(0, 4, 0, 8.0), lamp(4, 6, 1, 0.5)];
        let parts = [
            part(7, [0.1; 3], Lamp::Triangles(cube.clone(), 100.0)),
            part(3, [10.0; 3], Lamp::Triangles(cube, 0.1)),
            part(9, [2.0, 0.5, 0.25], Lamp::Faces(faces, lamps.into())),
        ];
        let (words, held, aimed) = listed(&parts);
        let rows: Vec<&[u32]> = words.chunks(SOURCE_WORDS).collect();
        assert_eq!(rows.len(), 4);
        assert_eq!(held.len(), 3);
        // Which part, how many pieces, and the first of their words.
        let kinds: Vec<[u32; 4]> = (rows.iter())
            .map(|row| [row[0], row[1], row[2], row[3]])
            .collect();
        let first = [[7, 12, 0, 0], [3, 12, 12, 0], [9, 4, 24, 1], [9, 6, 32, 1]];
        assert_eq!(kinds, first);

        let areas = [0.06, 600.0, 0.5, 3.0];
        let luminances = [100.0, 0.1, 8.0, 0.5];
        let of_part = [0.06, 600.0, 3.5, 3.5];
        let light: f64 = (areas.iter().zip(luminances))
            .map(|(area, luminance)| area * luminance)
            .sum();
        let mut end = 0.0;
        for (at, row) in rows.iter().enumerate() {
            let [start, share] = [row[4], row[5]].map(|word| f64::from(f32::from_bits(word)));
            assert!((start - end).abs() < 1e-6, "{at} starts where {end}");
            end = start + share;
            let due = 0.5 * areas[at] * luminances[at] / light + areas[at] / (6.0 * of_part[at]);
            assert!((share - due).abs() < 1e-6, "{at}: {share} of {due}");
            let (_, aimed) = aimed[[0, 1, 2, 2][at]];
            let chance = f64::from(aimed.even) + f64::from(aimed.by_light) * luminances[at];
            assert!(
                (chance * areas[at] / due - 1.0).abs() < 1e-5,
                "{at}: {chance}"
            );
        }
        assert_eq!(end, 1.0);
        assert!(aimed.iter().map(|(part, _)| *part).eq([7, 3, 9]));
    }
}
