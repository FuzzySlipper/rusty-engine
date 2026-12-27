//! Answers to the Engine's own live-debug commands. The browser shell's
//! playtest adapter and the live-debug panel read them, so they are typed
//! here and emitted to TypeScript with the rest of the wire.

use std::collections::BTreeMap;

use render_host_contracts::RendererCameraPose;
use serde::Serialize;
use ts_rs::TS;

use crate::CanonicalU64;

/// Answer to `engine.renderer`, `.status`, `.show`, `.hide` and `.toggle`.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostRendererStatus {
    pub available: bool,
    pub widget: ProductHostRendererWidget,
    /// Why no renderer statistics are available.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub diagnostic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub renderer: Option<ProductHostRendererStatistics>,
}

/// The renderer metrics widget every mounted live-debug panel shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostRendererWidget {
    pub visible: bool,
}

/// The runtime renderer's adapter and what its recent frames cost.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostRendererStatistics {
    /// The backend and the adapter drawing: `Vulkan on NVIDIA GeForce RTX
    /// 3080`, or `DX12 on Microsoft Basic Render Driver (software)`.
    pub adapter: String,
    /// Why Windows draws with DX12 instead of Vulkan, when it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub backend_fallback: Option<String>,
    pub output: ProductHostRenderOutput,
    /// The recent streamed frames; the desktop window streams nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stream: Option<ProductHostStreamStatistics>,
    /// The recent frames the desktop window presented.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub window: Option<ProductHostWindowStatistics>,
    /// When each recent product update that received input finished, and
    /// the step it simulated: the first frame showing that step or a later
    /// one is the first to show the input.
    pub input_steps: Vec<ProductHostTimedStep>,
    /// Retained operations the renderer skipped, by kind.
    #[ts(type = "Record<string, number>")]
    pub skipped_ops: BTreeMap<String, u64>,
    pub last_skip: Option<String>,
    pub shadows: ProductHostShadowStatistics,
    /// The renderer's GPU passes: each timed pass's cost, the adapter's
    /// compute limits, and the ambient occlusion the last world view took.
    pub gpu: ProductHostGpuStatistics,
    /// The renderer settings in effect (`RendererSettings`).
    pub settings: ProductHostRendererSettings,
    /// The scatter patches taken in so far.
    pub scatter: ProductHostScatterStatistics,
}

/// Scatter patches (grass, plants, vegetation tiles) the renderer has taken
/// in since it was made; read twice and subtract for a span's upload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostScatterStatistics {
    #[ts(type = "number")]
    pub patches: u64,
    #[ts(type = "number")]
    pub copies: u64,
    /// CPU microseconds turning them into drawable parts.
    #[ts(type = "number")]
    pub apply_microseconds: u64,
    /// GPU row bytes those parts upload.
    #[ts(type = "number")]
    pub row_bytes: u64,
}

/// The renderer settings (`RendererSettings`): what the product or its
/// manifest asked for, what draws, and why each refused setting differs.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostRendererSettings {
    /// Every setting by its option's id, as the renderer declares it
    /// (`RendererSettingsDescriptor::values`).
    #[ts(type = "Record<string, boolean | number | string | null>")]
    pub requested: serde_json::Map<String, serde_json::Value>,
    #[ts(type = "Record<string, boolean | number | string | null>")]
    pub effective: serde_json::Map<String, serde_json::Value>,
    /// By setting name, why the device draws it differently.
    #[ts(type = "Record<string, string>")]
    pub refused: BTreeMap<String, String>,
}

