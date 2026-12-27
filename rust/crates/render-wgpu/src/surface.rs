//! Window surface presentation for the desktop shell. The shell owns the
//! window; this module owns the wgpu surface configuration and depth buffer.

use std::sync::Arc;

use crate::{target, Gpu, GpuError};

/// A configured presentation surface for one window.
pub struct WindowSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// The format the scene is drawn through ([`scene_format`]).
    scene_format: wgpu::TextureFormat,
    /// The window is a primary destination: the world draws with this
    /// depth's samples and finishes into the swapchain image.
    depth_view: wgpu::TextureView,
    samples: u32,
    /// The vsync the renderer asked for, applied by the next acquire (a
    /// surface is not reconfigured under an acquired image).
    wanted: Option<bool>,
    /// The swapchain is created by the first acquire, not with the surface:
    /// a window just created may not have its size yet (Windows applies it
    /// asynchronously, and its surface allows only the current size).
    configured: bool,
    /// The present modes the surface supports, which say whether a request
    /// for no vsync is realized ([`WindowSurface::vsync_only`]).
    present_modes: Vec<wgpu::PresentMode>,
    /// The last submissions of the two frames presented last, older first:
    /// the next acquire waits for the older ([`WindowSurface::acquire`]).
    presented: [Option<wgpu::SubmissionIndex>; 2],
}

/// A swapchain image acquired for one frame: acquire it, draw into it
/// ([`crate::Renderer::render_view_composition_to_frame`]), then present it.
pub struct SurfaceFrame {
    texture: wgpu::SurfaceTexture,
    view: wgpu::TextureView,
    /// The same image as a non-sRGB view, for overlays blended in gamma
    /// space.
    gamma_view: wgpu::TextureView,
    /// How long of the acquire was waiting for the GPU to finish the frame
    /// before the last, and freeing what it had used.
    pub waited_for_gpu: std::time::Duration,
}

/// Why a frame was not presented. The caller renders again next tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentSkip {
    /// The surface was lost or outdated; it has been reconfigured.
    Reconfigured,
    /// The swapchain timed out or the window is occluded.
    Unavailable,
}

/// The format the scene is drawn into a surface of `format` through. A
/// window's is the surface's own. A browser's canvas has no sRGB format, so
/// there the scene goes through an sRGB view of the format the canvas has,
/// and the shading output is encoded as it is offscreen.
fn scene_format(format: wgpu::TextureFormat, canvas: bool) -> wgpu::TextureFormat {
    if canvas {
        format.add_srgb_suffix()
    } else {
        format
    }
}

/// The view formats a surface of `format` is configured with: the scene's
/// when it is not the surface's own, and the non-sRGB one overlays blend in
/// gamma space through, as a browser composites its page.
fn view_formats(format: wgpu::TextureFormat, canvas: bool) -> Vec<wgpu::TextureFormat> {
    [scene_format(format, canvas), format.remove_srgb_suffix()]
        .into_iter()
        .filter(|view| *view != format)
        .collect()
}

impl WindowSurface {
    /// A surface for `window` on a device made by [`Gpu::for_display`] for
    /// the window's display.
    pub fn create<W>(gpu: &Gpu, window: Arc<W>, width: u32, height: u32) -> Result<Self, GpuError>
    where
        W: wgpu::rwh::HasWindowHandle
            + wgpu::rwh::HasDisplayHandle
            + std::fmt::Debug
            + Send
            + Sync
            + 'static,
    {
        let surface = gpu
            .instance
            .create_surface(window)
            .map_err(|error| GpuError::Surface(error.to_string()))?;
        Self::new(gpu, surface, width, height)
    }

    /// A surface for a browser canvas on a device that takes a lost one's
    /// place: the canvas stays the page's, and its next frame is on `gpu`.
    #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
    pub fn for_canvas(
        gpu: &Gpu,
        canvas: wgpu::web_sys::OffscreenCanvas,
        width: u32,
        height: u32,
    ) -> Result<Self, GpuError> {
        let surface = gpu
            .instance
            .create_surface(wgpu::SurfaceTarget::OffscreenCanvas(canvas))
            .map_err(|error| GpuError::Surface(error.to_string()))?;
        Self::new(gpu, surface, width, height)
    }

