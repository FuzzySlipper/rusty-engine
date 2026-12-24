//! Renderer resource admission and the resource registry. Graphics, audio,
//! video and offline output read the same admitted bodies, and implicit
//! surfaces and spatial collision reach generated meshes here; the decoders
//! and slot bookkeeping stay private.

use crate::appearance::RuntimeAppearanceBridge;
use crate::composition::{borrowed_slice, CsharpEngineServicesError};
use crate::content::{ContentBytes, RetainedContent};
use crate::diagnostics::{warn_on_admission, AdmissionWarning};
use crate::operation_diagnostics::serve;
use asset_import::{
    admit_glb_source, import_trusted_glb, GlbImport, GlbSourceClosure, GltfResource, ParsedGlb,
    ResourceUris,
};
use csharp_engine_abi::{
    NativeFoliageMeshRequest, NativeMeshMaterialBinding, NativeMeshPartitionHandle,
    NativeMeshPartitionPartRequest, NativeMeshPartitionReadout, NativeMeshPartitionRequest,
    NativeMeshResourceCreateRequest, NativeMeshResourceHandle, NativeOperationErrorReceipt,
    NativeRenderResourceHandle, NativeRenderResourceInfo, NativeRenderResourceKind,
    NativeTextureColorSpace, NativeTextureFilter, NativeTextureWrap, NativeVec3,
};
use engine_spatial::ModelSurface;
use product_container::WeakContentBytes;
use render_model::{
    pack_named_mesh_resources, partition_mesh_spatially, AnimatedMeshAsset,
    AnimatedMeshEmbeddedMaterialSlot, AnimatedMeshRuntimeFormat, AnimationRigSignature,
    MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor, MeshBufferLayout,
    MeshCollisionPolicy, MeshGroupDescriptor, MeshIndexWidth, MeshMaterialSlot,
    MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance, StaticMeshAsset, TextureDescriptor,
    TextureEncoding, TextureFilter, TextureWrap, MAX_MESH_RESOURCE_BYTES,
};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::{Arc, OnceLock},
};

/// Immutable renderer content selected through the Engine appearance API.
/// Host bundle realization remains the runtime's responsibility.
#[derive(Debug, Clone, PartialEq)]
pub struct CsharpRenderResource {
    kind: CsharpRenderResourceKind,
    resource: String,
    identity: String,
    path: String,
    bytes: ContentBytes,
    texture: Option<TextureDescriptor>,
    animated_mesh: Option<AnimatedMeshAsset>,
    /// Joint IDs marked optional by the mesh builder (e.g. parahuman eye joints)
    /// that may be omitted from a clip pack without warning.
    optional_joints: Vec<String>,
    model_surface: ModelSurfaceCell,
    pose_model: PoseModelCell,
}

/// A GLB model's surface in its own space, built from the model's triangles
/// on the first model surface query and shared by every copy of the
/// admitted resource. It is released with the resource: content reloaded in
/// place has a new identity, and opening it admits a new resource with an
/// empty cell, while handles to the old content keep the old surface.
#[derive(Clone, Default)]
struct ModelSurfaceCell(Arc<OnceLock<Arc<ModelSurface>>>);

/// Derived from the body, so not part of the resource's value.
impl PartialEq for ModelSurfaceCell {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for ModelSurfaceCell {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ModelSurfaceCell")
    }
}

/// An animated mesh decoded for pose sampling (`SampleJointPose`), built on
/// the first sample and shared by every copy of the resource, so it goes
/// with the resource's last copy. Associating a clip pack changes the mesh
/// and starts an empty cell.
#[derive(Clone, Default)]
struct PoseModelCell(Arc<OnceLock<Arc<animation_pose::PoseModel>>>);

