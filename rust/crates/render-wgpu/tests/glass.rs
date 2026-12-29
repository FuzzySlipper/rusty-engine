//! Glass materials: thin glass refraction (`RenderMaterialDescriptor::refraction`)
//! on meshes and voxel volumes, and tinted translucent sun shadows
//! (`RenderMaterialDescriptor::shadow_transmission`).

mod support;

use glam::{Mat4, Quat, Vec3, Vec4};
use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::{OffscreenTarget, ReferencePart, RendererOptions};
use support::*;

const STRIPES: u64 = 1;
const PANE: u64 = 2;
const POST: u64 = 3;

/// A vertical red/blue striped wall texture so any horizontal refraction shift
/// changes pixel colours sharply.
fn stripe_texture(harness: &mut Harness) -> TextureDescriptor {
    const SIZE: u32 = 64;
    let pixels: Vec<u8> = (0..SIZE * SIZE)
        .flat_map(|i| {
            let x = i % SIZE;
            if (x / 8).is_multiple_of(2) {
                [235, 35, 35, 255]
            } else {
                [35, 75, 235, 255]
            }
        })
        .collect();
    harness.resources.filtered_texture(
        "texture/stripes",
        [SIZE, SIZE],
        &pixels,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    )
}

/// A wavy tangent-space normal map (linear colour space) that tilts normals
/// strongly left and right along U, mimicking leaded or hammered window glass.
fn wavy_normal_texture(harness: &mut Harness) -> TextureDescriptor {
    const SIZE: u32 = 64;
    let pixels: Vec<u8> = (0..SIZE * SIZE)
        .flat_map(|i| {
            let x = (i % SIZE) as f32 / SIZE as f32;
            let nx = (x * std::f32::consts::TAU * 2.0).sin() * 0.72;
            let nz = (1.0 - nx * nx).max(0.0).sqrt();
            let encode = |v: f32| ((v * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
            [encode(nx), encode(0.0), encode(nz), 255]
        })
        .collect();
    let mut texture = harness.resources.filtered_texture(
        "texture/wavy-normal",
        [SIZE, SIZE],
        &pixels,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    );
    texture.payload.as_mut().expect("a payload").color_space = TextureColorSpace::Linear;
    texture
}

/// A quad facing +Z at `z`, spanning `[-half_w, half_w] x [-half_h, half_h]`
/// with unit UVs across the whole face.
fn front_quad(half_w: f32, half_h: f32, z: f32) -> MeshPayloadDescriptor {
    let positions = vec![
        -half_w, -half_h, z, //
        half_w, -half_h, z, //
        half_w, half_h, z, //
        -half_w, half_h, z,
    ];
    let normals = [0.0, 0.0, 1.0].repeat(4);
    let uvs = vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
    let indices = vec![0, 1, 2, 0, 2, 3];
    payload(positions, normals, uvs, indices, &[(0, 6)])
}

fn mean_diff_in(a: &[u8], b: &[u8], xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> f64 {
    let mut total = 0u64;
    let mut count = 0u64;
    for y in ys {
        for x in xs.clone() {
            let p = pixel(a, WIDTH, x, y);
            let q = pixel(b, WIDTH, x, y);
            for c in 0..3 {
                total += u64::from(p[c].abs_diff(q[c]));
            }
            count += 3;
        }
    }
    total as f64 / count as f64
}

fn max_green_excess_in(
    with_post: &[u8],
    without_post: &[u8],
    xs: std::ops::Range<u32>,
    ys: std::ops::Range<u32>,
) -> i32 {
    let mut worst = 0i32;
    for y in ys {
        for x in xs.clone() {
            let p = pixel(with_post, WIDTH, x, y);
            let q = pixel(without_post, WIDTH, x, y);
            let excess = i32::from(p[1]) - i32::from(q[1]);
            worst = worst.max(excess);
        }
    }
    worst
}

/// Thin glass refraction shifts the striped wall behind a wavy glass pane on
/// both meshes and voxel volumes, leaves a flat head-on pane unshifted, never
/// bleeds a foreground post into the glass, and coexists with screen
/// reflections.
#[test]
fn thin_glass_refracts_what_lies_behind_it_on_meshes_and_volumes() {
    let eye = named_camera("eye", [0.0, 0.0, 2.0], 0.0, 0.0);

    let render = |as_volume: bool,
                  refraction: f32,
                  wavy: bool,
                  with_post: bool,
                  reflect: bool,
                  samples: u32| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                screen_reflections: if reflect {
                    ScreenReflectionsQuality::High
                } else {
                    ScreenReflectionsQuality::Off
                },
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
        let stripes = stripe_texture(&mut harness);
        let normal = wavy_normal_texture(&mut harness);

        let mut wall_mat = material("material/wall", [1.0; 4], Some(&stripes.id));
        wall_mat.unlit = true;

        let mut glass_mat = material("material/glass", [0.9, 0.96, 1.0, 0.12], None);
        glass_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
        glass_mat.roughness = 0.05;
        glass_mat.refraction = refraction;
        if reflect {
            glass_mat.screen_reflection = 0.4;
        }
        if wavy {
            glass_mat.normal_map = Some(MaterialNormalMapDescriptor {
                texture: normal.id.clone(),
                scale: 1.0,
            });
            // Match a 2 m × 2 m quad's UV scale on the 1 m cells of the volume.
            glass_mat.texture_transform = Some(MaterialTextureTransformDescriptor {
                scale: [if as_volume { 0.5 } else { 1.0 }; 2],
                offset: [0.0; 2],
            });
        }

        let mut post_mat = material("material/post", [0.05, 1.0, 0.05, 1.0], None);
        post_mat.unlit = true;

        let mut ops = vec![
            RenderDiff::DefineTexture { texture: stripes },
            RenderDiff::DefineTexture { texture: normal },
            RenderDiff::DefineMaterial { material: wall_mat },
            RenderDiff::DefineMaterial {
                material: glass_mat,
            },
            RenderDiff::DefineMaterial { material: post_mat },
            RenderDiff::CreateLight {
                handle: RenderHandle::new(10),
                parent: None,
                light: LightDescriptor::Ambient {
                    color: [1.0; 3],
                    intensity: 0.35,
                    enabled: true,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                    range: None,
                },
            },
            static_mesh("mesh/wall", front_quad(5.0, 3.0, -5.0), "material/wall"),
            instance(STRIPES, None, "mesh/wall", Transform::IDENTITY),
        ];

        if as_volume {
            // 2 × 2 × 1 cells of size 1.0 placed at (-1, -1, -3), so the +Z
            // front face lies at z = -2, spanning x in [-1, 1], y in [-1, 1],
            // matching `front_quad(1.0, 1.0, -2.0)` exactly.
            let palette = [None, Some(1)].map(|see_through| VolumePaletteEntry {
                see_through,
                ..Default::default()
            });
            ops.push(RenderDiff::DefineVoxelVolume {
                volume: VoxelVolume {
                    id: "volume/pane".to_owned(),
                    cell_size: 1.0,
                    texture_origin: [0; 3],
                    half_cells: false,
                    occupied: Some(VolumeBox {
                        min: [0; 3],
                        max: [2, 2, 1],
                    }),
                    corner_occlusion: 0.0,
                    palette: palette.into(),
                    materials: vec!["material/glass".to_owned()],
                    cells: VolumeCells::from_fn([2, 2, 1], |_| 1),
                },
            });
            ops.push(RenderDiff::CreateVoxelVolumeInstance {
                handle: RenderHandle::new(PANE),
                parent: None,
                instance: VoxelVolumeInstanceDescriptor {
                    volume: "volume/pane".to_owned(),
                    transform: transform([-1.0, -1.0, -3.0], 0.0, [1.0; 3]),
                    visible: true,
                    metadata: RenderMetadata::default(),
                    layer: RenderLayer::Scene,
                    shadow_casting: Default::default(),
                    in_place_of: None,
                },
            });
        } else {
            ops.push(static_mesh(
                "mesh/pane",
                front_quad(1.0, 1.0, -2.0),
                "material/glass",
            ));
            ops.push(instance(PANE, None, "mesh/pane", Transform::IDENTITY));
        }

        if with_post {
            // Bright green foreground mullion at z = -0.5, x in [-0.08, 0.08],
            // right in front of the centre of the glass pane.
            ops.push(static_mesh(
                "mesh/post",
                box_mesh([-0.08, -1.5, -0.55], [0.08, 1.5, -0.45], |_| 0),
                "material/post",
            ));
            ops.push(instance(POST, None, "mesh/post", Transform::IDENTITY));
        }

        harness.apply(ops);
        let (_, image) = harness.render(&eye);
        (harness, image)
    };

    // Central pane region (inside the 2 m × 2 m pane at z = -2 from z = 2).
    let pane_x = WIDTH * 3 / 8..WIDTH * 5 / 8;
    let pane_y = HEIGHT / 4..HEIGHT * 3 / 4;

    let (_, mesh_still) = render(false, 0.0, true, false, false, 1);
    let (_, mesh_bent) = render(false, 0.85, true, false, false, 1);
    let (_, mesh_flat_still) = render(false, 0.0, false, false, false, 1);
    let (_, mesh_flat_bent) = render(false, 0.85, false, false, false, 1);
    keep("glass-refract-mesh-still", &mesh_still);
    keep("glass-refract-mesh-bent", &mesh_bent);

    let mesh_shift = mean_diff_in(&mesh_bent, &mesh_still, pane_x.clone(), pane_y.clone());
    println!("mesh wavy refraction shift: {mesh_shift:.2}");
    assert!(
        mesh_shift > 10.0,
        "wavy glass pane must visibly refract stripes behind it: {mesh_shift}"
    );

    let flat_shift = mean_diff_in(
        &mesh_flat_bent,
        &mesh_flat_still,
        pane_x.clone(),
        pane_y.clone(),
    );
    println!("mesh flat head-on shift: {flat_shift:.2}");
    assert!(
        flat_shift < 2.0,
        "flat head-on pane must not grossly distort stripes: {flat_shift}"
    );

    // Foreground safety: bright green post in front of centre must NOT bleed
    // into the adjacent glass strip to the right of the post.
    let (_, mesh_with_post) = render(false, 0.85, true, true, false, 1);
    keep("glass-refract-mesh-post", &mesh_with_post);
    // Post covers roughly x in [WIDTH/2 - 12, WIDTH/2 + 12]; check glass right
    // beside it (14..45 px to the right of centre).
    let beside_x = (WIDTH / 2 + 14)..(WIDTH / 2 + 45);
    let bleed = max_green_excess_in(
        &mesh_with_post,
        &mesh_bent,
        beside_x.clone(),
        pane_y.clone(),
    );
    println!("mesh foreground green bleed beside post: {bleed}");
    assert!(
        bleed <= 4,
        "foreground post must not bleed green into refracted glass: {bleed}"
    );

    // VoxelVolume parity + fresh determinism + MSAA + foreground safety.
    for samples in [1, 4] {
        let (_, mesh_ref) = render(false, 0.85, true, false, false, samples);
        let (vol_harness, vol_bent) = render(true, 0.85, true, false, false, samples);
        let (_, vol_still) = render(true, 0.0, true, false, false, samples);
        keep(&format!("glass-refract-vol-{samples}"), &vol_bent);
        let vol_shift = mean_diff_in(&vol_bent, &vol_still, pane_x.clone(), pane_y.clone());
        let vol_vs_mesh = mean_diff_in(&vol_bent, &mesh_ref, pane_x.clone(), pane_y.clone());
        println!("volume ({samples}x): shift={vol_shift:.2}, vs_mesh={vol_vs_mesh:.2}");
        assert!(
            vol_shift > 10.0,
            "volume wavy glass ({samples}x) must refract stripes: {vol_shift}"
        );
        assert!(
            vol_vs_mesh < 4.0,
            "volume glass ({samples}x) must match mesh refraction: {vol_vs_mesh}"
        );
        assert_eq!(
            differing_pixels(&vol_harness.render_fresh(&eye).1, &vol_bent),
            0,
            "volume glass refraction ({samples}x) must be fresh-deterministic"
        );
    }

    let (_, vol_with_post) = render(true, 0.85, true, true, false, 1);
    let (_, vol_no_post) = render(true, 0.85, true, false, false, 1);
    keep("glass-refract-vol-post", &vol_with_post);
    let vol_bleed = max_green_excess_in(&vol_with_post, &vol_no_post, beside_x, pane_y.clone());
    println!("volume foreground green bleed beside post: {vol_bleed}");
    assert!(
        vol_bleed <= 4,
        "foreground post must not bleed green into volume refracted glass: {vol_bleed}"
    );

    // Refraction + ScreenReflection together on both mesh and volume.
    let (_, mesh_both) = render(false, 0.85, true, false, true, 1);
    let (_, vol_both) = render(true, 0.85, true, false, true, 1);
    keep("glass-refract-reflect-mesh", &mesh_both);
    keep("glass-refract-reflect-vol", &vol_both);
    let both_diff = mean_diff_in(&vol_both, &mesh_both, pane_x.clone(), pane_y.clone());
    let both_shift = mean_diff_in(&mesh_both, &mesh_still, pane_x, pane_y);
    println!("refract+reflect: shift={both_shift:.2}, vol_vs_mesh={both_diff:.2}");
    assert!(
        both_shift > 10.0,
        "refraction must stay active with screen reflections: {both_shift}"
    );
    assert!(
        both_diff < 5.0,
        "volume refract+reflect must match mesh: {both_diff}"
    );
}

/// Project a world-space point into `(x, y)` pixel coordinates of `cam` at
/// `WIDTH x HEIGHT`, using the same camera orientation and projection as
/// `render_wgpu::camera`.
fn project_pixel(cam: &RendererCompositionCamera, world: [f32; 3]) -> (u32, u32) {
    let pos = Vec3::new(
        cam.pose.position[0] as f32,
        cam.pose.position[1] as f32,
        cam.pose.position[2] as f32,
    );
    let orientation = Quat::from_rotation_y(-(cam.pose.yaw_degrees as f32).to_radians())
        * Quat::from_rotation_x((cam.pose.pitch_degrees as f32).to_radians());
    let view = Mat4::from_rotation_translation(orientation, pos).inverse();
    let (fov_y, near) = match cam.projection {
        RendererCameraProjection::Perspective {
            fov_y_degrees,
            near,
            ..
        } => ((fov_y_degrees as f32).to_radians(), near as f32),
        _ => unreachable!("perspective camera"),
    };
    let aspect = WIDTH as f32 / HEIGHT as f32;
    let proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(fov_y, aspect, near);
    let clip = proj * view * Vec4::new(world[0], world[1], world[2], 1.0);
    assert!(clip.w > 0.0, "world point {world:?} is behind the camera");
    let ndc = clip.truncate() / clip.w;
    let x = ((ndc.x * 0.5 + 0.5) * WIDTH as f32).round() as i32;
    let y = ((0.5 - ndc.y * 0.5) * HEIGHT as f32).round() as i32;
    assert!(
        (2..WIDTH as i32 - 2).contains(&x) && (2..HEIGHT as i32 - 2).contains(&y),
        "world point {world:?} projects out of view: ({x}, {y})"
    );
    (x as u32, y as u32)
}

/// Mean RGB over a 3x3 patch around a projected world-space point.
fn sample_world(image: &[u8], cam: &RendererCompositionCamera, world: [f32; 3]) -> [f32; 3] {
    let (x, y) = project_pixel(cam, world);
    mean(image, (x - 1)..(x + 2), (y - 1)..(y + 2))
}

/// A 60x4 stained-glass window texture with three equal vertical strips:
/// - `u in [0, 1/3)` -> fully transparent alpha-0 (red RGB with alpha 0, must
///   transmit pure white sunlight)
/// - `u in [1/3, 2/3)` -> opaque black lead mullion (blocks sunlight)
/// - `u in [2/3, 1)` -> opaque bright green glass (tints sunlight green)
fn stained_window_texture(harness: &mut Harness) -> TextureDescriptor {
    const W: u32 = 60;
    const H: u32 = 4;
    let pixels: Vec<u8> = (0..W * H)
        .flat_map(|i| {
            let x = i % W;
            if x < 20 {
                [255, 20, 20, 0]
            } else if x < 40 {
                [0, 0, 0, 255]
            } else {
                [25, 240, 25, 255]
            }
        })
        .collect();
    harness.resources.filtered_texture(
        "texture/stained-window",
        [W, H],
        &pixels,
        TextureFilter::Nearest,
        TextureWrap::Repeat,
    )
}

/// Build the 4-bay stained-glass shadow test scene as either `StaticMesh` boxes
/// or `VoxelVolume`s:
/// - Bay 0 (`x in [-4.5, -2.5]`): single red stained glass (`[0.92, 0.08, 0.08]`)
///   + an opaque blocker post overlapping the left edge of the red shadow beam.
/// - Bay 1 (`x in [-1.7, 0.3]`): stacked red + blue panes separated by 1 m of air
///   (in volume mode, one `2x4x3` volume with air between the panes) -> purple.
/// - Bay 2 (`x in [1.1, 3.1]`): textured stained-glass window (`[1, 1, 1]`):
///   left green strip, middle black lead bar, right clear alpha-0 strip.
/// - Bay 3 (`x in [3.9, 5.9]`): backward-compatibility `translucent_shadow = true`
///   with default `shadow_transmission = [0, 0, 0]` -> dark neutral shadow.
fn build_stained_bays(harness: &mut Harness, as_volume: bool) {
    let window_tex = stained_window_texture(harness);

    let mut floor_mat = material("material/floor", [0.85, 0.85, 0.85, 1.0], None);
    floor_mat.roughness = 1.0;

    let mut opaque_mat = material("material/opaque", [0.75, 0.75, 0.75, 1.0], None);
    opaque_mat.roughness = 1.0;

    let mut red_mat = material("material/red-glass", [0.92, 0.12, 0.12, 0.25], None);
    red_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    red_mat.roughness = 0.08;
    red_mat.shadow_transmission = [0.92, 0.08, 0.08];

    let mut stack_red_mat = material("material/stack-red", [0.95, 0.20, 0.20, 0.22], None);
    stack_red_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    stack_red_mat.roughness = 0.08;
    stack_red_mat.shadow_transmission = [0.95, 0.20, 0.20];

    let mut stack_blue_mat = material("material/stack-blue", [0.20, 0.20, 0.95, 0.22], None);
    stack_blue_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    stack_blue_mat.roughness = 0.08;
    stack_blue_mat.shadow_transmission = [0.20, 0.20, 0.95];

    let mut tex_mat = material(
        "material/tex-glass",
        [1.0, 1.0, 1.0, 0.35],
        Some(&window_tex.id),
    );
    tex_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    tex_mat.roughness = 0.08;
    tex_mat.shadow_transmission = [1.0, 1.0, 1.0];
    if as_volume {
        tex_mat.texture_transform = Some(MaterialTextureTransformDescriptor {
            scale: [0.5, 0.5],
            offset: [0.0, 0.0],
        });
    }

    let mut legacy_mat = material("material/legacy-glass", [0.9, 0.9, 0.9, 0.25], None);
    legacy_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    legacy_mat.roughness = 0.08;
    legacy_mat.translucent_shadow = true;

    let mut ops = vec![
        RenderDiff::DefineTexture {
            texture: window_tex,
        },
        RenderDiff::DefineMaterial {
            material: floor_mat,
        },
        RenderDiff::DefineMaterial {
            material: opaque_mat,
        },
        RenderDiff::DefineMaterial { material: red_mat },
        RenderDiff::DefineMaterial {
            material: stack_red_mat,
        },
        RenderDiff::DefineMaterial {
            material: stack_blue_mat,
        },
        RenderDiff::DefineMaterial { material: tex_mat },
        RenderDiff::DefineMaterial {
            material: legacy_mat,
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-20.0, -0.2, -20.0], [20.0, 0.0, 20.0], |_| 0),
            "material/floor",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
        // Opaque blocker post inside the left edge of Bay 0's red shadow beam.
        static_mesh(
            "mesh/blocker",
            box_mesh([-4.3, 0.0, -1.3], [-3.8, 1.1, -0.9], |_| 0),
            "material/opaque",
        ),
        instance(2, None, "mesh/blocker", Transform::IDENTITY),
        // Strong white directional sun shining from (-Z, +Y) toward (+Z, -Y)
        // at 45°, casting shadows onto the floor at z in [-1.5, +0.5].
        RenderDiff::CreateLight {
            handle: RenderHandle::new(90),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.5,
                enabled: true,
                direction: [0.0, -1.0, 1.0],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(91),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.06,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ];

    if as_volume {
        let single_palette = vec![
            VolumePaletteEntry::default(),
            VolumePaletteEntry {
                see_through: Some(1),
                ..Default::default()
            },
        ];
        let stack_palette = vec![
            VolumePaletteEntry::default(),
            VolumePaletteEntry {
                faces: [0; 6],
                see_through: Some(1),
                ..Default::default()
            },
            VolumePaletteEntry {
                faces: [1; 6],
                see_through: Some(2),
                ..Default::default()
            },
        ];
        // Bay 0: 2x2x1 red glass volume.
        ops.push(RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: "volume/bay0".to_owned(),
                cell_size: 1.0,
                texture_origin: [0; 3],
                half_cells: false,
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: [2, 2, 1],
                }),
                corner_occlusion: 0.0,
                palette: single_palette.clone(),
                materials: vec!["material/red-glass".to_owned()],
                cells: VolumeCells::from_fn([2, 2, 1], |_| 1),
            },
        });
        ops.push(RenderDiff::CreateVoxelVolumeInstance {
            handle: RenderHandle::new(10),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: "volume/bay0".to_owned(),
                transform: transform([-4.5, 0.0, -2.5], 0.0, [1.0; 3]),
                visible: true,
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
                in_place_of: None,
            },
        });
        // Bay 1: 2x4x3 single volume with z=0 red, z=1 air, z=2 blue.
        ops.push(RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: "volume/bay1".to_owned(),
                cell_size: 1.0,
                texture_origin: [0; 3],
                half_cells: false,
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: [2, 4, 3],
                }),
                corner_occlusion: 0.0,
                palette: stack_palette,
                materials: vec![
                    "material/stack-red".to_owned(),
                    "material/stack-blue".to_owned(),
                ],
                cells: VolumeCells::from_fn([2, 4, 3], |[_x, _y, z]| match z {
                    0 => 1,
                    2 => 2,
                    _ => 0,
                }),
            },
        });
        ops.push(RenderDiff::CreateVoxelVolumeInstance {
            handle: RenderHandle::new(11),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: "volume/bay1".to_owned(),
                transform: transform([-1.7, 0.0, -4.0], 0.0, [1.0; 3]),
                visible: true,
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
                in_place_of: None,
            },
        });
        // Bay 2: 2x2x1 textured stained glass volume.
        ops.push(RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: "volume/bay2".to_owned(),
                cell_size: 1.0,
                texture_origin: [0; 3],
                half_cells: false,
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: [2, 2, 1],
                }),
                corner_occlusion: 0.0,
                palette: single_palette.clone(),
                materials: vec!["material/tex-glass".to_owned()],
                cells: VolumeCells::from_fn([2, 2, 1], |_| 1),
            },
        });
        ops.push(RenderDiff::CreateVoxelVolumeInstance {
            handle: RenderHandle::new(12),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: "volume/bay2".to_owned(),
                transform: transform([1.1, 0.0, -2.5], 0.0, [1.0; 3]),
                visible: true,
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
                in_place_of: None,
            },
        });
        // Bay 3: 2x2x1 legacy translucent_shadow volume.
        ops.push(RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: "volume/bay3".to_owned(),
                cell_size: 1.0,
                texture_origin: [0; 3],
                half_cells: false,
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: [2, 2, 1],
                }),
                corner_occlusion: 0.0,
                palette: single_palette,
                materials: vec!["material/legacy-glass".to_owned()],
                cells: VolumeCells::from_fn([2, 2, 1], |_| 1),
            },
        });
        ops.push(RenderDiff::CreateVoxelVolumeInstance {
            handle: RenderHandle::new(13),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: "volume/bay3".to_owned(),
                transform: transform([3.9, 0.0, -2.5], 0.0, [1.0; 3]),
                visible: true,
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
                in_place_of: None,
            },
        });
    } else {
        ops.extend([
            static_mesh(
                "mesh/bay0",
                box_mesh([-4.5, 0.0, -2.5], [-2.5, 2.0, -1.5], |_| 0),
                "material/red-glass",
            ),
            instance(10, None, "mesh/bay0", Transform::IDENTITY),
            static_mesh(
                "mesh/bay1-back",
                box_mesh([-1.7, 0.0, -4.0], [0.3, 4.0, -3.0], |_| 0),
                "material/stack-red",
            ),
            instance(11, None, "mesh/bay1-back", Transform::IDENTITY),
            static_mesh(
                "mesh/bay1-front",
                box_mesh([-1.7, 0.0, -2.0], [0.3, 4.0, -1.0], |_| 0),
                "material/stack-blue",
            ),
            instance(12, None, "mesh/bay1-front", Transform::IDENTITY),
            static_mesh(
                "mesh/bay2",
                box_mesh([1.1, 0.0, -2.5], [3.1, 2.0, -1.5], |_| 0),
                "material/tex-glass",
            ),
            instance(13, None, "mesh/bay2", Transform::IDENTITY),
            static_mesh(
                "mesh/bay3",
                box_mesh([3.9, 0.0, -2.5], [5.9, 2.0, -1.5], |_| 0),
                "material/legacy-glass",
            ),
            instance(14, None, "mesh/bay3", Transform::IDENTITY),
        ]);
    }

    harness.apply(ops);
}

