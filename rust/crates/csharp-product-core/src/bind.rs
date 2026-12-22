use super::*;

// These are host admission bounds, before the immutable Content service owns
// references. The per-file limit matches the Engine renderer resource limit;
// the aggregate limit matches the existing product persistence payload limit.
const MAX_PRODUCT_ABI_IDENTITY_BYTES: usize = 128;
const HOST_ABI_BUILD_IDENTITY: &[u8] = b"rusty-engine-host/v1";

/// Exact ABI/runtime identity published by the generic packaged product host.
///
/// This is diagnostic provenance for a matched runtime pack, not a negotiated
/// compatibility surface. Product construction still requires the V1 handshake
/// to match exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProductHostRuntimeIdentity {
    pub protocol_version: u32,
    pub engine_api_bytes: usize,
    pub product_api_bytes: usize,
    pub fingerprint: NativeProductAbiFingerprint,
    pub build_identity: &'static str,
}

impl ProductHostRuntimeIdentity {
    pub fn fingerprint_hex(self) -> String {
        abi_fingerprint_text(self.fingerprint)
    }
}

pub fn product_host_runtime_identity() -> ProductHostRuntimeIdentity {
    ProductHostRuntimeIdentity {
        protocol_version: PRODUCT_ABI_PROTOCOL_VERSION,
        engine_api_bytes: std::mem::size_of::<NativeEngineApi>(),
        product_api_bytes: std::mem::size_of::<NativeProductApi>(),
        fingerprint: PRODUCT_ABI_FINGERPRINT,
        build_identity: std::str::from_utf8(HOST_ABI_BUILD_IDENTITY)
            .expect("fixed UTF-8 Engine host identity"),
    }
}

/// What keeps a bound product's function pointers callable. It goes where
/// the runtime goes and is dropped where the runtime is, so it is `Send`.
pub enum LoadedProductHost {
    /// Released with the runtime, after the product is destroyed: a hostfxr
    /// context, or nothing for a product linked into the host.
    Released(Box<dyn std::any::Any + Send>),
    /// Kept for the life of the process once the product was created. A
    /// NativeAOT library initializes process-wide managed runtime support and
    /// has no safe unload, so it stays mapped after destroy.
    Kept(Box<dyn std::any::Any + Send>),
}
/// A bound product's function table, with what keeps it callable.
pub struct LoadedProductApi {
    pub(crate) host: LoadedProductHost,
    pub(crate) create: NativeProductCreate,
    pub(crate) start: NativeProductAction,
    pub(crate) update: NativeProductUpdate,
    pub(crate) paused_intents: NativeProductPausedIntents,
    pub(crate) pause: NativeProductAction,
    pub(crate) resume: NativeProductAction,
    pub(crate) restart: NativeProductAction,
    pub(crate) shutdown: NativeProductAction,
    pub(crate) destroy: NativeProductDestroy,
    pub(crate) execute_debug: NativeProductExecuteDebug,
    pub(crate) describe_debug: NativeProductDescribeDebug,
    pub(crate) release_debug_result: NativeProductReleaseDebugResult,
    pub(crate) observe_runtime: NativeProductObserveRuntime,
    pub(crate) read_call_error: NativeProductReadCallError,
    pub(crate) release_call_error: NativeProductReleaseCallError,
}

impl LoadedProductApi {
    /// A product's table with what keeps it callable. The runtime calls
    /// through the table without asking again.
    ///
    /// # Safety
    ///
    /// Every function in `product` is the generated product export its field
    /// names, with the V1 ABI. Each stays callable while `host` is held: a
    /// `Released` owner until the runtime has destroyed the product and
    /// drops the owner, a `Kept` owner for the rest of the process. The
    /// functions may be called from any thread, one call at a time: the
    /// runtime is `Send`, and whoever holds it makes the calls.
    pub unsafe fn from_bound_product(
        product: NativeProductApi,
        host: LoadedProductHost,
    ) -> Result<Self, CsharpProductRuntimeError> {
        Ok(Self {
            create: required_function(product.create, "create")?,
            start: required_function(product.start, "start")?,
            update: required_function(product.update, "update")?,
            paused_intents: required_function(product.paused_intents, "paused_intents")?,
            pause: required_function(product.pause, "pause")?,
            resume: required_function(product.resume, "resume")?,
            restart: required_function(product.restart, "restart")?,
            shutdown: required_function(product.shutdown, "shutdown")?,
            destroy: required_function(product.destroy, "destroy")?,
            execute_debug: required_function(product.execute_debug, "execute_debug")?,
            describe_debug: required_function(product.describe_debug, "describe_debug")?,
            release_debug_result: required_function(
                product.release_debug_result,
                "release_debug_result",
            )?,
            observe_runtime: required_function(product.observe_runtime, "observe_runtime")?,
            read_call_error: required_function(product.read_call_error, "read_call_error")?,
            release_call_error: required_function(
                product.release_call_error,
                "release_call_error",
            )?,
            host,
        })
    }
}

