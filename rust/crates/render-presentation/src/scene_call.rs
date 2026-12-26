//! What a committed product call hands a renderer.
//!
//! One type, wherever the renderer is: the desktop's takes it as a value, a
//! browser page's as bytes between two modules, and a scene snapshot keeps
//! the committed world as one. The call's resource bytes go beside it, as
//! each of those holds them.

use std::collections::HashMap;

use render_host_contracts::{PresentationLead, RendererViewComposition};
use render_model::RenderFrameDiff;
use serde::{Deserialize, Serialize};

use crate::PresentationFrameDiff;

/// A committed product call's renderer changes, complete when handed over:
/// the renderer applies them later, on whichever thread takes them next, and
/// reads nothing back from the runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneCall {
    /// The changes, in call order.
    pub changes: Vec<SceneChange>,
    /// Where the entities a label or emitter follows were when the call
    /// ended: those of [`PresentationFrameDiff::followed_entities`] and of
    /// what the scene retains.
    pub entities: HashMap<u64, [f32; 3]>,
    /// What the call brought the Engine to.
    pub state: SceneState,
}

/// One renderer change a committed product call made.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SceneChange {
    Frame(RenderFrameDiff),
    Presentation(PresentationFrameDiff),
    ViewComposition(RendererViewComposition),
}

/// The Engine state a call's changes bring the scene to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneState {
    /// Engine presentation time the call reached.
    pub elapsed_seconds: f64,
    /// Retained world revision the changes reach.
    pub world_revision: u64,
    /// Simulation step the scene shows.
    pub step: u64,
    /// Paused, or inspection time held.
    pub held: bool,
    /// How presentation time runs on past `elapsed_seconds` until the next
    /// call, while the world runs; `None` holds it there.
    pub lead: Option<PresentationLead>,
    /// The batch the call's deferred textures and meshes belong to
    /// (`Renderer::set_preparation_batch`).
    pub preparation_batch: u64,
    /// The product call's number. The page's facts carry it too, so a page
    /// can tell when a picture of theirs is on screen.
    #[serde(default)]
    pub update: u64,
}
