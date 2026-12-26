//! The native host's side of one trusted C# product: the loaders that bind
//! it (NativeAOT, CoreCLR), and the renderer and audio outputs its calls are
//! shown and played on. The calls themselves (admission, input, settlement,
//! gameplay time, publication) are `csharp-product-core`'s, which a host with
//! other outputs shares.

pub use csharp_product_core::*;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use csharp_engine_services::{EngineServiceSet, Picture, RenderOutputWork};
use libloading::Library;
use netcorehost::{nethost, pdcstring::PdCString};
use product_host_contracts::{
    ProductHostDebugResult, ProductHostRendererStatistics, ProductHostRuntimeError,
    ProductHostRuntimeReceipt, RuntimePublication,
};
use render_presentation::SceneCall;

mod audio_output;
mod frame_output;
mod render_output;
pub mod scene_snapshot;

pub use product_host_contracts::ProductHostRenderOutput as RenderOutput;

pub use frame_output::{WindowFrame, WindowTiming};
pub use render_wgpu::{Gpu, Renderer, SceneDriver};

mod inspect_debug;
mod inspect_view;

/// One loaded product on the native host's outputs.
pub type CsharpProductRuntime = csharp_product_core::CsharpProductRuntime<NativeOutputs>;

type CoreclrProductBindV1 = unsafe extern "system" fn(
    *const NativeProductAbiHandshakeV1,
    *mut NativeProductAbiHandshakeV1,
) -> i32;

/// `engine.renderer.snapshot <path>`: the one renderer command with an argument.
const SCENE_SNAPSHOT_COMMAND: &str = "engine.renderer.snapshot";
/// What the graphics device's memory holds, by label.
const MEMORY_COMMAND: &str = "engine.renderer.memory";
const GALLERY_COMMAND: &str = "engine.renderer.gallery";

/// Where committed audio plays: the manifest's `audio.output`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioOutputSelection {
    /// This process's default output device. `required` fails the load
    /// without one; otherwise the product runs silent.
    Device { required: bool },
    /// Mixed in real time and streamed to the pages watching the frames.
    Stream,
}

/// What the native host's outputs are built from.
#[derive(Clone)]
pub struct OutputConfig {
    renderer_options: render_wgpu::RendererOptions,
    /// Where the runtime's renderer draws; `None` builds no renderer.
    render_output: Option<RenderOutput>,
    /// Where committed audio plays.
    audio_output: AudioOutputSelection,
    /// The desktop shell's device, for window output.
    window_gpu: Option<render_wgpu::Gpu>,
    /// The Product a scene snapshot names.
    product: Option<scene_snapshot::SceneSnapshotProduct>,
    /// The product shows and hides its own overlay sets.
    product_overlays: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            renderer_options: render_wgpu::RendererOptions::default(),
            render_output: None,
            audio_output: AudioOutputSelection::Device { required: false },
            window_gpu: None,
            product: None,
            product_overlays: false,
        }
    }
}

impl OutputConfig {
    /// Has the product show and hide its own overlay sets
    /// (`Graphics.ShowOverlaySet`), as a host with live debug does.
    pub fn with_product_overlays(mut self, followed: bool) -> Self {
        self.product_overlays = followed;
        self
    }

    /// The Product's manifest identity, which a scene snapshot records.
    pub fn with_product(mut self, id: impl Into<String>, title: impl Into<String>) -> Self {
        self.product = Some(scene_snapshot::SceneSnapshotProduct {
            id: id.into(),
            title: title.into(),
        });
        self
    }

    /// Renders the world in this process, to `output`, and plays its audio
    /// on the output device. The product host always selects one.
    pub fn with_render_output(mut self, output: RenderOutput) -> Self {
        self.render_output = Some(output);
        self
    }

    /// The manifest's `audio.output`: the watching pages, or this process's
    /// device and whether a missing one fails the load.
    pub fn with_audio_output(mut self, output: AudioOutputSelection) -> Self {
        self.audio_output = output;
        self
    }

    /// The desktop shell's device: in window output the runtime's renderer
    /// is built on it and the shell draws it.
    pub fn with_window_gpu(mut self, gpu: render_wgpu::Gpu) -> Self {
        self.window_gpu = Some(gpu);
        self
    }

    /// The product manifest's default light rigs, for a renderer in this
    /// process.
    pub fn with_default_lights(mut self, world: bool, viewmodel: bool) -> Self {
        self.renderer_options.default_world_lights = world;
        self.renderer_options.default_viewmodel_lights = viewmodel;
        self
    }

    /// The product manifest's renderer settings: the renderer's initial
    /// values, which `RendererSettings` changes at runtime.
    pub fn with_renderer_settings(
        mut self,
        settings: render_model::RendererSettingsDescriptor,
    ) -> Self {
        self.renderer_options.settings = settings;
        self
    }
}

