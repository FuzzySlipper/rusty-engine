//! The pipelines that draw effects, and the particles' made ahead: a burst of
//! a kind not seen before would otherwise have its frame wait for the driver to
//! compile them, a hundredth of a second or more each.

use super::*;

/// Billboard pipelines by blend: alpha, additive.
type BlendPipelines = [wgpu::RenderPipeline; 2];

/// What effect pipelines are made of, a copy of which a worker can take.
#[derive(Clone)]
pub(super) struct Maker {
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
}

/// What draws particles into one format, each made at the first emitter that
/// takes it, unless a worker has by then.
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
    /// Makes the shaders of its own that `format` takes.
    pub fn ready_shaders(
        &mut self,
        device: &wgpu::Device,
        shaders: &mut crate::shaders::Shaders,
        format: ColorTarget,
    ) {
        use crate::shaders::{Entry, Features};
        let mut module =
            |features| crate::pipelines::standard(shaders.module(device, Entry::Effects, features));
        if format.submerged {
            (self.submerged_shader).get_or_insert_with(|| module(Features::SUBMERGED));
        }
        if format.fog_apart {
            self.fog_shaders[usize::from(format.motion)].get_or_insert_with(|| {
                module(Features::FOG_APART.with(Features::MOTION, format.motion))
            });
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
        let cube_instance = [row(3, 0), row(4, 1), row(6, 2), row(7, 3), row(5, 5)];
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
                    attributes: &cube_instance[..4 + usize::from(format.motion)],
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

/// What a worker made for the particles of a world view into this format.
pub(crate) struct MadeParticles {
    format: ColorTarget,
    motion_shader: Option<wgpu::ShaderModule>,
    submerged_shader: Option<wgpu::ShaderModule>,
    fog_shaders: [Option<wgpu::ShaderModule>; 2],
    pipelines: ParticlePipelines,
}

impl Renderer {
    /// Have a worker make every pipeline that particles of a world view into
    /// `format` may take. What draws before they are in makes its own, as all
    /// do on a software adapter, whose compiling the draw would wait for.
    pub(crate) fn prepare_particle_pipelines(&mut self, format: ColorTarget) {
        if self.gpu.is_software() {
            return;
        }
        let device = self.gpu.device.clone();
        let mut maker = self.effects.maker.clone();
        self.preparation.start(
            format!("particles into {format:?}"),
            crate::prepare::Definition::Particles,
            Box::new(move || {
                crate::variants::with_family(|shaders| {
                    maker.ready_shaders(&device, shaders, format)
                });
                let mut pipelines = ParticlePipelines::default();
                for lit in [false, true] {
                    for (soft, broad) in [(false, false), (true, false), (true, true)] {
                        // None is drawn broad into the submerged layer.
                        if broad && format.submerged {
                            continue;
                        }
                        let path = BillboardPath { soft, broad, lit };
                        pipelines.ensure_billboards(&maker, &device, format, path);
                    }
                    for meets_world in [false, true] {
                        pipelines.ensure_cubes(&maker, &device, format, lit, meets_world);
                    }
                }
                let made = MadeParticles {
                    format,
                    motion_shader: maker.motion_shader,
                    submerged_shader: maker.submerged_shader,
                    fog_shaders: maker.fog_shaders,
                    pipelines,
                };
                Ok(crate::prepare::Prepared::Particles(Box::new(made)))
            }),
        );
    }

    pub(crate) fn install_particle_pipelines(&mut self, made: MadeParticles) {
        let effects = &mut self.effects;
        let maker = &mut effects.maker;
        maker.motion_shader = maker.motion_shader.take().or(made.motion_shader);
        maker.submerged_shader = maker.submerged_shader.take().or(made.submerged_shader);
        for (held, made) in maker.fog_shaders.iter_mut().zip(made.fog_shaders) {
            *held = held.take().or(made);
        }
        let index = effects.format_index(made.format);
        effects.formats[index].particles.keep(made.pipelines);
    }
}
