//! The render tests' one harness: scenes applied through `PresentationWorld`
//! as the runtime applies them, rendered offscreen, and compared with
//! reference PNGs in `tests/screenshots/` at the tolerance
//! `tests/screenshots.rs` documents.

#![allow(dead_code, reason = "each test binary uses a subset")]

pub mod not_run;
pub mod splat_glb;

use std::{
    borrow::Cow,
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use animation_pose::{AnimatedScene, Completion, ControllerPlayback, PoseModel};
use asset_import::{import_trusted_glb, ParsedGlb};

use render_host_contracts::{
    RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
    RendererCompositionView, RendererViewComposition, RendererViewTarget, RendererViewport,
};
use render_model::*;
use render_presentation::{PresentationFrameDiff, PresentationWorld};
use render_wgpu::{
    decode_png_rgba, encode_png, ApplyIssue, FrameStats, Gpu, OffscreenTarget, Renderer,
    RendererOptions, ResourceSource,
};

pub const WIDTH: u32 = 320;
pub const HEIGHT: u32 = 180;
pub const CHANNEL_TOLERANCE: u8 = 12;
pub const DIFFERING_PIXEL_FRACTION: f64 = 0.002;

/// A GLB opened as the runtime opens product content, under an identity no
/// other has.
pub fn open_glb(bytes: &[u8]) -> AnimatedMeshAsset {
    static OPENED: AtomicU64 = AtomicU64::new(0);
    let identity = format!("glb-{}", OPENED.fetch_add(1, Ordering::Relaxed));
    let glb = ParsedGlb::decode(bytes).expect("a GLB");
    let opened = import_trusted_glb(&glb, &identity);
    opened
        .mesh
        .unwrap_or_else(|| panic!("the GLB opens: {:?}", opened.diagnostics))
}

/// A file of the repository's `fixtures/`.
pub fn fixture(path: &str) -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures");
    std::fs::read(root.join(path)).unwrap_or_else(|error| panic!("read {path}: {error}"))
}

#[derive(Default)]
pub struct Resources(HashMap<String, Arc<[u8]>>);

impl ResourceSource for Resources {
    fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
        self.0.get(identity).map(|bytes| Cow::Borrowed(&bytes[..]))
    }

    /// Shared, as the runtime's resources are.
    fn shared(&self, identity: &str) -> Option<render_wgpu::SharedBytes> {
        self.0
            .get(identity)
            .map(|bytes| Arc::new(Arc::clone(bytes)) as render_wgpu::SharedBytes)
    }
}

impl Resources {
    /// Hold resource bytes under their runtime identity.
    pub fn insert(&mut self, identity: &str, bytes: Vec<u8>) {
        self.0.insert(identity.to_owned(), bytes.into());
    }

    /// Admit an RGBA8 image as a resource-backed texture, as the runtime does.
    pub fn texture(
        &mut self,
        id: &str,
        width: u32,
        height: u32,
        rgba: &[u8],
        wrap: TextureWrap,
    ) -> TextureDescriptor {
        self.filtered_texture(id, [width, height], rgba, TextureFilter::Nearest, wrap)
    }

    /// The same, clamped and read with `filter`: the op defining it and its
    /// identity.
    pub fn define_texture(
        &mut self,
        id: &str,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: TextureFilter,
    ) -> (RenderDiff, String) {
        let texture = self.filtered_texture(id, [width, height], rgba, filter, TextureWrap::Clamp);
        let payload = texture.payload.as_ref().expect("resource payload");
        let identity = payload.identity.clone();
        (RenderDiff::DefineTexture { texture }, identity)
    }

    /// The same, read with `filter` and `wrap`.
    pub fn filtered_texture(
        &mut self,
        id: &str,
        [width, height]: [u32; 2],
        rgba: &[u8],
        filter: TextureFilter,
        wrap: TextureWrap,
    ) -> TextureDescriptor {
        let png = encode_png(width, height, rgba).expect("encode fixture texture");
        let texture =
            TextureDescriptor::admit_png_rgba8_resource(id.to_owned(), &png, filter, wrap, 1)
                .expect("admit fixture texture");
        if let Some(TexturePayloadSource::Resource { resource }) =
            texture.payload.as_ref().map(|payload| &payload.source)
        {
            self.0.insert(resource.clone(), png.into());
        }
        texture
    }
}

pub struct Harness {
    /// Applying waits for what the workers prepare (`Renderer::
    /// settle_prepared`), as a snapshot does, so what is drawn next draws
    /// it: a product shader's variants among it. Tests of the waiting itself
    /// turn it off.
    pub settle: bool,
    pub gpu: Gpu,
    pub world: PresentationWorld,
    pub renderer: Renderer,
    pub target: OffscreenTarget,
    pub resources: Resources,
    /// The Engine's one evaluation of the scene's poses, as the services
    /// keep it: each applied change is followed by the poses it changed.
    pub poses: AnimatedScene,
    /// `once` clips that played to their end, as the Engine learned of them.
    pub completions: Vec<Completion>,
}

/// The devices of a test binary, one without ray queries and one with them
/// where the GPU has them: made together by the first test that asks for
/// either. The Vulkan loader before 1.4.345 crashes in
/// `vkSetDebugUtilsObjectNameEXT` where one thread makes a device while
/// another names an object, so none is made once a test has one.
fn gpus() -> &'static [Gpu; 2] {
    static GPUS: std::sync::OnceLock<[Gpu; 2]> = std::sync::OnceLock::new();
    GPUS.get_or_init(|| {
        let gpus = [Gpu::headless(), Gpu::headless_with_ray_queries()]
            .map(|gpu| gpu.expect("screenshot tests need a wgpu adapter"));
        not_run::drawn_with(&gpus[0]);
        gpus
    })
}