/// The scene's shadow layers and which requesting lights cast.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostShadowStatistics {
    /// The casting lights' shadow layers, and the 2048² pages holding those
    /// that the last frame read.
    pub layers: usize,
    pub pages: usize,
    /// `RustyEngineProductShadowBudget` in layers, if the manifest sets one.
    pub budget: Option<u32>,
    /// Lights casting, and the renderer handles of those requesting a
    /// shadow that the budget left out.
    pub casting_lights: usize,
    #[ts(type = "number[]")]
    pub skipped_lights: Vec<u64>,
    /// How many of the lights left out cast a small shadow.
    pub small_shadow_lights: usize,
    /// Layers re-rendered in the last frame and the casters drawn into them.
    pub rendered_layers: u32,
    pub rendered_casters: u32,
    /// The GPU bytes of the atlas's depth pages, allocated ones included.
    #[ts(type = "number")]
    pub atlas_bytes: u64,
    /// The static cache's bytes, the size of the atlas once a light's layer
    /// has moving casters (their layers redraw only those); 0 before.
    #[ts(type = "number")]
    pub static_cache_bytes: u64,
    /// Layers nothing drawn in the last frame read, which kept no page and
    /// were not rendered: rays bring their light (`rayTracedDirectLight`).
    pub unread_layers: u32,
    /// What read the others.
    pub readers: Vec<ProductHostShadowReader>,
}

/// One kind of drawing that read shadow layers in the last frame, and so
/// keeps them rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostShadowReader {
    /// `surfaces`, `sky`, `blended`, `sprites`, `splats`, `sea`, `fog` or
    /// `backdrop`.
    pub reader: &'static str,
    pub layers: u32,
    /// Those that nothing else read.
    pub alone: u32,
}

/// What the renderer's GPU passes cost, from the device's timestamp
/// queries, with the adapter's compute limits.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostGpuStatistics {
    /// Why the wgpu device was lost (wgpu's reason and the driver's
    /// message), once it has been: nothing draws after that.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device_lost: Option<String>,
    /// The device has timestamp queries, so the passes are timed.
    pub timestamps: bool,
    pub limits: ProductHostComputeLimits,
    /// The timed passes, in frame order.
    pub passes: Vec<ProductHostGpuPass>,
    pub ambient_occlusion: ProductHostAmbientOcclusionStatistics,
    pub distance_fields: ProductHostDistanceFieldStatistics,
    pub light_clusters: ProductHostLightClusterStatistics,
    pub gpu_culling: ProductHostGpuCullingStatistics,
    pub scatter_selection: ProductHostScatterSelectionStatistics,
    pub impostors: ProductHostImpostorStatistics,
    pub voxel_volumes: ProductHostVoxelVolumeStatistics,
    pub terrain_pages: ProductHostTerrainPageStatistics,
    pub terrain_shadows: ProductHostTerrainShadowStatistics,
    pub occlusion: ProductHostOcclusionStatistics,
    pub indirect_light: ProductHostIndirectLightStatistics,
    /// The wetness in force (`CameraView.SetWetness`); absent while dry.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wetness: Option<ProductHostWetnessStatistics>,
    /// The snow in force (`CameraView.SetSnow`); absent without snow.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snow: Option<ProductHostSnowStatistics>,
    /// The sea drawn; none without one.
    pub ocean: Option<ProductHostOceanStatistics>,
    /// The powder smoke of the scene (`PowderSmoke.Fire`); absent without any.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub powder_smoke: Option<ProductHostPowderSmokeStatistics>,
    /// The weather drawn over the land; absent without one.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather_map: Option<ProductHostWeatherMapStatistics>,
    /// The marks in soft ground (`GroundMarks.Show`); absent until any are
    /// drawn.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground_marks: Option<ProductHostGroundMarksStatistics>,
    /// The characters with garments marked to be solved as cloth
    /// (`CharacterBodyRequest.SolvedSlots`).
    pub garments: Vec<ProductHostGarmentStatistics>,
    pub decals: ProductHostDecalStatistics,
    pub parts_rig_grid: ProductHostPartsRigGridStatistics,
    pub upscale: ProductHostUpscaleStatistics,
}

