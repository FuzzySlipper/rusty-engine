//! What a temporal upscale stage reads beside the picture and its depth
//! (`upscale.rs`): a sub-pixel jitter of the primary views' projection, a
//! motion target, and whether the history still holds.
//!
//! - **Jitter.** While a temporal stage is selected, each primary frame
//!   offsets the projection its primary views draw with by the next point
//!   of a Halton(2, 3) sequence, within half a render pixel. Only what
//!   those views draw takes it (`ViewPass::jitter`): the frame uniform and
//!   the background. Culling, draw lists and shadow fitting keep the
//!   unjittered camera, so a still camera rebuilds nothing. Labels and
//!   offscreen and inspection views never jitter.
//! - **Motion.** While a temporal stage is selected, or inspection shows the
//!   motion (`OverlayShown::motion`), the primary views' world and viewmodel
//!   passes write a motion target beside their HDR colour at render
//!   resolution: per pixel, how far its point moved since the previous
//!   frame, in render pixels, x right and y down, without the jitter
//!   (`rusty::motion`). Every vertex path places its vertex where it stood
//!   then: a part by its previous model matrix, kept here by part id and
//!   rewritten only for parts that moved; a scatter copy under its part's;
//!   wind sway at the previous presentation time; particles from where they
//!   were drawn; falling drops back along their fall; a skinned vertex
//!   where the previous frame's pose put it (`animated.rs`), and a node or
//!   child on a joint by its part's previous model; a Gaussian splat by
//!   its centre, from its instance's previous model and palette
//!   (`splats.rs`). Each view takes the
//!   previous frame's projection of its camera. Blended parts and particles
//!   cover what lies behind with their motion where they are at least half
//!   opaque (`rusty::motion::motion_output`), and leave it otherwise.
//! - **The sky.** Where the world leaves the sky (or its backdrop) open,
//!   the world pass writes the camera's turn: after the opaque world, a
//!   far-plane triangle passes the depth test only where nothing drew, and
//!   reprojects each pixel's view direction, a point at infinity, by the
//!   previous camera without its translation (`sky.wgsl` `fs_sky_motion`).
//!   The sun, the moon, the stars and a backdrop stand at infinity with it.
//!   The clouds the view's background drew stand at their layer's distance
//!   (the volumetric clouds where the march met them) and drift: where they cover the
//!   sky, the same triangle writes where their cloud stood a frame ago,
//!   seen by the previous camera, over the sky's turn by their coverage. A
//!   backdrop that stands before them takes theirs: their drift is small
//!   at their distance.
//! - **The reactive mask.** The target's third channel says how much of the
//!   current frame a temporal stage must take at each pixel: 0 where the
//!   surface's detail moves as its motion says. A water surface writes its
//!   own motion over the bed's wherever it draws, however clear, and
//!   `REACTIVE_WATER` there, since its ripples, foam and reflections move
//!   without it. A falling drop marks `REACTIVE_DROP` however faint it is
//!   (`MotionWrite::BlendMarked`): it stands in a pixel for a frame, and
//!   the history's many frames would all but hide it. A faint particle
//!   marks the share of its own size it went since the last frame, up to
//!   `REACTIVE_JITTERED`, for the same reason; one at least half opaque,
//!   whose motion the history follows, marks only when that is the most.
//!   Labels and overlay
//!   lines draw unjittered at render
//!   resolution into the picture, over what lies under them: they keep its
//!   motion and raise the mask by their opacity to `REACTIVE_OVERLAY`
//!   (`MotionWrite::Reactive`), labels in their own pass while the target
//!   is single-sample, as a temporal stage draws it. Labels mark it where
//!   they draw into the output frame's picture (its primary views and
//!   anchored inspection views); a capture's labels mark nothing. TAAU
//!   takes at least the mask's share of the current frame, and above
//!   `REACTIVE_JITTERED` takes the picture where it stands as the current
//!   frame (`upscale.wgsl`), so labels neither smear nor shimmer; DLSS takes the
//!   mask as its bias toward the current colour, and its output takes the
//!   picture where it stands above `REACTIVE_JITTERED` too (`dlss.rs`
//!   `Output`). Whatever covers a pixel later writes its own: the
//!   viewmodel over a depth-layer label, an on-top label over the
//!   viewmodel.
//! - **What was hidden.** An opaque surface's fourth channel is how near its
//!   point stood to the previous camera, and the sky's is 0. TAAU drops its
//!   history where the previous frame saw nothing as deep there
//!   (`upscale.wgsl`): in a hole just opened, or where something moved off.
//!   DLSS finds that itself, from the depth.
//! - **No motion of their own:** a viewport's clear writes
//!   `rusty::types::NO_MOTION` before anything draws, which a temporal
//!   stage takes as still and leans on the current frame for. Sprites and
//!   ghost plates show the motion of what lies under them. A product
//!   shader's displacement keeps its offset, so it moves with its part but
//!   not on its own.
//! - **History reset.** The history no longer holds on the first frame with
//!   motion (a new renderer: a world replacement or baseline), and when a
//!   primary camera cuts or first draws, the observer comes or goes, the
//!   render resolution changes or the renderer's options do.
//!
//! - **Guides.** While a frame asks for them (the guide inspection,
//!   `OverlayShown::guide`), the opaque world and viewmodel passes also
//!   write three guide targets beside the motion, for a denoiser and the
//!   ray-traced lighting: diffuse albedo, specular albedo (the split-sum
//!   reflectance at the view) and the normal with the roughness
//!   (`GUIDES`, `world.wgsl` `OpaqueOut`). Everything else drawn in those
//!   passes leaves them be; where nothing opaque drew they stay clear.
//!
//! With neither a temporal stage nor the inspection, nothing here runs:
//! no attachment, no jitter, no previous rows. A reading beside the
//! output's frames, a tool's capture, runs none of it either and leaves
//! what the output's last frame drew for its next (`Temporal::begin_reading`).

