//! How high the ground's shadow stands, for ridges farther toward the sun
//! than its cascades reach (`RendererSettingsDescriptor::heightfield_shadows`,
//! #12193).
//!
//! A low sun throws a ridge's shadow for kilometres. Square maps about the
//! camera, each twice as wide as the one before, hold for every place the
//! height below which the ground toward the sun hides it
//! (`terrain_horizon.wgsl`). They are layers of the sun's in the shadow
//! atlas, seen from straight above, so whatever a cascade shades (ground,
//! water, trees, fog) they shade the same way:
//! - past the last cascade a receiver looks in the finest map that holds it;
//! - within the cascades it looks in one more, over the finest's place, of
//!   only the ground farther toward the sun than the cascades' casters.
//!
//! The maps are drawn from the shown tiles' pages (`terrain_pages.rs`) as the
//! tiles stand, morph included. They are drawn again when a tile changes or
//! has morphed on, the sun turns or the camera leaves the middle of a map:
//! the widest first, as the finer ones read on in it, one a frame. What a new
//! ridge shades beside its own tile comes with it, and until the last is
//! drawn the maps before stand. A cut, or a sun set anew, draws them all at
//! once.
//!
//! Only shown ground casts. Where no tile has any, nothing is known and
//! nothing shades; the readout says how far the ground reaches.

use std::sync::Arc;

use glam::{Mat4, Vec2, Vec3};

use crate::depth;
use crate::shadow_area::Stale;
use crate::shadows::{LayerSource, ShadowMaps, Tile};
use crate::tables::{PartId, PartRow};
use crate::target::DEPTH_FORMAT;
use crate::terrain_pages::TerrainPage;
use crate::timing::PassTimer;
use crate::Gpu;

/// The maps, as `terrain_horizon.wgsl` and `rusty::lighting` count them.
pub(crate) const LEVELS: usize = 8;
/// Texels across each, a shadow tile's size.
pub(crate) const SIZE: u32 = 512;
/// A map moves by this many texels, so it is drawn again only now and then
/// and its texels stay where they were in the world.
const SNAP: f32 = 32.0;
/// How far from its middle, as a share of its half width, a map is looked
/// up: the camera may stand half a snap off the middle.
const USED: f32 = 1.0 - (SNAP + 4.0) / SIZE as f32;
/// The finest map's half width over the cascades' reach: the corners of a
/// wide view stand farther than its depth.
const CASCADE_COVER: f32 = 1.5;
/// How far toward the sun a place's cascades surely see its casters
/// (`shadows::SHADOW_FAR`, less what a tile's own relief takes).
const CASCADE_CASTERS: f32 = 0.9 * crate::shadows::SHADOW_FAR;
/// A camera this far off the finest map's middle, as a share of its half
/// width, was cut there: the map no longer holds the cascades.
const CUT: f32 = 0.5;
/// A sun turned farther than this between frames was set anew.
const SUN_JUMP_COS: f32 = 0.9998;
/// The maps are drawn again once a tile has gone this much farther of its
/// morph, or back: a walk need not draw one every frame.
const DRIFT: f32 = 1.0 / 64.0;
/// Most marches of a map, each four times as far as the last: they reach
/// across it.
const MARCHES: usize = SIZE.ilog2().div_ceil(2) as usize;
const FIELD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// Which of the tiles on a texel's stretch stands highest is told by depth.
const HIGHEST_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const PARAMS_BYTES: u64 = 64 + 16 * LEVELS as u64;
const PARAMS_STRIDE: u64 = 256;
const WORKGROUP: u32 = 8;
/// No ground (`terrain_horizon.wgsl` `MISSING`).
const MISSING: f64 = -1.0e9;

/// What the maps hold and what drawing them took.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainShadowReadout {
    /// Why the maps are not drawn, though the setting asks for them.
    pub refusal: Option<String>,
    /// The maps now looked up, and how far from the camera they reach.
    pub levels: u32,
    pub reach: f32,
    /// The tiles drawn into them, and how far their ground stretches from
    /// the camera: a ridge past it is not known and shades nothing.
    pub tiles: u32,
    pub ground: f32,
    /// Maps drawn since the renderer was made.
    pub drawn: u64,
    pub bytes: u64,
}

