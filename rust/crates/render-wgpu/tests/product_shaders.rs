//! Product shaders (#9099): a material naming a WGSL module that shades its
//! surface in place of the standard shade stage, beside standard materials,
//! in the opaque, blend and shadow passes; their standard-feature variants;
//! redefinition; a shader that does not compose; its own textures and the
//! presentation time (#9126); keywords and a caster stage (#9127); a
//! displace stage that moves the vertices and their shadow (#9541), and a
//! displaced normal that lights them smoothly (#9905), and a displacement
//! bound that grows what culls them (#9906); their variants made on the
//! workers, what draws with one waiting for it (#10913).

mod support;

use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

/// Shades with its first parameter, through the standard finish; with a
/// normal map, with its second.
const FLAT: &str = "#import rusty::types::Surface
#import rusty::material::material
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
#ifdef NORMAL_MAP
    let colour = material.parameters[1];
#else
    let colour = material.parameters[0];
#endif
    return finish(vec4<f32>(colour.rgb, colour.a * surface.base.a), surface.world_position);
}
";

fn shader(id: &str, source: &str) -> RenderDiff {
    RenderDiff::DefineShader {
        shader: ShaderDescriptor {
            id: id.to_owned(),
            path: format!("shaders/{}.wgsl", id.trim_start_matches("shader/")),
            source: source.to_owned(),
            keywords: Vec::new(),
        },
    }
}

fn shaded(
    id: &str,
    color: [f32; 4],
    first: [f32; 4],
    second: [f32; 4],
) -> RenderMaterialDescriptor {
    let mut descriptor = material(id, color, None);
    descriptor.shader = Some(MaterialShaderDescriptor {
        shader: "shader/flat".to_owned(),
        parameters: [
            first, second, [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4],
        ],
        textures: [None, None],
        displacement_bound: 0.0,
        skinned: false,
    });
    descriptor
}

/// A floor, a standard box on the left and a product-shaded box on the
/// right, under a sun that casts.
fn scene(harness: &mut Harness, right: RenderMaterialDescriptor) {
    let right_id = right.id.clone();
    harness.apply(vec![
        shader("shader/flat", FLAT),
        RenderDiff::DefineMaterial {
            material: material("material/plain", [0.8, 0.8, 0.8, 1.0], None),
        },
        RenderDiff::DefineMaterial { material: right },
        static_mesh(
            "mesh/floor",
            box_mesh([-6.0, -1.0, -8.0], [6.0, 0.0, 2.0], |_| 0),
            "material/plain",
        ),
        static_mesh(
            "mesh/left",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/plain",
        ),
        static_mesh(
            "mesh/right",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            &right_id,
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
        instance(
            2,
            None,
            "mesh/left",
            transform([-1.2, 0.0, -3.0], 0.0, [1.0; 3]),
        ),
        instance(
            3,
            None,
            "mesh/right",
            transform([1.2, 0.0, -3.0], 0.0, [1.0; 3]),
        ),
        // Directional shadows cast from the light's node, behind the boxes.
        group(9, None, transform([0.0, 2.0, -6.0], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: Some(RenderHandle::new(9)),
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 2.0,
                enabled: true,
                direction: [0.0, -0.7, 1.0],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ]);
}

const VIEW: ([f64; 3], f64, f64) = ([0.0, 1.5, 1.5], 0.0, -20.0);

#[test]
fn a_product_shader_shades_its_material_beside_standard_ones_and_casts_as_they_do() {
    let render = |right: RenderMaterialDescriptor| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        scene(&mut harness, right);
        harness.render(&camera(VIEW.0, VIEW.1, VIEW.2)).1
    };
    let standard = render(material("material/right", [0.8, 0.8, 0.8, 1.0], None));
    let product = render(shaded(
        "material/right",
        [0.8, 0.8, 0.8, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0; 4],
    ));
    let (left, right) = (
        (WIDTH / 4 + 25, HEIGHT / 2),
        (WIDTH * 3 / 4 - 25, HEIGHT / 2),
    );
    // The standard box and the floor are untouched; the product box is its
    // parameter colour, unlit.
    assert_eq!(
        pixel(&product, WIDTH, left.0, left.1),
        pixel(&standard, WIDTH, left.0, left.1)
    );
    assert_eq!(pixel(&product, WIDTH, right.0, right.1), [0, 255, 0, 255]);
    assert_ne!(pixel(&standard, WIDTH, right.0, right.1), [0, 255, 0, 255]);
    // It casts through the standard caster: its shadow on the floor in
    // front of it is the standard box's.
    let (shadow, open) = ((right.0, HEIGHT * 3 / 5), (right.0, HEIGHT - 10));
    assert_eq!(
        pixel(&product, WIDTH, shadow.0, shadow.1),
        pixel(&standard, WIDTH, shadow.0, shadow.1)
    );
    assert!(
        pixel(&product, WIDTH, shadow.0, shadow.1)[0] + 60
            < pixel(&product, WIDTH, open.0, open.1)[0]
    );
    assert_screenshot("product-shader", &product);
}

#[test]
fn a_product_shader_blends_compiles_per_standard_feature_and_follows_redefinition() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    // Blended: half the parameter's alpha over the floor.
    let mut glass = shaded(
        "material/right",
        [1.0, 1.0, 1.0, 0.5],
        [1.0, 0.0, 0.0, 1.0],
        [0.0; 4],
    );
    glass.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    scene(&mut harness, glass);
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    let blended = pixel(&harness.render(&view).1, WIDTH, right.0, right.1);
    assert!(blended[0] > 150 && blended[0] < 255, "{blended:?}");

    // A normal map makes the same shader compile its NORMAL_MAP branch.
    let mut data = harness.resources.texture(
        "texture/flat-normal",
        1,
        1,
        &[128, 128, 255, 255],
        TextureWrap::Repeat,
    );
    if let Some(payload) = data.payload.as_mut() {
        payload.color_space = TextureColorSpace::Linear;
    }
    let mut mapped = shaded(
        "material/right",
        [1.0; 4],
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
    );
    mapped.normal_map = Some(MaterialNormalMapDescriptor {
        texture: data.id.clone(),
        scale: 1.0,
    });
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: data },
        RenderDiff::DefineMaterial { material: mapped },
    ]);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [0, 0, 255, 255]
    );

    // Redefining the shader (a content reload) recompiles what it shades.
    harness.apply(vec![shader(
        "shader/flat",
        &FLAT.replace("colour.rgb", "vec3<f32>(1.0, 1.0, 0.0)"),
    )]);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [255, 255, 0, 255]
    );
}

#[test]
fn a_product_shader_that_does_not_compose_is_reported_by_line_and_shades_as_standard() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let broken = FLAT.replace("material.parameters[0]", "missing_value");
    harness.apply(vec![
        shader("shader/flat", &broken),
        RenderDiff::DefineMaterial {
            material: shaded(
                "material/right",
                [0.8, 0.8, 0.8, 1.0],
                [0.0, 1.0, 0.0, 1.0],
                [0.0; 4],
            ),
        },
        static_mesh(
            "mesh/right",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/right",
        ),
        instance(
            3,
            None,
            "mesh/right",
            transform([1.2, 0.0, -3.0], 0.0, [1.0; 3]),
        ),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: std::f32::consts::PI,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    let drawn = pixel(
        &harness.render(&camera(VIEW.0, VIEW.1, VIEW.2)).1,
        WIDTH,
        right.0,
        right.1,
    );
    assert_eq!(
        drawn[0], drawn[1],
        "grey, not the parameter's green: {drawn:?}"
    );
    // What draws no output finds the error as it draws.
    let issues = harness.renderer.take_late_issues();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].op, "defineMaterial");
    assert!(
        issues[0].detail.contains("shaders/flat.wgsl"),
        "{}",
        issues[0].detail
    );
    assert!(issues[0].detail.contains(":9:"), "{}", issues[0].detail);
}