/// The last primary frame's render resolution, the output it was brought
/// to, and the upscale stage that did it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostUpscaleStatistics {
    /// `bilinear`, `taau` or `dlss`; absent while the views draw straight
    /// into the output.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub method: Option<String>,
    /// Why DLSS does not draw while the settings ask for it, in NGX's words
    /// where it has them; TAAU draws in its place.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dlss_refused: Option<String>,
    /// The render resolution the primary views drew at, in pixels.
    pub render: [u32; 2],
    /// The output's size, in pixels.
    pub output: [u32; 2],
}

/// Parts rigs drawn on a screen-pixel grid over the last frame
/// (`PartsRigAppearanceRequest.PixelGrid`). Drawing them smooth into their
/// scratch image is the `parts-rig-grid` pass; their blocks are part of the
/// `world` pass's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostPartsRigGridStatistics {
    /// Drawn as blocks, summed over the frame's views.
    pub drawn: u32,
    /// Drawn smooth: the scratch image the size of the view had no room
    /// left for its rectangle, or it stood across the eye's plane.
    pub smooth: u32,
}

/// The projected decals the world pass lays (`CameraView.SetDecal`): what
/// they hold and what keeping them costs. Their shading is part of the
/// `world` pass's time.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostDecalStatistics {
    pub decals: u32,
    /// Grid entries (a decal counts once in each cell bucket its box
    /// reaches), and the most one bucket lists: what a fragment there tests.
    pub entries: u32,
    pub busiest_bucket: u32,
    /// GPU bytes of their buffer, and the bytes the last change uploaded.
    #[ts(type = "number")]
    pub bytes: u64,
    #[ts(type = "number")]
    pub upload_bytes: u64,
    /// CPU microseconds the last rebuild of the grid and rows took.
    pub build_micros: f64,
    /// Some decal's normal image bends the surfaces.
    pub normals: bool,
    /// Decals that emit light, and whether some decal's emission image
    /// gives it.
    pub emissive: u32,
    pub emission: bool,
    /// Distinct images the decals sample over colour, normals and emission.
    /// One image a channel is bound as itself; several are copied into
    /// pages: their layers, the largest side and their GPU bytes.
    pub images: u32,
    pub pages: u32,
    pub page_size: u32,
    #[ts(type = "number")]
    pub page_bytes: u64,
    /// Times the pages were packed, and images left out of the last packing
    /// (a format the pages cannot copy, or no room): their decals draw
    /// without them.
    pub packs: u32,
    pub left_out: u32,
}

/// How wet the scene's lit surfaces are, as the world pass draws them.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostWetnessStatistics {
    /// How wet, 0 to 1.
    pub wetness: f32,
    /// How much standing water gathers in puddles, 0 to 1.
    pub puddles: f32,
    /// How far the puddles are frozen, 0 (water) to 1 (ice).
    pub frozen: f32,
}

/// A character's garments that can be solved as cloth (`GarmentSolving`).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostGarmentStatistics {
    /// The character's node.
    #[ts(type = "number")]
    pub character: u64,
    pub garments: usize,
    /// `solved`, or why they follow the skeleton: `off` (the setting, or
    /// `settings.refused` says why), `preparing`, `anotherNearer`, `far` or
    /// `severed`.
    pub drawn: String,
    /// The garments that follow the skeleton even when the others are solved,
    /// by material: it wears more than are solved of one character.
    pub over_limit: Vec<String>,
}

/// The powder smoke of the scene (`PowderSmoke.Fire`).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostPowderSmokeStatistics {
    /// Why the device draws none.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// The clouds the scene has.
    pub clouds: u32,
    /// What the smoke keeps on the GPU, for every view.
    #[ts(type = "number")]
    pub bytes: u64,
}

/// The weather drawn over the land (`Weather.Show`).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostWeatherMapStatistics {
    /// Why the device draws none of it: the scene's own cloud layer and
    /// wetness stand then.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// How far the weather it has now has gone over into the next, 0 to 1.
    pub gone_over: f32,
    /// The milliseconds a worker took to make the two.
    pub worked_ms: f32,
    /// What the weather keeps on the GPU.
    #[ts(type = "number")]
    pub bytes: u64,
}

