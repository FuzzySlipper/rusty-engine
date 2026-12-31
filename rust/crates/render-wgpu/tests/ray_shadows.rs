//! The sun's shadows traced as rays (`RendererSettingsDescriptor::ray_traced_shadows`,
//! `ray_shadows.rs`): a box's shadow on the ground falls where its cascades
//! put it, a masked card's transparent texels let the sun through, and the
//! sun's cascades are not drawn meanwhile. A device made without ray
//! queries refuses the setting and draws the cascades.

mod support;

use render_host_contracts::RendererViewport;
use render_model::*;
use render_presentation::*;
use render_wgpu::{Gpu, OffscreenTarget, ProbeRay, RendererOptions, SettingRefusal};
use support::splat_glb::{splat_glb, Gaussian};
use support::*;

const GROUND: u64 = 1;
const BOX: u64 = 2;
const CARD: u64 = 3;
const GLASS: u64 = 4;
const SUN: u64 = 90;
const SKY: u64 = 91;
/// A sun wide enough for its penumbra to span pixels at this size.
const WIDE_SUN_DEGREES: f32 = 8.0;

fn sun() -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(SUN),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 3.0,
            enabled: true,
            // From the left, so the shadows fall to the right of what casts.
            direction: [0.8, -1.0, 0.0],
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    }
}

/// A ground plane, a box on it, and a thin masked card facing the sun
/// right of the box, whose texture's rows have the alphas `card` (top,
/// bottom; none: no card).
fn scene(harness: &mut Harness, card: Option<[u8; 2]>) {
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.7, 0.7, 0.7, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-20.0, -0.2, -30.0], [20.0, 0.0, 10.0], |_| 0),
            "material/ground",
        ),
        instance(
            GROUND,
            None,
            "mesh/ground",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
        static_mesh(
            "mesh/box",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/ground",
        ),
        instance(
            BOX,
            None,
            "mesh/box",
            transform([-1.5, 0.0, -6.0], 0.0, [1.0; 3]),
        ),
        sun(),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(SKY),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.3,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ];
    if let Some([top, bottom]) = card {
        let texture = harness.resources.texture(
            "texture/card",
            2,
            2,
            &[
                [255, 255, 255, top].repeat(2),
                [255, 255, 255, bottom].repeat(2),
            ]
            .concat(),
            TextureWrap::Clamp,
        );
        ops.extend([
            RenderDiff::DefineTexture { texture },
            RenderDiff::DefineMaterial {
                material: RenderMaterialDescriptor {
                    alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
                    double_sided: true,
                    ..material("material/card", [0.9, 0.9, 0.9, 1.0], Some("texture/card"))
                },
            },
            static_mesh(
                "mesh/card",
                box_mesh([-0.02, 0.2, -0.6], [0.02, 1.4, 0.6], |_| 0),
                "material/card",
            ),
            instance(
                CARD,
                None,
                "mesh/card",
                transform([1.5, 0.0, -6.0], 0.0, [1.0; 3]),
            ),
        ]);
    }
    harness.apply(ops);
}

fn options(ray_traced_shadows: bool) -> RendererOptions {
    RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ray_traced_shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    }
}

fn frame(harness: &mut Harness) -> Vec<u8> {
    harness.render(&camera([0.0, 4.0, 0.0], 0.0, -40.0)).1
}

/// Ground pixels in shadow in the left half (the box's) and the right half
/// (the card's) of the image: much darker than the lit ground.
fn shadowed(rgba: &[u8]) -> [usize; 2] {
    let luma = |pixel: &[u8; 4]| u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]);
    let pixels = rgba.as_chunks::<4>().0;
    let lit = pixels.iter().map(luma).max().unwrap_or(0);
    let mut counts = [0; 2];
    for (index, pixel) in pixels.iter().enumerate() {
        let x = index as u32 % WIDTH;
        if luma(pixel) * 2 < lit {
            counts[usize::from(x >= WIDTH / 2)] += 1;
        }
    }
    counts
}

fn near(traced: usize, cascades: usize, what: &str) {
    let (low, high) = (cascades * 3 / 4, cascades * 5 / 4);
    assert!(
        (low..=high).contains(&traced),
        "{what}: {traced} traced shadow pixels, {cascades} with cascades"
    );
}

#[test]
fn rays_trace_the_suns_shadows_through_masked_texels_in_place_of_its_cascades() {
    let (_turn, gpu) = ray_gpu();
    let render = |ray_traced: bool, card: Option<[u8; 2]>| {
        let mut harness = Harness::on(gpu.clone(), options(ray_traced));
        scene(&mut harness, card);
        // The first frame builds the BLAS, the next traces them.
        frame(&mut harness);
        let image = frame(&mut harness);
        (harness, image)
    };
    const OPAQUE: Option<[u8; 2]> = Some([255, 255]);
    let (harness, traced) = render(true, OPAQUE);
    let refused = harness.renderer.settings_readout().ray_traced_shadows;
    let report = harness.renderer.shadow_report();
    drop(harness);
    if gpu.is_software() {
        assert_eq!(refused, Some(SettingRefusal::SoftwareAdapter));
        assert!(report.layers > 0, "the cascades draw");
        return;
    }
    assert_eq!(refused, None, "a GPU made with ray queries traces them");
    assert_eq!(report.layers, 0, "no cascades while rays trace the sun");
    assert_eq!(report.rendered_layers, 0);
    let (_, cascades) = render(false, OPAQUE);
    let [box_cascades, card_cascades] = shadowed(&cascades);
    let [box_traced, card_traced] = shadowed(&traced);
    assert!(box_cascades > 200, "the box casts: {box_cascades}");
    near(box_traced, box_cascades, "the box");
    near(card_traced, card_cascades, "the opaque card");

    // Where the card's texture is transparent, the sun passes: a clear
    // card casts nothing, and one clear in its top half casts about half
    // its shadow.
    let card = |card| shadowed(&render(true, card).1)[1];
    let (clear, half, none) = (card(Some([0, 0])), card(Some([0, 255])), card(None));
    assert!(card_traced > none + 200, "{card_traced} vs {none}");
    assert!(
        clear.abs_diff(none) < 20,
        "a clear card casts nothing: {clear} vs {none}"
    );
    let cast = (card_traced - none) as f32;
    assert!(
        (0.3..0.7).contains(&((half - none) as f32 / cast)),
        "a half-clear card casts {half} of {card_traced}, {none} without it"
    );
    a_swaying_card_casts_whole(&gpu, card_traced);
    masks_sample_as_their_materials_do(&gpu, none);
    blended_parts_trace_their_own_shadow(&gpu);
    a_view_of_part_of_its_target_finds_its_surfaces(&gpu);
    a_sunlit_floor_is_lit_to_the_pictures_edges(&gpu);
    a_temporal_stage_gathers_a_penumbra(&gpu);
    a_plank_on_the_ground_casts_its_shadow(&gpu);
    refused_without_ray_queries();
}