/// The shown ground the maps are drawn from.
#[derive(Default)]
pub(crate) struct Ground {
    /// Its tiles' pages, held so their texels stay theirs.
    pub pages: Vec<Arc<TerrainPage>>,
    /// A part each tile draws as, and the tile as it stood.
    pub parts: Vec<PartId>,
    pub tiles: Vec<GroundTile>,
    pub min: Vec3,
    pub max: Vec3,
}

/// A shown tile as `terrain_horizon.wgsl` `Tile` reads it.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct GroundTile {
    /// Its origin and scale.
    pub place: [f32; 4],
    /// Its morph, as its part's row has it.
    pub fade: [f32; 4],
    pub floors: [f32; 2],
    /// Its page's first texel.
    pub base: u32,
    pub unused: u32,
}

impl GroundTile {
    /// Whether it has morphed on enough since, by its part's row now.
    fn drifted(&self, row: &PartRow) -> bool {
        let [start, end, x, z] = row.fade;
        let gone = (x - self.fade[2]).abs().max((z - self.fade[3]).abs());
        self.fade[..2] != row.fade[..2]
            || self.floors != row.instance[..2]
            || (end > 0.0 && gone > DRIFT * (end - start))
    }
}

/// The sun as the layers name it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sun {
    pub toward: Vec3,
    /// How far its cascades reach.
    pub distance: f32,
}

/// What a drawing of the maps is made from.
#[derive(Clone)]
struct Key {
    ground: Arc<Ground>,
    sun: Sun,
    windows: [[f32; 4]; LEVELS],
    /// The maps the ground needs.
    count: usize,
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.ground, &other.ground)
            && self.sun == other.sun
            && self.count == other.count
            && self.windows[..self.count] == other.windows[..self.count]
    }
}

impl Key {
    fn new(ground: Arc<Ground>, sun: Sun, eye: Vec3) -> Self {
        let first = (sun.distance * CASCADE_COVER / USED)
            .max(1.0)
            .log2()
            .ceil()
            .exp2();
        let windows = std::array::from_fn(|level| {
            let half = first * (level as f32).exp2();
            let texel = 2.0 * half / SIZE as f32;
            let step = texel * SNAP;
            let low = (Vec2::new(eye.x, eye.z) / step).round() * step - half;
            [low.x, low.y, texel, SIZE as f32]
        });
        let extent = ground.extent(eye);
        let count = (1..LEVELS)
            .find(|count| first * ((count - 1) as f32).exp2() * USED >= extent)
            .unwrap_or(LEVELS);
        Self {
            ground,
            sun,
            windows,
            count,
        }
    }

    /// The view from above that reads map `level`.
    fn view(&self, level: usize) -> Mat4 {
        let [x, z, texel, across] = self.windows[level];
        let half = 0.5 * texel * across;
        let (top, down) = self.heights();
        Mat4::from_cols_array(&[
            1.0 / half,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            -1.0 / down,
            0.0,
            0.0,
            -1.0 / half,
            0.0,
            0.0,
            -(x + half) / half,
            (z + half) / half,
            top / down,
            1.0,
        ])
    }

    /// The highest the maps see and how far down.
    fn heights(&self) -> (f32, f32) {
        let top = self.ground.max.y + 1.0;
        (top, top - self.ground.min.y + 1.0)
    }

    /// The step toward the sun that is one texel along its longer axis, how
    /// long it is, and how far the rays rise over a unit's way.
    fn step(&self) -> (Vec2, f32, f32) {
        let toward = self.sun.toward;
        let flat = Vec2::new(toward.x, toward.z);
        let along = flat.length().max(1e-4);
        let direction = if flat.length() < 1e-4 {
            Vec2::X
        } else {
            flat / along
        };
        let step = direction / direction.abs().max_element();
        (step, step.length(), (toward.y / along).max(0.0))
    }

    /// How many marches map `level` takes: as far as the highest ground can
    /// shade the lowest.
    fn marches(&self, level: usize) -> usize {
        let (_, length, rise) = self.step();
        let texel = self.windows[level][2];
        let relief = self.ground.max.y - self.ground.min.y;
        let texels = relief / (rise * length * texel).max(1e-6);
        ((texels.min(SIZE as f32) + 1.0).log2() / 2.0).ceil() as usize
    }
}

