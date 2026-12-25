//! Gaussian splats: animated-mesh primitives drawn as Gaussians
//! (`docs/splat-characters.md`, `splats.wgsl`).
//!
//! **Resources.** A GLB's splat primitive (`glb::GlbSplats`) is uploaded once
//! per asset as a [`SplatSet`]: 32 bytes per Gaussian (centre, display colour
//! and opacity, rotation, standard deviations) in a storage buffer every
//! instance of the asset reads.
//!
//! **Runs.** A view's splat instances take their places among the blended
//! draws by the squared distance of their bounds' centre, as blended parts
//! do (`frame.rs` `draw_blended`). Instances that follow each other there are
//! one run. Each run's Gaussians are projected for the view and sorted back
//! to front together on the GPU, every frame (`cs_project`, the radix sort),
//! so overlapping instances interleave Gaussian by Gaussian.
//!
//! **Layers.** A run is drawn into a layer of its own, an RGBA16F image the
//! size of the view's target, tested against the world's opaque depth and
//! writing none. Splat colours are display-referred and were trained by
//! blending those values, so the layer blends them as they are: blended in
//! linear light, as the HDR target would, a figure comes out lighter. The
//! layer is composited into the HDR target at the run's place among the
//! blended draws, decoded to linear light there.
//!
//! **Depth and motion.** The same draw keeps, in the layer's surface
//! target, the depth and motion of what it drew, blended as the colour is:
//! each Gaussian's depth and centre's motion weighted by its share of the
//! pixel, its centre placed where it stood by the set's previous model and
//! palette (kept by instance and set from the last frame that drew
//! motion). Where the layer covers at least half a pixel, a second
//! composite draw writes those into the view's depth and the motion target
//! where there is one: the analytic fog takes a figure at its own distance
//! (the volumetric fog does in the composite, by the layer's depth), what
//! draws after it meets it, and a temporal stage follows it. The colour
//! composite marks the reactive mask under the rest of the layer. Writing
//! the surface target costs about as much as the layer's colour, so a run
//! keeps it only when something after it reads the view's depth or motion
//! (`frame/view.rs` says what does); otherwise the run leaves the depth as the
//! opaque world left it.
//!
//! **Pixel grid.** An instance on a pixel grid (`SplatAppearance`) draws in
//! a run of its own, its layer untested against the world so a block an
//! occluder crosses keeps the figure's coverage. Gridded runs whose blocks
//! stand a pixel apart share a layer, its projection, sort and draw
//! (`pages`): a figure draws within a pixel of its blocks, and each run's
//! sort keys span its own depths, so every block reads what it would read
//! in a layer alone, while the layer is cleared and resolved once for all
//! of them. Its composite is one draw
//! over the blocks its bounds project to (`splats.wgsl` `grid_block`): each
//! block the layer's coverage-weighted average in display space, snapped
//! to its palette, at the layer's depth there, tested pixel by pixel
//! against the world's. A hybrid figure's base mesh (`glb::GlbPrimitive::base`)
//! is drawn into the same layer first, writing a depth of the layer's own
//! that its Gaussians are tested against, as the world's depth tests them
//! smooth (`splat_base.wgsl`): its blocks average mesh and Gaussians alike,
//! and it casts through the splat casters' pass.
//!
//! **See-through.** A see-through instance (`SplatAppearance::transparency`)
//! draws in runs of instances at its opacity. Its layer is drawn as an
//! opaque one's, its base meshes first, over a copy of the view's depth
//! when it is smooth. Its composite scales the layer by the opacity
//! (`splat_layer.wgsl` `layer_opacity`), writes no depth or motion, and
//! marks the reactive mask; a grid's blocks blend instead of covering.
//!
//! **Lighting.** A lit instance (`SplatAppearance::lighting`) draws in runs
//! of lit instances. Its projection turns each Gaussian's normal (the
//! asset's `_NORMAL`, or its shortest axis pointing away from the centre of
//! its joint's Gaussians, `normal_words`) to view space, and its layer keeps
//! that normal's xy beside the depth, blended as the colour is: in the
//! surface target, or under motion in a target of its own. Its composite
//! (`splat_light.wgsl`) lights the blended colour per pixel with the
//! world's `standard_radiance` at the blended depth and normal; a pixel
//! grid's block is averaged, lit once, then snapped.
//!
//! **Casting.** An instance whose appearance casts (`SplatShadowCaster`)
//! is listed for each shadow layer that sees it (`prepare_casters`). As its
//! Gaussians, `cs_project` re-projects them with the layer's light into the
//! run buffers before the layer's pass (`project_casters`), and the pass
//! draws them unsorted, each cut where its alpha falls under 0.3
//! (`splat_caster.wgsl`). As ellipsoids, a unit sphere per joint stands
//! around the Gaussians that joint carries most, posed with it.
//!
//! **Cost.** Projecting and sorting run on the GPU for every view each frame
//! with a splat run; nothing is copied to or from the CPU per frame. The
//! readout counts the frame's runs, instances and Gaussians, and the
//! `splats` pass timer covers the projection, the sort and the layers of the
//! frame's first view with a run.

use std::collections::HashMap;

use glam::{DMat4, Mat4, Vec3};

use crate::glb::GlbSplats;
use crate::motion::MotionWrite;
use crate::readback::CounterReadback;
use crate::resources::DecodedImage;
use crate::tables::Aabb;
use crate::target::{ColorTarget, DEPTH_FORMAT};
use crate::timing::PassTimer;
use crate::Gpu;

/// Bytes of one resident Gaussian (`splats.wgsl` `Gaussian`).
const GAUSSIAN_BYTES: u64 = 32;
/// Bytes of one splat's streams (`splat_common.wgsl` `streams`): its skin
/// (four joints and four weights, a byte each) and its surface.
const STREAM_BYTES: u64 = 16;
/// The most joints a skinned set's Gaussians index: a joint is one byte.
pub(crate) const MAX_SKIN_JOINTS: usize = 256;
/// Bytes of one projected Gaussian (`splats.wgsl` `Projected`).
const PROJECTED_BYTES: u64 = 64;
/// The side, in target pixels, of the block a level-0 texel of the splats'
/// depth pyramid covers: a splat's box spans at least a few pixels, so the
/// test never reads a finer level, and a coarser first level is a sixteenth
/// of the pyramid to write.
const OCCLUSION_BLOCK: u32 = 4;
/// Bytes of one projected card (`splat_cards.wgsl` `ProjectedCard`).
const PROJECTED_CARD_BYTES: u64 = 96;
/// One dynamic uniform slot of the parameters buffer (`splats.wgsl`
/// `Project` within it).
const PARAMS_SLOT: u64 = 512;
const WORKGROUP: u32 = 256;
/// Keys a sort block takes (`splats.wgsl` `TILE`).
pub(crate) const TILE: u32 = 1024;
pub(crate) const DIGITS: u32 = 256;
/// Workgroup storage the sort's scatter uses: two tiles of keys and values
/// and three digit tables.
pub(crate) const SORT_SHARED_BYTES: u32 = 2 * TILE * 4 + 3 * DIGITS * 4;
/// The most Gaussians one run sorts: the digit counts are scanned by groups
/// of `TILE` whose totals one workgroup scans, so at most `TILE` groups.
pub(crate) const MAX_RUN_GAUSSIANS: u32 = TILE * TILE * TILE / DIGITS;

/// The most splats one run holds on a device whose storage bindings hold
/// `binding` bytes, each projected into `projected` bytes: the run's
/// projected buffer is bound whole, so past the binding it could not be
/// bound, and the sort's [`MAX_RUN_GAUSSIANS`].
pub(crate) fn run_room(binding: u64, projected: u64) -> u32 {
    u32::try_from(binding / projected).map_or(MAX_RUN_GAUSSIANS, |room| room.min(MAX_RUN_GAUSSIANS))
}

/// The splats a run of `room` takes of sets of `counts`, in order: each
/// set that still fits, the others left out.
fn admitted(counts: impl IntoIterator<Item = u32>, room: u32) -> u32 {
    counts.into_iter().fold(0, |total, count| {
        if u64::from(total) + u64::from(count) <= u64::from(room) {
            total + count
        } else {
            total
        }
    })
}

/// Bytes of one projected record of a run of cards (`cards`) or Gaussians.
pub(crate) fn projected_bytes(cards: bool) -> u64 {
    if cards {
        PROJECTED_CARD_BYTES
    } else {
        PROJECTED_BYTES
    }
}
/// The sort keys' digit shifts: 16-bit keys, two passes of eight bits.
const SORT_SHIFTS: [u32; 2] = [0, 8];
/// How far past a Gaussian's centre its bounds reach, in standard
/// deviations: its quad's reach, 2·sqrt(2)σ, rounded up.
const BOUNDS_SIGMAS: f32 = 3.0;
const LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// A layer's surface target (`splats.wgsl` `fs_splat`): its Gaussians'
/// depth and, while the view draws motion, their motion,
/// premultiplied and blended as the colour is. Half floats keep a depth's
/// distance to about a part in 2048.
/// A layer's run parameters (`splat_layer.wgsl` `Grid`): eight rows of
/// four words, then each palette colour's linear and sRGB values.
const GRID_HEADER_BYTES: u64 = 128;
/// A gridded page's layer is made in steps of this many pixels across and
/// down, so that it holds the page while its blocks move a little, and
/// other pages after it.
const PAGE_STEPS: (u32, u32) = (128, 64);
/// A page's layer that no page takes is kept for this many frames, while
/// such layers together have at most half the pixels of those drawn to:
/// making one can hold a frame up for many milliseconds
/// (docs/splat-characters.md).
const SPARE_FRAMES: u64 = 120;
const GRID_BYTES: u64 = GRID_HEADER_BYTES + render_model::PARTS_RIG_PALETTE_MAX as u64 * 2 * 16;
/// Bounds reaching this close to the eye's plane (clip w) draw smooth.
const GRID_NEAREST_W: f32 = 1e-4;

/// A lit run's normal target under motion (`splats.wgsl`
/// `fs_splat_lit_motion`): its Gaussians' view-space normal xy, weighted by
/// alpha.
const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// A lit run's material target (#11211 experiment): roughness and
/// metalness, weighted by alpha, and the alpha its blend takes.
const MATERIAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn surface_format(motion: bool) -> wgpu::TextureFormat {
    if motion {
        wgpu::TextureFormat::Rgba16Float
    } else {
        wgpu::TextureFormat::R16Float
    }
}

/// One splat primitive of an animated asset, resident on the GPU.
pub(crate) struct SplatSet {
    /// Its Gaussians.
    pub count: u32,
    /// The Gaussians to `BOUNDS_SIGMAS`, in the primitive's space.
    pub bounds: Aabb,
    /// For a skinned primitive (its centres in bind space), the Gaussians
    /// each skin joint moves (`animated.rs` `posed_splat_bounds`).
    pub joint_bounds: Option<Vec<JointReach>>,
    /// The ellipsoids it casts as (`SplatShadowCaster::Ellipsoids`).
    pub ellipsoids: Vec<Ellipsoid>,
    /// It has an albedo stream (`_ALBEDO`), which a lit run draws.
    pub albedo: bool,
    /// Its colour sets past the base, from set 1: where each starts in its
    /// streams, or `None` for one it draws its base colours for.
    color_sets: Vec<Option<ColorSet>>,
    /// How many of those this device's storage bindings had no room for.
    unfit_color_sets: u32,
    /// Cards rather than Gaussians: the atlas their run draws with.
    pub cards: Option<CardAtlas>,
    group: wgpu::BindGroup,
}

/// A colour set resident in its splat set's streams (`splat_common.wgsl`
/// `color_set`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ColorSet {
    /// Its first Gaussian's place in the streams, in halves of a row.
    first: u32,
    /// It, or the base set it stands on, has an albedo.
    albedo: bool,
}

/// A card asset's atlas, as its runs' draws bind it (`splat_cards.wgsl`
/// `atlas`): every set of one asset shares it.
#[derive(Clone)]
pub(crate) struct CardAtlas {
    group: wgpu::BindGroup,
    /// It has an albedo atlas.
    albedo: bool,
}

impl SplatSet {
    /// The colour sets this device has no room for, which draw the base
    /// colours, as the asset's definition reports them.
    pub fn color_set_refusal(&self) -> Option<String> {
        (self.unfit_color_sets > 0).then(|| {
            format!(
                "{} of {} colour sets exceed the device's storage binding and draw the base colours",
                self.unfit_color_sets,
                self.color_sets.len()
            )
        })
    }

    /// Where the colours an instance drawing colour set `set` draws start in
    /// the streams, 0 for the base: what tells two choices apart.
    pub fn color_set_start(&self, set: u32) -> u32 {
        self.color_set(set).first
    }

    /// What an instance drawing colour set `set` reads: the base colours
    /// (`first` 0) for set 0 and for a set it does not have.
    fn color_set(&self, set: u32) -> ColorSet {
        (set as usize)
            .checked_sub(1)
            .and_then(|set| *self.color_sets.get(set)?)
            .unwrap_or(ColorSet {
                first: 0,
                albedo: self.albedo,
            })
    }

    /// Bytes of one of its splats' projected records.
    fn projected_bytes(&self) -> u64 {
        projected_bytes(self.cards.is_some())
    }
}

/// An ellipsoid caster: the box of the centres whose heaviest joint is
/// `joint` (the whole set's when unskinned), widened by their mean reach, in
/// the set's space (bind space when skinned).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ellipsoid {
    pub joint: Option<usize>,
    pub centre: Vec3,
    pub half: Vec3,
}

/// The Gaussians one skin joint moves: under a pose every centre stands
/// within the union of these centre boxes, each moved by its joint (a
/// blend of positions lies in their hull). The palette moves the centres
/// only: the shader turns a Gaussian by the blend with its columns'
/// lengths removed, so its reach stays as it is in the instance's space.
#[derive(Clone, Copy, Debug)]
pub(crate) struct JointReach {
    /// The centres, in bind space.
    pub centres: Aabb,
    /// The farthest any of them reaches past its centre, `BOUNDS_SIGMAS`
    /// along its longest axis.
    pub reach: f32,
}

/// One set of an instance as a view draws it.
pub(crate) struct SplatDraw {
    pub set: SetRef,
    /// The set's space to the world: the instance's node for a skinned
    /// set (its palette takes bind space to the instance's), and the
    /// GLB node's place under it for a rigid one.
    pub model: Mat4,
    /// A skinned set's joint matrices in the instance's space, scale
    /// removed, after the inverse binds: rows 0 to 2 of each. Made once per
    /// pose and shared by every view (`animated.rs` `cache_splat_palettes`).
    pub palette: std::sync::Arc<[[f32; 12]]>,
    /// Linear-light colour multiplier (`SplatAppearance`).
    pub multiplier: [f32; 3],
    /// Distance-based optical-depth fade weight in [0, 1] (`SplatAppearance::fade_near`/`fade_far`).
    pub fade_weight: f32,
    /// View-space depth bias in metres pulling surface splats in front of a co-located base mesh.
    pub surface_bias: f32,
    /// Its Gaussians' occlusion, roughness and metalness come from their
    /// albedo's alpha byte (`SplatAppearance::material`).
    pub material: bool,
    /// Its instance's Gaussian group tints.
    pub groups: GroupTints,
    /// The colour set its instance draws, 0 for the base.
    pub color_set: u32,
}

/// An instance's Gaussian group tints as its sets' projection reads them
/// (`splats.wgsl` `Project.groups`, `group_tints`): the groups a byte each,
/// four to a word, their count, and each one's sRGB target and weight.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GroupTints {
    ids: [u32; 2],
    count: u32,
    tints: [[f32; 4]; render_model::SPLAT_GROUP_TINTS_MAX],
}

impl GroupTints {
    pub fn of(tints: &[render_model::SplatGroupTint]) -> Self {
        let mut out = Self::default();
        for (index, tint) in tints
            .iter()
            .take(render_model::SPLAT_GROUP_TINTS_MAX)
            .enumerate()
        {
            out.ids[index / 4] |= u32::from(tint.group) << (8 * (index % 4));
            let [r, g, b] = tint.target;
            out.tints[index] = [r, g, b, tint.weight];
            out.count += 1;
        }
        out
    }
}

/// A set of a run, resolved for drawing.
pub(crate) struct RunSet<'a> {
    pub set: &'a SplatSet,
    pub draw: &'a SplatDraw,
    /// Its instance's node and its index among the instance's sets: what
    /// its previous placing is kept by.
    pub key: (render_model::RenderHandle, usize),
}

/// What the splats drew over the last frame, summed over its views.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SplatReadout {
    /// Runs drawn: each a layer, its own projection and sort.
    pub runs: u32,
    /// Splat instances drawn.
    pub instances: u32,
    /// Gaussians projected.
    pub gaussians: u64,
    /// Cards projected.
    pub cards: u64,
    /// Of the Gaussians projected, those sorted and drawn: in the view
    /// and, with occlusion culling, not hidden behind its opaque depth.
    /// Read back from the GPU, so from a frame or two before the others.
    pub surviving_gaussians: u64,
    /// Of the cards projected, those sorted and drawn, read back as
    /// `surviving_gaussians` is.
    pub surviving_cards: u64,
    /// Splat instances, in views and shadow layers, that had no room in
    /// their run ([`run_room`]: the sort's, and the device's storage
    /// binding's), or whose run the device had no memory for, and drew
    /// nothing.
    pub refused_instances: u32,
    /// Bytes of the layers held: a smooth run's covers the target, a
    /// gridded page's only its runs' blocks, and some that pages drew into
    /// before are kept for others.
    pub layer_bytes: u64,
    /// Layers made: each up to nine textures.
    pub layers_made: u32,
    /// Why splats draw nothing on this device, if they do not.
    pub refused: Option<String>,
    /// Why figures that cast as their Gaussians cast as ellipsoids, if
    /// any did.
    pub refused_casters: Option<String>,
}

/// One instance's sets as one view draws them.
pub(crate) struct SplatInstance {
    /// Its node: the order between instances at one distance.
    pub handle: render_model::RenderHandle,
    pub sets: Vec<SplatDraw>,
    /// The sets' world bounds.
    pub bounds: Aabb,
    /// Squared distance from the eye to the bounds' centre: its place among
    /// the blended draws.
    pub depth: f32,
    /// Its pixel grid: it draws in a run of its own.
    pub grid: Option<SplatGrid>,
    /// Lit by the world's lights (`SplatAppearance::lighting`), with its
    /// light floor and diffuse wrap: it draws in runs of lit instances with
    /// both the same.
    pub light: Option<(f32, f32)>,
    /// How it casts into shadow layers, when it casts.
    pub caster: Option<render_model::SplatShadowCaster>,
    /// For cards, its asset's slot: it draws in runs of that asset's
    /// instances, which share an atlas.
    pub cards: Option<u32>,
    /// On a pixel grid or see-through, its base meshes: they draw in its
    /// layer, and cast while it casts.
    pub base: Vec<BaseMesh>,
    /// On a pixel grid or see-through, casting as `SplatShadowCaster::Core`,
    /// its cores: they cast, and draw nowhere else.
    pub cores: Vec<BaseMesh>,
    /// Whether it casts into shadow layers (`ShadowCasting`).
    pub casts: bool,
    /// How opaque its finished layer is composited, `1 - transparency`
    /// (`SplatAppearance::transparency`): it draws in runs of instances at
    /// the same opacity, below 1 its base meshes in their layer.
    pub opacity: f32,
}

/// A gridded or see-through hybrid figure's base mesh
/// (`glb::GlbPrimitive::base`): its primitive, skinned in its instance by
/// GLB node and primitive index or rigid in its asset by GLB mesh and
/// primitive index, the material it names, the figure's colour multiplier
/// and its placing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BaseMesh {
    pub skinned: bool,
    pub key: (u32, u32),
    pub material: Option<String>,
    pub multiplier: [f32; 3],
    pub model: Mat4,
}

/// A base mesh as a layer or a shadow layer draws it.
pub(crate) struct BaseDraw<'a> {
    pub mesh: &'a crate::tables::GpuMesh,
    pub model: Mat4,
    /// Linear: the material's colour and texture tint times the multiplier.
    pub color: [f32; 3],
    /// The material's colour texture, when it names one that is defined.
    pub texture: Option<(&'a wgpu::TextureView, &'a wgpu::Sampler)>,
    pub roughness: f32,
    pub metalness: f32,
    /// Its occlusion map, when it names one that is defined: the texture,
    /// its strength, and whether it packs roughness and metalness.
    pub occlusion: Option<((&'a wgpu::TextureView, &'a wgpu::Sampler), f32, bool)>,
}

/// A set by its asset's slot and its index among the asset's sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SetRef {
    pub slot: u32,
    pub set: usize,
}

/// An instance drawn on a screen-pixel grid
/// (`SplatAppearance::pixel_grid`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SplatGrid {
    /// Block side in output pixels.
    pub pixels: u32,
    pub cutoff: f32,
    /// Linear colours a block takes the nearest of, by sRGB value.
    pub palette: Vec<[f32; 3]>,
    /// The instance's origin in the world, where the grid is anchored.
    pub origin: Vec3,
}

/// A run as a view draws it.
pub(crate) struct SplatRun<'a> {
    pub sets: Vec<RunSet<'a>>,
    /// Its nearest and farthest view depth, which its sort keys span.
    pub depth_range: (f32, f32),
    /// Whether something after it reads the view's depth or motion, as
    /// everything does while the view draws motion.
    pub read_after: bool,
    /// Its one instance's pixel grid, with the instance's world bounds.
    pub grid: Option<(&'a SplatGrid, Aabb)>,
    /// Lit, with its instances' light floor and diffuse wrap.
    pub light: Option<(f32, f32)>,
    /// Its one gridded instance's base meshes, or its see-through
    /// instances'.
    pub base: Vec<BaseDraw<'a>>,
    /// How opaque its layer is composited: below 1 for see-through
    /// instances.
    pub opacity: f32,
}

/// How a run's layer is composited.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Finish {
    /// Smooth, writing the depth and motion its surface kept, if it kept
    /// them. See-through, it keeps them only for its light and writes none:
    /// its layer blends over the world at its opacity. `based` when a
    /// see-through figure's base meshes draw in its layer, over a copy of
    /// the view's depth.
    Smooth {
        surface: bool,
        lit: bool,
        based: bool,
        see_through: bool,
    },
    /// On a pixel grid: its blocks, inside the scissor rectangle
    /// (x, y, width, height in target pixels); `based` when base meshes
    /// draw in its layer. See-through, its blocks blend over the world at
    /// its opacity, writing no depth.
    Grid {
        scissor: [u32; 4],
        lit: bool,
        based: bool,
        see_through: bool,
    },
    /// On a pixel grid wholly outside the viewport: nothing.
    Off,
}

impl Finish {
    /// Whether the run's layer keeps its surface: a grid's blocks and a lit
    /// run's light take their depth from it.
    fn keeps_surface(&self) -> bool {
        match self {
            Self::Smooth { surface, lit, .. } => *surface || *lit,
            Self::Grid { .. } | Self::Off => true,
        }
    }

