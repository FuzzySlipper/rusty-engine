//! Ray-traced global illumination (`ray_gi.rs`): rays bring the world's
//! indirect light in place of the probes and the sky's light. A sunlit red
//! wall colours the floor beside it, a sky reaches what it can see and not
//! what it cannot, an emissive part lights what faces it, and a device or a
//! frame that cannot run it refuses, drawing as before.

mod support;

use render_model::*;
#[cfg(feature = "dlss")]
use render_wgpu::OffscreenTarget;
use render_wgpu::{Gpu, Guide, OverlayShown, RendererOptions, SettingRefusal};
use serde_json::json;
use support::*;

const FLOOR: u64 = 1;
const WALL: u64 = 2;
const SUN: u64 = 90;
const SKY: u64 = 91;
const LAMP: u64 = 92;
/// Frames that fill the world cache and let the temporal stage gather them.
const SETTLING_FRAMES: u32 = 48;

/// One device with ray queries per test binary, and one test on it at a
/// time, as the other ray tests run: the Vulkan loader can crash when test
/// threads make devices at once (`support::gpu`), and tests sharing a device
/// at once hang on RADV.
fn ray_gpu() -> (std::sync::MutexGuard<'static, ()>, Gpu) {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static GPU: std::sync::OnceLock<Gpu> = std::sync::OnceLock::new();
    let turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let gpu = GPU.get_or_init(|| Gpu::headless_with_ray_queries().expect("a device"));
    support::not_run::asked_for_rays(gpu);
    (turn, gpu.clone())
}

fn options(global_illumination: GlobalIllumination) -> RendererOptions {
    RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            antialiasing: Antialiasing::Temporal,
            shadows: true,
            global_illumination,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    }
}

fn floor() -> Vec<RenderDiff> {
    vec![
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.8, 0.8, 0.8, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-20.0, -0.2, -20.0], [20.0, 0.0, 20.0], |_| 0),
            "material/floor",
        ),
        instance(
            FLOOR,
            None,
            "mesh/floor",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
    ]
}

fn sun() -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(SUN),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            direction: [-1.0, -1.0, 0.0],
            range: None,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }
}

/// A lamp behind the low wall of the bounce scenes.
fn lamp() -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(LAMP),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0; 3],
            intensity: 40.0,
            enabled: true,
            position: [0.0, 0.8, -5.0],
            range: None,
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    }
}

/// A red wall at x = -2, facing the sun.
fn red_wall() -> Vec<RenderDiff> {
    vec![
        RenderDiff::DefineMaterial {
            material: material("material/wall", [0.9, 0.05, 0.05, 1.0], None),
        },
        static_mesh(
            "mesh/wall",
            box_mesh([-2.2, 0.0, -20.0], [-2.0, 6.0, 20.0], |_| 0),
            "material/wall",
        ),
        instance(WALL, None, "mesh/wall", transform([0.0; 3], 0.0, [1.0; 3])),
    ]
}

/// The mean red, green and blue of `rgba`.
fn mean(rgba: &[u8]) -> [f32; 3] {
    let pixels = rgba.as_chunks::<4>().0;
    let mut sum = [0.0; 3];
    for pixel in pixels {
        for channel in 0..3 {
            sum[channel] += f32::from(pixel[channel]);
        }
    }
    sum.map(|channel| channel / pixels.len() as f32)
}

/// The picture once the frames settled, and the harness that drew it.
fn settled(
    gpu: &Gpu,
    global_illumination: GlobalIllumination,
    scene: Vec<RenderDiff>,
    view: &render_host_contracts::RendererCompositionCamera,
) -> (Harness, Vec<u8>) {
    let mut harness = Harness::on(gpu.clone(), options(global_illumination));
    harness.renderer.set_ray_gi_without_denoiser(true);
    harness.apply(scene);
    for _ in 0..SETTLING_FRAMES {
        harness.render(view);
    }
    let picture = harness.render(view).1;
    (harness, picture)
}

#[test]
fn a_sunlit_wall_colours_the_floor_beside_it() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let scene = || {
        let mut ops = floor();
        ops.extend(red_wall());
        ops.push(sun());
        ops
    };
    let view = camera([1.0, 1.5, 0.0], -90.0, -35.0);
    let (_, direct) = settled(&gpu, GlobalIllumination::Off, scene(), &view);
    let (harness, lit) = settled(&gpu, GlobalIllumination::RayTraced, scene(), &view);
    let readout = harness.renderer.gpu_readout();
    let gi = readout.ray_gi.expect("it drew");
    assert!(gi.world_cache_cells > 0, "{gi:?}");
    assert_eq!(gi.light_sources, 1);
    // The floor: the picture's lower third.
    let floor_of = |rgba: &[u8]| mean(&rgba[rgba.len() / 3 * 2 / 4 * 4..]);
    let (direct, lit) = (floor_of(&direct), floor_of(&lit));
    assert!(
        lit[0] - lit[1] > direct[0] - direct[1] + 4.0,
        "the floor beside the wall went from {direct:?} to {lit:?}"
    );
}

/// The frame's number seeds its random numbers, so the same frames draw the
/// same ones on every device. A direction that cancels the wall's normal is
/// none, nor is the light it finds, which stays in the world cache.
#[test]
fn a_wall_keeps_its_light_where_a_random_number_is_at_its_end() {
    // At this size a pixel draws its first direction with the last of the 32
    // bit words in this frame, off a wall facing +z.
    const FRAME: u32 = 507;
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let mut harness = Harness::on(gpu, options(GlobalIllumination::RayTraced));
    harness.renderer.set_ray_gi_without_denoiser(true);
    let mut scene = floor();
    scene.extend([
        static_mesh(
            "mesh/wall",
            box_mesh([-20.0, 0.0, -8.2], [20.0, 20.0, -8.0], |_| 0),
            "material/floor",
        ),
        instance(WALL, None, "mesh/wall", transform([0.0; 3], 0.0, [1.0; 3])),
        lamp(),
    ]);
    harness.apply(scene);
    let view = camera([0.0, 6.0, -5.0], 0.0, 0.0);
    for _ in 0..FRAME {
        harness.render(&view);
    }
    let lost = harness
        .world_light(&view)
        .iter()
        .filter(|light| !light.iter().all(|value| value.is_finite()))
        .count();
    assert_eq!(lost, 0, "pixels hold no number");
}

