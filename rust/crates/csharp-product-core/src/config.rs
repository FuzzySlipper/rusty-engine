use super::*;

/// Explicit standard-runtime configuration. Lifecycle selection, direct input
/// descriptors, and physical mappings are Engine-owned host configuration,
/// not product policy.
#[derive(Clone)]
pub struct CsharpProductRuntimeConfig {
    /// The host/supervisor-owned identity for this loaded runtime incarnation.
    /// It is deliberately separate from the lifecycle generation and control
    /// revision, which both begin afresh inside each incarnation.
    pub(crate) runtime_instance_id: RuntimeInstanceId,
    pub(crate) lifecycle: RuntimeLifecycleConfig,
    pub(crate) direct_intents: Vec<DirectInputIntentDescriptor>,
    pub(crate) physical_mappings: Vec<RuntimeInputMapping>,
    pub(crate) input_cursor_mode: NativeInputCursorMode,
    /// Optional host-selected application root for opaque product state.
    /// Products choose only relative scopes beneath this root.
    pub(crate) persistence_root: Option<PathBuf>,
    pub(crate) diagnostics: ProductHostLog,
    pub(crate) presentation_cadence: PresentationCadence,
    /// `rusty dev`'s source content root, which the ContentSource service
    /// reads and edits.
    pub(crate) content_source: Option<PathBuf>,
    /// Where a relative `OpenContainer` path resolves.
    pub(crate) installed_content: Option<PathBuf>,
    /// The tools `Host.RunTool` may start, by name.
    pub(crate) product_tools: std::collections::BTreeMap<String, PathBuf>,
}

/// How often the display shows frames, which Engine tweens are presented at
/// between fixed steps. A page is taken to show 60 a second; a desktop window
/// reports its monitor's refresh once it opens.
#[derive(Debug, Clone)]
pub struct PresentationCadence(Arc<std::sync::atomic::AtomicU64>);

impl PresentationCadence {
    const DEFAULT_NANOSECONDS: u64 = 16_666_667;

    pub fn set(&self, interval: std::time::Duration) {
        let nanoseconds = interval.as_nanos().clamp(1, u128::from(u64::MAX)) as u64;
        self.0
            .store(nanoseconds, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn interval(&self) -> std::time::Duration {
        std::time::Duration::from_nanos(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }
}

impl Default for PresentationCadence {
    fn default() -> Self {
        Self(Arc::new(std::sync::atomic::AtomicU64::new(
            Self::DEFAULT_NANOSECONDS,
        )))
    }
}

impl CsharpProductRuntimeConfig {
    pub fn new(
        runtime_instance_id: RuntimeInstanceId,
        lifecycle: RuntimeLifecycleConfig,
        direct_intents: Vec<DirectInputIntentDescriptor>,
    ) -> Self {
        Self {
            runtime_instance_id,
            lifecycle,
            direct_intents,
            physical_mappings: Vec::new(),
            input_cursor_mode: NativeInputCursorMode::PointerLock,
            persistence_root: None,
            diagnostics: ProductHostLog::new(Default::default())
                .expect("fixed diagnostic defaults"),
            presentation_cadence: PresentationCadence::default(),
            content_source: None,
            installed_content: None,
            product_tools: std::collections::BTreeMap::new(),
        }
    }

    /// The tools the product declares (`RustyEngineProductTool`), each by
    /// its project name with its executable, which `Host.RunTool` may start.
    pub fn with_product_tools(
        mut self,
        tools: std::collections::BTreeMap<String, PathBuf>,
    ) -> Self {
        self.product_tools = tools;
        self
    }

    /// The directory a relative `Content.OpenContainer` path resolves in:
    /// beside `product.rpak` in a release, or the directory a `rusty dev`
    /// project declares (`development.installedContent`). Without one, a
    /// relative path resolves in the process working directory.
    pub fn with_installed_content(mut self, directory: impl Into<PathBuf>) -> Self {
        self.installed_content = Some(directory.into());
        self
    }

    /// The source content root a `rusty dev` staging named
    /// (`development.contentSource`): the ContentSource service reads and
    /// edits it, keeping the staged content equal.
    pub fn with_content_source(mut self, root: impl Into<PathBuf>) -> Self {
        self.content_source = Some(root.into());
        self
    }

    /// Shares the display's frame interval, which the desktop window sets.
    pub fn with_presentation_cadence(mut self, cadence: PresentationCadence) -> Self {
        self.presentation_cadence = cadence;
        self
    }

    /// Adds typed standard-runtime physical mappings to create-time host
    /// configuration. The product receives a copied descriptor; it does not
    /// own or mutate the runtime lane's mapping evaluation.
    pub fn with_physical_mappings(mut self, mappings: Vec<RuntimeInputMapping>) -> Self {
        self.physical_mappings = mappings;
        self
    }

    /// Selects the Engine-owned browser cursor behavior for gameplay input.
    /// Pointer lock remains the default for existing first-person products.
    pub fn with_input_cursor_mode(mut self, cursor_mode: NativeInputCursorMode) -> Self {
        self.input_cursor_mode = cursor_mode;
        self
    }

    /// Selects the explicit host-owned root used by product persistence.
    /// There is no implicit filesystem root; omitting this option leaves the
    /// persistence service unconfigured for products that do not need it.
    pub fn with_persistence_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.persistence_root = Some(root.into());
        self
    }

    pub fn with_diagnostics(mut self, diagnostics: ProductHostLog) -> Self {
        self.diagnostics = diagnostics;
        self
    }
}

pub(crate) fn prepare_persistence_root(
    root: Option<&Path>,
) -> Result<Option<PathBuf>, CsharpProductRuntimeError> {
    let Some(root) = root else {
        return Ok(None);
    };
    if root.as_os_str().is_empty() || !root.is_absolute() {
        return Err(CsharpProductRuntimeError::new(
            "CSHARP_PERSISTENCE_ROOT",
            "persistence root must be an explicit absolute host path",
        ));
    }
    fs::create_dir_all(root).map_err(|error| {
        CsharpProductRuntimeError::new(
            "CSHARP_PERSISTENCE_ROOT",
            format!(
                "could not create persistence root {}: {error}",
                root.display()
            ),
        )
    })?;
    Ok(Some(root.to_path_buf()))
}
