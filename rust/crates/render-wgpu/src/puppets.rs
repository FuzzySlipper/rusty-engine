//! Puppet textures (`render-puppet`, a trial feature): a texture whose
//! descriptor names a Catchlight puppet in a pose is drawn here, on this
//! renderer's device, into a texture the sprites sample like any other. It
//! is drawn in `prepare` after its descriptor changed, and not otherwise;
//! Catchlight never draws into a view's passes.

use std::collections::HashMap;
use std::sync::Arc;

use render_model::{PuppetTextureSource, TextureDescriptor, TextureFilter};
use render_puppet::{PuppetDrawer, PuppetModel, PuppetSurface};

use crate::tables::GpuTexture;
use crate::timing::{GpuPassTiming, PassTimer};
use crate::ResourceSource;

/// What the puppets cost in the last frame that drew one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PuppetReadout {
    /// The puppet textures this renderer holds: id, width and height.
    pub textures: Vec<(String, u32, u32)>,
    /// Their texels together.
    pub texels: u64,
    /// The puppets the last frame drew (those whose pose changed), and the
    /// CPU time recording and submitting them took.
    pub drawn: u32,
    pub draw_ms: f64,
    /// Why a puppet the last frame drew failed, by texture id.
    pub failed: Vec<(String, String)>,
}

const PASS: &str = "puppets";

/// Submits an empty pass over `view` with the timer's begin stamp (`end`
/// false) or its end stamp, resolved after it: the bracket around the
/// puppet draws.
fn stamp(gpu: &crate::Gpu, view: &wgpu::TextureView, timer: &mut PassTimer, end: bool) {
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(PASS) });
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(PASS),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: timer.render_writes_between(!end, end),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    if end {
        timer.resolve(&mut encoder);
    }
    gpu.queue.submit([encoder.finish()]);
    if end {
        timer.submitted();
    }
}

#[derive(Default)]
pub(crate) struct Puppets {
    drawer: Option<PuppetDrawer>,
    /// By the identity of their `.clm` resource.
    models: HashMap<String, Arc<PuppetModel>>,
    /// By texture id.
    shown: HashMap<String, Shown>,
    readout: PuppetReadout,
    /// The `puppets` pass: the GPU time of a frame's puppet draws, between
    /// a stamp before the first and one after the last (Catchlight records
    /// its own passes).
    timer: Option<PassTimer>,
}

struct Shown {
    model: Arc<PuppetModel>,
    source: PuppetTextureSource,
    size: (u32, u32),
    surface: PuppetSurface,
    dirty: bool,
}

impl Puppets {
    /// Takes in a puppet texture's descriptor. Returns the texture to install
    /// when it is new or its model or size changed; a new pose of a shown
    /// texture redraws in place.
    pub(crate) fn define(
        &mut self,
        gpu: &crate::Gpu,
        texture: &TextureDescriptor,
        source: &PuppetTextureSource,
        resources: &dyn ResourceSource,
    ) -> Result<Option<GpuTexture>, String> {
        let size = (texture.width.max(1), texture.height.max(1));
        if let Some(shown) = self.shown.get_mut(&texture.id) {
            if shown.source.resource == source.resource && shown.size == size {
                shown.source = source.clone();
                shown.dirty = true;
                return Ok(None);
            }
        }
        let model = match self.models.get(&source.resource) {
            Some(model) => Arc::clone(model),
            None => {
                let bytes = resources.bytes(&source.resource).ok_or_else(|| {
                    format!("puppet resource {} is not available", source.resource)
                })?;
                let model = Arc::new(
                    PuppetModel::open(&bytes)
                        .map_err(|error| format!("{}: {error}", texture.id))?,
                );
                self.models
                    .insert(source.resource.clone(), Arc::clone(&model));
                model
            }
        };
        if self.drawer.is_none() {
            self.timer = PassTimer::new(gpu, PASS);
        }
        let drawer = self
            .drawer
            .get_or_insert_with(|| PuppetDrawer::new(&gpu.device, &gpu.queue));
        let surface = drawer
            .surface(&model, size.0, size.1)
            .map_err(|error| format!("{}: {error}", texture.id))?;
        let filter = if texture.filter == TextureFilter::Nearest {
            wgpu::FilterMode::Nearest
        } else {
            wgpu::FilterMode::Linear
        };
        let installed = GpuTexture {
            view: surface.view().clone(),
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(texture.id.as_str()),
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            }),
            size,
            repeat: false,
            mipped: None,
        };
        self.shown.insert(
            texture.id.clone(),
            Shown {
                model,
                source: source.clone(),
                size,
                surface,
                dirty: true,
            },
        );
        self.count();
        Ok(Some(installed))
    }

    /// A released texture, puppet or not.
    pub(crate) fn release(&mut self, id: &str) {
        if self.shown.remove(id).is_none() {
            return;
        }
        let shown = &self.shown;
        self.models
            .retain(|resource, _| shown.values().any(|s| s.source.resource == *resource));
        self.count();
    }

    fn count(&mut self) {
        let mut textures: Vec<_> = self
            .shown
            .iter()
            .map(|(id, shown)| (id.clone(), shown.size.0, shown.size.1))
            .collect();
        textures.sort();
        self.readout.textures = textures;
        self.readout.texels = self
            .shown
            .values()
            .map(|shown| u64::from(shown.size.0) * u64::from(shown.size.1))
            .sum();
    }

    /// Draws every puppet whose pose changed since it was last drawn.
    pub(crate) fn draw(&mut self, gpu: &crate::Gpu) {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        let mut failed = Vec::new();
        let Some(drawer) = &self.drawer else {
            return;
        };
        let first = self
            .shown
            .values()
            .find(|shown| shown.dirty)
            .map(|shown| shown.surface.view().clone());
        // Every changed puppet is recorded first and the queue then takes
        // them back to back between the timer's stamps, so the pass's time
        // is their GPU work rather than the recording between submits.
        let mut recorded = Vec::new();
        for (id, shown) in &mut self.shown {
            if !std::mem::take(&mut shown.dirty) {
                continue;
            }
            match drawer.record(
                &mut shown.surface,
                &shown.model,
                &shown.source.values,
                shown.source.frame,
                shown.source.mirror,
            ) {
                Ok(draw) => recorded.push(draw),
                Err(error) => failed.push((id.clone(), error.to_string())),
            }
        }
        if let (Some(view), Some(timer)) = (&first, &mut self.timer) {
            stamp(gpu, view, timer, false);
        }
        let drawn = recorded.len() as u32;
        let seconds: f64 = recorded
            .into_iter()
            .map(|draw| draw.submit().cpu_seconds)
            .sum();
        if let (Some(view), Some(timer)) = (&first, &mut self.timer) {
            stamp(gpu, view, timer, true);
        }
        self.readout.drawn = drawn;
        self.readout.draw_ms = seconds * 1e3;
        self.readout.failed = failed;
    }

    /// The `puppets` pass's GPU time (`gpu.passes`).
    pub(crate) fn timing(&self) -> GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }

    pub(crate) fn readout(&self) -> PuppetReadout {
        self.readout.clone()
    }
}
