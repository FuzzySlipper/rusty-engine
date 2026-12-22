use super::*;
use crate::spatial::content_artifacts::ContentAdmissions;

#[test]
fn placements_share_one_admitted_artifact_per_content_digest() {
    // A strip of `columns` walkable 1 m cells floored by two triangles.
    let strip = |columns: usize| -> crate::ContentBytes {
        let cells: Vec<String> = (0..columns)
            .map(|column| {
                format!(
                    r#"{{"column":{column},"row":0,"level":0,"supportHeight":0.0,"walkable":true}}"#
                )
            })
            .collect();
        crate::ContentBytes::from(format!(
            r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/strip","bounds":{{"min":[0.0,-1.0,0.0],"max":[{columns}.0,1.0,1.0]}},"collision":{{"positions":[[0.0,0.0,0.0],[{columns}.0,0.0,0.0],[0.0,0.0,1.0],[{columns}.0,0.0,1.0]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/strip","config":{{"schemaVersion":1,"cellSize":1.0,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
            cells.join(",")
        ).into_bytes())
    };
    let path = "spatial/strip.json";
    let mut content =
        crate::content::RuntimeContentBridge::new(BTreeMap::from([(path.to_owned(), strip(3))]));
    let open = |content: &mut crate::content::RuntimeContentBridge| {
        let api = crate::content::api(content);
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.open_reference)(
                    api.context,
                    &NativeContentOpenRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        reference
    };
    let (first, second) = (open(&mut content), open(&mut content));
    let mut bridge = RuntimeSpatialBridge::new();
    bridge.bind_content(&content);
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .expect("session creates");
    let place = |id, content, column_offset| NativeSpatialContentArtifactInstance {
        id,
        content,
        column_offset,
        level_offset: 0,
        row_offset: 0,
        quarter_turns: 0,
        translation: NativeVec3::default(),
    };
    let residency = |bridge: &mut RuntimeSpatialBridge,
                     admitted: &[NativeSpatialContentArtifactInstance],
                     removed: &[u64]| {
        bridge
            .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: admitted.as_ptr(),
                admitted_len: admitted.len(),
                removed: removed.as_ptr(),
                removed_len: removed.len(),
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
                deferred: false,
            })
            .expect("placements admit")
    };

    // The base, two placements in one call and one more in a later call
    // through another reference all use the one admitted form.
    bridge
        .replace_content_artifact(&NativeSpatialContentArtifactReplaceRequest {
            session,
            content: first,
            navigation_grid_id: 7,
            navigation_chunk_size: 8,
            navigation_max_step_cells: 1,
        })
        .expect("base admits");
    residency(&mut bridge, &[place(1, first, 3), place(2, first, 6)], &[]);
    residency(&mut bridge, &[place(3, second, 9)], &[]);
    let composition = &bridge.sessions[&session.value].content;
    let base = &composition.base.as_ref().expect("base artifact").1;
    for id in [1, 2, 3] {
        assert!(Arc::ptr_eq(base, &composition.placed[&id].content));
    }

    // A reloaded file is other bytes: a reference to it admits its own
    // form, and the resident placements keep the one they were placed
    // with.
    content.reload(BTreeMap::from([(path.to_owned(), strip(5))]));
    bridge.bind_content(&content);
    let reloaded = open(&mut content);
    let receipt = residency(&mut bridge, &[place(4, reloaded, 12)], &[]);
    assert_eq!(receipt.navigation_cell_count, 4 * 3 + 5);
    let composition = &bridge.sessions[&session.value].content;
    let original = &composition.placed[&1].content;
    let changed = &composition.placed[&4].content;
    assert!(!Arc::ptr_eq(original, changed));
    assert_eq!(original.navigation.cells.len(), 3);
    assert_eq!(changed.navigation.cells.len(), 5);
    assert_ne!(original.asset(), changed.asset());

    // A form no session uses any more is let go.
    let released = Arc::downgrade(changed);
    residency(&mut bridge, &[], &[4]);
    assert!(released.upgrade().is_none());
}

