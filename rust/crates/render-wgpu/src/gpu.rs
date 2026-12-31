//! Device and adapter selection. The runtime owns one `Gpu`; the renderer,
//! offscreen targets and window surfaces borrow it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::queue::Queue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuError {
    NoAdapter(String),
    Device(String),
    Surface(String),
}

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAdapter(detail) => write!(f, "no wgpu adapter: {detail}"),
            Self::Device(detail) => write!(f, "wgpu device request failed: {detail}"),
            Self::Surface(detail) => write!(f, "wgpu surface creation failed: {detail}"),
        }
    }
}

impl std::error::Error for GpuError {}

/// Adapter facts for diagnostics and evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterSummary {
    pub name: String,
    /// `Vulkan`, `DX12`, `Metal`, `GL` or `WebGPU`.
    pub backend: String,
    pub device_type: String,
    pub driver: String,
    /// A software rasterizer (llvmpipe, WARP): [`Gpu::is_software`].
    pub software: bool,
    /// Why the device draws with DX12 rather than Vulkan, when Windows fell
    /// back to it ([`Gpu`]).
    pub fallback: Option<String>,
}

/// The blocks buffers and textures share the device's memory in. A block goes
/// back to the driver only once nothing lies in it, and what is larger than one
/// has its own: at this size a large texture or mesh buffer goes back as it is
/// let go, and small things that stay keep little beside them.
const DEVICE_BLOCK_BYTES: u64 = 16 << 20;

/// What the Vulkan driver was asked that held its thread for 50 ms or more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlowCalls {
    pub what: String,
    /// On the thread that reads this, or on another.
    pub here: bool,
    pub times: u32,
    pub longest: std::time::Duration,
    pub total: std::time::Duration,
}

impl std::fmt::Display for SlowCalls {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(to, "{} {} ms", self.what, self.total.as_millis())?;
        if self.times > 1 {
            let longest = self.longest.as_millis();
            write!(to, " in {} calls, the longest {longest}", self.times)?;
        }
        if !self.here {
            write!(to, " (another thread)")?;
        }
        Ok(())
    }
}

/// What was asked of it since this was last read: what held this thread first,
/// and of that the longest.
pub fn take_slow_calls() -> Vec<SlowCalls> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        let here = std::thread::current().id();
        let calls = wgpu::hal::vulkan::take_slow_calls().into_iter();
        let mut calls: Vec<_> = calls
            .map(|call| SlowCalls {
                what: call.what,
                here: call.thread == here,
                times: call.times,
                longest: call.longest,
                total: call.total,
            })
            .collect();
        calls.sort_by_key(|call| (!call.here, std::cmp::Reverse(call.total)));
        calls
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    Vec::new()
}

/// What a device's memory holds ([`Gpu::memory`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuMemory {
    /// Bytes its buffers and textures take.
    pub allocated: u64,
    /// Bytes of the blocks they lie in: what the driver counts. A block goes
    /// back to the driver once nothing lies in it.
    pub reserved: u64,
    /// The block with the most unused bytes first.
    pub blocks: Vec<GpuMemoryBlock>,
    /// The label with the most bytes first.
    pub labels: Vec<GpuMemoryLabel>,
}

/// One block of [`GpuMemory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuMemoryBlock {
    pub bytes: u64,
    pub allocated: u64,
    pub count: usize,
}

/// The buffers and textures of [`GpuMemory`] that carry one label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuMemoryLabel {
    pub label: String,
    pub bytes: u64,
    pub count: usize,
}

impl AdapterSummary {
    /// The backend and the adapter in one line, as every readout shows
    /// them: `Vulkan on NVIDIA GeForce RTX 3080`, or
    /// `DX12 on Microsoft Basic Render Driver (software)`.
    pub fn line(&self) -> String {
        let software = if self.software { " (software)" } else { "" };
        format!("{} on {}{software}", self.backend, self.name)
    }
}

/// How the readouts name a backend.
fn backend_name(backend: wgpu::Backend) -> &'static str {
    match backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Dx12 => "DX12",
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::Gl => "GL",
        wgpu::Backend::BrowserWebGpu => "WebGPU",
        wgpu::Backend::Noop => "no backend",
    }
}

/// The runtime's wgpu adapter, device and queue.
///
/// `WGPU_BACKEND`, `WGPU_ADAPTER_NAME` and `WGPU_POWER_PREF` select the adapter
/// as wgpu documents them. CI selects software Vulkan with
/// `WGPU_BACKEND=vulkan` and the llvmpipe (lvp) ICD. On Windows a name goes
/// with one backend (`WGPU_BACKEND=dx12` for WARP): wgpu panics on a name
/// that the backend it is trying has no adapter for.
///
/// On Windows the device draws with Vulkan on a GPU, else DX12 on a GPU,
/// else a software adapter, Vulkan's before WARP (`Gpu::in_backend_order`).
/// Vulkan has no GPU device with no Vulkan driver (a VM, a remote session, a
/// machine with no GPU) or one a window refuses (`Gpu::window_refusal`). The
/// device keeps why it is not on Vulkan ([`AdapterSummary::fallback`]), and
/// the renderer readouts show it.
///
/// Built with `dlss`, a Vulkan instance and an NVIDIA adapter's device also
/// take NGX's Vulkan extensions (`dlss.rs`); where NGX cannot name them,
/// the device is made without them and DLSS is refused.
#[derive(Clone)]
pub struct Gpu {
    pub(crate) instance: wgpu::Instance,
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: Queue,
    /// Where the meshes of every renderer on the device lie (`arena.rs`).
    pub(crate) meshes: Option<crate::arena::Arena>,
    /// The device has NGX's Vulkan extensions for DLSS.
    #[cfg(feature = "dlss")]
    pub(crate) dlss: bool,
    /// NGX can run Ray Reconstruction on this device (`dlss.rs`).
    #[cfg(feature = "dlss")]
    pub(crate) ray_reconstruction: bool,
    /// NGX on this device, shared by every renderer on it: NGX starts and
    /// shuts down once per device (`dlss.rs`).
    #[cfg(feature = "dlss")]
    pub(crate) ngx: crate::dlss::Ngx,
    /// Why the device was lost, once it has been. wgpu reports a loss only
    /// through its callback; after it every use of the device fails.
    lost: Arc<Mutex<Option<String>>>,
    /// Why Windows drew with DX12 instead of Vulkan, when it did.
    fallback: Option<String>,
    /// Makes another device as this one was made ([`Gpu::again`]).
    make: Option<Make>,
    /// The frames the renderer holding this handle has begun: each
    /// [`Renderer`](crate::Renderer) takes a handle with a clock of its own
    /// (`for_renderer`), so its pass timers forget frames older than its
    /// readout's window (`timing.rs`).
    frames: FrameClock,
}

/// How a device was made, to make another one like it.
type Make = Arc<dyn Fn() -> Result<Gpu, GpuError> + Send + Sync>;