/// A swaying card's vertex alpha is how far it flutters, not its coverage: a
/// card whose alpha is 0 casts whole, as the picture draws it.
fn a_swaying_card_casts_whole(gpu: &Gpu, whole: usize) {
    let mut harness = Harness::on(gpu.clone(), options(true));
    scene(&mut harness, None);
    let mut card = box_mesh([-0.02, 0.2, -0.6], [0.02, 1.4, 0.6], |_| 0);
    let vertices = card.layout.vertex_count as usize;
    let MeshPayloadSource::Inline { colors, .. } = &mut card.source else {
        unreachable!()
    };
    *colors = Some([1.0, 1.0, 1.0, 0.0].repeat(vertices).into());
    card.layout.attributes.push(MeshAttribute {
        name: MeshAttributeName::Color,
        components: 4,
        kind: MeshAttributeKind::F32,
    });
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
                double_sided: true,
                wind: Some(MaterialWindDescriptor {
                    bend: 0.0,
                    flutter: 0.1,
                    bow: 0.0,
                }),
                ..material("material/blade", [0.9, 0.9, 0.9, 1.0], None)
            },
        },
        static_mesh("mesh/blade", card, "material/blade"),
        instance(
            CARD,
            None,
            "mesh/blade",
            transform([1.5, 0.0, -6.0], 0.0, [1.0; 3]),
        ),
    ]);
    frame(&mut harness);
    let cast = shadowed(&frame(&mut harness))[1];
    assert!(cast.abs_diff(whole) < 20, "{cast} of {whole}");
}

/// The right half's shadow pixels with a card of `material` in the scene.
fn card_shadow(
    gpu: &Gpu,
    material: impl FnOnce(&mut Harness) -> (TextureDescriptor, RenderMaterialDescriptor),
) -> usize {
    let mut harness = Harness::on(gpu.clone(), options(true));
    scene(&mut harness, None);
    let (texture, material) = material(&mut harness);
    let id = material.id.clone();
    harness.apply(vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::DefineMaterial { material },
        static_mesh(
            "mesh/sampled-card",
            box_mesh([-0.02, 0.2, -0.6], [0.02, 1.4, 0.6], |_| 0),
            &id,
        ),
        instance(
            CARD,
            None,
            "mesh/sampled-card",
            transform([1.5, 0.0, -6.0], 0.0, [1.0; 3]),
        ),
    ]);
    frame(&mut harness);
    shadowed(&frame(&mut harness))[1]
}

/// A mask reads as its material does: a clamped texture holds its edge past
/// 1, and a voxel surface's mask tests its own alpha rather than casting
/// whole. `none` is the right half's shadow without a card.
fn masks_sample_as_their_materials_do(gpu: &Gpu, none: usize) {
    // Opaque then clear: repeated, 1.25 would land on the opaque texel.
    let clamped = card_shadow(gpu, |harness| {
        let texture = harness.resources.texture(
            "texture/clamped",
            2,
            2,
            &[[255, 255, 255, 255], [255, 255, 255, 0]]
                .concat()
                .repeat(2),
            TextureWrap::Clamp,
        );
        let material = RenderMaterialDescriptor {
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            double_sided: true,
            texture_transform: Some(MaterialTextureTransformDescriptor {
                scale: [1.0, 1.0],
                offset: [1.25, 0.0],
            }),
            ..material("material/clamped", [0.9; 4], Some("texture/clamped"))
        };
        (texture, material)
    });
    assert!(
        clamped.abs_diff(none) < 20,
        "a clamped clear edge casts nothing: {clamped} vs {none}"
    );

    let voxel = |alpha: u8| {
        card_shadow(gpu, |harness| {
            let texture = harness.resources.texture(
                "texture/voxel",
                2,
                2,
                &[255, 255, 255, alpha].repeat(4),
                TextureWrap::Repeat,
            );
            let surface = VoxelSurfaceDescriptor {
                schema_version: 1,
                filter: TextureFilter::Nearest,
                wrap: TextureWrap::Repeat,
                alpha_mode: VoxelSurfaceAlphaModeDescriptor::Mask { cutoff: 0.5 },
                mapping: VoxelSurfaceMappingDescriptor::Repeat {
                    texture: texture.id.clone(),
                    texture_version: texture.version,
                    texture_identity: texture.identity.clone().expect("admitted"),
                    tile_scale_cells: [1.0, 1.0],
                    tile_origin_cells: [0.0, 0.0],
                },
            };
            let material = RenderMaterialDescriptor {
                double_sided: true,
                voxel_surface: Some(surface),
                ..material("material/voxel", [0.9; 4], Some("texture/voxel"))
            };
            (texture, material)
        })
    };
    let (clear, opaque) = (voxel(0), voxel(255));
    assert!(
        clear.abs_diff(none) < 20,
        "a clear voxel surface casts nothing: {clear} vs {none}"
    );
    assert!(
        opaque > none + 200,
        "an opaque one casts: {opaque} vs {none}"
    );
}

/// A glass slab half way up the box catches its shadow: the mask holds the
/// ground below it, so its fragments trace for themselves.
fn blended_parts_trace_their_own_shadow(gpu: &Gpu) {
    let render = |ray_traced: bool| {
        let mut harness = Harness::on(gpu.clone(), options(ray_traced));
        scene(&mut harness, None);
        harness.apply(vec![
            RenderDiff::DefineMaterial {
                material: RenderMaterialDescriptor {
                    alpha_mode: MaterialAlphaModeDescriptor::Blend,
                    ..material("material/glass", [0.8, 0.8, 0.8, 0.95], None)
                },
            },
            static_mesh(
                "mesh/glass",
                box_mesh([-1.0, 0.5, -7.0], [1.0, 0.52, -5.0], |_| 0),
                "material/glass",
            ),
            instance(
                GLASS,
                None,
                "mesh/glass",
                transform([0.0; 3], 0.0, [1.0; 3]),
            ),
        ]);
        frame(&mut harness);
        let [left, right] = shadowed(&frame(&mut harness));
        left + right
    };
    near(render(true), render(false), "the shadow on the glass");
}