fn assert_stained_bays(label: &str, image: &[u8], cam: &RendererCompositionCamera) {
    let sunlit = sample_world(image, cam, [-2.1, 0.0, -0.9]);
    let bay0_red = sample_world(image, cam, [-3.0, 0.0, -0.9]);
    let bay0_blocker = sample_world(image, cam, [-4.05, 0.0, -0.35]);
    let bay1_violet = sample_world(image, cam, [-0.7, 0.0, -0.4]);
    let bay2_green = sample_world(image, cam, [1.45, 0.0, -0.9]);
    let bay2_lead = sample_world(image, cam, [2.1, 0.0, -0.9]);
    let bay2_clear = sample_world(image, cam, [2.75, 0.0, -0.9]);
    let bay3_legacy = sample_world(image, cam, [4.9, 0.0, -0.9]);

    println!(
        "{label}:\n  sunlit={sunlit:?}\n  red={bay0_red:?} blocker={bay0_blocker:?}\n  violet={bay1_violet:?}\n  tex(green={bay2_green:?}, lead={bay2_lead:?}, clear={bay2_clear:?})\n  legacy={bay3_legacy:?}"
    );

    // Sunlit gap: bright neutral white.
    assert!(
        sunlit[0] > 170.0 && sunlit[1] > 170.0 && sunlit[2] > 170.0,
        "{label}: sunlit floor must be bright neutral: {sunlit:?}"
    );
    assert!(
        (sunlit[0] - sunlit[1]).abs() < 12.0 && (sunlit[0] - sunlit[2]).abs() < 12.0,
        "{label}: sunlit floor must stay neutral: {sunlit:?}"
    );

    // Bay 0: vivid red-tinted shadow (`R >> G, B`).
    assert!(
        bay0_red[0] > 140.0 && bay0_red[0] > bay0_red[1] + 60.0 && bay0_red[0] > bay0_red[2] + 60.0,
        "{label}: bay 0 red stained glass must tint shadow strongly red: {bay0_red:?}"
    );

    // Bay 0 opaque blocker inside the red beam: dark neutral shadow.
    assert!(
        bay0_blocker[0] < 75.0 && bay0_blocker[1] < 75.0 && bay0_blocker[2] < 75.0,
        "{label}: opaque blocker inside red beam must cast a dark shadow: {bay0_blocker:?}"
    );

    // Bay 1: stacked red + blue panes multiply into purple/violet (`R, B > G`,
    // and clearly darker in R than single red pane).
    assert!(
        bay1_violet[0] > bay1_violet[1] + 25.0 && bay1_violet[2] > bay1_violet[1] + 25.0,
        "{label}: stacked red+blue panes must multiply into violet (R,B >> G): {bay1_violet:?}"
    );
    assert!(
        bay1_violet[0] < bay0_red[0] - 40.0,
        "{label}: stacked red+blue panes must attenuate red vs single red pane: violet={bay1_violet:?} vs red={bay0_red:?}"
    );

    // Bay 2: textured stained glass (green strip, black lead bar, clear alpha-0).
    assert!(
        bay2_green[1] > 140.0
            && bay2_green[1] > bay2_green[0] + 60.0
            && bay2_green[1] > bay2_green[2] + 60.0,
        "{label}: textured green strip must cast a green shadow: {bay2_green:?}"
    );
    assert!(
        bay2_lead[0] < 80.0 && bay2_lead[1] < 80.0 && bay2_lead[2] < 80.0,
        "{label}: opaque black lead bar must cast a dark shadow: {bay2_lead:?}"
    );
    assert!(
        bay2_clear[0] > 165.0
            && bay2_clear[1] > 165.0
            && bay2_clear[2] > 165.0
            && (bay2_clear[0] - bay2_clear[1]).abs() < 15.0,
        "{label}: alpha-0 texels must transmit un-tinted white sunlight: {bay2_clear:?}"
    );

    // Bay 3: legacy `translucent_shadow = true` with default `[0, 0, 0]` stays
    // a dark neutral opaque shadow.
    assert!(
        bay3_legacy[0] < 75.0 && bay3_legacy[1] < 75.0 && bay3_legacy[2] < 75.0,
        "{label}: legacy translucent_shadow must cast a dark neutral shadow: {bay3_legacy:?}"
    );
}

