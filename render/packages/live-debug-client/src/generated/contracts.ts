// Generated from the Rust wire types by product-host's
// `typescript_contracts_are_current` test. Do not edit: change the Rust types
// and run scripts/generate-typescript-contracts.sh.

/**
 * A JSON u64 represented as canonical decimal text.
 */
export type CanonicalU64 = string;

export type ProductHostAmbientOcclusionPath = "off" | "compute" | "raster" | "distanceField" | "rayTraced";

/**
 * The screen-space ambient occlusion of the last world view.
 */
export type ProductHostAmbientOcclusionStatistics = { path: ProductHostAmbientOcclusionPath, 
/**
 * Why the compute path cannot run on this device; absent while it can.
 */
computeRefused?: string, 
/**
 * Workgroups the last occlusion dispatch took; 0 on the raster path.
 */
workgroups: number, 
/**
 * The occlusion texture of the last view, in texels.
 */
texture: [number, number], };

/**
 * The adapter's compute limits; the renderer's device takes wgpu's defaults.
 */
export type ProductHostComputeLimits = { workgroupSize: [number, number, number], invocationsPerWorkgroup: number, workgroupsPerDimension: number, workgroupStorageBytes: number, storageBufferBindingBytes: number, };

/**
 * Read-only product-generated descriptor data for live-debug completion and
 * help. It is never a dispatch schema: command invocation remains the single
 * explicit `execute_debug` operation.
 */
export type ProductHostDebugCatalog = { available: boolean, commands: Array<ProductHostDebugCommandDescriptor>, };

export type ProductHostDebugCommandDescriptor = { name: string, description: string, parameters: Array<ProductHostDebugCommandParameterDescriptor>, };

export type ProductHostDebugCommandParameterDescriptor = { name: string, type: string, };

/**
 * The projected decals the world pass lays (`CameraView.SetDecal`): what
 * they hold and what keeping them costs. Their shading is part of the
 * `world` pass's time.
 */
export type ProductHostDecalStatistics = { decals: number, 
/**
 * Grid entries (a decal counts once in each cell bucket its box
 * reaches), and the most one bucket lists: what a fragment there tests.
 */
entries: number, busiestBucket: number, 
/**
 * GPU bytes of their buffer, and the bytes the last change uploaded.
 */
bytes: number, uploadBytes: number, 
/**
 * CPU microseconds the last rebuild of the grid and rows took.
 */
buildMicros: number, 
/**
 * Some decal's normal image bends the surfaces.
 */
normals: boolean, 
/**
 * Decals that emit light, and whether some decal's emission image
 * gives it.
 */
emissive: number, emission: boolean, 
/**
 * Distinct images the decals sample over colour, normals and emission.
 * One image a channel is bound as itself; several are copied into
 * pages: their layers, the largest side and their GPU bytes.
 */
images: number, pages: number, pageSize: number, pageBytes: number, 
/**
 * Times the pages were packed, and images left out of the last packing
 * (a format the pages cannot copy, or no room): their decals draw
 * without them.
 */
packs: number, leftOut: number, };

/**
 * `diagnostics/read`: diagnostics after a cursor, or the retained ones.
 */
export type ProductHostDiagnosticsReadRequest = { after?: CanonicalU64, };

/**
 * The `diagnostics/read` answer: retained diagnostics and host telemetry.
 */
export type ProductHostDiagnosticsReadResponse = { telemetry: ProductHostTelemetrySnapshot, events: Array<RuntimeDiagnosticEvent>, floorSequence: CanonicalU64, throughSequence: CanonicalU64, nextCursor: CanonicalU64, readMonotonicNanoseconds: CanonicalU64, lagged: boolean, warningCount: CanonicalU64, errorCount: CanonicalU64, droppedCount: CanonicalU64, };

/**
 * The chunk distance field atlas the `distanceField` ambient occlusion
 * path cone-traces.
 */
export type ProductHostDistanceFieldStatistics = { 
/**
 * Why this device cannot trace the fields; absent while it can.
 */
refused?: string, 
/**
 * Chunk fields resident in the atlas.
 */
residentFields: number, 
/**
 * Bricks the atlas holds room for.
 */
atlasBricks: number, atlasBytes: bigint, 
/**
 * Fields placed around the camera for the last world view.
 */
lookupEntries: number, };