use std::collections::HashMap;

use glam::{Mat4, Vec2, Vec3, Vec4};

use crate::camera::CameraMatrices;
use crate::frame::{PixelRect, ViewLayer};
use crate::ids::{IdMap, PartSet};
use crate::shaders::Features;
use crate::tables::{PartId, Parts, PART_ROW_FLOATS};
use crate::upscale::FrameResolution;
use crate::{Gpu, RendererOptions};

/// The motion target's format: x and y in render pixels, the reactive mask,
/// and how near an opaque surface stood in the previous frame
/// (`rusty::motion`).
pub(crate) const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The guide targets' formats, after the motion target: diffuse albedo,
/// specular albedo, and the normal with the roughness in alpha.
pub(crate) const GUIDE_FORMATS: [wgpu::TextureFormat; 3] = [
    wgpu::TextureFormat::Rgba8Unorm,
    wgpu::TextureFormat::Rgba8Unorm,
    wgpu::TextureFormat::Rgba16Float,
];

/// The world pass's colour attachment bytes a sample with guides: each of
/// the HDR colour, the motion and the three guides costs 8 (WebGPU counts
/// an Rgba8Unorm target as 8), past the 32 every device grants; a device
/// granting fewer draws no guides (`Gpu::guides_refusal`).
pub(crate) const GUIDED_BYTES_PER_SAMPLE: u32 = 40;

/// What the motion target holds where nothing drew motion of its own: the
/// world pass's clear, before the sky's motion covers what the world
/// leaves open (`rusty::types::NO_MOTION`).
const NO_MOTION: f64 = 32768.0;

/// `Motion` in `motion.wgsl`: two matrices and the previous camera.
const UNIFORM_FLOATS: usize = 16 + 16 + 4;

/// Floats in one previous model row (`motion.wgsl` `previous_models`).
const MODEL_FLOATS: usize = 16;

/// The jitter's phases at render scale 1: its sequence repeats after this
/// many frames, and after more as the render scale falls, so each output
/// pixel still sees about as many offsets.
const JITTER_PHASES: f32 = 8.0;

/// How a pipeline writes the motion target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MotionWrite {
    /// Not at all: what lies under it keeps its motion.
    None,
    /// Its own motion over what lies under it.
    Cover,
    /// Its own motion over what lies under it where the fragment is at
    /// least half opaque (the shader's motion alpha is 0 or 1).
    Blend,
    /// As `Blend`, and it marks the reactive mask wherever it draws, however
    /// faint (`rusty::motion::marked_motion_output`): falling drops, particles.
    BlendMarked,
    /// Its own motion and mark, times its alpha as a colour's is, into a
    /// picture that gathers them (`effects/broad.rs`).
    Gather,
    /// The reactive mask alone, blended over what lies under it by the
    /// fragment's alpha, which keeps its motion: labels and overlay lines.
    Reactive,
}

impl MotionWrite {
    pub fn target_state(self) -> wgpu::ColorTargetState {
        let alpha = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let color = match self {
            Self::BlendMarked => wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                ..alpha
            },
            _ => alpha,
        };
        wgpu::ColorTargetState {
            format: MOTION_FORMAT,
            blend: match self {
                Self::None | Self::Cover => None,
                Self::Gather => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                Self::Blend | Self::BlendMarked | Self::Reactive => {
                    Some(wgpu::BlendState { color, alpha })
                }
            },
            write_mask: match self {
                Self::None => wgpu::ColorWrites::empty(),
                Self::Cover | Self::Blend | Self::BlendMarked | Self::Gather => {
                    wgpu::ColorWrites::ALL
                }
                Self::Reactive => wgpu::ColorWrites::BLUE,
            },
        }
    }
}

/// The jitter's phases at `render_scale`.
pub(crate) fn jitter_phases(render_scale: f32) -> u32 {
    let scale = render_scale.clamp(0.25, 1.0);
    (JITTER_PHASES / (scale * scale)).round() as u32
}

/// The jitter at `phase`, in render pixels, x right and y down: the
/// Halton(2, 3) point `phase + 1`, centred on the pixel.
pub(crate) fn jitter(phase: u32) -> Vec2 {
    use crate::volumetric_fog::halton;
    Vec2::new(halton(phase + 1, 2) - 0.5, halton(phase + 1, 3) - 0.5)
}

/// `projection` offset by `pixels` of a viewport `size` pixels across:
/// every point it projects moves that far on screen.
pub(crate) fn jittered(projection: Mat4, pixels: Vec2, size: Vec2) -> Mat4 {
    let ndc = Vec2::new(2.0 * pixels.x / size.x, -2.0 * pixels.y / size.y);
    Mat4::from_translation(ndc.extend(0.0)) * projection
}

/// Clip space to the target pixels of `viewport`, offset by `jitter`
/// pixels: homogeneous, x and y over w.
fn to_pixels(viewport: PixelRect, jitter: Vec2) -> Mat4 {
    let (width, height) = (viewport.width as f32, viewport.height as f32);
    Mat4::from_cols(
        Vec4::new(0.5 * width, 0.0, 0.0, 0.0),
        Vec4::new(0.0, -0.5 * height, 0.0, 0.0),
        Vec4::Z,
        Vec4::new(
            viewport.x as f32 + 0.5 * width + jitter.x,
            viewport.y as f32 + 0.5 * height + jitter.y,
            0.0,
            1.0,
        ),
    )
}

