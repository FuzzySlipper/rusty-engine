//! The water surfaces' view of the scene (`Features::WATER`): the opaque
//! pass's depth copied into a single-sample depth texture before the blend
//! pass, bound as group 2 of the water pipelines (`Layouts::water`, in place
//! of the view's occlusion, which blended parts never read), so a water
//! material reads what lies behind its surface
//! (`world.wgsl` `water_surface`). A view copies only when a water material
//! is among its blended parts; other views draw as before.
//!
//! The copy can take the opaque pass's colour too (`SCENE_COLOR`): a view
//! copies it when one of its water materials reads the scene
//! (`Features::WATER_SCENE`: absorption, refraction) or it reflects in its
//! water (`RendererSettingsDescriptor::screen_reflections`). Otherwise group 2 binds a
//! 1×1 stand-in that nothing reads.
//!
//! The same copy serves opaque materials that reflect the scene
//! (`Features::SCREEN_REFLECTION`, `rusty::scene_reflection`): a view with
//! them copies its opaque pass's depth and colour before they draw, and they
//! draw in a second opaque pass that binds the copy after the view's
//! occlusion in group 2 (`reflect_layout_descriptor`), so a reflecting
//! surface never finds itself in the copy.

use std::collections::HashMap;

use render_shaders::{Entry, Features};

use crate::finish::HDR_FORMAT;
use crate::gpu::Gpu;
use crate::pipelines::standard;
use crate::shaders::Shaders;
use crate::target::{TargetView, DEPTH_FORMAT};
use crate::timing::{GpuPassTiming, PassTimer};

/// The copy's pass in the GPU readout.
const PASS: &str = "water-copy";
/// The sampled textures a reflecting opaque material binds: a world pass's
/// with decals and the sun-tint atlas (`gpu::TINTED_SHADOW_SAMPLED_TEXTURES`),
/// then the depth and colour copies.
pub(crate) const REFLECT_SAMPLED_TEXTURES: u32 = crate::decals::WORLD_SAMPLED_TEXTURES + 1 + 2;

/// The most copies a view takes: for its reflecting opaque materials, its sea
/// and its inland waters.
const COPIES: usize = 3;

/// A view's first, second or third copy, timed: their sum in a frame is the
/// pass's.
struct CopyTimer {
    timer: PassTimer,
    /// Whether it last took the colour too: its cost changes with that.
    colored: bool,
    /// It was timed and waits for its submit.
    timed: bool,
}

/// The copy, its bind groups for the water pipelines and the copy pipelines
/// per sample count of the source and whether they copy the colour.
pub(crate) struct WaterScene {
    shader: wgpu::ShaderModule,
    /// Group 2 of the water pipelines: the depth copy, the colour copy and
    /// its sampler.
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Group 2's colour where a view copies none.
    stand_in: wgpu::TextureView,
    /// Per source sample count and colour: the source's layout and the copy
    /// pipeline.
    copies: HashMap<(u32, bool), (wgpu::BindGroupLayout, wgpu::RenderPipeline)>,
    /// The copy for the last target size, and its bind groups.
    copy: Option<Copy>,
    /// Whether the last capture took the colour.
    colored: bool,
    timers: Vec<CopyTimer>,
    /// The copies this view took.
    taken: usize,
    /// Whether this view's copies are timed: every timer's last frame came
    /// back, so a frame has the time of all or none.
    timing: bool,
}

struct Copy {
    size: (u32, u32),
    depth: wgpu::TextureView,
    /// Made the first time a view copies the colour at this size.
    color: Option<wgpu::TextureView>,
    /// The depth copy with the stand-in colour.
    plain: wgpu::BindGroup,
    /// The depth and colour copies.
    scene: Option<wgpu::BindGroup>,
}