#[test]
fn a_miss_meets_the_sky_and_a_closed_box_does_not() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let sky = RenderDiff::CreateLight {
        handle: RenderHandle::new(SKY),
        parent: None,
        light: LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
            range: None,
        },
    };
    let view = camera([0.0, 1.5, 0.0], 0.0, -45.0);
    let mut open = floor();
    open.push(sky.clone());
    let (_, open) = settled(&gpu, GlobalIllumination::RayTraced, open, &view);
    // A lid and four walls around the camera.
    let mut closed = floor();
    closed.push(sky);
    closed.push(RenderDiff::DefineMaterial {
        material: material("material/box", [0.8, 0.8, 0.8, 1.0], None),
    });
    for (index, (min, max)) in [
        ([-6.0, 4.0, -6.0], [6.0, 4.2, 6.0]),
        ([-6.2, 0.0, -6.2], [-6.0, 4.0, 6.2]),
        ([6.0, 0.0, -6.2], [6.2, 4.0, 6.2]),
        ([-6.2, 0.0, -6.2], [6.2, 4.0, -6.0]),
        ([-6.2, 0.0, 6.0], [6.2, 4.0, 6.2]),
    ]
    .into_iter()
    .enumerate()
    {
        let asset = format!("mesh/box-{index}");
        closed.push(static_mesh(
            &asset,
            box_mesh(min, max, |_| 0),
            "material/box",
        ));
        closed.push(instance(
            10 + index as u64,
            None,
            &asset,
            transform([0.0; 3], 0.0, [1.0; 3]),
        ));
    }
    let (_, closed) = settled(&gpu, GlobalIllumination::RayTraced, closed, &view);
    let (open, closed) = (mean(&open)[1], mean(&closed)[1]);
    assert!(open > 60.0, "open sky lit the floor to {open}");
    assert!(closed < 4.0, "the closed box lit its floor to {closed}");
}

#[test]
fn an_emissive_part_lights_what_faces_it() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let mut scene = floor();
    scene.push(RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            emission_color: [1.0; 3],
            emission_intensity: 8.0,
            ..material("material/lamp", [0.0, 0.0, 0.0, 1.0], None)
        },
    });
    scene.push(static_mesh(
        "mesh/lamp",
        box_mesh([-1.0, 1.0, -5.0], [1.0, 1.2, -3.0], |_| 0),
        "material/lamp",
    ));
    scene.push(instance(
        LAMP,
        None,
        "mesh/lamp",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    let view = camera([0.0, 1.5, 0.0], 0.0, -45.0);
    let (harness, lit) = settled(&gpu, GlobalIllumination::RayTraced, scene, &view);
    assert_eq!(
        harness
            .renderer
            .gpu_readout()
            .ray_gi
            .expect("it drew")
            .light_sources,
        1
    );
    assert!(
        mean(&lit)[1] > 10.0,
        "the lamp lit the floor to {:?}",
        mean(&lit)
    );
}

#[test]
fn a_lamp_lights_past_the_wall_that_hides_it_by_its_bounce() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    // A lamp behind a low wall, a high wall beyond them both: only what the
    // high wall throws back reaches the floor before the low one.
    let scene = || {
        let mut ops = floor();
        ops.push(RenderDiff::DefineMaterial {
            material: material("material/wall", [0.8, 0.8, 0.8, 1.0], None),
        });
        for (handle, asset, min, max) in [
            (WALL, "mesh/low", [-6.0, 0.0, -3.1], [6.0, 1.2, -3.0]),
            (WALL + 1, "mesh/high", [-6.0, 0.0, -7.1], [6.0, 6.0, -7.0]),
        ] {
            ops.push(static_mesh(
                asset,
                box_mesh(min, max, |_| 0),
                "material/wall",
            ));
            ops.push(instance(
                handle,
                None,
                asset,
                transform([0.0; 3], 0.0, [1.0; 3]),
            ));
        }
        ops.push(lamp());
        ops
    };
    let view = camera([0.0, 1.0, 0.0], 0.0, -40.0);
    let lit_floor = |rgba: &[u8]| mean(&rgba[rgba.len() / 3 * 2 / 4 * 4..])[1];
    let (_, direct) = settled(&gpu, GlobalIllumination::Off, scene(), &view);
    let (_, bounced) = settled(&gpu, GlobalIllumination::RayTraced, scene(), &view);
    let (direct, bounced) = (lit_floor(&direct), lit_floor(&bounced));
    assert!(
        direct < 0.5 && bounced > 2.0,
        "the floor before the low wall went from {direct} to {bounced}"
    );
}

/// The floor's light beside a high wall lit from behind a low one, through a
/// card of `alpha` between the lamp and that wall.
fn floor_through_card(gpu: &Gpu, alpha: u8) -> f32 {
    let mut harness = Harness::on(gpu.clone(), options(GlobalIllumination::RayTraced));
    harness.renderer.set_ray_gi_without_denoiser(true);
    let texture = harness.resources.texture(
        "texture/card",
        2,
        2,
        &[8, 8, 8, alpha].repeat(4),
        TextureWrap::Clamp,
    );
    let mut ops = floor();
    ops.push(RenderDiff::DefineTexture { texture });
    ops.push(RenderDiff::DefineMaterial {
        material: material("material/wall", [0.8, 0.8, 0.8, 1.0], None),
    });
    ops.push(RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            ..material("material/card", [1.0; 4], Some("texture/card"))
        },
    });
    for (handle, asset, surface, min, max) in [
        (
            WALL,
            "mesh/low",
            "material/wall",
            [-6.0, 0.0, -3.1],
            [6.0, 1.2, -3.0],
        ),
        (
            WALL + 1,
            "mesh/high",
            "material/wall",
            [-6.0, 0.0, -7.1],
            [6.0, 6.0, -7.0],
        ),
        (
            WALL + 2,
            "mesh/card",
            "material/card",
            [-6.0, 0.0, -6.1],
            [6.0, 6.0, -6.0],
        ),
    ] {
        ops.push(static_mesh(asset, box_mesh(min, max, |_| 0), surface));
        ops.push(instance(
            handle,
            None,
            asset,
            transform([0.0; 3], 0.0, [1.0; 3]),
        ));
    }
    ops.push(lamp());
    harness.apply(ops);
    let view = camera([0.0, 1.0, 0.0], 0.0, -40.0);
    for _ in 0..SETTLING_FRAMES {
        harness.render(&view);
    }
    let picture = harness.render(&view).1;
    mean(&picture[picture.len() / 3 * 2 / 4 * 4..])[1]
}

