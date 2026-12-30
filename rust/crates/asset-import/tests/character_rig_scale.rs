//! Game-character rigs admitted at their real size: many joints and hundreds
//! of clips in one GLB, and clip packs that carry only the skeleton and
//! their clips.

use asset_import::{check_glb, ImportCode, ParsedGlb};

/// A synthetic character GLB: a chain of `joints` skin joints, `clips`
/// clips each turning every joint over `keys` keys at 30 fps (and moving
/// the root), and, with `mesh`, one skinned triangle on the first joint.
pub fn character_glb(joints: usize, clips: usize, keys: usize, mesh: bool) -> Vec<u8> {
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut push = |bytes: &[u8], accessor: String, bin: &mut Vec<u8>| -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        views.push(format!(
            "{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{}}}",
            bin.len(),
            bytes.len()
        ));
        bin.extend_from_slice(bytes);
        accessors.push(accessor.replace("VIEW", &(views.len() - 1).to_string()));
        accessors.len() - 1
    };
    let floats = |values: &[f32]| {
        values
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>()
    };

    // Inverse binds: joint i sits at y = 0.1 i in the model.
    let mut binds = Vec::new();
    for joint in 0..joints {
        let y = -0.1 * joint as f32;
        binds.extend_from_slice(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, y, 0.0, 1.0,
        ]);
    }
    let binds = push(
        &floats(&binds),
        format!(
            "{{\"bufferView\":VIEW,\"componentType\":5126,\"count\":{joints},\"type\":\"MAT4\"}}"
        ),
        &mut bin,
    );
    let times: Vec<f32> = (0..keys).map(|key| key as f32 / 30.0).collect();
    let end = times.last().copied().unwrap_or(0.0);
    let times = push(
        &floats(&times),
        format!(
            "{{\"bufferView\":VIEW,\"componentType\":5126,\"count\":{keys},\"type\":\"SCALAR\",\"min\":[0],\"max\":[{end}]}}"
        ),
        &mut bin,
    );
    let mut animations = Vec::new();
    for clip in 0..clips {
        let mut samplers = Vec::new();
        let mut channels = Vec::new();
        let angle = 0.01 * (clip % 50) as f32;
        let rotations: Vec<f32> = (0..keys)
            .flat_map(|key| {
                let half = angle * key as f32 / keys as f32 / 2.0;
                [0.0, half.sin(), 0.0, half.cos()]
            })
            .collect();
        let rotations = push(
            &floats(&rotations),
            format!(
                "{{\"bufferView\":VIEW,\"componentType\":5126,\"count\":{keys},\"type\":\"VEC4\"}}"
            ),
            &mut bin,
        );
        for joint in 0..joints {
            samplers.push(format!("{{\"input\":{times},\"output\":{rotations}}}"));
            channels.push(format!(
                "{{\"sampler\":{},\"target\":{{\"node\":{joint},\"path\":\"rotation\"}}}}",
                samplers.len() - 1
            ));
        }
        let moves: Vec<f32> = (0..keys)
            .flat_map(|key| [0.0, 0.0, 0.01 * key as f32])
            .collect();
        let moves = push(
            &floats(&moves),
            format!(
                "{{\"bufferView\":VIEW,\"componentType\":5126,\"count\":{keys},\"type\":\"VEC3\"}}"
            ),
            &mut bin,
        );
        samplers.push(format!("{{\"input\":{times},\"output\":{moves}}}"));
        channels.push(format!(
            "{{\"sampler\":{},\"target\":{{\"node\":0,\"path\":\"translation\"}}}}",
            samplers.len() - 1
        ));
        animations.push(format!(
            "{{\"name\":\"clip_{clip:03}\",\"samplers\":[{}],\"channels\":[{}]}}",
            samplers.join(","),
            channels.join(",")
        ));
    }
    let mut nodes: Vec<String> = (0..joints)
        .map(|joint| {
            let children = if joint + 1 < joints {
                format!(",\"children\":[{}]", joint + 1)
            } else {
                String::new()
            };
            let lift = if joint == 0 { 0.0 } else { 0.1 };
            format!("{{\"name\":\"joint_{joint:02}\",\"translation\":[0,{lift},0]{children}}}")
        })
        .collect();
    let mut scene_nodes = vec!["0".to_owned()];
    let mut meshes = String::new();
    if mesh {
        let positions = push(
            &floats(&[0.0, 0.0, 0.0, 0.1, 0.0, 0.0, 0.0, 0.1, 0.0]),
            "{\"bufferView\":VIEW,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\",\"min\":[0,0,0],\"max\":[0.1,0.1,0]}".to_owned(),
            &mut bin,
        );
        let joints_attr = push(
            &[0u8; 12],
            "{\"bufferView\":VIEW,\"componentType\":5121,\"count\":3,\"type\":\"VEC4\"}".to_owned(),
            &mut bin,
        );
        let weights = push(
            &floats(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
            "{\"bufferView\":VIEW,\"componentType\":5126,\"count\":3,\"type\":\"VEC4\"}".to_owned(),
            &mut bin,
        );
        let indices = push(
            &[0u16, 1, 2]
                .iter()
                .flat_map(|i| i.to_le_bytes())
                .collect::<Vec<u8>>(),
            "{\"bufferView\":VIEW,\"componentType\":5123,\"count\":3,\"type\":\"SCALAR\"}"
                .to_owned(),
            &mut bin,
        );
        meshes = format!(
            ",\"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":{positions},\"JOINTS_0\":{joints_attr},\"WEIGHTS_0\":{weights}}},\"indices\":{indices}}}]}}]"
        );
        nodes.push("{\"name\":\"body\",\"mesh\":0,\"skin\":0}".to_owned());
        scene_nodes.push(joints.to_string());
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let joint_list = (0..joints)
        .map(|j| j.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[{}]}}],\"nodes\":[{}],\"skins\":[{{\"joints\":[{joint_list}],\"inverseBindMatrices\":{binds}}}]{meshes},\"animations\":[{}],\"accessors\":[{}],\"bufferViews\":[{}],\"buffers\":[{{\"byteLength\":{}}}]}}",
        scene_nodes.join(","),
        nodes.join(","),
        animations.join(","),
        accessors.join(","),
        views.join(","),
        bin.len()
    );
    let mut json = json.into_bytes();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut glb = Vec::with_capacity(28 + json.len() + bin.len());
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    glb
}