export type ProductHostErrorBody = { code: string, diagnostic: string, };

/**
 * The body of every host error response.
 */
export type ProductHostErrorResponse = { accepted: false, error: ProductHostErrorBody, };

/**
 * A character's garments that can be solved as cloth (`GarmentSolving`).
 */
export type ProductHostGarmentStatistics = { 
/**
 * The character's node.
 */
character: number, garments: number, 
/**
 * `solved`, or why they follow the skeleton: `off` (the setting, or
 * `settings.refused` says why), `preparing`, `anotherNearer`, `far` or
 * `severed`.
 */
drawn: string, 
/**
 * The garments that follow the skeleton even when the others are solved,
 * by material: it wears more than are solved of one character.
 */
overLimit: Array<string>, };

/**
 * The GPU visibility of the last view pass.
 */
export type ProductHostGpuCullingStatistics = { 
/**
 * The last view pass drew its opaque batches from GPU-culled runs.
 */
enabled: boolean, 
/**
 * Why this device cannot cull on the GPU; absent while it can.
 */
refused?: string, 
/**
 * Opaque candidates the last pass tested.
 */
candidates: number, 
/**
 * Opaque batches the last pass drew indirectly.
 */
batches: number, 
/**
 * Instances the last read-back pass found visible.
 */
visible: number, 
/**
 * The last pass also tested its candidates against the occlusion
 * pyramid (`OcclusionCulling`).
 */
occlusion: boolean, 
/**
 * From the last read-back pass: instances inside the frustum but
 * wholly behind the pyramid, left undrawn, and the instances its
 * occluder depth drew (those the cull before found visible).
 */
occluded: number, occluders: number, 
/**
 * Runs of batches drawn with one multi-draw each.
 */
multiDraws: number, };

/**
 * One timed pass's GPU cost over the recent frames.
 */
export type ProductHostGpuPass = { pass: string, 
/**
 * Frames among the renderer's last 120 that ran the pass and read its GPU time back; 0 when it ran in none.
 */
timedFrames: number, 
/**
 * Median GPU milliseconds of the pass over those frames; 0 with none.
 */
medianGpuMs: number, 
/**
 * The longest of those frames in GPU milliseconds; 0 with none. A pass that is slow once in a while shows here and not in the median.
 */
longestGpuMs: number, 
/**
 * The timed pass whose span this pass runs inside, so its time is part of that pass's (as `world` holds `splats`); absent for a top-level pass. The passes without it sum to the frame's timed GPU time once.
 */
within?: string, };

/**
 * What the renderer's GPU passes cost, from the device's timestamp
 * queries, with the adapter's compute limits.
 */
export type ProductHostGpuStatistics = { 
/**
 * Why the wgpu device was lost (wgpu's reason and the driver's
 * message), once it has been: nothing draws after that.
 */
deviceLost?: string, 
/**
 * The device has timestamp queries, so the passes are timed.
 */
timestamps: boolean, limits: ProductHostComputeLimits, 
/**
 * The timed passes, in frame order.
 */
passes: Array<ProductHostGpuPass>, ambientOcclusion: ProductHostAmbientOcclusionStatistics, distanceFields: ProductHostDistanceFieldStatistics, lightClusters: ProductHostLightClusterStatistics, gpuCulling: ProductHostGpuCullingStatistics, scatterSelection: ProductHostScatterSelectionStatistics, impostors: ProductHostImpostorStatistics, voxelVolumes: ProductHostVoxelVolumeStatistics, terrainPages: ProductHostTerrainPageStatistics, terrainShadows: ProductHostTerrainShadowStatistics, occlusion: ProductHostOcclusionStatistics, indirectLight: ProductHostIndirectLightStatistics, 
/**
 * The wetness in force (`CameraView.SetWetness`); absent while dry.
 */
wetness?: ProductHostWetnessStatistics, 
/**
 * The snow in force (`CameraView.SetSnow`); absent without snow.
 */
snow?: ProductHostSnowStatistics, 
/**
 * The sea drawn; none without one.
 */
ocean: ProductHostOceanStatistics | null, 
/**
 * The powder smoke of the scene (`PowderSmoke.Fire`); absent without any.
 */
powderSmoke?: ProductHostPowderSmokeStatistics, 
/**
 * The weather drawn over the land; absent without one.
 */
weatherMap?: ProductHostWeatherMapStatistics, 
/**
 * The marks in soft ground (`GroundMarks.Show`); absent until any are
 * drawn.
 */
groundMarks?: ProductHostGroundMarksStatistics, 
/**
 * The characters with garments marked to be solved as cloth
 * (`CharacterBodyRequest.SolvedSlots`).
 */
garments: Array<ProductHostGarmentStatistics>, decals: ProductHostDecalStatistics, partsRigGrid: ProductHostPartsRigGridStatistics, upscale: ProductHostUpscaleStatistics, };