    fn lit(&self) -> bool {
        matches!(
            self,
            Self::Smooth { lit: true, .. } | Self::Grid { lit: true, .. }
        )
    }

    fn see_through(&self) -> bool {
        matches!(
            self,
            Self::Smooth {
                see_through: true,
                ..
            } | Self::Grid {
                see_through: true,
                ..
            }
        )
    }

    /// Whether the run's layer is tested against the world's depth. A
    /// grid's is drawn whole, as a parts rig's scratch image is, so a block
    /// an occluder crosses keeps the figure's coverage behind it; each of
    /// its pixels is tested as the block draws.
    fn tested(&self) -> bool {
        matches!(self, Self::Smooth { .. })
    }

    /// Whether the run's Gaussians are tested against a depth: the world's,
    /// or the base meshes' in its layer.
    fn depth_tested(&self) -> bool {
        matches!(self, Self::Smooth { .. } | Self::Grid { based: true, .. })
    }
}

/// A block side in target pixels, a grid anchor (a block corner) and the
/// blocks it covers (x0, y0, x1, y1, the far edges exclusive), or why there
/// are none.
#[derive(Clone, Copy, Debug, PartialEq)]
enum GridPlacement {
    Grid {
        side: u32,
        anchor: [i32; 2],
        rect: [i32; 4],
    },
    Off,
    /// The bounds reach the eye's plane: their projection is unbounded,
    /// and the figure draws smooth.
    Smooth,
}

/// A grid of blocks of `side` target pixels anchored at `origin`'s
/// projection, over the projection of `bounds` widened by a pixel, cut to
/// the viewport.
fn place_grid(
    bounds: &Aabb,
    origin: Vec3,
    view_proj: &Mat4,
    viewport: crate::frame::PixelRect,
    side: u32,
) -> GridPlacement {
    let size = glam::Vec2::new(viewport.width as f32, viewport.height as f32);
    let corner = glam::Vec2::new(viewport.x as f32, viewport.y as f32);
    let pixel = |point: Vec3| {
        let clip = *view_proj * point.extend(1.0);
        (clip.w > GRID_NEAREST_W).then(|| {
            let ndc = clip.truncate().truncate() / clip.w;
            corner + glam::Vec2::new(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * size
        })
    };
    let Some(anchor) = pixel(origin) else {
        return GridPlacement::Smooth;
    };
    let (mut low, mut high) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN));
    for index in 0..8 {
        let point = Vec3::new(
            if index & 1 == 0 {
                bounds.min.x
            } else {
                bounds.max.x
            },
            if index & 2 == 0 {
                bounds.min.y
            } else {
                bounds.max.y
            },
            if index & 4 == 0 {
                bounds.min.z
            } else {
                bounds.max.z
            },
        );
        let Some(at) = pixel(point) else {
            return GridPlacement::Smooth;
        };
        low = low.min(at);
        high = high.max(at);
    }
    let anchor = anchor.round();
    let step = side as f32;
    let snap = |value: f32, anchor: f32, round: fn(f32) -> f32| {
        anchor + round((value - anchor) / step) * step
    };
    let rect = [
        snap(low.x - 1.0, anchor.x, f32::floor).max(corner.x),
        snap(low.y - 1.0, anchor.y, f32::floor).max(corner.y),
        snap(high.x + 1.0, anchor.x, f32::ceil).min(corner.x + size.x),
        snap(high.y + 1.0, anchor.y, f32::ceil).min(corner.y + size.y),
    ];
    if rect[2] <= rect[0] || rect[3] <= rect[1] {
        return GridPlacement::Off;
    }
    GridPlacement::Grid {
        side,
        anchor: [anchor.x as i32, anchor.y as i32],
        rect: rect.map(|value| value as i32),
    }
}

/// The runs drawn together, each group into one layer, in order of their
/// first runs. A gridded run (not of cards) joins the first group of
/// gridded runs alike in lighting and base meshes whose blocks stand at
/// least a pixel clear of its own and with room in a run for its
/// Gaussians. Every other run is a group alone, and a grid wholly outside
/// the viewport draws in none.
///
/// A figure draws within a pixel of its blocks, so a block reads what it
/// would read in a layer alone: they cover its bounds' projection widened
/// by a pixel (`place_grid`), and a Gaussian's quad reaches past its
/// bounds only by the projection's 0.3-pixel² widening, at most
/// 2√2·√0.3 ≈ 1.55 pixels from its centre (`cs_project`).
fn pages(
    finishes: &[Finish],
    atlases: &[Option<&CardAtlas>],
    totals: &[u32],
    room: u32,
) -> Vec<Vec<usize>> {
    let overlap = |a: [u32; 4], b: [u32; 4]| {
        a[0] < b[0] + b[2] + 1
            && b[0] < a[0] + a[2] + 1
            && a[1] < b[1] + b[3] + 1
            && b[1] < a[1] + a[3] + 1
    };
    /// A group: its lighting and base meshes if it is gridded, its blocks
    /// and its Gaussians.
    struct Page {
        key: Option<(bool, bool)>,
        rects: Vec<[u32; 4]>,
        total: u32,
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut shared: Vec<Page> = Vec::new();
    for (run, finish) in finishes.iter().enumerate() {
        match *finish {
            Finish::Off => {}
            Finish::Grid {
                scissor,
                lit,
                based,
                ..
            } if atlases[run].is_none() => {
                let key = Some((lit, based));
                let page = shared.iter().position(|page| {
                    page.key == key
                        && u64::from(page.total) + u64::from(totals[run]) <= u64::from(room)
                        && page.rects.iter().all(|rect| !overlap(*rect, scissor))
                });
                match page {
                    Some(page) => {
                        groups[page].push(run);
                        shared[page].rects.push(scissor);
                        shared[page].total += totals[run];
                    }
                    None => {
                        groups.push(vec![run]);
                        shared.push(Page {
                            key,
                            rects: vec![scissor],
                            total: totals[run],
                        });
                    }
                }
            }
            _ => {
                groups.push(vec![run]);
                shared.push(Page {
                    key: None,
                    rects: Vec::new(),
                    total: totals[run],
                });
            }
        }
    }
    groups
}

/// The size a gridded page's layer is made: its extent in `PAGE_STEPS`, at
/// most the target.
fn page_size(extent: (u32, u32), target: (u32, u32)) -> (u32, u32) {
    let stepped =
        |side: u32, step: u32, limit: u32| side.next_multiple_of(step).min(limit).max(side);
    (
        stepped(extent.0, PAGE_STEPS.0, target.0),
        stepped(extent.1, PAGE_STEPS.1, target.1),
    )
}

/// Which of the free layers a group takes, of its samples and targets
/// (`kind`): for a gridded page the smallest that holds its `extent` in at
/// most four times the area it would be `made`, for any other one of its
/// size, as the target's depth it is drawn with.
fn fitting(
    free: &[Layer],
    page: bool,
    extent: (u32, u32),
    made: (u32, u32),
    kind: (u32, bool, bool),
) -> Option<usize> {
    let most = 4 * u64::from(made.0) * u64::from(made.1);
    (0..free.len())
        .filter(|&index| {
            let layer = &free[index];
            let (width, height, samples, wide, normal) = layer.size;
            (samples, wide, normal) == kind
                && layer.page == page
                && if page {
                    width >= extent.0 && height >= extent.1 && layer.pixels() <= most
                } else {
                    (width, height) == extent
                }
        })
        .min_by_key(|&index| free[index].pixels())
}

/// Drop the layers not drawn to in `frame`, but for the pages' drawn to
/// last that `SPARE_FRAMES` allows.
fn keep_spares(layers: &mut Vec<Layer>, frame: u64) {
    layers.sort_by_key(|layer| std::cmp::Reverse(layer.drawn));
    let mut room = layers
        .iter()
        .filter(|layer| layer.drawn == frame)
        .map(Layer::pixels)
        .sum::<u64>()
        / 2;
    layers.retain(|layer| {
        if layer.drawn == frame {
            return true;
        }
        let kept = layer.page && layer.drawn + SPARE_FRAMES >= frame && layer.pixels() <= room;
        if kept {
            room -= layer.pixels();
        }
        kept
    });
}

/// The view a run is drawn for.
pub(crate) struct SplatTarget<'a> {
    pub depth: &'a wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    pub viewport: crate::frame::PixelRect,
    /// The camera the pass draws with (jittered when it is).
    pub camera: crate::camera::CameraMatrices,
    /// Render pixels per output pixel: a pixel grid's blocks are whole
    /// output pixels.
    pub render_scale: f32,
    /// While the view draws motion: its previous projection.
    pub motion: Option<SplatMotion>,
    /// With occlusion culling (`RendererSettingsDescriptor::occlusion_culling`): the
    /// pyramid's pipelines, with which splats hidden behind the view's
    /// opaque depth are dropped before the sort.
    pub occlusion: Option<&'a crate::occlusion::Pipelines>,
    /// Levels a minified card's level of detail moves by
    /// (`RendererSettingsDescriptor::splat_card_level_bias`).
    pub card_level_bias: f32,
    /// The runs are drawn before the view's sea, whose submerged layer takes
    /// some (`ocean/submerged.rs`): each keeps its surface, and tests it
    /// against the sea's depth as it is composited over it.
    pub before_sea: bool,
}

/// A view's previous projection (`motion.rs` `MotionPass`), for the motion
/// of each Gaussian's centre.
pub(crate) struct SplatMotion {
    /// The frame's index among frames that draw motion
    /// (`Temporal::motion_frames`).
    pub frame: u64,
    /// The previous frame's projection of a point's offset from its camera.
    pub previous_view_proj: Mat4,
    /// Clip space to this frame's jittered target pixels.
    pub to_pixels: Mat4,
    pub previous_eye: Vec3,
}

/// Where a set stood: its model and palette (`SplatDraw`).
#[derive(Clone)]
struct Placed {
    model: Mat4,
    palette: std::sync::Arc<[[f32; 12]]>,
}

/// A set's placing in the last frame that drew motion and in the one
/// before it.
struct History {
    frame: u64,
    current: Placed,
    previous: Placed,
}
/// One shadow layer's splat casters as the frame lists them
/// (`Renderer::prepare_splat_casters`).
pub(crate) struct LayerCasters<'a> {
    /// The layer's light as a camera (`ShadowLayer::light_camera`), the
    /// side of its tile in texels, and whether it is a cascade (its
    /// projection orthographic, `view_proj` alone).
    pub camera: crate::camera::CameraMatrices,
    pub tile: u32,
    pub cascade: bool,
    /// The sets cast as their Gaussians.
    pub splats: Vec<(&'a SplatSet, &'a SplatDraw)>,
    /// The sets cast as ellipsoids.
    pub ellipsoids: Vec<(&'a SplatSet, &'a SplatDraw)>,
    /// Gridded hybrid figures' base meshes.
    pub meshes: Vec<BaseDraw<'a>>,
}

/// What one shadow layer's splat instances cast this frame.
#[derive(Default)]
struct CasterLayer {
    /// Each set cast as its Gaussians: its slot in the caster parameters,
    /// its Gaussians and its bind group.
    sets: Vec<(u32, u32, wgpu::BindGroup)>,
    /// Their Gaussians in all: the slots its draw reads.
    total: u32,
    /// Its rows of the ellipsoid buffer.
    ellipsoids: std::ops::Range<u32>,
    /// Each base mesh it casts: its vertices, its indices and their count,
    /// and its row of the ellipsoid buffer (its placing).
    meshes: Vec<(
        crate::arena::BufferRange,
        crate::arena::BufferRange,
        u32,
        u32,
    )>,
}

/// Splat instances casting into shadow layers: their projection parameters
/// and palettes (apart from a view's, which the same frame writes), each
/// ellipsoid's placing, the bind groups over the run buffers, and the
/// caster pipelines.
struct Casters {
    params: wgpu::Buffer,
    slots: u64,
    palettes: wgpu::Buffer,
    palette_bytes: u64,
    ellipsoids: wgpu::Buffer,
    ellipsoid_bytes: u64,
    /// The run buffers' generation they name, the projection's group and
    /// the draw's.
    groups: Option<(u64, wgpu::BindGroup, wgpu::BindGroup)>,
    layers: Vec<CasterLayer>,
    /// The Gaussians' caster and the ellipsoids'.
    pipelines: Option<[wgpu::RenderPipeline; 2]>,
}

/// Floats an ellipsoid row takes: its unit sphere's placing.
const ELLIPSOID_ROW_FLOATS: usize = 16;

impl Casters {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            params: params_buffer(device, 16),
            slots: 16,
            palettes: palette_buffer(device, 4096),
            palette_bytes: 4096,
            ellipsoids: ellipsoid_buffer(device, 4096),
            ellipsoid_bytes: 4096,
            groups: None,
            layers: Vec::new(),
            pipelines: None,
        }
    }
}

/// A base mesh's uniform (`splat_base.wgsl` `Base`): three matrices, its
/// colour and its material.
const BASE_BYTES: u64 = 3 * 64 + 2 * 16;
/// Its slot, at the uniform offset alignment every adapter allows.
const BASE_SLOT: u64 = 256;

fn base_buffer(device: &wgpu::Device, slots: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu splat bases"),
        size: slots * BASE_SLOT,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn ellipsoid_buffer(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu splat ellipsoids"),
        size: bytes,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A perspective shadow layer's `view_proj` split into the view it was
/// made from and the lens's focal lengths (`shadows.rs`: a symmetric
/// right-handed perspective, whose clip w is the view's −z), so a Gaussian's
/// footprint takes the layer's own lens whatever its cone: rows 0 and 1 are
/// the view's x and y axes scaled by the focal lengths, row 3 its −z.
fn split_perspective(view_proj: Mat4) -> (Mat4, glam::Vec2) {
    let (x, y, w) = (view_proj.row(0), view_proj.row(1), view_proj.row(3));
    let focal =
        glam::Vec2::new(x.truncate().length(), y.truncate().length()).max(glam::Vec2::splat(1e-6));
    let view = Mat4::from_cols(x / focal.x, y / focal.y, -w, glam::Vec4::W).transpose();
    (view, focal)
}

/// A palette joint (rows 0 to 2 of its matrix) as a matrix.
fn joint_matrix(rows: &[f32; 12]) -> Mat4 {
    Mat4::from_cols_array(&[
        rows[0], rows[4], rows[8], 0.0, rows[1], rows[5], rows[9], 0.0, rows[2], rows[6], rows[10],
        0.0, rows[3], rows[7], rows[11], 1.0,
    ])
}

struct Pipelines {
    project_layout: wgpu::BindGroupLayout,
    gaussian_layout: wgpu::BindGroupLayout,
    sort_layout: wgpu::BindGroupLayout,
    compact_layout: wgpu::BindGroupLayout,
    /// The projection's group 2: the view's depth pyramid.
    occlusion_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    composite_layout: wgpu::BindGroupLayout,
    draw_pipeline_layout: wgpu::PipelineLayout,
    composite_pipeline_layout: wgpu::PipelineLayout,
    module: wgpu::ShaderModule,
    /// `splat_light.wgsl`: a lit run's composite.
    light_module: wgpu::ShaderModule,
    /// The layout of a lit run's composite where rays trace the sun, each
    /// pixel or block sending its own; made when one first draws so.
    traced_layout: Option<wgpu::PipelineLayout>,
    /// `splat_cards.wgsl`: a card run's projection and draw.
    cards_module: wgpu::ShaderModule,
    /// A card run's draw: the run buffers, then its atlas.
    atlas_layout: wgpu::BindGroupLayout,
    card_draw_pipeline_layout: wgpu::PipelineLayout,
    atlas_sampler: wgpu::Sampler,
    /// `splat_base.wgsl`: a gridded hybrid figure's base meshes, their
    /// group (the placing and material, the colour texture, its sampler),
    /// and the texture an untextured one binds, unread.
    base_module: wgpu::ShaderModule,
    base_layout: wgpu::BindGroupLayout,
    base_pipeline_layout: wgpu::PipelineLayout,
    base_blank: wgpu::TextureView,
    project: wgpu::ComputePipeline,
    project_card: wgpu::ComputePipeline,
    sort_count: wgpu::ComputePipeline,
    scan_local: wgpu::ComputePipeline,
    scan_sums: wgpu::ComputePipeline,
    scan_add: wgpu::ComputePipeline,
    sort_scatter: wgpu::ComputePipeline,
    compact_count: wgpu::ComputePipeline,
    compact_scan: wgpu::ComputePipeline,
    compact_scatter: wgpu::ComputePipeline,
}

/// The buffers a run is projected and sorted in, reused by every run.
struct RunBuffers {
    capacity: u32,
    /// Bytes the projected records hold: a card's record is larger than a
    /// Gaussian's.
    projected_bytes: u64,
    /// The projection's records, and its keys and values: two passes sort
    /// them back into that pair (a test reads them back). A shadow layer's
    /// casters are projected into the same buffers, unsorted.
    projected: wgpu::Buffer,
    keys: wgpu::Buffer,
    values: wgpu::Buffer,
    args: wgpu::Buffer,
    /// The sort's indirect dispatches, which the compaction writes.
    dispatches: wgpu::Buffer,
    /// The projection writes its keys and values into the second pair;
    /// the compaction copies the visible ones into the first.
    project_group: wgpu::BindGroup,
    compact_group: wgpu::BindGroup,
    /// Pass 0 sorts the compacted keys into the second pair, pass 1 back.
    sort_groups: [wgpu::BindGroup; 2],
    draw_group: wgpu::BindGroup,
}

/// A run's layer: colour and the surface target at the view's samples,
/// resolved when multisampled, and the bind group the composite reads them
/// by.
struct Layer {
    /// Width, height, samples, whether its surface holds more than depth
    /// (motion or a lit run's normal), and whether it has a normal target.
    size: (u32, u32, u32, bool, bool),
    /// Bytes of its targets.
    bytes: u64,
    color: wgpu::TextureView,
    resolve: Option<wgpu::TextureView>,
    surface: wgpu::TextureView,
    surface_resolve: Option<wgpu::TextureView>,
    /// A lit run's normal target (normal xy and occlusion), and its resolve.
    normal: Option<(wgpu::TextureView, Option<wgpu::TextureView>)>,
    /// A lit run's material target (roughness, metalness), and its resolve.
    material: Option<(wgpu::TextureView, Option<wgpu::TextureView>)>,
    /// A gridded page's base meshes' depth, made when one has them.
    base_depth: Option<wgpu::TextureView>,
    /// Which layer it is among those made ([`Splats::layer_serial`]).
    serial: u64,
    /// Made for a gridded page: another page may take it.
    page: bool,
    /// The frame it was last drawn to ([`Splats::frame`]).
    drawn: u64,
}

impl Layer {
    fn pixels(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1)
    }
}

/// A run's composite: its parameters (`splat_layer.wgsl` `Grid`) and the
/// bind group over them and its layer, with the layer's serial.
struct RunBinding {
    grid: wgpu::Buffer,
    group: Option<(u64, wgpu::BindGroup)>,
}

impl RunBinding {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            grid: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu splat grid"),
                size: GRID_BYTES,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            group: None,
        }
    }

    /// Bind it to `layer`, unless it already is.
    fn bind(&mut self, device: &wgpu::Device, pipelines: &Pipelines, layer: &Layer) {
        if self
            .group
            .as_ref()
            .is_some_and(|(serial, _)| *serial == layer.serial)
        {
            return;
        }
        let resolved = |view: &wgpu::TextureView, resolve: &Option<wgpu::TextureView>| {
            resolve.as_ref().unwrap_or(view).clone()
        };
        let surface = resolved(&layer.surface, &layer.surface_resolve);
        let entry = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        // Without a normal or material target the surface stands in, unread.
        let normal = layer.normal.as_ref().map_or_else(
            || surface.clone(),
            |(view, resolve)| resolved(view, resolve),
        );
        let material = layer.material.as_ref().map_or_else(
            || surface.clone(),
            |(view, resolve)| resolved(view, resolve),
        );
        let color = resolved(&layer.color, &layer.resolve);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu splat layer"),
            layout: &pipelines.composite_layout,
            entries: &[
                entry(30, &color),
                entry(31, &surface),
                wgpu::BindGroupEntry {
                    binding: 32,
                    resource: self.grid.as_entire_binding(),
                },
                entry(33, &normal),
                entry(34, &material),
            ],
        });
        self.group = Some((layer.serial, group));
    }
}

pub(crate) struct Splats {
    pipelines: Option<Pipelines>,
    refusal: Option<String>,
    run: Option<RunBuffers>,
    params: wgpu::Buffer,
    params_slots: u64,
    /// The view's skinned sets' palettes (`splats.wgsl` `palettes`).
    palettes: wgpu::Buffer,
    palette_bytes: u64,
    /// Each view's runs draw into the first of these; a view submits its
    /// work before the next view reuses them. After those stand pages'
    /// layers that none took ([`SPARE_FRAMES`]).
    layers: Vec<Layer>,
    /// Counts the frames begun.
    frame: u64,
    /// By samples, whether the layer is tested against the world's depth,
    /// when it keeps its surface whether that holds motion, whether the run
    /// is lit, and whether it is cards.
    draws: HashMap<(u32, bool, Option<bool>, bool, bool), wgpu::RenderPipeline>,
    /// Base meshes' draws, by samples, whether the layer keeps its surface,
    /// whether that holds more than depth, and whether the run is lit.
    bases: HashMap<(u32, bool, bool, bool), wgpu::RenderPipeline>,
    /// Each base mesh's placing and material, a `BASE_SLOT` apiece.
    base_uniforms: wgpu::Buffer,
    base_slots: u64,
    /// How each of the view's runs is composited.
    finishes: Vec<Finish>,
    /// The layer each of the view's runs drew into, if any.
    pages: Vec<Option<usize>>,
    /// Each of the view's runs' composite parameters and bind group.
    bindings: Vec<RunBinding>,
    /// The most runs a view drew this frame; the rest are dropped at the
    /// next.
    bindings_used: usize,
    /// Counts the layers made: a run's composite group names its layer's.
    layer_serial: u64,
    /// The viewport the view's runs were drawn for, which a grid's scissor
    /// is put back to.
    viewport: crate::frame::PixelRect,
    /// Its layers were drawn before the view's sea ([`SplatTarget::before_sea`]).
    before_sea: bool,
    /// By target, and whether the layers are `before_sea`: the colour
    /// composite, the depth and motion one, a pixel grid's, and a
    /// see-through pixel grid's.
    composites: HashMap<(ColorTarget, bool), [wgpu::RenderPipeline; 4]>,
    /// `splats.wgsl` and `splat_light.wgsl` for composites into a view with
    /// distance fog (FOG_APART), made when one first is.
    fog_modules: [Option<wgpu::ShaderModule>; 2],
    /// `splat_light.wgsl` where rays trace the sun, without FOG_APART and
    /// with it.
    traced_modules: [Option<wgpu::ShaderModule>; 2],
    /// `splat_light.wgsl` for a viewmodel (HELD), whose sun no rays trace and
    /// over which no distance fog lies.
    held_module: Option<wgpu::ShaderModule>,
    /// Whether the view its layers were drawn for is a viewmodel's.
    held: bool,
    /// By target, and whether the layers are `before_sea` and `held`: a lit
    /// run's colour composite, its pixel grid's and its see-through pixel
    /// grid's (`splat_light.wgsl`).
    lit_composites: HashMap<(ColorTarget, bool, bool), [wgpu::RenderPipeline; 3]>,
    /// Each drawn set's placing, while frames draw motion.
    history: HashMap<(render_model::RenderHandle, usize), History>,
    /// Counts the run buffers made: the casters' bind groups name one.
    run_generation: u64,
    /// What the frame's shadow layers' splat instances cast.
    casters: Casters,
    /// A software adapter casts ellipsoids for `SplatShadowCaster::Splats`.
    software: bool,
    timer: Option<PassTimer>,
    /// The views' post-opaque depth pyramid the projection tests against,
    /// its time, and the empty one it reads when untested.
    pyramid: crate::occlusion::DepthPyramid,
    pyramid_timer: Option<PassTimer>,
    /// The projection's group over the pyramid, made when it was.
    occluded: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    unoccluded: Option<wgpu::BindGroup>,
    tally: Tally,
    timed: bool,
    counts: SplatReadout,
    last: SplatReadout,
}

