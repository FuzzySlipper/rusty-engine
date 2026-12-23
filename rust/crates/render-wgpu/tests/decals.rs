//! Projected decals (`decals.rs`, `rusty::decals`, `CameraView.SetDecal`):
//! a decal lays its atlas region over the opaque world inside its box,
//! wrapping flat ground, a slope, a step's edge and a curved mesh; its angle
//! falloff keeps the projection off faces that turn away; vegetation copies
//! and animated meshes are passed by unless the decal asks; a decal fades
//! out between its fade times; a nearest-mipmapped atlas stays crisp; a
//! normal atlas bends the light; and a decal's emission glows, from the
//! colour atlas or an emission atlas. Same harness as `tests/screenshots.rs`.

mod support;

use std::path::PathBuf;

use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_wgpu::{encode_png, RendererOptions};
use support::*;

const ATLAS: &str = "texture/decal-atlas";
const NORMALS: &str = "texture/decal-normals";
const EMISSION: &str = "texture/decal-emission";

/// Grey ground with a 30-degree ramp rising toward +x, a raised platform
/// whose edge faces +x, a sphere, and short posts scattered at the back,
/// lit by a sun and a hemisphere fill.
fn scene() -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let rise = 30.0f32.to_radians();
    let (run, height) = (2.0, 2.0 * rise.tan());
    let normal = [-rise.sin(), rise.cos(), 0.0];
    let ramp = payload(
        vec![
            4.0,
            0.0,
            -1.0,
            4.0 + run,
            height,
            -1.0,
            4.0 + run,
            height,
            1.0,
            4.0,
            0.0,
            1.0,
        ],
        [normal; 4].concat(),
        vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
        vec![0, 2, 1, 0, 3, 2],
        &[(0, 6)],
    );
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/stone", [0.6, 0.6, 0.6, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-20.0, -1.0, -20.0], [20.0, 0.0, 20.0], |_| 0),
            "material/stone",
        ),
        static_mesh("mesh/ramp", ramp, "material/stone"),
        static_mesh(
            "mesh/platform",
            box_mesh([-6.0, 0.0, -1.0], [-3.0, 0.5, 1.0], |_| 0),
            "material/stone",
        ),
        static_mesh("mesh/sphere", sphere(1.0, 24), "material/stone"),
        static_mesh(
            "mesh/post",
            box_mesh([-0.2, 0.0, -0.2], [0.2, 0.3, 0.2], |_| 0),
            "material/stone",
        ),
        instance(20, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        instance(21, None, "mesh/ramp", transform([0.0; 3], 0.0, [1.0; 3])),
        instance(
            22,
            None,
            "mesh/platform",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
        instance(
            23,
            None,
            "mesh/sphere",
            transform([0.0, 1.0, -6.0], 0.0, [1.0; 3]),
        ),
        group(24, None, transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateScatterPatch {
            handle: RenderHandle::new(25),
            parent: Some(RenderHandle::new(24)),
            patch: ScatterPatchDescriptor {
                asset: "mesh/post".into(),
                material_overrides: Vec::new(),
                instances: (0..9)
                    .map(|index| ScatterInstance {
                        translation: [-1.0 + (index % 3) as f32, 0.0, -12.0 + (index / 3) as f32],
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        scale: 1.0,
                        tint: [1.0; 3],
                        rank: 0.5,
                    })
                    .collect(),
                fade: ScatterFade::default(),
                shadow_casting: ShadowCasting::None,
                lods: Vec::new(),
                lod_band: 0.0,
                lod_size_band: 0.0,
                casters: Vec::new(),
                thinning: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 1.5,
                enabled: true,
                direction: [-0.3, -0.8, -0.4],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(11),
            parent: None,
            light: LightDescriptor::Hemisphere {
                color: [0.6, 0.65, 0.7],
                ground_color: [0.3, 0.3, 0.3],
                intensity: 0.5,
                enabled: true,
            },
        },
    ]);
    harness
}

/// A UV sphere of `radius` about its origin.
fn sphere(radius: f32, segments: u32) -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let rings = segments / 2;
    for ring in 0..=rings {
        let theta = std::f32::consts::PI * ring as f32 / rings as f32;
        for step in 0..=segments {
            let phi = std::f32::consts::TAU * step as f32 / segments as f32;
            let normal = [
                theta.sin() * phi.cos(),
                theta.cos(),
                theta.sin() * phi.sin(),
            ];
            positions.extend(normal.map(|value| value * radius));
            normals.extend(normal);
            uvs.extend([step as f32 / segments as f32, ring as f32 / rings as f32]);
        }
    }
    let across = segments + 1;
    for ring in 0..rings {
        for step in 0..segments {
            let (a, b) = (ring * across + step, (ring + 1) * across + step);
            indices.extend([a, a + 1, b, a + 1, b + 1, b]);
        }
    }
    let count = indices.len() as u32;
    payload(positions, normals, uvs, indices, &[(0, count)])
}

/// A level decal of `size` (x, height, z) at `center`, red without an
/// atlas.
fn decal(center: [f32; 3], size: [f32; 3]) -> DecalDescriptor {
    DecalDescriptor {
        center,
        rotation: [0.0, 0.0, 0.0, 1.0],
        size,
        uv_rect: [0.0, 0.0, 1.0, 1.0],
        color: [0.9, 0.05, 0.05, 1.0],
        roughness: 0.0,
        normal_strength: 0.0,
        emission: [0.0; 3],
        angle_falloff: false,
        on_vegetation: false,
        on_animated: false,
        fade_start: 0.0,
        fade_end: 0.0,
        atlas: None,
    }
}

fn place(id: u64, decal: DecalDescriptor) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetDecal { id, decal })
}

/// Straight down from `height` over (x, z).
fn above(x: f64, height: f64, z: f64) -> RendererCompositionCamera {
    camera([x, height, z], 0.0, -89.0)
}

/// Toward -x at the platform's edge, from just above the ground.
fn at_the_edge() -> RendererCompositionCamera {
    camera([-0.5, 0.35, 0.0], -90.0, -5.0)
}

fn render(harness: &mut Harness, view: &RendererCompositionCamera) -> Vec<u8> {
    harness.render(view).1
}

