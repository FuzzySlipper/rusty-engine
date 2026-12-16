//! Batch headless proof-sheet renderer for `rusty-parahuman` visual verification.
//!
//! Renders every `*.glb` in `--in` into a crisp 2×2 contact sheet (`<out>/<id>.png`):
//! - Top-left:     Rest T-pose front
//! - Top-right:    Head & shoulders close-up (3/4 front)
//! - Bottom-left:  Mid-stride walk (3/4 front)
//! - Bottom-right: Mid-stride walk (3/4 back)
//!
//! When `--baselines <dir>` is supplied and `<dir>/<id>.png` exists, also emits
//! `<out>/<id>__compare.png` (baseline on the left, candidate on the right) for
//! side-by-side vision-critic regression checks and Art Proof Viewer inspection.
//!
//! ```text
//! cargo run --release -p render-wgpu --example parahuman_proof -- \
//!     --in <glb-dir> --out <out-dir> \
//!     [--clip-pack <path>] [--clip walk] [--walk-time 0.35] \
//!     [--tile 960] [--baselines <dir>] [--only id1,id2]
//! ```

#[path = "../tests/support/mod.rs"]
mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use asset_import::{import_animated_glb_asset, ImportContext, SourceUri};
use render_model::*;
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

const FLOOR_HANDLE: u64 = 90;
const FIGURE_BASE: u64 = 1000;

struct Arguments {
    in_dir: PathBuf,
    out_dir: PathBuf,
    clip_pack: PathBuf,
    clip: Option<String>,
    walk_time: f64,
    tile: u32,
    baselines: Option<PathBuf>,
    only: Option<BTreeSet<String>>,
}

fn default_clip_pack() -> PathBuf {
    let mixamo = PathBuf::from("/home/agent/dev/parahuman-baselines/clips/mixamo_walking.glb");
    if mixamo.exists() {
        return mixamo;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/csharp-cloak-comparison/content/mage.clips.glb")
}

fn arguments() -> Result<Arguments, String> {
    let mut a = Arguments {
        in_dir: PathBuf::new(),
        out_dir: PathBuf::new(),
        clip_pack: default_clip_pack(),
        clip: None,
        walk_time: 0.42,
        tile: 960,
        baselines: None,
        only: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} takes a value"));
        match flag.as_str() {
            "--in" => a.in_dir = PathBuf::from(value()?),
            "--out" => a.out_dir = PathBuf::from(value()?),
            "--clip-pack" => a.clip_pack = PathBuf::from(value()?),
            "--clip" => a.clip = Some(value()?),
            "--walk-time" => {
                a.walk_time = value()?
                    .parse()
                    .map_err(|_| "--walk-time must be a number".to_owned())?;
            }
            "--tile" => {
                a.tile = value()?
                    .parse()
                    .map_err(|_| "--tile must be a positive integer".to_owned())?;
            }
            "--baselines" => a.baselines = Some(PathBuf::from(value()?)),
            "--only" => {
                let set: BTreeSet<String> = value()?
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect();
                a.only = Some(set);
            }
            other => return Err(format!("unknown flag {other}")),
        }
    }
    if a.in_dir.as_os_str().is_empty() || a.out_dir.as_os_str().is_empty() {
        return Err("--in and --out are required".to_owned());
    }
    if a.tile < 64 {
        return Err("--tile must be >= 64".to_owned());
    }
    Ok(a)
}

fn admit(path: &Path, bytes: &[u8]) -> AnimatedMeshAsset {
    let name = path
        .file_name()
        .map_or("asset.glb".into(), |n| n.to_string_lossy().into_owned());
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath(name.clone()),
        bytes,
        &ImportContext::default(),
    );
    imported
        .assets
        .unwrap_or_else(|| panic!("{name} is not admitted: {:?}", imported.diagnostics))
        .animated_mesh
}

fn hex(hash: &str) -> &str {
    hash.trim_start_matches("sha256:")
}

