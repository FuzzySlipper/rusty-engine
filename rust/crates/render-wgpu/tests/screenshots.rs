//! Screenshot fixtures: small retained scenes applied through
//! `PresentationWorld`, rendered offscreen and compared with reference PNGs in
//! `tests/screenshots/`.
//!
//! Tolerance: a pixel differs when any channel differs by more than
//! `CHANNEL_TOLERANCE`; a scene passes when at most `DIFFERING_PIXEL_FRACTION`
//! of its pixels differ. That absorbs rasterization and filtering differences
//! between adapters (llvmpipe in CI, hardware locally) without hiding a wrong
//! transform, material, light or sky.
//!
//! `RENDER_WGPU_BLESS=1 cargo test -p render-wgpu --test screenshots` rewrites
//! the references; failures write `target/render-wgpu-screenshots/<name>.png`.
//! Needs a wgpu adapter: CI uses `WGPU_BACKEND=vulkan` with llvmpipe.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

/// Scenes that draw lines: Vulkan lets implementations rasterize
/// multisampled lines differently (llvmpipe and RADV disagree along them),
/// so these compare with a wider limit. Triangles still meet the default.
const LINE_SCENE_PIXEL_FRACTION: f64 = 0.01;

/// A floor plane of side `size` at y = 0, uv repeating `repeat` times.
fn floor(size: f32, repeat: f32) -> MeshPayloadDescriptor {
    let h = size * 0.5;
    payload(
        vec![-h, 0.0, h, h, 0.0, h, h, 0.0, -h, -h, 0.0, -h],
        [0.0, 1.0, 0.0].repeat(4),
        vec![0.0, repeat, repeat, repeat, repeat, 0.0, 0.0, 0.0],
        vec![0, 1, 2, 0, 2, 3],
        &[(0, 6)],
    )
}

/// A unit box centred on the origin with per-face normals and uv.
fn cube() -> MeshPayloadDescriptor {
    box_mesh([-0.5; 3], [0.5; 3], |_| 0)
}

fn primitive(handle: u64, geometry: Geometry, color: [f32; 4], transform: Transform) -> RenderDiff {
    let mut node = RenderNode::new(geometry);
    node.material = Material {
        color,
        wireframe: false,
    };
    node.transform = transform;
    RenderDiff::Create {
        handle: RenderHandle::new(handle),
        parent: None,
        node,
    }
}

#[test]
fn primitives_draw_unlit_over_the_background_colour() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.02, 0.05, 0.12, 1.0],
        }),
        primitive(
            1,
            Geometry::Cube,
            [0.9, 0.1, 0.1, 1.0],
            transform([-1.4, 0.0, -4.0], 35.0, [1.0; 3]),
        ),
        primitive(
            2,
            Geometry::Sphere,
            [0.1, 0.8, 0.2, 1.0],
            transform([0.0, 0.0, -4.0], 0.0, [1.0; 3]),
        ),
        primitive(
            3,
            Geometry::Quad,
            [0.2, 0.3, 1.0, 0.5],
            transform([1.4, 0.0, -4.0], -20.0, [1.0; 3]),
        ),
        primitive(
            4,
            Geometry::Line {
                a: [-2.0, -1.0, -4.0],
                b: [2.0, -1.0, -4.0],
            },
            [1.0, 0.9, 0.1, 1.0],
            Transform::IDENTITY,
        ),
        primitive(
            5,
            Geometry::Point,
            [1.0, 1.0, 1.0, 1.0],
            transform([0.0, 1.0, -4.0], 0.0, [1.0; 3]),
        ),
    ]);
    let (stats, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    assert_eq!(stats.draws, 5);
    assert_screenshot_within(
        "primitives",
        WIDTH,
        HEIGHT,
        &pixels,
        LINE_SCENE_PIXEL_FRACTION,
    );
}

