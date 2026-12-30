//! Counters a pass wrote, read back without waiting: copied in the pass's
//! encoder, mapped after its submit and taken in a later frame. One copy is
//! in flight at a time, so a frame whose previous copy is still mapping
//! copies nothing and the counters keep what they last read.

use std::sync::mpsc::{Receiver, TryRecvError};

pub(crate) struct CounterReadback {
    buffer: wgpu::Buffer,
    /// The buffer is mapping; the result arrives here.
    mapping: Option<Receiver<Result<(), wgpu::BufferAsyncError>>>,
    words: Vec<u32>,
}

impl CounterReadback {
    /// For `words` counters of 4 bytes.
    pub fn new(device: &wgpu::Device, label: &str, words: usize) -> Self {
        Self {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: words as u64 * 4,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            mapping: None,
            words: vec![0; words],
        }
    }

    /// Whether an earlier copy is still being read.
    pub fn in_flight(&self) -> bool {
        self.mapping.is_some()
    }

    /// After the pass: copy the counters at `offset` of `source`. Returns
    /// whether the copy was encoded (`false` while an earlier copy is still in
    /// flight).
    pub fn copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Buffer,
        offset: u64,
    ) -> bool {
        if self.in_flight() {
            return false;
        }
        encoder.copy_buffer_to_buffer(source, offset, &self.buffer, 0, self.buffer.size());
        true
    }

    /// Map the already-written staging buffer and keep this readback in flight
    /// until the returned sender delivers `Ok(())`, simulating a delayed GPU
    /// map completion without blocking wgpu's callback thread.
    #[cfg(test)]
    pub fn delay_current_for_test(
        &mut self,
        device: &wgpu::Device,
    ) -> std::sync::mpsc::Sender<Result<(), wgpu::BufferAsyncError>> {
        assert!(!self.in_flight(), "readback is already in flight");
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = done_tx.send(result);
            });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        done_rx
            .recv()
            .expect("map callback fired")
            .expect("buffer mapped for test");
        let (gate_tx, gate_rx) = std::sync::mpsc::channel();
        self.mapping = Some(gate_rx);
        gate_tx
    }

    /// After the encoder that copied was submitted: start mapping.
    pub fn submitted(&mut self) {
        if self.in_flight() {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.mapping = Some(receiver);
    }

    /// The copied counters once they have mapped, without waiting. A map
    /// that failed gives none, and the next frame copies again.
    pub fn take(&mut self, device: &wgpu::Device) -> Option<&[u32]> {
        let receiver = self.mapping.as_ref()?;
        // Mapping completes in a poll; this one never blocks.
        let _ = device.poll(wgpu::PollType::Poll);
        let result = match receiver.try_recv() {
            Err(TryRecvError::Empty) => return None,
            result => result,
        };
        self.mapping = None;
        if !matches!(result, Ok(Ok(()))) {
            return None;
        }
        let read = self
            .buffer
            .slice(..)
            .get_mapped_range()
            .map(|mapped| bytemuck::cast_slice_mut(&mut self.words).copy_from_slice(&mapped));
        self.buffer.unmap();
        read.ok().map(|()| self.words.as_slice())
    }
}
