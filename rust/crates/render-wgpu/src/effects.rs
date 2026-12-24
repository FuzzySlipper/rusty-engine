//! Sprites and particles.
//!
//! Sprites are retained nodes (`NodeKind::Sprite`); their quads depend on the
//! camera (billboard orientation, pixel size, viewport placement), so each
//! view pass builds one instance row per visible sprite from the node's
//! propagated world matrix. There is no parent walk. Frames come from the
//! retained descriptor, and `UpdateSprite` carries playback, which the Engine
//! advances on update time.
//!
//! Parts rigs (`NodeKind::PartsRig`, `parts_rigs.rs`) draw as sprites do:
//! each view places a rig's plane by a sprite row, and the rig's pieces,
//! built into its own buffers once per pose, draw on it in runs. A rig placed
//! in the viewport is UI art: it draws after its view's finish, into the
//! finished image without depth, one sample a pixel, so its pages' colours
//! reach the screen as authored, not fogged, exposed, graded or tone mapped.
//!
//! Particles are `PresentationOp::Particle` emitters simulated in
//! [`crate::particles`] on Engine update time only.
//!
//! In a view pass, sprites and particles draw after the world's opaque parts:
//! solid sprites, then the world's blended parts, then blended sprites back to
//! front, then particle cubes and billboards. A soft billboard (a positive
//! `softness_metres`) fades out as it nears the world behind it, which needs
//! the world's depth as a texture, so soft billboards draw last in their own
//! pass over the world's HDR target (`frame/view.rs`, "render-wgpu particles"),
//! testing and fading against that depth in their fragment shader.
//!
//! Beside a motion target (`motion.rs`), particles write their motion from
//! where they were drawn in the previous frame; sprites write none.

use std::collections::{BTreeMap, HashMap};

use glam::{Mat3, Mat4, Quat, Vec3};
use render_model::{
    BillboardMode, PartsRigBlend, PartsRigInstanceDescriptor, RenderHandle, SpriteAlphaMode,
    SpriteBlendMode, SpriteDepthPolicy, SpriteInstanceDescriptor, SpriteLightingMode,
    SpriteMaterialDescriptor, SpriteSizeMode, SpriteViewportFit, SpriteViewportPlacement,
};
use render_presentation::{
    ParticleBlendMode, ParticleEmitterDescriptor, ParticleVisual, PresentationFrameDiff,
    PresentationOp,
};

use crate::camera::CameraMatrices;
use crate::frame::{PixelRect, ViewLayer, ViewPass};
use crate::motion::MotionWrite;
use crate::particles::{EntityPositions, ParticleIssue};
use crate::parts_rigs::{RigGeometry, RigRun, RIG_VERTEX_BYTES};
use crate::pipelines::VERTEX_FLOATS;
use crate::resources::{self, ResourceSource};
use crate::tables::{AtlasRow, GpuMesh, GpuTexture, NodeKind, SpriteRow};
use crate::target::{ColorTarget, DEPTH_FORMAT};
use crate::{ApplyIssue, Gpu, Renderer};

mod broad;
mod grid;
pub(crate) use grid::linear_srgb;

pub use grid::PartsRigGridReadout;

/// Particle billboards are drawn `size × 24` pixels across.
const PARTICLE_PIXELS_PER_UNIT: f32 = 24.0;
const SPRITE_ROW_FLOATS: usize = 40;
/// A sprite batch instance's row: world centre, atlas frame, quad.
const BATCH_ROW_FLOATS: usize = 12;
/// A sprite batch's corner vertex: corner, then what every instance shares
/// (tint, lighting, softness and facing, the node's axes, emission).
const BATCH_CORNER_FLOATS: usize = 26;
/// Viewport-placed sprites sit mid-depth (GL clip z 0).
const PLACEMENT_DEPTH: f32 = 0.5;

/// Pipeline state a sprite needs, from its depth policy and alpha mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SpriteState {
    depth_test: bool,
    depth_write: bool,
    blend: bool,
    /// A blended sprite added to the frame rather than drawn over it.
    additive: bool,
    /// A blended sprite fading against the world's depth: drawn in the
    /// particle pass after the world, by its own depth test.
    soft: bool,
    /// A sprite batch: its instances' rows are its own buffer, drawn at once.
    batch: bool,
}

/// Pipeline state of one run of a parts rig's pieces.
///
/// A rig's pieces lie on one plane, but each triangle's depth is its own
/// interpolation of it: on a plane turned from the view, a later piece can
/// land a little behind an earlier one. So the pieces' colours are drawn
/// without writing depth, in the pose's order, and a solid rig's depth is
/// written after them by a pass of its normal pieces (`depth_write`) that
/// leaves the colour as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RigState {
    depth_test: bool,
    /// The depth pass.
    depth_write: bool,
    /// Drawn as solid sprites are: normal pieces cover their pixels.
    solid: bool,
    blend: PartsRigBlend,
    /// A viewport-placed rig's, drawn into its view's finished image after
    /// the finish, without depth (`EffectsPass::finished`).
    finished: bool,
    /// A grid rig's, drawn into its scratch image (`effects/grid.rs`), whose
    /// blocks take the volumetric fog.
    scratch: bool,
}

/// Where a rig's pieces draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RigPlace {
    World,
    /// See [`RigState::scratch`].
    Scratch,
    /// See [`RigState::finished`].
    Finished,
}

/// Colour, detail (normal or height), tint mask and emission map texture
/// name ids (`Tables::names`); `None` is the 1×1 white texture, or the colour
/// texture again for the detail slot. The white mask tints the whole sprite,
/// and the white map emits over all of it.
type SpriteTextures = (Option<u32>, Option<u32>, Option<u32>, Option<u32>);

struct SpriteDraw {
    state: SpriteState,
    textures: SpriteTextures,
    render_order: i32,
    depth: f32,
    /// Unused by a batch, which draws its own rows.
    row: [f32; SPRITE_ROW_FLOATS],
    batch: Option<RenderHandle>,
    /// A parts rig's view, placed by the row: its pieces draw from its
    /// buffers.
    rig: Option<RigKey>,
    /// A solid rig whose pose has additive, multiply or screen pieces: they
    /// blend over what is behind them, so it draws with the blended draws,
    /// back to front after everything solid, still solid itself.
    blends_over: bool,
    /// A rig placed in the viewport: drawn after the finish.
    finished: bool,
    /// A rig drawn on a screen-pixel grid, where it draws this view.
    grid: Option<grid::GridPlacement>,
    /// The height in the world of its lowest point; infinite for one placed
    /// in the viewport, which no sea lies over.
    lowest: f32,
}

impl SpriteDraw {
    /// Drawn with the blended draws, back to front.
    fn late(&self) -> bool {
        self.state.blend || self.blends_over
    }
}

/// One view of a parts rig node: the node and the view's index.
type RigKey = (RenderHandle, u32);

/// A sprite or parts rig drawn into one shadow layer (`effects.wgsl`
/// `vs_sprite_caster`): its row in the caster rows, placed as the layer's
/// light sees it, and its textures, or the view of the rig the light sees.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpriteCaster {
    instance: u32,
    textures: SpriteTextures,
    rig: Option<RigKey>,
    /// A sprite batch: its own rows, turned to the light by the caster row
    /// at `instance` (`vs_sprite_batch_caster`).
    batch: Option<RenderHandle>,
}

/// What one view pass draws of this family, prepared before the pass.
#[derive(Default)]
pub(crate) struct EffectsPass {
    /// Sprites by their instance in the sprite rows: solid sprites, then
    /// blended ones in back-to-front order (the soft ones among them drawn
    /// after the world instead), then soft sprites.
    solid: Vec<SpriteInstance>,
    blended: Vec<BlendedSprite>,
    soft_sprites: Vec<SpriteInstance>,
    /// Rigs placed in the viewport, in draw order: they draw after the
    /// view's finish, into its finished image, as their pages' colours
    /// are, unexposed, ungraded and not tone mapped (`draw_finished`).
    finished: Vec<SpriteInstance>,
    /// Rigs on a screen-pixel grid, drawn smooth into their regions (x, y,
    /// width, height in target pixels) of the scratch image before the
    /// world pass (`grid.rs`); their block quads are among the solid draws.
    grid: Vec<(SpriteInstance, [u32; 4])>,
    particles: ParticleRuns,
    /// The soft sprites and the particles that may lie under the sea, which
    /// its submerged layer draws as well (`ocean/submerged.rs`).
    submerged_sprites: Vec<SpriteInstance>,
    submerged: ParticleRuns,
    /// Where the sprites and rigs the world's lights light stand.
    pub lit: Vec<crate::tables::Aabb>,
    /// Sprite nodes examined for this pass.
    pub sprite_candidates: u32,
    /// Sprites the pass's batches draw.
    pub batch_instances: u32,
}

/// The particles a view draws, by the draws its list makes (`particles`
/// `Card::encode_list`): cubes, then hard billboards, then soft ones.
#[derive(Default)]
struct ParticleRuns(Vec<ParticleRun>);

/// Particles drawn by one call: they share what they are drawn as.
#[derive(Clone, Copy)]
struct ParticleRun {
    look: ParticleLook,
    /// Its first row, of the most it may have.
    first: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ParticleLook {
    /// Those that meet what the scene draws write no depth: they would meet
    /// themselves in it.
    Cube { lit: bool, meets_world: bool },
    Billboard {
        path: BillboardPath,
        additive: bool,
        texture: u32,
    },
}

impl ParticleLook {
    /// How `descriptor`'s particles draw, with their sprite's `texture`.
    fn of(descriptor: &ParticleEmitterDescriptor, texture: Option<u32>) -> Option<Self> {
        let lit = descriptor.lit;
        match descriptor.visual {
            ParticleVisual::Cube => Some(Self::Cube {
                lit,
                meets_world: (descriptor.collision.as_ref())
                    .is_some_and(|collision| collision.world),
            }),
            ParticleVisual::Billboard { .. } | ParticleVisual::Shape { .. } => {
                Some(Self::Billboard {
                    path: BillboardPath {
                        soft: descriptor.softness_metres > 0.0,
                        broad: false,
                        lit,
                    },
                    additive: descriptor.blend == ParticleBlendMode::Additive,
                    texture: texture?,
                })
            }
        }
    }

    fn part(self) -> Part {
        match self {
            Self::Billboard { path, .. } if path.broad => Part::Broad,
            Self::Billboard { path, .. } if path.soft => Part::Soft,
            _ => Part::Hard,
        }
    }
}

/// The particles a pass draws: with the world, after it, or into the broad
/// ones' picture.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Hard,
    Soft,
    Broad,
}

impl ParticleRuns {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The sea a view looks down on: what may lie under it, blended, draws into
/// its submerged layer too.
#[derive(Clone, Copy)]
pub(crate) struct SeaOver {
    /// No wave stands higher.
    pub crest: f32,
    /// The layer's target.
    pub layer: ColorTarget,
}

/// Which pipelines a billboard takes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BillboardPath {
    /// Drawn in the particle pass after the world's, not in the world pass.
    soft: bool,
    /// Soft, and drawn into the broad ones' picture (`broad.rs`).
    broad: bool,
    /// The scene lights it.
    lit: bool,
}

impl BillboardPath {
    fn index(self) -> usize {
        ((usize::from(self.soft) + usize::from(self.broad)) << 1) | usize::from(self.lit)
    }
}

/// A blended sprite with the keys the world pass merges it by: transparent
/// objects sort by render order, then back to front.
struct BlendedSprite {
    state: SpriteState,
    textures: SpriteTextures,
    render_order: i32,
    /// Squared distance from the view's eye.
    depth: f32,
    instance: u32,
    batch: Option<RenderHandle>,
    rig: Option<RigKey>,
    /// It may lie under the sea.
    submerged: bool,
}

/// One sprite's draw: its pipeline state, textures and row, or the batch
/// whose rows it draws.
#[derive(Clone, Copy)]
struct SpriteInstance {
    state: SpriteState,
    textures: SpriteTextures,
    instance: u32,
    batch: Option<RenderHandle>,
    rig: Option<RigKey>,
    /// A grid rig's block quad: its row in the grid rows.
    grid: Option<u32>,
}

/// A parts rig's buffers, built from its pose and drawing when either
/// changes, not per view, and dropped with its node.
struct RigBuffers {
    /// The pose and drawing generation they were built from.
    pose: u64,
    generation: u64,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    runs: Vec<RigRun>,
    /// Its vertices' bounds in rig units: min x, min y, max x, max y.
    bounds: [f32; 4],
    /// Its lighting reads its pages' detail maps (authored normal or depth).
    detail: bool,
}

/// A sprite batch's buffers, built when the batch, its node's place or its
/// shared values change, not per view, and dropped with its node.
struct BatchBuffers {
    /// The instances, node matrix and atlas the rows were built from.
    instances: std::sync::Arc<[render_model::SpriteBatchInstance]>,
    world: Mat4,
    rows: wgpu::Buffer,
    count: u32,
    corner_values: [f32; BATCH_CORNER_FLOATS * 4],
    corners: wgpu::Buffer,
}

impl EffectsPass {
    /// Sort key of the `index`th blended sprite: (render order, squared
    /// distance from the eye), drawn in ascending order, farther first.
    pub fn blended_key(&self, index: usize) -> Option<(i32, f32)> {
        self.blended
            .get(index)
            .map(|sprite| (sprite.render_order, sprite.depth))
    }

    pub fn draws(&self) -> u32 {
        (self.solid.len()
            + self.blended.len()
            + self.soft_sprites.len()
            + self.finished.len()
            + self.particles.0.len()) as u32
    }

    /// Whether rigs placed in the viewport draw after the finish.
    pub fn finishes(&self) -> bool {
        !self.finished.is_empty()
    }

    /// Whether the pass draws particles or soft sprites, which read the
    /// world's depth after its blended draws.
    pub fn particles(&self) -> bool {
        !self.particles.is_empty() || !self.soft_sprites.is_empty()
    }

    /// Whether the `index`th blended sprite may lie under the sea.
    pub fn sprite_submerged(&self, index: usize) -> bool {
        self.blended
            .get(index)
            .is_some_and(|sprite| sprite.submerged)
    }

    /// Whether any particle or soft sprite may lie under the sea.
    pub fn particles_submerged(&self) -> bool {
        !self.submerged.is_empty() || !self.submerged_sprites.is_empty()
    }

    /// Whether any sprite or billboard needs the particle pass after the world's.
    pub fn soft(&self) -> bool {
        !self.soft_sprites.is_empty()
            || self
                .particles
                .0
                .iter()
                .any(|run| run.look.part() == Part::Soft)
    }

    /// Whether any billboard may be a broad one.
    pub fn broad(&self) -> bool {
        self.particles
            .0
            .iter()
            .any(|run| run.look.part() == Part::Broad)
    }

    /// The particles drawn into `format`.
    fn particles_into(&self, format: ColorTarget) -> &ParticleRuns {
        if format.submerged {
            &self.submerged
        } else {
            &self.particles
        }
    }
}

/// An instance buffer that grows by doubling and is rewritten per view pass.
struct Rows {
    label: &'static str,
    buffer: wgpu::Buffer,
}

impl Rows {
    fn new(device: &wgpu::Device, label: &'static str) -> Self {
        Self {
            label,
            buffer: rows_buffer(device, label, 4096),
        }
    }

    fn write(&mut self, gpu: &Gpu, rows: &[f32]) {
        let bytes = (rows.len() * 4) as u64;
        if bytes > self.buffer.size() {
            self.buffer = rows_buffer(&gpu.device, self.label, bytes.next_power_of_two());
        }
        if !rows.is_empty() {
            gpu.queue
                .write_buffer(&self.buffer, 0, bytemuck::cast_slice(rows));
        }
    }
}

fn rows_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Billboard pipelines by blend: alpha, additive.
type BlendPipelines = [wgpu::RenderPipeline; 2];

struct FormatPipelines {
    format: ColorTarget,
    sprites: HashMap<SpriteState, wgpu::RenderPipeline>,
    rigs: HashMap<RigState, wgpu::RenderPipeline>,
    /// Grid rigs' block quads, by depth test and write (`grid.rs`).
    grids: HashMap<(bool, bool), wgpu::RenderPipeline>,
    /// Billboards by path (`BillboardPath::index`): the hard, unlit ones made
    /// with the format, the others at the first emitter that takes them. Hard
    /// ones are depth-tested by the world pass; soft ones test the world's
    /// depth themselves.
    billboards: [Option<BlendPipelines>; 6],
    /// The broad ones' picture over the view.
    broad_over: Option<wgpu::RenderPipeline>,
    /// Cubes, unlit and lit, the lit made at the first lit emitter.
    /// By whether they are lit, and whether they meet the world.
    cubes: [[Option<wgpu::RenderPipeline>; 2]; 2],
}