/// Where a view's camera stood in the previous frame, unjittered.
#[derive(Clone, Copy)]
struct PreviousCamera {
    relative_view_proj: Mat4,
    eye: Vec3,
}

/// One primary view's camera, by its composition camera and layer.
type ViewKey = (String, ViewLayer);

/// The motion target at render resolution, at the world's samples, and its
/// single-sample resolve when those are more than one; the guide targets
/// likewise, when the frame asks for them.
struct MotionTarget {
    size: (u32, u32),
    samples: u32,
    attachment: wgpu::TextureView,
    resolve: Option<wgpu::TextureView>,
    guides: Option<[Attached; 3]>,
}

/// A render target at the world's samples and its single-sample resolve
/// when those are more than one.
#[derive(Clone)]
pub(crate) struct Attached {
    pub attachment: wgpu::TextureView,
    pub resolve: Option<wgpu::TextureView>,
}

impl Attached {
    fn new(
        gpu: &Gpu,
        (width, height): (u32, u32),
        samples: u32,
        format: wgpu::TextureFormat,
        label: &str,
    ) -> Self {
        let texture = |samples| {
            gpu.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: crate::target::extent(width, height),
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        Self {
            attachment: texture(samples),
            resolve: (samples > 1).then(|| texture(1)),
        }
    }

    /// The single-sample view: the resolve, or the attachment itself.
    pub fn resolved(&self) -> &wgpu::TextureView {
        self.resolve.as_ref().unwrap_or(&self.attachment)
    }

    fn color_attachment(
        &self,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> wgpu::RenderPassColorAttachment<'_> {
        wgpu::RenderPassColorAttachment {
            view: &self.attachment,
            depth_slice: None,
            resolve_target: self.resolve.as_ref(),
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        }
    }
}

impl MotionTarget {
    fn new(gpu: &Gpu, size: (u32, u32), samples: u32, guides: bool) -> Self {
        let motion = Attached::new(gpu, size, samples, MOTION_FORMAT, "render-wgpu motion");
        Self {
            size,
            samples,
            attachment: motion.attachment,
            resolve: motion.resolve,
            guides: guides.then(|| {
                GUIDE_FORMATS
                    .map(|format| Attached::new(gpu, size, samples, format, "render-wgpu guide"))
            }),
        }
    }
}

/// What a view pass writes of the motion target (`ViewPass::motion`).
#[derive(Clone)]
pub(crate) struct MotionPass {
    pub attachment: wgpu::TextureView,
    pub resolve: Option<wgpu::TextureView>,
    /// The guide targets, while the frame draws them.
    pub guides: Option<[Attached; 3]>,
    /// The world pass clears it; the viewmodel's adds to it.
    pub clear: bool,
    /// The view's `Motion` uniform (`motion.wgsl`).
    pub uniform: [f32; UNIFORM_FLOATS],
}

impl MotionPass {
    /// What the view's `Motion` uniform holds, for motion computed off the
    /// draw (splats, `splats.rs`): the previous projection of a point's
    /// offset from the previous camera, clip space to this frame's jittered
    /// target pixels, and the previous camera.
    pub fn previous_projection(&self) -> (Mat4, Mat4, Vec3) {
        let matrix = |at: usize| Mat4::from_cols_slice(&self.uniform[at..at + 16]);
        let eye = &self.uniform[32..35];
        (matrix(0), matrix(16), Vec3::new(eye[0], eye[1], eye[2]))
    }

    /// The pass's colour attachment, after its HDR colour.
    pub fn attachment(&self, whole: bool) -> wgpu::RenderPassColorAttachment<'_> {
        wgpu::RenderPassColorAttachment {
            view: &self.attachment,
            depth_slice: None,
            resolve_target: self.resolve.as_ref(),
            ops: wgpu::Operations {
                load: if self.clear && whole {
                    wgpu::LoadOp::Clear(wgpu::Color {
                        r: NO_MOTION,
                        g: NO_MOTION,
                        b: 0.0,
                        a: 0.0,
                    })
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            },
        }
    }

    /// The same attachment kept: a later pass of the same view.
    pub fn kept(&self) -> wgpu::RenderPassColorAttachment<'_> {
        wgpu::RenderPassColorAttachment {
            view: &self.attachment,
            depth_slice: None,
            resolve_target: self.resolve.as_ref(),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        }
    }

    /// The guide targets' attachments after the motion's, cleared as it is
    /// (`attachment`), or kept with `whole` false; none without guides.
    pub fn guide_attachments(
        &self,
        whole: bool,
    ) -> [Option<wgpu::RenderPassColorAttachment<'_>>; 3] {
        let load = if self.clear && whole {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        match &self.guides {
            Some(guides) => guides
                .each_ref()
                .map(|guide| Some(guide.color_attachment(load))),
            None => [None, None, None],
        }
    }

    /// The motion as a pass reads it, single-sample.
    pub fn resolved(&self) -> &wgpu::TextureView {
        self.resolve.as_ref().unwrap_or(&self.attachment)
    }

    /// The guide targets as a pass reads them, when drawn.
    pub fn guides(&self) -> Option<[&wgpu::TextureView; 3]> {
        self.guides
            .as_ref()
            .map(|guides| guides.each_ref().map(Attached::resolved))
    }

    /// The colour attachments it adds after the HDR colour.
    pub fn attached(&self) -> usize {
        1 + if self.guides.is_some() { 3 } else { 0 }
    }
}

/// What a primary frame drew for a temporal stage (`FrameStats::motion`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MotionFrame {
    /// The previous frame's picture no longer matches this one: a camera
    /// cut, the world was replaced, the render resolution or the settings
    /// changed, or it is the first frame with motion.
    pub history_reset: bool,
    /// The jitter's phase, while a temporal stage jitters the projection;
    /// its offset is `halton(phase + 1, 2) - 0.5, halton(phase + 1, 3) -
    /// 0.5` render pixels, x right and y down.
    pub jitter_phase: Option<u32>,
}

