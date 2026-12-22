use super::*;

#[test]
fn unstaged_content_refuses_with_what_to_run() {
    let root = content_fixture_root("unstaged-content");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.txt"), b"a").unwrap();
    let error = CsharpProductContent::admit(&root).err().expect("no index");
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(error.code(), "CSHARP_CONTENT_UNSTAGED");
    assert!(error.to_string().contains("rusty dev"), "{error}");
}

#[test]
fn content_is_what_the_index_lists_with_its_stated_digest() {
    let root = content_fixture_root("indexed-content");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("listed.txt"), b"listed").unwrap();
    fs::write(root.join("unlisted.txt"), b"unlisted").unwrap();
    // A digest staging wrote, not one computed from the bytes here.
    let stated = "07".repeat(32);
    fs::write(
        root.join(product_container::CONTENT_INDEX),
        format!(r#"{{"files":[{{"path":"listed.txt","byteLength":6,"sha256":"{stated}"}}]}}"#),
    )
    .unwrap();
    let content = CsharpProductContent::admit(&root).unwrap();
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(content.files.len(), 1, "an unlisted file is not admitted");
    assert_eq!(content.files[0].path, b"listed.txt");
    assert_eq!(content.files[0].sha256, Some([7; 32]));
}

#[test]
fn content_collection_leaves_unselected_png_bytes_unvalidated() {
    let root = content_fixture_root("content");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("content root");
    fs::write(root.join("unrelated-ui.png"), b"not an RGBA PNG").expect("content file");

    let content = staged_content(&root).expect("collect content without admitting resources");
    fs::remove_dir_all(&root).expect("remove fixture");

    assert_eq!(content.files.len(), 1);
}

#[test]
fn content_admission_accepts_file_above_old_mesh_derived_limit() {
    let root = content_fixture_root("large-content");
    fs::create_dir_all(&root).unwrap();
    let size = 64 * 1024 * 1024 + 1;
    fs::File::create(root.join("large.bin"))
        .unwrap()
        .set_len(size)
        .unwrap();
    let content = staged_content(&root).unwrap();
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(content.files.len(), 1);
    assert_eq!(content.files[0].bytes.len() as u64, size);
}

/// One update's admitted steps, simulation step, and content changes
/// (path, length).
type ContentChangeUpdate = (u32, u64, Vec<(String, u64)>);
static CONTENT_CHANGE_UPDATES: Mutex<Vec<ContentChangeUpdate>> = Mutex::new(Vec::new());

unsafe extern "C" fn content_change_fixture_update(
    _handle: *mut c_void,
    args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    unsafe { *result = NativeProductUpdateResult::None };
    let args = unsafe { &*args };
    let changes = (0..args.content_change_count)
        .map(|index| {
            let change = unsafe { &*args.content_changes.add(index) };
            let path = unsafe { std::slice::from_raw_parts(change.path.bytes, change.path.len) };
            (
                String::from_utf8(path.to_vec()).unwrap(),
                change.byte_length,
            )
        })
        .collect();
    CONTENT_CHANGE_UPDATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((
            args.facts.admitted_step_count,
            args.facts.simulation_step,
            changes,
        ));
    ABI_OK
}

#[test]
fn reloaded_live_content_reaches_a_held_product_without_a_step() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    CONTENT_CHANGE_UPDATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let root = content_fixture_root("live-content-reload");
    fs::create_dir_all(root.join("tuning")).expect("content root");
    fs::write(root.join("tuning/marker.json"), b"{\"size\":1}").unwrap();
    let content = staged_content(&root).expect("fixture content");
    let mut runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            RuntimeLifecycleConfig::new(30, 2).expect("30 Hz realtime"),
            Vec::new(),
        ),
        || {
            let mut api = drop_fixture_api();
            api.update = content_change_fixture_update;
            Ok(api)
        },
    )
    .expect("fixture runtime");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    let ns = |milliseconds: u64| CanonicalU64::new(milliseconds * 1_000_000);
    runtime.advance_realtime(ns(0)).unwrap();
    runtime.advance_realtime(ns(40)).unwrap();
    runtime
        .execute_time_debug("engine.time.mode manual")
        .unwrap();
    let updates = || {
        CONTENT_CHANGE_UPDATES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    };
    let before = updates();
    let steps = runtime.lifecycle.readout().admitted_simulation_steps();
    assert_eq!(
        runtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Held
    );
    fs::write(root.join("tuning/marker.json"), b"{\"size\":2.5}").unwrap();
    // The restage's index: a digest the runtime takes as written.
    fs::write(
        root.join(product_container::CONTENT_INDEX),
        format!(
            r#"{{"files":[{{"path":"tuning/marker.json","byteLength":12,"sha256":"{}"}}]}}"#,
            "07".repeat(32)
        ),
    )
    .unwrap();
    runtime
        .reload_content_files(&["tuning/marker.json".to_owned()])
        .unwrap();
    let content = runtime.services.api().content;
    let path = "tuning/marker.json";
    let mut reference = NativeContentReferenceHandle::default();
    let mut info = NativeContentReferenceInfoResult {
        references: std::ptr::null(),
        references_len: 0,
    };
    unsafe {
        (content.open_reference)(
            content.context,
            &NativeContentOpenRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            },
            &mut reference,
            std::ptr::null_mut(),
        );
        (content.read_reference_info)(content.context, reference, &mut info, std::ptr::null_mut());
    }
    let info = unsafe { &*info.references };
    assert!(info.has_sha256);
    assert_eq!(
        info.sha256,
        NativeContentSha256 {
            word0: 0x0707_0707_0707_0707,
            word1: 0x0707_0707_0707_0707,
            word2: 0x0707_0707_0707_0707,
            word3: 0x0707_0707_0707_0707,
        },
        "the reloaded file has the restage's digest"
    );
    assert_eq!(
        runtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Running,
        "the host observes a held runtime that has content to hand over"
    );
    runtime.advance_realtime(ns(80)).unwrap();
    assert_eq!(
        runtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Held
    );
    runtime.advance_realtime(ns(120)).unwrap();
    let after = updates();
    assert_eq!(
        &after[before.len()..],
        [(0, steps, vec![("tuning/marker.json".to_owned(), 12)])],
        "one update, admitting no step, carries the change once"
    );
    assert_eq!(
        runtime.lifecycle.readout().admitted_simulation_steps(),
        steps
    );
    let missing = runtime
        .reload_content_files(&["tuning/none.json".to_owned()])
        .unwrap_err();
    assert_eq!(missing.code(), "PRODUCT_SOURCE_MISSING");
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persistence_root_is_explicit_and_prepared_before_product_creation() {
    let root = std::env::temp_dir().join(format!(
        "rusty-engine-persistence-root-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    assert!(!root.exists());

    let prepared = prepare_persistence_root(Some(&root)).expect("explicit root");
    assert_eq!(prepared.as_deref(), Some(root.as_path()));
    assert!(root.is_dir());

    assert!(prepare_persistence_root(None)
        .expect("optional root")
        .is_none());
    let relative = Path::new("relative-persistence-root");
    let error = prepare_persistence_root(Some(relative)).expect_err("relative root");
    assert_eq!(error.code(), "CSHARP_PERSISTENCE_ROOT");

    fs::remove_dir_all(root).expect("remove fixture root");
}
