//! A tiny synthetic `parahuman-data/1` bundle built in code, for tests here
//! and in the crates that admit its bodies: a 22-joint stick figure in an
//! A-pose with one skin vertex per joint. No character data is committed.

use std::collections::BTreeMap;
use std::io::Write;

use serde_json::json;

use crate::TargetJoint;

/// Mixamo-22 joints: name, parent, and A-pose position (metres, +Y up,
/// facing +Z). The arms hang 45 degrees below horizontal.
pub const JOINTS: [(&str, Option<usize>, [f32; 3]); 22] = [
    ("Hips", None, [0.0, 0.95, 0.0]),
    ("Spine", Some(0), [0.0, 1.05, 0.0]),
    ("Spine1", Some(1), [0.0, 1.15, 0.0]),
    ("Spine2", Some(2), [0.0, 1.30, 0.0]),
    ("Neck", Some(3), [0.0, 1.45, 0.0]),
    ("Head", Some(4), [0.0, 1.55, 0.0]),
    ("LeftShoulder", Some(3), [0.05, 1.40, 0.0]),
    ("LeftArm", Some(6), [0.18, 1.40, 0.0]),
    ("LeftForeArm", Some(7), [0.38, 1.20, 0.0]),
    ("LeftHand", Some(8), [0.56, 1.02, 0.0]),
    ("RightShoulder", Some(3), [-0.05, 1.40, 0.0]),
    ("RightArm", Some(10), [-0.18, 1.40, 0.0]),
    ("RightForeArm", Some(11), [-0.38, 1.20, 0.0]),
    ("RightHand", Some(12), [-0.56, 1.02, 0.0]),
    ("LeftUpLeg", Some(0), [0.09, 0.92, 0.0]),
    ("LeftLeg", Some(14), [0.10, 0.50, 0.0]),
    ("LeftFoot", Some(15), [0.10, 0.08, 0.0]),
    ("LeftToeBase", Some(16), [0.10, 0.02, 0.12]),
    ("RightUpLeg", Some(0), [-0.09, 0.92, 0.0]),
    ("RightLeg", Some(18), [-0.10, 0.50, 0.0]),
    ("RightFoot", Some(19), [-0.10, 0.08, 0.0]),
    ("RightToeBase", Some(20), [-0.10, 0.02, 0.12]),
];

pub fn mixamo(name: &str) -> String {
    format!("mixamorig:{name}")
}

/// One `.aspack` v1 container: chunks are concatenated, zlib-compressed.
fn aspack(meta: serde_json::Value, chunks: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut raw = Vec::new();
    let mut refs = serde_json::Map::new();
    for (name, bytes) in chunks {
        refs.insert(
            (*name).to_owned(),
            json!({ "offset": raw.len(), "length": bytes.len() }),
        );
        raw.extend_from_slice(bytes);
    }
    let header = serde_json::to_vec(&json!({
        "schema": "aspack/1",
        "rawBytes": raw.len(),
        "chunks": refs,
        "meta": meta,
    }))
    .unwrap();
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&raw).unwrap();
    let payload = encoder.finish().unwrap();
    let mut out = b"ASPK".to_vec();
    out.extend_from_slice(&[1, 0, 0, 0]);
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(&payload);
    out
}

fn f32s(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_le_bytes).collect()
}

fn u16s(values: impl IntoIterator<Item = u16>) -> Vec<u8> {
    values.into_iter().flat_map(u16::to_le_bytes).collect()
}