/// What the upscale stage reads of a frame's motion (`Upscale::run`).
pub(crate) struct TemporalInputs<'a> {
    /// The motion target, single-sample.
    pub motion: &'a wgpu::TextureView,
    /// The guide targets, single-sample, while the frame draws them.
    pub guides: Option<[&'a wgpu::TextureView; 3]>,
    /// The frame's jitter, render pixels.
    pub jitter: Vec2,
    pub history_reset: bool,
}

/// What draws the motion this primary frame.
pub(crate) struct FrameMotion {
    target: MotionPass,
    /// The jitter in render pixels, while a temporal stage jitters, and
    /// its phase.
    pub jitter: Option<Vec2>,
    pub phase: Option<u32>,
}

/// Each part's previous model matrix (`motion.wgsl` `previous_models`).
struct PreviousModels {
    /// Each part's model as the last frame with motion drew it.
    drawn: Vec<[f32; MODEL_FLOATS]>,
    /// What the GPU reads: the frame before's, for parts that moved.
    rows: Vec<[f32; MODEL_FLOATS]>,
    /// Parts moved or made since the last frame with motion.
    moved: PartSet,
    created: PartSet,
    /// Parts made since in place of others (`Temporal::carry`): the model
    /// the part each replaces was last drawn with.
    carried: IdMap<PartId, [f32; MODEL_FLOATS]>,
    /// Parts that moved in the last frame with motion: their previous row
    /// catches up with them in the next.
    settling: Vec<PartId>,
    buffer: wgpu::Buffer,
}

impl PreviousModels {
    /// Every part's previous model as its current: no part has moved.
    fn new(gpu: &Gpu, parts: &Parts) -> Self {
        let count = parts.meta.len();
        let drawn: Vec<[f32; MODEL_FLOATS]> = (0..count).map(|id| model(parts, id)).collect();
        let buffer = models_buffer(gpu, count);
        if !drawn.is_empty() {
            gpu.queue
                .write_buffer(&buffer, 0, bytemuck::cast_slice(&drawn));
        }
        Self {
            rows: drawn.clone(),
            drawn,
            moved: PartSet::default(),
            created: PartSet::default(),
            carried: IdMap::default(),
            settling: Vec::new(),
            buffer,
        }
    }

    /// The model a part, or the one it was made in place of, was drawn with in
    /// the last frame with motion; none when neither was.
    fn last_drawn(&self, id: PartId) -> Option<[f32; MODEL_FLOATS]> {
        match self.carried.get(&id) {
            Some(carried) => Some(*carried),
            None if self.created.contains(&id) => None,
            None => self.drawn.get(id as usize).copied(),
        }
    }

    /// Bring the rows to this frame: a part that moved since the last frame
    /// takes the model it was drawn with there, and one that moved there
    /// but not since takes its current. Returns whether the buffer was
    /// replaced (the frame binds it).
    fn advance(&mut self, gpu: &Gpu, parts: &Parts) -> bool {
        let count = parts.meta.len();
        let zero = [0.0; MODEL_FLOATS];
        self.drawn.resize(count, zero);
        self.rows.resize(count, zero);
        let mut dirty: Vec<PartId> = Vec::new();
        for id in std::mem::take(&mut self.created).iter() {
            if (id as usize) < count {
                self.drawn[id as usize] = self
                    .carried
                    .remove(&id)
                    .unwrap_or_else(|| model(parts, id as usize));
            }
        }
        self.carried.clear();
        // A part moving every frame is in both: it steps once.
        let moved = std::mem::take(&mut self.moved);
        let settling = std::mem::take(&mut self.settling);
        let settled = settling.iter().copied().filter(|id| !moved.contains(id));
        for id in moved.iter().chain(settled) {
            let index = id as usize;
            if index >= count {
                continue;
            }
            self.rows[index] = self.drawn[index];
            self.drawn[index] = model(parts, index);
            dirty.push(id);
        }
        self.settling = moved.iter().collect();
        let grown = (count * MODEL_FLOATS * 4) as u64 > self.buffer.size();
        if grown {
            self.buffer = models_buffer(gpu, count.next_power_of_two());
            gpu.queue
                .write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.rows));
            return true;
        }
        dirty.sort_unstable();
        dirty.dedup();
        // Neighbours go together.
        for run in dirty.chunk_by(|id, next| id + 1 == *next) {
            let (first, last) = (run[0], run[run.len() - 1]);
            gpu.queue.write_buffer(
                &self.buffer,
                u64::from(first) * (MODEL_FLOATS * 4) as u64,
                bytemuck::cast_slice(&self.rows[first as usize..=last as usize]),
            );
        }
        false
    }
}