/// Derived from the body and its clip packs, so not part of the value.
impl PartialEq for PoseModelCell {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for PoseModelCell {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PoseModelCell")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsharpRenderResourceKind {
    Texture,
    Mesh,
    Font,
    Audio,
    Video,
    AnimatedMesh,
    AnimationClipPack,
    Shader,
    StarCatalogue,
}

impl CsharpRenderResource {
    /// An Engine-built texture (raw RGBA8 or encoded PNG/JPEG/WebP), named by a
    /// caller-chosen unique, path-safe name taken as written: no hashing and no
    /// format validation.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn admit_engine_texture(
        path: String,
        bytes: ContentBytes,
        name: &str,
        dimensions: [u32; 2],
        encoding: TextureEncoding,
        filter: NativeTextureFilter,
        wrap: NativeTextureWrap,
        color_space: NativeTextureColorSpace,
    ) -> Self {
        let identity = name.to_owned();
        let identity_hex = render_model::content_name(name);
        let mut resource_id = format!("texture/csharp-product-{identity_hex}");
        if filter != NativeTextureFilter::Nearest || wrap != NativeTextureWrap::Clamp {
            resource_id.push_str(&format!("-f{}-w{}", filter as u32, wrap as u32));
        }
        if color_space == NativeTextureColorSpace::Linear {
            resource_id.push_str("-linear");
        }
        let resource_identity = format!("texture-resource/{identity_hex}");
        let mut descriptor = TextureDescriptor::encoded_resource(
            resource_id,
            identity.clone(),
            bytes.len() as u32,
            dimensions,
            encoding,
            match filter {
                NativeTextureFilter::Nearest => TextureFilter::Nearest,
                NativeTextureFilter::Linear => TextureFilter::Linear,
                NativeTextureFilter::NearestMipmapped => TextureFilter::NearestMipmapped,
            },
            match wrap {
                NativeTextureWrap::Clamp => TextureWrap::Clamp,
                NativeTextureWrap::Repeat => TextureWrap::Repeat,
            },
            1,
        );
        if color_space == NativeTextureColorSpace::Linear {
            if let Some(payload) = descriptor.payload.as_mut() {
                payload.color_space = render_model::TextureColorSpace::Linear;
            }
        }
        Self {
            kind: CsharpRenderResourceKind::Texture,
            resource: resource_identity,
            identity,
            path,
            bytes,
            texture: Some(descriptor),
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }

    /// A PNG texture from its content identity and the dimensions its first
    /// admission read.
    fn admit_texture(
        path: String,
        bytes: ContentBytes,
        identity: String,
        dimensions: [u32; 2],
        filter: NativeTextureFilter,
        wrap: NativeTextureWrap,
        color_space: NativeTextureColorSpace,
    ) -> Self {
        let name = render_model::content_name(&identity);
        let mut resource_id = format!("texture/csharp-product-{name}");
        if filter != NativeTextureFilter::Nearest || wrap != NativeTextureWrap::Clamp {
            resource_id.push_str(&format!("-f{}-w{}", filter as u32, wrap as u32));
        }
        if color_space == NativeTextureColorSpace::Linear {
            resource_id.push_str("-linear");
        }
        let resource_identity = format!("texture-resource/{name}");
        let mut descriptor = TextureDescriptor::png_rgba8_resource(
            resource_id,
            identity.clone(),
            bytes.len() as u32,
            dimensions,
            match filter {
                NativeTextureFilter::Nearest => TextureFilter::Nearest,
                NativeTextureFilter::Linear => TextureFilter::Linear,
                NativeTextureFilter::NearestMipmapped => TextureFilter::NearestMipmapped,
            },
            match wrap {
                NativeTextureWrap::Clamp => TextureWrap::Clamp,
                NativeTextureWrap::Repeat => TextureWrap::Repeat,
            },
            1,
        );
        if color_space == NativeTextureColorSpace::Linear {
            if let Some(payload) = descriptor.payload.as_mut() {
                payload.color_space = render_model::TextureColorSpace::Linear;
            }
        }
        Self {
            kind: CsharpRenderResourceKind::Texture,
            resource: resource_identity,
            identity,
            path,
            bytes,
            texture: Some(descriptor),
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }

    /// A packed mesh resource, declared by its `.rmesh` extension; the
    /// bytes are not read here.
    fn admit_mesh(path: String, bytes: ContentBytes, identity: String) -> Self {
        Self {
            kind: CsharpRenderResourceKind::Mesh,
            resource: format!("mesh-resource/{}", render_model::content_name(&identity)),
            identity,
            path,
            bytes,
            texture: None,
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }

    /// A packed mesh resource: `identity` names `bytes`, whose content
    /// identity is `identity`.
    fn packed_mesh(
        path: String,
        resource_id: String,
        identity: String,
        bytes: ContentBytes,
    ) -> Self {
        Self {
            kind: CsharpRenderResourceKind::Mesh,
            resource: resource_id,
            identity,
            path,
            bytes,
            texture: None,
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }

    /// A render font, declared by its `.woff2` extension; the bytes are not
    /// read here.
    fn admit_font(path: String, bytes: ContentBytes, identity: String) -> Self {
        Self {
            kind: CsharpRenderResourceKind::Font,
            resource: format!("font/{}", render_model::content_name(&identity)),
            identity,
            path,
            bytes,
            texture: None,
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }

    /// A product shader: UTF-8 WGSL with well-formed keywords. It is
    /// composed with the standard shader family where it draws: on the
    /// renderer's workers, when a material uses it, whose error names the
    /// content file and line (render-wgpu's variant preparation).
    fn admit_shader(
        path: String,
        relative_path: &str,
        bytes: ContentBytes,
        identity: String,
        keywords: &[String],
    ) -> Result<Self, CsharpEngineServicesError> {
        std::str::from_utf8(&bytes).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_SHADER",
                format!("shader `{relative_path}` is not UTF-8 text"),
            )
        })?;
        for keyword in keywords {
            render_shaders::check_keyword(keyword)
                .map_err(|error| CsharpEngineServicesError::new("CSHARP_SHADER", error))?;
        }
        // Each keyword set is its own variant, so its own resource.
        let resource_id = format!(
            "shader/{}{}",
            render_model::content_name(&identity),
            keywords
                .iter()
                .map(|keyword| format!("+{keyword}"))
                .collect::<String>()
        );
        Ok(Self {
            kind: CsharpRenderResourceKind::Shader,
            resource: resource_id,
            identity,
            path,
            bytes,
            texture: None,
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        })
    }

    /// A star catalogue: `rusty.stars.v1` JSON (`render_model::stars`),
    /// checked now and packed into the binary resource the renderer reads,
    /// which is named by the catalogue's content identity.
    fn admit_star_catalogue(
        path: String,
        relative_path: &str,
        bytes: &[u8],
        identity: String,
    ) -> Result<Self, CsharpEngineServicesError> {
        let stars = render_model::parse_star_catalogue(bytes).map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_STAR_CATALOGUE",
                format!("star catalogue `{relative_path}` is not admitted: {error}"),
            )
        })?;
        Ok(Self {
            kind: CsharpRenderResourceKind::StarCatalogue,
            resource: format!("stars/{}", render_model::content_name(&identity)),
            identity,
            path,
            bytes: ContentBytes::from(render_model::pack_star_catalogue(&stars)),
            texture: None,
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        })
    }

    /// A recorded-audio clip. Its extension declares its container
    /// ([`render_model::AudioContainer::from_path`]); the bytes are not read.
    pub(crate) fn admit_audio(path: String, bytes: ContentBytes, identity: String) -> Self {
        Self {
            kind: CsharpRenderResourceKind::Audio,
            resource: format!("audio-resource/{}", render_model::content_name(&identity)),
            identity,
            path,
            bytes,
            texture: None,
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }

    /// A WebM video: the `Video` API declares the kind, and the bytes are not
    /// read; a body that is not WebM fails where it is decoded.
    pub(crate) fn admit_video(path: String, bytes: ContentBytes, identity: String) -> Self {
        Self {
            kind: CsharpRenderResourceKind::Video,
            resource: format!("video-resource/{}", render_model::content_name(&identity)),
            identity,
            path,
            bytes,
            texture: None,
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }

    /// An animated GLB, retained as `bytes`: a self-contained GLB, decoded as
    /// `parsed` and named by `identity`, its content identity's digest or an
    /// Engine-made `engine-glb-closure-<n>` (an asset id segment: lowercase
    /// letters, digits and single hyphens). Runtime content is trusted, so it
    /// is only decoded.
    fn admit_animated_mesh(
        path: String,
        bytes: ContentBytes,
        parsed: &ParsedGlb<'_>,
        identity: &str,
        diagnostics: Option<&RuntimeDiagnosticsSink>,
    ) -> Result<Self, CsharpEngineServicesError> {
        Self::from_animated_import(
            path,
            bytes,
            import_trusted_glb(parsed, identity),
            diagnostics,
        )
    }

    /// An animated GLB admitted as product content is.
    #[cfg(test)]
    pub(crate) fn admit_animated_mesh_for_test(path: String, bytes: ContentBytes) -> Self {
        use sha2::{Digest, Sha256};
        let identity = format!("{:x}", Sha256::digest(&bytes));
        let parsed = ParsedGlb::decode(&bytes).expect("a GLB");
        Self::admit_animated_mesh(path, bytes.clone(), &parsed, &identity, None)
            .expect("an animated GLB")
    }

    /// A GLB the Engine wrote itself (e.g. a character body), admitted directly
    /// from its already-known in-memory rig, material slots, and bounds without
    /// re-parsing the GLB or hashing its bytes. `name` is a caller-chosen unique,
    /// path-safe name taken as written.
    pub(crate) fn admit_engine_animated_mesh_direct(
        path: String,
        bytes: ContentBytes,
        name: &str,
        rig: AnimationRigSignature,
        optional_joints: Vec<String>,
        embedded_material_slots: Vec<AnimatedMeshEmbeddedMaterialSlot>,
        bounds: MeshBoundsDescriptor,
    ) -> Self {
        let identity = name.to_owned();
        let identity_hex = render_model::content_name(name);
        let asset = format!("animated-mesh/glb-{identity_hex}");
        let resource_id = format!("animated-mesh-resource/{identity_hex}");
        let animated_mesh = AnimatedMeshAsset {
            asset,
            runtime_format: AnimatedMeshRuntimeFormat::Glb,
            identity: Some(identity.clone()),
            clips: Vec::new(),
            rig: Some(rig),
            clip_packs: Vec::new(),
            default_clip: None,
            embedded_material_slots,
            material_slots: Vec::new(),
            bounds,
            deferred: false,
            splat_color_sets: 0,
        };
        Self {
            kind: CsharpRenderResourceKind::AnimatedMesh,
            resource: resource_id,
            identity,
            path,
            bytes,
            texture: None,
            animated_mesh: Some(animated_mesh),
            optional_joints,
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }

    fn from_animated_import(
        path: String,
        bytes: ContentBytes,
        outcome: GlbImport,
        diagnostics: Option<&RuntimeDiagnosticsSink>,
    ) -> Result<Self, CsharpEngineServicesError> {
        if outcome.mesh.is_some() {
            // A trusted import warns of what it perceives and goes on: each
            // warning is published once, when the source is imported.
            for warning in &outcome.diagnostics {
                warn_on_admission(
                    diagnostics,
                    "CSHARP_ANIMATION_GLB_IMPORT",
                    format!(
                        "`{path}` {}: {:?}: {}",
                        warning.locus, warning.code, warning.message
                    ),
                );
            }
        }
        let mesh = outcome.mesh.ok_or_else(|| {
            let detail = outcome
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_GLB_ADMISSION",
                if detail.is_empty() {
                    "animated GLB admission produced no asset".to_owned()
                } else {
                    detail
                },
            )
        })?;
        let identity = mesh
            .identity
            .clone()
            .expect("animated import assigns the identity");
        let resource_id = format!(
            "animated-mesh-resource/{}",
            render_model::content_name(&identity)
        );
        Ok(Self {
            kind: CsharpRenderResourceKind::AnimatedMesh,
            resource: resource_id,
            identity,
            path,
            bytes,
            texture: None,
            animated_mesh: Some(mesh),
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        })
    }

    pub const fn kind(&self) -> CsharpRenderResourceKind {
        self.kind
    }
    pub fn resource(&self) -> &str {
        &self.resource
    }
    pub(crate) fn asset_identity(&self) -> &str {
        self.texture
            .as_ref()
            .map(|texture| texture.id.as_str())
            .unwrap_or(&self.resource)
    }
    pub fn identity(&self) -> &str {
        &self.identity
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Shares the immutable body with Engine host delivery without copying it.
    pub fn shared_bytes(&self) -> ContentBytes {
        self.bytes.clone()
    }
    pub(crate) fn texture(&self) -> Option<&TextureDescriptor> {
        self.texture.as_ref()
    }
    /// Has the renderer prepare a texture or animated mesh off the update
    /// (`TextureDescriptor::deferred`, `AnimatedMeshAsset::deferred`);
    /// false for other resources.
    pub(crate) fn defer(&mut self) -> bool {
        if let Some(mesh) = self.animated_mesh.as_mut() {
            mesh.deferred = true;
            return true;
        }
        self.texture
            .as_mut()
            .map(|texture| texture.deferred = true)
            .is_some()
    }
    pub(crate) fn animated_mesh(&self) -> Option<&AnimatedMeshAsset> {
        self.animated_mesh.as_ref()
    }
    pub(crate) fn optional_joints(&self) -> &[String] {
        &self.optional_joints
    }
    /// The GLB model's surface in its own space, built once for this body.
    pub(crate) fn model_surface(&self) -> Result<Arc<ModelSurface>, String> {
        if let Some(surface) = self.model_surface.0.get() {
            return Ok(Arc::clone(surface));
        }
        #[cfg(test)]
        crate::appearance::MODEL_SURFACE_BUILDS.with(|count| count.set(count.get() + 1));
        let model = asset_import::glb_model_triangles(&self.bytes)
            .map_err(|error| format!("the model's triangles could not be read: {error}"))?;
        let surface = ModelSurface::new(&model.positions, model.triangles)
            .map_err(|error| format!("the model is not a surface: {error:?}"))?;
        Ok(Arc::clone(
            self.model_surface.0.get_or_init(|| Arc::new(surface)),
        ))
    }
    /// The animated mesh decoded for pose sampling, decoded once for this
    /// body and clip-pack set. `pack_bytes` gives a clip pack's body by
    /// resource identity.
    pub(crate) fn pose_model<B: AsRef<[u8]>>(
        &self,
        pack_bytes: impl FnMut(&str) -> Option<B>,
    ) -> Result<Arc<animation_pose::PoseModel>, String> {
        if let Some(model) = self.pose_model.0.get() {
            return Ok(Arc::clone(model));
        }
        let mesh = self
            .animated_mesh
            .as_ref()
            .ok_or("the resource is not an animated mesh")?;
        let model = animation_pose::PoseModel::decode(mesh, &self.bytes, pack_bytes)?;
        Ok(Arc::clone(
            self.pose_model.0.get_or_init(|| Arc::new(model)),
        ))
    }

    /// A shader resource's renderer definition, its errors naming `path`.
    pub(crate) fn shader(&self) -> Option<render_model::ShaderDescriptor> {
        (self.kind == CsharpRenderResourceKind::Shader).then(|| render_model::ShaderDescriptor {
            id: self.resource.clone(),
            path: self
                .path
                .strip_prefix("content/")
                .unwrap_or(&self.path)
                .to_owned(),
            source: String::from_utf8_lossy(&self.bytes).into_owned(),
            keywords: self
                .resource
                .split('+')
                .skip(1)
                .map(str::to_owned)
                .collect(),
        })
    }

    /// A mesh body for tests that only need a large admitted resource.
    #[cfg(test)]
    pub(crate) fn test_mesh(bytes: ContentBytes) -> Self {
        Self {
            kind: CsharpRenderResourceKind::Mesh,
            resource: "mesh-resource/performance-probe".to_owned(),
            identity: format!("sha256:{}", "ab".repeat(32)),
            path: "content/performance-probe.rmesh".to_owned(),
            bytes,
            texture: None,
            animated_mesh: None,
            optional_joints: Vec::new(),
            model_surface: ModelSurfaceCell::default(),
            pose_model: PoseModelCell::default(),
        }
    }
}

/// A live resource body: its bytes and the live handles sharing them.
#[derive(Clone)]
struct ResourceBody {
    bytes: ContentBytes,
    handles: Vec<u64>,
}

/// The live resource bodies as an offline output job settled, by body
/// identity. Jobs share the registry's map; a resource change while a job
/// still holds it copies the map once.
#[derive(Clone, Default)]
pub struct RenderOutputResources(Arc<BTreeMap<String, ResourceBody>>);

impl RenderOutputResources {
    pub fn bytes(&self, identity: &str) -> Option<&[u8]> {
        self.0.get(identity).map(|body| &*body.bytes)
    }
}

/// Every resource a renderer may read for one committed call, held as the
/// call left them, so a renderer that applies the call later on its own
/// thread reads nothing back from the services: the live bodies the registry
/// shares (copied once if they change while held), and the few bodies
/// released in this call or the one before, and video's.
#[derive(Clone)]
pub struct HeldRendererResources {
    live: RenderOutputResources,
    others: Vec<(String, ContentBytes)>,
}

impl HeldRendererResources {
    pub(crate) fn new(live: RenderOutputResources, others: Vec<(String, ContentBytes)>) -> Self {
        Self { live, others }
    }

    pub fn get(&self, identity: &str) -> Option<&ContentBytes> {
        self.live
            .0
            .get(identity)
            .map(|body| &body.bytes)
            .or_else(|| {
                self.others
                    .iter()
                    .find(|(held, _)| held == identity)
                    .map(|(_, bytes)| bytes)
            })
    }
}

/// Admitted renderer resources by handle. Monotonic slots keep stale handles
/// invalid while released payloads leave memory.
#[derive(Clone, Default)]
pub(crate) struct RenderResourceRegistry {
    entries: BTreeMap<usize, CsharpRenderResource>,
    next: usize,
    /// Bodies released during the current call, and during the call before
    /// it. The renderer reads a body after it receives the call's output, so
    /// a texture defined and released within one call (#8771) stays servable
    /// for one more call instead of forcing a renderer rebaseline.
    released_this_call: Vec<CsharpRenderResource>,
    released_last_call: Vec<CsharpRenderResource>,
    /// Live resources by asset identity (a texture's descriptor id).
    identities: BTreeMap<String, u64>,
    /// Live resources by body identity. Textures of one image with different
    /// sampling share a body, so an identity can name several handles.
    bodies: RenderOutputResources,
    /// Live animated meshes, and how many clip packs are live, for the
    /// animation readout.
    animated: BTreeSet<u64>,
    clip_packs: usize,
    /// Each explicit resource admission gives the caller one releasable owner.
    open_counts: BTreeMap<u64, u32>,
    /// How many Engine holders (appearances, materials, atlases and the like)
    /// hold each resource.
    holds: BTreeMap<u64, u32>,
    /// Resources that may have no owner left: freshly staged, or released by
    /// their last holder. [`Self::take_unowned`] looks only at these, so a
    /// release costs the released resources, not every live holder.
    unheld: Vec<u64>,
    /// Handles given out before their resource exists: a character body
    /// building off the update, by its asset identity, or the error its
    /// build failed with.
    reserved: BTreeMap<u64, Reservation>,
}

#[derive(Clone)]
struct Reservation {
    identity: String,
    failed: Option<CsharpEngineServicesError>,
}

impl RenderResourceRegistry {
    /// Starts a product call. Bodies released by the previous call stay
    /// servable through this one.
    pub(crate) fn begin_call(&mut self) {
        self.released_last_call = std::mem::take(&mut self.released_this_call);
    }

    /// Released bodies the renderer may still read for recent output.
    pub(crate) fn recently_released(&self) -> impl Iterator<Item = &CsharpRenderResource> {
        self.released_this_call
            .iter()
            .chain(&self.released_last_call)
    }

    /// The live bodies, shared with an offline output job.
    pub(crate) fn output_resources(&self) -> RenderOutputResources {
        self.bodies.clone()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &CsharpRenderResource> {
        #[cfg(test)]
        crate::appearance::RESOURCE_INVENTORY_READS.with(|count| count.set(count.get() + 1));
        self.entries.values()
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// No live resource, and no renderer path naming one.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn first(&self) -> Option<&CsharpRenderResource> {
        self.entries.values().next()
    }

    pub(crate) fn get(&self, handle: u64) -> Option<&CsharpRenderResource> {
        self.entries
            .get(&usize::try_from(handle.checked_sub(1)?).ok()?)
    }

    /// A live resource the caller still owns: the camera view's sky names
    /// resources by the caller's handles, and drops one the caller released
    /// even while an Engine holder keeps it alive.
    pub(crate) fn caller_owned(&self, handle: u64) -> Option<&CsharpRenderResource> {
        self.open_counts
            .contains_key(&handle)
            .then(|| self.get(handle))
            .flatten()
    }

    /// The live resource with this asset identity.
    pub(crate) fn by_asset_identity(&self, identity: &str) -> Option<&CsharpRenderResource> {
        self.get(*self.identities.get(identity)?)
    }

    /// A live resource whose body has this identity.
    pub(crate) fn by_identity(&self, identity: &str) -> Option<&CsharpRenderResource> {
        self.get(*self.bodies.0.get(identity)?.handles.first()?)
    }

    /// Live animated meshes.
    pub(crate) fn animated_meshes(&self) -> impl Iterator<Item = &AnimatedMeshAsset> {
        self.animated
            .iter()
            .filter_map(|handle| self.get(*handle)?.animated_mesh())
    }

    /// How many animation clip packs are live.
    pub(crate) fn clip_pack_count(&self) -> usize {
        self.clip_packs
    }

    pub(crate) fn resource(
        &self,
        handle: u64,
    ) -> Result<&CsharpRenderResource, CsharpEngineServicesError> {
        // Handle 0 names no resource; it must not alias the first slot.
        let index = handle
            .checked_sub(1)
            .and_then(|slot| usize::try_from(slot).ok())
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_HANDLE",
                    "invalid resource handle",
                )
            })?;
        self.entries.get(&index).ok_or_else(|| match self.reserved.get(&handle) {
            Some(Reservation {
                failed: Some(error),
                ..
            }) => error.clone(),
            Some(_) => CsharpEngineServicesError::new(
                "CSHARP_CHARACTERS_BODY_PREPARING",
                "the character body is still being built: `Characters.ReadBody` says when it is ready",
            ),
            None => CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_HANDLE",
                "unknown resource handle",
            ),
        })
    }

    /// A handle for the resource with this asset identity before it exists,
    /// with one releasable owner: the live or reserved one, or a fresh
    /// reservation (`true`), which [`Self::fill`] or [`Self::fail`] ends.
    pub(crate) fn reserve(
        &mut self,
        identity: &str,
    ) -> Result<(u64, bool), CsharpEngineServicesError> {
        if let Some(handle) = self.identities.get(identity).copied() {
            self.acquire_owner(handle)?;
            return Ok((handle, false));
        }
        let handle = self.allocate()?;
        self.next += 1;
        self.identities.insert(identity.to_owned(), handle);
        self.reserved.insert(
            handle,
            Reservation {
                identity: identity.to_owned(),
                failed: None,
            },
        );
        self.acquire_owner(handle)?;
        Ok((handle, true))
    }

    /// Whether `handle` is reserved and not yet filled or failed.
    pub(crate) fn is_preparing(&self, handle: u64) -> bool {
        self.reserved
            .get(&handle)
            .is_some_and(|reservation| reservation.failed.is_none())
    }

    /// Puts the resource built for a reserved handle under it. False when
    /// the handle is no longer reserved: released, or filled already.
    pub(crate) fn fill(&mut self, handle: u64, resource: CsharpRenderResource) -> bool {
        match self.reserved.get(&handle) {
            Some(reservation)
                if reservation.failed.is_none()
                    && reservation.identity == resource.asset_identity() => {}
            _ => return false,
        }
        self.reserved.remove(&handle);
        self.insert(handle, resource);
        true
    }

    /// The build for a reserved handle failed: its uses are refused with
    /// `error` until it is released.
    pub(crate) fn fail(&mut self, handle: u64, error: CsharpEngineServicesError) {
        if let Some(reservation) = self.reserved.get_mut(&handle) {
            reservation.failed = Some(error);
        }
    }

    /// Releases one owner of a reserved handle; the last forgets it. False
    /// when it is not reserved.
    pub(crate) fn release_reserved(&mut self, handle: u64) -> bool {
        let Some(reservation) = self.reserved.get(&handle) else {
            return false;
        };
        match self.open_counts.get(&handle).copied() {
            Some(count) if count > 1 => {
                self.open_counts.insert(handle, count - 1);
            }
            _ => {
                self.identities.remove(&reservation.identity);
                self.reserved.remove(&handle);
                self.open_counts.remove(&handle);
            }
        }
        true
    }

    fn allocate(&self) -> Result<u64, CsharpEngineServicesError> {
        Ok(u64::try_from(self.next).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_HANDLE",
                "renderer resource handle overflowed",
            )
        })? + 1)
    }

    /// The imported descriptor of a live animated resource, which clip-pack
    /// association extends in place.
    /// The mesh, to change: a pose model decoded from the old one is not
    /// kept.
    pub(crate) fn animated_mesh_mut(&mut self, handle: u64) -> Option<&mut AnimatedMeshAsset> {
        let resource = self
            .entries
            .get_mut(&usize::try_from(handle.checked_sub(1)?).ok()?)?;
        resource.pose_model = PoseModelCell::default();
        resource.animated_mesh.as_mut()
    }

    /// Whether an identical live asset is already staged, so staging this
    /// one shares its handle.
    pub(crate) fn is_staged(&self, resource: &CsharpRenderResource) -> bool {
        self.identities.contains_key(resource.asset_identity())
    }

    /// Stages a resource under the handle of an identical live asset, or a
    /// fresh one.
    pub(crate) fn stage(
        &mut self,
        resource: CsharpRenderResource,
    ) -> Result<u64, CsharpEngineServicesError> {
        if let Some(handle) = self.identities.get(resource.asset_identity()).copied() {
            // A body building for it takes this one, built here.
            if self.is_preparing(handle) {
                self.fill(handle, resource);
            }
            return Ok(handle);
        }
        let handle = self.allocate()?;
        self.next += 1;
        self.identities
            .insert(resource.asset_identity().to_owned(), handle);
        self.insert(handle, resource);
        Ok(handle)
    }

    /// Puts `resource` in `handle`'s slot, its identity already recorded.
    fn insert(&mut self, handle: u64, resource: CsharpRenderResource) {
        Arc::make_mut(&mut self.bodies.0)
            .entry(resource.resource().to_owned())
            .or_insert_with(|| ResourceBody {
                bytes: resource.shared_bytes(),
                handles: Vec::new(),
            })
            .handles
            .push(handle);
        match resource.kind() {
            CsharpRenderResourceKind::AnimatedMesh => {
                self.animated.insert(handle);
            }
            CsharpRenderResourceKind::AnimationClipPack => self.clip_packs += 1,
            _ => {}
        }
        self.entries.insert((handle - 1) as usize, resource);
        self.unheld.push(handle);
    }

    /// Stages a resource and gives the caller one releasable owner of it.
    pub(crate) fn admit(
        &mut self,
        resource: CsharpRenderResource,
    ) -> Result<u64, CsharpEngineServicesError> {
        let handle = self.stage(resource)?;
        self.acquire_owner(handle)?;
        Ok(handle)
    }

    fn acquire_owner(&mut self, handle: u64) -> Result<(), CsharpEngineServicesError> {
        if !self.entries.contains_key(&resource_slot(handle)?)
            && !self.reserved.contains_key(&handle)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_HANDLE",
                "unknown resource handle",
            ));
        }
        let count = self.open_counts.entry(handle).or_default();
        *count = count.checked_add(1).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_OWNER",
                "renderer resource owner count overflowed",
            )
        })?;
        Ok(())
    }

    /// Releases one caller-owned admission. True means it is the last: the
    /// caller removes the resource once nothing else holds it.
    pub(crate) fn release_owner(&mut self, handle: u64) -> Result<bool, CsharpEngineServicesError> {
        if !self.entries.contains_key(&resource_slot(handle)?) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_HANDLE",
                "renderer resource is not live",
            ));
        }
        let count = self.open_counts.get(&handle).copied().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_OWNER",
                "renderer resource has no caller-owned admission",
            )
        })?;
        if count > 1 {
            self.open_counts.insert(handle, count - 1);
            return Ok(false);
        }
        Ok(true)
    }

    /// Removes a live resource. Its body stays servable for recent output.
    pub(crate) fn remove(
        &mut self,
        handle: u64,
    ) -> Result<CsharpRenderResource, CsharpEngineServicesError> {
        let index = resource_slot(handle)?;
        let resource = self.entries.remove(&index).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_HANDLE",
                "renderer resource is not live",
            )
        })?;
        self.identities.remove(resource.asset_identity());
        let bodies = Arc::make_mut(&mut self.bodies.0);
        if let Some(body) = bodies.get_mut(resource.resource()) {
            body.handles.retain(|candidate| *candidate != handle);
            if body.handles.is_empty() {
                bodies.remove(resource.resource());
            }
        }
        match resource.kind() {
            CsharpRenderResourceKind::AnimatedMesh => {
                self.animated.remove(&handle);
            }
            CsharpRenderResourceKind::AnimationClipPack => self.clip_packs -= 1,
            _ => {}
        }
        self.open_counts.remove(&handle);
        self.released_this_call.push(resource.clone());
        Ok(resource)
    }

    /// One more Engine holder holds each of these resources.
    pub(crate) fn hold(&mut self, handles: &BTreeSet<u64>) {
        for handle in handles {
            *self.holds.entry(*handle).or_default() += 1;
        }
    }

    /// One Engine holder no longer holds these resources.
    pub(crate) fn unhold(&mut self, handles: &BTreeSet<u64>) {
        for handle in handles {
            if let Some(count) = self.holds.get_mut(handle) {
                *count -= 1;
                if *count == 0 {
                    self.holds.remove(handle);
                    self.unheld.push(*handle);
                }
            }
        }
    }

    /// Ends the caller's ownership of a resource holders still keep, so the
    /// release of its last holder frees it; how many holds remain.
    pub(crate) fn disown(&mut self, handle: u64) -> u32 {
        self.open_counts.remove(&handle);
        self.holds.get(&handle).copied().unwrap_or(0)
    }

    /// Whether an Engine holder holds this resource.
    pub(crate) fn held(&self, handle: u64) -> bool {
        self.holds.contains_key(&handle)
    }

    /// A live resource that neither a caller-owned admission nor an Engine
    /// holder keeps.
    pub(crate) fn take_unowned(&mut self) -> Option<u64> {
        while let Some(handle) = self.unheld.pop() {
            let live = resource_slot(handle).is_ok_and(|slot| self.entries.contains_key(&slot));
            if live && !self.open_counts.contains_key(&handle) && !self.held(handle) {
                return Some(handle);
            }
        }
        None
    }

    pub(crate) fn info(
        &self,
        handle: u64,
    ) -> Result<NativeRenderResourceInfo, CsharpEngineServicesError> {
        let resource = self.resource(handle)?;
        Ok(NativeRenderResourceInfo {
            handle: NativeRenderResourceHandle { value: handle },
            kind: match resource.kind() {
                CsharpRenderResourceKind::Texture => NativeRenderResourceKind::Texture,
                CsharpRenderResourceKind::Mesh => NativeRenderResourceKind::StaticMesh,
                CsharpRenderResourceKind::Font => NativeRenderResourceKind::Font,
                CsharpRenderResourceKind::Shader => NativeRenderResourceKind::Shader,
                CsharpRenderResourceKind::StarCatalogue => NativeRenderResourceKind::StarCatalogue,
                CsharpRenderResourceKind::Audio => {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_RENDER_RESOURCE_KIND",
                        "audio resources are exposed by the Audio service, not Appearance",
                    ));
                }
                CsharpRenderResourceKind::Video => {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_RENDER_RESOURCE_KIND",
                        "video resources are exposed by the Video service, not Appearance",
                    ));
                }
                CsharpRenderResourceKind::AnimatedMesh => {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_RENDER_RESOURCE_KIND",
                        "animated GLB resources are exposed by the Animation service, not Appearance",
                    ));
                }
                CsharpRenderResourceKind::AnimationClipPack => {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_RENDER_RESOURCE_KIND",
                        "animation clip-pack GLB resources are exposed by the Animation service, not Appearance",
                    ));
                }
            },
            byte_length: u32::try_from(resource.bytes().len()).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_SIZE",
                    "renderer resource byte length exceeded u32",
                )
            })?,
        })
    }
}