/// A view over the right half of its target draws the shadows its cascades
/// draw: the mask finds each surface within the viewport.
fn a_view_of_part_of_its_target_finds_its_surfaces(gpu: &Gpu) {
    let render = |ray_traced: bool| {
        let mut harness = Harness::on(gpu.clone(), options(ray_traced));
        scene(&mut harness, None);
        let mut view = composition_of(camera([0.0, 4.0, 0.0], 0.0, -40.0));
        view.views[0].viewport = RendererViewport {
            x: 0.5,
            y: 0.0,
            width: 0.5,
            height: 1.0,
        };
        harness.renderer.set_view_composition(&view, 0.0);
        harness
            .renderer
            .render_view_composition(&harness.target, 0.0);
        harness
            .renderer
            .render_view_composition(&harness.target, 0.0);
        harness.target.read_rgba(&harness.gpu)
    };
    let dark = |rgba: &[u8]| -> Vec<bool> {
        let luma = |pixel: &[u8; 4]| pixel[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
        let pixels = rgba.as_chunks::<4>().0;
        let lit = pixels.iter().map(luma).max().unwrap_or(0);
        // The view's half: the other is left dark.
        pixels
            .iter()
            .enumerate()
            .filter(|(index, _)| *index as u32 % WIDTH >= WIDTH / 2)
            .map(|(_, pixel)| luma(pixel) * 2 < lit)
            .collect()
    };
    let (traced, cascades) = (dark(&render(true)), dark(&render(false)));
    let shadow = cascades.iter().filter(|dark| **dark).count();
    let apart = traced.iter().zip(&cascades).filter(|(a, b)| a != b).count();
    assert!(
        shadow > 200 && apart * 8 < shadow,
        "{apart} pixels differ of {shadow} in shadow"
    );
}

/// A sunlit floor seen at a shallow angle is as light in the picture's outer
/// rows and columns as beside them: the mask finds the surface's normal there
/// from the one neighbour the view holds.
fn a_sunlit_floor_is_lit_to_the_pictures_edges(gpu: &Gpu) {
    let mut harness = Harness::on(gpu.clone(), options(true));
    scene(&mut harness, None);
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(BOX),
    }]);
    for (height, pitch) in [(0.3, -34.0), (1.0, -34.0), (4.0, -50.0)] {
        // Turned both ways, for the floor to lean along the rows too.
        for yaw in [-20.0, 0.0, 35.0] {
            let view = camera([0.0, height, 0.0], yaw, pitch);
            harness.render(&view);
            let rgba = harness.render(&view).1;
            let level = |x: u32, y: u32| u32::from(pixel(&rgba, WIDTH, x, y)[1]);
            let lit = level(WIDTH / 2, HEIGHT / 2);
            assert!(lit > 100, "the floor is sunlit: {lit}");
            let columns = (0..HEIGHT).flat_map(|y| [(0, y), (WIDTH - 1, y)]);
            let rows = (0..WIDTH).flat_map(|x| [(x, 0), (x, HEIGHT - 1)]);
            let dark = columns
                .chain(rows)
                .filter(|&(x, y)| level(x, y) + 8 < lit)
                .count();
            assert_eq!(
                dark, 0,
                "dark pixels along the edges of the view from {height} m at {yaw} degrees"
            );
        }
    }
}

/// Under a temporal stage each ray leans within the sun's disc, so a wide
/// sun's shadow edge settles into shades between lit and shadowed; with
/// multisampling every ray aims at its centre and the edge stays hard.
fn a_temporal_stage_gathers_a_penumbra(gpu: &Gpu) {
    let edge = |antialiasing: Antialiasing, frames: usize| {
        let mut harness = Harness::on(gpu.clone(), options(true));
        scene(&mut harness, None);
        harness.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetAtmosphere {
                atmosphere: Some(AtmosphereDescriptor {
                    sun_radius_degrees: WIDE_SUN_DEGREES,
                    ..AtmosphereDescriptor::default()
                }),
            }),
            RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing,
                    shadows: true,
                    ray_traced_shadows: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            }),
        ]);
        let samples = harness.renderer.samples();
        harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
        let mut picture = frame(&mut harness);
        for _ in 1..frames {
            picture = frame(&mut harness);
        }
        between(&picture)
    };
    let (hard, soft) = (
        edge(Antialiasing::Msaa4, 2),
        edge(Antialiasing::Temporal, 64),
    );
    assert!(
        soft > hard * 2,
        "{soft} penumbra pixels under the temporal stage, {hard} with multisampling"
    );
}

/// A plank thinner than the 3 mm a ray starts clear of its surface still
/// casts its shadow, on the ground and on glass, as the reference has it: the
/// ray goes those 3 mm along its way to the sun, not up past the plank.
fn a_plank_on_the_ground_casts_its_shadow(gpu: &Gpu) {
    for on_glass in [false, true] {
        let mut harness = Harness::on(gpu.clone(), options(true));
        scene(&mut harness, None);
        // Glass nearer the ground would take the ground's shadow.
        let foot = if on_glass { 0.5 } else { 0.0 };
        harness.apply(vec![
            RenderDiff::Destroy {
                handle: RenderHandle::new(BOX),
            },
            RenderDiff::Destroy {
                handle: RenderHandle::new(SUN),
            },
            // Low, from the left: the plank's shadow is some 15 cm long.
            directional([1.0, -0.1, 0.0], true),
            RenderDiff::DefineMaterial {
                material: RenderMaterialDescriptor {
                    alpha_mode: MaterialAlphaModeDescriptor::Blend,
                    ..material("material/glass", [0.8, 0.8, 0.8, 0.95], None)
                },
            },
            static_mesh(
                "mesh/plank",
                box_mesh([-0.3, foot, -1.4], [-0.2, foot + 0.015, -0.6], |_| 0),
                "material/ground",
            ),
            instance(CARD, None, "mesh/plank", transform([0.0; 3], 0.0, [1.0; 3])),
        ]);
        if on_glass {
            harness.apply(vec![
                static_mesh(
                    "mesh/glass",
                    box_mesh([-1.0, foot - 0.01, -2.0], [1.0, foot, 0.0], |_| 0),
                    "material/glass",
                ),
                instance(
                    GLASS,
                    None,
                    "mesh/glass",
                    transform([0.0; 3], 0.0, [1.0; 3]),
                ),
            ]);
        }
        let view = camera([0.0, f64::from(foot) + 1.0, -1.0], 0.0, -90.0);
        harness.render(&view);
        // Across the plank's shadow and the lit ground past it.
        let row = harness.world_light(&view);
        let at = |x: u32| row[((HEIGHT / 2) * WIDTH + x) as usize][1];
        let lit = at(WIDTH - 20);
        let shadow = (WIDTH / 2 - 30..WIDTH / 2)
            .filter(|&x| at(x) < 0.75 * lit)
            .count();
        // 15 cm at 156 pixels a metre, less what the start is still above
        // the surface.
        assert!(
            (14..=26).contains(&shadow),
            "a plank's shadow is {shadow} pixels long (on glass: {on_glass})"
        );
    }
}

/// Pixels of the left half (the box's shadow) in the middle of the range
/// from the darkest to the brightest there.
fn between(rgba: &[u8]) -> usize {
    let luma = |pixel: &[u8; 4]| u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]);
    let left: Vec<u32> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(index, _)| (*index as u32 % WIDTH) < WIDTH / 2)
        .map(|(_, pixel)| luma(pixel))
        .collect();
    let (low, high) = (
        left.iter().copied().min().unwrap_or(0),
        left.iter().copied().max().unwrap_or(0),
    );
    let range = high - low;
    left.iter()
        .filter(|luma| (low + range / 4..high - range / 4).contains(luma))
        .count()
}

/// A device made without ray queries refuses the setting and keeps the
/// sun's cascades.
fn refused_without_ray_queries() {
    let gpu = support::gpu();
    let mut harness = Harness::on(gpu, options(true));
    scene(&mut harness, None);
    frame(&mut harness);
    let readout = harness.renderer.settings_readout();
    assert_eq!(
        readout.ray_traced_shadows,
        Some(SettingRefusal::NoRayQueries)
    );
    assert!(
        readout.ray_queries_after_restart,
        "the GPU traced them above: they draw after a restart"
    );
    assert!(
        harness.renderer.shadow_report().layers > 0,
        "the cascades draw"
    );
    let [box_shadow, _] = shadowed(&frame(&mut harness));
    assert!(box_shadow > 200, "the box casts: {box_shadow}");
}