/// Loads one NativeAOT C# library and creates its authoritative product state.
pub fn load(
    library_path: impl AsRef<Path>,
    content_root: impl AsRef<Path>,
    config: CsharpProductRuntimeConfig,
    outputs: OutputConfig,
) -> Result<CsharpProductRuntime, CsharpProductRuntimeError> {
    let content = CsharpProductContent::admit(content_root)?;
    load_admitted(library_path, content, config, outputs)
}

/// Loads one NativeAOT product from content already read and admitted before host startup.
pub fn load_admitted(
    library_path: impl AsRef<Path>,
    content: CsharpProductContent,
    config: CsharpProductRuntimeConfig,
    outputs: OutputConfig,
) -> Result<CsharpProductRuntime, CsharpProductRuntimeError> {
    load_beside(content, config, outputs, || {
        load_nativeaot(library_path.as_ref())
    })
}

/// Loads a product with `load` while its renderer is made: neither needs the
/// other, and each takes a good part of a start.
fn load_beside(
    content: CsharpProductContent,
    config: CsharpProductRuntimeConfig,
    outputs: OutputConfig,
    load: impl FnOnce() -> Result<LoadedProductApi, CsharpProductRuntimeError>,
) -> Result<CsharpProductRuntime, CsharpProductRuntimeError> {
    let loaded = std::cell::Cell::new(None);
    CsharpProductRuntime::load_admitted_with_outputs(
        content,
        config,
        |persistence_root, presentation| {
            NativeOutputs::start(outputs, persistence_root, presentation, || {
                loaded.set(Some(load()));
            })
        },
        || loaded.take().expect("the outputs started beside it"),
    )
}

/// Loads one ordinary managed C# product through the development-only
/// CoreCLR hostfxr path. The product still binds the generated native table
/// and executes against the same Engine services as NativeAOT.
pub fn load_coreclr(
    assembly_path: impl AsRef<Path>,
    runtime_config_path: impl AsRef<Path>,
    content_root: impl AsRef<Path>,
    config: CsharpProductRuntimeConfig,
    outputs: OutputConfig,
) -> Result<CsharpProductRuntime, CsharpProductRuntimeError> {
    let content = CsharpProductContent::admit(content_root)?;
    load_coreclr_admitted(assembly_path, runtime_config_path, content, config, outputs)
}

/// Loads a managed CoreCLR product from content already read and admitted
/// before host startup.
pub fn load_coreclr_admitted(
    assembly_path: impl AsRef<Path>,
    runtime_config_path: impl AsRef<Path>,
    content: CsharpProductContent,
    config: CsharpProductRuntimeConfig,
    outputs: OutputConfig,
) -> Result<CsharpProductRuntime, CsharpProductRuntimeError> {
    load_beside(content, config, outputs, || {
        load_coreclr_api(assembly_path.as_ref(), runtime_config_path.as_ref())
    })
}

fn load_nativeaot(path: &Path) -> Result<LoadedProductApi, CsharpProductRuntimeError> {
    // SAFETY: Loading is the explicitly requested trusted-first-party
    // product boundary. `Library` remains owned by `Self` until after the
    // product instance has been destroyed in `CsharpProductRuntime::drop`.
    let library = unsafe { Library::new(path) }.map_err(|error| {
        CsharpProductRuntimeError::new(
            "CSHARP_LIBRARY_LOAD",
            format!("{}: {error}", path.display()),
        )
    })?;
    // SAFETY: every function pointer is copied from a required fixed symbol
    // while the owning `Library` is retained in this struct.
    unsafe fn symbol<T: Copy>(
        library: &Library,
        name: &[u8],
    ) -> Result<T, CsharpProductRuntimeError> {
        // SAFETY: the API deliberately fixes the expected C ABI signatures;
        // a mismatched trusted product is outside this experiment's safety
        // contract and is rejected when an expected symbol is absent.
        unsafe { library.get::<T>(name) }
            .map(|value| *value)
            .map_err(|error| {
                CsharpProductRuntimeError::new(
                    "CSHARP_REQUIRED_EXPORT",
                    format!(
                        "required NativeAOT export `{}` is unavailable: {error}",
                        String::from_utf8_lossy(&name[..name.len() - 1])
                    ),
                )
            })
    }
    let bind: NativeProductBindV1 = unsafe { symbol(&library, b"rusty_product_bind_v1\0") }?;
    // NativeAOT initializes process-wide managed runtime support. It does not
    // provide a safe shared-library unload contract, so a successfully created
    // product keeps its library mapped until process exit after destroy.
    // SAFETY: `bind` is the library's generated V1 bind export, and the
    // table it returns is the library's own static.
    let product = unsafe { product_from_bind(bind) }?;
    // SAFETY: the table's functions are that library's exports, callable from
    // any thread, and the library is the `Kept` owner.
    unsafe {
        LoadedProductApi::from_bound_product(product, LoadedProductHost::Kept(Box::new(library)))
    }
}

