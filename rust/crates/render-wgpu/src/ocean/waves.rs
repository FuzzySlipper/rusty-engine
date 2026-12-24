//! The sea's surface on the GPU, over each wave band's patch: the bands'
//! spectra moved to the presentation time and transformed (`ocean_waves.wgsl`),
//! the breaking they leave behind (`ocean_foam.wgsl`), and the maps' mips
//! (`ocean_mips.wgsl`). Nothing here depends on a view: every view of a
//! frame, and every reading, samples the one evaluation.
//!
//! Two slots hold a displacement and a foam map each. An output frame at a
//! new time writes the slot the last did not, which leaves the last one's
//! displacement for motion vectors; a frame at the same time (a pause, a
//! second view) writes nothing. A reading writes the free slot too, but the
//! next output still follows the last output's: readings never age the foam.
//!
//! The foam sinks at a steady rate, so all it remembers happened within
//! [`Memory::seconds`]. After a gap (a renderer built mid-voyage, a jump in
//! time, a different sea) it is run through again from that long before.

use render_shaders::{Entry, Features};
use svc_ocean::{table::band_turns, time32, SeaState, SeaTable, BANDS, PATCH};

use crate::gpu::Gpu;
use crate::pipelines::standard;
use crate::shaders::Shaders;
use crate::timing::{GpuPassTiming, PassTimer};

pub(crate) const PASS: &str = "ocean-waves";
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WORKGROUP: [u32; 3] = [64, 1, 1];
/// The rows' and columns' shared line: two of 256 vectors.
const SHARED_BYTES: u32 = 2 * 256 * 16;
/// One step's uniforms, at the offset alignment every device takes.
const STEP_STRIDE: u64 = 256;
/// The longest the foam steps in one go, seconds: a longer gap runs its
/// memory through again.
const LONGEST_STEP: f64 = 0.25;
/// The most steps one evaluation takes: the foam's whole memory.
const MAX_STEPS: usize = 96;

/// How the surface remembers its breaking.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Memory {
    /// How fast the slow and the quick memory sink, per second.
    pub sinks: [f32; 2],
    /// How fast the surface water, and the foam on it, drifts, metres per
    /// second along x and z.
    pub drift: [f32; 2],
    /// How long until a crest is forgotten.
    pub seconds: f64,
}

/// One slot's maps, whole and level by level.
struct Slot {
    displacement: wgpu::TextureView,
    foam: wgpu::TextureView,
    columns: wgpu::BindGroup,
    mips: Vec<wgpu::BindGroup>,
    /// The foam step into this slot from the other's.
    foam_step: wgpu::BindGroup,
    /// The time its maps show.
    time: Option<f64>,
}

struct Maps {
    size: u32,
    rows: wgpu::BindGroup,
    gradient: wgpu::TextureView,
    moments: wgpu::TextureView,
    slots: [Slot; 2],
    bytes: u64,
}

pub(crate) struct Waves {
    layouts: [wgpu::BindGroupLayout; 4],
    rows: wgpu::ComputePipeline,
    columns: wgpu::ComputePipeline,
    foam: wgpu::ComputePipeline,
    mips: wgpu::ComputePipeline,
    steps: wgpu::Buffer,
    foam_steps: wgpu::Buffer,
    repeating: wgpu::Sampler,
    maps: Option<Maps>,
    sea: Option<SeaState>,
    /// How far the foam has drifted, metres along x and z.
    drifted: [f64; 2],
    /// The same for the slot drawn now.
    drawn_drift: [f64; 2],
    /// The maps show another sea's waves.
    stale: bool,
    /// The slot the last output frame drew.
    output: usize,
    /// The slot views draw now.
    drawn: usize,
    /// The slot the output frame before this one drew.
    before: usize,
    timer: Option<PassTimer>,
    timed: bool,
    /// Steps the last evaluation took, for the readout: more than one ran
    /// the foam's memory through.
    pub last_steps: u32,
}

/// How far the surface strays from level, where a change of conditions
/// starts and where it goes.
#[derive(Default)]
pub(crate) struct Spread {
    /// The mean square height, m², the mean square slope over both axes,
    /// and the shortest band's part of it.
    ends: [[f64; 3]; 2],
    /// Their waves: what a change starts from, when there is one, and what
    /// it goes to.
    pub tables: Option<(Option<SeaTable>, SeaTable)>,
}

impl Spread {
    /// The standard deviation of the height, metres, `blend` of the way.
    pub fn deviation(&self, blend: f64) -> f64 {
        self.at(0, blend).sqrt()
    }

    /// The mean square slope there.
    pub fn slopes(&self, blend: f64) -> f64 {
        self.at(1, blend)
    }

    /// The shortest band's part of it.
    pub fn shortest_slopes(&self, blend: f64) -> f64 {
        self.at(2, blend)
    }