impl Splats {
    pub fn new(
        gpu: &Gpu,
        module: wgpu::ShaderModule,
        light_module: wgpu::ShaderModule,
        cards_module: wgpu::ShaderModule,
        base_module: wgpu::ShaderModule,
        frame_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let device = &gpu.device;
        let refusal = gpu
            .compute_refusal([WORKGROUP, 1, 1], SORT_SHARED_BYTES)
            .or_else(|| {
                let flags = gpu.adapter.get_downlevel_capabilities().flags;
                (!flags.contains(wgpu::DownlevelFlags::VERTEX_STORAGE))
                    .then(|| "the adapter cannot read storage buffers in vertex shaders".to_owned())
                    .or_else(|| {
                        (!flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION)).then(|| {
                            "the adapter cannot draw from GPU-written indirect arguments".to_owned()
                        })
                    })
            });
        let pipelines = refusal.is_none().then(|| {
            Pipelines::new(
                device,
                module,
                light_module,
                cards_module,
                base_module,
                frame_layout,
            )
        });
        // An empty pyramid for projections that are not tested.
        let unoccluded = pipelines.as_ref().map(|pipelines| {
            let empty = crate::occlusion::no_pyramid(device, "render-wgpu splats unoccluded");
            occlusion_group(device, pipelines, &empty)
        });
        Self {
            pipelines,
            refusal,
            unoccluded,
            run: None,
            params: params_buffer(device, 16),
            params_slots: 16,
            palettes: palette_buffer(device, 4096),
            palette_bytes: 4096,
            layers: Vec::new(),
            frame: 0,
            draws: HashMap::new(),
            bases: HashMap::new(),
            base_uniforms: base_buffer(device, 4),
            base_slots: 4,
            finishes: Vec::new(),
            pages: Vec::new(),
            bindings: Vec::new(),
            bindings_used: 0,
            layer_serial: 0,
            viewport: crate::frame::PixelRect::whole(1, 1),
            before_sea: false,
            composites: HashMap::new(),
            fog_modules: [None, None],
            traced_modules: [None, None],
            held_module: None,
            held: false,
            lit_composites: HashMap::new(),
            history: HashMap::new(),
            run_generation: 0,
            casters: Casters::new(device),
            software: gpu.is_software(),
            timer: PassTimer::new(gpu, "splats"),
            pyramid: crate::occlusion::DepthPyramid::new(),
            pyramid_timer: PassTimer::new(gpu, "splats-occlusion"),
            occluded: None,
            tally: Tally::new(device),
            timed: false,
            counts: SplatReadout::default(),
            last: SplatReadout::default(),
        }
    }

    /// Whether this device draws splats.
    pub fn draws(&self) -> bool {
        self.pipelines.is_some()
    }

    /// Upload a splat primitive's Gaussians or cards, or `None` on a device
    /// that draws no splats; refused when the device cannot make or bind
    /// either of its buffers. Cards draw with `atlas`, their asset's
    /// ([`Self::card_atlas`]), whose colour image cuts each card to the part
    /// its tile shows.
    pub fn upload(
        &self,
        gpu: &Gpu,
        label: &str,
        splats: &GlbSplats,
        atlas: Option<(&CardAtlas, &DecodedImage)>,
    ) -> Result<Option<SplatSet>, String> {
        let Some(pipelines) = self.pipelines.as_ref() else {
            return Ok(None);
        };
        let (words, bounds) = match (&splats.cards, atlas) {
            (Some(cards), Some((_, image))) => card_words(splats, cards, image),
            // Cards without their atlas draw nothing.
            (Some(_), None) => return Ok(None),
            (None, _) => gaussian_words(splats),
        };
        let count = splats.centres.len() as u32;
        let skin = skin_words(splats);
        let storage = |words: &[u32], room: usize| {
            // An empty buffer cannot be bound: keep one record's room.
            let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
            bytes.resize(bytes.len().max(room), 0);
            // The set's group binds each buffer whole.
            let binding = gpu.storage_binding_bytes();
            if bytes.len() as u64 > binding {
                return Err(format!(
                    "{label} could not be uploaded and draws nothing: its {} bytes are over the device's storage binding of {binding}",
                    bytes.len()
                ));
            }
            crate::gpu::allocating(&gpu.device, || {
                crate::gpu::buffer_init(
                    &gpu.device,
                    &wgpu::util::BufferInitDescriptor {
                        label: Some(label),
                        contents: &bytes,
                        usage: wgpu::BufferUsages::STORAGE,
                    },
                )
            })
            .map_err(|error| format!("{label} could not be uploaded and draws nothing: {error}"))
        };
        let gaussians = storage(&words, GAUSSIAN_BYTES as usize)?;
        let mut stream = stream_words(
            skin.as_ref().map(|(words, _)| words.as_slice()),
            &surface_words(splats),
        );
        let (color_sets, unfit_color_sets) =
            push_color_sets(&mut stream, splats, gpu.storage_binding_bytes());
        let streams = storage(&stream, STREAM_BYTES as usize)?;
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &pipelines.gaussian_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: gaussians.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: streams.as_entire_binding(),
                },
            ],
        });
        let cards = splats
            .cards
            .as_ref()
            .and(atlas)
            .map(|(atlas, _)| atlas.clone());
        Ok(Some(SplatSet {
            count,
            bounds,
            joint_bounds: skin.map(|(_, bounds)| bounds),
            ellipsoids: ellipsoids(splats),
            // A card set's albedo is its atlas's.
            albedo: splats.albedos.is_some() || cards.as_ref().is_some_and(|atlas| atlas.albedo),
            color_sets,
            unfit_color_sets,
            cards,
            group,
        }))
    }

    /// A card asset's atlas: display-referred colour and straight alpha,
    /// kept as it is (`Rgba8Unorm`) with the levels after its first its
    /// minified cards read (`card_levels`), sampled linearly and clamped;
    /// and its albedo atlas and levels when it has one, which a lit figure
    /// draws its colour from. `None` on a device that draws no splats;
    /// refused when the device cannot make either image, and the asset's
    /// cards then draw nothing.
    pub fn card_atlas(
        &self,
        gpu: &Gpu,
        label: &str,
        image: (&DecodedImage, &[DecodedImage]),
        albedo: Option<(&DecodedImage, &[DecodedImage])>,
    ) -> Result<Option<CardAtlas>, String> {
        let Some(pipelines) = self.pipelines.as_ref() else {
            return Ok(None);
        };
        let view = atlas_view(gpu, label, image)?;
        let albedo = albedo
            .map(|albedo| atlas_view(gpu, &format!("{label} albedo"), albedo))
            .transpose()?;
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &pipelines.atlas_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 40,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 41,
                    resource: wgpu::BindingResource::Sampler(&pipelines.atlas_sampler),
                },
                // Without an albedo atlas the colour stands in, unread.
                wgpu::BindGroupEntry {
                    binding: 42,
                    resource: wgpu::BindingResource::TextureView(albedo.as_ref().unwrap_or(&view)),
                },
            ],
        });
        Ok(Some(CardAtlas {
            group,
            albedo: albedo.is_some(),
        }))
    }

    /// At the start of a frame: take the last frame's counts and timing,
    /// and drop the layers it did not draw into, but for some of the pages'.
    pub fn begin_frame(&mut self, gpu: &Gpu) {
        for timer in [&mut self.timer, &mut self.pyramid_timer]
            .into_iter()
            .flatten()
        {
            timer.collect(gpu);
        }
        self.timed = false;
        self.last = std::mem::take(&mut self.counts);
        self.tally.collect(gpu);
        keep_spares(&mut self.layers, self.frame);
        self.frame += 1;
        self.bindings
            .truncate(std::mem::take(&mut self.bindings_used));
    }

    /// Whether this device casts `SplatShadowCaster::Splats` as Gaussians:
    /// a software adapter casts ellipsoids instead.
    pub fn casts_splats(&self) -> bool {
        self.pipelines.is_some() && !self.software
    }

    /// A figure that casts as its Gaussians cast as ellipsoids this frame.
    pub fn caster_refused(&mut self) {
        self.counts.refused_casters =
            Some("a software adapter casts splat figures as ellipsoids".to_owned());
    }

    /// List what each shadow layer's splat instances cast this frame
    /// (`layers[i]` for layer `i`, `None` for one that takes none): write
    /// the Gaussians' projection parameters and palettes, and each
    /// ellipsoid's placing. False when the layers' Gaussians had no run to
    /// project into, its allocation having failed: they cast nothing this
    /// frame, and may the next.
    pub fn prepare_casters(&mut self, gpu: &Gpu, layers: &[Option<LayerCasters<'_>>]) -> bool {
        self.casters.layers.clear();
        if self.pipelines.is_none() {
            return true;
        }
        // A layer's Gaussians are one run: those past its room cast nothing,
        // and the run is sized for what the largest layer admits.
        let room = run_room(gpu.storage_binding_bytes(), PROJECTED_BYTES);
        let largest = layers
            .iter()
            .flatten()
            .map(|layer| admitted(layer.splats.iter().map(|(set, _)| set.count), room))
            .max()
            .unwrap_or(0);
        let ready =
            largest == 0 || self.ensure_run(gpu, largest, u64::from(largest) * PROJECTED_BYTES);
        let room = if ready { room } else { 0 };
        let (mut bytes, mut palettes, mut rows) = (Vec::new(), Vec::<f32>::new(), Vec::new());
        for layer in layers {
            let mut out = CasterLayer::default();
            if let Some(layer) = layer {
                let view_proj = layer.camera.view_proj.as_dmat4();
                let side = layer.tile as f32;
                // A cascade's view is its orthographic `view_proj` scaled to
                // its tile's texels (one texel a unit); a perspective layer
                // has its camera's view and lens.
                let (view, lens, ortho) = if layer.cascade {
                    let texels = DMat4::from_scale(glam::DVec3::new(
                        f64::from(side) * 0.5,
                        f64::from(side) * 0.5,
                        1.0,
                    ));
                    (texels * view_proj, [1.0, 1.0, side, side], 1.0)
                } else {
                    let (view, focal) = split_perspective(layer.camera.view_proj);
                    (
                        view.as_dmat4(),
                        [focal.x * 0.5 * side, focal.y * 0.5 * side, side, side],
                        0.0,
                    )
                };
                for (set, draw) in &layer.splats {
                    // As `admitted` takes them.
                    if u64::from(out.total) + u64::from(set.count) > u64::from(room) {
                        self.counts.refused_instances += 1;
                        continue;
                    }
                    let palette_first = (palettes.len() / 4) as u32;
                    for joint in draw.palette.iter() {
                        palettes.extend_from_slice(joint);
                    }
                    let skinned = set.joint_bounds.is_some() && !draw.palette.is_empty();
                    let model = draw.model.as_dmat4();
                    let slot = ProjectSlot {
                        model_view: view * model,
                        clip_from_model: view_proj * model,
                        previous_pixels: DMat4::IDENTITY,
                        lens,
                        depth: [0.0, 1.0, ortho, 0.0],
                        range: [out.total, set.count, 0, 0],
                        skin: [palette_first, u32::from(skinned), palette_first, 0],
                        tint: [1.0, 1.0, 1.0, 1.0],
                        pixels: [0.0; 4],
                        groups: GroupTints::default(),
                        surface_bias: 0.0,
                        occlusion: [0.0; 4],
                        color_set: set.color_set(draw.color_set).first,
                        card_level_bias: 0.0,
                    };
                    out.sets
                        .push((bytes.len() as u32, set.count, set.group.clone()));
                    bytes.extend_from_slice(&slot.bytes());
                    out.total += set.count;
                }
                let first = (rows.len() / ELLIPSOID_ROW_FLOATS) as u32;
                for (set, draw) in &layer.ellipsoids {
                    for ellipsoid in &set.ellipsoids {
                        let joint = match ellipsoid.joint {
                            Some(joint) => match draw.palette.get(joint) {
                                Some(rows) => joint_matrix(rows),
                                None => continue,
                            },
                            None => Mat4::IDENTITY,
                        };
                        // The unit sphere's radius is a half.
                        let place = draw.model
                            * joint
                            * Mat4::from_translation(ellipsoid.centre)
                            * Mat4::from_scale(ellipsoid.half * 2.0);
                        rows.extend_from_slice(&place.to_cols_array());
                    }
                }
                out.ellipsoids = first..(rows.len() / ELLIPSOID_ROW_FLOATS) as u32;
                for mesh in &layer.meshes {
                    let row = (rows.len() / ELLIPSOID_ROW_FLOATS) as u32;
                    rows.extend_from_slice(&mesh.model.to_cols_array());
                    out.meshes.push((
                        mesh.mesh.vertices.clone(),
                        mesh.mesh.indices.clone(),
                        mesh.mesh.cpu.index_count() as u32,
                        row,
                    ));
                }
            }
            self.casters.layers.push(out);
        }
        let device = &gpu.device;
        let slots = (bytes.len() as u64 / PARAMS_SLOT).max(1);
        if slots > self.casters.slots {
            self.casters.slots = slots.next_power_of_two();
            self.casters.params = params_buffer(device, self.casters.slots);
            self.casters.groups = None;
        }
        let palette_bytes = (palettes.len() as u64 * 4).max(16);
        if palette_bytes > self.casters.palette_bytes {
            self.casters.palette_bytes = palette_bytes.next_power_of_two();
            self.casters.palettes = palette_buffer(device, self.casters.palette_bytes);
            self.casters.groups = None;
        }
        let ellipsoid_bytes = (rows.len() as u64 * 4).max(64);
        if ellipsoid_bytes > self.casters.ellipsoid_bytes {
            self.casters.ellipsoid_bytes = ellipsoid_bytes.next_power_of_two();
            self.casters.ellipsoids = ellipsoid_buffer(device, self.casters.ellipsoid_bytes);
        }
        if !bytes.is_empty() {
            gpu.queue.write_buffer(&self.casters.params, 0, &bytes);
        }
        if !palettes.is_empty() {
            let palette_bytes: Vec<u8> = palettes.iter().flat_map(|v| v.to_le_bytes()).collect();
            gpu.queue
                .write_buffer(&self.casters.palettes, 0, &palette_bytes);
        }
        if !rows.is_empty() {
            let row_bytes: Vec<u8> = rows.iter().flat_map(|v| v.to_le_bytes()).collect();
            gpu.queue
                .write_buffer(&self.casters.ellipsoids, 0, &row_bytes);
        }
        let (Some(pipelines), Some(run)) = (&self.pipelines, &self.run) else {
            return ready;
        };
        if self
            .casters
            .groups
            .as_ref()
            .is_some_and(|(generation, _, _)| *generation == self.run_generation)
        {
            return ready;
        }
        fn entry(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource }
        }
        let project = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu splat casters project"),
            layout: &pipelines.project_layout,
            entries: &[
                entry(
                    0,
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.casters.params,
                        offset: 0,
                        size: wgpu::BufferSize::new(PARAMS_SLOT),
                    }),
                ),
                entry(1, run.projected.as_entire_binding()),
                entry(2, run.keys.as_entire_binding()),
                entry(3, run.values.as_entire_binding()),
                entry(4, run.args.as_entire_binding()),
                entry(5, self.casters.palettes.as_entire_binding()),
            ],
        });
        // The caster reads each slot and its key (`CULLED` for one the
        // projection dropped) where the view's draw reads the sorted order.
        let draw = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu splat casters draw"),
            layout: &pipelines.draw_layout,
            entries: &[
                entry(20, run.projected.as_entire_binding()),
                entry(21, run.keys.as_entire_binding()),
            ],
        });
        self.casters.groups = Some((self.run_generation, project, draw));
        ready
    }

    /// Whether shadow layer `layer` takes splat casters this frame.
    pub fn casts_into(&self, layer: usize) -> bool {
        self.casters.layers.get(layer).is_some_and(|layer| {
            layer.total > 0 || !layer.ellipsoids.is_empty() || !layer.meshes.is_empty()
        })
    }

    /// Project shadow layer `layer`'s Gaussian casters for its light, before
    /// its pass: into the run buffers, which the frame's views reuse after.
    pub fn project_casters(&self, encoder: &mut wgpu::CommandEncoder, layer: usize) {
        let (Some(pipelines), Some(layer), Some((generation, project, _))) = (
            &self.pipelines,
            self.casters.layers.get(layer),
            &self.casters.groups,
        ) else {
            return;
        };
        if layer.total == 0 || *generation != self.run_generation {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu splat casters project"),
            timestamp_writes: None,
        });
        let Some(unoccluded) = &self.unoccluded else {
            return;
        };
        pass.set_pipeline(&pipelines.project);
        pass.set_bind_group(2, unoccluded, &[]);
        for (offset, count, group) in &layer.sets {
            pass.set_bind_group(0, project, &[*offset]);
            pass.set_bind_group(1, group, &[]);
            pass.dispatch_workgroups(count.div_ceil(WORKGROUP).max(1), 1, 1);
        }
    }

    /// Draw shadow layer `layer`'s splat casters into its pass, whose groups
    /// 0 and 2 the shadow pass bound: the Gaussians `project_casters`
    /// projected, then the ellipsoids, each a `sphere`, then the base
    /// meshes, placed as an ellipsoid is. Returns the draws.
    pub fn draw_casters(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        layer: usize,
        sphere: Option<&crate::tables::GpuMesh>,
    ) -> u32 {
        let (Some([splats, ellipsoids]), Some(layer)) =
            (&self.casters.pipelines, self.casters.layers.get(layer))
        else {
            return 0;
        };
        let mut draws = 0;
        if let Some((_, _, draw)) = self
            .casters
            .groups
            .as_ref()
            .filter(|(generation, _, _)| layer.total > 0 && *generation == self.run_generation)
        {
            pass.set_pipeline(splats);
            pass.set_bind_group(1, draw, &[]);
            pass.draw(0..4, 0..layer.total);
            draws += 1;
        }
        if let (false, Some(sphere)) = (layer.ellipsoids.is_empty(), sphere) {
            let count = sphere.groups.first().map_or(0, |group| group.2);
            pass.set_pipeline(ellipsoids);
            pass.set_vertex_buffer(0, sphere.vertex_slice());
            pass.set_vertex_buffer(1, self.casters.ellipsoids.slice(..));
            pass.set_index_buffer(sphere.indices.slice(), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..count, 0, layer.ellipsoids.clone());
            draws += 1;
        }
        if !layer.meshes.is_empty() {
            pass.set_pipeline(ellipsoids);
            pass.set_vertex_buffer(1, self.casters.ellipsoids.slice(..));
            for (vertices, indices, count, row) in &layer.meshes {
                pass.set_vertex_buffer(0, vertices.slice());
                pass.set_index_buffer(indices.slice(), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..*count, 0, *row..*row + 1);
                draws += 1;
            }
        }
        draws
    }

    pub fn has_caster_pipelines(&self) -> bool {
        self.casters.pipelines.is_some()
    }

    /// Make the caster pipelines once a layer takes splat casters: groups
    /// 0 (`casters`) and 2 (`layer`) the shadow pass's, 1 the run buffers.
    pub fn ensure_caster_pipelines(
        &mut self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        casters: &wgpu::BindGroupLayout,
        layer: &wgpu::BindGroupLayout,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        if self.casters.pipelines.is_some() {
            return;
        }
        // The ellipsoids read no run buffers: their group 1 is empty.
        let layout = |draw: Option<&wgpu::BindGroupLayout>| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu splat casters"),
                bind_group_layouts: &[Some(casters), draw, Some(layer)],
                immediate_size: 0,
            })
        };
        let splat_layout = layout(Some(&pipelines.draw_layout));
        let ellipsoid_layout = layout(None);
        let depth = || {
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(crate::depth::NO_FARTHER),
                stencil: Default::default(),
                bias: crate::depth::farther_bias(crate::pipelines::CASTER_SLOPE_BIAS),
            })
        };
        let splats = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu splat casters"),
            layout: Some(&splat_layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_splat_caster"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: depth(),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_splat_caster"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        let position = wgpu::vertex_attr_array![0 => Float32x3];
        let place = wgpu::vertex_attr_array![
            3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4
        ];
        let ellipsoids = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu splat ellipsoid casters"),
            layout: Some(&ellipsoid_layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_ellipsoid_caster"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: (crate::pipelines::VERTEX_FLOATS * 4) as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &position,
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: (ELLIPSOID_ROW_FLOATS * 4) as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &place,
                    }),
                ],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: depth(),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        self.casters.pipelines = Some([splats, ellipsoids]);
    }

    pub fn readout(&self) -> SplatReadout {
        SplatReadout {
            refused: self.refusal.clone(),
            surviving_gaussians: self.tally.last[0],
            surviving_cards: self.tally.last[1],
            ..self.last.clone()
        }
    }

    pub fn timing(&self) -> crate::timing::GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed("splats"), PassTimer::readout)
    }

    /// The post-opaque depth pyramid's build, for the occlusion test.
    pub fn occlusion_timing(&self) -> crate::timing::GpuPassTiming {
        self.pyramid_timer.as_ref().map_or_else(
            || crate::timing::untimed("splats-occlusion"),
            PassTimer::readout,
        )
    }

    /// Instances refused for want of room in a run.
    pub fn refused_instances(&mut self, count: u32) {
        self.counts.refused_instances += count;
    }

    /// Ready the layout of what lights runs where rays trace the sun, `rays`
    /// that of what it binds as group 4 (`ray_shadows.rs`).
    pub fn ready_traced(
        &mut self,
        device: &wgpu::Device,
        frame: &wgpu::BindGroupLayout,
        rays: &wgpu::BindGroupLayout,
    ) {
        let Some(pipelines) = &mut self.pipelines else {
            return;
        };
        let composite = &pipelines.composite_layout;
        pipelines.traced_layout.get_or_insert_with(|| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu splat composite traced"),
                bind_group_layouts: &[Some(frame), Some(composite), None, None, Some(rays)],
                immediate_size: 0,
            })
        });
    }

    /// Make the composite's pipelines for a pass drawing into `format`
    /// before the pass borrows the renderer, a lit run's too when `lit`;
    /// those of layers `tested` as they are composited
    /// ([`SplatTarget::before_sea`]), and of a viewmodel's when `held`.
    pub fn prepare_target(
        &mut self,
        (device, shaders): (&wgpu::Device, &mut crate::shaders::Shaders),
        format: ColorTarget,
        lit: bool,
        tested: bool,
        held: bool,
    ) {
        use render_shaders::{Entry, Features};
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        let apart = format.fog_apart;
        if apart {
            for (module, entry) in (self.fog_modules.iter_mut())
                .zip([Entry::Splats, Entry::SplatLight])
                .take(1 + usize::from(lit))
            {
                module.get_or_insert_with(|| {
                    crate::pipelines::standard(shaders.module(device, entry, Features::FOG_APART))
                });
            }
        }
        let traced = (pipelines.traced_layout.as_ref()).filter(|_| lit && format.ray_shadows);
        if traced.is_some() {
            self.traced_modules[usize::from(apart)].get_or_insert_with(|| {
                let features = Features::OWN_SUN.with(Features::FOG_APART, apart);
                crate::pipelines::standard(shaders.module(device, Entry::SplatLight, features))
            });
        }
        self.held = held;
        if lit && held {
            self.held_module.get_or_insert_with(|| {
                crate::pipelines::standard(shaders.module(
                    device,
                    Entry::SplatLight,
                    Features::HELD,
                ))
            });
        }
        let [module, light_module] = [&pipelines.module, &pipelines.light_module];
        let [fog_module, fog_light_module] = &self.fog_modules;
        let module_of = |own: &Option<wgpu::ShaderModule>, plain: &wgpu::ShaderModule| {
            own.clone()
                .filter(|_| apart)
                .unwrap_or_else(|| plain.clone())
        };
        let shown = module_of(fog_module, module);
        let shown_lit = (self.traced_modules[usize::from(apart)].clone())
            .filter(|_| traced.is_some())
            .or_else(|| self.held_module.clone().filter(|_| held))
            .unwrap_or_else(|| module_of(fog_light_module, light_module));
        let motion = format.motion;
        let blended = wgpu::ColorTargetState {
            format: format.format,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let opaque = wgpu::ColorTargetState {
            format: format.format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        };
        let either = |with: MotionWrite| if motion { with } else { MotionWrite::None };
        let pick = |with: &'static str, without: &'static str| if motion { with } else { without };
        // The submerged layer's composites write where the run stands beside
        // its colour, and no depth.
        let submerged = format.submerged;
        let smooth_depth = tested.then_some((crate::depth::NO_FARTHER, false));
        let own = |entry: &'static str, submerged_entry: &'static str, fog_entry: &'static str| {
            if submerged {
                submerged_entry
            } else if apart {
                fog_entry
            } else {
                entry
            }
        };
        let (block, colour_write, block_write) = if submerged {
            (&blended, MotionWrite::Blend, MotionWrite::Blend)
        } else {
            (
                &opaque,
                either(MotionWrite::Reactive),
                either(MotionWrite::Cover),
            )
        };
        let through_write = if submerged {
            MotionWrite::Blend
        } else {
            either(MotionWrite::Reactive)
        };
        let plain = &pipelines.composite_pipeline_layout;
        self.composites.entry((format, tested)).or_insert_with(|| {
            let colour = composite_pipeline(
                device,
                (pipelines, plain),
                format,
                ("render-wgpu splat composite", &shown),
                own(
                    if tested {
                        pick("fs_composite_tested_reactive", "fs_composite_tested")
                    } else {
                        pick("fs_composite_reactive", "fs_composite")
                    },
                    "fs_composite_submerged",
                    "fs_composite_apart",
                ),
                smooth_depth,
                blended.clone(),
                colour_write,
            );
            // Where the layer covers at least half a pixel: its depth, for
            // the analytic fog and what draws after, and its motion.
            let surface = composite_pipeline(
                device,
                (pipelines, plain),
                format,
                ("render-wgpu splat depth", &pipelines.module),
                pick("fs_composite_depth_motion", "fs_composite_depth"),
                Some(if tested {
                    (crate::depth::NO_FARTHER, true)
                } else {
                    (wgpu::CompareFunction::Always, true)
                }),
                wgpu::ColorTargetState {
                    write_mask: wgpu::ColorWrites::empty(),
                    ..opaque.clone()
                },
                either(MotionWrite::Cover),
            );
            // A pixel grid's opaque blocks at the figure's depth.
            let grid = composite_pipeline(
                device,
                (pipelines, plain),
                format,
                ("render-wgpu splat grid", &shown),
                own(
                    pick("fs_composite_grid_motion", "fs_composite_grid"),
                    "fs_composite_grid_submerged",
                    "fs_composite_grid_apart",
                ),
                Some((crate::depth::NO_FARTHER, !submerged)),
                block.clone(),
                block_write,
            );
            // A see-through figure's blocks, blended at its opacity, tested
            // against the world but writing no depth.
            let grid_through = composite_pipeline(
                device,
                (pipelines, plain),
                format,
                ("render-wgpu splat grid see-through", &shown),
                own(
                    pick("fs_composite_grid_motion", "fs_composite_grid"),
                    "fs_composite_grid_submerged",
                    "fs_composite_grid_apart",
                ),
                Some((crate::depth::NO_FARTHER, false)),
                blended.clone(),
                through_write,
            );
            [colour, surface, grid, grid_through]
        });
        if lit {
            let key = (format, tested, held);
            let layout = traced.unwrap_or(plain);
            self.lit_composites.entry(key).or_insert_with(|| {
                let colour = composite_pipeline(
                    device,
                    (pipelines, layout),
                    format,
                    ("render-wgpu splat lit composite", &shown_lit),
                    own(
                        if tested {
                            pick(
                                "fs_composite_lit_tested_reactive",
                                "fs_composite_lit_tested",
                            )
                        } else {
                            pick("fs_composite_lit_reactive", "fs_composite_lit")
                        },
                        "fs_composite_lit_submerged",
                        "fs_composite_lit_apart",
                    ),
                    smooth_depth,
                    blended.clone(),
                    colour_write,
                );
                let grid = composite_pipeline(
                    device,
                    (pipelines, layout),
                    format,
                    ("render-wgpu splat lit grid", &shown_lit),
                    own(
                        pick("fs_composite_grid_lit_motion", "fs_composite_grid_lit"),
                        "fs_composite_grid_lit_submerged",
                        "fs_composite_grid_lit_apart",
                    ),
                    Some((crate::depth::NO_FARTHER, !submerged)),
                    block.clone(),
                    block_write,
                );
                let grid_through = composite_pipeline(
                    device,
                    (pipelines, layout),
                    format,
                    ("render-wgpu splat lit grid see-through", &shown_lit),
                    own(
                        pick("fs_composite_grid_lit_motion", "fs_composite_grid_lit"),
                        "fs_composite_grid_lit_submerged",
                        "fs_composite_grid_lit_apart",
                    ),
                    Some((crate::depth::NO_FARTHER, false)),
                    blended.clone(),
                    through_write,
                );
                [colour, grid, grid_through]
            });
        }
    }

    /// Project, sort and draw the runs into layers: `runs[i]` is composited
    /// by [`Self::draw_composite`]`(.., i)`. A run draws into a layer of its
    /// own, except that gridded runs whose blocks stand apart share one,
    /// with one projection, sort and draw ([`pages`]).
    pub fn encode_runs(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        splat_runs: &[SplatRun<'_>],
        target: &SplatTarget<'_>,
    ) {
        if self.pipelines.is_none() || splat_runs.is_empty() {
            return;
        }
        let runs: Vec<&[RunSet<'_>]> = splat_runs.iter().map(|run| &run.sets[..]).collect();
        // Each set's placing in the previous frame that drew motion; sets
        // the last frame did not draw are forgotten.
        if let Some(motion) = &target.motion {
            self.history
                .retain(|_, history| history.frame + 1 >= motion.frame);
        }
        let previous: Vec<Option<Placed>> = runs
            .iter()
            .copied()
            .flatten()
            .map(|entry| {
                let motion = target.motion.as_ref()?;
                Some(self.previous_placed(entry, motion.frame))
            })
            .collect();
        // Every skinned set's palette, in run order, each followed by its
        // previous one when it moved.
        let mut palettes: Vec<f32> = Vec::new();
        let mut palette_firsts = Vec::new();
        for (entry, previous) in runs.iter().copied().flatten().zip(&previous) {
            let first = (palettes.len() / 4) as u32;
            for joint in entry.draw.palette.iter() {
                palettes.extend_from_slice(joint);
            }
            let previous_first = match previous {
                Some(previous)
                    if previous.palette.len() == entry.draw.palette.len()
                        && previous.palette != entry.draw.palette =>
                {
                    let at = (palettes.len() / 4) as u32;
                    for joint in previous.palette.iter() {
                        palettes.extend_from_slice(joint);
                    }
                    at
                }
                _ => first,
            };
            palette_firsts.push((first, previous_first));
        }
        // Each run's first set among all the runs' sets.
        let run_firsts: Vec<usize> = runs
            .iter()
            .scan(0, |first, run| {
                let at = *first;
                *first += run.len();
                Some(at)
            })
            .collect();
        let motion = target.motion.is_some();
        // A grid's blocks take blocks of whole output pixels, so of the render
        // pixels a scaled view draws, at least one.
        let placements: Vec<Option<GridPlacement>> = splat_runs
            .iter()
            .map(|run| {
                run.grid.map(|(grid, bounds)| {
                    let side = ((grid.pixels as f32 * target.render_scale).round() as u32).max(1);
                    place_grid(
                        &bounds,
                        grid.origin,
                        &target.camera.view_proj,
                        target.viewport,
                        side,
                    )
                })
            })
            .collect();
        self.finishes.clear();
        self.finishes
            .extend(
                splat_runs
                    .iter()
                    .zip(&placements)
                    .map(|(run, placement)| match placement {
                        Some(GridPlacement::Grid { rect, .. }) => Finish::Grid {
                            scissor: [
                                rect[0] as u32,
                                rect[1] as u32,
                                (rect[2] - rect[0]) as u32,
                                (rect[3] - rect[1]) as u32,
                            ],
                            lit: run.light.is_some(),
                            based: !run.base.is_empty(),
                            see_through: run.opacity < 1.0,
                        },
                        Some(GridPlacement::Off) => Finish::Off,
                        Some(GridPlacement::Smooth) | None => Finish::Smooth {
                            surface: target.before_sea
                                || (motion || run.read_after) && run.opacity >= 1.0,
                            lit: run.light.is_some(),
                            based: run.opacity < 1.0 && !run.base.is_empty(),
                            see_through: run.opacity < 1.0,
                        },
                    }),
            );
        self.viewport = target.viewport;
        self.before_sea = target.before_sea;
        // A card run draws with its asset's atlas.
        let atlases: Vec<Option<&CardAtlas>> = runs
            .iter()
            .map(|run| run.first().and_then(|entry| entry.set.cards.as_ref()))
            .collect();
        let totals: Vec<u32> = runs
            .iter()
            .map(|run| run.iter().map(|entry| entry.set.count).sum())
            .collect();
        let room = run_room(gpu.storage_binding_bytes(), PROJECTED_BYTES);
        let groups = pages(&self.finishes, &atlases, &totals, room);
        self.pages.clear();
        self.pages.resize(runs.len(), None);
        for (index, group) in groups.iter().enumerate() {
            for &run in group {
                self.pages[run] = Some(index);
            }
        }
        // Every run is a grid wholly outside the viewport.
        if groups.is_empty() {
            return;
        }
        let largest = groups
            .iter()
            .map(|group| group.iter().map(|&run| totals[run]).sum::<u32>())
            .max()
            .unwrap_or(0);
        let largest_bytes = groups
            .iter()
            .map(|group| {
                group
                    .iter()
                    .flat_map(|&run| runs[run])
                    .map(|entry| u64::from(entry.set.count) * entry.set.projected_bytes())
                    .sum::<u64>()
            })
            .max()
            .unwrap_or(0);
        let slots = groups
            .iter()
            .map(|group| group.iter().map(|&run| runs[run].len() as u64).sum::<u64>() + 2)
            .sum::<u64>();
        self.ensure_params(&gpu.device, slots);
        self.ensure_palettes(&gpu.device, palettes.len().max(4) as u64 * 4);
        if !self.ensure_run(gpu, largest.max(1), largest_bytes.max(PROJECTED_BYTES)) {
            self.counts.refused_instances += runs.iter().map(|run| run.len() as u32).sum::<u32>();
            self.pages.fill(None);
            return;
        }
        // A group's runs share its first run's finish but for their blocks.
        let group_finishes: Vec<Finish> =
            groups.iter().map(|group| self.finishes[group[0]]).collect();
        for (finish, group) in group_finishes.iter().zip(&groups) {
            self.ensure_draw(
                &gpu.device,
                target.samples,
                finish.depth_tested(),
                finish.keeps_surface().then_some(motion),
                finish.lit(),
                atlases[group[0]].is_some(),
            );
        }
        // Where each group's layer stands in the target (x, y, width,
        // height): a gridded page's covers its runs' blocks, which its
        // composite reads, any other layer the target.
        let extents: Vec<[u32; 4]> = groups
            .iter()
            .map(|group| {
                let blocks = group.iter().filter_map(|&run| match self.finishes[run] {
                    Finish::Grid { scissor, .. } => Some(scissor),
                    _ => None,
                });
                blocks
                    .reduce(|a, b| {
                        let x = a[0].min(b[0]);
                        let y = a[1].min(b[1]);
                        [
                            x,
                            y,
                            (a[0] + a[2]).max(b[0] + b[2]) - x,
                            (a[1] + a[3]).max(b[1] + b[3]) - y,
                        ]
                    })
                    .unwrap_or([0, 0, target.width, target.height])
            })
            .collect();
        self.ready_layers(&gpu.device, &group_finishes, &extents, target, motion);
        let base_groups = self.prepare_bases(gpu, splat_runs, target, motion);
        // The view's rotation, for a lit run's normals (view space to world).
        let view_to_world = [
            target.camera.view.x_axis.truncate(),
            target.camera.view.y_axis.truncate(),
            target.camera.view.z_axis.truncate(),
        ];
        while self.bindings.len() < runs.len() {
            self.bindings.push(RunBinding::new(&gpu.device));
        }
        for (index, (run, placement)) in splat_runs.iter().zip(&placements).enumerate() {
            let Some(page) = self.pages[index] else {
                continue;
            };
            let finish = self.finishes[index];
            let layer = &self.layers[page];
            let pipelines = self.pipelines.as_ref().expect("checked above");
            let binding = &mut self.bindings[index];
            binding.bind(&gpu.device, pipelines, layer);
            // Every run's composite reads its opacity here, a grid's its
            // blocks and a lit run's its light.
            let gridded = run.grid.zip(match placement {
                Some(GridPlacement::Grid { side, anchor, rect }) => Some((side, anchor, rect)),
                _ => None,
            });
            let ((side, anchor, rect), (cutoff, palette)) = match gridded {
                Some(((grid, _), placed)) => (placed, (grid.cutoff, &grid.palette[..])),
                None => ((&0, &[0, 0], &[0; 4]), (0.0, &[][..])),
            };
            let mut bytes = Vec::with_capacity(GRID_BYTES as usize);
            for value in [anchor[0], anchor[1], *side as i32, palette.len() as i32] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            for value in rect {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            let origin = extents[page];
            let opacity = run.opacity.to_bits() as i32;
            for value in [origin[0] as i32, origin[1] as i32, opacity, 0] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            let normal_target = if finish.lit() { 1.0 } else { 0.0 };
            let (floor, wrap) = run.light.unwrap_or((0.0, 0.0));
            for value in [cutoff, floor, normal_target, wrap] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            let viewport = target.viewport;
            for value in [
                viewport.x as f32,
                viewport.y as f32,
                viewport.width as f32,
                viewport.height as f32,
            ] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            for row in view_to_world {
                for value in [row.x, row.y, row.z, 0.0] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            for colour in palette {
                let display =
                    colour.map(|value| crate::effects::linear_srgb(value.clamp(0.0, 1.0)));
                for value in [
                    colour[0], colour[1], colour[2], 1.0, display[0], display[1], display[2], 1.0,
                ] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            gpu.queue.write_buffer(&binding.grid, 0, &bytes);
        }
        self.counts.layer_bytes = self.layers.iter().map(|layer| layer.bytes).sum();
        self.bindings_used = self.bindings_used.max(runs.len());

        // With occlusion culling, the view's depth as its opaque pass left it
        // (the world and the figures' cores) reduced to a pyramid, which the
        // runs whose layers are tested against the world test their splats
        // against. A gridded run's layer is drawn untested.
        let tested = group_finishes.iter().any(Finish::tested);
        let occluded = match target.occlusion.filter(|_| tested) {
            Some(occlusion) => {
                let (_, levels) = self.pyramid.build(
                    gpu,
                    encoder,
                    occlusion,
                    (target.depth, target.samples),
                    target.viewport,
                    OCCLUSION_BLOCK,
                    self.pyramid_timer.as_ref().filter(|_| !self.timed),
                );
                let pipelines = self.pipelines.as_ref().expect("checked above");
                let cached = &mut self.occluded;
                self.pyramid.occluders().map(|occluders| {
                    if cached
                        .as_ref()
                        .is_none_or(|(pyramid, _)| pyramid != occluders.pyramid)
                    {
                        *cached = Some((
                            occluders.pyramid.clone(),
                            occlusion_group(&gpu.device, pipelines, occluders.pyramid),
                        ));
                    }
                    (cached.as_ref().expect("made above").1.clone(), levels)
                })
            }
            None => {
                if target.occlusion.is_none() {
                    self.pyramid.release_depth();
                }
                None
            }
        };
        if occluded.is_some() && !self.timed {
            if let Some(timer) = &mut self.pyramid_timer {
                timer.resolve(encoder);
            }
        }

        // Every slot this view's dispatches read, written at once: for each
        // group its two sort passes, then its runs' sets.
        let viewport = target.viewport;
        let (width, height) = (viewport.width as f32, viewport.height as f32);
        let projection = target.camera.projection;
        let ortho = projection.z_axis.w == 0.0;
        let lens = [
            projection.x_axis.x * 0.5 * width,
            projection.y_axis.y * 0.5 * height,
            width,
            height,
        ];
        let view = target.camera.view.as_dmat4();
        let view_proj = target.camera.view_proj.as_dmat4();
        // NDC to the target's pixels as the pass rasterises them, jitter
        // included: where a Gaussian's centre is drawn.
        let pixels = [
            viewport.x as f32 + 0.5 * width,
            viewport.y as f32 + 0.5 * height,
            0.5 * width,
            -0.5 * height,
        ];
        // A point's offset from the previous camera to this frame's jittered
        // pixels, as the world's motion places it (`motion.wgsl`).
        let previous_pixels = target.motion.as_ref().map(|motion| {
            motion.to_pixels.as_dmat4()
                * motion.previous_view_proj.as_dmat4()
                * glam::DMat4::from_translation(-motion.previous_eye.as_dvec3())
        });
        let mut bytes = Vec::new();
        let mut offsets = Vec::with_capacity(groups.len());
        for (group, finish) in groups.iter().zip(&group_finishes) {
            let total: u32 = group.iter().map(|&run| totals[run]).sum();
            let blocks = total.div_ceil(TILE);
            let sort = bytes.len() as u32;
            // The compaction tallies a card run's survivors apart.
            let cards = u32::from(atlases[group[0]].is_some());
            for shift in SORT_SHIFTS {
                let mut slot = Vec::with_capacity(PARAMS_SLOT as usize);
                for value in [total, blocks, shift, cards] {
                    slot.extend_from_slice(&value.to_le_bytes());
                }
                slot.resize(PARAMS_SLOT as usize, 0);
                bytes.extend_from_slice(&slot);
            }
            let (lit, run_tested) = (finish.lit(), finish.tested());
            let mut sets = Vec::new();
            let mut first = 0u32;
            for &run in group {
                // A run's sort keys span its own depths, so a figure's
                // Gaussians keep the order they take in a run alone.
                let (near, far) = splat_runs[run].depth_range;
                let span = (far - near).max(1e-3);
                for (index, entry) in runs[run].iter().enumerate() {
                    let (set, draw) = (entry.set, entry.draw);
                    let flat = run_firsts[run] + index;
                    let (palette_first, previous_first) = palette_firsts[flat];
                    let model = draw.model.as_dmat4();
                    let previous_model = previous[flat]
                        .as_ref()
                        .map_or(model, |previous| previous.model.as_dmat4());
                    let flag = |on: bool| if on { 1.0 } else { 0.0 };
                    // A skinned set's palette in rows of four floats, three a
                    // joint; its Gaussians stand in bind space without one.
                    let skinned = set.joint_bounds.is_some() && !draw.palette.is_empty();
                    let [r, g, b] = draw.multiplier;
                    let color_set = set.color_set(draw.color_set);
                    let slot = ProjectSlot {
                        model_view: view * model,
                        clip_from_model: view_proj * model,
                        previous_pixels: previous_pixels
                            .map_or(DMat4::IDENTITY, |to| to * previous_model),
                        lens,
                        depth: [near, 1.0 / span, flag(ortho), flag(lit)],
                        range: [
                            first,
                            set.count,
                            u32::from(first == 0),
                            match (lit && color_set.albedo, draw.material) {
                                (false, _) => 0,
                                (true, false) => 1,
                                (true, true) => 2,
                            },
                        ],
                        skin: [
                            palette_first,
                            u32::from(skinned),
                            previous_first,
                            u32::from(previous_pixels.is_some()),
                        ],
                        tint: [r, g, b, draw.fade_weight],
                        pixels,
                        groups: draw.groups,
                        surface_bias: draw.surface_bias,
                        occlusion: match &occluded {
                            Some((_, levels)) if run_tested => [
                                OCCLUSION_BLOCK as f32,
                                *levels as f32,
                                viewport.x as f32,
                                viewport.y as f32,
                            ],
                            _ => [0.0; 4],
                        },
                        color_set: color_set.first,
                        card_level_bias: target.card_level_bias,
                    };
                    sets.push((run, index, bytes.len() as u32));
                    bytes.extend_from_slice(&slot.bytes());
                    first += set.count;
                }
            }
            offsets.push((sort, sets, total, blocks));
        }
        gpu.queue.write_buffer(&self.params, 0, &bytes);
        if !palettes.is_empty() {
            let palette_bytes: Vec<u8> = palettes.iter().flat_map(|v| v.to_le_bytes()).collect();
            gpu.queue.write_buffer(&self.palettes, 0, &palette_bytes);
        }

        self.tally.begin_view(encoder);
        let pipelines = self.pipelines.as_ref().expect("checked above");
        let buffers = self.run.as_ref().expect("ensured above");
        let timer = self.timer.as_ref().filter(|_| !self.timed);
        for (index, (group, (sort, sets, total, blocks))) in groups.iter().zip(&offsets).enumerate()
        {
            let atlas = atlases[group[0]];
            encoder.clear_buffer(&buffers.args, 0, None);
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("render-wgpu splats project and sort"),
                    timestamp_writes: timer
                        .filter(|_| index == 0)
                        .and_then(|timer| timer.compute_writes_between(true, false)),
                });
                pass.set_pipeline(if atlas.is_some() {
                    &pipelines.project_card
                } else {
                    &pipelines.project
                });
                let unoccluded = self.unoccluded.as_ref().expect("made with the pipelines");
                pass.set_bind_group(
                    2,
                    occluded.as_ref().map_or(unoccluded, |(group, _)| group),
                    &[],
                );
                for &(run, set, offset) in sets {
                    let set = runs[run][set].set;
                    pass.set_bind_group(0, &buffers.project_group, &[offset]);
                    pass.set_bind_group(1, &set.group, &[]);
                    pass.dispatch_workgroups(set.count.div_ceil(WORKGROUP).max(1), 1, 1);
                }
                // The visible keys, in slot order, are the sort's input;
                // the sort runs over as many blocks as they fill.
                pass.set_bind_group(0, &buffers.compact_group, &[*sort]);
                pass.set_pipeline(&pipelines.compact_count);
                pass.dispatch_workgroups(*blocks, 1, 1);
                pass.set_pipeline(&pipelines.compact_scan);
                pass.dispatch_workgroups(1, 1, 1);
                pass.set_pipeline(&pipelines.compact_scatter);
                pass.dispatch_workgroups(*blocks, 1, 1);
                for (step, group) in buffers.sort_groups.iter().enumerate() {
                    pass.set_bind_group(0, group, &[sort + step as u32 * PARAMS_SLOT as u32]);
                    pass.set_pipeline(&pipelines.sort_count);
                    pass.dispatch_workgroups_indirect(&buffers.dispatches, 0);
                    pass.set_pipeline(&pipelines.scan_local);
                    pass.dispatch_workgroups_indirect(&buffers.dispatches, 16);
                    pass.set_pipeline(&pipelines.scan_sums);
                    pass.dispatch_workgroups(1, 1, 1);
                    pass.set_pipeline(&pipelines.scan_add);
                    pass.dispatch_workgroups_indirect(&buffers.dispatches, 16);
                    pass.set_pipeline(&pipelines.sort_scatter);
                    pass.dispatch_workgroups_indirect(&buffers.dispatches, 0);
                }
            }
            let layer = &self.layers[index];
            let finish = group_finishes[index];
            let kept = finish.keeps_surface();
            let draw = &self.draws[&(
                target.samples,
                finish.depth_tested(),
                kept.then_some(motion),
                finish.lit(),
                atlas.is_some(),
            )];
            let attachments = [
                Some(wgpu::RenderPassColorAttachment {
                    view: &layer.color,
                    depth_slice: None,
                    resolve_target: layer.resolve.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &layer.surface,
                    depth_slice: None,
                    resolve_target: layer.surface_resolve.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                layer
                    .normal
                    .as_ref()
                    .map(|(view, resolve)| wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: resolve.as_ref(),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                layer
                    .material
                    .as_ref()
                    .map(|(view, resolve)| wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: resolve.as_ref(),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
            ];
            // A lit run's normal and material targets.
            let targets = 1 + usize::from(kept) + 2 * usize::from(kept && finish.lit());
            // A smooth see-through figure's base meshes write their depth
            // into a copy of the view's, which its Gaussians are tested
            // against, so the view's depth stays as the world left it.
            let copied = match (finish, &layer.base_depth) {
                (Finish::Smooth { based: true, .. }, Some(depth)) => {
                    let source = target.depth.texture();
                    encoder.copy_texture_to_texture(
                        source.as_image_copy(),
                        depth.texture().as_image_copy(),
                        source.size(),
                    );
                    Some(depth)
                }
                _ => None,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu splat layer"),
                color_attachments: &attachments[..targets],
                // A gridded layer's base meshes write a depth of its own; a
                // grid without them tests none, though its layer may keep the
                // depth of an earlier frame's page that had them.
                depth_stencil_attachment: match finish {
                    Finish::Grid { based: false, .. } => None,
                    Finish::Grid { based: true, .. } => layer.base_depth.as_ref().map(|depth| {
                        wgpu::RenderPassDepthStencilAttachment {
                            view: depth,
                            depth_ops: Some(wgpu::Operations {
                                load: crate::depth::CLEAR,
                                store: wgpu::StoreOp::Discard,
                            }),
                            stencil_ops: None,
                        }
                    }),
                    _ if copied.is_some() => {
                        copied.map(|depth| wgpu::RenderPassDepthStencilAttachment {
                            view: depth,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Discard,
                            }),
                            stencil_ops: None,
                        })
                    }
                    _ => Some(wgpu::RenderPassDepthStencilAttachment {
                        view: target.depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                },
                timestamp_writes: timer
                    .filter(|_| index + 1 == groups.len())
                    .and_then(|timer| timer.render_writes_between(false, true)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // A gridded page draws as the view would, moved by whole pixels
            // to where its layer stands.
            let origin = extents[index];
            pass.set_viewport(
                viewport.x as f32 - origin[0] as f32,
                viewport.y as f32 - origin[1] as f32,
                width,
                height,
                0.0,
                1.0,
            );
            // The base meshes first, writing the depth the Gaussians are
            // tested against.
            for &run in group {
                let Some(meshes) = base_groups.get(run).filter(|groups| !groups.is_empty()) else {
                    continue;
                };
                let lit = finish.lit();
                pass.set_pipeline(&self.bases[&(target.samples, kept, motion || lit, lit)]);
                for (base, group) in splat_runs[run].base.iter().zip(meshes) {
                    pass.set_bind_group(0, group, &[]);
                    pass.set_vertex_buffer(0, base.mesh.vertex_slice());
                    pass.set_index_buffer(base.mesh.indices.slice(), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..base.mesh.cpu.index_count() as u32, 0, 0..1);
                }
            }
            pass.set_pipeline(draw);
            pass.set_bind_group(0, &buffers.draw_group, &[]);
            if let Some(atlas) = atlas {
                pass.set_bind_group(1, &atlas.group, &[]);
            }
            pass.draw_indirect(&buffers.args, 0);
            drop(pass);
            self.counts.runs += 1;
            if atlas.is_some() {
                self.counts.cards += u64::from(*total);
            } else {
                self.counts.gaussians += u64::from(*total);
            }
        }
        self.tally.end_view(encoder);
        if !self.timed {
            if let Some(timer) = &mut self.timer {
                timer.resolve(encoder);
            }
            self.timed = true;
        }
    }

    /// Instances a view drew in its runs.
    pub fn drew_instances(&mut self, count: u32) {
        self.counts.instances += count;
    }

    /// After the encoder holding a view's runs was submitted.
    pub fn submitted(&mut self) {
        for timer in [&mut self.timer, &mut self.pyramid_timer]
            .into_iter()
            .flatten()
        {
            timer.submitted();
        }
    }

    /// Composite run `run` of the view's last [`Self::encode_runs`] into a
    /// pass drawing into `format` (the frame's bind group in group 0).
    pub fn draw_composite(&self, pass: &mut wgpu::RenderPass<'_>, format: ColorTarget, run: usize) {
        let (Some(pipelines), Some(Some((_, group))), Some(finish)) = (
            self.composites
                .get(&(format, self.before_sea && !format.submerged)),
            self.pages
                .get(run)
                .and_then(|page| page.and(self.bindings.get(run)))
                .map(|binding| binding.group.as_ref()),
            self.finishes.get(run),
        ) else {
            return;
        };
        // A lit run's colour and blocks come from `splat_light.wgsl`; its
        // depth and motion as an unlit run's.
        let lit = finish
            .lit()
            .then(|| {
                let tested = self.before_sea && !format.submerged;
                self.lit_composites.get(&(format, tested, self.held))
            })
            .flatten();
        if finish.lit() && lit.is_none() {
            return;
        }
        let (colour, grid, grid_through) = match lit {
            Some([colour, grid, grid_through]) => (colour, grid, grid_through),
            None => (&pipelines[0], &pipelines[2], &pipelines[3]),
        };
        let grid = if finish.see_through() {
            grid_through
        } else {
            grid
        };
        pass.set_bind_group(1, group, &[]);
        match *finish {
            Finish::Smooth { .. } => {
                pass.set_pipeline(colour);
                pass.draw(0..3, 0..1);
                // A see-through layer leaves the view's depth and motion as
                // the world left them.
                if finish.keeps_surface() && !finish.see_through() && !format.submerged {
                    pass.set_pipeline(&pipelines[1]);
                    pass.draw(0..3, 0..1);
                }
            }
            Finish::Grid {
                scissor: [x, y, width, height],
                ..
            } => {
                pass.set_scissor_rect(x, y, width, height);
                pass.set_pipeline(grid);
                pass.draw(0..3, 0..1);
                let viewport = self.viewport;
                pass.set_scissor_rect(viewport.x, viewport.y, viewport.width, viewport.height);
            }
            Finish::Off => {}
        }
    }

    /// Where `entry` stood in the frame that drew motion before `frame`, or
    /// where it stands now when that frame did not draw it; this frame's
    /// placing is kept for the next.
    fn previous_placed(&mut self, entry: &RunSet<'_>, frame: u64) -> Placed {
        let current = Placed {
            model: entry.draw.model,
            palette: entry.draw.palette.clone(),
        };
        match self.history.get_mut(&entry.key) {
            // An earlier view of this frame kept it.
            Some(history) if history.frame == frame => history.previous.clone(),
            Some(history) if history.frame + 1 == frame => {
                history.previous = std::mem::replace(&mut history.current, current);
                history.frame = frame;
                history.previous.clone()
            }
            _ => {
                self.history.insert(
                    entry.key,
                    History {
                        frame,
                        current: current.clone(),
                        previous: current.clone(),
                    },
                );
                current
            }
        }
    }

    /// Frames no longer draw motion: no placings are kept.
    pub fn forget_history(&mut self) {
        self.history.clear();
    }

    fn ensure_params(&mut self, device: &wgpu::Device, slots: u64) {
        if slots <= self.params_slots {
            return;
        }
        self.params_slots = slots.next_power_of_two();
        self.params = params_buffer(device, self.params_slots);
        // The run's bind groups name the old buffer.
        self.run = None;
    }

    fn ensure_palettes(&mut self, device: &wgpu::Device, bytes: u64) {
        if bytes <= self.palette_bytes {
            return;
        }
        self.palette_bytes = bytes.next_power_of_two();
        self.palettes = palette_buffer(device, self.palette_bytes);
        // The run's bind groups name the old buffer.
        self.run = None;
    }

    /// Run buffers for `splats` splats whose projected records take
    /// `projected_bytes`, which the callers keep within the device's
    /// storage binding ([`run_room`]). Whether they are ready: they are
    /// not, and the run there was stays, when the device has no memory for
    /// them.
    fn ensure_run(&mut self, gpu: &Gpu, splats: u32, projected_bytes: u64) -> bool {
        if self
            .run
            .as_ref()
            .is_some_and(|run| run.capacity >= splats && run.projected_bytes >= projected_bytes)
        {
            return true;
        }
        let device = &gpu.device;
        let pipelines = self.pipelines.as_ref().expect("a device that draws splats");
        // Grown together, so neither shrinks the other's room.
        let (splats, projected_bytes) = match &self.run {
            Some(run) => (
                splats.max(run.capacity),
                projected_bytes.max(run.projected_bytes),
            ),
            None => (splats, projected_bytes),
        };
        let capacity = splats.next_power_of_two().max(TILE);
        // Rounded up within the binding, which holds the records.
        let projected_bytes = projected_bytes
            .next_power_of_two()
            .max(u64::from(capacity) * PROJECTED_BYTES)
            .min(gpu.storage_binding_bytes() & !3)
            .max(projected_bytes);
        let blocks = capacity.div_ceil(TILE);
        let storage = |label: &str, bytes: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes,
                usage: wgpu::BufferUsages::STORAGE | usage,
                mapped_at_creation: false,
            })
        };
        let words = u64::from(capacity) * 4;
        // Readable, so a test can compare the sort with the CPU's.
        let readable = wgpu::BufferUsages::COPY_SRC;
        // Out of memory is a wgpu error, which panics outside an error
        // scope (`gpu.rs`): the splats that need the run draw nothing.
        let made = crate::gpu::allocating(device, || {
            [
                storage(
                    "render-wgpu splats projected",
                    projected_bytes,
                    wgpu::BufferUsages::empty(),
                ),
                storage("render-wgpu splat keys", words, readable),
                storage("render-wgpu splat keys sorted", words, readable),
                storage("render-wgpu splat values", words, readable),
                storage("render-wgpu splat values sorted", words, readable),
                storage(
                    "render-wgpu splat digit counts",
                    u64::from(DIGITS * blocks) * 4,
                    wgpu::BufferUsages::empty(),
                ),
            ]
        });
        let [projected, keys_0, keys_1, values_0, values_1, counts] = match made {
            Ok(made) => made,
            Err(error) => {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| {
                    crate::gpu::report(&format!(
                        "render-wgpu: a splat run of {capacity} could not be made, and its splats draw nothing: {error}"
                    ));
                });
                return false;
            }
        };
        let keys = [keys_0, keys_1];
        let values = [values_0, values_1];
        let sums = storage(
            "render-wgpu splat digit sums",
            u64::from(TILE) * 4,
            wgpu::BufferUsages::empty(),
        );
        let args = storage(
            "render-wgpu splat draw",
            16,
            wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST | readable,
        );
        // The splats the compaction kept and their blocks (and the frame's
        // tally, `Tally`), and the sort's dispatches by blocks and by groups.
        let sizes = &self.tally.counter;
        let dispatches = storage(
            "render-wgpu splat sort dispatches",
            32,
            wgpu::BufferUsages::INDIRECT,
        );
        let params = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.params,
            offset: 0,
            size: wgpu::BufferSize::new(PARAMS_SLOT),
        });
        fn entry(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource }
        }
        let project_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu splats project"),
            layout: &pipelines.project_layout,
            entries: &[
                entry(0, params.clone()),
                entry(1, projected.as_entire_binding()),
                entry(2, keys[1].as_entire_binding()),
                entry(3, values[1].as_entire_binding()),
                entry(4, args.as_entire_binding()),
                entry(5, self.palettes.as_entire_binding()),
            ],
        });
        let compact_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu splats compact"),
            layout: &pipelines.compact_layout,
            entries: &[
                entry(10, params.clone()),
                entry(11, keys[1].as_entire_binding()),
                entry(12, values[1].as_entire_binding()),
                entry(13, keys[0].as_entire_binding()),
                entry(14, values[0].as_entire_binding()),
                entry(15, counts.as_entire_binding()),
                entry(18, args.as_entire_binding()),
                entry(22, sizes.as_entire_binding()),
                entry(23, dispatches.as_entire_binding()),
            ],
        });
        let sort_group = |from: usize, to: usize| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu splats sort"),
                layout: &pipelines.sort_layout,
                entries: &[
                    entry(10, params.clone()),
                    entry(11, keys[from].as_entire_binding()),
                    entry(12, values[from].as_entire_binding()),
                    entry(13, keys[to].as_entire_binding()),
                    entry(14, values[to].as_entire_binding()),
                    entry(15, counts.as_entire_binding()),
                    entry(16, sums.as_entire_binding()),
                    entry(17, sizes.as_entire_binding()),
                ],
            })
        };
        let sort_groups = [sort_group(0, 1), sort_group(1, 0)];
        let draw_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu splats draw"),
            layout: &pipelines.draw_layout,
            entries: &[
                entry(20, projected.as_entire_binding()),
                // Two passes sort the keys back into the first pair.
                entry(21, values[0].as_entire_binding()),
            ],
        });
        self.run_generation += 1;
        self.run = Some(RunBuffers {
            capacity,
            projected_bytes,
            projected,
            keys: keys[0].clone(),
            values: values[0].clone(),
            args,
            dispatches,
            project_group,
            compact_group,
            sort_groups,
            draw_group,
        });
        true
    }

    /// The layer's draw at `samples`, tested against the world's depth or
    /// not, keeping its surface, with or without motion, when `surface` is
    /// some.
    /// Ready each run's base meshes to draw in its layer (none in a run
    /// drawn nowhere): their pipeline, a gridded layer's depth, and each
    /// mesh's uniform and group, by run.
    fn prepare_bases(
        &mut self,
        gpu: &Gpu,
        splat_runs: &[SplatRun<'_>],
        target: &SplatTarget<'_>,
        motion: bool,
    ) -> Vec<Vec<wgpu::BindGroup>> {
        let device = &gpu.device;
        let drawn =
            |run: &SplatRun<'_>, finish: &Finish| !run.base.is_empty() && *finish != Finish::Off;
        let mut count = 0;
        for (index, (run, finish)) in splat_runs.iter().zip(self.finishes.clone()).enumerate() {
            if !drawn(run, &finish) {
                continue;
            }
            count += run.base.len() as u64;
            let lit = finish.lit();
            self.ensure_base(
                device,
                target.samples,
                finish.keeps_surface(),
                motion || lit,
                lit,
            );
            let Some(page) = self.pages[index] else {
                continue;
            };
            let layer = &mut self.layers[page];
            let own_depth = matches!(
                finish,
                Finish::Grid { .. } | Finish::Smooth { based: true, .. }
            );
            if own_depth && layer.base_depth.is_none() {
                let (width, height, samples, ..) = layer.size;
                layer.bytes += u64::from(width) * u64::from(height) * u64::from(samples) * 4;
                layer.base_depth = Some(
                    device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some("render-wgpu splat base depth"),
                            size: wgpu::Extent3d {
                                width,
                                height,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: samples,
                            dimension: wgpu::TextureDimension::D2,
                            format: DEPTH_FORMAT,
                            // A smooth layer's is a copy of the view's.
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                | wgpu::TextureUsages::COPY_DST,
                            view_formats: &[],
                        })
                        .create_view(&Default::default()),
                );
            }
        }
        if count == 0 {
            return Vec::new();
        }
        if count > self.base_slots {
            self.base_slots = count.next_power_of_two();
            self.base_uniforms = base_buffer(device, self.base_slots);
        }
        let pipelines = self.pipelines.as_ref().expect("a device that draws splats");
        let blank = (&pipelines.base_blank, &pipelines.atlas_sampler);
        let mut bytes: Vec<u8> = Vec::with_capacity((count * BASE_SLOT) as usize);
        let mut groups = Vec::with_capacity(splat_runs.len());
        for (run, finish) in splat_runs.iter().zip(&self.finishes) {
            let mut run_groups = Vec::new();
            for base in run.base.iter().filter(|_| drawn(run, finish)) {
                let offset = bytes.len() as u64;
                for matrix in [target.camera.view_proj, target.camera.view, base.model] {
                    bytes.extend(matrix.to_cols_array().iter().flat_map(|v| v.to_le_bytes()));
                }
                let [r, g, b] = base.color;
                let textured = if base.texture.is_some() { 1.0 } else { 0.0 };
                let (strength, packed) =
                    base.occlusion.map_or((0.0, 0.0), |(_, strength, packed)| {
                        (strength, if packed { 1.0 } else { 0.0 })
                    });
                for value in [
                    r,
                    g,
                    b,
                    textured,
                    base.roughness,
                    base.metalness,
                    strength,
                    packed,
                ] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                bytes.resize((offset + BASE_SLOT) as usize, 0);
                let (view, sampler) = base.texture.unwrap_or(blank);
                let (occlusion, occlusion_sampler) =
                    base.occlusion.map_or(blank, |(texture, ..)| texture);
                run_groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu splat base"),
                    layout: &pipelines.base_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &self.base_uniforms,
                                offset,
                                size: wgpu::BufferSize::new(BASE_BYTES),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(occlusion),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(occlusion_sampler),
                        },
                    ],
                }));
            }
            groups.push(run_groups);
        }
        gpu.queue.write_buffer(&self.base_uniforms, 0, &bytes);
        groups
    }

    /// A base mesh's draw into a layer that keeps its surface or not, wide
    /// or not, lit or not: double-sided, opaque, writing its depth.
    fn ensure_base(
        &mut self,
        device: &wgpu::Device,
        samples: u32,
        kept: bool,
        wide: bool,
        lit: bool,
    ) {
        let pipelines = self.pipelines.as_ref().expect("a device that draws splats");
        self.bases
            .entry((samples, kept, wide, lit))
            .or_insert_with(|| {
                let normal = kept && lit;
                let solid = |format| wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                };
                let targets = [
                    Some(solid(LAYER_FORMAT)),
                    kept.then(|| solid(surface_format(wide))),
                    normal.then(|| solid(NORMAL_FORMAT)),
                    normal.then(|| solid(MATERIAL_FORMAT)),
                ];
                let fragment = match (kept, lit) {
                    (false, _) => "fs_base_colour",
                    (true, false) => "fs_base",
                    (true, true) => "fs_base_lit",
                };
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("render-wgpu splat base"),
                    layout: Some(&pipelines.base_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &pipelines.base_module,
                        entry_point: Some("vs_base"),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: (crate::pipelines::VERTEX_FLOATS * 4) as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &crate::pipelines::MESH_ATTRIBUTES,
                        })],
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(crate::depth::NO_FARTHER),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &pipelines.base_module,
                        entry_point: Some(fragment),
                        compilation_options: Default::default(),
                        targets: &targets[..1 + usize::from(kept) + 2 * usize::from(normal)],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            });
    }

    fn ensure_draw(
        &mut self,
        device: &wgpu::Device,
        samples: u32,
        tested: bool,
        surface: Option<bool>,
        lit: bool,
        cards: bool,
    ) {
        let pipelines = self.pipelines.as_ref().expect("a device that draws splats");
        self.draws
            .entry((samples, tested, surface, lit, cards))
            .or_insert_with(|| {
                let (module, layout, vertex, fragment) = if cards {
                    (
                        &pipelines.cards_module,
                        &pipelines.card_draw_pipeline_layout,
                        "vs_card",
                        match (surface, lit) {
                            (None, _) => "fs_card_colour",
                            (Some(_), false) => "fs_card",
                            (Some(false), true) => "fs_card_lit",
                            (Some(true), true) => "fs_card_lit_motion",
                        },
                    )
                } else {
                    (
                        &pipelines.module,
                        &pipelines.draw_pipeline_layout,
                        "vs_splat",
                        match (surface, lit) {
                            (None, _) => "fs_splat_colour",
                            (Some(_), false) => "fs_splat",
                            (Some(false), true) => "fs_splat_lit",
                            (Some(true), true) => "fs_splat_lit_motion",
                        },
                    )
                };
                let colour = Some(wgpu::ColorTargetState {
                    format: LAYER_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                });
                let blended = |format| wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                };
                // A lit run keeps its normal and occlusion in a target of
                // its own, and its roughness and metalness in another.
                let normal = lit && surface.is_some();
                let targets = [
                    colour,
                    surface.map(|motion| blended(surface_format(motion || lit))),
                    normal.then(|| blended(NORMAL_FORMAT)),
                    normal.then(|| blended(MATERIAL_FORMAT)),
                ];
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("render-wgpu splat layer"),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some(vertex),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleStrip,
                        ..Default::default()
                    },
                    // An untested layer (a grid's without base meshes) has
                    // no depth.
                    depth_stencil: tested.then(|| wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(crate::depth::NO_FARTHER),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some(fragment),
                        compilation_options: Default::default(),
                        targets: &targets
                            [..1 + usize::from(surface.is_some()) + 2 * usize::from(normal)],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            });
    }

    /// A layer for each group, `layers[i]` for group `i`: the smallest one
    /// that will do ([`fitting`]), the larger groups choosing first, or a
    /// new one. The rest stand behind them.
    fn ready_layers(
        &mut self,
        device: &wgpu::Device,
        finishes: &[Finish],
        extents: &[[u32; 4]],
        target: &SplatTarget<'_>,
        motion: bool,
    ) {
        let mut free = std::mem::take(&mut self.layers);
        let mut order: Vec<usize> = (0..finishes.len()).collect();
        order.sort_by_key(|&group| std::cmp::Reverse(extents[group][2] * extents[group][3]));
        let mut taken: Vec<Option<Layer>> = finishes.iter().map(|_| None).collect();
        for group in order {
            let finish = finishes[group];
            let page = matches!(finish, Finish::Grid { .. });
            let extent = (extents[group][2], extents[group][3]);
            // Its surface is RGBA16F with motion or a lit run's normal.
            let kind = (target.samples, motion || finish.lit(), finish.lit());
            let made = if page {
                page_size(extent, (target.width, target.height))
            } else {
                extent
            };
            let mut layer = match fitting(&free, page, extent, made, kind) {
                Some(found) => free.swap_remove(found),
                None => {
                    // One of the view's size that this frame has not drawn
                    // to gives way to it: they are the largest.
                    free.retain(|layer| layer.page || layer.drawn == self.frame);
                    self.make_layer(device, page, (made.0, made.1, kind.0, kind.1, kind.2))
                }
            };
            layer.drawn = self.frame;
            taken[group] = Some(layer);
        }
        self.layers = taken.into_iter().flatten().chain(free).collect();
    }

    /// A layer of `size`: width, height, samples, whether its surface is
    /// RGBA16F, and whether it has a normal and a material target.
    fn make_layer(
        &mut self,
        device: &wgpu::Device,
        page: bool,
        size: (u32, u32, u32, bool, bool),
    ) -> Layer {
        let texture = |samples: u32, format: wgpu::TextureFormat, label: &str| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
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
        let color = texture(size.2, LAYER_FORMAT, "render-wgpu splat layer");
        let resolve =
            (size.2 > 1).then(|| texture(1, LAYER_FORMAT, "render-wgpu splat layer resolved"));
        let surface = texture(size.2, surface_format(size.3), "render-wgpu splat surface");
        let surface_resolve = (size.2 > 1).then(|| {
            texture(
                1,
                surface_format(size.3),
                "render-wgpu splat surface resolved",
            )
        });
        let normal = size.4.then(|| {
            (
                texture(size.2, NORMAL_FORMAT, "render-wgpu splat normal"),
                (size.2 > 1)
                    .then(|| texture(1, NORMAL_FORMAT, "render-wgpu splat normal resolved")),
            )
        });
        let material = size.4.then(|| {
            (
                texture(size.2, MATERIAL_FORMAT, "render-wgpu splat material"),
                (size.2 > 1)
                    .then(|| texture(1, MATERIAL_FORMAT, "render-wgpu splat material resolved")),
            )
        });
        let pixels = u64::from(size.0) * u64::from(size.1);
        let bytes_of = |format: wgpu::TextureFormat| {
            let texel = u64::from(format.block_copy_size(None).unwrap_or(0));
            // Multisampled, and its resolve.
            pixels * texel * (u64::from(size.2) + u64::from(size.2 > 1))
        };
        let bytes = bytes_of(LAYER_FORMAT)
            + bytes_of(surface_format(size.3))
            + if size.4 {
                bytes_of(NORMAL_FORMAT) + bytes_of(MATERIAL_FORMAT)
            } else {
                0
            };
        self.layer_serial += 1;
        self.counts.layers_made += 1;
        Layer {
            size,
            bytes,
            color,
            resolve,
            surface,
            surface_resolve,
            normal,
            material,
            base_depth: None,
            serial: self.layer_serial,
            page,
            drawn: self.frame,
        }
    }
}