fn admit(bytes: &[u8]) -> asset_import::GlbImport {
    check_glb(&ParsedGlb::parse(bytes).expect("a GLB"))
}

#[test]
fn a_game_character_with_hundreds_of_clips_is_one_glb() {
    // The Dark Messiah orc: 54 joints, 334 sequences, about 2 s each.
    let source = character_glb(54, 334, 60, true);
    let started = std::time::Instant::now();
    let outcome = admit(&source);
    let took = started.elapsed();
    let imported = outcome
        .mesh
        .unwrap_or_else(|| panic!("the orc is admitted: {:?}", outcome.diagnostics));
    assert_eq!(imported.clips.len(), 334);
    assert_eq!(imported.rig.as_ref().unwrap().joints.len(), 54);
    eprintln!("orc: {} bytes, admitted in {took:?}", source.len());
}

#[test]
fn a_clip_pack_carries_only_its_skeleton_and_clips() {
    let pack = character_glb(54, 120, 60, false);
    let outcome = admit(&pack);
    let imported = outcome
        .mesh
        .unwrap_or_else(|| panic!("a skin-only pack is admitted: {:?}", outcome.diagnostics));
    assert_eq!(imported.clips.len(), 120);
    let primary = admit(&character_glb(54, 4, 30, true))
        .mesh
        .expect("the primary is admitted");
    assert!(
        primary
            .rig
            .as_ref()
            .unwrap()
            .is_clip_compatible_with(imported.rig.as_ref().expect("the pack's rig")),
        "the pack shares the primary's rig"
    );
}

