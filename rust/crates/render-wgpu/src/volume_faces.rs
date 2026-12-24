//! The faces a view sees of its voxel volumes, kept before they are lit
//! (`rusty::volume` `kept_face`).
//!
//! A volume's fragment walks its cells to what its pixel's ray meets. A view
//! draws its volumes first into a single-sample target of its own size, which
//! keeps the opaque face each pixel's ray meets, or none, and whether it went
//! through a blended one before. That costs about what walking them where they
//! are lit does, since a shader that does both holds more registers, and saves
//! every other pass its walk. Only the offline reference keeps none
//! (`pipelines::reads_faces`), whose samples are rays of their own.
//!
//! What else needs those faces takes them from here rather than walking again.
//! A view that tests what is hidden (`occlusion.rs`) keeps the faces of the
//! volumes that occlude before their depth, which starts from them, and those
//! of the volumes its cull then finds in view after it: a volume is walked
//! once either way. The depth its rays or its ambient occlusion start from
//! reads them too, and walks only where its own ray passes between pixels of
//! the view that see several surfaces: at half the size, or beside a jittered
//! picture.
//!
//! The world pass then walks no volume: it lights the face that was kept. A
//! pixel of several samples may see more than that where its four neighbours
//! do not see the surface it does; what those samples see is found, and lit,
//! apart (`volume_edges.rs`). The blended faces are walked to only where there
//! are some, by a ray for each sample along their outline. The volumes keep
//! their faces among themselves alone: a mesh in front of one is tested in the
//! world pass.
//!
//! Which of the faces are of a material with a product shader is known then
//! too: its own draw shades those (`volume_product.wgsl`), with the material
//! in group 1 as a mesh has it, and what finds a cell after the faces here.

use crate::frame::PixelRect;
use crate::target::{extent, DEPTH_FORMAT};
use crate::timing::{untimed, GpuPassTiming, PassTimer};
use crate::volumes::Volumes;
use crate::Gpu;

/// `volume_world.wgsl` `FaceOut`: two words.
pub(crate) const FACES_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
/// The kept faces beside the occlusion's entries, past those of a reflecting
/// material's scene (`water::reflect_layout_descriptor`).
pub(crate) const FACES_BINDING: u32 = 6;
/// What finds a volume's cell, for the draws whose group 1 is a material's
/// (`rusty::volume`, MATERIAL_CELLS).
const CELLS_BINDING: u32 = 7;
/// The sampled textures such a draw binds: a reflecting material's, the faces
/// and the cells'.
pub(crate) const MATERIAL_CELLS_SAMPLED_TEXTURES: u32 =
    crate::water::REFLECT_SAMPLED_TEXTURES + 1 + 4;
/// `volume_world.wgsl` `shown`.
const KEPT_BINDING: u32 = 10;
const PASS: &str = "volume-faces";
/// The faces of the volumes the occluder depth did not draw, after the cull.
const REST_PASS: &str = "volume-faces-rest";

/// Which of a view's volumes a pass keeps the faces of.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keeping {
    /// All that are drawn.
    All,
    /// Those the view's occluder depth draws, before it does.
    Occluders,
    /// After [`Self::Occluders`]: the rest.
    Rest,
}

struct Target {
    /// What a view asked for: its size, and whether its pixels have several
    /// samples.
    size: (u32, u32),
    multisampled: bool,
    faces: wgpu::TextureView,
    /// Of a multisampled view: which samples see them, by two by two pixels, a
    /// second level of the faces (`volume_edges.wgsl` `own_samples`).
    covers: Option<wgpu::TextureView>,
    /// All its levels, as what lights the faces reads them.
    levels: wgpu::TextureView,
    depth: wgpu::TextureView,
}

/// Group 2 of the world pipelines of a volume, which read kept faces: what
/// they read of the view besides, then the faces, then with `cells` what finds
/// a volume's cell.
pub(crate) struct FacesLayouts {
    /// After the view's ambient occlusion.
    pub opaque: wgpu::BindGroupLayout,
    /// Of the faces that reflect the scene, after what a reflecting material
    /// binds; none on a device that cannot.
    pub reflecting: Option<wgpu::BindGroupLayout>,
    /// Of the blended faces, after the opaque scene's depth, as a water
    /// material binds it.
    pub blended: wgpu::BindGroupLayout,
}

