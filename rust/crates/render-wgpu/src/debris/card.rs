//! The debris on the graphics card: the pool, the bricks it bounces off, and
//! the rows its pieces are drawn from.

use wgpu::util::DeviceExt;

use super::ground::{GRID_FLOATS, MOST_BRICKS, MOST_GRIDS, MOST_PLACES};
use super::{
    Debris, BATCH_FLOATS, LONGEST_STEP, MOST_BATCHES, MOST_PIECES, MOST_STEPS, PIECE_WORDS,
};
use crate::cube_pages::CubeRanges;
use crate::frame::storage_buffer;
use crate::gpu::Gpu;
use crate::particles::{
    buffer, entry, layout, slot_entry, Air, Binding, SLOT, STORAGE, SURROUNDINGS,
};
use crate::tables::PART_ROW_FLOATS;
use crate::timing::PassTimer;
use render_presentation::DEBRIS_BRICK_WORDS;

const STEP_BYTES: u64 = 3 * 16;
const PIECE_BYTES: u64 = PIECE_WORDS as u64 * 4;
const GROUP: u32 = 64;
/// A bit for each place there may be.
const GOING_BYTES: u64 = MOST_PIECES as u64 / 8;

const STEP_TIMER: &str = "debris-steps";
const DRAW_TIMER: &str = "debris";

/// What moves the pieces and writes their rows (`debris.wgsl` `cs_step`).
pub(crate) struct Kernel {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
}

impl Kernel {
    pub fn new(device: &wgpu::Device, module: &wgpu::ShaderModule) -> Self {
        use Binding::{Read, Slots, Uniform, Write};
        let own = [
            (0, Slots),
            (1, Write),
            (2, Read),
            (3, Read),
            (4, Read),
            (5, Read),
            (6, Write),
            (7, Write),
            (8, Uniform),
        ];
        let label = "render-wgpu debris step";
        let layout = layout(device, label, &[&own[..], &SURROUNDINGS].concat());
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                }),
            ),
            module,
            entry_point: Some("cs_step"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { layout, pipeline }
    }
}

pub(crate) struct Card {
    steps: wgpu::Buffer,
    /// Which places' pieces are to go, a bit each.
    going: wgpu::Buffer,
    pieces: wgpu::Buffer,
    batches: wgpu::Buffer,
    grids: wgpu::Buffer,
    bricks: wgpu::Buffer,
    cells: wgpu::Buffer,
    /// Rows as the world's parts have them, their models the frame before,
    /// and which a draw's instances are: each its own.
    pub parts: wgpu::Buffer,
    pub previous: wgpu::Buffer,
    pub instances: wgpu::Buffer,
    /// One cube, by the quarter turns of its cell.
    pub cubes: [CubeRanges; 4],
    /// Where the cubes' faces were when the batches were last written.
    faces: [u32; 4],
    grid_count: u32,
    places: u32,
    /// What the world's pipelines and the depth passes' read beside a
    /// material, but with the debris's rows for the parts'.
    pub frame: Option<wgpu::BindGroup>,
    pub caster: Option<wgpu::BindGroup>,
    step_timer: Option<PassTimer>,
    pub draw_timer: Option<PassTimer>,
}