/// `quads` masked leaves side by side at `height`, facing up; with product
/// data they draw a product shader's variant of its own.
fn leaves(quads: u32, height: f32, product_data: bool) -> MeshPayloadDescriptor {
    let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for quad in 0..quads {
        let left = quad as f32 / quads as f32 - 0.5;
        let right = left + 1.0 / quads as f32;
        for [x, z] in [[left, 0.5], [right, 0.5], [right, -0.5], [left, -0.5]] {
            positions.extend([x, height, z]);
            uvs.extend([x + 0.5, z + 0.5]);
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|corner| quad * 4 + corner));
    }
    let normals = [0.0, 1.0, 0.0].repeat(quads as usize * 4);
    let groups = [(0, quads * 6)];
    let mut mesh = payload(positions, normals, uvs, indices, &groups);
    mesh.product_data = product_data.then(|| vec![0.0; quads as usize * 16].into());
    mesh
}

/// A masked mesh defined again while some of what draws it waits for a
/// variant, so its old and its new version are drawn together: rays meet
/// each part's own version, whether the new one has as many triangles or
/// far more, every other mask still lets the sun through, nothing is built
/// again while both draw, and the old version's structure goes with its
/// last part.
#[test]
fn both_versions_of_a_mesh_defined_again_are_traced_while_a_part_waits_for_the_new_one() {
    const PLAIN: [u64; 3] = [10, 12, 14];
    const WAITING: [u64; 2] = [11, 13];
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    for quads in [4, 6000] {
        let mut harness = Harness::on(gpu.clone(), options(true));
        // A clear card in view, which casts nothing while its mask is read.
        scene(&mut harness, Some([0, 0]));
        let masked = |id: &str| RenderMaterialDescriptor {
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            double_sided: true,
            ..material(id, [0.9, 0.9, 0.9, 1.0], Some("texture/card"))
        };
        let mut shaded = masked("material/shaded-leaves");
        shaded.shader = Some(MaterialShaderDescriptor {
            shader: "shader/leaves".to_owned(),
            parameters: Default::default(),
            textures: [None, None],
            displacement_bound: 0.0,
            skinned: false,
        });
        harness.apply(vec![
            RenderDiff::DefineShader {
                shader: ShaderDescriptor {
                    id: "shader/leaves".to_owned(),
                    path: "shaders/leaves.wgsl".to_owned(),
                    source: "#import rusty::types::Surface
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    return finish(surface.base, surface.world_position);
}
"
                    .to_owned(),
                    keywords: Vec::new(),
                },
            },
            RenderDiff::DefineMaterial {
                material: masked("material/leaves"),
            },
            RenderDiff::DefineMaterial { material: shaded },
            static_mesh("mesh/leaves", leaves(4, 1.0, false), "material/leaves"),
        ]);
        // Behind the camera, those that will wait between those that won't.
        let place = |node: u64| [(node as f32 - 12.0) * 2.0, 0.0, 6.0];
        for node in 10..15 {
            let mut op = instance(
                node,
                None,
                "mesh/leaves",
                transform(place(node), 0.0, [1.0; 3]),
            );
            if let RenderDiff::CreateStaticMeshInstance { instance, .. } = &mut op {
                if WAITING.contains(&node) {
                    instance.material_overrides = vec![MeshMaterialSlot {
                        slot: 0,
                        material: "material/shaded-leaves".to_owned(),
                    }];
                }
            }
            harness.apply(vec![op]);
        }
        frame(&mut harness);
        let before = frame(&mut harness);
        let built = ray_scene_readout(&harness.renderer);

        harness.settle = false;
        harness.apply(vec![static_mesh(
            "mesh/leaves",
            leaves(quads, 2.0, true),
            "material/leaves",
        )]);
        assert!(harness.renderer.preparation_readout().pending > 0);
        frame(&mut harness);
        let both = frame(&mut harness);
        let heights = |harness: &mut Harness| {
            let rays: Vec<ProbeRay> = (10..15)
                .map(|node| {
                    let [x, _, z] = place(node);
                    ProbeRay {
                        // Off the seams between the quads.
                        origin: [x + 0.10007, 5.0, z + 0.1],
                        direction: [0.0, -1.0, 0.0],
                        reach: 10.0,
                        mask: 0xff,
                    }
                })
                .collect();
            let hits = harness.renderer.trace_rays(&rays);
            hits.into_iter()
                .map(|hit| (5.0 - hit.expect("the leaves").distance).round())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            heights(&mut harness),
            [2.0, 1.0, 2.0, 1.0, 2.0],
            "{quads} quads: each part's own version"
        );
        assert_eq!(
            differing_pixels(&before, &both),
            0,
            "{quads} quads: every mask is read as it was"
        );
        let together = ray_scene_readout(&harness.renderer);
        assert_eq!(together.blases, built.blases + 1, "{quads} quads");
        assert_eq!(together.blas_builds, built.blas_builds + 1, "{quads} quads");
        for step in 1..4 {
            harness.apply(vec![RenderDiff::Update {
                handle: RenderHandle::new(PLAIN[0]),
                transform: Some(transform(
                    [place(PLAIN[0])[0], 0.0, 6.0 + step as f32 * 0.1],
                    0.0,
                    [1.0; 3],
                )),
                material: None,
                visible: None,
                metadata: None,
            }]);
            assert_eq!(differing_pixels(&before, &frame(&mut harness)), 0);
        }
        assert_eq!(
            ray_scene_readout(&harness.renderer).blas_builds,
            together.blas_builds,
            "{quads} quads: neither version is built again"
        );

        assert!(harness.renderer.settle_prepared().is_empty());
        frame(&mut harness);
        assert_eq!(differing_pixels(&before, &frame(&mut harness)), 0);
        assert_eq!(heights(&mut harness), [2.0; 5], "{quads} quads");
        assert_eq!(
            ray_scene_readout(&harness.renderer).blases,
            built.blases,
            "{quads} quads: the old version is gone"
        );
    }
}