/// The soft billboard pass's layouts for one depth sample count: the world's
/// depth bound in group 2 (`effects.wgsl` `scene_depth*`), and for the
/// billboards the view's powder smoke beside it (`smoke_*`).
struct SoftLayouts {
    depth: wgpu::BindGroupLayout,
    seen: wgpu::BindGroupLayout,
    pipeline: wgpu::PipelineLayout,
}

/// A view's powder smoke for what draws after it (`Powder::seen`).
#[derive(Clone)]
pub(crate) struct SeenSmoke {
    pub picture: wgpu::TextureView,
    pub distances: wgpu::TextureView,
    /// The view's place in its target: first pixel and size.
    pub viewport: wgpu::Buffer,
}

/// Which `SoftLayouts` a view's depth takes: single-sample or multisampled.
fn soft_index(samples: u32) -> usize {
    usize::from(samples > 1)
}

pub(crate) struct Effects {
    shader: wgpu::ShaderModule,
    /// The same with MOTION, for particles beside a motion target, made
    /// when one first draws (`prepare_effects`).
    motion_shader: Option<wgpu::ShaderModule>,
    /// The same with SUBMERGED, for the sea's submerged layer, made when
    /// something first lies there.
    submerged_shader: Option<wgpu::ShaderModule>,
    sprite_layout: wgpu::BindGroupLayout,
    particle_layout: wgpu::BindGroupLayout,
    sprite_pipeline_layout: wgpu::PipelineLayout,
    /// Soft sprites: the sprite layout with the world's depth in group 2.
    soft_sprite_layouts: [wgpu::PipelineLayout; 2],
    particle_pipeline_layout: wgpu::PipelineLayout,
    soft_layouts: [SoftLayouts; 2],
    broad: broad::Broad,
    /// Where the view being encoded lies (`broad::place`).
    broad_place: wgpu::Buffer,
    /// The powder smoke of a view without any.
    clear: SeenSmoke,
    cube_pipeline_layout: wgpu::PipelineLayout,
    corners: wgpu::Buffer,
    sprite_rows: Rows,
    formats: Vec<FormatPipelines>,
    sprite_bind_groups: HashMap<SpriteTextures, wgpu::BindGroup>,
    /// The rows of the sprites and rigs that cast, as each shadow layer's
    /// light places them, and their pipelines (sprite, rig, batch), made when one
    /// first casts.
    caster_rows: Rows,
    caster_pipelines: Option<[wgpu::RenderPipeline; 3]>,
    /// Sprite batches' buffers, by node.
    batches: HashMap<RenderHandle, BatchBuffers>,
    /// Parts rigs' buffers, by node and view.
    rigs: HashMap<RigKey, RigBuffers>,
    rig_scratch: RigGeometry,
    /// Rigs drawn on a screen-pixel grid (`grid.rs`).
    grid: grid::Grid,
    /// Particle sprite textures by slot, and each identity's slot. A slot
    /// lives while an emitter or live particle holds it (`Particles`), then
    /// its binding is dropped and the slot reused.
    particle_textures: Vec<Option<ParticleTexture>>,
    particle_texture_ids: HashMap<String, u32>,
    free_particle_slots: Vec<u32>,
    nearest: wgpu::Sampler,
    // Scratch reused across view passes: no per-particle allocation per frame.
    sprite_scratch: Vec<SpriteDraw>,
    row_scratch: Vec<f32>,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

impl SeenSmoke {
    /// Of a view of no size: none.
    fn none(device: &wgpu::Device) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu no smoke"),
            size: crate::target::extent(1, 1),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Self {
            picture: view.clone(),
            distances: view,
            viewport: Self::viewport(device),
        }
    }