/**
 * The marks in soft ground (`GroundMarks`).
 */
export type ProductHostGroundMarksStatistics = { 
/**
 * Tiles of 64 by 64 cells drawn, and their bytes of the terrain pages.
 */
tiles: number, tileBytes: number, 
/**
 * Tiles that found no room there.
 */
overflowed: number, 
/**
 * Bytes written for marks since the renderer was made.
 */
writtenBytes: number, 
/**
 * Cells of the heightfields with marks in them, and how many of them
 * the last view drew finer for it, in so many triangles.
 */
markedCells: number, patches: number, triangles: number, };

/**
 * The cards vegetation levels draw: how many meshes are baked (a mesh with
 * other materials or other views again), their atlases' GPU bytes, the
 * bakes waiting or under way, the most bytes atlases and bake targets have
 * taken together, cards the device had no memory for, and the last bake's
 * milliseconds from being asked for to drawing and the frames it took.
 */
export type ProductHostImpostorStatistics = { impostors: number, bytes: number, pending: number, peakBytes: number, refused: number, readyMs: number, frames: number, bakes: number, };

/**
 * The indirect light volume (`CameraView.SetIndirectLight`): its probes and
 * the bake that keeps them current.
 */
export type ProductHostIndirectLightStatistics = { 
/**
 * A volume is requested.
 */
enabled: boolean, 
/**
 * Probes of the bricks the volume keeps.
 */
probes: number, 
/**
 * Probes inside geometry, filled from their neighbours.
 */
invalid: number, 
/**
 * Triangles of the parts the last batch traced.
 */
triangles: number, 
/**
 * Parts it leaves out while they move.
 */
moving: number, 
/**
 * The last bake's wall time in milliseconds, collection included: that
 * of its batches, from the first after a change to the last.
 */
bakeMs: number, 
/**
 * Bakes since the renderer was made.
 */
bakes: number, 
/**
 * A change waits for the debounce, or bricks are dirty or baking.
 */
pending: boolean, 
/**
 * GPU bytes the volume's texture holds.
 */
bytes: bigint, 
/**
 * CPU bytes of the bricks the bake keeps.
 */
keptBytes: bigint, 
/**
 * Bricks the volume keeps, of 8 probes a side.
 */
bricks: number, 
/**
 * Those of them that sheltered places keep, wherever the box is.
 */
bricksSheltered: number, 
/**
 * The most bricks a volume keeps.
 */
bricksMost: number, 
/**
 * Bricks past that, the farthest, that draw without probes.
 */
bricksRefused: number, 
/**
 * Bricks dirty or baking.
 */
bricksPending: number, 
/**
 * Bricks of the requested box that have had no light yet.
 */
boxUnlit: number, 
/**
 * Wall milliseconds of the last look for sheltered places.
 */
surveyMs: number, 
/**
 * The last brick's bake wall milliseconds.
 */
brickMs: number, 
/**
 * The slowest brick since the renderer was made, in milliseconds.
 */
brickMsMax: number, 
/**
 * Bytes the last frame that uploaded bricks wrote to the texture.
 */
uploadBytes: bigint, 
/**
 * Bricks the last bake baked whole.
 */
lastBatchBricks: number, 
/**
 * Probes the last bake baked: those of its bricks, or for a small change
 * those alone that see it.
 */
lastBatchProbes: number, };

/**
 * The light clustering of the last world view.
 */