/// The frames one renderer has begun, and the newest of them whose GPU
/// time has come back to any of its pass timers. The timers count their
/// window back from the latter, so a renderer whose submissions run ahead
/// of the GPU keeps its timings. It also holds the timed spans open in the
/// frame's encoding, innermost last: a timer stamping a stage of several
/// passes opens its span on the first and closes it on the last, so a pass
/// resolved between them runs inside it.
#[derive(Clone, Default)]
pub(crate) struct FrameClock(Arc<Clock>);

#[derive(Default)]
struct Clock {
    frames: [AtomicU64; 2],
    spans: Mutex<Vec<&'static str>>,
}

impl FrameClock {
    /// The frame the renderer is drawing.
    pub(crate) fn now(&self) -> u64 {
        self.0.frames[0].load(Ordering::Relaxed)
    }

    /// A pass timer read back `frame`'s GPU time.
    pub(crate) fn returned(&self, frame: u64) {
        self.0.frames[1].fetch_max(frame, Ordering::Relaxed);
    }

    /// The newest frame whose GPU time a timer has read back.
    pub(crate) fn newest_returned(&self) -> u64 {
        self.0.frames[1].load(Ordering::Relaxed)
    }

    /// `pass`'s span opens on its first pass.
    pub(crate) fn open(&self, pass: &'static str) {
        self.spans().push(pass);
    }

    /// The innermost open span closes on its last pass.
    pub(crate) fn close(&self) {
        self.spans().pop();
    }