/// The test binary's device, as the runtime makes one.
pub fn gpu() -> Gpu {
    gpus()[0].clone()
}

/// `gpu` with ray queries: one test on it at a time, for as long as the test
/// holds the turn. Tests sharing a ray-query device at once hang on RADV.
pub fn ray_gpu() -> (std::sync::MutexGuard<'static, ()>, Gpu) {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let gpu = gpus()[1].clone();
    not_run::asked_for_rays(&gpu);
    (turn, gpu)
}

/// `gpu` for a binary that tests refusals: its one device, no buffer or
/// binding over `bytes`.
pub fn limited_gpu(bytes: u64) -> Gpu {
    static GPU: std::sync::OnceLock<Gpu> = std::sync::OnceLock::new();
    GPU.get_or_init(|| Gpu::headless_with_binding_limit(bytes).expect("a limited wgpu device"))
        .clone()
}

/// Fail an explicitly selected visual test if WGPU resolved to a software
/// adapter. The normal software suite leaves these tests ignored; running
/// them explicitly on llvmpipe would otherwise make the missing GPU claim
/// look like a pass.
#[track_caller]
pub fn require_hardware_adapter(gpu: &Gpu, scenario: &str) {
    let selected = std::env::var("WGPU_ADAPTER_NAME").unwrap_or_else(|_| "<wgpu default>".into());
    assert!(
        !gpu.is_software(),
        "{scenario} requires a hardware adapter, but WGPU selected a software adapter (WGPU_ADAPTER_NAME={selected}); select an actual GPU"
    );
}

impl Harness {
    pub fn new(options: RendererOptions) -> Self {
        Self::on(gpu(), options)
    }

    /// The world's linear light from `camera`, before the analytic fog,
    /// exposure and tone mapping, and without the background.
    pub fn world_light(&mut self, camera: &RendererCompositionCamera) -> Vec<[f32; 3]> {
        self.renderer.set_linear_tap(true);
        self.render(camera);
        let picture = self.renderer.linear_picture().expect("a frame drew");
        self.renderer.set_linear_tap(false);
        picture
            .light
            .iter()
            .map(|&[r, g, b, _]| [r, g, b])
            .collect()
    }

    /// The offline reference of the light rows' light straight on what
    /// `camera` sees, and what that gives off itself, at the harness's size;
    /// `None` on a device without rays.
    pub fn rows_reference(&mut self, camera: &RendererCompositionCamera) -> Option<Vec<[f32; 3]>> {
        use render_wgpu::ReferencePart::{Emission, LightRows};
        self.parts_reference(camera, 32, &[Emission, LightRows])
    }

    /// The sum of `parts` of the offline reference's light at what `camera`
    /// sees first, of four batches of `samples` a pixel.
    pub fn parts_reference(
        &mut self,
        camera: &RendererCompositionCamera,
        samples: u32,
        parts: &[render_wgpu::ReferencePart],
    ) -> Option<Vec<[f32; 3]>> {
        self.renderer.ray_reference_refusal().is_none().then(|| {
            self.renderer
                .set_view_composition(&composition_of(camera.clone()), 0.0);
            let request = render_wgpu::ReferenceRequest {
                width: WIDTH,
                height: HEIGHT,
                samples,
                batches: 4,
                surfaces: 1,
                ..Default::default()
            };
            let light = self
                .renderer
                .render_reference(request, 0.0, |_| {})
                .expect("the reference renders");
            let mut sum = vec![[0.0; 3]; (WIDTH * HEIGHT) as usize];
            for &part in parts {
                for (sum, more) in sum.iter_mut().zip(light.light(part)) {
                    for (sum, more) in sum.iter_mut().zip(more) {
                        *sum += more;
                    }
                }
            }
            sum
        })
    }

    /// A harness on its own device: one a test binary makes once.
    pub fn on(gpu: Gpu, options: RendererOptions) -> Self {
        Self {
            settle: true,
            renderer: Renderer::new(&gpu, options),
            target: OffscreenTarget::new(&gpu, WIDTH, HEIGHT, 4),
            world: PresentationWorld::default(),
            resources: Resources::default(),
            poses: AnimatedScene::default(),
            completions: Vec::new(),
            gpu,
        }
    }

    /// Apply ops through the retained model and hand the renderer its delta.
    /// Returns the delta the renderer received.
    pub fn apply(&mut self, ops: Vec<RenderDiff>) -> RenderFrameDiff {
        let frame = RenderFrameDiff { ops };
        self.poses.observe_frame(&frame);
        let delta = self
            .world
            .apply(frame)
            .expect("retained model admits the fixture");
        let mut issues = self.renderer.apply(&delta, &self.resources);
        if self.settle {
            issues.extend(self.renderer.settle_prepared());
        }
        assert!(
            issues.is_empty(),
            "renderer skipped fixture ops: {issues:?}"
        );
        self.settle_poses();
        delta
    }

    /// Take the scene down, its nodes, definitions and environment, so the
    /// next one a test applies draws as on a new harness. A renderer and its
    /// pipelines take about a second to make on llvmpipe and a frame 10 ms,
    /// so a test drawing many small scenes keeps one harness for them. The
    /// renderer's options, its time and its particles stay as they are.
    pub fn clear(&mut self) {
        let scene = self.world.snapshot().frame.ops;
        self.apply(scene.into_iter().rev().filter_map(undone).collect());
        assert_eq!(
            self.world.snapshot().frame,
            PresentationWorld::default().snapshot().frame,
            "nothing of the scene is left"
        );
    }

