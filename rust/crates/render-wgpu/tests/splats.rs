//! Gaussian splats (#10805) and cards (#11002): splat GLBs admitted by
//! `asset-import` as the runtime admits them and drawn as Gaussians or
//! textured cards, blended in display space, sorted back to front on the GPU
//! and tested against the opaque world. The GLBs are written here
//! (`support::splat_glb`); no character bytes.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use support::splat_glb::{
    cards_glb, glb, parts, splat_glb, splat_glb_with_base, splat_glb_with_core,
    splat_glb_with_unlit_base, with_color_sets, Card, ColorSet, Core, Gaussian,
};
use support::*;

/// Admit a splat GLB and hold its runtime resource.
fn admit(harness: &mut Harness, bytes: Vec<u8>) -> AnimatedMeshAsset {
    let imported = open_glb(&bytes);
    let hash = imported.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    imported
}

fn splat_instance(handle: u64, asset: &AnimatedMeshAsset, translation: [f32; 3]) -> RenderDiff {
    RenderDiff::CreateAnimatedMeshInstance {
        handle: RenderHandle::new(handle),
        parent: None,
        instance: AnimatedMeshInstanceDescriptor {
            splat: Default::default(),
            splat_groups: Vec::new(),
            splat_color_set: 0,
            instance_parameter: [0.0; 4],
            inspection: AnimatedMeshInspection::default(),
            asset: asset.asset.clone(),
            transform: Transform {
                translation,
                ..Transform::IDENTITY
            },
            visible: true,
            material_overrides: Vec::new(),
            metadata: RenderMetadata {
                source_entity: Some(handle),
                ..RenderMetadata::default()
            },
            layer: RenderLayer::Scene,
            shadow_casting: Default::default(),
        },
    }
}

/// Splats of `gaussians` as instance `handle` at `translation`.
fn splats(
    harness: &mut Harness,
    handle: u64,
    gaussians: &[Gaussian],
    translation: [f32; 3],
) -> Vec<RenderDiff> {
    let asset = admit(harness, splat_glb(gaussians, [0.0; 3]));
    vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(handle, &asset, translation),
    ]
}

/// The camera at the origin looking down −z.
fn front() -> render_host_contracts::RendererCompositionCamera {
    camera([0.0, 0.0, 0.0], 0.0, 0.0)
}

const CENTRE: (u32, u32) = (WIDTH / 2, HEIGHT / 2);

fn at(rgba: &[u8], (x, y): (u32, u32)) -> [i32; 3] {
    let index = ((y * WIDTH + x) * 4) as usize;
    [rgba[index], rgba[index + 1], rgba[index + 2]].map(i32::from)
}

#[track_caller]
fn assert_near(actual: [i32; 3], expected: [i32; 3], tolerance: i32) {
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(a, e)| (a - e).abs() <= tolerance),
        "{actual:?} is not within {tolerance} of {expected:?}"
    );
}

/// An opaque Gaussian's centre draws its display colour exactly: the
/// layer holds the sRGB values it blended and the composite decodes them,
/// so the finish encodes the same values again.
#[test]
fn a_gaussian_draws_its_display_colour_at_its_centre() {
    let mut harness = Harness::new(RendererOptions::default());
    let (_, empty) = harness.render(&front());
    let ops = splats(
        &mut harness,
        1,
        &[Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 255])],
        [0.0, 0.0, -3.0],
    );
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    assert_near(at(&rgba, CENTRE), [200, 100, 50], 2);
    // Far outside the Gaussian the frame is as it was.
    assert_eq!(at(&rgba, (4, 4)), at(&empty, (4, 4)));
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!(readout.refused, None);
    assert_eq!(
        (readout.runs, readout.instances, readout.gaussians),
        (0, 0, 0)
    );
    harness.render(&front());
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!(
        (readout.runs, readout.instances, readout.gaussians),
        (1, 1, 1)
    );
}

/// A figure of splats needs nothing beside it to be drawn in the hands or in
/// the backdrop, whose depth reaches as far as the figure stands.
#[test]
fn a_figure_alone_in_the_hands_or_the_backdrop_is_drawn() {
    let red = [200, 40, 30];
    for (layer, near_crate) in [
        (RenderLayer::Viewmodel, false),
        (RenderLayer::Backdrop, false),
        (RenderLayer::Backdrop, true),
    ] {
        let mut harness = Harness::new(RendererOptions::default());
        harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetBackdrop {
            camera: None,
            backdrop: Some(BackdropDescriptor {
                anchor: [0.0; 3],
                origin: [0.0; 3],
                scale: 1000.0,
            }),
        })]);
        let round = Gaussian::round([0.0; 3], 0.1, [red[0], red[1], red[2], 255]);
        let mut ops = splats(&mut harness, 1, &[round], [0.0, 0.0, -4.0]);
        if let Some(RenderDiff::CreateAnimatedMeshInstance { instance, .. }) = ops.last_mut() {
            instance.layer = layer;
        }
        if near_crate {
            ops.push(RenderDiff::DefineMaterial {
                material: material("material/rock", [0.5, 0.5, 0.5, 1.0], None),
            });
            let aside = box_mesh([-0.5, -0.1, -1.1], [-0.3, 0.1, -1.0], |_| 0);
            ops.push(static_mesh("mesh/crate", aside, "material/rock"));
            let mut beside = instance(2, None, "mesh/crate", Transform::IDENTITY);
            if let RenderDiff::CreateStaticMeshInstance { instance, .. } = &mut beside {
                instance.layer = layer;
            }
            ops.push(beside);
        }
        harness.apply(ops);
        let (_, frame) = harness.render(&front());
        println!(
            "{layer:?}, near crate {near_crate}: {:?}",
            at(&frame, CENTRE)
        );
        assert_near(at(&frame, CENTRE), red.map(i32::from), 3);
    }
}

/// A half-transparent Gaussian over an opaque one mixes their display
/// colours, as the splats were trained to: blended in linear light the mix
/// of red and blue would encode to about 188 a channel, not 128.
#[test]
fn a_translucent_gaussian_blends_over_another_in_display_space() {
    let mut harness = Harness::new(RendererOptions::default());
    let mut ops = splats(
        &mut harness,
        1,
        &[Gaussian::round([0.0; 3], 0.3, [0, 0, 255, 255])],
        [0.0, 0.0, -4.0],
    );
    ops.extend(splats(
        &mut harness,
        2,
        &[Gaussian::round([0.0; 3], 0.3, [255, 0, 0, 128])],
        [0.0, 0.0, -3.0],
    ));
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    // Alpha 128/255 at the centre: red over blue.
    let alpha: f32 = 128.0 / 255.0;
    let expected = [
        (255.0 * alpha).round() as i32,
        0,
        (255.0 * (1.0 - alpha)).round() as i32,
    ];
    assert_near(at(&rgba, CENTRE), expected, 3);
}

/// Of two opaque Gaussians in one set the nearer covers the farther,
/// whichever the GLB wrote first: the sort orders them by depth.
#[test]
fn the_nearer_gaussian_covers_whichever_was_written_first() {
    let mut harness = Harness::new(RendererOptions::default());
    for (handle, first_near) in [(1, true), (2, false)] {
        harness.clear();
        let near = Gaussian::round([0.0, 0.0, 0.5], 0.2, [0, 255, 0, 255]);
        let far = Gaussian::round([0.0, 0.0, -0.5], 0.4, [255, 0, 255, 255]);
        let gaussians = if first_near { [near, far] } else { [far, near] };
        let ops = splats(&mut harness, handle, &gaussians, [0.0, 0.0, -4.0]);
        harness.apply(ops);
        let (_, rgba) = harness.render(&front());
        assert_near(at(&rgba, CENTRE), [0, 255, 0], 2);
    }
}

/// Two instances' Gaussians in one run interleave by depth: each instance
/// is a sheet of Gaussians, and the sheets cross, so each covers the other
/// on one side.
#[test]
fn instances_in_one_run_interleave_gaussian_by_gaussian() {
    let mut harness = Harness::new(RendererOptions::default());
    // A sheet tilted about y: its left nearer than its right, and one tilted
    // the other way.
    let sheet = |tilt: f32, color: [u8; 4]| -> Vec<Gaussian> {
        (-20..=20)
            .flat_map(|i| {
                (-6..=6).map(move |j| {
                    let x = i as f32 * 0.05;
                    Gaussian::round([x, j as f32 * 0.05, tilt * x], 0.04, color)
                })
            })
            .collect()
    };
    let mut ops = splats(
        &mut harness,
        1,
        &sheet(0.8, [255, 0, 0, 255]),
        [0.0, 0.0, -3.0],
    );
    ops.extend(splats(
        &mut harness,
        2,
        &sheet(-0.8, [0, 0, 255, 255]),
        [0.0, 0.0, -3.0],
    ));
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    // The readout is the last frame's.
    harness.render(&front());
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!((readout.runs, readout.instances), (1, 2), "one run of two");
    // The red sheet stands farther left of centre and nearer right of it;
    // the blue sheet the other way round.
    let (left, right) = ((CENTRE.0 - 40, CENTRE.1), (CENTRE.0 + 40, CENTRE.1));
    assert_near(at(&rgba, left), [0, 0, 255], 3);
    assert_near(at(&rgba, right), [255, 0, 0], 3);
}

/// The layer is tested against the world's opaque depth: a box between the
/// camera and the Gaussians hides them, and a wall behind them does not.
#[test]
fn opaque_geometry_hides_gaussians_behind_it_and_not_those_in_front() {
    let mut harness = Harness::new(RendererOptions::default());
    let unlit = |id: &str, color: [f32; 4]| RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            unlit: true,
            ..material(id, color, None)
        },
    };
    let mut ops = vec![
        unlit("material/occluder", [0.0, 1.0, 0.0, 1.0]),
        unlit("material/wall", [1.0, 1.0, 1.0, 1.0]),
        static_mesh(
            "mesh/occluder",
            box_mesh([-1.0, -0.6, -0.1], [0.0, 0.6, 0.1], |_| 0),
            "material/occluder",
        ),
        static_mesh(
            "mesh/wall",
            box_mesh([-4.0, -3.0, -0.1], [4.0, 3.0, 0.1], |_| 0),
            "material/wall",
        ),
        instance(
            10,
            None,
            "mesh/occluder",
            transform([0.0, 0.0, -2.0], 0.0, [1.0; 3]),
        ),
        instance(
            11,
            None,
            "mesh/wall",
            transform([0.0, 0.0, -6.0], 0.0, [1.0; 3]),
        ),
    ];
    // A dense row of opaque red Gaussians across the view at z = −4: dense
    // enough that nothing of the wall shows through it, which the composite
    // would blend in linear light (a soft edge's light shows brighter than
    // in display space).
    let row: Vec<Gaussian> = (-40..=40)
        .map(|i| Gaussian::round([i as f32 * 0.025, 0.0, 0.0], 0.1, [255, 0, 0, 255]))
        .collect();
    ops.extend(splats(&mut harness, 1, &row, [0.0, 0.0, -4.0]));
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    // Left of centre the box covers the row; right of it the row covers the
    // wall.
    assert_near(at(&rgba, (CENTRE.0 - 20, CENTRE.1)), [0, 255, 0], 2);
    assert_near(at(&rgba, (CENTRE.0 + 20, CENTRE.1)), [255, 0, 0], 2);
    assert_near(
        at(&rgba, (CENTRE.0 + 20, CENTRE.1 - 40)),
        [255, 255, 255],
        2,
    );
}

/// Admit a clip pack and hold it under its runtime identity.
fn admit_pack(harness: &mut Harness, bytes: Vec<u8>) -> AnimatedMeshAsset {
    let pack = open_glb(&bytes);
    let hash = pack.identity.clone().expect("identity");
    harness.resources.insert(
        &format!("clip-pack-resource/{}", hash.trim_start_matches("sha256:")),
        bytes,
    );
    pack
}

/// Where the front camera at (0, 1, 6) draws a point on the z = 0 plane.
fn on_plane(x: f32, y: f32) -> (u32, u32) {
    let focal = (HEIGHT as f32 / 2.0) / 30f32.to_radians().tan();
    (
        (WIDTH as f32 / 2.0 + focal * x / 6.0) as u32,
        (HEIGHT as f32 / 2.0 - focal * (y - 1.0) / 6.0) as u32,
    )
}

/// A skinned splat figure takes its pose from a clip pack on a skeleton of
/// other bone lengths, bound by joint names: the clip's rotation turns its
/// arm, the arm keeps the figure's own length (the pack holds its
/// translation still), and the root's translation is fitted.
#[test]
fn a_skinned_splat_figure_takes_its_pose_from_a_clip_pack_bound_by_joint_names() {
    use support::splat_glb::{arm_clip_pack_glb, skinned_splat_glb};
    let mut harness = Harness::new(RendererOptions::default());
    let mut body = admit(
        &mut harness,
        skinned_splat_glb(
            &[
                Gaussian::round([0.0, 0.5, 0.0], 0.1, [0, 255, 0, 255]),
                Gaussian::round([0.0, 1.5, 0.0], 0.1, [255, 0, 0, 255]),
            ],
            &[0, 1],
        ),
    );
    assert!(body.rig.is_some(), "a skinned splat GLB names its rig");
    let pack = admit_pack(&mut harness, arm_clip_pack_glb());
    let hash = pack.identity.clone().expect("identity");
    body.clip_packs.push(AnimationClipPack {
        asset: format!("animation-clip-pack/{}", hash.trim_start_matches("sha256:")),
        runtime_format: pack.runtime_format,
        identity: hash.clone(),
        rig: pack.rig.clone().expect("the pack's rig"),
        clips: pack.clips.clone(),
        provenance: AnimationClipPackProvenance {
            producer: "fixture".to_owned(),
            source_identity: hash,
            target_identity: body.identity.clone().expect("identity"),
            license: "CC0".to_owned(),
        },
        binding: AnimationClipPackBinding::JointNames,
        translation_fits: vec![AnimationClipTranslationFit {
            clip: "raise".to_owned(),
            joint: "root".to_owned(),
            scale: [1.0, 0.5, 1.0],
            offset: [0.0, 0.25, 0.0],
        }],
    });
    let instance = splat_instance(1, &body, [0.0; 3]);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh { asset: body },
        instance,
    ]);
    harness.play(1, sample("raise", 0.0));
    let camera = camera([0.0, 1.0, 6.0], 0.0, 0.0);
    let (_, rgba) = harness.render(&camera);
    // The root fitted up to y = 0.25: its Gaussian at (0, 0.75).
    assert_near(at(&rgba, on_plane(0.0, 0.75)), [0, 255, 0], 3);
    // The arm one metre above the root, turned: its Gaussian at (−0.5, 1.25).
    assert_near(at(&rgba, on_plane(-0.5, 1.25)), [255, 0, 0], 3);
    // Not at the pack's arm length, nor where it stood at rest.
    let background = at(&rgba, (4, 4));
    assert_eq!(at(&rgba, on_plane(-0.5, 2.25)), background);
    assert_eq!(at(&rgba, on_plane(0.0, 1.5)), background);
}

/// Write `values` over the bytes accessor `accessor` of GLB parts reads.
fn overwrite(document: &serde_json::Value, bin: &mut [u8], accessor: usize, values: &[u8]) {
    let view = &document["bufferViews"][document["accessors"][accessor]["bufferView"]
        .as_u64()
        .expect("a view") as usize];
    let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    bin[offset..offset + values.len()].copy_from_slice(values);
}

/// The arm turned 90° about (1, 1, 0.3), an axis no frame axis lies on
/// (xyzw).
fn oblique_bend() -> [f32; 4] {
    let axis = glam::Vec3::new(1.0, 1.0, 0.3).normalize() * std::f32::consts::FRAC_1_SQRT_2;
    [axis.x, axis.y, axis.z, std::f32::consts::FRAC_1_SQRT_2]
}

/// `body`, skinned on the arm fixtures' rig, as instance 1 posed by a clip
/// pack holding its arm turned by `turn` (xyzw).
fn bent(harness: &mut Harness, mut body: AnimatedMeshAsset, turn: [f32; 4]) {
    use support::splat_glb::arm_clip_pack_glb;
    let (document, mut bin) = parts(&arm_clip_pack_glb());
    let keys: Vec<u8> = turn
        .iter()
        .chain(&turn)
        .flat_map(|v| v.to_le_bytes())
        .collect();
    overwrite(&document, &mut bin, 1, &keys);
    let pack = admit_pack(harness, glb(&document, &bin));
    let hash = pack.identity.clone().expect("identity");
    body.clip_packs.push(AnimationClipPack {
        asset: format!("animation-clip-pack/{}", hash.trim_start_matches("sha256:")),
        runtime_format: pack.runtime_format,
        identity: hash.clone(),
        rig: pack.rig.clone().expect("the pack's rig"),
        clips: pack.clips.clone(),
        provenance: AnimationClipPackProvenance {
            producer: "fixture".to_owned(),
            source_identity: hash,
            target_identity: body.identity.clone().expect("identity"),
            license: "CC0".to_owned(),
        },
        binding: AnimationClipPackBinding::JointNames,
        translation_fits: Vec::new(),
    });
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: body.clone(),
        },
        splat_instance(1, &body, [0.0; 3]),
    ]);
    harness.play(1, sample("raise", 0.0));
}

/// The ratio of the screen axes of a round Gaussian at the arm fixtures'
/// joint, carried by `root` and `arm` at `weights`, its arm turned by
/// `turn`: its footprint's second moments about its centre, weighted by
/// how far each pixel's green stands above the empty view's.
fn axes_between_joints(weights: [u8; 2], turn: [f32; 4]) -> f64 {
    use support::splat_glb::skinned_splat_glb;
    let mut harness = Harness::new(RendererOptions::default());
    let camera = camera([0.0, 1.0, 6.0], 0.0, 0.0);
    let (_, empty) = harness.render(&camera);
    let (document, mut bin) = parts(&skinned_splat_glb(
        &[Gaussian::round([0.0, 1.0, 0.0], 0.4, [0, 255, 0, 255])],
        &[0],
    ));
    overwrite(&document, &mut bin, 4, &[0, 1, 0, 0]);
    overwrite(&document, &mut bin, 5, &[weights[0], weights[1], 0, 0]);
    let body = admit(&mut harness, glb(&document, &bin));
    bent(&mut harness, body, turn);
    let (_, rgba) = harness.render(&camera);
    let (cx, cy) = on_plane(0.0, 1.0);
    let (mut total, mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0, 0.0);
    for y in cy - 40..cy + 40 {
        for x in cx - 40..cx + 40 {
            let weight = (at(&rgba, (x, y))[1] - at(&empty, (x, y))[1]).max(0) as f64;
            let (dx, dy) = (x as f64 - cx as f64, y as f64 - cy as f64);
            total += weight;
            xx += weight * dx * dx;
            yy += weight * dy * dy;
            xy += weight * dx * dy;
        }
    }
    assert!(total > 0.0, "the Gaussian draws");
    let (xx, yy, xy) = (xx / total, yy / total, xy / total);
    let mean = (xx + yy) / 2.0;
    let spread = (((xx - yy) / 2.0).powi(2) + xy * xy).sqrt();
    ((mean + spread) / (mean - spread).max(1e-9)).sqrt()
}

/// A round Gaussian at a joint carried half by the joint above it and half
/// by the one below, bent 90° about an axis no frame axis lies on, stays
/// round (#11886): it turns by the rotation nearest its joints' blend, which
/// shears it 1.28 : 1 on the screen once its columns' lengths are only
/// removed.
#[test]
fn a_gaussian_between_bent_joints_keeps_its_shape() {
    let ratio = axes_between_joints([128, 127], oblique_bend());
    assert!(ratio < 1.05, "its axes stand {ratio} : 1");
}