impl Ground {
    /// How far it stretches from `eye`, by the larger axis.
    fn extent(&self, eye: Vec3) -> f32 {
        let far = (self.max - eye).abs().max((eye - self.min).abs());
        far.x.max(far.z)
    }
}

/// A drawing under way.
struct Cycle {
    key: Key,
    /// The map to draw next.
    next: usize,
}

struct Pipelines {
    height: wgpu::RenderPipeline,
    march: wgpu::ComputePipeline,
    shadow: wgpu::RenderPipeline,
    height_layout: wgpu::BindGroupLayout,
    march_layout: wgpu::BindGroupLayout,
    shadow_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// The ground of the map being drawn, and what its marches write in turn.
    scratch: [wgpu::Texture; 3],
    highest: wgpu::TextureView,
    /// Each map, spread.
    levels: wgpu::Texture,
}

/// The maps' drawing.
#[derive(Default)]
pub(crate) struct TerrainHorizon {
    refusal: Option<String>,
    pipelines: Option<Pipelines>,
    tiles: Option<wgpu::Buffer>,
    timer: Option<PassTimer>,
    cycle: Option<Cycle>,
    drawn: Option<Key>,
    /// The next drawing brings every map up to date, not one.
    at_once: bool,
    /// The last frame drew a map, so the next has to look whether they are as
    /// it wants them: the sun may have turned on, or the ground morphed,
    /// since the drawing began.
    unchecked: bool,
    maps_drawn: u64,
    /// The ground, and the parts' revision it was gathered at.
    ground: Option<(u64, Arc<Ground>)>,
    /// How far the ground stretched when last asked.
    extent: f32,
}

impl TerrainHorizon {
    /// The ground gathered at `revision`, or what `gather` finds where it has
    /// changed or morphed on since. A drawing under way ends with the ground
    /// it began with, however that morphs.
    pub fn ground(
        &mut self,
        revision: u64,
        rows: &[PartRow],
        gather: impl FnOnce() -> Ground,
    ) -> Arc<Ground> {
        if let Some((at, ground)) = &self.ground {
            let drifted = || {
                let mut tiles = ground.parts.iter().zip(&ground.tiles);
                tiles.any(|(&part, tile)| tile.drifted(&rows[part as usize]))
            };
            if *at == revision && (self.cycle.is_some() || !drifted()) {
                return ground.clone();
            }
        }
        let ground = Arc::new(gather());
        self.ground = Some((revision, ground.clone()));
        ground
    }

    /// No sun asks for maps: let the ground go.
    pub fn rest(&mut self) {
        self.cycle = None;
        self.drawn = None;
        self.ground = None;
        self.refusal = None;
        self.unchecked = false;
        if let Some(timer) = &mut self.timer {
            timer.restart();
        }
    }

    /// Whether further frames may draw more of the maps: until one that finds
    /// nothing to draw.
    pub fn unfinished(&self) -> bool {
        self.unchecked
    }

    /// Have the next frame bring every map up to date.
    pub fn finish(&mut self) {
        self.at_once = true;
        if self.cycle.take().is_some() {
            // Some maps are of the drawing given up.
            self.drawn = None;
        }
    }

