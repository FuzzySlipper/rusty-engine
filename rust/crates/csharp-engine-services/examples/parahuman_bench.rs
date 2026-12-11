//! Reproducible CPU cost benchmark for the Engine's `Characters` service
//! (`EngineServiceSet` + `NativeCharactersApi`): bundle open, clip-pack open,
//! cold / cached / deferred creation for 12 `Low` and 12 `Medium` bodies.
//!
//! Usage:
//!   cargo run --release -p csharp-engine-services --example parahuman_bench -- \
//!       /path/to/parahuman-data \
//!       fixtures/csharp-cloak-comparison/content/mage.clips.glb

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use csharp_engine_abi::{
    NativeAnimationClipPackResourceRequest, NativeByteResult, NativeByteSlice, NativeCharacterBody,
    NativeCharacterBodyRequest, NativeCharacterBundleHandle, NativeCharacterBundleRequest,
    NativeCharacterGender, NativeCharacterLod, NativeCharacterRecipeRequest, NativeEngineApi,
    NativeNpcArchetype, NativeOperationErrorReceipt, NativeRenderResourceHandle, NativeUtf8Slice,
};
use csharp_engine_services::{parse_runtime_appearance_catalog, ContentBytes, EngineServiceSet};
use runtime_diagnostics::{RuntimeDiagnosticsConfig, RuntimeDiagnosticsSink};
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;

const CROWD_COUNT: usize = 12;
const TEXTURE_SIZE: u32 = 256;
const ARCHETYPES: [NativeNpcArchetype; 4] = [
    NativeNpcArchetype::Townsfolk,
    NativeNpcArchetype::Guard,
    NativeNpcArchetype::Adventurer,
    NativeNpcArchetype::Noble,
];

fn utf8(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    }
}

fn empty_err() -> NativeOperationErrorReceipt {
    NativeOperationErrorReceipt {
        diagnostics: std::ptr::null(),
        diagnostics_len: 0,
    }
}

fn empty_body() -> NativeCharacterBody {
    NativeCharacterBody {
        mesh: NativeRenderResourceHandle::default(),
        ready: false,
        height: 0.0,
        hips_scale: 0.0,
        recipe_key: 0,
    }
}

fn ui_binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

fn load_dir_into_content(
    root: &Path,
    dir: &Path,
    prefix: &str,
    out: &mut BTreeMap<String, ContentBytes>,
    total_bytes: &mut usize,
) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
        .map(|e| e.expect("dir entry"))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            load_dir_into_content(root, &path, prefix, out, total_bytes);
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            *total_bytes += bytes.len();
            out.insert(format!("{prefix}/{rel}"), bytes.into());
        }
    }
}

fn generate_recipes(
    api: &NativeEngineApi,
    bundle: NativeCharacterBundleHandle,
    first_seed: u64,
    count: usize,
) -> Vec<Vec<u8>> {
    let mut recipes = Vec::with_capacity(count);
    for i in 0..count {
        let req = NativeCharacterRecipeRequest {
            bundle,
            seed: first_seed + i as u64,
            archetype: ARCHETYPES[i % ARCHETYPES.len()],
            gender: NativeCharacterGender::Seeded,
        };
        let mut out = NativeByteResult {
            bytes: std::ptr::null(),
            len: 0,
        };
        let mut err = empty_err();
        // SAFETY: `api` points to a live `EngineServiceSet` inside an active call.
        let ok = unsafe {
            (api.characters.generate_recipe)(api.characters.context, &req, &mut out, &mut err)
        };
        assert_eq!(ok, 1, "generate_recipe failed");
        // SAFETY: bytes stay valid until the next bridge call.
        let bytes = unsafe { std::slice::from_raw_parts(out.bytes, out.len) }.to_vec();
        recipes.push(bytes);
    }
    recipes
}

fn create_bodies_sync(
    api: &NativeEngineApi,
    bundle: NativeCharacterBundleHandle,
    pack: NativeRenderResourceHandle,
    recipes: &[Vec<u8>],
    lod: NativeCharacterLod,
) -> (f64, Vec<NativeCharacterBody>) {
    let t0 = Instant::now();
    let mut bodies = Vec::with_capacity(recipes.len());
    for recipe in recipes {
        let req = NativeCharacterBodyRequest {
            bundle,
            recipe: NativeByteSlice {
                bytes: recipe.as_ptr(),
                len: recipe.len(),
            },
            lod,
            rest_from: pack,
            skin_texture_size: TEXTURE_SIZE,
            nearest: false,
            deferred: false,
        };
        let mut out = empty_body();
        let mut err = empty_err();
        // SAFETY: `api` points to a live `EngineServiceSet` inside an active call.
        let ok = unsafe {
            (api.characters.create_body)(api.characters.context, &req, &mut out, &mut err)
        };
        assert_eq!(ok, 1, "create_body sync failed");
        assert!(out.ready);
        bodies.push(out);
    }
    (t0.elapsed().as_secs_f64() * 1000.0, bodies)
}