/// A composite pipeline into `format`: `vs_composite` and the fragment
/// `entry` of `module` (labelled), inside the blended pass, testing its
/// depth with `depth`'s compare and writing it if `depth` says so, or
/// neither without one.
#[allow(clippy::too_many_arguments, reason = "one pipeline's states")]
fn composite_pipeline(
    device: &wgpu::Device,
    (pipelines, layout): (&Pipelines, &wgpu::PipelineLayout),
    format: ColorTarget,
    (label, module): (&str, &wgpu::ShaderModule),
    entry: &str,
    depth: Option<(wgpu::CompareFunction, bool)>,
    color: wgpu::ColorTargetState,
    motion_write: MotionWrite,
) -> wgpu::RenderPipeline {
    let draws = !color.write_mask.is_empty();
    let mut targets = format.targets(color, motion_write);
    // One that writes the depth alone leaves the finish nothing.
    if draws {
        targets = crate::target::leaving_fog(format, targets);
    }
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &pipelines.module,
            entry_point: Some("vs_composite"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        // Inside the blended pass, whose depth only a grid's blocks test
        // (each pixel of a block against what stands there): the layer was
        // tested against it.
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(depth.is_some_and(|(_, write)| write)),
            depth_compare: Some(
                depth.map_or(wgpu::CompareFunction::Always, |(compare, _)| compare),
            ),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: format.multisample(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        module: wgpu::ShaderModule,
        light_module: wgpu::ShaderModule,
        cards_module: wgpu::ShaderModule,
        base_module: wgpu::ShaderModule,
        frame_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let storage = |binding: u32, read_only: bool, visibility: wgpu::ShaderStages| {
            wgpu::BindGroupLayoutEntry {
                binding,
                visibility,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }
        };
        let params = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(PARAMS_SLOT),
            },
            count: None,
        };
        let compute = wgpu::ShaderStages::COMPUTE;
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let project_layout = layout(
            "render-wgpu splats project",
            &[
                params(0),
                storage(1, false, compute),
                storage(2, false, compute),
                storage(3, false, compute),
                storage(4, false, compute),
                storage(5, true, compute),
            ],
        );
        let gaussian_layout = layout(
            "render-wgpu splat gaussians",
            &[storage(0, true, compute), storage(1, true, compute)],
        );
        let sort_layout = layout(
            "render-wgpu splats sort",
            &[
                params(10),
                storage(11, true, compute),
                storage(12, true, compute),
                storage(13, false, compute),
                storage(14, false, compute),
                storage(15, false, compute),
                storage(16, false, compute),
                storage(17, true, compute),
            ],
        );
        let compact_layout = layout(
            "render-wgpu splats compact",
            &[
                params(10),
                storage(11, true, compute),
                storage(12, true, compute),
                storage(13, false, compute),
                storage(14, false, compute),
                storage(15, false, compute),
                storage(18, false, compute),
                storage(22, false, compute),
                storage(23, false, compute),
            ],
        );
        let draw_layout = layout(
            "render-wgpu splats draw",
            &[
                storage(20, true, wgpu::ShaderStages::VERTEX),
                storage(21, true, wgpu::ShaderStages::VERTEX),
            ],
        );
        let layer_texture = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let atlas_layout = layout(
            "render-wgpu splat card atlas",
            &[
                wgpu::BindGroupLayoutEntry {
                    binding: 40,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 41,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 42,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        );
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("render-wgpu splat card atlas"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let composite_layout = layout(
            "render-wgpu splat composite",
            &[
                layer_texture(30),
                layer_texture(31),
                storage(32, true, wgpu::ShaderStages::FRAGMENT),
                layer_texture(33),
                layer_texture(34),
            ],
        );
        let pipeline_layout = |label: &str, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let occlusion_layout = layout(
            "render-wgpu splats occlusion",
            &[crate::occlusion::pyramid_entry(0)],
        );
        let project_pipeline_layout = pipeline_layout(
            "render-wgpu splats project",
            &[
                Some(&project_layout),
                Some(&gaussian_layout),
                Some(&occlusion_layout),
            ],
        );
        let sort_pipeline_layout =
            pipeline_layout("render-wgpu splats sort", &[Some(&sort_layout)]);
        let compact_pipeline_layout =
            pipeline_layout("render-wgpu splats compact", &[Some(&compact_layout)]);
        let draw_pipeline_layout =
            pipeline_layout("render-wgpu splats draw", &[Some(&draw_layout)]);
        let card_draw_pipeline_layout = pipeline_layout(
            "render-wgpu splat cards draw",
            &[Some(&draw_layout), Some(&atlas_layout)],
        );
        let composite_pipeline_layout = pipeline_layout(
            "render-wgpu splat composite",
            &[Some(frame_layout), Some(&composite_layout)],
        );
        let kernel_of =
            |module: &wgpu::ShaderModule, layout: &wgpu::PipelineLayout, entry: &str| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(layout),
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            };
        let kernel = |layout: &wgpu::PipelineLayout, entry: &str| kernel_of(&module, layout, entry);
        let project = kernel(&project_pipeline_layout, "cs_project");
        let project_card = kernel_of(&cards_module, &project_pipeline_layout, "cs_project_card");
        let sort_count = kernel(&sort_pipeline_layout, "cs_sort_count");
        let scan_local = kernel(&sort_pipeline_layout, "cs_scan_local");
        let scan_sums = kernel(&sort_pipeline_layout, "cs_scan_sums");
        let scan_add = kernel(&sort_pipeline_layout, "cs_scan_add");
        let sort_scatter = kernel(&sort_pipeline_layout, "cs_sort_scatter");
        let compact_count = kernel(&compact_pipeline_layout, "cs_compact_count");
        let compact_scan = kernel(&compact_pipeline_layout, "cs_compact_scan");
        let compact_scatter = kernel(&compact_pipeline_layout, "cs_compact_scatter");
        let base_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu splat base"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(BASE_BYTES),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let base_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu splat base"),
            bind_group_layouts: &[Some(&base_layout)],
            immediate_size: 0,
        });
        let base_blank = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("render-wgpu splat base untextured"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            project_layout,
            gaussian_layout,
            sort_layout,
            compact_layout,
            occlusion_layout,
            draw_layout,
            composite_layout,
            draw_pipeline_layout,
            composite_pipeline_layout,
            module,
            light_module,
            traced_layout: None,
            cards_module,
            atlas_layout,
            card_draw_pipeline_layout,
            atlas_sampler,
            base_module,
            base_layout,
            base_pipeline_layout,
            base_blank,
            project,
            project_card,
            sort_count,
            scan_local,
            scan_sums,
            scan_add,
            sort_scatter,
            compact_count,
            compact_scan,
            compact_scatter,
        }
    }
}