impl WaterScene {
    pub fn new(gpu: &Gpu, shaders: &mut Shaders) -> Self {
        let device = &gpu.device;
        let shader = standard(shaders.module(device, Entry::WaterDepth, Features::default()));
        let stand_in = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("render-wgpu water scene stand-in"),
                size: crate::target::extent(1, 1),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            shader,
            // The same layout `Layouts` gives the water pipelines' group 2.
            layout: device.create_bind_group_layout(&layout_descriptor()),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu water scene"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            stand_in,
            copies: HashMap::new(),
            copy: None,
            colored: false,
            timers: (0..COPIES)
                .filter_map(|_| PassTimer::new(gpu, PASS))
                .map(|timer| CopyTimer {
                    timer,
                    colored: false,
                    timed: false,
                })
                .collect(),
            taken: 0,
            timing: false,
        }
    }

    /// Whether a blended draw list holds what reads the scene's depth, and
    /// whether one of them reads its colour.
    pub fn wanted(features: impl Iterator<Item = Features>) -> (bool, bool) {
        features.fold((false, false), |(water, scene), features| {
            (
                water || features.reads_scene_depth(),
                scene
                    || features.contains(Features::WATER_SCENE)
                    || features.contains(Features::GLASS_REFRACTION),
            )
        })
    }

    /// Before the frame's views: take the last timed copy's time.
    pub fn begin_frame(&mut self, gpu: &Gpu) {
        for copy in &mut self.timers {
            copy.timer.collect(gpu);
        }
    }

    /// Copy `target`'s depth (the opaque pass done) for the water surfaces
    /// the blend pass draws next, and with `color` the opaque colour too
    /// (single-sample or multisampled, as the target), where the device
    /// binds it.
    pub fn capture(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &TargetView<'_>,
        color: Option<&wgpu::TextureView>,
    ) {
        let size = (target.width, target.height);
        if self.copy.as_ref().is_none_or(|copy| copy.size != size) {
            let depth = gpu
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("render-wgpu water depth"),
                    size: crate::target::extent(size.0, size.1),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: DEPTH_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default());
            let plain = self.make_bind_group(gpu, &depth, &self.stand_in);
            self.copy = Some(Copy {
                size,
                depth,
                color: None,
                plain,
                scene: None,
            });
        }
        if color.is_some() && self.copy.as_ref().is_some_and(|copy| copy.color.is_none()) {
            let view = gpu
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("render-wgpu water scene colour"),
                    size: crate::target::extent(size.0, size.1),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: HDR_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default());
            let copy = self.copy.as_ref().expect("made above");
            let scene = self.make_bind_group(gpu, &copy.depth, &view);
            let copy = self.copy.as_mut().expect("made above");
            copy.color = Some(view);
            copy.scene = Some(scene);
        }
        let samples = target.samples;
        let colored = color.is_some();
        let shader = &self.shader;
        let (source_layout, pipeline) = self
            .copies
            .entry((samples, colored))
            .or_insert_with(|| copy_pipeline(&gpu.device, shader, samples, colored));
        let multisampled = u32::from(samples > 1);
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: multisampled,
            resource: wgpu::BindingResource::TextureView(target.depth),
        }];
        if let Some(color) = color {
            entries.push(wgpu::BindGroupEntry {
                binding: 2 + multisampled,
                resource: wgpu::BindingResource::TextureView(color),
            });
        }
        let source = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu water scene source"),
            layout: source_layout,
            entries: &entries,
        });
        let copy = self.copy.as_ref().expect("made above");
        let color_attachment =
            copy.color
                .as_ref()
                .filter(|_| colored)
                .map(|view| wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                });
        if self.taken == 0 {
            self.timing = self.timers.iter().all(|copy| copy.timer.armed());
        }
        if (self.timers.get(self.taken)).is_some_and(|copy| copy.colored != colored) {
            for copy in &mut self.timers {
                copy.timer.restart();
            }
            self.timers[self.taken].colored = colored;
        }
        let timer = self.timers.get_mut(self.taken).filter(|_| self.timing);
        self.taken += 1;
        let timed = timer.as_ref().and_then(|copy| copy.timer.render_writes());
        let is_timed = timed.is_some();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu water scene copy"),
            color_attachments: if color_attachment.is_some() {
                std::slice::from_ref(&color_attachment)
            } else {
                &[]
            },
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &copy.depth,
                depth_ops: Some(wgpu::Operations {
                    load: crate::depth::CLEAR,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: timed,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &source, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        self.colored = colored;
        if let Some(copy) = timer.filter(|_| is_timed) {
            copy.timed = true;
            copy.timer.resolve(encoder);
        }
    }

    /// After the encoder holding the view's captures was submitted.
    pub fn submitted(&mut self) {
        for copy in &mut self.timers {
            if std::mem::take(&mut copy.timed) {
                copy.timer.submitted();
            }
        }
        self.taken = 0;
    }

    /// What a reflecting opaque material's pipeline reads of the scene, after
    /// a `capture` that took the colour (`reflect_layout_descriptor`): the
    /// view's `occlusion`, then the copies.
    pub fn reflect_entries<'a>(
        &'a self,
        occlusion: [wgpu::BindGroupEntry<'a>; 3],
    ) -> impl Iterator<Item = wgpu::BindGroupEntry<'a>> {
        let copy = self.copy.as_ref().expect("captured this view");
        let color = copy.color.as_ref().expect("captured the colour");
        let copies = [
            wgpu::BindingResource::TextureView(&copy.depth),
            wgpu::BindingResource::TextureView(color),
            wgpu::BindingResource::Sampler(&self.sampler),
        ];
        let copies = (3..)
            .zip(copies)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource });
        occlusion.into_iter().chain(copies)
    }

    /// Group 2 of that pipeline.
    pub fn reflect_bind_group(
        &self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        occlusion: [wgpu::BindGroupEntry<'_>; 3],
    ) -> wgpu::BindGroup {
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu reflecting scene"),
            layout,
            entries: &self.reflect_entries(occlusion).collect::<Vec<_>>(),
        })
    }

    /// The depth copy, after `capture`.
    pub fn depth(&self) -> &wgpu::TextureView {
        &self.copy.as_ref().expect("captured this view").depth
    }

    /// What a blended volume or water pipeline reads of the opaque scene
    /// (`layout_descriptor`): depth copy, colour copy (or 1×1 stand-in when
    /// colour was not captured), and linear sampler.
    pub fn scene_entries(&self) -> [wgpu::BindGroupEntry<'_>; 3] {
        let copy = self.copy.as_ref().expect("captured this view");
        let color = copy
            .color
            .as_ref()
            .filter(|_| self.colored)
            .unwrap_or(&self.stand_in);
        [
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&copy.depth),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(color),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            },
        ]
    }

    /// Group 2 of the sea's surface (`sea_layout`), after a `capture` that
    /// took the colour: the copies, then what lies under the sea.
    pub fn sea_bind_group(
        &self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        submerged: [&wgpu::TextureView; 2],
    ) -> wgpu::BindGroup {
        let copy = self.copy.as_ref().expect("captured this view");
        let color = copy.color.as_ref().expect("captured the colour");
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu ocean scene"),
            layout,
            entries: &[
                view(0, &copy.depth),
                view(1, color),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                view(3, submerged[0]),
                view(4, submerged[1]),
            ],
        })
    }

    /// Group 2 of a water pipeline, after `capture`: with the colour copy
    /// when this view's capture took it.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        let copy = self.copy.as_ref().expect("captured this view");
        match &copy.scene {
            Some(scene) if self.colored => scene,
            _ => &copy.plain,
        }
    }

    /// The view's copies together.
    pub fn timing(&self) -> GpuPassTiming {
        let mut copies = self.timers.iter().map(|copy| &copy.timer);
        match copies.next() {
            Some(first) => first.readout_with(copies),
            None => crate::timing::untimed(PASS),
        }
    }

    fn make_bind_group(
        &self,
        gpu: &Gpu,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let entries = [
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(color),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            },
        ];
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu water scene"),
            layout: &self.layout,
            entries: &entries,
        })
    }
}