    /// Bring the maps, `first` on in `shadows`' layers, toward `ground`, `sun`
    /// and `eye`: one of them, or all where those standing are no use or a
    /// still is drawn.
    /// Returns how many are looked up.
    #[allow(clippy::too_many_arguments, reason = "one drawing's inputs")]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        module: impl FnOnce() -> wgpu::ShaderModule,
        pages: &wgpu::TextureView,
        shadows: &mut ShadowMaps,
        first: usize,
        ground: Arc<Ground>,
        sun: Sun,
        eye: Vec3,
    ) -> usize {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        self.extent = ground.extent(eye);
        let at_once = std::mem::take(&mut self.at_once);
        self.unchecked = false;
        if ground.pages.is_empty() {
            self.cycle = None;
            self.drawn = None;
            return 0;
        }
        self.refusal = gpu.compute_refusal([WORKGROUP, WORKGROUP, 1], 0);
        if self.refusal.is_some() {
            return 0;
        }
        let maps = first..first + LEVELS + 1;
        let wanted = Key::new(ground, sun, eye);
        // Another place in the atlas, or another atlas, holds nothing.
        let lost = shadows.layers[maps.clone()]
            .iter()
            .any(|map| map.stale.any());
        let useless = lost
            || self.drawn.as_ref().is_none_or(|drawn| {
                let [x, z, texel, across] = drawn.windows[0];
                let half = 0.5 * texel * across;
                let off = (Vec2::new(eye.x, eye.z) - Vec2::new(x + half, z + half)).abs();
                drawn.sun.toward.dot(sun.toward) < SUN_JUMP_COS
                    || drawn.sun.distance != sun.distance
                    || off.max_element() > CUT * half
            });
        if useless {
            self.cycle = None;
        } else if self.cycle.is_none() && self.drawn.as_ref() == Some(&wanted) {
            return wanted.count;
        }
        if self.cycle.is_none() {
            self.begin(gpu, module, wanted);
        }
        self.advance(gpu, pages, shadows, first, useless || at_once);
        self.unchecked = true;
        self.drawn.as_ref().map_or(0, |drawn| drawn.count)
    }

    fn begin(&mut self, gpu: &Gpu, module: impl FnOnce() -> wgpu::ShaderModule, key: Key) {
        let pipelines = self
            .pipelines
            .get_or_insert_with(|| Pipelines::new(&gpu.device, &module()));
        if self.timer.is_none() {
            self.timer = PassTimer::new(gpu, "terrain-shadows");
        }
        let bytes: &[u8] = bytemuck::cast_slice(&key.ground.tiles);
        if self
            .tiles
            .as_ref()
            .is_none_or(|buffer| buffer.size() < bytes.len() as u64)
        {
            self.tiles = Some(gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu terrain shadow tiles"),
                size: (bytes.len() as u64).next_power_of_two(),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let tiles = self.tiles.as_ref().expect("made above");
        gpu.queue.write_buffer(tiles, 0, bytes);
        gpu.queue.write_buffer(&pipelines.params, 0, &params(&key));
        self.cycle = Some(Cycle {
            next: key.count - 1,
            key,
        });
    }

    /// Draw the next map, or with `all` those left.
    fn advance(
        &mut self,
        gpu: &Gpu,
        pages: &wgpu::TextureView,
        shadows: &mut ShadowMaps,
        first: usize,
        all: bool,
    ) {
        let (Some(pipelines), Some(tiles), Some(mut cycle)) =
            (&self.pipelines, &self.tiles, self.cycle.take())
        else {
            return;
        };
        let device = &gpu.device;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu terrain shadows"),
        });
        let groups = Groups::new(device, pipelines, tiles, pages);
        let last = if all { 0 } else { cycle.next };
        let start = cycle.next;
        for level in (last..=start).rev() {
            let stamps = |begin: bool, end: bool| {
                self.timer
                    .as_ref()
                    .and_then(|timer| timer.render_writes_between(begin, end))
            };
            groups.spread(
                &mut encoder,
                pipelines,
                &cycle.key,
                level,
                stamps(level == start, false),
            );
            let mut into = |map: usize, slot: usize, end: bool| {
                let layer = &mut shadows.layers[first + map];
                layer.map = cycle.key.view(level);
                layer.stale = Stale::No;
                let tile = layer.tile;
                groups.shade(
                    &mut encoder,
                    pipelines,
                    shadows.page_view(tile.page),
                    tile,
                    slot,
                    stamps(false, end),
                );
                shadows.write_view(&gpu.queue, first + map);
            };
            into(level, shadow_slot(level), level == last && level > 0);
            if level == 0 {
                into(LEVELS, shadow_slot(LEVELS), true);
            }
            self.maps_drawn += 1;
        }
        // Maps the ground does not need have nothing to draw.
        for layer in &mut shadows.layers[first..first + LEVELS] {
            layer.stale = Stale::No;
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
        if last == 0 {
            self.drawn = Some(cycle.key);
        } else {
            cycle.next = last - 1;
            self.cycle = Some(cycle);
        }
    }

    pub fn timing(&self) -> crate::GpuPassTiming {
        self.timer.as_ref().map_or_else(
            || crate::timing::untimed("terrain-shadows"),
            PassTimer::readout,
        )
    }

    pub fn readout(&self) -> TerrainShadowReadout {
        let texels = u64::from(SIZE * SIZE);
        TerrainShadowReadout {
            refusal: self.refusal.clone(),
            levels: self.drawn.as_ref().map_or(0, |drawn| drawn.count as u32),
            reach: self.drawn.as_ref().map_or(0.0, |drawn| {
                let [_, _, texel, across] = drawn.windows[drawn.count - 1];
                0.5 * texel * across * USED
            }),
            tiles: self
                .drawn
                .as_ref()
                .map_or(0, |drawn| drawn.ground.pages.len() as u32),
            ground: self.extent,
            drawn: self.maps_drawn,
            bytes: self
                .pipelines
                .as_ref()
                .map_or(0, |_| texels * 4 * (LEVELS as u64 * 2 + 1 + 4)),
        }
    }
}