/// A round Gaussian carried at equal weights by joints a half turn apart
/// about x stays round (#11886): their blend is singular, diag(1, 0, 0),
/// with no rotation of its own, so it turns by its first heaviest joint
/// rather than flattening to a line along x.
#[test]
fn a_gaussian_between_joints_a_half_turn_apart_keeps_its_shape() {
    let ratio = axes_between_joints([127, 127], [1.0, 0.0, 0.0, 0.0]);
    assert!(ratio < 1.05, "its axes stand {ratio} : 1");
}

/// A card at a joint carried half by the joint above it and half by the
/// one below, bent 90° about an axis no frame axis lies on, keeps its size
/// (#11886): it turns 45° about that axis, the rotation nearest its joints'
/// blend, and covers 0.72 of the screen it covers unbent (0.77 of the
/// pixels, with its edges'); carried by the blend itself it shrank to half
/// (0.55 of the pixels).
#[test]
fn a_card_between_bent_joints_keeps_its_size() {
    use support::splat_glb::skinned_cards_glb;
    let camera = camera([0.0, 1.0, 6.0], 0.0, 0.0);
    let mut harness = Harness::new(RendererOptions::default());
    let mut covered = |weights: [u8; 4]| {
        harness.clear();
        let (_, empty) = harness.render(&camera);
        let (width, height, rgba) = atlas();
        let body = admit(
            &mut harness,
            skinned_cards_glb(
                &[Card::facing([0.0, 1.0, 0.0], 0.5, [0, 0])],
                16,
                (width, height, &rgba),
                &[[0, 1, 0, 0]],
                &[weights],
            ),
        );
        bent(&mut harness, body, oblique_bend());
        let (_, drawn) = harness.render(&camera);
        drawn
            .chunks(4)
            .zip(empty.chunks(4))
            .filter(|(drawn, empty)| drawn != empty)
            .count() as f64
    };
    let unbent = covered([255, 0, 0, 0]);
    let between = covered([128, 127, 0, 0]);
    assert!(unbent > 500.0, "the card draws: {unbent} pixels");
    let share = between / unbent;
    assert!((0.7..0.85).contains(&share), "it covers {share} of itself");
}

/// A clip pack whose skeleton is wrapped in a non-joint node of its own (a
/// Z-up export's armature, turned +90° about x) binds by joint names to a
/// figure whose top joint is `Hips`, no `root` above it: the wrapper's turn
/// is folded into the top joint's channels, so the clip poses the figure as
/// authored in the Y-up world.
#[test]
fn a_wrapped_clip_pack_binds_to_a_hips_rooted_figure() {
    use support::splat_glb::{hips_splat_glb, wrapped_hips_pack_glb};
    let mut harness = Harness::new(RendererOptions::default());
    let mut body = admit(&mut harness, hips_splat_glb());
    let rig = body
        .rig
        .as_ref()
        .expect("a skinned splat GLB names its rig");
    let hips = rig.joints.iter().find(|joint| joint.id == "Hips");
    assert_eq!(hips.expect("a Hips joint").parent, None);
    let pack = admit_pack(&mut harness, wrapped_hips_pack_glb());
    let hash = pack.identity.clone().expect("identity");
    body.clip_packs.push(AnimationClipPack {
        asset: format!("animation-clip-pack/{}", hash.trim_start_matches("sha256:")),
        runtime_format: pack.runtime_format,
        identity: hash.clone(),
        rig: pack.rig.clone().expect("the pack's rig"),
        clips: pack.clips.clone(),
        provenance: AnimationClipPackProvenance {
            producer: "fixture".to_owned(),
            source_identity: hash,
            target_identity: body.identity.clone().expect("identity"),
            license: "CC0".to_owned(),
        },
        binding: AnimationClipPackBinding::JointNames,
        translation_fits: Vec::new(),
    });
    let instance = splat_instance(1, &body, [0.0; 3]);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh { asset: body },
        instance,
    ]);
    harness.play(1, sample("turn", 0.0));
    let (_, rgba) = harness.render(&camera([0.0, 1.0, 6.0], 0.0, 0.0));
    // Hips where the clip puts it in the Y-up world, at y = 1 (the arm's
    // Gaussian a few pixels off tints it slightly).
    assert_near(at(&rgba, on_plane(0.0, 1.0)), [0, 255, 0], 6);
    // The arm turned 90° about +z, at the figure's own half-metre length.
    assert_near(at(&rgba, on_plane(-0.5, 1.0)), [255, 0, 0], 6);
    let background = at(&rgba, (4, 4));
    assert_eq!(at(&rgba, on_plane(0.0, 1.5)), background);
}

/// The splat multiplier scales a figure's colour in linear light.
#[test]
fn the_splat_multiplier_scales_colour_in_linear_light() {
    let mut harness = Harness::new(RendererOptions::default());
    let ops = splats(
        &mut harness,
        1,
        &[Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 255])],
        [0.0, 0.0, -3.0],
    );
    harness.apply(ops);
    harness.apply(vec![RenderDiff::SetSplatAppearance {
        handle: RenderHandle::new(1),
        appearance: SplatAppearance {
            multiplier: [0.5, 0.5, 0.25],
            ..SplatAppearance::default()
        },
    }]);
    let (_, rgba) = harness.render(&front());
    let scaled = |byte: u8, by: f32| {
        let linear = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let encode = |c: f32| {
            if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }
        };
        (encode(linear(f32::from(byte) / 255.0) * by) * 255.0).round() as i32
    };
    assert_near(
        at(&rgba, CENTRE),
        [scaled(200, 0.5), scaled(100, 0.5), scaled(50, 0.25)],
        2,
    );
}

/// A tinted Gaussian group of one instance draws `lerp(baked, target,
/// weight)` in display space; the instance's other Gaussians and another
/// instance of the same resource draw as baked, and clearing the tints
/// draws it baked again.
#[test]
fn a_tinted_group_draws_its_target_and_the_rest_draw_as_baked() {
    let mut harness = Harness::new(RendererOptions::default());
    // Left: group 3, red. Right: no group, green.
    let figure = [
        Gaussian {
            group: 3,
            ..Gaussian::round([-0.4, 0.0, 0.0], 0.1, [200, 40, 40, 255])
        },
        Gaussian::round([0.4, 0.0, 0.0], 0.1, [40, 200, 40, 255]),
    ];
    let asset = admit(&mut harness, splat_glb(&figure, [0.0; 3]));
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        // The tinted instance above the view's centre, the other below.
        splat_instance(1, &asset, [0.0, 0.4, -3.0]),
        splat_instance(2, &asset, [0.0, -0.4, -3.0]),
    ]);
    let focal = (HEIGHT as f32 / 2.0) / 30f32.to_radians().tan();
    let reach = (focal * 0.4 / 3.0).round() as u32;
    let (left, right) = (CENTRE.0 - reach, CENTRE.0 + reach);
    let (upper, lower) = (CENTRE.1 - reach, CENTRE.1 + reach);
    let tint = |weight: f32| RenderDiff::SetSplatGroupTints {
        handle: RenderHandle::new(1),
        tints: vec![
            // A group the figure does not have changes nothing.
            SplatGroupTint {
                group: 7,
                target: [1.0, 1.0, 1.0],
                weight: 1.0,
            },
            SplatGroupTint {
                group: 3,
                target: [40.0 / 255.0, 40.0 / 255.0, 200.0 / 255.0],
                weight,
            },
        ],
    };
    harness.apply(vec![tint(1.0)]);
    let (_, rgba) = harness.render(&front());
    assert_near(at(&rgba, (left, upper)), [40, 40, 200], 3);
    assert_near(at(&rgba, (right, upper)), [40, 200, 40], 3);
    assert_near(at(&rgba, (left, lower)), [200, 40, 40], 3);
    assert_near(at(&rgba, (right, lower)), [40, 200, 40], 3);
    // Half way, in display space as the colours are baked.
    harness.apply(vec![tint(0.5)]);
    let (_, rgba) = harness.render(&front());
    assert_near(at(&rgba, (left, upper)), [120, 40, 120], 3);
    assert_near(at(&rgba, (left, lower)), [200, 40, 40], 3);
    harness.apply(vec![RenderDiff::SetSplatGroupTints {
        handle: RenderHandle::new(1),
        tints: Vec::new(),
    }]);
    let (_, rgba) = harness.render(&front());
    assert_near(at(&rgba, (left, upper)), [200, 40, 40], 3);
}

/// A figure of two Gaussians, red in group 3 on the left and green on the
/// right, and its colour sets: set 1 the left one blue, set 2 the left one
/// white and half as opaque.
fn painted() -> Vec<u8> {
    let figure = [
        Gaussian {
            group: 3,
            ..Gaussian::round([-0.4, 0.0, 0.0], 0.1, [200, 40, 40, 255])
        },
        Gaussian::round([0.4, 0.0, 0.0], 0.1, [40, 200, 40, 255]),
    ];
    let set = |left| ColorSet {
        colors: vec![left, figure[1].color],
        albedos: None,
    };
    with_color_sets(
        &splat_glb(&figure, [0.0; 3]),
        &[set([40, 40, 200, 255]), set([250, 250, 250, 128])],
    )
}

fn color_set(handle: u64, set: u32) -> RenderDiff {
    RenderDiff::SetSplatColorSet {
        handle: RenderHandle::new(handle),
        set,
    }
}

/// Instances of one resource draw a colour set each: they differ only where
/// the set recolours a Gaussian, a group's tint starts from the set's colour,
/// and a set the asset does not have draws the base colours.
#[test]
fn instances_of_one_figure_each_draw_their_own_colour_set() {
    let mut harness = Harness::new(RendererOptions::default());
    let asset = admit(&mut harness, painted());
    assert_eq!(asset.splat_color_sets, 2);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.4, -3.0]),
        splat_instance(2, &asset, [0.0, -0.4, -3.0]),
    ]);
    let (left, right) = (ahead(-0.4, 0.4, -3.0).0, ahead(0.4, 0.4, -3.0).0);
    let (upper, lower) = (ahead(0.0, 0.4, -3.0).1, ahead(0.0, -0.4, -3.0).1);
    let (_, base) = harness.render(&front());
    harness.apply(vec![color_set(1, 1)]);
    let (_, rgba) = harness.render(&front());
    assert_near(at(&rgba, (left, upper)), [40, 40, 200], 3);
    assert_near(at(&rgba, (left, lower)), [200, 40, 40], 3);
    // Only the recoloured Gaussian's pixels changed.
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if x >= WIDTH / 2 || y >= HEIGHT / 2 {
                assert_eq!(at(&rgba, (x, y)), at(&base, (x, y)), "{x}, {y}");
            }
        }
    }
    // Its set's opacity is its own.
    harness.apply(vec![color_set(2, 2)]);
    let (_, rgba) = harness.render(&front());
    let faint = at(&rgba, (left, lower));
    assert!(faint[0] < 240 && faint[1] > 80, "{faint:?}");
    assert_near(at(&rgba, (right, lower)), [40, 200, 40], 3);
    // A group's tint lerps from the set's colour.
    harness.apply(vec![RenderDiff::SetSplatGroupTints {
        handle: RenderHandle::new(1),
        tints: vec![SplatGroupTint {
            group: 3,
            target: [200.0 / 255.0, 200.0 / 255.0, 40.0 / 255.0],
            weight: 0.5,
        }],
    }]);
    let (_, rgba) = harness.render(&front());
    assert_near(at(&rgba, (left, upper)), [120, 120, 120], 3);
    // A set the asset does not have draws the base colours.
    harness.apply(vec![
        RenderDiff::SetSplatGroupTints {
            handle: RenderHandle::new(1),
            tints: Vec::new(),
        },
        color_set(1, 3),
        color_set(2, 0),
    ]);
    let (_, rgba) = harness.render(&front());
    assert!(rgba == base, "an absent set draws the base");
}

/// A set whose stream is four values but not a colour's (a matrix, signed or
/// 32-bit integers), which a running product is warned of as it opens it,
/// draws the base colours; the sets beside it draw.
#[test]
fn a_colour_set_of_another_type_draws_the_base() {
    let mut harness = Harness::new(RendererOptions::default());
    for (component, normalized, shape) in [
        (5126, false, "MAT2"),
        (5125, true, "VEC4"),
        (5120, true, "VEC4"),
    ] {
        harness.clear();
        let asset = admit(&mut harness, painted());
        let (mut document, bin) = parts(&painted());
        let attributes = &document["meshes"][0]["primitives"][0]["attributes"];
        let rotations = attributes["_ROTATION"].as_u64().unwrap() as usize;
        let set = attributes["_COLOR_1"].as_u64().unwrap() as usize;
        let view = document["accessors"][rotations]["bufferView"].clone();
        document["accessors"][set] = serde_json::json!({"bufferView": view, "count": 2,
            "componentType": component, "normalized": normalized, "type": shape});
        let hash = asset.identity.clone().expect("identity");
        harness.resources.insert(
            &format!(
                "animated-mesh-resource/{}",
                hash.trim_start_matches("sha256:")
            ),
            glb(&document, &bin),
        );
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            splat_instance(1, &asset, [0.0, 0.0, -3.0]),
        ]);
        let (_, base) = harness.render(&front());
        assert_near(at(&base, ahead(-0.4, 0.0, -3.0)), [200, 40, 40], 3);
        harness.apply(vec![color_set(1, 1)]);
        assert!(harness.render(&front()).1 == base, "{component} {shape}");
        harness.apply(vec![color_set(1, 2)]);
        assert!(harness.render(&front()).1 != base, "set 2 draws");
    }
}

/// A set the renderer cannot read at all (a buffer view too short for it, a
/// type or an accessor that does not exist) leaves the figure and the sets
/// beside it as they are.
#[test]
fn an_unreadable_colour_set_leaves_the_figure_and_its_other_sets() {
    let mut harness = Harness::new(RendererOptions::default());
    for broken in ["view", "type", "accessor"] {
        harness.clear();
        let asset = admit(&mut harness, painted());
        let (mut document, bin) = parts(&painted());
        let set = &mut document["meshes"][0]["primitives"][0]["attributes"]["_COLOR_1"];
        let accessor = set.as_u64().unwrap() as usize;
        if broken == "accessor" {
            *set = serde_json::json!(999);
        }
        if broken == "type" {
            document["accessors"][accessor]["type"] = serde_json::json!("VEC5");
        }
        if broken == "view" {
            let view = document["accessors"][accessor]["bufferView"]
                .as_u64()
                .unwrap() as usize;
            document["bufferViews"][view]["byteLength"] = serde_json::json!(4);
        }
        let hash = asset.identity.clone().expect("identity");
        harness.resources.insert(
            &format!(
                "animated-mesh-resource/{}",
                hash.trim_start_matches("sha256:")
            ),
            glb(&document, &bin),
        );
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            splat_instance(1, &asset, [0.0, 0.0, -3.0]),
        ]);
        let (_, base) = harness.render(&front());
        assert_near(at(&base, ahead(-0.4, 0.0, -3.0)), [200, 40, 40], 3);
        harness.apply(vec![color_set(1, 1)]);
        assert!(harness.render(&front()).1 == base, "{broken}");
        harness.apply(vec![color_set(1, 2)]);
        assert!(harness.render(&front()).1 != base, "{broken}: set 2 draws");
    }
}

/// Figures on a pixel grid that share a page each draw their own set, as
/// each does alone.
#[test]
fn gridded_figures_on_one_page_keep_their_colour_sets() {
    let mut harness = Harness::new(RendererOptions::default());
    let asset = admit(&mut harness, painted());
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.5, -4.0]),
        splat_instance(2, &asset, [0.0, -0.5, -4.0]),
    ]);
    for handle in [1, 2] {
        harness.apply(vec![RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(handle),
            appearance: SplatAppearance {
                pixel_grid: 2,
                ..SplatAppearance::default()
            },
        }]);
    }
    harness.apply(vec![color_set(1, 1)]);
    let (_, rgba) = harness.render(&front());
    assert_near(at(&rgba, ahead(-0.4, 0.5, -4.0)), [40, 40, 200], 6);
    assert_near(at(&rgba, ahead(-0.4, -0.5, -4.0)), [200, 40, 40], 6);
    assert_near(at(&rgba, ahead(0.4, 0.5, -4.0)), [40, 200, 40], 6);
}

/// On a pixel grid a figure draws in whole blocks anchored at its origin's
/// projection, each block one palette colour, and what stands in front of
/// it still hides it pixel by pixel.
#[test]
fn a_figure_on_a_pixel_grid_draws_palette_blocks_behind_what_stands_in_front() {
    const SIDE: u32 = 4;
    let mut harness = Harness::new(RendererOptions::default());
    // A slab 1.6 m by 1 m at z = −4, red left of its origin and blue right
    // of it: about 62 by 39 pixels, its origin at the view's centre.
    let slab: Vec<Gaussian> = (-32..=32)
        .flat_map(|i| (-20..=20).map(move |j| (i, j)))
        .map(|(i, j)| {
            let color = if i < 0 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            Gaussian::round([i as f32 * 0.025, j as f32 * 0.025, 0.0], 0.03, color)
        })
        .collect();
    // A thin white box in front, its right edge at x = −0.22 m two metres away:
    // 17 pixels left of centre, inside a block.
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                unlit: true,
                ..material("material/box", [1.0; 4], None)
            },
        },
        static_mesh(
            "mesh/box",
            box_mesh([-2.0, -1.0, -0.01], [-0.22, 1.0, 0.01], |_| 0),
            "material/box",
        ),
        instance(
            10,
            None,
            "mesh/box",
            transform([0.0, 0.0, -2.0], 0.0, [1.0; 3]),
        ),
    ];
    ops.extend(splats(&mut harness, 1, &slab, [0.0, 0.0, -4.0]));
    harness.apply(ops);
    harness.apply(vec![RenderDiff::SetSplatAppearance {
        handle: RenderHandle::new(1),
        appearance: SplatAppearance {
            pixel_grid: SIDE,
            palette: vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            ..SplatAppearance::default()
        },
    }]);
    let (_, rgba) = harness.render(&front());
    let (red, blue, white) = ([255, 0, 0], [0, 0, 255], [255, 255, 255]);
    // Blocks wholly on the figure and clear of the box, two rows of them
    // about the centre: each one palette colour, red left and blue right
    // (the two blocks about the centre mix them).
    let (x0, y0) = (CENTRE.0 - 4 * SIDE, CENTRE.1 - SIDE);
    for block_x in (x0..CENTRE.0 + 6 * SIDE)
        .step_by(SIDE as usize)
        .filter(|x| x.abs_diff(CENTRE.0) > SIDE)
    {
        for block_y in (y0..CENTRE.1 + SIDE).step_by(SIDE as usize) {
            let expected = if block_x < CENTRE.0 { red } else { blue };
            for x in block_x..block_x + SIDE {
                for y in block_y..block_y + SIDE {
                    assert_eq!(
                        at(&rgba, (x, y)),
                        expected,
                        "block ({block_x}, {block_y}) at ({x}, {y})"
                    );
                }
            }
        }
    }
    // The block the box's edge crosses: the box where it stands, the block's
    // colour beside it.
    let edge = x0 - SIDE;
    for y in y0..y0 + SIDE {
        for x in edge..edge + 3 {
            assert_eq!(at(&rgba, (x, y)), white, "box at ({x}, {y})");
        }
        assert_eq!(
            at(&rgba, (edge + 3, y)),
            red,
            "block beside the box at y {y}"
        );
    }
}