    pub(crate) fn new(
        gpu: &Gpu,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self, GpuError> {
        let capabilities = surface.get_capabilities(&gpu.adapter);
        // Prefer an sRGB format so shading output is encoded as offscreen.
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| capabilities.formats.first().copied())
            .ok_or_else(|| GpuError::Surface("surface reports no formats".to_owned()))?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: capabilities
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: view_formats(format, gpu.is_browser()),
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        let samples = target::PRIMARY_SAMPLES;
        Ok(Self {
            depth_view: target::multisampled_depth(gpu, config.width, config.height, samples),
            surface,
            scene_format: scene_format(format, gpu.is_browser()),
            config,
            samples,
            wanted: None,
            configured: false,
            present_modes: capabilities.present_modes,
            presented: [None, None],
        })
    }

    /// What the renderer wants of the window (`Renderer::samples`,
    /// `Renderer::vsync`). The samples hold from the frame about to be drawn
    /// on: options taken in since its image was acquired have pipelines for
    /// theirs, and none for the ones before. The next acquire configures the
    /// rest.
    pub(crate) fn request(&mut self, gpu: &Gpu, samples: u32, vsync: bool) {
        if samples != self.samples {
            self.samples = samples;
            let (width, height) = self.size();
            self.depth_view = target::multisampled_depth(gpu, width, height, samples);
        }
        self.wanted = (vsync != self.vsync()).then_some(vsync);
    }

    fn vsync(&self) -> bool {
        !matches!(
            self.config.present_mode,
            wgpu::PresentMode::AutoNoVsync
                | wgpu::PresentMode::Immediate
                | wgpu::PresentMode::Mailbox
        )
    }

    /// The display can present only in step with its refresh: the surface
    /// has no immediate or mailbox mode, so `AutoNoVsync` falls back to FIFO
    /// and a request for no vsync changes nothing.
    pub fn vsync_only(&self) -> bool {
        Self::vsync_only_among(&self.present_modes)
    }

    /// Whether `modes`, a surface's supported present modes, hold none that
    /// presents without waiting for the display. wgpu resolves `AutoNoVsync`
    /// through `Immediate`, then `Mailbox`, then `Fifo`.
    pub fn vsync_only_among(modes: &[wgpu::PresentMode]) -> bool {
        !modes.iter().any(|mode| {
            matches!(
                mode,
                wgpu::PresentMode::Immediate | wgpu::PresentMode::Mailbox
            )
        })
    }

    /// Whether an acquire has created the swapchain yet.
    pub fn configured(&self) -> bool {
        self.configured
    }

    pub(crate) fn scene_format(&self) -> wgpu::TextureFormat {
        self.scene_format
    }

    /// The format overlays are blended through ([`Self::views`]).
    pub(crate) fn gamma_format(&self) -> wgpu::TextureFormat {
        self.config.format.remove_srgb_suffix()
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) {
        if (width.max(1), height.max(1)) == self.size() {
            return;
        }
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        if self.configured {
            self.reconfigure(gpu);
        }
    }

    fn reconfigure(&mut self, gpu: &Gpu) {
        {
            let _alone = gpu.queue.hold();
            self.surface.configure(&gpu.device, &self.config);
        }
        self.configured = true;
        let (width, height) = (self.config.width, self.config.height);
        self.depth_view = target::multisampled_depth(gpu, width, height, self.samples);
    }