/// The copy pass for a source of `samples` per pixel: its depth, and with
/// `colored` its colour (multisampled colour averaged).
fn copy_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    samples: u32,
    colored: bool,
) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
    let multisampled = samples > 1;
    let mut entries = vec![wgpu::BindGroupLayoutEntry {
        binding: u32::from(multisampled),
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled,
        },
        count: None,
    }];
    if colored {
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 2 + u32::from(multisampled),
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float {
                    filterable: !multisampled,
                },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        });
    }
    let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu water scene source"),
        entries: &entries,
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("render-wgpu water scene copy"),
        bind_group_layouts: &[Some(&source_layout)],
        immediate_size: 0,
    });
    let entry_point = match (colored, multisampled) {
        (false, false) => "fs_copy_depth",
        (false, true) => "fs_copy_depth_multisampled",
        (true, false) => "fs_copy_scene",
        (true, true) => "fs_copy_scene_multisampled",
    };
    let color_target = [Some(wgpu::ColorTargetState {
        format: HDR_FORMAT,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("render-wgpu water scene copy"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry_point),
            compilation_options: Default::default(),
            targets: if colored { &color_target } else { &[] },
        }),
        multiview_mask: None,
        cache: None,
    });
    (source_layout, pipeline)
}

/// Group 2 of the water pipelines: the single-sample depth copy, the
/// colour copy and its sampler.
pub(crate) fn layout_descriptor() -> wgpu::BindGroupLayoutDescriptor<'static> {
    wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu water scene"),
        entries: &SCENE,
    }
}

/// Group 2 of the sea's surface: water's, then the layer of what lies under
/// it (`ocean/submerged.rs`).
pub(crate) fn sea_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let submerged = [3, 4].map(|binding| wgpu::BindGroupLayoutEntry {
        binding,
        ..SCENE[1]
    });
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ocean scene"),
        entries: &[&SCENE[..], &submerged].concat(),
    })
}

/// Water's group 2: the depth copy, the colour copy and its sampler.
const SCENE: [wgpu::BindGroupLayoutEntry; 3] = [
    wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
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
];

/// Group 2 of a reflecting opaque material's pipelines: the view's
/// occlusion (`ambient_occlusion::APPLY_ENTRIES`), then the depth copy,
/// the colour copy and its sampler.
pub(crate) fn reflect_layout_descriptor() -> wgpu::BindGroupLayoutDescriptor<'static> {
    const ENTRIES: [wgpu::BindGroupLayoutEntry; 6] = {
        let [map, sampler, params] = crate::ambient_occlusion::APPLY_ENTRIES;
        let [depth, color, scene_sampler] = SCENE;
        [
            map,
            sampler,
            params,
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                ..depth
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                ..color
            },
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                ..scene_sampler
            },
        ]
    };
    wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu reflecting scene"),
        entries: &ENTRIES,
    }
}