/// A part's model matrix in its GPU row, and in its last row, which every
/// model leaves 0, 0, 0, 1, how a morphing part stands: its focus and its
/// corner floors (`rusty::motion::previous_morph`).
fn model(parts: &Parts, id: usize) -> [f32; MODEL_FLOATS] {
    let start = id * PART_ROW_FLOATS;
    let mut model = [0.0; MODEL_FLOATS];
    if let Some(row) = parts.gpu.get(start..start + MODEL_FLOATS) {
        model.copy_from_slice(row);
    }
    let morphs = parts
        .state
        .get(id)
        .is_some_and(|state| state.class.features.contains(Features::MORPH));
    if morphs {
        let row = &parts.gpu[start..start + PART_ROW_FLOATS];
        for (column, value) in [row[38], row[39], row[40], row[41]].into_iter().enumerate() {
            model[column * 4 + 3] = value;
        }
    }
    model
}

fn models_buffer(gpu: &Gpu, count: usize) -> wgpu::Buffer {
    crate::frame::storage_buffer(
        &gpu.device,
        "render-wgpu previous models",
        (count.max(1) * MODEL_FLOATS * 4) as u64,
    )
}

/// The renderer's temporal state: the motion uniform and previous models
/// the frame bind group binds, and what the last frame with motion drew.
pub(crate) struct Temporal {
    /// `rusty::motion` binding 15, written by each pass that draws motion.
    uniform: wgpu::Buffer,
    /// Binding 16 while no frame draws motion: one row nothing reads.
    placeholder: wgpu::Buffer,
    previous: Option<PreviousModels>,
    target: Option<MotionTarget>,
    /// The cameras of the last frame with motion, and this frame's so far.
    cameras: HashMap<ViewKey, PreviousCamera>,
    drawn: HashMap<ViewKey, PreviousCamera>,
    /// The last frame with motion: its presentation time, render
    /// resolution, options and observer.
    last: Option<(f64, FrameResolution, RendererOptions, bool)>,
    /// Frames drawn with a temporal stage: the jitter's place.
    jittered_frames: u32,
    /// Frames drawn with motion: what a skinned mesh's pose was last
    /// written after (`animated.rs`).
    motion_frames: u64,
    /// This frame's history no longer holds.
    reset: bool,
    /// The frame's presentation time, and the previous frame's.
    time: f64,
    previous_time: f64,
    frame: Option<FrameMotion>,
    shown: Option<MotionFrame>,
}