#[test]
fn a_cut_out_passes_light_and_paths_where_clear_and_stops_them_where_opaque() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    // The wall behind a card takes the lamp through it (a visibility ray),
    // and the floor sees the wall through it (a path's ray).
    let (clear, opaque) = (floor_through_card(&gpu, 0), floor_through_card(&gpu, 255));
    assert!(
        clear > 2.0 && clear > opaque * 3.0,
        "the floor took {clear} through clear texels and {opaque} through opaque ones"
    );
}

fn mirror_material() -> RenderDiff {
    RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            metalness: 1.0,
            roughness: 0.0,
            ..material("material/mirror", [0.9, 0.9, 0.9, 1.0], None)
        },
    }
}

fn solid(handle: u64, asset: &str, surface: &str, min: [f32; 3], max: [f32; 3]) -> Vec<RenderDiff> {
    vec![
        static_mesh(asset, box_mesh(min, max, |_| 0), surface),
        instance(handle, None, asset, transform([0.0; 3], 0.0, [1.0; 3])),
    ]
}

fn red() -> RenderDiff {
    RenderDiff::DefineMaterial {
        material: material("material/red", [0.9, 0.05, 0.05, 1.0], None),
    }
}

/// `scene`'s diffuse guide once paths have walked it, or the world's own.
fn diffuse_guide(gpu: &Gpu, setting: GlobalIllumination, scene: Vec<RenderDiff>) -> Vec<u8> {
    let mut harness = Harness::on(gpu.clone(), options(setting));
    harness.renderer.set_ray_gi_without_denoiser(true);
    harness.renderer.set_overlay_shown(OverlayShown {
        guide: Some(Guide::DiffuseAlbedo),
        ..OverlayShown::default()
    });
    harness.apply(scene);
    let view = camera([0.0, 1.5, 0.0], 0.0, -20.0);
    for _ in 0..4 {
        harness.render(&view);
    }
    harness.render(&view).1
}

#[test]
fn a_mirror_gives_way_in_the_guides_to_what_its_chain_ends_on() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let floor_of = |rgba: &[u8]| mean(&rgba[rgba.len() / 3 * 2 / 4 * 4..]);
    let mirror_floor = || {
        let mut ops = vec![mirror_material(), red()];
        ops.extend(solid(
            FLOOR,
            "mesh/mirror",
            "material/mirror",
            [-40.0, -0.2, -40.0],
            [40.0, 0.0, 40.0],
        ));
        ops
    };
    // One mirror: the floor shows the red wall ahead.
    let one = || {
        let mut ops = mirror_floor();
        ops.extend(solid(
            WALL,
            "mesh/red",
            "material/red",
            [-40.0, 0.0, -8.2],
            [40.0, 30.0, -8.0],
        ));
        ops
    };
    // Two: the floor shows the wall ahead, a mirror showing the red wall
    // behind the camera.
    let two = || {
        let mut ops = mirror_floor();
        ops.extend(solid(
            WALL,
            "mesh/wall-mirror",
            "material/mirror",
            [-40.0, 0.0, -8.2],
            [40.0, 30.0, -8.0],
        ));
        ops.extend(solid(
            WALL + 1,
            "mesh/red",
            "material/red",
            [-40.0, 0.0, 8.0],
            [40.0, 30.0, 8.2],
        ));
        ops
    };
    let world = floor_of(&diffuse_guide(&gpu, GlobalIllumination::Off, one()));
    assert!(
        world[0] < 2.0,
        "a metal has no diffuse albedo of its own: {world:?}"
    );
    for (chain, scene) in [("one mirror", one()), ("two mirrors", two())] {
        let guide = floor_of(&diffuse_guide(&gpu, GlobalIllumination::RayTraced, scene));
        assert!(
            guide[0] > guide[1] + 60.0,
            "the floor's diffuse guide through {chain}: {guide:?}"
        );
    }
}

/// The motion view's range (`compose.wgsl` `MOTION_VIEW_RANGE`).
const MOTION_RANGE: f32 = 16.0;

/// The mean x motion, render pixels, where the picture's lower third moved.
fn moved_x(rgba: &[u8]) -> (usize, f32) {
    let (mut count, mut sum) = (0, 0.0);
    for pixel in rgba[rgba.len() / 3 * 2 / 4 * 4..].as_chunks::<4>().0 {
        let x = (f32::from(pixel[0]) / 255.0 * 2.0 - 1.0) * MOTION_RANGE;
        if x.abs() > 1.0 {
            count += 1;
            sum += x;
        }
    }
    (count, sum / count.max(1) as f32)
}

/// A box moving right above a mirror floor: the motion Ray Reconstruction
/// reads under it.
fn reflection_motion(gpu: &Gpu, setting: GlobalIllumination) -> (usize, f32) {
    let mut harness = Harness::on(gpu.clone(), options(setting));
    harness.renderer.set_ray_gi_without_denoiser(true);
    harness.renderer.set_overlay_shown(OverlayShown {
        motion: true,
        ..OverlayShown::default()
    });
    let mut ops = vec![mirror_material(), red()];
    ops.extend(solid(
        FLOOR,
        "mesh/mirror",
        "material/mirror",
        [-40.0, -0.2, -40.0],
        [40.0, 0.0, 40.0],
    ));
    ops.push(static_mesh(
        "mesh/box",
        box_mesh([-1.5, 1.0, -7.0], [1.5, 6.0, -6.0], |_| 0),
        "material/red",
    ));
    ops.push(instance(
        WALL,
        None,
        "mesh/box",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    harness.apply(ops);
    let view = camera([0.0, 1.5, 0.0], 0.0, -25.0);
    harness.render(&view);
    harness.render(&view);
    let mut picture = Vec::new();
    for step in 1..4 {
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(WALL),
            transform: Some(transform([step as f32 * 0.2, 0.0, 0.0], 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }]);
        picture = harness.render(&view).1;
    }
    moved_x(&picture)
}

#[test]
fn a_mirror_moves_with_what_it_reflects_in_the_guides() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let (still, _) = reflection_motion(&gpu, GlobalIllumination::Off);
    let (moved, x) = reflection_motion(&gpu, GlobalIllumination::RayTraced);
    assert_eq!(still, 0, "the world's own motion holds the floor still");
    assert!(moved > 50, "{moved} pixels of the reflection moved");
    assert!(x > 1.0, "the reflection moved right with the box: {x}");
}