/// A frame lists again only what was written, added or removed: a part that
/// moves and a mesh replaced in every frame leave the other parts and the
/// scattered copies' tables alone, and rays and masks follow both. What has
/// come, gone, moved and changed its look by then casts as it does when all
/// of it is listed anew.
#[test]
fn only_what_changes_is_listed_again() {
    const GROVE: u64 = 9;
    const PATCH: u64 = 10;
    const FLAG: u64 = 20;
    const GUEST: u64 = 21;
    const CROWD: std::ops::Range<u64> = 1000..1200;
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let mut harness = Harness::on(gpu.clone(), options(true));
    scene(&mut harness, Some([0, 255]));
    let masked = |id: &str, cutoff: f32, texture: &str| RenderMaterialDescriptor {
        alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff },
        double_sided: true,
        ..material(id, [0.9, 0.9, 0.9, 1.0], Some(texture))
    };
    let texture = harness.resources.texture(
        "texture/stripes",
        2,
        2,
        &[[255; 4], [255, 255, 255, 100]].concat().repeat(2),
        TextureWrap::Clamp,
    );
    let copies = (0..40).map(|at| ScatterInstance {
        translation: [(at % 10) as f32 - 5.0, 0.0, -8.0 - (at / 10) as f32],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: 0.5,
        tint: [1.0; 3],
        rank: 0.5,
    });
    harness.apply(vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::DefineMaterial {
            material: masked("material/stripes", 0.5, "texture/stripes"),
        },
        static_mesh("mesh/leaves", leaves(4, 1.0, false), "material/stripes"),
        RenderDiff::Create {
            handle: RenderHandle::new(GROVE),
            parent: None,
            node: RenderNode::new(Geometry::Group),
        },
        RenderDiff::CreateScatterPatch {
            handle: RenderHandle::new(PATCH),
            parent: Some(RenderHandle::new(GROVE)),
            patch: ScatterPatchDescriptor {
                asset: "mesh/leaves".to_owned(),
                material_overrides: Vec::new(),
                instances: copies.collect(),
                fade: ScatterFade::default(),
                shadow_casting: ShadowCasting::Cast,
                lods: Vec::new(),
                lod_band: 0.0,
                lod_size_band: 0.0,
                casters: Vec::new(),
                thinning: Default::default(),
            },
        },
        RenderDiff::Create {
            handle: RenderHandle::new(FLAG),
            parent: None,
            node: RenderNode::new(Geometry::Cube),
        },
    ]);
    let update = |node: u64, at: Option<[f32; 3]>, visible: Option<bool>| RenderDiff::Update {
        handle: RenderHandle::new(node),
        transform: at.map(|at| transform(at, 0.0, [1.0; 3])),
        material: None,
        visible,
        metadata: None,
    };
    let flag = |step: usize| {
        let lift = step as f32 * 0.02;
        RenderDiff::ReplaceMeshPayload {
            handle: RenderHandle::new(FLAG),
            payload: box_mesh([-3.0, 0.5 + lift, -5.0], [-2.9, 1.5 + lift, -4.0], |_| 0),
        }
    };
    let card = |step: usize| update(CARD, Some([1.5, 0.0, -6.0 + step as f32 * 0.05]), None);
    // The builds and compactions change the tables until they are done.
    for step in 0..6 {
        harness.apply(vec![flag(step), card(step)]);
        frame(&mut harness);
    }
    let settled = ray_scene_readout(&harness.renderer);
    assert_eq!(settled.copies_in_reach, 40, "{settled:?}");
    for step in 6..16 {
        harness.apply(vec![flag(step), card(step)]);
        frame(&mut harness);
        let readout = ray_scene_readout(&harness.renderer);
        assert!((1..=4).contains(&readout.parts_listed), "{readout:?}");
        assert_eq!(readout.run_tables, settled.run_tables, "{readout:?}");
        let hits =
            harness
                .renderer
                .trace_rays(
                    &[[1.5, -6.0 + step as f32 * 0.05], [-2.95, -4.5]].map(|[x, z]| ProbeRay {
                        origin: [x, 5.0, z],
                        direction: [0.0, -1.0, 0.0],
                        reach: 10.0,
                        mask: 0xff,
                    }),
                );
        let tops: Vec<_> = (hits.iter())
            .map(|hit| hit.map(|hit| 5.0 - hit.distance))
            .collect();
        let wanted = [1.4, 1.5 + step as f32 * 0.02];
        for (top, wanted) in tops.iter().zip(wanted) {
            let top = top.expect("met");
            assert!(
                (top - wanted).abs() < 1e-3,
                "step {step}: {top} for {wanted}"
            );
        }
    }
    let still = {
        frame(&mut harness);
        ray_scene_readout(&harness.renderer)
    };
    assert_eq!(still.parts_listed, 0, "{still:?}");

    // More parts than there are rows for: the rows move to a larger buffer,
    // and nothing is laid out again.
    harness.apply(
        CROWD
            .map(|node| {
                let at = (node - CROWD.start) as f32;
                let place = [at % 20.0 * 0.6 - 6.0, 0.0, -14.0 - (at / 20.0).floor()];
                let place = transform(place, 0.0, [1.0; 3]);
                instance(node, None, "mesh/leaves", place)
            })
            .collect(),
    );
    frame(&mut harness);
    let crowded = ray_scene_readout(&harness.renderer);
    assert!(
        crowded.parts_listed >= 200 && crowded.full_layouts == still.full_layouts,
        "{crowded:?}"
    );

    // As it is, and with every part listed anew.
    let compared = |harness: &mut Harness, what: &str| {
        for _ in 0..3 {
            frame(harness);
        }
        let as_changed = frame(harness);
        for triangles in [true, false] {
            harness.renderer.set_ray_terrain_triangles(triangles);
            frame(harness);
        }
        let readout = ray_scene_readout(&harness.renderer);
        assert!(readout.parts_listed > 4, "{readout:?}");
        assert_eq!(differing_pixels(&as_changed, &frame(harness)), 0, "{what}");
        as_changed
    };
    let mut looks = vec![compared(&mut harness, "after the moves")];
    let mut change = |what: &str, ops: Vec<RenderDiff>| {
        harness.apply(ops);
        looks.push(compared(&mut harness, what));
    };
    change(
        "another cutoff lets no sun through",
        vec![RenderDiff::DefineMaterial {
            material: masked("material/stripes", 0.2, "texture/stripes"),
        }],
    );
    change("the copies hidden", vec![update(GROVE, None, Some(false))]);
    change(
        "a guest where the card was",
        vec![
            RenderDiff::Destroy {
                handle: RenderHandle::new(CARD),
            },
            instance(
                GUEST,
                None,
                "mesh/leaves",
                transform([1.5, 0.0, -5.0], 0.0, [1.0; 3]),
            ),
            update(GROVE, None, Some(true)),
        ],
    );
    change(
        "the copies' mesh another",
        vec![static_mesh(
            "mesh/leaves",
            leaves(8, 1.4, false),
            "material/card",
        )],
    );
    for (at, pair) in looks.windows(2).enumerate() {
        assert_ne!(differing_pixels(&pair[0], &pair[1]), 0, "change {at} shows");
    }
}