fn measure_deferred(
    services: &mut EngineServiceSet,
    bundle: NativeCharacterBundleHandle,
    pack: NativeRenderResourceHandle,
    recipes: &[Vec<u8>],
    lod: NativeCharacterLod,
) -> (f64, f64, Vec<NativeRenderResourceHandle>) {
    let api = services.api();
    let t_queue = Instant::now();
    let mut handles = Vec::with_capacity(recipes.len());
    for recipe in recipes {
        let req = NativeCharacterBodyRequest {
            bundle,
            recipe: NativeByteSlice {
                bytes: recipe.as_ptr(),
                len: recipe.len(),
            },
            lod,
            rest_from: pack,
            skin_texture_size: TEXTURE_SIZE,
            nearest: false,
            deferred: true,
        };
        let mut out = empty_body();
        let mut err = empty_err();
        // SAFETY: `api` points to a live `EngineServiceSet` inside an active call.
        let ok = unsafe {
            (api.characters.create_body)(api.characters.context, &req, &mut out, &mut err)
        };
        assert_eq!(ok, 1, "create_body deferred failed");
        handles.push(out.mesh);
    }
    let queue_ms = t_queue.elapsed().as_secs_f64() * 1000.0;

    // Poll across update call boundaries until every worker-pool body arrives.
    loop {
        let _ = services.finish_call();
        services.begin_call(ui_binding());
        let api = services.api();
        let mut ready_count = 0usize;
        for &mesh in &handles {
            let mut out = empty_body();
            let mut err = empty_err();
            // SAFETY: `api` points to a live `EngineServiceSet` inside an active call.
            let ok = unsafe {
                (api.characters.read_body)(api.characters.context, mesh, &mut out, &mut err)
            };
            assert_eq!(ok, 1, "read_body failed");
            if out.ready {
                ready_count += 1;
            }
        }
        if ready_count == handles.len() {
            break;
        }
        thread::sleep(Duration::from_millis(1));
    }
    let wall_ms = t_queue.elapsed().as_secs_f64() * 1000.0;
    (queue_ms, wall_ms, handles)
}

