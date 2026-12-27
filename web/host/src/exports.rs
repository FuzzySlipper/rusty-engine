//! The driver as the page's worker calls it, through the product module's
//! C exports. Each returns 1, or 0 with the reason in `rusty_web_take`'s
//! `error`.

use std::sync::{Arc, Mutex};

use csharp_product_core::NativeProductBindV1;
use product_host_contracts::{
    input_page_outputs, operation_page_outputs, ProductHostInputBatch,
    ProductHostLifecycleOperation, ProductHostRuntimeOutput, ProductHostRuntimeReadout,
    RuntimePublication,
};

use crate::{Outcome, StagedProduct, WebHost};

struct Session {
    /// The product the module named, until it is started.
    staged: Option<(StagedProduct, NativeProductBindV1)>,
    host: Option<WebHost>,
    error: Option<String>,
    /// The latest `rusty_web_take` answer, borrowed by the page until the next.
    taken: Vec<u8>,
    /// The runtime readout the page was last sent.
    readout: Option<ProductHostRuntimeReadout>,
    /// The latest `rusty_web_ui_file` answer, borrowed until the next.
    ui_file: Option<Arc<[u8]>>,
    /// The latest `rusty_web_player_options` answer, borrowed until the next.
    player_options: Vec<u8>,
    /// Who has a control the latest change asked for, for that answer.
    clash: Option<serde_json::Value>,
}

static SESSION: Mutex<Session> = Mutex::new(Session {
    staged: None,
    host: None,
    error: None,
    taken: Vec::new(),
    readout: None,
    ui_file: None,
    player_options: Vec::new(),
    clash: None,
});

fn with_host(call: impl FnOnce(&mut WebHost) -> Result<(), String>) -> i32 {
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let result = match &mut session.host {
        Some(host) => call(host),
        None => Err("no product is started".to_owned()),
    };
    drop(session);
    answer(result)
}

/// A call's answer to the page: 1, or 0 with the reason kept for the next
/// take.
pub(crate) fn answer(result: Result<(), String>) -> i32 {
    match result {
        Ok(()) => 1,
        Err(error) => {
            SESSION
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .error = Some(error);
            0
        }
    }
}

/// Names the product this module carries: the one staged at the UTF-8 path
/// `product`, with its generated bind export. Its manifest is read; the
/// product is not created until `rusty_web_start`, so that a renderer can
/// be started from the manifest first.
///
/// # Safety
/// `product` is `product_len` readable bytes and `bind` is the product's
/// `ProductExports.BindV1`, callable for as long as the module runs.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_product(
    bind: NativeProductBindV1,
    product: *const u8,
    product_len: usize,
) -> i32 {
    let path = unsafe { std::slice::from_raw_parts(product, product_len) };
    let staged = std::str::from_utf8(path)
        .map_err(|error| error.to_string())
        .and_then(|path| StagedProduct::read(path.as_ref()));
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match staged {
        Ok(staged) => {
            session.staged = Some((staged, bind));
            1
        }
        Err(error) => {
            session.error = Some(error);
            0
        }
    }
}

/// What the named product's renderer starts from
/// (`rusty_web_wire::Options`), readable until the next take: its manifest's
/// settings and the video options kept beside its saves, so
/// `rusty_web_persistence` comes before this.
///
/// # Safety
/// `bytes` and `len` are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_renderer_options(bytes: *mut *const u8, len: *mut usize) -> i32 {
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some((staged, _)) = &session.staged else {
        session.error = Some("no product is named".to_owned());
        return 0;
    };
    let player = crate::video_options::open(staged.persistence_root(), staged.persistence_lasts());
    session.taken = rusty_web_wire::encode(&staged.renderer_options(player));
    unsafe {
        *bytes = session.taken.as_ptr();
        *len = session.taken.len();
    }
    1
}

/// Keeps the named product's saves under the UTF-8 path `root`, a directory
/// of the module's file system (`saves.mjs` mounts one that outlives the
/// page). `lasts` is 0 when the browser keeps nothing written there this
/// time, though what it kept before is read. Called before
/// `rusty_web_renderer_options`.
///
/// # Safety
/// `root` is `root_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_persistence(
    root: *const u8,
    root_len: usize,
    lasts: i32,
) -> i32 {
    let root = unsafe { std::slice::from_raw_parts(root, root_len) };
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = match (std::str::from_utf8(root), &mut session.staged) {
        (Ok(root), Some((staged, _))) => {
            staged.set_persistence_root(root.as_ref(), lasts != 0);
            Ok(())
        }
        (Err(error), _) => Err(error.to_string()),
        (_, None) => Err("no product is named".to_owned()),
    };
    match kept {
        Ok(()) => 1,
        Err(error) => {
            session.error = Some(error);
            0
        }
    }
}