/// A texture more than there are slots: the part without one casts whole,
/// and moving it lays out nothing but its own row. It gets the first slot
/// that nothing uses any more.
#[test]
fn a_part_without_a_texture_slot_moves_alone_and_takes_a_slot_that_falls_free() {
    // `ray_shadows::RAY_TEXTURES`.
    const SLOTS: u64 = 256;
    const FIRST: u64 = 1000;
    // Draws the first one's texture too.
    const TWIN: u64 = FIRST + SLOTS;
    const LAST: u64 = FIRST + SLOTS + 1;
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let mut harness = Harness::on(gpu.clone(), options(true));
    scene(&mut harness, None);
    let place = |node: u64, step: usize| match node {
        // Over the ground in view, and the others behind the camera.
        LAST => [1.5, 0.0, -6.0 + step as f32 * 0.05],
        _ => [((node - FIRST) % 16) as f32 * 2.0 - 16.0, 0.0, 6.0],
    };
    let mut ops = vec![static_mesh(
        "mesh/leaves",
        leaves(1, 1.0, false),
        "material/ground",
    )];
    for node in FIRST..=LAST {
        let id = if node == TWIN { FIRST } else { node };
        let (texture, material) = (format!("texture/{id}"), format!("material/{id}"));
        if node != TWIN {
            // Clear all over, so a card whose texture is read casts nothing.
            let texture =
                harness
                    .resources
                    .texture(&texture, 1, 1, &[255, 255, 255, 0], TextureWrap::Clamp);
            ops.push(RenderDiff::DefineTexture { texture });
        }
        ops.push(RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
                double_sided: true,
                ..self::material(&material, [0.9, 0.9, 0.9, 1.0], Some(&texture))
            },
        });
        let mut op = instance(
            node,
            None,
            "mesh/leaves",
            transform(place(node, 0), 0.0, [1.0; 3]),
        );
        if let RenderDiff::CreateStaticMeshInstance { instance, .. } = &mut op {
            instance.material_overrides = vec![MeshMaterialSlot { slot: 0, material }];
        }
        ops.push(op);
    }
    harness.apply(ops);
    for _ in 0..6 {
        frame(&mut harness);
    }
    let laid_out = ray_scene_readout(&harness.renderer).full_layouts;
    let mut whole = 0;
    for step in 1..6 {
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(LAST),
            transform: Some(transform(place(LAST, step), 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }]);
        whole = shadowed(&frame(&mut harness))[1];
        let readout = ray_scene_readout(&harness.renderer);
        assert_eq!(readout.full_layouts, laid_out, "step {step}: {readout:?}");
        assert!(whole > 200, "step {step}: it casts whole: {whole}");
    }
    let mut without = |node: u64| {
        harness.apply(vec![RenderDiff::Destroy {
            handle: RenderHandle::new(node),
        }]);
        let cast = shadowed(&frame(&mut harness))[1];
        (ray_scene_readout(&harness.renderer).full_layouts, cast)
    };
    assert_eq!(
        without(TWIN),
        (laid_out, whole),
        "its texture is still used"
    );
    let (again, cast) = without(FIRST);
    assert_eq!(again, laid_out + 1, "a slot fell free");
    assert!(cast < 20, "its texture is read now: {cast}");
}

#[test]
fn mist_under_a_roof_takes_no_traced_sun_and_mist_in_the_open_all_of_it() {
    let (_turn, gpu) = ray_gpu();
    let render = |traced: bool, intent: LightShadowIntent, roofed: bool| {
        let mut options = options(traced);
        options.settings.volumetric_fog = VolumetricFogQuality::Low;
        let mut harness = Harness::on(gpu.clone(), options);
        let mut sun = sun();
        if let RenderDiff::CreateLight {
            light: LightDescriptor::Directional { shadow_intent, .. },
            ..
        } = &mut sun
        {
            *shadow_intent = intent;
        }
        // The roof is the ground again, over the camera and all it sees.
        let roof = instance(
            BOX,
            None,
            "mesh/ground",
            transform([0.0, 12.0, 0.0], 0.0, [1.0; 3]),
        );
        harness.apply(vec![
            RenderDiff::DefineMaterial {
                material: material("material/ground", [0.4, 0.4, 0.4, 1.0], None),
            },
            static_mesh(
                "mesh/ground",
                box_mesh([-60.0, -1.0, -60.0], [60.0, 0.0, 60.0], |_| 0),
                "material/ground",
            ),
            instance(
                GROUND,
                None,
                "mesh/ground",
                transform([0.0; 3], 0.0, [1.0; 3]),
            ),
            sun,
            RenderDiff::Environment(EnvironmentOp::SetVolumetricFog {
                fog: VolumetricFogDescriptor {
                    density: 0.05,
                    albedo: [0.9; 3],
                    anisotropy: 0.0,
                    base_height: 0.0,
                    falloff_height: 0.0,
                    distance: 60.0,
                    ambient: 1.0,
                },
            }),
        ]);
        if roofed {
            harness.apply(vec![roof]);
        }
        frame(&mut harness);
        let image = frame(&mut harness);
        let refusal = harness.renderer.settings_readout().volumetric_fog;
        (refusal, luminance(&image, 0..HEIGHT, 0..WIDTH))
    };
    let (refusal, open) = render(true, LightShadowIntent::Requested, false);
    if refusal.is_some() {
        return; // a software adapter
    }
    let (_, bare) = render(true, LightShadowIntent::Disabled, false);
    assert!(
        (open - bare).abs() < 1.0,
        "in the open {open:.2}, with a sun that casts nothing {bare:.2}"
    );
    let (_, roofed) = render(true, LightShadowIntent::Requested, true);
    let (_, mapped) = render(false, LightShadowIntent::Requested, true);
    assert!(
        roofed * 4.0 < open && (roofed - mapped).abs() < 2.0,
        "under the roof {roofed:.2}, with maps {mapped:.2}, in the open {open:.2}"
    );
}

/// An emitter of one still white particle the scene lights, a metre wide.
fn lit_particle(visual: ParticleVisual, position: [f32; 3]) -> ParticleEmitterDescriptor {
    ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World { position },
        visual,
        size_mode: ParticleSizeMode::World,
        blend: ParticleBlendMode::Alpha,
        softness_metres: 0.0,
        lit: true,
        rate_per_second: 0.0,
        burst_count: 1,
        lifetime_seconds: [1000.0; 2],
        velocity_min: [0.0; 3],
        velocity_max: [0.0; 3],
        acceleration: [0.0; 3],
        size_curve: vec![ParticleScalarKey {
            age: 0.0,
            value: 1.0,
        }],
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: [1.0; 4],
        }],
        flipbook_frames_per_second: 0.0,
        seed: 5,
        max_particles: 1,
        visible: true,
        collision: None,
        backdrop: false,
        motion: Default::default(),
    }
}