    /// The innermost open span.
    pub(crate) fn within(&self) -> Option<&'static str> {
        self.spans().last().copied()
    }

    fn spans(&self) -> std::sync::MutexGuard<'_, Vec<&'static str>> {
        self.0
            .spans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Gpu {
    /// This device with a frame clock of its own, for one renderer.
    pub(crate) fn for_renderer(&self) -> Self {
        Self {
            frames: FrameClock::default(),
            ..self.clone()
        }
    }

    /// The renderer's frame clock moves on: a new frame begins.
    pub(crate) fn begin_frame(&self) {
        self.frames.0.frames[0].fetch_add(1, Ordering::Relaxed);
        // A span a frame left open does not reach into the next.
        self.frames.spans().clear();
    }

    /// The frame clock of the renderer holding this handle.
    pub(crate) fn frames(&self) -> &FrameClock {
        &self.frames
    }

    /// A device with no presentation surface, for offscreen rendering. This
    /// crate's unit tests share `test_device`'s instead: a debug process in
    /// which one thread makes a device beside others that draw may crash in the
    /// Vulkan loader.
    #[cfg(not(test))]
    pub fn headless() -> Result<Self, GpuError> {
        Self::headless_with(Caps::default(), false)
    }

    /// A headless device with ray queries, where the GPU has them, for the
    /// ray-traced settings (`ray_scene.rs`). Asking for them costs some
    /// devices startup time and memory (an RTX 3080: about 52 ms and
    /// 37 MiB), so a device asks only when a ray-traced setting is selected
    /// as it is made; selected later, the setting is refused.
    #[cfg(not(test))]
    pub fn headless_with_ray_queries() -> Result<Self, GpuError> {
        Self::headless_with(Caps::default(), true)
    }

    /// A headless device whose storage bindings and buffers hold at most
    /// `bytes`: for tests of what passes a device's binding limit.
    pub fn headless_with_binding_limit(bytes: u64) -> Result<Self, GpuError> {
        Self::headless_with(
            Caps {
                binding: Some(bytes),
                ..Caps::default()
            },
            false,
        )
    }

    /// A headless device that binds at most `textures` sampled textures per
    /// shader stage: for tests of what a device at WebGPU's guarantee (16)
    /// refuses.
    pub fn headless_with_sampled_texture_limit(textures: u32) -> Result<Self, GpuError> {
        Self::headless_with(
            Caps {
                sampled_textures: Some(textures),
                ..Caps::default()
            },
            false,
        )
    }

    /// A headless device whose texture arrays hold at most `layers` layers:
    /// for tests of what a device at its array limit leaves out.
    pub fn headless_with_array_layer_limit(layers: u32) -> Result<Self, GpuError> {
        Self::headless_with(
            Caps {
                array_layers: Some(layers),
                ..Caps::default()
            },
            false,
        )
    }

    /// A headless device that draws at most `bytes` a sample to its colour
    /// attachments: for tests of what a device at WebGPU's guarantee (32)
    /// refuses.
    pub fn headless_with_color_attachment_limit(bytes: u32) -> Result<Self, GpuError> {
        Self::headless_with(
            Caps {
                color_bytes: Some(bytes),
                ..Caps::default()
            },
            false,
        )
    }

    /// A device and a presentation surface for one window, compatible with
    /// each other. The window handle traits come from `raw-window-handle`,
    /// which winit implements, so the shell never names a wgpu type.
    pub fn for_window<W>(
        window: Arc<W>,
        width: u32,
        height: u32,
    ) -> Result<(Self, crate::WindowSurface), GpuError>
    where
        W: wgpu::rwh::HasWindowHandle
            + wgpu::rwh::HasDisplayHandle
            + std::fmt::Debug
            + Send
            + Sync
            + 'static,
    {
        Self::in_backend_order(|backends| {
            let mut descriptor = wgpu::InstanceDescriptor::new_with_display_handle_from_env(
                Box::new(window.clone()),
            );
            descriptor.backends = backends;
            let instance = instance(descriptor);
            let surface = instance
                .create_surface(window.clone())
                .map_err(|error| GpuError::Surface(error.to_string()))?;
            let gpu = Self::from_instance(instance, Some(&surface))?;
            #[cfg(all(feature = "ui-overlay", windows))]
            gpu.window_refusal()?;
            let surface = crate::WindowSurface::new(&gpu, surface, width, height)?;
            Ok((gpu, surface))
        })
    }

    /// A device and a presentation surface for a browser canvas, in a page
    /// or a worker. The browser answers the adapter and device requests
    /// later, so this constructor alone does not block.
    #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
    pub async fn for_canvas(
        canvas: wgpu::web_sys::OffscreenCanvas,
        width: u32,
        height: u32,
    ) -> Result<(Self, crate::WindowSurface), GpuError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::OffscreenCanvas(canvas))
            .map_err(|error| GpuError::Surface(error.to_string()))?;
        let gpu = Self::make(instance, Some(&surface), Caps::default(), false).await?;
        let surface = crate::WindowSurface::new(&gpu, surface, width, height)?;
        Ok((gpu, surface))
    }

    /// A device for windows on `display`, before any window exists. Windows
    /// get their surfaces later from [`crate::WindowSurface::create`], so a
    /// renderer can be built on this device first. With `ray_queries`, as
    /// [`Gpu::headless_with_ray_queries`].
    pub fn for_display<D>(display: D, ray_queries: bool) -> Result<Self, GpuError>
    where
        D: wgpu::rwh::HasDisplayHandle + std::fmt::Debug + Clone + Send + Sync + 'static,
    {
        let (gpu, ()) = Self::in_backend_order(|backends| {
            let mut descriptor = wgpu::InstanceDescriptor::new_with_display_handle_from_env(
                Box::new(display.clone()),
            );
            descriptor.backends = backends;
            let gpu =
                Self::from_instance_with(instance(descriptor), None, Caps::default(), ray_queries)?;
            #[cfg(all(feature = "ui-overlay", windows))]
            gpu.window_refusal()?;
            Ok((gpu, ()))
        })?;
        Ok(Self {
            make: Some(Arc::new(move || {
                Self::for_display(display.clone(), ray_queries)
            })),
            ..gpu
        })
    }

    /// A headless device with `caps` and, when `ray_queries`, ray queries.
    fn headless_with(caps: Caps, ray_queries: bool) -> Result<Self, GpuError> {
        let (gpu, ()) = Self::in_backend_order(|backends| {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
            descriptor.backends = backends;
            let gpu = Self::from_instance_with(instance(descriptor), None, caps, ray_queries)?;
            Ok((gpu, ()))
        })?;
        Ok(Self {
            make: Some(Arc::new(move || Self::headless_with(caps, ray_queries))),
            ..gpu
        })
    }

    /// Another device, made as this one was: after a loss. From a new
    /// instance, since the driver may have been replaced under the old one.
    pub fn again(&self) -> Result<Self, GpuError> {
        match &self.make {
            Some(make) => make(),
            None => Err(GpuError::NoAdapter(
                "this device was made with its window and is not made again".to_owned(),
            )),
        }
    }

    /// Another device as [`Gpu::for_canvas`] makes one, after a loss: the
    /// canvas is drawn to on it by a surface of its own
    /// ([`crate::WindowSurface::for_canvas`]).
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn another_later() -> Result<Self, GpuError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        Self::make(instance, None, Caps::default(), false).await
    }

    /// Whether both are handles to one device.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.lost, &other.lost)
    }

    /// A device `make` makes from the backends it is given: the ones
    /// `WGPU_BACKEND` names, else every one built but OpenGL. On Windows each backend
    /// is tried alone: Vulkan on a GPU first, then DX12 on a GPU, then a
    /// software adapter (Vulkan's, then WARP). Vulkan makes no device where
    /// it has no driver or adapter, or one the window refuses. A device not
    /// on Vulkan keeps why, and standard error says it.
    fn in_backend_order<T>(
        mut make: impl FnMut(wgpu::Backends) -> Result<(Self, T), GpuError>,
    ) -> Result<(Self, T), GpuError> {
        // Not OpenGL, which `welding` builds in: the world's shaders do not
        // compile for it, and its adapter would come before a software
        // Vulkan one.
        let backends = wgpu::InstanceDescriptor::new_without_display_handle_from_env().backends
            - wgpu::Backends::GL;
        #[cfg(windows)]
        if backends.contains(wgpu::Backends::VULKAN | wgpu::Backends::DX12) {
            let vulkan = match make(wgpu::Backends::VULKAN) {
                Ok(made) if !made.0.is_software() => return Ok(made),
                other => other,
            };
            let not_vulkan = match &vulkan {
                Ok((gpu, _)) => format!(
                    "Vulkan's adapter, {}, is software",
                    gpu.adapter_summary().name
                ),
                Err(error) => format!("Vulkan made no device: {error}"),
            };
            let fell_back = |mut gpu: Self, made: T| {
                report(&format!(
                    "render-wgpu: drawing with {}; {not_vulkan}",
                    gpu.adapter_summary().line()
                ));
                gpu.fallback = Some(not_vulkan.clone());
                (gpu, made)
            };
            return match (vulkan, make(wgpu::Backends::DX12)) {
                (_, Ok((gpu, made))) if !gpu.is_software() => Ok(fell_back(gpu, made)),
                (Ok(software), _) => Ok(software),
                (Err(_), Ok((gpu, made))) => Ok(fell_back(gpu, made)),
                (Err(vulkan), Err(dx12)) => Err(GpuError::NoAdapter(format!(
                    "neither Vulkan nor DX12 made a device. Vulkan: {vulkan}. DX12: {dx12}"
                ))),
            };
        }
        make(backends)
    }

    /// A headless device, with ray queries when `ray_queries`: for a
    /// renderer whose settings at startup trace rays
    /// (`RendererSettingsDescriptor::ray_traced`).
    #[cfg(not(test))]
    pub fn headless_for(ray_queries: bool) -> Result<Self, GpuError> {
        if ray_queries {
            Self::headless_with_ray_queries()
        } else {
            Self::headless()
        }
    }

    /// Refuses, naming the reason, a Vulkan device that cannot draw a
    /// window with the UI overlay on Windows, which then draws with DX12
    /// ([`Gpu::in_backend_order`]). The overlay imports the UI page's
    /// frames, D3D11 textures, into Vulkan with
    /// `VK_KHR_external_memory_win32` (`welding`), which a software Vulkan
    /// adapter lacks or fails; DX12 opens them on any adapter, WARP
    /// included.
    #[cfg(all(feature = "ui-overlay", windows))]
    fn window_refusal(&self) -> Result<(), GpuError> {
        let info = self.adapter.get_info();
        if info.backend != wgpu::Backend::Vulkan {
            return Ok(());
        }
        if info.device_type == wgpu::DeviceType::Cpu {
            return Err(GpuError::NoAdapter(format!(
                "{} is a software Vulkan adapter",
                info.name
            )));
        }
        if !self
            .device
            .features()
            .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_WIN32)
        {
            return Err(GpuError::NoAdapter(format!(
                "{} ({}) cannot import the UI's D3D11 textures: the desktop window needs VK_KHR_external_memory_win32",
                info.name, info.driver
            )));
        }
        Ok(())
    }

    fn from_instance(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<Self, GpuError> {
        Self::from_instance_with(instance, surface, Caps::default(), false)
    }

    fn from_instance_with(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
        caps: Caps,
        ray_queries: bool,
    ) -> Result<Self, GpuError> {
        pollster::block_on(Self::make(instance, surface, caps, ray_queries))
    }

    /// The adapter and device, once they answer: at once on a native
    /// backend, later in a browser ([`Gpu::for_canvas`]).
    async fn make(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
        caps: Caps,
        ray_queries: bool,
    ) -> Result<Self, GpuError> {
        // A laptop's drivers may list its integrated GPU first: ask for the
        // fast one unless the environment names another.
        let adapter = match wgpu::util::initialize_adapter_from_env(&instance, surface).await {
            Ok(adapter) => adapter,
            Err(_) => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::from_env()
                        .unwrap_or(wgpu::PowerPreference::HighPerformance),
                    compatible_surface: surface,
                    ..Default::default()
                })
                .await
                .map_err(|error| GpuError::NoAdapter(error.to_string()))?,
        };
        let mut descriptor = wgpu::DeviceDescriptor {
            label: Some("render-wgpu"),
            // Timestamp queries time the renderer's GPU passes
            // (`timing.rs`); an adapter without them draws untimed. Indirect
            // first instance lets GPU-culled batches draw from their runs
            // (`culling.rs`); without it the CPU draw list stays.
            // Adapter-specific format features let the primary destination
            // multisample at every count the adapter supports (2 is not
            // guaranteed by WebGPU); without them `samples_supported` keeps
            // to the guaranteed counts. An early depth test spares a voxel
            // volume's hidden fragments their walk (`volumes.rs`). Garments'
            // network runs in half floats (`garments.rs`). What blends in
            // distance fog leaves its light in packed floats (`fogs_apart`).
            required_features: adapter.features()
                & (wgpu::Features::TIMESTAMP_QUERY
                    | wgpu::Features::INDIRECT_FIRST_INSTANCE
                    | wgpu::Features::SHADER_EARLY_DEPTH_TEST
                    | wgpu::Features::SHADER_F16
                    | wgpu::Features::RG11B10UFLOAT_RENDERABLE
                    | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES),
            required_limits: limits(&adapter.limits(), caps),
            memory_hints: wgpu::MemoryHints::Manual {
                suballocated_device_memory_block_size: DEVICE_BLOCK_BYTES..DEVICE_BLOCK_BYTES,
            },
            ..Default::default()
        };
        // Ray queries and the binding arrays the ray-traced settings read
        // their scene through, where the GPU has them (`ray_scene.rs`).
        if ray_queries {
            crate::ray_scene::request(&adapter, &mut descriptor);
        }
        #[cfg_attr(not(feature = "dlss"), allow(unused_variables))]
        let (device, queue, (dlss, ray_reconstruction)) =
            request_device(&adapter, descriptor).await?;
        let lost = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&lost);
        device.set_device_lost_callback(move |reason, message| {
            #[allow(unused_mut)]
            let mut cause = format!("{reason:?}: {message}");
            // wgpu gives the device up at any answer it does not expect, and
            // does not say which one it was.
            #[cfg(any(windows, target_os = "linux"))]
            if message.contains("Unexpected") {
                if let Some(answer) = wgpu::hal::vulkan::take_unexpected() {
                    cause.push_str(&format!("; Vulkan answered {answer}"));
                }
            }
            report(&format!("render-wgpu: the wgpu device was lost ({cause})"));
            *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(cause);
        });
        // A lost device's resources are all invalid, so every later use of
        // one raises a validation error: those follow from the loss, which
        // is reported, and the renderer goes on without drawing. Any other
        // error is a renderer bug and panics, as wgpu's default handler does.
        // A browser has already dropped the call that raised it and goes on
        // safely, so there the error is reported and the renderer goes on.
        let after_loss = Arc::clone(&lost);
        let browser = adapter.get_info().backend == wgpu::Backend::BrowserWebGpu;
        device.on_uncaptured_error(Arc::new(move |error| {
            if after_loss
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_some()
            {
                return;
            }
            if browser {
                report(&format!("render-wgpu: wgpu error: {error}"));
            } else {
                panic!("wgpu error: {error}");
            }
        }));
        Ok(Self {
            meshes: crate::arena::Arena::meshes(&adapter, &device),
            instance,
            adapter,
            device,
            queue: Queue::new(queue),
            #[cfg(feature = "dlss")]
            dlss,
            #[cfg(feature = "dlss")]
            ray_reconstruction,
            #[cfg(feature = "dlss")]
            ngx: Default::default(),
            lost,
            fallback: None,
            make: None,
            frames: FrameClock::default(),
        })
    }

    /// Whether the device is a browser's WebGPU.
    pub(crate) fn is_browser(&self) -> bool {
        self.adapter.get_info().backend == wgpu::Backend::BrowserWebGpu
    }

    /// Why a readback that needs its bytes at once has none on this device,
    /// when it has none: the renderer's settings readout reports it, and
    /// such a readback asks before it copies or maps anything.
    pub(crate) fn readback_refusal(&self) -> Option<crate::ReadbackRefusal> {
        self.is_browser()
            .then_some(crate::ReadbackRefusal::NoBlockingWait)
    }

    /// Waits until the GPU has finished the work submitted so far and its
    /// callbacks have run (a mapped buffer's among them), and says whether
    /// it did. A lost device finishes nothing. A browser cannot wait: its
    /// callbacks run only after the caller has returned to the page, so a
    /// readback that needs its bytes now has none there.
    pub fn wait(&self) -> bool {
        if self.is_browser() {
            return false;
        }
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        self.lost().is_none()
    }

    /// Lose the device as a driver loses one, with what was submitted not yet
    /// polled for: for tests of what that leaves running. The GPU itself ends
    /// its work first. Whether it did: on Vulkan alone.
    #[doc(hidden)]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn lose_device(&self) -> bool {
        crate::ray_scene::lose(&self.device)
    }

    /// Why the device was lost (its `DeviceLostReason` and the driver's
    /// message), if it has been. Nothing draws on it after that.
    pub fn lost(&self) -> Option<String> {
        self.lost
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// An error once the device is lost, for a tool that would hand on a
    /// picture read from it.
    pub fn refuse_lost(&self) -> Result<(), String> {
        match self.lost() {
            Some(why) => Err(format!(
                "the graphics device was lost ({why}): nothing is drawn"
            )),
            None => Ok(()),
        }
    }

    /// Calls `finished` when the GPU has done the work submitted so far. A
    /// browser's draw returns before its GPU process has compiled the
    /// frame's pipelines, so there this is when the frame can be shown; a
    /// native device calls it from the next poll or submit after the work.
    pub fn on_submitted_work_done(&self, finished: impl FnOnce() + Send + 'static) {
        self.queue.on_submitted_work_done(finished);
    }

    /// Whether the adapter is a software rasterizer (llvmpipe, WARP): it
    /// starts, draws correctly and refuses expensive features cleanly, but
    /// its look and cost are not evidence for real GPUs.
    pub fn is_software(&self) -> bool {
        self.adapter.get_info().device_type == wgpu::DeviceType::Cpu
    }

    /// Why this device traces no rays, if it traces none.
    pub fn ray_refusal(&self) -> Option<String> {
        crate::ray_scene::refusal(self).map(|(_, detail)| detail)
    }

    pub fn adapter_summary(&self) -> AdapterSummary {
        let info = self.adapter.get_info();
        AdapterSummary {
            name: info.name,
            backend: backend_name(info.backend).to_owned(),
            device_type: format!("{:?}", info.device_type),
            driver: info.driver,
            software: info.device_type == wgpu::DeviceType::Cpu,
            fallback: self.fallback.clone(),
        }
    }

    /// The most bytes one storage buffer binding (and its buffer) holds on
    /// this device: what bounds the scatter copies and the selection's
    /// entries.
    pub(crate) fn storage_binding_bytes(&self) -> u64 {
        let limits = self.device.limits();
        limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size)
    }

    /// Bytes of the device's memory its buffers and textures take, where the
    /// backend keeps count (Vulkan and DX12).
    pub fn allocated_bytes(&self) -> Option<u64> {
        let report = self.device.generate_allocator_report()?;
        Some(report.total_allocated_bytes)
    }

    /// What the device's memory holds now, by the labels of its buffers and
    /// textures, where the backend keeps count (Vulkan and DX12).
    pub fn memory(&self) -> Option<GpuMemory> {
        let report = self.device.generate_allocator_report()?;
        let mut labels = HashMap::<String, (u64, usize)>::new();
        for allocation in &report.allocations {
            let (bytes, count) = labels.entry(allocation.name.clone()).or_default();
            *bytes += allocation.size;
            *count += 1;
        }
        let mut labels: Vec<_> = labels
            .into_iter()
            .map(|(label, (bytes, count))| GpuMemoryLabel {
                label,
                bytes,
                count,
            })
            .collect();
        labels.sort_by(|a, b| (b.bytes, &a.label).cmp(&(a.bytes, &b.label)));
        let mut blocks: Vec<_> = report
            .blocks
            .iter()
            .map(|block| GpuMemoryBlock {
                bytes: block.size,
                allocated: report.allocations[block.allocations.clone()]
                    .iter()
                    .map(|allocation| allocation.size)
                    .sum(),
                count: block.allocations.len(),
            })
            .collect();
        blocks.sort_by_key(|block| std::cmp::Reverse(block.bytes - block.allocated));
        Some(GpuMemory {
            allocated: report.total_allocated_bytes,
            reserved: report.total_reserved_bytes,
            blocks,
            labels,
        })
    }

    /// The most bytes one buffer holds on this device (a capture's readback
    /// among them).
    pub fn max_buffer_size(&self) -> u64 {
        self.device.limits().max_buffer_size
    }

    /// Sampled textures per shader stage needed for world passes to bind the
    /// sun-tint cascade atlas (`pipelines::SUN_TINT_BINDING`): one past
    /// WebGPU's guaranteed 16 (`decals::WORLD_SAMPLED_TEXTURES`).
    pub(crate) fn tinted_shadows_supported(&self) -> bool {
        self.device.limits().max_sampled_textures_per_shader_stage >= TINTED_SHADOW_SAMPLED_TEXTURES
    }

    /// Why reflecting opaque materials cannot bind the opaque scene's
    /// copy on this device (`water.rs`), if they cannot: their pass binds
    /// the copy beside the view's occlusion and the decals.
    pub(crate) fn reflect_refusal(&self) -> Option<String> {
        let granted = self.device.limits().max_sampled_textures_per_shader_stage;
        (granted < crate::water::REFLECT_SAMPLED_TEXTURES).then(|| {
            format!(
                "the device binds {granted} sampled textures per shader stage; a reflecting material binds {}",
                crate::water::REFLECT_SAMPLED_TEXTURES
            )
        })
    }

    /// Why a product shader cannot shade the cells of a voxel volume on this
    /// device, if it cannot: what draws them binds the volume beside all that
    /// a reflecting material does (`volume_faces.rs`).
    pub(crate) fn material_cells_refusal(&self) -> Option<String> {
        let granted = self.device.limits().max_sampled_textures_per_shader_stage;
        let binds = crate::volume_faces::MATERIAL_CELLS_SAMPLED_TEXTURES;
        (granted < binds).then(|| {
            format!(
                "the device binds {granted} sampled textures per shader stage; a product shader on a voxel volume's cells binds {binds}"
            )
        })
    }

    /// Why this device cannot draw the guide targets, if it cannot: the
    /// world pass's colour, motion and guides take more bytes a sample than
    /// WebGPU guarantees.
    pub(crate) fn guides_refusal(&self) -> Option<String> {
        let granted = self.device.limits().max_color_attachment_bytes_per_sample;
        (granted < crate::motion::GUIDED_BYTES_PER_SAMPLE).then(|| {
            format!(
                "the device draws {granted} bytes a sample to its colour attachments; the world pass with guides draws {}",
                crate::motion::GUIDED_BYTES_PER_SAMPLE
            )
        })
    }

    /// Whether what blends can leave the finish its share of the distance fog
    /// (`target.rs` `FOG_APART_FORMATS`): that draws packed floats, and more
    /// bytes a sample than WebGPU guarantees.
    pub(crate) fn fogs_apart(&self) -> bool {
        let granted = self.device.limits().max_color_attachment_bytes_per_sample;
        granted >= crate::target::FOG_APART_BYTES_PER_SAMPLE
            && (self.device.features()).contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE)
    }

    pub fn max_texture_dimension(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// The adapter's compute limits, for diagnostics. The device takes wgpu's
    /// default limits but the adapter's buffer sizes (`limits`); a kernel
    /// needing more raises them there.
    pub fn compute_limits(&self) -> ComputeLimits {
        ComputeLimits::of(&self.adapter.limits())
    }

    /// Whether the primary destination's colour, HDR and depth formats can
    /// all be multisampled at `samples` on this device: as wgpu validates a
    /// texture, by the adapter's format features when the device has them,
    /// else by the counts WebGPU guarantees.
    pub(crate) fn samples_supported(&self, samples: u32) -> bool {
        let adapter_specific = self
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
        samples == 1
            || [
                crate::target::OFFSCREEN_FORMAT,
                crate::finish::HDR_FORMAT,
                crate::target::DEPTH_FORMAT,
            ]
            .into_iter()
            .all(|format| {
                let flags = if adapter_specific {
                    self.adapter.get_texture_format_features(format).flags
                } else {
                    format
                        .guaranteed_format_features(self.device.features())
                        .flags
                };
                flags.sample_count_supported(samples)
            })
    }

    /// Why this device cannot run a compute kernel of `workgroup` invocations
    /// using `shared_bytes` of workgroup storage, if it cannot. A kernel's
    /// owner takes its raster path or skips the work when refused.
    pub(crate) fn compute_refusal(&self, workgroup: [u32; 3], shared_bytes: u32) -> Option<String> {
        if !self
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
        {
            return Some("the adapter has no compute shaders".to_owned());
        }
        let granted = ComputeLimits::of(&self.device.limits());
        if (0..3).any(|axis| granted.workgroup_size[axis] < workgroup[axis])
            || granted.invocations_per_workgroup < workgroup.iter().product::<u32>()
        {
            return Some(format!(
                "the device allows {} invocations per workgroup ({:?} by axis); the kernel needs {workgroup:?}",
                granted.invocations_per_workgroup, granted.workgroup_size
            ));
        }
        if granted.workgroup_storage_bytes < shared_bytes {
            return Some(format!(
                "the device allows {} bytes of workgroup storage; the kernel needs {shared_bytes}",
                granted.workgroup_storage_bytes
            ));
        }
        None
    }
}