/// Its own two textures, alternating every half second of presentation time.
const BLINK: &str = "#import rusty::types::Surface
#import rusty::material::{product_map_a, product_sampler_a, product_map_b, product_sampler_b}
#import rusty::view::frame
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    let a = textureSample(product_map_a, product_sampler_a, surface.uv);
    let b = textureSample(product_map_b, product_sampler_b, surface.uv);
    let colour = select(a, b, fract(frame.time.x) >= 0.5);
    return finish(vec4<f32>(colour.rgb, 1.0), surface.world_position);
}
";

#[test]
fn a_product_shader_samples_its_own_textures_and_animates_with_presentation_time() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let red =
        harness
            .resources
            .texture("texture/red", 1, 1, &[255, 0, 0, 255], TextureWrap::Repeat);
    let blue =
        harness
            .resources
            .texture("texture/blue", 1, 1, &[0, 0, 255, 255], TextureWrap::Repeat);
    let mut blink = material("material/right", [1.0; 4], None);
    blink.shader = Some(MaterialShaderDescriptor {
        shader: "shader/blink".to_owned(),
        parameters: Default::default(),
        textures: [Some(red.id.clone()), Some(blue.id.clone())],
        displacement_bound: 0.0,
        skinned: false,
    });
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: red },
        RenderDiff::DefineTexture { texture: blue },
        shader("shader/blink", BLINK),
    ]);
    scene(&mut harness, blink);
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    // No material update between frames: only the Engine's time moves.
    harness.renderer.set_animation_time(10.25);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [255, 0, 0, 255]
    );
    harness.renderer.set_animation_time(10.75);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [0, 0, 255, 255]
    );
    harness.renderer.set_animation_time(11.25);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [255, 0, 0, 255]
    );
    // Each texture keeps its slot: with only B, A samples white.
    let mut only_b = material("material/right", [1.0; 4], None);
    only_b.shader = Some(MaterialShaderDescriptor {
        shader: "shader/blink".to_owned(),
        parameters: Default::default(),
        textures: [None, Some("texture/blue".to_owned())],
        displacement_bound: 0.0,
        skinned: false,
    });
    harness.apply(vec![RenderDiff::DefineMaterial { material: only_b }]);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [255, 255, 255, 255]
    );
    harness.renderer.set_animation_time(11.75);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [0, 0, 255, 255]
    );
}

/// With DISSOLVE, the left part of each face (uv.x below the first
/// parameter) is cut away, in its image and its shadow alike.
const DISSOLVE: &str = "#import rusty::types::{Surface, Caster}
#import rusty::material::material
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
#ifdef DISSOLVE
    if surface.uv.x < material.parameters[0].x {
        discard;
    }
#endif
    return standard_shade(surface);
}

fn cast_shadow(caster: Caster) {
#ifdef DISSOLVE
    if caster.uv.x < material.parameters[0].x {
        discard;
    }
#endif
}
";

#[test]
fn a_keyword_variant_dissolves_a_material_and_its_caster_stage_cuts_the_shadow_alike() {
    let render = |keywords: &[&str]| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        let mut dissolving = material("material/right", [0.8, 0.8, 0.8, 1.0], None);
        dissolving.shader = Some(MaterialShaderDescriptor {
            shader: "shader/dissolve".to_owned(),
            parameters: [
                [0.6, 0.0, 0.0, 0.0],
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
            ],
            textures: [None, None],
            displacement_bound: 0.0,
            skinned: false,
        });
        harness.apply(vec![RenderDiff::DefineShader {
            shader: ShaderDescriptor {
                id: "shader/dissolve".to_owned(),
                path: "shaders/dissolve.wgsl".to_owned(),
                source: DISSOLVE.to_owned(),
                keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
            },
        }]);
        scene(&mut harness, dissolving);
        harness.render(&camera(VIEW.0, VIEW.1, VIEW.2)).1
    };
    let (whole, dissolved) = (render(&[]), render(&["DISSOLVE"]));
    let (whole_shadow, dissolved_shadow) = (shadowed(&whole), shadowed(&dissolved));
    assert!(whole_shadow > 500, "the whole box casts {whole_shadow}");
    assert!(
        dissolved_shadow * 10 < whole_shadow * 7,
        "the dissolved box casts {dissolved_shadow} of {whole_shadow}"
    );
    // The image is cut too: background shows where the box was.
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    assert_ne!(
        pixel(&whole, WIDTH, right.0 - 12, right.1),
        pixel(&dissolved, WIDTH, right.0 - 12, right.1)
    );
    assert_screenshot("product-shader-dissolve", &dissolved);
}

/// A material defined again with other values for its shader alone keeps the
/// parts that draw it, and what their caster stage cuts follows.
#[test]
fn a_shadow_follows_the_values_its_caster_stage_reads() {
    let dissolving = |share: f32| {
        let mut material = shaded("material/right", [0.8, 0.8, 0.8, 1.0], [share; 4], [0.0; 4]);
        let shader = material.shader.as_mut().expect("it has one");
        shader.shader = "shader/dissolve".to_owned();
        material
    };
    let begun = |share: f32| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        harness.apply(vec![RenderDiff::DefineShader {
            shader: ShaderDescriptor {
                id: "shader/dissolve".to_owned(),
                path: "shaders/dissolve.wgsl".to_owned(),
                source: DISSOLVE.to_owned(),
                keywords: vec!["DISSOLVE".to_owned()],
            },
        }]);
        scene(&mut harness, dissolving(share));
        harness
    };
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let wanted = begun(0.6).render(&view).1;
    let mut harness = begun(0.0);
    let whole = harness.render(&view).1;
    harness.apply(vec![RenderDiff::DefineMaterial {
        material: dissolving(0.6),
    }]);
    let cut = harness.render(&view).1;
    assert!(shadowed(&wanted) * 10 < shadowed(&whole) * 7);
    assert_eq!(shadowed(&cut), shadowed(&wanted));
    assert!(cut == wanted, "it draws as one defined so from the start");
}

/// A matte inspection shades with the values a material's shader was given
/// last, not with its first.
#[test]
fn a_matte_inspection_shows_what_a_shader_was_given_last() {
    const BODY: u64 = 1;
    let tinted = |colour: [f32; 4]| RenderDiff::DefineMaterial {
        material: shaded("material/skin", [0.8, 0.8, 0.8, 1.0], colour, colour),
    };
    let (red, green) = ([0.8, 0.0, 0.0, 1.0], [0.0, 0.8, 0.0, 1.0]);
    let matte = |colours: &[[f32; 4]]| {
        let mut harness = Harness::new(RendererOptions::default());
        let body = admit(&mut harness, "csharp-joint-attachments/content/body.glb");
        let mut create = animated(BODY, None, &body, Transform::IDENTITY);
        let RenderDiff::CreateAnimatedMeshInstance { instance, .. } = &mut create else {
            panic!("an instance is created");
        };
        instance.material_overrides = (body.embedded_material_slots.iter())
            .map(|slot| MeshMaterialSlot {
                slot: slot.slot,
                material: "material/skin".to_owned(),
            })
            .collect();
        let view = camera([4.0, 3.0, 6.0], -33.690_067, -11.750_674);
        harness.apply(vec![
            shader("shader/flat", FLAT),
            tinted(colours[0]),
            RenderDiff::DefineAnimatedMesh { asset: body },
            create,
        ]);
        harness.render(&view);
        for colour in &colours[1..] {
            harness.apply(vec![tinted(*colour)]);
            harness.render(&view);
        }
        harness.apply(vec![RenderDiff::SetAnimatedMeshInspection {
            handle: RenderHandle::new(BODY),
            inspection: AnimatedMeshInspection {
                matte: true,
                ..Default::default()
            },
        }]);
        harness.render(&view).1
    };
    let wanted = matte(&[green]);
    assert_ne!(differing_pixels(&wanted, &matte(&[red])), 0);
    assert_eq!(differing_pixels(&wanted, &matte(&[red, green])), 0);
}