#[test]
fn lit_particles_take_the_traced_suns_shadow() {
    let (_turn, gpu) = ray_gpu();
    // The luminance of the left and right half of a billboard, and of a cube
    // beside it, under a slab that reaches from the left to `edge`: nothing
    // under the whole of it.
    let render = |traced: bool, edge: Option<f32>| {
        let mut harness = Harness::on(gpu.clone(), options(traced));
        let mut ops = vec![
            RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
                color: [0.0, 0.0, 0.0, 1.0],
            }),
            RenderDiff::DefineMaterial {
                material: material("material/slab", [0.0, 0.0, 0.0, 1.0], None),
            },
            sun(),
        ];
        // Somewhere out of the way without it: rays need a scene.
        let edge = edge.unwrap_or(-60.0);
        ops.extend([
            static_mesh(
                "mesh/slab",
                box_mesh([edge - 40.0, 4.0, -8.0], [edge, 4.02, 0.0], |_| 0),
                "material/slab",
            ),
            instance(BOX, None, "mesh/slab", transform([0.0; 3], 0.0, [1.0; 3])),
        ]);
        let (texture, identity) = harness.resources.define_texture(
            "texture/white",
            2,
            2,
            &[255; 16],
            TextureFilter::Nearest,
        );
        let sprite = ParticleSpriteRef {
            asset: "texture/white".to_owned(),
            identity,
            frame_count: 1,
        };
        ops.push(texture);
        harness.apply(ops);
        let emitters = [
            lit_particle(ParticleVisual::Billboard { sprite }, [-0.7, 1.0, -4.0]),
            lit_particle(ParticleVisual::Cube, [0.9, -0.6, -4.0]),
        ];
        let ops = (1..)
            .zip(emitters)
            .map(|(at, descriptor)| PresentationOp::Particle {
                meta: PresentationOpMeta::new(at),
                op: ParticleProjectionOp::Create {
                    handle: ParticleEmitterHandle::new(u64::from(at)),
                    descriptor,
                },
            });
        let issues = harness.apply_presentation(PresentationFrameDiff::from_ops(ops.collect()));
        assert!(issues.is_empty(), "{issues:?}");
        harness.renderer.advance_effects(0.01, NO_ENTITIES);
        let eye = camera([0.0, 1.0, 0.0], 0.0, 0.0);
        harness.render(&eye);
        let image = harness.render(&eye).1;
        keep("lit-particles", &image);
        let refused = harness.renderer.settings_readout().ray_traced_shadows;
        // Metres at 4 m from the camera: the billboard's sides, and the top of
        // the cube, which the sun lights and the camera looks down on.
        let metre = HEIGHT as f32 / (2.0 * 4.0 * 30f32.to_radians().tan());
        let column = |x: f32| (WIDTH as f32 / 2.0 + x * metre) as u32;
        let row = |down: f32| (HEIGHT as f32 / 2.0 + down * metre) as u32;
        let of = |left: f32, right: f32, top: f32, bottom: f32| {
            luminance(&image, row(top)..row(bottom), column(left)..column(right))
        };
        (
            refused,
            [
                of(-1.15, -0.95, -0.3, 0.3),
                of(-0.45, -0.25, -0.3, 0.3),
                of(0.8, 1.0, 1.03, 1.18),
            ],
        )
    };
    let (refused, open) = render(true, None);
    if refused.is_some() {
        return; // a software adapter
    }
    let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 4.0);
    let (_, open_mapped) = render(false, None);
    assert!(
        open.iter().all(|lit| *lit > 40.0) && near(open, open_mapped),
        "in the open {open:?}, with maps {open_mapped:?}"
    );
    let (_, under) = render(true, Some(20.0));
    let (_, under_mapped) = render(false, Some(20.0));
    assert!(
        under.iter().all(|lit| *lit < 4.0) && near(under, under_mapped),
        "under the slab {under:?}, with maps {under_mapped:?}"
    );
    // Its shadow's edge falls through the billboard's middle.
    let (_, [left, right, cube]) = render(true, Some(-3.1));
    assert!(
        left * 2.0 < right && right > open[1] * 0.7 && (cube - open[2]).abs() < 4.0,
        "half under it {left:.1}, {right:.1} and a cube {cube:.1}, in the open {open:?}"
    );
}

/// What the test below stands side by side, a metre apart.
const LIT_THINGS: [&str; 8] = [
    "a sprite",
    "a masked sprite",
    "a soft sprite",
    "a rig",
    "a rig on a grid",
    "a figure",
    "a figure on a grid",
    "a sprite batch",
];

/// White things that face the camera, their middles at `LIT_THINGS`' places,
/// 5 m before it, lit by the scene.
fn lit_things(harness: &mut Harness) -> Vec<RenderDiff> {
    let place = |at: usize| {
        let x = at as f32 - (LIT_THINGS.len() - 1) as f32 / 2.0;
        transform([x, 1.0, -5.0], 0.0, [1.0; 3])
    };
    let handle = |at: usize| RenderHandle::new(at as u64 + 10);
    let (texture, _) =
        harness
            .resources
            .define_texture("texture/white", 2, 2, &[255; 16], TextureFilter::Nearest);
    let flat = SpriteMaterialDescriptor {
        lighting: SpriteLightingMode::Synthetic,
        normal_strength: 0.0,
        ..Default::default()
    };
    let mut ops = vec![
        texture,
        RenderDiff::DefineSpriteAtlas {
            atlas: SpriteAtlasDescriptor {
                id: "sprite/white".to_owned(),
                texture: "texture/white".to_owned(),
                frames: vec![SpriteFrameRect {
                    frame: 0,
                    uv_min: [0.0; 2],
                    uv_max: [1.0; 2],
                    size: None,
                }],
            },
        },
    ];
    let masked = SpriteAlphaMode::Mask { cutoff: 0.5 };
    for (at, alpha, softness_metres) in [
        (0, SpriteAlphaMode::Blend, 0.0),
        (1, masked, 0.0),
        (2, SpriteAlphaMode::Blend, 0.2),
        (7, SpriteAlphaMode::Blend, 0.0),
    ] {
        let sprite = SpriteInstanceDescriptor {
            asset: "sprite/white".to_owned(),
            frame: 0,
            pivot: [0.5, 0.5],
            size: [0.7, 0.7],
            size_mode: SpriteSizeMode::World,
            billboard: BillboardMode::None,
            tint: [1.0; 4],
            render_order: 0,
            depth: SpriteDepthPolicy::Default,
            layer: RenderLayer::Scene,
            viewport_placement: None,
            shading: SpriteShading::Unlit,
            material: SpriteMaterialDescriptor {
                alpha,
                softness_metres,
                ..flat.clone()
            },
            visible: true,
            transform: place(at),
            attachment: SpriteAttachment::default(),
            metadata: RenderMetadata::default(),
        };
        ops.push(if at == 7 {
            RenderDiff::CreateSpriteBatch {
                handle: handle(at),
                parent: None,
                batch: SpriteBatchDescriptor {
                    sprite,
                    instances: vec![SpriteBatchInstance {
                        position: [0.0; 3],
                        scale: 0.7,
                        frame: 0,
                    }]
                    .into(),
                },
            }
        } else {
            RenderDiff::CreateSprite {
                handle: handle(at),
                parent: None,
                sprite,
            }
        });
    }
    ops.push(RenderDiff::DefinePartsRig {
        asset: PartsRigAsset {
            id: "rig/white".to_owned(),
            pages: vec![PartsRigPage {
                texture: "texture/white".to_owned(),
                premultiplied: false,
                detail: None,
            }],
            drawables: vec![PartsRigDrawable {
                page: 0,
                uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                triangles: vec![0, 1, 2, 2, 3, 0],
            }]
            .into(),
            figure: [0.0; 4],
        },
    });
    for (at, pixel_grid) in [(3, 0), (4, 4)] {
        ops.extend([
            RenderDiff::CreatePartsRig {
                handle: handle(at),
                parent: None,
                rig: PartsRigInstanceDescriptor {
                    views: vec![PartsRigView {
                        asset: "rig/white".to_owned(),
                        heading: 0.0,
                        mirror: false,
                    }],
                    scale: 1.0,
                    size_mode: SpriteSizeMode::World,
                    billboard: BillboardMode::None,
                    tint: [1.0; 4],
                    render_order: 0,
                    depth: SpriteDepthPolicy::Default,
                    layer: RenderLayer::Scene,
                    material: SpriteMaterialDescriptor {
                        alpha: masked,
                        ..flat.clone()
                    },
                    texel_snap: 0.0,
                    figure_dome: false,
                    pixel_grid,
                    pixel_coverage: 0.5,
                    palette: Vec::new(),
                    pose_rate: 0.0,
                    viewport_placement: None,
                    visible: true,
                    transform: place(at),
                    metadata: RenderMetadata::default(),
                },
            },
            RenderDiff::SetPartsRigPose {
                handle: handle(at),
                view: 0,
                pose: PartsRigPose {
                    seconds: 0.0,
                    pieces: vec![PartsRigPiece {
                        drawable: 0,
                        clipped: None,
                        blend: PartsRigBlend::Normal,
                        color: [1.0; 4],
                        dark: [0.0; 3],
                    }]
                    .into(),
                    vertices: vec![[-0.35, -0.35], [0.35, -0.35], [0.35, 0.35], [-0.35, 0.35]]
                        .into(),
                    uvs: Default::default(),
                    triangles: Default::default(),
                },
            },
        ]);
    }
    let disc = Gaussian {
        scale: [0.25, 0.25, 0.005],
        ..Gaussian::round([0.0; 3], 0.25, [255; 4])
    };
    let asset = admit_bytes(harness, splat_glb(&[disc], [0.0; 3]));
    ops.push(RenderDiff::DefineAnimatedMesh {
        asset: asset.clone(),
    });
    for (at, pixel_grid) in [(5, 0), (6, 4)] {
        ops.push(RenderDiff::CreateAnimatedMeshInstance {
            handle: handle(at),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                splat: SplatAppearance {
                    lighting: SplatLighting::Lit,
                    light_floor: 0.0,
                    pixel_grid,
                    ..SplatAppearance::default()
                },
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                inspection: AnimatedMeshInspection::default(),
                asset: asset.asset.clone(),
                transform: place(at),
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        });
    }
    ops
}