    pub fn viewport(device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu smoke viewport"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }
}

impl Effects {
    pub fn new(
        gpu: &Gpu,
        frame_layout: &wgpu::BindGroupLayout,
        shader: wgpu::ShaderModule,
    ) -> Self {
        let device = &gpu.device;
        let sprite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu sprite"),
            entries: &[
                texture_entry(10),
                sampler_entry(11),
                texture_entry(12),
                sampler_entry(13),
                texture_entry(14),
                sampler_entry(15),
                texture_entry(16),
                sampler_entry(17),
            ],
        });
        let particle_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu particle"),
            entries: &[texture_entry(20), sampler_entry(21)],
        });
        let pipeline_layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let soft_layouts = [false, true].map(|multisampled| {
            let depth = wgpu::BindGroupLayoutEntry {
                binding: 30 + u32::from(multisampled),
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled,
                },
                count: None,
            };
            let viewport = wgpu::BindGroupLayoutEntry {
                binding: 34,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                ..depth
            };
            let place = wgpu::BindGroupLayoutEntry {
                binding: 35,
                ..viewport
            };
            let seen = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu particle scene"),
                entries: &[depth, texture_entry(32), texture_entry(33), viewport, place],
            });
            let depth = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu scene depth"),
                entries: &[depth],
            });
            SoftLayouts {
                pipeline: pipeline_layout(
                    "render-wgpu soft particle",
                    &[Some(frame_layout), Some(&particle_layout), Some(&seen)],
                ),
                depth,
                seen,
            }
        });
        let soft_sprite_layouts = [0, 1].map(|index| {
            pipeline_layout(
                "render-wgpu soft sprite",
                &[
                    Some(frame_layout),
                    Some(&sprite_layout),
                    Some(&soft_layouts[index].seen),
                ],
            )
        });
        let corners: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        Self {
            shader,
            motion_shader: None,
            submerged_shader: None,
            sprite_pipeline_layout: pipeline_layout(
                "render-wgpu sprite",
                &[Some(frame_layout), Some(&sprite_layout)],
            ),
            soft_sprite_layouts,
            particle_pipeline_layout: pipeline_layout(
                "render-wgpu particle",
                &[Some(frame_layout), Some(&particle_layout)],
            ),
            broad: broad::Broad::new(device, frame_layout, &soft_layouts),
            broad_place: SeenSmoke::viewport(device),
            soft_layouts,
            clear: SeenSmoke::none(device),
            cube_pipeline_layout: pipeline_layout(
                "render-wgpu particle cube",
                &[Some(frame_layout)],
            ),
            sprite_layout,
            particle_layout,
            corners: crate::gpu::buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("render-wgpu quad corners"),
                    contents: bytemuck::cast_slice(&corners),
                    usage: wgpu::BufferUsages::VERTEX,
                },
            ),
            sprite_rows: Rows::new(device, "render-wgpu sprite rows"),
            formats: Vec::new(),
            sprite_bind_groups: HashMap::new(),
            caster_rows: Rows::new(device, "render-wgpu sprite caster rows"),
            caster_pipelines: None,
            batches: HashMap::new(),
            rigs: HashMap::new(),
            rig_scratch: RigGeometry::default(),
            grid: grid::Grid::new(gpu, frame_layout),
            particle_textures: Vec::new(),
            particle_texture_ids: HashMap::new(),
            free_particle_slots: Vec::new(),
            nearest: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu particle"),
                ..Default::default()
            }),
            sprite_scratch: Vec::new(),
            row_scratch: Vec::new(),
        }
    }

    /// Rebuild every sprite batch's rows at its next draw: an atlas, and so
    /// its frames, changed.
    pub fn forget_sprite_batches(&mut self) {
        self.batches.clear();
    }

    /// Drop a destroyed or replaced node's sprite batch or parts rig
    /// buffers.
    pub fn forget_sprite_batch(&mut self, node: RenderHandle) {
        self.batches.remove(&node);
        self.rigs.retain(|(handle, _), _| *handle != node);
    }

    /// At the start of a frame (`grid.rs`).
    pub fn begin_frame(&mut self, gpu: &Gpu) {
        self.grid.begin_frame(gpu);
        self.broad.begin_frame();
    }

    /// What grid rigs drew over the last frame.
    pub fn grid_readout(&self) -> PartsRigGridReadout {
        self.grid.last
    }

    /// Drop cached sprite bindings of a texture that was redefined or released.
    pub fn forget_texture(&mut self, id: u32) {
        self.sprite_bind_groups.retain(|textures, _| {
            ![textures.0, textures.1, textures.2, textures.3].contains(&Some(id))
        });
    }

    /// A parts rig's draw in this view: the rig view nearest the bearing
    /// the camera sees it from, its buffers made ready for its pose, and the
    /// row placing its plane. None when that view has no pose, drawing or
    /// piece to draw, or no size this view. `anchored` is a placed rig's
    /// rectangle at the rect its UI anchor reports, while the page reports it.
    /// `render_scale` is the view's, by which a rig on a screen-pixel grid is
    /// placed on it; None places none (a shadow layer's light).
    fn prepare_rig(
        &mut self,
        gpu: &Gpu,
        handle: RenderHandle,
        rig: &crate::parts_rigs::PartsRigRow,
        assets: &crate::tables::Slots<crate::parts_rigs::PartsRigAssetRow>,
        world: &Mat4,
        (camera, viewport, pixel_ratio, anchored, render_scale): (
            &CameraMatrices,
            PixelRect,
            f32,
            Option<SpriteViewportPlacement>,
            Option<f32>,
        ),
    ) -> Option<SpriteDraw> {
        let descriptor = &rig.descriptor;
        let index = descriptor.view_seen(&world.to_cols_array_2d(), &rig_camera(camera));
        let (view, row_view) = (&descriptor.views[index], rig.views.get(index)?);
        let key = (handle, index as u32);
        let asset = assets.get(row_view.asset)?;
        let pose = row_view.pose.as_ref()?;
        let stale = self.rigs.get(&key).is_none_or(|buffers| {
            buffers.pose != row_view.pose_revision || buffers.generation != asset.generation
        });
        if stale {
            let geometry = &mut self.rig_scratch;
            crate::parts_rigs::build(asset, pose, geometry);
            let vertices: &[u8] = bytemuck::cast_slice(&geometry.vertices);
            let indices: &[u8] = bytemuck::cast_slice(&geometry.indices);
            let fits = self.rigs.get(&key).is_some_and(|buffers| {
                buffers.vertices.size() >= vertices.len() as u64
                    && buffers.indices.size() >= indices.len() as u64
            });
            if !fits {
                let buffer = |label, bytes: usize, usage| {
                    gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some(label),
                        size: (bytes.max(256) as u64).next_power_of_two(),
                        usage: usage | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                };
                // Geometry past the device's buffer size (or memory) is a
                // wgpu error, which panics outside an error scope (`gpu.rs`):
                // the rig draws nothing while its pose and asset stay.
                let made = crate::gpu::allocating(&gpu.device, || {
                    (
                        buffer(
                            "render-wgpu parts rig vertices",
                            vertices.len(),
                            wgpu::BufferUsages::VERTEX,
                        ),
                        buffer(
                            "render-wgpu parts rig indices",
                            indices.len(),
                            wgpu::BufferUsages::INDEX,
                        ),
                    )
                });
                let (vertex_buffer, index_buffer) = match made {
                    Ok(made) => made,
                    Err(error) => {
                        static SAID: std::sync::Once = std::sync::Once::new();
                        SAID.call_once(|| {
                            crate::gpu::report(&format!(
                                "render-wgpu: a parts rig's geometry could not be uploaded and draws nothing: {error}"
                            ));
                        });
                        // Kept refused for this pose and asset, in the
                        // smallest buffers and with no runs: it is not built
                        // again until either changes.
                        self.rigs.insert(
                            key,
                            RigBuffers {
                                pose: row_view.pose_revision,
                                generation: asset.generation,
                                vertices: buffer(
                                    "render-wgpu parts rig vertices",
                                    0,
                                    wgpu::BufferUsages::VERTEX,
                                ),
                                indices: buffer(
                                    "render-wgpu parts rig indices",
                                    0,
                                    wgpu::BufferUsages::INDEX,
                                ),
                                runs: Vec::new(),
                                bounds: [0.0; 4],
                                detail: false,
                            },
                        );
                        return None;
                    }
                };
                self.rigs.insert(
                    key,
                    RigBuffers {
                        pose: 0,
                        generation: 0,
                        vertices: vertex_buffer,
                        indices: index_buffer,
                        runs: Vec::new(),
                        bounds: [0.0; 4],
                        detail: false,
                    },
                );
            }
            let buffers = self.rigs.get_mut(&key)?;
            if !vertices.is_empty() {
                gpu.queue.write_buffer(&buffers.vertices, 0, vertices);
                gpu.queue.write_buffer(&buffers.indices, 0, indices);
            }
            buffers.pose = row_view.pose_revision;
            buffers.generation = asset.generation;
            buffers.runs.clone_from(&geometry.runs);
            buffers.bounds = geometry.bounds;
        }
        let buffers = self.rigs.get_mut(&key)?;
        buffers.detail = matches!(
            descriptor.material.lighting,
            SpriteLightingMode::AuthoredNormal | SpriteLightingMode::AuthoredDepth
        );
        let buffers = &*buffers;
        let first = *buffers.runs.first()?;
        let mirror = if view.mirror { -1.0 } else { 1.0 };
        let model = match &descriptor.viewport_placement {
            Some(placement) => rig_viewport_model(
                anchored.unwrap_or(placement.rectangle),
                placement.frame,
                mirror,
                descriptor.texel_snap,
                camera,
                viewport,
            )?,
            None => {
                let pixels = (descriptor.size_mode == SpriteSizeMode::Pixel)
                    .then_some([descriptor.scale; 2]);
                let placed = match pixels {
                    Some(_) => *world,
                    None => *world * Mat4::from_scale(Vec3::splat(descriptor.scale)),
                };
                facing_model(
                    &placed,
                    descriptor.billboard,
                    pixels,
                    descriptor.material.authored_facing,
                    camera,
                    viewport,
                    pixel_ratio,
                )?
            }
        };
        let (state, cutoff) = parts_rig_state(descriptor);
        let material = &descriptor.material;
        let ([mode, strength, bias], _) = material_lighting(material, first.detail, None);
        let mut row = [0.0; SPRITE_ROW_FLOATS];
        row[..16].copy_from_slice(&model.to_cols_array());
        row[16..18].copy_from_slice(&[descriptor.texel_snap, mirror]);
        // The frame it draws inside, in its plane's (mirrored) units.
        row[24..28].copy_from_slice(&match &descriptor.viewport_placement {
            Some(placement) => {
                let [x0, y0, x1, y1] = placement.frame;
                if view.mirror {
                    [-x1, y0, -x0, y1]
                } else {
                    [x0, y0, x1, y1]
                }
            }
            None => [f32::MIN, f32::MIN, f32::MAX, f32::MAX],
        });
        // The figure a synthetic dome spans, in its plane's (mirrored)
        // units; none (each piece's own page region) unless it asks. Only
        // the synthetic dome reads it: an authored normal map keeps its
        // piece's page orientation.
        if descriptor.figure_dome && material.lighting == SpriteLightingMode::Synthetic {
            let [x0, y0, x1, y1] = match &descriptor.viewport_placement {
                Some(placement) => placement.frame,
                None => asset.figure,
            };
            row[32..36].copy_from_slice(&if view.mirror {
                [-x1, y0, -x0, y1]
            } else {
                [x0, y0, x1, y1]
            });
        }
        row[20..24].copy_from_slice(&descriptor.tint);
        row[28..32].copy_from_slice(&[mode, cutoff, strength, bias]);
        row[36..39].copy_from_slice(
            &(Vec3::from(material.emission_color) * material.emission_intensity).to_array(),
        );
        let [x0, y0, x1, y1] = buffers.bounds;
        let center =
            model.transform_point3(Vec3::new((x0 + x1) * 0.5 * mirror, (y0 + y1) * 0.5, 0.0));
        // On a screen-pixel grid: blocks of whole output pixels, so of the
        // render pixels a scaled view draws in, at least one.
        let grid = match (descriptor.pixel_grid, render_scale) {
            (0, _) | (_, None) => None,
            _ if descriptor.viewport_placement.is_some() => None,
            (pixels, Some(render_scale)) => {
                let side = ((pixels as f32 * render_scale).round() as u32).max(1);
                let bounds = if view.mirror {
                    [-x1, y0, -x0, y1]
                } else {
                    [x0, y0, x1, y1]
                };
                match grid::place(&model, bounds, camera, viewport, side) {
                    grid::Placed::Off => return None,
                    grid::Placed::Smooth => {
                        self.grid.smooth();
                        None
                    }
                    grid::Placed::Grid { anchor, rect, quad } => Some(grid::GridPlacement {
                        side,
                        anchor,
                        cutoff: descriptor.pixel_coverage,
                        rect,
                        model,
                        quad,
                        palette: self.grid.add_palette(&descriptor.palette),
                    }),
                }
            }
        };
        Some(SpriteDraw {
            state,
            textures: rig_textures(&first, buffers.detail),
            render_order: descriptor.render_order,
            depth: center.distance_squared(camera.eye),
            row,
            batch: None,
            rig: Some(key),
            blends_over: buffers
                .runs
                .iter()
                .any(|run| run.blend != PartsRigBlend::Normal),
            finished: descriptor.viewport_placement.is_some(),
            grid,
            lowest: match &descriptor.viewport_placement {
                Some(_) => f32::INFINITY,
                None => lowest_corner(&model, [x0 * mirror, y0, x1 * mirror, y1]),
            },
        })
    }

    fn format_index(&mut self, device: &wgpu::Device, format: ColorTarget) -> usize {
        if let Some(index) = self.formats.iter().position(|set| set.format == format) {
            return index;
        }
        self.formats.push(FormatPipelines {
            format,
            sprites: HashMap::new(),
            rigs: HashMap::new(),
            grids: HashMap::new(),
            billboards: Default::default(),
            broad_over: None,
            cubes: Default::default(),
        });
        let path = BillboardPath {
            soft: false,
            broad: false,
            lit: false,
        };
        self.ensure_billboards(device, format, path);
        self.ensure_cubes(device, format, false, false);
        self.formats.len() - 1
    }

    /// The cube pipeline of this format.
    fn ensure_cubes(
        &mut self,
        device: &wgpu::Device,
        format: ColorTarget,
        lit: bool,
        meets_world: bool,
    ) {
        let index = self.format_index(device, format);
        if self.formats[index].cubes[usize::from(lit)][usize::from(meets_world)].is_some() {
            return;
        }
        let cube_vertex = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
        let row = |location, vector: u64| wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: vector * 16,
            shader_location: location,
        };
        let cube_instance = [row(3, 0), row(4, 1), row(6, 2), row(7, 3), row(5, 5)];
        let cube = self.pipeline(
            device,
            "render-wgpu particle cube",
            &self.cube_pipeline_layout,
            if lit {
                ("vs_particle_cube_lit", "fs_particle_cube_lit")
            } else {
                ("vs_particle_cube", "fs_particle_cube")
            },
            &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: (VERTEX_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &cube_vertex,
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: crate::particles::ROW_BYTES,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &cube_instance[..4 + usize::from(format.motion)],
                }),
            ],
            wgpu::PrimitiveTopology::TriangleList,
            Some(wgpu::Face::Back),
            format,
            // Cube particles are transparent but write depth.
            Some(depth_state(true, !meets_world)),
            Some(wgpu::BlendState::ALPHA_BLENDING),
            MotionWrite::BlendMarked,
        );
        self.formats[index].cubes[usize::from(lit)][usize::from(meets_world)] = Some(cube);
    }

    /// A billboard pipeline: depth-tested by the world pass, or, for the
    /// particle pass, whose depth has the format's samples, by its own shader.
    fn billboard_pipeline(
        &self,
        device: &wgpu::Device,
        format: ColorTarget,
        blend: ParticleBlendMode,
        path: BillboardPath,
    ) -> wgpu::RenderPipeline {
        let corner = wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2],
        };
        let particle_attributes = wgpu::vertex_attr_array![
            1 => Float32x4, 2 => Float32x4, 6 => Float32x4, 3 => Float32x4, 4 => Float32x4,
            5 => Float32x4
        ];
        let (layout, depth) = if path.soft {
            (
                &self.soft_layouts[soft_index(format.samples)].pipeline,
                None,
            )
        } else {
            (
                &self.particle_pipeline_layout,
                Some(depth_state(true, false)),
            )
        };
        let multisampled = format.samples > 1;
        let fragment = match (path.soft, multisampled, path.lit) {
            _ if path.broad => match (multisampled, path.lit) {
                (false, false) => "fs_particle_broad",
                (false, true) => "fs_particle_broad_lit",
                (true, false) => "fs_particle_broad_multisampled",
                (true, true) => "fs_particle_broad_multisampled_lit",
            },
            (false, _, false) => "fs_particle",
            (false, _, true) => "fs_particle_lit",
            (true, false, false) => "fs_particle_soft",
            (true, false, true) => "fs_particle_soft_lit",
            (true, true, false) => "fs_particle_soft_multisampled",
            (true, true, true) => "fs_particle_soft_multisampled_lit",
        };
        let vertex = if path.lit {
            "vs_particle_lit"
        } else {
            "vs_particle"
        };
        // An added colour covers nothing in the broad ones' picture.
        let (target, blend, motion) = if path.broad {
            let blend = submerged_blend_state(blend_state(blend));
            (broad::target(format), blend, MotionWrite::Gather)
        } else {
            (format, blend_state(blend), MotionWrite::BlendMarked)
        };
        self.pipeline(
            device,
            "render-wgpu particle billboard",
            layout,
            (vertex, fragment),
            &[
                Some(corner),
                Some(wgpu::VertexBufferLayout {
                    array_stride: crate::particles::ROW_BYTES,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &particle_attributes[..5 + usize::from(format.motion)],
                }),
            ],
            wgpu::PrimitiveTopology::TriangleStrip,
            None,
            target,
            depth,
            Some(blend),
            motion,
        )
    }

    /// The billboard pipelines of this format and path, for both blends.
    fn ensure_billboards(
        &mut self,
        device: &wgpu::Device,
        format: ColorTarget,
        path: BillboardPath,
    ) {
        let index = self.format_index(device, format);
        if self.formats[index].billboards[path.index()].is_some() {
            return;
        }
        let pipelines = [ParticleBlendMode::Alpha, ParticleBlendMode::Additive]
            .map(|blend| self.billboard_pipeline(device, format, blend, path));
        self.formats[index].billboards[path.index()] = Some(pipelines);
    }

    /// The same for broad ones, and what draws their picture over the view.
    fn ensure_broad(&mut self, device: &wgpu::Device, format: ColorTarget, path: BillboardPath) {
        self.ensure_billboards(device, format, path);
        let index = self.format_index(device, format);
        if self.formats[index].broad_over.is_none() {
            self.formats[index].broad_over = Some(self.broad_over_pipeline(device, format));
        }
    }

    /// The layout of the world's depth for the particle pass, single-sample
    /// (0) and multisampled (1): the precipitation pass binds the same.
    pub fn scene_depth_layouts(&self) -> [&wgpu::BindGroupLayout; 2] {
        [&self.soft_layouts[0].depth, &self.soft_layouts[1].depth]
    }

    /// The world's depth bound for the particle pass of a view whose depth
    /// has `samples` per pixel.
    pub fn scene_depth_bind_group(
        &self,
        device: &wgpu::Device,
        samples: u32,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let index = soft_index(samples);
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu particle scene depth"),
            layout: &self.soft_layouts[index].depth,
            entries: &[wgpu::BindGroupEntry {
                binding: 30 + index as u32,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        })
    }

    /// The world's depth, and what `smoke` stands before it, bound for the
    /// soft sprites and billboards.
    pub fn soft_bind_group(
        &self,
        gpu: &Gpu,
        (viewport, samples): (PixelRect, u32),
        depth: &wgpu::TextureView,
        smoke: Option<&SeenSmoke>,
    ) -> wgpu::BindGroup {
        let place = broad::place(viewport);
        gpu.queue
            .write_buffer(&self.broad_place, 0, bytemuck::cast_slice(&place));
        let index = soft_index(samples);
        let smoke = smoke.unwrap_or(&self.clear);
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu particle scene"),
            layout: &self.soft_layouts[index].seen,
            entries: &[
                view(30 + index as u32, depth),
                view(32, &smoke.picture),
                view(33, &smoke.distances),
                wgpu::BindGroupEntry {
                    binding: 34,
                    resource: smoke.viewport.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 35,
                    resource: self.broad_place.as_entire_binding(),
                },
            ],
        })
    }

    fn ensure_sprite_pipeline(
        &mut self,
        device: &wgpu::Device,
        format: ColorTarget,
        state: SpriteState,
    ) {
        let index = self.format_index(device, format);
        if self.formats[index].sprites.contains_key(&state) {
            return;
        }
        let corner = wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2],
        };
        let instance = wgpu::vertex_attr_array![
            1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
            5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4,
            9 => Float32x4, 10 => Float32x4
        ];
        let batch_corner = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
            4 => Float32x4, 5 => Float32x4, 9 => Float32x4
        ];
        let batch_instance =
            wgpu::vertex_attr_array![6 => Float32x4, 7 => Float32x4, 8 => Float32x4];
        let buffers = if state.batch {
            [
                wgpu::VertexBufferLayout {
                    array_stride: (BATCH_CORNER_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &batch_corner,
                },
                wgpu::VertexBufferLayout {
                    array_stride: (BATCH_ROW_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &batch_instance,
                },
            ]
        } else {
            [
                corner,
                wgpu::VertexBufferLayout {
                    array_stride: (SPRITE_ROW_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &instance,
                },
            ]
        };
        let [first, second] = buffers;
        // Solid sprites cover their pixel (`finish.rs`); soft ones test the
        // world's depth themselves in the particle pass.
        let (layout, fragment, depth) = if state.soft {
            let soft = soft_index(format.samples);
            (
                &self.soft_sprite_layouts[soft],
                if soft == 0 {
                    "fs_sprite_soft"
                } else {
                    "fs_sprite_soft_multisampled"
                },
                None,
            )
        } else if state.blend {
            (
                &self.sprite_pipeline_layout,
                "fs_sprite",
                Some(depth_state(state.depth_test, state.depth_write)),
            )
        } else {
            (
                &self.sprite_pipeline_layout,
                "fs_sprite_opaque",
                Some(depth_state(state.depth_test, state.depth_write)),
            )
        };
        let blend = state.blend.then(|| {
            blend_state(if state.additive {
                ParticleBlendMode::Additive
            } else {
                ParticleBlendMode::Alpha
            })
        });
        let pipeline = self.pipeline(
            device,
            "render-wgpu sprite",
            layout,
            (
                if state.batch {
                    "vs_sprite_batch"
                } else {
                    "vs_sprite"
                },
                fragment,
            ),
            &[Some(first), Some(second)],
            wgpu::PrimitiveTopology::TriangleStrip,
            None,
            format,
            depth,
            blend,
            MotionWrite::None,
        );
        self.formats[index].sprites.insert(state, pipeline);
    }

    fn ensure_rig_pipeline(&mut self, device: &wgpu::Device, format: ColorTarget, state: RigState) {
        let index = self.format_index(device, format);
        if self.formats[index].rigs.contains_key(&state) {
            return;
        }
        let vertex = wgpu::vertex_attr_array![
            0 => Float32x2, 11 => Float32x2, 12 => Unorm8x4, 13 => Unorm8x4, 14 => Unorm16x4
        ];
        let instance = wgpu::vertex_attr_array![
            1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
            5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4,
            9 => Float32x4, 10 => Float32x4
        ];
        let opaque = state.solid && state.blend == PartsRigBlend::Normal;
        if state.finished {
            let pipeline = self.pipeline(
                device,
                "render-wgpu finished parts rig",
                &self.sprite_pipeline_layout,
                (
                    "vs_parts_rig",
                    match (opaque, format.motion) {
                        (true, false) => "fs_parts_rig_finished_solid",
                        (false, false) => "fs_parts_rig_finished",
                        (true, true) => "fs_parts_rig_finished_solid_reactive",
                        (false, true) => "fs_parts_rig_finished_reactive",
                    },
                ),
                &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: RIG_VERTEX_BYTES,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &vertex,
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: (SPRITE_ROW_FLOATS * 4) as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &instance,
                    }),
                ],
                wgpu::PrimitiveTopology::TriangleList,
                None,
                format,
                None,
                Some(rig_blend_state(state.blend)),
                MotionWrite::Reactive,
            );
            self.formats[index].rigs.insert(state, pipeline);
            return;
        }
        // The depth pass keeps the colour the pieces drew.
        let keep = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let blend = if state.depth_write {
            Some(wgpu::BlendState {
                color: keep,
                alpha: keep,
            })
        } else {
            (!opaque).then(|| rig_blend_state(state.blend))
        };
        let pipeline = self.pipeline(
            device,
            "render-wgpu parts rig",
            &self.sprite_pipeline_layout,
            (
                "vs_parts_rig",
                match (opaque, state.scratch, state.blend) {
                    (true, true, _) => "fs_parts_rig_scratch_opaque",
                    (false, true, _) => "fs_parts_rig_scratch",
                    (true, false, _) => "fs_parts_rig_opaque",
                    (false, false, PartsRigBlend::Normal) => "fs_parts_rig",
                    (false, false, PartsRigBlend::Multiply) => "fs_parts_rig_multiplied",
                    (false, false, PartsRigBlend::Additive | PartsRigBlend::Screen) => {
                        "fs_parts_rig_added"
                    }
                },
            ),
            &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: RIG_VERTEX_BYTES,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex,
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: (SPRITE_ROW_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &instance,
                }),
            ],
            wgpu::PrimitiveTopology::TriangleList,
            None,
            format,
            Some(depth_state(state.depth_test, state.depth_write)),
            blend,
            MotionWrite::None,
        );
        self.formats[index].rigs.insert(state, pipeline);
    }

    #[allow(clippy::too_many_arguments, reason = "one pipeline description")]
    fn pipeline(
        &self,
        device: &wgpu::Device,
        label: &str,
        layout: &wgpu::PipelineLayout,
        (vertex, fragment): (&str, &str),
        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
        topology: wgpu::PrimitiveTopology,
        cull_mode: Option<wgpu::Face>,
        format: ColorTarget,
        depth_stencil: Option<wgpu::DepthStencilState>,
        blend: Option<wgpu::BlendState>,
        motion: MotionWrite,
    ) -> wgpu::RenderPipeline {
        // Only a pipeline writing motion needs the shader that writes it.
        let shader = match (&self.motion_shader, &self.submerged_shader) {
            (_, Some(shader)) if format.submerged => shader,
            (Some(shader), _) if format.motion && motion != MotionWrite::None => shader,
            _ => &self.shader,
        };
        // Into the submerged layer each writes where it stands, tests the
        // depth of the opaque scene, which the sea reads after it, and
        // leaves it as it is.
        let (depth_stencil, blend, motion) = if format.submerged {
            let test = depth_stencil
                .is_some_and(|state| state.depth_compare != Some(wgpu::CompareFunction::Always));
            (
                Some(depth_state(test, false)),
                blend.map(submerged_blend_state),
                MotionWrite::Blend,
            )
        } else {
            (depth_stencil, blend, motion)
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(vertex),
                compilation_options: Default::default(),
                buffers,
            },
            primitive: wgpu::PrimitiveState {
                topology,
                cull_mode,
                ..Default::default()
            },
            depth_stencil,
            multisample: format.multisample(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &format.targets(
                    wgpu::ColorTargetState {
                        format: format.format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    },
                    motion,
                ),
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Draw the solid sprites, between the world's opaque and blended parts.
    pub fn draw_solid_sprites(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        effects: &EffectsPass,
    ) {
        for sprite in &effects.solid {
            self.draw_sprite(pass, format, sprite);
        }
    }

    /// Draw one blended sprite. The world pass interleaves these with its
    /// blended parts, so each call binds its own pipeline and buffers.
    pub fn draw_blended_sprite(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        effects: &EffectsPass,
        index: usize,
    ) {
        if let Some(sprite) = effects.blended.get(index) {
            self.draw_sprite(
                pass,
                format,
                &SpriteInstance {
                    state: sprite.state,
                    textures: sprite.textures,
                    instance: sprite.instance,
                    batch: sprite.batch,
                    rig: sprite.rig,
                    grid: None,
                },
            );
        }
    }

    /// Draw the soft sprites in the particle pass, back to front, the
    /// world's depth bound in group 2.
    pub fn draw_soft_sprites(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        effects: &EffectsPass,
    ) {
        let sprites = if format.submerged {
            &effects.submerged_sprites
        } else {
            &effects.soft_sprites
        };
        for sprite in sprites {
            self.draw_sprite(pass, format, sprite);
        }
    }

    fn draw_sprite(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        sprite: &SpriteInstance,
    ) {
        let Some(set) = self.formats.iter().find(|set| set.format == format) else {
            return;
        };
        if let Some(index) = sprite.grid {
            self.draw_grid(pass, set, sprite.state, index);
            return;
        }
        if let Some(key) = sprite.rig {
            self.draw_rig(pass, set, sprite, key, RigPlace::World);
            return;
        }
        let (Some(pipeline), Some(bind_group)) = (
            set.sprites.get(&sprite.state),
            self.sprite_bind_groups.get(&sprite.textures),
        ) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, bind_group, &[]);
        match sprite.batch {
            Some(handle) => {
                let Some(batch) = self.batches.get(&handle) else {
                    return;
                };
                pass.set_vertex_buffer(0, batch.corners.slice(..));
                pass.set_vertex_buffer(1, batch.rows.slice(..));
                pass.draw(0..4, 0..batch.count);
            }
            None => {
                pass.set_vertex_buffer(0, self.corners.slice(..));
                pass.set_vertex_buffer(1, self.sprite_rows.buffer.slice(..));
                pass.draw(0..4, sprite.instance..sprite.instance + 1);
            }
        }
    }

    /// Draw a parts rig's runs in order, each with its page and blend mode,
    /// on the plane its sprite row places.
    fn draw_rig(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        set: &FormatPipelines,
        sprite: &SpriteInstance,
        key: RigKey,
        place: RigPlace,
    ) {
        let Some(rig) = self.rigs.get(&key) else {
            return;
        };
        pass.set_vertex_buffer(0, rig.vertices.slice(..));
        pass.set_vertex_buffer(1, self.sprite_rows.buffer.slice(..));
        pass.set_index_buffer(rig.indices.slice(..), wgpu::IndexFormat::Uint32);
        for run in &rig.runs {
            let (Some(pipeline), Some(bind_group)) = (
                set.rigs.get(&rig_state(sprite.state, run.blend, place)),
                self.sprite_bind_groups.get(&rig_textures(run, rig.detail)),
            ) else {
                continue;
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(1, bind_group, &[]);
            pass.draw_indexed(
                run.first..run.first + run.count,
                0,
                sprite.instance..sprite.instance + 1,
            );
        }
        let Some(depth) =
            rig_depth_state(sprite.state, place).and_then(|state| set.rigs.get(&state))
        else {
            return;
        };
        pass.set_pipeline(depth);
        for run in rig
            .runs
            .iter()
            .filter(|run| run.blend == PartsRigBlend::Normal)
        {
            if let Some(bind_group) = self.sprite_bind_groups.get(&rig_textures(run, rig.detail)) {
                pass.set_bind_group(1, bind_group, &[]);
                pass.draw_indexed(
                    run.first..run.first + run.count,
                    0,
                    sprite.instance..sprite.instance + 1,
                );
            }
        }
    }

    /// Make the caster pipelines, sprite and rig, over the shadow pass's
    /// casters group (0) and layer (2): depth only, biased as mesh casters
    /// are, both faces.
    fn ensure_caster_pipelines(
        &mut self,
        device: &wgpu::Device,
        casters: &wgpu::BindGroupLayout,
        layer: &wgpu::BindGroupLayout,
    ) {
        if self.caster_pipelines.is_some() {
            return;
        }
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu sprite caster"),
            bind_group_layouts: &[Some(casters), Some(&self.sprite_layout), Some(layer)],
            immediate_size: 0,
        });
        let row = wgpu::vertex_attr_array![
            1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
            5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4,
            9 => Float32x4, 10 => Float32x4
        ];
        let corner = wgpu::vertex_attr_array![0 => Float32x2];
        let piece = wgpu::vertex_attr_array![
            0 => Float32x2, 11 => Float32x2, 12 => Unorm8x4, 13 => Unorm8x4, 14 => Unorm16x4
        ];
        let batch_corner = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
            4 => Float32x4, 5 => Float32x4, 9 => Float32x4
        ];
        let batch_instance =
            wgpu::vertex_attr_array![6 => Float32x4, 7 => Float32x4, 8 => Float32x4];
        let batch_light = wgpu::vertex_attr_array![10 => Float32x4, 11 => Float32x4];
        let rows = wgpu::VertexBufferLayout {
            array_stride: (SPRITE_ROW_FLOATS * 4) as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &row,
        };
        let pipeline = |entry, buffers: &[Option<wgpu::VertexBufferLayout<'_>>], topology| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("render-wgpu sprite caster"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(crate::depth::NO_FARTHER),
                    stencil: Default::default(),
                    bias: crate::depth::farther_bias(crate::pipelines::CASTER_SLOPE_BIAS),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs_sprite_caster"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        self.caster_pipelines = Some([
            pipeline(
                "vs_sprite_caster",
                &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: 8,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &corner,
                    }),
                    Some(rows.clone()),
                ],
                wgpu::PrimitiveTopology::TriangleStrip,
            ),
            pipeline(
                "vs_parts_rig_caster",
                &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: RIG_VERTEX_BYTES,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &piece,
                    }),
                    Some(rows.clone()),
                ],
                wgpu::PrimitiveTopology::TriangleList,
            ),
            // The light row is every instance's: a stride of 0.
            pipeline(
                "vs_sprite_batch_caster",
                &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: (BATCH_CORNER_FLOATS * 4) as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &batch_corner,
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: (BATCH_ROW_FLOATS * 4) as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &batch_instance,
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: 0,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &batch_light,
                    }),
                ],
                wgpu::PrimitiveTopology::TriangleStrip,
            ),
        ]);
    }

    /// Draw one shadow layer's sprite and rig casters into `pass`, its
    /// casters group and layer already bound. Returns the draws.
    pub fn draw_casters(&self, pass: &mut wgpu::RenderPass<'_>, casters: &[SpriteCaster]) -> u32 {
        let Some([sprite_pipeline, rig_pipeline, batch_pipeline]) = &self.caster_pipelines else {
            return 0;
        };
        let mut draws = 0;
        for caster in casters {
            let instance = caster.instance..caster.instance + 1;
            if let Some(handle) = caster.batch {
                let (Some(batch), Some(bind_group)) = (
                    self.batches.get(&handle),
                    self.sprite_bind_groups.get(&caster.textures),
                ) else {
                    continue;
                };
                let light = u64::from(caster.instance) * (SPRITE_ROW_FLOATS * 4) as u64;
                pass.set_pipeline(batch_pipeline);
                pass.set_bind_group(1, bind_group, &[]);
                pass.set_vertex_buffer(0, batch.corners.slice(..));
                pass.set_vertex_buffer(1, batch.rows.slice(..));
                pass.set_vertex_buffer(2, self.caster_rows.buffer.slice(light..));
                pass.draw(0..4, 0..batch.count);
                draws += 1;
                continue;
            }
            pass.set_vertex_buffer(1, self.caster_rows.buffer.slice(..));
            match caster.rig.and_then(|key| self.rigs.get(&key)) {
                Some(rig) => {
                    pass.set_pipeline(rig_pipeline);
                    pass.set_vertex_buffer(0, rig.vertices.slice(..));
                    pass.set_index_buffer(rig.indices.slice(..), wgpu::IndexFormat::Uint32);
                    for run in &rig.runs {
                        if let Some(bind_group) =
                            self.sprite_bind_groups.get(&rig_textures(run, rig.detail))
                        {
                            pass.set_bind_group(1, bind_group, &[]);
                            pass.draw_indexed(
                                run.first..run.first + run.count,
                                0,
                                instance.clone(),
                            );
                            draws += 1;
                        }
                    }
                }
                None if caster.rig.is_none() => {
                    let Some(bind_group) = self.sprite_bind_groups.get(&caster.textures) else {
                        continue;
                    };
                    pass.set_pipeline(sprite_pipeline);
                    pass.set_vertex_buffer(0, self.corners.slice(..));
                    pass.set_bind_group(1, bind_group, &[]);
                    pass.draw(0..4, instance);
                    draws += 1;
                }
                None => {}
            }
        }
        draws
    }

    /// Draw the rigs placed in the viewport into the view's finished image,
    /// after its finish, in a pass of their own over it (`finished` its
    /// format): no depth, one sample a pixel.
    pub fn draw_finished(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        finished: ColorTarget,
        effects: &EffectsPass,
    ) {
        let Some(set) = self.formats.iter().find(|set| set.format == finished) else {
            return;
        };
        for sprite in &effects.finished {
            if let Some(key) = sprite.rig {
                self.draw_rig(pass, set, sprite, key, RigPlace::Finished);
            }
        }
    }

    /// Draw the cubes and the hard billboards, from the lists `card` made for
    /// the view.
    pub fn draw_particles(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        effects: &EffectsPass,
        card: Option<&crate::particles::Card>,
        cube: Option<&GpuMesh>,
    ) {
        self.draw_particle_runs(pass, format, effects, card, cube, Part::Hard);
    }

    /// Draw the soft billboards in the particle pass, the world's depth
    /// bound in group 2 (`soft_bind_group`).
    pub fn draw_soft_particles(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        effects: &EffectsPass,
        card: Option<&crate::particles::Card>,
    ) {
        self.draw_particle_runs(pass, format, effects, card, None, Part::Soft);
    }

    fn draw_particle_runs(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        effects: &EffectsPass,
        card: Option<&crate::particles::Card>,
        cube: Option<&GpuMesh>,
        part: Part,
    ) {
        use crate::particles::{DRAW_BYTES, ROW_BYTES};
        let runs = &effects.particles_into(format).0;
        let set = self.formats.iter().find(|set| set.format == format);
        let (Some(set), Some(card), false) = (set, card, runs.is_empty()) else {
            return;
        };
        let (rows, draws) = card.drawn(format.submerged);
        for (index, run) in runs.iter().enumerate() {
            if run.look.part() != part {
                continue;
            }
            // Its rows begin the buffer it binds: an indirect draw's first
            // instance is 0 on every adapter.
            let rows = rows.slice(u64::from(run.first) * ROW_BYTES..);
            let draw = index as u64 * DRAW_BYTES;
            match run.look {
                ParticleLook::Cube { lit, meets_world } => {
                    let pipeline = &set.cubes[usize::from(lit)][usize::from(meets_world)];
                    let (Some(cube), Some(pipeline)) = (cube, pipeline) else {
                        continue;
                    };
                    pass.set_pipeline(pipeline);
                    pass.set_vertex_buffer(0, cube.vertex_slice());
                    pass.set_vertex_buffer(1, rows);
                    pass.set_index_buffer(cube.indices.slice(), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed_indirect(draws, draw);
                }
                ParticleLook::Billboard {
                    path,
                    additive,
                    texture,
                } => {
                    let texture = self.particle_textures.get(texture as usize);
                    let (Some(Some(texture)), Some(pipelines)) =
                        (texture, &set.billboards[path.index()])
                    else {
                        continue;
                    };
                    pass.set_pipeline(&pipelines[usize::from(additive)]);
                    pass.set_vertex_buffer(0, self.corners.slice(..));
                    pass.set_vertex_buffer(1, rows);
                    pass.set_bind_group(1, &texture.bind_group, &[]);
                    pass.draw_indirect(draws, draw);
                }
            }
        }
    }
}

