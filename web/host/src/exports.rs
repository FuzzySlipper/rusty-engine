//! The driver as the page's worker calls it, through the product module's
//! C exports. Each returns 1, or 0 with the reason in `rusty_web_take`'s
//! `error`.

use std::sync::Mutex;

use csharp_product_core::NativeProductBindV1;
use product_host::{
    ProductHostInputBatch, ProductHostLifecycleOperation, ProductHostRuntimeOutput,
    RuntimePublication,
};

use crate::WebHost;

struct Session {
    host: Option<WebHost>,
    error: Option<String>,
    /// The latest `rusty_web_take` answer, borrowed by the page until the next.
    taken: Vec<u8>,
}

static SESSION: Mutex<Session> = Mutex::new(Session {
    host: None,
    error: None,
    taken: Vec::new(),
});

fn with_host(call: impl FnOnce(&mut WebHost) -> Result<(), String>) -> i32 {
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let result = match &mut session.host {
        Some(host) => call(host),
        None => Err("no product is started".to_owned()),
    };
    match result {
        Ok(()) => 1,
        Err(error) => {
            session.error = Some(error);
            0
        }
    }
}

/// Starts the product staged at the UTF-8 path `product`, from its generated
/// bind export.
///
/// # Safety
/// `product` is `product_len` readable bytes and `bind` is the product's
/// `ProductExports.BindV1`.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_start(
    bind: NativeProductBindV1,
    product: *const u8,
    product_len: usize,
) -> i32 {
    let path = unsafe { std::slice::from_raw_parts(product, product_len) };
    let started = std::str::from_utf8(path)
        .map_err(|error| error.to_string())
        // SAFETY: the caller's contract for `bind`.
        .and_then(|path| unsafe { WebHost::start(path.as_ref(), bind) })
        .and_then(|mut host| {
            host.connect()
                .map_err(|error| format!("{}: {}", error.code(), error.diagnostic()))?;
            Ok(host)
        });
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match started {
        Ok(host) => {
            session.host = Some(host);
            1
        }
        Err(error) => {
            session.error = Some(error);
            0
        }
    }
}

/// Queues the page's input: a runtime-input wire array as JSON, the body the
/// desktop host's input route takes.
///
/// # Safety
/// `json` is `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_input(json: *const u8, json_len: usize) -> i32 {
    let json = unsafe { std::slice::from_raw_parts(json, json_len) };
    with_host(|host| {
        let batch = ProductHostInputBatch::decode_json(json).map_err(|error| error.to_string())?;
        host.queue_input(batch);
        Ok(())
    })
}

/// One observation of the page's clock, in milliseconds since it started.
#[no_mangle]
pub extern "C" fn rusty_web_observe(host_ms: f64) -> i32 {
    with_host(|host| {
        host.observe((host_ms * 1_000_000.0).round() as u64)
            .map_err(|error| format!("{}: {}", error.code(), error.diagnostic()))
    })
}

/// Pauses (0), resumes (1) or shuts down (2) the product.
#[no_mangle]
pub extern "C" fn rusty_web_lifecycle(operation: i32) -> i32 {
    with_host(|host| {
        let operation = match operation {
            0 => ProductHostLifecycleOperation::Pause,
            1 => ProductHostLifecycleOperation::Resume,
            2 => ProductHostLifecycleOperation::Shutdown,
            other => return Err(format!("no lifecycle operation {other}")),
        };
        host.lifecycle(operation)
            .map_err(|error| format!("{}: {}", error.code(), error.diagnostic()))
    })
}

/// What the page reads of the publications since the last take, as JSON: the
/// outputs the desktop host's event stream carries (`page`), how many
/// renderer publications left for the renderer, the input the runtime
/// refused, and the latest failure of a call here. The bytes stay readable
/// until the next take.
///
/// # Safety
/// `bytes` and `len` are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_take(bytes: *mut *const u8, len: *mut usize) -> i32 {
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (mut page, mut renderer) = (Vec::new(), [0_usize; 3]);
    let mut refused = Vec::new();
    if let Some(host) = &mut session.host {
        for publication in host.take_published() {
            match &publication {
                RuntimePublication::Frame(_) => renderer[0] += 1,
                RuntimePublication::Presentation(_) => renderer[1] += 1,
                RuntimePublication::ViewComposition(_) => renderer[2] += 1,
                _ => {}
            }
            page.extend(ProductHostRuntimeOutput::from_publication(publication));
        }
        refused = host
            .take_refused()
            .iter()
            .map(|error| format!("{}: {}", error.code(), error.diagnostic()))
            .collect();
    }
    let answer = serde_json::json!({
        "page": page,
        "renderer": {
            "frames": renderer[0],
            "presentations": renderer[1],
            "viewCompositions": renderer[2],
        },
        "refused": refused,
        "error": session.error.take(),
    });
    session.taken = serde_json::to_vec(&answer).unwrap_or_default();
    unsafe {
        *bytes = session.taken.as_ptr();
        *len = session.taken.len();
    }
    1
}

/// Shuts the product down if it still runs, and destroys it.
#[no_mangle]
pub extern "C" fn rusty_web_stop() {
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    session.host = None;
}

/// Declared by the page's C# so that Mono's build makes the call thunk for
/// this signature, which Engine table calls share; it does nothing.
///
/// # Safety
/// `first` and `second` are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_signature(
    _context: *const std::ffi::c_void,
    value: u64,
    first: *mut usize,
    second: *mut usize,
) -> i32 {
    unsafe {
        *first = 0;
        *second = 0;
    }
    value as i32
}