/// The sea as the last frame drew it (`Ocean.Show`).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostOceanStatistics {
    /// Why the device draws no sea; the rest is 0 then.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// Texels along a wave band's map.
    pub size: u32,
    /// Patches of 512 triangles the last view drew.
    pub patches: u32,
    /// Moments of the sea the last frame worked out: 1 in a running one,
    /// more where it found the foam again after a start or a jump in time.
    pub foam_steps: u32,
    /// What the sea keeps on the GPU.
    #[ts(type = "number")]
    pub bytes: u64,
}

/// The snow lying on the scene's lit surfaces, as the world pass draws it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostSnowStatistics {
    /// How much lies, 0 to 1.
    pub amount: f32,
    /// Its linear colour.
    pub color: [f32; 3],
    /// The texels per metre its edge steps at (0: a smooth edge).
    pub texels_per_metre: f32,
}

/// The indirect light volume (`CameraView.SetIndirectLight`): its probes and
/// the bake that keeps them current.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostIndirectLightStatistics {
    /// A volume is requested.
    pub enabled: bool,
    /// Probes of the bricks the volume keeps.
    pub probes: u32,
    /// Probes inside geometry, filled from their neighbours.
    pub invalid: u32,
    /// Triangles of the parts the last batch traced.
    pub triangles: u32,
    /// Parts it leaves out while they move.
    pub moving: u32,
    /// The last bake's wall time in milliseconds, collection included: that
    /// of its batches, from the first after a change to the last.
    pub bake_ms: f64,
    /// Bakes since the renderer was made.
    pub bakes: u32,
    /// A change waits for the debounce, or bricks are dirty or baking.
    pub pending: bool,
    /// GPU bytes the volume's texture holds.
    pub bytes: u64,
    /// CPU bytes of the bricks the bake keeps.
    pub kept_bytes: u64,
    /// Bricks the volume keeps, of 8 probes a side.
    pub bricks: u32,
    /// Those of them that sheltered places keep, wherever the box is.
    pub bricks_sheltered: u32,
    /// The most bricks a volume keeps.
    pub bricks_most: u32,
    /// Bricks past that, the farthest, that draw without probes.
    pub bricks_refused: u32,
    /// Bricks dirty or baking.
    pub bricks_pending: u32,
    /// Bricks of the requested box that have had no light yet.
    pub box_unlit: u32,
    /// Wall milliseconds of the last look for sheltered places.
    pub survey_ms: f64,
    /// The last brick's bake wall milliseconds.
    pub brick_ms: f64,
    /// The slowest brick since the renderer was made, in milliseconds.
    pub brick_ms_max: f64,
    /// Bytes the last frame that uploaded bricks wrote to the texture.
    pub upload_bytes: u64,
    /// Bricks the last bake baked whole.
    pub last_batch_bricks: u32,
    /// Probes the last bake baked: those of its bricks, or for a small change
    /// those alone that see it.
    pub last_batch_probes: u32,
}

/// The chunk distance field atlas the `distanceField` ambient occlusion
/// path cone-traces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostDistanceFieldStatistics {
    /// Why this device cannot trace the fields; absent while it can.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refused: Option<String>,
    /// Chunk fields resident in the atlas.
    pub resident_fields: u32,
    /// Bricks the atlas holds room for.
    pub atlas_bricks: u32,
    pub atlas_bytes: u64,
    /// Fields placed around the camera for the last world view.
    pub lookup_entries: u32,
}