    /// Apply a presentation frame through the retained model, as `apply`.
    pub fn apply_presentation(&mut self, frame: PresentationFrameDiff) -> Vec<ApplyIssue> {
        self.world
            .apply_presentation(&frame)
            .expect("retained model admits the fixture");
        let mut issues = self
            .renderer
            .apply_presentation(&frame, &self.resources, &|_| None);
        if self.settle {
            issues.extend(self.renderer.settle_prepared());
        }
        issues
    }

    /// Gives node `handle` a playback command, as the services do.
    pub fn play(&mut self, handle: u64, command: AnimatedMeshPlaybackCommand) {
        self.animate(|poses, now| poses.play(RenderHandle::new(handle), &command, now));
    }

    /// Replaces node `handle`'s pose controls.
    pub fn controls(&mut self, handle: u64, controls: AnimatedMeshPose) {
        self.animate(|poses, _| poses.set_controls(RenderHandle::new(handle), controls));
    }

    /// Drives node `handle` by a controller, or lets it go.
    pub fn drive(&mut self, handle: u64, controller: Option<ControllerPlayback>) {
        self.animate(|poses, _| poses.drive(RenderHandle::new(handle), controller));
    }

    /// Tells the scene's instances what they play, given the Engine time it
    /// takes effect at, and evaluates the poses that changes.
    pub fn animate(&mut self, tell: impl FnOnce(&mut AnimatedScene, f64)) {
        tell(&mut self.poses, self.world.elapsed_seconds());
        self.settle_poses();
    }

    /// Engine time reaches `seconds`, as a committed call that admitted it:
    /// the retained world and the renderer move there, and the poses that
    /// can change are evaluated there.
    pub fn at(&mut self, seconds: f64) {
        let ahead = seconds - self.world.elapsed_seconds();
        assert!(ahead >= 0.0, "Engine time runs forward: {seconds}");
        self.world.advance_elapsed(ahead);
        self.renderer.set_animation_time(seconds);
        self.settle_poses();
    }

    /// The poses the last change can have changed, evaluated as the Engine
    /// evaluates them when a call settles, applied like any change.
    fn settle_poses(&mut self) {
        let resources = &self.resources;
        let settled = self.poses.settle(
            self.world.elapsed_seconds(),
            &self.world,
            &|asset| decoded(resources, asset),
            0,
        );
        self.completions.extend(settled.completions);
        if settled.poses.is_empty() {
            return;
        }
        let delta = self
            .world
            .apply(settled.poses)
            .expect("retained model admits the poses");
        let issues = self.renderer.apply(&delta, &self.resources);
        assert!(issues.is_empty(), "renderer skipped poses: {issues:?}");
    }

    pub fn render(&mut self, camera: &RendererCompositionCamera) -> (FrameStats, Vec<u8>) {
        let stats = self.renderer.render_offscreen(camera, &self.target);
        (stats, self.target.read_rgba(&self.gpu))
    }

    /// The committed view composition drawn at `time`.
    pub fn composition(&mut self, time: f64) -> (FrameStats, Vec<u8>) {
        let stats = self.renderer.render_view_composition(&self.target, time);
        (stats, self.target.read_rgba(&self.gpu))
    }

    /// What a new renderer with the same options, given the retained world
    /// whole, draws on the same target: what the changes applied one by one
    /// must draw too.
    pub fn render_fresh(&self, camera: &RendererCompositionCamera) -> (FrameStats, Vec<u8>) {
        let (_, stats) = self.fresh(camera);
        (stats, self.target.read_rgba(&self.gpu))
    }

    /// That new renderer, once it has drawn.
    pub fn fresh(&self, camera: &RendererCompositionCamera) -> (Renderer, FrameStats) {
        let mut renderer = Renderer::new(&self.gpu, self.renderer.options());
        let mut issues = renderer.apply(&self.world.snapshot().frame, &self.resources);
        issues.extend(renderer.settle_prepared());
        assert!(issues.is_empty(), "the snapshot applies: {issues:?}");
        let stats = renderer.render_offscreen(camera, &self.target);
        (renderer, stats)
    }

    /// The shadow maps are, texel by texel, what `drawn` holds of the same
    /// scene from the same view.
    pub fn assert_shadow_maps(&self, drawn: &Renderer, what: &str) {
        let (maps, others) = (self.renderer.read_shadow_maps(), drawn.read_shadow_maps());
        assert_eq!(maps.len(), others.len(), "{what}: layers");
        for (layer, (map, other)) in maps.iter().zip(&others).enumerate() {
            assert_eq!(map.size, other.size, "{what}: layer {layer}");
            let off: Vec<usize> = (0..map.depths.len())
                .filter(|&texel| map.depths[texel].to_bits() != other.depths[texel].to_bits())
                .collect();
            let first = (off.first()).map(|at| (at % map.size as usize, at / map.size as usize));
            assert_eq!(off.len(), 0, "{what}: layer {layer} from {first:?}");
        }
    }
}