#[test]
fn textured_static_meshes_take_the_neutral_rig_and_instance_parameters() {
    let mut harness = Harness::new(RendererOptions::default());
    let checker = checker(8, [200, 200, 200, 255], [60, 60, 70, 255]);
    let texture = harness
        .resources
        .texture("texture/checker", 8, 8, &checker, TextureWrap::Repeat);
    let mut glowing = material("material/crate", [0.8, 0.6, 0.4, 1.0], None);
    glowing.roughness = 0.5;
    harness.apply(vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::DefineMaterial {
            material: material("material/floor", [1.0; 4], Some("texture/checker")),
        },
        RenderDiff::DefineMaterial { material: glowing },
        static_mesh("mesh/floor", floor(12.0, 6.0), "material/floor"),
        static_mesh("mesh/crate", cube(), "material/crate"),
        instance(10, None, "mesh/floor", Transform::IDENTITY),
        instance(
            11,
            None,
            "mesh/crate",
            transform([-1.2, 0.5, -1.0], 20.0, [1.0; 3]),
        ),
        instance(
            12,
            None,
            "mesh/crate",
            transform([1.2, 0.5, -1.5], -30.0, [1.0; 3]),
        ),
        RenderDiff::SetMaterialInstanceParameters {
            handle: RenderHandle::new(12),
            slot: 0,
            parameters: Some(MaterialInstanceParameters {
                base_color: None,
                texture_tint: [0.3, 0.3, 1.0, 1.0],
                emission: Some(MaterialInstanceEmission {
                    color: [0.1, 0.1, 0.6],
                    intensity: 1.0,
                }),
            }),
        },
    ]);
    let (stats, pixels) = harness.render(&camera([0.0, 1.8, 3.5], 0.0, -20.0));
    // Both crates share mesh and material: one instanced draw, with the
    // instance parameters in the second crate's row.
    assert_eq!((stats.draws, stats.instances, stats.lights), (2, 3, 2));
    assert_screenshot("lit-textured", &pixels);
}

#[test]
fn a_torch_lights_a_dark_room_when_the_default_rig_is_disabled() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/stone", [0.7, 0.7, 0.7, 1.0], None),
        },
        static_mesh("mesh/floor", floor(10.0, 1.0), "material/stone"),
        static_mesh("mesh/wall", cube(), "material/stone"),
        instance(20, None, "mesh/floor", Transform::IDENTITY),
        instance(
            21,
            None,
            "mesh/wall",
            transform([0.0, 1.5, -3.0], 0.0, [8.0, 3.0, 0.4]),
        ),
        instance(
            22,
            None,
            "mesh/wall",
            transform([-3.0, 1.5, 0.0], 90.0, [8.0, 3.0, 0.4]),
        ),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(23),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.6, 0.25],
                intensity: 6.0,
                enabled: true,
                position: [-1.5, 1.0, -1.8],
                range: Some(6.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(24),
            parent: None,
            light: LightDescriptor::Spot {
                color: [0.3, 0.5, 1.0],
                intensity: 20.0,
                enabled: true,
                position: [2.0, 3.0, 0.5],
                direction: [-0.3, -1.0, -0.4],
                range: None,
                decay: 2.0,
                outer_angle_radians: 0.5,
                penumbra: 0.3,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(25),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0, 1.0, 1.0],
                intensity: 0.05,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
    let (stats, pixels) = harness.render(&camera([1.5, 1.6, 3.0], -20.0, -15.0));
    assert_eq!(stats.lights, 3);
    assert_screenshot("torch", &pixels);
}

