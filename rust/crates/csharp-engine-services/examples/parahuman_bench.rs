//! Reproducible CPU cost benchmark for the Engine's `Characters` service
//! (`EngineServiceSet` + `NativeCharactersApi`): bundle open, clip-pack open,
//! per-stage `parahuman-core` split vs full Engine `CreateBody` (incl. material
//! admission & animated-mesh registration), cached body hits, and deferred
//! bounded worker-pool timings for 12 `Low` and 12 `Medium` bodies.
//!
//! Usage:
//!   cargo run --release -p csharp-engine-services --example parahuman_bench -- \
//!       /path/to/parahuman-data \
//!       fixtures/csharp-cloak-comparison/content/mage.clips.glb [--medium-first]
//!
//! The first synchronous LOD composes the 12 skin textures both LODs share;
//! the second reuses them. `--medium-first` swaps the order.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use csharp_engine_abi::{
    NativeAnimationClipPackAssociationRequest, NativeAnimationClipPackResourceRequest,
    NativeByteResult, NativeByteSlice, NativeCharacterBody, NativeCharacterBodyRequest,
    NativeCharacterBundleHandle, NativeCharacterBundleRequest, NativeCharacterGender,
    NativeCharacterLod, NativeCharacterRecipeRequest, NativeEngineApi, NativeNpcArchetype,
    NativeOperationErrorReceipt, NativeRenderResourceHandle, NativeUtf8Slice,
};
use csharp_engine_services::{parse_runtime_appearance_catalog, ContentBytes, EngineServiceSet};
use parahuman_core::{
    build_character_glb, fit_rest, AssembleOptions, BodySurface, CharacterGlbOptions,
    CharacterRecipe, Lod, ParahumanBundle, TargetJoint,
};
use runtime_diagnostics::{RuntimeDiagnosticsConfig, RuntimeDiagnosticsSink};
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;

const CROWD_COUNT: usize = 12;
const TEXTURE_SIZE: u32 = 256;
/// The iris texture side `Characters` composites.
const IRIS_TEXTURE_SIZE: u32 = 128;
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
        soft_garments: 0,
    }
}

fn ui_binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

fn read_loadavg() -> String {
    fs::read_to_string("/proc/loadavg")
        .ok()
        .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_else(|| "unavailable".to_owned())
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

fn mat3_to_quat(m: [[f32; 3]; 3]) -> [f32; 4] {
    let tr = m[0][0] + m[1][1] + m[2][2];
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            0.25 * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        ]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
            (m[1][0] - m[0][1]) / s,
        ]
    };
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
}

fn load_target_rig(clips_bytes: &[u8]) -> Vec<TargetJoint> {
    let json_len = u32::from_le_bytes(clips_bytes[12..16].try_into().unwrap()) as usize;
    let gltf: serde_json::Value = serde_json::from_slice(&clips_bytes[20..20 + json_len]).unwrap();
    let bin_off = 20 + json_len + 8;
    let skin = &gltf["skins"][0];
    let joint_nodes: Vec<usize> = skin["joints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as usize)
        .collect();
    let nodes = gltf["nodes"].as_array().unwrap();
    let ibm_idx = skin["inverseBindMatrices"].as_u64().unwrap() as usize;
    let acc = &gltf["accessors"][ibm_idx];
    let bv = &gltf["bufferViews"][acc["bufferView"].as_u64().unwrap() as usize];
    let start = bin_off
        + bv["byteOffset"].as_u64().unwrap_or(0) as usize
        + acc["byteOffset"].as_u64().unwrap_or(0) as usize;
    let mut out = Vec::with_capacity(joint_nodes.len());
    for (j, &n) in joint_nodes.iter().enumerate() {
        let mut m = [0.0f32; 16];
        for (k, slot) in m.iter_mut().enumerate() {
            let o = start + (j * 16 + k) * 4;
            *slot = f32::from_le_bytes(clips_bytes[o..o + 4].try_into().unwrap());
        }
        let r = [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]];
        let (tx, ty, tz) = (m[12], m[13], m[14]);
        out.push(TargetJoint {
            name: nodes[n]["name"].as_str().unwrap().to_string(),
            translation: [
                -(r[0][0] * tx + r[0][1] * ty + r[0][2] * tz),
                -(r[1][0] * tx + r[1][1] * ty + r[1][2] * tz),
                -(r[2][0] * tx + r[2][1] * ty + r[2][2] * tz),
            ],
            rotation: mat3_to_quat(r),
        });
    }
    out
}

#[derive(Default)]
struct CoreStageSplit {
    skin_ms: f64,
    assemble_ms: f64,
    fit_ms: f64,
    glb_ms: f64,
    avg_glb_kb: f64,
}