/// Where each pass's parameters lie: for each map its marches (the first's
/// also draw its heights), then the shadows of each and of the far ground.
fn march_slot(level: usize, march: usize) -> usize {
    level * MARCHES + march
}

/// The scratch texture march `march` reads.
fn turn(march: usize) -> usize {
    match march {
        0 => 0,
        _ => 2 - march % 2,
    }
}

fn shadow_slot(map: usize) -> usize {
    LEVELS * MARCHES + map
}

const SLOTS: usize = LEVELS * MARCHES + LEVELS + 1;

fn params(key: &Key) -> Vec<u8> {
    let (top, down) = key.heights();
    let (step, length, rise) = key.step();
    let along_x = step.x.abs() >= step.y.abs();
    let sun = [step.x, step.y, length * rise, f32::from(u8::from(along_x))];
    let mut bytes = vec![0u8; SLOTS * PARAMS_STRIDE as usize];
    let mut write = |slot: usize, level: usize, step: [f32; 3], from: usize| {
        let mut floats = [0.0f32; PARAMS_BYTES as usize / 4];
        floats[..4].copy_from_slice(&key.windows[level]);
        floats[4..7].copy_from_slice(&step);
        floats[8..12].copy_from_slice(&sun);
        floats[12..16].copy_from_slice(&[top, 1.0 / down, from as f32, key.count as f32]);
        floats[16..].copy_from_slice(key.windows.as_flattened());
        let at = slot * PARAMS_STRIDE as usize;
        bytes[at..at + PARAMS_BYTES as usize].copy_from_slice(bytemuck::cast_slice(&floats));
    };
    for (level, [_, _, texel, _]) in key.windows.into_iter().enumerate().take(key.count) {
        for march in 0..MARCHES {
            let quarter = (2.0 * march as f32).exp2();
            write(
                march_slot(level, march),
                level,
                [quarter, 0.0, 0.0],
                level + 1,
            );
        }
        let near = step * texel;
        write(
            shadow_slot(level),
            level,
            [near.x, near.y, length * texel * rise],
            level,
        );
    }
    let toward = key.sun.toward * CASCADE_CASTERS;
    write(
        shadow_slot(LEVELS),
        0,
        [toward.x, toward.z, toward.y.max(0.0)],
        0,
    );
    bytes
}

/// One drawing's bindings.
struct Groups {
    height: wgpu::BindGroup,
    /// From the ground to the second scratch texture, on to the third, and
    /// back.
    marches: [wgpu::BindGroup; 3],
    shadow: wgpu::BindGroup,
    height_view: wgpu::TextureView,
}

