//! Bodies of the synthetic bundle (`parahuman::synthetic`).

use parahuman::synthetic::{bundle_files, t_pose};
use parahuman::{
    fit_rest, write_body_glb, AssembleOptions, BodySurface, CharacterRecipe, Lod, NpcArchetype,
    ParahumanBundle, Side, EXPRESSION_NAMES,
};

fn load() -> ParahumanBundle {
    let files = bundle_files();
    ParahumanBundle::load(|path| files.get(path).cloned()).unwrap()
}

fn options() -> AssembleOptions {
    AssembleOptions {
        lod: Lod::Medium,
        build_expressions: false,
        compose_skin_size: None,
    }
}

#[test]
fn a_bundle_loads_through_its_reader_and_names_a_missing_file() {
    let bundle = load();
    assert_eq!(bundle.bone_map.joints.len(), 22);
    let mut files = bundle_files();
    files.remove("packs/skeleton.aspack");
    let error = ParahumanBundle::load(|path| files.get(path).cloned())
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("packs/skeleton.aspack"),
        "{error}"
    );
}

#[test]
fn joints_follow_the_body_to_its_recipe_height() {
    let bundle = load();
    let mut recipe = CharacterRecipe::default();
    recipe
        .params
        .insert("body.height".to_owned(), serde_json::json!(1.9));
    let body = bundle.assemble(&recipe, options()).unwrap();
    let joints = &body.skinning.joint_rest_positions;
    // The figure spans the toes (y 0.02) to the head (1.55); grounded and
    // scaled to 1.9 m, the head joint is at the top.
    let head = joints[5];
    assert!((head[1] - 1.9).abs() < 1e-3, "{head:?}");
    assert!(joints[17][1].abs() < 1e-3, "{:?}", joints[17]);
}

#[test]
fn a_fitted_body_rests_its_bones_along_the_target_rig() {
    let bundle = load();
    let mut body = bundle
        .assemble(&CharacterRecipe::default(), options())
        .unwrap();
    let before = body.skinning.joint_rest_positions.clone();
    let rig = fit_rest(&mut body.body, &body.skinning, &t_pose()).unwrap();
    let [arm, forearm, hand] = [7, 8, 9].map(|j| rig.world_translations[j]);
    for (from, to) in [(arm, forearm), (forearm, hand)] {
        let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        assert!(
            d[0] > 0.0 && d[1].abs() < 1e-4 && d[2].abs() < 1e-4,
            "{d:?}"
        );
    }
    // Bone lengths are the body's own.
    let length = |a: [f32; 3], b: [f32; 3]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    assert!((length(arm, forearm) - length(before[7], before[8])).abs() < 1e-4);
    // The skin vertex on the hand moved with it.
    let v = &body.body.positions[9 * 3..9 * 3 + 3];
    assert!(
        (v[1] - hand[1]).abs() < 1e-3 && v[0] > hand[0] - 1e-3,
        "{v:?}"
    );
    // Each inverse bind undoes its joint's bind.
    for (j, m) in rig.inverse_binds.iter().enumerate() {
        let p = rig.world_translations[j];
        let back = [
            m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
            m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
            m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
        ];
        assert!(back.iter().all(|c| c.abs() < 1e-4), "{j}: {back:?}");
    }
}

#[test]
fn a_target_without_a_body_joint_is_refused_by_name() {
    let bundle = load();
    let mut body = bundle
        .assemble(&CharacterRecipe::default(), options())
        .unwrap();
    let mut target = t_pose();
    target.retain(|joint| joint.name != "mixamorig:LeftHand");
    let error = fit_rest(&mut body.body, &body.skinning, &target).unwrap_err();
    assert!(error.to_string().contains("mixamorig:LeftHand"), "{error}");
}