/// A flat Gaussian facing the camera at z = −3, lit when `lit` with a
/// light floor of `floor`, under a sun shining along `sun` (and casting
/// through its cascades when the harness draws shadows), with a box at
/// `blocker` when given.
fn lit_disc(
    harness: &mut Harness,
    lit: bool,
    floor: f32,
    sun: [f32; 3],
    blocker: Option<[f32; 3]>,
) {
    let disc = Gaussian {
        scale: [0.3, 0.3, 0.005],
        ..Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 255])
    };
    let mut ops = splats(harness, 1, &[disc], [0.0, 0.0, -3.0]);
    ops.push(RenderDiff::CreateLight {
        handle: RenderHandle::new(20),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 3.0,
            enabled: true,
            direction: sun,
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    });
    if let Some(at) = blocker {
        ops.push(RenderDiff::DefineMaterial {
            material: material("material/blocker", [0.5, 0.5, 0.5, 1.0], None),
        });
        ops.push(static_mesh(
            "mesh/blocker",
            box_mesh([-0.6, -0.1, -0.6], [0.6, 0.1, 0.6], |_| 0),
            "material/blocker",
        ));
        ops.push(instance(
            30,
            None,
            "mesh/blocker",
            transform(at, 0.0, [1.0; 3]),
        ));
    }
    ops.push(RenderDiff::SetSplatAppearance {
        handle: RenderHandle::new(1),
        appearance: SplatAppearance {
            lighting: if lit {
                SplatLighting::Lit
            } else {
                SplatLighting::Unlit
            },
            light_floor: floor,
            ..SplatAppearance::default()
        },
    });
    harness.apply(ops);
}

fn luminance([r, g, b]: [i32; 3]) -> i32 {
    r + g + b
}

/// Lit, a figure takes the world's light at its own normals: a flat
/// Gaussian is bright with the sun before it and falls to its light floor
/// with the sun behind it, its hue kept; unlit it draws as baked.
#[test]
fn a_lit_splat_takes_the_suns_light_at_its_normal_down_to_its_floor() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    let mut harness = Harness::new(options);
    let mut render = |lit, floor, sun| {
        harness.clear();
        lit_disc(&mut harness, lit, floor, sun, None);
        at(&harness.render(&front()).1, CENTRE)
    };
    let unlit = render(false, 0.0, [0.0, 0.0, -1.0]);
    assert_near(unlit, [200, 100, 50], 2);
    let before = render(true, 0.25, [0.0, 0.0, -1.0]);
    let behind = render(true, 0.25, [0.0, 0.0, 1.0]);
    assert!(
        luminance(before) > luminance(behind) + 150,
        "sun before {before:?}, behind {behind:?}"
    );
    // Behind, a quarter of the baked colour in linear light.
    let quarter = |byte: u8| encode(decode(byte) * 0.25);
    assert_near(behind, [quarter(200), quarter(100), quarter(50)], 3);
    // Lit, red still leads green and green blue.
    assert!(before[0] > before[1] && before[1] > before[2], "{before:?}");

    // Under a temporal stage the view draws motion and the normal takes a
    // target of its own: the light is the same.
    let temporal = |sun| {
        let mut harness = Harness::new(options);
        lit_disc(&mut harness, true, 0.25, sun, None);
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Temporal,
                    render_scale: 1.0,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            },
        )]);
        let samples = harness.renderer.samples();
        harness.target = render_wgpu::OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
        let mut rgba = Vec::new();
        for _ in 0..16 {
            rgba = harness.render(&front()).1;
        }
        at(&rgba, CENTRE)
    };
    assert_near(temporal([0.0, 0.0, -1.0]), before, 3);
    assert_near(temporal([0.0, 0.0, 1.0]), behind, 3);

    // On a pixel grid the block is lit once, then snapped: a bright
    // palette colour with the sun before it, a dark one behind.
    let palette = vec![[0.9, 0.4, 0.1], [0.05, 0.02, 0.01]];
    let mut gridded = |sun| {
        harness.clear();
        lit_disc(&mut harness, true, 0.25, sun, None);
        harness.apply(vec![RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance: SplatAppearance {
                lighting: SplatLighting::Lit,
                light_floor: 0.25,
                pixel_grid: 4,
                palette: palette.clone(),
                ..SplatAppearance::default()
            },
        }]);
        at(&harness.render(&front()).1, CENTRE)
    };
    let byte = |linear: f32| encode(linear);
    assert_near(
        gridded([0.0, 0.0, -1.0]),
        [byte(0.9), byte(0.4), byte(0.1)],
        1,
    );
    assert_near(
        gridded([0.0, 0.0, 1.0]),
        [byte(0.05), byte(0.02), byte(0.01)],
        1,
    );
}

/// A lit figure under `Material` on a pixel grid lights each block with its
/// Gaussians' occlusion, roughness and metalness averaged as its colour is
/// (#11886): steel, cloth and an enclosed cavity, each a flat grey disc
/// facing the camera under a sun from behind it and an ambient light, draw
/// on a 2-pixel grid (Rusty Dagger's) and a 4-pixel one as they draw
/// smooth, and unlike one another.
#[test]
fn a_gridded_lit_figure_takes_its_material_as_a_smooth_one_does() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    // The `_ALBEDO` alpha byte: occlusion in the high nibble, roughness in
    // bits 3..1, metal in bit 0.
    const CLOTH: u8 = 0xF0 | 7 << 1;
    const STEEL: u8 = 0xF0 | 1 << 1 | 1;
    const CAVITY: u8 = 7 << 1;
    let mut harness = Harness::new(options);
    let mut render = |byte: u8, pixel_grid: u32| {
        harness.clear();
        let disc = Gaussian {
            scale: [0.3, 0.3, 0.005],
            albedo: Some([180, 180, 180, byte]),
            ..Gaussian::round([0.0; 3], 0.3, [180, 180, 180, 255])
        };
        let mut ops = splats(&mut harness, 1, &[disc], [0.0, 0.0, -3.0]);
        ops.extend([
            RenderDiff::CreateLight {
                handle: RenderHandle::new(20),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0; 3],
                    intensity: 1.5,
                    enabled: true,
                    direction: [0.0, 0.0, -1.0],
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            },
            RenderDiff::CreateLight {
                handle: RenderHandle::new(21),
                parent: None,
                light: LightDescriptor::Ambient {
                    color: [1.0; 3],
                    intensity: 1.0,
                    enabled: true,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                    range: None,
                },
            },
            RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    lighting: SplatLighting::Lit,
                    material: true,
                    pixel_grid,
                    ..SplatAppearance::default()
                },
            },
        ]);
        harness.apply(ops);
        at(&harness.render(&front()).1, CENTRE)
    };
    let mut drawn = Vec::new();
    for (name, byte) in [("cloth", CLOTH), ("steel", STEEL), ("cavity", CAVITY)] {
        let smooth = render(byte, 0);
        for side in [2, 4] {
            let gridded = render(byte, side);
            assert!(
                smooth.iter().zip(gridded).all(|(s, g)| (s - g).abs() <= 4),
                "{name}: on a {side}-pixel grid {gridded:?}, smooth {smooth:?}"
            );
        }
        drawn.push((name, smooth));
    }
    for (index, (name, colour)) in drawn.iter().enumerate() {
        for (other, other_colour) in &drawn[index + 1..] {
            assert!(
                (luminance(*colour) - luminance(*other_colour)).abs() > 30,
                "{name} {colour:?} draws as {other} {other_colour:?}"
            );
        }
    }
}

/// A lit figure's diffuse light wraps past the terminator by its diffuse
/// wrap: a flat Gaussian turned a little away from the sun takes none of it
/// with no wrap, some with one, and less than when it faces the sun.
#[test]
fn a_lit_splat_takes_light_past_its_terminator_by_its_diffuse_wrap() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    let mut harness = Harness::new(options);
    let mut render = |wrap, sun| {
        harness.clear();
        lit_disc(&mut harness, true, 0.0, sun, None);
        harness.apply(vec![RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance: SplatAppearance {
                lighting: SplatLighting::Lit,
                diffuse_wrap: wrap,
                ..SplatAppearance::default()
            },
        }]);
        at(&harness.render(&front()).1, CENTRE)
    };
    // The sun 17 degrees past the disc's edge-on.
    let past = [-0.954, 0.0, 0.3];
    let plain = render(0.0, past);
    let wrapped = render(0.6, past);
    let facing = render(0.6, [0.0, 0.0, -1.0]);
    assert!(
        luminance(plain) <= 6,
        "unwrapped past the terminator: {plain:?}"
    );
    assert!(
        luminance(wrapped) > luminance(plain) + 30,
        "wrapped {wrapped:?}, plain {plain:?}"
    );
    assert!(
        luminance(facing) > luminance(wrapped) + 60,
        "facing {facing:?}, wrapped {wrapped:?}"
    );
}

/// Under a temporal stage a lit run's normals blend in a target of their
/// own as they do beside the depth without one: a translucent Gaussian
/// over an opaque one, their normals tilted apart, lights the same.
#[test]
fn overlapping_lit_gaussians_light_alike_with_and_without_motion() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    // Flat Gaussians turned alike about y. The fallback normal points away
    // from their centre, so the front one's tilts toward +x and the back
    // one's toward −x: blended by alpha they face the camera, and a blend
    // that lost the front's alpha would tilt them. The sun from the right.
    let turned = |degrees: f32, z: f32, opacity: u8| {
        let (sin, cos) = (degrees.to_radians() * 0.5).sin_cos();
        Gaussian {
            rotation: [0.0, sin, 0.0, cos],
            scale: [0.3, 0.3, 0.005],
            ..Gaussian::round([0.0, 0.0, z], 0.3, [200, 160, 120, opacity])
        }
    };
    let mut harness = Harness::new(options);
    let mut render = |temporal: bool| {
        harness.clear();
        let mut ops = splats(
            &mut harness,
            1,
            &[turned(50.0, -0.2, 255), turned(50.0, 0.2, 128)],
            [0.0, 0.0, -3.0],
        );
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(20),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [-1.0, 0.0, -0.4],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        });
        ops.push(RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance: SplatAppearance {
                lighting: SplatLighting::Lit,
                light_floor: 0.1,
                ..SplatAppearance::default()
            },
        });
        if temporal {
            ops.push(RenderDiff::Environment(
                EnvironmentOp::SetRendererSettings {
                    settings: RendererSettingsDescriptor {
                        antialiasing: Antialiasing::Temporal,
                        render_scale: 1.0,
                        ..RendererSettingsDescriptor::DEFAULT
                    },
                },
            ));
        }
        harness.apply(ops);
        let samples = harness.renderer.samples();
        harness.target = render_wgpu::OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
        let mut rgba = Vec::new();
        for _ in 0..16 {
            rgba = harness.render(&front()).1;
        }
        at(&rgba, CENTRE)
    };
    let still = render(false);
    let temporal = render(true);
    assert_near(temporal, still, 3);
}

/// Lit, a figure draws its `_ALBEDO` for its colour; unlit, its `_COLOR`.
#[test]
fn a_lit_splat_draws_its_albedo_and_an_unlit_one_its_colour() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    let mut harness = Harness::new(options);
    let mut render = |lighting| {
        harness.clear();
        let disc = Gaussian {
            scale: [0.3, 0.3, 0.005],
            albedo: Some([50, 100, 200, 255]),
            ..Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 255])
        };
        let mut ops = splats(&mut harness, 1, &[disc], [0.0, 0.0, -3.0]);
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(20),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [0.0, 0.0, -1.0],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        });
        ops.push(RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance: SplatAppearance {
                lighting,
                ..SplatAppearance::default()
            },
        });
        harness.apply(ops);
        at(&harness.render(&front()).1, CENTRE)
    };
    let unlit = render(SplatLighting::Unlit);
    assert_near(unlit, [200, 100, 50], 2);
    let lit = render(SplatLighting::Lit);
    assert!(
        lit[2] > lit[1] && lit[1] > lit[0],
        "lit {lit:?} draws the albedo's blue"
    );
}

/// Lit, a colour set draws its `_ALBEDO_n`; one without draws its own
/// colour, whether or not the base has an `_ALBEDO`.
#[test]
fn a_lit_colour_set_draws_its_albedo_or_its_colour() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    let mut harness = Harness::new(options);
    let mut render = |base_albedo: Option<[u8; 4]>, albedo: Option<[u8; 4]>| {
        harness.clear();
        let figure = [Gaussian {
            scale: [0.3, 0.3, 0.02],
            albedo: base_albedo,
            ..Gaussian::round([0.0; 3], 0.3, [200, 40, 40, 255])
        }];
        let set = ColorSet {
            colors: vec![[200, 200, 40, 255]],
            albedos: albedo.map(|albedo| vec![albedo]),
        };
        let asset = admit(
            &mut harness,
            with_color_sets(&splat_glb(&figure, [0.0; 3]), &[set]),
        );
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            splat_instance(1, &asset, [0.0, 0.0, -3.0]),
            color_set(1, 1),
            RenderDiff::CreateLight {
                handle: RenderHandle::new(20),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0; 3],
                    intensity: 2.0,
                    enabled: true,
                    direction: [0.0, 0.0, -1.0],
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            },
            RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    lighting: SplatLighting::Lit,
                    ..SplatAppearance::default()
                },
            },
        ]);
        at(&harness.render(&front()).1, CENTRE)
    };
    let (green, blue) = ([40, 200, 40, 255], [40, 40, 200, 255]);
    let [r, g, b] = render(Some(green), Some(blue));
    assert!(b > r + 60 && b > g + 60, "its own: {r}, {g}, {b}");
    for base in [Some(green), None] {
        let [r, g, b] = render(base, None);
        assert!(
            r > b + 60 && (r - g).abs() < 10,
            "its colour: {r}, {g}, {b}"
        );
    }
}

/// A lit figure receives the sun's cascaded shadow: a box between the sun
/// and it darkens it to its floor.
#[test]
fn a_lit_splat_receives_a_cascaded_shadow() {
    let options = RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    // The sun from above and in front; the box half way along its light.
    let sun = [0.0, -1.0, -1.0];
    let mut harness = Harness::new(options);
    let mut render = |blocker| {
        harness.clear();
        lit_disc(&mut harness, true, 0.1, sun, blocker);
        at(&harness.render(&front()).1, CENTRE)
    };
    let open = render(None);
    let shadowed = render(Some([0.0, 1.5, -1.5]));
    assert!(
        luminance(open) > luminance(shadowed) + 150,
        "open {open:?}, shadowed {shadowed:?}"
    );
    let tenth = |byte: u8| encode(decode(byte) * 0.1);
    assert_near(shadowed, [tenth(200), tenth(100), tenth(50)], 3);
}

/// A still figure's cached Gaussian shadow follows its colour set's
/// opacities: gone with a clear set, and back with the base.
#[test]
fn a_still_figures_shadow_follows_its_colour_set() {
    let sheet: Vec<Gaussian> = (-10..=10)
        .flat_map(|i| (-10..=10).map(move |j| (i, j)))
        .map(|(i, j)| Gaussian {
            scale: [0.06, 0.01, 0.06],
            ..Gaussian::round(
                [i as f32 * 0.05, 0.0, j as f32 * 0.05],
                0.06,
                [200, 200, 200, 255],
            )
        })
        .collect();
    let clear = ColorSet {
        colors: vec![[200, 200, 200, 0]; sheet.len()],
        albedos: None,
    };
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let bytes = with_color_sets(&splat_glb(&sheet, [0.0; 3]), &[clear]);
    let asset = admit(&mut harness, bytes);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 1.0, 0.0]),
        RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance: SplatAppearance {
                shadow_caster: SplatShadowCaster::Splats,
                ..SplatAppearance::default()
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(20),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [1.0, -1.0, 0.05],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.6, 0.6, 0.6, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-5.0, -0.1, -5.0], [5.0, 0.0, 5.0], |_| 0),
            "material/floor",
        ),
        instance(30, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    let view = camera([1.0, 4.0, 0.0], 0.0, -89.9);
    let software = harness.gpu.is_software();
    let mut floor = |set| {
        harness.apply(vec![color_set(1, set)]);
        harness.render(&view);
        luminance(at(&harness.render(&view).1, CENTRE))
    };
    let (shadowed, open, again) = (floor(0), floor(1), floor(0));
    if software {
        // A software adapter casts ellipsoids, whatever the colours.
        assert_eq!((shadowed, again), (open, open));
        not_run::not_run("splats cast ellipsoids on this adapter");
        return;
    }
    assert!(open > shadowed + 100, "open {open}, shadowed {shadowed}");
    assert_eq!(again, shadowed, "the base's shadow is back");
}

/// A splat instance casts into the sun's cascades as its Gaussians or as
/// ellipsoids, or not at all: a sheet of Gaussians a metre over the floor,
/// the sun slanting through it, darkens the floor where its shadow falls, and
/// moving it away brings the light back.
#[test]
fn a_splat_figure_casts_as_its_gaussians_or_as_ellipsoids() {
    let options = RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    // A sheet a metre square, flat in x and z.
    let sheet: Vec<Gaussian> = (-10..=10)
        .flat_map(|i| (-10..=10).map(move |j| (i, j)))
        .map(|(i, j)| Gaussian {
            scale: [0.06, 0.01, 0.06],
            ..Gaussian::round(
                [i as f32 * 0.05, 0.0, j as f32 * 0.05],
                0.06,
                [200, 200, 200, 255],
            )
        })
        .collect();
    // The sun along +x and down: the sheet at y = 1 shadows the floor
    // about x = 1, where the camera looks straight down.
    let view = camera([1.0, 4.0, 0.0], 0.0, -89.9);
    let mut harness = Harness::new(options);
    let mut floor_at = |caster: SplatShadowCaster, moved: bool| {
        harness.clear();
        let mut ops = splats(&mut harness, 1, &sheet, [0.0, 1.0, 0.0]);
        ops.extend([
            RenderDiff::CreateLight {
                handle: RenderHandle::new(20),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0; 3],
                    intensity: 3.0,
                    enabled: true,
                    direction: [1.0, -1.0, 0.05],
                    range: None,
                    shadow_intent: LightShadowIntent::Requested,
                    shadow: Default::default(),
                },
            },
            RenderDiff::DefineMaterial {
                material: material("material/floor", [0.6, 0.6, 0.6, 1.0], None),
            },
            static_mesh(
                "mesh/floor",
                box_mesh([-5.0, -0.1, -5.0], [5.0, 0.0, 5.0], |_| 0),
                "material/floor",
            ),
            instance(30, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
            RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    shadow_caster: caster,
                    ..SplatAppearance::default()
                },
            },
        ]);
        harness.apply(ops);
        let shadowed = luminance(at(&harness.render(&view).1, CENTRE));
        if !moved {
            return (shadowed, shadowed);
        }
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(1),
            transform: Some(Transform {
                translation: [0.0, 1.0, 3.0],
                ..Transform::IDENTITY
            }),
            material: None,
            visible: None,
            metadata: None,
        }]);
        (shadowed, luminance(at(&harness.render(&view).1, CENTRE)))
    };
    let (open, _) = floor_at(SplatShadowCaster::None, false);
    let (gaussians, moved_away) = floor_at(SplatShadowCaster::Splats, true);
    let (ellipsoids, _) = floor_at(SplatShadowCaster::Ellipsoids, false);
    assert!(
        open > gaussians + 100,
        "open {open}, under its Gaussians {gaussians}"
    );
    assert!(
        open > ellipsoids + 100,
        "open {open}, under its ellipsoid {ellipsoids}"
    );
    assert!(
        (moved_away - open).abs() < 6,
        "open {open}, after it moved away {moved_away}"
    );
}