fn rgb(rgba: &[u8], x: u32, y: u32) -> [f64; 3] {
    let at = ((y * WIDTH + x) * 4) as usize;
    [rgba[at], rgba[at + 1], rgba[at + 2]].map(f64::from)
}

/// How red a rectangle is: its mean red less its mean green.
fn redness(rgba: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> f64 {
    let (mut sum, mut count) = (0.0, 0.0);
    for row in y {
        for column in x.clone() {
            let [r, g, _] = rgb(rgba, column, row);
            sum += r - g;
            count += 1.0;
        }
    }
    sum / count
}

fn centre(rgba: &[u8]) -> f64 {
    redness(
        rgba,
        WIDTH / 2 - 6..WIDTH / 2 + 6,
        HEIGHT / 2 - 6..HEIGHT / 2 + 6,
    )
}

/// Mean absolute difference of two renders, over the whole frame.
fn change(a: &[u8], b: &[u8]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / a.len() as f64
}

#[test]
fn a_decal_lays_over_the_ground_inside_its_box_and_removing_it_restores_the_picture() {
    let mut harness = scene();
    let view = above(0.0, 3.0, 2.0);
    let bare = render(&mut harness, &view);
    harness.apply(vec![place(1, decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0]))]);
    let marked = render(&mut harness, &view);
    assert!(
        centre(&marked) > 100.0,
        "the decal shows: {:.1}",
        centre(&marked)
    );
    // Its box is a metre across: 3 m up, the frame's corners are outside it.
    let corner = redness(&marked, 0..20, 0..20);
    assert!(corner.abs() < 2.0, "outside the box is bare: {corner:.1}");
    // A decal whose box stands above the ground lays nothing.
    harness.apply(vec![place(1, decal([0.0, 1.0, 2.0], [1.0, 0.5, 1.0]))]);
    assert_eq!(render(&mut harness, &view), bare);
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::RemoveDecal {
        id: 1,
    })]);
    assert_eq!(render(&mut harness, &view), bare);
}

#[test]
fn decals_wrap_a_slope_and_a_curved_mesh() {
    let mut harness = scene();
    // The ramp's middle rises 0.58 m; the box reaches above and below it.
    harness.apply(vec![
        place(1, decal([5.0, 0.58, 0.0], [1.0, 1.5, 1.0])),
        // Over the sphere's crown, 0.6 m deep: its top cap.
        place(2, decal([0.0, 1.9, -6.0], [1.2, 0.6, 1.2])),
    ]);
    let ramp = render(&mut harness, &above(5.0, 3.5, 0.0));
    assert!(
        centre(&ramp) > 80.0,
        "the ramp under the box is marked: {:.1}",
        centre(&ramp)
    );
    let crown = render(&mut harness, &above(0.0, 4.5, -6.0));
    assert!(
        centre(&crown) > 80.0,
        "the sphere's crown is marked: {:.1}",
        centre(&crown)
    );
    // The sphere's side, below the box, is not: looked at level.
    let side = render(&mut harness, &camera([0.0, 0.6, -3.0], 0.0, 0.0));
    let below = redness(
        &side,
        WIDTH / 2 - 10..WIDTH / 2 + 10,
        HEIGHT / 2 - 4..HEIGHT / 2 + 4,
    );
    assert!(
        below.abs() < 2.0,
        "below the box the sphere is bare: {below:.1}"
    );
}

#[test]
fn the_angle_falloff_keeps_the_projection_off_a_steps_riser() {
    let mut harness = scene();
    // A box over the platform's edge, reaching down to the ground.
    let mut over_edge = decal([-3.0, 0.25, 0.0], [1.2, 1.0, 1.2]);
    let view = at_the_edge();
    let bare = render(&mut harness, &view);
    let riser = |rgba: &[u8]| {
        redness(
            rgba,
            WIDTH / 2 - 8..WIDTH / 2 + 8,
            HEIGHT / 2 - 4..HEIGHT / 2 + 4,
        )
    };
    harness.apply(vec![place(1, over_edge.clone())]);
    let smeared = render(&mut harness, &view);
    over_edge.angle_falloff = true;
    harness.apply(vec![place(1, over_edge.clone())]);
    let kept = render(&mut harness, &view);
    assert!(
        riser(&smeared) > riser(&bare) + 60.0,
        "without the falloff the riser takes the projection: {:.1} to {:.1}",
        riser(&bare),
        riser(&smeared)
    );
    assert!(
        (riser(&kept) - riser(&bare)).abs() < 2.0,
        "with it the riser stays bare: {:.1} to {:.1}",
        riser(&bare),
        riser(&kept)
    );
    // Turned and scaled unevenly, the box still keeps off the riser: the
    // shader takes the box's +y from its transform (#11971).
    let turned = DecalDescriptor {
        rotation: glam::Quat::from_rotation_y(0.6).to_array(),
        size: [1.6, 1.0, 1.2],
        ..over_edge.clone()
    };
    harness.apply(vec![place(1, turned.clone())]);
    let turned_kept = render(&mut harness, &view);
    harness.apply(vec![place(
        1,
        DecalDescriptor {
            angle_falloff: false,
            ..turned
        },
    )]);
    let turned_smeared = render(&mut harness, &view);
    assert!(
        riser(&turned_smeared) > riser(&bare) + 60.0
            && (riser(&turned_kept) - riser(&bare)).abs() < 2.0,
        "turned, the riser takes the projection only without the falloff: {:.1}, {:.1} to {:.1}",
        riser(&bare),
        riser(&turned_smeared),
        riser(&turned_kept)
    );
    harness.apply(vec![place(1, over_edge.clone())]);
    // The platform's top and the ground before it are marked either way.
    let top = render(&mut harness, &above(-3.0, 3.0, 0.0));
    let (left, right) = (
        redness(
            &top,
            WIDTH / 2 - 30..WIDTH / 2 - 10,
            HEIGHT / 2 - 4..HEIGHT / 2 + 4,
        ),
        redness(
            &top,
            WIDTH / 2 + 10..WIDTH / 2 + 30,
            HEIGHT / 2 - 4..HEIGHT / 2 + 4,
        ),
    );
    assert!(
        left > 80.0 && right > 80.0,
        "the top and the ground: {left:.1}, {right:.1}"
    );
}