impl Card {
    /// `most` pieces, drawn from `cubes`.
    pub fn new(gpu: &Gpu, most: u32, cubes: [CubeRanges; 4]) -> Self {
        let device = &gpu.device;
        let most_bytes = |each: u64| u64::from(most) * each;
        let storage = |label, bytes| storage_buffer(device, label, bytes);
        let own: Vec<u32> = (0..most).collect();
        Self {
            steps: buffer(
                device,
                "render-wgpu debris step",
                SLOT * MOST_STEPS as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            going: buffer(
                device,
                "render-wgpu debris that goes",
                GOING_BYTES,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            pieces: buffer(
                device,
                "render-wgpu debris",
                most_bytes(PIECE_BYTES),
                STORAGE | wgpu::BufferUsages::COPY_SRC,
            ),
            batches: storage(
                "render-wgpu debris batches",
                u64::from(MOST_BATCHES) * BATCH_FLOATS as u64 * 4,
            ),
            grids: storage(
                "render-wgpu debris grids",
                (MOST_GRIDS * GRID_FLOATS * 4) as u64,
            ),
            bricks: storage("render-wgpu debris bricks", MOST_PLACES as u64 * 16),
            cells: storage(
                "render-wgpu debris cells",
                u64::from(MOST_BRICKS) * DEBRIS_BRICK_WORDS as u64 * 4,
            ),
            parts: storage(
                "render-wgpu debris rows",
                most_bytes(PART_ROW_FLOATS as u64 * 4),
            ),
            previous: storage("render-wgpu debris before", most_bytes(64)),
            instances: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("render-wgpu debris instances"),
                contents: bytemuck::cast_slice(&own),
                usage: STORAGE,
            }),
            cubes,
            faces: [u32::MAX; 4],
            grid_count: 0,
            places: 1,
            frame: None,
            caster: None,
            step_timer: PassTimer::new(gpu, STEP_TIMER),
            draw_timer: PassTimer::new(gpu, DRAW_TIMER),
        }
    }

    /// Take the times of the last frame timed.
    pub fn begin_frame(&mut self, gpu: &Gpu) {
        for timer in [&mut self.step_timer, &mut self.draw_timer]
            .into_iter()
            .flatten()
        {
            timer.collect(gpu);
        }
    }

    /// After the view that drew the pieces was submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.draw_timer {
            timer.submitted();
        }
    }

    pub fn timings(&self) -> [crate::timing::GpuPassTiming; 2] {
        [
            (&self.step_timer, STEP_TIMER),
            (&self.draw_timer, DRAW_TIMER),
        ]
        .map(|(timer, pass)| match timer {
            Some(timer) => timer.readout(),
            None => crate::timing::untimed(pass),
        })
    }

    /// The pieces' words as the card holds them, waited for; none on a device
    /// that refuses reading back.
    pub fn read(&self, gpu: &Gpu) -> Option<Vec<u32>> {
        crate::particles::read_words(gpu, &self.pieces)
    }
}