pub fn bundle_files() -> BTreeMap<String, Vec<u8>> {
    let n = JOINTS.len();
    // Each skin vertex sits just in front of its joint; the triangles join
    // each joint to its parent and back a little.
    let base: Vec<f32> = JOINTS
        .iter()
        .flat_map(|(_, _, p)| [p[0], p[1], p[2] + 0.02])
        .collect();
    let mut tri = Vec::new();
    for (j, (_, parent, _)) in JOINTS.iter().enumerate() {
        if let Some(p) = parent {
            tri.extend([*p as u16, j as u16, ((j + 1) % n) as u16]);
        }
    }
    let base_bytes = f32s(base.iter().copied());
    let mesh = aspack(
        json!({
            "skinVerts": n,
            "renderVerts": n,
            "triangles": tri.len() / 3,
            "eyeL": { "center": [0.03, 1.6, 0.08], "radius": 0.012, "anchors": [5], "offset": [0.03, 0.05, 0.06] },
            "eyeR": { "center": [-0.03, 1.6, 0.08], "radius": 0.012, "anchors": [5], "offset": [-0.03, 0.05, 0.06] },
            "landmarks": {},
        }),
        &[
            ("base", base_bytes),
            ("uvMap", u16s(0..n as u16)),
            ("uv", f32s((0..n).flat_map(|i| [i as f32 / n as f32, 0.5]))),
            ("tri", u16s(tri.iter().copied())),
            ("skinTri", u16s(tri.iter().copied())),
            ("regions", vec![0u8; n]),
        ],
    );
    let bones: Vec<_> = JOINTS
        .iter()
        .enumerate()
        .map(|(j, (_, parent, p))| {
            json!({
                "name": format!("mpfb{j}"),
                "parent": parent.map_or(-1, |p| p as i32),
                "kind": "deform",
                "world": [1,0,0,0, 0,1,0,0, 0,0,1,0, p[0],p[1],p[2],1],
            })
        })
        .collect();
    let skeleton = aspack(
        json!({ "bones": bones, "k": 1 }),
        &[
            ("idx", (0..n as u8).collect()),
            ("w", u16s(std::iter::repeat_n(u16::MAX, n))),
            ("points", f32s(base.iter().copied())),
        ],
    );
    let empty_targets = aspack(
        json!({ "unit": 0.001, "targets": [] }),
        &[("idx", Vec::new()), ("d", Vec::new())],
    );
    let bone_map = json!({
        "schema": "parahuman-bone-map/1",
        "sourceProfile": "synthetic",
        "targetProfile": "mixamo-22",
        "maxWeightsPerVertex": 4,
        "joints": JOINTS.iter().enumerate().map(|(j, (name, parent, _))| json!({
            "index": j,
            "id": mixamo(name),
            "parent": parent.map(|p| mixamo(JOINTS[p].0)),
            "mpfb": [format!("mpfb{j}")],
        })).collect::<Vec<_>>(),
        "expressions": [],
        "eyeLookLimitsDeg": { "yawMin": -26.0, "yawMax": 26.0, "pitchMin": -16.0, "pitchMax": 16.0 },
    });
    let manifest = json!({
        "schema": "parahuman-data/1",
        "exportedAt": "2026-12-10T00:00:00Z",
        "boneMap": "bone-map.json",
        "packsDir": "packs",
        "totalBytes": 0,
        "fileCount": 0,
        "files": [],
    });
    BTreeMap::from([
        (
            "manifest.json".to_owned(),
            serde_json::to_vec(&manifest).unwrap(),
        ),
        (
            "bone-map.json".to_owned(),
            serde_json::to_vec(&bone_map).unwrap(),
        ),
        ("packs/mesh.aspack".to_owned(), mesh),
        ("packs/skeleton.aspack".to_owned(), skeleton),
        (
            "packs/targets-macro.aspack".to_owned(),
            empty_targets.clone(),
        ),
        ("packs/targets-detail.aspack".to_owned(), empty_targets),
    ])
}

/// A rig resting in a T-pose: the arms straight out along ±X, every joint
/// unrotated.
pub fn t_pose() -> Vec<TargetJoint> {
    JOINTS
        .iter()
        .map(|(name, _, p)| {
            let mut t = *p;
            let arm = |x: f32| x.signum() * (0.18 + (x.abs() - 0.18) * 1.4);
            if name.contains("ForeArm") || name.contains("Hand") {
                t = [arm(p[0]), 1.40, 0.0];
            }
            TargetJoint {
                name: mixamo(name),
                translation: t,
                rotation: [0.0, 0.0, 0.0, 1.0],
            }
        })
        .collect()
}
