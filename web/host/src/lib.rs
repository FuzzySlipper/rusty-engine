//! The browser's product host.
//!
//! A page supplies three things: the product's bound table, the host clock
//! and its input. This driver hands them to the call library the desktop host
//! runs (`csharp-product-core`), through the observation the desktop host's
//! loop makes (`product_host_contracts::observe_and_publish`), and gives back what those
//! calls publish, in the order the desktop host does
//! (`product_host_contracts::input_page_outputs`, `operation_page_outputs`). It decides
//! nothing about when a product updates, settles, rebaselines or publishes.
//!
//! The product's renderer output is the renderer module beside this one
//! (`renderer`), when the page has attached it; without one its renderer
//! publications leave here with the rest, as they were committed. Its sound
//! is played the same way (`sound`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use csharp_engine_services::PlayerOptions;
use csharp_product_core::manifest::{
    ProductRendererSettings, ProductRuntimeSettings, RuntimeManifest, PRODUCT_MANIFEST_NAME,
};
use csharp_product_core::{
    product_from_bind, CsharpProductContent, CsharpProductRuntime, LoadedProductApi,
    LoadedProductHost, NativeProductBindV1, ProductSource,
};
use product_host_contracts::{
    execute_debug_with_input_and_publish, observe_and_publish, CanonicalU64,
    ProductHostDebugCatalog, ProductHostDebugResult, ProductHostInputBatch, ProductHostInputResult,
    ProductHostLifecycleOperation, ProductHostObservation, ProductHostOperationOwner,
    ProductHostOperationResult, ProductHostPresentation, ProductHostPresentationReport,
    ProductHostQueuedInput, ProductHostRuntime, ProductHostRuntimeError, ProductHostRuntimeReceipt,
    ProductHostUiFiles, RuntimePublication,
};
use render_model::RendererSettingsOverrides;
use runtime_lifecycle::RuntimeInstanceId;

mod exports;
mod renderer;
mod sound;
mod video_options;

pub use renderer::WebOutputs;

/// What one runtime call answered and published: the receipt the desktop
/// host answers a page's request with.
pub struct Receipt {
    pub outcome: Outcome,
    pub published: Vec<RuntimePublication>,
}

/// A receipt's typed result. An input or an operation the runtime did not
/// take is an outcome with `accepted` false, not an error.
#[derive(serde::Serialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase")]
pub enum Outcome {
    Input(ProductHostInputResult),
    Operation(ProductHostOperationResult),
    Debug(ProductHostDebugResult),
    DebugCatalog(ProductHostDebugCatalog),
}

impl Receipt {
    fn input(receipt: ProductHostRuntimeReceipt<ProductHostInputResult>) -> Self {
        let (result, published) = receipt.into_parts();
        Self {
            outcome: Outcome::Input(result),
            published,
        }
    }

    fn operation(receipt: ProductHostRuntimeReceipt<ProductHostOperationResult>) -> Self {
        let (result, published) = receipt.into_parts();
        Self {
            outcome: Outcome::Operation(result),
            published,
        }
    }

    fn debug(receipt: ProductHostRuntimeReceipt<ProductHostDebugResult>) -> Self {
        let (result, published) = receipt.into_parts();
        Self {
            outcome: Outcome::Debug(result),
            published,
        }
    }
}

/// One product, bound and created, with the page's pending input and what
/// its calls have answered since the page last took it.
pub struct WebHost {
    owner: ProductHostOperationOwner<CsharpProductRuntime<WebOutputs>>,
    /// The player's options, for the page's menu.
    pub player_options: Arc<PlayerOptions>,
    /// Where the page reports how it presents the product.
    presentation: Arc<ProductHostPresentation>,
    /// The images and fonts the product granted its UI.
    ui_files: ProductHostUiFiles,
    mailbox: Vec<ProductHostQueuedInput>,
    receipts: Vec<Receipt>,
    /// Input the runtime refused, which the scheduled step went on past.
    refused: Vec<ProductHostRuntimeError>,
}

/// A staged Product as its manifest describes it, before it is created:
/// the manifest as `csharp_product_core::manifest` reads it for every host.
pub struct StagedProduct {
    /// The staged Product: a directory, or the container a page's
    /// `product.rpak` is (`rusty build --web`).
    source: ProductSource,
    /// The content root within `source`.
    content: String,
    runtime: ProductRuntimeSettings,
    renderer: ProductRendererSettings,
    /// Where the product's saves are kept, when the page gave them a place.
    persistence_root: Option<PathBuf>,
    /// Whether what is written there outlives the page.
    persistence_lasts: bool,
    /// Where the product's relative container paths resolve.
    installed_content: Option<PathBuf>,
}

