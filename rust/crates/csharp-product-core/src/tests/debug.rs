use super::*;
use crate::debug::{renderer_debug_command, RendererDebugCommand};
use crate::product_calls::copy_debug_result;

static DEBUG_FIXTURE_GATE: Mutex<()> = Mutex::new(());
static DEBUG_RELEASES: AtomicUsize = AtomicUsize::new(0);

#[test]
fn renderer_debug_owns_only_exact_engine_commands() {
    assert_eq!(
        renderer_debug_command("engine.renderer"),
        Some(RendererDebugCommand::Read)
    );
    assert_eq!(
        renderer_debug_command(" engine.renderer.toggle "),
        Some(RendererDebugCommand::Toggle)
    );
    assert_eq!(renderer_debug_command("engine.renderer.product"), None);
}

#[test]
fn renderer_debug_commands_publish_widget_state_without_a_product_debug_callback() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("renderer-debug-commands");
    let (unavailable, _) = runtime
        .execute_debug("engine.renderer.presentation")
        .expect("presentation query without a renderer completes")
        .into_parts();
    assert!(unavailable.succeeded());
    let unavailable: serde_json::Value = serde_json::from_str(unavailable.message()).unwrap();
    assert_eq!(unavailable["available"], false);
    let (read, _) = runtime
        .execute_debug("engine.renderer")
        .expect("read without a renderer completes")
        .into_parts();
    assert!(
        !read.succeeded(),
        "a read with no renderer is a failed observation"
    );

    let (shown, _) = runtime
        .execute_debug("engine.renderer.show")
        .expect("Engine show command completes")
        .into_parts();
    assert!(shown.succeeded());
    let shown: serde_json::Value =
        serde_json::from_str(shown.message()).expect("show readout is JSON");
    assert_eq!(shown["widget"]["visible"], true);
    assert_eq!(shown["available"], false);

    let (hidden, _) = runtime
        .execute_debug("engine.renderer.hide")
        .expect("Engine hide command completes")
        .into_parts();
    let hidden: serde_json::Value =
        serde_json::from_str(hidden.message()).expect("hide readout is JSON");
    assert_eq!(hidden["widget"]["visible"], false);

    let (toggled, _) = runtime
        .execute_debug("engine.renderer.toggle")
        .expect("Engine toggle command completes")
        .into_parts();
    let toggled: serde_json::Value =
        serde_json::from_str(toggled.message()).expect("toggle readout is JSON");
    assert_eq!(toggled["widget"]["visible"], true);
    let (status, _) = runtime
        .execute_debug("engine.renderer.status")
        .expect("Engine status command completes")
        .into_parts();
    let status: serde_json::Value =
        serde_json::from_str(status.message()).expect("status readout is JSON");
    assert_eq!(status["widget"]["visible"], true);

    let (catalog, _) = runtime
        .describe_debug()
        .expect("catalog completes")
        .into_parts();
    let catalog = serde_json::to_value(catalog).expect("catalog serializes");
    assert!(catalog["commands"]
        .as_array()
        .expect("catalog commands")
        .iter()
        .any(|command| command["name"] == "engine.renderer.status"));
    drop(runtime);
    fs::remove_dir_all(root).expect("remove renderer debug fixture content");
}