/// Billboards and particles name textures and fonts by asset identity.
impl render_presentation::PresentationAssetLookup for RenderResourceRegistry {
    fn presentation_asset_kind(&self, id: &str) -> Option<render_model::RenderAssetKind> {
        match self.by_asset_identity(id)?.kind() {
            CsharpRenderResourceKind::Texture => Some(render_model::RenderAssetKind::Texture),
            CsharpRenderResourceKind::Font => Some(render_model::RenderAssetKind::Font),
            _ => None,
        }
    }
}

fn resource_slot(handle: u64) -> Result<usize, CsharpEngineServicesError> {
    usize::try_from(handle.checked_sub(1).ok_or_else(|| {
        CsharpEngineServicesError::new("CSHARP_RENDER_RESOURCE_HANDLE", "invalid resource handle")
    })?)
    .map_err(|_| {
        CsharpEngineServicesError::new(
            "CSHARP_RENDER_RESOURCE_HANDLE",
            "renderer resource handle overflowed",
        )
    })
}

/// A resource held without keeping its body alive: the body is gone with the
/// last resource, appearance or content reference that shares it. Derived
/// cells are not kept: an upgraded resource builds its own.
struct WeakRenderResource {
    /// The resource with an empty body and empty cells.
    resource: CsharpRenderResource,
    bytes: WeakContentBytes,
}

impl WeakRenderResource {
    fn new(resource: &CsharpRenderResource) -> Self {
        Self {
            resource: CsharpRenderResource {
                bytes: ContentBytes::default(),
                model_surface: ModelSurfaceCell::default(),
                pose_model: PoseModelCell::default(),
                ..resource.clone()
            },
            bytes: resource.bytes.downgrade(),
        }
    }

    fn upgrade(&self) -> Option<CsharpRenderResource> {
        Some(CsharpRenderResource {
            bytes: self.bytes.upgrade()?,
            ..self.resource.clone()
        })
    }
}

struct ImportedStaticContent {
    source: WeakContentBytes,
    payload: MeshPayloadDescriptor,
    material_slots: Vec<MeshMaterialSlot>,
    resource: WeakRenderResource,
}

struct ImportedAnimatedContent {
    source: WeakContentBytes,
    dependencies: Vec<(String, WeakContentBytes)>,
    resource: WeakRenderResource,
}

/// Derived assets reused while their source is alive. An import keeps neither
/// its source nor its resource body: a file opened again with the same bytes
/// in memory reuses the import as long as a resource made from it lives, and
/// is imported again otherwise. Separate from staged state: importing does not
/// mutate product-visible ownership.
#[derive(Default)]
pub(crate) struct RenderResourceImports {
    static_content: BTreeMap<String, ImportedStaticContent>,
    animated: BTreeMap<String, ImportedAnimatedContent>,
    /// The entry count after the last sweep of imports whose source or body
    /// is gone; the next sweep runs when the count doubles.
    swept: usize,
    /// Where admission publishes its warnings.
    diagnostics: Option<RuntimeDiagnosticsSink>,
}

impl RenderResourceImports {
    pub(crate) fn bind_diagnostics(&mut self, sink: RuntimeDiagnosticsSink) {
        self.diagnostics = Some(sink);
    }

    /// Admits a PNG texture, packed mesh, WOFF2 font, WGSL shader or star
    /// catalogue by its extension, under the content's identity. A warning
    /// about the body comes back with it, for the caller to publish when it
    /// first stages the resource, not on every open of it.
    pub(crate) fn file(
        &mut self,
        content: RetainedContent,
        filter: NativeTextureFilter,
        wrap: NativeTextureWrap,
        color_space: NativeTextureColorSpace,
        shader_keywords: &[String],
    ) -> Result<(CsharpRenderResource, Option<AdmissionWarning>), CsharpEngineServicesError> {
        let mut warning = None;
        let relative_path = content.path;
        let bytes = content.bytes;
        let browser_path = format!("content/{relative_path}");
        let identity = || content.identity.render_identity();
        match () {
            _ if relative_path.ends_with(".png") => {
                // The `.png` extension declares the kind; a header the PNG
                // decoder cannot read leaves the size unknown (0x0) and the
                // renderer reports the texture when it decodes it.
                let dimensions = render_model::encoded_image_dimensions(
                    render_model::TextureEncoding::PngRgba8,
                    &bytes,
                )
                .unwrap_or_else(|error| {
                    warning = Some(AdmissionWarning {
                        code: "RENDER_RESOURCE_TEXTURE_HEADER",
                        message: format!(
                            "`{relative_path}` has no PNG header the decoder can read: {error}"
                        ),
                    });
                    [0, 0]
                });
                Ok(CsharpRenderResource::admit_texture(
                    browser_path,
                    bytes.clone(),
                    identity(),
                    dimensions,
                    filter,
                    wrap,
                    color_space,
                ))
            }
            _ if relative_path.ends_with(".rmesh") => Ok(CsharpRenderResource::admit_mesh(
                browser_path,
                bytes.clone(),
                identity(),
            )),
            _ if relative_path.ends_with(".woff2") => Ok(CsharpRenderResource::admit_font(
                browser_path,
                bytes.clone(),
                identity(),
            )),
            _ if relative_path.ends_with(".stars.json") => {
                CsharpRenderResource::admit_star_catalogue(
                    browser_path,
                    &relative_path,
                    &bytes,
                    identity(),
                )
            }
            _ if relative_path.ends_with(".wgsl") => CsharpRenderResource::admit_shader(
                browser_path,
                &relative_path,
                bytes.clone(),
                identity(),
                shader_keywords,
            ),
            _ => Err(CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_KIND",
                format!(
                    "renderer resource `{relative_path}` must be a PNG, packed .rmesh, WOFF2, WGSL or .stars.json file"
                ),
            )),
        }
        .map(|resource| (resource, warning))
    }

    /// Packs a static mesh JSON document into one mesh resource, or admits a
    /// binary static mesh (declared by its `.rstatmsh` extension) whose
    /// resource is already packed, and returns it with the payload and
    /// material slots that read it. Either resource is named by the file's
    /// content identity.
    pub(crate) fn static_mesh(
        &mut self,
        content: RetainedContent,
    ) -> Result<
        (
            MeshPayloadDescriptor,
            Vec<MeshMaterialSlot>,
            CsharpRenderResource,
        ),
        CsharpEngineServicesError,
    > {
        let cached = self.static_content.get(&content.path).and_then(|imported| {
            let source = imported.source.upgrade()?;
            let resource = imported.resource.upgrade()?;
            source.same(&content.bytes).then(|| {
                (
                    imported.payload.clone(),
                    imported.material_slots.clone(),
                    resource,
                )
            })
        });
        if let Some(cached) = cached {
            return Ok(cached);
        }
        {
            let bytes = content.bytes.as_ref();
            let file_hash = content.identity.render_identity();
            let (asset, payload, resource) = if content.path.ends_with(STATIC_MESH_EXTENSION) {
                decode_static_mesh(&content.bytes, file_hash)?
            } else {
                let asset = serde_json::from_slice::<StaticMeshAsset>(bytes).map_err(|error| {
                    CsharpEngineServicesError::new(
                        "CSHARP_STATIC_MESH_CONTENT_JSON",
                        error.to_string(),
                    )
                })?;
                // One payload packs to one resource, named as the file is.
                let mut packed = pack_named_mesh_resources(
                    std::slice::from_ref(&asset.payload),
                    MAX_MESH_RESOURCE_BYTES,
                    |_| file_hash.clone(),
                )
                .map_err(|error| {
                    CsharpEngineServicesError::new("CSHARP_STATIC_MESH_PACK", format!("{error:?}"))
                })?;
                let payload = packed.payloads.pop().expect("one packed inline payload");
                let packed = packed.resources.pop().expect("one packed inline resource");
                let path = format!(
                    "content/engine-mesh/{}.rmesh",
                    render_model::content_name(&packed.identity)
                );
                let resource = CsharpRenderResource::packed_mesh(
                    path,
                    packed.resource,
                    packed.identity,
                    ContentBytes::from(packed.bytes),
                );
                (asset, payload, resource)
            };
            self.static_content.insert(
                content.path.clone(),
                ImportedStaticContent {
                    source: content.bytes.downgrade(),
                    payload: payload.clone(),
                    material_slots: asset.material_slots.clone(),
                    resource: WeakRenderResource::new(&resource),
                },
            );
            self.sweep();
            Ok((payload, asset.material_slots, resource))
        }
    }

    /// Drops imports whose source or resource body is gone, once the entry
    /// count has doubled since the last sweep, so stale entries cost amortized
    /// constant time per import.
    fn sweep(&mut self) {
        let count = self.static_content.len() + self.animated.len();
        if count < self.swept.saturating_mul(2).max(64) {
            return;
        }
        self.static_content.retain(|_, imported| {
            imported.source.upgrade().is_some() && imported.resource.upgrade().is_some()
        });
        self.animated.retain(|_, imported| {
            imported.source.upgrade().is_some() && imported.resource.upgrade().is_some()
        });
        self.swept = self.static_content.len() + self.animated.len();
    }

    /// Imports an animated GLB and its relative dependencies as a primary
    /// animated mesh, or as a clip pack.
    /// A fresh import publishes its warnings; a reused one warned when it
    /// was imported.
    pub(crate) fn animated(
        &mut self,
        content: RetainedContent,
        clip_pack: bool,
    ) -> Result<CsharpRenderResource, CsharpEngineServicesError> {
        let diagnostics = self.diagnostics.clone();
        let diagnostics = diagnostics.as_ref();
        // Live imports belong only to reference/resource owners. Immutable
        // startup sources retain the existing import cache across opens.
        let mut resource = if content.transient {
            import_animated_glb_closure(&content, diagnostics)?.resource
        } else {
            let key = content.path.clone();
            let cached = self.animated.get(&key).and_then(|imported| {
                let matches = imported.source.upgrade()?.same(&content.bytes)
                    && imported.dependencies.iter().all(|(path, bytes)| {
                        let current = content.files.get(path).ok().flatten();
                        bytes
                            .upgrade()
                            .zip(current)
                            .is_some_and(|(cached, current)| cached.same(&current))
                    });
                matches.then(|| imported.resource.upgrade()).flatten()
            });
            let resource = match cached {
                Some(resource) => resource,
                None => {
                    let imported = import_animated_glb_closure(&content, diagnostics)?;
                    self.animated.insert(
                        key,
                        ImportedAnimatedContent {
                            source: content.bytes.downgrade(),
                            dependencies: imported
                                .dependencies
                                .iter()
                                .map(|(path, bytes)| (path.clone(), bytes.downgrade()))
                                .collect(),
                            resource: WeakRenderResource::new(&imported.resource),
                        },
                    );
                    self.sweep();
                    imported.resource
                }
            };
            // The import cache keeps no model surface: each admitted
            // resource builds its own, released with it.
            CsharpRenderResource {
                model_surface: ModelSurfaceCell::default(),
                pose_model: PoseModelCell::default(),
                ..resource
            }
        };
        if clip_pack {
            if resource
                .animated_mesh
                .as_ref()
                .expect("imported GLB descriptor")
                .clips
                .is_empty()
            {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CLIP_PACK_ADMISSION",
                    "animation clip-pack GLB must contain clips",
                ));
            }
            resource.kind = CsharpRenderResourceKind::AnimationClipPack;
            resource.resource = format!(
                "clip-pack-resource/{}",
                render_model::content_name(&resource.identity)
            );
        }
        Ok(resource)
    }

    /// The cached import of a source path, if any and still alive.
    #[cfg(test)]
    pub(crate) fn cached(&self, path: &str) -> Option<CsharpRenderResource> {
        self.static_content
            .get(path)
            .map(|imported| &imported.resource)
            .or_else(|| self.animated.get(path).map(|imported| &imported.resource))?
            .upgrade()
    }
}

pub(crate) type CollisionMeshGeometry = (Vec<[f64; 3]>, Vec<[u32; 3]>);