impl Temporal {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            uniform: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu motion"),
                size: (UNIFORM_FLOATS * 4) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            placeholder: models_buffer(gpu, 1),
            previous: None,
            target: None,
            cameras: HashMap::new(),
            drawn: HashMap::new(),
            last: None,
            jittered_frames: 0,
            motion_frames: 0,
            reset: false,
            time: 0.0,
            previous_time: 0.0,
            frame: None,
            shown: None,
        }
    }

    /// Bindings 15 and 16 of the frame bind group.
    pub fn uniform(&self) -> &wgpu::Buffer {
        &self.uniform
    }

    pub fn previous_models(&self) -> &wgpu::Buffer {
        self.previous
            .as_ref()
            .map_or(&self.placeholder, |previous| &previous.buffer)
    }

    /// Whether frames draw motion, so what they drew is kept for the next:
    /// from the first frame with motion until one without.
    pub fn keeps_history(&self) -> bool {
        self.previous.is_some()
    }

    /// The frames with motion drawn so far.
    pub fn motion_frames(&self) -> u64 {
        self.motion_frames
    }

    /// Note the parts moved and made since `prepare` last ran, while frames
    /// draw motion.
    pub fn note_parts(&mut self, moved: &PartSet, created: &[PartId]) {
        if let Some(previous) = &mut self.previous {
            previous.moved.extend(moved.iter());
            previous.created.extend(created.iter().copied());
        }
    }

    /// Parts `to` were made in place of `from`, one for one: each takes the
    /// model its counterpart was last drawn with as its previous one, so a
    /// node whose parts are made again keeps its motion. Before the parts
    /// are noted (`note_parts`).
    pub fn carry(&mut self, from: &[PartId], to: &[PartId]) {
        let Some(previous) = &mut self.previous else {
            return;
        };
        if from.len() != to.len() {
            return;
        }
        let drawn: Vec<_> = from.iter().map(|&id| previous.last_drawn(id)).collect();
        for (id, drawn) in to.iter().zip(drawn) {
            if let Some(drawn) = drawn {
                previous.carried.insert(*id, drawn);
            }
        }
    }

    /// The model `part` was drawn with in the last frame with motion.
    pub fn last_drawn(&self, part: PartId) -> Option<Mat4> {
        let previous = self.previous.as_ref()?;
        Some(Mat4::from_cols_array(&previous.last_drawn(part)?))
    }

    /// `part` takes the place of one drawn with `model` in the last frame with
    /// motion (`carry`).
    pub fn carry_model(&mut self, part: PartId, model: Mat4) {
        if let Some(previous) = &mut self.previous {
            previous.carried.insert(part, model.to_cols_array());
        }
    }

    /// Begin a primary frame. With `motion`, it draws the motion target at
    /// `resolution`'s render size and `samples`, jittered with `jittering`,
    /// and the guide targets with `guides`; `cut` when a primary camera cut
    /// or the observer came or went.
    /// Returns whether the frame bind group must be made again (the
    /// previous models' buffer changed).
    #[allow(clippy::too_many_arguments, reason = "one frame's temporal facts")]
    pub fn begin_frame(
        &mut self,
        gpu: &Gpu,
        parts: &Parts,
        motion: bool,
        guides: bool,
        jittering: bool,
        resolution: FrameResolution,
        samples: u32,
        options: &RendererOptions,
        observer: bool,
        cut: bool,
        time: f64,
    ) -> bool {
        self.drawn.clear();
        self.frame = None;
        self.shown = None;
        if !motion {
            // Nothing draws motion: drop it all, and the history with it.
            let rebind = self.previous.take().is_some();
            self.target = None;
            self.cameras.clear();
            self.last = None;
            return rebind;
        }
        let mut rebind = false;
        match &mut self.previous {
            Some(previous) => rebind |= previous.advance(gpu, parts),
            None => {
                self.previous = Some(PreviousModels::new(gpu, parts));
                rebind = true;
            }
        }
        let render = resolution.render;
        if self.target.as_ref().is_none_or(|target| {
            target.size != render || target.samples != samples || target.guides.is_some() != guides
        }) {
            self.target = Some(MotionTarget::new(gpu, render, samples, guides));
        }
        self.reset = cut
            || self
                .last
                .is_none_or(|(_, last_resolution, last_options, last_observer)| {
                    last_resolution != resolution
                        || last_options != *options
                        || last_observer != observer
                });
        self.previous_time = self.last.map_or(time, |(last_time, ..)| last_time);
        self.time = time;
        if self.reset {
            self.cameras.clear();
        }
        self.last = Some((time, resolution, *options, observer));
        let phase = jittering.then(|| {
            let phases = jitter_phases(options.settings.render_scale);
            let phase = self.jittered_frames % phases;
            self.jittered_frames = self.jittered_frames.wrapping_add(1);
            phase
        });
        let target = self.target.as_ref().expect("made above");
        self.frame = Some(FrameMotion {
            target: MotionPass {
                attachment: target.attachment.clone(),
                resolve: target.resolve.clone(),
                guides: target.guides.clone(),
                clear: true,
                uniform: [0.0; UNIFORM_FLOATS],
            },
            jitter: phase.map(jitter),
            phase,
        });
        self.shown = Some(MotionFrame {
            history_reset: self.reset,
            jitter_phase: phase,
        });
        rebind
    }

    /// Begin a reading beside the output's frames (`PrimaryDraw::Reading`):
    /// it draws no motion, and what the output's last frame drew stays the
    /// next one's previous frame.
    pub fn begin_reading(&mut self) {
        self.frame = None;
        self.shown = None;
    }

    /// The frame's motion, while it draws motion.
    pub fn frame(&self) -> Option<&FrameMotion> {
        self.frame.as_ref()
    }

    /// The motion pass of one primary view's `layer`, drawn by `camera`
    /// (unjittered) in `viewport`, keyed by its composition camera: its
    /// uniform takes that camera's previous projection, or this one's when
    /// it has none (and the history resets).
    pub fn view_pass(
        &mut self,
        camera_id: &str,
        layer: ViewLayer,
        camera: &CameraMatrices,
        viewport: PixelRect,
    ) -> Option<MotionPass> {
        let frame = self.frame.as_ref()?;
        let key = (camera_id.to_owned(), layer);
        let now = PreviousCamera {
            relative_view_proj: camera.relative_view_proj(),
            eye: camera.eye,
        };
        let previous = match self.cameras.get(&key) {
            Some(previous) => *previous,
            None => {
                self.reset = true;
                now
            }
        };
        self.drawn.insert(key, now);
        let mut pass = frame.target.clone();
        pass.clear = layer == ViewLayer::World;
        let mut uniform = Vec::with_capacity(UNIFORM_FLOATS);
        uniform.extend_from_slice(&previous.relative_view_proj.to_cols_array());
        uniform.extend_from_slice(
            &to_pixels(viewport, frame.jitter.unwrap_or(Vec2::ZERO)).to_cols_array(),
        );
        uniform.extend_from_slice(&[
            previous.eye.x,
            previous.eye.y,
            previous.eye.z,
            self.previous_time as f32,
        ]);
        pass.uniform.copy_from_slice(&uniform);
        Some(pass)
    }

    /// The frame's motion target while it is single-sample, as a temporal
    /// stage draws it, for a pass into the picture that marks the reactive
    /// mask (labels, `labels.rs`).
    pub fn single_sample_target(&self) -> Option<&wgpu::TextureView> {
        let frame = self.frame.as_ref()?;
        frame
            .target
            .resolve
            .is_none()
            .then_some(&frame.target.attachment)
    }

    /// Write a view pass's motion uniform, before it is encoded.
    pub fn write(&self, gpu: &Gpu, pass: &MotionPass) {
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::cast_slice(&pass.uniform));
    }

    /// End a primary frame: its cameras are the next frame's previous ones.
    /// Returns what the frame drew, while it drew motion.
    pub fn end_frame(&mut self) -> Option<MotionFrame> {
        self.frame.as_ref()?;
        self.motion_frames += 1;
        self.cameras = std::mem::take(&mut self.drawn);
        if let Some(shown) = &mut self.shown {
            shown.history_reset |= self.reset;
        }
        self.shown
    }

    /// The single-sample motion target the last frame drew, with its
    /// jitter and reset, for the upscale stage and the inspection.
    pub fn inputs(&self) -> Option<TemporalInputs<'_>> {
        let target = self.target.as_ref()?;
        let frame = self.frame.as_ref()?;
        Some(TemporalInputs {
            motion: target.resolve.as_ref().unwrap_or(&target.attachment),
            guides: target
                .guides
                .as_ref()
                .map(|guides| guides.each_ref().map(Attached::resolved)),
            jitter: frame.jitter.unwrap_or(Vec2::ZERO),
            history_reset: self.shown.is_some_and(|shown| shown.history_reset) || self.reset,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_model::RendererSettingsDescriptor;

    #[test]
    fn the_jitter_stays_within_half_a_pixel_and_covers_the_pixel() {
        let points: Vec<Vec2> = (0..jitter_phases(1.0)).map(jitter).collect();
        assert_eq!(points.len(), 8);
        for point in &points {
            assert!(point.abs().max_element() < 0.5, "{point}");
        }
        // Halton(2, 3) from 1: 1/2 - 1/2, 1/3 - 1/2.
        assert!((points[0] - Vec2::new(0.0, -1.0 / 6.0)).length() < 1e-6);
        // Every quadrant of the pixel is visited.
        for (x, y) in [(false, false), (false, true), (true, false), (true, true)] {
            assert!(points.iter().any(|p| (p.x > 0.0) == x && (p.y > 0.0) == y));
        }
        // A lower render scale takes more phases.
        assert_eq!(jitter_phases(0.5), 32);
        assert_eq!(jitter_phases(0.75), 14);
    }

    /// The frames' temporal state, without a scene: phases in order, each
    /// view's previous camera, and the resets.
    #[test]
    fn frames_jitter_through_their_phases_and_reset_when_their_history_breaks() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let parts = Parts::default();
        let mut temporal = Temporal::new(&gpu);
        let options = RendererOptions::default();
        let resolution = FrameResolution::scaled((320, 180), 1.0);
        let viewport = PixelRect::whole(320, 180);
        let projection = render_host_contracts::RendererCameraProjection::Perspective {
            fov_y_degrees: 60.0,
            near: 0.1,
            far: 100.0,
        };
        let at = |x: f32| {
            crate::camera::camera_matrices(
                crate::camera::CameraPose {
                    position: Vec3::new(x, 1.0, 0.0),
                    orientation: glam::Quat::IDENTITY,
                },
                &projection,
                viewport.aspect(),
            )
        };
        let frame = |temporal: &mut Temporal, options: &RendererOptions, x: f32, cut: bool| {
            temporal.begin_frame(
                &gpu, &parts, true, false, true, resolution, 1, options, false, cut, 0.0,
            );
            let pass = temporal
                .view_pass("eye", ViewLayer::World, &at(x), viewport)
                .expect("the frame draws motion");
            (temporal.end_frame().expect("a frame with motion"), pass)
        };
        let mut phases = Vec::new();
        for index in 0..10 {
            let (shown, pass) = frame(&mut temporal, &options, index as f32, false);
            assert_eq!(shown.history_reset, index == 0, "frame {index}");
            let phase = shown.jitter_phase.expect("a temporal stage jitters");
            phases.push(phase);
            // The uniform carries this frame's jitter to pixels, and the
            // previous frame's camera (this one's on the first).
            let jitter = jitter(phase);
            assert_eq!(pass.uniform[28], 160.0 + jitter.x);
            assert_eq!(pass.uniform[29], 90.0 + jitter.y);
            assert_eq!(pass.uniform[32], (index.max(1) - 1) as f32);
        }
        assert_eq!(phases, [0, 1, 2, 3, 4, 5, 6, 7, 0, 1]);
        assert!(
            frame(&mut temporal, &options, 0.0, true).0.history_reset,
            "a cut"
        );
        let scaled = RendererOptions {
            settings: RendererSettingsDescriptor {
                render_scale: 0.5,
                ..options.settings
            },
            ..options
        };
        assert!(
            frame(&mut temporal, &scaled, 0.0, false).0.history_reset,
            "a setting"
        );
        assert!(!frame(&mut temporal, &scaled, 0.0, false).0.history_reset);
        // Another camera has no history of its own.
        temporal.begin_frame(
            &gpu, &parts, true, false, true, resolution, 1, &scaled, false, false, 0.0,
        );
        temporal.view_pass("other", ViewLayer::World, &at(0.0), viewport);
        assert!(temporal.end_frame().unwrap().history_reset, "a new camera");
        // A frame without motion draws none and drops the history.
        temporal.begin_frame(
            &gpu, &parts, false, false, false, resolution, 1, &scaled, false, false, 0.0,
        );
        assert!(temporal
            .view_pass("other", ViewLayer::World, &at(0.0), viewport)
            .is_none());
        assert_eq!(temporal.end_frame(), None);
        assert!(frame(&mut temporal, &scaled, 0.0, false).0.history_reset);
    }

    /// Overlay lines keep the unjittered camera while a temporal stage
    /// jitters the world under them. No upscale method is temporal yet, so
    /// the frames begin their jitter here as `draw_primary` will for one.
    #[test]
    fn overlay_lines_hold_still_while_the_world_jitters() {
        use render_host_contracts::{
            RendererCameraPose, RendererCompositionCamera, RendererCompositionView,
            RendererViewComposition, RendererViewTarget, RendererViewport,
        };
        use render_model::*;

        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = crate::Renderer::new(&gpu, RendererOptions::default());
        let mut world = render_presentation::PresentationWorld::default();
        let magenta = [1.0, 0.0, 1.0, 1.0];
        let delta = world
            .apply(RenderFrameDiff {
                ops: vec![
                    RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
                        color: [0.0, 0.0, 0.0, 1.0],
                    }),
                    RenderDiff::Create {
                        handle: RenderHandle::new(1),
                        parent: None,
                        node: RenderNode {
                            transform: Transform {
                                translation: [0.4, 0.0, -3.0],
                                rotation: [0.0, 0.38, 0.0, 0.925],
                                scale: [1.0; 3],
                            },
                            ..RenderNode::new(Geometry::Cube)
                        },
                    },
                    RenderDiff::SetOverlaySet {
                        name: "guide".to_owned(),
                        set: OverlaySetDescriptor {
                            items: vec![OverlayItem {
                                shape: OverlayShape::Segment {
                                    from: [-1.2, -0.7, -3.0],
                                    to: [-0.2, 0.7, -3.0],
                                },
                                space: OverlaySpace::World,
                                color: magenta,
                                on_top: true,
                            }],
                            pairs: Vec::new(),
                        },
                    },
                ],
            })
            .expect("the world admits the scene");
        assert!(renderer.apply(&delta, &crate::NoResources).is_empty());
        renderer.set_overlay_shown(crate::OverlayShown {
            all_sets: true,
            ..crate::OverlayShown::default()
        });
        renderer.set_view_composition(
            &RendererViewComposition {
                cameras: vec![RendererCompositionCamera {
                    id: "eye".to_owned(),
                    pose: RendererCameraPose {
                        position: [0.0; 3],
                        pitch_degrees: 0.0,
                        yaw_degrees: 0.0,
                    },
                    basis: None,
                    projection: render_host_contracts::RendererCameraProjection::Perspective {
                        fov_y_degrees: 60.0,
                        near: 0.1,
                        far: 100.0,
                    },
                    motion: None,
                    viewmodel_fov_y_degrees: 0.0,
                }],
                targets: Vec::new(),
                views: vec![RendererCompositionView {
                    id: "main".to_owned(),
                    camera_id: "eye".to_owned(),
                    target: RendererViewTarget::Primary,
                    viewport: RendererViewport {
                        x: 0.0,
                        y: 0.0,
                        width: 1.0,
                        height: 1.0,
                    },
                    order: 0,
                    viewport_anchor: None,
                }],
                presentations: Vec::new(),
            },
            0.0,
        );
        let target = crate::OffscreenTarget::new(&gpu, 160, 90, 1);
        let resolution = FrameResolution::scaled(target.size(), 1.0);
        let frames: Vec<(Option<u32>, Vec<u8>)> = (0..4)
            .map(|_| {
                renderer.prepare();
                let options = renderer.options;
                if renderer.temporal.begin_frame(
                    &gpu,
                    &renderer.tables.parts,
                    true,
                    false,
                    true,
                    resolution,
                    1,
                    &options,
                    false,
                    false,
                    0.0,
                ) {
                    renderer.rebind_frame();
                }
                renderer.render_composition(target.view(), 0.0);
                let phase = renderer
                    .temporal
                    .end_frame()
                    .and_then(|frame| frame.jitter_phase);
                (phase, target.read_rgba(&gpu))
            })
            .collect();
        assert_eq!(
            frames.iter().map(|(phase, _)| *phase).collect::<Vec<_>>(),
            [Some(0), Some(1), Some(2), Some(3)]
        );
        let line = |rgba: &[u8], index: usize| {
            let pixel = &rgba[index * 4..index * 4 + 4];
            pixel[0] > 200 && pixel[1] < 60 && pixel[2] > 200
        };
        let first = &frames[0].1;
        let drawn: Vec<usize> = (0..first.len() / 4)
            .filter(|index| line(first, *index))
            .collect();
        assert!(drawn.len() > 20, "the line draws: {} pixels", drawn.len());
        for (phase, rgba) in &frames[1..] {
            let moved = (0..rgba.len() / 4)
                .filter(|index| line(rgba, *index) != line(first, *index))
                .count();
            assert_eq!(moved, 0, "phase {phase:?}: the line moved");
            assert_ne!(rgba, first, "phase {phase:?}: the world jitters");
        }
    }

    #[test]
    fn a_jittered_projection_moves_every_point_by_the_jitter_and_to_pixels_undoes_it() {
        let projection = crate::depth::perspective(1.0, 1.5, 0.1, 100.0);
        let size = Vec2::new(300.0, 200.0);
        let viewport = PixelRect {
            x: 20,
            y: 10,
            width: 300,
            height: 200,
        };
        let jitter = Vec2::new(0.25, -0.375);
        let shifted = jittered(projection, jitter, size);
        let pixels = |matrix: Mat4, offset: Vec2| {
            let point = Vec4::new(0.7, -0.4, -6.0, 1.0);
            let clip = to_pixels(viewport, offset) * matrix * point;
            Vec2::new(clip.x, clip.y) / clip.w
        };
        // The jittered projection draws the point `jitter` pixels over...
        let moved = pixels(shifted, Vec2::ZERO) - pixels(projection, Vec2::ZERO);
        assert!((moved - jitter).length() < 1e-3, "{moved}");
        // ...where the unjittered projection carried by the jitter puts it,
        // so a still point has no motion.
        let still = pixels(shifted, Vec2::ZERO) - pixels(projection, jitter);
        assert!(still.length() < 1e-3, "{still}");
        // NDC (0, 0) is the viewport's centre, y down.
        let centre = to_pixels(viewport, Vec2::ZERO) * Vec4::new(0.0, 0.0, 0.5, 1.0);
        assert_eq!(Vec2::new(centre.x, centre.y), Vec2::new(170.0, 110.0));
        let top = to_pixels(viewport, Vec2::ZERO) * Vec4::new(0.0, 1.0, 0.5, 1.0);
        assert_eq!(top.y, 10.0);
    }
}