/// Under a spot light's narrow cone a figure's Gaussians cast at their own
/// size: a sheet of Gaussians that overlap one another throws a whole
/// shadow, with no light through it. A software adapter casts them as
/// ellipsoids, and its readout says so.
#[test]
fn gaussian_casters_cover_their_shadow_under_a_narrow_spot() {
    let options = RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    // Flat Gaussians 0.1 m apart at σ 0.05: they overlap, cut at alpha 0.3.
    let sheet: Vec<Gaussian> = (-5..=5)
        .flat_map(|i| (-5..=5).map(move |j| (i, j)))
        .map(|(i, j)| Gaussian {
            scale: [0.05, 0.005, 0.05],
            ..Gaussian::round(
                [i as f32 * 0.1, 0.0, j as f32 * 0.1],
                0.05,
                [200, 200, 200, 255],
            )
        })
        .collect();
    // From low beside the sheet, under it, at the floor its shadow covers.
    let view = camera([0.0, 0.35, 2.2], 0.0, -12.0);
    let mut harness = Harness::new(options);
    let mut floor = |caster: SplatShadowCaster| {
        harness.clear();
        let mut ops = splats(&mut harness, 1, &sheet, [0.0, 1.0, 0.0]);
        ops.extend([
            RenderDiff::CreateLight {
                handle: RenderHandle::new(20),
                parent: None,
                light: LightDescriptor::Spot {
                    color: [1.0; 3],
                    intensity: 40.0,
                    enabled: true,
                    position: [0.0, 3.0, 0.0],
                    direction: [0.02, -1.0, 0.0],
                    range: Some(10.0),
                    decay: 2.0,
                    outer_angle_radians: 15f32.to_radians(),
                    penumbra: 0.0,
                    shadow_intent: LightShadowIntent::Requested,
                    shadow: Default::default(),
                },
            },
            RenderDiff::DefineMaterial {
                material: material("material/floor", [0.6, 0.6, 0.6, 1.0], None),
            },
            static_mesh(
                "mesh/floor",
                box_mesh([-5.0, -0.1, -5.0], [5.0, 0.0, 5.0], |_| 0),
                "material/floor",
            ),
            instance(30, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
            RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    shadow_caster: caster,
                    ..SplatAppearance::default()
                },
            },
        ]);
        harness.apply(ops);
        // The readout reports the frame before.
        harness.render(&view);
        let rgba = harness.render(&view).1;
        (
            rgba,
            harness.renderer.gpu_readout().splats,
            harness.gpu.is_software(),
        )
    };
    let (open, _, _) = floor(SplatShadowCaster::None);
    let (cast, readout, software) = floor(SplatShadowCaster::Splats);
    if software {
        assert!(readout.refused_casters.is_some(), "{readout:?}");
        not_run::not_run("splats cast ellipsoids on this adapter");
        return;
    }
    assert_eq!(readout.refused_casters, None);
    // The floor the spot lights (below the horizon, which the sheet's own
    // pixels stand above), the sheet's shadow over all of it.
    let (mut lit, mut shadowed) = (0, 0);
    for y in HEIGHT / 5..HEIGHT {
        for x in 0..WIDTH {
            if luminance(at(&open, (x, y))) < 300 {
                continue;
            }
            lit += 1;
            if luminance(at(&cast, (x, y))) + 60 < luminance(at(&open, (x, y))) {
                shadowed += 1;
            }
        }
    }
    assert!(lit > 300, "the spot lights the floor: {lit} pixels");
    assert!(
        shadowed * 100 >= lit * 98,
        "{shadowed} of {lit} pixels in shadow"
    );
}

/// Long Gaussians in rows, apart from one another, on a plane `turn` lays:
/// along the plane's x or along its y, and a hair off either way. Each has
/// its middle on the plane, whether it is long along x, and its Gaussian.
/// Whether the rounding turns one hangs on its numbers, so each has a length
/// of its own, and each `set` others.
fn long_gaussians(turn: glam::Quat, set: usize) -> Vec<([f32; 2], bool, Gaussian)> {
    const ROWS: usize = 7;
    const COLUMNS: usize = 12;
    const HAIRS: [f32; 5] = [0.0, 0.0, 0.0, 6e-5, -6e-5];
    let mut all = Vec::new();
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            let middle = [(column as f32 - 5.5) * 0.5, (row as f32 - 3.0) * 0.5];
            let along_x = (row + column) % 2 == 0;
            let long = 0.13 + 0.00003 * (set * ROWS * COLUMNS + row * COLUMNS + column) as f32;
            let hair = glam::Quat::from_rotation_z(HAIRS[(column / 2 + row) % HAIRS.len()]);
            all.push((
                middle,
                along_x,
                Gaussian {
                    rotation: (turn * hair).to_array(),
                    scale: if along_x {
                        [long, 0.03, 0.01]
                    } else {
                        [0.03, long, 0.01]
                    },
                    ..Gaussian::round(
                        (turn * glam::vec3(middle[0], middle[1], 0.0)).to_array(),
                        0.0,
                        [200, 200, 200, 255],
                    )
                },
            ));
        }
    }
    all
}

/// How many of `long_gaussians` do not lie along their own axis: `covers`
/// says how much of a point of their plane is covered.
fn across_themselves(
    gaussians: &[([f32; 2], bool, Gaussian)],
    covers: impl Fn(f32, f32) -> i32,
) -> usize {
    const OFF: f32 = 0.14;
    gaussians
        .iter()
        .filter(|&&([x, y], along_x, _)| {
            let on_x = covers(x + OFF, y) + covers(x - OFF, y);
            let on_y = covers(x, y + OFF) + covers(x, y - OFF);
            let (along, across) = if along_x { (on_x, on_y) } else { (on_y, on_x) };
            along < 100 || along < 2 * across
        })
        .count()
}

const LENGTH_SETS: usize = 8;

/// A Gaussian whose ellipse lies along the view's axes, where the number
/// that turns it is the rounding of a zero, is drawn along its own axis
/// (#12371).
#[test]
fn a_long_gaussian_along_the_views_axes_draws_along_its_own() {
    let mut harness = Harness::new(RendererOptions::default());
    let empty = harness.render(&front()).1;
    let turned: [usize; LENGTH_SETS] = std::array::from_fn(|set| {
        let gaussians = long_gaussians(glam::Quat::IDENTITY, set);
        let figure: Vec<Gaussian> = gaussians.iter().map(|g| g.2).collect();
        harness.clear();
        let ops = splats(&mut harness, 1, &figure, [0.0, 0.0, -4.0]);
        harness.apply(ops);
        let rgba = harness.render(&front()).1;
        across_themselves(&gaussians, |x, y| {
            let pixel = ahead(x, y, -4.0);
            luminance(at(&rgba, pixel)) - luminance(at(&empty, pixel))
        })
    });
    assert_eq!(turned, [0; LENGTH_SETS], "drawn across themselves");
}

/// The same into a shadow map: long Gaussians along the light's axes throw
/// their shadows along their own.
#[test]
fn a_long_gaussian_along_the_lights_axes_casts_along_its_own() {
    // The figure lies flat above the camera, which looks down at the floor.
    let flat = glam::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    if harness.gpu.is_software() {
        not_run::not_run("splats cast ellipsoids on this adapter");
        return;
    }
    let view = camera([0.0, 4.0, 0.0], 0.0, -90.0);
    // The sun leans along x alone, so its view's axes stay the floor's.
    const LEAN: f32 = 0.01;
    const HEIGHT_OVER_FLOOR: f32 = 5.0;
    let mut floor = |caster, gaussians: &[([f32; 2], bool, Gaussian)]| {
        let figure: Vec<Gaussian> = gaussians.iter().map(|g| g.2).collect();
        harness.clear();
        let mut ops = splats(&mut harness, 1, &figure, [0.0, HEIGHT_OVER_FLOOR, 0.0]);
        ops.extend([
            RenderDiff::CreateLight {
                handle: RenderHandle::new(20),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0; 3],
                    intensity: 3.0,
                    enabled: true,
                    direction: [LEAN, -1.0, 0.0],
                    range: None,
                    shadow_intent: LightShadowIntent::Requested,
                    shadow: Default::default(),
                },
            },
            RenderDiff::DefineMaterial {
                material: material("material/floor", [0.6, 0.6, 0.6, 1.0], None),
            },
            static_mesh(
                "mesh/floor",
                box_mesh([-8.0, -0.1, -8.0], [8.0, 0.0, 8.0], |_| 0),
                "material/floor",
            ),
            instance(30, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
            RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    shadow_caster: caster,
                    ..SplatAppearance::default()
                },
            },
        ]);
        harness.apply(ops);
        harness.render(&view).1
    };
    let open = floor(SplatShadowCaster::None, &long_gaussians(flat, 0));
    let turned: [usize; LENGTH_SETS] = std::array::from_fn(|set| {
        let gaussians = long_gaussians(flat, set);
        let cast = floor(SplatShadowCaster::Splats, &gaussians);
        across_themselves(&gaussians, |x, y| {
            let pixel = ahead(x + LEAN * HEIGHT_OVER_FLOOR, y, -4.0);
            luminance(at(&open, pixel)) - luminance(at(&cast, pixel))
        })
    });
    assert_eq!(turned, [0; LENGTH_SETS], "cast across themselves");
}

fn decode(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(linear: f32) -> i32 {
    let c = linear.clamp(0.0, 1.0);
    let display = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (display * 255.0).round() as i32
}

/// The camera's focal length in pixels: 60° over `HEIGHT` rows.
fn focal() -> f32 {
    (HEIGHT as f32 / 2.0) / 30f32.to_radians().tan()
}

/// The pixel whose centre is nearest where a camera at the origin looking
/// down −z draws a point.
fn ahead(x: f32, y: f32, z: f32) -> (u32, u32) {
    (
        (WIDTH as f32 / 2.0 + focal() * x / -z).floor() as u32,
        (HEIGHT as f32 / 2.0 - focal() * y / -z).floor() as u32,
    )
}

/// The finish fogs a splat at its own distance: the composite writes the
/// depth of the nearest Gaussian at least half opaque, so linear fog over
/// ten metres takes half of one five metres away and four fifths of one
/// eight metres away, where without that depth it would take the
/// background's (none).
#[test]
fn splats_are_fogged_at_their_own_distance() {
    let mut harness = Harness::new(RendererOptions::default());
    let fog = [0.5, 0.25, 0.75];
    let color = [200, 100, 50, 255];
    let mut ops = splats(
        &mut harness,
        1,
        &[Gaussian::round([0.0; 3], 0.3, color)],
        [-1.0, 0.0, -5.0],
    );
    ops.extend(splats(
        &mut harness,
        2,
        &[Gaussian::round([0.0; 3], 0.4, color)],
        [1.5, 0.0, -8.0],
    ));
    ops.push(RenderDiff::Environment(EnvironmentOp::SetFog {
        fog: Some(FogDescriptor::Linear {
            color: fog,
            start: 0.0,
            end: 10.0,
        }),
    }));
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    let fogged = |visibility: f32| -> [i32; 3] {
        [0, 1, 2].map(|c| encode(decode(color[c]) * visibility + fog[c] * (1.0 - visibility)))
    };
    // The distance along the ray to each Gaussian's centre.
    let near = ahead(-1.0, 0.0, -5.0);
    let distance = (1.0f32 + 25.0).sqrt();
    assert_near(at(&rgba, near), fogged(1.0 - distance / 10.0), 3);
    let far = ahead(1.5, 0.0, -8.0);
    let distance = (1.5f32 * 1.5 + 64.0).sqrt();
    assert_near(at(&rgba, far), fogged(1.0 - distance / 10.0), 3);
}

/// A blended sprite and two splat instances, seen from either side: from
/// the front `near` (red) covers its pixel and the half-transparent blue
/// sprite blends over `far` (green); from behind the order turns, the
/// sprite between them splitting them into two runs both ways.
#[test]
fn splat_instances_and_a_blended_sprite_turn_their_order_with_the_camera() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let texture = harness
        .resources
        .texture("texture/white", 1, 1, &[255; 4], TextureWrap::Clamp);
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        RenderDiff::DefineTexture { texture },
        RenderDiff::DefineSpriteAtlas {
            atlas: SpriteAtlasDescriptor {
                id: "sprite/white".into(),
                texture: "texture/white".into(),
                frames: vec![SpriteFrameRect {
                    frame: 0,
                    uv_min: [0.0; 2],
                    uv_max: [1.0; 2],
                    size: None,
                }],
            },
        },
        RenderDiff::CreateSprite {
            handle: RenderHandle::new(10),
            parent: None,
            sprite: SpriteInstanceDescriptor {
                asset: "sprite/white".to_owned(),
                frame: 0,
                pivot: [0.5, 0.5],
                size: [3.0, 3.0],
                size_mode: SpriteSizeMode::World,
                billboard: BillboardMode::Spherical,
                tint: [0.0, 0.0, 1.0, 0.5],
                render_order: 0,
                depth: SpriteDepthPolicy::Default,
                layer: RenderLayer::Scene,
                viewport_placement: None,
                shading: SpriteShading::Unlit,
                material: SpriteMaterialDescriptor {
                    alpha: SpriteAlphaMode::Blend,
                    ..SpriteMaterialDescriptor::default()
                },
                visible: true,
                transform: Transform {
                    translation: [0.0, 0.0, -5.0],
                    ..Transform::IDENTITY
                },
                attachment: SpriteAttachment::default(),
                metadata: RenderMetadata::default(),
            },
        },
    ];
    ops.extend(splats(
        &mut harness,
        1,
        &[Gaussian::round([0.0; 3], 0.15, [255, 0, 0, 255])],
        [-0.5, 0.0, -4.0],
    ));
    ops.extend(splats(
        &mut harness,
        2,
        &[Gaussian::round([0.0; 3], 0.15, [0, 255, 0, 255])],
        [0.5, 0.0, -6.0],
    ));
    harness.apply(ops);
    // Within half a pixel of a Gaussian's centre its falloff is 0.996, and
    // the sRGB curve is steep near black: the sprite under it shows by a
    // few levels. Drawn in the wrong order it would show by 186.
    const NEAR: i32 = 8;
    // Half blue over a colour, blended in linear light.
    let under_sprite = |under: [i32; 3]| -> [i32; 3] {
        let blue = [0.0, 0.0, 1.0];
        [0, 1, 2].map(|c| encode(0.5 * blue[c] + 0.5 * decode(under[c] as u8)))
    };
    let front_view = front();
    harness.render(&front_view);
    let (_, rgba) = harness.render(&front_view);
    assert_near(at(&rgba, ahead(-0.5, 0.0, -4.0)), [255, 0, 0], NEAR);
    assert_near(
        at(&rgba, ahead(0.5, 0.0, -6.0)),
        under_sprite([0, 255, 0]),
        NEAR,
    );
    assert_eq!(harness.renderer.gpu_readout().splats.runs, 2);

    // From ten metres down the axis, looking back: +x is on the left.
    let behind = camera([0.0, 0.0, -10.0], 180.0, 0.0);
    harness.render(&behind);
    let (_, rgba) = harness.render(&behind);
    let from_behind = |x: f32, z: f32| ahead(-x, 0.0, -(z + 10.0));
    assert_near(at(&rgba, from_behind(0.5, -6.0)), [0, 255, 0], NEAR);
    assert_near(
        at(&rgba, from_behind(-0.5, -4.0)),
        under_sprite([255, 0, 0]),
        NEAR,
    );
    assert_eq!(harness.renderer.gpu_readout().splats.runs, 2);
}

/// The motion view's range: `compose.wgsl` `MOTION_VIEW_RANGE`.
const MOTION_RANGE: f32 = 16.0;

/// The motion the motion view shows at a pixel, render pixels right and
/// down.
fn motion_at(rgba: &[u8], (x, y): (u32, u32)) -> [f32; 2] {
    let index = ((y * WIDTH + x) * 4) as usize;
    [rgba[index], rgba[index + 1]]
        .map(|value| (f32::from(value) / 255.0 - 0.5) * 2.0 * MOTION_RANGE)
}

#[track_caller]
fn assert_motion(found: [f32; 2], expected: [f32; 2], tolerance: f32) {
    assert!(
        (found[0] - expected[0]).abs() <= tolerance && (found[1] - expected[1]).abs() <= tolerance,
        "motion {found:?}, expected {expected:?}"
    );
}

fn motion_shown(harness: &mut Harness) {
    harness
        .renderer
        .set_overlay_shown(render_wgpu::OverlayShown {
            motion: true,
            ..Default::default()
        });
}

/// A moved splat instance draws its Gaussians' motion where it covers the
/// pixel, once, and holds still after.
#[test]
fn a_moved_splat_instance_moves_once_and_then_holds() {
    let mut harness = Harness::new(RendererOptions::default());
    motion_shown(&mut harness);
    let ops = splats(
        &mut harness,
        1,
        &[Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 255])],
        [0.0, 0.0, -3.0],
    );
    harness.apply(ops);
    harness.render(&front());
    harness.render(&front());
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(1),
        transform: Some(Transform {
            translation: [0.2, 0.0, -3.0],
            ..Transform::IDENTITY
        }),
        material: None,
        visible: None,
        metadata: None,
    }]);
    let (_, moved) = harness.render(&front());
    let centre = ahead(0.2, 0.0, -3.0);
    assert_motion(motion_at(&moved, centre), [focal() * 0.2 / 3.0, 0.0], 0.3);
    let (_, held) = harness.render(&front());
    assert_motion(motion_at(&held, centre), [0.0, 0.0], 0.15);
}

/// A skinned splat figure whose pose moves draws its Gaussians' motion
/// from the previous palette: the fitted root climbs half a metre between
/// two samples of the clip, the instance itself standing still.
#[test]
fn a_posed_splat_figure_moves_by_its_previous_palette() {
    let mut harness = Harness::new(RendererOptions::default());
    motion_shown(&mut harness);
    let body = skinned_arm_figure(&mut harness);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: body.clone(),
        },
        splat_instance(1, &body, [0.0; 3]),
    ]);
    harness.play(1, sample("raise", 0.0));
    let view = camera([0.0, 1.0, 6.0], 0.0, 0.0);
    harness.render(&view);
    harness.render(&view);
    harness.play(1, sample("raise", 1.0));
    let (_, moved) = harness.render(&view);
    // Half a metre up at six metres; y down.
    let climb = [0.0, -focal() * 0.5 / 6.0];
    assert_motion(motion_at(&moved, on_plane(0.0, 1.25)), climb, 0.4);
    assert_motion(motion_at(&moved, on_plane(-0.5, 1.75)), climb, 0.4);
    let (_, held) = harness.render(&view);
    assert_motion(motion_at(&held, on_plane(0.0, 1.25)), [0.0, 0.0], 0.15);
}

/// A skinned splat on a joint posed at a rest scale of 2, bound under an
/// inverse bind of a half, is drawn at its own size (the shader takes the
/// palette's scale off its shape), so it is culled by its whole reach: one
/// whose centre stands 0.2 m past the edge of an orthographic view still
/// shows its tail there, two standard deviations out.
#[test]
fn a_skinned_splat_past_the_edge_of_the_view_shows_its_reach() {
    use support::splat_glb::{arm_clip_pack_glb, skinned_splat_glb_on};
    let mut harness = Harness::new(RendererOptions::default());
    let skeleton = serde_json::json!([
        {"name": "character", "children": [1]},
        {"name": "root", "scale": [2.0, 2.0, 2.0], "children": [2]},
        {"name": "arm", "translation": [0.0, 1.0, 0.0]},
    ]);
    #[rustfmt::skip]
    let inverse_binds = [
        0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 1.0,
        0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, -1.0, 0.0, 1.0,
    ];
    let mut body = admit(
        &mut harness,
        skinned_splat_glb_on(
            skeleton,
            &inverse_binds,
            &[Gaussian::round([0.0; 3], 0.1, [255, 0, 0, 255])],
            &[0],
        ),
    );
    let pack = admit_pack(&mut harness, arm_clip_pack_glb());
    let hash = pack.identity.clone().expect("identity");
    body.clip_packs.push(AnimationClipPack {
        asset: format!("animation-clip-pack/{}", hash.trim_start_matches("sha256:")),
        runtime_format: pack.runtime_format,
        identity: hash.clone(),
        rig: pack.rig.clone().expect("the pack's rig"),
        clips: pack.clips.clone(),
        provenance: AnimationClipPackProvenance {
            producer: "fixture".to_owned(),
            source_identity: hash,
            target_identity: body.identity.clone().expect("identity"),
            license: "CC0".to_owned(),
        },
        binding: AnimationClipPackBinding::JointNames,
        translation_fits: Vec::new(),
    });
    // The view reaches 16/9 m either side of its axis; the Gaussian's
    // centre stands 0.2 m past its right edge.
    let half_width = WIDTH as f32 / HEIGHT as f32;
    let instance = splat_instance(1, &body, [half_width + 0.2, 0.0, -3.0]);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh { asset: body },
        instance,
    ]);
    harness.play(1, sample("raise", 0.0));
    let mut view = front();
    view.projection = render_host_contracts::RendererCameraProjection::Orthographic {
        vertical_size: 2.0,
        near: 0.1,
        far: 100.0,
    };
    harness.render(&view);
    let (_, rgba) = harness.render(&view);
    assert_eq!(harness.renderer.gpu_readout().splats.instances, 1);
    let edge = at(&rgba, (WIDTH - 1, HEIGHT / 2));
    let background = at(&rgba, (4, 4));
    assert!(
        edge[0] > background[0] + 20,
        "the tail at the edge {edge:?} over {background:?}"
    );
}