    fn at(&self, field: usize, blend: f64) -> f64 {
        let [from, to] = self.ends;
        from[field] + (to[field] - from[field]) * blend
    }
}

/// What [`Waves`] draws a sea from: every wave's amplitudes and turns, for
/// transforms of side `size` (64, 128 or 256). It takes tens of milliseconds
/// to work out for a sea in the middle of a change, and no GPU.
pub(crate) struct Amplitudes {
    pub sea: SeaState,
    size: u32,
    /// Where each wave starts from and goes to.
    ends: Vec<[[f32; 2]; 2]>,
    turns: Vec<u32>,
    spread: Spread,
}

impl Amplitudes {
    pub fn new(sea: SeaState, size: u32) -> Self {
        let (from, to) = SeaTable::of_state(&sea, size as usize);
        let start = from.as_ref().unwrap_or(&to);
        Self {
            size,
            ends: (start.bands.iter().zip(&to.bands))
                .flat_map(|(from, to)| from.waves.iter().zip(&to.waves))
                .map(|(from, to)| [*from, *to])
                .collect(),
            turns: (0..BANDS)
                .flat_map(|band| band_turns(sea.sea, band, size as usize))
                .collect(),
            spread: Spread {
                ends: [start, &to].map(|table| {
                    let slopes = slope_variances(table, size);
                    [table.variance(), slopes.iter().sum(), slopes[BANDS - 1]]
                }),
                tables: Some((from, to)),
            },
            sea,
        }
    }
}

/// The mean square slope of each band's waves, both axes together.
fn slope_variances(table: &SeaTable, size: u32) -> [f64; BANDS] {
    let whole = |at: usize| {
        let at = at as i32;
        if at > size as i32 / 2 {
            at - size as i32
        } else {
            at
        }
    };
    let side = size as usize;
    std::array::from_fn(|band| {
        let mut sum = 0.0;
        for (at, wave) in table.bands[band].waves.iter().enumerate() {
            let [kx, kz] = svc_ocean::wavenumber(band, whole(at % side), whole(at / side));
            let square = f64::from(wave[0]).powi(2) + f64::from(wave[1]).powi(2);
            sum += 0.5 * square * (kx * kx + kz * kz);
        }
        sum
    })
}

/// The maps a view samples.
pub(crate) struct Surface<'a> {
    pub displacement: &'a wgpu::TextureView,
    pub previous: &'a wgpu::TextureView,
    pub gradient: &'a wgpu::TextureView,
    pub moments: &'a wgpu::TextureView,
    pub foam: &'a wgpu::TextureView,
    /// Where the foam's texels lie, metres from where the waves' do.
    pub drifted: [f64; 2],
    /// Which slots these are: the same key draws the same textures.
    pub key: (usize, usize),
}

impl Waves {
    /// Why the device cannot evaluate the waves.
    pub fn refusal(gpu: &Gpu) -> Option<String> {
        gpu.compute_refusal(WORKGROUP, SHARED_BYTES)
    }