/// What takes back an op of a scene's snapshot; None for one that goes with
/// its node.
fn undone(op: RenderDiff) -> Option<RenderDiff> {
    Some(match op {
        RenderDiff::Create { handle, parent, .. }
        | RenderDiff::CreateLight { handle, parent, .. }
        | RenderDiff::CreateStaticMeshInstance { handle, parent, .. }
        | RenderDiff::CreateAnimatedMeshInstance { handle, parent, .. }
        | RenderDiff::CreateScatterPatch { handle, parent, .. }
        | RenderDiff::CreateSprite { handle, parent, .. }
        | RenderDiff::CreateSpriteBatch { handle, parent, .. }
        | RenderDiff::CreatePartsRig { handle, parent, .. }
        | RenderDiff::CreateVoxelVolumeInstance { handle, parent, .. } => {
            if parent.is_some() {
                return None;
            }
            RenderDiff::Destroy { handle }
        }
        RenderDiff::DefineTexture { texture } => RenderDiff::ReleaseTexture { id: texture.id },
        RenderDiff::DefineShader { shader } => RenderDiff::ReleaseShader { id: shader.id },
        RenderDiff::DefineMaterial { material } => RenderDiff::ReleaseMaterial { id: material.id },
        RenderDiff::DefineSpriteAtlas { atlas } => RenderDiff::ReleaseSpriteAtlas { id: atlas.id },
        RenderDiff::DefineStaticMesh { asset } => {
            RenderDiff::ReleaseStaticMesh { asset: asset.asset }
        }
        RenderDiff::DefineAnimatedMesh { asset } => {
            RenderDiff::ReleaseAnimatedMesh { asset: asset.asset }
        }
        RenderDiff::DefinePartsRig { asset } => RenderDiff::ReleasePartsRig { asset: asset.id },
        RenderDiff::DefineVoxelVolume { volume } => {
            RenderDiff::ReleaseVoxelVolume { volume: volume.id }
        }
        RenderDiff::Environment(op) => RenderDiff::Environment(match op {
            EnvironmentOp::SetSkyBackground { .. } | EnvironmentOp::SetBackgroundColor { .. } => {
                EnvironmentOp::SetSkyBackground { background: None }
            }
            EnvironmentOp::SetToneMapping { .. } => EnvironmentOp::SetToneMapping {
                tone_mapping: ToneMappingDescriptor::NONE,
            },
            EnvironmentOp::SetFog { .. } => EnvironmentOp::SetFog { fog: None },
            EnvironmentOp::SetBloom { .. } => EnvironmentOp::SetBloom { bloom: None },
            EnvironmentOp::SetAutoExposure { .. } => EnvironmentOp::SetAutoExposure {
                auto_exposure: None,
            },
            EnvironmentOp::SetColorGrading { .. } => EnvironmentOp::SetColorGrading {
                color_grading: None,
            },
            EnvironmentOp::SetAtmosphere { .. } => {
                EnvironmentOp::SetAtmosphere { atmosphere: None }
            }
            EnvironmentOp::SetSunShafts { .. } => EnvironmentOp::SetSunShafts { sun_shafts: None },
            EnvironmentOp::SetWind { .. } => EnvironmentOp::SetWind { wind: None },
            EnvironmentOp::SetVolumetricFog { .. } => EnvironmentOp::SetVolumetricFog {
                fog: VolumetricFogDescriptor::DEFAULT,
            },
            // Add what a test that clears its scene sets.
            other => panic!("no way back from {other:?}"),
        }),
        _ => return None,
    })
}

/// An animated mesh asset decoded from the resources it names, as the Engine
/// decodes one to pose it.
pub fn decoded(resources: &Resources, asset: &AnimatedMeshAsset) -> Option<Arc<PoseModel>> {
    let hash = asset.identity.as_deref()?;
    let bytes = resources.bytes(&format!(
        "animated-mesh-resource/{}",
        hash.trim_start_matches("sha256:")
    ))?;
    PoseModel::decode(asset, &bytes, |identity| resources.bytes(identity))
        .ok()
        .map(Arc::new)
}

/// Admit a fixture GLB as the runtime does and hold its resource.
pub fn admit(harness: &mut Harness, path: &str) -> AnimatedMeshAsset {
    admit_bytes(harness, fixture(path))
}

/// The GLB `bytes`, imported and served.
pub fn admit_bytes(harness: &mut Harness, bytes: Vec<u8>) -> AnimatedMeshAsset {
    let imported = open_glb(&bytes);
    // The runtime serves the admitted bytes under their content identity.
    let hash = imported.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    imported
}

/// No scene entity stands anywhere.
pub const NO_ENTITIES: &dyn Fn(u64) -> Option<[f32; 3]> = &|_| None;

pub fn camera(
    position: [f64; 3],
    yaw_degrees: f64,
    pitch_degrees: f64,
) -> RendererCompositionCamera {
    camera_from("fixture-camera", 0.1, position, yaw_degrees, pitch_degrees)
}

/// A camera a composition's views name, seeing from 5 cm on.
pub fn named_camera(
    id: &str,
    position: [f64; 3],
    yaw_degrees: f64,
    pitch_degrees: f64,
) -> RendererCompositionCamera {
    camera_from(id, 0.05, position, yaw_degrees, pitch_degrees)
}

fn camera_from(
    id: &str,
    near: f64,
    position: [f64; 3],
    yaw_degrees: f64,
    pitch_degrees: f64,
) -> RendererCompositionCamera {
    RendererCompositionCamera {
        id: id.to_owned(),
        pose: RendererCameraPose {
            position,
            pitch_degrees,
            yaw_degrees,
        },
        basis: None,
        projection: RendererCameraProjection::Perspective {
            fov_y_degrees: 60.0,
            near,
            far: 100.0,
        },
        motion: None,
        viewmodel_fov_y_degrees: 0.0,
    }
}

