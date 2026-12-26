//! GPU time of one pass through the device's timestamp queries, so every
//! pass the renderer times reports its cost the same way (`GpuReadout`).
//!
//! A timer writes a begin and an end stamp on its pass, resolves them into a
//! mapped buffer after the pass, and reads them on a later frame without
//! waiting for the GPU: one readback in flight at a time, so a frame whose
//! previous readback is still mapping goes untimed. The readout is the
//! median over the pass's timed frames among the renderer's `WINDOW`
//! frames up to the newest whose GPU time any of its timers has read back
//! (its `FrameClock`). So a pass that stops running stops reporting once
//! the renderer's other passes have returned `WINDOW` frames past it, while
//! a renderer whose submissions run far ahead of the GPU, as an unpaced
//! offscreen loop's do, keeps its timings. In such a loop a pass is timed
//! only every few hundred frames, and the passes read back at different
//! points of a frame: one whose next time is not back yet, while another's
//! of the same frame is, counts back from its own newest. Without
//! `TIMESTAMP_QUERY` there is no timer and the pass runs untimed.
//!
//! A timer stamping a stage of several passes opens a span on the frame
//! clock with its first pass and closes it with its last; a timer resolved
//! while a span is open reports that span's pass as the one it runs inside
//! (`within`), so the order the renderer encodes is the nesting it reports.

use std::collections::{BTreeMap, VecDeque};

use crate::gpu::FrameClock;
use crate::readback::CounterReadback;
use crate::Gpu;

/// Begin and end of the pass.
const STAMPS: u32 = 2;
const STAMP_BYTES: u64 = 8 * STAMPS as u64;
/// The renderer's frames, up to the newest whose time came back, the
/// median is taken over.
const WINDOW: usize = 120;

/// The GPU time of one timed pass over the recent frames.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuPassTiming {
    pub pass: &'static str,
    /// Frames among the renderer's 120 up to the newest whose GPU time came
    /// back in which the pass ran and its time was read back; 0 for a pass
    /// that did not run in them. A pass that ran in them, its time not read
    /// back yet, counts the 120 up to its own newest.
    pub timed_frames: usize,
    /// Median GPU milliseconds of the pass over those frames; 0 with none.
    pub median_gpu_ms: f64,
    /// The longest of those frames; 0 with none. A pass that is slow once in
    /// a while shows here and not in the median.
    pub longest_gpu_ms: f64,
    /// The timed pass whose span this pass ran inside in its last timed
    /// frame, so its time is part of that pass's; `None` for a pass between
    /// the others.
    pub within: Option<&'static str>,
}

pub(crate) struct PassTimer {
    pass: &'static str,
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    /// In flight, a timed frame's stamps are mapping.
    readback: CounterReadback,
    /// Nanoseconds per timestamp tick.
    period: f32,
    /// The renderer's frame clock.
    frames: FrameClock,
    /// The frame whose stamps were resolved and wait for the submit, or
    /// whose readback is mapping.
    resolved: Option<u64>,
    /// The frame and GPU milliseconds of each recent timed frame, oldest
    /// first.
    recent: VecDeque<(u64, f64)>,
    /// The span open when the pass last resolved a timed frame.
    within: Option<&'static str>,
}