#[test]
fn the_players_options_are_read_and_changed_by_command() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("options-debug-commands");
    let mut ask = |command: &str| {
        let (answer, _) = runtime.execute_debug(command).unwrap().into_parts();
        (answer.succeeded(), answer.message().to_owned())
    };
    let (read, menu) = ask("engine.options");
    let menu: serde_json::Value = serde_json::from_str(&menu).unwrap();
    assert!(read && menu["options"].is_array() && menu["actions"].is_array());
    let (changed, _) = ask(r#"engine.options.change {"forget": null}"#);
    assert!(changed);
    let (changed, refusal) =
        ask(r#"engine.options.change {"choose": {"id": "fog of war", "value": true}}"#);
    assert!(!changed && refusal.contains("fog of war"), "{refusal}");
    let (changed, usage) = ask("engine.options.change fog");
    assert!(!changed && usage.starts_with("Usage"), "{usage}");
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn how_much_debris_there_is_is_read_and_set_by_command() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("debris-debug-command");
    let mut ask = |command: &str| {
        let (answer, _) = runtime.execute_debug(command).unwrap().into_parts();
        (answer.succeeded(), answer.message().to_owned())
    };
    let was = r#"{"most":4096,"share":1.0,"there":0}"#;
    let is = r#"{"most":2000,"share":0.5,"there":0}"#;
    assert_eq!(ask("engine.debris"), (true, was.into()));
    assert_eq!(ask("engine.debris 0.5 2000"), (true, is.into()));
    assert_eq!(ask("engine.debris"), (true, is.into()));
    let (set, usage) = ask("engine.debris much");
    assert!(!set && usage.starts_with("Usage"), "{usage}");
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

unsafe extern "C" fn debug_success(
    _handle: *mut c_void,
    _command: *const NativeUtf8Slice,
    result: *mut NativeProductDebugResult,
) -> i32 {
    let message = b"fixture command executed";
    // SAFETY: fixture receives the call helper's writable out pointer and
    // exposes a static byte string until its matching fixture release.
    unsafe {
        *result = NativeProductDebugResult {
            succeeded: 1,
            message: NativeUtf8Slice {
                bytes: message.as_ptr(),
                len: message.len(),
            },
        };
    }
    ABI_OK
}

unsafe extern "C" fn debug_abi_failure_after_result(
    _handle: *mut c_void,
    _command: *const NativeUtf8Slice,
    result: *mut NativeProductDebugResult,
) -> i32 {
    let message = b"allocated before failure";
    // SAFETY: fixture receives the call helper's writable out pointer and
    // deliberately initializes it before an ABI failure.
    unsafe {
        *result = NativeProductDebugResult {
            succeeded: 1,
            message: NativeUtf8Slice {
                bytes: message.as_ptr(),
                len: message.len(),
            },
        };
    }
    99
}

unsafe extern "C" fn release_debug_fixture(
    _handle: *mut c_void,
    _result: *const NativeProductDebugResult,
) {
    DEBUG_RELEASES.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn debug_callback_preserves_semantic_failure_and_releases_once_after_abi_failure() {
    let _guard = DEBUG_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    DEBUG_RELEASES.store(0, Ordering::SeqCst);

    let success = call_debug(
        debug_success,
        release_debug_fixture,
        ptr::null_mut(),
        "fixture.count",
    )
    .expect("successful debug result");
    assert!(success.succeeded());
    assert_eq!(success.message(), "fixture command executed");
    assert_eq!(DEBUG_RELEASES.load(Ordering::SeqCst), 1);

    let semantic = call_debug(
        debug_semantic_failure,
        release_debug_fixture,
        ptr::null_mut(),
        "fixture.unknown",
    )
    .expect("semantic debug result");
    assert!(!semantic.succeeded());
    assert_eq!(semantic.message(), "unknown command");
    assert_eq!(DEBUG_RELEASES.load(Ordering::SeqCst), 2);

    let error = call_debug(
        debug_abi_failure_after_result,
        release_debug_fixture,
        ptr::null_mut(),
        "fixture.unknown",
    )
    .expect_err("ABI failure remains a runtime error");
    assert_eq!(error.code(), "CSHARP_PRODUCT_CALL");
    assert_eq!(DEBUG_RELEASES.load(Ordering::SeqCst), 3);
}

#[test]
fn debug_callback_failure_is_reported_and_the_product_continues() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _debug_guard = DEBUG_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("debug-fault-latch");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    runtime.api.execute_debug = debug_semantic_failure;
    runtime.api.release_debug_result = release_debug_fixture;
    assert!(!runtime
        .execute_debug("unknown")
        .unwrap()
        .result()
        .succeeded());
    runtime
        .admit_manual_step()
        .expect("semantic rejection preserves the owner");
    runtime.api.execute_debug = debug_abi_failure_after_result;
    assert_eq!(
        runtime
            .execute_debug("mutating-command")
            .unwrap_err()
            .code(),
        "CSHARP_PRODUCT_CALL"
    );
    runtime
        .admit_manual_step()
        .expect("a failed debug command does not stop the product");
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn debug_result_rejects_invalid_utf8_and_callback_pair_requires_both_members() {
    let invalid_utf8 = NativeProductDebugResult {
        succeeded: 1,
        message: NativeUtf8Slice {
            bytes: b"\xff".as_ptr(),
            len: 1,
        },
    };
    assert_eq!(
        copy_debug_result(invalid_utf8)
            .expect_err("invalid UTF-8 result")
            .code(),
        "CSHARP_DEBUG_RESULT_UTF8"
    );
    // Past the former 64 KiB result bound.
    let large = vec![b'x'; 100 * 1024];
    let copied = copy_debug_result(NativeProductDebugResult {
        succeeded: 1,
        message: NativeUtf8Slice {
            bytes: large.as_ptr(),
            len: large.len(),
        },
    })
    .expect("large result");
    assert_eq!(copied.message().len(), large.len());
}