fn load_coreclr_api(
    assembly_path: &Path,
    runtime_config_path: &Path,
) -> Result<LoadedProductApi, CsharpProductRuntimeError> {
    let assembly = coreclr_path(
        assembly_path,
        "CSHARP_CORECLR_ASSEMBLY",
        "managed product assembly",
    )?;
    let runtime_config = coreclr_path(
        runtime_config_path,
        "CSHARP_CORECLR_RUNTIMECONFIG",
        "managed product runtimeconfig",
    )?;
    let assembly_name = assembly_path
        .file_stem()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            CsharpProductRuntimeError::new(
                "CSHARP_CORECLR_ASSEMBLY",
                format!(
                    "managed product assembly `{}` needs a UTF-8 file stem",
                    assembly_path.display()
                ),
            )
        })?;
    let type_label = format!("Rusty.Engine.NativeProduct.ProductExports, {assembly_name}");
    let type_name = PdCString::from_os_str(&type_label).map_err(|error| {
        CsharpProductRuntimeError::new(
            "CSHARP_CORECLR_BIND_EXPORT",
            format!("could not encode generated product export type: {error}"),
        )
    })?;
    let method_name = PdCString::from_os_str("BindV1").expect("fixed managed method name");
    let dotnet_root = release_dotnet_root()?;
    let hostfxr = match &dotnet_root {
        Some(root) => nethost::load_hostfxr_with_dotnet_root(root),
        None => nethost::load_hostfxr(),
    }
    .map_err(|error| {
        CsharpProductRuntimeError::new(
            "CSHARP_CORECLR_HOSTFXR",
            format!("could not locate/load hostfxr: {error}"),
        )
    })?;
    let context = match &dotnet_root {
        Some(root) => hostfxr.initialize_for_runtime_config_with_dotnet_root(&runtime_config, root),
        None => hostfxr.initialize_for_runtime_config(&runtime_config),
    }
    .map_err(|error| {
        CsharpProductRuntimeError::new(
            "CSHARP_CORECLR_RUNTIMECONFIG",
            format!(
                "could not initialize CoreCLR from `{}`: {error}",
                runtime_config_path.display()
            ),
        )
    })?;
    let loader = context
        .get_delegate_loader_for_assembly(assembly)
        .map_err(|error| {
            CsharpProductRuntimeError::new(
                "CSHARP_CORECLR_BIND_EXPORT",
                format!(
                    "could not prepare generated product export from `{}`: {error}",
                    assembly_path.display()
                ),
            )
        })?;
    // `ProductExports.BindV1` is generated with UnmanagedCallersOnly and
    // `CallConvCdecl`; on the supported x64 hosts `system` is the native
    // ABI used by hostfxr's typed delegate loader.
    let bind = loader
        .get_function_with_unmanaged_callers_only::<CoreclrProductBindV1>(&type_name, &method_name)
        .map_err(|error| {
            CsharpProductRuntimeError::new(
                "CSHARP_CORECLR_BIND_EXPORT",
                format!("generated export `{type_label}.BindV1` is unavailable: {error}",),
            )
        })?;
    // SAFETY: `bind` is the hostfxr-resolved generated V1 entry point. No
    // product API storage is passed to the product; it returns a pointer to
    // its own table, which the managed side keeps allocated.
    let product = unsafe { product_from_bind_with(|host, product| bind(host, product)) }?;
    // SAFETY: the hostfxr context owns the initialized CoreCLR lifetime, so
    // the table's managed function pointers stay callable, from any thread,
    // until the runtime has destroyed the product and releases the context.
    unsafe {
        LoadedProductApi::from_bound_product(
            product,
            LoadedProductHost::Released(Box::new(context)),
        )
    }
}

/// The .NET runtime a release carries in `dotnet/` beside the host's `bin/`
/// (`rusty build --release`), so a player needs no installed .NET. Without
/// one, hostfxr is the installed runtime's.
fn release_dotnet_root() -> Result<Option<PdCString>, CsharpProductRuntimeError> {
    let root = std::env::current_exe()
        .ok()
        .and_then(|executable| Some(executable.parent()?.parent()?.join("dotnet")))
        .filter(|root| root.join("host/fxr").is_dir());
    root.map(|root| coreclr_path_string(&root, "CSHARP_CORECLR_HOSTFXR", "release .NET root"))
        .transpose()
}

fn coreclr_path(
    path: &Path,
    code: &'static str,
    label: &str,
) -> Result<PdCString, CsharpProductRuntimeError> {
    if !path.is_file() {
        return Err(CsharpProductRuntimeError::new(
            code,
            format!("{label} `{}` is not a file", path.display()),
        ));
    }
    coreclr_path_string(path, code, label)
}