#[test]
fn a_seeded_body_writes_the_same_glb_bytes_every_time() {
    let bundle = load();
    let write = || {
        let recipe = bundle.generate_npc(42, NpcArchetype::Guard, None);
        let mut body = bundle.assemble(&recipe, options()).unwrap();
        let rig = fit_rest(&mut body.body, &body.skinning, &t_pose()).unwrap();
        rig.repose_worn(&mut body.wardrobe);
        write_body_glb(
            &body.body,
            &body.skinning,
            &rig,
            BodySurface::Color([0.8, 0.6, 0.5, 1.0]),
            &body.wardrobe,
            &bundle.wardrobe_pieces,
            true,
            None,
        )
    };
    let glb = write();
    assert_eq!(glb, write());
    assert_eq!(&glb[0..4], b"glTF");
    assert_eq!(
        u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize,
        glb.len()
    );
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let document: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    assert_eq!(document["skins"][0]["joints"].as_array().unwrap().len(), 22);
    assert_eq!(document["nodes"][0]["name"], "mixamorig:Hips");
}

fn wearing(pieces: &[(&str, &str)]) -> CharacterRecipe {
    CharacterRecipe {
        wardrobe: pieces
            .iter()
            .map(|(slot, id)| ((*slot).to_owned(), (*id).to_owned()))
            .collect(),
        ..Default::default()
    }
}

fn joint(bundle: &ParahumanBundle, name: &str) -> u16 {
    let body = bundle
        .assemble(&CharacterRecipe::default(), options())
        .unwrap();
    body.skinning
        .joint_ids
        .iter()
        .position(|id| id == &format!("mixamorig:{name}"))
        .unwrap() as u16
}

#[test]
fn boots_stand_on_the_ground_ride_foot_and_shin_and_hide_the_skin_under_them() {
    let bundle = load();
    let bare = bundle
        .assemble(&CharacterRecipe::default(), options())
        .unwrap();
    let shod = bundle
        .assemble(&wearing(&[("boots", "box")]), options())
        .unwrap();
    let parts = &shod.wardrobe.parts;
    assert_eq!(parts.len(), 2);
    let (foot, shin) = (joint(&bundle, "LeftFoot"), joint(&bundle, "LeftLeg"));
    for part in parts {
        let ys = part.positions.chunks(3).map(|p| p[1]);
        let low = ys.clone().fold(f32::INFINITY, f32::min);
        assert!((low - 0.0005).abs() < 1e-4, "sole at {low}");
        let xs = part.positions.chunks(3).map(|p| p[0]);
        let centre = xs.clone().sum::<f32>() / xs.count() as f32;
        assert_eq!(centre > 0.0, part.side == Some(Side::Left), "{centre}");
    }
    let left = parts.iter().find(|p| p.side == Some(Side::Left)).unwrap();
    for (v, p) in left.positions.chunks(3).enumerate() {
        let [j0, j1, ..] = left.joints_4[v];
        assert_eq!((j0, j1), (foot, shin));
        let weights = left.weights_4[v];
        assert!((weights[0] + weights[1] - 1.0).abs() < 1e-6);
        if p[1] < 0.05 {
            assert_eq!(weights[0], 1.0, "a sole vertex rides the foot");
        }
    }
    let cut = shod.wardrobe.skin_cut_y.unwrap();
    assert!(cut > 0.2 && cut < 0.4, "{cut}");
    assert!(shod.body.indices.len() < bare.body.indices.len());
}

#[test]
fn a_helmet_leaves_hair_off_and_rides_the_head() {
    let bundle = load();
    let body = bundle
        .assemble(&wearing(&[("helmet", "box"), ("hair", "box")]), options())
        .unwrap();
    let parts = &body.wardrobe.parts;
    assert_eq!(parts.len(), 1);
    assert_eq!(bundle.wardrobe_pieces[parts[0].piece].slot, "helmet");
    let head = joint(&bundle, "Head");
    assert!(parts[0].joints_4.iter().all(|j| j[0] == head));
    assert_eq!(body.wardrobe.skin_cut_y, None);
}