/// Generated mesh resources and the partitions cut from them. Each resource
/// retains its typed definition, which the renderer catalog shares, and the
/// materials its slots bind.
#[derive(Clone)]
pub(crate) struct GeneratedMeshes {
    resources: BTreeMap<u64, GeneratedMesh>,
    next_resource: u64,
    partitions: BTreeMap<u64, GeneratedMeshPartition>,
    next_partition: u64,
    /// Live meshes and prepared partitions binding each material, with how
    /// many.
    material_users: BTreeMap<u64, u32>,
}

#[derive(Clone)]
struct GeneratedMesh {
    definition: Arc<StaticMeshAsset>,
    material_handles: BTreeSet<u64>,
}

#[derive(Clone)]
struct GeneratedMeshPartition {
    parts: Vec<Option<Arc<StaticMeshAsset>>>,
    material_handles: BTreeSet<u64>,
    cut: Cut,
}

/// How far a partition's cut is.
#[derive(Clone)]
enum Cut {
    Ready,
    /// A worker is cutting it for this preparation batch.
    Cutting(u64),
    Failed(&'static str),
}

/// The parts a cut makes, in partition order.
type CutParts = Vec<Option<Arc<StaticMeshAsset>>>;

/// A deferred partition being cut on a worker.
pub(crate) struct PartitionCut {
    partition: u64,
    worker: std::thread::JoinHandle<Result<CutParts, &'static str>>,
}

impl PartitionCut {
    #[cfg(test)]
    pub(crate) fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
}

/// A bound generated mesh that has passed every admission check.
struct BoundGeneratedMesh {
    handle: u64,
    next: u64,
    definition: StaticMeshAsset,
    material_handles: BTreeSet<u64>,
}

impl Default for GeneratedMeshes {
    fn default() -> Self {
        Self {
            resources: BTreeMap::new(),
            next_resource: 1,
            partitions: BTreeMap::new(),
            next_partition: 1,
            material_users: BTreeMap::new(),
        }
    }
}

impl GeneratedMeshes {
    pub(crate) fn len(&self) -> usize {
        self.resources.len()
    }

    /// The catalog asset of a live generated mesh.
    pub(crate) fn asset(&self, handle: u64) -> Option<&str> {
        self.resources
            .get(&handle)
            .map(|mesh| mesh.definition.asset.as_str())
    }

    /// A live mesh or a prepared partition binds this material.
    pub(crate) fn uses_material(&self, material: u64) -> bool {
        self.material_users.contains_key(&material)
    }

    /// Count one more (`add`) or one fewer user of each material.
    fn count_materials(&mut self, materials: &BTreeSet<u64>, add: bool) {
        for material in materials {
            if add {
                *self.material_users.entry(*material).or_default() += 1;
            } else if let Some(count) = self.material_users.get_mut(material) {
                *count -= 1;
                if *count == 0 {
                    self.material_users.remove(material);
                }
            }
        }
    }

    pub(crate) fn remove(&mut self, handle: u64) {
        if let Some(mesh) = self.resources.remove(&handle) {
            self.count_materials(&mesh.material_handles, false);
        }
    }

    fn remove_partition(&mut self, partition: u64) {
        if let Some(partition) = self.partitions.remove(&partition) {
            self.count_materials(&partition.material_handles, false);
        }
    }

    fn bind(
        &self,
        payload: MeshPayloadDescriptor,
        slots: BTreeSet<u16>,
        bindings: &[NativeMeshMaterialBinding],
        material_id: impl Fn(u64) -> Option<String>,
        deferred: bool,
    ) -> Result<BoundGeneratedMesh, CsharpEngineServicesError> {
        let invalid =
            |message: &str| CsharpEngineServicesError::new("CSHARP_MESH_ADMISSION", message);
        // A repeated slot takes its last binding; each slot the groups use
        // must have one, and a slot they do not use is not resolved.
        let mut by_slot = BTreeMap::new();
        for binding in bindings {
            let slot = u16::try_from(binding.material_slot)
                .map_err(|_| invalid("mesh material slot exceeds u16"))?;
            by_slot.insert(slot, binding.material.value);
        }
        let mut material_slots = Vec::with_capacity(slots.len());
        let mut material_handles = BTreeSet::new();
        for slot in slots {
            let handle = *by_slot.get(&slot).ok_or_else(|| {
                invalid(&format!(
                    "mesh bindings do not bind group material slot {slot}"
                ))
            })?;
            let material = material_id(handle)
                .ok_or_else(|| invalid("mesh binding requires a live material"))?;
            material_slots.push(MeshMaterialSlot { slot, material });
            material_handles.insert(handle);
        }
        let handle = self.next_resource;
        let next = handle + 1;
        let definition = StaticMeshAsset {
            asset: format!("mesh/runtime-{handle}"),
            payload,
            material_slots,
            collision: MeshCollisionPolicy::VisualOnly,
            deferred,
        };
        definition
            .validate()
            .map_err(|error| invalid(&format!("invalid mesh resource: {error:?}")))?;
        Ok(BoundGeneratedMesh {
            handle,
            next,
            definition,
            material_handles,
        })
    }

    fn insert(&mut self, bound: BoundGeneratedMesh) -> Arc<StaticMeshAsset> {
        // Retain the typed definition. Delivery owns its eventual encoding;
        // do not serialize and discard an extra copy merely to measure it.
        let definition = Arc::new(bound.definition);
        self.count_materials(&bound.material_handles, true);
        self.resources.insert(
            bound.handle,
            GeneratedMesh {
                definition: Arc::clone(&definition),
                material_handles: bound.material_handles,
            },
        );
        self.next_resource = bound.next;
        definition
    }

    fn partition(
        &mut self,
        request: NativeMeshPartitionRequest,
    ) -> Result<NativeMeshPartitionHandle, CsharpEngineServicesError> {
        let source = self.partition_source(request.source)?;
        let parts = cut_parts(
            &source.definition,
            native_vec3_array(request.origin),
            native_vec3_array(request.cell_size),
            false,
        )
        .map_err(|message| CsharpEngineServicesError::new("CSHARP_MESH_PARTITION", message))?;
        let material_handles = source.material_handles.clone();
        Ok(self.insert_partition(parts, material_handles, Cut::Ready))
    }

    /// A deferred partition of a live mesh, cut later for `batch`: its
    /// handle, and the source definition the worker cuts.
    fn begin_cut(
        &mut self,
        source: NativeMeshResourceHandle,
        batch: u64,
    ) -> Result<(NativeMeshPartitionHandle, Arc<StaticMeshAsset>), CsharpEngineServicesError> {
        let source = self.partition_source(source)?;
        let definition = Arc::clone(&source.definition);
        let material_handles = source.material_handles.clone();
        let handle = self.insert_partition(Vec::new(), material_handles, Cut::Cutting(batch));
        Ok((handle, definition))
    }

    /// Takes in a finished cut; whether it failed. A partition destroyed
    /// while it was cut is gone, and its parts with it.
    fn finish_cut(&mut self, partition: u64, cut: Result<CutParts, &'static str>) -> bool {
        let Some(prepared) = self.partitions.get_mut(&partition) else {
            return false;
        };
        match cut {
            Ok(parts) => {
                prepared.parts = parts;
                prepared.cut = Cut::Ready;
                false
            }
            Err(reason) => {
                prepared.cut = Cut::Failed(reason);
                true
            }
        }
    }

    /// The batches of the partitions still being cut.
    fn cutting(&self) -> impl Iterator<Item = u64> + '_ {
        self.partitions
            .values()
            .filter_map(|partition| match partition.cut {
                Cut::Cutting(batch) => Some(batch),
                _ => None,
            })
    }

    fn partition_source(
        &self,
        source: NativeMeshResourceHandle,
    ) -> Result<&GeneratedMesh, CsharpEngineServicesError> {
        self.resources.get(&source.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_MESH_PARTITION",
                "partition source mesh is not live",
            )
        })
    }

    fn insert_partition(
        &mut self,
        parts: CutParts,
        material_handles: BTreeSet<u64>,
        cut: Cut,
    ) -> NativeMeshPartitionHandle {
        let handle = self.next_partition;
        self.next_partition = handle + 1;
        self.count_materials(&material_handles, true);
        self.partitions.insert(
            handle,
            GeneratedMeshPartition {
                parts,
                material_handles,
                cut,
            },
        );
        NativeMeshPartitionHandle { value: handle }
    }

    pub(crate) fn read_partition(
        &self,
        partition: NativeMeshPartitionHandle,
    ) -> Result<NativeMeshPartitionReadout, CsharpEngineServicesError> {
        let invalid =
            |message: &str| CsharpEngineServicesError::new("CSHARP_MESH_PARTITION", message);
        let prepared = self
            .partitions
            .get(&partition.value)
            .ok_or_else(|| invalid("mesh partition is not live"))?;
        match prepared.cut {
            Cut::Ready => Ok(NativeMeshPartitionReadout {
                part_count: prepared.parts.len() as u32,
                ready: true,
            }),
            Cut::Cutting(_) => Ok(NativeMeshPartitionReadout::default()),
            Cut::Failed(reason) => Err(invalid(&format!(
                "the deferred mesh partition could not be cut: {reason}"
            ))),
        }
    }

    fn take_part(
        &mut self,
        request: NativeMeshPartitionPartRequest,
    ) -> Result<(NativeMeshResourceHandle, Arc<StaticMeshAsset>), CsharpEngineServicesError> {
        let invalid =
            |message: &str| CsharpEngineServicesError::new("CSHARP_MESH_PARTITION", message);
        let prepared = self
            .partitions
            .get_mut(&request.partition.value)
            .ok_or_else(|| invalid("mesh partition is not live"))?;
        match prepared.cut {
            Cut::Ready => {}
            Cut::Cutting(_) => {
                return Err(invalid(
                    "the deferred mesh partition is still being cut: take its parts once ReadMeshPartition says it is ready",
                ))
            }
            Cut::Failed(reason) => {
                return Err(invalid(&format!(
                    "the deferred mesh partition could not be cut: {reason}"
                )))
            }
        }
        let part = prepared
            .parts
            .get_mut(request.index as usize)
            .ok_or_else(|| invalid("mesh partition index is out of range"))?;
        let handle = self.next_resource;
        let next = handle + 1;
        let mut definition = part
            .take()
            .ok_or_else(|| invalid("mesh partition part was already taken"))?;
        let material_handles = prepared.material_handles.clone();
        Arc::make_mut(&mut definition).asset = format!("mesh/runtime-{handle}");
        self.count_materials(&material_handles, true);
        self.resources.insert(
            handle,
            GeneratedMesh {
                definition: Arc::clone(&definition),
                material_handles,
            },
        );
        self.next_resource = next;
        Ok((NativeMeshResourceHandle { value: handle }, definition))
    }

    fn copy_inline(
        &self,
        resource: NativeMeshResourceHandle,
    ) -> Result<CollisionMeshGeometry, CsharpEngineServicesError> {
        let mesh = self.resources.get(&resource.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_COLLISION_MESH_STALE",
                "collision mesh reference does not name a live Graphics mesh",
            )
        })?;
        let MeshPayloadSource::Inline {
            positions, indices, ..
        } = &mesh.definition.payload.source
        else {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_COLLISION_MESH_NONINLINE",
                "collision mesh references require an inline Graphics mesh",
            ));
        };
        let (position_chunks, position_remainder) = positions.as_chunks::<3>();
        let (index_chunks, index_remainder) = indices.as_chunks::<3>();
        // Generated meshes and their partition parts build both streams in triples.
        debug_assert!(position_remainder.is_empty() && index_remainder.is_empty());
        Ok((
            position_chunks
                .iter()
                .map(|position| {
                    [
                        f64::from(position[0]),
                        f64::from(position[1]),
                        f64::from(position[2]),
                    ]
                })
                .collect(),
            index_chunks.to_vec(),
        ))
    }
}

/// Cuts a mesh into its parts by `cell_size` cells from `origin`; each part
/// keeps the material slots its groups use. `deferred` parts are uploaded off
/// the update once taken.
fn cut_parts(
    definition: &StaticMeshAsset,
    origin: [f32; 3],
    cell_size: [f32; 3],
    deferred: bool,
) -> Result<CutParts, &'static str> {
    let payloads = partition_mesh_spatially(&definition.payload, origin, cell_size)?;
    Ok(payloads
        .into_iter()
        .map(|payload| {
            let used: BTreeSet<_> = payload.groups.iter().map(|g| g.material_slot).collect();
            Some(Arc::new(StaticMeshAsset {
                asset: String::new(),
                payload,
                material_slots: definition
                    .material_slots
                    .iter()
                    .filter(|m| used.contains(&m.slot))
                    .cloned()
                    .collect(),
                collision: MeshCollisionPolicy::VisualOnly,
                deferred,
            }))
        })
        .collect())
}

/// Starts cutting a partition off the update for this call's preparation
/// batch. The worker keeps its own reference to the source definition.
fn partition_deferred(
    bridge: &mut RuntimeAppearanceBridge,
    request: NativeMeshPartitionRequest,
) -> Result<NativeMeshPartitionHandle, CsharpEngineServicesError> {
    bridge.join_preparation_batch()?;
    let batch = bridge.preparation_batch();
    let (handle, source) = bridge
        .call
        .state
        .generated_meshes
        .begin_cut(request.source, batch)?;
    let (origin, cell_size) = (
        native_vec3_array(request.origin),
        native_vec3_array(request.cell_size),
    );
    let worker = std::thread::Builder::new()
        .name("rusty-mesh-partition".to_owned())
        .spawn(move || {
            crate::worker_priority::below_normal();
            cut_parts(&source, origin, cell_size, true)
        })
        .map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_MESH_PARTITION",
                format!("no worker thread to cut the mesh: {error}"),
            )
        })?;
    bridge.partition_cuts.push(PartitionCut {
        partition: handle.value,
        worker,
    });
    Ok(handle)
}

impl RuntimeAppearanceBridge {
    /// Takes in the deferred partitions cut since the last call, without
    /// waiting for any still being cut.
    pub(crate) fn take_in_partition_cuts(&mut self) {
        if self.partition_cuts.is_empty() {
            return;
        }
        let (finished, cutting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.partition_cuts)
            .into_iter()
            .partition(|cut| runtime_replay::ready("cut", || cut.worker.is_finished()));
        self.partition_cuts = cutting;
        let mut failed = 0;
        for cut in finished {
            let parts = cut
                .worker
                .join()
                .unwrap_or(Err("the worker cutting the mesh panicked"));
            failed += u64::from(
                self.call
                    .state
                    .generated_meshes
                    .finish_cut(cut.partition, parts),
            );
        }
        self.failed_partition_cuts += failed;
    }

    /// The oldest preparation batch a partition is still being cut for, and
    /// how many are.
    pub(crate) fn partitions_cutting(&self) -> (Option<u64>, u32) {
        let state = &self.call.state;
        state
            .generated_meshes
            .cutting()
            .fold((None, 0), |(oldest, count), batch| {
                (
                    Some(oldest.map_or(batch, |oldest: u64| oldest.min(batch))),
                    count + 1,
                )
            })
    }
}

/// Admits a generated mesh. Its streams are
/// copied before this returns, each binding names a live material, and its
/// definition joins the renderer catalog.
pub(crate) unsafe fn create_generated_mesh(
    bridge: &mut RuntimeAppearanceBridge,
    request: &NativeMeshResourceCreateRequest,
) -> Result<NativeMeshResourceHandle, CsharpEngineServicesError> {
    let (payload, slots, bindings) = generated_mesh_payload(request)?;
    let state = &mut bridge.call.state;
    let bound = state.generated_meshes.bind(
        payload,
        slots,
        bindings,
        |material| state.material_id(material).map(str::to_owned),
        request.deferred,
    )?;
    let handle = bound.handle;
    let definition = state.generated_meshes.insert(bound);
    state.project_static_mesh(definition);
    if request.deferred {
        defer_publication(bridge)?;
    }
    Ok(NativeMeshResourceHandle { value: handle })
}

/// Copies inline mesh geometry for Engine spatial or authoring
/// consumers. The Graphics resource remains borrowed for this call and
/// may be released as soon as the copy completes.
pub(crate) fn copy_inline_mesh_geometry(
    bridge: &RuntimeAppearanceBridge,
    resource: NativeMeshResourceHandle,
) -> Result<CollisionMeshGeometry, CsharpEngineServicesError> {
    bridge.call.state.generated_meshes.copy_inline(resource)
}