impl StagedProduct {
    /// Reads the manifest of the product staged at `root`: the directory
    /// `product.json` is in, or a container holding it, as a desktop host
    /// reads a release's `product.rpak`.
    pub fn read(root: &Path) -> Result<Self, String> {
        let source = ProductSource::open(root).map_err(|error| error.to_string())?;
        let bytes = source
            .read(PRODUCT_MANIFEST_NAME)
            .map_err(|error| format!("{}: {error}", root.join(PRODUCT_MANIFEST_NAME).display()))?;
        let manifest = RuntimeManifest::parse(&bytes)?;
        Ok(Self {
            content: manifest.content.root.clone(),
            source,
            runtime: ProductRuntimeSettings::from_manifest(&manifest.lifecycle, &manifest.input)?,
            renderer: ProductRendererSettings::from_manifest(manifest.renderer)?,
            persistence_root: None,
            persistence_lasts: false,
            installed_content: None,
        })
    }

    /// Keeps the product's saves under `root`, a directory of the module's
    /// file system. Without one the product's persistence refuses, as on a
    /// desktop host started without a root. Where what is written does not
    /// last (`lasts`), the page's files are read and each write fails.
    pub fn set_persistence_root(&mut self, root: &Path, lasts: bool) {
        self.persistence_root = Some(root.to_owned());
        self.persistence_lasts = lasts;
    }

    /// Resolves the product's relative container paths
    /// (`ProductContentBundle.OpenContainer`) under `directory` of the
    /// module's file system, where the page puts the containers it is given,
    /// as a desktop host resolves them beside the product.
    pub fn set_installed_content(&mut self, directory: &Path) {
        self.installed_content = Some(directory.to_owned());
    }

    /// Where the product's saves are kept, when the page gave them a place.
    pub fn persistence_root(&self) -> Option<&Path> {
        self.persistence_root.as_deref()
    }

    /// Whether what is written under the root outlives the page.
    pub fn persistence_lasts(&self) -> bool {
        self.persistence_lasts
    }

    /// What the product's renderer starts from, wherever it runs, with the
    /// `player`'s video options.
    pub fn renderer_options(&self, player: RendererSettingsOverrides) -> rusty_web_wire::Options {
        let (default_world_lights, default_viewmodel_lights) = self.renderer.enabled();
        rusty_web_wire::Options {
            settings: self.renderer.settings,
            player,
            default_world_lights,
            default_viewmodel_lights,
        }
    }
}

impl WebHost {
    /// Creates a staged product from its generated bind export.
    ///
    /// # Safety
    ///
    /// `bind` is the generated V1 bind export of a product linked into this
    /// module.
    pub unsafe fn start(
        product: &StagedProduct,
        bind: NativeProductBindV1,
    ) -> Result<Self, String> {
        Self::start_with(product, || {
            // SAFETY: the caller's contract; the export answers with the
            // product's own table.
            let product = unsafe { product_from_bind(bind) }?;
            // SAFETY: nothing keeps a product linked into this module
            // callable; it is part of the module, which has one thread.
            unsafe {
                LoadedProductApi::from_bound_product(
                    product,
                    LoadedProductHost::Released(Box::new(())),
                )
            }
        })
    }

    /// Creates a staged product from a table bound by `bind`.
    pub fn start_with(
        product: &StagedProduct,
        bind: impl FnOnce() -> Result<LoadedProductApi, csharp_product_core::CsharpProductRuntimeError>,
    ) -> Result<Self, String> {
        let mut config = product.runtime.config(RuntimeInstanceId::new(1));
        if let Some(root) = &product.persistence_root {
            config = config.with_persistence_root(root);
        }
        if let Some(directory) = &product.installed_content {
            config = config.with_installed_content(directory);
        }
        let content = CsharpProductContent::admit_from(&product.source, &product.content)
            .map_err(|error| error.to_string())?;
        let runtime = CsharpProductRuntime::load_admitted_with(content, config, bind)
            .map_err(|error| error.to_string())?;
        let presentation = runtime.presentation();
        presentation.set_anchor_listener(renderer::follow_anchors);
        let ui_files = runtime.ui_files();
        let player_options = runtime.services().player_options();
        player_options.show_picture(Arc::new(video_options::answer));
        if !product.persistence_lasts {
            player_options.for_session();
        }
        Ok(Self {
            player_options,
            owner: ProductHostOperationOwner::new(runtime),
            presentation,
            ui_files,
            mailbox: Vec::new(),
            receipts: Vec::new(),
            refused: Vec::new(),
        })
    }