export type ProductHostLightClusterStatistics = { 
/**
 * The last world view's lighting read its clusters.
 */
enabled: boolean, 
/**
 * Why this device cannot cluster; absent while it can.
 */
refused?: string, 
/**
 * Why the last world view looped although clustering is on: more
 * unbounded lights than the global list names, or no light with a
 * range to bin. Absent while it clustered.
 */
fallback?: string, 
/**
 * Tiles across, tiles down, depth slices.
 */
grid: [number, number, number], 
/**
 * Lights each cluster can hold.
 */
clusterCapacity: number, 
/**
 * Light rows the last binning placed in clusters, counted per cluster.
 */
binnedLights: number, 
/**
 * Lights every fragment sees: ambient, hemisphere, directional, and
 * point or spot lights without a range.
 */
globalLights: number, 
/**
 * Clusters that had more lights than they hold.
 */
overflowedClusters: number, };

/**
 * The occlusion test of the last world view (`RendererSettings`
 * `OcclusionCulling`): whether it tested its opaque parts as well as its
 * selected copies, its farthest-depth pyramid's level-0 size and levels,
 * and the samples per pixel of the occluder depth it was reduced from (the
 * world pass's).
 */
export type ProductHostOcclusionStatistics = { enabled: boolean, parts: boolean, refused: string | null, size: [number, number], levels: number, samples: number, };

/**
 * The sea as the last frame drew it (`Ocean.Show`).
 */
export type ProductHostOceanStatistics = { 
/**
 * Why the device draws no sea; the rest is 0 then.
 */
refused?: string, 
/**
 * Texels along a wave band's map.
 */
size: number, 
/**
 * Patches of 512 triangles the last view drew.
 */
patches: number, 
/**
 * Moments of the sea the last frame worked out: 1 in a running one,
 * more where it found the foam again after a start or a jump in time.
 */
foamSteps: number, 
/**
 * What the sea keeps on the GPU.
 */
bytes: number, };

/**
 * Closed operation identities returned by direct runtime calls.
 */
export type ProductHostOperationKind = "connect" | "start" | "pause" | "resume" | "restart" | "shutdown" | "report-fault" | "replace-control" | "release-control" | "claim-control" | "input" | "advance-realtime" | "execute-debug";

/**
 * Parts rigs drawn on a screen-pixel grid over the last frame
 * (`PartsRigAppearanceRequest.PixelGrid`). Drawing them smooth into their
 * scratch image is the `parts-rig-grid` pass; their blocks are part of the
 * `world` pass's time.
 */
export type ProductHostPartsRigGridStatistics = { 
/**
 * Drawn as blocks, summed over the frame's views.
 */
drawn: number, 
/**
 * Drawn smooth: the scratch image the size of the view had no room
 * left for its rectangle, or it stood across the eye's plane.
 */
smooth: number, };

/**
 * The powder smoke of the scene (`PowderSmoke.Fire`).
 */
export type ProductHostPowderSmokeStatistics = { 
/**
 * Why the device draws none.
 */
refused?: string, 
/**
 * The clouds the scene has.
 */
clouds: number, 
/**
 * What the smoke keeps on the GPU, for every view.
 */
bytes: number, };

/**
 * A frame the desktop window presented: when, in Unix milliseconds, the
 * simulation step it showed, and the presentation time it drew at, which
 * runs on between steps while the world runs.
 */
export type ProductHostPresentedFrame = { atUnixMs: number, step: number, presentationSeconds: number, stagesMs: ProductHostWindowStages, };

/**
 * Where the runtime presents the frames it renders.
 */
export type ProductHostRenderOutput = "stream" | "window";

/**
 * The renderer settings (`RendererSettings`): what the product or its
 * manifest asked for, what draws, and why each refused setting differs.
 */
export type ProductHostRendererSettings = { 
/**
 * Every setting by its option's id, as the renderer declares it
 * (`RendererSettingsDescriptor::values`).
 */
requested: Record<string, boolean | number | string | null>, effective: Record<string, boolean | number | string | null>, 
/**
 * By setting name, why the device draws it differently.
 */
refused: Record<string, string>, };

/**
 * The runtime renderer's adapter and what its recent frames cost.
 */