/// A snapshot of the world drawn by a fresh renderer, as a scene reading
/// draws it, draws its splat instances as the running renderer does.
#[test]
fn a_fresh_renderer_draws_a_snapshots_splats_as_the_running_one() {
    let mut harness = Harness::new(RendererOptions::default());
    let mut ops = splats(
        &mut harness,
        1,
        &[
            Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 200]),
            Gaussian::round([0.2, 0.1, 0.1], 0.2, [50, 100, 200, 160]),
        ],
        [0.0, 0.0, -3.0],
    );
    let body = skinned_arm_figure(&mut harness);
    ops.push(RenderDiff::DefineAnimatedMesh {
        asset: body.clone(),
    });
    ops.push(splat_instance(2, &body, [1.0, -1.0, -5.0]));
    harness.apply(ops);
    harness.play(2, sample("raise", 0.5));
    harness.render(&front());
    let (_, running) = harness.render(&front());
    let (_, fresh) = harness.render_fresh(&front());
    assert_ne!(
        at(&running, CENTRE),
        at(&running, (4, 4)),
        "the splats draw"
    );
    assert!(
        running == fresh,
        "the fresh renderer draws the snapshot's splats alike"
    );
}

/// The skinned arm figure (`skinned_splat_glb`) with the arm pack bound by
/// joint names, its root fitted, to play `raise`.
fn skinned_arm_figure(harness: &mut Harness) -> AnimatedMeshAsset {
    use support::splat_glb::{arm_clip_pack_glb, skinned_splat_glb};
    let mut body = admit(
        harness,
        skinned_splat_glb(
            &[
                Gaussian::round([0.0, 0.5, 0.0], 0.1, [0, 255, 0, 255]),
                Gaussian::round([0.0, 1.5, 0.0], 0.1, [255, 0, 0, 255]),
            ],
            &[0, 1],
        ),
    );
    let pack = admit_pack(harness, arm_clip_pack_glb());
    let hash = pack.identity.clone().expect("identity");
    body.clip_packs.push(AnimationClipPack {
        asset: format!("animation-clip-pack/{}", hash.trim_start_matches("sha256:")),
        runtime_format: pack.runtime_format,
        identity: hash.clone(),
        rig: pack.rig.clone().expect("the pack's rig"),
        clips: pack.clips.clone(),
        provenance: AnimationClipPackProvenance {
            producer: "fixture".to_owned(),
            source_identity: hash,
            target_identity: body.identity.clone().expect("identity"),
            license: "CC0".to_owned(),
        },
        binding: AnimationClipPackBinding::JointNames,
        translation_fits: vec![AnimationClipTranslationFit {
            clip: "raise".to_owned(),
            joint: "root".to_owned(),
            scale: [1.0, 0.5, 1.0],
            offset: [0.0, 0.25, 0.0],
        }],
    });
    body
}

/// The committed splat fixtures (`fixtures/render/assets/splats`) and the
/// bytes the writer here makes for them.
fn committed_fixtures() -> [(std::path::PathBuf, Vec<u8>); 2] {
    use support::splat_glb::{arm_clip_pack_glb, skinned_splat_glb};
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/render/assets/splats");
    [
        (
            dir.join("skinned-arm.glb"),
            skinned_splat_glb(
                &[
                    Gaussian::round([0.0, 0.5, 0.0], 0.1, [0, 255, 0, 255]),
                    Gaussian::round([0.0, 1.5, 0.0], 0.1, [255, 0, 0, 255]),
                ],
                &[0, 1],
            ),
        ),
        (dir.join("arm-pack.glb"), arm_clip_pack_glb()),
    ]
}

/// Other crates' tests read the committed fixtures; they are what the
/// writer here makes (`write_the_splat_fixtures` writes them again).
#[test]
fn the_committed_splat_fixtures_are_the_writers() {
    for (path, bytes) in committed_fixtures() {
        let committed =
            std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        assert!(
            committed == bytes,
            "{} differs from its writer: run `cargo test -p render-wgpu --test splats write_the_splat_fixtures -- --ignored`",
            path.display()
        );
    }
}

#[test]
#[ignore = "writes fixtures/render/assets/splats"]
fn write_the_splat_fixtures() {
    for (path, bytes) in committed_fixtures() {
        std::fs::write(&path, bytes).expect("write the fixture");
    }
}

const RED: [u8; 4] = [230, 40, 40, 255];
const GREEN: [u8; 4] = [40, 200, 40, 255];
const HALF_BLUE: [u8; 4] = [40, 40, 220, 128];

/// A card atlas of two 16-texel tiles side by side: tile (0, 0) red in its
/// left half and green in its right, tile (1, 0) half-transparent blue.
fn atlas() -> (u32, u32, Vec<u8>) {
    let mut rgba = Vec::with_capacity(32 * 16 * 4);
    for _ in 0..16 {
        for x in 0..32 {
            rgba.extend_from_slice(match x {
                0..8 => &RED,
                8..16 => &GREEN,
                _ => &HALF_BLUE,
            });
        }
    }
    (32, 16, rgba)
}

/// `cards` as instance `handle` at `translation`, admitted as `name`.
fn cards(
    harness: &mut Harness,
    handle: u64,
    cards: &[Card],
    translation: [f32; 3],
) -> Vec<RenderDiff> {
    let (width, height, rgba) = atlas();
    let asset = admit(
        harness,
        cards_glb(cards, 16, (width, height, &rgba), None, [0.0; 3]),
    );
    vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(handle, &asset, translation),
    ]
}

/// An atlas wider than the device makes a texture is refused with its
/// asset's definition (#11812): those cards draw nothing, and the cards of
/// another asset beside them draw.
#[test]
fn cards_whose_atlas_the_device_cannot_make_are_left_out_and_reported() {
    let mut harness = Harness::new(RendererOptions::default());
    let (_, empty) = harness.render(&front());
    let width = harness.gpu.max_texture_dimension() + 1;
    let wide: Vec<u8> = (0..width * 16).flat_map(|_| RED).collect();
    let card = [Card::facing([0.0; 3], 0.5, [0, 0])];
    let refused = admit(
        &mut harness,
        cards_glb(&card, 16, (width, 16, &wide), None, [0.0; 3]),
    );
    let delta = harness
        .world
        .apply(RenderFrameDiff {
            ops: vec![
                RenderDiff::DefineAnimatedMesh {
                    asset: refused.clone(),
                },
                splat_instance(1, &refused, [-1.0, 0.0, -3.0]),
            ],
        })
        .expect("retained model admits the cards");
    let issues = harness.renderer.apply(&delta, &harness.resources);
    assert!(
        issues
            .iter()
            .any(|issue| issue.detail.contains("card atlas")
                && issue.detail.contains("could not be uploaded")),
        "{issues:?}"
    );
    let ops = cards(&mut harness, 2, &card, [1.0, 0.0, -3.0]);
    harness.apply(ops);

    let (_, rgba) = harness.render(&front());
    let focal = (HEIGHT as f32 / 2.0) / 30f32.to_radians().tan();
    let beside = |x: f32| ((WIDTH as f32 / 2.0 + focal * x / 3.0) as u32, HEIGHT / 2);
    // The second asset's card shows its tile's red half, a quarter in.
    assert_near(at(&rgba, beside(0.75)), [230, 40, 40], 3);
    assert_eq!(at(&rgba, beside(-1.0)), at(&empty, beside(-1.0)));
    assert_eq!(harness.gpu.lost(), None);
}

/// A card's tile is perspective-correct across it: turned 70° away, its
/// tile's middle, where red meets green, stands at the card's centre, not
/// at the middle of its corners on the screen (6 pixels nearer the near
/// edge here).
#[test]
fn a_turned_cards_tile_is_perspective_correct() {
    let mut harness = Harness::new(RendererOptions::default());
    let (_, empty) = harness.render(&front());
    let turn = 35f32.to_radians();
    let ops = cards(
        &mut harness,
        1,
        &[Card {
            rotation: [0.0, turn.sin(), 0.0, turn.cos()],
            ..Card::facing([0.0; 3], 1.0, [0, 0])
        }],
        [0.0, 0.0, -3.0],
    );
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    let (x, y) = CENTRE;
    assert_near(at(&rgba, (x - 3, y)), [230, 40, 40], 3);
    assert_near(at(&rgba, (x + 3, y)), [40, 200, 40], 3);
    // Past its near edge (134 pixels in) the frame is as it was.
    assert_eq!(at(&rgba, (x - 30, y)), at(&empty, (x - 30, y)));
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!(readout.refused, None);
    harness.render(&front());
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!(
        (
            readout.runs,
            readout.instances,
            readout.cards,
            readout.gaussians
        ),
        (1, 1, 1, 0)
    );
}

/// Of two cards the nearer draws over the farther whichever the GLB wrote
/// first, and a half-transparent one blends over the other in display
/// space, as the cards were trained to.
#[test]
fn a_translucent_card_blends_over_a_farther_one_in_display_space() {
    let mut harness = Harness::new(RendererOptions::default());
    let ops = cards(
        &mut harness,
        1,
        &[
            Card::facing([0.0, 0.0, 1.0], 0.5, [1, 0]),
            Card::facing([0.0; 3], 0.5, [0, 0]),
        ],
        [0.0, 0.0, -4.0],
    );
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    let over = |under: [u8; 4]| {
        let a = f32::from(HALF_BLUE[3]) / 255.0;
        [0, 1, 2]
            .map(|c| (a * f32::from(HALF_BLUE[c]) + (1.0 - a) * f32::from(under[c])).round() as i32)
    };
    let (x, y) = CENTRE;
    assert_near(at(&rgba, (x - 8, y)), over(RED), 3);
    assert_near(at(&rgba, (x + 8, y)), over(GREEN), 3);
}

/// A card's group tint and the multiplier apply as to Gaussians: the
/// tinted group draws its target in display space, and the multiplier
/// scales the colour in linear light.
#[test]
fn a_cards_group_tint_and_multiplier_apply_as_to_gaussians() {
    let mut harness = Harness::new(RendererOptions::default());
    let mut ops = cards(
        &mut harness,
        1,
        &[Card {
            group: 2,
            ..Card::facing([0.0; 3], 0.5, [0, 0])
        }],
        [0.0, 0.0, -3.0],
    );
    ops.push(RenderDiff::SetSplatGroupTints {
        handle: RenderHandle::new(1),
        tints: vec![SplatGroupTint {
            group: 2,
            target: [40.0 / 255.0, 40.0 / 255.0, 200.0 / 255.0],
            weight: 0.5,
        }],
    });
    ops.push(RenderDiff::SetSplatAppearance {
        handle: RenderHandle::new(1),
        appearance: SplatAppearance {
            multiplier: [0.5, 1.0, 1.0],
            ..SplatAppearance::default()
        },
    });
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    let (x, y) = CENTRE;
    // Red half way to blue, then its red halved in linear light.
    assert_near(
        at(&rgba, (x - 8, y)),
        [encode(decode(135) * 0.5), 40, 120],
        3,
    );
}

/// A card figure and a Gaussian figure draw in runs of their own, each
/// fogged at its own distance: a card writes the depth under it as a
/// Gaussian does.
#[test]
fn cards_and_gaussians_draw_in_runs_of_their_own_fogged_at_their_distance() {
    let mut harness = Harness::new(RendererOptions::default());
    let fog = [0.5, 0.25, 0.75];
    let mut ops = cards(
        &mut harness,
        1,
        &[Card::facing([0.0; 3], 0.5, [0, 0])],
        [-1.0, 0.0, -5.0],
    );
    let color = [200, 100, 50, 255];
    ops.extend(splats(
        &mut harness,
        2,
        &[Gaussian::round([0.0; 3], 0.4, color)],
        [1.5, 0.0, -8.0],
    ));
    ops.push(RenderDiff::Environment(EnvironmentOp::SetFog {
        fog: Some(FogDescriptor::Linear {
            color: fog,
            start: 0.0,
            end: 10.0,
        }),
    }));
    harness.apply(ops);
    let (_, rgba) = harness.render(&front());
    let fogged = |color: [u8; 4], distance: f32| -> [i32; 3] {
        let visibility = 1.0 - distance / 10.0;
        [0, 1, 2].map(|c| encode(decode(color[c]) * visibility + fog[c] * (1.0 - visibility)))
    };
    // The card's red half, a little left of its centre: fogged at the
    // distance to the card's plane along that pixel's ray.
    let (x, y) = ahead(-1.1, 0.0, -5.0);
    let distance = 5.0 * (1.0 + (1.1f32 / 5.0).powi(2)).sqrt();
    assert_near(at(&rgba, (x, y)), fogged(RED, distance), 3);
    let far = ahead(1.5, 0.0, -8.0);
    assert_near(
        at(&rgba, far),
        fogged(color, (1.5f32 * 1.5 + 64.0).sqrt()),
        3,
    );
    harness.render(&front());
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!(
        (
            readout.runs,
            readout.instances,
            readout.cards,
            readout.gaussians
        ),
        (2, 2, 1, 1)
    );
}

/// A blue core, its linear `COLOR_0` and sRGB `_ALBEDO` the same colour,
/// 5 cm behind a figure's origin.
const CORE_BLUE: [u8; 4] = [40, 40, 200, 255];

fn blue_core() -> Core {
    Core {
        half: 0.4,
        z: -0.05,
        color: [
            decode(CORE_BLUE[0]),
            decode(CORE_BLUE[1]),
            decode(CORE_BLUE[2]),
            1.0,
        ],
        albedo: Some(CORE_BLUE),
    }
}

/// A figure from `gaussians`, with `core` when given, as instance 1 three
/// metres ahead, its appearance `appearance`.
fn cored(
    harness: &mut Harness,
    gaussians: &[Gaussian],
    core: Option<Core>,
    appearance: SplatAppearance,
) -> Vec<u8> {
    let bytes = match core {
        Some(core) => splat_glb_with_core(gaussians, core),
        None => splat_glb(gaussians, [0.0; 3]),
    };
    let asset = admit(harness, bytes);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.0, -3.0]),
        RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance,
        },
    ]);
    harness.render(&front()).1
}

/// A core seals a translucent figure: where a Gaussian 60% opaque stands
/// before it, the figure's own colour shows through rather than the world
/// behind, unlit (blended in linear light, as the layer composites) and
/// lit.
#[test]
fn a_core_seals_a_translucent_figure_unlit_and_lit() {
    let figure = [Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 153])];
    let alpha = 153.0 / 255.0;
    let mut harness = Harness::new(RendererOptions::default());
    let background = at(&harness.render(&front()).1, CENTRE);
    let over = |under: [f32; 3]| {
        [0, 1, 2].map(|c| encode(decode([200, 100, 50][c]) * alpha + under[c] * (1.0 - alpha)))
    };
    let open = cored(&mut harness, &figure, None, SplatAppearance::default());
    let world = background.map(|c| decode(c as u8));
    assert_near(at(&open, CENTRE), over(world), 3);
    harness.clear();
    let sealed = cored(
        &mut harness,
        &figure,
        Some(blue_core()),
        SplatAppearance::default(),
    );
    let blue = [0, 1, 2].map(|c| decode(CORE_BLUE[c]));
    assert_near(at(&sealed, CENTRE), over(blue), 3);
    // Lit: the core takes the light, and still no world shows through.
    let lit = SplatAppearance {
        lighting: SplatLighting::Lit,
        ..SplatAppearance::default()
    };
    harness.clear();
    let open = at(&cored(&mut harness, &figure, None, lit.clone()), CENTRE);
    harness.clear();
    let sealed = at(
        &cored(&mut harness, &figure, Some(blue_core()), lit),
        CENTRE,
    );
    assert!(
        sealed[2] - sealed[0] > open[2] - open[0] + 10,
        "the blue core shows through, lit: {sealed:?} against {open:?}"
    );
}

/// A hybrid figure's base mesh draws its own material and takes the
/// figure's splat multiplier, as its splats do: halving blue halves the
/// blue of the mesh where no Gaussian covers it.
#[test]
fn a_base_mesh_takes_the_splat_multiplier() {
    // The one Gaussian stands aside, so the centre shows the mesh alone.
    let figure = [Gaussian::round([0.8, 0.0, 0.0], 0.1, [200, 100, 50, 255])];
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |multiplier| {
        harness.clear();
        let asset = admit(&mut harness, splat_glb_with_base(&figure, blue_core()));
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            splat_instance(1, &asset, [0.0, 0.0, -3.0]),
            RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    multiplier,
                    ..SplatAppearance::default()
                },
            },
        ]);
        at(&harness.render(&front()).1, CENTRE)
    };
    let plain = render([1.0; 3]);
    let halved = render([1.0, 1.0, 0.5]);
    assert!(plain[2] > plain[0] + 40, "the mesh's own blue: {plain:?}");
    assert!(
        halved[2] < plain[2] - 20,
        "halved {halved:?}, plain {plain:?}"
    );
    assert!(
        (halved[0] - plain[0]).abs() <= 3 && (halved[1] - plain[1]).abs() <= 3,
        "halved {halved:?}, plain {plain:?}"
    );
}

/// On a pixel grid a hybrid figure's base mesh draws in its blocks, not as
/// a part beside them: every block over the mesh's edge is one colour, the
/// blocks inside it the mesh's blue though no Gaussian covers them, and what
/// stands in front still hides it pixel by pixel.
#[test]
fn a_gridded_base_mesh_draws_in_the_figures_blocks() {
    const SIDE: u32 = 4;
    // The one Gaussian stands aside; the mesh is 0.8 m square at 3.05 m,
    // about 41 pixels across about the view's centre.
    let figure = [Gaussian::round([0.8, 0.0, 0.0], 0.1, [200, 100, 50, 255])];
    let mut harness = Harness::new(RendererOptions::default());
    let asset = admit(&mut harness, splat_glb_with_base(&figure, blue_core()));
    // A thin white box in front, its right edge 10 pixels left of centre,
    // inside a block.
    let edge = -10.5 * 2.0 / focal();
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                unlit: true,
                ..material("material/box", [1.0; 4], None)
            },
        },
        static_mesh(
            "mesh/box",
            box_mesh([-2.0, -0.05, -0.01], [edge, 0.05, 0.01], |_| 0),
            "material/box",
        ),
        instance(
            10,
            None,
            "mesh/box",
            transform([0.0, 0.0, -2.0], 0.0, [1.0; 3]),
        ),
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.0, -3.0]),
    ]);
    // Smooth first, so the grid takes the base mesh from its parts.
    harness.render(&front());
    harness.apply(vec![RenderDiff::SetSplatAppearance {
        handle: RenderHandle::new(1),
        appearance: SplatAppearance {
            pixel_grid: SIDE,
            pixel_coverage: 0.5,
            ..SplatAppearance::default()
        },
    }]);
    let rgba = harness.render(&front()).1;
    let (cx, cy) = CENTRE;
    // Blocks clear of the box, from well inside the mesh to past its edge.
    for block_y in (cy - 6 * SIDE..cy + 7 * SIDE).step_by(SIDE as usize) {
        for block_x in (cx - 2 * SIDE..cx + 7 * SIDE).step_by(SIDE as usize) {
            let first = at(&rgba, (block_x, block_y));
            for x in block_x..block_x + SIDE {
                for y in block_y..block_y + SIDE {
                    assert_eq!(
                        at(&rgba, (x, y)),
                        first,
                        "block ({block_x}, {block_y}) at ({x}, {y})"
                    );
                }
            }
        }
    }
    let inside = at(&rgba, (cx + 1, cy + SIDE + 1));
    assert!(
        inside[2] > inside[0] + 40 && inside[2] > inside[1] + 40,
        "the mesh's blue in its blocks: {inside:?}"
    );
    // The box where it stands, the mesh's block beside it.
    assert_eq!(at(&rgba, (cx - 12, cy)), [255, 255, 255], "the box");
    assert_eq!(at(&rgba, (cx - 10, cy)), inside, "the block beside it");
}

