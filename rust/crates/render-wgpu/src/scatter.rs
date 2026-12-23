//! Scatter runs' copies (#10016): every copy of every scatter patch as a row
//! of 16 bytes in one storage buffer (`rusty::view::copies`), a run's rows
//! contiguous (`ScatterRun::copies`), whatever levels, meshes and materials
//! it draws with. The selection's entries name the rows, and a copy costs its
//! row and nothing on the CPU after it is written. A part drawn whole
//! instead, without the selection, has rows of its own (`PartState::copies`),
//! two a copy: the copy's and its part's id.
//!
//! The buffer holds as many rows as one storage binding can
//! (`Gpu::storage_binding_bytes`), at most `MAX_ROWS`; a run that does not
//! fit is refused, draws nothing and is counted
//! (`ScatterSelectionReadout::over_limit`).

use glam::Vec3;

use crate::Gpu;

/// A copy as `unpack_copy` in types.wgsl reads it.
pub(crate) type CopyRow = [u32; 4];
const ROW_BYTES: u64 = 16;
/// The rows a copy of a part drawn whole takes.
pub(crate) const WHOLE_ROWS: u32 = 2;
const INITIAL_COPIES: u32 = 4096;
/// The most rows a selection entry can name (24 bits, `view.wgsl`).
pub(crate) const MAX_ROWS: u32 = 1 << 24;

/// Rows held together: the first, always even, and how many, or none and how
/// many were refused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CopyRange {
    pub first: u32,
    pub count: u32,
    pub refused: u32,
}

pub(crate) struct ScatterCopies {
    buffer: wgpu::Buffer,
    /// Rows the buffer holds, and the most one binding holds.
    capacity: u32,
    ceiling: u32,
    /// Rows past the last allocation never used.
    end: u32,
    /// Freed ranges, by first row, none touching another.
    free: Vec<CopyRange>,
    /// Rows written since the last upload.
    pending: Vec<(u32, Vec<CopyRow>)>,
    /// Rows held by runs, and refused to runs still made.
    pub held: u64,
    pub refused: u64,
    /// Bytes of rows ever taken.
    pub written: u64,
}

impl ScatterCopies {
    pub fn new(gpu: &Gpu) -> Self {
        let ceiling = (gpu.storage_binding_bytes() / ROW_BYTES).min(u64::from(MAX_ROWS)) as u32;
        let capacity = INITIAL_COPIES.min(ceiling);
        Self {
            buffer: buffer(gpu, capacity),
            capacity,
            ceiling,
            end: 0,
            free: Vec::new(),
            pending: Vec::new(),
            held: 0,
            refused: 0,
            written: 0,
        }
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Room for `rows`: the first free range that fits, or new ones past the
    /// end; none when they would pass the ceiling.
    pub fn insert(&mut self, rows: Vec<CopyRow>) -> CopyRange {
        let count = rows.len() as u32;
        let taken = count.next_multiple_of(WHOLE_ROWS);
        let fits = self.free.iter().position(|range| range.count >= taken);
        if fits.is_none() && u64::from(self.end) + u64::from(taken) > u64::from(self.ceiling) {
            return self.refuse(count);
        }
        let first = match fits {
            Some(index) => {
                let range = &mut self.free[index];
                let first = range.first;
                range.first += taken;
                range.count -= taken;
                if range.count == 0 {
                    self.free.remove(index);
                }
                first
            }
            None => {
                let first = self.end;
                self.end += taken;
                first
            }
        };
        self.held += u64::from(count);
        self.written += u64::from(count) * ROW_BYTES;
        self.pending.push((first, rows));
        CopyRange {
            first,
            count,
            refused: 0,
        }
    }

    /// No rows for a run of `count`, counted as refused.
    pub fn refuse(&mut self, count: u32) -> CopyRange {
        self.refused += u64::from(count);
        CopyRange {
            first: 0,
            count: 0,
            refused: count,
        }
    }

    /// Give a run's rows back, with their write if it has not been
    /// uploaded yet.
    pub fn remove(&mut self, range: CopyRange) {
        self.refused -= u64::from(range.refused);
        if range.count == 0 {
            return;
        }
        self.held -= u64::from(range.count);
        self.pending.retain(|(first, _)| *first != range.first);
        let range = CopyRange {
            count: range.count.next_multiple_of(WHOLE_ROWS),
            ..range
        };
        let at = self.free.partition_point(|free| free.first < range.first);
        self.free.insert(at, range);
        // Join it to its neighbours.
        if at + 1 < self.free.len() {
            let next = self.free[at + 1];
            if self.free[at].first + self.free[at].count == next.first {
                self.free[at].count += next.count;
                self.free.remove(at + 1);
            }
        }
        if at > 0 {
            let previous = self.free[at - 1];
            if previous.first + previous.count == self.free[at].first {
                self.free[at - 1].count += self.free[at].count;
                self.free.remove(at);
            }
        }
        // A free range at the end is the end again.
        if let Some(last) = self.free.last().copied() {
            if last.first + last.count == self.end {
                self.end = last.first;
                self.free.pop();
            }
        }
    }

    /// Write the rows inserted since the last upload, growing the buffer
    /// first (its rows copied over) when they reach past it. True when the
    /// buffer was replaced, so bind groups naming it are made again.
    pub fn upload(&mut self, gpu: &Gpu) -> bool {
        let mut replaced = false;
        if self.end > self.capacity {
            let capacity = self
                .end
                .checked_next_power_of_two()
                .unwrap_or(u32::MAX)
                .min(self.ceiling);
            let grown = buffer(gpu, capacity);
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render-wgpu scatter copies grow"),
                });
            encoder.copy_buffer_to_buffer(
                &self.buffer,
                0,
                &grown,
                0,
                u64::from(self.capacity) * ROW_BYTES,
            );
            gpu.queue.submit([encoder.finish()]);
            self.buffer = grown;
            self.capacity = capacity;
            replaced = true;
        }
        for (first, rows) in self.pending.drain(..) {
            gpu.queue.write_buffer(
                &self.buffer,
                u64::from(first) * ROW_BYTES,
                bytemuck::cast_slice(&rows),
            );
        }
        replaced
    }
}