#[test]
fn vegetation_copies_are_passed_by_unless_the_decal_asks() {
    let mut harness = scene();
    let view = above(0.0, 2.5, -11.0);
    let bare = render(&mut harness, &view);
    let mut over_posts = decal([0.0, 0.2, -11.0], [3.4, 1.0, 3.4]);
    harness.apply(vec![place(1, over_posts.clone())]);
    let passed = render(&mut harness, &view);
    over_posts.on_vegetation = true;
    harness.apply(vec![place(1, over_posts.clone())]);
    let laid = render(&mut harness, &view);
    // The middle post's top, under the camera.
    let post = |rgba: &[u8]| centre(rgba);
    assert!(
        (post(&passed) - post(&bare)).abs() < 2.0 && post(&laid) > 80.0,
        "the post's top: bare {:.1}, passed by {:.1}, laid over {:.1}",
        post(&bare),
        post(&passed),
        post(&laid)
    );
    // The ground between the posts is marked either way.
    let between = |rgba: &[u8]| {
        redness(
            rgba,
            WIDTH / 2 + 20..WIDTH / 2 + 30,
            HEIGHT / 2 - 3..HEIGHT / 2 + 3,
        )
    };
    assert!(
        between(&passed) > 80.0,
        "between the posts: {:.1}",
        between(&passed)
    );
}

#[test]
fn animated_meshes_are_passed_by_unless_the_decal_asks() {
    let mut harness = Harness::new(RendererOptions::default());
    let path = "csharp-joint-attachments/content/body.glb";
    let bytes = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures")
            .join(path),
    )
    .expect("the body fixture");
    let imported = open_glb(&bytes);
    let hash = imported.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    // The body's own material is unlit, which decals pass by: draw it lit.
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/skin", [0.8, 0.7, 0.6, 1.0], None),
        },
        RenderDiff::DefineAnimatedMesh {
            asset: imported.clone(),
        },
        RenderDiff::CreateAnimatedMeshInstance {
            handle: RenderHandle::new(1),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                splat: Default::default(),
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                inspection: AnimatedMeshInspection::default(),
                asset: imported.asset.clone(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: vec![MeshMaterialSlot {
                    slot: 0,
                    material: "material/skin".into(),
                }],
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        },
    ]);
    harness.play(
        1,
        AnimatedMeshPlaybackCommand::Sample {
            clip: "run".into(),
            normalized_time: 0.5,
        },
    );
    let view = camera([4.0, 3.0, 6.0], -33.690_067, -11.750_674);
    let bare = render(&mut harness, &view);
    let mut over_body = decal([0.0, 1.0, 0.0], [3.0, 3.0, 3.0]);
    harness.apply(vec![place(1, over_body.clone())]);
    let passed = render(&mut harness, &view);
    over_body.on_animated = true;
    harness.apply(vec![place(1, over_body.clone())]);
    let laid = render(&mut harness, &view);
    assert_eq!(passed, bare, "the body is passed by");
    assert!(
        change(&laid, &bare) > 0.3,
        "asked, the decal lays over it: {:.2}",
        change(&laid, &bare)
    );
}

#[test]
fn a_decal_fades_out_between_its_fade_times() {
    let mut harness = scene();
    let view = above(0.0, 3.0, 2.0);
    let bare = render(&mut harness, &view);
    let mut fading = decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0]);
    fading.fade_start = 10.0;
    fading.fade_end = 12.0;
    harness.apply(vec![place(1, fading.clone())]);
    let mut seen = Vec::new();
    for seconds in [9.0, 11.0, 12.5] {
        harness.renderer.set_animation_time(seconds);
        seen.push(render(&mut harness, &view));
    }
    let (whole, half) = (centre(&seen[0]), centre(&seen[1]));
    assert!(
        whole > 100.0 && half > 20.0 && half < whole * 0.75,
        "whole before its fade, part way during it: {whole:.1}, {half:.1}"
    );
    assert_eq!(seen[2], bare, "gone after it");
}

/// A 4×4 atlas of black and white texels, filtered `filter`.
fn checker_atlas(harness: &mut Harness, filter: TextureFilter) -> RenderDiff {
    let rgba = checker(4, [255, 255, 255, 255], [0, 0, 0, 255]);
    let png = encode_png(4, 4, &rgba).expect("encode the atlas");
    let texture = TextureDescriptor::admit_png_rgba8_resource(
        ATLAS.to_owned(),
        &png,
        filter,
        TextureWrap::Clamp,
        1,
    )
    .expect("admit the atlas");
    if let Some(TexturePayloadSource::Resource { resource }) =
        texture.payload.as_ref().map(|payload| &payload.source)
    {
        harness.resources.insert(resource, png);
    }
    RenderDiff::DefineTexture { texture }
}

/// Distinct brightnesses in the frame's middle.
fn distinct(rgba: &[u8]) -> usize {
    let mut seen = std::collections::BTreeSet::new();
    for y in HEIGHT / 2 - 40..HEIGHT / 2 + 40 {
        for x in WIDTH / 2 - 40..WIDTH / 2 + 40 {
            seen.insert(rgba[((y * WIDTH + x) * 4) as usize]);
        }
    }
    seen.len()
}

#[test]
fn a_nearest_mipmapped_atlas_stays_crisp() {
    let mut white = decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0]);
    white.color = [1.0; 4];
    let view = above(0.0, 1.2, 2.0);
    let mut counts = Vec::new();
    for filter in [TextureFilter::NearestMipmapped, TextureFilter::Linear] {
        let mut harness = scene();
        let atlas = checker_atlas(&mut harness, filter);
        harness.apply(vec![
            atlas,
            RenderDiff::Environment(EnvironmentOp::SetDecalAtlas {
                atlas: Some(DecalAtlasDescriptor {
                    color: Some(ATLAS.into()),
                    normals: None,
                    emission: None,
                }),
            }),
            place(1, white.clone()),
        ]);
        counts.push(distinct(&render(&mut harness, &view)));
    }
    assert!(
        counts[0] * 4 < counts[1],
        "texels stay whole, nearest: {} brightnesses, linear: {}",
        counts[0],
        counts[1]
    );
}