/// The product's table from its generated V1 bind export.
///
/// # Safety
///
/// `bind` is a product's generated V1 bind export and is callable on this
/// thread now. See [`product_from_bind_with`] for what its answer must be.
pub unsafe fn product_from_bind(
    bind: NativeProductBindV1,
) -> Result<NativeProductApi, CsharpProductRuntimeError> {
    // SAFETY: the caller's contract. The descriptor storage has exact C
    // layout; the product receives no host-owned table to write.
    unsafe { product_from_bind_with(|host, product| bind(host, product)) }
}

/// The product's table from a call of its generated V1 bind export, however
/// the host reached that export.
///
/// # Safety
///
/// `bind` passes its two pointers to a product's generated V1 bind export
/// and returns that export's status. The handshake's version, sizes and
/// fingerprint say which layout the product was built for, not whether its
/// pointer is good: when the export answers with a matching handshake, its
/// table pointer is null or points at a `NativeProductApi` readable until
/// this returns.
pub unsafe fn product_from_bind_with(
    bind: impl FnOnce(*const NativeProductAbiHandshakeV1, *mut NativeProductAbiHandshakeV1) -> i32,
) -> Result<NativeProductApi, CsharpProductRuntimeError> {
    let host = host_abi_handshake();
    let mut product = NativeProductAbiHandshakeV1::default();
    let status = bind(&host, &mut product);
    checked_status(status, "bind")?;
    // SAFETY: the caller's contract for the product's answer.
    unsafe { product_from_handshake(&host, product) }
}

fn host_abi_handshake() -> NativeProductAbiHandshakeV1 {
    NativeProductAbiHandshakeV1 {
        protocol_version: PRODUCT_ABI_PROTOCOL_VERSION,
        engine_api_size: std::mem::size_of::<NativeEngineApi>(),
        product_api_size: std::mem::size_of::<NativeProductApi>(),
        fingerprint: PRODUCT_ABI_FINGERPRINT,
        build_identity: NativeUtf8Slice {
            bytes: HOST_ABI_BUILD_IDENTITY.as_ptr(),
            len: HOST_ABI_BUILD_IDENTITY.len(),
        },
        product_api: ptr::null(),
    }
}

/// # Safety
///
/// `product.product_api` is null or points at a readable `NativeProductApi`
/// when the rest of `product` matches `host`.
unsafe fn product_from_handshake(
    host: &NativeProductAbiHandshakeV1,
    product: NativeProductAbiHandshakeV1,
) -> Result<NativeProductApi, CsharpProductRuntimeError> {
    // The host's sizes are its real layout, while its fingerprint is the
    // checked-in generator output; the sizes still refuse a product when
    // that file is stale relative to the tables.
    if host.protocol_version != product.protocol_version
        || host.engine_api_size != product.engine_api_size
        || host.product_api_size != product.product_api_size
        || host.fingerprint != product.fingerprint
    {
        return Err(abi_handshake_mismatch(host, &product));
    }
    if product.product_api.is_null() {
        return Err(CsharpProductRuntimeError::new(
            "CSHARP_PRODUCT_ABI_POINTER",
            "V1 ABI handshake matched but the product returned a null immutable product table pointer",
        ));
    }
    // SAFETY: the pointer is not null, so by this function's contract it
    // points at the product's table, and the equal sizes and fingerprint
    // above say that table has this build's layout.
    Ok(unsafe { *product.product_api })
}

fn abi_handshake_mismatch(
    host: &NativeProductAbiHandshakeV1,
    product: &NativeProductAbiHandshakeV1,
) -> CsharpProductRuntimeError {
    CsharpProductRuntimeError::new(
        "CSHARP_PRODUCT_ABI_MISMATCH",
        format!(
            "expected protocol={} engine_table_bytes={} product_table_bytes={} fingerprint={} host_build={}; observed protocol={} engine_table_bytes={} product_table_bytes={} fingerprint={} sdk_build={}; restore the matching runtime pack or rebuild the product",
            host.protocol_version,
            host.engine_api_size,
            host.product_api_size,
            abi_fingerprint_text(host.fingerprint),
            abi_identity_text(host.build_identity),
            product.protocol_version,
            product.engine_api_size,
            product.product_api_size,
            abi_fingerprint_text(product.fingerprint),
            abi_identity_text(product.build_identity),
        ),
    )
}

fn abi_fingerprint_text(value: NativeProductAbiFingerprint) -> String {
    format!(
        "{:016x}{:016x}{:016x}{:016x}",
        value.word0, value.word1, value.word2, value.word3
    )
}

fn abi_identity_text(value: NativeUtf8Slice) -> String {
    if value.len == 0 {
        return "<missing>".to_owned();
    }
    if value.len > MAX_PRODUCT_ABI_IDENTITY_BYTES || value.bytes.is_null() {
        return "<invalid>".to_owned();
    }
    // SAFETY: the V1 bind contract keeps the bounded identity valid until the
    // host has copied it during this immediate handshake result processing.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(value.bytes, value.len) })
        .into_owned()
}

fn required_function<T>(function: Option<T>, name: &str) -> Result<T, CsharpProductRuntimeError> {
    function.ok_or_else(|| {
        CsharpProductRuntimeError::new(
            "CSHARP_REQUIRED_FUNCTION",
            format!("C# product did not bind required function `{name}`"),
        )
    })
}