/// Build a closed matte white room (`[-4, 0, -4]` to `[4, 4, 4]`) with a 4 m
/// wide window in the `-Z` wall (`x in [-2, 2], y in [0.4, 3.4], z = -4`).
/// Sun shines from `(-Z, +Y)` through the window onto the floor and `+Z` wall;
/// the `-X` side wall (and ceiling) receives ZERO direct sun, only indirect
/// bounce light!
fn build_stained_room(
    harness: &mut Harness,
    window: Option<(&str, bool)>,
    shadow_transmission: [f32; 3],
) {
    let mut plaster = material("material/plaster", [0.85, 0.85, 0.85, 1.0], None);
    plaster.roughness = 1.0;

    let mut ops = vec![
        RenderDiff::DefineMaterial { material: plaster },
        // Floor & roof.
        static_mesh(
            "mesh/room-floor",
            box_mesh([-5.0, -0.5, -5.0], [5.0, 0.0, 5.0], |_| 0),
            "material/plaster",
        ),
        instance(100, None, "mesh/room-floor", Transform::IDENTITY),
        static_mesh(
            "mesh/room-roof",
            box_mesh([-5.0, 4.0, -5.0], [5.0, 4.5, 5.0], |_| 0),
            "material/plaster",
        ),
        instance(101, None, "mesh/room-roof", Transform::IDENTITY),
        // Left (-X), right (+X), and back (+Z) solid walls.
        static_mesh(
            "mesh/room-left",
            box_mesh([-4.5, 0.0, -5.0], [-4.0, 4.0, 5.0], |_| 0),
            "material/plaster",
        ),
        instance(102, None, "mesh/room-left", Transform::IDENTITY),
        static_mesh(
            "mesh/room-right",
            box_mesh([4.0, 0.0, -5.0], [4.5, 4.0, 5.0], |_| 0),
            "material/plaster",
        ),
        instance(103, None, "mesh/room-right", Transform::IDENTITY),
        static_mesh(
            "mesh/room-back",
            box_mesh([-5.0, 0.0, 4.0], [5.0, 4.0, 4.5], |_| 0),
            "material/plaster",
        ),
        instance(104, None, "mesh/room-back", Transform::IDENTITY),
        // Front (-Z) wall framing the window (`x in [-2, 2], y in [0.5, 3.5]`).
        static_mesh(
            "mesh/room-front-l",
            box_mesh([-4.5, 0.0, -4.5], [-2.0, 4.0, -4.0], |_| 0),
            "material/plaster",
        ),
        instance(105, None, "mesh/room-front-l", Transform::IDENTITY),
        static_mesh(
            "mesh/room-front-r",
            box_mesh([2.0, 0.0, -4.5], [4.5, 4.0, -4.0], |_| 0),
            "material/plaster",
        ),
        instance(106, None, "mesh/room-front-r", Transform::IDENTITY),
        static_mesh(
            "mesh/room-front-b",
            box_mesh([-2.0, 0.0, -4.5], [2.0, 0.5, -4.0], |_| 0),
            "material/plaster",
        ),
        instance(107, None, "mesh/room-front-b", Transform::IDENTITY),
        static_mesh(
            "mesh/room-front-t",
            box_mesh([-2.0, 3.5, -4.5], [2.0, 4.0, -4.0], |_| 0),
            "material/plaster",
        ),
        instance(108, None, "mesh/room-front-t", Transform::IDENTITY),
        // Sun shining straight along +Z and down -Y through the -Z window onto
        // the centre of the floor (`x in [-2, 2]`), never touching the -X wall.
        RenderDiff::CreateLight {
            handle: RenderHandle::new(190),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 6.0,
                enabled: true,
                direction: [0.0, -0.7, 0.7],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ];

    match window {
        None => {
            // Solid opaque plug sealing the window completely.
            ops.push(static_mesh(
                "mesh/room-plug",
                box_mesh([-2.0, 0.5, -4.5], [2.0, 3.5, -4.0], |_| 0),
                "material/plaster",
            ));
            ops.push(instance(109, None, "mesh/room-plug", Transform::IDENTITY));
        }
        Some((mat_id, as_volume)) => {
            let mut glass = material(
                mat_id,
                [
                    shadow_transmission[0],
                    shadow_transmission[1],
                    shadow_transmission[2],
                    0.25,
                ],
                None,
            );
            glass.alpha_mode = MaterialAlphaModeDescriptor::Blend;
            glass.roughness = 0.08;
            glass.shadow_transmission = shadow_transmission;
            ops.push(RenderDiff::DefineMaterial { material: glass });
            if as_volume {
                let palette = vec![
                    VolumePaletteEntry::default(),
                    VolumePaletteEntry {
                        see_through: Some(1),
                        ..Default::default()
                    },
                ];
                ops.push(RenderDiff::DefineVoxelVolume {
                    volume: VoxelVolume {
                        id: "volume/room-window".to_owned(),
                        cell_size: 1.0,
                        texture_origin: [0; 3],
                        half_cells: false,
                        occupied: Some(VolumeBox {
                            min: [0; 3],
                            max: [4, 3, 1],
                        }),
                        corner_occlusion: 0.0,
                        palette,
                        materials: vec![mat_id.to_owned()],
                        cells: VolumeCells::from_fn([4, 3, 1], |_| 1),
                    },
                });
                ops.push(RenderDiff::CreateVoxelVolumeInstance {
                    handle: RenderHandle::new(109),
                    parent: None,
                    instance: VoxelVolumeInstanceDescriptor {
                        volume: "volume/room-window".to_owned(),
                        transform: transform([-2.0, 0.5, -4.5], 0.0, [1.0; 3]),
                        visible: true,
                        metadata: RenderMetadata::default(),
                        layer: RenderLayer::Scene,
                        shadow_casting: Default::default(),
                        in_place_of: None,
                    },
                });
            } else {
                ops.push(static_mesh(
                    "mesh/room-window",
                    box_mesh([-2.0, 0.5, -4.4], [2.0, 3.5, -4.1], |_| 0),
                    mat_id,
                ));
                ops.push(instance(109, None, "mesh/room-window", Transform::IDENTITY));
            }
        }
    }

    harness.apply(ops);
}

/// Stained glass casts tinted directional sun shadows consistently across
/// shadow-map cascades (including steady sun shadows), ray-traced sun shadows,
/// ray-traced direct light, ray-traced global illumination, and the offline ray
/// reference, on both meshes and voxel volumes.
#[test]
fn stained_glass_casts_tinted_sun_shadows_across_maps_and_rays() {
    let (_turn, gpu) = ray_gpu();
    let eye = camera([0.5, 5.4, 4.6], 0.0, -43.0);

    // 1. Shadow-map cascades: Mesh & VoxelVolume, normal & steady sun shadows.
    for as_volume in [false, true] {
        for steady in [false, true] {
            let mut harness = Harness::on(
                gpu.clone(),
                RendererOptions {
                    default_world_lights: false,
                    settings: RendererSettingsDescriptor {
                        shadows: true,
                        steady_sun_shadows: steady,
                        ..RendererSettingsDescriptor::DEFAULT
                    },
                    ..RendererOptions::default()
                },
            );
            build_stained_bays(&mut harness, as_volume);
            let (_, image) = harness.render(&eye);
            let kind = if as_volume { "volume" } else { "mesh" };
            let mode = if steady { "steady" } else { "cascades" };
            let label = format!("stained-{mode}-{kind}");
            keep(&label, &image);
            assert_stained_bays(&label, &image, &eye);
            if !steady {
                assert_eq!(
                    differing_pixels(&harness.render_fresh(&eye).1, &image),
                    0,
                    "{label}: must be fresh-deterministic"
                );
            }
        }
    }

    // Ray-traced paths require hardware ray queries (skipped cleanly on
    // llvmpipe, enforced under `scripts/run_tests.py --rays`).
    if gpu.is_software() || gpu.ray_refusal().is_some() {
        return;
    }

    // 2. Ray-traced sun shadows (`ray_traced_shadows = true`).
    for as_volume in [false, true] {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ray_traced_shadows: true,
                    antialiasing: Antialiasing::Off,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        harness.target = OffscreenTarget::new(&gpu, WIDTH, HEIGHT, harness.renderer.samples());
        build_stained_bays(&mut harness, as_volume);
        // Frame 1 builds BLAS/TLAS; frame 2 traces the sun mask.
        harness.render(&eye);
        let (_, image) = harness.render(&eye);
        assert_eq!(
            harness.renderer.settings_readout().ray_traced_shadows,
            None,
            "ray_traced_shadows must run on a ray-query GPU"
        );
        assert_eq!(
            harness.renderer.shadow_report().layers,
            0,
            "no cascades should run while ray_traced_shadows traces the sun"
        );
        let kind = if as_volume { "volume" } else { "mesh" };
        let label = format!("stained-rt-shadows-{kind}");
        keep(&label, &image);
        assert_stained_bays(&label, &image, &eye);
    }

    // 3. Ray-traced direct light (`ray_traced_direct_light = true`) + offline
    //    ray reference parity check on the red bay.
    for as_volume in [false, true] {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ray_traced_direct_light: true,
                    antialiasing: Antialiasing::Off,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        harness.target = OffscreenTarget::new(&gpu, WIDTH, HEIGHT, harness.renderer.samples());
        build_stained_bays(&mut harness, as_volume);
        harness.render(&eye);
        let (_, image) = harness.render(&eye);
        assert_eq!(
            harness.renderer.settings_readout().ray_traced_direct_light,
            None,
            "ray_traced_direct_light must run on a ray-query GPU"
        );
        let kind = if as_volume { "volume" } else { "mesh" };
        let label = format!("stained-rt-direct-{kind}");
        keep(&label, &image);
        assert_stained_bays(&label, &image, &eye);

        // Offline ray reference (`ray_reference.wgsl`) must also transmit
        // tinted directional sunlight through the red stained glass.
        if let Some(reference) = harness.parts_reference(
            &eye,
            8,
            &[ReferencePart::Emission, ReferencePart::LightRows],
        ) {
            let (rx, ry) = project_pixel(&eye, [-3.0, 0.0, -0.9]);
            let (sx, sy) = project_pixel(&eye, [-2.1, 0.0, -0.9]);
            let red_lin = reference[(ry * WIDTH + rx) as usize];
            let sun_lin = reference[(sy * WIDTH + sx) as usize];
            println!("{label} offline reference: red={red_lin:?}, sunlit={sun_lin:?}");
            assert!(
                red_lin[0] > red_lin[1] * 4.0 && red_lin[0] > sun_lin[0] * 0.5,
                "{label}: offline ray reference must transmit red sunlight: red={red_lin:?} vs sunlit={sun_lin:?}"
            );
        }
    }

    // 4. Ray-traced GI (`GlobalIllumination::RayTraced`): sunlight through a
    //    red stained-glass window bounces red indirect light onto an unlit side
    //    wall that receives zero direct sun.
    let room_view = camera([1.5, 2.0, 0.0], -90.0, 0.0); // looks straight at the unlit -X wall
    let render_gi_room = |window: Option<(&str, bool)>| {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    antialiasing: Antialiasing::Temporal,
                    global_illumination: GlobalIllumination::RayTraced,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        harness.renderer.set_ray_gi_without_denoiser(true);
        build_stained_room(&mut harness, window, [0.95, 0.05, 0.05]);
        for _ in 0..48 {
            harness.render(&room_view);
        }
        harness.render(&room_view).1
    };
    let gi_sealed = render_gi_room(None);
    let gi_mesh = render_gi_room(Some(("material/red-win", false)));
    let gi_vol = render_gi_room(Some(("material/red-win", true)));
    keep("stained-rt-gi-mesh", &gi_mesh);
    keep("stained-rt-gi-volume", &gi_vol);

    let wall_mean = |img: &[u8]| mean(img, WIDTH / 4..WIDTH * 3 / 4, HEIGHT / 4..HEIGHT * 3 / 4);
    let (m_sealed, m_mesh, m_vol) = (
        wall_mean(&gi_sealed),
        wall_mean(&gi_mesh),
        wall_mean(&gi_vol),
    );
    println!("RT GI unlit wall: sealed={m_sealed:?}, red_mesh={m_mesh:?}, red_vol={m_vol:?}");
    assert!(
        m_sealed[0] < 10.0 && m_sealed[1] < 10.0 && m_sealed[2] < 10.0,
        "sealed room unlit wall must be dark: {m_sealed:?}"
    );
    for (name, rgb) in [("mesh", m_mesh), ("volume", m_vol)] {
        assert!(
            rgb[0] > 35.0 && rgb[0] > rgb[1] + 20.0 && rgb[0] > rgb[2] + 20.0,
            "RT GI ({name}) must bounce red sunlight onto the unlit wall: {rgb:?}"
        );
    }
}

/// Baked indirect light probes (`probes.rs`) transmit tinted sunlight through
/// both mesh and voxel-volume stained glass and bounce it onto shadowed
/// interior walls.
#[test]
fn baked_probes_bounce_tinted_sunlight_through_stained_glass() {
    let room_view = camera([1.5, 2.0, 0.0], -90.0, 0.0); // looks straight at the unlit -X wall
    let render_probe_room = |window: Option<(&str, bool)>| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        build_stained_room(&mut harness, window, [0.95, 0.05, 0.05]);
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetIndirectLight {
                indirect_light: Some(IndirectLightDescriptor {
                    center: [0.0, 2.0, 0.0],
                    extent: [3.5, 1.5, 3.5],
                    spacing: 1.0,
                    bounces: 2,
                    ambient: IndirectAmbient::Sky,
                    origin: [0; 3],
                }),
            },
        )]);
        harness
            .renderer
            .bake_indirect_light_now()
            .expect("probe volume bakes");
        harness.render(&room_view).1
    };

    let sealed = render_probe_room(None);
    let mesh = render_probe_room(Some(("material/red-win", false)));
    let vol = render_probe_room(Some(("material/red-win", true)));
    keep("stained-probes-mesh", &mesh);
    keep("stained-probes-volume", &vol);

    let wall_mean = |img: &[u8]| mean(img, WIDTH / 4..WIDTH * 3 / 4, HEIGHT / 4..HEIGHT * 3 / 4);
    let (m_sealed, m_mesh, m_vol) = (wall_mean(&sealed), wall_mean(&mesh), wall_mean(&vol));
    println!(
        "Baked probes unlit wall: sealed={m_sealed:?}, red_mesh={m_mesh:?}, red_vol={m_vol:?}"
    );
    assert!(
        m_sealed[0] < 10.0 && m_sealed[1] < 10.0 && m_sealed[2] < 10.0,
        "sealed room unlit wall must be dark: {m_sealed:?}"
    );
    for (name, rgb) in [("mesh", m_mesh), ("volume", m_vol)] {
        assert!(
            rgb[0] > 35.0 && rgb[0] > rgb[1] + 20.0 && rgb[0] > rgb[2] + 20.0,
            "baked probes ({name}) must bounce red sunlight onto the unlit wall: {rgb:?}"
        );
    }
}