fn measure_core_split(
    bundle: &ParahumanBundle,
    rig: &[TargetJoint],
    recipes: &[Vec<u8>],
    lod: Lod,
    compose_skin: bool,
) -> CoreStageSplit {
    let mut out = CoreStageSplit::default();
    let mut seen_skins = std::collections::BTreeSet::new();
    let mut seen_irises = std::collections::BTreeSet::new();
    let mut total_glb = 0usize;
    for raw in recipes {
        let recipe = CharacterRecipe::from_bytes(raw).expect("recipe parses");
        if compose_skin {
            let key = parahuman_core::skin_texture_key(&recipe, TEXTURE_SIZE);
            if seen_skins.insert(key) {
                let t = Instant::now();
                let _ = bundle.compose_skin(&recipe, TEXTURE_SIZE).expect("skin");
                out.skin_ms += t.elapsed().as_secs_f64() * 1000.0;
            }
        }
        // Every body draws its iris, composited once per eye colour and layer.
        let key = parahuman_core::iris_texture_key(&recipe, IRIS_TEXTURE_SIZE);
        if seen_irises.insert(key) {
            let t = Instant::now();
            let _ = bundle
                .compose_iris(&recipe, IRIS_TEXTURE_SIZE)
                .expect("iris");
            out.skin_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        let t = Instant::now();
        let mut c = bundle
            .assemble(
                &recipe,
                AssembleOptions {
                    lod,
                    build_expressions: matches!(lod, Lod::Medium),
                    compose_skin_size: None,
                    headless: false,
                    ..AssembleOptions::default()
                },
            )
            .expect("assemble");
        out.assemble_ms += t.elapsed().as_secs_f64() * 1000.0;

        let t = Instant::now();
        let fitted = fit_rest(&mut c.body, &c.skinning, rig).expect("fit_rest");
        fitted.repose_worn(&mut c.wardrobe);
        fitted.repose_eyeballs(&mut c.eyes);
        fitted.repose_garments(&mut c.garments);
        let face = c
            .expressions
            .map(|e| fitted.fit_face(e, &c.skinning).expect("fit_face"));
        out.fit_ms += t.elapsed().as_secs_f64() * 1000.0;

        let t = Instant::now();
        let built = build_character_glb(CharacterGlbOptions {
            body: &c.body,
            skinning: &c.skinning,
            rig: &fitted,
            surface: BodySurface::Color([1.0, 1.0, 1.0, 1.0]),
            worn: &c.wardrobe,
            pieces: &bundle.wardrobe_pieces,
            piece_textures: false,
            face: face.as_ref(),
            eyes: Some(&c.eyes),
            iris_png: None,
            iris_nearest: false,
            garments: Some(&c.garments),
            garment_textures: None,
        });
        out.glb_ms += t.elapsed().as_secs_f64() * 1000.0;
        total_glb += built.bytes.len();
    }
    out.avg_glb_kb = total_glb as f64 / recipes.len() as f64 / 1024.0;
    out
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
            soft_slots: utf8(""),
            solved_slots: utf8(""),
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
            soft_slots: utf8(""),
            solved_slots: utf8(""),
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

/// One LOD's 12 bodies cold (each associated with the clip pack by joint
/// names), released, then the same 12 again from the body cache.
fn sync_pass(
    api: &NativeEngineApi,
    bundle: NativeCharacterBundleHandle,
    pack: NativeRenderResourceHandle,
    recipes: &[Vec<u8>],
    lod: NativeCharacterLod,
) -> (f64, f64) {
    let (cold_ms, cold_bodies) = create_bodies_sync(api, bundle, pack, recipes, lod);
    for b in &cold_bodies {
        let assoc_req = NativeAnimationClipPackAssociationRequest {
            primary_mesh: b.mesh,
            clip_pack: pack,
            producer: utf8("bench"),
            license: utf8("CC0-1.0"),
        };
        let mut assoc_err = empty_err();
        // SAFETY: `api` points to a live `EngineServiceSet` inside an active call.
        assert_eq!(
            unsafe {
                (api.animation.associate_animation_clip_pack_by_joint_names)(
                    api.animation.context,
                    &assoc_req,
                    &mut assoc_err,
                )
            },
            1,
            "associate_animation_clip_pack_by_joint_names failed"
        );
    }
    let cold_handles: Vec<_> = cold_bodies.iter().map(|b| b.mesh).collect();
    destroy_resources(api, &cold_handles);
    let (cached_ms, cached_bodies) = create_bodies_sync(api, bundle, pack, recipes, lod);
    let cached_handles: Vec<_> = cached_bodies.iter().map(|b| b.mesh).collect();
    destroy_resources(api, &cached_handles);
    (cold_ms, cached_ms)
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!(
            "usage: parahuman_bench <bundle-dir> <clips.glb> [--medium-first]\n\
             example: cargo run --release -p csharp-engine-services --example parahuman_bench -- \
             ../rusty-parahuman/data fixtures/csharp-cloak-comparison/content/mage.clips.glb"
        );
        std::process::exit(2);
    }
    let bundle_dir = PathBuf::from(&args[0]);
    let clips_path = PathBuf::from(&args[1]);
    let medium_first = args.get(2).is_some_and(|flag| flag == "--medium-first");
    let load_before = read_loadavg();

    let mut content = BTreeMap::new();
    let mut bundle_bytes = 0usize;
    load_dir_into_content(
        &bundle_dir,
        &bundle_dir,
        "parahuman",
        &mut content,
        &mut bundle_bytes,
    );
    let clips_bytes =
        fs::read(&clips_path).unwrap_or_else(|e| panic!("read {}: {e}", clips_path.display()));
    let rig = load_target_rig(&clips_bytes);
    content.insert("mage.clips.glb".to_owned(), clips_bytes.into());

    let sink =
        RuntimeDiagnosticsSink::new(RuntimeDiagnosticsConfig::default()).expect("diagnostics sink");
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        csharp_engine_services::StagedContent::hashing(content.clone()),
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

    // Measure standalone parahuman-core per-stage split on the exact same 12 recipes.
    let core_bundle = ParahumanBundle::load(|rel| {
        content
            .get(&format!("parahuman/{rel}"))
            .map(AsRef::<[u8]>::as_ref)
    })
    .expect("core bundle");
    let (core_low, core_med) = if medium_first {
        let med = measure_core_split(&core_bundle, &rig, &recipes_sync, Lod::Medium, true);
        let low = measure_core_split(&core_bundle, &rig, &recipes_sync, Lod::Low, false);
        (low, med)
    } else {
        let low = measure_core_split(&core_bundle, &rig, &recipes_sync, Lod::Low, true);
        let med = measure_core_split(&core_bundle, &rig, &recipes_sync, Lod::Medium, false);
        (low, med)
    };

    // 1-2. Each LOD cold (associated by joint names, verifying 0 warnings),
    // released, then cached; the first composes the shared skins.
    let ((low_cold_ms, low_cached_ms), (med_cold_ms, med_cached_ms)) = if medium_first {
        let med = sync_pass(
            &api,
            bundle,
            pack,
            &recipes_sync,
            NativeCharacterLod::Medium,
        );
        let low = sync_pass(&api, bundle, pack, &recipes_sync, NativeCharacterLod::Low);
        (low, med)
    } else {
        let low = sync_pass(&api, bundle, pack, &recipes_sync, NativeCharacterLod::Low);
        let med = sync_pass(
            &api,
            bundle,
            pack,
            &recipes_sync,
            NativeCharacterLod::Medium,
        );
        (low, med)
    };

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
    let diag_warnings = sink.snapshot().events.len();
    let load_after = read_loadavg();
    let core_low_total =
        core_low.skin_ms + core_low.assemble_ms + core_low.fit_ms + core_low.glb_ms;
    let core_med_total =
        core_med.skin_ms + core_med.assemble_ms + core_med.fit_ms + core_med.glb_ms;
    println!(
        "Order: {}",
        if medium_first {
            "Medium first"
        } else {
            "Low first"
        }
    );

    println!(
        "Load avg: before=[{load_before}] after=[{load_after}] | workers: {workers} | diagnostics events: {diag_warnings}"
    );
    println!(
        "Bundle: {} manifest files ({:.2} MB) | open_bundle: {:.2} ms | open_clip_pack: {:.2} ms",
        core_bundle.manifest.file_count,
        core_bundle.manifest.total_bytes as f64 / (1024.0 * 1024.0),
        open_ms,
        pack_ms,
    );
    println!(
        "12 Low    core split: {:7.2} ms (skin {:.1}, asm {:.1}, fit {:.1}, glb {:.1} | avg {:.0} KB)",
        core_low_total,
        core_low.skin_ms,
        core_low.assemble_ms,
        core_low.fit_ms,
        core_low.glb_ms,
        core_low.avg_glb_kb,
    );
    println!(
        "12 Low    CreateBody: {:7.2} ms cold ({:.2} ms/body; engine admission/materials {:.1} ms) | cached {:.2} ms ({:.3} ms/body)",
        low_cold_ms,
        low_cold_ms / CROWD_COUNT as f64,
        (low_cold_ms - core_low_total).max(0.0),
        low_cached_ms,
        low_cached_ms / CROWD_COUNT as f64,
    );
    println!(
        "12 Low    deferred:   {:7.2} ms on update thread ({:.3} ms/body), {:7.2} ms wall to all 12 ready",
        low_def_queue_ms,
        low_def_queue_ms / CROWD_COUNT as f64,
        low_def_wall_ms,
    );
    println!(
        "12 Medium core split: {:7.2} ms (skin {:.1}, asm {:.1}, fit {:.1}, glb {:.1} | avg {:.0} KB)",
        core_med_total,
        core_med.skin_ms,
        core_med.assemble_ms,
        core_med.fit_ms,
        core_med.glb_ms,
        core_med.avg_glb_kb,
    );
    println!(
        "12 Medium CreateBody: {:7.2} ms cold ({:.2} ms/body; engine admission/materials {:.1} ms) | cached {:.2} ms ({:.3} ms/body)",
        med_cold_ms,
        med_cold_ms / CROWD_COUNT as f64,
        (med_cold_ms - core_med_total).max(0.0),
        med_cached_ms,
        med_cached_ms / CROWD_COUNT as f64,
    );
    println!(
        "12 Medium deferred:   {:7.2} ms on update thread ({:.3} ms/body), {:7.2} ms wall to all 12 ready",
        med_def_queue_ms,
        med_def_queue_ms / CROWD_COUNT as f64,
        med_def_wall_ms,
    );
}
