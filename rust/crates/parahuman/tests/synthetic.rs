//! Bodies of the synthetic bundle (`parahuman::synthetic`).

use parahuman::synthetic::{bundle_files, t_pose};
use parahuman::{
    fit_rest, write_body_glb, AssembleOptions, BodySurface, CharacterRecipe, Lod, NpcArchetype,
    ParahumanBundle,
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
        write_body_glb(
            &body.body,
            &body.skinning,
            &rig,
            BodySurface::Color([0.8, 0.6, 0.5, 1.0]),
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