    /// Attaches the page: the product starts, and its binding and committed
    /// world are published.
    pub fn connect(&mut self) -> Result<(), ProductHostRuntimeError> {
        self.receipts
            .push(Receipt::operation(self.owner.connect()?));
        Ok(())
    }

    /// Queues one batch of the page's input for the next observation.
    pub fn queue_input(&mut self, batch: ProductHostInputBatch) {
        self.mailbox.push(ProductHostQueuedInput::Page(batch));
    }

    /// One observation of the host clock at `host_ns`: the one the desktop
    /// host's loop makes ([`observe_and_publish`]).
    ///
    /// Answers whether the product goes on being observed: a faulted or shut
    /// down one changes nothing more until the page calls it (a resume, say).
    pub fn observe(&mut self, host_ns: u64) -> Result<bool, ProductHostRuntimeError> {
        let receipts = std::cell::RefCell::new(&mut self.receipts);
        let mailbox = &mut self.mailbox;
        let observation = observe_and_publish(
            &self.owner,
            || Some(CanonicalU64::new(host_ns)),
            || (std::mem::take(mailbox), false),
            |receipt| receipts.borrow_mut().push(Receipt::input(receipt)),
            |receipt| receipts.borrow_mut().push(Receipt::operation(receipt)),
            |_| {},
            || {},
        )?;
        match observation {
            ProductHostObservation::Advanced {
                input_errors,
                update,
            } => {
                self.refused.extend(input_errors);
                update?;
            }
            ProductHostObservation::Delivered { input_errors } => self.refused.extend(input_errors),
            ProductHostObservation::NotDue | ProductHostObservation::Waiting => {}
            ProductHostObservation::Faulted | ProductHostObservation::Shutdown => return Ok(false),
        }
        Ok(true)
    }

    /// Runs one debug command, as the desktop host's `debug/execute` route
    /// does: the queued input reaches the product first. A command the
    /// product or the Engine answered, failed or not, is a receipt; an error
    /// is a failure of the call (the product faulted, say).
    pub fn debug(&mut self, command: &str) -> Result<(), ProductHostRuntimeError> {
        let receipts = std::cell::RefCell::new(&mut self.receipts);
        let mailbox = &mut self.mailbox;
        let (refused, answer) = execute_debug_with_input_and_publish(
            &self.owner,
            || (std::mem::take(mailbox), false),
            command,
            |receipt| receipts.borrow_mut().push(Receipt::input(receipt)),
            |receipt| receipts.borrow_mut().push(Receipt::operation(receipt)),
        )?;
        self.refused.extend(refused);
        self.receipts.push(Receipt::debug(answer?));
        Ok(())
    }

    /// Names the debug commands there are, as the desktop host's
    /// `debug/catalog` route does.
    pub fn debug_catalog(&mut self) -> Result<(), ProductHostRuntimeError> {
        let (catalog, published) = self.owner.describe_debug()?.into_parts();
        self.receipts.push(Receipt {
            outcome: Outcome::DebugCatalog(catalog),
            published,
        });
        Ok(())
    }

    pub fn lifecycle(
        &mut self,
        operation: ProductHostLifecycleOperation,
    ) -> Result<(), ProductHostRuntimeError> {
        self.receipts
            .push(Receipt::operation(self.owner.lifecycle(operation)?));
        Ok(())
    }

    /// Takes the page's report of how it presents the product: its size,
    /// scale and anchored rects. The renderer follows the anchors at once
    /// and the product reads the rest (`CameraView.ReadSurface`).
    pub fn present(&self, report: ProductHostPresentationReport) -> Result<(), String> {
        self.presentation.accept(report).map_err(str::to_owned)
    }

    /// An image or font the product granted its UI, by the ID its URL ends
    /// with: what it is served as, and its bytes.
    pub fn ui_file(&self, id: u64) -> Option<(&'static str, Arc<[u8]>)> {
        (self.ui_files)(id)
    }

    /// Hands a renderer on another graphics device the whole scene, whatever
    /// the product's state: before its first frame and once it stands, no
    /// observation does ([`observe_and_publish`]).
    pub fn serve_outputs(&mut self) {
        let _ = (self.owner.session()).with_locked(|runtime| runtime.serve_outputs());
    }

    /// What the runtime's calls answered since the last take, in order.
    pub fn take_receipts(&mut self) -> Vec<Receipt> {
        std::mem::take(&mut self.receipts)
    }

    /// Input the runtime refused since the last take.
    pub fn take_refused(&mut self) -> Vec<ProductHostRuntimeError> {
        std::mem::take(&mut self.refused)
    }
}