#[test]
fn a_normal_atlas_bends_the_light() {
    let mut harness = scene();
    // Normals leaning toward the box's +x, the sun's side.
    let lean = [230u8, 128, 180, 255].repeat(16);
    let png = encode_png(4, 4, &lean).expect("encode the normals");
    let texture = TextureDescriptor::admit_png_rgba8_resource(
        NORMALS.to_owned(),
        &png,
        TextureFilter::Linear,
        TextureWrap::Clamp,
        1,
    )
    .expect("admit the normals");
    if let Some(TexturePayloadSource::Resource { resource }) =
        texture.payload.as_ref().map(|payload| &payload.source)
    {
        harness.resources.insert(resource, png);
    }
    let atlas = checker_atlas(&mut harness, TextureFilter::Linear);
    harness.apply(vec![
        atlas,
        RenderDiff::DefineTexture { texture },
        RenderDiff::Environment(EnvironmentOp::SetDecalAtlas {
            atlas: Some(DecalAtlasDescriptor {
                color: Some(ATLAS.into()),
                normals: Some(NORMALS.into()),
                emission: None,
            }),
        }),
    ]);
    let mut flat = decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0]);
    flat.uv_rect = [0.0, 0.0, 0.25, 0.25];
    flat.color = [1.0; 4];
    let view = above(0.0, 3.0, 2.0);
    harness.apply(vec![place(1, flat.clone())]);
    let level = render(&mut harness, &view);
    flat.normal_strength = 1.0;
    harness.apply(vec![place(1, flat.clone())]);
    let bent = render(&mut harness, &view);
    let [before, after] = [&level, &bent].map(|rgba| rgb(rgba, WIDTH / 2, HEIGHT / 2)[0]);
    assert!(
        (before - after).abs() > 8.0,
        "the light on it changes: {before} to {after}"
    );
}

/// A black decal reflects nothing, so what shows of it is the light it
/// emits; placing it again without emission puts it out.
#[test]
fn an_emissive_decal_glows_and_placing_it_again_changes_its_glow() {
    let mut harness = scene();
    let view = above(0.0, 3.0, 2.0);
    let mut coal = decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0]);
    coal.color = [0.0, 0.0, 0.0, 1.0];
    harness.apply(vec![place(1, coal.clone())]);
    let cold = render(&mut harness, &view);
    coal.emission = [3.0, 0.0, 0.0];
    harness.apply(vec![place(1, coal.clone())]);
    let glowing = render(&mut harness, &view);
    assert!(
        centre(&cold).abs() < 2.0 && centre(&glowing) > 150.0,
        "black, then glowing: {:.1}, {:.1}",
        centre(&cold),
        centre(&glowing)
    );
    assert!(
        redness(&glowing, 0..20, 0..20).abs() < 2.0,
        "outside the box is bare"
    );
    coal.emission = [0.0; 3];
    harness.apply(vec![place(1, coal.clone())]);
    assert_eq!(render(&mut harness, &view), cold);
}

/// The darkest red in the frame's middle.
fn darkest_red(rgba: &[u8]) -> u8 {
    let mut darkest = u8::MAX;
    for y in HEIGHT / 2 - 40..HEIGHT / 2 + 40 {
        for x in WIDTH / 2 - 40..WIDTH / 2 + 40 {
            darkest = darkest.min(rgba[((y * WIDTH + x) * 4) as usize]);
        }
    }
    darkest
}

/// Without an emission atlas a decal glows where the colour atlas's texels
/// are bright (the checker's white ones, single texels kept crisp by the
/// nearest-mipmapped filter); an emission atlas gives the glow instead.
#[test]
fn emission_comes_from_the_colour_atlas_or_an_emission_atlas() {
    let mut harness = scene();
    let solid = [255u8; 4].repeat(16);
    let png = encode_png(4, 4, &solid).expect("encode the emission");
    let texture = TextureDescriptor::admit_png_rgba8_resource(
        EMISSION.to_owned(),
        &png,
        TextureFilter::NearestMipmapped,
        TextureWrap::Clamp,
        1,
    )
    .expect("admit the emission");
    if let Some(TexturePayloadSource::Resource { resource }) =
        texture.payload.as_ref().map(|payload| &payload.source)
    {
        harness.resources.insert(resource, png);
    }
    let atlas = checker_atlas(&mut harness, TextureFilter::NearestMipmapped);
    let mut coal = decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0]);
    coal.color = [0.0, 0.0, 0.0, 1.0];
    coal.emission = [3.0, 0.0, 0.0];
    let view = above(0.0, 1.2, 2.0);
    harness.apply(vec![
        atlas,
        RenderDiff::DefineTexture { texture },
        RenderDiff::Environment(EnvironmentOp::SetDecalAtlas {
            atlas: Some(DecalAtlasDescriptor {
                color: Some(ATLAS.into()),
                normals: None,
                emission: None,
            }),
        }),
        place(1, coal.clone()),
    ]);
    let checkered = render(&mut harness, &view);
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetDecalAtlas {
            atlas: Some(DecalAtlasDescriptor {
                color: Some(ATLAS.into()),
                normals: None,
                emission: Some(EMISSION.into()),
            }),
        },
    )]);
    let whole = render(&mut harness, &view);
    assert!(
        darkest_red(&checkered) < 40 && distinct(&checkered) < 16,
        "the colour atlas's black texels stay dark, crisp: {} at least, {} brightnesses",
        darkest_red(&checkered),
        distinct(&checkered)
    );
    assert!(
        darkest_red(&whole) > 150,
        "the emission atlas glows over all of it: {} at least",
        darkest_red(&whole)
    );
    let readout = harness.renderer.gpu_readout().decals;
    assert!(readout.emission && readout.emissive == 1);
}

/// A `side`-square image of one `rgba`, defined as texture `id` in the
/// colour space `space`.
fn solid(
    harness: &mut Harness,
    id: &str,
    side: u32,
    rgba: [u8; 4],
    space: TextureColorSpace,
) -> RenderDiff {
    let pixels = rgba.repeat((side * side) as usize);
    image(
        harness,
        id,
        [side, side],
        &pixels,
        (TextureFilter::Linear, TextureWrap::Clamp),
        space,
    )
}