/// Dark floor pixels in the right box's shadow, in front of it.
fn shadowed(rgba: &[u8]) -> usize {
    (HEIGHT / 2 + 10..HEIGHT * 3 / 4)
        .flat_map(|y| (WIDTH / 2 + 10..WIDTH - 10).map(move |x| (x, y)))
        .filter(|(x, y)| pixel(rgba, WIDTH, *x, *y)[0] < 60)
        .count()
}

/// Only its shadow dissolves, with presentation time: the left part of each
/// face (uv.x below the second's fraction) casts none.
const FADING_SHADOW: &str = "#import rusty::types::{Surface, Caster}
#import rusty::view::frame
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface);
}

fn cast_shadow(caster: Caster) {
    if caster.uv.x < fract(frame.time.x) {
        discard;
    }
}
";

#[test]
fn a_caster_stage_reads_presentation_time_and_the_shadow_follows_it() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut fading = material("material/right", [0.8, 0.8, 0.8, 1.0], None);
    fading.shader = Some(MaterialShaderDescriptor {
        shader: "shader/fading".to_owned(),
        parameters: Default::default(),
        textures: [None, None],
        displacement_bound: 0.0,
        skinned: false,
    });
    harness.apply(vec![shader("shader/fading", FADING_SHADOW)]);
    scene(&mut harness, fading);
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let mut at = |time: f64| {
        harness.renderer.set_animation_time(time);
        harness.render(&view).1
    };
    // Nothing else changes between frames: the maps redraw for time alone.
    let whole = at(10.0);
    let faded = at(10.6);
    let held = at(10.6);
    let again = at(11.0);
    assert!(
        shadowed(&whole) > 500,
        "the whole box casts {}",
        shadowed(&whole)
    );
    assert!(
        shadowed(&faded) * 10 < shadowed(&whole) * 7,
        "the faded box casts {} of {}",
        shadowed(&faded),
        shadowed(&whole)
    );
    assert!(held == faded, "a held time draws the same");
    assert!(again == whole, "the shadow follows time back");
}

/// Lifts the box by its first parameter, scaled by a wave of presentation
/// time, in the image and the shadow alike.
const RISING: &str = "#import rusty::types::{Surface, Vertex}
#import rusty::view::frame
#import rusty::material::material
#import rusty::shade::standard_shade

fn displace(vertex: Vertex) -> vec3<f32> {
    let lift = material.parameters[0].x * (0.5 + 0.5 * sin(frame.time.x));
    return vertex.world_position + vec3<f32>(0.0, lift, 0.0);
}

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface);
}
";

/// The first row from the top of the image with the right box's unlit
/// faces (black; the background above them is not): its front face when it
/// stands, its underside once it rises above the eye.
fn top_of_right_box(rgba: &[u8]) -> u32 {
    (0..HEIGHT)
        .find(|&y| (WIDTH / 2 + 10..WIDTH - 10).any(|x| pixel(rgba, WIDTH, x, y)[0] < 8))
        .expect("the right box in view")
}

#[test]
fn a_displace_stage_moves_the_vertices_with_time_and_the_shadow_follows() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut rising = material("material/right", [0.8, 0.8, 0.8, 1.0], None);
    rising.shader = Some(MaterialShaderDescriptor {
        shader: "shader/rising".to_owned(),
        parameters: [
            [0.6, 0.0, 0.0, 0.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
        ],
        textures: [None, None],
        displacement_bound: 0.0,
        skinned: false,
    });
    harness.apply(vec![shader("shader/rising", RISING)]);
    scene(&mut harness, rising);
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let mut at = |time: f64| {
        harness.renderer.set_animation_time(time);
        harness.render(&view).1
    };
    // sin is -1 at 3π/2 (no lift) and 1 at π/2 (the whole lift).
    let grounded = at(std::f64::consts::FRAC_PI_2 * 3.0);
    let lifted = at(std::f64::consts::FRAC_PI_2);
    let held = at(std::f64::consts::FRAC_PI_2);
    assert!(
        top_of_right_box(&lifted) + 6 < top_of_right_box(&grounded),
        "the box rises from row {} to {}",
        top_of_right_box(&grounded),
        top_of_right_box(&lifted)
    );
    assert_eq!(held, lifted, "a held time draws the same");
    // Nothing else changes between frames: the shadow maps redraw for the
    // time alone, and the lifted box throws a different shadow.
    assert!(
        shadowed(&grounded) > 500,
        "the box casts {}",
        shadowed(&grounded)
    );
    let grounded_shadow: Vec<(u32, u32)> = (0..WIDTH)
        .flat_map(|x| (0..HEIGHT).map(move |y| (x, y)))
        .filter(|&(x, y)| pixel(&grounded, WIDTH, x, y)[0] < 60)
        .collect();
    let lifted_shadow: Vec<(u32, u32)> = (0..WIDTH)
        .flat_map(|x| (0..HEIGHT).map(move |y| (x, y)))
        .filter(|&(x, y)| pixel(&lifted, WIDTH, x, y)[0] < 60)
        .collect();
    assert_ne!(
        grounded_shadow, lifted_shadow,
        "the shadow follows the lift"
    );
    // Frames draw at the presentation time a running host moves on to
    // between calls (#9912): the vertices and their shadow follow it while
    // the committed time stays.
    harness
        .renderer
        .set_animation_time(std::f64::consts::FRAC_PI_2 * 3.0);
    harness
        .renderer
        .set_presentation_time(std::f64::consts::FRAC_PI_2 * 5.0);
    let ahead = harness.render(&view).1;
    assert_eq!(top_of_right_box(&ahead), top_of_right_box(&lifted));
    assert!(
        shadowed(&ahead).abs_diff(shadowed(&lifted)) * 20 < shadowed(&lifted),
        "the shadow drawn ahead, {}, is the lifted one, {}",
        shadowed(&ahead),
        shadowed(&lifted)
    );
}

/// Rolls a grid into waves along x and z, and lights it with a normal by
/// keyword: `ANALYTIC` the wave's own slope from a displaced normal stage,
/// `DERIVATIVE` each triangle's plane from screen derivatives, neither the
/// mesh's undisplaced normal.
const ROLLING: &str = "#import rusty::types::{Surface, Vertex}
#import rusty::shade::standard_shade

const HEIGHT: f32 = 0.4;
const ALONG: vec2<f32> = vec2<f32>(1.5, 0.7);

fn displace(vertex: Vertex) -> vec3<f32> {
    let p = vertex.world_position;
    return p + vec3<f32>(0.0, HEIGHT * sin(dot(ALONG, p.xz)), 0.0);
}

#ifdef ANALYTIC
fn displace_normal(vertex: Vertex) -> vec3<f32> {
    let slope = HEIGHT * cos(dot(ALONG, vertex.world_position.xz)) * ALONG;
    return vec3<f32>(-slope.x, 1.0, -slope.y);
}
#endif

fn shade(surface: Surface) -> vec4<f32> {
    var lit = surface;
#ifdef DERIVATIVE
    let plane = cross(dpdx(surface.world_position), dpdy(surface.world_position));
    lit.normal = normalize(plane * sign(dot(plane, surface.normal)));
#endif
    return standard_shade(lit);
}
";