fn make_camera(
    centre: [f64; 3],
    around_deg: f64,
    pitch_deg: f64,
    dist: f64,
    aim_y: f64,
) -> render_host_contracts::RendererCompositionCamera {
    let target = [centre[0], centre[1] + aim_y, centre[2]];
    let (around, tilt) = (around_deg.to_radians(), pitch_deg.to_radians());
    let position = [
        target[0] + dist * tilt.cos() * around.sin(),
        target[1] + dist * tilt.sin(),
        target[2] + dist * tilt.cos() * around.cos(),
    ];
    let mut cam = camera(position, -around_deg, -pitch_deg);
    cam.projection = render_host_contracts::RendererCameraProjection::Perspective {
        fov_y_degrees: 38.0,
        near: 0.02,
        far: 100.0,
    };
    cam
}

fn pelvis_of(harness: &Harness, handle: u64, asset: &AnimatedMeshAsset) -> [f64; 3] {
    let idx = asset
        .rig
        .as_ref()
        .and_then(|rig| {
            rig.joints
                .iter()
                .position(|j| j.id == "mixamorig:Hips" || j.id == "pelvis")
        })
        .unwrap_or(0);
    let reading = harness
        .poses
        .joints(RenderHandle::new(handle))
        .expect("character pose available");
    let [x, y, z] = reading.latest.joints[idx].world.translation;
    [f64::from(x), f64::from(y), f64::from(z)]
}

fn head_of(harness: &Harness, handle: u64, asset: &AnimatedMeshAsset) -> [f64; 3] {
    let idx = asset.rig.as_ref().and_then(|rig| {
        rig.joints
            .iter()
            .position(|j| j.id == "mixamorig:Head" || j.id == "head")
    });
    if let Some(i) = idx {
        let reading = harness
            .poses
            .joints(RenderHandle::new(handle))
            .expect("character pose available");
        let [x, y, z] = reading.latest.joints[i].world.translation;
        return [f64::from(x), f64::from(y), f64::from(z)];
    }
    let p = pelvis_of(harness, handle, asset);
    [p[0], p[1] + 0.56, p[2]]
}

fn blit(
    dst: &mut [u8],
    dst_w: usize,
    src: &[u8],
    src_w: usize,
    src_h: usize,
    ox: usize,
    oy: usize,
) {
    let row_bytes = src_w * 4;
    for y in 0..src_h {
        let s0 = y * row_bytes;
        let d0 = ((oy + y) * dst_w + ox) * 4;
        dst[d0..d0 + row_bytes].copy_from_slice(&src[s0..s0 + row_bytes]);
    }
}

fn downsample_2x(src: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    let nw = (w / 2).max(1);
    let nh = (h / 2).max(1);
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u32; 4];
            for dy in 0..2 {
                for dx in 0..2 {
                    let i = ((y * 2 + dy).min(h - 1) * w + (x * 2 + dx).min(w - 1)) * 4;
                    for c in 0..4 {
                        sum[c] += u32::from(src[i + c]);
                    }
                }
            }
            let o = (y * nw + x) * 4;
            for c in 0..4 {
                out[o + c] = (sum[c] / 4) as u8;
            }
        }
    }
    (out, nw, nh)
}

fn decode_png_rgba(path: &Path) -> Option<(Vec<u8>, usize, usize)> {
    let file = std::fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let w = info.width as usize;
    let h = info.height as usize;
    let bytes = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(w * h * 4);
            for rgb in bytes.as_chunks::<3>().0 {
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
            out
        }
        _ => return None,
    };
    Some((rgba, w, h))
}

fn compose_2x2(tiles: [&[u8]; 4], tile: usize) -> (Vec<u8>, u32, u32) {
    let gap = 4usize;
    let w = tile * 2 + gap;
    let h = tile * 2 + gap;
    let mut out = vec![0u8; w * h * 4];
    for px in out.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[28, 32, 38, 255]);
    }
    blit(&mut out, w, tiles[0], tile, tile, 0, 0);
    blit(&mut out, w, tiles[1], tile, tile, tile + gap, 0);
    blit(&mut out, w, tiles[2], tile, tile, 0, tile + gap);
    blit(&mut out, w, tiles[3], tile, tile, tile + gap, tile + gap);
    (out, w as u32, h as u32)
}