/// The GPU visibility of the last view pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostGpuCullingStatistics {
    /// The last view pass drew its opaque batches from GPU-culled runs.
    pub enabled: bool,
    /// Why this device cannot cull on the GPU; absent while it can.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refused: Option<String>,
    /// Opaque candidates the last pass tested.
    pub candidates: u32,
    /// Opaque batches the last pass drew indirectly.
    pub batches: u32,
    /// Instances the last read-back pass found visible.
    pub visible: u32,
    /// The last pass also tested its candidates against the occlusion
    /// pyramid (`OcclusionCulling`).
    pub occlusion: bool,
    /// From the last read-back pass: instances inside the frustum but
    /// wholly behind the pyramid, left undrawn, and the instances its
    /// occluder depth drew (those the cull before found visible).
    pub occluded: u32,
    pub occluders: u32,
    /// Runs of batches drawn with one multi-draw each.
    pub multi_draws: u32,
}

/// The per-copy selection of the last world view's scatter runs: grass,
/// plants and vegetation copies chosen by distance, thinning and the
/// frustum, at their levels of detail.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostScatterSelectionStatistics {
    /// The last world view selected its scatter runs on the GPU.
    pub enabled: bool,
    /// Why this device cannot; absent while it can.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refused: Option<String>,
    /// Runs, parts and draws selected, and the copies they hold.
    pub runs: u32,
    pub parts: u32,
    pub draws: u32,
    pub copies: u32,
    /// The commands the camera's draws take: a run sharing pass, features,
    /// material and a shared mesh buffer is one multi-draw.
    pub commands: u32,
    /// From the last read-back pass: copies tested, drawn for the camera (a
    /// crossfading copy twice), thinned away, outside the frustum and inside
    /// it but hidden behind the view's opaque depth, and the camera's draws
    /// at levels 1 to 3.
    pub tested: u32,
    pub drawn: u32,
    pub thinned: u32,
    pub outside: u32,
    pub occluded: u32,
    pub levels: [u32; 3],
    /// The copies in the shadow maps that last drew any, and in each light's.
    pub shadow: u32,
    pub shadow_maps: Vec<ProductHostShadowMapCopies>,
    /// Copies left undrawn because they would pass the device's storage
    /// binding limit.
    #[ts(type = "number")]
    pub over_limit: u64,
}

/// The scatter copies in a light's shadow maps: a sun's cascades and squares
/// one by one (`cascade`), with the camera's place; another light's together,
/// with its own.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostShadowMapCopies {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cascade: Option<u32>,
    pub at: [f32; 3],
    pub maps: u32,
    pub copies: u32,
}

/// The occlusion test of the last world view (`RendererSettings`
/// `OcclusionCulling`): whether it tested its opaque parts as well as its
/// selected copies, its farthest-depth pyramid's level-0 size and levels,
/// and the samples per pixel of the occluder depth it was reduced from (the
/// world pass's).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostOcclusionStatistics {
    pub enabled: bool,
    pub parts: bool,
    pub refused: Option<String>,
    pub size: [u32; 2],
    pub levels: u32,
    pub samples: u32,
}

/// The cards vegetation levels draw: how many meshes are baked (a mesh with
/// other materials or other views again), their atlases' GPU bytes, the
/// bakes waiting or under way, the most bytes atlases and bake targets have
/// taken together, cards the device had no memory for, and the last bake's
/// milliseconds from being asked for to drawing and the frames it took.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostImpostorStatistics {
    pub impostors: u32,
    #[ts(type = "number")]
    pub bytes: u64,
    pub pending: u32,
    #[ts(type = "number")]
    pub peak_bytes: u64,
    pub refused: u32,
    pub ready_ms: f64,
    pub frames: u32,
    #[ts(type = "number")]
    pub bakes: u64,
}