/// wgpu's default limits at the adapter's resolution, with the adapter's
/// largest storage binding and buffer, so dense scatter holds as many
/// copies as the device can bind (at most `binding_limit` bytes), the
/// sampled textures that the world pass's draw with the most of them binds
/// (`volume_faces::MATERIAL_CELLS_SAMPLED_TEXTURES`), when the adapter has
/// them (at most `texture_limit`), and the adapter's colour attachment
/// bytes a sample, which the guide targets pass (`motion.rs`; at most
/// `color_bytes_limit`).
/// Sampled textures per shader stage needed for world passes to bind the
/// cascade sun-tint atlas (`pipelines::SUN_TINT_BINDING`): one past WebGPU's
/// guaranteed 16 (`decals::WORLD_SAMPLED_TEXTURES`).
pub(crate) const TINTED_SHADOW_SAMPLED_TEXTURES: u32 = crate::decals::WORLD_SAMPLED_TEXTURES + 1;

/// Limits below the adapter's that a test asks of its device.
#[derive(Clone, Copy, Default)]
struct Caps {
    /// Bytes a storage binding and a buffer hold.
    binding: Option<u64>,
    /// Sampled textures a shader stage binds.
    sampled_textures: Option<u32>,
    /// Bytes a sample of the colour attachments holds.
    color_bytes: Option<u32>,
    /// Layers a texture array holds.
    array_layers: Option<u32>,
}