/// A clip pack without the mesh its weights move, as a skeleton exported
/// with its clips is, keeps its weight channels: they play on the targets of
/// the mesh it joins. A mesh that has no targets for them is refused.
#[test]
fn a_clip_packs_weight_channel_needs_no_mesh_of_its_own() {
    let weighed = |mesh| {
        admit(&with_json(&character_glb(54, 1, 30, mesh), |json| {
            // The first joint's channel weighs one target, by the key times.
            let mut json: serde_json::Value = serde_json::from_str(json).unwrap();
            let clip = &mut json["animations"][0];
            clip["samplers"][0]["output"] = clip["samplers"][0]["input"].clone();
            clip["channels"][0]["target"]["path"] = "weights".into();
            json.to_string()
        }))
    };
    let pack = weighed(false);
    assert!(pack.diagnostics.is_empty(), "{:?}", pack.diagnostics);
    assert_eq!(pack.mesh.expect("the pack is admitted").clips.len(), 1);
    assert!(weighed(true).mesh.is_none());
}

/// A running product's clip pack is decoded once and named by the identity
/// it was opened with: a document only validation refuses is admitted, and
/// the pack is not hashed for its name.
#[test]
fn a_trusted_clip_pack_is_neither_validated_nor_hashed_again() {
    // An unused sampler naming no filter glTF has: decodable, not valid.
    let pack = with_json(&character_glb(54, 3, 30, false), |json| {
        json.replacen('{', "{\"samplers\":[{\"magFilter\":1}],", 1)
    });
    assert!(
        asset_import::ParsedGlb::parse(&pack).is_err(),
        "a tool validates"
    );
    let identity = "ab".repeat(32);
    let parsed = asset_import::ParsedGlb::decode(&pack).expect("the pack decodes");
    let outcome = asset_import::import_trusted_glb(&parsed, &identity);
    let imported = outcome
        .mesh
        .unwrap_or_else(|| panic!("a trusted pack is admitted: {:?}", outcome.diagnostics));
    assert_eq!(imported.clips.len(), 3);
    assert!(imported.asset.contains(&identity));
    assert!(imported
        .identity
        .as_deref()
        .is_some_and(|hash| hash.contains(&identity)));
}

/// A running product's clip pack with a clip and a joint without names is
/// admitted with one warning for each: the clip, which nothing could play by
/// name, is left out, and so is the joint from the rig. A tool refuses it.
#[test]
fn a_trusted_clip_pack_warns_of_unnamed_clips_and_joints_and_is_admitted() {
    let pack = with_json(&character_glb(54, 3, 30, false), |json| {
        json.replacen("\"name\":\"clip_000\",", "", 1)
            .replacen("\"name\":\"joint_53\",", "", 1)
    });
    let checked = admit(&pack);
    assert!(checked.mesh.is_none(), "a tool refuses the unnamed clip");

    let parsed = asset_import::ParsedGlb::decode(&pack).expect("the pack decodes");
    let outcome = asset_import::import_trusted_glb(&parsed, &"ab".repeat(32));
    let imported = outcome
        .mesh
        .unwrap_or_else(|| panic!("a trusted pack is admitted: {:?}", outcome.diagnostics));
    let clips = imported
        .clips
        .iter()
        .map(|clip| clip.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(clips, ["clip_001", "clip_002"]);
    let rig = imported.rig.expect("the named joints are its rig");
    assert_eq!(rig.joints.len(), 53);
    assert!(!rig.joints.iter().any(|joint| joint.id == "joint_53"));
    let warnings = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.is_error(),
                diagnostic.code,
                diagnostic.locus.as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        warnings,
        [
            (
                false,
                ImportCode::InvalidAnimation,
                "source.animations[0].name"
            ),
            (false, ImportCode::InvalidAnimation, "source.skins"),
        ]
    );
}

/// `glb` with its JSON chunk rewritten by `edit`.
fn with_json(glb: &[u8], edit: impl FnOnce(&str) -> String) -> Vec<u8> {
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json = std::str::from_utf8(&glb[20..20 + json_len]).unwrap();
    let mut json = edit(json.trim_end()).into_bytes();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let bin = &glb[20 + json_len..];
    let mut out = Vec::with_capacity(20 + json.len() + bin.len());
    out.extend_from_slice(&glb[..8]);
    out.extend_from_slice(&((20 + json.len() + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(bin);
    out
}