/// A `size` image of `pixels`, filtered and wrapped by `sampling`, defined
/// as texture `id` in the colour space `space`.
fn image(
    harness: &mut Harness,
    id: &str,
    size: [u32; 2],
    pixels: &[u8],
    (filter, wrap): (TextureFilter, TextureWrap),
    space: TextureColorSpace,
) -> RenderDiff {
    let png = encode_png(size[0], size[1], pixels).expect("encode");
    let mut texture =
        TextureDescriptor::admit_png_rgba8_resource(id.to_owned(), &png, filter, wrap, 1)
            .expect("admit the image");
    let payload = texture.payload.as_mut().expect("a resource");
    payload.color_space = space;
    if let TexturePayloadSource::Resource { resource } = &payload.source {
        harness.resources.insert(resource, png);
    }
    RenderDiff::DefineTexture { texture }
}

fn own_atlas(color: &str, normals: Option<&str>, emission: Option<&str>) -> DecalAtlasDescriptor {
    DecalAtlasDescriptor {
        color: Some(color.into()),
        normals: normals.map(Into::into),
        emission: emission.map(Into::into),
    }
}

/// The pixels where `solo` differs from `bare`, and the mean colour of
/// `picture` over them.
fn over(bare: &[u8], solo: &[u8], picture: &[u8]) -> (usize, [f64; 3]) {
    let (mut count, mut sum) = (0, [0.0; 3]);
    for (index, (a, b)) in bare.chunks(4).zip(solo.chunks(4)).enumerate() {
        let moved: u32 = (0..3).map(|c| u32::from(a[c].abs_diff(b[c]))).sum();
        if moved > 40 {
            count += 1;
            for (c, sum) in sum.iter_mut().enumerate() {
                *sum += f64::from(picture[index * 4 + c]);
            }
        }
    }
    (count, sum.map(|sum| sum / count.max(1) as f64))
}

/// Renders the decals together, and each alone (bound as itself, the single
/// image path), with `bare` the view without them.
fn together_and_alone(
    harness: &mut Harness,
    view: &RendererCompositionCamera,
    decals: &[DecalDescriptor],
) -> (Vec<u8>, Vec<Vec<u8>>, Vec<u8>) {
    let bare = render(harness, view);
    let mut alone = Vec::new();
    for decal in decals {
        harness.apply(vec![place(1, decal.clone())]);
        alone.push(render(harness, view));
        harness.apply(vec![RenderDiff::Environment(EnvironmentOp::RemoveDecal {
            id: 1,
        })]);
    }
    harness.apply(
        decals
            .iter()
            .enumerate()
            .map(|(index, decal)| place(10 + index as u64, decal.clone()))
            .collect(),
    );
    (render(harness, view), alone, bare)
}

/// Decals in one view each draw their own image (#11971): two name images
/// of their own, of different sizes, and a third the scene's atlas. Each
/// draws its own colour, as it does alone, where the image is bound as
/// itself. Removing a decal keeps the pages; a new image packs them again,
/// dropping the image no decal names.
#[test]
fn decals_in_one_view_each_sample_their_own_image() {
    let mut harness = scene();
    let images = vec![
        solid(
            &mut harness,
            "texture/scorch",
            8,
            [220, 30, 30, 255],
            TextureColorSpace::Srgb,
        ),
        solid(
            &mut harness,
            "texture/sigil",
            16,
            [30, 30, 220, 255],
            TextureColorSpace::Srgb,
        ),
        solid(
            &mut harness,
            "texture/mark",
            4,
            [30, 220, 30, 255],
            TextureColorSpace::Srgb,
        ),
        solid(
            &mut harness,
            "texture/rune",
            4,
            [220, 220, 30, 255],
            TextureColorSpace::Srgb,
        ),
        solid(
            &mut harness,
            "texture/banner",
            32,
            [220, 220, 220, 255],
            TextureColorSpace::Srgb,
        ),
        RenderDiff::Environment(EnvironmentOp::SetDecalAtlas {
            atlas: Some(own_atlas("texture/mark", None, None)),
        }),
    ];
    harness.apply(images);
    let view = above(0.0, 3.0, 2.0);
    let at = |x: f32, atlas: Option<DecalAtlasDescriptor>| DecalDescriptor {
        color: [1.0; 4],
        atlas,
        ..decal([x, 0.0, 2.0], [1.0, 0.5, 1.0])
    };
    let decals = [
        at(-1.5, Some(own_atlas("texture/scorch", None, None))),
        at(0.0, Some(own_atlas("texture/sigil", None, None))),
        at(1.5, None),
    ];
    let (together, alone, bare) = together_and_alone(&mut harness, &view, &decals);
    for (solo, dominant) in alone.iter().zip([0, 2, 1]) {
        let (pixels, mean) = over(&bare, solo, &together);
        let (_, own) = over(&bare, solo, solo);
        assert!(pixels > 200, "the decal shows: {pixels} pixels");
        let most = (0..3).max_by(|a, b| mean[*a].total_cmp(&mean[*b])).unwrap();
        assert_eq!(most, dominant, "its own colour: {mean:?}");
        for c in 0..3 {
            assert!(
                (mean[c] - own[c]).abs() < 3.0,
                "as it draws alone: {mean:?} and {own:?}"
            );
        }
    }
    let readout = harness.renderer.gpu_readout().decals;
    assert_eq!(
        (
            readout.images,
            readout.pages,
            readout.page_size,
            readout.left_out
        ),
        (3, 2, 16, 0),
        "16 + 8 + 4 texels square fill a 16-texel page and part of another: {readout:?}"
    );
    let packs = readout.packs;
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::RemoveDecal {
        id: 11,
    })]);
    render(&mut harness, &view);
    let readout = harness.renderer.gpu_readout().decals;
    assert_eq!((readout.packs, readout.images), (packs, 3), "kept");
    // The middle decal cycles through images, as impacts do: the sigil
    // stays packed beside the rune while both fit the pages, so cycling
    // back and forth packs once.
    let cycle = |harness: &mut Harness, image: &str| {
        harness.apply(vec![place(11, at(0.0, Some(own_atlas(image, None, None))))]);
        render(harness, &view);
        harness.renderer.gpu_readout().decals
    };
    let readout = cycle(&mut harness, "texture/rune");
    assert_eq!(
        (readout.packs, readout.images, readout.page_size),
        (packs + 1, 4, 16),
        "the sigil kept beside the rune: {readout:?}"
    );
    for image in ["texture/sigil", "texture/rune", "texture/sigil"] {
        let readout = cycle(&mut harness, image);
        assert_eq!(
            readout.packs,
            packs + 1,
            "{image} still packed: {readout:?}"
        );
    }
    // An image that keeping the others beside would need larger pages for
    // drops the ones no decal names.
    let readout = cycle(&mut harness, "texture/banner");
    assert_eq!(
        (readout.packs, readout.images, readout.page_size),
        (packs + 2, 3, 32),
        "the sigil and rune dropped: {readout:?}"
    );
}