fn compose_side_by_side(
    left: &[u8],
    lw: usize,
    lh: usize,
    right: &[u8],
    rw: usize,
    rh: usize,
) -> (Vec<u8>, u32, u32) {
    let gap = 6usize;
    let h = lh.max(rh);
    let w = lw + gap + rw;
    let mut out = vec![0u8; w * h * 4];
    for px in out.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[240, 180, 40, 255]);
    }
    blit(&mut out, w, left, lw, lh, 0, 0);
    blit(&mut out, w, right, rw, rh, lw + gap, 0);
    (out, w as u32, h as u32)
}

fn main() {
    let a = arguments().unwrap_or_else(|e| {
        eprintln!("parahuman_proof: {e}");
        std::process::exit(2);
    });
    std::fs::create_dir_all(&a.out_dir).expect("create --out directory");

    let mut glbs: Vec<(String, PathBuf)> = std::fs::read_dir(&a.in_dir)
        .expect("read --in directory")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("glb"))
        .filter_map(|p| {
            let id = p.file_stem()?.to_str()?.to_owned();
            if let Some(only) = &a.only {
                if !only.contains(&id) {
                    return None;
                }
            }
            Some((id, p))
        })
        .collect();
    glbs.sort_by(|x, y| x.0.cmp(&y.0));
    if glbs.is_empty() {
        eprintln!(
            "parahuman_proof: no matching .glb files in {}",
            a.in_dir.display()
        );
        std::process::exit(1);
    }

    let clip_pack_bytes = std::fs::read(&a.clip_pack)
        .unwrap_or_else(|e| panic!("read clip pack {}: {e}", a.clip_pack.display()));
    let clip_pack_asset = admit(&a.clip_pack, &clip_pack_bytes);
    let clip_pack_hash = clip_pack_asset.identity.clone().expect("clip pack hash");
    let clip_name = a.clip.clone().unwrap_or_else(|| {
        clip_pack_asset
            .clips
            .first()
            .and_then(|c| c.name.clone())
            .expect("clip pack has at least one animation clip")
    });
    let clip_hips_y = animation_pose::Rig::decode(&clip_pack_bytes)
        .ok()
        .and_then(|rig| {
            let (js, _) = rig.rest_joints();
            js.into_iter()
                .find(|j| j.name == "mixamorig:Hips")
                .map(|j| j.translation[1])
        })
        .filter(|&y| y > 0.1);

    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        shadows: true,
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, a.tile, a.tile, 1);
    harness.resources.insert(
        &format!("clip-pack-resource/{}", hex(&clip_pack_hash)),
        clip_pack_bytes,
    );

    // Clean three-point-ish studio stage so both front and dark-cloth back views
    // are legible without crushing dark coats/cloaks to black.
    harness.apply(vec![
        RenderDiff::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(60),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.97, 0.92],
                intensity: 2.8,
                enabled: true,
                direction: [-0.35, -0.78, -0.52],
                range: Some(14.0),
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(61),
            parent: None,
            light: LightDescriptor::Directional {
                color: [0.85, 0.90, 1.0],
                intensity: 1.15,
                enabled: true,
                direction: [0.40, -0.45, 0.80],
                range: Some(14.0),
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(62),
            parent: None,
            light: LightDescriptor::Hemisphere {
                color: [0.62, 0.68, 0.82],
                ground_color: [0.34, 0.32, 0.30],
                intensity: 0.72,
                enabled: true,
            },
        },
        RenderDiff::DefineMaterial {
            material: material("material/proof-floor", [0.36, 0.38, 0.42, 1.0], None),
        },
        static_mesh(
            "mesh/proof-floor",
            box_mesh([-12.0, -0.1, -12.0], [12.0, 0.0, 12.0], |_| 0),
            "material/proof-floor",
        ),
        instance(FLOOR_HANDLE, None, "mesh/proof-floor", Transform::IDENTITY),
    ]);

    let tile_px = a.tile as usize;
    let mut prev_handle: Option<u64> = None;
    let mut clock = 0.0f64;

    for (idx, (id, glb_path)) in glbs.iter().enumerate() {
        if let Some(old) = prev_handle.take() {
            harness.apply(vec![RenderDiff::Destroy {
                handle: RenderHandle::new(old),
            }]);
        }

        let bytes =
            std::fs::read(glb_path).unwrap_or_else(|e| panic!("read {}: {e}", glb_path.display()));
        let mut asset = admit(glb_path, &bytes);
        let hash = asset.identity.clone().expect("asset identity");
        let asset_name = format!("animated-mesh/proof-{idx}-{id}");
        asset.asset = asset_name.clone();
        let body_hips_y = animation_pose::Rig::decode(&bytes)
            .ok()
            .and_then(|rig| {
                let (js, _) = rig.rest_joints();
                js.into_iter()
                    .find(|j| j.name == "mixamorig:Hips")
                    .map(|j| j.translation[1])
            })
            .filter(|&y| y > 0.1);
        harness
            .resources
            .insert(&format!("animated-mesh-resource/{}", hex(&hash)), bytes);
        let translation_fits = match (body_hips_y, clip_hips_y) {
            (Some(by), Some(cy)) => {
                let k = by / cy;
                vec![AnimationClipTranslationFit {
                    clip: clip_name.clone(),
                    joint: "mixamorig:Hips".to_owned(),
                    scale: [k, k, k],
                    offset: [0.0, 0.0, 0.0],
                }]
            }
            _ => Vec::new(),
        };

        asset.clip_packs.push(AnimationClipPack {
            asset: format!("animation-clip-pack/{}", hex(&clip_pack_hash)),
            runtime_format: clip_pack_asset.runtime_format,
            identity: clip_pack_hash.clone(),
            rig: clip_pack_asset
                .rig
                .clone()
                .expect("clip pack names its rig"),
            clips: clip_pack_asset.clips.clone(),
            provenance: AnimationClipPackProvenance {
                producer: "parahuman_proof".to_owned(),
                source_identity: clip_pack_hash.clone(),
                target_identity: hash,
                license: "local".to_owned(),
            },
            binding: AnimationClipPackBinding::JointNames,
            translation_fits,
        });

        let rest_handle = FIGURE_BASE + (idx as u64) * 2;
        let walk_handle = rest_handle + 1;

        // 1. Rest T-pose: front full-body + head/shoulders close-up.
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            RenderDiff::CreateAnimatedMeshInstance {
                handle: RenderHandle::new(rest_handle),
                parent: None,
                instance: AnimatedMeshInstanceDescriptor {
                    playback_fade: None,
                    inspection: AnimatedMeshInspection::default(),
                    splat: SplatAppearance::default(),
                    splat_groups: Vec::new(),
                    splat_color_set: 0,
                    instance_parameter: [0.0; 4],
                    asset: asset_name.clone(),
                    transform: Transform::IDENTITY,
                    visible: true,
                    material_overrides: Vec::new(),
                    playback: None,
                    metadata: RenderMetadata {
                        source_entity: Some(rest_handle),
                        ..RenderMetadata::default()
                    },
                    layer: RenderLayer::Scene,
                    shadow_casting: ShadowCasting::Cast,
                },
            },
        ]);
        clock += 0.01;
        harness.at(clock);
        let rest_pelvis = pelvis_of(&harness, rest_handle, &asset);
        let rest_head = head_of(&harness, rest_handle, &asset);

        let cam_front = make_camera(rest_pelvis, 0.0, 5.0, 2.75, 0.0);
        harness.render(&cam_front);
        let (_, tile_front) = harness.render(&cam_front);

        // Aim slightly below head joint so crown/hat, hair, collar, and shoulder
        // straps fill the close-up quadrant cleanly.
        let cam_closeup = make_camera(rest_head, 16.0, 5.0, 0.96, -0.02);
        harness.render(&cam_closeup);
        let (_, tile_closeup) = harness.render(&cam_closeup);

        // 2. Mid-stride walk: 3/4 front + 3/4 back.
        harness.apply(vec![
            RenderDiff::Destroy {
                handle: RenderHandle::new(rest_handle),
            },
            RenderDiff::CreateAnimatedMeshInstance {
                handle: RenderHandle::new(walk_handle),
                parent: None,
                instance: AnimatedMeshInstanceDescriptor {
                    playback_fade: None,
                    inspection: AnimatedMeshInspection::default(),
                    splat: SplatAppearance::default(),
                    splat_groups: Vec::new(),
                    splat_color_set: 0,
                    instance_parameter: [0.0; 4],
                    asset: asset_name,
                    transform: Transform::IDENTITY,
                    visible: true,
                    material_overrides: Vec::new(),
                    playback: Some(AnimatedMeshPlaybackCommand::Play {
                        clip: clip_name.clone(),
                        r#loop: AnimationLoopMode::Repeat,
                        speed: 1.0,
                        weight: 1.0,
                        restart: true,
                        fade_seconds: None,
                        start_offset_seconds: Some(a.walk_time),
                        start_normalized_time: 0.0,
                        start_paused: true,
                    }),
                    metadata: RenderMetadata {
                        source_entity: Some(walk_handle),
                        ..RenderMetadata::default()
                    },
                    layer: RenderLayer::Scene,
                    shadow_casting: ShadowCasting::Cast,
                },
            },
        ]);
        clock += 0.01;
        harness.at(clock);
        let walk_pelvis = pelvis_of(&harness, walk_handle, &asset);

        let cam_walk_3q = make_camera(walk_pelvis, 32.0, 10.0, 2.75, 0.0);
        harness.render(&cam_walk_3q);
        let (_, tile_walk_3q) = harness.render(&cam_walk_3q);

        let cam_walk_back = make_camera(walk_pelvis, 152.0, 10.0, 2.75, 0.0);
        harness.render(&cam_walk_back);
        let (_, tile_walk_back) = harness.render(&cam_walk_back);

        prev_handle = Some(walk_handle);

        let (sheet_rgba, sheet_w, sheet_h) = compose_2x2(
            [&tile_front, &tile_closeup, &tile_walk_3q, &tile_walk_back],
            tile_px,
        );
        let sheet_png = render_wgpu::encode_png(sheet_w, sheet_h, &sheet_rgba).expect("encode PNG");
        let out_path = a.out_dir.join(format!("{id}.png"));
        std::fs::write(&out_path, sheet_png).expect("write contact sheet PNG");

        let mut compared = false;
        if let Some(base_dir) = &a.baselines {
            let base_path = base_dir.join(format!("{id}.png"));
            if let Some((base_rgba, bw, bh)) = decode_png_rgba(&base_path) {
                let (bl, blw, blh) = downsample_2x(&base_rgba, bw, bh);
                let (cr, crw, crh) = downsample_2x(&sheet_rgba, sheet_w as usize, sheet_h as usize);
                let (cmp_rgba, cw, ch) = compose_side_by_side(&bl, blw, blh, &cr, crw, crh);
                let cmp_png = render_wgpu::encode_png(cw, ch, &cmp_rgba).expect("encode compare");
                std::fs::write(a.out_dir.join(format!("{id}__compare.png")), cmp_png)
                    .expect("write compare PNG");
                compared = true;
            }
        }
        println!(
            "proof {id} -> {} ({sheet_w}x{sheet_h}{})",
            out_path.display(),
            if compared { ", +compare" } else { "" }
        );
    }
}