fn coreclr_path_string(
    path: &Path,
    code: &'static str,
    label: &str,
) -> Result<PdCString, CsharpProductRuntimeError> {
    PdCString::from_os_str(path.as_os_str()).map_err(|error| {
        CsharpProductRuntimeError::new(
            code,
            format!(
                "{label} `{}` has an unsupported path: {error}",
                path.display()
            ),
        )
    })
}

/// The renderer, the audio device and the output jobs of the native host.
pub struct NativeOutputs {
    /// Present when audio plays on this process's output device.
    audio_output: Option<audio_output::AudioOutput>,
    /// The renderer, when the configuration selected an output: absent in
    /// runs that draw nothing (exercises, probes, tests).
    frame_output: Option<frame_output::FrameOutput>,
    /// Set when the product asks to end (`Host.RequestExit`); present only
    /// in window output, where ending closes the window.
    host_exit: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// The renderer's settings for the options menu; absent with the renderer.
    picture: Option<Picture>,
    /// Runs the product's RenderOutput jobs.
    render_outputs: render_output::OutputExecutor,
    /// What a scene snapshot records about the renderer and the Product.
    renderer_options: render_wgpu::RendererOptions,
    product: Option<scene_snapshot::SceneSnapshotProduct>,
}

/// The settings of the renderer behind `frames` as the options menu shows and
/// changes them, with the player's choices stored under `persistence_root`,
/// applying them now.
fn picture(frames: &frame_output::FrameOutput, persistence_root: Option<&Path>) -> Picture {
    let options = Arc::new(VideoOptions::open(persistence_root, frames.display()));
    frames.keep_what_is_drawn(Arc::clone(&options));
    let driver = frames.driver();
    let choices = options.choices();
    if !choices.is_empty() {
        driver.set_player_settings(choices);
    }
    Arc::new(move |change| {
        if let Some(change) = change {
            options.follow_window(&driver.settings_readout().player);
            driver.set_player_settings(options.change(change)?);
        }
        Ok(options.catalogue(&driver.settings_readout()))
    })
}