export type ProductHostRendererStatistics = { 
/**
 * The backend and the adapter drawing: `Vulkan on NVIDIA GeForce RTX
 * 3080`, or `DX12 on Microsoft Basic Render Driver (software)`.
 */
adapter: string, 
/**
 * Why Windows draws with DX12 instead of Vulkan, when it does.
 */
backendFallback?: string, output: ProductHostRenderOutput, 
/**
 * The recent streamed frames; the desktop window streams nothing.
 */
stream?: ProductHostStreamStatistics, 
/**
 * The recent frames the desktop window presented.
 */
window?: ProductHostWindowStatistics, 
/**
 * When each recent product update that received input finished, and
 * the step it simulated: the first frame showing that step or a later
 * one is the first to show the input.
 */
inputSteps: Array<ProductHostTimedStep>, 
/**
 * Retained operations the renderer skipped, by kind.
 */
skippedOps: Record<string, number>, lastSkip: string | null, shadows: ProductHostShadowStatistics, 
/**
 * The renderer's GPU passes: each timed pass's cost, the adapter's
 * compute limits, and the ambient occlusion the last world view took.
 */
gpu: ProductHostGpuStatistics, 
/**
 * The renderer settings in effect (`RendererSettings`).
 */
settings: ProductHostRendererSettings, 
/**
 * The scatter patches taken in so far.
 */
scatter: ProductHostScatterStatistics, };

/**
 * Answer to `engine.renderer`, `.status`, `.show`, `.hide` and `.toggle`.
 */
export type ProductHostRendererStatus = { available: boolean, widget: ProductHostRendererWidget, 
/**
 * Why no renderer statistics are available.
 */
diagnostic?: string, renderer?: ProductHostRendererStatistics, };

/**
 * The renderer metrics widget every mounted live-debug panel shares.
 */
export type ProductHostRendererWidget = { visible: boolean, };

/**
 * Exact runtime generation binding used by browser input, operations, and outputs.
 */
export type ProductHostRuntimeBinding = { instanceId: CanonicalU64, generation: CanonicalU64, controlRevision: CanonicalU64, };

/**
 * The per-copy selection of the last world view's scatter runs: grass,
 * plants and vegetation copies chosen by distance, thinning and the
 * frustum, at their levels of detail.
 */
export type ProductHostScatterSelectionStatistics = { 
/**
 * The last world view selected its scatter runs on the GPU.
 */
enabled: boolean, 
/**
 * Why this device cannot; absent while it can.
 */
refused?: string, 
/**
 * Runs, parts and draws selected, and the copies they hold.
 */
runs: number, parts: number, draws: number, copies: number, 
/**
 * The commands the camera's draws take: a run sharing pass, features,
 * material and a shared mesh buffer is one multi-draw.
 */
commands: number, 
/**
 * From the last read-back pass: copies tested, drawn for the camera (a
 * crossfading copy twice), thinned away, outside the frustum and inside
 * it but hidden behind the view's opaque depth, and the camera's draws
 * at levels 1 to 3.
 */
tested: number, drawn: number, thinned: number, outside: number, occluded: number, levels: [number, number, number], 
/**
 * The copies in the shadow maps that last drew any, and in each light's.
 */
shadow: number, shadowMaps: Array<ProductHostShadowMapCopies>, 
/**
 * Copies left undrawn because they would pass the device's storage
 * binding limit.
 */
overLimit: number, };

/**
 * Scatter patches (grass, plants, vegetation tiles) the renderer has taken
 * in since it was made; read twice and subtract for a span's upload.
 */
export type ProductHostScatterStatistics = { patches: number, copies: number, 
/**
 * CPU microseconds turning them into drawable parts.
 */
applyMicroseconds: number, 
/**
 * GPU row bytes those parts upload.
 */
rowBytes: number, };

/**
 * The scatter copies in a light's shadow maps: a sun's cascades and squares
 * one by one (`cascade`), with the camera's place; another light's together,
 * with its own.
 */
export type ProductHostShadowMapCopies = { cascade?: number, at: [number, number, number], maps: number, copies: number, };

/**
 * One kind of drawing that read shadow layers in the last frame, and so
 * keeps them rendered.
 */
export type ProductHostShadowReader = { 
/**
 * `surfaces`, `sky`, `blended`, `sprites`, `splats`, `sea`, `fog` or
 * `backdrop`.
 */
reader: string, layers: number, 
/**
 * Those that nothing else read.
 */
alone: number, };

