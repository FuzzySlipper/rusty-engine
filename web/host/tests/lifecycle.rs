//! What one observation of the page's clock does follows the runtime's
//! schedule state, as the desktop host's loop does: a paused product admits
//! no step and is handed what its UI sends, a resumed one owes none of the
//! paused time, and a faulted or shut down one is left alone.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use csharp_product_core::{
    LoadedProductApi, LoadedProductHost, NativeInputEvent, NativeProductApi,
    NativeProductCallError, NativeProductCreateArgs, NativeProductDebugResult,
    NativeProductRuntimeFacts, NativeProductTimelineCompletion, NativeProductUpdateArgs,
    NativeProductUpdateResult, NativeUtf8Slice,
};
use product_host::{ProductHostInputBatch, ProductHostLifecycleOperation};
use rusty_web_host::{StagedProduct, WebHost};

/// One fixture product at a time: its calls are counted in statics.
static ONE_PRODUCT: Mutex<()> = Mutex::new(());
static UPDATES: AtomicUsize = AtomicUsize::new(0);
static PAUSED_INTENTS: AtomicUsize = AtomicUsize::new(0);
static UPDATE_STATUS: AtomicI32 = AtomicI32::new(ABI_OK);

/// A product call's success, as the generated bridge answers it.
const ABI_OK: i32 = 1;
/// One animation frame at 60 Hz, rounded up so that each admits a step.
const STEP_NS: u64 = 1_000_000_000 / 60 + 1;
const INTENT: &str = "fixture.act";
const CONTRACT: &str = "fixture.act.v1";

unsafe extern "C" fn create(
    _args: *const NativeProductCreateArgs,
    handle: *mut *mut c_void,
    _error: *mut NativeProductCallError,
) -> i32 {
    // SAFETY: the runtime's writable handle; the fixture never reads it.
    unsafe { *handle = std::ptr::NonNull::<u8>::dangling().as_ptr().cast() };
    ABI_OK
}

unsafe extern "C" fn action(_handle: *mut c_void) -> i32 {
    ABI_OK
}

unsafe extern "C" fn update(
    _handle: *mut c_void,
    _args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    UPDATES.fetch_add(1, Ordering::SeqCst);
    // SAFETY: the runtime's writable result.
    unsafe { *result = NativeProductUpdateResult::None };
    UPDATE_STATUS.load(Ordering::SeqCst)
}

unsafe extern "C" fn destroy(_handle: *mut c_void) {}

unsafe extern "C" fn complete_timeline(
    _handle: *mut c_void,
    _completion: *const NativeProductTimelineCompletion,
    accepted: *mut u8,
) -> i32 {
    // SAFETY: the runtime's writable answer.
    unsafe { *accepted = 0 };
    ABI_OK
}

unsafe extern "C" fn paused_intents(
    _handle: *mut c_void,
    _events: *const NativeInputEvent,
    count: usize,
) -> i32 {
    PAUSED_INTENTS.fetch_add(count, Ordering::SeqCst);
    ABI_OK
}

unsafe extern "C" fn debug(
    _handle: *mut c_void,
    _command: *const NativeUtf8Slice,
    result: *mut NativeProductDebugResult,
) -> i32 {
    // SAFETY: as `describe_debug`.
    unsafe { describe_debug(_handle, result) }
}

unsafe extern "C" fn describe_debug(
    _handle: *mut c_void,
    result: *mut NativeProductDebugResult,
) -> i32 {
    const CATALOG: &[u8] = br#"{"available":true,"commands":[]}"#;
    // SAFETY: the runtime's writable result, over static bytes.
    unsafe {
        *result = NativeProductDebugResult {
            succeeded: 1,
            message: NativeUtf8Slice {
                bytes: CATALOG.as_ptr(),
                len: CATALOG.len(),
            },
        };
    }
    ABI_OK
}

unsafe extern "C" fn release_debug_result(_handle: *mut c_void, _result: NativeProductDebugResult) {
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
    // SAFETY: the runtime's writable result.
    unsafe { *result = NativeProductCallError::default() };
    ABI_OK
}

unsafe extern "C" fn release_call_error(_handle: *mut c_void, _result: NativeProductCallError) {}