/// A flat grid of 1 m cells from `-half` to `half` over x and z, facing up.
fn grid(half: i32) -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let side = (2 * half + 1) as u32;
    for z in -half..=half {
        for x in -half..=half {
            positions.extend_from_slice(&[x as f32, 0.0, z as f32]);
            normals.extend_from_slice(&[0.0, 1.0, 0.0]);
            uvs.extend_from_slice(&[x as f32, z as f32]);
        }
    }
    for row in 0..side - 1 {
        for column in 0..side - 1 {
            let at = row * side + column;
            indices.extend_from_slice(&[at, at + side, at + 1, at + 1, at + side, at + side + 1]);
        }
    }
    let count = indices.len() as u32;
    payload(positions, normals, uvs, indices, &[(0, count)])
}

/// The grey level of each pixel in the middle of the image, which the
/// rolled grid covers.
fn grey_rows(rgba: &[u8]) -> Vec<Vec<i32>> {
    (HEIGHT / 4..HEIGHT * 3 / 4)
        .map(|y| {
            (WIDTH / 4..WIDTH * 3 / 4)
                .map(|x| {
                    let [r, g, b, _] = pixel(rgba, WIDTH, x, y);
                    (r as i32 + g as i32 + b as i32) / 3
                })
                .collect()
        })
        .collect()
}

/// Steps between neighbouring pixels along a row larger than a smooth
/// gradient makes: a faceted surface's shading jumps at its triangles' edges.
fn facet_edges(rows: &[Vec<i32>]) -> usize {
    rows.iter()
        .flat_map(|row| row.windows(2))
        .filter(|pair| (pair[0] - pair[1]).abs() > 6)
        .count()
}

fn grey_range(rows: &[Vec<i32>]) -> i32 {
    let all = || rows.iter().flatten();
    all().max().unwrap() - all().min().unwrap()
}

#[test]
fn a_displaced_normal_lights_a_rolled_grid_smoothly() {
    let render = |keywords: &[&str]| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        });
        let mut rolled = material("material/rolled", [0.8, 0.8, 0.8, 1.0], None);
        rolled.shader = Some(MaterialShaderDescriptor {
            shader: "shader/rolling".to_owned(),
            parameters: Default::default(),
            textures: [None, None],
            displacement_bound: 0.0,
            skinned: false,
        });
        harness.apply(vec![
            RenderDiff::DefineShader {
                shader: ShaderDescriptor {
                    id: "shader/rolling".to_owned(),
                    path: "shaders/rolling.wgsl".to_owned(),
                    source: ROLLING.to_owned(),
                    keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
                },
            },
            RenderDiff::DefineMaterial { material: rolled },
            static_mesh("mesh/grid", grid(8), "material/rolled"),
            instance(
                1,
                None,
                "mesh/grid",
                transform([0.0, 0.0, -5.0], 0.0, [1.0; 3]),
            ),
            RenderDiff::CreateLight {
                handle: RenderHandle::new(2),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0; 3],
                    intensity: 2.0,
                    enabled: true,
                    direction: [0.8, -0.5, -0.3],
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            },
        ]);
        let image = harness.render(&camera([0.0, 3.0, 0.0], 0.0, -35.0)).1;
        grey_rows(&image)
    };
    let mesh = render(&[]);
    let derivative = render(&["DERIVATIVE"]);
    let analytic = render(&["ANALYTIC"]);
    let difference = |a: &[Vec<i32>], b: &[Vec<i32>]| {
        let pixels = a.iter().flatten().zip(b.iter().flatten());
        pixels.map(|(a, b)| (a - b).abs()).sum::<i32>() / a.iter().flatten().count() as i32
    };
    // The derivative normal jumps at every triangle's edge; the displaced
    // normal varies smoothly across them.
    assert!(
        facet_edges(&derivative) > 200,
        "the derivative normal shows {} facet edges",
        facet_edges(&derivative)
    );
    assert!(
        facet_edges(&analytic) * 20 < facet_edges(&derivative),
        "the displaced normal shows {} facet edges against {}",
        facet_edges(&analytic),
        facet_edges(&derivative)
    );
    // It lights the waves as their slope does; the mesh's normal leaves
    // the rolled grid evenly lit.
    assert!(
        grey_range(&mesh) < 10,
        "the mesh normal lights the grid evenly: {}",
        grey_range(&mesh)
    );
    assert!(
        grey_range(&analytic) > 60,
        "the displaced normal lights the slopes: {}",
        grey_range(&analytic)
    );
    assert!(
        difference(&analytic, &derivative) * 2 < difference(&mesh, &derivative),
        "the displaced normal follows the slope: {} from the derivative's, the mesh's {}",
        difference(&analytic, &derivative),
        difference(&mesh, &derivative)
    );
}

/// Moves the box by its first parameter: from where its mesh stands, out of
/// view, to above the floor in view.
const CARRIED: &str = "#import rusty::types::{Surface, Vertex}
#import rusty::material::material
#import rusty::shade::standard_shade

fn displace(vertex: Vertex) -> vec3<f32> {
    return vertex.world_position + material.parameters[0].xyz;
}

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface);
}
";

/// Pixels of the carried box (red, lit or not).
fn red(rgba: &[u8]) -> usize {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .filter(|[r, g, b, _]| {
            *r > 40 && u16::from(*g) * 3 < u16::from(*r) && u16::from(*b) * 3 < u16::from(*r)
        })
        .count()
}

/// Floor pixels in shadow (dark grey; the box's lit faces are red).
fn floor_shadow(rgba: &[u8]) -> usize {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .filter(|[r, g, b, _]| *r < 60 && r.abs_diff(*g) < 8 && r.abs_diff(*b) < 8)
        .count()
}