/**
 * The scene's shadow layers and which requesting lights cast.
 */
export type ProductHostShadowStatistics = { 
/**
 * The casting lights' shadow layers, and the 2048² pages holding those
 * that the last frame read.
 */
layers: number, pages: number, 
/**
 * `RustyEngineProductShadowBudget` in layers, if the manifest sets one.
 */
budget: number | null, 
/**
 * Lights casting, and the renderer handles of those requesting a
 * shadow that the budget left out.
 */
castingLights: number, skippedLights: number[], 
/**
 * How many of the lights left out cast a small shadow.
 */
smallShadowLights: number, 
/**
 * Layers re-rendered in the last frame and the casters drawn into them.
 */
renderedLayers: number, renderedCasters: number, 
/**
 * The GPU bytes of the atlas's depth pages, allocated ones included.
 */
atlasBytes: number, 
/**
 * The static cache's bytes, the size of the atlas once a light's layer
 * has moving casters (their layers redraw only those); 0 before.
 */
staticCacheBytes: number, 
/**
 * Layers nothing drawn in the last frame read, which kept no page and
 * were not rendered: rays bring their light (`rayTracedDirectLight`).
 */
unreadLayers: number, 
/**
 * What read the others.
 */
readers: Array<ProductHostShadowReader>, };

/**
 * The snow lying on the scene's lit surfaces, as the world pass draws it.
 */
export type ProductHostSnowStatistics = { 
/**
 * How much lies, 0 to 1.
 */
amount: number, 
/**
 * Its linear colour.
 */
color: [number, number, number], 
/**
 * The texels per metre its edge steps at (0: a smooth edge).
 */
texelsPerMetre: number, };

/**
 * Median milliseconds per frame for each stage of streaming it.
 */
export type ProductHostStreamMedians = { render: number, readback: number, encode: number, };

/**
 * What the recent streamed frames cost.
 */
export type ProductHostStreamStatistics = { 
/**
 * The size a viewer last stated, in its pixels.
 */
viewerSize: [number, number] | null, recentFrames: number, framesPerSecond: number, medianMs: ProductHostStreamMedians, medianBytesPerFrame: number, bytesPerSecond: number, 
/**
 * When each recent frame was published, and the step it showed.
 */
shown: Array<ProductHostTimedStep>, };

/**
 * Bounded host-owned product-lane telemetry returned alongside the existing
 * diagnostics batch. These are observations only; renderer statistics are
 * answered by `engine.renderer` and are not folded into this product-lane
 * snapshot.
 */
export type ProductHostTelemetrySnapshot = { inFlightOperation: ProductHostOperationKind | null, inFlightAgeMs: CanonicalU64 | null, lastProductAdmissionLatencyMs: CanonicalU64 | null, lastInputAdmissionLatencyMs: CanonicalU64 | null, queuedInputBatches: number, queuedInputEvents: number, inputBatchCapacity: number, oldestInputAgeMs: CanonicalU64 | null, inputOverflowPending: boolean, 
/**
 * Progress rate in millihertz, retaining useful values below one update
 * per second without introducing floating point into the wire snapshot.
 */
runtimeProgressRateMillihertz: CanonicalU64 | null, runtimeProgressAgeMs: CanonicalU64 | null, runtimeProgressUnavailableReason: string | null, connections: number, subscribers: number, outputQueueItems: number, outputQueueCapacity: number, outputBindingActive: boolean, 
/**
 * Bounded attribution for completed C# update callbacks. Service totals
 * are nested within the callback duration, not additional frame time.
 */
updateAttribution: ProductHostUpdateAttributionSnapshot | null, };

/**
 * The heightfield tiles drawn from pages of their samples.
 */
export type ProductHostTerrainPageStatistics = { 
/**
 * Why tiles draw as triangles made on the CPU instead, when they do.
 */
refused: string | null, 
/**
 * Tiles held as pages (a ground and its water are two), and their bytes
 * of the texture's.
 */
pages: number, pageBytes: number, 
/**
 * The texture's bytes, those taken of them by pages, faces of cubes and
 * ground marks, how often it was made larger and smaller, and the bytes
 * that moved within it.
 */
textureBytes: number, takenBytes: number, grown: number, shrunk: number, movedBytes: number, 
/**
 * Pages derived since the renderer was made, and the sample bytes sent
 * for them.
 */
derived: number, stagedBytes: number, 
/**
 * Tiles no page had room for.
 */
overflowed: number, 
/**
 * Pages turned into triangles, for baked probes and a masked tile's rays.
 */
expanded: number, };