#[test]
fn hierarchy_changes_upload_only_the_changed_subtree() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/red", [0.8, 0.2, 0.2, 1.0], None),
        },
        RenderDiff::DefineMaterial {
            material: material("material/blue", [0.2, 0.3, 0.8, 1.0], None),
        },
        static_mesh("mesh/red", cube(), "material/red"),
        static_mesh("mesh/blue", cube(), "material/blue"),
        primitive(
            30,
            Geometry::Group,
            [1.0; 4],
            transform([0.0, 0.0, -5.0], 30.0, [1.0; 3]),
        ),
        instance(
            31,
            Some(30),
            "mesh/red",
            transform([-1.5, 0.0, 0.0], 0.0, [1.0; 3]),
        ),
        instance(
            32,
            Some(30),
            "mesh/blue",
            transform([1.5, 0.0, 0.0], 0.0, [1.0; 3]),
        ),
        primitive(
            33,
            Geometry::Group,
            [1.0; 4],
            transform([0.0, 1.8, -5.0], 0.0, [1.0; 3]),
        ),
        instance(
            34,
            Some(33),
            "mesh/red",
            transform([0.0, 0.0, 0.0], 45.0, [0.6; 3]),
        ),
        instance(
            35,
            Some(34),
            "mesh/blue",
            transform([0.0, 1.0, 0.0], 0.0, [0.5; 3]),
        ),
    ]);
    let view = camera([0.0, 0.5, 0.0], 0.0, 0.0);
    let (first, _) = harness.render(&view);
    // Red and blue instances batch by mesh and material.
    assert_eq!(
        (first.draws, first.instances, first.parts_uploaded),
        (2, 4, 4)
    );

    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(30),
        transform: Some(transform([0.0, -0.5, -5.0], 75.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    let (moved, _) = harness.render(&view);
    // Only the parent's two children are re-uploaded.
    assert_eq!(
        (moved.draws, moved.instances, moved.parts_uploaded),
        (2, 4, 2)
    );

    harness.apply(vec![
        RenderDiff::Update {
            handle: RenderHandle::new(32),
            transform: None,
            material: None,
            visible: Some(false),
            metadata: None,
        },
        RenderDiff::Destroy {
            handle: RenderHandle::new(33),
        },
    ]);
    let (after, pixels) = harness.render(&view);
    assert_eq!(
        (after.draws, after.instances),
        (1, 1),
        "hidden child and destroyed subtree are not drawn"
    );
    let counts = harness.renderer.table_counts();
    assert_eq!(
        (counts.nodes, counts.parts),
        (3, 2),
        "destroy removes the whole subtree"
    );
    assert_screenshot("hierarchy", &pixels);
}

#[test]
fn equirectangular_sky_blends_two_panoramas() {
    let mut harness = Harness::new(RendererOptions::default());
    let (width, height) = (64, 32);
    let day: Vec<u8> = (0..width * height)
        .flat_map(|index| {
            let (u, v) = (index % width, index / width);
            if (44..52).contains(&u) {
                [220, 40, 40, 255]
            } else if v < height / 2 {
                [90, 150, 230, 255]
            } else {
                [110, 80, 50, 255]
            }
        })
        .collect();
    let night = checker(8, [10, 10, 40, 255], [30, 30, 80, 255]);
    let day = harness
        .resources
        .texture("texture/day", width, height, &day, TextureWrap::Clamp);
    let night = harness
        .resources
        .texture("texture/night", 8, 8, &night, TextureWrap::Repeat);
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: day },
        RenderDiff::DefineTexture { texture: night },
        RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                texture: "texture/day".to_owned(),
                blend: Some(SkyBackgroundBlend {
                    texture: "texture/night".to_owned(),
                    amount: 0.25,
                }),
            }),
        }),
    ]);
    // Yaw 180 faces +Z, where the marker stripe (u ≈ 0.75) sits.
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 180.0, 10.0));
    assert_screenshot("sky-blend", &pixels);
}

#[test]
fn resize_changes_the_readback_size() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetBackgroundColor {
            color: [1.0, 0.0, 0.0, 1.0],
        },
    )]);
    harness.target.resize(&harness.gpu, 64, 48, 4);
    let (_, pixels) = harness.render(&camera([0.0; 3], 0.0, 0.0));
    assert_eq!(pixels.len(), 64 * 48 * 4);
    assert_eq!(
        &pixels[..4],
        &[255, 0, 0, 255],
        "linear red encodes to sRGB red"
    );
}