impl Debris {
    /// Move the pieces by the time that waits and write their rows, in a
    /// submission of its own. `particles` has the step's kernel, and what the
    /// scene drew.
    pub fn flush(&mut self, gpu: &Gpu, particles: &crate::particles::Card, air: &Air) {
        let clock = self.clock;
        while let Some(over) = self.lots.iter().position(|lot| lot.ends <= clock) {
            self.end_lot(over);
        }
        let Some(card) = self.card.as_mut().filter(|_| !self.lots.is_empty()) else {
            (self.waits, self.shift, self.moved) = (0.0, glam::Vec3::ZERO, false);
            self.hurry = Default::default();
            self.born.clear();
            return;
        };
        let faces = [0, 1, 2, 3].map(|turns| card.cubes[turns].page.first());
        let refaced = faces != card.faces;
        let seconds = std::mem::take(&mut self.waits);
        let shift = std::mem::take(&mut self.shift);
        let moves = seconds > 0.0 || !self.born.is_empty() || shift != glam::Vec3::ZERO;
        if !(moves || std::mem::take(&mut self.moved) || refaced || self.rebatched) {
            return;
        }
        self.moved = moves;
        let queue = &gpu.queue;
        for born in self.born.drain(..) {
            let at = u64::from(born.first) * PIECE_BYTES;
            queue.write_buffer(&card.pieces, at, bytemuck::cast_slice(&born.words));
        }
        if std::mem::take(&mut self.rebatched) || refaced {
            card.faces = faces;
            let mut rows = Vec::with_capacity(self.batches.len() * BATCH_FLOATS);
            for batch in &self.batches {
                let Some(batch) = batch else {
                    rows.extend([0.0; BATCH_FLOATS]);
                    continue;
                };
                let look = batch.look.drawn(&self.drawable);
                let ([r, g, b], [x, y, z]) = (look.emission, batch.gravity);
                let page = faces[usize::from(look.descriptor.turns & 3)];
                rows.extend(look.color);
                rows.extend([r, g, b, 0.0]);
                rows.extend([x, y, z, look.descriptor.restitution]);
                rows.extend([look.descriptor.friction, 0.0, 0.0, 0.0]);
                rows.extend([f32::from_bits(page), 0.0, 0.0, 0.0]);
            }
            queue.write_buffer(&card.batches, 0, bytemuck::cast_slice(&rows));
        }
        let ground = &mut self.ground;
        let mut written = std::mem::take(&mut ground.written);
        written.sort_unstable();
        written.dedup();
        for run in written.chunk_by(|a, b| a + 1 == *b) {
            let first = run[0] as usize * DEBRIS_BRICK_WORDS;
            let words = &ground.cells[first..first + run.len() * DEBRIS_BRICK_WORDS];
            queue.write_buffer(&card.cells, first as u64 * 4, bytemuck::cast_slice(words));
        }
        if std::mem::take(&mut ground.regrouped) {
            let table = ground.table();
            card.places = table.len() as u32;
            queue.write_buffer(&card.bricks, 0, bytemuck::cast_slice(&table));
            ground.moved = true;
        }
        if std::mem::take(&mut ground.moved) {
            card.grid_count = ground.grids.len() as u32;
            queue.write_buffer(&card.grids, 0, bytemuck::cast_slice(&ground.rows()));
        }

        let some_go = std::mem::take(&mut self.hurry.any);
        if some_go {
            let going = &mut self.hurry.places;
            going.resize(GOING_BYTES as usize / 4, 0);
            queue.write_buffer(&card.going, 0, bytemuck::cast_slice(&going[..]));
            going.clear();
        }

        let last = self.lots.iter().map(|lot| lot.slots.end).max().unwrap_or(0);
        let count = ((seconds / LONGEST_STEP).ceil() as usize).clamp(1, MOST_STEPS);
        let mut uniforms = vec![[0u32; SLOT as usize / 4]; count];
        for (index, step) in uniforms.iter_mut().enumerate() {
            let first = index == 0;
            let follows = f32::from(first && self.frame_drew);
            let shift = if first { shift } else { glam::Vec3::ZERO };
            step[0] = (seconds / count as f32).to_bits();
            step[1] = follows.to_bits();
            step[2] = f32::from(first && some_go).to_bits();
            step[4..7].copy_from_slice(&shift.to_array().map(f32::to_bits));
            step[8..11].copy_from_slice(&[last, card.grid_count, card.places - 1]);
        }
        self.frame_drew = false;
        queue.write_buffer(
            &card.steps,
            0,
            bytemuck::cast_slice(uniforms.as_flattened()),
        );
        particles.write_surfaces(gpu, air);

        let kernel = particles.debris();
        let mut entries = vec![
            slot_entry(0, &card.steps, STEP_BYTES),
            entry(1, &card.pieces),
            entry(2, &card.batches),
            entry(3, &card.grids),
            entry(4, &card.bricks),
            entry(5, &card.cells),
            entry(6, &card.parts),
            entry(7, &card.previous),
            entry(8, &card.going),
        ];
        entries.extend(particles.surroundings(air));
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu debris step"),
            layout: &kernel.layout,
            entries: &entries,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu debris steps"),
            timestamp_writes: card.step_timer.as_ref().and_then(PassTimer::compute_writes),
        });
        pass.set_pipeline(&kernel.pipeline);
        for index in 0..count {
            pass.set_bind_group(0, &group, &[(index as u64 * SLOT) as u32]);
            pass.dispatch_workgroups(last.div_ceil(GROUP), 1, 1);
        }
        drop(pass);
        if let Some(timer) = &mut card.step_timer {
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = &mut card.step_timer {
            timer.submitted();
        }
    }
}