/// Hardware GPU cost check at 1920x1080 comparing plain vs refraction vs
/// tinted sun shadows (cascades, ray-traced shadows, ray-traced direct light).
/// Run explicitly on a real GPU with `-- --ignored --nocapture`.
#[test]
#[ignore = "hardware GPU cost measurement; run explicitly with WGPU_ADAPTER_NAME"]
fn glass_gpu_pass_timings_on_hardware() {
    let (_turn, gpu) = ray_gpu();
    require_hardware_adapter(&gpu, "glass_gpu_pass_timings_on_hardware");
    const W: u32 = 1920;
    const H: u32 = 1080;
    let eye = camera([0.5, 5.4, 4.6], 0.0, -43.0);

    let measure =
        |label: &str, settings: RendererSettingsDescriptor, refraction: f32, tinted: bool| {
            let mut harness = Harness::on(
                gpu.clone(),
                RendererOptions {
                    default_world_lights: false,
                    settings,
                    ..RendererOptions::default()
                },
            );
            harness.target = OffscreenTarget::new(&gpu, W, H, harness.renderer.samples());
            build_stained_bays(&mut harness, false);
            // Optionally disable tint / enable refraction on the bay glass materials.
            let mut overrides = Vec::new();
            for (id, color, tint) in [
                (
                    "material/red-glass",
                    [0.92, 0.12, 0.12, 0.25],
                    [0.92, 0.08, 0.08],
                ),
                (
                    "material/stack-red",
                    [0.95, 0.20, 0.20, 0.22],
                    [0.95, 0.20, 0.20],
                ),
                (
                    "material/stack-blue",
                    [0.20, 0.20, 0.95, 0.22],
                    [0.20, 0.20, 0.95],
                ),
            ] {
                let mut mat = material(id, color, None);
                mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
                mat.roughness = 0.08;
                mat.refraction = refraction;
                mat.shadow_transmission = if tinted { tint } else { [0.0; 3] };
                overrides.push(RenderDiff::DefineMaterial { material: mat });
            }
            let mut tex_mat = material(
                "material/tex-glass",
                [1.0, 1.0, 1.0, 0.35],
                Some("texture/stained-window"),
            );
            tex_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
            tex_mat.roughness = 0.08;
            tex_mat.refraction = refraction;
            tex_mat.shadow_transmission = if tinted { [1.0; 3] } else { [0.0; 3] };
            overrides.push(RenderDiff::DefineMaterial { material: tex_mat });
            harness.apply(overrides);

            for _ in 0..80 {
                harness.render(&eye);
            }
            let readout = harness.renderer.gpu_readout();
            println!("=== {label} (timestamps={}) ===", readout.timestamps);
            for p in &readout.passes {
                if p.timed_frames > 0 {
                    println!(
                        "  {:24} median={:.4} ms  max={:.4} ms  frames={}",
                        p.pass, p.median_gpu_ms, p.longest_gpu_ms, p.timed_frames
                    );
                }
            }
        };

    let base = RendererSettingsDescriptor {
        shadows: true,
        antialiasing: Antialiasing::Off,
        ..RendererSettingsDescriptor::DEFAULT
    };
    measure("1. plain cascades (no refract, no tint)", base, 0.0, false);
    measure("2. cascades + refraction only", base, 0.6, false);
    measure("3. cascades + tinted shadows", base, 0.0, true);
    measure("4. cascades + refraction + tinted", base, 0.6, true);
    measure(
        "5. RT sun shadows (no tint)",
        RendererSettingsDescriptor {
            ray_traced_shadows: true,
            ..base
        },
        0.0,
        false,
    );
    measure(
        "6. RT sun shadows + tinted",
        RendererSettingsDescriptor {
            ray_traced_shadows: true,
            ..base
        },
        0.0,
        true,
    );
    measure(
        "7. RT direct light (no tint)",
        RendererSettingsDescriptor {
            ray_traced_direct_light: true,
            ..base
        },
        0.0,
        false,
    );
    measure(
        "8. RT direct light + tinted",
        RendererSettingsDescriptor {
            ray_traced_direct_light: true,
            ..base
        },
        0.0,
        true,
    );
}