/// Normal and emission images are each decal's own (#11971): beside one
/// another, one decal's normals bend the light and the other's leave it,
/// and each glows in its own emission image's colour.
#[test]
fn each_decal_bends_and_glows_by_its_own_images() {
    let mut harness = scene();
    let linear = TextureColorSpace::Linear;
    let srgb = TextureColorSpace::Srgb;
    let images = vec![
        solid(&mut harness, "texture/white-a", 4, [255; 4], srgb),
        solid(&mut harness, "texture/white-b", 8, [255; 4], srgb),
        // Leaning along the box's x and up its region (linear, as normal
        // pages read them); and flat.
        solid(&mut harness, "texture/lean", 4, [230, 40, 180, 255], linear),
        solid(
            &mut harness,
            "texture/flat",
            8,
            [128, 128, 255, 255],
            linear,
        ),
        solid(&mut harness, "texture/black-a", 4, [0, 0, 0, 255], srgb),
        solid(&mut harness, "texture/black-b", 8, [0, 0, 0, 255], srgb),
        solid(&mut harness, "texture/red", 4, [255, 0, 0, 255], srgb),
        solid(&mut harness, "texture/blue", 8, [0, 0, 255, 255], srgb),
    ];
    harness.apply(images);
    // The bend shows in the light the sun leaves on the frame's middle
    // (`a_normal_atlas_bends_the_light`): one decal lies there, the other
    // beside it, each with its own normal image, then the two swap images.
    let view = above(0.0, 3.0, 2.0);
    let middle = |picture: &[u8]| rgb(picture, WIDTH / 2, HEIGHT / 2)[0];
    let mut changes = Vec::new();
    for [here, beside] in [
        ["texture/lean", "texture/flat"],
        ["texture/flat", "texture/lean"],
    ] {
        let pair = |strength: f32| {
            let at = |x: f32, color: &str, normals: &str| DecalDescriptor {
                color: [1.0; 4],
                normal_strength: strength,
                atlas: Some(own_atlas(color, Some(normals), None)),
                ..decal([x, 0.0, 2.0], [1.0, 0.5, 1.0])
            };
            vec![
                place(1, at(0.0, "texture/white-a", here)),
                place(2, at(1.5, "texture/white-b", beside)),
            ]
        };
        harness.apply(pair(0.0));
        let level = render(&mut harness, &view);
        harness.apply(pair(1.0));
        let bent = render(&mut harness, &view);
        changes.push((middle(&bent) - middle(&level)).abs());
        let readout = harness.renderer.gpu_readout().decals;
        assert!(readout.normals && readout.pages >= 4, "packed: {readout:?}");
    }
    assert!(
        changes[0] > 4.0 && changes[1] < 1.0,
        "the leaning normals bend the light where they lie, the flat ones do not: {changes:?}"
    );
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::RemoveDecal { id: 1 }),
        RenderDiff::Environment(EnvironmentOp::RemoveDecal { id: 2 }),
    ]);

    let glowing = |x: f32, color: &str, emission: &str| DecalDescriptor {
        color: [1.0; 4],
        emission: [3.0; 3],
        atlas: Some(own_atlas(color, None, Some(emission))),
        ..decal([x, 0.0, 2.0], [1.0, 0.5, 1.0])
    };
    let coals = [
        glowing(-1.0, "texture/black-a", "texture/red"),
        glowing(1.0, "texture/black-b", "texture/blue"),
    ];
    let (together, alone, bare) = together_and_alone(&mut harness, &view, &coals);
    let [(_, red), (_, blue)] = [&alone[0], &alone[1]].map(|solo| over(&bare, solo, &together));
    assert!(red[0] > 150.0 && red[2] < 40.0, "red glow: {red:?}");
    assert!(blue[2] > 150.0 && blue[0] < 40.0, "blue glow: {blue:?}");
    let readout = harness.renderer.gpu_readout().decals;
    assert!(readout.emission && readout.emissive == 2, "{readout:?}");
}

/// The largest difference of any channel between two renders over the
/// pixels where `solo` differs from `bare`.
fn largest_change(bare: &[u8], solo: &[u8], picture: &[u8]) -> u8 {
    bare.chunks(4)
        .zip(solo.chunks(4))
        .zip(picture.chunks(4))
        .filter(|((a, b), _)| (0..3).map(|c| u32::from(a[c].abs_diff(b[c]))).sum::<u32>() > 40)
        .flat_map(|((_, b), c)| (0..3).map(move |channel| b[channel].abs_diff(c[channel])))
        .max()
        .unwrap_or(0)
}