fn destroy_resources(api: &NativeEngineApi, handles: &[NativeRenderResourceHandle]) {
    for &mesh in handles {
        let mut err = empty_err();
        // SAFETY: `api` points to a live `EngineServiceSet` inside an active call.
        let ok = unsafe { (api.graphics.destroy_resource)(api.graphics.context, mesh, &mut err) };
        assert_eq!(ok, 1, "destroy_resource failed");
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!(
            "usage: parahuman_bench <bundle-dir> <clips.glb>\n\
             example: cargo run --release -p csharp-engine-services --example parahuman_bench -- \
             ../rusty-parahuman/data fixtures/csharp-cloak-comparison/content/mage.clips.glb"
        );
        std::process::exit(2);
    }
    let bundle_dir = PathBuf::from(&args[0]);
    let clips_path = PathBuf::from(&args[1]);

    let mut content = BTreeMap::new();
    let mut bundle_bytes = 0usize;
    load_dir_into_content(
        &bundle_dir,
        &bundle_dir,
        "parahuman",
        &mut content,
        &mut bundle_bytes,
    );
    let bundle_files = content.len();
    let clips_bytes =
        fs::read(&clips_path).unwrap_or_else(|e| panic!("read {}: {e}", clips_path.display()));
    content.insert("mage.clips.glb".to_owned(), clips_bytes.into());

    let sink =
        RuntimeDiagnosticsSink::new(RuntimeDiagnosticsConfig::default()).expect("diagnostics sink");
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        content,
        None,
        sink.clone(),
    )
    .expect("EngineServiceSet::new");

    services.begin_call(ui_binding());
    let api = services.api();

    let t_open = Instant::now();
    let mut bundle = NativeCharacterBundleHandle::default();
    let mut err = empty_err();
    let manifest_req = NativeCharacterBundleRequest {
        path: utf8("parahuman/manifest.json"),
    };
    // SAFETY: `api` points to a live `EngineServiceSet` inside an active call.
    assert_eq!(
        unsafe {
            (api.characters.open_bundle)(
                api.characters.context,
                &manifest_req,
                &mut bundle,
                &mut err,
            )
        },
        1,
        "open_bundle failed"
    );
    let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;

    let t_pack = Instant::now();
    let mut pack = NativeRenderResourceHandle::default();
    let pack_req = NativeAnimationClipPackResourceRequest {
        path: utf8("mage.clips.glb"),
    };
    // SAFETY: `api` points to a live `EngineServiceSet` inside an active call.
    assert_eq!(
        unsafe {
            (api.animation.open_animation_clip_pack)(
                api.animation.context,
                &pack_req,
                &mut pack,
                &mut err,
            )
        },
        1,
        "open_animation_clip_pack failed"
    );
    let pack_ms = t_pack.elapsed().as_secs_f64() * 1000.0;

    let recipes_sync = generate_recipes(&api, bundle, 1, CROWD_COUNT);
    let recipes_low_def = generate_recipes(&api, bundle, 101, CROWD_COUNT);
    let recipes_med_def = generate_recipes(&api, bundle, 201, CROWD_COUNT);

    // 1. Low cold -> release -> Low cached
    let (low_cold_ms, low_cold_bodies) =
        create_bodies_sync(&api, bundle, pack, &recipes_sync, NativeCharacterLod::Low);
    let low_cold_handles: Vec<_> = low_cold_bodies.iter().map(|b| b.mesh).collect();
    destroy_resources(&api, &low_cold_handles);
    let (low_cached_ms, low_cached_bodies) =
        create_bodies_sync(&api, bundle, pack, &recipes_sync, NativeCharacterLod::Low);
    let low_cached_handles: Vec<_> = low_cached_bodies.iter().map(|b| b.mesh).collect();
    destroy_resources(&api, &low_cached_handles);

    // 2. Medium cold (warm skin cache from Low) -> release -> Medium cached
    let (med_cold_ms, med_cold_bodies) = create_bodies_sync(
        &api,
        bundle,
        pack,
        &recipes_sync,
        NativeCharacterLod::Medium,
    );
    let med_cold_handles: Vec<_> = med_cold_bodies.iter().map(|b| b.mesh).collect();
    destroy_resources(&api, &med_cold_handles);
    let (med_cached_ms, med_cached_bodies) = create_bodies_sync(
        &api,
        bundle,
        pack,
        &recipes_sync,
        NativeCharacterLod::Medium,
    );
    let med_cached_handles: Vec<_> = med_cached_bodies.iter().map(|b| b.mesh).collect();
    destroy_resources(&api, &med_cached_handles);

    // 3. Low deferred (12 fresh seeds, bounded worker pool)
    let (low_def_queue_ms, low_def_wall_ms, low_def_handles) = measure_deferred(
        &mut services,
        bundle,
        pack,
        &recipes_low_def,
        NativeCharacterLod::Low,
    );
    let api = services.api();
    destroy_resources(&api, &low_def_handles);

    // 4. Medium deferred (12 fresh seeds, bounded worker pool)
    let (med_def_queue_ms, med_def_wall_ms, med_def_handles) = measure_deferred(
        &mut services,
        bundle,
        pack,
        &recipes_med_def,
        NativeCharacterLod::Medium,
    );
    let api = services.api();
    destroy_resources(&api, &med_def_handles);

    let workers = thread::available_parallelism()
        .map(|n| n.get().clamp(1, 4))
        .unwrap_or(1);

    println!(
        "Bundle: {} files ({:.2} MB) | open_bundle: {:.2} ms | open_clip_pack: {:.2} ms | workers: {}",
        bundle_files,
        bundle_bytes as f64 / (1024.0 * 1024.0),
        open_ms,
        pack_ms,
        workers
    );
    println!(
        "12 Low    cold:     {:7.2} ms ({:.2} ms/body)",
        low_cold_ms,
        low_cold_ms / CROWD_COUNT as f64
    );
    println!(
        "12 Low    cached:   {:7.2} ms ({:.3} ms/body)",
        low_cached_ms,
        low_cached_ms / CROWD_COUNT as f64
    );
    println!(
        "12 Low    deferred: {:7.2} ms on update thread ({:.3} ms/body), {:7.2} ms wall to all 12 ready",
        low_def_queue_ms,
        low_def_queue_ms / CROWD_COUNT as f64,
        low_def_wall_ms
    );
    println!(
        "12 Medium cold:     {:7.2} ms ({:.2} ms/body)",
        med_cold_ms,
        med_cold_ms / CROWD_COUNT as f64
    );
    println!(
        "12 Medium cached:   {:7.2} ms ({:.3} ms/body)",
        med_cached_ms,
        med_cached_ms / CROWD_COUNT as f64
    );
    println!(
        "12 Medium deferred: {:7.2} ms on update thread ({:.3} ms/body), {:7.2} ms wall to all 12 ready",
        med_def_queue_ms,
        med_def_queue_ms / CROWD_COUNT as f64,
        med_def_wall_ms
    );
}