fn depth_state(test: bool, write: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(if test {
            crate::depth::NO_FARTHER
        } else {
            wgpu::CompareFunction::Always
        }),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

/// How a billboard's colour reaches the frame. Additive colour is
/// premultiplied by its alpha in the shader, so a faded particle adds
/// nothing; the frame's alpha keeps its coverage either way.
fn blend_state(blend: ParticleBlendMode) -> wgpu::BlendState {
    match blend {
        ParticleBlendMode::Alpha => wgpu::BlendState::ALPHA_BLENDING,
        ParticleBlendMode::Additive => wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendState::ALPHA_BLENDING.alpha,
        },
    }
}

/// `state` in the submerged layer, whose alpha is what covers the water
/// behind it: an added colour covers nothing.
fn submerged_blend_state(state: wgpu::BlendState) -> wgpu::BlendState {
    if state.color.dst_factor != wgpu::BlendFactor::One {
        return state;
    }
    wgpu::BlendState {
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
        ..state
    }
}

/// How a run of a rig's premultiplied pieces reaches the frame, by its slot
/// blend mode; the frame's alpha keeps its coverage either way.
fn rig_blend_state(blend: PartsRigBlend) -> wgpu::BlendState {
    use wgpu::BlendFactor::{Dst, One, OneMinusSrc, OneMinusSrcAlpha};
    let (src_factor, dst_factor) = match blend {
        PartsRigBlend::Normal => (One, OneMinusSrcAlpha),
        PartsRigBlend::Additive => (One, One),
        PartsRigBlend::Multiply => (Dst, OneMinusSrcAlpha),
        PartsRigBlend::Screen => (One, OneMinusSrc),
    };
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: One,
            dst_factor: OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// A run's colour pipeline state, from its rig's sprite state: solid when
/// the rig is.
fn rig_state(state: SpriteState, blend: PartsRigBlend, place: RigPlace) -> RigState {
    RigState {
        depth_test: state.depth_test,
        depth_write: false,
        solid: !state.blend,
        blend,
        finished: place == RigPlace::Finished,
        scratch: place == RigPlace::Scratch,
    }
}

/// The depth pass of a rig whose sprite state writes depth: a solid one.
fn rig_depth_state(state: SpriteState, place: RigPlace) -> Option<RigState> {
    (state.depth_write && !state.blend).then_some(RigState {
        depth_test: state.depth_test,
        depth_write: true,
        solid: true,
        blend: PartsRigBlend::Normal,
        finished: false,
        scratch: place == RigPlace::Scratch,
    })
}

/// A run's sprite bindings: its page as the colour texture, and its detail
/// map when the rig's lighting reads one; otherwise the page again, which
/// derived-gradient lighting reads.
fn rig_textures(run: &RigRun, detail: bool) -> SpriteTextures {
    (Some(run.texture), run.detail.filter(|_| detail), None, None)
}

/// A parts rig's alpha and depth state, as `sprite_state` gives a sprite's.
/// A rig placed in the viewport draws over its layer without depth, after
/// the finish.
fn parts_rig_state(rig: &PartsRigInstanceDescriptor) -> (SpriteState, f32) {
    let (cutoff, alpha_write) = match rig.material.alpha {
        SpriteAlphaMode::Opaque => (0.0, true),
        SpriteAlphaMode::Mask { cutoff } => (cutoff, true),
        SpriteAlphaMode::Blend => (0.0, false),
    };
    let placed = rig.viewport_placement.is_some();
    (
        SpriteState {
            depth_test: rig.depth != SpriteDepthPolicy::DepthTestOff && !placed,
            depth_write: rig.depth != SpriteDepthPolicy::DepthWriteOff && alpha_write && !placed,
            blend: rig.blended(),
            additive: false,
            soft: false,
            batch: false,
        },
        cutoff,
    )
}

struct ParticleTexture {
    identity: String,
    bind_group: wgpu::BindGroup,
}

/// A sprite material's alpha and depth state.
fn sprite_state(sprite: &SpriteInstanceDescriptor) -> (SpriteState, f32) {
    let (transparent, cutoff, alpha_write) = match sprite.material.alpha {
        SpriteAlphaMode::Opaque => (sprite.tint[3] < 1.0, 0.0, true),
        SpriteAlphaMode::Mask { cutoff } => (sprite.tint[3] < 1.0, cutoff, true),
        SpriteAlphaMode::Blend => (true, 0.0, false),
    };
    let material = &sprite.material;
    (
        SpriteState {
            depth_test: sprite.depth != SpriteDepthPolicy::DepthTestOff,
            depth_write: sprite.depth != SpriteDepthPolicy::DepthWriteOff && alpha_write,
            blend: transparent,
            additive: transparent && material.blend == SpriteBlendMode::Additive,
            soft: transparent
                && material.softness_metres > 0.0
                && sprite.depth != SpriteDepthPolicy::DepthTestOff,
            batch: false,
        },
        cutoff,
    )
}

/// The alpha a caster's texels reach to cover the shadow: a masked
/// material's cutoff, half for a blended one (its silhouette), none for an
/// opaque one, which covers its whole quad.
fn caster_cutoff(alpha: SpriteAlphaMode) -> f32 {
    match alpha {
        SpriteAlphaMode::Opaque => 0.0,
        SpriteAlphaMode::Mask { cutoff } => cutoff,
        SpriteAlphaMode::Blend => 0.5,
    }
}

/// Whether a material asks its sprite or rig to cast.
fn casts(material: &render_model::SpriteMaterialDescriptor) -> bool {
    matches!(
        material.shadow,
        render_model::SpriteShadowPolicy::Cast | render_model::SpriteShadowPolicy::CastAndReceive
    )
}

/// Lighting mode, strength and bias as `effects.wgsl` reads them, and the
/// detail texture it samples.
fn sprite_lighting(sprite: &SpriteRow, color: Option<u32>) -> ([f32; 3], Option<u32>) {
    material_lighting(&sprite.descriptor.material, sprite.detail, color)
}

fn material_lighting(
    material: &SpriteMaterialDescriptor,
    detail: Option<u32>,
    color: Option<u32>,
) -> ([f32; 3], Option<u32>) {
    let effective = material.normal_strength * (1.0 - material.normal_bias * 0.5).clamp(0.5, 1.5);
    match material.lighting {
        SpriteLightingMode::Unlit => ([0.0, 0.0, 0.0], None),
        SpriteLightingMode::Synthetic => {
            ([1.0, material.normal_strength, material.normal_bias], None)
        }
        SpriteLightingMode::AuthoredNormal => ([2.0, effective, 0.0], detail),
        SpriteLightingMode::AuthoredDepth => ([3.0, effective, 0.0], detail),
        SpriteLightingMode::DerivedGradient => ([3.0, effective, 0.0], color),
    }
}

/// A sprite's emitted light before its map and its wind bend:
/// `effects.wgsl`'s `emission`. A sprite placed in the viewport has no world
/// to lean in.
fn sprite_emission(sprite: &SpriteInstanceDescriptor) -> [f32; 4] {
    let material = &sprite.material;
    let bend = if sprite.viewport_placement.is_some() {
        0.0
    } else {
        material.wind_bend
    };
    (Vec3::from(material.emission_color) * material.emission_intensity)
        .extend(bend)
        .to_array()
}

/// The authored detail texture a sprite's lighting mode samples, resolved to
/// a name id when the sprite is created.
pub(crate) fn sprite_detail_texture(sprite: &SpriteInstanceDescriptor) -> Option<&str> {
    let material = &sprite.material;
    match material.lighting {
        SpriteLightingMode::AuthoredNormal => material.normal_texture.as_deref(),
        SpriteLightingMode::AuthoredDepth => material.depth_texture.as_deref(),
        _ => None,
    }
}

/// A sprite batch's corner vertices: each corner with what the instances
/// share (`effects.wgsl` `SpriteBatchIn`).
fn batch_corners(
    sprite: &SpriteInstanceDescriptor,
    world: &Mat4,
    params: [f32; 4],
    additive: bool,
) -> [f32; BATCH_CORNER_FLOATS * 4] {
    let facing = match sprite.billboard {
        BillboardMode::None => 0.0,
        BillboardMode::Spherical => 1.0,
        BillboardMode::Cylindrical => 2.0,
        BillboardMode::CylindricalView => 3.0,
    };
    let right = world.x_axis.truncate().try_normalize().unwrap_or(Vec3::X);
    let up = world.y_axis.truncate().try_normalize().unwrap_or(Vec3::Y);
    let mut values = [0.0; BATCH_CORNER_FLOATS * 4];
    for (index, corner) in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]
        .into_iter()
        .enumerate()
    {
        let vertex = &mut values[index * BATCH_CORNER_FLOATS..][..BATCH_CORNER_FLOATS];
        vertex[..2].copy_from_slice(&corner);
        vertex[2..6].copy_from_slice(&sprite.tint);
        vertex[6..10].copy_from_slice(&params);
        vertex[10..14].copy_from_slice(&[
            sprite.material.softness_metres,
            f32::from(additive),
            facing,
            f32::from(sprite.material.wind_whole_texels),
        ]);
        vertex[14..18].copy_from_slice(&right.extend(sprite.material.authored_facing).to_array());
        vertex[18..22].copy_from_slice(&up.extend(0.0).to_array());
        vertex[22..26].copy_from_slice(&sprite_emission(sprite));
    }
    values
}