/// Packed images that a decal minifies keep to their own texels (#11971):
/// a white and a black image side by side in one page, seen from high
/// enough that each pixel spans a few texels, and from low at a grazing
/// angle, draw as each does alone, where it is bound as itself and has no
/// neighbour to bleed in, and keep its shape.
#[test]
fn minified_packed_images_keep_to_their_own_texels() {
    let views = [
        ("above", above(0.0, 10.0, 2.0)),
        ("grazing", camera([0.0, 0.8, 5.0], 0.0, -12.0)),
    ];
    let cases = [TextureFilter::Linear, TextureFilter::NearestMipmapped]
        .into_iter()
        .flat_map(|filter| views.clone().map(|view| (filter, view)))
        .flat_map(|case| [(case.clone(), false), (case, true)]);
    for ((filter, (name, view)), bordered) in cases {
        let mut harness = scene();
        let srgb = TextureColorSpace::Srgb;
        // Bordered, a quarter of each side is clear, so a packed image that
        // lost its edges would draw its middle over the whole box.
        let square = |side: u32, rgba: [u8; 4]| {
            let clear = if bordered { side / 4 } else { 0 };
            (0..side * side)
                .flat_map(|index| {
                    let (x, y) = (index % side, index / side);
                    let edge = x.min(y).min(side - 1 - x).min(side - 1 - y);
                    if edge < clear {
                        [rgba[0], rgba[1], rgba[2], 0]
                    } else {
                        rgba
                    }
                })
                .collect::<Vec<u8>>()
        };
        // The 32-texel image takes the first page layer; the two 16-texel
        // ones share the second, the white at x 0 and the black at x 16.
        let images = vec![
            image(
                &mut harness,
                "texture/a-white",
                [16, 16],
                &square(16, [255; 4]),
                (filter, TextureWrap::Clamp),
                srgb,
            ),
            image(
                &mut harness,
                "texture/b-black",
                [16, 16],
                &square(16, [0, 0, 0, 255]),
                (filter, TextureWrap::Clamp),
                srgb,
            ),
            image(
                &mut harness,
                "texture/c-grey",
                [32, 32],
                &square(32, [128, 128, 128, 255]),
                (filter, TextureWrap::Clamp),
                srgb,
            ),
        ];
        harness.apply(images);
        let at = |x: f32, image: &str| DecalDescriptor {
            color: [1.0; 4],
            atlas: Some(own_atlas(image, None, None)),
            ..decal([x, 0.0, 2.0], [0.33, 0.5, 0.33])
        };
        let decals = [
            at(-1.0, "texture/a-white"),
            at(0.0, "texture/b-black"),
            at(1.0, "texture/c-grey"),
        ];
        let (together, alone, bare) = together_and_alone(&mut harness, &view, &decals);
        let readout = harness.renderer.gpu_readout().decals;
        assert_eq!((readout.images, readout.page_size), (3, 32), "{readout:?}");
        for (solo, image) in alone.iter().zip(["white", "black", "grey"]) {
            let (pixels, _) = over(&bare, solo, solo);
            assert!(
                pixels > 4,
                "{name}: the {image} decal shows: {pixels} pixels"
            );
            let change = largest_change(&bare, solo, &together);
            // A neighbour bleeding in moves a solid image's pixels. A
            // bordered image's clear edge may move by under a texel, as the
            // finer of the two levels read keeps the coarser's margin; one
            // that lost its edges moves by tens.
            let tolerance = if bordered { 10 } else { 3 };
            assert!(
                change <= tolerance,
                "{filter:?} {name} (bordered {bordered}): the {image} image \
                 packed draws as it does alone, its neighbour kept out: {change}"
            );
        }
    }
}

/// An image no decal names that the pages still hold, defined again, is
/// drawn anew when a decal names it again (#11971).
#[test]
fn an_image_the_pages_keep_is_packed_again_when_it_is_defined_again() {
    let mut harness = scene();
    let srgb = TextureColorSpace::Srgb;
    let images = vec![
        solid(&mut harness, "texture/a", 8, [220, 30, 30, 255], srgb),
        solid(&mut harness, "texture/b", 4, [30, 220, 30, 255], srgb),
        solid(&mut harness, "texture/c", 4, [30, 30, 220, 255], srgb),
    ];
    harness.apply(images);
    let view = above(0.0, 3.0, 2.0);
    let at = |x: f32, image: &str| DecalDescriptor {
        color: [1.0; 4],
        atlas: Some(own_atlas(image, None, None)),
        ..decal([x, 0.0, 2.0], [1.0, 0.5, 1.0])
    };
    let bare = render(&mut harness, &view);
    harness.apply(vec![
        place(1, at(-1.0, "texture/a")),
        place(2, at(1.0, "texture/b")),
    ]);
    render(&mut harness, &view);
    harness.apply(vec![place(2, at(1.0, "texture/c"))]);
    render(&mut harness, &view);
    let readout = harness.renderer.gpu_readout().decals;
    assert_eq!(readout.images, 3, "b kept beside a and c: {readout:?}");
    let yellow = solid(&mut harness, "texture/b", 4, [220, 220, 30, 255], srgb);
    harness.apply(vec![yellow]);
    harness.apply(vec![place(2, at(1.0, "texture/b"))]);
    let picture = render(&mut harness, &view);
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::RemoveDecal {
        id: 1,
    })]);
    let solo = render(&mut harness, &view);
    let (pixels, mean) = over(&bare, &solo, &picture);
    assert!(pixels > 200, "the decal shows: {pixels} pixels");
    assert!(
        mean[0] > 2.0 * mean[2] && mean[1] > 2.0 * mean[2],
        "b drawn as defined again, yellow: {mean:?}"
    );
}

/// The camera's one atlas repeats where its texture repeats, as it always
/// did: a region two images wide draws the image twice (#11971).
#[test]
fn a_repeating_atlas_repeats_across_a_wide_region() {
    let mut harness = scene();
    // White then black, a texel each.
    let pixels = [[255u8; 4], [0, 0, 0, 255]].concat();
    let atlas = image(
        &mut harness,
        ATLAS,
        [2, 1],
        &pixels,
        (TextureFilter::Nearest, TextureWrap::Repeat),
        TextureColorSpace::Srgb,
    );
    let view = above(0.0, 3.0, 2.0);
    let bare = render(&mut harness, &view);
    harness.apply(vec![
        atlas,
        RenderDiff::Environment(EnvironmentOp::SetDecalAtlas {
            atlas: Some(own_atlas(ATLAS, None, None)),
        }),
        place(
            1,
            DecalDescriptor {
                color: [1.0; 4],
                uv_rect: [0.0, 0.0, 2.0, 1.0],
                ..decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0])
            },
        ),
    ]);
    let picture = render(&mut harness, &view);
    // Along the middle row, the runs of pixels the decal lightens or
    // darkens: white, black, white, black.
    let mut runs: Vec<bool> = Vec::new();
    for x in 0..WIDTH {
        let ground = rgb(&bare, x, HEIGHT / 2)[0];
        let shown = rgb(&picture, x, HEIGHT / 2)[0];
        if (shown - ground).abs() < 20.0 {
            continue;
        }
        let light = shown > ground;
        if runs.last() != Some(&light) {
            runs.push(light);
        }
    }
    assert_eq!(runs, [true, false, true, false], "the image twice across");
}