#[test]
fn a_displacement_bound_keeps_a_carried_part_drawn_and_shadowed() {
    // The box's mesh stands 30 m to the right; its displace stage carries it
    // back onto the floor, left of the middle of the view.
    const CARRY: [f32; 4] = [-31.5, 0.0, 0.0, 0.0];
    let carried = |bound: f32| {
        let mut descriptor = material("material/carried", [1.0, 0.0, 0.0, 1.0], None);
        descriptor.shader = Some(MaterialShaderDescriptor {
            shader: "shader/carried".to_owned(),
            parameters: [
                CARRY, [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4],
            ],
            textures: [None, None],
            displacement_bound: bound,
            skinned: false,
        });
        RenderDiff::DefineMaterial {
            material: descriptor,
        }
    };
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.apply(vec![
        shader("shader/carried", CARRIED),
        RenderDiff::DefineMaterial {
            material: material("material/plain", [0.8, 0.8, 0.8, 1.0], None),
        },
        carried(0.0),
        static_mesh(
            "mesh/floor",
            box_mesh([-6.0, -1.0, -8.0], [6.0, 0.0, 2.0], |_| 0),
            "material/plain",
        ),
        static_mesh(
            "mesh/box",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/carried",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
        instance(
            2,
            None,
            "mesh/box",
            transform([30.0, 0.0, -3.0], 0.0, [1.0; 3]),
        ),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(3),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 2.0,
                enabled: true,
                // From the right, behind the camera: the faces in view are
                // lit, and the shadow falls back and to the left.
                direction: [-1.0, -1.0, -0.6],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ]);
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    for gpu_culling in [false, true] {
        harness.renderer.set_options(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                gpu_culling,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        harness.apply(vec![carried(0.0)]);
        let unbounded = harness.render(&view).1;
        if gpu_culling {
            if let Some(reason) = harness.renderer.gpu_readout().gpu_culling.refused {
                eprintln!("GPU culling refused on this device: {reason}");
                return;
            }
        }
        // Redefining the material regrows its parts' bounds, and back.
        harness.apply(vec![carried(31.0)]);
        let bounded = harness.render(&view).1;
        harness.apply(vec![carried(0.0)]);
        let again = harness.render(&view).1;
        assert_eq!(
            (red(&unbounded), floor_shadow(&unbounded)),
            (0, 0),
            "gpu culling {gpu_culling}: culled by its mesh's bounds, unseen and casting nothing"
        );
        assert!(
            red(&bounded) > 300,
            "gpu culling {gpu_culling}: drawn within its bound: {} pixels",
            red(&bounded)
        );
        assert!(
            floor_shadow(&bounded) > 80,
            "gpu culling {gpu_culling}: its shadow on the floor: {} pixels",
            floor_shadow(&bounded)
        );
        assert_eq!(again, unbounded, "gpu culling {gpu_culling}: culled again");
    }
}

/// Green, or blue with BLUE: the keyword variant's colour.
const KEYED: &str = "#import rusty::types::Surface
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
#ifdef BLUE
    return finish(vec4<f32>(0.0, 0.0, 1.0, 1.0), surface.world_position);
#else
    return finish(vec4<f32>(0.0, 1.0, 0.0, 1.0), surface.world_position);
#endif
}
";

fn keyed(id: &str, keywords: &[&str]) -> RenderDiff {
    RenderDiff::DefineShader {
        shader: ShaderDescriptor {
            id: id.to_owned(),
            path: "shaders/keyed.wgsl".to_owned(),
            source: KEYED.to_owned(),
            keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
        },
    }
}

fn shaded_by(id: &str, shader: &str) -> RenderMaterialDescriptor {
    let mut descriptor = material(id, [0.8, 0.8, 0.8, 1.0], None);
    descriptor.shader = Some(MaterialShaderDescriptor {
        shader: shader.to_owned(),
        parameters: Default::default(),
        textures: [None, None],
        displacement_bound: 0.0,
        skinned: false,
    });
    descriptor
}

#[test]
fn a_product_shader_and_its_keyword_variant_are_made_off_the_call_and_draw_once_taken_in() {
    // With product data, the box's part draws a variant of its own beside
    // the material's.
    for data in [false, true] {
        keyword_variant(data);
    }
}

fn keyword_variant(data: bool) {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.settle = false;
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let (left, right) = (
        (WIDTH / 4 + 25, HEIGHT / 2),
        (WIDTH * 3 / 4 - 25, HEIGHT / 2),
    );
    harness.renderer.set_preparation_batch(1);
    harness.apply(vec![keyed("shader/keyed", &[])]);
    scene(&mut harness, shaded_by("material/right", "shader/keyed"));
    if data {
        let mut mesh = box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0);
        mesh.product_data = Some(vec![0.0; 24 * 4].into());
        harness.apply(vec![static_mesh("mesh/right", mesh, "material/right")]);
    }
    let readout = harness.renderer.preparation_readout();
    assert!(readout.pending > 0, "{readout:?}");
    assert_eq!(readout.completed_batch, 0);
    // Each box waits for its variant.
    let (_, waiting) = harness.render(&view);
    assert_ne!(pixel(&waiting, WIDTH, right.0, right.1), [0, 255, 0, 255]);
    let background = pixel(&waiting, WIDTH, left.0, left.1);

    // The workers finish; a later committed call takes the variant in.
    assert!(harness.renderer.settle_prepared().is_empty());
    harness.renderer.set_preparation_batch(2);
    let readout = harness.renderer.preparation_readout();
    assert_eq!(
        (readout.completed_batch, readout.pending, readout.failed),
        (2, 0, 0)
    );
    let (_, drawn) = harness.render(&view);
    assert_eq!(pixel(&drawn, WIDTH, right.0, right.1), [0, 255, 0, 255]);
    let standard = pixel(&drawn, WIDTH, left.0, left.1);
    assert_ne!(standard, background, "the standard box draws too");

    // A keyword variant is its own variant, made the same way. The box,
    // which draws, keeps its look until it is taken in, and then swaps;
    // no frame makes a pipeline for it.
    harness.apply(vec![
        keyed("shader/keyed+BLUE", &["BLUE"]),
        RenderDiff::DefineMaterial {
            material: shaded_by("material/right", "shader/keyed+BLUE"),
        },
    ]);
    assert!(harness.renderer.preparation_readout().pending > 0);
    for frame in 0..3 {
        let (stats, waiting) = harness.render(&view);
        assert_eq!(
            pixel(&waiting, WIDTH, right.0, right.1),
            [0, 255, 0, 255],
            "frame {frame} ({data})"
        );
        assert_eq!(stats.pipelines_created, 0, "frame {frame} ({data})");
    }
    // Taken in call by call as a game does, it is the old look or the new
    // one in every frame, never neither.
    let started = std::time::Instant::now();
    loop {
        assert!(harness.renderer.take_prepared().is_empty());
        let (stats, frame) = harness.render(&view);
        assert_eq!(stats.pipelines_created, 0, "({data})");
        match pixel(&frame, WIDTH, right.0, right.1) {
            [0, 0, 255, 255] => break,
            [0, 255, 0, 255] => {}
            other => panic!("neither look ({data}): {other:?}"),
        }
        assert!(started.elapsed().as_secs() < 30, "the variant is made");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn a_material_defined_ahead_of_what_draws_it_makes_its_variant_so_a_part_draws_at_once() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.settle = false;
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    scene(
        &mut harness,
        material("material/right", [0.8, 0.8, 0.8, 1.0], None),
    );
    harness.render(&view);
    // Nothing draws it yet: its variant is made all the same.
    harness.renderer.set_preparation_batch(1);
    harness.apply(vec![
        keyed("shader/keyed", &[]),
        RenderDiff::DefineMaterial {
            material: shaded_by("material/ahead", "shader/keyed"),
        },
    ]);
    assert!(harness.renderer.preparation_readout().pending > 0);
    assert!(harness.renderer.settle_prepared().is_empty());
    assert_eq!(harness.renderer.preparation_readout().completed_batch, 1);
    // A material with the same features then draws in the very next frame.
    harness.apply(vec![RenderDiff::DefineMaterial {
        material: shaded_by("material/right", "shader/keyed"),
    }]);
    assert_eq!(harness.renderer.preparation_readout().pending, 0);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [0, 255, 0, 255]
    );
}

#[test]
fn a_shader_redefined_while_its_variant_is_made_draws_as_redefined() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.settle = false;
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    harness.apply(vec![keyed("shader/keyed", &[])]);
    scene(&mut harness, shaded_by("material/right", "shader/keyed"));
    // A content reload before the first is taken in.
    harness.apply(vec![RenderDiff::DefineShader {
        shader: ShaderDescriptor {
            id: "shader/keyed".to_owned(),
            path: "shaders/keyed.wgsl".to_owned(),
            source: KEYED.replace("0.0, 1.0, 0.0, 1.0", "1.0, 1.0, 0.0, 1.0"),
            keywords: Vec::new(),
        },
    }]);
    assert!(harness.renderer.settle_prepared().is_empty());
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [255, 255, 0, 255]
    );
}

#[test]
fn a_shader_redefined_while_a_material_waits_to_leave_it_leaves_that_wait_alone() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    harness.apply(vec![keyed("shader/keyed", &[])]);
    scene(&mut harness, shaded_by("material/right", "shader/keyed"));
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [0, 255, 0, 255]
    );
    harness.settle = false;
    // The material moves to another shader's variant, which is made...
    harness.apply(vec![
        keyed("shader/keyed+BLUE", &["BLUE"]),
        RenderDiff::DefineMaterial {
            material: shaded_by("material/right", "shader/keyed+BLUE"),
        },
    ]);
    // ...while the shader it draws with is reloaded.
    harness.apply(vec![RenderDiff::DefineShader {
        shader: ShaderDescriptor {
            id: "shader/keyed".to_owned(),
            path: "shaders/keyed.wgsl".to_owned(),
            source: KEYED.replace("0.0, 1.0, 0.0, 1.0", "1.0, 1.0, 0.0, 1.0"),
            keywords: Vec::new(),
        },
    }]);
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [0, 255, 0, 255],
        "as it was meanwhile"
    );
    assert!(harness.renderer.settle_prepared().is_empty());
    assert_eq!(
        pixel(&harness.render(&view).1, WIDTH, right.0, right.1),
        [0, 0, 255, 255],
        "as last defined"
    );
}