/// Resolves the named product's relative container paths under the UTF-8
/// path `directory`, a directory of the module's file system where the page
/// puts the containers it is given. Called before `rusty_web_start`.
///
/// # Safety
/// `directory` is `directory_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_installed_content(
    directory: *const u8,
    directory_len: usize,
) -> i32 {
    let directory = unsafe { std::slice::from_raw_parts(directory, directory_len) };
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = match (std::str::from_utf8(directory), &mut session.staged) {
        (Ok(directory), Some((staged, _))) => {
            staged.set_installed_content(directory.as_ref());
            Ok(())
        }
        (Err(error), _) => Err(error.to_string()),
        (_, None) => Err("no product is named".to_owned()),
    };
    drop(session);
    answer(kept)
}

/// Creates the named product and attaches the page.
#[no_mangle]
pub extern "C" fn rusty_web_start() -> i32 {
    let staged = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .staged
        .take();
    // The product's Create runs outside the session, which it does not use.
    let started = staged
        .ok_or_else(|| "no product is named".to_owned())
        // SAFETY: `rusty_web_product`'s contract for `bind`.
        .and_then(|(staged, bind)| unsafe { WebHost::start(&staged, bind) })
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
/// Answers 2 where the others answer 1 when the product is no longer
/// observed (it faulted or was shut down): nothing changes until the page
/// calls again.
#[no_mangle]
pub extern "C" fn rusty_web_observe(host_ms: f64) -> i32 {
    let mut observed = true;
    let answered = with_host(|host| {
        observed = host
            .observe((host_ms * 1_000_000.0).round() as u64)
            .map_err(|error| format!("{}: {}", error.code(), error.diagnostic()))?;
        Ok(())
    });
    if answered == 1 && !observed {
        2
    } else {
        answered
    }
}

/// How the page presents the product: the JSON body the desktop host's
/// presentation route takes (`ProductHostPresentationReport`).
///
/// # Safety
/// `json` is `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_presentation(json: *const u8, json_len: usize) -> i32 {
    let json = unsafe { std::slice::from_raw_parts(json, json_len) };
    with_host(|host| host.present(serde_json::from_slice(json).map_err(|error| error.to_string())?))
}

/// Runs one debug command, the UTF-8 text the desktop host's
/// `debug/execute` route takes, after the queued input, as that route does.
/// Its answer is the last `debug` receipt of the next take; what it published
/// is in that take's `page`, in order. Answers 0 when the call failed (the
/// product faulted, say), with the reason in the take's `error`.
///
/// # Safety
/// `command` is `command_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_debug(command: *const u8, command_len: usize) -> i32 {
    let command = unsafe { std::slice::from_raw_parts(command, command_len) };
    with_host(|host| {
        let command = std::str::from_utf8(command).map_err(|error| error.to_string())?;
        host.debug(command)
            .map_err(|error| format!("{}: {}", error.code(), error.diagnostic()))
    })
}

/// Names the debug commands there are, as the desktop host's `debug/catalog`
/// route does, in the last `debugCatalog` receipt of the next take. Answers 0
/// when the call failed, with the reason in the take's `error`.
#[no_mangle]
pub extern "C" fn rusty_web_debug_catalog() -> i32 {
    with_host(|host| {
        host.debug_catalog()
            .map_err(|error| format!("{}: {}", error.code(), error.diagnostic()))
    })
}

/// Pauses (0), resumes (1) or shuts down (2) the product, or pauses it for its
/// menu (3).
#[no_mangle]
pub extern "C" fn rusty_web_lifecycle(operation: i32) -> i32 {
    with_host(|host| {
        let operation = match operation {
            0 => ProductHostLifecycleOperation::Pause,
            1 => ProductHostLifecycleOperation::Resume,
            2 => ProductHostLifecycleOperation::Shutdown,
            3 => ProductHostLifecycleOperation::PauseForMenu,
            other => return Err(format!("no lifecycle operation {other}")),
        };
        host.lifecycle(operation)
            .map_err(|error| format!("{}: {}", error.code(), error.diagnostic()))
    })
}

/// What [`rusty_web_take`] answers.
#[derive(serde::Serialize)]
struct Taken {
    page: Vec<ProductHostRuntimeOutput>,
    receipts: Vec<TakenReceipt>,
    renderer: crate::renderer::Sent,
    refused: Vec<String>,
    error: Option<String>,
}

#[derive(serde::Serialize)]
struct TakenReceipt {
    #[serde(flatten)]
    outcome: Outcome,
    /// The range of [`Taken::page`] that is this call's.
    page: [usize; 2],
}