/// One primary view of `camera` over the whole output.
pub fn composition_of(camera: RendererCompositionCamera) -> RendererViewComposition {
    RendererViewComposition {
        views: vec![RendererCompositionView {
            id: "main".to_owned(),
            camera_id: camera.id.clone(),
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
        cameras: vec![camera],
        targets: Vec::new(),
        presentations: Vec::new(),
    }
}

pub fn viewport(x: f64, y: f64, width: f64, height: f64) -> RendererViewport {
    RendererViewport {
        x,
        y,
        width,
        height,
    }
}

pub fn primary_view(
    id: &str,
    camera: &str,
    area: RendererViewport,
    order: u64,
) -> RendererCompositionView {
    RendererCompositionView {
        id: id.to_owned(),
        camera_id: camera.to_owned(),
        target: RendererViewTarget::Primary,
        viewport: area,
        order,
        viewport_anchor: None,
    }
}

pub fn composition(
    cameras: Vec<RendererCompositionCamera>,
    views: Vec<RendererCompositionView>,
) -> RendererViewComposition {
    RendererViewComposition {
        cameras,
        targets: Vec::new(),
        views,
        presentations: Vec::new(),
    }
}

pub fn transform(translation: [f32; 3], yaw_degrees: f32, scale: [f32; 3]) -> Transform {
    let half = yaw_degrees.to_radians() * 0.5;
    Transform {
        translation,
        rotation: [0.0, half.sin(), 0.0, half.cos()],
        scale,
    }
}

/// An inline triangle mesh with position, normal and uv, one group per
/// `(slot, index count)` in order.
pub fn payload(
    positions: Vec<f32>,
    normals: Vec<f32>,
    uvs: Vec<f32>,
    indices: Vec<u32>,
    groups: &[(u16, u32)],
) -> MeshPayloadDescriptor {
    inline_payload(positions, normals, Some(uvs), indices, groups)
}

/// An inline, single-group triangle mesh with position and normal alone.
pub fn plain_payload(
    positions: Vec<f32>,
    normals: Vec<f32>,
    indices: Vec<u32>,
) -> MeshPayloadDescriptor {
    let groups = [(0, indices.len() as u32)];
    inline_payload(positions, normals, None, indices, &groups)
}

fn inline_payload(
    positions: Vec<f32>,
    normals: Vec<f32>,
    uvs: Option<Vec<f32>>,
    indices: Vec<u32>,
    groups: &[(u16, u32)],
) -> MeshPayloadDescriptor {
    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
    for point in positions.as_chunks::<3>().0 {
        for axis in 0..3 {
            min[axis] = min[axis].min(point[axis]);
            max[axis] = max[axis].max(point[axis]);
        }
    }
    let mut start = 0;
    let groups = groups
        .iter()
        .map(|(slot, count)| {
            let group = MeshGroupDescriptor {
                material_slot: *slot,
                start,
                count: *count,
            };
            start += count;
            group
        })
        .collect();
    let attribute = |name, components| MeshAttribute {
        name,
        components,
        kind: MeshAttributeKind::F32,
    };
    let mut attributes = vec![
        attribute(MeshAttributeName::Position, 3),
        attribute(MeshAttributeName::Normal, 3),
    ];
    if uvs.is_some() {
        attributes.push(attribute(MeshAttributeName::Uv, 2));
    }
    MeshPayloadDescriptor {
        texture_space: None,
        distance_field: None,
        layout: MeshBufferLayout {
            vertex_count: (positions.len() / 3) as u32,
            index_count: indices.len() as u32,
            index_width: MeshIndexWidth::U32,
            attributes,
        },
        groups,
        bounds: MeshBoundsDescriptor { min, max },
        source: MeshPayloadSource::Inline {
            positions: positions.into(),
            normals: normals.into(),
            uvs: uvs.map(Into::into),
            colors: None,
            indices: indices.into(),
        },
        provenance: MeshProvenance::Generated,
        layer_weights: None,
        layer_palette: Vec::new(),
        billboard: false,
        vertex_occlusion: false,
        morph: None,
        product_data: None,
        water_bed: None,
        closed_solid: None,
    }
}

/// An axis-aligned box from `min` to `max` with per-face normals; each face's
/// uv spans 0..1. Faces are grouped by `slots(face normal)`, in face order.
pub fn box_mesh(
    min: [f32; 3],
    max: [f32; 3],
    slot: impl Fn([f32; 3]) -> u16,
) -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let mut groups: Vec<(u16, u32)> = Vec::new();
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    let center: [f32; 3] = std::array::from_fn(|axis| (min[axis] + max[axis]) * 0.5);
    let half: [f32; 3] = std::array::from_fn(|axis| (max[axis] - min[axis]) * 0.5);
    for (normal, u, v) in faces {
        let base = (positions.len() / 3) as u32;
        for (su, sv, uv) in [
            (-1.0, -1.0, [0.0, 1.0]),
            (1.0, -1.0, [1.0, 1.0]),
            (1.0, 1.0, [1.0, 0.0]),
            (-1.0, 1.0, [0.0, 0.0]),
        ] {
            for axis in 0..3 {
                positions
                    .push(center[axis] + (normal[axis] + u[axis] * su + v[axis] * sv) * half[axis]);
            }
            normals.extend_from_slice(&normal);
            uvs.extend_from_slice(&uv);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        let face_slot = slot(normal);
        match groups.last_mut() {
            Some((last, count)) if *last == face_slot => *count += 6,
            _ => groups.push((face_slot, 6)),
        }
    }
    payload(positions, normals, uvs, indices, &groups)
}

/// A unit box centred on the origin with per-face normals and no uv.
pub fn cube() -> MeshPayloadDescriptor {
    let mut cube = box_mesh([-0.5; 3], [0.5; 3], |_| 0);
    cube.layout.attributes.pop();
    if let MeshPayloadSource::Inline { uvs, .. } = &mut cube.source {
        *uvs = None;
    }
    cube
}

/// A floor plane of side `size` at y = 0, without uv.
pub fn floor(size: f32) -> MeshPayloadDescriptor {
    let h = size * 0.5;
    plain_payload(
        vec![-h, 0.0, h, h, 0.0, h, h, 0.0, -h, -h, 0.0, -h],
        [0.0, 1.0, 0.0].repeat(4),
        vec![0, 1, 2, 0, 2, 3],
    )
}

/// A post standing on its origin, 0.3 m across and 1 m tall.
pub fn post() -> MeshPayloadDescriptor {
    let mut payload = cube();
    let MeshPayloadSource::Inline { positions, .. } = &mut payload.source else {
        unreachable!()
    };
    for point in positions.as_chunks_mut::<3>().0 {
        point[0] *= 0.3;
        point[1] += 0.5;
        point[2] *= 0.3;
    }
    payload.bounds = MeshBoundsDescriptor {
        min: [-0.15, 0.0, -0.15],
        max: [0.15, 1.0, 0.15],
    };
    payload
}

/// A post 2 m tall in sixteen rings, so that it can bow.
pub fn ringed_post() -> MeshPayloadDescriptor {
    const RINGS: usize = 16;
    let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for (across, toward) in [
        ([0.0, 1.0], [1.0, 0.0]),
        ([1.0, 0.0], [0.0, -1.0]),
        ([0.0, -1.0], [-1.0, 0.0]),
        ([-1.0, 0.0], [0.0, 1.0]),
    ] {
        let first = positions.len() as u32 / 3;
        for ring in 0..=RINGS {
            for side in [-0.15, 0.15] {
                positions.extend([
                    toward[0] * 0.15 - across[0] * side,
                    2.0 * ring as f32 / RINGS as f32,
                    toward[1] * 0.15 - across[1] * side,
                ]);
                normals.extend([toward[0], 0.0, toward[1]]);
            }
        }
        for ring in 0..RINGS as u32 {
            let at = first + ring * 2;
            indices.extend([at, at + 1, at + 3, at, at + 3, at + 2]);
        }
    }
    let mut payload = plain_payload(positions, normals, indices);
    payload.bounds = MeshBoundsDescriptor {
        min: [-0.15, 0.0, -0.15],
        max: [0.15, 2.0, 0.15],
    };
    payload
}

pub fn material(id: &str, color: [f32; 4], texture: Option<&str>) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        color,
        texture: texture.map(str::to_owned),
        roughness: 0.9,
        ..RenderMaterialDescriptor::plain(id)
    }
}