impl FacesLayouts {
    pub fn new(device: &wgpu::Device, reflect: bool, cells: bool) -> Self {
        let cells = if cells {
            crate::volumes::walked_entries(CELLS_BINDING, wgpu::ShaderStages::FRAGMENT)
        } else {
            Vec::new()
        };
        let layout = |label, scene: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[scene, &[FACES], &cells].concat(),
            })
        };
        let [depth, ..] = *crate::water::layout_descriptor().entries else {
            unreachable!("water binds the scene's depth first");
        };
        let reflecting = crate::water::reflect_layout_descriptor().entries;
        Self {
            opaque: layout(
                "render-wgpu volume faces",
                &crate::ambient_occlusion::APPLY_ENTRIES,
            ),
            reflecting: reflect.then(|| layout("render-wgpu volume reflecting", reflecting)),
            blended: layout("render-wgpu blended cells", &[depth]),
        }
    }
}

/// The groups of what keeps faces, and of the depth pre-passes, which read
/// them.
pub(crate) struct KeepingLayouts {
    /// Group 2 of `vs_faces`: which parts' faces are kept already.
    pub kept: wgpu::BindGroupLayout,
    /// Group 3 of a depth pre-pass (`volume_shadow.wgsl`): the faces.
    pub depth: wgpu::BindGroupLayout,
}

impl KeepingLayouts {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = |label, entry| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[entry],
            })
        };
        Self {
            kept: layout(
                "render-wgpu volumes kept",
                wgpu::BindGroupLayoutEntry {
                    binding: KEPT_BINDING,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(4),
                    },
                    count: None,
                },
            ),
            depth: layout(
                "render-wgpu volume depth",
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    ..FACES
                },
            ),
        }
    }
}

pub(crate) const FACES: wgpu::BindGroupLayoutEntry = wgpu::BindGroupLayoutEntry {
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
    /// For a pass that keeps the faces of all it draws: the word of one part,
    /// which nothing drew.
    none_kept: wgpu::Buffer,
    /// Group 3 of the depth pre-passes of a view that keeps none.
    no_faces: wgpu::BindGroup,
    timer: Option<PassTimer>,
    rest_timer: Option<PassTimer>,
}

impl VolumeFaces {
    pub fn new(gpu: &Gpu, layouts: &KeepingLayouts) -> Self {
        let read = wgpu::TextureUsages::TEXTURE_BINDING;
        let none = target_of(
            gpu,
            (1, 1),
            1,
            "render-wgpu no volume faces",
            FACES_FORMAT,
            read,
        )
        .create_view(&Default::default());
        Self {
            target: None,
            no_faces: depth_group(gpu, layouts, &none),
            none_kept: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu no volumes kept"),
                size: 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            timer: PassTimer::new(gpu, PASS),
            rest_timer: PassTimer::new(gpu, REST_PASS),
        }
    }

    fn timers(&mut self) -> impl Iterator<Item = &mut PassTimer> {
        [&mut self.timer, &mut self.rest_timer]
            .into_iter()
            .flatten()
    }

