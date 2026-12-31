//! The sun's traced shadow on lit particles (`ray_particles.wgsl`): while
//! rays trace the sun's shadows (`ray_shadows.rs`) there are no cascades for
//! a particle to read, so each lit one a view draws sends rays of its own
//! once its row is laid out, and draws by what they found.
//!
//! The first particle to be lit asks for what traces them (`slow_passes.rs`),
//! which a driver may take a second and a half to compile; until it is made
//! they draw in the open sun.

use crate::shaders::{Entry, Features};
use crate::slow_passes::{SlowPass, SlowPipelines, SlowWork};
use crate::timing::{GpuPassTiming, PassTimer};
use crate::{Gpu, Renderer};

const PASS: &str = "ray-particles";
const WORKGROUP: u32 = 64;
/// `Run` in `ray_particles.wgsl`, and the slot of the buffer each is in.
const RUN_BYTES: u64 = 32;
const SLOT: u64 = 256;

/// Lit particles drawn by one call.
pub(crate) struct LitRun {
    /// Its first row, how many it may have, and its draw's place.
    pub first: u32,
    pub most: u32,
    pub draw: u32,
    pub cubes: bool,
}

pub(crate) struct RayParticles {
    layout: wgpu::BindGroupLayout,
    runs: wgpu::Buffer,
    timer: Option<PassTimer>,
}

/// Group 0 of the pass.
fn pass_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entry = |binding, ty, dynamic| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    };
    let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray particles"),
        entries: &[
            entry(0, wgpu::BufferBindingType::Uniform, true),
            entry(1, storage(false), false),
            entry(2, storage(true), false),
        ],
    })
}

/// How the pass is made.
pub(crate) fn work(rays: wgpu::BindGroupLayout) -> SlowWork {
    Box::new(move |device, shaders| {
        let module = shaders
            .module(device, Entry::RayParticles, Features::RAY_TRACE)
            .expect("the particles' rays compose");
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ray particles"),
            bind_group_layouts: &[Some(&pass_layout(device)), None, None, None, Some(&rays)],
            immediate_size: 0,
        });
        SlowPipelines::Compute(
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu ray particles"),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("cs_sun"),
                compilation_options: Default::default(),
                cache: None,
            }),
        )
    })
}

impl RayParticles {
    fn new(gpu: &Gpu) -> Self {
        Self {
            layout: pass_layout(&gpu.device),
            runs: runs_buffer(&gpu.device, 1),
            timer: PassTimer::new(gpu, PASS),
        }
    }

    pub fn timing(&self) -> GpuPassTiming {
        (self.timer.as_ref()).map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }

    /// After the view's encoder is submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }
}

fn runs_buffer(device: &wgpu::Device, runs: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu ray particles"),
        size: runs * SLOT,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Renderer {
    /// Trace the sun's shadow on the lit particles a world view lists, `lit`
    /// those over the sea and those under it, after their rows are laid out.
    /// Whether it encoded any.
    pub(crate) fn encode_ray_particles(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        lit: &[Vec<LitRun>; 2],
    ) -> bool {
        let count = lit.iter().map(Vec::len).sum::<usize>();
        let Some(toward) = self.ray_sun_toward.filter(|_| count > 0) else {
            return false;
        };
        if !self.slow_pass_ready(SlowPass::Particles) || !self.refresh_ray_trace_group() {
            return false;
        }
        let rays = (self.ray_shadows.as_ref())
            .and_then(crate::ray_shadows::RayShadows::trace_group)
            .cloned();
        let pipeline = self.slow_passes.compute(SlowPass::Particles);
        let (Some(rays), Some(pipeline), Some(card)) = (rays, pipeline, &self.particles.card)
        else {
            return false;
        };
        let device = &self.gpu.device;
        let particles = (self.ray_particles).get_or_insert_with(|| RayParticles::new(&self.gpu));
        if particles.runs.size() < count as u64 * SLOT {
            particles.runs = runs_buffer(device, (count as u64).next_power_of_two());
        }
        let mut slots = vec![0u8; count * SLOT as usize];
        for (slot, run) in slots
            .as_chunks_mut::<{ SLOT as usize }>()
            .0
            .iter_mut()
            .zip(lit.iter().flatten())
        {
            let [x, y, z] = toward.to_array().map(f32::to_bits);
            let words = [x, y, z, 0, run.first, run.draw, u32::from(run.cubes), 0];
            slot[..RUN_BYTES as usize].copy_from_slice(bytemuck::cast_slice(&words));
        }
        self.gpu.queue.write_buffer(&particles.runs, 0, &slots);
        if let Some(timer) = &mut particles.timer {
            timer.collect(&self.gpu);
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu ray particles"),
            timestamp_writes: (particles.timer.as_ref()).and_then(PassTimer::compute_writes),
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(4, &rays, &[]);
        let mut slot = 0;
        for (submerged, runs) in [false, true].into_iter().zip(lit) {
            if runs.is_empty() {
                continue;
            }
            let (rows, draws) = card.drawn(submerged);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ray particles"),
                layout: &particles.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &particles.runs,
                            offset: 0,
                            size: wgpu::BufferSize::new(RUN_BYTES),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: rows.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: draws.as_entire_binding(),
                    },
                ],
            });
            for run in runs {
                pass.set_bind_group(0, &group, &[slot * SLOT as u32]);
                // As many as it may have: those past its draw's count end at
                // once.
                pass.dispatch_workgroups(run.most.div_ceil(WORKGROUP), 1, 1);
                slot += 1;
            }
        }
        drop(pass);
        if let Some(timer) = &mut particles.timer {
            timer.resolve(encoder);
        }
        true
    }
}