impl Groups {
    fn new(
        device: &wgpu::Device,
        pipelines: &Pipelines,
        tiles: &wgpu::Buffer,
        pages: &wgpu::TextureView,
    ) -> Self {
        let params = wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &pipelines.params,
                offset: 0,
                size: wgpu::BufferSize::new(PARAMS_BYTES),
            }),
        };
        let texture = |binding: u32, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let views = pipelines
            .scratch
            .each_ref()
            .map(|texture| texture.create_view(&Default::default()));
        let levels = pipelines.levels.create_view(&Default::default());
        let march = |from: usize, to: usize| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu terrain shadow march"),
                layout: &pipelines.march_layout,
                entries: &[
                    params.clone(),
                    texture(2, &views[from]),
                    texture(3, &levels),
                    texture(4, &views[to]),
                ],
            })
        };
        Self {
            height: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu terrain shadow heights"),
                layout: &pipelines.height_layout,
                entries: &[
                    params.clone(),
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: tiles.as_entire_binding(),
                    },
                    texture(17, pages),
                ],
            }),
            marches: [march(0, 1), march(1, 2), march(2, 1)],
            shadow: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu terrain shadow"),
                layout: &pipelines.shadow_layout,
                entries: &[params.clone(), texture(2, &views[0]), texture(3, &levels)],
            }),
            height_view: views[0].clone(),
        }
    }

    /// Draw map `level`'s heights and spread them from the sun.
    fn spread(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &Pipelines,
        key: &Key,
        level: usize,
        stamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let offset = |slot: usize| (slot as u64 * PARAMS_STRIDE) as u32;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu terrain shadow heights"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.height_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: MISSING,
                            ..Default::default()
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &pipelines.highest,
                    depth_ops: Some(wgpu::Operations {
                        load: depth::shadow::CLEAR,
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: stamps,
                ..Default::default()
            });
            pass.set_pipeline(&pipelines.height);
            pass.set_bind_group(0, &self.height, &[offset(march_slot(level, 0))]);
            pass.draw(0..4, 0..key.ground.pages.len() as u32);
        }
        let marches = key.marches(level);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu terrain shadow march"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipelines.march);
            for march in 0..marches {
                pass.set_bind_group(
                    0,
                    &self.marches[turn(march)],
                    &[offset(march_slot(level, march))],
                );
                let groups = SIZE.div_ceil(WORKGROUP);
                pass.dispatch_workgroups(groups, groups, 1);
            }
        }
        encoder.copy_texture_to_texture(
            pipelines.scratch[turn(marches)].as_image_copy(),
            wgpu::TexelCopyTextureInfo {
                texture: &pipelines.levels,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: level as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            crate::target::extent(SIZE, SIZE),
        );
    }

    /// Write a map's tile of the atlas from the spread heights.
    fn shade(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &Pipelines,
        page: &wgpu::TextureView,
        tile: Tile,
        slot: usize,
        stamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let mut pass = crate::frame::tile_pass(encoder, page, tile, Stale::Whole, stamps);
        pass.set_pipeline(&pipelines.shadow);
        pass.set_bind_group(0, &self.shadow, &[(slot as u64 * PARAMS_STRIDE) as u32]);
        pass.draw(0..3, 0..1);
    }
}

impl Pipelines {
    fn new(device: &wgpu::Device, module: &wgpu::ShaderModule) -> Self {
        use wgpu::ShaderStages as Stages;
        let params = |visibility| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(PARAMS_BYTES),
            },
            count: None,
        };
        let field = |binding, visibility, view_dimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension,
                multisampled: false,
            },
            count: None,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let height_layout = layout(
            "render-wgpu terrain shadow heights",
            &[
                params(Stages::VERTEX_FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: Stages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 17,
                    visibility: Stages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        );
        let march_layout = layout(
            "render-wgpu terrain shadow march",
            &[
                params(Stages::COMPUTE),
                field(2, Stages::COMPUTE, wgpu::TextureViewDimension::D2),
                field(3, Stages::COMPUTE, wgpu::TextureViewDimension::D2Array),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: Stages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: FIELD_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        );
        let shadow_layout = layout(
            "render-wgpu terrain shadow",
            &[
                params(Stages::FRAGMENT),
                field(2, Stages::FRAGMENT, wgpu::TextureViewDimension::D2),
                field(3, Stages::FRAGMENT, wgpu::TextureViewDimension::D2Array),
            ],
        );
        let piped = |label, group: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(group)],
                immediate_size: 0,
            })
        };
        let texture = |label, layers, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: SIZE,
                    height: SIZE,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let height = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu terrain shadow heights"),
            layout: Some(&piped("render-wgpu terrain shadow heights", &height_layout)),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_height"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: HIGHEST_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(depth::shadow::NO_FARTHER),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_height"),
                compilation_options: Default::default(),
                targets: &[Some(FIELD_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let march = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("render-wgpu terrain shadow march"),
            layout: Some(&piped("render-wgpu terrain shadow march", &march_layout)),
            module,
            entry_point: Some("cs_march"),
            compilation_options: Default::default(),
            cache: None,
        });
        let shadow = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu terrain shadow"),
            layout: Some(&piped("render-wgpu terrain shadow", &shadow_layout)),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_shadow"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        let read = wgpu::TextureUsages::TEXTURE_BINDING;
        let marched = read | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC;
        Self {
            height,
            march,
            shadow,
            height_layout,
            march_layout,
            shadow_layout,
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu terrain shadow parameters"),
                size: SLOTS as u64 * PARAMS_STRIDE,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            scratch: [
                texture(
                    "render-wgpu terrain shadow heights",
                    1,
                    FIELD_FORMAT,
                    marched | wgpu::TextureUsages::RENDER_ATTACHMENT,
                ),
                texture("render-wgpu terrain shadow march", 1, FIELD_FORMAT, marched),
                texture("render-wgpu terrain shadow march", 1, FIELD_FORMAT, marched),
            ],
            highest: texture(
                "render-wgpu terrain shadow highest",
                1,
                HIGHEST_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            )
            .create_view(&Default::default()),
            levels: texture(
                "render-wgpu terrain shadow heights spread",
                LEVELS as u32,
                FIELD_FORMAT,
                read | wgpu::TextureUsages::COPY_DST,
            ),
        }
    }
}