/// A sprite batch's instance rows: world centre, atlas frame and the quad
/// around the centre, the node's scale and the instance's applied.
fn batch_rows(
    sprite: &SpriteInstanceDescriptor,
    rows: &crate::tables::SpriteBatchRows,
    world: &Mat4,
    atlas: Option<&crate::tables::AtlasRow>,
) -> Vec<f32> {
    let scale = [
        world.x_axis.truncate().length(),
        world.y_axis.truncate().length(),
    ];
    let mut values = Vec::with_capacity(rows.instances.len() * BATCH_ROW_FLOATS);
    for instance in rows.instances.iter() {
        let rect = atlas.and_then(|atlas| atlas.descriptor.frame_rect(instance.frame));
        let uv = rect.map_or([0.0, 0.0, 1.0, 1.0], |rect| {
            [
                rect.uv_min[0],
                rect.uv_min[1],
                rect.uv_max[0],
                rect.uv_max[1],
            ]
        });
        let [w, h] = rect.and_then(|rect| rect.size).unwrap_or(sprite.size);
        let (w, h) = (w * instance.scale * scale[0], h * instance.scale * scale[1]);
        let center = world.transform_point3(Vec3::from(instance.position));
        values.extend_from_slice(&center.extend(1.0).to_array());
        values.extend_from_slice(&uv);
        values.extend_from_slice(&[
            -sprite.pivot[0] * w,
            -sprite.pivot[1] * h,
            (1.0 - sprite.pivot[0]) * w,
            (1.0 - sprite.pivot[1]) * h,
        ]);
    }
    values
}

impl Renderer {
    /// A sprite batch's instances with their reach, for the backdrop's
    /// depth range.
    pub(crate) fn sprite_batch_rows(
        &self,
        batch: &render_model::SpriteBatchDescriptor,
    ) -> crate::tables::SpriteBatchRows {
        let instances = &batch.instances;
        let (min, max) = instances.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(min, max), instance| {
                let position = Vec3::from(instance.position);
                (min.min(position), max.max(position))
            },
        );
        let center = if instances.is_empty() {
            Vec3::ZERO
        } else {
            (min + max) * 0.5
        };
        // The largest frame any instance may show, at its scale.
        let largest_frame = self
            .tables
            .names
            .get(&batch.sprite.asset)
            .and_then(|id| self.tables.atlases.get(id))
            .map_or(0.0, |atlas| {
                atlas
                    .descriptor
                    .frames
                    .iter()
                    .filter_map(|frame| frame.size)
                    .fold(0.0f32, |largest, [w, h]| largest.max(w).max(h))
            })
            .max(batch.sprite.size[0])
            .max(batch.sprite.size[1]);
        let radius = instances.iter().fold(0.0f32, |radius, instance| {
            radius.max(
                Vec3::from(instance.position).distance(center) + largest_frame * instance.scale,
            )
        });
        crate::tables::SpriteBatchRows {
            instances: instances.clone(),
            center,
            radius,
        }
    }
}

/// The sprite's world quad for this camera: model matrix and plane rectangle.
/// A single sprite's row as `camera` places it (`effects.wgsl` `SpriteIn`),
/// with its model matrix, its textures and its pipeline state; None when it
/// has no place in that view.
fn sprite_row(
    resolved: &SpriteRow,
    atlas: Option<&AtlasRow>,
    world: &Mat4,
    camera: &CameraMatrices,
    viewport: PixelRect,
    pixel_ratio: f32,
) -> Option<(Mat4, [f32; SPRITE_ROW_FLOATS], SpriteTextures, SpriteState)> {
    let sprite = &resolved.descriptor;
    let rect = atlas.and_then(|atlas| atlas.descriptor.frame_rect(sprite.frame));
    let uv = rect.map_or([0.0, 0.0, 1.0, 1.0], |rect| {
        [
            rect.uv_min[0],
            rect.uv_min[1],
            rect.uv_max[0],
            rect.uv_max[1],
        ]
    });
    let frame_size = rect.and_then(|rect| rect.size).unwrap_or(sprite.size);
    let (model, quad) = sprite_quad(sprite, world, frame_size, camera, viewport, pixel_ratio)?;
    let color = atlas.map(|atlas| atlas.texture);
    let ([mode, strength, bias], detail) = sprite_lighting(resolved, color);
    let (state, cutoff) = sprite_state(sprite);
    let mut row = [0.0; SPRITE_ROW_FLOATS];
    row[..16].copy_from_slice(&model.to_cols_array());
    row[16..20].copy_from_slice(&uv);
    row[20..24].copy_from_slice(&sprite.tint);
    row[24..28].copy_from_slice(&quad);
    row[28..32].copy_from_slice(&[mode, cutoff, strength, bias]);
    row[32..36].copy_from_slice(&[
        sprite.material.softness_metres,
        f32::from(state.additive),
        0.0,
        f32::from(sprite.material.wind_whole_texels),
    ]);
    row[36..40].copy_from_slice(&sprite_emission(sprite));
    Some((
        model,
        row,
        (color, detail, resolved.tint_mask, resolved.emission_map),
        state,
    ))
}

/// The lowest height of a quad (x0, y0, x1, y1) in `model`'s plane.
fn lowest_corner(model: &Mat4, [x0, y0, x1, y1]: [f32; 4]) -> f32 {
    [[x0, y0], [x1, y0], [x0, y1], [x1, y1]]
        .map(|[x, y]| model.transform_point3(Vec3::new(x, y, 0.0)).y)
        .into_iter()
        .fold(f32::INFINITY, f32::min)
}

/// The world box of a sprite's quad as its row places it, or of a rig whose
/// pieces lie in `rig` of its plane, with room to lean in the wind.
fn row_bounds(row: &[f32; SPRITE_ROW_FLOATS], rig: Option<[f32; 4]>) -> crate::tables::Aabb {
    let model = Mat4::from_cols_slice(&row[..16]);
    let [x0, y0, x1, y1] = match rig {
        // A mirrored rig's plane is mirrored (`row[17]`).
        Some([x0, y0, x1, y1]) => [x0 * row[17], y0, x1 * row[17], y1],
        None => [row[24], row[25], row[26], row[27]],
    };
    let mut bounds = crate::tables::Aabb::EMPTY;
    for [x, y] in [[x0, y0], [x1, y0], [x0, y1], [x1, y1]] {
        bounds.include(model.transform_point3(Vec3::new(x, y, 0.0)));
    }
    bounds.grown((bounds.max - bounds.min).max_element() * 0.5)
}

fn sprite_quad(
    sprite: &SpriteInstanceDescriptor,
    world: &Mat4,
    frame_size: [f32; 2],
    camera: &CameraMatrices,
    viewport: PixelRect,
    pixel_ratio: f32,
) -> Option<(Mat4, [f32; 4])> {
    let (width, height) = (viewport.width as f32, viewport.height as f32);
    if let Some(placement) = sprite.viewport_placement {
        // The renderer owns the final screen rectangle.
        let target_width = width * placement.size[0];
        let target_height = height * placement.size[1];
        let frame_aspect = frame_size[0] / frame_size[1];
        let target_aspect = target_width / target_height;
        let stretch = placement.fit == SpriteViewportFit::Stretch;
        let quad_width = if stretch || frame_aspect >= target_aspect {
            target_width
        } else {
            target_height * frame_aspect
        };
        let quad_height = if stretch || frame_aspect <= target_aspect {
            target_height
        } else {
            target_width / frame_aspect
        };
        let left =
            width * placement.minimum[0] + (target_width - quad_width) * placement.alignment[0];
        let bottom =
            height * placement.minimum[1] + (target_height - quad_height) * placement.alignment[1];
        // A rectangle at one depth in the view stays one in the world, so
        // its matrix is affine like any sprite's: lit sprites read its
        // normal and place from it.
        let (x, y) = (
            (left + quad_width * 0.5) / width * 2.0 - 1.0,
            (bottom + quad_height * 0.5) / height * 2.0 - 1.0,
        );
        let (half_x, half_y) = (quad_width / width, quad_height / height);
        let unproject = camera.view_proj.inverse();
        let world = |x, y| unproject.project_point3(Vec3::new(x, y, PLACEMENT_DEPTH));
        let right = world(x + half_x, y) - world(x - half_x, y);
        let up = world(x, y + half_y) - world(x, y - half_y);
        let facing = right.cross(up).try_normalize().unwrap_or(Vec3::Z);
        let model = Mat4::from_cols(
            right.extend(0.0),
            up.extend(0.0),
            facing.extend(0.0),
            world(x, y).extend(1.0),
        );
        return Some((model, [-0.5, -0.5, 0.5, 0.5]));
    }
    let [w, h] = frame_size;
    let quad = [
        -sprite.pivot[0] * w,
        -sprite.pivot[1] * h,
        (1.0 - sprite.pivot[0]) * w,
        (1.0 - sprite.pivot[1]) * h,
    ];
    let pixels = (sprite.size_mode == SpriteSizeMode::Pixel)
        .then(|| [sprite.size[0] / w, sprite.size[1] / h]);
    let model = facing_model(
        world,
        sprite.billboard,
        pixels,
        sprite.material.authored_facing,
        camera,
        viewport,
        pixel_ratio,
    )?;
    Some((model, quad))
}

/// The matrix that draws a viewport-placed rig's plane for `camera`: from
/// rig units (mirrored for a mirrored view, as `effects.wgsl` mirrors them)
/// to the world, a little in front of the eye, so that its frame fits its
/// rectangle of `viewport` (`PartsRigViewportPlacement`), or the rectangle
/// its anchor reports (`anchored_rectangle`). With a texel snap,
/// each texel is a whole number of the viewport's pixels (where at least
/// one fits) and the rig's origin, on which its texel grid lies, is on a
/// pixel corner, so each pixel's centre lies in exactly one texel. It draws
/// only inside its frame (`effects.wgsl` `shaded_parts_rig`). None when the
/// matrix is not finite: the rig is then not drawn that frame.
fn rig_viewport_model(
    rectangle: SpriteViewportPlacement,
    frame: [f32; 4],
    mirror: f32,
    texel_snap: f32,
    camera: &CameraMatrices,
    viewport: PixelRect,
) -> Option<Mat4> {
    /// How far below a whole number of pixels per texel a fit still counts
    /// as it: a 381-pixel square over 127 texels is 3, not 2.9999998.
    const WHOLE_PIXELS: f32 = 1e-3;
    let (width, height) = (viewport.width as f32, viewport.height as f32);
    let [x0, y0, x1, y1] = frame;
    let (x0, x1) = if mirror < 0.0 { (-x1, -x0) } else { (x0, x1) };
    let (frame_width, frame_height) = (x1 - x0, y1 - y0);
    let (target_width, target_height) = (width * rectangle.size[0], height * rectangle.size[1]);
    // Pixels per rig unit, across and up.
    let mut scale = match rectangle.fit {
        SpriteViewportFit::Stretch => [target_width / frame_width, target_height / frame_height],
        SpriteViewportFit::Contain => {
            [(target_width / frame_width).min(target_height / frame_height); 2]
        }
    };
    if texel_snap > 0.0 {
        scale = scale.map(|scale| {
            let per_texel = scale * texel_snap;
            if per_texel + WHOLE_PIXELS >= 1.0 {
                (per_texel + WHOLE_PIXELS).floor() / texel_snap
            } else {
                scale
            }
        });
    }
    let (quad_width, quad_height) = (frame_width * scale[0], frame_height * scale[1]);
    let left = width * rectangle.minimum[0] + (target_width - quad_width) * rectangle.alignment[0];
    let bottom =
        height * rectangle.minimum[1] + (target_height - quad_height) * rectangle.alignment[1];
    // The rig's origin in pixels from the viewport's lower left.
    let mut origin = [left - x0 * scale[0], bottom - y0 * scale[1]];
    if texel_snap > 0.0 {
        origin = origin.map(f32::round);
    }
    // A rectangle at one depth in the view stays one in the world, so the
    // matrix is affine like a placed sprite's.
    let unproject = camera.view_proj.inverse();
    let world = |[x, y]: [f32; 2]| {
        unproject.project_point3(Vec3::new(
            x / width * 2.0 - 1.0,
            y / height * 2.0 - 1.0,
            PLACEMENT_DEPTH,
        ))
    };
    let at = world(origin);
    let right = (world([origin[0] + scale[0] * frame_width, origin[1]]) - at) / frame_width;
    let up = (world([origin[0], origin[1] + scale[1] * frame_height]) - at) / frame_height;
    let facing = right.cross(up).try_normalize().unwrap_or(Vec3::Z);
    let model = Mat4::from_cols(
        right.extend(0.0),
        up.extend(0.0),
        facing.extend(0.0),
        at.extend(1.0),
    );
    // Finite values can still overflow here: a frame with no width (the
    // fit divides by it), a tiny one, a huge rectangle or minimum, or a
    // huge texel snap gives an infinite scale or origin, and the matrix a
    // NaN that would reach the rig's vertices and its draw's sort depth.
    model.is_finite().then_some(model)
}

