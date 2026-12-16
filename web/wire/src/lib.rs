//! What crosses between the product module and the renderer module in a
//! browser, where the desktop host hands the renderer a value in memory.
//!
//! One way go a committed call's renderer changes and the state they bring
//! the scene to; the other way goes what the renderer observed. The types
//! the changes are made of are the render crates' own. Resource bytes do not
//! travel here: the renderer reads each by identity when it applies a call.

use render_host_contracts::{PresentationLead, RendererViewComposition, RendererViewportAnchors};
use render_model::{RenderFrameDiff, RendererSettingsDescriptor};
use render_presentation::PresentationFrameDiff;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// What a renderer starts from: the product manifest's renderer settings
/// and default light rigs.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Options {
    pub settings: RendererSettingsDescriptor,
    pub default_world_lights: bool,
    pub default_viewmodel_lights: bool,
}

/// What the product module tells the renderer, in order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
    /// A committed call's renderer changes.
    Call(Call),
    /// The committed world, complete, for a renderer that starts over.
    Rebaseline(Call),
    /// A lifecycle or time change that no product call published.
    Simulation { held: bool, step: u64 },
    /// Where the product UI's anchored views draw, as the page last
    /// reported its layout.
    ViewportAnchors(RendererViewportAnchors),
}

/// A committed call as the renderer takes it (`render_wgpu::CommittedCall`),
/// with the number its resources are held under until the renderer has
/// applied it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    pub resources: u32,
    pub changes: Vec<Change>,
    pub entities: Vec<(u64, [f32; 3])>,
    pub state: State,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Change {
    Frame(RenderFrameDiff),
    Presentation(PresentationFrameDiff),
    ViewComposition(RendererViewComposition),
}

/// `render_wgpu::SceneState`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct State {
    pub elapsed_seconds: f64,
    pub world_revision: u64,
    pub step: u64,
    pub held: bool,
    pub lead: Option<Lead>,
    pub preparation_batch: u64,
}

/// `render_host_contracts::PresentationLead`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Lead {
    pub owed_seconds: f64,
    pub rate: f64,
    pub step_seconds: f64,
    pub observed_ns: u64,
}

impl From<PresentationLead> for Lead {
    fn from(lead: PresentationLead) -> Self {
        let PresentationLead {
            owed_seconds,
            rate,
            step_seconds,
            observed_ns,
        } = lead;
        Self {
            owed_seconds,
            rate,
            step_seconds,
            observed_ns,
        }
    }
}

impl From<Lead> for PresentationLead {
    fn from(lead: Lead) -> Self {
        Self {
            owed_seconds: lead.owed_seconds,
            rate: lead.rate,
            step_seconds: lead.step_seconds,
            observed_ns: lead.observed_ns,
        }
    }
}

/// What the renderer observed since its last report. A part that has not
/// changed is absent.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub settings: Option<Settings>,
    pub preparation: Option<Preparation>,
    pub mesh_inspections: Vec<MeshInspection>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.settings.is_none() && self.preparation.is_none() && self.mesh_inspections.is_empty()
    }
}

/// `render_wgpu::RendererSettingsReadout`, as far as a product reads it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub requested: RendererSettingsDescriptor,
    pub effective: RendererSettingsDescriptor,
    pub ambient_occlusion: Option<Refusal>,
    pub antialiasing: Option<Refusal>,
    pub vsync: Option<Refusal>,
    pub clustered_lighting: Option<Refusal>,
    pub gpu_culling: Option<Refusal>,
    pub occlusion_culling: Option<Refusal>,
    pub volumetric_fog: Option<Refusal>,
    pub volumetric_clouds: Option<Refusal>,
    pub screen_reflections: Option<Refusal>,
    pub ray_traced_shadows: Option<Refusal>,
    pub global_illumination: Option<Refusal>,
}

/// `render_wgpu::SettingRefusal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    NoComputeShaders,
    NoIndirectDraws,
    UnsupportedSampleCount,
    VsyncOnly,
    SoftwareAdapter,
    TooFewTextureBindings,
    NotBuilt,
    UnsupportedAdapter,
    InitializationFailed,
    NoRayQueries,
    NeedsDlss,
}

/// `render_wgpu::PreparationReadout`, as far as the Engine reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preparation {
    pub completed_batch: u64,
    pub pending: u32,
    pub failed: u64,
}

/// `render_wgpu::AnimationFact::MeshInspection`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MeshInspection {
    pub object_id: u64,
    pub generation: u64,
    pub request: u32,
    pub bounds: Option<([f32; 3], [f32; 3])>,
}

/// A value as the bytes one module hands the other: CBOR, which carries
/// every float bit for bit. One that is not finite stops a JSON call whole.
pub fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    // Writing to a `Vec` does not fail, and these types always encode.
    let _ = ciborium::into_writer(value, &mut bytes);
    bytes
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    ciborium::from_reader(bytes).map_err(|error| error.to_string())
}