/// The heightfield tiles drawn from pages of their samples.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostTerrainPageStatistics {
    /// Why tiles draw as triangles made on the CPU instead, when they do.
    pub refused: Option<String>,
    /// Tiles held as pages (a ground and its water are two), and their bytes
    /// of the texture's.
    pub pages: usize,
    #[ts(type = "number")]
    pub page_bytes: u64,
    /// The texture's bytes, those taken of them by pages, faces of cubes and
    /// ground marks, how often it was made larger and smaller, and the bytes
    /// that moved within it.
    #[ts(type = "number")]
    pub texture_bytes: u64,
    #[ts(type = "number")]
    pub taken_bytes: u64,
    #[ts(type = "number")]
    pub grown: u64,
    #[ts(type = "number")]
    pub shrunk: u64,
    #[ts(type = "number")]
    pub moved_bytes: u64,
    /// Pages derived since the renderer was made, and the sample bytes sent
    /// for them.
    #[ts(type = "number")]
    pub derived: u64,
    #[ts(type = "number")]
    pub staged_bytes: u64,
    /// Tiles no page had room for.
    #[ts(type = "number")]
    pub overflowed: u64,
    /// Pages turned into triangles, for baked probes and a masked tile's rays.
    #[ts(type = "number")]
    pub expanded: u64,
}

/// The marks in soft ground (`GroundMarks`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostGroundMarksStatistics {
    /// Tiles of 64 by 64 cells drawn, and their bytes of the terrain pages.
    pub tiles: usize,
    #[ts(type = "number")]
    pub tile_bytes: u64,
    /// Tiles that found no room there.
    pub overflowed: usize,
    /// Bytes written for marks since the renderer was made.
    #[ts(type = "number")]
    pub written_bytes: u64,
    /// Cells of the heightfields with marks in them, and how many of them
    /// the last view drew finer for it, in so many triangles.
    pub marked_cells: usize,
    pub patches: u32,
    pub triangles: u32,
}

/// The ground's shadows past the sun's cascades (`heightfieldShadows`).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostTerrainShadowStatistics {
    /// Why the maps are not drawn, though the setting asks for them.
    pub refused: Option<String>,
    /// The maps now looked up, and how far from the camera they reach.
    pub maps: u32,
    pub reach: f32,
    /// The tiles drawn into them, and how far the resident ground stretches
    /// from the camera: a ridge past it shades nothing.
    pub tiles: u32,
    pub ground: f32,
    /// Maps drawn since the renderer was made.
    #[ts(type = "number")]
    pub drawn: u64,
    #[ts(type = "number")]
    pub bytes: u64,
}

/// The voxel bodies drawn from their cells: where the cells are stored, and
/// what definitions and edits sent the GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostVoxelVolumeStatistics {
    pub volumes: u32,
    /// Places in use, one for each 16-cell tile with a solid cell (two for
    /// one that names more than 255 palette entries), and the places there
    /// are.
    pub tiles_used: u32,
    pub tiles: u32,
    /// Bytes of the cells, of the tiles' and palettes' rows, and of the
    /// materials' textures.
    #[ts(type = "number")]
    pub atlas_bytes: u64,
    #[ts(type = "number")]
    pub row_bytes: u64,
    #[ts(type = "number")]
    pub map_bytes: u64,
    /// Volumes defined and edits applied since the renderer was made, and
    /// the bytes each sent.
    #[ts(type = "number")]
    pub defined: u64,
    #[ts(type = "number")]
    pub defined_bytes: u64,
    #[ts(type = "number")]
    pub edits: u64,
    #[ts(type = "number")]
    pub edited_bytes: u64,
    /// Times the store was made larger, and the bytes moved to the larger
    /// ones.
    pub grown: u32,
    #[ts(type = "number")]
    pub grown_bytes: u64,
    /// Tiles that draw empty because the store is as large as the device
    /// allows, and what stopped it; absent while it can grow.
    #[ts(type = "number")]
    pub tiles_refused: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refused: Option<String>,
}