/// `rectangle` at the rect an anchor reports (normalized to the target with a
/// bottom-left origin, as a camera viewport is), taken in `viewport`, the
/// view's rect of a `size` target: the rectangle's minimum and size, its
/// alignment and fit kept.
fn anchored_rectangle(
    rectangle: SpriteViewportPlacement,
    anchor: &render_host_contracts::RendererViewport,
    viewport: PixelRect,
    (width, height): (u32, u32),
) -> SpriteViewportPlacement {
    let (width, height) = (f64::from(width), f64::from(height));
    let (view_width, view_height) = (f64::from(viewport.width), f64::from(viewport.height));
    // The view's lower left in target pixels from the target's lower left.
    let (left, bottom) = (
        f64::from(viewport.x),
        height - f64::from(viewport.y) - view_height,
    );
    SpriteViewportPlacement {
        minimum: [
            ((anchor.x * width - left) / view_width) as f32,
            ((anchor.y * height - bottom) / view_height) as f32,
        ],
        size: [
            (anchor.width * width / view_width) as f32,
            (anchor.height * height / view_height) as f32,
        ],
        ..rectangle
    }
}

/// `camera` as a parts rig's placement reads it.
pub(crate) fn rig_camera(camera: &CameraMatrices) -> render_model::PartsRigCamera {
    let camera_world = camera.view.inverse();
    render_model::PartsRigCamera {
        eye: camera.eye.to_array(),
        right: camera_world.x_axis.truncate().to_array(),
        up: camera_world.y_axis.truncate().to_array(),
        forward: (-camera_world.z_axis.truncate()).to_array(),
        orthographic: camera.projection.w_axis.w == 1.0,
    }
}

/// The matrix that places a plane facing the camera by `billboard`, from
/// its node's world matrix: x right and y up on the plane, z its facing.
/// `pixels`, for a pixel-sized plane, is CSS pixels per plane unit across
/// and up; otherwise the node's matrix sizes it. None when a pixel-sized
/// plane lies behind the camera.
fn facing_model(
    world: &Mat4,
    billboard: BillboardMode,
    pixels: Option<[f32; 2]>,
    authored_facing: f32,
    camera: &CameraMatrices,
    viewport: PixelRect,
    pixel_ratio: f32,
) -> Option<Mat4> {
    let (width, height) = (viewport.width as f32, viewport.height as f32);
    if billboard == BillboardMode::None && pixels.is_none() {
        return Some(*world);
    }
    let (mut scale, authored, position) = world.to_scale_rotation_translation();
    let camera_world = camera.view.inverse();
    let orthographic = camera.projection.w_axis.w == 1.0;
    if let Some([across, up]) = pixels {
        // World units per target pixel at the sprite's depth; the size is in
        // CSS pixels.
        let depth = if orthographic {
            1.0
        } else {
            let view_z = camera.view.transform_point3(position).z;
            if view_z >= 0.0 {
                // Behind the camera plane: no finite size this pass.
                return None;
            }
            -view_z
        };
        let per_pixel_x = 2.0 * depth / (camera.projection.x_axis.x * width);
        let per_pixel_y = 2.0 * depth / (camera.projection.y_axis.y * height);
        scale.x *= across * pixel_ratio * per_pixel_x;
        scale.y *= up * pixel_ratio * per_pixel_y;
    }
    let rotation = match billboard {
        BillboardMode::None => authored,
        BillboardMode::Spherical => Quat::from_mat4(&camera_world),
        BillboardMode::Cylindrical | BillboardMode::CylindricalView => {
            let toward = if orthographic || billboard == BillboardMode::CylindricalView {
                camera_world.z_axis.truncate()
            } else {
                camera.eye - position
            };
            let forward = upright_facing(toward, authored * Vec3::Z, authored_facing);
            let right = Vec3::Y.cross(forward).normalize();
            Quat::from_mat3(&Mat3::from_cols(right, Vec3::Y, forward))
        }
    };
    Some(Mat4::from_scale_rotation_translation(
        scale, rotation, position,
    ))
}

/// [`render_model::upright_facing`] over glam vectors.
pub(crate) fn upright_facing(toward: Vec3, authored: Vec3, keep: f32) -> Vec3 {
    Vec3::from(render_model::upright_facing(
        toward.to_array(),
        authored.to_array(),
        keep,
    ))
}

impl Renderer {
    /// Apply the renderer ops of one presentation delta: particles, ghost
    /// plates, animation controllers and video. `entities` resolves entity-attached
    /// anchors (the runtime passes `PresentationWorld::entity_world_position`).
    /// Billboard labels are drawn by the primary views; telemetry overlays
    /// (DOM UI) and audio are not renderer ops. Video playbacks end in facts
    /// ([`Renderer::take_video_facts`]), not issues.
    pub fn apply_presentation(
        &mut self,
        frame: &PresentationFrameDiff,
        resources: &dyn ResourceSource,
        entities: EntityPositions<'_>,
    ) -> Vec<ApplyIssue> {
        let mut issues = Vec::new();
        for op in &frame.ops {
            let issue = match op {
                PresentationOp::Particle { op, .. } => {
                    if let Err(detail) = self.ready_particles() {
                        issues.push(ApplyIssue {
                            op: "particle",
                            detail,
                        });
                        continue;
                    }
                    let visual = match op {
                        render_presentation::ParticleProjectionOp::Emit { descriptor, .. }
                        | render_presentation::ParticleProjectionOp::Create {
                            descriptor, ..
                        } => Some(&descriptor.visual),
                        render_presentation::ParticleProjectionOp::Update { patch, .. } => {
                            patch.visual.as_ref()
                        }
                        render_presentation::ParticleProjectionOp::Destroy { .. } => None,
                    };
                    let loaded = match visual {
                        None | Some(ParticleVisual::Cube) => Ok(None),
                        Some(visual) => self.particle_texture(visual, resources).map(Some),
                    };
                    let result = loaded.and_then(|texture| {
                        let applied = self
                            .particles
                            .apply(op, texture, entities)
                            .map_err(|issue| format!("{issue:?}"));
                        // An update of an unknown emitter leaves a freshly
                        // loaded slot unheld.
                        if let Some(slot) = texture {
                            if !self.particles.holds_texture(slot) {
                                self.drop_particle_texture(slot);
                            }
                        }
                        applied
                    });
                    self.drop_released_particle_textures();
                    match result {
                        Ok(()) => None,
                        Err(detail) => Some(("particle", detail)),
                    }
                }
                PresentationOp::Billboard { op, .. } => self
                    .labels
                    .apply(op, resources, entities)
                    .err()
                    .map(|detail| ("billboard", detail)),
                PresentationOp::GhostPlate { op, .. } => self
                    .apply_ghost_op(op, resources)
                    .err()
                    .map(|detail| ("ghostPlate", detail)),
                PresentationOp::Video { op, .. } => {
                    self.apply_video_op(op, resources);
                    None
                }
                // Audio has its own realizer; it is not a renderer op.
                PresentationOp::Audio { .. } => None,
            };
            if let Some((op, detail)) = issue {
                issues.push(ApplyIssue { op, detail });
            }
        }
        if !frame.ops.is_empty() {
            self.scene_generation += 1;
        }
        issues
    }

    /// Advance particles by `seconds` of Engine update time, and move entity
    /// anchored labels to their entities. The backend reads no clock: a held
    /// simulation passes no time and every particle holds.
    pub fn advance_effects(
        &mut self,
        seconds: f64,
        entities: EntityPositions<'_>,
    ) -> Vec<ApplyIssue> {
        self.labels.refresh_anchors(entities);
        if self.particles.is_empty() || seconds <= 0.0 {
            return Vec::new();
        }
        self.scene_generation += 1;
        let issues = self.particles.advance(seconds as f32, entities);
        if self.particles.steps_wait() {
            self.particles.flush(&self.gpu);
        }
        self.drop_released_particle_textures();
        issues
            .into_iter()
            .map(|issue| ApplyIssue {
                op: "particle",
                detail: match issue {
                    ParticleIssue::Dropped(count) => {
                        format!("the emitter's max_particles dropped {count} particles")
                    }
                    ParticleIssue::Full(count) => {
                        format!("the renderer holds no more: {count} particles dropped")
                    }
                    other => format!("{other:?}"),
                },
            })
            .collect()
    }

    /// Make what particles are simulated with, at the first that come, or
    /// why this device cannot simulate any.
    fn ready_particles(&mut self) -> Result<(), String> {
        if self.particles.card.is_some() {
            return Ok(());
        }
        if let Some(refusal) = crate::particles::Card::refusal(&self.gpu) {
            return Err(refusal);
        }
        let device = &self.gpu.device;
        let [shader, sorting] = [
            crate::shaders::Entry::Particles,
            crate::shaders::Entry::Splats,
        ]
        .map(|entry| {
            let module = self
                .layouts
                .shaders
                .module(device, entry, Default::default());
            crate::pipelines::standard(module)
        });
        self.particles.card = Some(crate::particles::Card::new(&self.gpu, &shader, &sorting));
        Ok(())
    }

    /// Takes on the particles another renderer had living, their emitters
    /// going on where they had got to: those of a retained emitter this
    /// scene has, and every burst's. Their sprites come from `resources`;
    /// particles whose sprite is no longer there are left out.
    pub fn adopt_living_particles(
        &mut self,
        living: crate::LivingParticles,
        resources: &dyn ResourceSource,
    ) {
        if living.is_empty() || self.ready_particles().is_err() {
            return;
        }
        let mut particles = std::mem::take(&mut self.particles);
        particles.adopt(living, &mut |visual| {
            self.particle_texture(visual, resources).ok()
        });
        self.particles = particles;
        self.drop_released_particle_textures();
    }

    /// Living particles, as the processor knows them (`particles`), and
    /// retained emitters, for diagnostics and tests.
    pub fn particle_counts(&self) -> (usize, usize) {
        (self.particles.alive(), self.particles.emitter_count())
    }

    /// Drop the bindings of texture slots no emitter or particle holds.
    fn drop_released_particle_textures(&mut self) {
        for slot in self.particles.take_released_textures() {
            self.drop_particle_texture(slot);
        }
    }

    fn drop_particle_texture(&mut self, slot: u32) {
        if let Some(texture) = self
            .effects
            .particle_textures
            .get_mut(slot as usize)
            .and_then(Option::take)
        {
            self.effects.particle_texture_ids.remove(&texture.identity);
            self.effects.free_particle_slots.push(slot);
        }
    }

    /// The live particle texture bindings (a readout for lifecycle checks).
    pub fn particle_texture_count(&self) -> usize {
        self.effects.particle_texture_ids.len()
    }

    /// The sprite batches holding GPU buffers (a readout for lifecycle
    /// checks).
    pub fn sprite_batch_buffer_count(&self) -> usize {
        self.effects.batches.len()
    }