    /// Acquire the next swapchain image. Under vsync this waits until the
    /// display frees one, so take it before anything a frame shares with
    /// other threads.
    ///
    /// It first waits for the GPU to finish the frame before the last. The
    /// frame about to be drawn takes its time and its input when this
    /// returns, so with a GPU slower than the display each frame more that
    /// may queue shows both a frame later, and the swapchain alone lets two
    /// queue. One is enough to keep the GPU busy while the next is drawn
    /// (#12329).
    pub fn acquire(&mut self, gpu: &Gpu) -> Result<SurfaceFrame, PresentSkip> {
        let started = crate::Instant::now();
        if let Some(submission) = self.presented[0].take() {
            // A lost device ends the wait; the acquire below reports it.
            let _ = gpu.device.poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            });
        }
        let waited_for_gpu = started.elapsed();
        if let Some(vsync) = self.wanted.take() {
            self.config.present_mode = if vsync {
                wgpu::PresentMode::AutoVsync
            } else {
                wgpu::PresentMode::AutoNoVsync
            };
            self.reconfigure(gpu);
        } else if !self.configured {
            self.reconfigure(gpu);
        }
        let texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.reconfigure(gpu);
                return Err(PresentSkip::Reconfigured);
            }
            _ => return Err(PresentSkip::Unavailable),
        };
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.scene_format),
            ..Default::default()
        });
        let gamma_view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gamma_format()),
            ..Default::default()
        });
        Ok(SurfaceFrame {
            texture,
            view,
            gamma_view,
            waited_for_gpu,
        })
    }

    /// Present a frame drawn into `frame`.
    pub fn present(&mut self, gpu: &Gpu, frame: SurfaceFrame) {
        // An empty submission's index stands for all of the frame's.
        let submission = gpu.queue.submit([]);
        self.presented = [self.presented[1].take(), Some(submission)];
        gpu.queue.present(frame.texture);
    }

    /// The views to draw `frame` through: the scene's (the image, with the
    /// world's multisampled depth), and the image as a non-sRGB view, to
    /// encode overlays over the finished scene in gamma space.
    pub(crate) fn views<'a>(
        &'a self,
        frame: &'a SurfaceFrame,
    ) -> (target::TargetView<'a>, target::TargetView<'a>) {
        (
            target::TargetView {
                color: &frame.view,
                depth: &self.depth_view,
                format: self.scene_format,
                samples: self.samples,
                width: self.config.width,
                height: self.config.height,
            },
            target::TargetView {
                color: &frame.gamma_view,
                depth: &self.depth_view,
                format: self.gamma_format(),
                samples: self.samples,
                width: self.config.width,
                height: self.config.height,
            },
        )
    }

    /// Acquire the next swapchain image, let `draw` encode into it, and
    /// present it.
    pub(crate) fn present_with(
        &mut self,
        gpu: &Gpu,
        draw: impl FnOnce(target::TargetView<'_>),
    ) -> Result<(), PresentSkip> {
        let frame = self.acquire(gpu)?;
        draw(self.views(&frame).0);
        self.present(gpu, frame);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{scene_format, view_formats, WindowSurface};
    use wgpu::{PresentMode, TextureFormat};

    #[test]
    fn a_window_draws_the_scene_in_its_own_format_and_a_canvas_through_an_srgb_view() {
        // A window's sRGB surface: the scene in it, overlays through the
        // non-sRGB view.
        let srgb = TextureFormat::Bgra8UnormSrgb;
        assert_eq!(scene_format(srgb, false), srgb);
        assert_eq!(view_formats(srgb, false), [TextureFormat::Bgra8Unorm]);
        // A window whose surface offers no sRGB format draws the scene into
        // the format it has, through no other view.
        let plain = TextureFormat::Bgra8Unorm;
        assert_eq!(scene_format(plain, false), plain);
        assert_eq!(view_formats(plain, false), []);
        // A canvas of the same format takes the scene through an sRGB view.
        assert_eq!(scene_format(plain, true), srgb);
        assert_eq!(view_formats(plain, true), [srgb]);
    }

    #[test]
    fn a_surface_with_only_fifo_modes_cannot_turn_vsync_off() {
        assert!(WindowSurface::vsync_only_among(&[PresentMode::Fifo]));
        assert!(WindowSurface::vsync_only_among(&[
            PresentMode::Fifo,
            PresentMode::FifoRelaxed
        ]));
        assert!(!WindowSurface::vsync_only_among(&[
            PresentMode::Fifo,
            PresentMode::Mailbox
        ]));
        assert!(!WindowSurface::vsync_only_among(&[
            PresentMode::Immediate,
            PresentMode::Fifo
        ]));
        assert!(WindowSurface::vsync_only_among(&[]));
    }
}