/// The red a moving picture differs by from a still one, under the box seen
/// directly: what its reflection trails or smears.
#[cfg(feature = "dlss")]
fn reflection_error(moving: &[u8], still: &[u8]) -> u64 {
    let start = (RR_SIZE.0 * RR_SIZE.1 * 2 / 5 * 4) as usize;
    moving[start..]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(still[start..].as_chunks::<4>().0)
        .map(|(moving, still)| u64::from(moving[0].abs_diff(still[0])))
        .sum()
}

/// The size Ray Reconstruction's mirror scene draws at, and the most its
/// reflection may differ moving: 39,000 on an RTX 3080, 48,500 with a mirror
/// that does not give way in the guides.
#[cfg(feature = "dlss")]
const RR_SIZE: (u32, u32) = (960, 540);
#[cfg(feature = "dlss")]
const RR_REFLECTION_ERROR: u64 = 44_000;

/// A red box over a mirror floor before a mirror wall under Ray
/// Reconstruction, at `x`; moving there at `step` a frame, or still. The
/// settled picture, written for the eye beside the Engine's evidence.
#[cfg(feature = "dlss")]
fn reconstructed_mirrors(gpu: &Gpu, x: f32, step: f32, name: &str) -> Vec<u8> {
    const FRAMES: u32 = 48;
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                antialiasing: Antialiasing::Dlss,
                global_illumination: GlobalIllumination::RayTraced,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    let mut ops = vec![mirror_material(), red(), sun()];
    ops.extend(solid(
        FLOOR,
        "mesh/mirror",
        "material/mirror",
        [-40.0, -0.2, -40.0],
        [40.0, 0.0, 40.0],
    ));
    ops.extend(solid(
        WALL + 1,
        "mesh/wall",
        "material/mirror",
        [-40.0, 0.0, -12.2],
        [40.0, 30.0, -12.0],
    ));
    ops.push(static_mesh(
        "mesh/box",
        box_mesh([-1.0, 1.0, -7.0], [1.0, 3.0, -6.0], |_| 0),
        "material/red",
    ));
    ops.push(instance(
        WALL,
        None,
        "mesh/box",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    harness.apply(ops);
    harness.target = OffscreenTarget::new(gpu, RR_SIZE.0, RR_SIZE.1, harness.renderer.samples());
    let view = camera([0.0, 1.5, 0.0], 0.0, -25.0);
    let mut picture = Vec::new();
    for frame in 0..FRAMES {
        let at = x - step * (FRAMES - 1 - frame) as f32;
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(WALL),
            transform: Some(transform([at, 0.0, 0.0], 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }]);
        let (stats, drawn) = harness.render(&view);
        picture = drawn;
        if frame + 1 == FRAMES {
            assert_eq!(stats.upscale, Some(render_wgpu::UpscaleMethod::DlssRr));
        }
    }
    let mut file = format!("P6 {} {} 255\n", RR_SIZE.0, RR_SIZE.1).into_bytes();
    for pixel in picture.as_chunks::<4>().0 {
        file.extend(&pixel[..3]);
    }
    std::fs::write(
        std::env::temp_dir().join(format!("ray-gi-{name}.ppm")),
        file,
    )
    .expect("the picture writes");
    picture
}

/// Ray Reconstruction keeps a moving reflection where it is: what a mirror
/// shows of a moving box lands on what it shows of a box standing there.
/// Needs DLSS: run on a GPU with Ray Reconstruction
/// (docs/verification.md#gpu-verification).
#[cfg(feature = "dlss")]
#[test]
#[ignore = "needs DLSS Ray Reconstruction"]
fn a_moving_reflection_stays_on_its_surface_under_ray_reconstruction() {
    let (_turn, gpu) = ray_gpu();
    let moving = reconstructed_mirrors(&gpu, 1.0, 0.2, "moving");
    let still = reconstructed_mirrors(&gpu, 1.0, 0.0, "still");
    let error = reflection_error(&moving, &still);
    eprintln!("reflection error {error}");
    assert!(error < RR_REFLECTION_ERROR, "reflection error {error}");
}

/// How far the light global illumination gives what `view` sees strays from
/// the offline reference's (`render_reference`), as a share of it, averaged
/// over the picture and many frames.
fn strays(
    gpu: &Gpu,
    scene: impl FnOnce(&mut Harness) -> Vec<RenderDiff>,
    view: &render_host_contracts::RendererCompositionCamera,
) -> f32 {
    const MEASURED_FRAMES: usize = 160;
    let mut harness = Harness::on(gpu.clone(), options(GlobalIllumination::RayTraced));
    harness.renderer.set_ray_gi_without_denoiser(true);
    let scene = scene(&mut harness);
    harness.apply(scene);
    for _ in 0..4 * SETTLING_FRAMES {
        harness.render(view);
    }
    let luminance = |light: &[[f32; 3]]| -> f64 {
        light
            .iter()
            .map(|[r, g, b]| f64::from(0.2126 * r + 0.7152 * g + 0.0722 * b))
            .sum::<f64>()
            / light.len() as f64
    };
    let live = (0..MEASURED_FRAMES)
        .map(|_| luminance(&harness.world_light(view)))
        .sum::<f64>()
        / MEASURED_FRAMES as f64;
    let request = render_wgpu::ReferenceRequest {
        width: WIDTH,
        height: HEIGHT,
        samples: 32,
        batches: 8,
        ..Default::default()
    };
    harness
        .renderer
        .set_view_composition(&composition_of(view.clone()), 0.0);
    let reference = harness
        .renderer
        .render_reference(request, 0.0, |_| {})
        .expect("the reference renders");
    let reference = luminance(&reference.light(render_wgpu::ReferencePart::Total));
    let strays = (live / reference - 1.0) as f32;
    println!(
        "live {live:.4}, reference {reference:.4}: {:+.1}%",
        100.0 * strays
    );
    strays
}

/// A specular ray's light counts by the lobe it was sent along, whatever the
/// scale the guides hand Ray Reconstruction says of that lobe.
#[test]
fn a_metal_is_as_light_as_the_reference() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let mut off = Vec::new();
    for (roughness, metalness, pitch) in [
        (0.2, 1.0, -80.0),
        (0.6, 1.0, -80.0),
        (0.6, 1.0, -35.0),
        (0.9, 1.0, -80.0),
        (0.4, 0.0, -35.0),
    ] {
        let mut scene = floor();
        scene[0] = RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                roughness,
                metalness,
                ..material("material/floor", [0.9, 0.9, 0.9, 1.0], None)
            },
        };
        scene.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(SKY),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 1.0,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        });
        let strays = strays(&gpu, |_| scene, &camera([0.0, 1.5, 0.0], 0.0, pitch));
        if strays.abs() >= 0.02 {
            off.push((roughness, metalness, pitch, strays));
        }
    }
    assert!(
        off.is_empty(),
        "roughness, metalness, pitch, how far off: {off:?}"
    );
}