fn limits(adapter: &wgpu::Limits, caps: Caps) -> wgpu::Limits {
    let cap = caps.binding.unwrap_or(u64::MAX);
    let buffer = cap;
    #[cfg(target_arch = "wasm32")]
    let buffer = buffer.min(MAPPED_MOST);
    let defaults = wgpu::Limits::default();
    wgpu::Limits {
        max_storage_buffer_binding_size: adapter.max_storage_buffer_binding_size.min(cap),
        max_buffer_size: adapter.max_buffer_size.min(buffer),
        max_color_attachment_bytes_per_sample: adapter
            .max_color_attachment_bytes_per_sample
            .max(defaults.max_color_attachment_bytes_per_sample)
            .min(caps.color_bytes.unwrap_or(u32::MAX)),
        max_sampled_textures_per_shader_stage: adapter
            .max_sampled_textures_per_shader_stage
            .min(crate::volume_faces::MATERIAL_CELLS_SAMPLED_TEXTURES)
            .max(defaults.max_sampled_textures_per_shader_stage)
            .min(caps.sampled_textures.unwrap_or(u32::MAX)),
        max_texture_array_layers: adapter
            .max_texture_array_layers
            .min(caps.array_layers.unwrap_or(u32::MAX)),
        ..defaults.using_resolution(adapter.clone())
    }
}