/// A picture of `things` lit by the sun, under a slab or in the open, its
/// shadows traced or mapped, or in thin distance fog with a temporal stage;
/// none where the device traces none.
fn sunlit(
    gpu: &Gpu,
    (traced, slab, foggy): (bool, bool, bool),
    things: impl FnOnce(&mut Harness) -> Vec<RenderDiff>,
) -> Option<Vec<u8>> {
    let mut options = options(traced);
    if foggy {
        options.settings.antialiasing = Antialiasing::Temporal;
    }
    let mut harness = Harness::on(gpu.clone(), options);
    if foggy {
        harness.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, harness.renderer.samples());
    }
    // Somewhere out of the way: rays need a scene.
    let left = if slab { -20.0 } else { -90.0 };
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        RenderDiff::DefineMaterial {
            material: material("material/slab", [0.0, 0.0, 0.0, 1.0], None),
        },
        static_mesh(
            "mesh/slab",
            box_mesh([left, 5.0, -12.0], [left + 40.0, 5.02, 4.0], |_| 0),
            "material/slab",
        ),
        instance(BOX, None, "mesh/slab", transform([0.0; 3], 0.0, [1.0; 3])),
        // From behind the camera and above it.
        directional([0.3, -1.0, -0.7], true),
    ];
    ops.extend(
        foggy.then_some(RenderDiff::Environment(EnvironmentOp::SetFog {
            fog: Some(FogDescriptor::Exponential {
                color: [0.0; 3],
                density: 0.0005,
            }),
        })),
    );
    ops.extend(things(&mut harness));
    harness.apply(ops);
    let eye = camera([0.0, 1.0, 0.0], 0.0, 0.0);
    let mut last = Vec::new();
    for frame in 0..12 {
        harness.renderer.set_animation_time(f64::from(frame) / 60.0);
        last = harness.render(&eye).1;
    }
    let refused = harness.renderer.settings_readout().ray_traced_shadows;
    (!traced || refused.is_none()).then_some(last)
}

#[test]
fn sprites_rigs_and_figures_take_the_traced_suns_shadow() {
    let (_turn, gpu) = ray_gpu();
    let metre = HEIGHT as f32 / (2.0 * 5.0 * 30f32.to_radians().tan());
    let of = |traced: bool, slab: bool, foggy: bool| {
        let image = sunlit(&gpu, (traced, slab, foggy), lit_things)?;
        keep(&format!("lit-things-{traced}-{slab}-{foggy}"), &image);
        let row = HEIGHT / 2;
        Some(std::array::from_fn::<_, { LIT_THINGS.len() }, _>(|at| {
            let x = at as f32 - (LIT_THINGS.len() - 1) as f32 / 2.0;
            let column = (WIDTH as f32 / 2.0 + x * metre) as u32;
            luminance(&image, row - 4..row + 4, column - 4..column + 4)
        }))
    };
    if of(true, false, false).is_none() {
        return; // a software adapter
    }
    for foggy in [false, true] {
        let [[open, under], [open_mapped, under_mapped]] = [true, false]
            .map(|traced| [false, true].map(|slab| of(traced, slab, foggy).expect("drawn")));
        for (at, what) in LIT_THINGS.iter().enumerate() {
            assert!(
                open[at] > 40.0 && (open[at] - open_mapped[at]).abs() < 2.0,
                "{what} in the open: {}, with maps {}",
                open[at],
                open_mapped[at]
            );
            assert!(
                under[at] < 2.0 && (under[at] - under_mapped[at]).abs() < 2.0,
                "{what} under a slab: {}, with maps {}",
                under[at],
                under_mapped[at]
            );
        }
    }
}

#[test]
fn powder_smoke_takes_the_traced_suns_shadow() {
    let (_turn, gpu) = ray_gpu();
    let smoke = |_: &mut Harness| {
        vec![RenderDiff::Environment(EnvironmentOp::SetPowderSmoke {
            smoke: Some(PowderSmokeDescriptor {
                clouds: std::sync::Arc::new(SmokeClouds(vec![SmokeCloud {
                    at: [0.0, 1.0, -5.0],
                    hides: 4.0,
                    spread: [0.2, 0.2, 0.2, 0.0, 0.0, 0.0],
                    ground: -4.0,
                }])),
                billows: 0.0,
                ..PowderSmokeDescriptor::default()
            }),
        })]
    };
    let of = |traced: bool, slab: bool, foggy: bool| {
        let image = sunlit(&gpu, (traced, slab, foggy), smoke)?;
        keep(&format!("powder-{traced}-{slab}-{foggy}"), &image);
        let (row, column) = (HEIGHT / 2, WIDTH / 2);
        Some(luminance(&image, row - 8..row + 8, column - 8..column + 8))
    };
    if of(true, false, false).is_none() {
        return; // a software adapter
    }
    for foggy in [false, true] {
        let [[open, under], [open_mapped, under_mapped]] = [true, false]
            .map(|traced| [false, true].map(|slab| of(traced, slab, foggy).expect("drawn")));
        assert!(
            open > 40.0 && (open - open_mapped).abs() < 2.0,
            "in the open {open}, with maps {open_mapped}"
        );
        assert!(
            under < 2.0 && (under - under_mapped).abs() < 2.0,
            "under a slab {under}, with maps {under_mapped}"
        );
    }
}