fn buffer(gpu: &Gpu, rows: u32) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu scatter copies"),
        size: u64::from(rows.max(1)) * ROW_BYTES,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

/// The most steps a copy stands from its patch's corner on an axis.
const STEPS: f32 = 65_535.0;
/// A tint's square root is held in steps of one over this, 255 of them: 1 is
/// exact, and the brightest is about 4.
const TINT_STEPS: f32 = 127.0;

/// What a patch's rows are measured by: the least corner of where its copies
/// stand, and a step 65,535 of which reach its farthest side.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CopyMeasure {
    corner: Vec3,
    /// A power of two, so a half holds it and the places are exact in it.
    step: f32,
}

impl CopyMeasure {
    pub fn of(instances: &[render_model::ScatterInstance]) -> Self {
        let places = || {
            instances
                .iter()
                .map(|copy| Vec3::from_array(copy.translation))
        };
        let corner = places().reduce(Vec3::min).unwrap_or(Vec3::ZERO);
        let far = places().reduce(Vec3::max).unwrap_or(Vec3::ZERO);
        let step = ((far - corner).max_element() / STEPS)
            .log2()
            .ceil()
            .clamp(-14.0, 15.0)
            .exp2();
        Self { corner, step }
    }

    /// `PartRow::instance` of a part drawing the copies as a mesh whose
    /// `top` is that high (model y, before a copy's scale): where a copy
    /// that sinks under snow looks up the open sky, above itself.
    pub fn row(&self, top: f32) -> [f32; 4] {
        let halves = half(top) | (half(self.step) << 16);
        let [x, y, z] = self.corner.to_array();
        [x, y, z, f32::from_bits(halves)]
    }
}

/// A finite value as a half, held at the largest.
fn half(value: f32) -> u32 {
    const LARGEST: f32 = 65_504.0;
    u32::from(crate::probes::half_bits(value.clamp(-LARGEST, LARGEST)))
}

/// A copy as `unpack_copy` in types.wgsl reads it.
pub(crate) fn copy_row(instance: &render_model::ScatterInstance, measure: &CopyMeasure) -> CopyRow {
    let place = Vec3::from_array(instance.translation) - measure.corner;
    let [x, y, z] = place
        .to_array()
        .map(|along| (along / measure.step).round().clamp(0.0, STEPS) as u32);
    let turn = instance.rotation;
    let largest = (1..4).fold(0, |largest, at| {
        if turn[at].abs() > turn[largest].abs() {
            at
        } else {
            largest
        }
    });
    // A turn and its negative are one, so the largest part is left positive.
    let sign = turn[largest].signum() * std::f32::consts::SQRT_2;
    let smaller = (0..4).filter(|at| *at != largest).enumerate();
    let turned = smaller.fold((largest as u32) << 30, |packed, (index, at)| {
        let part = (turn[at] * sign * 511.0).round().clamp(-511.0, 511.0) + 511.0;
        packed | (part as u32) << (10 * index)
    });
    let tint = (instance.tint.iter().enumerate()).fold(0, |packed, (channel, value)| {
        let kept = (value.max(0.0).sqrt() * TINT_STEPS).round().min(255.0);
        packed | (kept as u32) << (8 * channel)
    });
    let rank = (instance.rank * 256.0).clamp(0.0, 255.0) as u32;
    [
        x | y << 16,
        z | half(instance.scale) << 16,
        turned,
        tint | rank << 24,
    ]
}

