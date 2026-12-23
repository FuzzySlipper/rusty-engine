//! The faces a view sees of its voxel volumes, kept before they are lit
//! (`rusty::volume` `kept_face`).
//!
//! A volume's fragment walks its cells to what its pixel's ray meets, one ray
//! a pixel, so on a multisampled target the edges between cells would stay
//! stepped; and a volume that can be seen through is drawn twice, its opaque
//! faces and its blended ones. A view therefore draws such volumes
//! (`pipelines::reads_faces`) first into a single-sample target of its own
//! size, which keeps the opaque face each pixel's ray meets, or none, and
//! whether it went through a blended one before.
//!
//! The world pass then walks no volume where a pixel's four neighbours see
//! the surface it does: it lights the face that was kept. Where they do not,
//! it follows a ray through each of the pixel's samples, lights each surface
//! they meet once, and covers the samples that met one. The blended faces are
//! walked to only where there are some, by a ray for each sample along their
//! outline. The volumes keep their faces among themselves alone: a mesh in
//! front of one is tested in the world pass.

use crate::frame::PixelRect;
use crate::target::{extent, DEPTH_FORMAT};
use crate::timing::{untimed, GpuPassTiming, PassTimer};
use crate::Gpu;

/// `volume_world.wgsl` `FaceOut`: two words.
pub(crate) const FACES_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
/// The kept faces beside the occlusion's entries, past those of a reflecting
/// material's scene (`water::reflect_layout_descriptor`).
const FACES_BINDING: u32 = 6;
const PASS: &str = "volume-faces";

struct Target {
    size: (u32, u32),
    faces: wgpu::TextureView,
    depth: wgpu::TextureView,
}

/// Group 2 of the world pipelines that read kept faces (VOLUME_FACES): the
/// view's ambient occlusion, then the faces.
pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let [map, sampler, params] = crate::ambient_occlusion::APPLY_ENTRIES;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu volume faces"),
        entries: &[map, sampler, params, FACES],
    })
}

/// Group 2 of the pipelines that draw a volume's blended faces over the
/// opaque world: its depth, as a water material binds it, then the faces.
pub(crate) fn blended_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let [depth, ..] = *crate::water::layout_descriptor().entries else {
        unreachable!("water binds the scene's depth first");
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu blended cells"),
        entries: &[depth, FACES],
    })
}

/// Group 2 of the pipelines that draw the faces that reflect the scene: as a
/// reflecting material binds it, then the faces.
pub(crate) fn reflecting_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let scene = crate::water::reflect_layout_descriptor().entries;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu volume reflecting"),
        entries: &[scene, &[FACES]].concat(),
    })
}

const FACES: wgpu::BindGroupLayoutEntry = wgpu::BindGroupLayoutEntry {
    binding: FACES_BINDING,
    visibility: wgpu::ShaderStages::FRAGMENT,
    ty: wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Uint,
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    },
    count: None,
};

pub(crate) struct VolumeFaces {
    /// Of the last view that kept faces: views of one size share it, each
    /// done with it before the next begins.
    target: Option<Target>,
    timer: Option<PassTimer>,
}

impl VolumeFaces {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            target: None,
            timer: PassTimer::new(gpu, PASS),
        }
    }

    /// Ready the faces of a view into a target of `size`.
    pub fn prepare(&mut self, gpu: &Gpu, size: (u32, u32)) {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        if self.target.as_ref().is_some_and(|held| held.size == size) {
            return;
        }
        let view = |label, format, usage| {
            let descriptor = wgpu::TextureDescriptor {
                label: Some(label),
                size: extent(size.0, size.1),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
            };
            (gpu.device.create_texture(&descriptor)).create_view(&Default::default())
        };
        let read = wgpu::TextureUsages::TEXTURE_BINDING;
        self.target = Some(Target {
            size,
            faces: view("render-wgpu volume faces", FACES_FORMAT, read),
            depth: view(
                "render-wgpu volume faces depth",
                DEPTH_FORMAT,
                wgpu::TextureUsages::empty(),
            ),
        });
    }

    /// Keep the faces a view over `region` sees: `draw` encodes its volumes
    /// (`pipelines::Drawn::Faces`).
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        region: PixelRect,
        draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) {
        let target = self.target.as_ref().expect("prepared for this view");
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu volume faces"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.faces,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations {
                    load: crate::depth::CLEAR,
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: self.timer.as_ref().and_then(PassTimer::render_writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        region.set_on(&mut pass);
        draw(&mut pass);
    }

    /// After [`Self::encode`].
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
    }

    /// Group 2 of the world pass's volumes: `occlusion`'s entries and the
    /// faces kept for the view.
    pub fn bind_group(
        &self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        occlusion: [wgpu::BindGroupEntry<'_>; 3],
    ) -> wgpu::BindGroup {
        let [map, sampler, params] = occlusion;
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu volume faces"),
            layout,
            entries: &[map, sampler, params, self.entry()],
        })
    }

    /// Group 2 of the blended faces over them (`blended_layout`): `depth` is
    /// the opaque scene's.
    pub fn blended_bind_group(
        &self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let depth = wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(depth),
        };
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu blended cells"),
            layout,
            entries: &[depth, self.entry()],
        })
    }

    /// The kept faces as every layout here binds them.
    pub fn entry(&self) -> wgpu::BindGroupEntry<'_> {
        let target = self.target.as_ref().expect("prepared for this view");
        wgpu::BindGroupEntry {
            binding: FACES_BINDING,
            resource: wgpu::BindingResource::TextureView(&target.faces),
        }
    }

    /// After the encoder of a view that kept faces was submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }

    pub fn timing(&self) -> GpuPassTiming {
        (self.timer.as_ref()).map_or_else(|| untimed(PASS), PassTimer::readout)
    }
}