#[test]
fn worn_pieces_write_their_own_primitives_and_materials() {
    let bundle = load();
    let mut body = bundle
        .assemble(&wearing(&[("boots", "box"), ("hair", "box")]), options())
        .unwrap();
    let rig = fit_rest(&mut body.body, &body.skinning, &t_pose()).unwrap();
    rig.repose_worn(&mut body.wardrobe);
    let document = |piece_textures| {
        let glb = write_body_glb(
            &body.body,
            &body.skinning,
            &rig,
            BodySurface::Color([0.8, 0.6, 0.5, 1.0]),
            &body.wardrobe,
            &bundle.wardrobe_pieces,
            piece_textures,
            None,
        );
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        serde_json::from_slice::<serde_json::Value>(&glb[20..20 + json_len]).unwrap()
    };
    let textured = document(true);
    let materials = |mesh: usize| -> Vec<u64> {
        textured["meshes"][mesh]["primitives"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["material"].as_u64().unwrap())
            .collect()
    };
    assert_eq!(materials(0), [0]);
    assert_eq!(materials(1), [1, 1, 2]);
    assert_eq!(textured["nodes"][23]["skin"], 0);
    assert_eq!(textured["materials"][1]["name"], "boots/box");
    assert_eq!(textured["images"].as_array().unwrap().len(), 2);
    let plain = document(false);
    assert!(plain.get("images").is_none());
    assert!(plain["materials"][1]["pbrMetallicRoughness"]
        .get("baseColorTexture")
        .is_none());
}

#[test]
fn a_face_turns_its_expressions_with_the_body_and_writes_them_as_named_targets() {
    let bundle = load();
    let mut body = bundle
        .assemble(
            &CharacterRecipe::default(),
            AssembleOptions {
                build_expressions: true,
                ..options()
            },
        )
        .unwrap();
    let expressions = body.expressions.take().unwrap();
    let own_rest = body.body.positions.clone();
    let rig = fit_rest(&mut body.body, &body.skinning, &t_pose()).unwrap();
    let face = rig.fit_face(expressions.clone(), &body.skinning).unwrap();
    let moved: usize = face
        .targets
        .iter()
        .map(|t| t.deltas.chunks(3).filter(|d| d != &[0.0; 3]).count())
        .sum();
    assert!(moved > 0, "the synthetic face moves");
    // Re-posing is linear in the position for fixed skinning, so a delta
    // fitted on its own lands where the re-posed moved vertex does.
    for (own, fitted) in expressions.targets.iter().zip(&face.targets) {
        let mut lifted: Vec<f32> = own_rest
            .iter()
            .zip(&own.deltas)
            .map(|(p, d)| p + d)
            .collect();
        let mut normals = body.body.normals.clone();
        rig.repose(
            &mut lifted,
            &mut normals,
            &body.skinning.joints_4,
            &body.skinning.weights_4,
        );
        for (v, delta) in fitted.deltas.chunks(3).enumerate() {
            for a in 0..3 {
                let expected = lifted[v * 3 + a] - body.body.positions[v * 3 + a];
                assert!(
                    (expected - delta[a]).abs() < 1e-4,
                    "{} vertex {v}: {expected} vs {}",
                    fitted.name,
                    delta[a]
                );
            }
        }
    }
    // The mouth interior is a closed surface facing out.
    let mouth = &face.mouth;
    let p = |i: u32| -> [f32; 3] {
        let i = i as usize * 3;
        [
            mouth.positions[i],
            mouth.positions[i + 1],
            mouth.positions[i + 2],
        ]
    };
    let count = mouth.positions.len() as f32 / 3.0;
    let centre: [f32; 3] =
        std::array::from_fn(|a| mouth.positions.iter().skip(a).step_by(3).sum::<f32>() / count);
    for triangle in mouth.indices.chunks(3) {
        let [a, b, c] = [p(triangle[0]), p(triangle[1]), p(triangle[2])];
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let out = [a[0] - centre[0], a[1] - centre[1], a[2] - centre[2]];
        let facing = n[0] * out[0] + n[1] * out[1] + n[2] * out[2];
        assert!(facing > 0.0, "{triangle:?} faces in");
    }

    let glb = write_body_glb(
        &body.body,
        &body.skinning,
        &rig,
        BodySurface::Color([0.8, 0.6, 0.5, 1.0]),
        &body.wardrobe,
        &bundle.wardrobe_pieces,
        false,
        Some(&face),
    );
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let document: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let body_mesh = &document["meshes"][0];
    assert_eq!(
        body_mesh["extras"]["targetNames"],
        serde_json::json!(EXPRESSION_NAMES)
    );
    assert_eq!(
        body_mesh["primitives"][0]["targets"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    let worn = document["meshes"][1]["primitives"].as_array().unwrap();
    let mouth_material = worn.last().unwrap()["material"].as_u64().unwrap() as usize;
    assert_eq!(document["materials"][mouth_material]["name"], "mouth");
}