/// A glowing panel skinned to one joint, which the clip `slide` moves 4 m
/// along x.
fn sliding_panel_glb() -> Vec<u8> {
    let words = |numbers: &[f32]| -> Vec<u8> {
        (numbers.iter())
            .flat_map(|number| number.to_le_bytes())
            .collect()
    };
    let corners = [
        -0.5, 0.0, -0.5, 0.5, 0.0, -0.5, 0.5, 0.0, 0.5, -0.5, 0.0, 0.5,
    ];
    let mut bind = [0.0; 16];
    for diagonal in [0, 5, 10, 15] {
        bind[diagonal] = 1.0;
    }
    let streams = [
        (words(&corners), 5126, 4, "VEC3"),
        (words(&[0.0, -1.0, 0.0].repeat(4)), 5126, 4, "VEC3"),
        (vec![0; 16], 5121, 4, "VEC4"),
        (words(&[1.0, 0.0, 0.0, 0.0].repeat(4)), 5126, 4, "VEC4"),
        (
            [0u32, 1, 2, 0, 2, 3]
                .iter()
                .flat_map(|index| index.to_le_bytes())
                .collect(),
            5125,
            6,
            "SCALAR",
        ),
        (words(&bind), 5126, 1, "MAT4"),
        (words(&[0.0, 1.0]), 5126, 2, "SCALAR"),
        (words(&[-4.0, 0.0, 0.0, 0.0, 0.0, 0.0]), 5126, 2, "VEC3"),
    ];
    let (mut bin, mut views, mut accessors) = (Vec::new(), Vec::new(), Vec::new());
    for (view, (bytes, component, count, kind)) in streams.into_iter().enumerate() {
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        let mut accessor =
            json!({"bufferView": view, "componentType": component, "count": count, "type": kind});
        if view == 0 {
            accessor["min"] = json!([-0.5, 0.0, -0.5]);
            accessor["max"] = json!([0.5, 0.0, 0.5]);
        } else if view == 6 {
            accessor["min"] = json!([0.0]);
            accessor["max"] = json!([1.0]);
        }
        accessors.push(accessor);
        bin.extend(bytes);
    }
    let document = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": [{"mesh": 0, "skin": 0}, {"name": "arm"}],
        "skins": [{"joints": [1], "inverseBindMatrices": 5}],
        "materials": [{
            "name": "lamp",
            "doubleSided": true,
            "pbrMetallicRoughness": {"baseColorFactor": [0.0, 0.0, 0.0, 1.0]},
            "emissiveFactor": [1.0, 1.0, 1.0],
        }],
        "animations": [{
            "name": "slide",
            "samplers": [{"input": 6, "output": 7, "interpolation": "LINEAR"}],
            "channels": [{"sampler": 0, "target": {"node": 1, "path": "translation"}}],
        }],
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3},
            "indices": 4,
            "material": 0,
        }]}],
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}],
    });
    support::splat_glb::glb(&document, &bin)
}

/// A glowing mesh that moved within its pose lights the floor as one that was
/// first placed in that pose does. (The offline reference takes the same
/// triangles for its light, and cannot say.)
#[test]
fn a_skinned_lamp_lights_the_floor_from_the_pose_it_is_in() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let view = camera([0.0, 2.5, 0.0], 0.0, -45.0);
    let light = |poses: &[f32]| {
        let mut harness = Harness::on(gpu.clone(), options(GlobalIllumination::RayTraced));
        harness.renderer.set_ray_gi_without_denoiser(true);
        let panel = admit_bytes(&mut harness, sliding_panel_glb());
        let mut scene = floor();
        scene.push(RenderDiff::DefineAnimatedMesh {
            asset: panel.clone(),
        });
        scene.push(animated(
            LAMP,
            None,
            &panel,
            transform([0.0, 1.0, -2.5], 0.0, [1.0; 3]),
        ));
        harness.apply(scene);
        for along in poses {
            harness.play(LAMP, sample("slide", *along));
            for _ in 0..SETTLING_FRAMES {
                harness.render(&view);
            }
        }
        const MEASURED_FRAMES: usize = 32;
        (0..MEASURED_FRAMES)
            .flat_map(|_| harness.world_light(&view))
            .map(|light| f64::from(light[1]))
            .sum::<f64>()
    };
    let (placed, moved) = (light(&[1.0]), light(&[0.0, 1.0]));
    assert!(
        (moved / placed - 1.0).abs() < 0.03,
        "moved there {moved:.1}, placed there {placed:.1}"
    );
}