/// A deferred mesh joins this call's preparation batch and is published when
/// the call ends, whether or not an object shows it yet.
fn defer_publication(
    bridge: &mut RuntimeAppearanceBridge,
) -> Result<(), CsharpEngineServicesError> {
    bridge.join_preparation_batch()?;
    bridge.call.reconcile_resources = true;
    Ok(())
}

pub(crate) unsafe extern "C" fn create_mesh_resource(
    context: *mut c_void,
    request: *const NativeMeshResourceCreateRequest,
    result: *mut NativeMeshResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| create_generated_mesh(bridge, &*request),
    )
}

/// A lighter mesh of a live one's, bound to its materials
/// (`render_model::lighter_foliage`).
unsafe fn create_lighter_foliage(
    bridge: &mut RuntimeAppearanceBridge,
    request: &NativeFoliageMeshRequest,
) -> Result<NativeMeshResourceHandle, CsharpEngineServicesError> {
    let invalid = |message: &str| CsharpEngineServicesError::new("CSHARP_FOLIAGE_MESH", message);
    let slots = borrowed_slice(request.leaf_slots, request.leaf_slots_len, "leaf slots")?;
    let leaf_slots: Vec<u16> = (slots.iter())
        .filter_map(|slot| u16::try_from(*slot).ok())
        .collect();
    let meshes = &mut bridge.call.state.generated_meshes;
    let source = (meshes.resources.get(&request.source.value))
        .ok_or_else(|| invalid("the plant's mesh is not live"))?;
    let lighter = render_model::LighterFoliage {
        leaves: request.leaves,
        branches: request.branches,
        cover: request.cover,
    };
    let payload = render_model::lighter_foliage(&source.definition.payload, &leaf_slots, lighter)
        .map_err(invalid)?;
    let handle = meshes.next_resource;
    let bound = BoundGeneratedMesh {
        handle,
        next: handle + 1,
        definition: StaticMeshAsset {
            asset: format!("mesh/runtime-{handle}"),
            payload,
            material_slots: source.definition.material_slots.clone(),
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: request.deferred,
        },
        material_handles: source.material_handles.clone(),
    };
    let definition = meshes.insert(bound);
    bridge.call.state.project_static_mesh(definition);
    if request.deferred {
        defer_publication(bridge)?;
    }
    Ok(NativeMeshResourceHandle { value: handle })
}

pub(crate) unsafe extern "C" fn create_foliage_mesh(
    context: *mut c_void,
    request: *const NativeFoliageMeshRequest,
    result: *mut NativeMeshResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| create_lighter_foliage(bridge, &*request),
    )
}

pub(crate) unsafe extern "C" fn partition_mesh(
    context: *mut c_void,
    request: NativeMeshPartitionRequest,
    result: *mut NativeMeshPartitionHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            if request.deferred {
                return partition_deferred(bridge, request);
            }
            bridge.call.state.generated_meshes.partition(request)
        },
    )
}

pub(crate) unsafe extern "C" fn read_mesh_partition(
    context: *mut c_void,
    partition: NativeMeshPartitionHandle,
    result: *mut NativeMeshPartitionReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.call.state.generated_meshes.read_partition(partition)
        },
    )
}

pub(crate) unsafe extern "C" fn take_mesh_partition_part(
    context: *mut c_void,
    request: NativeMeshPartitionPartRequest,
    result: *mut NativeMeshResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let state = &mut bridge.call.state;
            let (handle, definition) = state.generated_meshes.take_part(request)?;
            let deferred = definition.deferred;
            state.project_static_mesh(definition);
            if deferred {
                defer_publication(bridge)?;
            }
            Ok::<_, CsharpEngineServicesError>(handle)
        },
    )
}