impl PassTimer {
    /// A timer for `pass`, or `None` on a device without timestamp queries.
    pub fn new(gpu: &Gpu, pass: &'static str) -> Option<Self> {
        let device = &gpu.device;
        device
            .features()
            .contains(wgpu::Features::TIMESTAMP_QUERY)
            .then(|| Self {
                pass,
                queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some(pass),
                    ty: wgpu::QueryType::Timestamp,
                    count: STAMPS,
                }),
                resolve: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(pass),
                    size: STAMP_BYTES,
                    usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                }),
                readback: CounterReadback::new(device, pass, (STAMP_BYTES / 4) as usize),
                period: gpu.queue.get_timestamp_period(),
                frames: gpu.frames().clone(),
                resolved: None,
                recent: VecDeque::with_capacity(WINDOW),
                within: None,
            })
    }

    /// Take the time of the pending timed frame if its readback has mapped,
    /// without waiting. Call once per frame before the pass.
    pub fn collect(&mut self, gpu: &Gpu) {
        self.collect_newest(gpu);
    }

    /// The same, answering the milliseconds of the timed frame it took.
    pub fn collect_newest(&mut self, gpu: &Gpu) -> Option<f64> {
        if !self.readback.in_flight() {
            return None;
        }
        let mut newest = None;
        if let Some(words) = self.readback.take(&gpu.device) {
            let stamp =
                |index: usize| u64::from(words[index * 2]) | u64::from(words[index * 2 + 1]) << 32;
            let ticks = stamp(1).saturating_sub(stamp(0));
            let ms = ticks as f64 * f64::from(self.period) / 1_000_000.0;
            newest = Some(ms);
            if self.recent.len() == WINDOW {
                self.recent.pop_front();
            }
            if let Some(frame) = self.resolved {
                self.recent.push_back((frame, ms));
                self.frames.returned(frame);
            }
        }
        if !self.readback.in_flight() {
            self.resolved = None;
        }
        newest
    }

    /// Whether this frame's pass is timed: no earlier readback is mapping.
    pub fn armed(&self) -> bool {
        !self.readback.in_flight()
    }

    pub fn render_writes(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.render_writes_between(true, true)
    }

    /// Stamps for a stage of several render passes: `begin` on its first
    /// pass, `end` on its last; none for a pass between them.
    pub fn render_writes_between(
        &self,
        begin: bool,
        end: bool,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.span(begin, end);
        (self.armed() && (begin || end)).then_some(wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: begin.then_some(0),
            end_of_pass_write_index: end.then_some(1),
        })
    }

    pub fn compute_writes(&self) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        self.compute_writes_between(true, true)
    }

    /// Stamps for a stage of several compute passes: `begin` on its first
    /// pass, `end` on its last; none for a pass between them.
    pub fn compute_writes_between(
        &self,
        begin: bool,
        end: bool,
    ) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        self.span(begin, end);
        (self.armed() && (begin || end)).then_some(wgpu::ComputePassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: begin.then_some(0),
            end_of_pass_write_index: end.then_some(1),
        })
    }

    /// A stage's first pass opens its span and its last closes it, timed
    /// or not, so the passes between them run inside it.
    fn span(&self, begin: bool, end: bool) {
        match (begin, end) {
            (true, false) => self.frames.open(self.pass),
            (false, true) => self.frames.close(),
            _ => {}
        }
    }

    /// The stage stops after its first pass without its last, as an
    /// evaluation that fails does: its span closes, so what draws next
    /// (another try with this timer, the rest of the frame) is not inside
    /// it.
    #[cfg_attr(
        not(feature = "dlss"),
        allow(dead_code, reason = "only DLSS abandons a stage")
    )]
    pub fn abandon(&self) {
        self.frames.close();
    }

    /// After the pass, in the same encoder: bring the stamps to the
    /// readback buffer. Whether this frame's pass was timed.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) -> bool {
        let armed = self.armed();
        if armed {
            self.within = self.frames.within();
            encoder.resolve_query_set(&self.queries, 0..STAMPS, &self.resolve, 0);
            self.readback.copy(encoder, &self.resolve, 0);
            self.resolved = Some(self.frames.now());
        }
        armed
    }

    /// After the encoder was submitted: start reading the stamps back.
    pub fn submitted(&mut self) {
        if self.resolved.is_some() {
            self.readback.submitted();
        }
    }

    /// Forget the recent frames, as when the pass changes what it does.
    pub fn restart(&mut self) {
        self.recent.clear();
    }

    pub fn readout(&self) -> GpuPassTiming {
        self.readout_with(std::iter::empty())
    }

    /// The readout of a pass that runs up to several times a frame, this
    /// timer on its first: the median of each frame's sum. `others` are timed
    /// in frames this one is ([`Self::armed`] together).
    pub fn readout_with<'a>(&'a self, others: impl Iterator<Item = &'a Self>) -> GpuPassTiming {
        // Frames before the window's first are forgotten.
        let window = |newest: u64| newest.saturating_sub(WINDOW as u64 - 1);
        let mut first = window(self.frames.newest_returned());
        // The pass ran in the window and that time is still on its way: it
        // reports the frames it last read, however far behind they are.
        if self.resolved.is_some_and(|frame| frame >= first) {
            if let Some((newest, _)) = self.recent.back() {
                first = window(*newest);
            }
        }
        let mut frames = BTreeMap::<u64, f64>::new();
        for (frame, ms) in std::iter::once(self)
            .chain(others)
            .flat_map(|timer| &timer.recent)
            .filter(|(frame, _)| *frame >= first)
        {
            *frames.entry(*frame).or_default() += ms;
        }
        let mut values: Vec<f64> = frames.into_values().collect();
        values.sort_by(f64::total_cmp);
        GpuPassTiming {
            pass: self.pass,
            timed_frames: values.len(),
            median_gpu_ms: values.get(values.len() / 2).copied().unwrap_or(0.0),
            longest_gpu_ms: values.last().copied().unwrap_or(0.0),
            within: self.within,
        }
    }
}

/// The readout of a pass on a device without timestamp queries.
pub(crate) fn untimed(pass: &'static str) -> GpuPassTiming {
    GpuPassTiming {
        pass,
        timed_frames: 0,
        median_gpu_ms: 0.0,
        longest_gpu_ms: 0.0,
        within: None,
    }
}

#[cfg(test)]
mod tests {
    use super::PassTimer;