fn fixture_api() -> LoadedProductApi {
    let product = NativeProductApi {
        create: Some(create),
        start: Some(action),
        update: Some(update),
        pause: Some(action),
        resume: Some(action),
        restart: Some(action),
        shutdown: Some(action),
        destroy: Some(destroy),
        complete_timeline: Some(complete_timeline),
        paused_intents: Some(paused_intents),
        execute_debug: Some(debug),
        describe_debug: Some(describe_debug),
        release_debug_result: Some(release_debug_result),
        observe_runtime: Some(observe_runtime),
        read_call_error: Some(read_call_error),
        release_call_error: Some(release_call_error),
    };
    // SAFETY: every function above has the signature its field names and is
    // part of this test binary.
    unsafe {
        LoadedProductApi::from_bound_product(product, LoadedProductHost::Released(Box::new(())))
    }
    .expect("the fixture table is whole")
}

/// A fixture product started and attached, with the clock it is observed on.
struct Page {
    host: WebHost,
    root: PathBuf,
    now_ns: u64,
    /// The page's input cursor under the binding it was last sent.
    binding: serde_json::Value,
    next_sequence: u64,
    /// The steps the runtime has admitted, as its last readout said.
    admitted: u64,
    state: String,
}

impl Page {
    fn open(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("rusty-web-host-{label}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("content")).unwrap();
        std::fs::write(root.join("content/.rusty-content.json"), br#"{"files":[]}"#).unwrap();
        std::fs::write(
            root.join("product.json"),
            serde_json::to_vec(&serde_json::json!({
                "content": { "root": "content" },
                "lifecycle": { "fixedStep": { "hz": 60, "maxCatchUpSteps": 4 } },
                "input": {
                    "cursorMode": "unlocked",
                    "intents": [{ "id": INTENT, "value": format!("payload:{CONTRACT}") }],
                },
            }))
            .unwrap(),
        )
        .unwrap();
        let staged = StagedProduct::read(&root).unwrap();
        let mut host = WebHost::start_with(&staged, || Ok(fixture_api())).unwrap();
        host.connect().unwrap();
        UPDATES.store(0, Ordering::SeqCst);
        PAUSED_INTENTS.store(0, Ordering::SeqCst);
        UPDATE_STATUS.store(ABI_OK, Ordering::SeqCst);
        let mut page = Self {
            host,
            root,
            now_ns: 0,
            binding: serde_json::Value::Null,
            next_sequence: 0,
            admitted: 0,
            state: String::new(),
        };
        page.read();
        page
    }

    /// Reads what the calls since the last read answered: the binding the
    /// page sends input under, and the runtime's readout.
    fn read(&mut self) {
        for receipt in self.host.take_receipts() {
            for published in &receipt.published {
                if let product_host::RuntimePublication::Binding {
                    runtime,
                    next_input_sequence,
                    ..
                } = published
                {
                    self.binding = serde_json::json!({
                        "instanceId": runtime.instance_id().value().to_string(),
                        "generation": runtime.generation().value().to_string(),
                        "controlRevision": runtime.control_revision().value().to_string(),
                    });
                    self.next_sequence = *next_input_sequence;
                }
            }
            let outcome = serde_json::to_value(&receipt.outcome).unwrap();
            if let Some(readout) = outcome["result"]
                .get("readout")
                .filter(|value| !value.is_null())
            {
                self.admitted = readout["admittedSimulationSteps"]
                    .as_str()
                    .expect("a canonical count")
                    .parse()
                    .unwrap();
                self.state = readout["state"].as_str().unwrap().to_owned();
            }
        }
    }

    /// One animation frame `ns` after the last. Answers whether the product
    /// goes on being observed.
    fn frame(&mut self, ns: u64) -> bool {
        self.now_ns += ns;
        let observed = self.host.observe(self.now_ns).expect("an observation");
        self.read();
        assert!(self.host.take_refused().is_empty(), "no input is refused");
        observed
    }

    /// Queues one action of the product's UI.
    fn act(&mut self) {
        let event = serde_json::json!([{
            "runtime": self.binding,
            "sequence": self.next_sequence.to_string(),
            "context": "gameplay.default",
            "intent": INTENT,
            "value": { "kind": "product-payload", "contract": CONTRACT, "data": {} },
        }]);
        self.next_sequence += 1;
        self.host.queue_input(
            ProductHostInputBatch::decode_json(&serde_json::to_vec(&event).unwrap()).unwrap(),
        );
    }

    fn lifecycle(&mut self, operation: ProductHostLifecycleOperation) {
        self.host.lifecycle(operation).expect("a lifecycle call");
        self.read();
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn updates() -> usize {
    UPDATES.load(Ordering::SeqCst)
}

#[test]
fn a_paused_product_admits_no_step_takes_its_ui_and_owes_nothing_on_resume() {
    let _one = ONE_PRODUCT.lock().unwrap_or_else(PoisonError::into_inner);
    let mut page = Page::open("pause");
    // Running: the first observation is the clock's baseline, then a step
    // per sixtieth.
    for _ in 0..4 {
        assert!(page.frame(STEP_NS));
    }
    assert_eq!(page.admitted, 3);
    assert_eq!(updates(), 3);

    page.lifecycle(ProductHostLifecycleOperation::Pause);
    assert_eq!(page.state, "paused");
    // Half a second of frames: nothing is advanced and nothing is refused.
    for _ in 0..30 {
        assert!(page.frame(STEP_NS), "a paused product is still observed");
    }
    assert_eq!((page.admitted, updates()), (3, 3));

    // An action of the product's UI reaches it at the next frame, with no
    // step.
    page.act();
    assert_eq!(PAUSED_INTENTS.load(Ordering::SeqCst), 0);
    assert!(page.frame(STEP_NS));
    assert_eq!(PAUSED_INTENTS.load(Ordering::SeqCst), 1);
    assert_eq!((page.admitted, updates()), (3, 3));

    // Thirty seconds on, the product resumes. The next observation is a
    // fresh baseline, and gameplay time goes on a step per sixtieth from it.
    page.frame(30_000_000_000);
    page.lifecycle(ProductHostLifecycleOperation::Resume);
    assert_eq!(page.state, "running");
    assert!(page.frame(STEP_NS));
    assert_eq!((page.admitted, updates()), (3, 3), "no step is owed");
    for _ in 0..3 {
        assert!(page.frame(STEP_NS));
    }
    assert_eq!((page.admitted, updates()), (6, 6));
    assert_eq!(PAUSED_INTENTS.load(Ordering::SeqCst), 1);
}

#[test]
fn a_faulted_or_shut_down_product_is_left_alone() {
    let _one = ONE_PRODUCT.lock().unwrap_or_else(PoisonError::into_inner);
    let mut page = Page::open("stop");
    assert!(page.frame(STEP_NS));
    assert!(page.frame(STEP_NS));
    assert_eq!(updates(), 1);

    // The product's update fails: it faults, and is no longer observed.
    UPDATE_STATUS.store(99, Ordering::SeqCst);
    let _ = page.host.observe(page.now_ns + STEP_NS);
    page.now_ns += STEP_NS;
    page.read();
    assert_eq!(updates(), 2);
    assert_eq!(page.state, "faulted");
    UPDATE_STATUS.store(ABI_OK, Ordering::SeqCst);
    for _ in 0..30 {
        assert!(!page.frame(STEP_NS), "a faulted product stands");
    }
    assert_eq!(updates(), 2);

    // Resumed after the fault, it runs on from a fresh baseline.
    page.lifecycle(ProductHostLifecycleOperation::Resume);
    let resumed_at = page.admitted;
    assert!(page.frame(STEP_NS));
    assert!(page.frame(STEP_NS));
    assert_eq!(page.admitted, resumed_at + 1);
    assert_eq!(updates(), 3);

    page.lifecycle(ProductHostLifecycleOperation::Shutdown);
    assert_eq!(page.state, "shutdown");
    for _ in 0..30 {
        assert!(!page.frame(STEP_NS), "a shut down product stands");
    }
    assert_eq!(updates(), 3);
    assert_eq!(page.admitted, resumed_at + 1);
}
