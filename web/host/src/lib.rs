//! The browser's product host.
//!
//! A page supplies three things: the product's bound table, the host clock
//! and its input. This driver hands them to the call library the desktop host
//! runs (`csharp-product-core`), through the scheduler step the desktop host
//! loop calls (`product_host::advance_realtime_with_input_and_publish`), and
//! gives back what those calls publish. It decides nothing about when a
//! product updates, settles, rebaselines or publishes.
//!
//! The product's renderer output is the renderer module beside this one
//! (`renderer`), when the page has attached it; without one its renderer
//! publications leave here with the rest, as they were committed.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use csharp_product_core::manifest::{
    ManifestRenderer, ProductRendererSettings, PRODUCT_MANIFEST_NAME,
};
use csharp_product_core::{
    product_from_bind, CsharpProductContent, CsharpProductRuntime, CsharpProductRuntimeConfig,
    LoadedProductApi, LoadedProductHost, NativeInputCursorMode, NativeProductBindV1,
};
use product_host::{
    advance_realtime_with_input_and_publish, CanonicalU64, ProductHostInputBatch,
    ProductHostInputResult, ProductHostLifecycleOperation, ProductHostOperationOwner,
    ProductHostOperationResult, ProductHostPresentation, ProductHostPresentationReport,
    ProductHostQueuedInput, ProductHostRuntimeError, ProductHostRuntimeReceipt, ProductHostUiFiles,
    RuntimePublication,
};
use runtime_input::{DirectInputIntentDescriptor, IntentValueKind};
use runtime_lifecycle::{RuntimeInstanceId, RuntimeLifecycleConfig};

mod exports;
mod renderer;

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
}

/// One product, bound and created, with the page's pending input and what
/// its calls have answered since the page last took it.
pub struct WebHost {
    owner: ProductHostOperationOwner<CsharpProductRuntime<WebOutputs>>,
    /// Where the page reports how it presents the product.
    presentation: Arc<ProductHostPresentation>,
    /// The images and fonts the product granted its UI.
    ui_files: ProductHostUiFiles,
    mailbox: Vec<ProductHostQueuedInput>,
    receipts: Vec<Receipt>,
    /// Input the runtime refused, which the scheduled step went on past.
    refused: Vec<ProductHostRuntimeError>,
}

/// What the driver reads of a staged Product's `product.json`.
#[derive(serde::Deserialize)]
struct Manifest {
    content: ManifestContent,
    lifecycle: ManifestLifecycle,
    #[serde(default)]
    input: ManifestInput,
    #[serde(default)]
    renderer: ManifestRenderer,
}

#[derive(serde::Deserialize)]
struct ManifestContent {
    root: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestLifecycle {
    fixed_step: ManifestFixedStep,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFixedStep {
    hz: u32,
    max_catch_up_steps: u32,
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ManifestInput {
    cursor_mode: Option<String>,
    #[serde(default)]
    intents: Vec<ManifestIntent>,
}

#[derive(serde::Deserialize)]
struct ManifestIntent {
    id: String,
    value: String,
}

/// A staged Product as its manifest describes it, before it is created.
pub struct StagedProduct {
    root: PathBuf,
    manifest: Manifest,
    renderer: ProductRendererSettings,
}

impl StagedProduct {
    /// Reads the manifest of the product staged at `root` (the directory
    /// `product.json` is in).
    pub fn read(root: &Path) -> Result<Self, String> {
        let manifest = std::fs::read(root.join(PRODUCT_MANIFEST_NAME))
            .map_err(|error| format!("{}: {error}", root.join(PRODUCT_MANIFEST_NAME).display()))?;
        let mut manifest: Manifest =
            serde_json::from_slice(&manifest).map_err(|error| format!("product.json: {error}"))?;
        let renderer =
            ProductRendererSettings::from_manifest(std::mem::take(&mut manifest.renderer))?;
        Ok(Self {
            root: root.to_owned(),
            manifest,
            renderer,
        })
    }

    /// What the product's renderer starts from, wherever it runs.
    pub fn renderer_options(&self) -> rusty_web_wire::Options {
        let (default_world_lights, default_viewmodel_lights) = self.renderer.enabled();
        rusty_web_wire::Options {
            settings: self.renderer.settings,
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
        let StagedProduct { root, manifest, .. } = product;
        let lifecycle = RuntimeLifecycleConfig::new(
            manifest.lifecycle.fixed_step.hz,
            manifest.lifecycle.fixed_step.max_catch_up_steps,
        )
        .map_err(|error| format!("product.json lifecycle.fixedStep: {error}"))?;
        let intents = manifest
            .input
            .intents
            .iter()
            .map(direct_intent)
            .collect::<Result<Vec<_>, _>>()?;
        let cursor_mode = match manifest.input.cursor_mode.as_deref() {
            Some("unlocked") => NativeInputCursorMode::Unlocked,
            _ => NativeInputCursorMode::PointerLock,
        };
        let config = CsharpProductRuntimeConfig::new(RuntimeInstanceId::new(1), lifecycle, intents)
            .with_input_cursor_mode(cursor_mode);
        let content = CsharpProductContent::admit(root.join(&manifest.content.root))
            .map_err(|error| error.to_string())?;
        let runtime = CsharpProductRuntime::load_admitted_with(content, config, bind)
            .map_err(|error| error.to_string())?;
        let presentation = runtime.presentation();
        presentation.set_anchor_listener(renderer::follow_anchors);
        let ui_files = runtime.ui_files();
        Ok(Self {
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

    /// One observation of the host clock: the queued input is delivered and
    /// realtime advances to `host_ns`, as the desktop host's loop does it.
    pub fn observe(&mut self, host_ns: u64) -> Result<(), ProductHostRuntimeError> {
        let mailbox = std::mem::take(&mut self.mailbox);
        let receipts = std::cell::RefCell::new(&mut self.receipts);
        let (refused, _attribution) = advance_realtime_with_input_and_publish(
            &self.owner,
            || (mailbox, false),
            CanonicalU64::new(host_ns),
            |receipt| receipts.borrow_mut().push(Receipt::input(receipt)),
            |receipt| receipts.borrow_mut().push(Receipt::operation(receipt)),
            || {},
            || {},
        )?;
        self.refused.extend(refused);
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

    /// What the runtime's calls answered since the last take, in order.
    pub fn take_receipts(&mut self) -> Vec<Receipt> {
        std::mem::take(&mut self.receipts)
    }

    /// Input the runtime refused since the last take.
    pub fn take_refused(&mut self) -> Vec<ProductHostRuntimeError> {
        std::mem::take(&mut self.refused)
    }
}

fn direct_intent(intent: &ManifestIntent) -> Result<DirectInputIntentDescriptor, String> {
    if let Some(contract) = intent.value.strip_prefix("payload:") {
        return Ok(DirectInputIntentDescriptor::product_payload(
            &intent.id, contract,
        ));
    }
    let kind = match intent.value.as_str() {
        "digital" => IntentValueKind::Digital,
        "axis" => IntentValueKind::Axis,
        other => return Err(format!("product.json input intent {}: {other}", intent.id)),
    };
    DirectInputIntentDescriptor::new(&intent.id, kind).map_err(|error| error.to_string())
}