impl NativeOutputs {
    /// The renderer is made while `beside` runs; the rest starts after both.
    fn start(
        config: OutputConfig,
        persistence_root: Option<&Path>,
        presentation: &Arc<product_host_contracts::ProductHostPresentation>,
        beside: impl FnOnce(),
    ) -> Result<Self, CsharpProductRuntimeError> {
        // A stream's device asks for ray queries only when the settings it
        // starts with trace rays; the window's was made so (`main.rs`).
        let ray_queries =
            startup_settings(&config.renderer_options.settings, persistence_root).ray_traced();
        // The renderer on a thread of its own: what loads the product stays on
        // this one.
        let frame_output = std::thread::scope(|scope| {
            let frames = config.render_output.map(|output| {
                let (options, window_gpu) = (config.renderer_options, config.window_gpu.as_ref());
                scope.spawn(move || {
                    core_threads::run_above_normal();
                    frame_output::FrameOutput::start(output, options, window_gpu, ray_queries)
                })
            });
            beside();
            frames
                .map(|frames| {
                    frames
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .transpose()
        })?;
        if let Some(frames) = &frame_output {
            let driver = frames.driver();
            if config.product_overlays {
                driver.follow_product_overlays();
            }
            presentation.set_anchor_listener(move |anchors| {
                driver.set_viewport_anchors(anchors.clone());
            });
        }
        let picture = frame_output
            .as_ref()
            .map(|frames| picture(frames, persistence_root));
        // The process that draws the world plays its sound.
        let audio_output = match frame_output {
            Some(_) => audio_output::AudioOutput::open(config.audio_output)?,
            None => None,
        };
        // Image captures draw on the device the runtime draws with: a second
        // device beside it could be made while it names objects (`render_output`).
        let drawing = frame_output.as_ref().map(frame_output::FrameOutput::driver);
        let render_outputs = render_output::OutputExecutor::start(config.renderer_options, drawing)
            .map_err(|error| {
                CsharpProductRuntimeError::new(
                    "CSHARP_RENDER_OUTPUT",
                    format!("could not start the render output worker: {error}"),
                )
            })?;
        Ok(Self {
            audio_output,
            frame_output,
            host_exit: None,
            picture,
            render_outputs,
            renderer_options: config.renderer_options,
            product: config.product,
        })
    }

    /// The renderer's settings for the options menu
    /// (`PlayerOptions::show_picture`), when something is drawn.
    pub fn picture(&self) -> Option<Picture> {
        self.picture.clone()
    }

    /// The mixed audio the watching pages play, when audio output is
    /// `stream`.
    pub fn audio_stream(&self) -> Option<Arc<product_host::ProductHostAudioStream>> {
        self.audio_output
            .as_ref()
            .and_then(audio_output::AudioOutput::stream)
    }

    pub fn frame_stream(&self) -> Option<Arc<product_host::ProductHostFrameStream>> {
        self.frame_output
            .as_ref()
            .and_then(frame_output::FrameOutput::frames)
    }

    /// Tool captures of the rendered world, in stream or window output.
    pub fn frame_capture(&self) -> Option<product_host::ProductHostFrameCapture> {
        self.frame_output
            .as_ref()
            .map(frame_output::FrameOutput::capture)
    }

    /// The renderer the desktop shell draws, in window output.
    pub fn scene_driver(&self) -> Option<Arc<SceneDriver>> {
        self.frame_output
            .as_ref()
            .map(frame_output::FrameOutput::driver)
    }

    /// Set once the product asks to end, in window output; the host then
    /// closes the window and stops as closing it does.
    pub fn host_exit(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.host_exit.clone()
    }

    /// Where the desktop shell reports its frames and input, in window
    /// output.
    pub fn window_timing(&self) -> Option<Arc<WindowTiming>> {
        self.frame_output
            .as_ref()
            .and_then(frame_output::FrameOutput::window_timing)
    }
}

impl RuntimeOutputs for NativeOutputs {
    fn attach(&mut self, services: &mut EngineServiceSet) {
        if let Some(frames) = &self.frame_output {
            services.ingest_renderer_settings(frames.settings_readout());
            services.ingest_renderer_preparation(Some(frames.preparation()));
        }
        self.host_exit = self
            .frame_output
            .as_ref()
            .and_then(frame_output::FrameOutput::window_timing)
            .map(|_| services.enable_host_exit());
    }

    fn report_audio(
        &mut self,
        services: &mut EngineServiceSet,
    ) -> Result<(), CsharpProductRuntimeError> {
        match &mut self.audio_output {
            Some(audio) => audio.report(services),
            None => Ok(()),
        }
    }

    fn report_frames(&mut self, services: &mut EngineServiceSet) {
        if let Some(frames) = &mut self.frame_output {
            frames.report(services);
        }
    }

    fn watching(&self) -> bool {
        self.frame_output
            .as_ref()
            .is_none_or(frame_output::FrameOutput::watching)
    }

    fn record_input_step(&mut self, step: u64) {
        if let Some(frames) = &mut self.frame_output {
            frames.record_input_step(step);
        }
    }

    fn submit_render_output(&self, work: Vec<RenderOutputWork>) {
        self.render_outputs.submit(work);
    }

    fn take_played_audio(&self, outputs: &mut [RuntimePublication]) {
        if self.audio_output.is_some() {
            csharp_product_core::audio::take_audio_ops(outputs);
        }
    }

    fn realize_audio(
        &mut self,
        services: &EngineServiceSet,
        outputs: &mut Vec<RuntimePublication>,
    ) {
        if let Some(audio) = &mut self.audio_output {
            audio.realize(services, outputs);
        }
    }

    fn realize_frames(&mut self, services: &EngineServiceSet, call: SceneCall) {
        if let Some(frames) = &self.frame_output {
            frames.realize(services, call);
        }
        self.refresh_collision_wires(services);
    }

    fn rebaseline_audio(&mut self, services: &EngineServiceSet) {
        if let Some(audio) = &mut self.audio_output {
            audio.rebaseline(services);
        }
    }

    fn rebaseline_frames(&mut self, services: &EngineServiceSet, baseline: SceneCall) {
        if let Some(frames) = &self.frame_output {
            frames.rebaseline(services, baseline);
        }
    }

    fn device_news(&self) -> Option<DeviceNews> {
        let news = self.frame_output.as_ref()?.driver().take_news()?;
        Some(match news {
            render_wgpu::DeviceNews::Another(why) => DeviceNews::Another(why),
            render_wgpu::DeviceNews::Gone(why) => DeviceNews::Gone(why),
        })
    }

    fn draws(&self) -> bool {
        self.frame_output.is_some()
    }

    fn renderer_statistics(&self) -> Option<ProductHostRendererStatistics> {
        self.frame_output
            .as_ref()
            .map(frame_output::FrameOutput::statistics)
    }

    fn renderer_presentation(&self, runtime: serde_json::Value) -> Option<serde_json::Value> {
        self.frame_output
            .as_ref()
            .map(|frames| frames.presentation(runtime))
    }

    fn follow_simulation(&self, simulation: Simulation) {
        if let Some(frames) = &self.frame_output {
            frames.follow_simulation(simulation);
        }
    }

    fn follow_world_audio(&mut self, time: WorldTime, services: &EngineServiceSet) {
        if let Some(audio) = &mut self.audio_output {
            audio.follow_world(time, services);
        }
    }

    fn silence_audio(&mut self) {
        if let Some(audio) = &mut self.audio_output {
            audio.silence();
        }
    }

    /// Inspection, the gallery and the scene snapshot; collision wires then
    /// follow whatever the command moved (an observer, the scene).
    fn execute_debug(
        runtime: &mut CsharpProductRuntime,
        command: &str,
    ) -> Option<Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError>>
    {
        let answer = execute_output_debug(runtime, command)?;
        runtime
            .outputs()
            .refresh_collision_wires(runtime.services());
        Some(answer)
    }
}

fn execute_output_debug(
    runtime: &mut CsharpProductRuntime,
    command: &str,
) -> Option<Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError>> {
    let settled = |result| Some(Ok(ProductHostRuntimeReceipt::new(result, Vec::new())));
    if let Some(result) = runtime
        .outputs()
        .execute_inspect_debug(runtime.services(), command)
    {
        return settled(result);
    }
    // Inspection targets are the product's: its `inspect.targets` lists
    // them, and a framing on one reads that list first.
    let words: Vec<&str> = command.split_whitespace().collect();
    if matches!(
        words.as_slice(),
        ["engine.inspect.target"] | ["engine.inspect.target", "list"]
    ) {
        return Some(runtime.execute_product_debug(inspect_view::TARGETS_COMMAND));
    }
    if let ["engine.inspect.view", "frame", _, _, "target", _]
    | ["engine.inspect.view", "compare", _, _, "target", ..] = words.as_slice()
    {
        let listed = match runtime.execute_product_debug(inspect_view::TARGETS_COMMAND) {
            Ok(listed) => listed,
            Err(error) => return Some(Err(error)),
        };
        let (listing, outputs) = listed.into_parts();
        let targets = listing.succeeded().then_some(listing.message());
        let result = runtime
            .outputs()
            .execute_inspect_view(runtime.services(), command, targets)
            .expect("an engine.inspect.view command");
        return Some(Ok(ProductHostRuntimeReceipt::new(result, outputs)));
    }
    if let Some(result) = runtime
        .outputs()
        .execute_inspect_view(runtime.services(), command, None)
    {
        return settled(result);
    }
    let (outputs, services) = (runtime.outputs(), runtime.services());
    if let Some(frames) = outputs
        .frame_output
        .as_ref()
        .filter(|_| frame_output::is_inspection_command(command))
    {
        let answer =
            frames.execute_inspection(command, || outputs.refresh_collision_wires(services));
        return settled(match answer.map(|answer| pretty_json(&answer)) {
            Ok(Ok(message)) => ProductHostDebugResult::new(true, message),
            Ok(Err(error)) => return Some(Err(error)),
            Err(detail) => ProductHostDebugResult::new(false, detail),
        });
    }
    if let Some(frames) = outputs
        .frame_output
        .as_ref()
        .filter(|_| command.trim() == MEMORY_COMMAND)
    {
        return settled(match frames.memory().map(|answer| pretty_json(&answer)) {
            Ok(Ok(message)) => ProductHostDebugResult::new(true, message),
            Ok(Err(error)) => return Some(Err(error)),
            Err(detail) => ProductHostDebugResult::new(false, detail),
        });
    }
    if let Some(arguments) = command
        .trim()
        .strip_prefix(GALLERY_COMMAND)
        .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return settled(match start_gallery(runtime, arguments) {
            Ok(started) => ProductHostDebugResult::new(true, started),
            Err(detail) => ProductHostDebugResult::new(false, detail),
        });
    }
    if let Some(path) = command
        .trim()
        .strip_prefix(SCENE_SNAPSHOT_COMMAND)
        .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        let report = write_scene_snapshot(runtime, path.trim());
        return settled(match report.map(|report| pretty_json(&report)) {
            Ok(Ok(message)) => ProductHostDebugResult::new(true, message),
            Ok(Err(error)) => return Some(Err(error)),
            Err(detail) => ProductHostDebugResult::new(false, detail),
        });
    }
    None
}