/// A see-through hybrid figure, three metres before an unlit green wall
/// with white bars behind it: its blue base mesh (unlit, so it draws the
/// same in the world and in the figure's layer), an orange Gaussian aside
/// over one bar, and a red one hidden behind the mesh. Returns the frame.
fn see_through_figure(harness: &mut Harness, appearance: SplatAppearance) -> Vec<u8> {
    let figure = [
        Gaussian::round([0.8, 0.0, 0.0], 0.1, [200, 100, 50, 255]),
        Gaussian::round([0.0, 0.0, -0.3], 0.15, [255, 0, 0, 255]),
    ];
    let asset = admit(harness, splat_glb_with_unlit_base(&figure, blue_core()));
    let unlit = |id: &str, color: [f32; 4]| RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            unlit: true,
            ..material(id, color, None)
        },
    };
    harness.apply(vec![
        unlit("material/wall", [0.05, 0.4, 0.1, 1.0]),
        unlit("material/bar", [1.0; 4]),
        static_mesh(
            "mesh/wall",
            box_mesh([-4.0, -3.0, -6.1], [4.0, 3.0, -6.0], |_| 0),
            "material/wall",
        ),
        // Behind the mesh's right half and behind the orange Gaussian.
        static_mesh(
            "mesh/bars",
            box_mesh([0.1, -3.0, -5.99], [0.2, 3.0, -5.98], |_| 0),
            "material/bar",
        ),
        instance(10, None, "mesh/wall", transform([0.0; 3], 0.0, [1.0; 3])),
        instance(11, None, "mesh/bars", transform([0.0; 3], 0.0, [1.0; 3])),
        instance(
            12,
            None,
            "mesh/bars",
            transform([1.45, 0.0, 0.0], 0.0, [1.0; 3]),
        ),
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.0, -3.0]),
        RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance,
        },
    ]);
    harness.render(&front()).1
}

/// A see-through figure draws as it would opaque, then blends over the world
/// at its opacity: at transparency t each pixel is (1 − t) of the opaque
/// figure's and t of the world's, in linear light, through its splats and its
/// base mesh alike, and the Gaussian the mesh hides stays hidden. At 1 it
/// draws nothing. Unlit and lit (lit, where its splats alone draw: an opaque
/// figure's mesh is lit as a world part).
#[test]
fn a_see_through_hybrid_figure_shows_the_world_through_its_splats_and_base_mesh() {
    // The mesh's centre (wall behind it), the mesh over the bar, and the
    // orange Gaussian's centre over the other bar.
    let mesh = ahead(-0.1, 0.1, -3.0);
    let mesh_bar = ahead(0.075, 0.1, -3.0);
    let splat = ahead(0.8, 0.0, -3.0);
    let mut harness = Harness::new(RendererOptions::default());
    for lighting in [SplatLighting::Unlit, SplatLighting::Lit] {
        let mut render = |transparency: f32| {
            harness.clear();
            see_through_figure(
                &mut harness,
                SplatAppearance {
                    lighting,
                    transparency,
                    ..SplatAppearance::default()
                },
            )
        };
        let (opaque, half, gone) = (render(0.0), render(0.5), render(1.0));
        if lighting == SplatLighting::Unlit {
            assert_screenshot("splat-see-through", &half);
            // The bars and the wall are the world's alone at 1.
            assert_eq!(at(&gone, mesh_bar), [255; 3], "a bar behind the mesh");
            assert_eq!(at(&gone, splat), [255; 3], "a bar behind the Gaussian");
        }
        let points: &[(u32, u32)] = match lighting {
            SplatLighting::Unlit => &[mesh, mesh_bar, splat],
            SplatLighting::Lit => &[splat],
        };
        for &point in points {
            let (figure, world) = (at(&opaque, point), at(&gone, point));
            assert!(
                (0..3).any(|c| (figure[c] - world[c]).abs() > 60),
                "{lighting:?} at {point:?}: the figure {figure:?} over the world {world:?}"
            );
            let blended = [0, 1, 2]
                .map(|c| encode(0.5 * decode(figure[c] as u8) + 0.5 * decode(world[c] as u8)));
            assert_near(at(&half, point), blended, 3);
        }
        if lighting == SplatLighting::Unlit {
            let blue = at(&opaque, mesh);
            assert!(
                blue[2] > blue[0] + 40,
                "the mesh hides the red Gaussian: {blue:?}"
            );
        }
    }
}

/// A see-through figure on a pixel grid blends its blocks over the world at
/// its opacity, base mesh and all, lit or not.
#[test]
fn a_see_through_gridded_figure_blends_its_blocks() {
    // Whole blocks inside the mesh, over the wall and over the bar.
    let mesh = ahead(-0.15, 0.15, -3.0);
    let mesh_bar = ahead(0.075, 0.15, -3.0);
    let mut harness = Harness::new(RendererOptions::default());
    for lighting in [SplatLighting::Unlit, SplatLighting::Lit] {
        let mut render = |transparency: f32| {
            harness.clear();
            see_through_figure(
                &mut harness,
                SplatAppearance {
                    lighting,
                    transparency,
                    pixel_grid: 2,
                    ..SplatAppearance::default()
                },
            )
        };
        let (opaque, half, gone) = (render(0.0), render(0.5), render(1.0));
        for point in [mesh, mesh_bar] {
            let (figure, world) = (at(&opaque, point), at(&gone, point));
            assert!(
                (0..3).any(|c| (figure[c] - world[c]).abs() > 60),
                "{lighting:?} at {point:?}: the blocks {figure:?} over the world {world:?}"
            );
            let blended = [0, 1, 2]
                .map(|c| encode(0.5 * decode(figure[c] as u8) + 0.5 * decode(world[c] as u8)));
            assert_near(at(&half, point), blended, 3);
        }
    }
}

/// Gridded figures whose blocks overlap none share a layer, and each
/// draws there as it does alone; one overlapping another takes a layer of
/// its own. Lit and unlit, each with its base mesh.
#[test]
fn gridded_figures_share_a_layer_and_draw_as_each_does_alone() {
    // Three hybrid figures abreast four metres away, each 0.8 m across
    // with 0.4 m between them, and one behind the middle one.
    let places = [
        [-1.2, 0.0, -4.0],
        [0.0, 0.0, -4.0],
        [1.2, 0.0, -4.0],
        [0.2, 0.3, -6.0],
    ];
    let figure = [Gaussian::round([0.0; 3], 0.1, [200, 100, 50, 255])];
    let mut harness = Harness::new(RendererOptions::default());
    for lighting in [SplatLighting::Unlit, SplatLighting::Lit] {
        let mut draw_with = |shown: &[usize], pixel_grid: u32| {
            harness.clear();
            let asset = admit(&mut harness, splat_glb_with_base(&figure, blue_core()));
            let mut ops = vec![RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            }];
            for &index in shown {
                ops.push(splat_instance(index as u64 + 1, &asset, places[index]));
            }
            harness.apply(ops);
            // Smooth first, so the grid takes the base meshes from their
            // parts.
            harness.render(&front());
            harness.apply(
                shown
                    .iter()
                    .map(|&index| RenderDiff::SetSplatAppearance {
                        handle: RenderHandle::new(index as u64 + 1),
                        appearance: SplatAppearance {
                            pixel_grid,
                            pixel_coverage: 0.5,
                            lighting,
                            ..SplatAppearance::default()
                        },
                    })
                    .collect(),
            );
            // The readout counts the frame before.
            harness.render(&front());
            let rgba = harness.render(&front()).1;
            (rgba, harness.renderer.gpu_readout().splats)
        };
        let (together, readout) = draw_with(&[0, 1, 2, 3], 2);
        assert_eq!(readout.runs, 2, "{lighting:?}: three abreast share a layer");
        // Each page's layer covers its blocks only: both take less than
        // the one layer the figures take smooth, which covers the view.
        let smooth = draw_with(&[0, 1, 2, 3], 0).1;
        assert_eq!(smooth.runs, 1);
        assert!(
            readout.layer_bytes < smooth.layer_bytes,
            "{lighting:?}: {} bytes gridded, {} smooth",
            readout.layer_bytes,
            smooth.layer_bytes
        );
        let empty = draw_with(&[], 2).0;
        let alone: Vec<Vec<u8>> = (0..places.len())
            .map(|index| draw_with(&[index], 2).0)
            .collect();
        // Every pixel one figure alone changes is as it draws alone.
        let mut compared = 0;
        for pixel in (0..together.len()).step_by(4) {
            let texel = |image: &[u8]| image[pixel..pixel + 4].to_vec();
            let changed: Vec<&Vec<u8>> = alone
                .iter()
                .filter(|image| texel(image) != texel(&empty))
                .collect();
            if let [only] = changed[..] {
                assert_eq!(
                    texel(&together),
                    texel(only),
                    "{lighting:?}: pixel ({}, {})",
                    pixel / 4 % WIDTH as usize,
                    pixel / 4 / WIDTH as usize
                );
                compared += 1;
            }
        }
        assert!(compared > 1500, "{lighting:?}: {compared} pixels compared");
    }
}

/// A gridded figure's appearance, `pixel_grid` 2.
fn gridded() -> SplatAppearance {
    SplatAppearance {
        pixel_grid: 2,
        pixel_coverage: 0.5,
        ..SplatAppearance::default()
    }
}

/// A page's layer kept from a frame whose grid had base meshes draws a
/// grid without them the next frame: the layer's base depth stays out of
/// that pass.
#[test]
fn a_kept_page_draws_a_grid_without_base_meshes_after_one_with_them() {
    let figure = [Gaussian::round([0.0; 3], 0.1, [200, 100, 50, 255])];
    let mut harness = Harness::new(RendererOptions::default());
    let hybrid = admit(&mut harness, splat_glb_with_base(&figure, blue_core()));
    let plain = admit(&mut harness, splat_glb(&figure, [0.0; 3]));
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: hybrid.clone(),
        },
        RenderDiff::DefineAnimatedMesh {
            asset: plain.clone(),
        },
        splat_instance(1, &hybrid, [0.0, 0.0, -4.0]),
    ]);
    // Smooth first, so the grid takes the base mesh from its parts.
    harness.render(&front());
    harness.apply(vec![RenderDiff::SetSplatAppearance {
        handle: RenderHandle::new(1),
        appearance: gridded(),
    }]);
    harness.render(&front());
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(1),
        },
        splat_instance(2, &plain, [0.0, 0.0, -4.0]),
        RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(2),
            appearance: gridded(),
        },
    ]);
    let background = at(&harness.render(&front()).1, (4, 4));
    let rgba = harness.render(&front()).1;
    assert_eq!(harness.renderer.gpu_readout().splats.runs, 1);
    assert_ne!(at(&rgba, CENTRE), background, "the plain figure draws");
}

/// Two gridded figures one before the other, by turns near and far: each
/// page takes the layer that fits it, so none is made after the first two.
/// One that no page takes is kept while it is small beside those in use,
/// and not for good.
#[test]
fn pages_take_the_layers_that_fit_them() {
    let figure = [
        Gaussian::round([-0.6, -0.6, 0.0], 0.1, [200, 100, 50, 255]),
        Gaussian::round([0.6, 0.6, 0.0], 0.1, [200, 100, 50, 255]),
    ];
    let (near, far) = ([0.0, 0.0, -2.5], [0.0, 0.0, -9.0]);
    let mut harness = Harness::new(RendererOptions::default());
    let asset = admit(&mut harness, splat_glb(&figure, [0.0; 3]));
    harness.apply(vec![RenderDiff::DefineAnimatedMesh {
        asset: asset.clone(),
    }]);
    let place = |harness: &mut Harness, handle: u64, at: Option<[f32; 3]>, there: bool| {
        let handle_of = RenderHandle::new(handle);
        let mut ops = Vec::new();
        if there {
            ops.push(RenderDiff::Destroy { handle: handle_of });
        }
        if let Some(at) = at {
            ops.push(splat_instance(handle, &asset, at));
            ops.push(RenderDiff::SetSplatAppearance {
                handle: handle_of,
                appearance: gridded(),
            });
        }
        harness.apply(ops);
    };
    // The layers made and the bytes held in a frame: the readout counts the
    // frame before.
    let drawn = |harness: &mut Harness| {
        harness.render(&front());
        let made = harness.renderer.gpu_readout().splats.layers_made;
        harness.render(&front());
        let now = harness.renderer.gpu_readout().splats;
        (now.runs, made + now.layers_made, now.layer_bytes)
    };
    place(&mut harness, 1, Some(near), false);
    place(&mut harness, 2, Some(far), false);
    let (runs, _, both) = drawn(&mut harness);
    assert_eq!(runs, 2, "a page each");
    for turn in 0..6 {
        let (first, second) = if turn % 2 == 0 {
            (far, near)
        } else {
            (near, far)
        };
        place(&mut harness, 1, Some(first), true);
        place(&mut harness, 2, Some(second), true);
        assert_eq!(drawn(&mut harness), (2, 0, both), "turn {turn}");
    }
    // The far one leaves: its layer waits, though not for good.
    place(&mut harness, 2, None, true);
    assert_eq!(drawn(&mut harness), (1, 0, both), "a small layer waits");
    for _ in 0..130 {
        harness.render(&front());
    }
    let (_, made, one) = drawn(&mut harness);
    assert_eq!(made, 0);
    assert!(one < both, "the layer nobody took is gone: {one} of {both}");
    // The near one goes far: the large layer is more than half of what is
    // then in use, and goes at once.
    place(&mut harness, 1, Some(far), true);
    drawn(&mut harness);
    assert_eq!(drawn(&mut harness).2, both - one, "only the small layer");
}

/// A page draws in a layer larger than it needs as in one made for it.
#[test]
fn a_page_looks_the_same_in_a_larger_layer() {
    let figure = [
        Gaussian::round([-0.4, -0.3, 0.0], 0.15, [200, 100, 50, 255]),
        Gaussian::round([0.4, 0.3, 0.0], 0.15, [50, 100, 200, 255]),
    ];
    let draw = |distances: &[f32]| {
        let mut harness = Harness::new(RendererOptions::default());
        let asset = admit(&mut harness, splat_glb(&figure, [0.0; 3]));
        harness.apply(vec![RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        }]);
        for (index, distance) in distances.iter().enumerate() {
            let handle = RenderHandle::new(1);
            let mut ops = Vec::new();
            if index > 0 {
                ops.push(RenderDiff::Destroy { handle });
            }
            ops.push(splat_instance(1, &asset, [0.0, 0.0, -distance]));
            ops.push(RenderDiff::SetSplatAppearance {
                handle,
                appearance: gridded(),
            });
            harness.apply(ops);
            harness.render(&front());
        }
        let rgba = harness.render(&front()).1;
        (rgba, harness.renderer.gpu_readout().splats.layer_bytes)
    };
    let (alone, small) = draw(&[4.0]);
    let (after, large) = draw(&[2.0, 4.0]);
    assert!(large > small, "its layer is the near figure's: {large}");
    assert!(after == alone, "the same picture");
}

/// A smooth run's layer goes with the target: drawn into a smaller target
/// after a larger one, it is made at the smaller one's size, which the
/// target's depth has.
#[test]
fn a_smooth_layer_follows_a_shrinking_target() {
    let figure = [Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 255])];
    let mut harness = Harness::new(RendererOptions::default());
    let asset = admit(&mut harness, splat_glb(&figure, [0.0; 3]));
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.0, -3.0]),
    ]);
    // The readout counts the frame before.
    harness.render(&front());
    harness.render(&front());
    let large = harness.renderer.gpu_readout().splats.layer_bytes;
    harness.target = render_wgpu::OffscreenTarget::new(&harness.gpu, WIDTH / 2, HEIGHT / 2, 4);
    harness.render(&front());
    let rgba = harness.render(&front()).1;
    let small = harness.renderer.gpu_readout().splats.layer_bytes;
    assert_eq!(small * 4, large, "the layer has the smaller target's size");
    let centre = (((HEIGHT / 4) * (WIDTH / 2) + WIDTH / 4) * 4) as usize;
    assert!(
        rgba[centre] > 100,
        "the figure draws: {:?}",
        &rgba[centre..centre + 4]
    );
}

/// A gridded hybrid figure fades its Gaussians out over its base mesh as a
/// smooth one does: short of `fade_far` both draw, and past it the mesh
/// still draws in its blocks while the Gaussians are gone.
#[test]
fn a_gridded_base_mesh_outlasts_the_splats_fade() {
    // The one Gaussian stands aside; the mesh is at the view's centre.
    let figure = [Gaussian::round([0.8, 0.0, 0.0], 0.1, [200, 100, 50, 255])];
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |fade_far: f32| {
        harness.clear();
        let asset = admit(&mut harness, splat_glb_with_base(&figure, blue_core()));
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            splat_instance(1, &asset, [0.0, 0.0, -3.0]),
            RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    pixel_grid: 2,
                    pixel_coverage: 0.5,
                    fade_near: 1.0,
                    fade_far,
                    ..SplatAppearance::default()
                },
            },
        ]);
        harness.render(&front()).1
    };
    let background = at(&render(2.0), (4, 4));
    let gaussian = ahead(0.8, 0.0, -3.0);
    for (fade_far, splats) in [(40.0, true), (2.0, false)] {
        let rgba = render(fade_far);
        let mesh = at(&rgba, CENTRE);
        assert!(
            mesh[2] > mesh[0] + 40 && mesh[2] > mesh[1] + 40,
            "the mesh's blue with fade_far {fade_far}: {mesh:?}"
        );
        let aside = at(&rgba, gaussian);
        assert_eq!(
            aside != background,
            splats,
            "the Gaussian with fade_far {fade_far}: {aside:?} against {background:?}"
        );
    }
}

/// On a pixel grid a hybrid figure's base mesh still casts, through the
/// splat casters' pass: flat a metre over the floor, the sun slanting past
/// it, it darkens the floor where the Gaussians alone cast nothing.
#[test]
fn a_gridded_base_mesh_casts() {
    let options = RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    // A faint, tiny Gaussian: the shadow is the base mesh's.
    let figure = [Gaussian::round([0.0; 3], 0.005, [200, 200, 200, 8])];
    let view = camera([1.0, 4.0, 0.0], 0.0, -89.9);
    let mut harness = Harness::new(options);
    let mut floor_at = |based: bool| {
        harness.clear();
        let bytes = if based {
            splat_glb_with_base(&figure, blue_core())
        } else {
            splat_glb(&figure, [0.0; 3])
        };
        let asset = admit(&mut harness, bytes);
        let turn = std::f32::consts::FRAC_PI_4;
        let mut create = splat_instance(1, &asset, [0.0, 1.0, 0.0]);
        if let RenderDiff::CreateAnimatedMeshInstance { instance, .. } = &mut create {
            instance.transform.rotation = [turn.sin(), 0.0, 0.0, turn.cos()];
            instance.splat.pixel_grid = 4;
            instance.splat.pixel_coverage = 0.5;
            instance.splat.shadow_caster = SplatShadowCaster::None;
        }
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh { asset },
            create,
            RenderDiff::CreateLight {
                handle: RenderHandle::new(20),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0; 3],
                    intensity: 3.0,
                    enabled: true,
                    direction: [1.0, -1.0, 0.05],
                    range: None,
                    shadow_intent: LightShadowIntent::Requested,
                    shadow: Default::default(),
                },
            },
            RenderDiff::DefineMaterial {
                material: material("material/floor", [0.6, 0.6, 0.6, 1.0], None),
            },
            static_mesh(
                "mesh/floor",
                box_mesh([-5.0, -0.1, -5.0], [5.0, 0.0, 5.0], |_| 0),
                "material/floor",
            ),
            instance(30, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
        ]);
        luminance(at(&harness.render(&view).1, CENTRE))
    };
    let open = floor_at(false);
    let under = floor_at(true);
    assert!(
        open > under + 100,
        "open {open}, under the base mesh {under}"
    );
}