/// The light clustering of the last world view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostLightClusterStatistics {
    /// The last world view's lighting read its clusters.
    pub enabled: bool,
    /// Why this device cannot cluster; absent while it can.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refused: Option<String>,
    /// Why the last world view looped although clustering is on: more
    /// unbounded lights than the global list names, or no light with a
    /// range to bin. Absent while it clustered.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback: Option<String>,
    /// Tiles across, tiles down, depth slices.
    pub grid: [u32; 3],
    /// Lights each cluster can hold.
    pub cluster_capacity: u32,
    /// Light rows the last binning placed in clusters, counted per cluster.
    pub binned_lights: u32,
    /// Lights every fragment sees: ambient, hemisphere, directional, and
    /// point or spot lights without a range.
    pub global_lights: u32,
    /// Clusters that had more lights than they hold.
    pub overflowed_clusters: u32,
}

/// The screen-space ambient occlusion of the last world view.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostAmbientOcclusionStatistics {
    pub path: ProductHostAmbientOcclusionPath,
    /// Why the compute path cannot run on this device; absent while it can.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compute_refused: Option<String>,
    /// Workgroups the last occlusion dispatch took; 0 on the raster path.
    pub workgroups: u32,
    /// The occlusion texture of the last view, in texels.
    pub texture: (u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ProductHostAmbientOcclusionPath {
    Off,
    Compute,
    Raster,
    DistanceField,
    RayTraced,
}

/// One timed pass's GPU cost over the recent frames.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostGpuPass {
    pub pass: String,
    /// Frames among the renderer's last 120 that ran the pass and read its GPU time back; 0 when it ran in none.
    pub timed_frames: usize,
    /// Median GPU milliseconds of the pass over those frames; 0 with none.
    pub median_gpu_ms: f64,
    /// The longest of those frames in GPU milliseconds; 0 with none. A pass that is slow once in a while shows here and not in the median.
    pub longest_gpu_ms: f64,
    /// The timed pass whose span this pass runs inside, so its time is part of that pass's (as `world` holds `splats`); absent for a top-level pass. The passes without it sum to the frame's timed GPU time once.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub within: Option<String>,
}

/// The adapter's compute limits; the renderer's device takes wgpu's defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostComputeLimits {
    pub workgroup_size: [u32; 3],
    pub invocations_per_workgroup: u32,
    pub workgroups_per_dimension: u32,
    pub workgroup_storage_bytes: u32,
    #[ts(type = "number")]
    pub storage_buffer_binding_bytes: u64,
}

/// What the recent streamed frames cost.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostStreamStatistics {
    /// The size a viewer last stated, in its pixels.
    pub viewer_size: Option<(u32, u32)>,
    pub recent_frames: usize,
    pub frames_per_second: f64,
    pub median_ms: ProductHostStreamMedians,
    pub median_bytes_per_frame: f64,
    pub bytes_per_second: f64,
    /// When each recent frame was published, and the step it showed.
    pub shown: Vec<ProductHostTimedStep>,
}

/// What the recent frames the desktop window presented cost, and when they
/// reached it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostWindowStatistics {
    /// The web engine drawing the UI page: `chromium`, or Servo's version and
    /// the GL renderer it draws with.
    pub ui: Option<String>,
    /// Another window is in front, so the player's frame rate for the
    /// background holds (`backgroundFrameRate`).
    pub behind: bool,
    pub recent_frames: usize,
    pub frames_per_second: f64,
    pub median_ms: ProductHostWindowStages,
    /// When each recent frame was presented, the step it showed, the
    /// presentation time it drew at and what its stages took.
    pub shown: Vec<ProductHostPresentedFrame>,
    /// When recent key and mouse button events reached the window, in Unix
    /// milliseconds.
    pub inputs_received_at_unix_ms: Vec<f64>,
    pub ui_repaints: ProductHostUiRepaints,
}

/// The UI page's repaints the window imported: how many, how many imports
/// failed, the median host-thread cost of a recent one (for Chromium
/// importing it, for Servo painting it too), and when the frames first
/// drawing recent ones were presented, in Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostUiRepaints {
    #[ts(type = "number")]
    pub count: u64,
    #[ts(type = "number")]
    pub errors: u64,
    pub median_ms: f64,
    pub shown_at_unix_ms: Vec<f64>,
}