/// The layers a directional light's maps take after its own, for the light
/// in row `row`: each map's, then the far ground's.
pub(crate) fn layers(
    direction: Vec3,
    distance: f32,
    row: u32,
) -> impl Iterator<Item = LayerSource> {
    (0..=LEVELS as u32).map(move |index| LayerSource::Horizon {
        direction,
        distance,
        index,
        row,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(toward: Vec3, eye: Vec3) -> Key {
        let ground = Ground {
            min: Vec3::new(-4000.0, -20.0, -4000.0),
            max: Vec3::new(4000.0, 380.0, 4000.0),
            ..Default::default()
        };
        let sun = Sun {
            toward: toward.normalize(),
            distance: 100.0,
        };
        Key::new(Arc::new(ground), sun, eye)
    }

    #[test]
    fn the_finest_map_holds_the_cascades_and_the_widest_the_ground() {
        for eye in [Vec3::ZERO, Vec3::new(1234.5, 40.0, -777.0)] {
            let key = key(Vec3::new(1.0, 0.1, 0.3), eye);
            let used = |level: usize| {
                let [x, z, texel, across] = key.windows[level];
                let half = 0.5 * texel * across;
                let off = (Vec2::new(eye.x, eye.z) - Vec2::new(x + half, z + half)).abs();
                half - 2.0 * texel - off.max_element()
            };
            assert!(used(0) >= 100.0 * CASCADE_COVER, "{}", used(0));
            assert!(used(key.count - 1) >= key.ground.extent(eye));
            assert!(key.count < 2 || used(key.count - 2) < key.ground.extent(eye) * 1.2);
        }
    }

    #[test]
    fn a_view_from_above_finds_a_place_where_the_map_draws_it() {
        let key = key(Vec3::new(1.0, 0.1, 0.3), Vec3::new(90.0, 0.0, 30.0));
        let [x, z, texel, across] = key.windows[1];
        let at = Vec3::new(x + 10.5 * texel, 100.0, z + 200.5 * texel);
        let ndc = key.view(1).project_point3(at);
        let local = Vec2::new(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * across;
        assert!((local - Vec2::new(10.5, 200.5)).length() < 1e-2, "{local}");
        let (top, down) = key.heights();
        assert!((ndc.z - (top - 100.0) / down).abs() < 1e-5);
    }

    #[test]
    fn a_march_reaches_as_far_as_the_relief_can_shade() {
        let low = key(Vec3::new(1.0, 0.05, 0.0), Vec3::ZERO);
        // 400 of relief at a twentieth: 8 km, past every map's width of texels.
        assert_eq!(low.marches(0), MARCHES);
        let high = key(Vec3::new(1.0, 1.0, 0.0), Vec3::ZERO);
        let texel = high.windows[2][2];
        assert!((1 << (2 * high.marches(2))) as f32 * texel >= 400.0);
        assert!((1 << (2 * high.marches(2))) as f32 * texel <= 3400.0);
    }
}