/// The rows a part drawn whole reads: each copy's, then its part's id.
pub(crate) fn whole_rows(rows: &[CopyRow], part: u32) -> Vec<CopyRow> {
    (rows.iter())
        .flat_map(|row| [*row, [part, 0, 0, 0]])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;
    use render_model::ScatterInstance;

    fn from_half(bits: u32) -> f32 {
        let (sign, exponent, mantissa) = (bits >> 15 & 1, bits >> 10 & 31, bits & 1023);
        let size = match exponent {
            0 => mantissa as f32 / 16_777_216.0,
            _ => (1.0 + mantissa as f32 / 1024.0) * (exponent as f32 - 15.0).exp2(),
        };
        if sign == 1 {
            -size
        } else {
            size
        }
    }

    /// `unpack_copy` in types.wgsl.
    fn unpacked(row: CopyRow, measure: [f32; 4]) -> ScatterInstance {
        let halves = measure[3].to_bits();
        let step = from_half(halves >> 16);
        let steps = [row[0] & 0xffff, row[0] >> 16, row[1] & 0xffff];
        let small: [f32; 3] = std::array::from_fn(|index| {
            ((row[2] >> (10 * index) & 1023) as f32 - 511.0) / 511.0
                * std::f32::consts::FRAC_1_SQRT_2
        });
        let large = (1.0 - small.iter().map(|part| part * part).sum::<f32>())
            .max(0.0)
            .sqrt();
        let mut rotation = Vec::from(small);
        rotation.insert((row[2] >> 30) as usize, large);
        ScatterInstance {
            translation: std::array::from_fn(|axis| measure[axis] + steps[axis] as f32 * step),
            rotation: rotation.try_into().unwrap(),
            scale: from_half(row[1] >> 16),
            tint: std::array::from_fn(|channel| {
                let kept = (row[3] >> (8 * channel) & 255) as f32 / TINT_STEPS;
                kept * kept
            }),
            rank: ((row[3] >> 24) as f32 + 0.5) / 256.0,
        }
    }

    #[test]
    fn a_row_keeps_a_copy_as_it_stands() {
        let copies: Vec<ScatterInstance> = (0..500)
            .map(|index| {
                let at = |salt: u32| ((index * 7919 + salt * 104_729) % 1000) as f32 / 1000.0;
                let lean = Quat::from_rotation_x((at(1) - 0.5) * 0.6);
                ScatterInstance {
                    translation: [at(2) * 256.0, 80.0 + at(3) * 90.0, at(4) * 256.0],
                    rotation: (lean * Quat::from_rotation_y(at(5) * 7.0)).to_array(),
                    scale: 0.4 + at(6) * 1.8,
                    tint: [at(7) * 1.5, at(8), 1.0],
                    rank: at(9),
                }
            })
            .collect();
        let measure = CopyMeasure::of(&copies);
        assert_eq!(
            from_half(measure.row(23.7)[3].to_bits() & 0xffff),
            23.703125
        );
        for copy in &copies {
            let read = unpacked(copy_row(copy, &measure), measure.row(23.7));
            for axis in 0..3 {
                let off = (read.translation[axis] - copy.translation[axis]).abs();
                assert!(off <= 1.0 / 256.0, "{off} m off");
            }
            let off =
                Quat::from_array(read.rotation).angle_between(Quat::from_array(copy.rotation));
            assert!(off.to_degrees() < 0.25, "turned {} off", off.to_degrees());
            assert!((read.scale / copy.scale - 1.0).abs() < 1e-3);
            for (read, tint) in read.tint.iter().zip(copy.tint) {
                assert!((read - tint).abs() < 0.012, "{read} for {tint}");
            }
            assert!((read.rank - copy.rank).abs() <= 1.0 / 256.0);
        }
    }

    #[test]
    fn an_upright_copy_on_its_own_stays_exact() {
        let copy = ScatterInstance {
            translation: [3.7, -12.03, 1e6],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
            tint: [1.0; 3],
            rank: 0.0,
        };
        let measure = CopyMeasure::of(std::slice::from_ref(&copy));
        let read = unpacked(copy_row(&copy, &measure), measure.row(1.0));
        assert_eq!(read.translation, copy.translation);
        assert_eq!(read.rotation, copy.rotation);
        assert_eq!(read.scale, copy.scale);
        assert_eq!(read.tint, copy.tint);
    }
}
