//! The device's queue, and a hold on it while a window is configured.

use std::ops::Deref;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// wgpu's queue, whose submits wait while a window surface is configured.
///
/// `wgpu::Surface::configure` waits for what was submitted before it and then
/// needs the queue empty: work another thread submits meanwhile fails it, and
/// the window never draws again (#12495). So submit through this and not
/// through a `wgpu::Queue` taken from it, or hold [`Self::submitting`].
#[derive(Clone)]
pub(crate) struct Queue {
    queue: wgpu::Queue,
    held: Arc<RwLock<()>>,
}

impl Queue {
    pub fn new(queue: wgpu::Queue) -> Self {
        Self {
            queue,
            held: Arc::default(),
        }
    }

    /// Submit `commands`, as [`wgpu::Queue::submit`].
    pub fn submit(
        &self,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
    ) -> wgpu::SubmissionIndex {
        let _submitting = self.submitting();
        self.queue.submit(commands)
    }

    /// Room for code that submits to the `wgpu::Queue` itself. Call no
    /// [`Self::submit`] while holding it.
    pub fn submitting(&self) -> RwLockReadGuard<'_, ()> {
        self.held.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keep every other thread from submitting until the guard drops.
    pub fn hold(&self) -> RwLockWriteGuard<'_, ()> {
        self.held.write().unwrap_or_else(PoisonError::into_inner)
    }
}

/// All else is wgpu's, as is the queue that writes take.
impl Deref for Queue {
    type Target = wgpu::Queue;

    fn deref(&self) -> &wgpu::Queue {
        &self.queue
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::gpu::test_device::shared;

    /// A window is configured alone: what another thread submits meanwhile
    /// goes in after it, and none is lost.
    #[test]
    fn a_submit_waits_while_the_queue_is_held() {
        let (_turn, gpu) = shared();
        let (send, submitted) = mpsc::channel();
        let held = gpu.queue.hold();
        let other = gpu.clone();
        let thread = std::thread::spawn(move || {
            let encoder = other.device.create_command_encoder(&Default::default());
            send.send(other.queue.submit([encoder.finish()])).unwrap();
        });
        let early = submitted.recv_timeout(Duration::from_millis(100));
        assert!(early.is_err(), "submitted while held");
        drop(held);
        submitted.recv().expect("submitted once let go");
        thread.join().unwrap();
    }
}