/// Blended parts draw back to front across every blend pipeline: switching
/// the farther panel to double-sided must not move it in front (#8783 review).
#[test]
fn transparent_parts_sort_by_distance_whatever_their_face_culling() {
    let capture = |far_double_sided: bool| {
        let mut harness = Harness::new(RendererOptions::default());
        let blended = |id: &str, color: [f32; 4], double_sided: bool| {
            let mut descriptor = material(id, color, None);
            descriptor.alpha_mode = MaterialAlphaModeDescriptor::Blend;
            descriptor.double_sided = double_sided;
            descriptor.emission_color = [color[0], color[1], color[2]];
            descriptor.emission_intensity = 0.5;
            RenderDiff::DefineMaterial {
                material: descriptor,
            }
        };
        let quad = || {
            payload(
                vec![-1., -1., 0., 1., -1., 0., 1., 1., 0., -1., 1., 0.],
                [0., 0., 1.].repeat(4),
                vec![0., 0., 1., 0., 1., 1., 0., 1.],
                vec![0, 1, 2, 0, 2, 3],
                &[(0, 6)],
            )
        };
        harness.apply(vec![
            blended("material/far", [0.0, 0.0, 1.0, 0.5], far_double_sided),
            blended("material/near", [1.0, 0.0, 0.0, 0.5], false),
            static_mesh("mesh/far", quad(), "material/far"),
            static_mesh("mesh/near", quad(), "material/near"),
            instance(
                1,
                None,
                "mesh/far",
                transform([0.0, 0.0, 0.0], 0.0, [1.0; 3]),
            ),
            instance(
                2,
                None,
                "mesh/near",
                transform([0.0, 0.0, 1.0], 0.0, [1.0; 3]),
            ),
        ]);
        let (_, pixels) = harness.render(&camera([0.0, 0.0, 5.0], 0.0, 0.0));
        let center = ((HEIGHT / 2 * WIDTH + WIDTH / 2) * 4) as usize;
        [pixels[center], pixels[center + 1], pixels[center + 2]]
    };
    let single_sided = capture(false);
    let double_sided = capture(true);
    assert!(
        single_sided[0] > single_sided[2],
        "the nearer red panel blends over the farther blue one: {single_sided:?}"
    );
    assert_eq!(
        single_sided, double_sided,
        "face culling changed the blend order"
    );
}

/// The primary target is multisampled: a black unlit cube on white leaves
/// partially covered pixels along its edges. Single-sampled, every pixel would be exactly black or white.
#[test]
fn primary_targets_antialias_triangle_edges() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [1.0, 1.0, 1.0, 1.0],
        }),
        primitive(
            1,
            Geometry::Cube,
            [0.0, 0.0, 0.0, 1.0],
            transform([0.0, 0.0, -3.0], 30.0, [1.0; 3]),
        ),
    ]);
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    let partial = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 8 && pixel[0] < 247)
        .count();
    assert!(
        partial > 100,
        "only {partial} partially covered edge pixels"
    );
}

/// `Material.wireframe` draws a primitive's triangle edges: the cube is
/// outlined, not filled.
#[test]
fn wireframe_primitives_draw_their_triangle_edges() {
    let lit_pixels = |wireframe: bool| {
        let mut harness = Harness::new(RendererOptions::default());
        let mut cube = RenderNode::new(Geometry::Cube);
        cube.material = Material {
            color: [1.0, 1.0, 1.0, 1.0],
            wireframe,
        };
        cube.transform = transform([0.0, 0.0, -3.0], 30.0, [1.0; 3]);
        harness.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
                color: [0.0, 0.0, 0.0, 1.0],
            }),
            RenderDiff::Create {
                handle: RenderHandle::new(1),
                parent: None,
                node: cube,
            },
        ]);
        let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 15.0));
        let lit = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] > 128)
            .count();
        (lit, pixels)
    };
    let (solid, _) = lit_pixels(false);
    let (outline, pixels) = lit_pixels(true);
    assert!(
        outline > 0 && outline * 2 < solid,
        "wireframe lit {outline} pixels, solid {solid}"
    );
    assert_screenshot_within(
        "wireframe",
        WIDTH,
        HEIGHT,
        &pixels,
        LINE_SCENE_PIXEL_FRACTION,
    );
}