/// A core is opaque and writes the depth: a Gaussian behind it inside the
/// figure is hidden, and the core draws its colour times the multiplier.
#[test]
fn a_core_hides_the_gaussians_behind_it_and_takes_the_multiplier() {
    let figure = [Gaussian::round([0.0, 0.0, -0.2], 0.3, [40, 200, 40, 255])];
    let mut harness = Harness::new(RendererOptions::default());
    let multiplier = [0.5, 1.0, 1.0];
    let rgba = cored(
        &mut harness,
        &figure,
        Some(blue_core()),
        SplatAppearance {
            multiplier,
            ..SplatAppearance::default()
        },
    );
    assert_near(
        at(&rgba, CENTRE),
        [0, 1, 2].map(|c| encode(decode(CORE_BLUE[c]) * multiplier[c])),
        2,
    );
}

/// On a pixel grid a figure draws no core: its blocks are as a figure
/// without one draws them.
#[test]
fn a_gridded_figure_draws_as_without_its_core() {
    let figure = [Gaussian::round([0.0; 3], 0.3, [200, 100, 50, 153])];
    let gridded = SplatAppearance {
        pixel_grid: 4,
        pixel_coverage: 0.5,
        ..SplatAppearance::default()
    };
    let mut harness = Harness::new(RendererOptions::default());
    let without = cored(&mut harness, &figure, None, gridded.clone());
    harness.clear();
    let with = cored(&mut harness, &figure, Some(blue_core()), gridded);
    assert!(with == without, "a gridded figure's core draws nothing");
}

/// A core casts only when its figure casts as its core: a horizontal core a
/// metre over the floor, the sun slanting past it, darkens the floor with
/// `SplatShadowCaster::Core` and leaves it lit otherwise. It casts as well
/// see-through, invisible or on a pixel grid, where it draws nowhere.
#[test]
fn a_core_casts_only_as_the_cores_caster() {
    let options = RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    // A faint, tiny Gaussian: the shadow is the core's.
    let figure = [Gaussian::round([0.0; 3], 0.005, [200, 200, 200, 8])];
    let view = camera([1.0, 4.0, 0.0], 0.0, -89.9);
    let mut harness = Harness::new(options);
    let mut floor_at = |caster: SplatShadowCaster, transparency: f32, pixel_grid: u32| {
        harness.clear();
        let asset = admit(&mut harness, splat_glb_with_core(&figure, blue_core()));
        // Turned to lie flat a metre over the floor, facing down: the
        // shadow pass draws a caster's back faces, as a closed core's are.
        let turn = std::f32::consts::FRAC_PI_4;
        let mut create = splat_instance(1, &asset, [0.0, 1.0, 0.0]);
        if let RenderDiff::CreateAnimatedMeshInstance { instance, .. } = &mut create {
            instance.transform.rotation = [turn.sin(), 0.0, 0.0, turn.cos()];
            instance.splat.shadow_caster = caster;
            instance.splat.transparency = transparency;
            instance.splat.pixel_grid = pixel_grid;
        }
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh { asset },
            create,
            RenderDiff::CreateLight {
                handle: RenderHandle::new(20),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0; 3],
                    intensity: 3.0,
                    enabled: true,
                    direction: [1.0, -1.0, 0.05],
                    range: None,
                    shadow_intent: LightShadowIntent::Requested,
                    shadow: Default::default(),
                },
            },
            RenderDiff::DefineMaterial {
                material: material("material/floor", [0.6, 0.6, 0.6, 1.0], None),
            },
            static_mesh(
                "mesh/floor",
                box_mesh([-5.0, -0.1, -5.0], [5.0, 0.0, 5.0], |_| 0),
                "material/floor",
            ),
            instance(30, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
        ]);
        luminance(at(&harness.render(&view).1, CENTRE))
    };
    let open = floor_at(SplatShadowCaster::None, 0.0, 0);
    let ellipsoids = floor_at(SplatShadowCaster::Ellipsoids, 0.0, 0);
    let core = floor_at(SplatShadowCaster::Core, 0.0, 0);
    assert!(open > core + 100, "open {open}, under its core {core}");
    for (transparency, pixel_grid) in [(0.5, 0), (1.0, 0), (0.0, 4)] {
        let layered = floor_at(SplatShadowCaster::Core, transparency, pixel_grid);
        assert!(
            (layered - core).abs() < 8,
            "transparency {transparency}, grid {pixel_grid}: under its core {core}, {layered}"
        );
        let uncast = floor_at(SplatShadowCaster::None, transparency, pixel_grid);
        assert!(
            (uncast - open).abs() < 8,
            "transparency {transparency}, grid {pixel_grid}: open {open}, {uncast}"
        );
    }
    assert!(
        (ellipsoids - open).abs() < 30,
        "a faint Gaussian's ellipsoid, not its core: open {open}, {ellipsoids}"
    );
}

/// A sheet of Gaussians, 21 by 13, `spacing` apart in x and y, coloured by
/// row and opaque, facing the camera.
fn sheet(spacing: f32) -> Vec<Gaussian> {
    (-10..=10)
        .flat_map(|i| (-6..=6).map(move |j| (i, j)))
        .map(|(i, j)| {
            Gaussian::round(
                [i as f32 * spacing, j as f32 * spacing, 0.0],
                spacing * 0.6,
                [(120 + i * 6) as u8, 100, (120 + j * 8) as u8, 255],
            )
        })
        .collect()
}

/// The frame `ops` draw from the front with `antialiasing`, with occlusion
/// culling off and on, and with it on the splats projected and kept (the
/// kept count is read back a frame or two late, so several frames are
/// drawn).
fn culled_and_not(
    antialiasing: Antialiasing,
    ops: impl Fn(&mut Harness) -> Vec<RenderDiff>,
) -> (Vec<u8>, Vec<u8>, (u64, u64)) {
    let frame = |occlusion_culling: bool| {
        let mut harness = Harness::new(RendererOptions::default());
        let mut diffs = ops(&mut harness);
        diffs.push(RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing,
                    occlusion_culling,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            },
        ));
        harness.apply(diffs);
        let mut rgba = Vec::new();
        for _ in 0..4 {
            rgba = harness.render(&front()).1;
        }
        let readout = harness.renderer.gpu_readout().splats;
        (
            rgba,
            (
                readout.gaussians + readout.cards,
                readout.surviving_gaussians + readout.surviving_cards,
            ),
        )
    };
    let (open, (projected, kept)) = frame(false);
    assert_eq!(
        projected, kept,
        "without culling every splat in view is kept"
    );
    let (culled, counts) = frame(true);
    (open, culled, counts)
}

/// An opaque wall before the left half of the view.
fn wall() -> Vec<RenderDiff> {
    vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                unlit: true,
                ..material("material/wall", [0.2, 0.6, 0.3, 1.0], None)
            },
        },
        static_mesh(
            "mesh/wall",
            box_mesh([-3.0, -2.0, -0.1], [0.0, 2.0, 0.1], |_| 0),
            "material/wall",
        ),
        instance(
            40,
            None,
            "mesh/wall",
            transform([0.0, 0.0, -2.5], 0.0, [1.0; 3]),
        ),
    ]
}

/// With occlusion culling, Gaussians behind the opaque world are dropped
/// before the sort, and the frame is the same to the byte, without and with
/// MSAA: a wall hides the left half of a sheet of Gaussians, a pillar a
/// strip of it.
#[test]
fn gaussians_hidden_behind_the_world_are_culled_without_a_change() {
    for antialiasing in [Antialiasing::Off, Antialiasing::Msaa4] {
        gaussians_behind_the_world(antialiasing);
    }
}

fn gaussians_behind_the_world(antialiasing: Antialiasing) {
    let (open, culled, (projected, kept)) = culled_and_not(antialiasing, |harness| {
        let mut ops = splats(harness, 1, &sheet(0.1), [0.0, 0.0, -4.0]);
        ops.extend(wall());
        ops.extend([
            static_mesh(
                "mesh/pillar",
                box_mesh([0.4, -2.0, -0.1], [0.5, 2.0, 0.1], |_| 0),
                "material/wall",
            ),
            instance(
                41,
                None,
                "mesh/pillar",
                transform([0.0, 0.0, -3.0], 0.0, [1.0; 3]),
            ),
        ]);
        ops
    });
    assert!(open == culled, "culling changed the frame");
    assert!(
        kept < projected * 2 / 3 && kept > projected / 4,
        "{kept} of {projected} kept"
    );
}

/// Cards behind the wall are culled by their nearest corner's depth, and
/// cards turned toward it, reaching through it, are kept.
#[test]
fn cards_hidden_behind_the_world_are_culled_without_a_change() {
    let turn = 40f32.to_radians();
    let cards_sheet: Vec<Card> = (-10i32..=10)
        .flat_map(|i| (-6..=6).map(move |j| (i, j)))
        .map(|(i, j)| Card {
            // Every third column turned about y, its near edge reaching
            // toward the wall.
            rotation: if i % 3 == 0 {
                [0.0, turn.sin(), 0.0, turn.cos()]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            },
            ..Card::facing(
                [i as f32 * 0.1, j as f32 * 0.1, 0.0],
                0.06,
                [(i + j).rem_euclid(2) as u16, 0],
            )
        })
        .collect();
    let (open, culled, (projected, kept)) = culled_and_not(Antialiasing::Off, |harness| {
        let mut ops = cards(harness, 1, &cards_sheet, [0.0, 0.0, -4.0]);
        ops.extend(wall());
        ops
    });
    assert!(open == culled, "culling changed the frame");
    assert!(kept < projected * 7 / 10, "{kept} of {projected} kept");
}

/// A card standing half before the wall and half behind it is kept, however
/// little of it shows: its nearest corner decides.
#[test]
fn a_card_reaching_through_the_wall_is_drawn_with_culling() {
    for turn in [-65f32, 65.0] {
        let half = (0.5 * turn).to_radians();
        let card = Card {
            rotation: [0.0, half.sin(), 0.0, half.cos()],
            ..Card::facing([0.0; 3], 0.3, [0, 0])
        };
        let (open, culled, (projected, kept)) = culled_and_not(Antialiasing::Off, |harness| {
            // On the wall's face.
            let mut ops = cards(harness, 1, &[card], [-0.7, 0.0, -2.4]);
            ops.extend(wall());
            ops
        });
        assert!(
            open == culled,
            "{turn} degrees: culling dropped what the card shows"
        );
        assert_eq!((projected, kept), (1, 1), "{turn} degrees");
    }
}

/// A figure's core hides the Gaussians behind it: they are culled, and the
/// frame is the same.
#[test]
fn gaussians_behind_a_core_are_culled_without_a_change() {
    let (open, culled, (projected, kept)) = culled_and_not(Antialiasing::Off, |harness| {
        // A sheet in front of the core and one behind it.
        let mut figure: Vec<Gaussian> = sheet(0.03)
            .into_iter()
            .map(|g| Gaussian {
                centre: [g.centre[0], g.centre[1], 0.05],
                color: [g.color[0], g.color[1], g.color[2], 128],
                ..g
            })
            .collect();
        figure.extend(sheet(0.03).into_iter().map(|g| Gaussian {
            centre: [g.centre[0], g.centre[1], -0.2],
            ..g
        }));
        let asset = admit(harness, splat_glb_with_core(&figure, blue_core()));
        vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            splat_instance(1, &asset, [0.0, 0.0, -3.0]),
        ]
    });
    assert!(open == culled, "culling changed the frame");
    // The front sheet is kept whole; of the back one, all but what the
    // test's coarse texels cannot rule out at the core's edge is culled.
    assert!(
        kept >= projected / 2 && kept < projected * 3 / 4,
        "{kept} of {projected} kept"
    );
}

/// A card facing the camera three metres ahead, carrying tile (0, 0) (red
/// in its left half), with its normal `normal` when given, lit when `lit`
/// with a light floor of `floor`, under a sun shining along `sun`, its
/// colour drawn from `albedo` (an atlas of the same tiles) when given.
fn lit_card(
    harness: &mut Harness,
    lit: bool,
    floor: f32,
    sun: [f32; 3],
    normal: Option<[f32; 3]>,
    albedo: Option<&[u8]>,
) {
    let (width, height, rgba) = atlas();
    let card = Card {
        normal,
        ..Card::facing([0.0; 3], 0.5, [0, 0])
    };
    let asset = admit(
        harness,
        cards_glb(&[card], 16, (width, height, &rgba), albedo, [0.0; 3]),
    );
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.0, -3.0]),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(20),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: sun,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance: SplatAppearance {
                lighting: if lit {
                    SplatLighting::Lit
                } else {
                    SplatLighting::Unlit
                },
                light_floor: floor,
                ..SplatAppearance::default()
            },
        },
    ]);
}

/// Lit, a card takes the world's light at its normal: bright with the sun
/// before it, its light floor with the sun behind, its hue kept, and the
/// same under a temporal stage, where its normal takes a target of its own.
#[test]
fn a_lit_card_takes_the_suns_light_at_its_normal_down_to_its_floor() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    let left = (CENTRE.0 - 8, CENTRE.1);
    let mut harness = Harness::new(options);
    let mut render = |lit, sun| {
        harness.clear();
        lit_card(&mut harness, lit, 0.25, sun, Some([0.0, 0.0, 1.0]), None);
        at(&harness.render(&front()).1, left)
    };
    assert_near(render(false, [0.0, 0.0, -1.0]), [230, 40, 40], 3);
    let before = render(true, [0.0, 0.0, -1.0]);
    let behind = render(true, [0.0, 0.0, 1.0]);
    assert!(
        luminance(before) > luminance(behind) + 150,
        "sun before {before:?}, behind {behind:?}"
    );
    // Behind, a quarter of the baked colour in linear light (its alpha
    // 0.99 lets a hundredth of the dark background through).
    let quarter = |byte: u8| encode(decode(byte) * 0.25);
    assert_near(behind, [quarter(230), quarter(40), quarter(40)], 3);
    assert!(before[0] > before[1] + 40, "{before:?}");
    let temporal = |sun| {
        let mut harness = Harness::new(options);
        lit_card(&mut harness, true, 0.25, sun, Some([0.0, 0.0, 1.0]), None);
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Temporal,
                    render_scale: 1.0,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            },
        )]);
        let samples = harness.renderer.samples();
        harness.target = render_wgpu::OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
        let mut rgba = Vec::new();
        for _ in 0..16 {
            rgba = harness.render(&front()).1;
        }
        at(&rgba, left)
    };
    assert_near(temporal([0.0, 0.0, -1.0]), before, 3);
    assert_near(temporal([0.0, 0.0, 1.0]), behind, 3);
}

/// Lit, a card draws its colour from its albedo atlas, with `Material` or
/// without; unlit, from its colour atlas.
#[test]
fn a_lit_card_draws_its_albedo_atlas_and_an_unlit_one_its_colour() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    // The albedo: every texel blue, opaque.
    let (_, _, colour) = atlas();
    let blue: Vec<u8> = colour
        .chunks(4)
        .flat_map(|_| [40u8, 60, 220, 255])
        .collect();
    let mut harness = Harness::new(options);
    let mut render = |lit, material| {
        harness.clear();
        lit_card(
            &mut harness,
            lit,
            0.0,
            [0.0, 0.0, -1.0],
            Some([0.0, 0.0, 1.0]),
            Some(&blue),
        );
        if material {
            harness.apply(vec![RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    lighting: SplatLighting::Lit,
                    material: true,
                    ..SplatAppearance::default()
                },
            }]);
        }
        at(&harness.render(&front()).1, (CENTRE.0 - 8, CENTRE.1))
    };
    assert_near(render(false, false), [230, 40, 40], 3);
    let lit = render(true, false);
    assert!(
        lit[2] > lit[1] && lit[2] > lit[0],
        "lit {lit:?} draws the albedo's blue"
    );
    // Under `Material` too (#11886): a card has no material, so it draws
    // its albedo atlas as without.
    assert_near(render(true, true), lit, 2);
}

const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// A 3 × 3 atlas of 16-texel tiles: the middle one `middle`, green tiles to
/// its left and above, clear ones to its right and below, and the corners
/// clear.
fn checkered_atlas(middle: impl Fn(u32, u32) -> [u8; 4]) -> (u32, u32, Vec<u8>) {
    let rgba = (0..48)
        .flat_map(|y| (0..48).map(move |x| (x, y)))
        .flat_map(|(x, y)| match (x / 16, y / 16) {
            (1, 1) => middle(x % 16, y % 16),
            (0, 1) | (1, 0) => GREEN,
            _ => CLEAR,
        })
        .collect();
    (48, 48, rgba)
}

/// `tile` of `atlas` on a card `half` metres across at `distance` ahead,
/// turned `turn` degrees about y, before whatever `behind` draws: the
/// frame.
fn card_frame(
    harness: &mut Harness,
    atlas: (u32, u32, &[u8]),
    tile: [u16; 2],
    half: f32,
    distance: f32,
    turn: f32,
    behind: &[Card],
) -> Vec<u8> {
    let turn = (turn / 2.0).to_radians();
    let rotation = [0.0, turn.sin(), 0.0, turn.cos()];
    harness.clear();
    card_frame_at(harness, atlas, tile, half, distance, rotation, behind)
}

/// A harness with the `splatCardLevelBias` setting at `bias`, set as a
/// product sets it.
fn biased(bias: f32) -> Harness {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                splat_card_level_bias: bias,
                ..harness.renderer.options().settings
            },
        },
    )]);
    harness
}

/// `card_frame` turned by `rotation` (a quaternion xyzw), added to the
/// harness as it is.
fn card_frame_at(
    harness: &mut Harness,
    atlas: (u32, u32, &[u8]),
    tile: [u16; 2],
    half: f32,
    distance: f32,
    rotation: [f32; 4],
    behind: &[Card],
) -> Vec<u8> {
    let mut cards = vec![Card {
        rotation,
        ..Card::facing([0.0; 3], half, tile)
    }];
    cards.extend_from_slice(behind);
    let asset = admit(harness, cards_glb(&cards, 16, atlas, None, [0.0; 3]));
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.0, -distance]),
    ]);
    harness.render(&front()).1
}

/// Minified, a card reads its atlas's smaller levels without reaching the
/// tiles beside its own (#11948): the middle tile of an atlas, red, with
/// green and clear tiles round it draws as the same tile does where every
/// tile is red, its colour and its alpha alike, from 16 pixels across to
/// 2 and turned 70° and 80° away, down to the 1 × 1 level.
#[test]
fn a_minified_card_reads_no_tile_but_its_own() {
    let mut harness = Harness::new(RendererOptions::default());
    let (width, height, checkered) = checkered_atlas(|_, _| RED);
    let red: Vec<u8> = checkered.chunks(4).flat_map(|_| RED).collect();
    for pixels in [16.0, 8.0, 4.0, 2.0] {
        for turn in [0.0, 70.0, 80.0] {
            let mut frame = |atlas: &[u8]| {
                card_frame(
                    &mut harness,
                    (width, height, atlas),
                    [1, 1],
                    0.5,
                    focal() / pixels,
                    turn,
                    &[],
                )
            };
            let (checkered, red) = (frame(&checkered), frame(&red));
            let leaks = (0..HEIGHT)
                .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
                .filter(|&pixel| {
                    let (a, b) = (at(&checkered, pixel), at(&red, pixel));
                    a.iter().zip(b).any(|(a, b)| (a - b).abs() > 1)
                })
                .count();
            assert_eq!(leaks, 0, "{pixels} pixels across, turned {turn}°");
            assert!(
                (0..HEIGHT)
                    .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
                    .any(|pixel| at(&red, pixel)[0] > at(&red, pixel)[1] + 20),
                "{pixels} pixels across, turned {turn}°: the card draws"
            );
        }
    }
}