/**
 * The ground's shadows past the sun's cascades (`heightfieldShadows`).
 */
export type ProductHostTerrainShadowStatistics = { 
/**
 * Why the maps are not drawn, though the setting asks for them.
 */
refused: string | null, 
/**
 * The maps now looked up, and how far from the camera they reach.
 */
maps: number, reach: number, 
/**
 * The tiles drawn into them, and how far the resident ground stretches
 * from the camera: a ridge past it shades nothing.
 */
tiles: number, ground: number, 
/**
 * Maps drawn since the renderer was made.
 */
drawn: number, bytes: number, };

/**
 * A simulation step and when something happened to it, in Unix
 * milliseconds.
 */
export type ProductHostTimedStep = { atUnixMs: number, step: number, };

/**
 * The UI page's repaints the window imported: how many, how many imports
 * failed, the median host-thread cost of a recent one (for Chromium
 * importing it, for Servo painting it too), and when the frames first
 * drawing recent ones were presented, in Unix milliseconds.
 */
export type ProductHostUiRepaints = { count: number, errors: number, medianMs: number, shownAtUnixMs: Array<number>, };

/**
 * One complete C# update callback observation. Durations are integer
 * microseconds so the diagnostics wire remains canonical and float-free.
 */
export type ProductHostUpdateAttribution = { runtime: ProductHostRuntimeBinding | null, simulationStep: CanonicalU64, admittedStepCount: CanonicalU64, postCallbackDurationUs: CanonicalU64, callbackDurationUs: CanonicalU64, characterStepCalls: CanonicalU64, characterStepDurationUs: CanonicalU64, 
/**
 * Controller casts reported by character-step receipts; this is not a
 * low-level narrow-phase counter.
 */
characterStepCastCount: CanonicalU64, 
/**
 * Projection entries admitted by conservative character-query bounds,
 * plus active obstacles that have no cached projection bound.
 */
characterStepCandidateCount: CanonicalU64, 
/**
 * Actual Parry character cast/contact calls, nested within the logical
 * controller cast count and candidate count.
 */
characterStepNarrowPhaseCount: CanonicalU64, voxelResidencyCalls: CanonicalU64, voxelResidencyDurationUs: CanonicalU64, voxelScenePresentationCalls: CanonicalU64, voxelScenePresentationDurationUs: CanonicalU64, };

/**
 * Host-owned rolling distribution and long-lived slowest complete update.
 */
export type ProductHostUpdateAttributionSnapshot = { sampleCount: CanonicalU64, callbackDurationUsP50: CanonicalU64, callbackDurationUsP95: CanonicalU64, callbackDurationUsMax: CanonicalU64, latest: ProductHostUpdateAttribution, 
/**
 * Slowest complete callback retained in the current rolling window.
 */
rollingSlowest: ProductHostUpdateAttribution, rollingSlowestAgeMs: CanonicalU64, 
/**
 * Slowest complete callback observed for this host lifetime.
 */
slowest: ProductHostUpdateAttribution, slowestAgeMs: CanonicalU64, 
/**
 * The window's updates that took longest with what followed each
 * callback counted in, slowest first. A tool joins them to what the
 * product timed by their steps.
 */
slowestUpdates: Array<ProductHostUpdateAttribution>, };

/**
 * The last primary frame's render resolution, the output it was brought
 * to, and the upscale stage that did it.
 */
export type ProductHostUpscaleStatistics = { 
/**
 * `bilinear`, `taau` or `dlss`; absent while the views draw straight
 * into the output.
 */
method?: string, 
/**
 * Why DLSS does not draw while the settings ask for it, in NGX's words
 * where it has them; TAAU draws in its place.
 */
dlssRefused?: string, 
/**
 * The render resolution the primary views drew at, in pixels.
 */
render: [number, number], 
/**
 * The output's size, in pixels.
 */
output: [number, number], };

/**
 * The voxel bodies drawn from their cells: where the cells are stored, and
 * what definitions and edits sent the GPU.
 */
