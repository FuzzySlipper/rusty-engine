//! The pipelines that draw effects, and those of particles and sprites made
//! ahead: a burst or a picture of a kind not seen before would otherwise have
//! its frame wait for the driver to compile them, a hundredth of a second or
//! more each, and a third of a second for the first sprite.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};

use super::*;
use crate::workers::Job;

/// Billboard pipelines by blend: alpha, additive.
type BlendPipelines = [wgpu::RenderPipeline; 2];

/// What effect pipelines are made of, a copy of which a thread can take.
#[derive(Clone)]
pub(super) struct Maker {
    /// What its shaders have beside a target's.
    pub features: crate::shaders::Features,
    pub shader: wgpu::ShaderModule,
    /// The same with MOTION, for particles beside a motion target, made
    /// when one first draws (`prepare_effects`).
    pub motion_shader: Option<wgpu::ShaderModule>,
    /// The same with SUBMERGED, for the sea's submerged layer, made when
    /// something first lies there.
    pub submerged_shader: Option<wgpu::ShaderModule>,
    /// The same with FOG_APART, without MOTION and with it, for what blends
    /// over a view with distance fog.
    pub fog_shaders: [Option<wgpu::ShaderModule>; 2],
    /// Particle billboards' layouts: depth-tested, and soft by the samples of
    /// the world's depth.
    pub hard: wgpu::PipelineLayout,
    pub soft: [wgpu::PipelineLayout; 2],
    /// The broad ones' picture over the view, by the same samples.
    pub broad_over: [wgpu::PipelineLayout; 2],
    pub cube: wgpu::PipelineLayout,
    pub sprite: wgpu::PipelineLayout,
    /// Soft sprites: the sprite layout with the world's depth in group 2.
    pub soft_sprite: [wgpu::PipelineLayout; 2],
}

/// What draws particles into one format, each made at the first emitter that
/// takes it, unless `ComingPipelines` has by then.
#[derive(Default)]
pub(crate) struct ParticlePipelines {
    /// Billboards by path (`BillboardPath::index`). Hard ones are
    /// depth-tested by the world pass; soft ones test the world's depth
    /// themselves.
    pub(super) billboards: [Option<BlendPipelines>; 6],
    /// The broad ones' picture over the view.
    pub(super) broad_over: Option<wgpu::RenderPipeline>,
    /// Cubes, by whether they are lit, and whether they meet the world.
    pub(super) cubes: [[Option<wgpu::RenderPipeline>; 2]; 2],
}

impl ParticlePipelines {
    pub(super) fn ensure_billboards(
        &mut self,
        maker: &Maker,
        device: &wgpu::Device,
        format: ColorTarget,
        path: BillboardPath,
    ) {
        self.billboards[path.index()].get_or_insert_with(|| {
            [ParticleBlendMode::Alpha, ParticleBlendMode::Additive]
                .map(|blend| maker.billboard(device, format, blend, path))
        });
        if path.broad {
            (self.broad_over).get_or_insert_with(|| maker.broad_over(device, format));
        }
    }

    pub(super) fn ensure_cubes(
        &mut self,
        maker: &Maker,
        device: &wgpu::Device,
        format: ColorTarget,
        lit: bool,
        meets_world: bool,
    ) {
        self.cubes[usize::from(lit)][usize::from(meets_world)]
            .get_or_insert_with(|| maker.cube(device, format, lit, meets_world));
    }

    /// Takes on those of `made` it has not.
    fn keep(&mut self, made: Self) {
        for (held, made) in self.billboards.iter_mut().zip(made.billboards) {
            *held = held.take().or(made);
        }
        self.broad_over = self.broad_over.take().or(made.broad_over);
        let held = self.cubes.iter_mut().flatten();
        for (held, made) in held.zip(made.cubes.into_iter().flatten()) {
            *held = held.take().or(made);
        }
    }
}