/// The Gaussians and the cards a frame's runs kept (`splats.wgsl`
/// `Compacted::tally`), read back as a pass timer's stamps are: cleared
/// before the frame's first run, copied after each view's, and mapped at
/// the next frame. A frame with no runs kept none, so it reads as nothing
/// kept, and a readback from before it is dropped. The counters are the
/// third and fourth words of the buffer whose first two are the run's
/// compacted sizes.
struct Tally {
    counter: wgpu::Buffer,
    readback: CounterReadback,
    /// This frame drew runs, cleared the counters, and copied them.
    drew: bool,
    cleared: bool,
    copied: bool,
    /// The readback in flight is from before a frame that kept nothing.
    stale: bool,
    /// Gaussians, then cards.
    last: [u64; 2],
}

/// Where the counters stand in their buffer, and their bytes.
const TALLY_OFFSET: u64 = 8;
const TALLY_BYTES: u64 = 8;

impl Tally {
    fn new(device: &wgpu::Device) -> Self {
        let buffer = |label: &str, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            counter: buffer(
                "render-wgpu splat sizes",
                TALLY_OFFSET + TALLY_BYTES,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
            ),
            readback: CounterReadback::new(
                device,
                "render-wgpu splats tally readback",
                (TALLY_BYTES / 4) as usize,
            ),
            drew: false,
            cleared: false,
            copied: false,
            stale: false,
            last: [0; 2],
        }
    }

    /// At the start of a frame: map the last frame's copy, or take the
    /// counts it mapped to, without waiting; after a frame with no runs,
    /// nothing kept.
    fn collect(&mut self, gpu: &Gpu) {
        self.cleared = false;
        if !std::mem::take(&mut self.drew) {
            self.last = [0; 2];
            self.stale = self.readback.in_flight();
        }
        if std::mem::take(&mut self.copied) {
            self.readback.submitted();
            return;
        }
        if let Some(kept) = self.readback.take(&gpu.device) {
            if !self.stale {
                self.last = [u64::from(kept[0]), u64::from(kept[1])];
            }
        }
        self.stale &= self.readback.in_flight();
    }

    /// Before a view's runs: the frame's first clears the counters, unless
    /// the last copy is still being read.
    fn begin_view(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.drew = true;
        if !self.cleared && !self.readback.in_flight() {
            encoder.clear_buffer(&self.counter, TALLY_OFFSET, Some(TALLY_BYTES));
            self.cleared = true;
        }
    }

    /// After a view's runs: copy the frame's counts so far.
    fn end_view(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if self.cleared {
            self.readback.copy(encoder, &self.counter, TALLY_OFFSET);
            self.copied = true;
        }
    }
}