/// Milliseconds of each stage of presenting a frame: waiting after the frame
/// before until the next refresh is near (the window's UI works meanwhile),
/// waiting for the swapchain image, the UI's own work before drawing,
/// waiting for the scene, encoding and submitting the frame, and presenting
/// it. They add up to the time since the frame before, but for
/// `acquire_gpu`: the part of `acquire` that waited for the GPU to finish the
/// frame before the last.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostWindowStages {
    pub wait: f64,
    pub acquire: f64,
    pub acquire_gpu: f64,
    pub ui: f64,
    pub lock: f64,
    pub draw: f64,
    pub present: f64,
}

/// A simulation step and when something happened to it, in Unix
/// milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostTimedStep {
    pub at_unix_ms: f64,
    #[ts(type = "number")]
    pub step: u64,
}

/// A frame the desktop window presented: when, in Unix milliseconds, the
/// simulation step it showed, and the presentation time it drew at, which
/// runs on between steps while the world runs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostPresentedFrame {
    pub at_unix_ms: f64,
    #[ts(type = "number")]
    pub step: u64,
    pub presentation_seconds: f64,
    pub stages_ms: ProductHostWindowStages,
}

/// Median milliseconds per frame for each stage of streaming it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostStreamMedians {
    pub render: f64,
    pub readback: f64,
    pub encode: f64,
}

/// Answer to `engine.renderer.camera`, `.drawing` and `.frame`.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostRendererInspection {
    pub drawing: ProductHostDrawingMode,
    pub output: ProductHostRenderOutput,
    /// The simulation is held, so frames show one step.
    pub held: bool,
    /// An observer camera replaces the product's primary camera.
    pub observer: bool,
    /// The observer camera, else the primary camera, when known.
    pub camera: Option<ProductHostCameraPose>,
    /// The frame the command drew, else the last one drawn. The desktop
    /// window does not number its frames.
    pub frame: Option<ProductHostDrawnFrame>,
}

/// A camera pose as `engine.renderer.camera` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostCameraPose {
    pub position: [f64; 3],
    pub pitch_degrees: f64,
    pub yaw_degrees: f64,
}

impl From<RendererCameraPose> for ProductHostCameraPose {
    fn from(pose: RendererCameraPose) -> Self {
        Self {
            position: pose.position,
            pitch_degrees: pose.pitch_degrees,
            yaw_degrees: pose.yaw_degrees,
        }
    }
}

/// Where the runtime presents the frames it renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostRenderOutput {
    /// Streamed to the browser page.
    Stream,
    /// Presented to the desktop window, which draws every frame itself.
    Window,
}

impl ProductHostRenderOutput {
    /// Its name in `renderer.output` and the browser bootstrap.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stream => "stream",
            Self::Window => "window",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostDrawingMode {
    /// A frame for every change.
    Continuous,
    /// A frame only when a command asks for one.
    OnDemand,
}

/// A streamed frame: its sequence on the frame route and the step it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostDrawnFrame {
    #[ts(type = "number")]
    pub sequence: u64,
    #[ts(type = "number")]
    pub step: u64,
}

/// Answer to `engine.time`, `engine.time.mode` and `engine.time.advance`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostTimeAnswer {
    pub mode: ProductHostTimeMode,
    /// The last admitted simulation step.
    pub simulation_step: CanonicalU64,
    pub fixed_step_hz: u32,
    /// Simulation time this command advanced.
    pub advanced_ms: f64,
    /// The world waits for commands to advance it.
    pub world_held: bool,
}

/// Who advances simulation time. Inspection time moves only forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostTimeMode {
    Realtime,
    /// Only `engine.time.advance` advances it.
    Manual,
    /// Only playtest actions and `engine.time.advance` advance it.
    ActionDriven,
}