/// Minified, a card's opaque texels beside transparent black ones do not
/// darken (#11948): a tile with a block of orange on transparent black,
/// over a card of the same orange behind it, leaves that card's colour
/// wherever it draws, wherever it reads only smaller levels.
#[test]
fn a_minified_cards_edges_do_not_darken() {
    let mut harness = Harness::new(RendererOptions::default());
    const ORANGE: [u8; 4] = [220, 140, 40, 255];
    let block = |x: u32, y: u32| {
        if (3..12).contains(&x) && (5..11).contains(&y) {
            ORANGE
        } else {
            CLEAR
        }
    };
    let (width, height, mut rgba) = checkered_atlas(block);
    // Tile (2, 2) orange throughout, for the card behind.
    for y in 32..48 {
        for x in 32..48 {
            let at = ((y * 48 + x) * 4) as usize;
            rgba[at..at + 4].copy_from_slice(&ORANGE);
        }
    }
    // At the default bias, from 5.3 pixels across (15 texels over them,
    // 2^1.5 a pixel) down it reads no level-0 texel, whose straight-alpha
    // filter darkens its edges as the cards were trained.
    for pixels in [5.0, 4.0, 3.0, 2.0] {
        let distance = focal() / pixels;
        let behind = Card::facing([0.0, 0.0, -0.1 * distance], 0.1 * distance, [2, 2]);
        let frame = card_frame(
            &mut harness,
            (width, height, &rgba),
            [1, 1],
            0.5,
            distance,
            0.0,
            &[behind],
        );
        // The card behind alone, a little to the side.
        let (x, y) = CENTRE;
        let orange = at(&frame, (x - 10, y));
        assert_near(orange, [220, 140, 40], 4);
        for pixel in (x - 4..x + 4).flat_map(|x| (y - 4..y + 4).map(move |y| (x, y))) {
            assert_near(at(&frame, pixel), orange, 1);
        }
    }
}

/// A figure a metre square of 12 × 12 overlapping cards facing +z, each
/// its own 16-texel tile of an atlas of single-texel noise, 4 × 36 tiles
/// of opaque texels, every fourth texel of a tile's edges clear.
fn noisy_figure() -> (Vec<Card>, (u32, u32, Vec<u8>)) {
    const SIDE: u32 = 12;
    let mut state = 0x2545_f491_u32;
    let mut noise = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    };
    let (width, height) = (16 * 4, 16 * 36);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let clear = [x % 16, y % 16].iter().any(|&t| !(3..13).contains(&t));
            let value = noise();
            rgba.extend_from_slice(&if clear {
                CLEAR
            } else {
                [value, noise(), 255 - value, 255]
            });
        }
    }
    let step = 1.0 / SIDE as f32;
    let cards = (0..SIDE * SIDE)
        .map(|index| {
            let (column, row) = (index % SIDE, index / SIDE);
            Card::facing(
                [
                    (column as f32 + 0.5) * step - 0.5,
                    (row as f32 + 0.5) * step - 0.5,
                    0.001 * (index % 7) as f32,
                ],
                0.7 * step,
                [(index % 4) as u16, (index / 4) as u16],
            )
        })
        .collect();
    (cards, (width, height, rgba))
}

/// The far shimmer of [`noisy_figure`] backing away from 2 to 7.5 times
/// its height in 32 frames: over the farther half, the mean of each
/// frame's second difference in time, |F₊ − 2F + F₋| over its channels,
/// per pixel the figure covers, out of 255. Unlit, its colour atlas
/// shimmers; lit under `Material`, its albedo atlas (the colour atlas's
/// alpha over flat grey).
fn far_shimmer(material: bool) -> f64 {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    let mut harness = Harness::new(options);
    let (_, empty) = harness.render(&front());
    let (cards, (width, height, noise)) = noisy_figure();
    let grey: Vec<u8> = noise
        .chunks(4)
        .flat_map(|texel| [128, 128, 128, texel[3]])
        .collect();
    let (colour, albedo) = if material {
        (&grey, Some(noise.as_slice()))
    } else {
        (&noise, None)
    };
    let asset = admit(
        &mut harness,
        cards_glb(&cards, 16, (width, height, colour), albedo, [0.0; 3]),
    );
    let mut ops = vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.0, -2.0]),
    ];
    if material {
        ops.extend([
            RenderDiff::CreateLight {
                handle: RenderHandle::new(20),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0; 3],
                    intensity: 1.5,
                    enabled: true,
                    direction: [0.0, 0.0, -1.0],
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            },
            RenderDiff::SetSplatAppearance {
                handle: RenderHandle::new(1),
                appearance: SplatAppearance {
                    lighting: SplatLighting::Lit,
                    material: true,
                    ..SplatAppearance::default()
                },
            },
        ]);
    }
    harness.apply(ops);
    const FRAMES: usize = 32;
    let frames: Vec<Vec<u8>> = (0..FRAMES)
        .map(|frame| {
            let distance = 2.0 * 3.75f64.powf(frame as f64 / (FRAMES - 1) as f64);
            harness
                .render(&camera([0.0, 0.0, distance - 2.0], 0.0, 0.0))
                .1
        })
        .collect();
    let shimmer: Vec<f64> = (FRAMES / 2..FRAMES - 1)
        .map(|frame| {
            let (before, now, after) = (&frames[frame - 1], &frames[frame], &frames[frame + 1]);
            let mut sum = 0.0;
            let mut covered = 0;
            for pixel in 0..(WIDTH * HEIGHT) as usize {
                let channels = pixel * 4..pixel * 4 + 3;
                if now[channels.clone()] != empty[channels.clone()] {
                    covered += 1;
                }
                sum += channels
                    .map(|c| {
                        (f64::from(after[c]) - 2.0 * f64::from(now[c]) + f64::from(before[c])).abs()
                    })
                    .sum::<f64>()
                    / 3.0;
            }
            sum / f64::from(covered.max(1)) / 255.0
        })
        .collect();
    shimmer.iter().sum::<f64>() / shimmer.len() as f64
}

/// Backing away, a card figure shimmers far less than when its cards read
/// only their atlas's first level (#11948): unlit, from its colour atlas,
/// and lit under `Material`, from its albedo atlas, at the default level
/// bias. Level 0 alone gave 0.43 and 0.043 here, the levels 0.084 and
/// 0.029 at the default and 0.060 and 0.024 at a bias of 0.
#[test]
fn a_card_figure_backing_away_hardly_shimmers() {
    let unlit = far_shimmer(false);
    assert!(unlit < 0.2, "unlit far shimmer {unlit:.4}");
    let material = far_shimmer(true);
    assert!(material < 0.033, "far shimmer under Material {material:.4}");
}

/// Close up, a card reads only its atlas's first level, as before
/// (#11948): a tile of single-texel black and white checks, four pixels a
/// texel, keeps its checks black and white.
#[test]
fn a_close_card_reads_its_atlas_as_it_is() {
    let mut harness = Harness::new(RendererOptions::default());
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    let (width, height, rgba) =
        checkered_atlas(|x, y| if (x + y) % 2 == 0 { WHITE } else { BLACK });
    let frame = card_frame(
        &mut harness,
        (width, height, &rgba),
        [1, 1],
        0.5,
        focal() / 64.0,
        0.0,
        &[],
    );
    let (x, y) = CENTRE;
    let checks = (x - 28..x + 28).flat_map(|x| (y - 28..y + 28).map(move |y| (x, y)));
    let (mut white, mut black) = (0, 0);
    for pixel in checks {
        let [r, g, b] = at(&frame, pixel);
        white += usize::from(r.min(g).min(b) > 192);
        black += usize::from(r.max(g).max(b) < 63);
    }
    // Each check is about 4 × 4 pixels, filtered bilinearly: the pixels
    // nearest its centre are within a quarter of white or black (224 and
    // 232 here). Half of level 1, an even grey, leaves none.
    assert!(
        white > 150 && black > 150,
        "{white} white, {black} black of 3136"
    );
}

/// The `splatCardLevelBias` setting moves the level a minified card reads
/// (#11948): single-texel black and white checks at 1.33 texels a pixel
/// keep their contrast at the default (level 0), lose some of it at 0
/// (level 0.4, toward level 1's even grey) and nearly all of it at 1, and a
/// bias past the range draws clamped to it, set or given at the start.
#[test]
fn the_card_level_bias_setting_moves_the_level_a_card_reads() {
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    let (width, height, rgba) =
        checkered_atlas(|x, y| if (x + y) % 2 == 0 { WHITE } else { BLACK });
    let contrast = |bias: f32| {
        let mut harness = biased(bias);
        let frame = card_frame_at(
            &mut harness,
            (width, height, &rgba),
            [1, 1],
            0.5,
            focal() / 12.0,
            [0.0, 0.0, 0.0, 1.0],
            &[],
        );
        let (x, y) = CENTRE;
        let values: Vec<f64> = (x - 4..x + 4)
            .flat_map(|x| (y - 4..y + 4).map(move |y| (x, y)))
            .map(|pixel| f64::from(at(&frame, pixel)[1]))
            .collect();
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64).sqrt()
    };
    let [sharp, smooth, soft, past] = [-0.5, 0.0, 1.0, 3.0].map(contrast);
    assert!(
        sharp > 1.25 * smooth && smooth > 4.0 * soft,
        "contrast at -0.5 {sharp:.1}, 0 {smooth:.1}, 1 {soft:.1}"
    );
    assert!(
        (past - soft).abs() < 0.5,
        "a bias of 3 draws as 1: {past:.1} against {soft:.1}"
    );
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                splat_card_level_bias: 3.0,
                ..RendererSettingsDescriptor::DEFAULT
            },
        },
    )]);
    assert_eq!(
        harness.renderer.options().settings.splat_card_level_bias,
        1.0
    );
    // And as a renderer is made with it (`splat_capture --card-level-bias`).
    let made = Harness::new(RendererOptions {
        settings: RendererSettingsDescriptor {
            splat_card_level_bias: 3.0,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    assert_eq!(made.renderer.options().settings.splat_card_level_bias, 1.0);
}

/// A card's colour changes continuously as its level of detail rises
/// past 0 (#11948 review): a tile whose first column is red and the rest
/// black, 13.6 pixels across (its first pixel centre at texel 0.83 of its
/// tile, 1.1 texels a pixel), drawn at a bias that holds it at level 0 and
/// at one that lifts it to 0.05, differs by little more than a twentieth
/// of a level's difference anywhere, its red edge included.
#[test]
fn a_card_entering_its_smaller_levels_changes_smoothly() {
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    let (width, height, rgba) = checkered_atlas(|x, _| if x == 0 { RED } else { BLACK });
    let frame = |bias: f32| {
        card_frame_at(
            &mut biased(bias),
            (width, height, &rgba),
            [1, 1],
            0.5,
            focal() / 13.6,
            [0.0, 0.0, 0.0, 1.0],
            &[],
        )
    };
    let footprint = (15.0f32 / 13.6).log2();
    let (level_0, lifted) = (frame(-footprint - 0.02), frame(-footprint + 0.05));
    let most = level_0
        .iter()
        .zip(&lifted)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(most <= 16, "{most} levels apart");
}

/// A card tilted so both its axes run long and nearly parallel on the
/// screen reads smaller levels though neither axis is short, and draws
/// its whole tile (#11948 review): a tile red on its left six columns and
/// clear on the rest, cut to them, turned 45° in its plane and tilted to
/// 0.3 of its height, draws as the same tile kept whole by a faint texel
/// at its right edge.
#[test]
fn a_card_tilted_diagonally_draws_what_its_levels_reach() {
    let faint = [229, 40, 40, 1];
    let tile = |edge: bool| {
        move |x: u32, y: u32| {
            if x < 6 {
                RED
            } else if edge && (x, y) == (15, 8) {
                faint
            } else {
                CLEAR
            }
        }
    };
    let (sz, cz) = (22.5f32.to_radians().sin(), 22.5f32.to_radians().cos());
    let tilt = 0.3f32.acos() / 2.0;
    let (sx, cx) = (tilt.sin(), tilt.cos());
    let rotation = [sx * cz, -sx * sz, cx * sz, cx * cz];
    let mut harness = Harness::new(RendererOptions::default());
    let mut frame = |edge: bool| {
        let (width, height, rgba) = checkered_atlas(tile(edge));
        harness.clear();
        card_frame_at(
            &mut harness,
            (width, height, &rgba),
            [1, 1],
            0.5,
            focal() / 16.0,
            rotation,
            &[],
        )
    };
    let (cut, whole) = (frame(false), frame(true));
    let most = cut
        .iter()
        .zip(&whole)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(most <= 2, "{most} levels apart");
}

/// Without `_NORMAL` a card's normal is its outward guess, from the centre
/// of its joint's cards to its own, not its own plane: two cards facing
/// the camera side by side, the sun from the right, light the right card
/// and leave the left at its floor.
#[test]
fn a_card_without_normals_lights_by_its_outward_guess() {
    let options = RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    };
    let mut harness = Harness::new(options);
    let (width, height, rgba) = atlas();
    let pair = [
        Card::facing([-0.5, 0.0, 0.0], 0.2, [0, 0]),
        Card::facing([0.5, 0.0, 0.0], 0.2, [0, 0]),
    ];
    let asset = admit(
        &mut harness,
        cards_glb(&pair, 16, (width, height, &rgba), None, [0.0; 3]),
    );
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        splat_instance(1, &asset, [0.0, 0.0, -3.0]),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(20),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [-1.0, 0.0, 0.0],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::SetSplatAppearance {
            handle: RenderHandle::new(1),
            appearance: SplatAppearance {
                lighting: SplatLighting::Lit,
                light_floor: 0.25,
                ..SplatAppearance::default()
            },
        },
    ]);
    let rgba = harness.render(&front()).1;
    let (left, right) = (ahead(-0.55, 0.0, -3.0), ahead(0.45, 0.0, -3.0));
    let (lit, dark) = (at(&rgba, right), at(&rgba, left));
    assert!(
        luminance(lit) > luminance(dark) + 150,
        "right {lit:?}, left {dark:?}"
    );
}

/// The readout keeps Gaussians and cards apart: a wall hiding the
/// Gaussians and not the cards beside them leaves every card and few
/// Gaussians kept.
#[test]
fn surviving_gaussians_and_cards_are_counted_apart() {
    let mut harness = Harness::new(RendererOptions {
        settings: RendererSettingsDescriptor {
            occlusion_culling: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    // Gaussians behind the wall on the left, cards in the open on the right.
    let mut ops = splats(&mut harness, 1, &sheet(0.05), [-1.2, 0.0, -4.0]);
    ops.extend(cards(
        &mut harness,
        2,
        &[
            Card::facing([0.0; 3], 0.2, [0, 0]),
            Card::facing([0.3, 0.0, 0.0], 0.2, [0, 0]),
        ],
        [1.2, 0.0, -4.0],
    ));
    ops.extend(wall());
    harness.apply(ops);
    for _ in 0..4 {
        harness.render(&front());
    }
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!(readout.surviving_cards, readout.cards, "{readout:?}");
    assert!(
        readout.surviving_gaussians < readout.gaussians / 4,
        "{readout:?}"
    );
}

/// Once a view draws no splats, the readout keeps none: its counts from
/// the frames that drew them do not linger.
#[test]
fn the_kept_counts_clear_when_no_splats_draw() {
    let mut harness = Harness::new(RendererOptions::default());
    let ops = splats(&mut harness, 1, &sheet(0.05), [0.0, 0.0, -4.0]);
    harness.apply(ops);
    for _ in 0..4 {
        harness.render(&front());
    }
    let drawn = harness.renderer.gpu_readout().splats;
    assert!(drawn.surviving_gaussians > 0, "{drawn:?}");
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(1),
    }]);
    for _ in 0..4 {
        harness.render(&front());
    }
    let empty = harness.renderer.gpu_readout().splats;
    assert_eq!(
        (
            empty.gaussians,
            empty.surviving_gaussians,
            empty.surviving_cards
        ),
        (0, 0, 0),
        "{empty:?}"
    );
}

/// The splats' passes and the water's copy draw between the world pass's
/// first and last stamps, so `gpu.passes` names `world` as the pass each
/// runs within, and the passes without `within` count each one once
/// (#11273).
#[test]
fn splats_and_the_water_copy_are_timed_within_the_world_pass() {
    let mut harness = Harness::new(RendererOptions {
        settings: RendererSettingsDescriptor {
            occlusion_culling: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut water = material("material/water", [1.0, 1.0, 1.0, 0.3], None);
    water.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    water.water = Some(MaterialWaterDescriptor {
        shallow_color: [0.3, 0.9, 0.8],
        deep_color: [0.0, 0.05, 0.3],
        depth_scale: 1.0,
        shoreline_width: 0.01,
        foam_threshold: 1.0,
        foam_scroll: [0.0; 2],
        normal_scroll_a: [0.0; 2],
        normal_scroll_b: [0.0; 2],
        wave_scale: 4.0,
        foam_texture: None,
        ripple_texture: None,
        ripple_scale: 1.0,
        absorption_color: [1.0; 3],
        absorption_distance: 0.0,
        refraction: 0.0,
    });
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/wall", [0.6, 0.6, 0.6, 1.0], None),
        },
        RenderDiff::DefineMaterial { material: water },
        static_mesh(
            "mesh/wall",
            box_mesh([-4.0, -3.0, -0.1], [4.0, 3.0, 0.1], |_| 0),
            "material/wall",
        ),
        static_mesh(
            "mesh/water",
            box_mesh([-4.0, -0.01, -3.0], [4.0, 0.0, 3.0], |_| 0),
            "material/water",
        ),
        instance(
            10,
            None,
            "mesh/wall",
            transform([0.0, 0.0, -6.0], 0.0, [1.0; 3]),
        ),
        instance(
            11,
            None,
            "mesh/water",
            transform([0.0, -0.5, -3.0], 0.0, [1.0; 3]),
        ),
    ];
    ops.extend(splats(
        &mut harness,
        1,
        &[Gaussian::round([0.0; 3], 0.3, [255, 0, 0, 255])],
        [0.0, 0.0, -3.0],
    ));
    harness.apply(ops);
    for _ in 0..8 {
        harness.render(&front());
    }
    let readout = harness.renderer.gpu_readout();
    if !readout.timestamps {
        return;
    }
    let pass = |name: &str| {
        readout
            .passes
            .iter()
            .find(|timing| timing.pass == name)
            .unwrap_or_else(|| panic!("a {name} pass in {:?}", readout.passes))
    };
    assert!(pass("world").timed_frames > 0);
    assert_eq!(pass("world").within, None, "the world pass is top level");
    for name in ["water-copy", "splats", "splats-occlusion"] {
        let timing = pass(name);
        assert!(timing.timed_frames > 0, "{timing:?} ran");
        assert_eq!(timing.within, Some("world"), "{timing:?}");
    }
    // A total over the passes without `within` holds every nested pass
    // once, inside the pass it names, which is itself top level.
    for nested in readout
        .passes
        .iter()
        .filter(|timing| timing.within.is_some())
    {
        let outer = pass(nested.within.unwrap());
        assert_eq!(outer.within, None, "{nested:?} nests one deep");
    }
}