pub fn static_mesh(asset: &str, payload: MeshPayloadDescriptor, material: &str) -> RenderDiff {
    RenderDiff::DefineStaticMesh {
        asset: StaticMeshAsset {
            asset: asset.to_owned(),
            payload,
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: material.to_owned(),
            }],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        },
    }
}

/// A lit `material/{name}` and the static mesh `mesh/{name}` drawing
/// `payload` with it.
pub fn coloured_mesh(
    name: &str,
    payload: MeshPayloadDescriptor,
    color: [f32; 4],
) -> Vec<RenderDiff> {
    let id = format!("material/{name}");
    vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                roughness: 0.8,
                ..material(&id, color, None)
            },
        },
        static_mesh(&format!("mesh/{name}"), payload, &id),
    ]
}

pub fn instance(handle: u64, parent: Option<u64>, asset: &str, transform: Transform) -> RenderDiff {
    RenderDiff::CreateStaticMeshInstance {
        handle: RenderHandle::new(handle),
        parent: parent.map(RenderHandle::new),
        instance: StaticMeshInstanceDescriptor {
            asset: asset.to_owned(),
            transform,
            visible: true,
            material_overrides: Vec::new(),
            metadata: RenderMetadata::default(),
            layer: RenderLayer::Scene,
            shadow_casting: Default::default(),
        },
    }
}

pub fn animated(
    handle: u64,
    parent: Option<u64>,
    asset: &AnimatedMeshAsset,
    transform: Transform,
) -> RenderDiff {
    RenderDiff::CreateAnimatedMeshInstance {
        handle: RenderHandle::new(handle),
        parent: parent.map(RenderHandle::new),
        instance: AnimatedMeshInstanceDescriptor {
            splat: Default::default(),
            splat_groups: Vec::new(),
            splat_color_set: 0,
            instance_parameter: [0.0; 4],
            inspection: AnimatedMeshInspection::default(),
            asset: asset.asset.clone(),
            transform,
            visible: true,
            material_overrides: Vec::new(),
            metadata: RenderMetadata {
                source_entity: Some(handle),
                ..RenderMetadata::default()
            },
            layer: RenderLayer::Scene,
            shadow_casting: Default::default(),
        },
    }
}

/// `clip` held at `normalized_time` of its length.
pub fn sample(clip: &str, normalized_time: f32) -> AnimatedMeshPlaybackCommand {
    AnimatedMeshPlaybackCommand::Sample {
        clip: clip.to_owned(),
        normalized_time,
    }
}

/// A white directional light, node 77.
pub fn directional(direction: [f32; 3], shadow: bool) -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(77),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 3.0,
            enabled: true,
            direction,
            range: None,
            shadow_intent: if shadow {
                LightShadowIntent::Requested
            } else {
                LightShadowIntent::Disabled
            },
            shadow: Default::default(),
        },
    }
}