pub(crate) unsafe extern "C" fn destroy_mesh_partition(
    context: *mut c_void,
    partition: NativeMeshPartitionHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge
                .call
                .state
                .generated_meshes
                .remove_partition(partition.value);
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

fn native_vec3_array(value: NativeVec3) -> [f32; 3] {
    [value.x, value.y, value.z]
}

/// Copies a generated mesh request's streams into a typed inline payload.
/// Returns the group slots the bindings must cover, and the bindings.
unsafe fn generated_mesh_payload(
    request: &NativeMeshResourceCreateRequest,
) -> Result<
    (
        MeshPayloadDescriptor,
        BTreeSet<u16>,
        &[NativeMeshMaterialBinding],
    ),
    CsharpEngineServicesError,
> {
    let invalid = |message: &str| CsharpEngineServicesError::new("CSHARP_MESH_ADMISSION", message);
    // Counts are stored as u32 in the mesh layout. This is a representation
    // constraint, not a byte budget on trusted product geometry.
    let vertex_count = u32::try_from(request.positions_len)
        .map_err(|_| invalid("mesh vertex count exceeds the u32 layout representation"))?;
    let index_count = u32::try_from(request.indices_len)
        .map_err(|_| invalid("mesh index count exceeds the u32 layout representation"))?;
    if request.positions_len < 3
        || request.normals_len != request.positions_len
        || (request.uvs_len != 0 && request.uvs_len != request.positions_len)
        || (request.colors_len != 0 && request.colors_len != request.positions_len)
        || (request.layer_weights_len != 0 && request.layer_weights_len != request.positions_len)
        || (request.product_data_len != 0 && request.product_data_len != request.positions_len)
        || request.indices_len < 3
        || !request.indices_len.is_multiple_of(3)
        || request.groups_len == 0
        || request.bindings_len == 0
    {
        return Err(invalid("mesh requires at least 3 vertices, matching normals/optional UV/color/layer weight/product data streams, complete triangle indices, and nonempty groups/bindings"));
    }
    let palette = borrowed_slice(
        request.layer_palette,
        request.layer_palette_len,
        "mesh layer palette",
    )?;
    let palette = render_model::layer_palette(palette)
        .filter(|palette| palette.is_empty() || request.layer_weights_len != 0)
        .ok_or_else(|| {
            invalid(
                "a mesh's layer palette needs layer weights, and names at most four layers, each 0 to 31",
            )
        })?;
    let positions = borrowed_slice(request.positions, request.positions_len, "mesh positions")?;
    let normals = borrowed_slice(request.normals, request.normals_len, "mesh normals")?;
    let uvs = borrowed_slice(request.uvs, request.uvs_len, "mesh UVs")?;
    let colors = borrowed_slice(request.colors, request.colors_len, "mesh colors")?;
    let weights = borrowed_slice(
        request.layer_weights,
        request.layer_weights_len,
        "mesh layer weights",
    )?;
    let product_data = borrowed_slice(
        request.product_data,
        request.product_data_len,
        "mesh product data",
    )?;
    let indices = borrowed_slice(request.indices, request.indices_len, "mesh indices")?;
    let groups = borrowed_slice(request.groups, request.groups_len, "mesh groups")?;
    let bindings = borrowed_slice(request.bindings, request.bindings_len, "mesh bindings")?;
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for position in positions {
        for (axis, value) in native_vec3_array(*position).into_iter().enumerate() {
            min[axis] = min[axis].min(value);
            max[axis] = max[axis].max(value);
        }
    }
    let groups = groups
        .iter()
        .map(|group| {
            if !group.start.is_multiple_of(3) || group.count == 0 || !group.count.is_multiple_of(3)
            {
                return Err(invalid(
                    "mesh groups must contain complete nonempty triangles",
                ));
            }
            Ok(MeshGroupDescriptor {
                material_slot: u16::try_from(group.material_slot)
                    .map_err(|_| invalid("mesh material slot exceeds u16"))?,
                start: group.start,
                count: group.count,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let slots = groups
        .iter()
        .map(|group| group.material_slot)
        .collect::<BTreeSet<_>>();
    let mut attributes = vec![
        MeshAttribute {
            name: MeshAttributeName::Position,
            components: 3,
            kind: MeshAttributeKind::F32,
        },
        MeshAttribute {
            name: MeshAttributeName::Normal,
            components: 3,
            kind: MeshAttributeKind::F32,
        },
    ];
    if !uvs.is_empty() {
        attributes.push(MeshAttribute {
            name: MeshAttributeName::Uv,
            components: 2,
            kind: MeshAttributeKind::F32,
        });
    }
    if !colors.is_empty() {
        attributes.push(MeshAttribute {
            name: MeshAttributeName::Color,
            components: 4,
            kind: MeshAttributeKind::F32,
        });
    }
    let payload = MeshPayloadDescriptor {
        texture_space: None,
        distance_field: None,
        layout: MeshBufferLayout {
            vertex_count,
            index_count,
            index_width: MeshIndexWidth::U32,
            attributes,
        },
        groups,
        bounds: MeshBoundsDescriptor { min, max },
        source: MeshPayloadSource::Inline {
            positions: positions
                .iter()
                .flat_map(|value| native_vec3_array(*value))
                .collect(),
            normals: normals
                .iter()
                .flat_map(|value| native_vec3_array(*value))
                .collect(),
            uvs: (!uvs.is_empty())
                .then(|| uvs.iter().flat_map(|value| [value.x, value.y]).collect()),
            colors: (!colors.is_empty()).then(|| {
                colors
                    .iter()
                    .flat_map(|value| [value.r, value.g, value.b, value.a])
                    .collect()
            }),
            indices: indices.to_vec().into(),
        },
        provenance: MeshProvenance::Generated,
        // The four weights lead each vertex's sixteen, as unorm8.
        layer_weights: (!weights.is_empty()).then(|| {
            weights
                .iter()
                .flat_map(|value| {
                    let mut row = [0u8; render_model::LAYER_WEIGHTS_PER_VERTEX];
                    for (slot, weight) in
                        [value.x, value.y, value.z, value.w].into_iter().enumerate()
                    {
                        row[slot] = (weight.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                    row
                })
                .collect::<Vec<u8>>()
                .into()
        }),
        layer_palette: palette,
        billboard: request.billboard,
        vertex_occlusion: false,
        morph: None,
        product_data: (!product_data.is_empty()).then(|| {
            product_data
                .iter()
                .flat_map(|value| [value.x, value.y, value.z, value.w])
                .collect()
        }),
        water_bed: None,
    };
    Ok((payload, slots, bindings))
}

/// An animated GLB admitted with its relative dependencies: the resource, and
/// the dependency bodies it read.
struct ImportedAnimatedClosure {
    resource: CsharpRenderResource,
    dependencies: Vec<(String, ContentBytes)>,
}

/// Admits the GLB `content` and its relative dependencies as one
/// self-contained GLB resource. The root is decoded once: a root that is
/// already self-contained is retained as the content's own body, named by
/// the content's identity and imported from that decode; a packed closure is
/// new bytes, which are hashed for their identity and decoded again.
fn import_animated_glb_closure(
    content: &crate::content::RetainedContent,
    diagnostics: Option<&RuntimeDiagnosticsSink>,
) -> Result<ImportedAnimatedClosure, CsharpEngineServicesError> {
    // The document is decoded without validation, and the gltf crate panics
    // on an index a malformed document does not hold: that is a refusal,
    // never an unwind across the ABI.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        import_trusted_glb_closure(content, diagnostics)
    }))
    .unwrap_or_else(|_| {
        Err(CsharpEngineServicesError::new(
            "CSHARP_ANIMATION_GLB_ADMISSION",
            format!("animated GLB `{}` could not be decoded", content.path),
        ))
    })
}

/// `uri` beside `directory`, with its empty, `.` and `..` segments resolved,
/// or `None` if it climbs above the content root.
fn beside(directory: &str, uri: &str) -> Option<String> {
    let mut segments = Vec::new();
    for segment in directory.split('/').chain(uri.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            segment => segments.push(segment),
        }
    }
    Some(segments.join("/"))
}

fn import_trusted_glb_closure(
    content: &crate::content::RetainedContent,
    diagnostics: Option<&RuntimeDiagnosticsSink>,
) -> Result<ImportedAnimatedClosure, CsharpEngineServicesError> {
    let (root_path, root_bytes) = (&content.path, &content.bytes);
    let closure_error = |diagnostic: asset_import::ImportDiagnostic| {
        CsharpEngineServicesError::new(
            "CSHARP_ANIMATION_GLB_CLOSURE",
            format!(
                "{}: {} ({:?})",
                diagnostic.locus, diagnostic.message, diagnostic.code
            ),
        )
    };
    let root = ParsedGlb::decode(root_bytes).map_err(closure_error)?;
    let resource_uris = root
        .relative_resource_uris(ResourceUris::AsWritten)
        .map_err(closure_error)?;
    let directory = root_path
        .rsplit_once('/')
        .map_or("", |(directory, _)| directory);
    // A URI is looked up as written beside the root, its `.` and `..`
    // segments resolved, among the product's content files only. One that
    // names no file, or climbs above the content root, is left out: a
    // missing buffer refuses in the packer, and a missing image draws the
    // renderer's fallback.
    let mut found_uris = Vec::new();
    let mut dependencies = Vec::new();
    let mut missing = Vec::new();
    for uri in resource_uris {
        let Some(content_path) = beside(directory, &uri) else {
            missing.push(uri);
            continue;
        };
        match content.files.get(&content_path)? {
            Some(bytes) => {
                found_uris.push(uri);
                dependencies.push((content_path, bytes));
            }
            None => missing.push(content_path),
        }
    }
    let (packed, short_buffers) = admit_glb_source(&GlbSourceClosure {
        root: &root,
        resources: found_uris
            .into_iter()
            .zip(&dependencies)
            .map(|(uri, (_, bytes))| GltfResource {
                uri,
                bytes: Cow::Borrowed(&bytes[..]),
            })
            .collect(),
        uris: ResourceUris::AsWritten,
    })
    .map_err(closure_error)?;
    for short in short_buffers {
        warn_on_admission(
            diagnostics,
            "CSHARP_ANIMATION_GLB_SHORT_BUFFER",
            format!(
                "animated GLB `{root_path}` {}: {}",
                short.locus, short.message
            ),
        );
    }
    // The packer refused any missing buffer, so what is left are images.
    if !missing.is_empty() {
        warn_on_admission(
            diagnostics,
            "CSHARP_ANIMATION_GLB_MISSING_IMAGE",
            format!(
                "animated GLB `{root_path}` names images that are not in the content, which draw the renderer's fallback: {}",
                missing.join(", ")
            ),
        );
    }
    let undeclared = root.undeclared_images();
    if !undeclared.is_empty() {
        warn_on_admission(
            diagnostics,
            "CSHARP_ANIMATION_GLB_IMAGE_KIND",
            format!(
                "animated GLB `{root_path}` names images with no mimeType and no .png, .jpg or .jpeg extension, which draw the renderer's fallback: {}",
                undeclared.join(", ")
            ),
        );
    }
    let path = format!("content/{root_path}");
    let resource = match packed {
        Cow::Borrowed(_) => {
            let identity = content.identity.render_identity();
            CsharpRenderResource::admit_animated_mesh(
                path,
                root_bytes.clone(),
                &root,
                render_model::content_name(&identity),
                diagnostics,
            )?
        }
        Cow::Owned(packed) => {
            drop(root);
            // Engine-made bytes get a unique name, not a digest; the import
            // cache, which holds the root and each dependency, decides reuse.
            static NEXT_CLOSURE: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(1);
            let name = format!(
                "engine-glb-closure-{}",
                NEXT_CLOSURE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let bytes = ContentBytes::from(packed);
            let parsed = ParsedGlb::decode(&bytes).map_err(closure_error)?;
            CsharpRenderResource::admit_animated_mesh(
                path,
                bytes.clone(),
                &parsed,
                &name,
                diagnostics,
            )?
        }
    };
    Ok(ImportedAnimatedClosure {
        resource,
        dependencies,
    })
}

/// The binary static mesh: the JSON form's descriptor, with its payload read
/// from the Engine's packed mesh resource that follows it, so the streams need
/// no parse and no repacking. Little-endian:
///
/// | field | encoding |
/// |---|---|
/// | magic | `RSTATMSH` (8 bytes, not read) |
/// | descriptor length | u32 |
/// | descriptor | UTF-8 JSON static mesh document whose `payload.source` is a `resource` source naming the bytes below |
/// | packed mesh resource | `payload.source.byteLength` bytes, to the end of the file (`RMSHLE01`–`03`) |
///
/// The `.rstatmsh` extension declares the form; the magic is skipped. The
/// resource is named by the file's content identity, which the Engine
/// computed: the descriptor's `resource` and `identity` are replaced, so a
/// stale value written by a tool cannot name another mesh's resource.
/// Admission checks only what reading the streams needs: that the descriptor
/// and resource lie inside the file, that the descriptor's streams lie inside
/// the resource, and that every index names a vertex, since CPU users of the
/// streams (ghost bounds, probe voxelization) index positions by them. The
/// other streams are not read.
const STATIC_MESH_EXTENSION: &str = ".rstatmsh";
const STATIC_MESH_MAGIC_BYTES: usize = 8;

type DecodedStaticMesh = (StaticMeshAsset, MeshPayloadDescriptor, CsharpRenderResource);

/// `file_hash` is the content identity of the whole file (`sha256:<hex>`).
fn decode_static_mesh(
    file: &ContentBytes,
    file_hash: String,
) -> Result<DecodedStaticMesh, CsharpEngineServicesError> {
    let bytes: &[u8] = file;
    let malformed =
        |detail: String| CsharpEngineServicesError::new("CSHARP_STATIC_MESH_CONTENT_JSON", detail);
    let header = STATIC_MESH_MAGIC_BYTES + 4;
    let length = bytes
        .get(STATIC_MESH_MAGIC_BYTES..header)
        .map(|length| u32::from_le_bytes(length.try_into().expect("four bytes")) as usize)
        .ok_or_else(|| malformed("binary static mesh is truncated".to_owned()))?;
    let descriptor = bytes
        .get(header..header.saturating_add(length))
        .ok_or_else(|| malformed("binary static mesh descriptor is truncated".to_owned()))?;
    let mut asset = serde_json::from_slice::<StaticMeshAsset>(descriptor)
        .map_err(|error| malformed(error.to_string()))?;
    let resource = &bytes[header + length..];
    let pack_error =
        |detail: String| CsharpEngineServicesError::new("CSHARP_STATIC_MESH_PACK", detail);
    let MeshPayloadSource::Resource {
        resource: resource_id,
        identity,
        byte_length,
        indices_byte_offset,
        ..
    } = &mut asset.payload.source
    else {
        return Err(pack_error(
            "binary static mesh payload must name its packed resource".to_owned(),
        ));
    };
    if *byte_length as usize != resource.len() {
        return Err(pack_error(format!(
            "binary static mesh descriptor names {byte_length} resource bytes, not {}",
            resource.len()
        )));
    }
    let indices_start = *indices_byte_offset as usize;
    *resource_id = format!("mesh-resource/{}", render_model::content_name(&file_hash));
    *identity = file_hash;
    let (resource_id, identity) = (resource_id.clone(), identity.clone());
    asset
        .payload
        .validate()
        .map_err(|error| pack_error(format!("{error:?}")))?;
    let layout = &asset.payload.layout;
    if let Some(index) = resource_index_outside_vertices(resource, indices_start, layout) {
        return Err(pack_error(format!(
            "binary static mesh index {index} is outside its {} vertices",
            layout.vertex_count
        )));
    }
    let payload = asset.payload.clone();
    let path = format!(
        "content/engine-mesh/{}.rmesh",
        render_model::content_name(&identity)
    );
    // The resource is the file's own tail, shared rather than copied.
    let resource = CsharpRenderResource::packed_mesh(
        path,
        resource_id,
        identity,
        file.slice(header + length..file.len()),
    );
    Ok((asset, payload, resource))
}

/// The first index in a packed mesh resource's u32 index stream that names no
/// vertex. Payload validation keeps a resource source's index stream inside
/// the resource bytes but does not read index values, and CPU users of the
/// streams (ghost bounds, probe voxelization) index positions by them, so each
/// admission that first pairs a product's resource bytes with a descriptor
/// reads the index stream once. The caller has validated the descriptor
/// against `resource`.
pub(crate) fn resource_index_outside_vertices(
    resource: &[u8],
    indices_byte_offset: usize,
    layout: &MeshBufferLayout,
) -> Option<u32> {
    resource[indices_byte_offset..indices_byte_offset + layout.index_count as usize * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| u32::from_le_bytes(*bytes))
        .find(|index| *index >= layout.vertex_count)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::appearance::tests::RGBA_PNG;
    use csharp_engine_abi::{NativeColor, NativeMaterialHandle, NativeMeshGroup};
    use render_model::pack_mesh_resources;

    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );

    pub(crate) fn external_image_glb(source: &[u8], uri: &str) -> Vec<u8> {
        with_glb_json(source, |root| {
            let image = root["images"][0].as_object_mut().unwrap();
            image.remove("bufferView");
            image.remove("mimeType");
            image.insert("uri".to_owned(), serde_json::Value::String(uri.to_owned()));
        })
    }

    /// `source`, a GLB, with its JSON chunk edited by `edit`.
    fn with_glb_json(source: &[u8], edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        assert_eq!(&source[..4], b"glTF");
        let json_length = u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
        let old_json_end = 20 + json_length;
        let mut root: serde_json::Value =
            serde_json::from_slice(&source[20..old_json_end]).unwrap();
        edit(&mut root);
        let mut json = serde_json::to_vec(&root).unwrap();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let total = 12 + 8 + json.len() + source.len() - old_json_end;
        let mut rewritten = Vec::with_capacity(total);
        rewritten.extend_from_slice(b"glTF");
        rewritten.extend_from_slice(&2u32.to_le_bytes());
        rewritten.extend_from_slice(&(total as u32).to_le_bytes());
        rewritten.extend_from_slice(&(json.len() as u32).to_le_bytes());
        rewritten.extend_from_slice(&0x4e4f_534au32.to_le_bytes());
        rewritten.extend_from_slice(&json);
        rewritten.extend_from_slice(&source[old_json_end..]);
        rewritten
    }

    /// `source`, a GLB, with its BIN moved to an external buffer
    /// `character.bin` beside a 4-byte embedded BIN: the root, and the
    /// external file's bytes.
    fn external_bin_glb(source: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let json_end = 20 + u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
        let bin_length =
            u32::from_le_bytes(source[json_end..json_end + 4].try_into().unwrap()) as usize;
        let bin = source[json_end + 8..json_end + 8 + bin_length].to_vec();
        let mut root = with_glb_json(&source[..json_end], |root| {
            let declared = root["buffers"][0]["byteLength"].clone();
            root["buffers"] = serde_json::json!([
                {"byteLength": 4},
                {"uri": "character.bin", "byteLength": declared},
            ]);
            for view in root["bufferViews"].as_array_mut().unwrap() {
                view["buffer"] = 1.into();
            }
        });
        root.extend_from_slice(&4u32.to_le_bytes());
        root.extend_from_slice(&0x004e_4942u32.to_le_bytes());
        root.extend_from_slice(&[0; 4]);
        let total = root.len() as u32;
        root[8..12].copy_from_slice(&total.to_le_bytes());
        (root, bin)
    }

    /// A GLB whose node tree is cyclic is refused at admission, so a pose model is only ever decoded from an acyclic tree here;
    /// a pose-only reader outside admission gets the cut from
    /// `PoseModel::repairs` instead.
    #[test]
    fn a_cyclic_glb_is_refused_at_admission_before_any_pose_decodes() {
        let cyclic = with_glb_json(CHARACTER_GLB, |root| {
            let nodes = root["nodes"].as_array_mut().unwrap();
            let (parent, child) = nodes
                .iter()
                .enumerate()
                .find_map(|(index, node)| Some((index, node["children"].get(0)?.as_u64()?)))
                .unwrap();
            let child = &mut nodes[child as usize];
            if child.get("children").is_none() {
                child["children"] = serde_json::json!([]);
            }
            child["children"]
                .as_array_mut()
                .unwrap()
                .push(parent.into());
        });
        let error = import_animated_glb_closure(
            &RetainedContent {
                path: "actors/cyclic.glb".to_owned(),
                identity: Default::default(),
                bytes: ContentBytes::from(cyclic),
                transient: true,
                files: crate::content::ContentFiles::supplied(BTreeMap::new()),
            },
            None,
        )
        .err()
        .expect("a cyclic GLB is refused");
        assert!(
            error.detail().contains("by more than one path"),
            "{error:?}"
        );
    }

    /// A companion buffer longer than its declared `byteLength` is packed as
    /// it is, with nothing to warn of, and draws the same model. One shorter
    /// is padded with zeros and admitted with one warning; a body that reads
    /// zeros everywhere (indices, joints, weights, inverse binds, keys)
    /// decodes and poses without a panic.
    #[test]
    fn a_closure_admits_a_longer_buffer_and_pads_a_shorter_one() {
        let (root, bin) = external_bin_glb(CHARACTER_GLB);
        let sink =
            RuntimeDiagnosticsSink::new(runtime_diagnostics::RuntimeDiagnosticsConfig::default())
                .unwrap();
        let codes = || {
            sink.snapshot()
                .events
                .iter()
                .map(|event| event.code().to_owned())
                .collect::<Vec<_>>()
        };
        let admit = |companion: Vec<u8>| {
            import_animated_glb_closure(
                &RetainedContent {
                    path: "actors/character.glb".to_owned(),
                    identity: Default::default(),
                    bytes: ContentBytes::from(root.clone()),
                    transient: true,
                    files: crate::content::ContentFiles::supplied(BTreeMap::from([(
                        "actors/character.bin".to_owned(),
                        ContentBytes::from(companion),
                    )])),
                },
                Some(&sink),
            )
            .map(|imported| imported.resource)
        };
        let triangles = |bytes: &[u8]| asset_import::glb_model_triangles(bytes);

        let mut longer = bin.clone();
        longer.extend_from_slice(b"appended, unread");
        let packed = admit(longer).expect("a longer buffer is admitted");
        assert!(codes().is_empty(), "{:?}", codes());
        assert_eq!(
            triangles(packed.bytes()).unwrap(),
            triangles(CHARACTER_GLB).unwrap()
        );

        // The file ends after the inverse binds: every key and the image
        // read zeros.
        const THROUGH_INVERSE_BINDS: usize = 86_592;
        let short =
            admit(bin[..THROUGH_INVERSE_BINDS].to_vec()).expect("a shorter buffer is admitted");
        assert_eq!(codes(), ["CSHARP_ANIMATION_GLB_SHORT_BUFFER"]);
        short.model_surface().expect("its surface is built");

        // Packed from an empty file, every accessor reads zeros. The import
        // finds no triangles in that and refuses; the readers of an admitted
        // body still read it without a panic.
        let parsed = ParsedGlb::decode(&root).unwrap();
        let (zeros, warnings) = admit_glb_source(&GlbSourceClosure {
            root: &parsed,
            resources: vec![GltfResource {
                uri: "character.bin".to_owned(),
                bytes: Cow::Borrowed(&[]),
            }],
            uris: ResourceUris::AsWritten,
        })
        .unwrap();
        assert_eq!(warnings.len(), 1);
        let rig = ::animation_pose::Rig::decode(&zeros).expect("a zero rig decodes");
        assert!(!rig.clips.is_empty());
        for (index, clip) in rig.clips.iter().enumerate() {
            for time in [0.0, clip.duration * 0.5, clip.duration, 1.0] {
                let locals =
                    ::animation_pose::sample_locals(&rig, &rig.clips, &[(index, time, 1.0)]);
                let _ = ::animation_pose::compose(&rig, &locals);
            }
        }
        let _ = rig.rest_joints();
        assert!(triangles(&zeros).is_err(), "no triangle has an area");
    }

    /// A trusted import warns of what it perceives and goes on: an unnamed
    /// clip is left out, the model is admitted, and the warning reaches the
    /// diagnostics once, when the source is imported.
    #[test]
    fn a_trusted_animated_import_publishes_its_warnings_once() {
        let sink =
            RuntimeDiagnosticsSink::new(runtime_diagnostics::RuntimeDiagnosticsConfig::default())
                .unwrap();
        let mut imports = RenderResourceImports::default();
        imports.bind_diagnostics(sink.clone());
        let unnamed = ContentBytes::from(with_glb_json(CHARACTER_GLB, |root| {
            root["animations"][0]
                .as_object_mut()
                .unwrap()
                .remove("name");
        }));
        let clips =
            |resource: &CsharpRenderResource| resource.animated_mesh.as_ref().unwrap().clips.len();
        let full = imports
            .animated(
                content("whole.glb", ContentBytes::from(CHARACTER_GLB)),
                false,
            )
            .unwrap();
        let kept = imports
            .animated(content("character.glb", unnamed.clone()), false)
            .unwrap();
        assert_eq!(clips(&kept), clips(&full) - 1);
        let again = imports
            .animated(content("character.glb", unnamed), false)
            .unwrap();
        assert!(again.shared_bytes().same(&kept.shared_bytes()));
        let warnings = sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_ANIMATION_GLB_IMPORT")
            .count();
        assert_eq!(warnings, 1);
    }

    #[test]
    fn identity_kind_and_body_indexes_follow_staging_and_removal() {
        let mut registry = RenderResourceRegistry::default();
        let texture = |filter| {
            CsharpRenderResource::admit_texture(
                "content/atlas.png".to_owned(),
                crate::ContentBytes::from(RGBA_PNG),
                crate::content::ContentIdentity::staged(RGBA_PNG).render_identity(),
                render_model::encoded_image_dimensions(
                    render_model::TextureEncoding::PngRgba8,
                    RGBA_PNG,
                )
                .expect("png"),
                filter,
                NativeTextureWrap::Clamp,
                NativeTextureColorSpace::Srgb,
            )
        };
        let nearest = registry
            .admit(texture(NativeTextureFilter::Nearest))
            .unwrap();
        let linear = registry
            .admit(texture(NativeTextureFilter::Linear))
            .unwrap();
        assert_ne!(nearest, linear, "one image, two samplings");
        let sampled = |filter| texture(filter).texture().cloned().expect("texture");
        let nearest_mipmapped = sampled(NativeTextureFilter::NearestMipmapped);
        assert_eq!(
            nearest_mipmapped.filter,
            render_model::TextureFilter::NearestMipmapped
        );
        for other in [NativeTextureFilter::Nearest, NativeTextureFilter::Linear] {
            assert_ne!(nearest_mipmapped.id, sampled(other).id);
        }
        // Handle 0 names nothing, even with the first slot live.
        assert!(registry.get(0).is_none());
        assert_eq!(
            registry.resource(0).map(|_| ()).unwrap_err().code(),
            "CSHARP_RENDER_RESOURCE_HANDLE"
        );
        let body = registry.get(nearest).unwrap().resource().to_owned();
        assert_eq!(registry.get(linear).unwrap().resource(), body);
        let asset = registry.get(linear).unwrap().asset_identity().to_owned();
        let animated = || {
            CsharpRenderResource::admit_animated_mesh_for_test(
                "content/character.glb".to_owned(),
                crate::ContentBytes::from(CHARACTER_GLB),
            )
        };
        let mesh = registry.admit(animated()).unwrap();
        let mut pack = animated();
        pack.kind = CsharpRenderResourceKind::AnimationClipPack;
        pack.resource.push_str("-pack");
        let pack = registry.admit(pack).unwrap();
        assert_eq!(
            (
                registry.animated_meshes().count(),
                registry.clip_pack_count()
            ),
            (1, 1)
        );

        assert_eq!(
            registry
                .by_asset_identity(&asset)
                .map(|r| r.asset_identity()),
            Some(asset.as_str())
        );
        // Output jobs share the live bodies until a change copies them.
        let job = registry.output_resources();
        assert!(Arc::ptr_eq(&job.0, &registry.output_resources().0));
        registry.remove(nearest).unwrap();
        assert_eq!(
            registry.by_identity(&body).map(|r| r.asset_identity()),
            Some(asset.as_str()),
            "the other sampling still serves the body"
        );
        registry.remove(linear).unwrap();
        assert!(registry.by_identity(&body).is_none());
        assert!(registry.output_resources().bytes(&body).is_none());
        assert_eq!(
            job.bytes(&body),
            Some(RGBA_PNG),
            "a job keeps what it settled with"
        );
        assert!(registry.by_asset_identity(&asset).is_none());
        registry.remove(mesh).unwrap();
        registry.remove(pack).unwrap();
        assert_eq!(
            (
                registry.animated_meshes().count(),
                registry.clip_pack_count()
            ),
            (0, 0)
        );
    }

    #[test]
    fn a_released_body_stays_servable_through_the_next_call() {
        // #8771: output of the releasing call can still name the body; the
        // renderer reads it after the call, so it stays until the call after next.
        let mut registry = RenderResourceRegistry::default();
        registry.begin_call();
        let texture = open_file(
            &mut RenderResourceImports::default(),
            content("atlas.png", crate::ContentBytes::from(RGBA_PNG)),
        )
        .expect("texture");
        let handle = registry.admit(texture).expect("admitted texture");
        assert!(registry.release_owner(handle).expect("last owner"));
        registry.remove(handle).expect("release in the same call");
        assert_eq!(
            registry.recently_released().count(),
            1,
            "after the releasing call"
        );
        registry.begin_call();
        assert_eq!(
            registry.recently_released().count(),
            1,
            "through the next call"
        );
        registry.begin_call();
        assert_eq!(registry.recently_released().count(), 0, "gone after that");
    }

    #[test]
    fn reopening_content_reuses_its_identity_under_any_filename() {
        let packed = pack_mesh_resources(
            std::slice::from_ref(
                &serde_json::from_slice::<StaticMeshAsset>(&static_mesh_fixture(
                    "triangle.static-mesh.json",
                ))
                .unwrap()
                .payload,
            ),
            MAX_MESH_RESOURCE_BYTES,
        )
        .unwrap();
        let mut font = b"wOF2".to_vec();
        font.resize(64, 0);
        let stars = br#"{"format": "rusty.stars.v1", "stars": [[0, 1, 0, 2, 1, 1, 1]]}"#;
        let mut imports = RenderResourceImports::default();
        for (path, bytes) in [
            ("textures/ß #1 ткань.png", RGBA_PNG.to_vec()),
            (
                "meshes/треугольник.rmesh",
                packed.resources[0].bytes.clone(),
            ),
            ("fonts/日本語.woff2", font),
            ("sky/небо.stars.json", stars.to_vec()),
        ] {
            let retained = content(path, crate::ContentBytes::from(bytes));
            let first = open_file(&mut imports, retained.clone()).expect(path);
            let second = open_file(&mut imports, retained.clone()).unwrap();
            assert_eq!(first, second);
            assert_eq!(first.path(), format!("content/{path}"));
            let identity = retained.identity.render_identity();
            let name = render_model::content_name(&identity);
            match path.rsplit_once('.').unwrap().1 {
                "rmesh" => assert_eq!(first.resource(), packed.resources[0].resource),
                "json" => {
                    // The packed catalogue is named by its source's identity.
                    assert_eq!(first.resource(), format!("stars/{name}"));
                    assert_eq!(render_model::unpack_star_catalogue(first.bytes()).len(), 1);
                }
                "png" => {
                    let texture = first.texture().unwrap();
                    assert_eq!((texture.width, texture.height), (2, 1));
                }
                _ => {}
            }
        }
        // A changed body is a new identity, admitted afresh: this one's
        // header names RGB, which the renderer decodes as any PNG.
        let mut rgb = RGBA_PNG.to_vec();
        rgb[25] = 2;
        let rgb = open_file(
            &mut imports,
            content("rgb.png", crate::ContentBytes::from(rgb)),
        )
        .unwrap();
        assert_ne!(
            rgb.resource(),
            open_file(
                &mut imports,
                content("rgba.png", crate::ContentBytes::from(RGBA_PNG))
            )
            .unwrap()
            .resource()
        );
    }

    /// A font or packed mesh is admitted by its extension, unread, so a body
    /// that is not its kind is admitted without a report.
    #[test]
    fn a_body_that_is_not_its_kind_is_admitted_unread() {
        let sink =
            RuntimeDiagnosticsSink::new(runtime_diagnostics::RuntimeDiagnosticsConfig::default())
                .unwrap();
        let mut imports = RenderResourceImports::default();
        imports.bind_diagnostics(sink.clone());
        for path in ["fonts/font.woff2", "meshes/mesh.rmesh"] {
            open_file(
                &mut imports,
                content(path, crate::ContentBytes::from(&b"not this kind"[..])),
            )
            .expect(path);
        }
        let codes = sink
            .snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect::<Vec<_>>();
        assert!(codes.is_empty(), "{codes:?}");
    }

    /// A companion URI is resolved beside the GLB, `..` included; an image
    /// whose kind nothing declares draws the fallback and is reported, and
    /// the GLB is admitted either way.
    #[test]
    fn a_closure_resolves_dot_dot_companions_and_reports_an_undeclared_image() {
        let png = ContentBytes::from(crate::appearance::tests::RGBA_PNG);
        let in_content = |root: Vec<u8>| RetainedContent {
            path: "actors/character.glb".to_owned(),
            identity: Default::default(),
            bytes: ContentBytes::from(root),
            transient: true,
            files: crate::content::ContentFiles::supplied(BTreeMap::from([
                ("textures/skin.png".to_owned(), png.clone()),
                ("textures/skin.tex".to_owned(), png.clone()),
            ])),
        };
        let sink =
            RuntimeDiagnosticsSink::new(runtime_diagnostics::RuntimeDiagnosticsConfig::default())
                .unwrap();
        let codes = || {
            sink.snapshot()
                .events
                .iter()
                .map(|event| event.code().to_owned())
                .collect::<Vec<_>>()
        };

        let packed = import_animated_glb_closure(
            &in_content(external_image_glb(CHARACTER_GLB, "../textures/./skin.png")),
            Some(&sink),
        )
        .expect("the companion is found");
        assert_eq!(
            packed
                .dependencies
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["textures/skin.png"]
        );
        assert!(codes().is_empty(), "{:?}", codes());

        import_animated_glb_closure(
            &in_content(external_image_glb(CHARACTER_GLB, "../textures/skin.tex")),
            Some(&sink),
        )
        .expect("an undeclared image is admitted");
        assert_eq!(codes(), ["CSHARP_ANIMATION_GLB_IMAGE_KIND"]);

        import_animated_glb_closure(
            &in_content(external_image_glb(CHARACTER_GLB, "../../outside.png")),
            Some(&sink),
        )
        .expect("an image above the content root is missing");
        assert_eq!(
            codes(),
            [
                "CSHARP_ANIMATION_GLB_IMAGE_KIND",
                "CSHARP_ANIMATION_GLB_MISSING_IMAGE"
            ]
        );
    }

    #[test]
    fn animated_embedded_image_is_packed_without_external_dependencies() {
        let embedded = external_image_glb(CHARACTER_GLB,
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLttAAAAABJRU5ErkJggg==");
        let packed = import_animated_glb_closure(
            &content("character.glb", ContentBytes::from(embedded.as_slice())),
            None,
        )
        .expect("embedded image is packed without companion files");
        assert!(packed.dependencies.is_empty());
        assert_ne!(packed.resource.bytes(), &embedded[..]);
        // A self-contained GLB is retained as the content's own body.
        let root = ContentBytes::from(CHARACTER_GLB);
        let unchanged =
            import_animated_glb_closure(&content("character.glb", root.clone()), None).unwrap();
        assert!(unchanged.resource.shared_bytes().same(&root));
        let resource = RenderResourceImports::default()
            .animated(content("character.glb", root.clone()), false)
            .unwrap();
        assert!(resource.shared_bytes().same(&root));
    }

    fn content(path: &str, bytes: ContentBytes) -> RetainedContent {
        RetainedContent {
            path: path.to_owned(),
            identity: crate::content::ContentIdentity::staged(&bytes),
            bytes,
            transient: false,
            files: crate::content::ContentFiles::supplied(BTreeMap::new()),
        }
    }

    fn open_file(
        imports: &mut RenderResourceImports,
        content: RetainedContent,
    ) -> Result<CsharpRenderResource, CsharpEngineServicesError> {
        imports
            .file(
                content,
                NativeTextureFilter::Nearest,
                NativeTextureWrap::Clamp,
                NativeTextureColorSpace::Srgb,
                &[],
            )
            .map(|(resource, _)| resource)
    }

    fn static_mesh_fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../fixtures/csharp-static-mesh")
                .join(name),
        )
        .unwrap()
    }

    fn import_static_mesh(
        path: &str,
        bytes: Vec<u8>,
    ) -> Result<
        (
            MeshPayloadDescriptor,
            Vec<MeshMaterialSlot>,
            CsharpRenderResource,
        ),
        String,
    > {
        RenderResourceImports::default()
            .static_mesh(content(path, crate::ContentBytes::from(bytes)))
            .map_err(|error| error.code().to_owned())
    }

    #[test]
    fn a_live_import_cache_pins_no_source_body_or_cell() {
        let mut imports = RenderResourceImports::default();
        let source = crate::ContentBytes::from(static_mesh_fixture("triangle.static-mesh.json"));
        let (_, _, resource) = imports
            .static_mesh(content("mesh.json", source.clone()))
            .unwrap();
        assert!(imports.cached("mesh.json").is_some());
        // No weak handle reaches these allocations, so each is freed with
        // its last strong owner while the cache entry stays.
        let source_body = source.shared();
        let resource_body = resource.bytes.shared();
        assert!(!Arc::ptr_eq(&source_body, &resource_body));
        assert_eq!(Arc::weak_count(&source_body), 0);
        assert_eq!(Arc::weak_count(&resource_body), 0);
        for cell in [
            Arc::strong_count(&resource.model_surface.0)
                + Arc::weak_count(&resource.model_surface.0),
            Arc::strong_count(&resource.pose_model.0) + Arc::weak_count(&resource.pose_model.0),
        ] {
            assert_eq!(cell, 1, "only the resource holds its derived cells");
        }
        drop((source, resource, source_body, resource_body));
        assert!(imports.cached("mesh.json").is_none());
        assert!(imports.static_content.contains_key("mesh.json"));
    }

    #[test]
    fn a_binary_static_mesh_admits_the_mesh_its_json_form_packs_to() {
        let json = static_mesh_fixture("triangle.static-mesh.json");
        let (json_payload, json_slots, json_resource) =
            import_static_mesh("mesh.static-mesh.json", json.clone()).unwrap();
        // The resource a JSON static mesh packs to is named as the file is,
        // not by hashing the packed bytes.
        assert_eq!(
            json_resource.identity(),
            crate::content::ContentIdentity::staged(&json).render_identity()
        );
        // Written from the documented layouts by an independent script.
        let binary = static_mesh_fixture("triangle.rstatmsh");
        let (mut payload, slots, resource) =
            import_static_mesh("mesh.rstatmsh", binary.clone()).unwrap();
        assert_eq!(resource.bytes(), json_resource.bytes());
        // The binary form's resource is named by the file's own identity.
        let file_hash = render_model::mesh_resource_identity(&binary);
        assert_eq!(
            resource.resource(),
            format!("mesh-resource/{}", render_model::content_name(&file_hash))
        );
        assert_eq!(resource.identity(), file_hash);
        payload.source = json_payload.source.clone();
        assert_eq!((payload, slots), (json_payload, json_slots));
    }

    #[test]
    fn a_binary_static_mesh_is_admitted_from_its_descriptor_and_resource_header() {
        let binary = static_mesh_fixture("triangle.rstatmsh");
        let refused = |bytes: Vec<u8>| import_static_mesh("mesh.rstatmsh", bytes).unwrap_err();
        assert_eq!(
            refused(binary[..10].to_vec()),
            "CSHARP_STATIC_MESH_CONTENT_JSON"
        );
        let mut long = binary.clone();
        long[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(refused(long), "CSHARP_STATIC_MESH_CONTENT_JSON");
        assert_eq!(
            refused(binary[..binary.len() - 4].to_vec()),
            "CSHARP_STATIC_MESH_PACK"
        );
        // An index outside the vertices is refused: index 2 becomes 16777218.
        let mut outside = binary.clone();
        *outside.last_mut().unwrap() ^= 1;
        assert_eq!(refused(outside), "CSHARP_STATIC_MESH_PACK");
        // A changed stream that stays in range is admitted, under the changed
        // file's identity: index 2 becomes 1.
        let (_, _, original) = import_static_mesh("mesh.rstatmsh", binary.clone()).unwrap();
        let mut changed = binary;
        let last_index = changed.len() - 4;
        changed[last_index] ^= 3;
        let (_, _, admitted) = import_static_mesh("mesh.rstatmsh", changed.clone()).unwrap();
        assert_ne!(admitted.resource(), original.resource());
        assert_eq!(
            admitted.bytes(),
            &changed[changed.len() - admitted.bytes().len()..]
        );
    }

    #[test]
    fn binary_static_meshes_are_named_by_their_content_not_their_descriptor_hash() {
        // A tool that left the descriptor's hash stale: same descriptor,
        // different streams.
        let first = static_mesh_fixture("triangle.rstatmsh");
        let mut second = first.clone();
        let indices = second.len() - 12;
        for (slot, index) in [0_u32, 2, 1].into_iter().enumerate() {
            second[indices + slot * 4..indices + slot * 4 + 4]
                .copy_from_slice(&index.to_le_bytes());
        }
        let mut imports = RenderResourceImports::default();
        let mut registry = RenderResourceRegistry::default();
        let mut handles = Vec::new();
        for (path, bytes, expected) in [
            ("first.rstatmsh", first, [0, 1, 2]),
            ("second.rstatmsh", second, [0, 2, 1]),
        ] {
            let (payload, _, resource) = imports
                .static_mesh(content(path, crate::ContentBytes::from(bytes)))
                .unwrap();
            let decoded =
                render_model::decode_mesh_resource_payload(&payload, resource.bytes()).unwrap();
            let MeshPayloadSource::Inline { indices, .. } = decoded.source else {
                unreachable!("decoded streams are inline");
            };
            assert_eq!(indices, expected);
            let MeshPayloadSource::Resource {
                resource: named, ..
            } = &payload.source
            else {
                unreachable!("an admitted binary mesh names its resource");
            };
            assert_eq!(named, resource.resource());
            handles.push(registry.stage(resource).unwrap());
        }
        assert_ne!(handles[0], handles[1], "each file is its own resource");
        for (handle, expected) in handles.iter().zip([[0_u32, 1, 2], [0, 2, 1]]) {
            let resource = registry.get(*handle).unwrap();
            let tail = &resource.bytes()[resource.bytes().len() - 12..];
            let drawn = tail
                .as_chunks::<4>()
                .0
                .iter()
                .map(|chunk| u32::from_le_bytes(*chunk))
                .collect::<Vec<_>>();
            assert_eq!(drawn, expected);
        }
    }

    /// A town-sized static mesh (rusty-dagger's Charing ships 6.9 MB of JSON),
    /// imported from each encoding.
    /// `cargo test --release -p csharp-engine-services --lib measure_static_mesh -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing measurement"]
    fn measure_static_mesh_encodings() {
        let quads = 25_000_u32;
        let mut positions = Vec::new();
        let mut uvs = Vec::new();
        let mut indices = Vec::new();
        for quad in 0..quads {
            // Fractional values, as imported geometry has, for a realistic JSON size.
            let (x, z) = ((quad % 160) as f32 * 1.2537, (quad / 160) as f32 * 1.2491);
            for (dx, dz) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                positions.extend([x + dx, ((quad % 7) as f32) * 0.4831 + 0.0173, z + dz]);
                uvs.extend([dx * 0.9817 + 0.0091, dz * 0.9817 + 0.0091]);
            }
            let base = quad * 4;
            indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        let vertices = positions.len() / 3;
        let normals = [0.0_f32, 1.0, 0.0].repeat(vertices);
        let attribute = |name, components| MeshAttribute {
            name,
            components,
            kind: MeshAttributeKind::F32,
        };
        let asset = StaticMeshAsset {
            asset: "mesh/charing".to_owned(),
            payload: MeshPayloadDescriptor {
                texture_space: None,
                distance_field: None,
                layout: MeshBufferLayout {
                    vertex_count: vertices as u32,
                    index_count: indices.len() as u32,
                    index_width: MeshIndexWidth::U32,
                    attributes: vec![
                        attribute(MeshAttributeName::Position, 3),
                        attribute(MeshAttributeName::Normal, 3),
                        attribute(MeshAttributeName::Uv, 2),
                    ],
                },
                groups: vec![MeshGroupDescriptor {
                    material_slot: 0,
                    start: 0,
                    count: indices.len() as u32,
                }],
                bounds: MeshBoundsDescriptor {
                    min: [0.0, 0.0, 0.0],
                    max: [202.0, 3.0, 201.0],
                },
                source: MeshPayloadSource::Inline {
                    positions: positions.into(),
                    normals: normals.into(),
                    uvs: Some(uvs.into()),
                    colors: None,
                    indices: indices.into(),
                },
                provenance: MeshProvenance::StaticAsset,
                layer_weights: None,
                layer_palette: Vec::new(),
                billboard: false,
                vertex_occlusion: false,
                morph: None,
                product_data: None,
                water_bed: None,
            },
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/charing".to_owned(),
            }],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        };
        let json = serde_json::to_vec(&asset).unwrap();
        let mut packed = pack_mesh_resources(
            std::slice::from_ref(&asset.payload),
            MAX_MESH_RESOURCE_BYTES,
        )
        .unwrap();
        let descriptor = serde_json::to_vec(&StaticMeshAsset {
            payload: packed.payloads.pop().unwrap(),
            ..asset
        })
        .unwrap();
        let mut binary = b"RSTATMSH".to_vec();
        binary.extend((descriptor.len() as u32).to_le_bytes());
        binary.extend(descriptor);
        binary.extend(packed.resources.pop().unwrap().bytes);
        for (label, bytes) in [("mesh.static-mesh.json", json), ("mesh.rstatmsh", binary)] {
            let size = bytes.len();
            let started = std::time::Instant::now();
            import_static_mesh(label, bytes).unwrap();
            println!("{label}: {size} bytes, imported in {:?}", started.elapsed());
        }
    }

    #[test]
    fn repeated_animated_opens_reuse_import_but_changed_dependency_reimports() {
        let root = ContentBytes::from(external_image_glb(CHARACTER_GLB, "texture.png"));
        let mut files = BTreeMap::from([
            ("character.glb".to_owned(), root),
            ("texture.png".to_owned(), ContentBytes::from(RGBA_PNG)),
        ]);
        let content = |files: &BTreeMap<String, ContentBytes>| RetainedContent {
            path: "character.glb".to_owned(),
            identity: Default::default(),
            bytes: files["character.glb"].clone(),
            transient: false,
            files: crate::content::ContentFiles::supplied(files.clone()),
        };
        let mut imports = RenderResourceImports::default();
        let mut registry = RenderResourceRegistry::default();
        for clip_pack in [false, true] {
            let first = registry
                .admit(imports.animated(content(&files), clip_pack).unwrap())
                .unwrap();
            let key = "character.glb";
            let bytes = imports.cached(key).unwrap().shared_bytes();
            let second = registry
                .admit(imports.animated(content(&files), clip_pack).unwrap())
                .unwrap();
            assert_eq!(first, second);
            assert!(bytes.same(&imports.cached(key).unwrap().shared_bytes()));
            assert_eq!(registry.open_counts[&first], 2);
            assert!(!registry.release_owner(first).unwrap());
            assert!(registry.get(second).is_some());
            assert!(registry.release_owner(second).unwrap());
            registry.remove(second).unwrap();
            assert!(registry.get(second).is_none());
        }
        let kept = imports.animated(content(&files), false).unwrap();
        assert!(imports
            .animated(content(&files), false)
            .unwrap()
            .shared_bytes()
            .same(&kept.shared_bytes()));
        // A new admitted dependency must not match by root path alone. Even an
        // identical replacement buffer requires fresh closure admission.
        files.insert("texture.png".to_owned(), ContentBytes::from(RGBA_PNG));
        let changed = imports.animated(content(&files), false).unwrap();
        assert!(!changed.shared_bytes().same(&kept.shared_bytes()));
        // The packed closure is Engine-made bytes, named from a counter: the
        // fresh admission gets a new name, not the digest of equal bytes.
        assert!(
            kept.resource().contains("engine-glb-closure-"),
            "{}",
            kept.resource()
        );
        assert_ne!(changed.resource(), kept.resource());
        // Without it the image draws the renderer's fallback, from a fresh
        // admission rather than either earlier one.
        files.remove("texture.png");
        let without = imports.animated(content(&files), false).unwrap();
        assert!(!without.shared_bytes().same(&changed.shared_bytes()));
        assert_ne!(without.resource(), changed.resource());
    }

    const MATERIAL: NativeMaterialHandle = NativeMaterialHandle { value: 1 };

    /// Admits through the lane without a Graphics call: material 1 is live.
    fn admit_generated(
        meshes: &mut GeneratedMeshes,
        request: &NativeMeshResourceCreateRequest,
    ) -> Result<NativeMeshResourceHandle, CsharpEngineServicesError> {
        let (payload, slots, bindings) = unsafe { generated_mesh_payload(request) }?;
        let bound = meshes.bind(
            payload,
            slots,
            bindings,
            |material| (material == MATERIAL.value).then(|| "material/runtime-1".to_owned()),
            request.deferred,
        )?;
        let handle = bound.handle;
        meshes.insert(bound);
        Ok(NativeMeshResourceHandle { value: handle })
    }

    fn triangle_positions() -> [NativeVec3; 3] {
        [
            NativeVec3::default(),
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
        ]
    }

    const TRIANGLE_NORMALS: [NativeVec3; 3] = [NativeVec3 {
        x: 0.0,
        y: 0.0,
        z: 1.0,
    }; 3];

    #[test]
    fn generated_mesh_layer_weights_travel_as_their_own_stream_beside_colours() {
        let mut meshes = GeneratedMeshes::default();
        let positions = triangle_positions();
        let normals = TRIANGLE_NORMALS;
        let weight = |x, y| csharp_engine_abi::NativeVec4 {
            x,
            y,
            z: 0.0,
            w: 0.0,
        };
        let weights = [weight(1.0, 0.0), weight(0.0, 1.0), weight(0.5, 0.5)];
        let colors = [NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        }; 3];
        let indices = [0, 1, 2];
        let palette = [2, 7, 31];
        let groups = [NativeMeshGroup {
            material_slot: 3,
            start: 0,
            count: 3,
        }];
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 3,
            material: MATERIAL,
        }];
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: std::ptr::null(),
            colors_len: 0,
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: weights.as_ptr(),
            layer_weights_len: weights.len(),
            layer_palette: palette.as_ptr(),
            layer_palette_len: palette.len(),
            billboard: false,
            deferred: false,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };
        let resource = admit_generated(&mut meshes, &request).unwrap();
        let payload = &meshes.resources[&resource.value].definition.payload;
        assert_eq!(payload.layer_palette, [2, 7, 31]);
        // Sixteen weights a vertex: the payload packs as a snapshot packs it.
        assert_eq!(payload.validate(), Ok(()));
        let rows: Vec<&[u8]> = payload
            .layer_weights
            .as_deref()
            .expect("weights")
            .chunks(render_model::LAYER_WEIGHTS_PER_VERTEX)
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][..4], [255, 0, 0, 0]);
        assert_eq!(rows[1][..4], [0, 255, 0, 0]);
        assert_eq!(rows[2][..4], [128, 128, 0, 0]);
        assert!(rows.iter().all(|row| row[4..].iter().all(|w| *w == 0)));
        // A palette names at most four layers of a material's 32, for weights.
        let five = [0, 1, 2, 3, 4];
        let beyond = [32];
        for refused in [
            NativeMeshResourceCreateRequest {
                layer_palette: five.as_ptr(),
                layer_palette_len: five.len(),
                billboard: false,
                ..request
            },
            NativeMeshResourceCreateRequest {
                layer_palette: beyond.as_ptr(),
                layer_palette_len: beyond.len(),
                billboard: false,
                ..request
            },
            NativeMeshResourceCreateRequest {
                layer_weights: std::ptr::null(),
                layer_weights_len: 0,
                ..request
            },
        ] {
            assert_eq!(
                admit_generated(&mut meshes, &refused).unwrap_err().code(),
                "CSHARP_MESH_ADMISSION"
            );
        }
        // Colours tint beside the weights.
        let both = NativeMeshResourceCreateRequest {
            colors: colors.as_ptr(),
            colors_len: colors.len(),
            ..request
        };
        let tinted = admit_generated(&mut meshes, &both).unwrap();
        let payload = &meshes.resources[&tinted.value].definition.payload;
        assert!(payload.layer_weights.is_some());
        let MeshPayloadSource::Inline { colors: stream, .. } = &payload.source else {
            panic!("generated streams are retained inline");
        };
        assert_eq!(stream.as_deref().map(<[f32]>::len), Some(12));
        assert_eq!(meshes.len(), 2);
    }

    #[test]
    fn generated_mesh_product_data_travels_beside_colours_and_into_parts() {
        let mut meshes = GeneratedMeshes::default();
        let positions = triangle_positions();
        let normals = TRIANGLE_NORMALS;
        let colors = [NativeColor {
            r: 0.5,
            g: 0.5,
            b: 0.5,
            a: 1.0,
        }; 3];
        // Any values: the Engine never reads them.
        let data = [0.0, 1.0, 2.0].map(|vertex| csharp_engine_abi::NativeVec4 {
            x: vertex,
            y: -vertex,
            z: 524288.0 + vertex,
            w: 3.5,
        });
        let indices = [0, 1, 2];
        let groups = [NativeMeshGroup {
            material_slot: 0,
            start: 0,
            count: 3,
        }];
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 0,
            material: MATERIAL,
        }];
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: colors.as_ptr(),
            colors_len: colors.len(),
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred: false,
            product_data: data.as_ptr(),
            product_data_len: data.len(),
        };
        let expected = [
            0.0, -0.0, 524288.0, 3.5, 1.0, -1.0, 524289.0, 3.5, 2.0, -2.0, 524290.0, 3.5,
        ];
        let resource = admit_generated(&mut meshes, &request).unwrap();
        let payload = &meshes.resources[&resource.value].definition.payload;
        assert_eq!(payload.product_data.as_deref(), Some(&expected[..]));
        let partition = meshes
            .partition(NativeMeshPartitionRequest {
                source: resource,
                origin: NativeVec3::default(),
                cell_size: NativeVec3 {
                    x: 10.0,
                    y: 10.0,
                    z: 10.0,
                },
                deferred: false,
            })
            .unwrap();
        let (_, part) = meshes
            .take_part(NativeMeshPartitionPartRequest {
                partition,
                index: 0,
            })
            .unwrap();
        assert_eq!(part.payload.product_data.as_deref(), Some(&expected[..]));
        // Empty or one per vertex.
        let short = NativeMeshResourceCreateRequest {
            product_data_len: 2,
            ..request
        };
        assert_eq!(
            admit_generated(&mut meshes, &short).unwrap_err().code(),
            "CSHARP_MESH_ADMISSION"
        );
    }

    #[test]
    fn generated_mesh_copies_streams_and_refuses_atomically() {
        let mut meshes = GeneratedMeshes::default();
        let mut positions = triangle_positions();
        let normals = TRIANGLE_NORMALS;
        let mut colors = [
            NativeColor {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
            NativeColor {
                r: 0.0,
                g: 1.0,
                b: 0.0,
                a: 1.0,
            },
            NativeColor {
                r: 0.0,
                g: 0.0,
                b: 1.0,
                a: 1.0,
            },
        ];
        let mut indices = [0, 1, 2];
        let groups = [NativeMeshGroup {
            material_slot: 3,
            start: 0,
            count: 3,
        }];
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 3,
            material: MATERIAL,
        }];
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: colors.as_ptr(),
            colors_len: colors.len(),
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred: false,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };
        let resource = admit_generated(&mut meshes, &request).unwrap();
        positions[1].x = 99.0;
        colors[0].r = 0.25;
        indices[1] = 99;
        assert_eq!(positions[1].x, 99.0);
        assert_eq!(colors[0].r, 0.25);
        assert_eq!(indices[1], 99);
        match &meshes.resources[&resource.value].definition.payload.source {
            MeshPayloadSource::Inline {
                positions,
                colors,
                indices,
                ..
            } => {
                assert_eq!(positions[3], 1.0);
                assert_eq!(
                    colors.as_deref(),
                    Some(&[1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0][..])
                );
                assert_eq!(indices, &[0, 1, 2]);
            }
            _ => panic!("generated streams are retained inline"),
        }
        let (collision_positions, triangles) = meshes.copy_inline(resource).unwrap();
        assert_eq!(collision_positions[1], [1.0, 0.0, 0.0]);
        assert_eq!(triangles, [[0, 1, 2]]);
        // Bad indices fail before admission, preserving the prior owner/allocator.
        assert!(admit_generated(&mut meshes, &request).is_err());
        assert_eq!(meshes.len(), 1);
        assert_eq!(meshes.next_resource, 2);
        let unrepresentable = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: usize::MAX,
            normals: normals.as_ptr(),
            normals_len: usize::MAX,
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: std::ptr::null(),
            colors_len: 0,
            indices: indices.as_ptr(),
            indices_len: 3,
            groups: groups.as_ptr(),
            groups_len: 1,
            bindings: bindings.as_ptr(),
            bindings_len: 1,
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred: false,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };
        assert_eq!(
            admit_generated(&mut meshes, &unrepresentable)
                .expect_err("mesh count must fit its layout representation")
                .code(),
            "CSHARP_MESH_ADMISSION"
        );
        // A valid mesh above the former 64 MiB copied-stream cap is admitted.
        // It has no byte-budget preflight or throwaway JSON-size encoding.
        let mut large_positions = vec![NativeVec3::default(); 2_900_000];
        large_positions[1].x = 1.0;
        large_positions[2].y = 1.0;
        let large_normals = vec![TRIANGLE_NORMALS[0]; 2_900_000];
        let large_indices = [0u32, 1, 2];
        let large_request = NativeMeshResourceCreateRequest {
            positions: large_positions.as_ptr(),
            positions_len: large_positions.len(),
            normals: large_normals.as_ptr(),
            normals_len: large_normals.len(),
            indices: large_indices.as_ptr(),
            indices_len: large_indices.len(),
            ..unrepresentable
        };
        assert!(
            std::mem::size_of_val(large_positions.as_slice())
                + std::mem::size_of_val(large_normals.as_slice())
                > 64 * 1024 * 1024
        );
        let large_resource = admit_generated(&mut meshes, &large_request).unwrap();
        meshes.remove(large_resource.value);
        assert_eq!(
            meshes.copy_inline(large_resource).unwrap_err().code(),
            "CSHARP_COLLISION_MESH_STALE"
        );
    }

    #[test]
    fn generated_mesh_accepts_more_than_256_groups_and_bindings() {
        const GROUP_COUNT: usize = 300;

        let mut meshes = GeneratedMeshes::default();
        let positions = triangle_positions();
        let normals = TRIANGLE_NORMALS;
        let indices = (0..GROUP_COUNT)
            .flat_map(|_| [0, 1, 2])
            .collect::<Vec<u32>>();
        let groups = (0..GROUP_COUNT)
            .map(|group_index| NativeMeshGroup {
                material_slot: group_index as u32,
                start: (group_index * 3) as u32,
                count: 3,
            })
            .collect::<Vec<_>>();
        let bindings = (0..GROUP_COUNT)
            .map(|group_index| NativeMeshMaterialBinding {
                material_slot: group_index as u32,
                material: MATERIAL,
            })
            .collect::<Vec<_>>();
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: std::ptr::null(),
            colors_len: 0,
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred: false,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };

        let resource = admit_generated(&mut meshes, &request).unwrap();
        assert_eq!(resource.value, 1);
        let definition = &meshes.resources[&resource.value].definition;
        assert_eq!(definition.payload.groups.len(), GROUP_COUNT);
        assert_eq!(definition.material_slots.len(), GROUP_COUNT);

        let malformed = NativeMeshResourceCreateRequest {
            bindings_len: bindings.len() - 1,
            ..request
        };
        assert_eq!(
            admit_generated(&mut meshes, &malformed)
                .expect_err("missing material coverage must fail atomically")
                .code(),
            "CSHARP_MESH_ADMISSION"
        );
        assert_eq!(meshes.len(), 1);
    }
}