/// Compute limits of an adapter or device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComputeLimits {
    pub workgroup_size: [u32; 3],
    pub invocations_per_workgroup: u32,
    pub workgroups_per_dimension: u32,
    pub workgroup_storage_bytes: u32,
    pub storage_buffer_binding_bytes: u64,
}

impl ComputeLimits {
    fn of(limits: &wgpu::Limits) -> Self {
        Self {
            workgroup_size: [
                limits.max_compute_workgroup_size_x,
                limits.max_compute_workgroup_size_y,
                limits.max_compute_workgroup_size_z,
            ],
            invocations_per_workgroup: limits.max_compute_invocations_per_workgroup,
            workgroups_per_dimension: limits.max_compute_workgroups_per_dimension,
            workgroup_storage_bytes: limits.max_compute_workgroup_storage_size,
            storage_buffer_binding_bytes: limits.max_storage_buffer_binding_size,
        }
    }
}

/// The instance `descriptor` describes. Built with `dlss`, a Vulkan
/// instance also takes NGX's instance extensions, and is Vulkan alone; if
/// NGX cannot name them, it is made without them.
fn instance(mut descriptor: wgpu::InstanceDescriptor) -> wgpu::Instance {
    // wgpu can check the arguments of indirect draws on the GPU, and then
    // encodes a multi-draw as a draw for each entry: a level's processor time
    // would follow its chunks again. The arguments are the renderer's own.
    // DX12 keeps the check, which gives its shaders their first instance.
    if cfg!(target_os = "linux") || descriptor.backends == wgpu::Backends::VULKAN {
        let check = wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL;
        descriptor.flags.remove(check);
    }
    // DX12 compiles the standard shaders with DXC, which the Windows desktop
    // pack ships beside the host. Windows' own FXC refuses some of them (a
    // loop it cannot unroll), so without DXC DX12 is not offered at all.
    #[cfg(windows)]
    {
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::default_dynamic_dxc();
    }
    #[cfg(feature = "dlss")]
    if descriptor.backends.contains(wgpu::Backends::VULKAN) {
        let mut support = dlss_wgpu::FeatureSupport::default();
        if let Ok(instance) =
            dlss_wgpu::create_instance(crate::dlss::PROJECT_ID, &descriptor, &mut support)
        {
            return instance;
        }
    }
    wgpu::Instance::new(descriptor)
}

/// A device and queue on `adapter`, and whether it has NGX's Vulkan
/// extensions for DLSS super resolution and for Ray Reconstruction. The UI
/// overlay adds what importing the UI page's
/// frames needs.
async fn request_device(
    adapter: &wgpu::Adapter,
    #[allow(unused_mut)] mut descriptor: wgpu::DeviceDescriptor<'_>,
) -> Result<(wgpu::Device, wgpu::Queue, (bool, bool)), GpuError> {
    // NVIDIA's Vulkan driver for Windows leaves a thread that makes a device
    // below normal priority. It is the one that opens the game, and beside
    // programs that keep every processor busy it would get next to no turns.
    let _keep = core_threads::KeepPriority::new();
    // The UI overlay imports the page's frames, D3D11 textures, with
    // `VK_KHR_external_memory_win32` (`Gpu::window_refusal`).
    #[cfg(all(feature = "ui-overlay", windows))]
    {
        descriptor.required_features |=
            adapter.features() & wgpu::Features::VULKAN_EXTERNAL_MEMORY_WIN32;
    }
    // On Linux it imports DMA-BUFs. Chromium may leave the modifier
    // implicit (it does under X11), which only a device created with the
    // DMA-BUF extensions and `VULKAN_EXTERNAL_MEMORY_DMA_BUF` can import.
    #[cfg(all(feature = "ui-overlay", target_os = "linux"))]
    let dmabuf = adapter.get_info().backend == wgpu::Backend::Vulkan;
    #[cfg(all(feature = "ui-overlay", target_os = "linux"))]
    if dmabuf {
        descriptor.required_features |=
            adapter.features() & wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
    }
    #[cfg(feature = "dlss")]
    {
        let info = adapter.get_info();
        if info.backend == wgpu::Backend::Vulkan && info.vendor == crate::dlss::NVIDIA {
            let mut support = dlss_wgpu::FeatureSupport::default();
            #[cfg(all(feature = "ui-overlay", target_os = "linux"))]
            let made = welding::build_dmabuf_capable_device_with(
                adapter,
                &descriptor,
                |args, raw_adapter| {
                    let registered = dlss_wgpu::register_device_extensions(
                        crate::dlss::PROJECT_ID,
                        args,
                        raw_adapter,
                        &mut support,
                    );
                    if registered.is_err() {
                        support.super_resolution_supported = false;
                        support.ray_reconstruction_supported = false;
                    }
                },
            )
            .map_err(|error| error.to_string());
            #[cfg(not(all(feature = "ui-overlay", target_os = "linux")))]
            let made = dlss_wgpu::request_device(
                crate::dlss::PROJECT_ID,
                adapter,
                &descriptor,
                &mut support,
                Some(descriptor.required_limits.clone()),
            )
            .map_err(|error| error.to_string());
            // Without DLSS's extensions the device is made as usual.
            if let Ok((device, queue)) = made {
                return Ok((
                    device,
                    queue,
                    (
                        support.super_resolution_supported,
                        support.ray_reconstruction_supported,
                    ),
                ));
            }
        }
    }
    #[cfg(all(feature = "ui-overlay", target_os = "linux"))]
    if dmabuf {
        return welding::build_dmabuf_capable_device(adapter, &descriptor)
            .map(|(device, queue)| (device, queue, (false, false)))
            .map_err(|error| GpuError::Device(error.to_string()));
    }
    adapter
        .request_device(&descriptor)
        .await
        .map(|(device, queue)| (device, queue, (false, false)))
        .map_err(|error| GpuError::Device(error.to_string()))
}