/// A floor and three coloured boxes around (0, 0, -4).
pub fn room() -> Vec<RenderDiff> {
    let mut ops = vec![RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [0.02, 0.03, 0.06, 1.0],
    })];
    ops.extend(coloured_mesh("floor", floor(10.0), [0.45, 0.45, 0.5, 1.0]));
    ops.extend(coloured_mesh("red", cube(), [0.85, 0.12, 0.1, 1.0]));
    ops.extend(coloured_mesh("green", cube(), [0.15, 0.75, 0.2, 1.0]));
    ops.extend(coloured_mesh("blue", cube(), [0.15, 0.3, 0.9, 1.0]));
    ops.extend([
        instance(
            1,
            None,
            "mesh/floor",
            transform([0.0, -0.5, -4.0], 0.0, [1.0; 3]),
        ),
        instance(
            10,
            None,
            "mesh/red",
            transform([-1.3, 0.0, -4.0], 30.0, [1.0; 3]),
        ),
        instance(
            11,
            None,
            "mesh/green",
            transform([0.0, 0.25, -5.2], 0.0, [1.5; 3]),
        ),
        instance(
            12,
            None,
            "mesh/blue",
            transform([1.3, 0.0, -3.6], -20.0, [1.0; 3]),
        ),
    ]);
    ops
}

pub fn group(handle: u64, parent: Option<u64>, transform: Transform) -> RenderDiff {
    let mut node = RenderNode::new(Geometry::Group);
    node.transform = transform;
    RenderDiff::Create {
        handle: RenderHandle::new(handle),
        parent: parent.map(RenderHandle::new),
        node,
    }
}

pub fn checker(size: u32, a: [u8; 4], b: [u8; 4]) -> Vec<u8> {
    (0..size * size)
        .flat_map(|index| {
            if (index % size + index / size).is_multiple_of(2) {
                a
            } else {
                b
            }
        })
        .collect()
}

/// Compare a frame of the harness's target with the reference, or write it
/// when blessing.
pub fn assert_screenshot(name: &str, rgba: &[u8]) {
    assert_screenshot_within(name, WIDTH, HEIGHT, rgba, DIFFERING_PIXEL_FRACTION);
}

/// The same for a `width` by `height` frame, at most `limit` of whose pixels
/// may differ.
pub fn assert_screenshot_within(name: &str, width: u32, height: u32, rgba: &[u8], limit: f64) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let reference = root.join("tests/screenshots").join(format!("{name}.png"));
    let encoded = encode_png(width, height, rgba).expect("encode screenshot");
    if std::env::var_os("RENDER_WGPU_BLESS").is_some() {
        std::fs::create_dir_all(reference.parent().unwrap()).unwrap();
        std::fs::write(&reference, encoded).unwrap();
        return;
    }
    let expected = std::fs::read(&reference).unwrap_or_else(|_| {
        panic!(
            "missing {}; run with RENDER_WGPU_BLESS=1",
            reference.display()
        )
    });
    let (expected_width, expected_height, expected) =
        decode_png_rgba(&expected).expect("decode reference");
    assert_eq!(
        (expected_width, expected_height),
        (width, height),
        "{name}: reference size"
    );
    let fraction = differing_pixels(&expected, rgba) as f64 / f64::from(width * height);
    if fraction > limit {
        let out = root.join("../../../target/render-wgpu-screenshots");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join(format!("{name}.png")), encoded).unwrap();
        panic!(
            "{name}: {:.2}% of pixels differ from the reference (limit {:.2}%); actual written to {}",
            fraction * 100.0,
            limit * 100.0,
            out.display()
        );
    }
}

/// How far the mean light of the pixels in `x` and `y` lies from the
/// reference's, over it, the farthest channel.
pub fn light_apart(
    light: &[[f32; 3]],
    reference: &[[f32; 3]],
    x: std::ops::Range<u32>,
    y: std::ops::Range<u32>,
) -> f32 {
    let mean = |light: &[[f32; 3]], channel: usize| {
        let pixels = y
            .clone()
            .flat_map(|row| x.clone().map(move |column| (row * WIDTH + column) as usize));
        let (sum, count) = pixels.fold((0.0, 0.0), |(sum, count), at| {
            (sum + light[at][channel], count + 1.0)
        });
        sum / count
    };
    (0..3)
        .map(|channel| {
            let wanted = mean(reference, channel);
            (mean(light, channel) - wanted) / wanted.max(1e-3)
        })
        .fold(0.0, |most: f32, apart| {
            if apart.abs() > most.abs() {
                apart
            } else {
                most
            }
        })
}

/// Pixels of two RGBA8 frames that differ by more than `CHANNEL_TOLERANCE`
/// in some channel.
pub fn differing_pixels(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(a, b)| {
            a.iter()
                .zip(b.iter())
                .any(|(a, b)| a.abs_diff(*b) > CHANNEL_TOLERANCE)
        })
        .count()
}

pub fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let start = ((y * width + x) * 4) as usize;
    rgba[start..start + 4].try_into().unwrap()
}

/// A pixel's colour at (x, y) of a frame of the harness's target.
pub fn rgb(rgba: &[u8], (x, y): (u32, u32)) -> [i32; 3] {
    let [r, g, b, _] = pixel(rgba, WIDTH, x, y);
    [r, g, b].map(i32::from)
}