/// A view material on a static mesh is reported: no Engine producer sends
/// one (appearance changes recreate the instance). The rest of the update
/// applies.
#[test]
fn view_materials_on_static_meshes_are_reported_and_the_rest_applies() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/red", [0.8, 0.2, 0.2, 1.0], None),
        },
        static_mesh("mesh/red", cube(), "material/red"),
        instance(
            1,
            None,
            "mesh/red",
            transform([0.0, 0.0, -3.0], 0.0, [1.0; 3]),
        ),
    ]);
    let delta = harness
        .world
        .apply(RenderFrameDiff {
            ops: vec![RenderDiff::Update {
                handle: RenderHandle::new(1),
                transform: None,
                material: Some(Material {
                    color: [0.0, 1.0, 0.0, 1.0],
                    wireframe: false,
                }),
                visible: Some(false),
                metadata: None,
            }],
        })
        .expect("retained model admits the fixture");
    let issues = harness.renderer.apply(&delta, &harness.resources);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].op, "update");
    let (stats, _) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    assert_eq!(stats.draws, 0, "the visibility in the same update applied");
}

#[test]
fn a_texture_defined_again_rebinds_the_materials_sampling_it_and_no_others() {
    let mut harness = Harness::new(RendererOptions::default());
    let solid = |rgba: [u8; 4]| rgba.repeat(4 * 4);
    let mut floor = material("material/floor", [1.0; 4], Some("texture/one"));
    floor.unlit = true;
    // The material arrives before its texture, as streamed content can.
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: floor.clone(),
        },
        static_mesh("mesh/floor", floor_mesh(), "material/floor"),
        instance(10, None, "mesh/floor", Transform::IDENTITY),
    ]);
    let centre = |harness: &mut Harness| {
        let (_, pixels) = harness.render(&camera([0.0, 3.0, 0.01], 0.0, -89.0));
        let at = ((HEIGHT / 2 * WIDTH + WIDTH / 2) * 4) as usize;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    };
    let one = harness.resources.texture(
        "texture/one",
        4,
        4,
        &solid([220, 20, 20, 255]),
        TextureWrap::Repeat,
    );
    harness.apply(vec![RenderDiff::DefineTexture { texture: one }]);
    let red = centre(&mut harness);
    assert!(
        red[0] > 150 && red[1] < 60 && red[2] < 60,
        "the texture arriving binds the material waiting for it: {red:?}"
    );

    let two = harness.resources.texture(
        "texture/two",
        4,
        4,
        &solid([20, 20, 220, 255]),
        TextureWrap::Repeat,
    );
    let mut moved = floor.clone();
    moved.texture = Some("texture/two".to_owned());
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: two },
        RenderDiff::DefineMaterial { material: moved },
    ]);
    let one_again = harness.resources.texture(
        "texture/one",
        4,
        4,
        &solid([20, 220, 20, 255]),
        TextureWrap::Repeat,
    );
    harness.apply(vec![RenderDiff::DefineTexture { texture: one_again }]);
    let blue = centre(&mut harness);
    assert!(
        blue[2] > 150 && blue[0] < 60 && blue[1] < 60,
        "a texture the material no longer samples leaves it alone: {blue:?}"
    );

    let two_again = harness.resources.texture(
        "texture/two",
        4,
        4,
        &solid([220, 220, 20, 255]),
        TextureWrap::Repeat,
    );
    harness.apply(vec![RenderDiff::DefineTexture { texture: two_again }]);
    let yellow = centre(&mut harness);
    assert!(
        yellow[0] > 150 && yellow[1] > 150 && yellow[2] < 60,
        "the texture it now samples rebinds it: {yellow:?}"
    );
}

fn floor_mesh() -> MeshPayloadDescriptor {
    floor(12.0, 1.0)
}