/// Ray-traced direct light preserves an independent glass transmission per
/// selected directional light slot — both among the exact slots (`0..4`) and
/// in the reservoir-sampled slot (`4`) — so an unobstructed sun stays white
/// when another sun passes through stained glass, and reversing their
/// brightness never erases the glass tint.
#[test]
fn ray_traced_direct_light_preserves_per_light_sun_tint() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() || gpu.ray_refusal().is_some() {
        return;
    }

    let eye = camera([0.0, 5.0, 5.0], 0.0, -45.0);
    let spot = [0.0, 0.0, 0.0];
    let (px, py) = project_pixel(&eye, spot);
    // Average a 16x16 patch on the matte floor around (0, 0, 0) so the Monte
    // Carlo offline reference (which samples one light row per path) has
    // negligible variance while every pixel still lies inside the red wall's
    // shadow for Sun A and clear for Sun B.
    let patch_mean = |picture: &[[f32; 3]]| -> [f32; 3] {
        let mut sum = [0.0f64; 3];
        let mut count = 0u32;
        for y in (py - 8)..(py + 8) {
            for x in (px - 8)..(px + 8) {
                let p = picture[(y * WIDTH + x) as usize];
                for c in 0..3 {
                    sum[c] += f64::from(p[c]);
                }
                count += 1;
            }
        }
        sum.map(|s| (s / f64::from(count)) as f32)
    };

    let run = |lights: Vec<RenderDiff>| -> ([f32; 3], [f32; 3]) {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ray_traced_direct_light: true,
                    antialiasing: Antialiasing::Off,
                    specular_antialiasing: false,
                    screen_reflections: ScreenReflectionsQuality::Off,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        harness.target = OffscreenTarget::new(&gpu, WIDTH, HEIGHT, harness.renderer.samples());

        let mut floor_mat = material("material/floor", [0.85, 0.85, 0.85, 1.0], None);
        floor_mat.roughness = 1.0;

        let mut red_mat = material("material/red-glass", [0.95, 0.05, 0.05, 0.25], None);
        red_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
        red_mat.roughness = 0.08;
        red_mat.shadow_transmission = [0.95, 0.05, 0.05];

        // Red glass wall standing at x in [-2.5, -1.5], y in [0, 4], z in [-3, 3]:
        // - Sun A shining in direction (+1, -1, 0) from (-X, +Y) passes through
        //   the red glass to hit (0, 0, 0) at (x = -2, y = 2).
        // - Sun B shining in direction (-1, -1, 0) from (+X, +Y) reaches
        //   (0, 0, 0) completely unobstructed.
        let mut ops = vec![
            RenderDiff::DefineMaterial {
                material: floor_mat,
            },
            RenderDiff::DefineMaterial { material: red_mat },
            static_mesh(
                "mesh/floor",
                box_mesh([-12.0, -0.2, -12.0], [12.0, 0.0, 12.0], |_| 0),
                "material/floor",
            ),
            instance(1, None, "mesh/floor", Transform::IDENTITY),
            static_mesh(
                "mesh/red-wall",
                box_mesh([-2.5, 0.0, -3.0], [-1.5, 4.0, 3.0], |_| 0),
                "material/red-glass",
            ),
            instance(2, None, "mesh/red-wall", Transform::IDENTITY),
        ];
        ops.extend(lights);
        harness.apply(ops);

        // Frame 1 builds BLAS/TLAS; frame 2 traces direct light.
        harness.render(&eye);
        let live = patch_mean(&harness.world_light(&eye));
        let reference = patch_mean(
            &harness
                .parts_reference(
                    &eye,
                    8,
                    &[ReferencePart::Emission, ReferencePart::LightRows],
                )
                .expect("ray reference renders"),
        );
        (live, reference)
    };

    let sun = |handle: u64, direction: [f32; 3], intensity: f32| RenderDiff::CreateLight {
        handle: RenderHandle::new(handle),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity,
            enabled: true,
            direction,
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    };

    // Case 1: Brighter sun through red glass + dimmer clear sun from opposite side.
    // Both land in exact slots: the unobstructed sun must keep its green/blue!
    let (live_a, ref_a) = run(vec![
        sun(90, [1.0, -1.0, 0.0], 3.0),
        sun(91, [-1.0, -1.0, 0.0], 1.5),
    ]);
    println!("RT direct 2-suns (bright red + dim clear): live={live_a:?}, ref={ref_a:?}");
    for c in 0..3 {
        assert!(
            (live_a[c] - ref_a[c]).abs() < 0.03,
            "bright red + dim clear mismatch on channel {c}: live={live_a:?}, ref={ref_a:?}"
        );
    }
    assert!(
        live_a[1] > 0.20 && live_a[0] > live_a[1] * 2.0,
        "dim clear sun must stay untinted while bright sun tints red: {live_a:?}"
    );

    // Case 2: Reversed brightness — brighter clear sun + dimmer sun through red glass.
    // The brighter clear sun must NOT erase the dimmer sun's red tint!
    let (live_b, ref_b) = run(vec![
        sun(90, [1.0, -1.0, 0.0], 1.5),
        sun(91, [-1.0, -1.0, 0.0], 3.0),
    ]);
    println!("RT direct 2-suns (bright clear + dim red): live={live_b:?}, ref={ref_b:?}");
    for c in 0..3 {
        assert!(
            (live_b[c] - ref_b[c]).abs() < 0.03,
            "bright clear + dim red mismatch on channel {c}: live={live_b:?}, ref={ref_b:?}"
        );
    }
    assert!(
        live_b[0] - live_b[1] > 0.18,
        "bright clear sun must not erase dimmer sun's red tint: {live_b:?}"
    );

    // Case 3: Four brighter shadow-casting point lamps occupy all four exact
    // slots (0..4), forcing the dimmer red-tinted directional sun into the
    // reservoir-sampled `drawn` slot (slot 4). Because only 5 lights exist in
    // total, slot 4 deterministically picks the sun with share = 1.0!
    let mut five_lights = Vec::new();
    for (i, pos) in [
        [0.4, 1.5, 0.4],
        [-0.4, 1.5, 0.4],
        [0.4, 1.5, -0.4],
        [-0.4, 1.5, -0.4],
    ]
    .into_iter()
    .enumerate()
    {
        five_lights.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(100 + i as u64),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0; 3],
                intensity: 12.0,
                enabled: true,
                position: pos,
                range: Some(15.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        });
    }
    five_lights.push(sun(110, [1.0, -1.0, 0.0], 1.5));
    let (live_c, ref_c) = run(five_lights);
    println!("RT direct 4-lamps + sampled red sun (slot 4): live={live_c:?}, ref={ref_c:?}");
    for c in 0..3 {
        assert!(
            (live_c[c] - ref_c[c]).abs() < 0.05,
            "sampled slot 4 red sun mismatch on channel {c}: live={live_c:?}, ref={ref_c:?}"
        );
    }
    assert!(
        live_c[0] - live_c[1] > 0.18,
        "reservoir-sampled slot 4 directional sun must keep its red tint: {live_c:?}"
    );
}