/// Under a closed cloud layer the sun that bounces is the sun that reaches the
/// ground.
#[test]
fn a_cloud_shades_the_sun_that_bounces() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let mut scene = floor();
    scene.extend(red_wall());
    scene.push(sun());
    scene.push(RenderDiff::Environment(EnvironmentOp::SetClouds {
        clouds: Some(CloudsDescriptor {
            coverage: 1.0,
            altitude: 1500.0,
            scale: 600.0,
            ..Default::default()
        }),
    }));
    let strays = strays(&gpu, |_| scene, &camera([1.0, 1.5, 0.0], -90.0, -35.0));
    assert!(strays.abs() < 0.03, "{strays}");
}

/// A small bright lamp by a wide dim panel over a floor that gleams: some
/// paths aim at them and some happen on them, and together they bring the
/// light once.
#[test]
fn a_bright_lamp_and_a_dim_panel_light_as_the_reference_says() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let glowing = |id: &str, intensity: f32| RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            emission_color: [1.0; 3],
            emission_intensity: intensity,
            ..material(id, [0.0, 0.0, 0.0, 1.0], None)
        },
    };
    let mut scene = floor();
    scene[0] = RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            roughness: 0.5,
            metalness: 0.5,
            ..material("material/floor", [0.8, 0.8, 0.8, 1.0], None)
        },
    };
    scene.extend([
        glowing("material/lamp", 60.0),
        glowing("material/panel", 0.5),
    ]);
    scene.extend(solid(
        LAMP,
        "mesh/lamp",
        "material/lamp",
        [-1.6, 1.0, -3.2],
        [-1.4, 1.04, -3.0],
    ));
    scene.extend(solid(
        LAMP + 1,
        "mesh/panel",
        "material/panel",
        [-4.0, 3.0, -7.0],
        [4.0, 3.2, -2.0],
    ));
    let strays = strays(&gpu, |_| scene, &camera([0.0, 1.5, 0.0], 0.0, -35.0));
    assert!(strays.abs() < 0.03, "{strays}");
}

/// A lamp close under a white board, over a tray that keeps its light off the
/// floor: what the floor gets comes off the bright spot on the board, and one
/// cell of the world cache spans much of what is bright there and dim beside it.
#[test]
fn a_lamp_close_to_a_board_lights_the_floor_by_the_boards_bright_spot() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let mut off = Vec::new();
    for away in [0.05, 0.2] {
        let mut scene = floor();
        scene.push(RenderDiff::DefineMaterial {
            material: material("material/black", [0.0, 0.0, 0.0, 1.0], None),
        });
        scene.extend(solid(
            WALL,
            "mesh/board",
            "material/floor",
            [-2.0, 2.0, -6.0],
            [2.0, 2.1, -2.0],
        ));
        scene.extend(solid(
            LAMP + 1,
            "mesh/tray",
            "material/black",
            [-0.22, 1.96 - away, -4.28],
            [0.28, 1.97 - away, -3.78],
        ));
        scene.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(LAMP),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0; 3],
                intensity: 4.0,
                enabled: true,
                position: [0.03, 2.0 - away, -4.03],
                range: None,
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        });
        let strays = strays(&gpu, |_| scene, &camera([0.0, 1.5, 0.0], 0.0, -35.0));
        off.push((away, strays));
    }
    assert!(
        off.iter().all(|(_, strays)| strays.abs() < 0.035),
        "the lamp's metres from the board, how far off: {off:?}"
    );
}

/// A panel over a tray that keeps its light off the floor, before a steel
/// plate: the floor gets the patch of light the plate throws, which one mean
/// direction in a cell of the world cache would blur.
#[test]
fn a_steel_plate_throws_a_lamps_light_onto_the_floor() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let mut scene = floor();
    let steel = RenderMaterialDescriptor {
        roughness: 0.15,
        metalness: 1.0,
        ..material("material/steel", [0.9, 0.9, 0.9, 1.0], None)
    };
    let panel = RenderMaterialDescriptor {
        emission_color: [1.0; 3],
        emission_intensity: 40.0,
        ..material("material/panel", [0.0, 0.0, 0.0, 1.0], None)
    };
    let black = material("material/black", [0.0, 0.0, 0.0, 1.0], None);
    scene.extend([steel, panel, black].map(|material| RenderDiff::DefineMaterial { material }));
    for (handle, asset, surface, min, max) in [
        (
            WALL,
            "mesh/plate",
            "material/steel",
            [-1.5, 0.0, -5.1],
            [1.5, 3.0, -5.0],
        ),
        (
            LAMP,
            "mesh/panel",
            "material/panel",
            [-0.2, 2.0, -4.2],
            [0.2, 2.05, -3.8],
        ),
        (
            LAMP + 1,
            "mesh/tray",
            "material/black",
            [-0.7, 1.8, -4.5],
            [0.7, 1.85, -3.0],
        ),
    ] {
        scene.extend(solid(handle, asset, surface, min, max));
    }
    let strays = strays(&gpu, |_| scene, &camera([0.0, 1.5, 0.0], 0.0, -40.0));
    assert!(strays.abs() < 0.1, "{strays}");
}

/// A wall on open ground under a sky that is dark below its horizon: the rays
/// that miss read the sky where they go, not the dark beside it. The world
/// cache's cells reach past the foot of the wall, which takes some 3%.
#[test]
fn an_upright_wall_keeps_the_skys_light() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let scene = |harness: &mut Harness| {
        const ROWS: u32 = 32;
        let sky: Vec<u8> = (0..ROWS)
            .flat_map(|row| {
                [[150, 180, 230, 255], [8, 8, 8, 255]][(row >= ROWS / 2) as usize].repeat(4)
            })
            .collect();
        let texture = harness
            .resources
            .texture("texture/sky", 4, ROWS, &sky, TextureWrap::Clamp);
        let mut ops = floor();
        ops.extend([
            RenderDiff::DefineTexture { texture },
            RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
                background: Some(SkyBackgroundDescriptor {
                    texture: "texture/sky".to_owned(),
                    blend: None,
                }),
            }),
            RenderDiff::Environment(EnvironmentOp::SetSkyLight {
                sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
            }),
        ]);
        ops.extend(solid(
            WALL,
            "mesh/wall",
            "material/floor",
            [-15.0, 0.0, -5.0],
            [15.0, 12.0, -4.0],
        ));
        ops
    };
    let strays = strays(&gpu, scene, &camera([0.0, 5.0, 0.0], 0.0, 0.0));
    assert!(strays.abs() < 0.05, "the wall is off by {strays}");
}