    /// An unpaced loop's submissions run frames ahead of the GPU: a timing
    /// that comes back many frames after its own still counts, and a pass
    /// drops out once timings 120 frames newer than its last have returned.
    #[test]
    fn timings_count_back_from_the_newest_frame_returned() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let gpu = gpu.for_renderer();
        let (Some(mut early), Some(mut late)) =
            (PassTimer::new(&gpu, "early"), PassTimer::new(&gpu, "late"))
        else {
            return;
        };
        let run = |timer: &mut PassTimer| {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("timed"),
                timestamp_writes: timer.compute_writes(),
            }));
            timer.resolve(&mut encoder);
            gpu.queue.submit([encoder.finish()]);
            timer.submitted();
        };
        // Other tests poll the shared device too, and the one that maps the
        // read-back runs its callback after the queue is idle: collect
        // until it has.
        let read_back = |timer: &mut PassTimer| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while timer.readback.in_flight() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the timing read-back never came back"
                );
                let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
                timer.collect(&gpu);
            }
        };
        gpu.begin_frame();
        run(&mut early);
        // Submission runs 300 frames ahead before the time comes back.
        for _ in 0..300 {
            gpu.begin_frame();
        }
        read_back(&mut early);
        assert_eq!(early.readout().timed_frames, 1);
        // A frame 300 later returns its time; the early pass has not run since.
        run(&mut late);
        read_back(&mut late);
        assert_eq!(late.readout().timed_frames, 1);
        assert_eq!(early.readout().timed_frames, 0);
    }
}

#[cfg(test)]
mod lagging {
    use super::PassTimer;

    /// Two passes of every frame of an unpaced loop: one's time from 300
    /// frames on has come back, the other's is still on its way, as when the
    /// loop ends between the two reads. Both ran, so both report; the other
    /// reports what it last read.
    #[test]
    fn a_pass_whose_newest_time_is_on_its_way_still_reports() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let gpu = gpu.for_renderer();
        let Some(mut world) = PassTimer::new(&gpu, "world") else {
            return;
        };
        for _ in 0..400 {
            gpu.begin_frame();
        }
        world.recent = [(90, 1.0), (91, 2.0), (92, 3.0)].into();
        world.resolved = Some(400);
        world.frames.returned(400);
        let readout = world.readout();
        assert_eq!((readout.timed_frames, readout.median_gpu_ms), (3, 2.0));
        assert_eq!(readout.longest_gpu_ms, 3.0);
        // Not run since the window began: it reads as not run.
        world.resolved = Some(200);
        assert_eq!(world.readout().timed_frames, 0);
        world.resolved = None;
        assert_eq!(world.readout().timed_frames, 0);
    }
}

#[cfg(test)]
mod sums {
    use super::PassTimer;

    /// A pass that ran twice in a few of the frames counts its second run in
    /// those alone.
    #[test]
    fn runs_of_one_pass_are_summed_by_frame() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let gpu = gpu.for_renderer();
        let (Some(mut first), Some(mut second)) =
            (PassTimer::new(&gpu, "copy"), PassTimer::new(&gpu, "copy"))
        else {
            return;
        };
        first.recent = (0..120).map(|frame| (frame, 0.25)).collect();
        for (runs, median) in [(10, 0.25), (100, 0.75)] {
            second.recent = (0..runs).map(|frame| (frame, 0.5)).collect();
            let sum = first.readout_with([&second].into_iter());
            assert_eq!((sum.timed_frames, sum.median_gpu_ms), (120, median));
        }
    }
}

#[cfg(test)]
mod spans {
    use super::PassTimer;

    /// A stage that fails after its first stamp, as DLSS evaluating does,
    /// closes its span: the try again with its timer (TAAU) and the passes
    /// after it are top level, not inside the failed stage (#11273).
    #[test]
    fn an_abandoned_stage_leaves_no_parent_behind() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let gpu = gpu.for_renderer();
        let (Some(mut upscale), Some(mut after)) = (
            PassTimer::new(&gpu, "upscale"),
            PassTimer::new(&gpu, "after"),
        ) else {
            return;
        };
        gpu.begin_frame();
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        // The failed try: its first stamp, then nothing.
        let _ = upscale.compute_writes_between(true, false);
        upscale.abandon();
        // The fallback, stamped and resolved by the same timer.
        drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("fallback"),
            timestamp_writes: upscale.compute_writes_between(true, false),
        }));
        drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("fallback ends"),
            timestamp_writes: upscale.compute_writes_between(false, true),
        }));
        upscale.resolve(&mut encoder);
        drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("after"),
            timestamp_writes: after.compute_writes(),
        }));
        after.resolve(&mut encoder);
        gpu.queue.submit([encoder.finish()]);
        assert_eq!(upscale.readout().within, None);
        assert_eq!(after.readout().within, None);
    }
}