#[test]
fn a_part_waiting_for_its_variant_draws_with_the_definition_it_drew_with() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: true,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    let dissolve = |id: &str, keywords: &[&str]| RenderDiff::DefineShader {
        shader: ShaderDescriptor {
            id: id.to_owned(),
            path: "shaders/dissolve.wgsl".to_owned(),
            source: DISSOLVE.to_owned(),
            keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
        },
    };
    let dissolving = |shader: &str, threshold: f32, color: [f32; 4]| {
        let mut descriptor = shaded_by("material/right", shader);
        descriptor.color = color;
        if let Some(shader) = &mut descriptor.shader {
            shader.parameters[0][0] = threshold;
        }
        descriptor
    };
    let red = |[r, g, _, _]: [u8; 4]| u32::from(r) > 2 * u32::from(g.max(10));
    // DISSOLVE cutting nothing away: the whole box.
    harness.apply(vec![dissolve("shader/dissolve+DISSOLVE", &["DISSOLVE"])]);
    scene(
        &mut harness,
        dissolving("shader/dissolve+DISSOLVE", 0.0, [0.8, 0.8, 0.8, 1.0]),
    );
    // Product data gives the box's part a variant of its own.
    let mut mesh = box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0);
    mesh.product_data = Some(vec![0.0; 24 * 4].into());
    harness.apply(vec![static_mesh("mesh/right", mesh, "material/right")]);
    let whole = pixel(&harness.render(&view).1, WIDTH, right.0, right.1);
    assert!(!red(whole) && whole[0] > 40, "a lit grey box: {whole:?}");

    // Defined again red, without DISSOLVE and with a threshold that would
    // cut all of it away with it: the whole red box, and the old shader
    // with the new definition in no frame.
    harness.settle = false;
    harness.apply(vec![
        dissolve("shader/dissolve", &[]),
        RenderDiff::DefineMaterial {
            material: dissolving("shader/dissolve", 2.0, [0.8, 0.1, 0.1, 1.0]),
        },
    ]);
    assert!(harness.renderer.preparation_readout().pending > 0);
    let started = std::time::Instant::now();
    let mut settled = 0;
    while settled < 3 {
        assert!(harness.renderer.take_prepared().is_empty());
        if harness.renderer.preparation_readout().pending == 0 {
            settled += 1;
        }
        let (stats, frame) = harness.render(&view);
        assert_eq!(stats.pipelines_created, 0);
        let at = pixel(&frame, WIDTH, right.0, right.1);
        assert!(
            at == whole || red(at),
            "the whole box, as it was or red: {at:?}"
        );
        if settled == 3 {
            assert!(red(at), "red once in: {at:?}");
        }
        assert!(started.elapsed().as_secs() < 30, "the variants are made");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// The box's entity given a new node drawing a product shader material
/// whose variant is not made yet: given another mesh's
/// appearance, or its material bindings changed
/// (`UpdateStaticMeshMaterials`), which the projection makes as a node in
/// place of the one destroyed. The old box draws in every frame until the
/// new one does: with the old mesh and its material released in the same
/// call, before or after the new node is made (a replaced appearance's
/// own, released with it), with per-slot instance parameters set on the
/// old node and the new, which the new one draws once in, and with the old
/// node deformed (a soft body's), drawing a mesh of its own, which the new
/// node is given too when only its material bindings change.
#[test]
fn an_entity_given_a_waiting_appearance_draws_its_old_one_until_it_is_in() {
    const ENTITY: u64 = 77;
    // The red box's colour without instance parameters.
    let mut plain = None;
    for (case, replaced, released, factored, deformed) in [
        ("replaced", true, None, false, false),
        ("updated", false, None, false, false),
        ("released first", true, Some(true), false, false),
        ("released after", true, Some(false), false, false),
        ("factored", false, None, true, false),
        ("deformed", true, None, false, true),
        ("deformed updated", false, None, false, true),
    ] {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: true,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        let view = camera(VIEW.0, VIEW.1, VIEW.2);
        let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
        let red = |[r, g, _, _]: [u8; 4]| u32::from(r) > 2 * u32::from(g.max(10));
        scene(
            &mut harness,
            material("material/right", [0.8, 0.8, 0.8, 1.0], None),
        );
        let placed = transform([1.2, 0.0, -3.0], 0.0, [1.0; 3]);
        let instance_of = |handle: u64, asset: &str, overrides: Vec<MeshMaterialSlot>| {
            RenderDiff::CreateStaticMeshInstance {
                handle: RenderHandle::new(handle),
                parent: None,
                instance: StaticMeshInstanceDescriptor {
                    asset: asset.to_owned(),
                    transform: placed,
                    visible: true,
                    material_overrides: overrides,
                    metadata: RenderMetadata {
                        source_entity: Some(ENTITY),
                        ..RenderMetadata::default()
                    },
                    layer: RenderLayer::Scene,
                    shadow_casting: Default::default(),
                },
            }
        };
        let factors = |handle: u64| RenderDiff::SetMaterialInstanceParameters {
            handle: RenderHandle::new(handle),
            slot: 0,
            parameters: Some(MaterialInstanceParameters {
                base_color: None,
                texture_tint: [0.5, 0.5, 0.5, 1.0],
                emission: None,
            }),
        };
        // The box drawn for the entity.
        let mut ops = vec![
            RenderDiff::Destroy {
                handle: RenderHandle::new(3),
            },
            instance_of(30, "mesh/right", Vec::new()),
        ];
        if factored {
            ops.push(factors(30));
        }
        if deformed {
            ops.push(RenderDiff::ReplaceMeshPayload {
                handle: RenderHandle::new(30),
                payload: box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            });
        }
        harness.apply(ops);
        let whole = pixel(&harness.render(&view).1, WIDTH, right.0, right.1);
        assert!(
            !red(whole) && whole[0] > 30,
            "{case}: a lit grey box: {whole:?}"
        );

        harness.settle = false;
        let mut red_material = shaded_by("material/red", "shader/dissolve");
        red_material.color = [0.8, 0.1, 0.1, 1.0];
        let mut ops = vec![
            RenderDiff::DefineShader {
                shader: ShaderDescriptor {
                    id: "shader/dissolve".to_owned(),
                    path: "shaders/dissolve.wgsl".to_owned(),
                    source: DISSOLVE.to_owned(),
                    keywords: Vec::new(),
                },
            },
            RenderDiff::DefineMaterial {
                material: red_material,
            },
        ];
        if replaced {
            ops.push(static_mesh(
                "mesh/red",
                box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
                "material/red",
            ));
        }
        let releases = [
            RenderDiff::ReleaseStaticMesh {
                asset: "mesh/right".to_owned(),
            },
            RenderDiff::ReleaseMaterial {
                id: "material/right".to_owned(),
            },
        ];
        if released == Some(true) {
            ops.extend(releases.clone());
        }
        ops.push(RenderDiff::Destroy {
            handle: RenderHandle::new(30),
        });
        ops.push(match replaced {
            true => instance_of(31, "mesh/red", Vec::new()),
            false => instance_of(
                31,
                "mesh/right",
                vec![MeshMaterialSlot {
                    slot: 0,
                    material: "material/red".to_owned(),
                }],
            ),
        });
        if factored {
            ops.push(factors(31));
        }
        if deformed && !replaced {
            ops.push(RenderDiff::ReplaceMeshPayload {
                handle: RenderHandle::new(31),
                payload: box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            });
        }
        if released == Some(false) {
            ops.extend(releases);
        }
        harness.apply(ops);
        assert!(harness.renderer.preparation_readout().pending > 0);
        let started = std::time::Instant::now();
        let mut settled = 0;
        while settled < 3 {
            if harness.renderer.preparation_readout().pending == 0 {
                settled += 1;
            }
            let (stats, frame) = harness.render(&view);
            assert_eq!(stats.pipelines_created, 0);
            let at = pixel(&frame, WIDTH, right.0, right.1);
            assert!(
                at == whole || red(at),
                "{case}: the old box or the red one: {at:?}"
            );
            if settled == 3 {
                assert!(red(at), "{case}: red once in: {at:?}");
                match (factored, plain) {
                    (false, _) => plain = Some(at),
                    (true, Some(plain)) => {
                        assert!(at[0] < plain[0], "{case}: tinted: {at:?}, {plain:?}");
                    }
                    (true, None) => unreachable!("a plain case first"),
                }
            }
            assert!(started.elapsed().as_secs() < 30, "the variants are made");
            assert!(harness.renderer.take_prepared().is_empty());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // The entity's node destroyed with none in its place: nothing of it
        // draws.
        harness.apply(vec![RenderDiff::Destroy {
            handle: RenderHandle::new(31),
        }]);
        let at = pixel(&harness.render(&view).1, WIDTH, right.0, right.1);
        assert!(at != whole && !red(at), "{case}: no box: {at:?}");
        if released.is_some() {
            // The old mesh released once nothing kept drew it.
            harness.apply(vec![instance_of(32, "mesh/right", Vec::new())]);
            let left = pixel(&harness.render(&view).1, WIDTH, right.0, right.1);
            assert_eq!(left, at, "{case}: the old mesh is released");
        }
    }
}

/// As above, with what the box's new parts wait for a texture its other
/// slot samples, being replaced: the box keeps its parts, and with them
/// the definition they drew with, until the texture is in.
#[test]
fn a_part_kept_while_another_slots_texture_is_made_draws_with_the_definition_it_drew_with() {
    // `rerouted`: the rear face moved, while its old texture is made, to a
    // texture already in ("in"), or to one being made then defined at once
    // ("made", placed in the pass after the box's own red definition was
    // passed over), so nothing the box draws waits any more.
    for rerouted in [None, Some("in"), Some("made")] {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: true,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        let view = camera(VIEW.0, VIEW.1, VIEW.2);
        let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
        let dissolve = |id: &str, keywords: &[&str]| RenderDiff::DefineShader {
            shader: ShaderDescriptor {
                id: id.to_owned(),
                path: "shaders/dissolve.wgsl".to_owned(),
                source: DISSOLVE.to_owned(),
                keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
            },
        };
        let dissolving = |id: &str, shader: &str, threshold: f32, color: [f32; 4]| {
            let mut descriptor = shaded_by(id, shader);
            descriptor.color = color;
            if let Some(shader) = &mut descriptor.shader {
                shader.parameters[0][0] = threshold;
            }
            descriptor
        };
        const GREY: [f32; 4] = [0.8, 0.8, 0.8, 1.0];
        const RED: [f32; 4] = [0.8, 0.1, 0.1, 1.0];
        let red = |[r, g, _, _]: [u8; 4]| u32::from(r) > 2 * u32::from(g.max(10));
        harness.apply(vec![
            dissolve("shader/dissolve+DISSOLVE", &["DISSOLVE"]),
            dissolve("shader/dissolve", &[]),
        ]);
        // The box's rear face samples a texture.
        let white = harness
            .resources
            .texture("texture/back", 2, 2, &[255; 16], TextureWrap::Clamp);
        let grey = harness.resources.texture(
            "texture/grey",
            2,
            2,
            &[200, 200, 200, 255].repeat(4),
            TextureWrap::Clamp,
        );
        harness.apply(vec![
            RenderDiff::DefineTexture { texture: white },
            RenderDiff::DefineTexture { texture: grey },
            // Named before the rear face's: looked at first.
            RenderDiff::DefineMaterial {
                material: material("material/right", GREY, None),
            },
            RenderDiff::DefineMaterial {
                material: material("material/back", [1.0; 4], Some("texture/back")),
            },
        ]);
        // DISSOLVE cutting nothing away: the whole box.
        scene(
            &mut harness,
            dissolving("material/right", "shader/dissolve+DISSOLVE", 0.0, GREY),
        );
        let RenderDiff::DefineStaticMesh { mut asset } = static_mesh(
            "mesh/right",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |normal| {
                u16::from(normal[2] < 0.0)
            }),
            "material/right",
        ) else {
            unreachable!("a static mesh");
        };
        asset.material_slots.push(MeshMaterialSlot {
            slot: 1,
            material: "material/back".to_owned(),
        });
        harness.apply(vec![RenderDiff::DefineStaticMesh { asset }]);
        let whole = pixel(&harness.render(&view).1, WIDTH, right.0, right.1);
        assert!(!red(whole) && whole[0] > 40, "a lit grey box: {whole:?}");
        // The variant the box's material is defined again with, made ahead
        // under another.
        harness.apply(vec![RenderDiff::DefineMaterial {
            material: dissolving("material/spare", "shader/dissolve", 2.0, RED),
        }]);

        // The rear face's texture replaced, deferred, and the box's material
        // defined again red without DISSOLVE, with a threshold that would cut
        // all of it away with it: the whole box in every frame.
        harness.settle = false;
        let mut blue = harness.resources.texture(
            "texture/back",
            2,
            2,
            &[0, 0, 255, 255].repeat(4),
            TextureWrap::Clamp,
        );
        blue.deferred = true;
        harness.apply(vec![
            RenderDiff::DefineTexture { texture: blue },
            RenderDiff::DefineMaterial {
                material: dissolving("material/right", "shader/dissolve", 2.0, RED),
            },
        ]);
        assert!(harness.renderer.preparation_readout().pending > 0);
        if let Some(rerouted) = rerouted {
            // Before any take-in: the rear face samples a texture in, and
            // the red definition no longer waits on the one being made.
            let to = match rerouted {
                "in" => "texture/grey",
                _ => "texture/later",
            };
            let later = harness.resources.texture(
                "texture/later",
                2,
                2,
                &[200, 200, 200, 255].repeat(4),
                TextureWrap::Clamp,
            );
            let mut ops = Vec::new();
            if rerouted == "made" {
                let mut deferred = later.clone();
                deferred.deferred = true;
                ops.push(RenderDiff::DefineTexture { texture: deferred });
            }
            ops.push(RenderDiff::DefineMaterial {
                material: material("material/back", [1.0; 4], Some(to)),
            });
            harness.apply(ops);
            if rerouted == "made" {
                harness.apply(vec![RenderDiff::DefineTexture { texture: later }]);
            }
            let (stats, frame) = harness.render(&view);
            assert_eq!(stats.pipelines_created, 0);
            let at = pixel(&frame, WIDTH, right.0, right.1);
            assert!(
                red(at),
                "{rerouted}: red while the rear's old texture is made: {at:?}"
            );
            assert!(harness.renderer.preparation_readout().pending > 0);
        }
        let started = std::time::Instant::now();
        let mut settled = 0;
        // A frame draws before each take-in, the first before the texture's.
        while settled < 3 {
            if harness.renderer.preparation_readout().pending == 0 {
                settled += 1;
            }
            let (stats, frame) = harness.render(&view);
            assert_eq!(stats.pipelines_created, 0);
            let at = pixel(&frame, WIDTH, right.0, right.1);
            assert!(
                at == whole || red(at),
                "the whole box, as it was or red: {at:?}"
            );
            if settled == 3 {
                assert!(red(at), "red once in: {at:?}");
            }
            assert!(started.elapsed().as_secs() < 30, "the texture is made");
            assert!(harness.renderer.take_prepared().is_empty());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

/// A material defined again draws at once, in a box drawing it alone and
/// in one whose other material samples a texture being made again. That
/// box's entity given a new node with another material, and the texture's
/// material then moved to a texture already in: each draws in the next
/// frame, the texture still being made.
#[test]
fn a_material_defined_again_waits_for_no_other_material_of_a_box() {
    const ENTITY: u64 = 78;
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: true,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let view = camera(VIEW.0, VIEW.1, VIEW.2);
    let left = (WIDTH / 4 + 25, HEIGHT / 2);
    let red = |[r, g, _, _]: [u8; 4]| u32::from(r) > 2 * u32::from(g.max(10));
    const GREY: [f32; 4] = [0.8, 0.8, 0.8, 1.0];
    let white = harness
        .resources
        .texture("texture/back", 2, 2, &[255; 16], TextureWrap::Clamp);
    let grey = harness.resources.texture(
        "texture/grey",
        2,
        2,
        &[200, 200, 200, 255].repeat(4),
        TextureWrap::Clamp,
    );
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: white },
        RenderDiff::DefineTexture { texture: grey },
        RenderDiff::DefineMaterial {
            material: material("material/back", [1.0; 4], Some("texture/back")),
        },
        RenderDiff::DefineMaterial {
            material: material("material/green", [0.1, 0.8, 0.1, 1.0], None),
        },
    ]);
    scene(&mut harness, material("material/right", GREY, None));
    // The right box's rear face samples the texture; the left box draws
    // the right one's front material alone.
    let RenderDiff::DefineStaticMesh { mut asset } = static_mesh(
        "mesh/right",
        box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |normal| {
            u16::from(normal[2] < 0.0)
        }),
        "material/right",
    ) else {
        unreachable!("a static mesh");
    };
    asset.material_slots.push(MeshMaterialSlot {
        slot: 1,
        material: "material/back".to_owned(),
    });
    let instance_of =
        |handle: u64, overrides: Vec<MeshMaterialSlot>| RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(handle),
            parent: None,
            instance: StaticMeshInstanceDescriptor {
                asset: "mesh/right".to_owned(),
                transform: transform([1.2, 0.0, -3.0], 0.0, [1.0; 3]),
                visible: true,
                material_overrides: overrides,
                metadata: RenderMetadata {
                    source_entity: Some(ENTITY),
                    ..RenderMetadata::default()
                },
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        };
    harness.apply(vec![
        RenderDiff::DefineStaticMesh { asset },
        static_mesh(
            "mesh/solo",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/right",
        ),
        RenderDiff::Destroy {
            handle: RenderHandle::new(2),
        },
        instance(
            40,
            None,
            "mesh/solo",
            transform([-1.2, 0.0, -3.0], 0.0, [1.0; 3]),
        ),
        RenderDiff::Destroy {
            handle: RenderHandle::new(3),
        },
        instance_of(30, Vec::new()),
    ]);
    let before = pixel(&harness.render(&view).1, WIDTH, left.0, left.1);
    assert!(!red(before) && before[0] > 40, "a lit grey box: {before:?}");

    // The rear face's texture replaced, deferred, and the material defined
    // again red.
    harness.settle = false;
    let mut blue = harness.resources.texture(
        "texture/back",
        2,
        2,
        &[0, 0, 255, 255].repeat(4),
        TextureWrap::Clamp,
    );
    blue.deferred = true;
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: blue },
        RenderDiff::DefineMaterial {
            material: material("material/right", [0.8, 0.1, 0.1, 1.0], None),
        },
    ]);
    let right = (WIDTH * 3 / 4 - 25, HEIGHT / 2);
    let frame = harness.render(&view).1;
    for (x, y) in [left, right] {
        let at = pixel(&frame, WIDTH, x, y);
        assert!(red(at), "red while the texture is made: {at:?}");
    }
    // The right box's entity given a node drawing green in its place; then
    // its rear face moved to a texture in, before any take-in.
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(30),
        },
        instance_of(
            31,
            vec![MeshMaterialSlot {
                slot: 0,
                material: "material/green".to_owned(),
            }],
        ),
    ]);
    harness.apply(vec![RenderDiff::DefineMaterial {
        material: material("material/back", [1.0; 4], Some("texture/grey")),
    }]);
    let (stats, frame) = harness.render(&view);
    assert_eq!(stats.pipelines_created, 0);
    let at = pixel(&frame, WIDTH, left.0, left.1);
    assert!(red(at), "red while the old texture is made: {at:?}");
    let [r, g, ..] = pixel(&frame, WIDTH, right.0, right.1);
    assert!(u32::from(g) > 2 * u32::from(r.max(10)), "green: {r} {g}");
    assert!(harness.renderer.preparation_readout().pending > 0);
}