/// The shaded side of a pale cliff that leans over a sunlit sea takes as much
/// light from the water as the reference says, at noon and at a low sun
/// behind the eye.
#[test]
fn a_cliff_over_the_sea_is_as_light_as_the_reference() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    for direction in [[0.1, -1.0, -0.2], [0.2, -0.25, -1.0]] {
        let scene = |harness: &mut Harness| {
            let sky = [150, 180, 230, 255].repeat(16);
            let texture = harness
                .resources
                .texture("texture/sky", 4, 4, &sky, TextureWrap::Clamp);
            let mut ops = floor();
            ops.truncate(1);
            ops.extend(solid(
                WALL,
                "mesh/cliff",
                "material/floor",
                [-30.0, 4.0, -14.0],
                [30.0, 5.0, -2.0],
            ));
            ops.extend(solid(
                WALL + 1,
                "mesh/face",
                "material/floor",
                [-30.0, -4.0, -15.0],
                [30.0, 5.0, -14.0],
            ));
            ops.extend([
                RenderDiff::DefineTexture { texture },
                RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
                    background: Some(SkyBackgroundDescriptor {
                        texture: "texture/sky".to_owned(),
                        blend: None,
                    }),
                }),
                RenderDiff::Environment(EnvironmentOp::SetSkyLight {
                    sky_light: Some(SkyLightDescriptor { intensity: 0.2 }),
                }),
                directional(direction, true),
                RenderDiff::Environment(EnvironmentOp::SetOcean {
                    ocean: Some(OceanDescriptor {
                        sea: svc_ocean::SeaState::new(
                            svc_ocean::Sea {
                                seed: 3,
                                depth: 60.0,
                            },
                            svc_ocean::SeaConditions::sheltered_bay(),
                        ),
                        coming: Vec::new(),
                        epoch: 0.0,
                        anchor: [0.0; 3],
                        look: OceanLook::default(),
                    }),
                }),
            ]);
            ops
        };
        // Up at the overhang's underside, no water in sight.
        let strays = strays(&gpu, scene, &camera([0.0, 1.5, 0.0], 0.0, 35.0));
        assert!(
            strays.abs() < 0.1,
            "the cliff is off by {strays} at {direction:?}"
        );
    }
}

/// A closed room lit by a glowing panel, all of it by paths that end in the
/// world cache: what the surfaces a path stops at send on is all they
/// reflect, their gloss included. The cache is some 3% short still, as it
/// takes a room's light from frame to frame.
#[test]
fn a_closed_room_keeps_its_light_from_bounce_to_bounce() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let mut scene = floor();
    scene.push(RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            emission_color: [1.0; 3],
            emission_intensity: 8.0,
            ..material("material/lamp", [0.0, 0.0, 0.0, 1.0], None)
        },
    });
    for (index, (surface, min, max)) in [
        ("floor", [-3.0, 4.0, -3.0], [3.0, 4.2, 3.0]),
        ("floor", [-3.2, 0.0, -3.2], [-3.0, 4.0, 3.2]),
        ("floor", [3.0, 0.0, -3.2], [3.2, 4.0, 3.2]),
        ("floor", [-3.2, 0.0, -3.2], [3.2, 4.0, -3.0]),
        ("floor", [-3.2, 0.0, 3.0], [3.2, 4.0, 3.2]),
        ("lamp", [-1.0, 3.7, -1.0], [1.0, 3.8, 1.0]),
    ]
    .into_iter()
    .enumerate()
    {
        scene.extend(solid(
            10 + index as u64,
            &format!("mesh/room-{index}"),
            &format!("material/{surface}"),
            min,
            max,
        ));
    }
    let strays = strays(&gpu, |_| scene, &camera([0.0, 1.5, 2.5], 0.0, -15.0));
    assert!(strays.abs() < 0.05, "the room is off by {strays}");
}

/// A matt wall under a small lamp: the wall's gloss finds the lamp by sampling
/// it, not by the rare ray that meets it and is as bright as it is rare. The
/// white pixels those leave are ones Ray Reconstruction keeps.
#[test]
fn a_small_lamp_leaves_no_white_pixels_on_a_matt_wall() {
    const FRAMES: usize = 64;
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let mut harness = Harness::on(gpu, options(GlobalIllumination::RayTraced));
    harness.renderer.set_ray_gi_without_denoiser(true);
    let mut scene = floor();
    for (surface, color, emission) in [
        ("wall", [0.12, 0.5, 0.1, 1.0], 0.0),
        ("lamp", [0.0, 0.0, 0.0, 1.0], 40.0),
    ] {
        scene.push(RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                emission_color: [1.0; 3],
                emission_intensity: emission,
                ..material(&format!("material/{surface}"), color, None)
            },
        });
    }
    scene.extend(solid(
        WALL,
        "mesh/wall",
        "material/wall",
        [-6.0, 0.0, -4.0],
        [6.0, 6.0, -3.0],
    ));
    scene.extend(solid(
        LAMP,
        "mesh/lamp",
        "material/lamp",
        [-0.3, 4.0, -1.0],
        [0.3, 4.05, -0.4],
    ));
    harness.apply(scene);
    let view = camera([0.0, 2.0, 0.0], 0.0, 0.0);
    for _ in 0..SETTLING_FRAMES {
        harness.render(&view);
    }
    let frames: Vec<Vec<f32>> = (0..FRAMES)
        .map(|_| {
            harness
                .world_light(&view)
                .iter()
                .map(|[r, g, b]| 0.2126 * r + 0.7152 * g + 0.0722 * b)
                .collect()
        })
        .collect();
    // Against the light of the same pixel over all frames: the wall beside the
    // lamp is far lighter than the rest of it.
    let white = (0..frames[0].len())
        .map(|pixel| {
            let mean = frames.iter().map(|light| light[pixel]).sum::<f32>() / FRAMES as f32;
            frames
                .iter()
                .filter(|light| light[pixel] > 8.0 * mean)
                .count()
        })
        .sum::<usize>();
    let pixels = FRAMES * frames[0].len();
    println!("{white} of {pixels} pixels are white");
    assert!(white * 20_000 < pixels, "{white} of {pixels} are white");
}