/// Says `message` where a developer reads it: standard error, or a
/// browser's console, where a module has no standard error.
pub(crate) fn report(message: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{message}");
    #[cfg(target_arch = "wasm32")]
    web_sys::console::error_1(&web_sys::wasm_bindgen::JsValue::from_str(message));
}

/// What `create` makes, or the out-of-memory or validation error raised
/// while making it, which would otherwise reach the uncaptured-error
/// handler and panic. For resources sized by product content, which can ask
/// for more than the device has room for or one buffer may hold.
///
/// A browser answers an error scope only after this call has returned to
/// the page, too late for the caller. There what was made is measured
/// against the device's size limits instead, the rule the browser itself
/// refuses by, and one over them is dropped and refused here as a desktop
/// device refuses it. The scopes still take the browser's errors for the
/// allocation, and one the limits did not foretell (out of memory) is
/// reported when it arrives; what draws with that resource draws nothing.
pub(crate) fn allocating<T: Allocation>(
    device: &wgpu::Device,
    create: impl FnOnce() -> T,
) -> Result<T, wgpu::Error> {
    if device.adapter_info().backend == wgpu::Backend::BrowserWebGpu {
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let created = create();
        // The scopes pop at once, innermost first; their answers come later.
        let answers = (validation.pop(), memory.pop());
        if let Some(over) = created.over(&device.limits()) {
            return Err(wgpu::Error::Validation {
                source: over.clone().into(),
                description: over,
            });
        }
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            let (validation, memory) = (answers.0.await, answers.1.await);
            if let Some(error) = validation.or(memory) {
                report(&format!("render-wgpu: wgpu error: {error}"));
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        drop(answers);
        return Ok(created);
    }
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let created = create();
    // Scopes pop innermost first; a native device answers at once.
    let validation = pollster::block_on(validation.pop());
    let memory = pollster::block_on(memory.pop());
    match validation.or(memory) {
        Some(error) => Err(error),
        None => Ok(created),
    }
}

/// What [`allocating`] makes, measured against a device's size limits.
pub(crate) trait Allocation {
    /// Why the device cannot hold it, if it is over a limit.
    fn over(&self, limits: &wgpu::Limits) -> Option<String>;
}

impl Allocation for wgpu::Buffer {
    fn over(&self, limits: &wgpu::Limits) -> Option<String> {
        buffer_over(self.size(), limits)
    }
}

impl Allocation for wgpu::Texture {
    fn over(&self, limits: &wgpu::Limits) -> Option<String> {
        texture_over(self.size(), self.dimension(), limits)
    }
}

impl<A: Allocation, B: Allocation> Allocation for (A, B) {
    fn over(&self, limits: &wgpu::Limits) -> Option<String> {
        self.0.over(limits).or_else(|| self.1.over(limits))
    }
}

impl<A: Allocation, const N: usize> Allocation for [A; N] {
    fn over(&self, limits: &wgpu::Limits) -> Option<String> {
        self.iter().find_map(|made| made.over(limits))
    }
}

/// A write into a buffer that was measured when it was made.
impl Allocation for Option<wgpu::QueueWriteBufferView> {
    fn over(&self, _: &wgpu::Limits) -> Option<String> {
        None
    }
}

// No browser device has ray queries.
impl Allocation for wgpu::Blas {
    fn over(&self, _: &wgpu::Limits) -> Option<String> {
        None
    }
}

impl Allocation for wgpu::Tlas {
    fn over(&self, _: &wgpu::Limits) -> Option<String> {
        None
    }
}

fn buffer_over(bytes: u64, limits: &wgpu::Limits) -> Option<String> {
    let most = limits.max_buffer_size;
    (bytes > most).then(|| format!("a buffer of {bytes} bytes is over the device's {most}"))
}

fn texture_over(
    size: wgpu::Extent3d,
    dimension: wgpu::TextureDimension,
    limits: &wgpu::Limits,
) -> Option<String> {
    let (side, deep) = match dimension {
        wgpu::TextureDimension::D1 => (limits.max_texture_dimension_1d, 1),
        wgpu::TextureDimension::D2 => (
            limits.max_texture_dimension_2d,
            limits.max_texture_array_layers,
        ),
        wgpu::TextureDimension::D3 => (
            limits.max_texture_dimension_3d,
            limits.max_texture_dimension_3d,
        ),
    };
    let wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: depth,
    } = size;
    (width > side || height > side || depth > deep).then(|| {
        format!("a {width}x{height}x{depth} texture is over the device's {side}x{side}x{deep}")
    })
}

/// The most bytes a browser device's buffers are asked to hold. A browser
/// throws, where it otherwise raises an error, for a buffer made mapped
/// that it cannot map, and states no limit for that (Chromium maps 1.5 GiB
/// and throws at 2 GiB, on a device whose buffers hold 4 GiB). So a browser
/// device's buffers hold this much, and [`buffer_init`] makes a larger one
/// unmapped, which that limit makes invalid as any other buffer over it.
#[cfg(target_arch = "wasm32")]
const MAPPED_MOST: u64 = 1 << 30;