    pub fn new(gpu: &Gpu, shaders: &mut Shaders) -> Self {
        let device = &gpu.device;
        let buffer = |binding, ty, dynamic| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let uniform = wgpu::BufferBindingType::Uniform;
        let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
        let read = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let write = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: FORMAT,
                view_dimension: wgpu::TextureViewDimension::D2Array,
            },
            count: None,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let layouts = [
            layout(
                "render-wgpu ocean rows",
                &[
                    buffer(0, uniform, true),
                    buffer(1, storage(true), false),
                    buffer(2, storage(true), false),
                    buffer(3, storage(false), false),
                ],
            ),
            layout("render-wgpu ocean columns", &[write(0), write(1), write(2)]),
            layout(
                "render-wgpu ocean foam",
                &[
                    buffer(0, uniform, true),
                    read(1),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    read(3),
                    write(4),
                ],
            ),
            layout(
                "render-wgpu ocean mips",
                &[
                    read(0),
                    read(1),
                    read(2),
                    read(3),
                    write(4),
                    write(5),
                    write(6),
                    write(7),
                ],
            ),
        ];
        let [rows_layout, columns_layout, foam_layout, mips_layout] = &layouts;
        let mut module = |entry| standard(shaders.module(device, entry, Features::default()));
        let waves = module(Entry::OceanWaves);
        let foam = module(Entry::OceanFoam);
        let mips = module(Entry::OceanMips);
        let pipeline = |entry_point, module, groups: &[Option<&wgpu::BindGroupLayout>]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry_point),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry_point),
                layout: Some(&layout),
                module,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let steps = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: STEP_STRIDE * MAX_STEPS as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            rows: pipeline("cs_rows", &waves, &[Some(rows_layout)]),
            columns: pipeline(
                "cs_columns",
                &waves,
                &[Some(rows_layout), Some(columns_layout)],
            ),
            foam: pipeline("cs_foam", &foam, &[Some(foam_layout)]),
            mips: pipeline("cs_mip", &mips, &[Some(mips_layout)]),
            steps: steps("render-wgpu ocean steps"),
            foam_steps: steps("render-wgpu ocean foam steps"),
            repeating: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu ocean foam"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            layouts,
            maps: None,
            sea: None,
            drifted: [0.0; 2],
            drawn_drift: [0.0; 2],
            stale: false,
            output: 0,
            drawn: 0,
            before: 0,
            timer: PassTimer::new(gpu, PASS),
            timed: false,
            last_steps: 0,
        }
    }

    /// Evaluate the sea of `amplitudes` from now on. Maps of the same size
    /// are kept, and the foam on them: a sea that rises carries its foam
    /// along.
    pub fn set_sea(&mut self, gpu: &Gpu, amplitudes: Amplitudes) -> Spread {
        use wgpu::util::DeviceExt as _;
        let Amplitudes {
            sea,
            size,
            ends,
            turns,
            spread,
        } = amplitudes;
        let device = &gpu.device;
        let texels = u64::from(size).pow(2) * BANDS as u64;
        let init = |label, contents: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let initial = init("render-wgpu ocean amplitudes", bytemuck::cast_slice(&ends));
        let frequency = init("render-wgpu ocean turns", bytemuck::cast_slice(&turns));
        self.sea = Some(sea);
        let work = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu ocean rows"),
            size: texels * 32,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let step = |buffer| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: wgpu::BufferSize::new(STEP_STRIDE),
            })
        };
        let rows = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu ocean rows"),
            layout: &self.layouts[0],
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: step(&self.steps),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: initial.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: frequency.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: work.as_entire_binding(),
                },
            ],
        });
        if let Some(maps) = self.maps.as_mut().filter(|maps| maps.size == size) {
            maps.rows = rows;
            self.stale = true;
            return spread;
        }
        let levels = size.ilog2() + 1;
        let map = |label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: BANDS as u32,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let whole = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let level = |texture: &wgpu::Texture, level| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let group = |label, layout, views: &[wgpu::TextureView]| {
            let entries: Vec<_> = views
                .iter()
                .enumerate()
                .map(|(binding, view)| wgpu::BindGroupEntry {
                    binding: binding as u32,
                    resource: wgpu::BindingResource::TextureView(view),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &entries,
            })
        };
        let gradient = map("render-wgpu ocean gradient");
        let moments = map("render-wgpu ocean moments");
        let foams = [(); 2].map(|()| map("render-wgpu ocean foam"));
        let slots = [0, 1].map(|index: usize| {
            let displacement = map("render-wgpu ocean displacement");
            let foam = &foams[index];
            Slot {
                columns: group(
                    "render-wgpu ocean columns",
                    &self.layouts[1],
                    &[
                        level(&displacement, 0),
                        level(&gradient, 0),
                        level(&moments, 0),
                    ],
                ),
                mips: (1..levels)
                    .map(|to| {
                        let from = to - 1;
                        group(
                            "render-wgpu ocean mips",
                            &self.layouts[3],
                            &[
                                level(&displacement, from),
                                level(&gradient, from),
                                level(&moments, from),
                                level(foam, from),
                                level(&displacement, to),
                                level(&gradient, to),
                                level(&moments, to),
                                level(foam, to),
                            ],
                        )
                    })
                    .collect(),
                foam_step: device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu ocean foam"),
                    layout: &self.layouts[2],
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: step(&self.foam_steps),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&level(&gradient, 0)),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.repeating),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&level(
                                &foams[1 - index],
                                0,
                            )),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::TextureView(&level(foam, 0)),
                        },
                    ],
                }),
                foam: whole(foam),
                displacement: whole(&displacement),
                time: None,
            }
        });
        // Six maps of 8 bytes a texel with their mips, the rows, and the
        // spectrum.
        let mapped: u64 = (0..levels)
            .map(|level| u64::from((size >> level).max(1)).pow(2))
            .sum();
        self.maps = Some(Maps {
            size,
            rows,
            gradient: whole(&gradient),
            moments: whole(&moments),
            slots,
            bytes: 6 * 8 * mapped * BANDS as u64 + texels * (32 + 16 + 4),
        });
        (self.output, self.drawn, self.before) = (0, 0, 0);
        self.stale = false;
        spread
    }

    pub fn clear(&mut self) {
        self.maps = None;
        self.sea = None;
    }

    /// Before an output frame's views: what it moves from.
    pub fn begin_frame(&mut self, gpu: &Gpu) {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        self.before = self.output;
    }

    /// Bring the maps to `time` in `encoder`, as the foam `memory` runs.
    /// Nothing to do when they show it.
    pub fn evaluate(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        time: f64,
        memory: &Memory,
        reading: bool,
    ) {
        let (Some(maps), Some(sea)) = (&mut self.maps, &self.sea) else {
            return;
        };
        if !self.stale && maps.slots[self.drawn].time == Some(time) {
            if !reading && self.output != self.drawn {
                // A reading came first; its maps are the output's too.
                self.output = self.drawn;
                self.drifted = self.drawn_drift;
            }
            return;
        }
        self.stale = false;
        let into = 1 - self.output;
        // The foam goes on from the last output's, or, when that lies too
        // far off, from none, its memory before.
        let gap = maps.slots[self.output].time.map(|last| time - last);
        let follows = gap.is_some_and(|gap| (0.0..=LONGEST_STEP).contains(&gap));
        let (steps, seconds) = match gap {
            Some(gap) if follows => (1, gap),
            _ => {
                let steps = ((memory.seconds / LONGEST_STEP).ceil() as usize).clamp(1, MAX_STEPS);
                (steps, memory.seconds / steps as f64)
            }
        };
        let first = time - seconds * (steps - 1) as f64;
        let stride = STEP_STRIDE as usize / 4;
        let mut waves = vec![0u32; stride * steps];
        let mut foams = vec![0f32; stride * steps];
        // The foam rides on; run through again, it lies where today's drift
        // since time 0 has taken it, as in every renderer of a steady wind.
        let base: [f64; 2] = if follows {
            self.drifted
        } else {
            memory.drift.map(|speed| f64::from(speed) * time)
        };
        let ahead = if follows { seconds } else { 0.0 };
        let moved = |by: f64| -> [f64; 2] {
            std::array::from_fn(|axis| base[axis] + f64::from(memory.drift[axis]) * by)
        };
        for step in 0..steps {
            let at = stride * step;
            let time = first + seconds * step as f64;
            waves[at] = maps.size;
            waves[at + 1] = maps.size.ilog2();
            waves[at + 4] = time32(time);
            for (to, value) in [sea.blend(time), sea.chop(time), sea.sea.depth]
                .iter()
                .enumerate()
            {
                waves[at + 5 + to] = (*value as f32).to_bits();
            }
            let drifted = moved(ahead - seconds * (steps - 1 - step) as f64);
            for (band, patch) in PATCH.iter().enumerate() {
                waves[at + 8 + 4 * band] = (*patch as f32).to_bits();
                let [x, z] = drifted.map(|metres| (metres / patch).rem_euclid(1.0) as f32);
                // A run-through starts from nothing remembered.
                let forget = if step == 0 && !follows { 1e4 } else { 0.0 };
                foams[at + 4 * band..][..4].copy_from_slice(&[
                    x,
                    z,
                    memory.sinks[0] * seconds as f32 + forget,
                    memory.sinks[1] * seconds as f32 + forget,
                ]);
            }
        }
        gpu.queue
            .write_buffer(&self.steps, 0, bytemuck::cast_slice(&waves));
        gpu.queue
            .write_buffer(&self.foam_steps, 0, bytemuck::cast_slice(&foams));
        let bands = BANDS as u32;
        // A run-through costs many frames' waves and comes first of all, when
        // it may be the only frame timed for a long while (`timing.rs`).
        self.timed = steps == 1;
        let timer = self.timer.as_ref().filter(|_| self.timed);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ocean waves"),
                timestamp_writes: timer.and_then(PassTimer::compute_writes),
            });
            for step in 0..steps {
                let offset = [(STEP_STRIDE * step as u64) as u32];
                // The steps take turns between the slots, so the last ends
                // in `into`.
                let slot = if (steps - 1 - step) % 2 == 0 {
                    into
                } else {
                    1 - into
                };
                pass.set_pipeline(&self.rows);
                pass.set_bind_group(0, &maps.rows, &offset);
                pass.dispatch_workgroups(maps.size, bands, 1);
                pass.set_pipeline(&self.columns);
                pass.set_bind_group(1, &maps.slots[slot].columns, &[]);
                pass.dispatch_workgroups(maps.size, bands, 1);
                pass.set_pipeline(&self.foam);
                pass.set_bind_group(0, &maps.slots[slot].foam_step, &offset);
                let groups = maps.size.div_ceil(8);
                pass.dispatch_workgroups(groups, groups, bands);
            }
            pass.set_pipeline(&self.mips);
            for (level, group) in maps.slots[into].mips.iter().enumerate() {
                let groups = (maps.size >> (level + 1)).max(1).div_ceil(8);
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(groups, groups, bands);
            }
        }
        if let Some(timer) = self.timer.as_mut().filter(|_| self.timed) {
            timer.resolve(encoder);
        }
        self.last_steps = steps as u32;
        maps.slots[into].time = Some(time);
        if steps > 1 {
            // The run-through used the other slot's maps too.
            maps.slots[1 - into].time = None;
            self.before = into;
        }
        self.drawn = into;
        self.drawn_drift = moved(ahead);
        if !reading {
            self.output = into;
            self.drifted = self.drawn_drift;
        }
    }

    /// After the encoder an evaluation went into was submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = self.timer.as_mut().filter(|_| self.timed) {
            timer.submitted();
        }
        self.timed = false;
    }

    /// The maps the views draw with, after `evaluate`.
    pub fn surface(&self) -> Option<Surface<'_>> {
        let maps = self.maps.as_ref()?;
        // Only an output has a frame before it to have moved from.
        let before = if self.drawn == self.output {
            self.before
        } else {
            self.drawn
        };
        Some(Surface {
            displacement: &maps.slots[self.drawn].displacement,
            previous: &maps.slots[before].displacement,
            gradient: &maps.gradient,
            moments: &maps.moments,
            foam: &maps.slots[self.drawn].foam,
            drifted: self.drawn_drift,
            key: (self.drawn, before),
        })
    }

    /// What the maps, the spectrum and the transform's rows take.
    pub fn bytes(&self) -> u64 {
        self.maps.as_ref().map_or(0, |maps| maps.bytes)
    }

    /// The maps' side, texels.
    pub fn size(&self) -> u32 {
        self.maps.as_ref().map_or(0, |maps| maps.size)
    }

    pub fn timing(&self) -> GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use svc_ocean::{
        direct, orbit_width,
        reference::{self, PLACES, SHARED_SEA, TIMES},
        table::lattice,
        wrap, Motion, SeaConditions,
    };

    fn half(bits: u16) -> f32 {
        let sign = if bits >> 15 == 1 { -1.0 } else { 1.0 };
        let exponent = i32::from(bits >> 10 & 31);
        let mantissa = f32::from(bits & 1023);
        sign * match exponent {
            0 => mantissa * 2f32.powi(-24),
            _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
        }
    }

    /// A map's texels at `level`, band by band.
    fn read(gpu: &Gpu, view: &wgpu::TextureView, level: u32) -> Vec<[f32; 4]> {
        let side = (view.texture().width() >> level).max(1);
        let row = (side * 8).next_multiple_of(256);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * side) * BANDS as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: view.texture(),
                mip_level: level,
                origin: Default::default(),
                aspect: Default::default(),
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(side),
                },
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: BANDS as u32,
            },
        );
        gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        assert!(gpu.wait());
        let mapped = buffer.slice(..).get_mapped_range().expect("mapped");
        mapped
            .chunks(row as usize)
            .flat_map(|bytes| {
                let halves: &[u16] = bytemuck::cast_slice(&bytes[..(side * 8) as usize]);
                halves
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|texel| texel.map(half))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn evaluate(waves: &mut Waves, gpu: &Gpu, time: f64, memory: &Memory, reading: bool) {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        waves.evaluate(gpu, &mut encoder, time, memory, reading);
        gpu.queue.submit([encoder.finish()]);
        waves.submitted();
    }

    const STILL: Memory = Memory {
        sinks: [0.1, 0.5],
        drift: [0.0, 0.0],
        seconds: 6.0,
    };

    /// A motion in the maps' order, without its velocity.
    fn fields(motion: &Motion) -> [f64; 8] {
        let [x, y, z] = motion.displacement;
        let [xx, zz, xz] = motion.squeeze;
        [x, y, z, xz, motion.slope[0], motion.slope[1], xx, zz]
    }

    /// What the maps hold at the texel of `band` nearest `q`, and the place
    /// in the sea that texel is.
    fn texel(
        maps: &[Vec<[f32; 4]>; 2],
        size: u32,
        band: usize,
        q: [f64; 2],
    ) -> ([f64; 2], [f64; 8]) {
        let step = PATCH[band] / f64::from(size);
        let [i, j] = wrap(band, q).map(|v| (v / step).round() as usize % size as usize);
        let index = (band * size as usize + j) * size as usize + i;
        let mut fields = [0.0; 8];
        for (field, value) in fields
            .iter_mut()
            .zip(maps[0][index].iter().chain(&maps[1][index]))
        {
            *field = f64::from(*value);
        }
        ([i as f64 * step, j as f64 * step], fields)
    }

    /// Both maps of the drawn surface.
    fn drawn(gpu: &Gpu, waves: &Waves) -> [Vec<[f32; 4]>; 2] {
        let surface = waves.surface().expect("a sea");
        [surface.displacement, surface.gradient].map(|map| read(gpu, map, 0))
    }

    /// The transform at every size is `svc-ocean`'s own sum of the waves it
    /// was given, at every place and time both observers are held to.
    #[test]
    fn the_transform_is_the_sum_of_the_seas_waves() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut shaders = Shaders::new();
        let mut waves = Waves::new(&gpu, &mut shaders);
        let sea = SeaState::new(SHARED_SEA, reference::shared_conditions());
        for size in [64, 128, 256] {
            let table = SeaTable::new(SHARED_SEA, &sea.to, size as usize);
            waves.set_sea(&gpu, Amplitudes::new(sea.clone(), size));
            for time in TIMES {
                evaluate(&mut waves, &gpu, time, &STILL, false);
                let maps = drawn(&gpu, &waves);
                for band in 0..BANDS {
                    let expected: Vec<_> = PLACES
                        .iter()
                        .map(|place| {
                            let (q, drawn) = texel(&maps, size, band, *place);
                            let summed = direct::band(
                                &table,
                                band,
                                SHARED_SEA.depth,
                                sea.to.chop,
                                svc_ocean::reach(size as usize),
                                q,
                                time,
                            );
                            (fields(&summed), drawn)
                        })
                        .collect();
                    for field in 0..8 {
                        let largest = expected
                            .iter()
                            .map(|(summed, _)| summed[field].abs())
                            .fold(0.0, f64::max);
                        for (summed, drawn) in &expected {
                            assert!(
                                (summed[field] - drawn[field]).abs() <= 0.004 * largest + 1e-5,
                                "size {size}, time {time}, band {band}, field {field}: {} for {}",
                                drawn[field],
                                summed[field]
                            );
                        }
                    }
                }
            }
        }
    }

    /// Gameplay's evaluator and the drawn maps show one sea: the same waves at
    /// the same places and times, each worked out on its own. They are
    /// compared at the maps' own texels, whose size holds just the waves both
    /// have. The maps hold no velocity: it is how far the drawn water moves
    /// between two moments about the time.
    #[test]
    fn gameplay_and_the_picture_have_one_sea() {
        use svc_ocean::{surface::first_keyframe, waves::Workspace, Moment, SeaWaves};
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut waves = Waves::new(&gpu, &mut Shaders::new());
        let sea = SeaState::new(SHARED_SEA, reference::shared_conditions());
        let size = 128;
        assert_eq!(svc_ocean::reach(size as usize), svc_ocean::SHARED_REACH);
        waves.set_sea(&gpu, Amplitudes::new(sea.clone(), size));
        let evaluator = SeaWaves::new(&sea);
        let mut work = Workspace::default();
        const BESIDE: f64 = 1.0 / 32.0;
        let (mut squares, mut most, mut count) = ([0.0; 3], [0.0_f64; 3], 0.0);
        for time in TIMES {
            let [before, maps, after] = [-BESIDE, 0.0, BESIDE].map(|beside| {
                evaluate(&mut waves, &gpu, time + beside, &STILL, false);
                drawn(&gpu, &waves)
            });
            let first = first_keyframe(time);
            let frames = std::array::from_fn(|i| {
                std::sync::Arc::new(evaluator.keyframe(first + i as i64, &mut work))
            });
            let moment = Moment::new(&sea, None, time, frames);
            for place in PLACES {
                for step in 0..32 {
                    let place = [
                        place[0] + f64::from(step % 8) * 5.3,
                        place[1] + f64::from(step / 8) * 7.9,
                    ];
                    // Each band at its texel nearest the place, all summed.
                    let (mut apart, mut faster) = ([0.0; 8], [0.0; 3]);
                    for band in 0..BANDS {
                        let (q, drawn) = texel(&maps, size, band, place);
                        let [from, to] =
                            [&before, &after].map(|maps| texel(maps, size, band, place).1);
                        let motion = moment.band(band, q);
                        let read = fields(&motion);
                        for field in 0..8 {
                            apart[field] += read[field] - drawn[field];
                        }
                        for axis in 0..3 {
                            faster[axis] +=
                                motion.velocity[axis] - (to[axis] - from[axis]) / (2.0 * BESIDE);
                        }
                    }
                    let length = |values: &[f64]| values.iter().map(|v| v * v).sum::<f64>().sqrt();
                    let errors = [length(&apart[..3]), length(&apart[4..6]), length(&faster)];
                    for (i, error) in errors.into_iter().enumerate() {
                        squares[i] += error * error;
                        most[i] = most[i].max(error);
                    }
                    count += 1.0;
                }
            }
        }
        let [place, slope, speed] = squares.map(|sum| (sum / count).sqrt());
        println!(
            "CPU against {} at {count} places, rms and most: surface {place:.4}, {:.4} m; slope {slope:.4}, {:.4}; velocity {speed:.4}, {:.4} m/s",
            gpu.adapter.get_info().name,
            most[0],
            most[1],
            most[2]
        );
        // Of a sea 5.7 m high.
        assert!(place < 0.015 && most[0] < 0.05, "{place} {most:?}");
        assert!(slope < 0.006 && speed < 0.05, "{slope} {speed}");
    }

    /// The waves only the picture has, where its maps are finer than
    /// gameplay's: ripples to look at, too low for a boat to miss.
    #[test]
    fn a_finer_picture_adds_ripples_and_moves_no_wave() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut waves = Waves::new(&gpu, &mut Shaders::new());
        let sea = SeaState::new(SHARED_SEA, reference::shared_conditions());
        let [shared, finer] = [128, 256].map(|size| {
            waves.set_sea(&gpu, Amplitudes::new(sea.clone(), size));
            evaluate(&mut waves, &gpu, TIMES[1], &STILL, false);
            drawn(&gpu, &waves)
        });
        let (mut height, mut slope, mut count) = (0.0, 0.0, 0.0);
        for j in 0..128 {
            for i in 0..128 {
                let mut apart = [0.0; 8];
                for (band, patch) in PATCH.into_iter().enumerate() {
                    let step = patch / 128.0;
                    let q = [f64::from(i) * step, f64::from(j) * step];
                    // Every second texel of the finer map is one of the other's.
                    let (_, more) = texel(&finer, 256, band, q);
                    let (_, less) = texel(&shared, 128, band, q);
                    for field in 0..8 {
                        apart[field] += more[field] - less[field];
                    }
                }
                height += apart[1] * apart[1];
                slope += apart[4] * apart[4] + apart[5] * apart[5];
                count += 1.0;
            }
        }
        let [height, slope] = [height, slope].map(|sum: f64| (sum / count).sqrt());
        println!("the picture's own ripples: {height:.4} m rms, slope {slope:.4} rms");
        assert!(height > 0.0 && height < 0.02, "{height}");
    }

    /// Halfway through a change of conditions, and where the chop is not 1,
    /// every wave stands between its two amplitudes.
    #[test]
    fn a_change_of_conditions_moves_the_amplitudes() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut waves = Waves::new(&gpu, &mut Shaders::new());
        let mut sea = SeaState::new(SHARED_SEA, SeaConditions::open_swell());
        assert!(sea.change(
            SeaConditions {
                chop: 1.4,
                ..SeaConditions::rough_sea()
            },
            50.0,
            20.0,
        ));
        waves.set_sea(&gpu, Amplitudes::new(sea.clone(), 64));
        let time = 58.0;
        evaluate(&mut waves, &gpu, time, &STILL, false);
        let maps = drawn(&gpu, &waves);
        let (from, to) = SeaTable::of_state(&sea, 64);
        let from = from.expect("a change");
        for band in 0..BANDS {
            let sum = |table| {
                let (q, drawn) = texel(&maps, 64, band, PLACES[3]);
                let summed = direct::band(
                    table,
                    band,
                    SHARED_SEA.depth,
                    sea.chop(time),
                    svc_ocean::reach(64),
                    q,
                    time,
                );
                (fields(&summed), drawn)
            };
            let ((from, drawn), (to, _)) = (sum(&from), sum(&to));
            let blend = sea.blend(time);
            for field in 0..8 {
                let expected = from[field] + (to[field] - from[field]) * blend;
                let scale = from[field].abs().max(to[field].abs());
                assert!(
                    (expected - drawn[field]).abs() <= 0.005 * scale + 1e-4,
                    "band {band}, field {field}: {} for {expected}",
                    drawn[field]
                );
            }
        }
    }

    /// The last mips say what a whole patch is: level, with the slopes'
    /// mean square.
    #[test]
    fn the_last_mip_holds_the_patchs_mean_square_slope() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut waves = Waves::new(&gpu, &mut Shaders::new());
        let sea = SeaState::new(SHARED_SEA, reference::shared_conditions());
        waves.set_sea(&gpu, Amplitudes::new(sea.clone(), 128));
        evaluate(&mut waves, &gpu, 3.0, &STILL, false);
        let surface = waves.surface().expect("a sea");
        let level = 7;
        for (band, mean) in read(&gpu, surface.displacement, level).iter().enumerate() {
            assert!(mean[1].abs() < 5e-3, "band {band} is level: {mean:?}");
        }
        let texels = read(&gpu, surface.gradient, 0);
        let moments = read(&gpu, surface.moments, level);
        for (texels, mean) in texels.chunks(128 * 128).zip(&moments) {
            let square = |field: usize| {
                texels
                    .iter()
                    .map(|t| f64::from(t[field]).powi(2))
                    .sum::<f64>()
                    / texels.len() as f64
            };
            for (field, mean) in mean[..2].iter().enumerate() {
                let expected = square(field);
                assert!(
                    (f64::from(*mean) - expected).abs() < 0.01 * expected + 1e-6,
                    "{mean} for {expected}"
                );
            }
        }
    }

    /// A renderer that starts mid-voyage, and one whose time jumped there,
    /// find the foam the running one has; a reading between its frames and
    /// a second view at one time change nothing.
    #[test]
    fn the_foam_is_found_again() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut shaders = Shaders::new();
        let sea = SeaState::new(SHARED_SEA, reference::shared_conditions());
        let new = |shaders: &mut Shaders| {
            let mut waves = Waves::new(&gpu, shaders);
            waves.set_sea(&gpu, Amplitudes::new(sea.clone(), 64));
            waves
        };
        let foam = |waves: &Waves| read(&gpu, waves.surface().expect("a sea").foam, 0);
        let (start, end) = (100.0, 109.0);
        let steps = 270;
        let at = |step: i32| start + (end - start) * f64::from(step) / f64::from(steps);
        let mut running = new(&mut shaders);
        let mut read_too = new(&mut shaders);
        for step in 0..=steps {
            evaluate(&mut running, &gpu, at(step), &STILL, false);
            evaluate(&mut read_too, &gpu, at(step), &STILL, false);
            // A second view, a reading now, and one a little later.
            evaluate(&mut read_too, &gpu, at(step), &STILL, false);
            evaluate(&mut read_too, &gpu, at(step), &STILL, true);
            evaluate(&mut read_too, &gpu, at(step) + 0.01, &STILL, true);
        }
        evaluate(&mut read_too, &gpu, end, &STILL, true);
        let mut joined = new(&mut shaders);
        evaluate(&mut joined, &gpu, end, &STILL, false);
        let mut jumped = new(&mut shaders);
        evaluate(&mut jumped, &gpu, 5_000.0, &STILL, false);
        evaluate(&mut jumped, &gpu, end, &STILL, false);

        let kept = foam(&running);
        // Their squares are taken before the maps round, once more for the
        // reading that ends the other.
        let squeezes = |foam: &[[f32; 4]]| foam.iter().map(|t| [t[0], t[1]]).collect::<Vec<_>>();
        assert!(
            squeezes(&kept) == squeezes(&foam(&read_too)),
            "readings age no foam"
        );
        // The slow memory, summed over the bands' largest texels.
        for (name, other) in [("joined", foam(&joined)), ("jumped", foam(&jumped))] {
            for band in 0..BANDS {
                let texels = band * 64 * 64..(band + 1) * 64 * 64;
                let mean = |of: &dyn Fn(usize) -> f32| {
                    texels.clone().map(|at| f64::from(of(at))).sum::<f64>() / (64.0 * 64.0)
                };
                let off = mean(&|at| (kept[at][0] - other[at][0]).abs());
                let scale = mean(&|at| kept[at][0].abs());
                assert!(
                    off < 0.1 * scale,
                    "{name}, band {band}: off by {off} of {scale}"
                );
            }
        }
    }

    /// The foam rides the drifting water: a crest's foam stays with it.
    #[test]
    fn the_foam_drifts_without_blurring() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut waves = Waves::new(&gpu, &mut Shaders::new());
        waves.set_sea(
            &gpu,
            Amplitudes::new(
                SeaState::new(SHARED_SEA, reference::shared_conditions()),
                64,
            ),
        );
        let memory = Memory {
            sinks: [0.0, 1.0],
            drift: [0.6, -0.2],
            seconds: 1.0,
        };
        for step in 0..60 {
            evaluate(
                &mut waves,
                &gpu,
                10.0 + f64::from(step) * 0.05,
                &memory,
                false,
            );
        }
        let drifted = waves.surface().expect("a sea").drifted;
        // By the clock, so whoever joins finds it there.
        let end = 10.0 + 59.0 * 0.05;
        assert!((drifted[0] - 0.6 * end).abs() < 1e-6, "{drifted:?}");
        assert!((drifted[1] + 0.2 * end).abs() < 1e-6, "{drifted:?}");
    }

    /// The shader's orbits widen as `svc-ocean` says they do in shallow
    /// seas, which the shared sea's depth hardly tries.
    #[test]
    fn a_shallow_seas_orbits_are_wide() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut waves = Waves::new(&gpu, &mut Shaders::new());
        let shallow = svc_ocean::Sea {
            seed: 3,
            depth: 2.5,
        };
        let sea = SeaState::new(shallow, SeaConditions::open_swell());
        assert!(lattice(4).any(|_| orbit_width(svc_ocean::wavenumber(0, 4, 0)[0], 2.5) > 10.0));
        waves.set_sea(&gpu, Amplitudes::new(sea.clone(), 128));
        evaluate(&mut waves, &gpu, 77.0, &STILL, false);
        let maps = drawn(&gpu, &waves);
        let table = SeaTable::new(shallow, &sea.to, 128);
        for band in 0..BANDS {
            let (q, drawn) = texel(&maps, 128, band, PLACES[2]);
            let summed = fields(&direct::band(&table, band, 2.5, 1.0, 42, q, 77.0));
            for (field, (drawn, summed)) in drawn.iter().zip(summed).enumerate() {
                assert!(
                    (drawn - summed).abs() <= 0.01 * summed.abs() + 2e-3,
                    "band {band}, field {field}: {drawn} for {summed}"
                );
            }
        }
    }
}