#[test]
fn spatial_content_is_admitted_once_per_file() {
    let path = "floor.json";
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
        path.to_owned(),
        spatial_artifact("floor", 1.0, &[(0, 0, 0, 0.0)]),
    )]));
    let cache = std::sync::Mutex::new(ContentAdmissions::default());
    let first =
        admit_content(&cache, &content.retained_path(path).unwrap(), None).expect("admitted");
    let again =
        admit_content(&cache, &content.retained_path(path).unwrap(), None).expect("admitted");
    assert!(Arc::ptr_eq(&first, &again), "one admission per file");
    assert_eq!(first.asset_id, StaticMeshAssetId(u64::MAX));
    assert_eq!(first.asset(), Some(first.asset_id));

    // A reloaded file is a new admission with the next id.
    content.reload(BTreeMap::from([(
        path.to_owned(),
        spatial_artifact("floor", 1.0, &[(0, 0, 0, 0.0), (1, 0, 0, 0.0)]),
    )]));
    let reloaded =
        admit_content(&cache, &content.retained_path(path).unwrap(), None).expect("admitted");
    assert!(!Arc::ptr_eq(&first, &reloaded));
    assert_eq!(reloaded.asset_id, StaticMeshAssetId(u64::MAX - 1));
    assert_eq!(reloaded.navigation.cells.len(), 2);
}

#[test]
fn two_loose_files_with_equal_bytes_share_one_admission() {
    let floor = spatial_artifact("floor", 1.0, &[(0, 0, 0, 0.0)]);
    let content = crate::content::RuntimeContentBridge::new(BTreeMap::from([
        ("a/floor.json".to_owned(), floor.clone()),
        ("b/floor.json".to_owned(), floor),
    ]));
    let cache = std::sync::Mutex::new(ContentAdmissions::default());
    let admit = |path| {
        admit_content(&cache, &content.retained_path(path).unwrap(), None).expect("admitted")
    };
    let (one, two) = (admit("a/floor.json"), admit("b/floor.json"));
    assert!(
        Arc::ptr_eq(&one, &two),
        "equal stated digests share one admission"
    );
    assert_eq!(cache.lock().unwrap().assets_taken, 1);
}

#[test]
fn two_references_to_one_bundle_file_share_one_admission() {
    use sha2::Digest as _;
    // A staged build bundle, whose inventory states each file's SHA-256
    // as `rusty dev` staging and packing write it.
    let directory = tempfile::tempdir().unwrap();
    let bytes = spatial_artifact("floor", 1.0, &[(0, 0, 0, 0.0)]);
    std::fs::create_dir(directory.path().join("levels")).unwrap();
    std::fs::write(directory.path().join("levels/floor.json"), bytes.as_ref()).unwrap();
    std::fs::write(
        directory.path().join(".rusty-bundles.json"),
        serde_json::to_vec(
            &serde_json::json!({"bundles": [{"id": "levels", "root": "levels",
            "files": [{"path": "floor.json", "byteLength": bytes.len(),
                "sha256": format!("{:x}", sha2::Sha256::digest(bytes.as_ref()))}]}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let bundles = crate::content::ProductContentBundles::admit(
        &product_container::ProductSource::open(directory.path()).unwrap(),
        "",
    )
    .unwrap();
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::new());
    content.bind_bundles(bundles);
    let api = crate::content::api(&mut content);
    let mut bundle = csharp_engine_abi::NativeContentBundleHandle::default();
    assert_eq!(
        unsafe {
            (api.open_bundle)(
                api.context,
                &csharp_engine_abi::NativeContentBundleOpenRequest { id: utf8("levels") },
                &mut bundle,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let reference = || {
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.open_bundle_reference)(
                    api.context,
                    &csharp_engine_abi::NativeContentBundleReferenceRequest {
                        bundle,
                        path: utf8("floor.json"),
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        reference
    };
    let (first, second) = (reference(), reference());
    assert_ne!(first.value, second.value);

    let cache = std::sync::Mutex::new(ContentAdmissions::default());
    let admit = |handle| {
        admit_content(&cache, &content.retained_content(handle).unwrap(), None).expect("admitted")
    };
    let (one, two) = (admit(first), admit(second));
    assert!(Arc::ptr_eq(&one, &two), "one admission per bundle file");
    assert_eq!(one.asset_id, two.asset_id);
    assert_eq!(cache.lock().unwrap().assets_taken, 1);
}