/// A buffer holding `contents`, as `DeviceExt::create_buffer_init` makes
/// it, that does not panic on a lost device. There `create_buffer` returns
/// an invalid buffer without raising an error, and wgpu's helper panics
/// mapping it; this one returns it unwritten, as a lost device leaves every
/// other resource ([`Gpu::lost`] says why).
pub(crate) fn buffer_init(
    device: &wgpu::Device,
    descriptor: &wgpu::util::BufferInitDescriptor<'_>,
) -> wgpu::Buffer {
    // `create_buffer_init`'s padding: a mapped buffer's size is a nonzero
    // multiple of `COPY_BUFFER_ALIGNMENT`.
    let size = descriptor.contents.len() as u64;
    #[cfg(target_arch = "wasm32")]
    if size > MAPPED_MOST {
        return device.create_buffer(&wgpu::BufferDescriptor {
            label: descriptor.label,
            size: size.next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
            usage: descriptor.usage,
            mapped_at_creation: false,
        });
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: descriptor.label,
        size: size
            .next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
            .max(wgpu::COPY_BUFFER_ALIGNMENT),
        usage: descriptor.usage,
        mapped_at_creation: true,
    });
    if let Ok(mut mapped) = buffer.get_mapped_range_mut(..) {
        mapped
            .slice(..descriptor.contents.len())
            .copy_from_slice(descriptor.contents);
        drop(mapped);
        buffer.unmap();
    }
    buffer
}

/// What is to be written into one buffer, put down together: a queue's write
/// makes a buffer of its own to hold it, 12 us each on a Ryzen 7 3700X, and a
/// frame may have thousands.
#[derive(Default)]
pub(crate) struct Writes {
    bytes: Vec<u8>,
    /// Where in the buffer each run of them goes, and where they end.
    runs: Vec<(u64, usize)>,
}

impl Writes {
    /// So few runs are written by themselves.
    const FEW: usize = 4;

    /// `at` and the bytes' length are multiples of four. What comes later is
    /// written over what came before.
    pub fn put(&mut self, at: u64, bytes: &[u8]) {
        let held = self.bytes.len();
        let start = self.runs.iter().rev().nth(1).map_or(0, |run| run.1);
        self.bytes.extend_from_slice(bytes);
        match self.runs.last_mut() {
            Some((first, end)) if *first + (held - start) as u64 == at => *end = self.bytes.len(),
            _ => self.runs.push((at, self.bytes.len())),
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes.len()
    }

    pub fn clear(&mut self) {
        self.bytes.clear();
        self.runs.clear();
    }

    /// Before anything reads or copies what is written.
    pub fn flush(&mut self, gpu: &Gpu, to: &wgpu::Buffer) {
        let mut start = 0;
        if self.runs.len() <= Self::FEW {
            for (at, end) in &self.runs {
                gpu.queue.write_buffer(to, *at, &self.bytes[start..*end]);
                start = *end;
            }
        } else {
            let from = buffer_init(
                &gpu.device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("render-wgpu writes"),
                    contents: &self.bytes,
                    usage: wgpu::BufferUsages::COPY_SRC,
                },
            );
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            for (at, end) in &self.runs {
                let bytes = (*end - start) as u64;
                encoder.copy_buffer_to_buffer(&from, start as u64, to, *at, bytes);
                start = *end;
            }
            gpu.queue.submit([encoder.finish()]);
        }
        self.clear();
    }
}

#[cfg(test)]
mod allocation_tests {
    use super::{buffer_over, texture_over};

    fn extent(width: u32, height: u32, depth_or_array_layers: u32) -> wgpu::Extent3d {
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers,
        }
    }

    #[test]
    fn a_texture_or_buffer_is_over_only_past_the_devices_limit() {
        let limits = wgpu::Limits::default();
        let (side, layers) = (
            limits.max_texture_dimension_2d,
            limits.max_texture_array_layers,
        );
        let flat = wgpu::TextureDimension::D2;
        assert_eq!(
            texture_over(extent(side, side, layers), flat, &limits),
            None
        );
        for size in [
            extent(side + 1, 1, 1),
            extent(1, side + 1, 1),
            extent(1, 1, layers + 1),
        ] {
            assert!(texture_over(size, flat, &limits).is_some(), "{size:?}");
        }
        let volume = wgpu::TextureDimension::D3;
        let deep = limits.max_texture_dimension_3d;
        assert_eq!(
            texture_over(extent(deep, deep, deep), volume, &limits),
            None
        );
        assert!(texture_over(extent(1, 1, deep + 1), volume, &limits).is_some());
        assert_eq!(buffer_over(limits.max_buffer_size, &limits), None);
        assert!(buffer_over(limits.max_buffer_size + 1, &limits).is_some());
    }
}

/// The lib tests' one device, never dropped, and their turns on it.
///
/// The Vulkan loader before 1.4.345, which Ubuntu 26.04 ships, reads freed
/// memory when a thread names an object (as a debug build names every one)
/// while another thread makes or destroys a device
/// (KhronosGroup/Vulkan-Loader#1863, #11065, #11066). So no lib test makes a
/// device of its own: each takes this one, which has ray queries where the
/// adapter has them. A test that traces rays takes it [`to_trace`]: tests
/// tracing beside others on one device hang on RADV (`tests/ray_gi.rs`).
#[cfg(test)]
pub(crate) mod test_device {
    use std::sync::{OnceLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

    use super::{Caps, Gpu};
    use crate::not_run;

    static GPU: OnceLock<Gpu> = OnceLock::new();
    static TURN: RwLock<()> = RwLock::new(());

    fn gpu() -> Gpu {
        GPU.get_or_init(|| {
            let gpu = Gpu::headless_with(Caps::default(), true).expect("a wgpu adapter");
            not_run::drawn_with(&gpu);
            gpu
        })
        .clone()
    }

    #[test]
    fn a_devices_memory_is_told_by_label_and_goes_with_what_held_it() {
        const LABEL: &str = "memory by label";
        let gpu = gpu();
        let held = |gpu: &Gpu| {
            let memory = gpu.memory().expect("the backend keeps count");
            let blocks: u64 = memory.blocks.iter().map(|block| block.allocated).sum();
            let labels: u64 = memory.labels.iter().map(|label| label.bytes).sum();
            assert_eq!((blocks, labels), (memory.allocated, memory.allocated));
            assert!(memory.reserved >= memory.allocated);
            let mut labels = memory.labels.into_iter();
            labels.find(|label| label.label == LABEL)
        };
        assert_eq!(held(&gpu), None);
        let buffers = [1 << 20, 3 << 20].map(|size| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(LABEL),
                size,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        });
        let two = held(&gpu).expect("the buffers are told");
        assert!(two.count == 2 && two.bytes >= 4 << 20, "{two:?}");
        drop(buffers);
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device is there");
        assert_eq!(held(&gpu), None);
    }

    /// The device, beside the other tests that share it.
    pub(crate) fn shared() -> (RwLockReadGuard<'static, ()>, Gpu) {
        let turn = TURN.read().unwrap_or_else(PoisonError::into_inner);
        (turn, gpu())
    }

    /// The device, with no other test on it.
    pub(crate) fn alone() -> (RwLockWriteGuard<'static, ()>, Gpu) {
        let turn = TURN.write().unwrap_or_else(PoisonError::into_inner);
        (turn, gpu())
    }

    /// The device [`alone`], for a test that needs rays.
    pub(crate) fn to_trace() -> (RwLockWriteGuard<'static, ()>, Gpu) {
        let (turn, gpu) = alone();
        not_run::asked_for_rays(&gpu);
        (turn, gpu)
    }
}
