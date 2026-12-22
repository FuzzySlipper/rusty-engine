use super::*;

fn audio_disposal_fixture_runtime(label: &str) -> (CsharpProductRuntime, PathBuf) {
    let root = content_fixture_root(label);
    fs::create_dir_all(root.join("audio")).expect("audio fixture content root");
    let mut wav = vec![0_u8; 44];
    wav[..4].copy_from_slice(b"RIFF");
    wav[4..8].copy_from_slice(&36_u32.to_le_bytes());
    wav[8..12].copy_from_slice(b"WAVE");
    wav[12..16].copy_from_slice(b"fmt ");
    wav[16..20].copy_from_slice(&16_u32.to_le_bytes());
    wav[20..22].copy_from_slice(&1_u16.to_le_bytes());
    wav[22..24].copy_from_slice(&1_u16.to_le_bytes());
    wav[24..28].copy_from_slice(&4_u32.to_le_bytes());
    wav[28..32].copy_from_slice(&4_u32.to_le_bytes());
    wav[32..34].copy_from_slice(&2_u16.to_le_bytes());
    wav[34..36].copy_from_slice(&16_u16.to_le_bytes());
    wav[36..40].copy_from_slice(b"data");
    wav[40..44].copy_from_slice(&0_u32.to_le_bytes());
    fs::write(root.join("audio/dispose.wav"), wav).expect("audio fixture WAV");
    let content = staged_content(&root).expect("audio fixture content");
    AUDIO_DISPOSE_FIXTURE_ENABLED.store(true, Ordering::SeqCst);
    let runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            CsharpProductRuntime::standard_realtime_config(),
            Vec::new(),
        ),
        || Ok(drop_fixture_api()),
    )
    .expect("audio disposal fixture runtime");
    (runtime, root)
}

#[test]
fn implicit_shutdown_runs_before_product_disposal() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    DROP_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let (runtime, root) = drop_fixture_runtime("implicit-shutdown-success");
    DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();

    drop(runtime);
    assert_eq!(
        DROP_EVENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        ["shutdown", "destroy"],
    );
    fs::remove_dir_all(root).expect("remove drop fixture content");
}

#[test]
fn shutdown_releases_silenced_one_shot_before_product_disposal() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    DROP_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    AUDIO_DISPOSE_FIXTURE_ENABLED.store(false, Ordering::SeqCst);
    AUDIO_DISPOSE_FIXTURE_ACTIVE.store(false, Ordering::SeqCst);
    AUDIO_DISPOSE_DESTROY_STATUS.store(-1, Ordering::SeqCst);
    DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let (runtime, root) = audio_disposal_fixture_runtime("audio-disposal-shutdown");

    drop(runtime);
    assert_eq!(AUDIO_DISPOSE_DESTROY_STATUS.load(Ordering::SeqCst), ABI_OK);
    assert_eq!(
        DROP_EVENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        ["shutdown", "destroy"],
    );
    fs::remove_dir_all(root).expect("remove audio disposal fixture content");
}

#[test]
fn failed_implicit_shutdown_still_disposes_the_product() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    DROP_CALLBACK_STATUS.store(41, Ordering::SeqCst);
    DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let (runtime, root) = drop_fixture_runtime("implicit-shutdown-failure");
    DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();

    drop(runtime);
    assert_eq!(
        DROP_EVENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        ["shutdown", "destroy"],
    );
    DROP_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    fs::remove_dir_all(root).expect("remove drop fixture content");
}
