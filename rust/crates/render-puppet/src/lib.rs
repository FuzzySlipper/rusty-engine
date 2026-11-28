//! Catchlight `.clm` puppets for the Engine: a trial feature (#11213).
//!
//! This crate alone depends on Catchlight. It has two halves:
//!
//! - [`PuppetModel`] and [`PuppetPlayer`] run on the CPU where the services
//!   settle a call: a model's bounds, clips and params, and a player that
//!   plays one clip looped or once over the product's own param values and
//!   yields the posed value of every param, in the model's order.
//! - [`PuppetDrawer`] runs in a realizer, on that realizer's own device: it
//!   draws a model posed at a param vector into a [`PuppetSurface`], an
//!   RGBA texture the realizer samples as an ordinary sprite.
//!
//! A pose is a pure function of the param vector: motion responses are off,
//! so every realizer given the same vector draws the same picture, and a
//! rebuilt one draws it at once.

mod draw;
mod player;

use std::sync::Arc;

use catchlight_core::{load_model, Model, ModelFormat, ModelNodeKind, ParamId, Puppet};
use catchlight_extension_animations::{Animations, Clip};

pub use draw::{PuppetDrawStats, PuppetDrawer, PuppetRecorded, PuppetSurface};
pub use player::{PuppetLoopMode, PuppetPlaybackState, PuppetPlayer};

/// The texture format a puppet surface holds: straight alpha, sRGB-encoded.
pub const PUPPET_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PuppetError(pub String);

impl std::fmt::Display for PuppetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PuppetError {}

fn error(detail: impl std::fmt::Display) -> PuppetError {
    PuppetError(detail.to_string())
}

/// A loaded `.clm` model with what a product reads of it.
#[derive(Debug)]
pub struct PuppetModel {
    model: Model,
    clips: Arc<[Clip]>,
    params: Vec<ParamId>,
    param_names: Vec<String>,
    defaults: Vec<f32>,
    bounds: [f32; 4],
}

impl PuppetModel {
    /// Reads a `.clm` container and frames it: the bounds are the union of
    /// its drawn parts over the rest pose and every frame of every clip, so
    /// one frame holds whichever clip plays.
    pub fn load(bytes: &[u8]) -> Result<Self, PuppetError> {
        let mut loaded = Self::open(bytes)?;
        loaded.bounds = loaded.frame()?;
        Ok(loaded)
    }

    /// Reads a `.clm` container without framing it, for a realizer that
    /// draws frames the services chose; [`Self::bounds`] is zero.
    pub fn open(bytes: &[u8]) -> Result<Self, PuppetError> {
        let model = load_model(bytes, ModelFormat::Clm).map_err(error)?;
        let clips: Arc<[Clip]> = match model.extension::<Animations>() {
            Ok(animations) => animations.clips().collect(),
            Err(catchlight_core::extension::ExtensionError::Missing) => Arc::from([]),
            Err(other) => return Err(error(format_args!("catchlight.animations: {other}"))),
        };
        let params: Vec<ParamId> = model.param_ids().to_vec();
        let mut param_names = Vec::with_capacity(params.len());
        let mut defaults = Vec::with_capacity(params.len());
        for id in &params {
            let param = model
                .param(id)
                .ok_or_else(|| error(format_args!("param {id} is not in the model")))?;
            param_names.push(param.name.as_str().to_owned());
            defaults.push(param.default);
        }
        Ok(Self {
            model,
            clips,
            params,
            param_names,
            defaults,
            bounds: [0.0; 4],
        })
    }

    /// `[x0, y0, width, height]` in model units, y up.
    #[must_use]
    pub const fn bounds(&self) -> [f32; 4] {
        self.bounds
    }

    pub fn clip_names(&self) -> impl Iterator<Item = &str> {
        self.clips.iter().map(|clip| clip.name.as_str())
    }

    #[must_use]
    pub fn param_names(&self) -> &[String] {
        &self.param_names
    }

    /// Each param's default, in the model's order.
    #[must_use]
    pub fn defaults(&self) -> &[f32] {
        &self.defaults
    }

    /// The index of the param named `name` in the model's order.
    #[must_use]
    pub fn param_index(&self, name: &str) -> Option<usize> {
        self.param_names.iter().position(|n| n == name)
    }

    pub(crate) const fn model(&self) -> &Model {
        &self.model
    }

    /// A puppet posed at `values` (one per param, in order).
    pub(crate) fn pose(&self, puppet: &mut Puppet, values: &[f32]) {
        for (id, value) in self.params.iter().zip(values) {
            puppet.set_param_value(id, *value);
        }
        puppet.tick(&self.model, 0.0);
    }

    fn frame(&self) -> Result<[f32; 4], PuppetError> {
        let mut bounds = Bounds::default();
        let mut puppet = Puppet::new(&self.model);
        self.pose(&mut puppet, &self.defaults);
        bounds.add(&self.model, &puppet)?;
        for clip in self.clips.iter() {
            let mut player = PuppetPlayer::new(self);
            if !player.play(self, &clip.name, PuppetLoopMode::Once, 1.0) {
                continue;
            }
            let frames = clip.length.max(1);
            let mut values = Vec::new();
            for frame in 0..frames {
                let dt = if frame == 0 { 0.0 } else { clip.timestep };
                player.advance(self, f64::from(dt));
                values.clear();
                values.extend_from_slice(player.values());
                self.pose(&mut puppet, &values);
                bounds.add(&self.model, &puppet)?;
            }
        }
        bounds
            .rect()
            .ok_or_else(|| error("the puppet draws no part with a finite vertex"))
    }
}

#[derive(Default)]
struct Bounds {
    min: Option<glam::Vec2>,
    max: glam::Vec2,
}

impl Bounds {
    fn add(&mut self, model: &Model, puppet: &Puppet) -> Result<(), PuppetError> {
        let geometry = catchlight_core::geometry::EvaluatedGeometry::new(model, puppet)
            .map_err(|e| error(format_args!("evaluating the pose: {e}")))?;
        for id in model.nodes_in_order() {
            let Some(node) = model.node(&id) else {
                continue;
            };
            if !matches!(node.kind, ModelNodeKind::Part(_)) {
                continue;
            }
            let Ok(mesh) = geometry.mesh(&id) else {
                continue;
            };
            for vertex in mesh.vertices() {
                let at = vertex.world.truncate();
                if !at.is_finite() {
                    return Err(error(format_args!("part {id} has a non-finite vertex")));
                }
                match &mut self.min {
                    Some(min) => {
                        *min = min.min(at);
                        self.max = self.max.max(at);
                    }
                    None => {
                        self.min = Some(at);
                        self.max = at;
                    }
                }
            }
        }
        Ok(())
    }

    fn rect(&self) -> Option<[f32; 4]> {
        let min = self.min?;
        let size = (self.max - min).max(glam::Vec2::splat(f32::EPSILON));
        Some([min.x, min.y, size.x, size.y])
    }
}