    /// Ready the faces of a view into a target of `size`.
    pub fn prepare(&mut self, gpu: &Gpu, size: (u32, u32), multisampled: bool) {
        for timer in self.timers() {
            timer.collect(gpu);
        }
        let fits = |held: &Target| held.size == size && held.multisampled == multisampled;
        if self.target.as_ref().is_some_and(fits) {
            return;
        }
        let read = wgpu::TextureUsages::TEXTURE_BINDING;
        let (texels, levels, usage) = match multisampled {
            // Each pixel is one of two by two.
            true => (
                (size.0.next_multiple_of(2), size.1.next_multiple_of(2)),
                2,
                read | wgpu::TextureUsages::STORAGE_BINDING,
            ),
            false => (size, 1, read),
        };
        let label = "render-wgpu volume faces";
        let faces = target_of(gpu, texels, levels, label, FACES_FORMAT, usage);
        let level = |level| {
            faces.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let label = "render-wgpu volume faces depth";
        let none = wgpu::TextureUsages::empty();
        let depth = target_of(gpu, texels, 1, label, DEPTH_FORMAT, none);
        self.target = Some(Target {
            size,
            multisampled,
            faces: level(0),
            covers: multisampled.then(|| level(1)),
            levels: faces.create_view(&Default::default()),
            depth: depth.create_view(&Default::default()),
        });
    }

    /// The faces of a multisampled view, and where which samples see them goes,
    /// with their size.
    pub fn sampled(&self) -> (&wgpu::TextureView, &wgpu::TextureView, (u32, u32)) {
        let target = self.target.as_ref().expect("prepared for this view");
        let covers = target.covers.as_ref().expect("a multisampled view's");
        let texture = target.levels.texture();
        (&target.faces, covers, (texture.width(), texture.height()))
    }

    /// Keep the faces a view over `region` sees: `draw` encodes the volumes
    /// that are `keeping` (`pipelines::Drawn::Faces`), with group 2 bound.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        region: PixelRect,
        keeping: Keeping,
        draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) {
        let target = self.target.as_ref().expect("prepared for this view");
        let rest = keeping == Keeping::Rest;
        let timer = if rest { &self.rest_timer } else { &self.timer };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu volume faces"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.faces,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if rest {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations {
                    load: if rest {
                        wgpu::LoadOp::Load
                    } else {
                        crate::depth::CLEAR
                    },
                    store: if keeping == Keeping::Occluders {
                        wgpu::StoreOp::Store
                    } else {
                        wgpu::StoreOp::Discard
                    },
                }),
                stencil_ops: None,
            }),
            timestamp_writes: timer.as_ref().and_then(PassTimer::render_writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        region.set_on(&mut pass);
        draw(&mut pass);
    }

    /// After [`Self::encode`] with the same `keeping`.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder, keeping: Keeping) {
        let timer = match keeping {
            Keeping::Rest => &mut self.rest_timer,
            Keeping::All | Keeping::Occluders => &mut self.timer,
        };
        if let Some(timer) = timer {
            timer.resolve(encoder);
        }
        if let (Keeping::All, Some(timer)) = (keeping, &mut self.rest_timer) {
            timer.restart();
        }
    }

    /// Group 2 of what keeps faces, beside those of the parts that `shown`
    /// says the occluder depth drew; of all it draws without.
    pub fn kept_group(
        &self,
        gpu: &Gpu,
        layouts: &KeepingLayouts,
        shown: Option<&wgpu::Buffer>,
    ) -> wgpu::BindGroup {
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu volumes kept"),
            layout: &layouts.kept,
            entries: &[wgpu::BindGroupEntry {
                binding: KEPT_BINDING,
                resource: shown.unwrap_or(&self.none_kept).as_entire_binding(),
            }],
        })
    }

    /// Group 2 of what reads the faces kept for the view (`FacesLayouts`):
    /// `scene`'s entries, the faces, and `cells`, whose layout has them.
    pub fn bind_group<'a>(
        &'a self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        scene: impl IntoIterator<Item = wgpu::BindGroupEntry<'a>>,
        cells: Option<&'a Volumes>,
    ) -> wgpu::BindGroup {
        let target = self.target.as_ref().expect("prepared for this view");
        let faces = wgpu::BindGroupEntry {
            binding: FACES_BINDING,
            resource: wgpu::BindingResource::TextureView(&target.levels),
        };
        let cells = (cells.into_iter()).flat_map(|volumes| volumes.walked(CELLS_BINDING));
        let entries: Vec<_> = scene.into_iter().chain([faces]).chain(cells).collect();
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu volume faces"),
            layout,
            entries: &entries,
        })
    }

    /// Group 3 of the depth pre-passes (`KeepingLayouts`) of a view that has
    /// `kept` faces or none.
    pub fn depth_group(&self, gpu: &Gpu, layouts: &KeepingLayouts, kept: bool) -> wgpu::BindGroup {
        match self.target.as_ref().filter(|_| kept) {
            Some(target) => depth_group(gpu, layouts, &target.faces),
            None => self.no_faces.clone(),
        }
    }

    /// After the encoder of a view that kept faces was submitted.
    pub fn submitted(&mut self) {
        for timer in self.timers() {
            timer.submitted();
        }
    }

    /// The time of the faces, then of the rest of them after a cull.
    pub fn timings(&self) -> [GpuPassTiming; 2] {
        [(&self.timer, PASS), (&self.rest_timer, REST_PASS)]
            .map(|(timer, pass)| (timer.as_ref()).map_or_else(|| untimed(pass), PassTimer::readout))
    }
}

fn target_of(
    gpu: &Gpu,
    size: (u32, u32),
    levels: u32,
    label: &str,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent(size.0, size.1),
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
        view_formats: &[],
    })
}

fn depth_group(gpu: &Gpu, layouts: &KeepingLayouts, faces: &wgpu::TextureView) -> wgpu::BindGroup {
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render-wgpu volume depth"),
        layout: &layouts.depth,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(faces),
        }],
    })
}
