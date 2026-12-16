//! The browser's product host.
//!
//! A page supplies three things: the product's bound table, the host clock
//! and its input. This driver hands them to the call library the desktop host
//! runs (`csharp-product-core`), through the scheduler step the desktop host
//! loop calls (`product_host::advance_realtime_with_input_and_publish`), and
//! gives back what those calls publish. It decides nothing about when a
//! product updates, settles, rebaselines or publishes.
//!
//! The product runs on outputs that are not there (`()`): its renderer
//! publications leave here as they were committed, for the page's renderer.

use std::path::Path;

use csharp_product_core::{
    product_from_bind, CsharpProductContent, CsharpProductRuntime, CsharpProductRuntimeConfig,
    LoadedProductApi, LoadedProductHost, NativeInputCursorMode, NativeProductBindV1,
};
use product_host::{
    advance_realtime_with_input_and_publish, CanonicalU64, ProductHostInputBatch,
    ProductHostLifecycleOperation, ProductHostOperationOwner, ProductHostQueuedInput,
    ProductHostRuntimeError, RuntimePublication,
};
use runtime_input::{DirectInputIntentDescriptor, IntentValueKind};
use runtime_lifecycle::{RuntimeInstanceId, RuntimeLifecycleConfig};

mod exports;

/// One product, bound and created, with the page's pending input and what
/// its calls have published since the page last took it.
pub struct WebHost {
    owner: ProductHostOperationOwner<CsharpProductRuntime>,
    mailbox: Vec<ProductHostQueuedInput>,
    published: Vec<RuntimePublication>,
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

impl WebHost {
    /// Creates the product staged at `product` (the directory `product.json`
    /// is in) from its generated bind export.
    ///
    /// # Safety
    ///
    /// `bind` is the generated V1 bind export of a product linked into this
    /// module.
    pub unsafe fn start(product: &Path, bind: NativeProductBindV1) -> Result<Self, String> {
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

    /// Creates the product staged at `product` from a table bound by `bind`.
    pub fn start_with(
        product: &Path,
        bind: impl FnOnce() -> Result<LoadedProductApi, csharp_product_core::CsharpProductRuntimeError>,
    ) -> Result<Self, String> {
        let manifest = std::fs::read(product.join("product.json"))
            .map_err(|error| format!("{}: {error}", product.join("product.json").display()))?;
        let manifest: Manifest =
            serde_json::from_slice(&manifest).map_err(|error| format!("product.json: {error}"))?;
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
        let content = CsharpProductContent::admit(product.join(&manifest.content.root))
            .map_err(|error| error.to_string())?;
        let runtime = CsharpProductRuntime::load_admitted_with(content, config, bind)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            owner: ProductHostOperationOwner::new(runtime),
            mailbox: Vec::new(),
            published: Vec::new(),
            refused: Vec::new(),
        })
    }

    /// Attaches the page: the product starts, and its binding and committed
    /// world are published.
    pub fn connect(&mut self) -> Result<(), ProductHostRuntimeError> {
        let (_, outputs) = self.owner.connect()?.into_parts();
        self.published.extend(outputs);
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
        let published = std::cell::RefCell::new(&mut self.published);
        let (refused, _attribution) = advance_realtime_with_input_and_publish(
            &self.owner,
            || (mailbox, false),
            CanonicalU64::new(host_ns),
            |receipt| published.borrow_mut().extend(receipt.into_parts().1),
            |receipt| published.borrow_mut().extend(receipt.into_parts().1),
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
        let (_, outputs) = self.owner.lifecycle(operation)?.into_parts();
        self.published.extend(outputs);
        Ok(())
    }

    /// What the product's calls published since the last take, in order.
    pub fn take_published(&mut self) -> Vec<RuntimePublication> {
        std::mem::take(&mut self.published)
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
