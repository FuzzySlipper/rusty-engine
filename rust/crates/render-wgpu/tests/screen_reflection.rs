//! Screen-space reflection on opaque materials (#11314): a material whose
//! `screen_reflection` roughness limit is above its roughness mirrors what
//! the view shows by the same march water takes, drawn after a copy of the
//! rest of the opaque pass so it never finds itself.

mod common;

use common::*;
use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::RendererOptions;

/// A dark floor under the eye and a glowing red wall beyond it, in a scene
/// with no light but the wall's; the floor is glossy (`roughness`) and
/// reflects up to `limit`.
fn wall_over_floor(
    reflections: ScreenReflectionsQuality,
    gpu_culling: bool,
    roughness: f32,
    limit: f32,
) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            screen_reflections: reflections,
            gpu_culling,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut ops = vec![RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [0.0, 0.0, 0.0, 1.0],
    })];
    let mut glossy = coloured_mesh("floor", floor(12.0), [0.05, 0.05, 0.05, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut glossy[0] {
        material.roughness = roughness;
        material.screen_reflection = limit;
    }
    ops.extend(glossy);
    let mut wall = coloured_mesh("wall", cube(), [1.0, 0.1, 0.1, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut wall[0] {
        material.emission_color = [1.0, 0.1, 0.1];
        material.emission_intensity = 3.0;
    }
    ops.extend(wall);
    ops.push(instance(
        1,
        None,
        "floor",
        transform([0.0, 0.0, -6.0], 0.0, 1.0),
    ));
    ops.push(instance(
        2,
        None,
        "wall",
        transform([0.0, 1.0, -9.0], 0.0, 2.0),
    ));
    harness.apply(ops);
    harness
}

fn eye() -> render_host_contracts::RendererCompositionCamera {
    camera("eye", [0.0, 1.0, 0.0], 0.0, -8.0)
}

/// The floor between the eye and the wall's foot, the lower middle.
const FLOOR: (std::ops::Range<u32>, std::ops::Range<u32>) =
    (WIDTH * 2 / 5..WIDTH * 3 / 5, HEIGHT * 3 / 5..HEIGHT * 4 / 5);

fn mean(frame: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> [f32; 3] {
    let mut sum = [0f32; 3];
    let mut count = 0.0;
    for y in y {
        for x in x.clone() {
            let pixel = pixel(frame, WIDTH, x, y);
            for channel in 0..3 {
                sum[channel] += f32::from(pixel[channel]);
            }
            count += 1.0;
        }
    }
    sum.map(|value| value / count)
}

/// The red in a region of the frame, less its green.
fn redness(frame: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> f32 {
    let [red, green, _] = mean(frame, x, y);
    red - green
}

/// The mean channel difference of two whole frames.
fn difference(a: &[u8], b: &[u8]) -> f64 {
    let total: u64 = a
        .iter()
        .zip(b)
        .enumerate()
        .filter(|(index, _)| index % 4 != 3)
        .map(|(_, (a, b))| u64::from(a.abs_diff(*b)))
        .sum();
    total as f64 / (f64::from(WIDTH * HEIGHT) * 3.0)
}

/// A glossy opaque floor mirrors the lit wall beyond it, from the CPU list
/// and from the GPU-culled candidates alike; off, the floor stays dark. A
/// software adapter refuses the march and draws as off.
#[test]
fn a_glossy_opaque_floor_reflects_the_wall() {
    for gpu_culling in [false, true] {
        let off =
            wall_over_floor(ScreenReflectionsQuality::Off, gpu_culling, 0.05, 0.4).single(&eye());
        let mut harness = wall_over_floor(ScreenReflectionsQuality::Low, gpu_culling, 0.05, 0.4);
        let on = harness.single(&eye());
        if harness.gpu.is_software() {
            assert_eq!(
                harness.renderer.settings_readout().screen_reflections,
                Some(render_wgpu::SettingRefusal::SoftwareAdapter)
            );
            assert_eq!(on, off, "a refused reflection draws as off");
            return;
        }
        let (dark, mirrored) = (
            redness(&off, FLOOR.0, FLOOR.1),
            redness(&on, FLOOR.0, FLOOR.1),
        );
        assert!(
            dark < 10.0,
            "without reflections the floor is dark: {dark} (GPU culling {gpu_culling})"
        );
        assert!(
            mirrored > dark + 25.0,
            "the wall shows in the floor: {mirrored} against {dark} (GPU culling {gpu_culling})"
        );
    }
}

/// A surface rougher than its material's limit, or a material that asks for
/// no reflection, draws as it does with the march off.
#[test]
fn rough_and_plain_surfaces_draw_as_before() {
    for (roughness, limit) in [(0.6, 0.4), (0.05, 0.0)] {
        let off =
            wall_over_floor(ScreenReflectionsQuality::Off, false, roughness, limit).single(&eye());
        let on =
            wall_over_floor(ScreenReflectionsQuality::High, false, roughness, limit).single(&eye());
        let stray = difference(&on, &off);
        assert!(
            stray < 0.5,
            "roughness {roughness} under limit {limit} draws as off: {stray}"
        );
    }
}

/// A lit reflecting floor alone, with nothing else to reflect: it is not in
/// the copy it marches, so it finds nothing (not itself, a step or two along
/// its own surface) and draws as it does with the march off.
#[test]
fn a_reflecting_surface_never_finds_itself() {
    let render = |reflections: ScreenReflectionsQuality| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                screen_reflections: reflections,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        let mut ops = vec![RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        })];
        let mut glossy = coloured_mesh("floor", floor(12.0), [0.8, 0.8, 0.8, 1.0]);
        if let RenderDiff::DefineMaterial { material } = &mut glossy[0] {
            material.roughness = 0.05;
            material.screen_reflection = 0.4;
        }
        ops.extend(glossy);
        ops.push(instance(
            1,
            None,
            "floor",
            transform([0.0, 0.0, -6.0], 0.0, 1.0),
        ));
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(77),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [0.2, -1.0, -0.3],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        });
        harness.apply(ops);
        harness.single(&eye())
    };
    let off = render(ScreenReflectionsQuality::Off);
    let on = render(ScreenReflectionsQuality::High);
    let stray = difference(&on, &off);
    assert!(stray < 0.5, "the floor does not reflect itself: {stray}");
}