/// An atlas image as the cards sample it: as it is (`Rgba8Unorm`), then
/// its `levels`. Refused when the device cannot make a texture its size.
fn atlas_view(
    gpu: &Gpu,
    label: &str,
    (image, levels): (&DecodedImage, &[DecodedImage]),
) -> Result<wgpu::TextureView, String> {
    let texture = crate::gpu::allocating(&gpu.device, || {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1 + levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    })
    .map_err(|error| {
        format!("{label} could not be uploaded and its cards are left out: {error}")
    })?;
    for (level, image) in std::iter::once(image).chain(levels).enumerate() {
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                mip_level: level as u32,
                ..texture.as_image_copy()
            },
            &image.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
        );
    }
    Ok(texture.create_view(&Default::default()))
}

/// The projection's group 2 over a depth pyramid.
fn occlusion_group(
    device: &wgpu::Device,
    pipelines: &Pipelines,
    pyramid: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render-wgpu splats occlusion"),
        layout: &pipelines.occlusion_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: pyramid.as_entire_binding(),
        }],
    })
}

fn params_buffer(device: &wgpu::Device, slots: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu splat parameters"),
        size: slots * PARAMS_SLOT,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn palette_buffer(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu splat palettes"),
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// One set's projection parameters (`splats.wgsl` `Project`), a slot of
/// the parameters buffer.
struct ProjectSlot {
    model_view: DMat4,
    clip_from_model: DMat4,
    previous_pixels: DMat4,
    lens: [f32; 4],
    depth: [f32; 4],
    range: [u32; 4],
    skin: [u32; 4],
    tint: [f32; 4],
    pixels: [f32; 4],
    groups: GroupTints,
    surface_bias: f32,
    /// Tested against the view's depth pyramid, its levels and the target
    /// pixel its level 0 starts at (`splat_common.wgsl` `occlusion`).
    occlusion: [f32; 4],
    /// Where its colour set starts in its streams, 0 for the base
    /// (`ColorSet::first`).
    color_set: u32,
    /// A card run's level bias (`SplatTarget::card_level_bias`).
    card_level_bias: f32,
}

impl ProjectSlot {
    fn bytes(&self) -> Vec<u8> {
        let mut slot = Vec::with_capacity(PARAMS_SLOT as usize);
        push_matrix(&mut slot, &self.model_view);
        push_matrix(&mut slot, &self.clip_from_model);
        push_matrix(&mut slot, &self.previous_pixels);
        for value in self.lens.into_iter().chain(self.depth) {
            slot.extend_from_slice(&value.to_le_bytes());
        }
        for value in self.range.into_iter().chain(self.skin) {
            slot.extend_from_slice(&value.to_le_bytes());
        }
        for value in self.tint.into_iter().chain(self.pixels) {
            slot.extend_from_slice(&value.to_le_bytes());
        }
        let groups = self.groups;
        for value in [
            groups.ids[0],
            groups.ids[1],
            groups.count,
            self.surface_bias.to_bits(),
        ] {
            slot.extend_from_slice(&value.to_le_bytes());
        }
        for value in groups.tints.into_iter().flatten() {
            slot.extend_from_slice(&value.to_le_bytes());
        }
        for value in self.occlusion {
            slot.extend_from_slice(&value.to_le_bytes());
        }
        slot.extend_from_slice(&self.color_set.to_le_bytes());
        slot.extend_from_slice(&self.card_level_bias.to_le_bytes());
        slot.resize(PARAMS_SLOT as usize, 0);
        slot
    }
}

/// The joints whose Gaussians a set casts as ellipsoids: fewer than this
/// cast nothing.
const ELLIPSOID_MIN_GAUSSIANS: usize = 8;

/// A set's ellipsoid casters: one per joint that is the heaviest of at
/// least `ELLIPSOID_MIN_GAUSSIANS` Gaussians (one for an unskinned set),
/// the box of those centres widened by their mean largest σ.
fn ellipsoids(splats: &GlbSplats) -> Vec<Ellipsoid> {
    let mut boxes: Vec<(Aabb, f32, usize)> = Vec::new();
    for (index, centre) in splats.centres.iter().enumerate() {
        let joint = match (&splats.joints, &splats.weights) {
            (Some(joints), Some(weights)) => {
                let slot = (0..4)
                    .max_by(|a, b| weights[index][*a].total_cmp(&weights[index][*b]))
                    .unwrap_or(0);
                usize::from(joints[index][slot])
            }
            _ => 0,
        };
        if boxes.len() <= joint {
            boxes.resize(joint + 1, (Aabb::EMPTY, 0.0, 0));
        }
        let entry = &mut boxes[joint];
        entry.0.include(Vec3::from(*centre));
        entry.1 += splats.scales[index]
            .iter()
            .fold(0.0f32, |a, b| a.max(b.abs()));
        entry.2 += 1;
    }
    let skinned = splats.joints.is_some() && splats.weights.is_some();
    boxes
        .into_iter()
        .enumerate()
        .filter(|(_, (_, _, count))| *count >= ELLIPSOID_MIN_GAUSSIANS)
        .map(|(joint, (bounds, reach, count))| Ellipsoid {
            joint: skinned.then_some(joint),
            centre: (bounds.min + bounds.max) * 0.5,
            half: (bounds.max - bounds.min) * 0.5 + Vec3::splat(reach / count as f32),
        })
        .collect()
}

fn push_matrix(bytes: &mut Vec<u8>, matrix: &DMat4) {
    for value in matrix.as_mat4().to_cols_array() {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
}

/// The GPU words of a splat primitive's Gaussians (`splats.wgsl`
/// `Gaussian`) and their bounds to `BOUNDS_SIGMAS`.
pub(crate) fn gaussian_words(splats: &GlbSplats) -> (Vec<u32>, Aabb) {
    let mut words = Vec::with_capacity(splats.centres.len() * 8);
    let mut bounds = Aabb::EMPTY;
    for (((centre, rotation), scale), color) in splats
        .centres
        .iter()
        .zip(&splats.rotations)
        .zip(&splats.scales)
        .zip(&splats.colors)
    {
        let unorm = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
        let packed_color =
            unorm(color[0]) | unorm(color[1]) << 8 | unorm(color[2]) << 16 | unorm(color[3]) << 24;
        let [rotation_xy, rotation_zw] = rotation_words(*rotation);
        words.extend_from_slice(&[
            centre[0].to_bits(),
            centre[1].to_bits(),
            centre[2].to_bits(),
            packed_color,
            rotation_xy,
            rotation_zw,
            u32::from(half_bits(scale[0])) | u32::from(half_bits(scale[1])) << 16,
            u32::from(half_bits(scale[2])),
        ]);
        let reach = BOUNDS_SIGMAS * scale.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        let centre = Vec3::from(*centre);
        bounds.include(centre - Vec3::splat(reach));
        bounds.include(centre + Vec3::splat(reach));
    }
    (words, bounds)
}

/// The GPU words of a card primitive's cards (`splat_cards.wgsl` `Card`)
/// and their bounds, each card's centre to its half-diagonal. `atlas` is
/// the colour atlas their tiles cut them by ([`card_cuts`]).
fn card_words(
    splats: &GlbSplats,
    cards: &crate::glb::GlbCards,
    atlas: &DecodedImage,
) -> (Vec<u32>, Aabb) {
    let mut words = Vec::with_capacity(splats.centres.len() * 8);
    let mut bounds = Aabb::EMPTY;
    let side = cards.tile_pixels.min(u32::from(u16::MAX));
    for (index, ((centre, rotation), tile)) in splats
        .centres
        .iter()
        .zip(&splats.rotations)
        .zip(&cards.tiles)
        .enumerate()
    {
        let texel = |tile: u16| (u32::from(tile) * side).min(u32::from(u16::MAX));
        let (x, y) = (splats.scales[index][0], splats.scales[index][1]);
        words.extend_from_slice(&[
            centre[0].to_bits(),
            centre[1].to_bits(),
            centre[2].to_bits(),
            texel(tile[0]) | texel(tile[1]) << 16,
        ]);
        words.extend_from_slice(&rotation_words(*rotation));
        words.extend_from_slice(&[
            u32::from(half_bits(x)) | u32::from(half_bits(y)) << 16,
            side | card_cuts(atlas, [texel(tile[0]), texel(tile[1])], side) << 16,
        ]);
        let centre = Vec3::from(*centre);
        let reach = Vec3::splat(splat_reach(splats, index));
        bounds.include(centre - reach);
        bounds.include(centre + reach);
    }
    (words, bounds)
}

/// The steps of a card's span (`splat_cards.wgsl` `card_rect`) its cuts
/// count in: 4 bits each.
const CARD_CUT_STEPS: u32 = 15;

/// How far a card's edges come in (`splat_cards.wgsl` `card_rect`: left,
/// top, right, bottom, 4 bits each), so it draws only where its tile at
/// texel `origin`, `side` texels a side, can show. A fragment at q texels
/// from the tile's first texel centre filters texels ⌊q⌋ and ⌊q⌋ + 1, so it
/// can show only within one texel of a texel with alpha: past that its
/// alpha is 0 and `fs_card` drops it. A tile with no alpha draws nothing;
/// one not wholly inside the atlas, which the sampler clamps, is not cut.
fn card_cuts(atlas: &DecodedImage, origin: [u32; 2], side: u32) -> u32 {
    let span = side.saturating_sub(1);
    if span == 0 || origin[0] + side > atlas.width || origin[1] + side > atlas.height {
        return 0;
    }
    let (mut low, mut high) = ([side; 2], [0u32; 2]);
    for y in 0..side {
        let row = ((origin[1] + y) * atlas.width + origin[0]) as usize * 4;
        for x in 0..side {
            if atlas.rgba[row + x as usize * 4 + 3] != 0 {
                low = [low[0].min(x), low[1].min(y)];
                high = [high[0].max(x), high[1].max(y)];
            }
        }
    }
    if low[0] > high[0] {
        // Cuts that cross: lo 15/15 and hi 0/15.
        return CARD_CUT_STEPS | CARD_CUT_STEPS << 8;
    }
    // In steps, the lowest rounded down and the highest up.
    let lo = low.map(|texel| texel.saturating_sub(1) * CARD_CUT_STEPS / span);
    let hi =
        high.map(|texel| CARD_CUT_STEPS - ((texel + 1).min(span) * CARD_CUT_STEPS).div_ceil(span));
    lo[0] | lo[1] << 4 | hi[0] << 8 | hi[1] << 12
}

/// The levels after its first a card atlas's minified cards read
/// (`splat_cards.wgsl` `card_texel`), and its albedo atlas's beside them,
/// for tiles of `side` texels. Each texel averages the four beneath it
/// weighted by the colour atlas's alpha, so a tile's transparent texels
/// never darken its colour, and takes their mean alpha; colour and alpha
/// stay display-referred and straight, as the layer blends them. A texel
/// left with no alpha takes the colour of the texel over it on the next
/// level, so filtering beside it does not darken either. Tiles stand at
/// multiples of `side`, so while a level halves a power of two of it every
/// block of four lies in one tile: the levels stop where `side` or the
/// atlas's width or height stops halving evenly, so every level shares
/// the first's texture coordinates.
pub(crate) fn card_levels(
    colour: &DecodedImage,
    albedo: Option<&DecodedImage>,
    side: u32,
) -> (Vec<DecodedImage>, Vec<DecodedImage>) {
    // Its levels share texture coordinates while its size halves evenly.
    let halvings = match side {
        0 => 0,
        side => [side, colour.width, colour.height]
            .map(u32::trailing_zeros)
            .into_iter()
            .min()
            .unwrap_or(0),
    };
    // An albedo atlas of another size is not on the same tiles.
    let albedo =
        albedo.filter(|albedo| (albedo.width, albedo.height) == (colour.width, colour.height));
    let (mut colours, mut albedos) = (Vec::<DecodedImage>::new(), Vec::<DecodedImage>::new());
    for _ in 0..halvings {
        let above = colours.last().unwrap_or(colour);
        let above_albedo = albedos.last().or(albedo);
        let (width, height) = (above.width / 2, above.height / 2);
        let mut level = DecodedImage {
            width,
            height,
            rgba: vec![0; (width * height * 4) as usize],
        };
        let mut albedo_level = above_albedo.map(|_| DecodedImage {
            width,
            height,
            rgba: level.rgba.clone(),
        });
        for y in 0..height {
            for x in 0..width {
                let beneath = [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .map(|(dx, dy)| (((2 * y + dy) * above.width + 2 * x + dx) * 4) as usize);
                let alpha = beneath.map(|at| u32::from(above.rgba[at + 3]));
                let total: u32 = alpha.iter().sum();
                // Four clear texels weigh alike.
                let weights = if total == 0 { [1; 4] } else { alpha };
                let weighed = weights.iter().sum::<u32>();
                let at = ((y * width + x) * 4) as usize;
                let mean = |rgba: &[u8], channel: usize| {
                    let sum: u32 = (beneath.iter().zip(weights))
                        .map(|(&at, weight)| u32::from(rgba[at + channel]) * weight)
                        .sum();
                    ((sum + weighed / 2) / weighed) as u8
                };
                for channel in 0..3 {
                    level.rgba[at + channel] = mean(&above.rgba, channel);
                }
                level.rgba[at + 3] = ((total + 2) / 4) as u8;
                if let (Some(texels), Some(above)) = (&mut albedo_level, above_albedo) {
                    for channel in 0..3 {
                        texels.rgba[at + channel] = mean(&above.rgba, channel);
                    }
                    texels.rgba[at + 3] = level.rgba[at + 3];
                }
            }
        }
        colours.push(level);
        albedos.extend(albedo_level);
    }
    // The coarsest level has no level over it: where a tile is still more
    // than a texel there (the atlas's size stopped halving first), a clear
    // texel takes the tile's colour, weighted by alpha.
    let tile = side >> halvings;
    if tile > 1 {
        if let Some(coarsest) = colours.last() {
            let alpha: Vec<u8> = coarsest.rgba.iter().skip(3).step_by(4).copied().collect();
            for level in colours.last_mut().into_iter().chain(albedos.last_mut()) {
                fill_clear_from_tile(level, &alpha, tile);
            }
        }
    }
    // Coarsest first, so a clear texel's colour comes from the nearest
    // level over it with alpha. An albedo level's alpha is its colour
    // level's.
    for levels in [&mut colours, &mut albedos] {
        for index in (1..levels.len()).rev() {
            let (fine, coarse) = levels.split_at_mut(index);
            let (fine, coarse) = (&mut fine[index - 1], &coarse[0]);
            for y in 0..fine.height {
                for x in 0..fine.width {
                    let at = ((y * fine.width + x) * 4) as usize;
                    if fine.rgba[at + 3] == 0 {
                        let over = (x / 2).min(coarse.width - 1)
                            + (y / 2).min(coarse.height - 1) * coarse.width;
                        let over = (over * 4) as usize;
                        fine.rgba[at..at + 3].copy_from_slice(&coarse.rgba[over..over + 3]);
                    }
                }
            }
        }
    }
    (colours, albedos)
}

/// Gives each clear texel of `level` (by `alpha`, a texel's alpha in its
/// colour level) its `tile` × `tile` tile's colour weighted by alpha.
fn fill_clear_from_tile(level: &mut DecodedImage, alpha: &[u8], tile: u32) {
    for top in (0..level.height).step_by(tile as usize) {
        for left in (0..level.width).step_by(tile as usize) {
            let texels: Vec<usize> = (top..(top + tile).min(level.height))
                .flat_map(|y| (left..(left + tile).min(level.width)).map(move |x| (x, y)))
                .map(|(x, y)| (y * level.width + x) as usize)
                .collect();
            // 64-bit sums: a 512-texel tile's weighted channel passes u32.
            let weighed: u64 = texels.iter().map(|&at| u64::from(alpha[at])).sum();
            if weighed == 0 || texels.iter().all(|&at| alpha[at] > 0) {
                continue;
            }
            let colour = [0, 1, 2].map(|channel| {
                let sum: u64 = texels
                    .iter()
                    .map(|&at| u64::from(level.rgba[at * 4 + channel]) * u64::from(alpha[at]))
                    .sum();
                ((sum + weighed / 2) / weighed) as u8
            });
            for &at in texels.iter().filter(|&&at| alpha[at] == 0) {
                level.rgba[at * 4..at * 4 + 3].copy_from_slice(&colour);
            }
        }
    }
}

/// A unit quaternion xyzw as two snorm16 pairs.
fn rotation_words(rotation: [f32; 4]) -> [u32; 2] {
    let length = rotation.iter().map(|c| c * c).sum::<f32>().sqrt();
    let rotation = if length > 1e-8 {
        rotation.map(|c| c / length)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    let snorm = |value: f32| ((value.clamp(-1.0, 1.0) * 32767.0).round() as i16) as u16 as u32;
    [
        snorm(rotation[0]) | snorm(rotation[1]) << 16,
        snorm(rotation[2]) | snorm(rotation[3]) << 16,
    ]
}

/// How far splat `index` reaches past its centre: a Gaussian
/// `BOUNDS_SIGMAS` along its longest axis, a card its half-diagonal.
fn splat_reach(splats: &GlbSplats, index: usize) -> f32 {
    let scale = splats.scales[index];
    if splats.cards.is_some() {
        scale[0].hypot(scale[1])
    } else {
        BOUNDS_SIGMAS * scale.iter().fold(0.0f32, |a, b| a.max(b.abs()))
    }
}

/// A skinned primitive's skin words (`splat_common.wgsl` `skin_of`) and each
/// joint's bounds in bind space, or `None` for an unskinned one or one
/// indexing more than [`MAX_SKIN_JOINTS`] joints (drawn in bind space).
fn skin_words(splats: &GlbSplats) -> Option<(Vec<u32>, Vec<JointReach>)> {
    let (joints, weights) = (splats.joints.as_ref()?, splats.weights.as_ref()?);
    let highest = joints.iter().flatten().copied().max().unwrap_or(0) as usize;
    if highest >= MAX_SKIN_JOINTS {
        return None;
    }
    let mut bounds = vec![
        JointReach {
            centres: Aabb::EMPTY,
            reach: 0.0,
        };
        highest + 1
    ];
    let mut words = Vec::with_capacity(joints.len() * 2);
    for (index, (joint, weight)) in joints.iter().zip(weights).enumerate() {
        let unorm = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
        words.push(
            u32::from(joint[0])
                | u32::from(joint[1]) << 8
                | u32::from(joint[2]) << 16
                | u32::from(joint[3]) << 24,
        );
        words.push(
            unorm(weight[0])
                | unorm(weight[1]) << 8
                | unorm(weight[2]) << 16
                | unorm(weight[3]) << 24,
        );
        let centre = Vec3::from(splats.centres[index]);
        let reach = splat_reach(splats, index);
        for (joint, weight) in joint.iter().zip(weight) {
            if *weight > 0.0 {
                let joint = &mut bounds[usize::from(*joint)];
                joint.centres.include(centre);
                joint.reach = joint.reach.max(reach);
            }
        }
    }
    Some((words, bounds))
}

/// Each splat's skin (two words, zero without one) and surface (two words)
/// interleaved, four words a splat (`splat_common.wgsl` `streams`): one
/// binding keeps the projection within a stage's eight storage buffers,
/// its occlusion pyramid among them.
fn stream_words(skin: Option<&[u32]>, surface: &[u32]) -> Vec<u32> {
    let splats = surface.len() / 2;
    let mut words = Vec::with_capacity(splats * 4);
    for index in 0..splats {
        let skin = skin.map_or([0, 0], |skin| [skin[2 * index], skin[2 * index + 1]]);
        words.extend_from_slice(&skin);
        words.extend_from_slice(&surface[2 * index..2 * index + 2]);
    }
    words
}

/// Appends a primitive's colour sets past the base to its streams, two
/// words a Gaussian (`splat_common.wgsl` `color_set`): its colour and
/// opacity, then its albedo, the material its alpha byte holds in the top
/// byte. Where only the base has an albedo, the set's colour is lit in its
/// place, with the base's material. A set that would take the streams past
/// `limit` bytes, all one binding holds, is left out; returns the sets and
/// how many were.
fn push_color_sets(
    stream: &mut Vec<u32>,
    splats: &GlbSplats,
    limit: u64,
) -> (Vec<Option<ColorSet>>, u32) {
    let mut unfit = 0;
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    let sets = splats
        .color_sets
        .iter()
        .map(|set| {
            let set = set.as_ref()?;
            let words = (stream.len() + 2 * set.colors.len()).next_multiple_of(4);
            if words as u64 * 4 > limit {
                unfit += 1;
                return None;
            }
            let first = (stream.len() / 2) as u32;
            for (index, color) in set.colors.iter().enumerate() {
                let albedo = match (&set.albedos, &splats.albedos) {
                    (Some(own), _) => own[index],
                    (None, Some(base)) => [color[0], color[1], color[2], byte(base[index][3])],
                    (None, None) => [0; 4],
                };
                stream.extend([u32::from_le_bytes(*color), u32::from_le_bytes(albedo)]);
            }
            Some(ColorSet {
                first,
                albedo: set.albedos.is_some() || splats.albedos.is_some(),
            })
        })
        .collect();
    // The streams are rows of four words.
    stream.resize(stream.len().next_multiple_of(4), 0);
    (sets, unfit)
}

/// Each Gaussian's surface words (`splat_common.wgsl` `surface_of`): its
/// normal (`normal_words`), which a lit run reads, then its albedo as sRGB
/// unorm8 rgb (`_ALBEDO`, 0 without one), which a lit run reads, and its
/// group (`_GROUP`, 0 without one) in the top byte, which a tinted instance
/// reads.
fn surface_words(splats: &GlbSplats) -> Vec<u32> {
    // A card reads its normal and its group.
    if splats.cards.is_some() {
        return card_normals(splats)
            .into_iter()
            .enumerate()
            .flat_map(|(index, normal)| {
                let group = splats.groups.as_ref().map_or(0, |groups| groups[index]);
                [normal, u32::from(group) << 24]
            })
            .collect();
    }
    let unorm = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    let albedo = |index: usize| {
        let group = splats
            .groups
            .as_ref()
            .map_or(0, |groups| u32::from(groups[index]));
        group << 24
            | splats.albedos.as_ref().map_or(0, |albedos| {
                let color = albedos[index];
                unorm(color[0]) | unorm(color[1]) << 8 | unorm(color[2]) << 16
            })
    };
    // `_ALBEDO`'s alpha byte rides in the normal word's top byte: a lit
    // instance reads it as its material when `SplatAppearance::material`.
    let material = |index: usize| {
        splats
            .albedos
            .as_ref()
            .map_or(0, |albedos| unorm(albedos[index][3]) << 24)
    };
    normal_words(splats)
        .into_iter()
        .enumerate()
        .flat_map(|(index, normal)| [normal | material(index), albedo(index)])
        .collect()
}

/// Each card's unit normal, octahedral: the asset's `_NORMAL` when it has
/// one, otherwise the direction from the centre of the cards its heaviest
/// joint carries (of the whole set when unskinned) to the card's: a smooth
/// outward guess. A card's own plane is not one: trained cards lie at any
/// angle to the surface they paint.
fn card_normals(splats: &GlbSplats) -> Vec<u32> {
    if let Some(normals) = &splats.normals {
        return normals
            .iter()
            .map(|normal| octahedral(Vec3::from(*normal).normalize_or(Vec3::Z)))
            .collect();
    }
    let heaviest = |index: usize| -> usize {
        match (&splats.joints, &splats.weights) {
            (Some(joints), Some(weights)) => {
                let slot = (0..4)
                    .max_by(|a, b| weights[index][*a].total_cmp(&weights[index][*b]))
                    .unwrap_or(0);
                usize::from(joints[index][slot])
            }
            _ => 0,
        }
    };
    let mut sums: Vec<(Vec3, f32)> = Vec::new();
    for (index, centre) in splats.centres.iter().enumerate() {
        let joint = heaviest(index);
        if sums.len() <= joint {
            sums.resize(joint + 1, (Vec3::ZERO, 0.0));
        }
        sums[joint].0 += Vec3::from(*centre);
        sums[joint].1 += 1.0;
    }
    splats
        .centres
        .iter()
        .enumerate()
        .map(|(index, centre)| {
            let (sum, count) = sums[heaviest(index)];
            octahedral((Vec3::from(*centre) - sum / count.max(1.0)).normalize_or(Vec3::Z))
        })
        .collect()
}

/// Each Gaussian's unit normal, octahedral: the asset's `_NORMAL` when it
/// has one, otherwise its shortest axis pointing away from the centre of
/// the Gaussians its heaviest joint carries (of the whole set when
/// unskinned). A flat Gaussian on a figure's surface lies along it, so its
/// shortest axis is the surface's normal; a round one's is a guess.
fn normal_words(splats: &GlbSplats) -> Vec<u32> {
    let heaviest = |index: usize| -> usize {
        match (&splats.joints, &splats.weights) {
            (Some(joints), Some(weights)) => {
                let (slot, _) = weights[index].iter().enumerate().fold(
                    (0, f32::MIN),
                    |best, (slot, weight)| {
                        if *weight > best.1 {
                            (slot, *weight)
                        } else {
                            best
                        }
                    },
                );
                usize::from(joints[index][slot])
            }
            _ => 0,
        }
    };
    let mut sums: Vec<(Vec3, f32)> = Vec::new();
    if splats.normals.is_none() {
        for (index, centre) in splats.centres.iter().enumerate() {
            let joint = heaviest(index);
            if sums.len() <= joint {
                sums.resize(joint + 1, (Vec3::ZERO, 0.0));
            }
            sums[joint].0 += Vec3::from(*centre);
            sums[joint].1 += 1.0;
        }
    }
    (0..splats.centres.len())
        .map(|index| {
            let normal = match &splats.normals {
                Some(normals) => Vec3::from(normals[index]),
                None => {
                    let rotation = splats.rotations[index];
                    let q =
                        glam::Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3])
                            .normalize();
                    let scale = splats.scales[index];
                    let shortest = (0..3)
                        .min_by(|a, b| scale[*a].abs().total_cmp(&scale[*b].abs()))
                        .unwrap_or(2);
                    let axis = q * Vec3::AXES[shortest];
                    let (sum, count) = sums[heaviest(index)];
                    let away = Vec3::from(splats.centres[index]) - sum / count.max(1.0);
                    if axis.dot(away) < 0.0 {
                        -axis
                    } else {
                        axis
                    }
                }
            };
            octahedral(normal.normalize_or(Vec3::Z))
        })
        .collect()
}

/// A unit vector's octahedral encoding as two snorm16 (`splats.wgsl`
/// `octahedral`).
fn octahedral(normal: Vec3) -> u32 {
    let n = normal / (normal.x.abs() + normal.y.abs() + normal.z.abs());
    let (x, y) = if n.z < 0.0 {
        let sign = |value: f32| if value >= 0.0 { 1.0 } else { -1.0 };
        ((1.0 - n.y.abs()) * sign(n.x), (1.0 - n.x.abs()) * sign(n.y))
    } else {
        (n.x, n.y)
    };
    // Twelve bits an axis; the top byte carries a lit Gaussian's material
    // (`surface_words`, #11211 experiment).
    let snorm = |value: f32| ((value.clamp(-1.0, 1.0) * 2047.0).round() as i32 as u32) & 0xfff;
    snorm(x) | snorm(y) << 12
}

/// The IEEE half nearest a non-negative `value` (a standard deviation):
/// tiny values flush toward zero, large ones stop at the largest half.
fn half_bits(value: f32) -> u16 {
    let value = value.abs();
    if !value.is_finite() || value >= 65504.0 {
        return 0x7bff;
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x7f_ffff;
    if exponent <= 0 {
        // Subnormal half: the value in units of 2^-24.
        return (value * 16_777_216.0).round().min(1023.0) as u16;
    }
    // Round the 23-bit mantissa to 10 bits, carrying into the exponent.
    let rounded = (((exponent as u32) << 10) | (mantissa >> 13)) + ((mantissa >> 12) & 1);
    rounded.min(0x7bff) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::PixelRect;

    fn image(width: u32, height: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> DecodedImage {
        DecodedImage {
            width,
            height,
            rgba: (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .flat_map(|(x, y)| texel(x, y))
                .collect(),
        }
    }

    fn texel(image: &DecodedImage, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.width + x) * 4) as usize;
        image.rgba[at..at + 4].try_into().expect("four bytes")
    }

    /// An atlas of 16-texel tiles, each one colour, opaque or clear,
    /// halves to 1 × 1 a tile in four levels, every texel of a level its
    /// tile's colour: no level mixes two tiles. Tiles of 24 texels halve
    /// three times, to 3 × 3, an odd side not at all, and an atlas only
    /// while its width and height halve evenly.
    #[test]
    fn a_card_atlas_halves_within_each_tile() {
        let tile = |x: u32, y: u32| match (x / 16 + y / 16) % 3 {
            0 => [230, 40, 40, 255],
            1 => [40, 200, 40, 255],
            _ => [0, 0, 0, 0],
        };
        let atlas = image(48, 32, tile);
        let (levels, albedos) = card_levels(&atlas, None, 16);
        assert!(albedos.is_empty());
        assert_eq!(levels.len(), 4);
        for (index, level) in levels.iter().enumerate() {
            let texels = 16 >> (index + 1);
            assert_eq!(
                (level.width, level.height),
                (48 >> (index + 1), 32 >> (index + 1))
            );
            for y in 0..level.height {
                for x in 0..level.width {
                    let expected = tile(x / texels * 16, y / texels * 16);
                    // A clear tile's colour is no other tile's.
                    if expected[3] == 0 {
                        assert_eq!(texel(level, x, y)[3], 0);
                    } else {
                        assert_eq!(
                            texel(level, x, y),
                            expected,
                            "level {} at {x}, {y}",
                            index + 1
                        );
                    }
                }
            }
        }
        assert_eq!(card_levels(&image(48, 48, tile), None, 24).0.len(), 3);
        assert!(card_levels(&atlas, None, 15).0.is_empty());
        // An atlas 40 wide halves evenly three times.
        assert_eq!(card_levels(&image(40, 32, tile), None, 16).0.len(), 3);
    }

    /// A tile's opaque block on transparent black keeps its colour on every
    /// level: its texels weigh by alpha, and texels left with none take the
    /// tile's colour, so filtering beside them does not darken it. The
    /// albedo atlas weighs by the colour atlas's alpha, never its own, and
    /// a clear texel's blue under it does not show.
    #[test]
    fn a_card_atlas_level_keeps_its_colour_beside_transparent_texels() {
        let inside = |x: u32, y: u32| (6..10).contains(&x) && (5..9).contains(&y);
        let atlas = image(16, 16, |x, y| {
            if inside(x, y) {
                [200, 120, 40, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        let albedo = image(16, 16, |x, y| {
            if inside(x, y) {
                [90, 160, 30, 255]
            } else {
                [20, 20, 240, 255]
            }
        });
        let (levels, albedos) = card_levels(&atlas, Some(&albedo), 16);
        assert_eq!((levels.len(), albedos.len()), (4, 4));
        for (level, albedo) in levels.iter().zip(&albedos) {
            for y in 0..level.height {
                for x in 0..level.width {
                    assert_eq!(texel(level, x, y)[..3], [200, 120, 40]);
                    assert_eq!(texel(albedo, x, y)[..3], [90, 160, 30]);
                }
            }
        }
        // Alpha is the mean: 16 of 256 texels.
        assert_eq!(texel(&levels[3], 0, 0)[3], 16);
        // At half size the block spans x 3..5 and y 2..5: (2, 2) holds
        // two of its four texels, one row of two.
        assert_eq!(texel(&levels[0], 3, 2)[3], 128);
        assert_eq!(texel(&levels[0], 2, 2)[3], 0);
    }

    /// Where the atlas's size stops halving before its tiles reach a texel,
    /// the last level's clear texels take their tile's colour: a 40 × 16
    /// atlas of 16-texel tiles stops at 5 × 2 (2 × 2 a tile), and a tile
    /// red on its left half, clear on its right, is red throughout.
    #[test]
    fn a_short_chains_last_level_keeps_its_colour_beside_transparent_texels() {
        let atlas = image(40, 16, |x, _| {
            if x < 8 {
                [220, 30, 30, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        let (levels, _) = card_levels(&atlas, None, 16);
        assert_eq!(levels.len(), 3);
        let last = &levels[2];
        assert_eq!((last.width, last.height), (5, 2));
        for y in 0..2 {
            assert_eq!(texel(last, 0, y), [220, 30, 30, 255]);
            assert_eq!(texel(last, 1, y), [220, 30, 30, 0]);
        }
        assert_eq!(texel(&levels[0], 7, 3)[..3], [220, 30, 30]);
    }

    /// A large tile's fill does not overflow (#11948 review): a 1024 × 1026
    /// atlas of one 1024-texel tile stops at 512 × 513, and the tile, white
    /// on its left half and clear on its right, stays white throughout.
    #[test]
    fn a_large_tiles_last_level_keeps_its_colour() {
        let atlas = image(1024, 1026, |x, _| {
            if x < 512 {
                [255, 255, 255, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        let (levels, _) = card_levels(&atlas, None, 1024);
        assert_eq!(levels.len(), 1);
        let last = &levels[0];
        assert_eq!((last.width, last.height), (512, 513));
        assert_eq!(texel(last, 0, 0), [255, 255, 255, 255]);
        assert_eq!(texel(last, 511, 511), [255, 255, 255, 0]);
    }

    /// A card is cut to one texel past its tile's alpha on each side, in
    /// fifteenths of a 16-texel tile's span (one texel each); a tile with
    /// none draws nothing, and one with alpha at its edges or past the
    /// atlas is not cut.
    #[test]
    fn a_card_is_cut_to_within_a_texel_of_its_tiles_alpha() {
        let mut atlas = DecodedImage {
            width: 48,
            height: 16,
            rgba: vec![0; 48 * 16 * 4],
        };
        let mut alpha = |x: u32, y: u32| atlas.rgba[((y * 48 + x) * 4 + 3) as usize] = 1;
        alpha(5, 3);
        alpha(9, 12);
        alpha(32, 7);
        alpha(47, 15);
        let cuts = |x: u32| card_cuts(&atlas, [x, 0], 16);
        assert_eq!(cuts(0), 4 | 2 << 4 | 5 << 8 | 2 << 12);
        assert_eq!(cuts(16), 15 | 15 << 8, "no alpha: cuts that cross");
        assert_eq!(cuts(32), 6 << 4, "alpha at its left and right edges");
        assert_eq!(card_cuts(&atlas, [40, 0], 16), 0, "past the atlas");
    }

    fn read_words(gpu: &Gpu, buffer: &wgpu::Buffer, words: u64) -> Vec<u32> {
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat test readback"),
            size: words * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, Some(words * 4));
        gpu.queue.submit([encoder.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let bytes = staging
            .slice(..)
            .get_mapped_range()
            .expect("mapped")
            .to_vec();
        let (words, _) = bytes.as_chunks::<4>();
        words.iter().map(|word| u32::from_le_bytes(*word)).collect()
    }

    /// Gaussians at pseudo-random depths in front of a camera at the origin
    /// looking down −z, a few behind it and a few invisible.
    fn scattered(count: usize, seed: u32) -> GlbSplats {
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1u32 << 24) as f32
        };
        let mut splats = GlbSplats {
            centres: Vec::new(),
            rotations: Vec::new(),
            scales: Vec::new(),
            colors: Vec::new(),
            normals: None,
            albedos: None,
            color_sets: Vec::new(),
            groups: None,
            joints: None,
            weights: None,
            cards: None,
        };
        for index in 0..count {
            // Every 97th behind the camera; every 89th invisible.
            let depth = if index % 97 == 0 {
                -1.0
            } else {
                // Coarse depths, so equal keys show the sort is stable.
                1.0 + (next() * 400.0).floor() * 0.05
            };
            splats
                .centres
                .push([next() * 0.2 - 0.1, next() * 0.2 - 0.1, -depth]);
            splats.rotations.push([0.0, 0.0, 0.0, 1.0]);
            splats.scales.push([0.001; 3]);
            let opacity = if index % 89 == 0 { 0.0 } else { 1.0 };
            splats.colors.push([1.0, 0.5, 0.25, opacity]);
        }
        splats
    }

    /// Gridded runs alike in lighting and base meshes share a layer while
    /// their blocks stand a pixel clear of those there and their Gaussians
    /// fit a run; any
    /// other run draws alone, and a grid outside the viewport in none.
    /// #11841 review R11841-2: a shadow layer's run is sized for the sets
    /// it takes, not for one it leaves out.
    #[test]
    fn a_run_takes_the_sets_that_fit_in_order() {
        assert_eq!(admitted([20_000, 10], 16_384), 10);
        assert_eq!(admitted([10, 16_374, 1], 16_384), 16_384);
        assert_eq!(admitted([10, 16_375, 5], 16_384), 15);
        assert_eq!(admitted([u32::MAX, 3], u32::MAX), u32::MAX);
    }

    #[test]
    fn gridded_runs_share_pages_where_their_blocks_do_not_overlap() {
        let grid = |x, y, lit, based| Finish::Grid {
            scissor: [x, y, 10, 10],
            lit,
            based,
            see_through: false,
        };
        let finishes = [
            grid(0, 0, true, true),
            // A pixel clear of the first: they share.
            grid(11, 0, true, true),
            // Touching both: another layer.
            grid(10, 10, true, true),
            Finish::Smooth {
                surface: false,
                lit: true,
                based: false,
                see_through: false,
            },
            // Unlit, and without base meshes: layers of their own.
            grid(30, 0, false, true),
            grid(40, 0, true, false),
            Finish::Off,
            grid(50, 0, true, true),
            // Too many Gaussians for the first layer, room in the second.
            grid(60, 0, true, true),
        ];
        let mut totals = [1; 9];
        totals[8] = MAX_RUN_GAUSSIANS - 2;
        assert_eq!(
            pages(&finishes, &[None; 9], &totals, MAX_RUN_GAUSSIANS),
            vec![vec![0, 1, 7], vec![2, 8], vec![3], vec![4], vec![5]]
        );
    }

    /// A spot layer's view and lens come back from its `view_proj` for any
    /// cone, not the 90° one `ShadowLayer::light_camera` assumes.
    #[test]
    fn a_perspective_layer_splits_into_its_view_and_lens() {
        for cone in [30f32, 60.0, 90.0, 140.0] {
            let projection = crate::depth::perspective(cone.to_radians(), 1.0, 0.1, 40.0);
            let view = glam::camera::rh::view::look_at_mat4(
                Vec3::new(1.0, 4.0, 2.0),
                Vec3::new(0.3, 0.0, -1.0),
                Vec3::Y,
            );
            let (split, focal) = split_perspective(projection * view);
            let expected = 1.0 / (cone.to_radians() * 0.5).tan();
            assert!(
                (focal.x - expected).abs() < 1e-4 && (focal.y - expected).abs() < 1e-4,
                "{cone}: {focal}"
            );
            let point = Vec3::new(0.4, 0.2, -0.6);
            assert!(
                (split.transform_point3(point) - view.transform_point3(point)).length() < 1e-4,
                "{cone}: the view"
            );
        }
    }

    /// `splats.wgsl` `octahedral`, on the CPU.
    fn from_octahedral(word: u32) -> Vec3 {
        let unpack =
            |bits: u32| ((((bits & 0xfff) << 20) as i32 >> 20) as f32 / 2047.0).clamp(-1.0, 1.0);
        let (x, y) = (unpack(word), unpack(word >> 12));
        let mut n = Vec3::new(x, y, 1.0 - x.abs() - y.abs());
        if n.z < 0.0 {
            let sign = |value: f32| if value >= 0.0 { 1.0 } else { -1.0 };
            n = Vec3::new(
                (1.0 - n.y.abs()) * sign(n.x),
                (1.0 - n.x.abs()) * sign(n.y),
                n.z,
            );
        }
        n.normalize()
    }

    /// Normals keep their direction through the octahedral encoding, and
    /// without `_NORMAL` a flat Gaussian's shortest axis points away from
    /// the Gaussians its joint carries.
    #[test]
    fn normals_are_the_assets_or_flat_gaussians_shortest_axes_pointing_out() {
        for normal in [
            Vec3::X,
            -Vec3::Y,
            Vec3::new(0.3, -0.5, -0.8).normalize(),
            -Vec3::Z,
        ] {
            let decoded = from_octahedral(octahedral(normal));
            assert!(
                decoded.dot(normal) > 0.9999,
                "{normal} came back as {decoded}"
            );
        }
        // Two flat Gaussians either side of their joint, thin along x.
        let splats = GlbSplats {
            centres: vec![[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0]],
            rotations: vec![[0.0, 0.0, 0.0, 1.0]; 2],
            scales: vec![[0.01, 0.2, 0.2]; 2],
            colors: vec![[1.0; 4]; 2],
            normals: None,
            albedos: None,
            color_sets: Vec::new(),
            groups: None,
            joints: Some(vec![[3, 0, 0, 0]; 2]),
            weights: Some(vec![[1.0, 0.0, 0.0, 0.0]; 2]),
            cards: None,
        };
        let words = normal_words(&splats);
        assert!(from_octahedral(words[0]).dot(-Vec3::X) > 0.999);
        assert!(from_octahedral(words[1]).dot(Vec3::X) > 0.999);
        // The asset's own normals are kept.
        let given = GlbSplats {
            normals: Some(vec![[0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]),
            ..splats
        };
        let words = normal_words(&given);
        assert!(from_octahedral(words[0]).dot(Vec3::Y) > 0.999);
        assert!(from_octahedral(words[1]).dot(-Vec3::Z) > 0.999);
    }

    /// A colour set adds eight bytes a Gaussian to its figure's streams,
    /// and a set that could not be read adds none.
    #[test]
    fn a_colour_set_takes_eight_bytes_a_gaussian() {
        let mut splats = scattered(1001, 7);
        let base = stream_words(None, &surface_words(&splats));
        let set = |byte: u8| {
            Some(crate::glb::GlbColorSet {
                colors: vec![[byte; 4]; 1001],
                albedos: None,
            })
        };
        splats.color_sets = vec![set(1), None, set(3)];
        let mut words = base.clone();
        let (sets, unfit) = push_color_sets(&mut words, &splats, u64::MAX);
        assert_eq!(unfit, 0);
        assert_eq!(words[..base.len()], base);
        assert_eq!((words.len() - base.len()) * 4, 2 * 8 * 1001);
        assert_eq!(
            sets.iter()
                .map(|set| set.map(|set| set.first))
                .collect::<Vec<_>>(),
            [Some(2002), None, Some(3003)]
        );
        assert_eq!(words[3003 * 2], 0x0303_0303);
        // Where only the base has an albedo, the set's colour is lit with the
        // base's material.
        splats.albedos = Some(vec![[1.0, 0.0, 0.0, 0.2]; 1001]);
        let mut words = base.clone();
        let (sets, unfit) = push_color_sets(&mut words, &splats, u64::MAX);
        assert_eq!(unfit, 0);
        assert!(sets[2].is_some_and(|set| set.albedo));
        assert_eq!(words[3003 * 2 + 1], 0x3303_0303);
    }

    /// The GPU's radix sort orders a run of two sets' visible Gaussians as
    /// a stable sort by key does, the culled ones compacted away, and the
    /// draw counts the visible.
    #[test]
    fn a_run_sorts_back_to_front_as_a_stable_cpu_sort_does() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let device = &gpu.device;
        let mut shaders = crate::shaders::Shaders::new();
        let module = crate::pipelines::standard(shaders.module(
            device,
            render_shaders::Entry::Splats,
            render_shaders::Features::default(),
        ));
        let light_module = crate::pipelines::standard(shaders.module(
            device,
            render_shaders::Entry::SplatLight,
            render_shaders::Features::default(),
        ));
        let cards_module = crate::pipelines::standard(shaders.module(
            device,
            render_shaders::Entry::SplatCards,
            render_shaders::Features::default(),
        ));
        let base_module = crate::pipelines::standard(shaders.module(
            device,
            render_shaders::Entry::SplatBase,
            render_shaders::Features::default(),
        ));
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[],
        });
        let mut splats = Splats::new(
            &gpu,
            module,
            light_module,
            cards_module,
            base_module,
            &frame_layout,
        );
        if let Some(refusal) = &splats.refusal {
            panic!("splats refused on this adapter: {refusal}");
        }
        let first = scattered(40_000, 7);
        let second = scattered(33_123, 11);
        let sets = [
            splats
                .upload(&gpu, "first", &first, None)
                .expect("not refused")
                .expect("uploaded"),
            splats
                .upload(&gpu, "second", &second, None)
                .expect("not refused")
                .expect("uploaded"),
        ];
        let depth = device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let projection = crate::depth::perspective(1.0, 1.0, 0.1, 100.0);
        let camera = crate::camera::CameraMatrices {
            view_proj: projection,
            view: Mat4::IDENTITY,
            projection,
            eye: Vec3::ZERO,
        };
        let shift = Mat4::from_translation(Vec3::new(0.0, 0.0, -0.025));
        let draw = |model: Mat4| SplatDraw {
            set: SetRef { slot: 0, set: 0 },
            model,
            palette: std::sync::Arc::from([]),
            multiplier: [1.0; 3],
            fade_weight: 1.0,
            surface_bias: 0.0,
            material: false,
            groups: GroupTints::default(),
            color_set: 0,
        };
        let draws = [draw(Mat4::IDENTITY), draw(shift)];
        let run = vec![
            RunSet {
                set: &sets[0],
                draw: &draws[0],
                key: (render_model::RenderHandle::new(1), 0),
            },
            RunSet {
                set: &sets[1],
                draw: &draws[1],
                key: (render_model::RenderHandle::new(2), 0),
            },
        ];
        let (near, far) = (0.5, 25.0);
        let mut encoder = device.create_command_encoder(&Default::default());
        splats.encode_runs(
            &gpu,
            &mut encoder,
            &[SplatRun {
                sets: run,
                depth_range: (near, far),
                read_after: false,
                grid: None,
                light: None,
                base: Vec::new(),
                opacity: 1.0,
            }],
            &SplatTarget {
                depth: &depth,
                width: 64,
                height: 64,
                samples: 1,
                before_sea: false,
                viewport: PixelRect::whole(64, 64),
                camera,
                render_scale: 1.0,
                motion: None,
                occlusion: None,
                card_level_bias: 0.0,
            },
        );
        gpu.queue.submit([encoder.finish()]);

        let buffers = splats.run.as_ref().expect("a run's buffers");
        let total = first.centres.len() + second.centres.len();
        let keys = read_words(&gpu, &buffers.keys, total as u64);
        let values = read_words(&gpu, &buffers.values, total as u64);
        let drawn = read_words(&gpu, &buffers.args, 4);

        // The CPU's keys: every Gaussian's view depth across the run's span.
        let mut expected: Vec<(u32, u32)> = Vec::with_capacity(total);
        for (slot, (centre, color)) in first
            .centres
            .iter()
            .zip(&first.colors)
            .map(|(c, color)| (*c, color[3]))
            .chain(
                second
                    .centres
                    .iter()
                    .zip(&second.colors)
                    .map(|(c, color)| ([c[0], c[1], c[2] - 0.025], color[3])),
            )
            .enumerate()
        {
            let depth = -centre[2];
            let key = if depth <= 0.0 || color == 0.0 {
                0xffff
            } else {
                let along = ((depth - near) / (far - near)).clamp(0.0, 1.0);
                ((1.0 - along) * 65534.0).round() as u32
            };
            expected.push((key, slot as u32));
        }
        expected.retain(|(key, _)| *key != 0xffff);
        let visible = expected.len();
        assert_eq!(drawn[0], 4, "four vertices a Gaussian");
        assert_eq!(drawn[1] as usize, visible, "the draw counts the visible");
        expected.sort_by_key(|&(key, _)| key);
        let gpu_order: Vec<(u32, u32)> = keys
            .iter()
            .copied()
            .zip(values.iter().copied())
            .take(visible)
            .collect();
        // Keys can differ from the CPU's by a rounding step; the order must
        // be ascending, stable and hold every slot once.
        for pair in gpu_order.windows(2) {
            let ((key_a, value_a), (key_b, value_b)) = (pair[0], pair[1]);
            assert!(
                key_a < key_b || (key_a == key_b && value_a < value_b),
                "sorted stably: {:?} then {:?}",
                pair[0],
                pair[1]
            );
        }
        let mut seen = vec![false; total];
        for &(_, value) in &gpu_order {
            assert!(
                !std::mem::replace(&mut seen[value as usize], true),
                "slot {value} once"
            );
        }
        assert!(
            expected.iter().all(|(_, slot)| seen[*slot as usize]),
            "every visible slot sorted"
        );
        let mut gpu_keys = vec![0u32; total];
        for &(key, value) in &gpu_order {
            gpu_keys[value as usize] = key;
        }
        for &(key, slot) in &expected {
            let gpu_key = gpu_keys[slot as usize];
            assert!(
                gpu_key.abs_diff(key) <= 1,
                "slot {slot}: {gpu_key} against {key}"
            );
        }
    }

    /// A skinned splat or card turns by a rotation where its joints bend
    /// apart (`polar.wgsl`, #11886): the blend of an unbent joint and one
    /// turned 90° about an axis no frame axis lies on, at even and uneven
    /// weights, of two joints turned 90° about different axes, of a scaled
    /// joint, of two joints 179.5° apart, and of four nearly cancelling (one
    /// unbent and three turned 179.9° about x, y and z at equal weights,
    /// columns 0.0006 long), each turns by an orthogonal matrix of
    /// determinant 1, the polar factor of the blend (what is left of it is
    /// symmetric). A blend with no orientation of its own turns by
    /// its heaviest joint: an unbent joint and a half turn at equal weights
    /// (singular), and half turns about x, y and z at equal weights (−I/3).
    #[test]
    fn a_bent_joints_blend_turns_by_a_rotation() {
        use glam::Mat3;
        use std::f32::consts::{FRAC_PI_2, PI};
        use wgpu::util::DeviceExt;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let device = &gpu.device;
        let polar = include_str!("../../render-shaders/src/shaders/polar.wgsl").replacen(
            "#define_import_path rusty::polar",
            "",
            1,
        );
        let source = format!(
            "{polar}
@group(0) @binding(0) var<storage, read> blends: array<mat3x3<f32>>;
@group(0) @binding(1) var<storage, read_write> turns: array<mat3x3<f32>>;
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    turns[id.x] = blend_turn(blends[2u * id.x], blends[2u * id.x + 1u]);
}}"
        );
        let axis = Vec3::new(1.0, 1.0, 0.3).normalize();
        let bent = Mat3::from_axis_angle(axis, FRAC_PI_2);
        // Each case's joints and weights, the heaviest first.
        let nearly_half = 179.9f32.to_radians();
        let cases: [&[(f32, Mat3)]; 9] = [
            &[(0.5, Mat3::IDENTITY), (0.5, bent)],
            &[(0.75, Mat3::IDENTITY), (0.25, bent)],
            &[
                (0.5, Mat3::from_rotation_x(FRAC_PI_2)),
                (0.5, Mat3::from_rotation_y(FRAC_PI_2)),
            ],
            &[(0.5, Mat3::IDENTITY * 1.5), (0.5, bent * 1.5)],
            &[(1.0, bent)],
            &[
                (0.5, Mat3::IDENTITY),
                (0.5, Mat3::from_axis_angle(axis, 179.5f32.to_radians())),
            ],
            &[
                (64.0 / 255.0, Mat3::IDENTITY),
                (64.0 / 255.0, Mat3::from_rotation_x(nearly_half)),
                (64.0 / 255.0, Mat3::from_rotation_y(nearly_half)),
                (64.0 / 255.0, Mat3::from_rotation_z(nearly_half)),
            ],
            &[(0.5, Mat3::IDENTITY), (0.5, Mat3::from_rotation_x(PI))],
            &[
                (1.0 / 3.0, Mat3::from_rotation_x(PI)),
                (1.0 / 3.0, Mat3::from_rotation_y(PI)),
                (1.0 / 3.0, Mat3::from_rotation_z(PI)),
            ],
        ];
        let blends: Vec<Mat3> = cases
            .iter()
            .map(|joints| {
                joints
                    .iter()
                    .fold(Mat3::ZERO, |sum, (weight, joint)| sum + *joint * *weight)
            })
            .collect();
        // The last two keep no orientation of their own.
        let heaviest_turns = 7;
        let columns: Vec<[f32; 12]> = blends
            .iter()
            .zip(&cases)
            .flat_map(|(blend, joints)| [*blend, joints[0].1])
            .map(|m| {
                let [a, b, c] = [m.x_axis, m.y_axis, m.z_axis];
                [a.x, a.y, a.z, 0.0, b.x, b.y, b.z, 0.0, c.x, c.y, c.z, 0.0]
            })
            .collect();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&columns),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let size = input.size();
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(cases.len() as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, None);
        gpu.queue.submit([encoder.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let mapped = readback.slice(..).get_mapped_range().expect("mapped");
        let turns: &[[f32; 12]] = bytemuck::cast_slice(&mapped);
        let frobenius = |m: Mat3| {
            (m.x_axis.length_squared() + m.y_axis.length_squared() + m.z_axis.length_squared())
                .sqrt()
        };
        for (case, ((blend, joints), t)) in blends.iter().zip(&cases).zip(turns).enumerate() {
            let turn = Mat3::from_cols(
                Vec3::new(t[0], t[1], t[2]),
                Vec3::new(t[4], t[5], t[6]),
                Vec3::new(t[8], t[9], t[10]),
            );
            let orthogonal = frobenius(turn.transpose() * turn - Mat3::IDENTITY);
            assert!(orthogonal < 1e-4, "case {case}: ‖TᵀT − I‖ = {orthogonal}");
            let det = turn.determinant();
            assert!((det - 1.0).abs() < 1e-4, "case {case}: det = {det}");
            if case < heaviest_turns {
                let stretch = turn.transpose() * *blend;
                let asymmetry = frobenius(stretch - stretch.transpose()) / frobenius(*blend);
                assert!(
                    asymmetry < 1e-4,
                    "case {case}: TᵀB asymmetric by {asymmetry}"
                );
            } else {
                let off = frobenius(turn - joints[0].1);
                assert!(off < 1e-4, "case {case}: {off} from its heaviest joint");
            }
        }
    }
}