/// Writes the committed scene, as a fresh renderer would be built from
/// it, with every renderer resource the Engine holds
/// (`engine.renderer.snapshot <path>`). A relative path resolves against
/// the host's working directory.
fn write_scene_snapshot(
    runtime: &CsharpProductRuntime,
    path: &str,
) -> Result<scene_snapshot::SceneSnapshotReport, String> {
    if path.is_empty() {
        return Err(format!("usage: {SCENE_SNAPSHOT_COMMAND} <path>"));
    }
    let outputs = runtime.outputs();
    let services = runtime.services();
    let scene = runtime
        .committed_scene()
        .map_err(|error| format!("{}: {}", error.code(), error.detail()))?;
    // The snapshot draws everything it holds, so the live scene takes in
    // what is still being prepared first and shows it from now on: the
    // two agree.
    if let Some(frames) = &outputs.frame_output {
        frames.driver().settle_prepared();
    }
    let metadata = scene_snapshot::SceneSnapshotMetadata {
        product: outputs.product.clone(),
        host: scene_snapshot::SceneSnapshotHost {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            abi_fingerprint: product_host_runtime_identity().fingerprint_hex(),
        },
        adapter: outputs
            .frame_output
            .as_ref()
            .map(|frames| frames.driver().gpu().adapter_summary().line()),
        written_at_unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64),
        options: outputs.renderer_options.into(),
        player_settings: outputs
            .frame_output
            .as_ref()
            .map(|frames| frames.driver().settings_readout().player)
            .unwrap_or_default(),
    };
    let resources = services
        .renderer_resources()
        .map(|resource| (resource.resource(), resource.bytes()));
    // The fog regions' cells and the living particles are the live
    // renderer's realization, not the committed scene's: the snapshot
    // carries them as they are.
    let evolved = outputs
        .frame_output
        .as_ref()
        .map(|frames| scene_snapshot::Evolved {
            fog_field: frames.driver().fog_field(),
            particles: frames.driver().living_particles(),
        })
        .unwrap_or_default();
    scene_snapshot::write_scene_snapshot(Path::new(path), &metadata, scene, resources, &evolved)
}