export type ProductHostVoxelVolumeStatistics = { volumes: number, 
/**
 * Places in use, one for each 16-cell tile with a solid cell (two for
 * one that names more than 255 palette entries), and the places there
 * are.
 */
tilesUsed: number, tiles: number, 
/**
 * Bytes of the cells, of the tiles' and palettes' rows, and of the
 * materials' textures.
 */
atlasBytes: number, rowBytes: number, mapBytes: number, 
/**
 * Volumes defined and edits applied since the renderer was made, and
 * the bytes each sent.
 */
defined: number, definedBytes: number, edits: number, editedBytes: number, 
/**
 * Times the store was made larger, and the bytes moved to the larger
 * ones.
 */
grown: number, grownBytes: number, 
/**
 * Tiles that draw empty because the store is as large as the device
 * allows, and what stopped it; absent while it can grow.
 */
tilesRefused: number, refused?: string, };

/**
 * The weather drawn over the land (`Weather.Show`).
 */
export type ProductHostWeatherMapStatistics = { 
/**
 * Why the device draws none of it: the scene's own cloud layer and
 * wetness stand then.
 */
refused?: string, 
/**
 * How far the weather it has now has gone over into the next, 0 to 1.
 */
goneOver: number, 
/**
 * The milliseconds a worker took to make the two.
 */
workedMs: number, 
/**
 * What the weather keeps on the GPU.
 */
bytes: number, };

/**
 * How wet the scene's lit surfaces are, as the world pass draws them.
 */
export type ProductHostWetnessStatistics = { 
/**
 * How wet, 0 to 1.
 */
wetness: number, 
/**
 * How much standing water gathers in puddles, 0 to 1.
 */
puddles: number, 
/**
 * How far the puddles are frozen, 0 (water) to 1 (ice).
 */
frozen: number, };

/**
 * Milliseconds of each stage of presenting a frame: waiting after the frame
 * before until the next refresh is near (the window's UI works meanwhile),
 * waiting for the swapchain image, the UI's own work before drawing,
 * waiting for the scene, encoding and submitting the frame, and presenting
 * it. They add up to the time since the frame before, but for
 * `acquire_gpu`: the part of `acquire` that waited for the GPU to finish the
 * frame before the last.
 */
export type ProductHostWindowStages = { wait: number, acquire: number, acquireGpu: number, ui: number, lock: number, draw: number, present: number, };

/**
 * What the recent frames the desktop window presented cost, and when they
 * reached it.
 */
export type ProductHostWindowStatistics = { 
/**
 * The web engine drawing the UI page: `chromium`, or Servo's version and
 * the GL renderer it draws with.
 */
ui: string | null, 
/**
 * Another window is in front, so the player's frame rate for the
 * background holds (`backgroundFrameRate`).
 */
behind: boolean, recentFrames: number, framesPerSecond: number, medianMs: ProductHostWindowStages, 
/**
 * When each recent frame was presented, the step it showed, the
 * presentation time it drew at and what its stages took.
 */
shown: Array<ProductHostPresentedFrame>, 
/**
 * When recent key and mouse button events reached the window, in Unix
 * milliseconds.
 */
inputsReceivedAtUnixMs: Array<number>, uiRepaints: ProductHostUiRepaints, };

export type RuntimeDiagnosticDisposition = "accepted" | "rejected-recoverable" | "degraded" | "resync-required" | "terminal";

export type RuntimeDiagnosticEvent = { sequence: CanonicalU64, monotonicNanoseconds: CanonicalU64, severity: RuntimeDiagnosticSeverity, disposition: RuntimeDiagnosticDisposition, source: string, code: string, message: string, runtime?: RuntimeDiagnosticRuntimeBinding, correlation?: string, fields?: Array<RuntimeDiagnosticField>, };

export type RuntimeDiagnosticField = { key: string, value: string, };

/**
 * Runtime provenance attached to a diagnostic without depending on a host
 * transport binding type.
 */
export type RuntimeDiagnosticRuntimeBinding = { instanceId: CanonicalU64, generation: CanonicalU64, controlRevision: CanonicalU64, };

export type RuntimeDiagnosticSeverity = "debug" | "info" | "warning" | "error";