/// A decal whose own atlas lost its colour image draws its colour, not the
/// camera's atlas (#11971).
#[test]
fn an_own_atlas_without_its_image_draws_the_colour_not_the_cameras() {
    let mut harness = scene();
    let green = solid(
        &mut harness,
        ATLAS,
        4,
        [30, 220, 30, 255],
        TextureColorSpace::Srgb,
    );
    let view = above(0.0, 3.0, 2.0);
    let bare = render(&mut harness, &view);
    let lost = DecalAtlasDescriptor {
        color: None,
        normals: None,
        emission: None,
    };
    harness.apply(vec![
        green,
        RenderDiff::Environment(EnvironmentOp::SetDecalAtlas {
            atlas: Some(own_atlas(ATLAS, None, None)),
        }),
        place(
            1,
            DecalDescriptor {
                color: [0.9, 0.9, 0.9, 1.0],
                atlas: Some(lost),
                ..decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0])
            },
        ),
    ]);
    let picture = render(&mut harness, &view);
    let (pixels, mean) = over(&bare, &picture, &picture);
    assert!(pixels > 200, "the decal shows: {pixels} pixels");
    assert!(
        (mean[0] - mean[1]).abs() < 10.0,
        "its own light grey, not the camera's green: {mean:?}"
    );
}

/// The light and dark runs a decal makes along the frame's middle row,
/// against `bare`.
fn runs(bare: &[u8], picture: &[u8]) -> Vec<bool> {
    let mut runs: Vec<bool> = Vec::new();
    for x in 0..WIDTH {
        let ground = rgb(bare, x, HEIGHT / 2)[0];
        let shown = rgb(picture, x, HEIGHT / 2)[0];
        if (shown - ground).abs() < 20.0 {
            continue;
        }
        let light = shown > ground;
        if runs.last() != Some(&light) {
            runs.push(light);
        }
    }
    runs
}

/// A repeating camera atlas's emission image, laid out as its colour image,
/// repeats with it, though opened to clamp, as it always did (#11971).
#[test]
fn an_emission_image_repeats_with_its_repeating_colour_image() {
    let mut harness = scene();
    let black = image(
        &mut harness,
        ATLAS,
        [2, 1],
        &[[0, 0, 0, 255u8]; 2].concat(),
        (TextureFilter::Nearest, TextureWrap::Repeat),
        TextureColorSpace::Srgb,
    );
    // Glowing, then not; a texel each.
    let glow = image(
        &mut harness,
        EMISSION,
        [2, 1],
        &[[255u8; 4], [0, 0, 0, 255]].concat(),
        (TextureFilter::Nearest, TextureWrap::Clamp),
        TextureColorSpace::Srgb,
    );
    let view = above(0.0, 3.0, 2.0);
    let bare = render(&mut harness, &view);
    harness.apply(vec![
        black,
        glow,
        RenderDiff::Environment(EnvironmentOp::SetDecalAtlas {
            atlas: Some(own_atlas(ATLAS, None, Some(EMISSION))),
        }),
        place(
            1,
            DecalDescriptor {
                color: [1.0; 4],
                emission: [4.0; 3],
                uv_rect: [0.0, 0.0, 2.0, 1.0],
                ..decal([0.0, 0.0, 2.0], [1.0, 0.5, 1.0])
            },
        ),
    ]);
    let picture = render(&mut harness, &view);
    assert_eq!(
        runs(&bare, &picture),
        [true, false, true, false],
        "glowing twice across, with the colour"
    );
}

/// A decal whose region reaches past its packed image keeps to the image
/// (#11971): the camera atlas, packed beside another decal's image, draws
/// the part of its region past the image as the image's edge, as it does
/// alone, never the image beside it: a region twice as wide, a crop around
/// the edge narrower than a texel (linear), and one wholly past it.
#[test]
fn a_region_past_a_packed_image_keeps_to_its_image() {
    let cases = [
        (
            "twice as wide",
            TextureFilter::Nearest,
            [0.0, 0.0, 2.0, 1.0],
        ),
        (
            "across the edge",
            TextureFilter::Linear,
            [0.875, 0.0, 1.125, 1.0],
        ),
        (
            "past the edge",
            TextureFilter::Nearest,
            [1.0, 0.0, 2.0, 1.0],
        ),
    ];
    for (case, filter, region) in cases {
        let mut harness = scene();
        let sampling = (filter, TextureWrap::Clamp);
        let srgb = TextureColorSpace::Srgb;
        let square = |side: u32, rgba: [u8; 4]| rgba.repeat((side * side) as usize);
        // The camera atlas and "texture/decal-b" share the second layer of
        // 8-texel pages, side by side; the 8-texel image takes the first.
        let images = vec![
            image(
                &mut harness,
                ATLAS,
                [4, 4],
                &square(4, [220, 30, 30, 255]),
                sampling,
                srgb,
            ),
            image(
                &mut harness,
                "texture/decal-b",
                [4, 4],
                &square(4, [30, 30, 220, 255]),
                sampling,
                srgb,
            ),
            image(
                &mut harness,
                "texture/decal-c",
                [8, 8],
                &square(8, [30, 220, 30, 255]),
                sampling,
                srgb,
            ),
            RenderDiff::Environment(EnvironmentOp::SetDecalAtlas {
                atlas: Some(own_atlas(ATLAS, None, None)),
            }),
        ];
        harness.apply(images);
        let view = above(0.0, 3.0, 2.0);
        let at = |x: f32, region: [f32; 4], atlas: Option<DecalAtlasDescriptor>| DecalDescriptor {
            color: [1.0; 4],
            uv_rect: region,
            atlas,
            ..decal([x, 0.0, 2.0], [1.0, 0.5, 1.0])
        };
        let whole = [0.0, 0.0, 1.0, 1.0];
        let decals = [
            at(0.0, region, None),
            at(-1.5, whole, Some(own_atlas("texture/decal-b", None, None))),
            at(1.5, whole, Some(own_atlas("texture/decal-c", None, None))),
        ];
        let (together, alone, bare) = together_and_alone(&mut harness, &view, &decals);
        let readout = harness.renderer.gpu_readout().decals;
        assert_eq!(
            (readout.images, readout.page_size),
            (3, 8),
            "{case}: {readout:?}"
        );
        let (pixels, _) = over(&bare, &alone[0], &alone[0]);
        assert!(pixels > 200, "{case}: the decal shows: {pixels} pixels");
        let change = largest_change(&bare, &alone[0], &together);
        assert!(
            change <= 3,
            "{case}: packed, it draws as alone, red to its edge: {change}"
        );
    }
}