/// A mesh with product data or vertex occlusion draws a variant of its own:
/// a box given one in place of the mesh it draws, defined again under its name or published
/// for it alone, draws the old mesh in every frame until the variant is in,
/// and then the new one.
#[test]
fn a_box_given_a_mesh_waiting_for_its_variant_draws_the_old_one_until_it_is_in() {
    let slab = |waits: bool| {
        let top = if waits { 0.3 } else { 1.0 };
        let mut mesh = box_mesh([-0.5, 0.0, -0.5], [0.5, top, 0.5], |_| 0);
        if waits {
            // What a defined mesh carries for its shader, and a published one.
            mesh.product_data = Some(vec![0.0; 24 * 4].into());
            mesh.provenance = MeshProvenance::VoxelChunk;
            mesh.vertex_occlusion = true;
            if let MeshPayloadSource::Inline { colors, .. } = &mut mesh.source {
                *colors = Some(vec![1.0; 24 * 4].into());
            }
        }
        mesh
    };
    for case in ["defined again", "published", "published again"] {
        let mut harness = Harness::new(RendererOptions::default());
        let view = camera(VIEW.0, VIEW.1, VIEW.2);
        let green = |rgba: &[u8]| {
            let (pixels, _) = rgba.as_chunks::<4>();
            pixels
                .iter()
                .filter(|pixel| **pixel == [0, 255, 0, 255])
                .count()
        };
        let published = |waits| RenderDiff::ReplaceMeshPayload {
            handle: RenderHandle::new(3),
            payload: slab(waits),
        };
        harness.apply(vec![keyed("shader/keyed", &[])]);
        scene(&mut harness, shaded_by("material/right", "shader/keyed"));
        harness.apply(match case {
            "published again" => vec![published(false)],
            _ => vec![static_mesh("mesh/right", slab(false), "material/right")],
        });
        let old = green(&harness.render(&view).1);

        harness.settle = false;
        harness.apply(vec![match case {
            "defined again" => static_mesh("mesh/right", slab(true), "material/right"),
            _ => published(true),
        }]);
        assert!(
            harness.renderer.preparation_readout().pending > 0,
            "{case}: its variant is made off the call"
        );
        for _ in 0..3 {
            assert_eq!(green(&harness.render(&view).1), old, "{case}: the old mesh");
        }
        assert!(harness.renderer.settle_prepared().is_empty());
        let new = green(&harness.render(&view).1);
        assert!(new > 0 && new < old, "{case}: the new mesh: {new} of {old}");
    }
}