/// What the page reads of the runtime's calls since the last take, as JSON:
///
/// - `page`: the outputs the desktop host's event stream carries, in order.
///   As there, an input's result leads what its call published
///   (`runtime-input-result`), and a readout that changes what a page shows
///   follows its operation's (`runtime-readout`);
/// - `receipts`: each call's typed result in order (`kind` `input` or
///   `operation`), with the range of `page` that is its. An input or an
///   operation the runtime did not take is a result with `accepted` false;
/// - `renderer`: how many renderer changes left for the renderer module, or
///   stayed in `page`'s calls when no renderer is attached, and the messages
///   that carried them: how many, their bytes and what encoding them took;
/// - `refused`: input the runtime refused before any call;
/// - `error`: the latest failure of a call here.
///
/// The bytes stay readable until the next take.
///
/// # Safety
/// `bytes` and `len` are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_take(bytes: *mut *const u8, len: *mut usize) -> i32 {
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let session = &mut *session;
    if let Some(host) = &mut session.host {
        host.serve_outputs();
    }
    let (mut page, mut renderer) = (Vec::new(), crate::renderer::take_sent());
    let mut receipts = Vec::new();
    let mut refused = Vec::new();
    if let Some(host) = &mut session.host {
        for receipt in host.take_receipts() {
            let first = page.len();
            for publication in &receipt.published {
                match publication {
                    RuntimePublication::Frame(_) => renderer.frames += 1,
                    RuntimePublication::Presentation(_) => renderer.presentations += 1,
                    RuntimePublication::ViewComposition(_) => renderer.view_compositions += 1,
                    _ => {}
                }
            }
            let shown = &mut session.readout;
            page.extend(match &receipt.outcome {
                Outcome::Input(result) => input_page_outputs(result.clone(), receipt.published),
                Outcome::Operation(result) => {
                    operation_page_outputs(result.readout(), receipt.published, shown)
                }
                Outcome::Debug(result) => {
                    operation_page_outputs(result.readout(), receipt.published, shown)
                }
                Outcome::DebugCatalog(_) => operation_page_outputs(None, receipt.published, shown),
            });
            receipts.push(TakenReceipt {
                outcome: receipt.outcome,
                page: [first, page.len()],
            });
        }
        refused = host
            .take_refused()
            .iter()
            .map(|error| format!("{}: {}", error.code(), error.diagnostic()))
            .collect();
    }
    let answer = Taken {
        page,
        receipts,
        renderer,
        refused,
        error: session.error.take(),
    };
    session.taken = serde_json::to_vec(&answer).unwrap_or_default();
    unsafe {
        *bytes = session.taken.as_ptr();
        *len = session.taken.len();
    }
    1
}

/// An image or font the product granted its UI: `id` is the decimal ID its
/// URL ends with (`/__rusty/product/runtime/ui-images/<id>`, or
/// `ui-fonts`). Answers what it is served as and its bytes, readable until
/// the next call here; 0 when the product granted nothing under that ID.
///
/// # Safety
/// `id` is `id_len` readable bytes, and the four answers are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_ui_file(
    id: *const u8,
    id_len: usize,
    content_type: *mut *const u8,
    content_type_len: *mut usize,
    bytes: *mut *const u8,
    len: *mut usize,
) -> i32 {
    let id = unsafe { std::slice::from_raw_parts(id, id_len) };
    let mut session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let file = std::str::from_utf8(id)
        .ok()
        .and_then(|id| id.parse().ok())
        .zip(session.host.as_ref())
        .and_then(|(id, host)| host.ui_file(id));
    let Some((served_as, file)) = file else {
        return 0;
    };
    unsafe {
        *content_type = served_as.as_ptr();
        *content_type_len = served_as.len();
        *bytes = file.as_ptr();
        *len = file.len();
    }
    session.ui_file = Some(file);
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

/// Takes the options menu's change, the JSON the desktop host's route takes.
/// What of it is the renderer's is queued for it.
///
/// # Safety
/// `json` is `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_player_options_change(json: *const u8, json_len: usize) -> i32 {
    let json = unsafe { std::slice::from_raw_parts(json, json_len) };
    let changed = player_options().and_then(|options| {
        let change = serde_json::from_slice(json)
            .map_err(|error| format!("the change is not JSON: {error}"))?;
        options.change(&change)
    });
    answer(changed.map(|clash| {
        SESSION
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clash = clash;
    }))
}

/// What the options menu shows, as JSON, with the picture's values as the
/// renderer last reported them; readable until the next call here.
///
/// # Safety
/// `bytes` and `len` are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_player_options(bytes: *mut *const u8, len: *mut usize) -> i32 {
    let options = player_options();
    answer(options.map(|options| {
        let mut session = SESSION
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let answered = options.answer(session.clash.take());
        session.player_options = serde_json::to_vec(&answered).unwrap_or_default();
        unsafe {
            *bytes = session.player_options.as_ptr();
            *len = session.player_options.len();
        }
    }))
}

/// The started product's. They answer without its host, so a choice's own
/// refusal can be kept for the page.
fn player_options() -> Result<Arc<csharp_engine_services::PlayerOptions>, String> {
    let session = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let host = session.host.as_ref().ok_or("no product is started")?;
    Ok(Arc::clone(&host.player_options))
}
