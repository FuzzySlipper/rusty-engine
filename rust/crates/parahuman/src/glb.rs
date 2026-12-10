//! A fitted body as a skinned glTF 2.0 binary: the form the Engine admits
//! animated meshes in.

use serde_json::{json, Value};

use crate::bone_map::QuantizedSkinning;
use crate::morph::BodyMeshData;
use crate::rest::FittedRig;

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;
const FLOAT: u32 = 5126;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;
const NEAREST: u32 = 9728;
const LINEAR: u32 = 9729;
const CLAMP_TO_EDGE: u32 = 33071;

/// The body's surface: a PNG drawn on its canonical UVs, or one colour.
pub enum BodySurface<'a> {
    Texture { png: &'a [u8], nearest: bool },
    Color([f32; 4]),
}

/// Writes `body`, skinned by `skinning` to `rig`, as GLB bytes: the joints
/// as nodes under their parents with the root at the scene's top, then one
/// `body` node holding the skinned mesh. The same inputs write the same
/// bytes.
pub fn write_body_glb(
    body: &BodyMeshData,
    skinning: &QuantizedSkinning,
    rig: &FittedRig,
    surface: BodySurface<'_>,
) -> Vec<u8> {
    let mut bin = Binary::default();
    let vertices = body.positions.len() / 3;

    let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for p in body.positions.as_chunks::<3>().0 {
        for a in 0..3 {
            min[a] = min[a].min(p[a]);
            max[a] = max[a].max(p[a]);
        }
    }
    let position = bin.accessor(
        f32_bytes(&body.positions),
        ARRAY_BUFFER,
        FLOAT,
        vertices,
        "VEC3",
        Some((min.to_vec(), max.to_vec())),
    );
    let normal = bin.accessor(
        f32_bytes(&body.normals),
        ARRAY_BUFFER,
        FLOAT,
        vertices,
        "VEC3",
        None,
    );
    let uv = bin.accessor(
        f32_bytes(&body.uvs),
        ARRAY_BUFFER,
        FLOAT,
        vertices,
        "VEC2",
        None,
    );
    let joints: Vec<u8> = skinning
        .joints_4
        .iter()
        .flatten()
        .flat_map(|j| j.to_le_bytes())
        .collect();
    let joints = bin.accessor(joints, ARRAY_BUFFER, UNSIGNED_SHORT, vertices, "VEC4", None);
    let weights: Vec<f32> = skinning.weights_4.iter().flatten().copied().collect();
    let weights = bin.accessor(
        f32_bytes(&weights),
        ARRAY_BUFFER,
        FLOAT,
        vertices,
        "VEC4",
        None,
    );
    let indices = if vertices <= usize::from(u16::MAX) {
        let bytes = body
            .indices
            .iter()
            .flat_map(|&i| (i as u16).to_le_bytes())
            .collect();
        bin.accessor(
            bytes,
            ELEMENT_ARRAY_BUFFER,
            UNSIGNED_SHORT,
            body.indices.len(),
            "SCALAR",
            None,
        )
    } else {
        let bytes = body.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        bin.accessor(
            bytes,
            ELEMENT_ARRAY_BUFFER,
            UNSIGNED_INT,
            body.indices.len(),
            "SCALAR",
            None,
        )
    };
    let inverse_binds: Vec<f32> = rig.inverse_binds.iter().flatten().copied().collect();
    let inverse_binds = bin.accessor(
        f32_bytes(&inverse_binds),
        0,
        FLOAT,
        rig.inverse_binds.len(),
        "MAT4",
        None,
    );

    let joint_count = rig.joint_ids.len();
    let mut nodes: Vec<Value> = (0..joint_count)
        .map(|j| {
            let children: Vec<usize> = (0..joint_count)
                .filter(|&c| rig.joint_parents[c] == Some(j as u16))
                .collect();
            let mut node = json!({
                "name": rig.joint_ids[j],
                "translation": rig.local_translations[j],
                "rotation": rig.local_rotations[j],
            });
            if !children.is_empty() {
                node["children"] = json!(children);
            }
            node
        })
        .collect();
    nodes.push(json!({ "name": "body", "mesh": 0, "skin": 0 }));
    let roots: Vec<usize> = (0..joint_count)
        .filter(|&j| rig.joint_parents[j].is_none())
        .chain([joint_count])
        .collect();

    let mut document = json!({
        "asset": { "version": "2.0", "generator": "rusty-engine parahuman" },
        "scene": 0,
        "scenes": [{ "nodes": roots }],
        "nodes": nodes,
        "skins": [{
            "joints": (0..joint_count).collect::<Vec<_>>(),
            "inverseBindMatrices": inverse_binds,
        }],
        "meshes": [{
            "name": "body",
            "primitives": [{
                "attributes": {
                    "POSITION": position,
                    "NORMAL": normal,
                    "TEXCOORD_0": uv,
                    "JOINTS_0": joints,
                    "WEIGHTS_0": weights,
                },
                "indices": indices,
                "material": 0,
            }],
        }],
    });
    let material = match surface {
        BodySurface::Texture { png, nearest } => {
            let image = bin.view(png.to_vec(), 0);
            let filter = if nearest { NEAREST } else { LINEAR };
            document["images"] = json!([{ "bufferView": image, "mimeType": "image/png" }]);
            document["samplers"] = json!([{
                "magFilter": filter,
                "minFilter": filter,
                "wrapS": CLAMP_TO_EDGE,
                "wrapT": CLAMP_TO_EDGE,
            }]);
            document["textures"] = json!([{ "sampler": 0, "source": 0 }]);
            json!({
                "name": "skin",
                "pbrMetallicRoughness": {
                    "baseColorTexture": { "index": 0 },
                    "metallicFactor": 0.0,
                    "roughnessFactor": 0.8,
                },
            })
        }
        BodySurface::Color(color) => json!({
            "name": "skin",
            "pbrMetallicRoughness": {
                "baseColorFactor": color,
                "metallicFactor": 0.0,
                "roughnessFactor": 0.8,
            },
        }),
    };
    document["materials"] = json!([material]);
    document["accessors"] = Value::Array(bin.accessors);
    document["bufferViews"] = Value::Array(bin.views);
    document["buffers"] = json!([{ "byteLength": bin.bytes.len() }]);

    let mut text = serde_json::to_vec(&document).expect("a glTF document serializes");
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let total = 12 + 8 + text.len() + 8 + bin.bytes.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin.bytes);
    out
}

#[derive(Default)]
struct Binary {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Binary {
    /// Appends a 4-byte aligned buffer view; `target` 0 leaves it untargeted.
    fn view(&mut self, data: Vec<u8>, target: u32) -> usize {
        let offset = self.bytes.len();
        let length = data.len();
        self.bytes.extend_from_slice(&data);
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
        let mut view = json!({ "buffer": 0, "byteOffset": offset, "byteLength": length });
        if target != 0 {
            view["target"] = json!(target);
        }
        self.views.push(view);
        self.views.len() - 1
    }

    fn accessor(
        &mut self,
        data: Vec<u8>,
        target: u32,
        component_type: u32,
        count: usize,
        kind: &str,
        bounds: Option<(Vec<f32>, Vec<f32>)>,
    ) -> usize {
        let view = self.view(data, target);
        let mut accessor = json!({
            "bufferView": view,
            "componentType": component_type,
            "count": count,
            "type": kind,
        });
        if let Some((min, max)) = bounds {
            accessor["min"] = json!(min);
            accessor["max"] = json!(max);
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }
}

fn f32_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