/// Snapshots the view into `<directory>/scene.rscene` and starts
/// `rusty-scene-render --gallery` on it beside this host, so the game
/// keeps running while the gallery draws (docs/performance.md, "Feature
/// gallery").
fn start_gallery(runtime: &CsharpProductRuntime, arguments: &str) -> Result<String, String> {
    let usage = || format!("usage: {GALLERY_COMMAND} <directory> [width height]");
    let mut words = arguments.split_whitespace();
    let directory = PathBuf::from(words.next().ok_or_else(usage)?);
    let size = words
        .map(|word| word.parse::<u32>().ok().filter(|value| *value > 0))
        .collect::<Option<Vec<u32>>>()
        .ok_or_else(usage)?;
    let (width, height) = match size.as_slice() {
        [] => (1920, 1080),
        [width, height] => (*width, *height),
        _ => return Err(usage()),
    };
    if runtime.outputs().frame_output.is_none() {
        return Err("this runtime draws nothing, so it has no gallery".to_owned());
    }
    let renderer = std::env::current_exe()
        .map_err(|error| error.to_string())?
        .with_file_name(format!(
            "rusty-scene-render{}",
            std::env::consts::EXE_SUFFIX
        ));
    if !renderer.is_file() {
        return Err(format!(
            "{} is not beside this host: the gallery draws with it",
            renderer.display()
        ));
    }
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    let scene = directory.join("scene.rscene");
    write_scene_snapshot(runtime, &scene.display().to_string())?;
    let log = std::fs::File::create(directory.join("gallery.log"))
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    let mut child = std::process::Command::new(&renderer)
        .arg(&scene)
        .arg("--gallery")
        .arg(&directory)
        .args([
            "--width",
            &width.to_string(),
            "--height",
            &height.to_string(),
        ])
        .stdout(log.try_clone().map_err(|error| error.to_string())?)
        .stderr(log)
        .spawn()
        .map_err(|error| format!("{}: {error}", renderer.display()))?;
    let pid = child.id();
    // Reaped when it ends; the game does not wait for it.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(format!(
        "drawing the feature gallery of this view into {} (rusty-scene-render, pid {pid}): sheet.png and gallery.md appear there when it is done, about a second a feature",
        directory.display()
    ))
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use product_host_contracts::ProductHostRuntime as _;
    use render_presentation::SceneChange;
    use runtime_lifecycle::RuntimeInstanceId;

    use super::*;

    const ABI_OK: i32 = 1;

    unsafe extern "C" fn create(
        _args: *const NativeProductCreateArgs,
        handle: *mut *mut c_void,
        _error: *mut NativeProductCallError,
    ) -> i32 {
        // SAFETY: the host passes writable storage for the handle, which no
        // callback here dereferences.
        unsafe { *handle = std::ptr::NonNull::<u8>::dangling().as_ptr().cast() };
        ABI_OK
    }

    unsafe extern "C" fn action(_handle: *mut c_void) -> i32 {
        ABI_OK
    }

    unsafe extern "C" fn update(
        _handle: *mut c_void,
        _args: *const NativeProductUpdateArgs,
        _result: *mut NativeProductUpdateResult,
    ) -> i32 {
        ABI_OK
    }

    unsafe extern "C" fn destroy(_handle: *mut c_void) {}

    unsafe extern "C" fn paused_intents(
        _handle: *mut c_void,
        _events: *const NativeInputEvent,
        _count: usize,
    ) -> i32 {
        ABI_OK
    }

    unsafe extern "C" fn execute_debug(
        _handle: *mut c_void,
        _command: *const NativeUtf8Slice,
        result: *mut NativeProductDebugResult,
    ) -> i32 {
        // SAFETY: the host passes writable storage for the result.
        unsafe { *result = debug_result(0, b"unknown command") };
        ABI_OK
    }

    unsafe extern "C" fn describe_debug(
        _handle: *mut c_void,
        result: *mut NativeProductDebugResult,
    ) -> i32 {
        // SAFETY: the host passes writable storage for the result.
        unsafe { *result = debug_result(1, br#"{"available":true,"commands":[]}"#) };
        ABI_OK
    }

    fn debug_result(succeeded: u8, message: &'static [u8]) -> NativeProductDebugResult {
        NativeProductDebugResult {
            succeeded,
            message: NativeUtf8Slice {
                bytes: message.as_ptr(),
                len: message.len(),
            },
        }
    }

    unsafe extern "C" fn release_debug_result(
        _handle: *mut c_void,
        _result: *const NativeProductDebugResult,
    ) {
    }

    unsafe extern "C" fn observe_runtime(
        _handle: *mut c_void,
        _facts: *const NativeProductRuntimeFacts,
    ) {
    }

    unsafe extern "C" fn read_call_error(
        _handle: *mut c_void,
        result: *mut NativeProductCallError,
    ) -> i32 {
        // SAFETY: the host passes writable storage for the result.
        unsafe { *result = NativeProductCallError::default() };
        ABI_OK
    }

    unsafe extern "C" fn release_call_error(
        _handle: *mut c_void,
        _result: *const NativeProductCallError,
    ) {
    }

    /// A product that commits nothing, on outputs that draw nothing.
    fn idle_runtime(root: &Path) -> CsharpProductRuntime {
        std::fs::create_dir_all(root).expect("fixture content root");
        std::fs::write(
            root.join(product_container::CONTENT_INDEX),
            br#"{"files":[]}"#,
        )
        .expect("fixture content index");
        let content = CsharpProductContent::admit(root).expect("fixture content");
        load_beside(
            content,
            CsharpProductRuntimeConfig::new(
                RuntimeInstanceId::new(1),
                CsharpProductRuntime::standard_realtime_config(),
                Vec::new(),
            ),
            OutputConfig::default(),
            // SAFETY: the table is this test's own functions.
            || unsafe {
                LoadedProductApi::from_bound_product(
                    NativeProductApi {
                        create: Some(create),
                        start: Some(action),
                        update: Some(update),
                        pause: Some(action),
                        resume: Some(action),
                        restart: Some(action),
                        shutdown: Some(action),
                        destroy: Some(destroy),
                        paused_intents: Some(paused_intents),
                        execute_debug: Some(execute_debug),
                        describe_debug: Some(describe_debug),
                        release_debug_result: Some(release_debug_result),
                        observe_runtime: Some(observe_runtime),
                        read_call_error: Some(read_call_error),
                        release_call_error: Some(release_call_error),
                    },
                    LoadedProductHost::Released(Box::new(())),
                )
            },
        )
        .expect("fixture runtime")
    }

    #[test]
    fn the_scene_snapshot_command_writes_the_committed_scene_without_a_renderer() {
        let root = std::env::temp_dir().join(format!(
            "csharp-product-runtime-scene-snapshot-{}",
            std::process::id()
        ));
        let mut runtime = idle_runtime(&root);
        let (usage, _) = runtime
            .execute_debug("engine.renderer.snapshot")
            .expect("a snapshot without a path completes")
            .into_parts();
        assert!(!usage.succeeded() && usage.message().contains("<path>"));
        let path = root.join("scene.rscene");
        let (written, _) = runtime
            .execute_debug(&format!("engine.renderer.snapshot {}", path.display()))
            .expect("snapshot completes")
            .into_parts();
        assert!(written.succeeded(), "{}", written.message());
        let report: serde_json::Value = serde_json::from_str(written.message()).unwrap();
        assert_eq!(report["path"], path.display().to_string());
        let snapshot = scene_snapshot::SceneSnapshot::open(&path).expect("snapshot reads back");
        assert_eq!(
            snapshot.metadata.host.abi_fingerprint,
            product_host_runtime_identity().fingerprint_hex()
        );
        let changes = &snapshot.scene.changes;
        assert!(changes
            .iter()
            .any(|change| matches!(change, SceneChange::Frame(_))));
        assert!(changes
            .iter()
            .any(|change| matches!(change, SceneChange::ViewComposition(_))));
        let (catalog, _) = runtime.describe_debug().expect("catalog").into_parts();
        let catalog = serde_json::to_value(catalog).unwrap();
        assert!(catalog["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["name"] == "engine.renderer.snapshot"));
        drop(runtime);
        std::fs::remove_dir_all(root).expect("remove snapshot fixture content");
    }
}