/// The mean colour of a region of the frame.
pub fn mean(frame: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> [f32; 3] {
    let mut sum = [0f32; 3];
    let mut count = 0.0;
    for y in y {
        for x in x.clone() {
            let pixel = pixel(frame, WIDTH, x, y);
            for channel in 0..3 {
                sum[channel] += f32::from(pixel[channel]);
            }
            count += 1.0;
        }
    }
    sum.map(|value| value / count)
}

/// The red in a region of the frame, less its green.
pub fn redness(frame: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> f32 {
    let [red, green, _] = mean(frame, x, y);
    red - green
}

/// The mean luminance of a region of a frame, in 8-bit units.
pub fn luminance(rgba: &[u8], rows: std::ops::Range<u32>, columns: std::ops::Range<u32>) -> f64 {
    let mut total = 0.0;
    let mut count = 0.0;
    for y in rows {
        for x in columns.clone() {
            let at = ((y * WIDTH + x) * 4) as usize;
            total += 0.2126 * f64::from(rgba[at])
                + 0.7152 * f64::from(rgba[at + 1])
                + 0.0722 * f64::from(rgba[at + 2]);
            count += 1.0;
        }
    }
    total / count
}

/// Per-pixel luminance differences `with - without`, in 8-bit units.
pub fn differences(without: &[u8], with: &[u8]) -> Vec<i32> {
    without
        .as_chunks::<4>()
        .0
        .iter()
        .zip(with.as_chunks::<4>().0)
        .map(|(a, b)| {
            let luminance = |p: &[u8; 4]| i32::from(p[0]) + i32::from(p[1]) + i32::from(p[2]);
            (luminance(b) - luminance(a)) / 3
        })
        .collect()
}

/// The share of two frames' pixels that `differing_pixels` counts.
pub fn differing_fraction(a: &[u8], b: &[u8]) -> f64 {
    differing_pixels(a, b) as f64 / (a.len() / 4) as f64
}

/// The mean absolute difference of two images over their colour channels.
pub fn mean_difference(a: &[u8], b: &[u8]) -> f64 {
    let total: u64 = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .map(|(a, b)| (0..3).map(|c| u64::from(a[c].abs_diff(b[c]))).sum::<u64>())
        .sum();
    total as f64 / (a.len() / 4 * 3) as f64
}

/// The mean absolute difference of two images over all four channels.
pub fn mean_byte_difference(a: &[u8], b: &[u8]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / a.len() as f64
}

pub fn srgb_linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_srgb(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let encoded = if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// Values as a GLB buffer holds them.
pub fn floats(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

pub fn ray_scene_readout(renderer: &Renderer) -> render_wgpu::RaySceneReadout {
    renderer
        .gpu_readout()
        .ray_scene
        .expect("the ray scene is asked for")
}

/// Writes `rgba` under `RENDER_WGPU_TEST_IMAGES` when it is set, to look at.
pub fn keep(name: &str, rgba: &[u8]) {
    keep_sized(name, WIDTH, HEIGHT, rgba);
}

/// `keep` for a picture of `width` by `height`.
pub fn keep_sized(name: &str, width: u32, height: u32, rgba: &[u8]) {
    if let Some(directory) = std::env::var_os("RENDER_WGPU_TEST_IMAGES") {
        let png = encode_png(width, height, rgba).expect("png");
        std::fs::write(PathBuf::from(directory).join(format!("{name}.png")), png).expect("write");
    }
}

/// Output frames of `harness` drawn through its composition at each of
/// `moments` (presentation time, camera), with a tool's capture of `capture`
/// size between each two frames at the next frame's moment when one is
/// given: each output frame's picture. A capture is a reading
/// (`Renderer::capture_view_composition`), so the output frames must not
/// depend on whether it drew.
pub fn output_frames_around_captures(
    harness: &mut Harness,
    moments: &[(f64, RendererCompositionCamera)],
    capture: Option<(u32, u32)>,
) -> Vec<Vec<u8>> {
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
    let capture =
        capture.map(|(width, height)| OffscreenTarget::new(&harness.gpu, width, height, samples));
    let mut frames = Vec::new();
    for (index, (time, camera)) in moments.iter().enumerate() {
        harness.renderer.set_animation_time(*time);
        harness
            .renderer
            .set_view_composition(&composition_of(camera.clone()), *time);
        if let (Some(capture), true) = (&capture, index > 0) {
            harness
                .renderer
                .capture_view_composition(capture, *time, false);
        }
        harness
            .renderer
            .render_view_composition(&harness.target, *time);
        frames.push(harness.target.read_rgba(&harness.gpu));
    }
    frames
}

/// A cell of [`volume`]'s, in metres, and what it is made of.
pub const CELL: f32 = 0.125;
pub const VOLUME_MATERIAL: &str = "material/volume";

/// A volume of cells for which `solid` holds.
pub fn volume(id: &str, dims: [u32; 3], solid: impl Fn([u32; 3]) -> bool) -> RenderDiff {
    RenderDiff::DefineVoxelVolume {
        volume: VoxelVolume {
            id: id.to_owned(),
            cell_size: CELL,
            texture_origin: [0; 3],
            half_cells: false,
            corner_occlusion: 0.0,
            materials: vec![VOLUME_MATERIAL.to_owned()],
            palette: vec![VolumePaletteEntry::default(); 2],
            occupied: Some(VolumeBox {
                min: [0; 3],
                max: dims,
            }),
            cells: VolumeCells::from_fn(dims, |cell| u16::from(solid(cell))),
        },
    }
}

pub fn volume_instance(
    handle: u64,
    volume: &str,
    at: [f32; 3],
    in_place_of: Option<InPlaceOf>,
) -> RenderDiff {
    RenderDiff::CreateVoxelVolumeInstance {
        handle: RenderHandle::new(handle),
        parent: None,
        instance: VoxelVolumeInstanceDescriptor {
            volume: volume.to_owned(),
            transform: transform(at, 0.0, [1.0; 3]),
            visible: true,
            layer: RenderLayer::Scene,
            shadow_casting: ShadowCasting::Cast,
            metadata: RenderMetadata::default(),
            in_place_of,
        },
    }
}