impl Maker {
    /// The one that makes the sprites and rigs of a view whose sun rays
    /// trace: each fragment sends its own toward it, through the ray scene
    /// `rays` lays out as group 4.
    pub fn traced(
        &self,
        device: &wgpu::Device,
        shaders: &mut crate::shaders::Shaders,
        (frame, sprite, soft): (
            &wgpu::BindGroupLayout,
            &wgpu::BindGroupLayout,
            &[SoftLayouts; 2],
        ),
        rays: &wgpu::BindGroupLayout,
    ) -> Self {
        use crate::shaders::{Entry, Features};
        let layout = |label, scene| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(frame), Some(sprite), scene, None, Some(rays)],
                immediate_size: 0,
            })
        };
        let features = Features::OWN_SUN;
        Self {
            features,
            shader: crate::pipelines::standard(shaders.module(device, Entry::Effects, features)),
            motion_shader: None,
            submerged_shader: None,
            fog_shaders: [None, None],
            sprite: layout("render-wgpu sprite traced", None),
            soft_sprite: soft
                .each_ref()
                .map(|scene| layout("render-wgpu soft sprite traced", Some(&scene.seen))),
            ..self.clone()
        }
    }

    /// The one that makes the lit sprites and rigs of a viewmodel.
    pub fn held(&self, device: &wgpu::Device, shaders: &mut crate::shaders::Shaders) -> Self {
        use crate::shaders::{Entry, Features};
        let features = Features::HELD;
        Self {
            features,
            shader: crate::pipelines::standard(shaders.module(device, Entry::Effects, features)),
            motion_shader: None,
            submerged_shader: None,
            fog_shaders: [None, None],
            ..self.clone()
        }
    }

    /// Makes the shaders of its own that `format` takes.
    pub fn ready_shaders(
        &mut self,
        device: &wgpu::Device,
        shaders: &mut crate::shaders::Shaders,
        format: ColorTarget,
    ) {
        use crate::shaders::{Entry, Features};
        let mut module = |features| {
            let features = self.features | features;
            crate::pipelines::standard(shaders.module(device, Entry::Effects, features))
        };
        if format.submerged {
            (self.submerged_shader).get_or_insert_with(|| module(Features::SUBMERGED));
        }
        if format.fog_apart {
            // Sprites and pieces write no motion, beside a motion target too.
            self.fog_shaders[0].get_or_insert_with(|| module(Features::FOG_APART));
            if format.motion {
                self.fog_shaders[1]
                    .get_or_insert_with(|| module(Features::FOG_APART | Features::MOTION));
            }
        }
        if format.motion {
            (self.motion_shader).get_or_insert_with(|| module(Features::MOTION));
        }
    }

    fn cube(
        &self,
        device: &wgpu::Device,
        format: ColorTarget,
        lit: bool,
        meets_world: bool,
    ) -> wgpu::RenderPipeline {
        let cube_vertex = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
        let row = |location, vector: u64| wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: vector * 16,
            shader_location: location,
        };
        let cube_instance = [
            row(3, 0),
            row(4, 1),
            row(6, 2),
            row(7, 3),
            row(8, 4),
            row(5, 5),
        ];
        self.pipeline(
            device,
            "render-wgpu particle cube",
            &self.cube,
            if lit {
                ("vs_particle_cube_lit", "fs_particle_cube_lit")
            } else {
                ("vs_particle_cube", "fs_particle_cube")
            },
            &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: (VERTEX_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &cube_vertex,
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: crate::particles::ROW_BYTES,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &cube_instance[..5 + usize::from(format.motion)],
                }),
            ],
            wgpu::PrimitiveTopology::TriangleList,
            Some(wgpu::Face::Back),
            format,
            // Cube particles are transparent but write depth.
            Some(depth_state(true, !meets_world)),
            Some(wgpu::BlendState::ALPHA_BLENDING),
            MotionWrite::BlendMarked,
        )
    }

    /// A billboard pipeline: depth-tested by the world pass, or, for the
    /// particle pass, whose depth has the format's samples, by its own shader.
    fn billboard(
        &self,
        device: &wgpu::Device,
        format: ColorTarget,
        blend: ParticleBlendMode,
        path: BillboardPath,
    ) -> wgpu::RenderPipeline {
        let corner = wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2],
        };
        let particle_attributes = wgpu::vertex_attr_array![
            1 => Float32x4, 2 => Float32x4, 6 => Float32x4, 3 => Float32x4, 4 => Float32x4,
            5 => Float32x4
        ];
        let (layout, depth) = if path.soft {
            (&self.soft[soft_index(format.samples)], None)
        } else {
            (&self.hard, Some(depth_state(true, false)))
        };
        let multisampled = format.samples > 1;
        let fragment = match (path.soft, multisampled, path.lit) {
            _ if path.broad => match (multisampled, path.lit) {
                (false, false) => "fs_particle_broad",
                (false, true) => "fs_particle_broad_lit",
                (true, false) => "fs_particle_broad_multisampled",
                (true, true) => "fs_particle_broad_multisampled_lit",
            },
            (false, _, false) => "fs_particle",
            (false, _, true) => "fs_particle_lit",
            (true, false, false) => "fs_particle_soft",
            (true, false, true) => "fs_particle_soft_lit",
            (true, true, false) => "fs_particle_soft_multisampled",
            (true, true, true) => "fs_particle_soft_multisampled_lit",
        };
        let vertex = if path.lit {
            "vs_particle_lit"
        } else {
            "vs_particle"
        };
        // An added colour covers nothing in the broad ones' picture.
        let (target, blend, motion) = if path.broad {
            let blend = submerged_blend_state(blend_state(blend));
            (broad::target(format), blend, MotionWrite::Gather)
        } else {
            (format, blend_state(blend), MotionWrite::BlendMarked)
        };
        self.pipeline(
            device,
            "render-wgpu particle billboard",
            layout,
            (vertex, fragment),
            &[
                Some(corner),
                Some(wgpu::VertexBufferLayout {
                    array_stride: crate::particles::ROW_BYTES,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &particle_attributes[..5 + usize::from(format.motion)],
                }),
            ],
            wgpu::PrimitiveTopology::TriangleStrip,
            None,
            target,
            depth,
            Some(blend),
            motion,
        )
    }

    fn broad_over(&self, device: &wgpu::Device, format: ColorTarget) -> wgpu::RenderPipeline {
        let index = soft_index(format.samples);
        self.pipeline(
            device,
            "render-wgpu broad particles over the view",
            &self.broad_over[index],
            (
                "vs_broad_over",
                ["fs_broad_over", "fs_broad_over_multisampled"][index],
            ),
            &[],
            wgpu::PrimitiveTopology::TriangleList,
            None,
            format,
            None,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            MotionWrite::BlendMarked,
        )
    }

    /// What draws sprites of one `state` into `format`.
    pub fn sprite(
        &self,
        device: &wgpu::Device,
        format: ColorTarget,
        state: SpriteState,
    ) -> wgpu::RenderPipeline {
        let corner = wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2],
        };
        let instance = wgpu::vertex_attr_array![
            1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
            5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4,
            9 => Float32x4, 10 => Float32x4
        ];
        let batch_corner = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
            4 => Float32x4, 5 => Float32x4, 9 => Float32x4
        ];
        let batch_instance =
            wgpu::vertex_attr_array![6 => Float32x4, 7 => Float32x4, 8 => Float32x4];
        let buffers = if state.batch {
            [
                wgpu::VertexBufferLayout {
                    array_stride: (BATCH_CORNER_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &batch_corner,
                },
                wgpu::VertexBufferLayout {
                    array_stride: (BATCH_ROW_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &batch_instance,
                },
            ]
        } else {
            [
                corner,
                wgpu::VertexBufferLayout {
                    array_stride: (SPRITE_ROW_FLOATS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &instance,
                },
            ]
        };
        let [first, second] = buffers;
        // Solid sprites cover their pixel (`finish.rs`); soft ones test the
        // world's depth themselves in the particle pass.
        let (layout, fragment, depth) = if state.soft {
            let soft = soft_index(format.samples);
            (
                &self.soft_sprite[soft],
                if soft == 0 {
                    "fs_sprite_soft"
                } else {
                    "fs_sprite_soft_multisampled"
                },
                None,
            )
        } else if state.blend {
            (
                &self.sprite,
                "fs_sprite",
                Some(depth_state(state.depth_test, state.depth_write)),
            )
        } else {
            (
                &self.sprite,
                "fs_sprite_opaque",
                Some(depth_state(state.depth_test, state.depth_write)),
            )
        };
        let blend = state.blend.then(|| {
            blend_state(if state.additive {
                ParticleBlendMode::Additive
            } else {
                ParticleBlendMode::Alpha
            })
        });
        self.pipeline(
            device,
            "render-wgpu sprite",
            layout,
            (
                if state.batch {
                    "vs_sprite_batch"
                } else {
                    "vs_sprite"
                },
                fragment,
            ),
            &[Some(first), Some(second)],
            wgpu::PrimitiveTopology::TriangleStrip,
            None,
            format,
            depth,
            blend,
            MotionWrite::None,
        )
    }

    #[allow(clippy::too_many_arguments, reason = "one pipeline description")]
    pub fn pipeline(
        &self,
        device: &wgpu::Device,
        label: &str,
        layout: &wgpu::PipelineLayout,
        (vertex, fragment): (&str, &str),
        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
        topology: wgpu::PrimitiveTopology,
        cull_mode: Option<wgpu::Face>,
        format: ColorTarget,
        depth_stencil: Option<wgpu::DepthStencilState>,
        blend: Option<wgpu::BlendState>,
        motion: MotionWrite,
    ) -> wgpu::RenderPipeline {
        // Only a pipeline writing motion needs the shader that writes it.
        let moves = format.motion && motion != MotionWrite::None;
        let shader = if format.submerged {
            &self.submerged_shader
        } else if format.fog_apart {
            &self.fog_shaders[usize::from(moves)]
        } else if moves {
            &self.motion_shader
        } else {
            &None
        };
        let shader = shader.as_ref().unwrap_or(&self.shader);
        // Into the submerged layer each writes where it stands, tests the
        // depth of the opaque scene, which the sea reads after it, and
        // leaves it as it is.
        let (depth_stencil, blend, motion) = if format.submerged {
            let test = depth_stencil
                .is_some_and(|state| state.depth_compare != Some(wgpu::CompareFunction::Always));
            (
                Some(depth_state(test, false)),
                blend.map(submerged_blend_state),
                MotionWrite::Blend,
            )
        } else {
            (depth_stencil, blend, motion)
        };
        let mut targets = format.targets(
            wgpu::ColorTargetState {
                format: format.format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            },
            motion,
        );
        // A pass for depth alone (`DEPTH_ALONE`) leaves the finish nothing.
        if blend != Some(DEPTH_ALONE) {
            targets = crate::target::leaving_fog(format, targets);
        }
        // The broad ones' own picture is their light and cover.
        if format.fog_apart && motion == MotionWrite::Gather {
            targets[2] = None;
        }
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(vertex),
                compilation_options: Default::default(),
                buffers,
            },
            primitive: wgpu::PrimitiveState {
                topology,
                cull_mode,
                ..Default::default()
            },
            depth_stencil,
            multisample: format.multisample(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

/// A kind of pipelines that a compiler makes for `ComingPipelines`.
enum Kind {
    Cubes { lit: bool, meets_world: bool },
    Billboards(BillboardPath),
    Sprite(SpriteState),
}

impl Kind {
    /// Those that particles of a world view into `format` may take, and those
    /// its sprites usually do; what burns in every fight first.
    fn all(format: ColorTarget) -> Vec<Self> {
        let mut kinds = Vec::new();
        for lit in [true, false] {
            kinds.extend([true, false].map(|meets_world| Self::Cubes { lit, meets_world }));
            for (soft, broad) in [(true, false), (true, true), (false, false)] {
                // None is drawn broad into the submerged layer.
                if !(broad && format.submerged) {
                    kinds.push(Self::Billboards(BillboardPath { soft, broad, lit }));
                }
            }
        }
        kinds.extend(SpriteState::usual().map(Self::Sprite));
        kinds
    }

    fn make(self, maker: &Maker, device: &wgpu::Device, format: ColorTarget) -> Made {
        let mut particles = ParticlePipelines::default();
        match self {
            Self::Cubes { lit, meets_world } => {
                particles.ensure_cubes(maker, device, format, lit, meets_world);
            }
            Self::Billboards(path) => particles.ensure_billboards(maker, device, format, path),
            Self::Sprite(state) => return Made::Sprite(state, maker.sprite(device, format, state)),
        }
        Made::Particles(particles)
    }
}

/// What a compiler made for `ComingPipelines`.
enum Made {
    Particles(ParticlePipelines),
    Sprite(SpriteState, wgpu::RenderPipeline),
}

/// The particle and sprite pipelines of one format, being made by the
/// compilers in the time that what something waits for leaves them, each kind
/// handed over as it is made: a burst that comes before the last has those
/// there are, and makes the others itself.
pub(super) struct ComingPipelines {
    made: mpsc::Receiver<Made>,
    unwanted: Arc<AtomicBool>,
}

impl ComingPipelines {
    /// With what is to be done for them.
    fn new(device: wgpu::Device, maker: Maker, format: ColorTarget) -> (Self, Vec<Job>) {
        let (give, made) = mpsc::channel();
        let unwanted = Arc::new(AtomicBool::new(false));
        // The maker with the shaders `format` takes, by the job that comes
        // first.
        let ready = Arc::new(OnceLock::<Maker>::new());
        let pictures = crate::particles::SHAPES.map(|shape| -> Job {
            Box::new(move || {
                crate::particles::shape_picture(shape);
            })
        });
        let kinds = Kind::all(format).into_iter().map(|kind| -> Job {
            let (give, stop) = (give.clone(), Arc::clone(&unwanted));
            let (ready, device) = (Arc::clone(&ready), device.clone());
            let mut maker = maker.clone();
            Box::new(move || {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let maker = ready.get_or_init(|| {
                    let shaders = &mut crate::shaders::Shaders::new();
                    maker.ready_shaders(&device, shaders, format);
                    maker
                });
                let _ = give.send(kind.make(maker, &device, format));
            })
        });
        let jobs = pictures.into_iter().chain(kinds).collect();
        (Self { made, unwanted }, jobs)
    }
}

/// What no compiler has begun by then is not made.
impl Drop for ComingPipelines {
    fn drop(&mut self) {
        self.unwanted.store(true, Ordering::Relaxed);
    }
}

impl Renderer {
    /// Have every pipeline that particles of a world view into `format` may
    /// take made ahead, and those its sprites usually do. A software adapter
    /// makes each as it is needed: it would draw with the processors that
    /// compile them. So does a renderer without a thread to spare.
    pub(crate) fn expect_effect_pipelines(&mut self, format: ColorTarget) {
        if self.gpu.is_software() {
            return;
        }
        let maker = self.effects.maker.clone();
        let (coming, jobs) = ComingPipelines::new(self.gpu.device.clone(), maker, format);
        let coming = (self.preparation.compile_in_spare_time(jobs)).then_some(coming);
        let index = self.effects.format_index(format);
        self.effects.formats[index].coming = coming;
    }
}

impl FormatPipelines {
    /// Takes on the pipelines made since.
    pub(super) fn take_made(&mut self) {
        while let Some(coming) = &self.coming {
            match coming.made.try_recv() {
                Ok(Made::Particles(made)) => self.particles.keep(made),
                Ok(Made::Sprite(state, made)) => {
                    self.sprites.entry(state).or_insert(made);
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.coming = None,
            }
        }
    }
}