    /// Load a billboard particle's picture once per identity, a sprite's from
    /// the admitted texture resource or the retained texture of the same id,
    /// and return its slot.
    fn particle_texture(
        &mut self,
        visual: &ParticleVisual,
        resources: &dyn ResourceSource,
    ) -> Result<u32, String> {
        let (sprite, shape) = match visual {
            ParticleVisual::Billboard { sprite } => (sprite.clone(), None),
            ParticleVisual::Shape { shape } => {
                (crate::particles::shape_sprite(*shape), Some(*shape))
            }
            ParticleVisual::Cube => return Err("a cube has no picture".to_owned()),
        };
        if let Some(slot) = self.effects.particle_texture_ids.get(&sprite.identity) {
            return Ok(*slot);
        }
        let admitted = || {
            resources.bytes(&format!(
                "texture-resource/{}",
                sprite
                    .identity
                    .strip_prefix("sha256:")
                    .unwrap_or(&sprite.identity)
            ))
        };
        let image = match shape {
            Some(shape) => Some(crate::particles::shape_picture(shape)),
            None => (admitted().map(|bytes| resources::decode_png(&bytes))).transpose()?,
        };
        let view = match (image, self.tables.textures.get(&sprite.asset)) {
            (Some(image), _) => self.upload_rgba("render-wgpu particle sprite", &image)?,
            (None, Some(texture)) => texture.view.clone(),
            (None, None) => {
                return Err(format!("particle sprite {} is unavailable", sprite.asset));
            }
        };
        let bind_group = self
            .gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu particle sprite"),
                layout: &self.effects.particle_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 20,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 21,
                        resource: wgpu::BindingResource::Sampler(&self.effects.nearest),
                    },
                ],
            });
        let texture = ParticleTexture {
            identity: sprite.identity.clone(),
            bind_group,
        };
        let slot = match self.effects.free_particle_slots.pop() {
            Some(slot) => {
                self.effects.particle_textures[slot as usize] = Some(texture);
                slot
            }
            None => {
                self.effects.particle_textures.push(Some(texture));
                (self.effects.particle_textures.len() - 1) as u32
            }
        };
        self.effects
            .particle_texture_ids
            .insert(sprite.identity.clone(), slot);
        Ok(slot)
    }

    /// `image` as a texture, or why the device cannot hold it.
    fn upload_rgba(
        &self,
        label: &str,
        image: &resources::DecodedImage,
    ) -> Result<wgpu::TextureView, String> {
        use wgpu::util::DeviceExt;
        let device = &self.gpu.device;
        let (width, height) = (image.width, image.height);
        crate::gpu::allocating(device, || {
            device.create_texture_with_data(
                &self.gpu.queue,
                &wgpu::TextureDescriptor {
                    label: Some(label),
                    size: crate::target::extent(width, height),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &image.rgba,
            )
        })
        .map(|texture| texture.create_view(&Default::default()))
        .map_err(|error| format!("{label} ({width}x{height}) could not be uploaded: {error}"))
    }

    /// A sprite texture by name id. Only a bind-group cache miss asks, so the
    /// name lookup stays off the per-sprite path.
    /// Make the bind group of a sprite's textures, or a rig page's, ready.
    fn ensure_sprite_bindings(&mut self, textures: SpriteTextures) {
        if self.effects.sprite_bind_groups.contains_key(&textures) {
            return;
        }
        let color = self.sprite_texture(textures.0);
        let detail = match textures.1 {
            Some(_) => self.sprite_texture(textures.1),
            None => color,
        };
        let tint_mask = self.sprite_texture(textures.2);
        let emission_map = self.sprite_texture(textures.3);
        let bind_group = self
            .gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu sprite"),
                layout: &self.effects.sprite_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 10,
                        resource: wgpu::BindingResource::TextureView(&color.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 11,
                        resource: wgpu::BindingResource::Sampler(&color.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 12,
                        resource: wgpu::BindingResource::TextureView(&detail.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 13,
                        resource: wgpu::BindingResource::Sampler(&detail.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 14,
                        resource: wgpu::BindingResource::TextureView(&tint_mask.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 15,
                        resource: wgpu::BindingResource::Sampler(&tint_mask.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 16,
                        resource: wgpu::BindingResource::TextureView(&emission_map.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 17,
                        resource: wgpu::BindingResource::Sampler(&emission_map.sampler),
                    },
                ],
            });
        self.effects.sprite_bind_groups.insert(textures, bind_group);
    }

    fn sprite_texture(&self, id: Option<u32>) -> &GpuTexture {
        id.and_then(|id| self.tables.textures.get(self.tables.names.name(id)))
            .unwrap_or(&self.white)
    }

    /// Place each shown scene sprite and parts rig whose material casts as
    /// each world shadow layer's light sees it (`ShadowLayer::light_camera`)
    /// into the caster rows, and list them by layer: within the layer's view
    /// and its light's reach. A layer whose casters changed (moved, turned,
    /// posed, a new frame) is stale. A sprite batch, a pixel-sized sprite or
    /// rig, and one placed in the viewport, cast nothing.
    pub(crate) fn prepare_sprite_casters(&mut self) {
        let mut rows_out = Vec::new();
        let wind_blows = self
            .tables
            .environment
            .wind
            .is_some_and(|wind| wind.strength > 0.0);
        let time = self.presentation_time.to_bits();
        let time = [time as u32, (time >> 32) as u32];
        let mut bindings = Vec::new();
        let unit = PixelRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        for layer in &mut self.shadows.layers {
            // It keeps what it last drew until a view reads it again.
            if layer.readers.is_empty() || !layer.is_fine() {
                continue;
            }
            let (mut casters, mut signature) = (Vec::new(), Vec::new());
            if !layer.is_backdrop() && layer.has_view() {
                let camera = layer.light_camera();
                let frustum = crate::batch::Frustum::new(&layer.view_proj);
                let reach = layer.reach();
                for handle in &self.tables.sprites {
                    let Some(node) = self.tables.nodes.get(handle) else {
                        continue;
                    };
                    if !node.world_visible || ViewLayer::of(node.world_layer) != ViewLayer::World {
                        continue;
                    }
                    let (scale, _, origin) = node.world.to_scale_rotation_translation();
                    let inside = |centre: Vec3, radius: f32| {
                        let radius = radius * scale.max_element();
                        reach.is_none_or(|(at, range)| at.distance(centre) <= range + radius)
                            && frustum.intersects(&crate::tables::Aabb {
                                min: centre - Vec3::splat(radius),
                                max: centre + Vec3::splat(radius),
                            })
                    };
                    let instance = (rows_out.len() / SPRITE_ROW_FLOATS) as u32;
                    match &node.kind {
                        NodeKind::Sprite(resolved) => {
                            let sprite = &resolved.descriptor;
                            if !casts(&sprite.material)
                                || sprite.viewport_placement.is_some()
                                || sprite.size_mode == SpriteSizeMode::Pixel
                            {
                                continue;
                            }
                            // A swaying sprite's shadow sways with time.
                            let sways = wind_blows && sprite.material.wind_bend > 0.0;
                            if let Some(rows) = &resolved.batch {
                                // Its rows are made by the first view that
                                // draws it; it casts from the next frame.
                                let Some(buffers) = self.effects.batches.get(handle) else {
                                    continue;
                                };
                                if !inside(node.world.transform_point3(rows.center), rows.radius) {
                                    continue;
                                }
                                let color = self
                                    .tables
                                    .atlases
                                    .get(resolved.atlas)
                                    .map(|atlas| atlas.texture);
                                let (_, detail) = sprite_lighting(resolved, color);
                                let textures =
                                    (color, detail, resolved.tint_mask, resolved.emission_map);
                                let mut row = [0.0; SPRITE_ROW_FLOATS];
                                // Where the light is, or for an orthographic
                                // light the way toward it: its camera's back.
                                let light = if camera.projection.w_axis.w == 1.0 {
                                    camera.view.inverse().z_axis.truncate().extend(0.0)
                                } else {
                                    camera.eye.extend(1.0)
                                };
                                row[..4].copy_from_slice(&light.to_array());
                                row[4] = caster_cutoff(sprite.material.alpha);
                                signature.extend(row[..5].iter().map(|value| value.to_bits()));
                                signature.extend(node.world.to_cols_array().map(f32::to_bits));
                                // Its rows: made again when its instances are.
                                let rows_made = std::sync::Arc::as_ptr(&buffers.instances)
                                    .cast::<u8>()
                                    as usize as u64;
                                signature.extend([
                                    rows_made as u32,
                                    (rows_made >> 32) as u32,
                                    buffers.count,
                                ]);
                                // And what its instances share that shapes the
                                // shadow: a tint fading it past the cutoff, its
                                // size and pivot, its atlas.
                                signature.extend(
                                    [sprite.tint.as_slice(), &sprite.size, &sprite.pivot]
                                        .concat()
                                        .iter()
                                        .map(|value| value.to_bits()),
                                );
                                signature.push(textures.0.unwrap_or(u32::MAX));
                                if sways {
                                    signature.extend(time);
                                }
                                rows_out.extend(row);
                                bindings.push(textures);
                                casters.push(SpriteCaster {
                                    instance,
                                    textures,
                                    rig: None,
                                    batch: Some(*handle),
                                });
                                continue;
                            }
                            if !inside(origin, sprite.size[0].hypot(sprite.size[1])) {
                                continue;
                            }
                            let atlas = self.tables.atlases.get(resolved.atlas);
                            let Some((_, mut row, textures, _)) =
                                sprite_row(resolved, atlas, &node.world, &camera, unit, 1.0)
                            else {
                                continue;
                            };
                            row[29] = caster_cutoff(sprite.material.alpha);
                            signature.extend(row.map(f32::to_bits));
                            signature.push(textures.0.unwrap_or(u32::MAX));
                            if sways {
                                signature.extend(time);
                            }
                            rows_out.extend(row);
                            bindings.push(textures);
                            casters.push(SpriteCaster {
                                instance,
                                textures,
                                rig: None,
                                batch: None,
                            });
                        }
                        NodeKind::PartsRig(rig) => {
                            let descriptor = &rig.descriptor;
                            if !casts(&descriptor.material)
                                || descriptor.viewport_placement.is_some()
                                || descriptor.size_mode == SpriteSizeMode::Pixel
                                || !inside(origin, rig.reach() * descriptor.scale)
                            {
                                continue;
                            }
                            let Some(draw) = self.effects.prepare_rig(
                                &self.gpu,
                                *handle,
                                rig,
                                &self.tables.parts_rigs,
                                &node.world,
                                (&camera, unit, 1.0, None, None),
                            ) else {
                                continue;
                            };
                            let Some(key) = draw.rig else {
                                continue;
                            };
                            let mut row = draw.row;
                            row[29] = caster_cutoff(descriptor.material.alpha);
                            // Its pose, and its drawing, which a redefinition
                            // replaces under the same pose.
                            let view = &rig.views[key.1 as usize];
                            let drawing = self
                                .tables
                                .parts_rigs
                                .get(view.asset)
                                .map_or(0, |asset| asset.generation);
                            signature.extend(row.map(f32::to_bits));
                            signature.extend([
                                key.1,
                                view.pose_revision as u32,
                                (view.pose_revision >> 32) as u32,
                                drawing as u32,
                                (drawing >> 32) as u32,
                            ]);
                            rows_out.extend(row);
                            if let Some(buffers) = self.effects.rigs.get(&key) {
                                bindings.extend(
                                    buffers
                                        .runs
                                        .iter()
                                        .map(|run| rig_textures(run, buffers.detail)),
                                );
                            }
                            casters.push(SpriteCaster {
                                instance,
                                textures: draw.textures,
                                rig: Some(key),
                                batch: None,
                            });
                        }
                        _ => {}
                    }
                }
            }
            if layer.sprite_signature != signature {
                layer.stale = crate::shadow_area::Stale::Whole;
                layer.sprite_signature = signature;
            }
            layer.sprites = casters;
        }
        if rows_out.is_empty() {
            return;
        }
        self.effects.caster_rows.write(&self.gpu, &rows_out);
        for textures in bindings {
            self.ensure_sprite_bindings(textures);
        }
        self.effects.ensure_caster_pipelines(
            &self.gpu.device,
            &self.layouts.casters,
            &self.layouts.shadow_layer,
        );
    }

    /// Build this view pass's sprite and particle rows and make their
    /// pipelines and bindings ready. Runs before the pass is encoded.
    /// `format` is the world's HDR target the view draws effects into,
    /// `finished` the finished image rigs placed in the viewport draw into
    /// after the finish, `sea` the one the view looks down on.
    pub(crate) fn prepare_effects(
        &mut self,
        view: &ViewPass<'_>,
        format: ColorTarget,
        finished: ColorTarget,
        sea: Option<SeaOver>,
    ) -> EffectsPass {
        let mut pass = EffectsPass::default();
        // A sea's layer is ready with the sea, not when something first
        // sinks.
        if let Some(sea) = sea {
            if self.effects.submerged_shader.is_none() {
                self.effects.submerged_shader =
                    Some(crate::pipelines::standard(self.layouts.shaders.module(
                        &self.gpu.device,
                        crate::shaders::Entry::Effects,
                        crate::shaders::Features::SUBMERGED,
                    )));
            }
            self.effects.format_index(&self.gpu.device, sea.layer);
        }
        if format.motion && self.effects.motion_shader.is_none() {
            self.effects.motion_shader =
                Some(crate::pipelines::standard(self.layouts.shaders.module(
                    &self.gpu.device,
                    crate::shaders::Entry::Effects,
                    crate::shaders::Features::MOTION,
                )));
        }
        // Sprites draw in their own layer; particles in the world, or in the
        // backdrop when their emitter says so (none in the viewmodel).
        let takes_particles = view.layer != ViewLayer::Viewmodel;
        let pixel_ratio = self.pixel_ratio();
        let drawn = view.drawn_camera();
        self.effects.grid.begin_pass(view.viewport);
        let mut draws = std::mem::take(&mut self.effects.sprite_scratch);
        draws.clear();
        for handle in &self.tables.sprites {
            pass.sprite_candidates += 1;
            let Some(node) = self.tables.nodes.get(handle) else {
                continue;
            };
            if !node.world_visible || ViewLayer::of(node.world_layer) != view.layer {
                continue;
            }
            let resolved = match &node.kind {
                NodeKind::Sprite(resolved) => resolved,
                NodeKind::PartsRig(rig) => {
                    let anchored =
                        rig.descriptor
                            .viewport_placement
                            .as_ref()
                            .and_then(|placement| {
                                let anchor = self.viewport_anchor(placement.anchor.as_deref()?)?;
                                Some(anchored_rectangle(
                                    placement.rectangle,
                                    &anchor,
                                    view.viewport,
                                    (view.target.width, view.target.height),
                                ))
                            });
                    // A placed rig is placed by the projection the pass draws
                    // with, jittered under a temporal stage, so it lands on
                    // the same whole pixels every frame.
                    let camera = match &rig.descriptor.viewport_placement {
                        Some(_) => &drawn,
                        None => &view.camera,
                    };
                    draws.extend(self.effects.prepare_rig(
                        &self.gpu,
                        *handle,
                        rig,
                        &self.tables.parts_rigs,
                        &node.world,
                        (
                            camera,
                            view.viewport,
                            pixel_ratio,
                            anchored,
                            Some(view.render_scale),
                        ),
                    ));
                    continue;
                }
                _ => continue,
            };
            let sprite = &resolved.descriptor;
            let atlas = self.tables.atlases.get(resolved.atlas);
            if let Some(rows) = &resolved.batch {
                let color = atlas.map(|atlas| atlas.texture);
                let ([mode, strength, bias], detail) = sprite_lighting(resolved, color);
                let (mut state, cutoff) = sprite_state(sprite);
                state.batch = true;
                let corner_values = batch_corners(
                    sprite,
                    &node.world,
                    [mode, cutoff, strength, bias],
                    state.additive,
                );
                let stale = self.effects.batches.get(handle).is_none_or(|buffers| {
                    !std::sync::Arc::ptr_eq(&buffers.instances, &rows.instances)
                        || buffers.world != node.world
                });
                if stale {
                    let rows_values = batch_rows(sprite, rows, &node.world, atlas);
                    let buffer = |label, contents: &[f32]| {
                        crate::gpu::buffer_init(
                            &self.gpu.device,
                            &wgpu::util::BufferInitDescriptor {
                                label: Some(label),
                                contents: bytemuck::cast_slice(contents),
                                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                            },
                        )
                    };
                    // An empty batch still binds a buffer of one row.
                    let rows_buffer = buffer(
                        "render-wgpu sprite batch rows",
                        if rows_values.is_empty() {
                            &[0.0; BATCH_ROW_FLOATS]
                        } else {
                            &rows_values
                        },
                    );
                    self.effects.batches.insert(
                        *handle,
                        BatchBuffers {
                            instances: rows.instances.clone(),
                            world: node.world,
                            rows: rows_buffer,
                            count: rows.instances.len() as u32,
                            corner_values,
                            corners: buffer("render-wgpu sprite batch corners", &corner_values),
                        },
                    );
                }
                let buffers = self
                    .effects
                    .batches
                    .get_mut(handle)
                    .expect("a drawn batch has buffers");
                if buffers.corner_values != corner_values {
                    // A tint, lighting or emission change: four vertices,
                    // not the rows.
                    self.gpu.queue.write_buffer(
                        &buffers.corners,
                        0,
                        bytemuck::cast_slice(&corner_values),
                    );
                    buffers.corner_values = corner_values;
                }
                if buffers.count == 0 {
                    continue;
                }
                pass.batch_instances += buffers.count;
                if mode > 0.0 {
                    let centre = node.world.transform_point3(rows.center);
                    let reach =
                        rows.radius * node.world.to_scale_rotation_translation().0.max_element();
                    pass.lit.push(
                        crate::tables::Aabb {
                            min: centre,
                            max: centre,
                        }
                        .grown(reach),
                    );
                }
                draws.push(SpriteDraw {
                    state,
                    textures: (color, detail, resolved.tint_mask, resolved.emission_map),
                    render_order: sprite.render_order,
                    depth: node
                        .world
                        .transform_point3(rows.center)
                        .distance_squared(view.camera.eye),
                    row: [0.0; SPRITE_ROW_FLOATS],
                    batch: Some(*handle),
                    rig: None,
                    blends_over: false,
                    finished: false,
                    grid: None,
                    lowest: node.world.transform_point3(rows.center).y
                        - rows.radius
                            * [node.world.x_axis, node.world.y_axis, node.world.z_axis]
                                .map(|axis| axis.truncate().length())
                                .into_iter()
                                .fold(0.0, f32::max),
                });
                continue;
            }
            let Some((model, row, textures, state)) = sprite_row(
                resolved,
                atlas,
                &node.world,
                &view.camera,
                view.viewport,
                pixel_ratio,
            ) else {
                continue;
            };
            let quad = std::array::from_fn(|side| row[24 + side]);
            draws.push(SpriteDraw {
                state,
                textures,
                render_order: sprite.render_order,
                depth: model.w_axis.truncate().distance_squared(view.camera.eye),
                row,
                batch: None,
                rig: None,
                blends_over: false,
                finished: false,
                grid: None,
                lowest: match sprite.viewport_placement {
                    Some(_) => f32::INFINITY,
                    None => lowest_corner(&model, quad),
                },
            });
        }
        // Solid front to back, blended back to front, each by render order.
        draws.sort_by(|a, b| {
            a.late()
                .cmp(&b.late())
                .then(a.render_order.cmp(&b.render_order))
                .then(if a.late() {
                    b.depth.total_cmp(&a.depth)
                } else {
                    a.depth.total_cmp(&b.depth)
                })
        });
        let mut rows = std::mem::take(&mut self.effects.row_scratch);
        rows.clear();
        // Grid rigs draw smooth into the scratch image at the world pass's
        // samples, then as block quads into the world pass.
        let scratch = ColorTarget::new(crate::finish::HDR_FORMAT, format.samples);
        for draw in &draws {
            if draw.batch.is_none() && draw.row[28] > 0.0 {
                let rig = draw.rig.and_then(|key| self.effects.rigs.get(&key));
                pass.lit
                    .push(row_bounds(&draw.row, rig.map(|rig| rig.bounds)));
            }
            let instance = (rows.len() / SPRITE_ROW_FLOATS) as u32;
            let mut row = draw.row;
            let admitted = draw.grid.as_ref().and_then(|grid| {
                let (index, region) = self.effects.grid.admit(grid)?;
                // Its pieces shift from the screen into the region, in the
                // viewport's clip units.
                let [x0, y0, ..] = grid.rect;
                let shift = [
                    (region[0] as f32 - x0 as f32) * 2.0 / view.viewport.width as f32,
                    (y0 as f32 - region[1] as f32) * 2.0 / view.viewport.height as f32,
                ];
                row[18..20].copy_from_slice(&shift);
                Some((index, region))
            });
            // What the depth never hides shows over the sea as it is.
            let submerged = sea.filter(|sea| {
                (draw.state.soft || draw.late())
                    && draw.state.depth_test
                    && admitted.is_none()
                    && draw.lowest < sea.crest
            });
            match draw.rig.and_then(|key| self.effects.rigs.get(&key)) {
                Some(rig) => {
                    let detail = rig.detail;
                    let (format, place) = if draw.finished {
                        (finished, RigPlace::Finished)
                    } else if admitted.is_some() {
                        (scratch, RigPlace::Scratch)
                    } else {
                        (format, RigPlace::World)
                    };
                    for run in rig.runs.clone() {
                        let state = rig_state(draw.state, run.blend, place);
                        for format in std::iter::once(format).chain(submerged.map(|sea| sea.layer))
                        {
                            self.effects
                                .ensure_rig_pipeline(&self.gpu.device, format, state);
                        }
                        self.ensure_sprite_bindings(rig_textures(&run, detail));
                    }
                    if let Some(depth) = rig_depth_state(draw.state, place) {
                        self.effects
                            .ensure_rig_pipeline(&self.gpu.device, format, depth);
                    }
                }
                None => {
                    for format in std::iter::once(format).chain(submerged.map(|sea| sea.layer)) {
                        self.effects
                            .ensure_sprite_pipeline(&self.gpu.device, format, draw.state);
                    }
                    self.ensure_sprite_bindings(draw.textures);
                }
            }
            // A batch draws its own rows; a rig is placed by its row.
            if draw.batch.is_none() {
                rows.extend_from_slice(&row);
            }
            let sprite = SpriteInstance {
                state: draw.state,
                textures: draw.textures,
                instance,
                batch: draw.batch,
                rig: draw.rig,
                grid: None,
            };
            if let Some((index, region)) = admitted {
                // Hard blocks: solid whatever its pieces' blending.
                let depth = (draw.state.depth_test, draw.state.depth_write);
                self.effects
                    .ensure_grid_pipeline(&self.gpu.device, format, depth);
                pass.grid.push((sprite, region));
                pass.solid.push(SpriteInstance {
                    rig: None,
                    grid: Some(index),
                    ..sprite
                });
            } else if draw.finished {
                pass.finished.push(sprite);
            } else if draw.state.soft {
                pass.soft_sprites.push(sprite);
                if submerged.is_some() {
                    pass.submerged_sprites.push(sprite);
                }
            } else if draw.late() {
                pass.blended.push(BlendedSprite {
                    state: draw.state,
                    textures: draw.textures,
                    render_order: draw.render_order,
                    depth: draw.depth,
                    instance,
                    batch: draw.batch,
                    rig: draw.rig,
                    submerged: submerged.is_some(),
                });
            } else {
                pass.solid.push(sprite);
            }
        }
        if !pass.grid.is_empty() {
            self.effects.grid.upload(
                &self.gpu,
                view.target.width,
                view.target.height,
                format.samples,
            );
        }
        self.effects.sprite_rows.write(&self.gpu, &rows);
        self.effects.sprite_scratch = draws;

        self.effects.row_scratch = rows;
        // Particles draw in world passes only.
        if takes_particles {
            self.prepare_particles(view, format, sea, &mut pass);
        }
        pass
    }

    /// Ready the lists of the particles the view draws, and of those its sea
    /// may cover, whose cubes hide each other by their order alone.
    fn prepare_particles(
        &mut self,
        view: &ViewPass<'_>,
        format: ColorTarget,
        sea: Option<SeaOver>,
        pass: &mut EffectsPass,
    ) {
        let backdrop = view.layer == ViewLayer::Backdrop;
        // How many of each look there may be, and the descriptions with it.
        let mut looks = [BTreeMap::new(), BTreeMap::new()];
        for drawable in self.particles.drawables() {
            if drawable.descriptor.backdrop != backdrop {
                continue;
            }
            let Some(look) = ParticleLook::of(drawable.descriptor, drawable.texture) else {
                continue;
            };
            let sinks = sea.is_some_and(|sea| drawable.low.y < sea.crest);
            for looks in &mut looks[..1 + usize::from(sinks)] {
                let (most, slots) = looks.entry(look).or_insert((0u32, Vec::new()));
                *most += drawable.most;
                slots.push(drawable.slot);
            }
        }
        let points = PARTICLE_PIXELS_PER_UNIT * self.pixel_ratio();
        let projection = &view.camera.projection;
        let cube = (self.builtins.get(&crate::Builtin::Cube))
            .and_then(|cube| cube.groups.first())
            .map_or(0, |group| group.2);
        let [above, below] = looks;
        for (looks, target, under) in [
            (above, format, None),
            (
                below,
                sea.map_or(format, |sea| sea.layer),
                sea.map(|sea| sea.crest),
            ),
        ] {
            if looks.is_empty() {
                continue;
            }
            self.effects.format_index(&self.gpu.device, target);
            let mut runs = Vec::with_capacity(looks.len());
            let mut buckets = Vec::with_capacity(looks.len());
            let mut bucket_of = Vec::new();
            let mut rows = 0;
            let mut sorted = false;
            // The world's soft billboards draw in two parts.
            let broad = under.is_none() && view.layer == ViewLayer::World && !target.reference;
            for (look, (most, slots)) in looks {
                let vertices = match look {
                    ParticleLook::Cube { lit, meets_world } => {
                        (self.effects).ensure_cubes(&self.gpu.device, target, lit, meets_world);
                        sorted |= meets_world || under.is_some();
                        cube
                    }
                    ParticleLook::Billboard { path, additive, .. } => {
                        self.effects
                            .ensure_billboards(&self.gpu.device, target, path);
                        sorted |= !additive;
                        4
                    }
                };
                bucket_of.extend(slots.iter().map(|slot| (*slot, runs.len() as u32)));
                let mut run = |look, part| {
                    runs.push(ParticleRun { look, first: rows });
                    buckets.push(crate::particles::Bucket {
                        first: rows,
                        vertices,
                        part,
                    });
                    rows += most;
                };
                match look {
                    ParticleLook::Billboard {
                        path,
                        additive,
                        texture,
                    } if path.soft && broad => {
                        let path_broad = BillboardPath { broad, ..path };
                        self.effects
                            .ensure_broad(&self.gpu.device, target, path_broad);
                        run(look, crate::particles::BucketPart::Fine);
                        let look = ParticleLook::Billboard {
                            path: path_broad,
                            additive,
                            texture,
                        };
                        run(look, crate::particles::BucketPart::Broad);
                    }
                    _ => run(look, crate::particles::BucketPart::Whole),
                }
            }
            let list = crate::particles::ListView {
                view_proj: view.drawn_camera().view_proj,
                eye: view.camera.eye,
                forward: -view.camera.view.row(2).truncate(),
                unit: [
                    points / view.viewport.width as f32,
                    points / view.viewport.height as f32,
                    projection.x_axis.x,
                    projection.y_axis.y,
                ],
                pixels: [view.viewport.width as f32, view.viewport.height as f32],
                least: 1.0 / PARTICLE_PIXELS_PER_UNIT,
                under,
                sorted,
            };
            if !(self.particles).prepare_list(&self.gpu, &list, &bucket_of, &buckets, rows) {
                continue;
            }
            match under {
                None => pass.particles = ParticleRuns(runs),
                Some(_) => pass.submerged = ParticleRuns(runs),
            }
        }
    }

    /// Encode the lists of the view's particles, before anything draws them.
    pub(crate) fn encode_particle_lists(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        effects: &EffectsPass,
        timed: bool,
    ) {
        let Some(card) = &mut self.particles.card else {
            return;
        };
        for (submerged, runs) in [(false, &effects.particles), (true, &effects.submerged)] {
            if !runs.is_empty() {
                card.encode_list(encoder, submerged, timed && !submerged);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{camera_matrices, CameraPose};
    use render_host_contracts::RendererCameraProjection;
    use render_model::{PartsRigInstanceDescriptor, PartsRigView};

    fn rig(billboard: BillboardMode, authored_facing: f32) -> PartsRigInstanceDescriptor {
        let view = |heading: f32, mirror| PartsRigView {
            asset: "parts-rig/a".to_owned(),
            heading,
            mirror,
        };
        PartsRigInstanceDescriptor {
            views: vec![
                view(0.0, false),
                view(-std::f32::consts::FRAC_PI_2, false),
                view(std::f32::consts::PI, false),
                view(std::f32::consts::FRAC_PI_2, true),
            ],
            scale: 0.002,
            size_mode: SpriteSizeMode::World,
            billboard,
            tint: [1.0; 4],
            render_order: 0,
            depth: SpriteDepthPolicy::Default,
            layer: Default::default(),
            material: render_model::SpriteMaterialDescriptor {
                authored_facing,
                ..Default::default()
            },
            texel_snap: 0.0,
            figure_dome: false,
            pixel_grid: 0,
            pixel_coverage: 0.5,
            palette: Vec::new(),
            pose_rate: 0.0,
            viewport_placement: None,
            visible: true,
            transform: Default::default(),
            metadata: Default::default(),
        }
    }

    /// A shadow layer's light places a caster as a camera there would: an
    /// upright plane turns to face where the light comes from, a sun's
    /// along its direction and a lamp's toward the lamp, and a rig casts
    /// the view whose heading is nearest the light's bearing.
    #[test]
    fn a_light_turns_its_casters_to_itself_and_picks_the_view_it_sees() {
        use crate::shadows::{LayerSettings, LayerSource, ShadowLayer};
        let settings = LayerSettings {
            size: 512,
            soft: false,
        };
        let viewport = PixelRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        // A sun shining toward +x and down: it comes from -x.
        let direction = Vec3::new(1.0, -1.0, 0.0).normalize();
        let mut sun = ShadowLayer::new(LayerSource::Cascade {
            direction,
            distance: 100.0,
            index: 0,
            row: 0,
            settings,
            fit: crate::shadows::Fit::View,
        });
        sun.view_proj = crate::depth::orthographic(10.0, 10.0, -50.0, 50.0)
            * glam::camera::rh::view::look_to_mat4(Vec3::ZERO, direction, Vec3::Y);
        // A spot lamp at -z, 2 m up, looking at the rig.
        let eye = Vec3::new(0.0, 2.0, -3.0);
        let lamp = ShadowLayer::new(LayerSource::Fixed {
            view_proj: crate::depth::perspective(1.2, 1.0, 0.5, 30.0)
                * glam::camera::rh::view::look_to_mat4(eye, (-eye).normalize(), Vec3::Y),
            near: None,
            reach: None,
            settings,
        });
        let world = Mat4::IDENTITY;
        let rig = rig(BillboardMode::Cylindrical, 0.0);
        // The rig's views, by index: front (0), its right (-90°), back, its left (90°).
        for (layer, facing, view) in [(&sun, Vec3::NEG_X, 1), (&lamp, Vec3::NEG_Z, 2)] {
            let camera = layer.light_camera();
            let model = facing_model(
                &world,
                BillboardMode::Cylindrical,
                None,
                0.0,
                &camera,
                viewport,
                1.0,
            )
            .expect("a world-sized plane has a place");
            assert!(
                model.z_axis.truncate().distance(facing) < 1e-4,
                "the plane faces {:?}, not {facing:?}",
                model.z_axis
            );
            assert_eq!(
                rig.view_seen(&world.to_cols_array_2d(), &rig_camera(&camera)),
                view
            );
        }
    }

    /// A viewport placement whose finite values overflow the fit gives no
    /// matrix, so the rig is not drawn that frame, rather than a NaN one.
    #[test]
    fn a_placement_that_overflows_its_fit_is_not_drawn() {
        let camera = camera_matrices(
            CameraPose {
                position: Vec3::new(0.0, 1.0, 4.0),
                orientation: Quat::IDENTITY,
            },
            &RendererCameraProjection::Perspective {
                fov_y_degrees: 50.0,
                near: 0.1,
                far: 100.0,
            },
            16.0 / 9.0,
        );
        let viewport = PixelRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let rectangle = SpriteViewportPlacement {
            minimum: [0.25, 0.25],
            size: [0.5, 0.5],
            alignment: [0.5, 0.5],
            fit: SpriteViewportFit::Contain,
        };
        let model = |rectangle, frame, texel_snap| {
            rig_viewport_model(rectangle, frame, 1.0, texel_snap, &camera, viewport)
        };
        assert!(model(rectangle, [-1.0, -1.0, 1.0, 1.0], 0.0).is_some());
        assert!(model(rectangle, [-1.0, -1.0, 1.0, 1.0], 0.1).is_some());
        for (rectangle, frame, texel_snap) in [
            (rectangle, [0.0, 0.0, 1e-38, 1e-38], 0.0),
            (rectangle, [-3e38, -1.0, 3e38, 1.0], 0.0),
            (rectangle, [0.0; 4], 0.0),
            (
                SpriteViewportPlacement {
                    size: [1e36, 1e36],
                    ..rectangle
                },
                [-1.0, -1.0, 1.0, 1.0],
                0.0,
            ),
            (
                SpriteViewportPlacement {
                    minimum: [1e36, 0.0],
                    ..rectangle
                },
                [-1.0, -1.0, 1.0, 1.0],
                0.0,
            ),
            (rectangle, [-1.0, -1.0, 1.0, 1.0], 1e38),
        ] {
            assert_eq!(
                model(rectangle, frame, texel_snap),
                None,
                "{rectangle:?} {frame:?} snap {texel_snap}"
            );
        }
    }

    /// `place_point`, which the services answer bone reads with, puts a
    /// rig point where the pass draws it: the view `prepare_rig` picks, its
    /// mirror (`effects.wgsl` negates x) and `facing_model`'s plane.
    #[test]
    fn a_placed_rig_point_is_where_the_pass_draws_it() {
        let worlds = [
            Mat4::from_translation(Vec3::new(1.0, 0.5, -2.0)),
            Mat4::from_scale_rotation_translation(
                Vec3::new(1.5, 0.8, 1.2),
                Quat::from_rotation_y(0.7),
                Vec3::new(-3.0, 0.0, 4.0),
            ),
            Mat4::from_scale_rotation_translation(
                Vec3::new(-1.0, 1.0, 1.0),
                Quat::from_rotation_y(-2.0),
                Vec3::new(0.0, 1.0, 0.0),
            ),
        ];
        let projections = [
            RendererCameraProjection::Perspective {
                fov_y_degrees: 50.0,
                near: 0.1,
                far: 100.0,
            },
            RendererCameraProjection::Orthographic {
                vertical_size: 6.0,
                near: 0.1,
                far: 100.0,
            },
        ];
        let viewport = PixelRect {
            x: 0,
            y: 0,
            width: 640,
            height: 360,
        };
        let point = [37.0, 412.0];
        let mut views = std::collections::BTreeSet::new();
        for billboard in [
            BillboardMode::None,
            BillboardMode::Spherical,
            BillboardMode::Cylindrical,
            BillboardMode::CylindricalView,
        ] {
            for keep in [0.0, 0.4] {
                let rig = rig(billboard, keep);
                for world in &worlds {
                    for projection in &projections {
                        for bearing in [0.0f32, 70.0, 135.0, 200.0, 290.0] {
                            let (sin, cos) = bearing.to_radians().sin_cos();
                            let eye =
                                world.w_axis.truncate() + Vec3::new(sin * 6.0, 2.0, cos * 6.0);
                            let look = (world.w_axis.truncate() - eye).normalize();
                            let orientation = Quat::from_rotation_arc(Vec3::NEG_Z, look);
                            let camera = camera_matrices(
                                CameraPose {
                                    position: eye,
                                    orientation,
                                },
                                projection,
                                16.0 / 9.0,
                            );
                            let placed = rig
                                .place_point(&world.to_cols_array_2d(), &rig_camera(&camera), point)
                                .expect("a world-sized rig places its points");
                            let view =
                                rig.view_seen(&world.to_cols_array_2d(), &rig_camera(&camera));
                            assert_eq!(placed.view, view);
                            views.insert(view);
                            let model = facing_model(
                                &(*world * Mat4::from_scale(Vec3::splat(rig.scale))),
                                billboard,
                                None,
                                keep,
                                &camera,
                                viewport,
                                1.0,
                            )
                            .unwrap();
                            let mirror = if rig.views[view].mirror { -1.0 } else { 1.0 };
                            let drawn =
                                model.transform_point3(Vec3::new(point[0] * mirror, point[1], 0.0));
                            let error = (drawn - Vec3::from(placed.world)).length();
                            assert!(
                                error < 1e-4,
                                "{billboard:?} keep {keep} bearing {bearing}: {drawn} vs {:?}",
                                placed.world
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(views.len(), 4, "every view is seen: {views:?}");
    }
}