/// A shader whose caster stage casts everything: its material stays solid,
/// though a ray's candidates on it are not marked opaque.
const WHOLE_CASTER: &str = "
#import rusty::types::{Caster, Surface}
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface);
}

fn cast_shadow(caster: Caster) {
}
";

/// The walls of `floor_under_leaves`.
#[derive(Clone, Copy, PartialEq)]
enum Walls {
    None,
    Solid,
    /// Solid, under a product shader with a caster stage.
    Cast,
}

/// The light on a floor under ambient rows, with a masked sheet at 3 m and
/// `walls` a sealed box around it all.
fn floor_under_leaves(gpu: &Gpu, leaves: bool, walls: Walls) -> f32 {
    let mut harness = Harness::on(gpu.clone(), options(GlobalIllumination::RayTraced));
    harness.renderer.set_ray_gi_without_denoiser(true);
    let texture = harness.resources.texture(
        "texture/leaf",
        2,
        2,
        &[40, 60, 30, 255].repeat(4),
        TextureWrap::Clamp,
    );
    let mut ops = floor();
    ops.push(RenderDiff::DefineTexture { texture });
    ops.push(RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            ..material("material/leaf", [1.0; 4], Some("texture/leaf"))
        },
    });
    let mut walled = material("material/box", [0.8, 0.8, 0.8, 1.0], None);
    if walls == Walls::Cast {
        ops.push(RenderDiff::DefineShader {
            shader: ShaderDescriptor {
                id: "shader/caster".to_owned(),
                path: "shaders/caster.wgsl".to_owned(),
                source: WHOLE_CASTER.to_owned(),
                keywords: Vec::new(),
            },
        });
        walled.shader = Some(MaterialShaderDescriptor {
            shader: "shader/caster".to_owned(),
            parameters: Default::default(),
            textures: [None, None],
            displacement_bound: 0.0,
            skinned: false,
        });
    }
    ops.push(RenderDiff::DefineMaterial { material: walled });
    if leaves {
        ops.extend(solid(
            WALL,
            "mesh/leaf",
            "material/leaf",
            [-20.0, 3.0, -20.0],
            [20.0, 3.05, 20.0],
        ));
    }
    if walls != Walls::None {
        for (index, (min, max)) in [
            ([-8.0, 6.0, -8.0], [8.0, 6.2, 8.0]),
            ([-8.2, 0.0, -8.2], [-8.0, 6.0, 8.2]),
            ([8.0, 0.0, -8.2], [8.2, 6.0, 8.2]),
            ([-8.2, 0.0, -8.2], [8.2, 6.0, -8.0]),
            ([-8.2, 0.0, 8.0], [8.2, 6.0, 8.2]),
        ]
        .into_iter()
        .enumerate()
        {
            let asset = format!("mesh/box-{index}");
            ops.extend(solid(10 + index as u64, &asset, "material/box", min, max));
        }
    }
    ops.push(RenderDiff::CreateLight {
        handle: RenderHandle::new(SKY),
        parent: None,
        light: LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
            range: None,
        },
    });
    harness.apply(ops);
    let view = camera([0.0, 1.5, 0.0], 0.0, -45.0);
    for _ in 0..SETTLING_FRAMES {
        harness.render(&view);
    }
    mean(&harness.render(&view).1)[1]
}

#[test]
fn ambient_light_passes_leaves_and_stops_at_solid_walls_around_them() {
    let (_turn, gpu) = ray_gpu();
    if render_wgpu_cannot_trace(&gpu) {
        return;
    }
    let open = floor_under_leaves(&gpu, false, Walls::None);
    let canopy = floor_under_leaves(&gpu, true, Walls::None);
    let cave = floor_under_leaves(&gpu, true, Walls::Solid);
    let cast = floor_under_leaves(&gpu, true, Walls::Cast);
    assert!(
        canopy > open * 0.7,
        "the rows lit the floor to {open} open and {canopy} under leaves"
    );
    assert!(cave < 4.0, "the rows lit a sealed cave's floor to {cave}");
    assert!(
        cast < 4.0,
        "the rows passed walls with a caster stage: {cast}"
    );
}

/// On a device that cannot trace, global illumination refuses, and the
/// frame draws as it would without it.
fn render_wgpu_cannot_trace(gpu: &Gpu) -> bool {
    let mut harness = Harness::on(gpu.clone(), options(GlobalIllumination::RayTraced));
    harness.renderer.set_ray_gi_without_denoiser(true);
    harness
        .renderer
        .settings_readout()
        .global_illumination
        .is_some()
}

#[test]
fn without_ray_reconstruction_it_refuses_and_the_probes_draw() {
    let (_turn, gpu) = ray_gpu();
    let scene = || {
        let mut ops = floor();
        ops.push(sun());
        ops
    };
    let view = camera([0.0, 1.5, 0.0], 0.0, -45.0);
    let draw = |setting| {
        let mut harness = Harness::on(gpu.clone(), options(setting));
        harness.apply(scene());
        harness.render(&view);
        let picture = harness.render(&view).1;
        (harness, picture)
    };
    let (asked, picture) = draw(GlobalIllumination::RayTraced);
    let (_, plain) = draw(GlobalIllumination::Off);
    let readout = asked.renderer.settings_readout();
    assert_eq!(
        readout.global_illumination,
        Some(if gpu.is_software() {
            SettingRefusal::SoftwareAdapter
        } else {
            SettingRefusal::NeedsDlss
        })
    );
    assert_eq!(
        readout.effective.global_illumination,
        GlobalIllumination::Off
    );
    assert!(asked.renderer.gpu_readout().ray_gi.is_none());
    assert_eq!(picture, plain, "a refused setting draws as without it");
}
