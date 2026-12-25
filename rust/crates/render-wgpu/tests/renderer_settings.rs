//! `EnvironmentOp::SetRendererSettings` realized by the renderer: the options it
//! changes, the sample count hosts size their targets by, and the readout a
//! product gets back.

mod support;

use render_model::{
    AmbientOcclusionMode, Antialiasing, EnvironmentOp, GlobalIllumination, RenderDiff,
    RenderHandle, RenderLayer, RendererSettingsDescriptor, RendererSettingsOverrides, Transform,
};
use render_wgpu::{OffscreenTarget, RendererOptions, SettingRefusal};
use support::{camera, Harness, HEIGHT, WIDTH};

fn settings() -> RendererSettingsDescriptor {
    RendererSettingsDescriptor {
        shadows: true,
        backdrop_shadows: true,
        steady_sun_shadows: true,
        heightfield_shadows: true,
        shadow_budget: Some(2),
        ambient_occlusion: AmbientOcclusionMode::ScreenSpace,
        ambient_occlusion_strength: 0.5,
        ambient_occlusion_radius: 2.0,
        antialiasing: Antialiasing::Off,
        render_scale: 1.0,
        vsync: false,
        window_mode: render_model::WindowMode::Fullscreen,
        clustered_lighting: false,
        gpu_culling: false,
        occlusion_culling: false,
        volumetric_fog: render_model::VolumetricFogQuality::Off,
        volumetric_clouds: render_model::VolumetricCloudsQuality::Off,
        screen_reflections: render_model::ScreenReflectionsQuality::Off,
        ray_traced_shadows: false,
        ray_traced_direct_light: false,
        ray_traced_reflections: false,
        global_illumination: GlobalIllumination::Off,
        specular_antialiasing: false,
        splat_card_level_bias: -1.0,
        voxel_volumes: true,
        smallest_cube: 3,
        surface_relief: true,
        garment_solving: false,
    }
}

#[test]
fn a_scene_of_cubes_is_noticed_when_it_comes_and_when_it_becomes_one() {
    let root = |tags: Vec<String>| render_model::RenderNode {
        geometry: render_model::Geometry::Group,
        material: render_model::Material::DEFAULT,
        transform: Transform::IDENTITY,
        visible: true,
        layer: RenderLayer::Scene,
        shadow_casting: Default::default(),
        metadata: render_model::RenderMetadata {
            tags,
            ..Default::default()
        },
        in_place_of: None,
    };
    let cubes = || vec![render_model::SCENE_OF_CUBES_TAG.to_owned()];
    let handle = RenderHandle::new(901);
    let noticed = |harness: &Harness| {
        let kinds = harness.renderer.settings_readout().drawn;
        kinds.has(render_model::SceneKind::Cubes)
    };
    let create = |tags| RenderDiff::Create {
        handle,
        parent: None,
        node: root(tags),
    };
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![create(vec![])]);
    assert!(!noticed(&harness));
    harness.apply(vec![RenderDiff::Update {
        handle,
        transform: None,
        material: None,
        visible: None,
        metadata: Some(root(cubes()).metadata),
    }]);
    assert!(noticed(&harness));

    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![create(cubes())]);
    assert!(noticed(&harness));
}

/// So the player's switch for it shows in a game that has relief on nothing
/// but voxel bodies, drawn as volumes or as meshes.
#[test]
fn a_voxel_body_with_relief_is_noticed() {
    let metadata = |tags: &[&str]| render_model::RenderMetadata {
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        ..Default::default()
    };
    let noticed = |op: RenderDiff| {
        let mut harness = Harness::new(RendererOptions::default());
        harness.apply(vec![op]);
        let kinds = harness.renderer.settings_readout().drawn;
        kinds.has(render_model::SceneKind::Relief)
    };
    let volume = |tags| RenderDiff::CreateVoxelVolumeInstance {
        handle: RenderHandle::new(902),
        parent: None,
        instance: render_model::VoxelVolumeInstanceDescriptor {
            volume: "body".to_owned(),
            transform: Transform::IDENTITY,
            visible: true,
            layer: RenderLayer::Scene,
            shadow_casting: Default::default(),
            metadata: metadata(tags),
            in_place_of: None,
        },
    };
    let meshes = |tags| RenderDiff::Create {
        handle: RenderHandle::new(903),
        parent: None,
        node: render_model::RenderNode {
            geometry: render_model::Geometry::Group,
            material: render_model::Material::DEFAULT,
            transform: Transform::IDENTITY,
            visible: true,
            layer: RenderLayer::Scene,
            shadow_casting: Default::default(),
            metadata: metadata(tags),
            in_place_of: None,
        },
    };
    let relief = [render_model::CUBE_RELIEF_TAG];
    assert!(noticed(volume(&relief)) && noticed(meshes(&relief)));
    assert!(!noticed(volume(&[])) && !noticed(meshes(&[])));
}

#[test]
fn settings_change_the_options_the_renderer_draws_with() {
    let mut harness = Harness::new(RendererOptions::default());
    assert_eq!(
        harness.renderer.samples(),
        4,
        "the default primary sample count"
    );
    assert_eq!(harness.renderer.shadow_report().budget, None);

    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: settings(),
        },
    )]);
    let options = harness.renderer.options();
    assert!(options.settings.shadows);
    assert_eq!(options.settings.shadow_budget, Some(2));
    assert_eq!(options.settings.ambient_occlusion_strength, 0.5);
    assert_eq!(options.settings.ambient_occlusion_radius, 2.0);
    assert_eq!(harness.renderer.samples(), 1);
    assert!(!harness.renderer.vsync());
    assert_eq!(harness.renderer.shadow_report().budget, Some(2));

    let readout = harness.renderer.settings_readout();
    assert_eq!(readout.requested, settings());
    // Voxel bodies are meshes on a software adapter.
    let drawn = RendererSettingsDescriptor {
        voxel_volumes: !harness.gpu.is_software(),
        ..settings()
    };
    assert_eq!(readout.effective, drawn, "nothing else was refused");
    assert_eq!(readout.antialiasing, None);
    assert_eq!(readout.ambient_occlusion, None);
    // Material textures filter anisotropically on a GPU and trilinear on a
    // software adapter.
    assert_eq!(
        readout.anisotropic_filtering,
        harness
            .gpu
            .is_software()
            .then_some(SettingRefusal::SoftwareAdapter)
    );
    assert_eq!(readout.voxel_volumes, readout.anisotropic_filtering);
    // A desktop device waits for a readback's bytes.
    assert_eq!(readout.fog_field_readback, None);
}

#[test]
fn the_players_choices_hold_over_every_product_request() {
    let mut harness = Harness::new(RendererOptions::default());
    let mut player = RendererSettingsOverrides::default();
    player
        .choose("antialiasing", &serde_json::json!("off"))
        .unwrap();
    player
        .choose("ambientOcclusion", &serde_json::json!("disabled"))
        .unwrap();
    harness.renderer.set_player_settings(player);
    assert_eq!(harness.renderer.samples(), 1, "the choice applies at once");

    // The product asks for 4x and screen-space occlusion: the player's
    // choices stay, the rest of the request is taken.
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                antialiasing: Antialiasing::Msaa4,
                ..settings()
            },
        },
    )]);
    let readout = harness.renderer.settings_readout();
    assert_eq!(readout.product.antialiasing, Antialiasing::Msaa4);
    assert_eq!(readout.requested.antialiasing, Antialiasing::Off);
    assert_eq!(
        readout.requested.ambient_occlusion,
        AmbientOcclusionMode::Disabled
    );
    assert_eq!(
        readout.requested.shadow_budget,
        Some(2),
        "not chosen: the product's"
    );
    assert_eq!(readout.player, player);
    assert_eq!(harness.renderer.samples(), 1);

    // Forgetting the choices restores the product's request.
    harness
        .renderer
        .set_player_settings(RendererSettingsOverrides::default());
    let readout = harness.renderer.settings_readout();
    assert_eq!(readout.requested, readout.product);
    assert_eq!(harness.renderer.samples(), 4);
}

#[test]
fn every_admitted_sample_count_draws_or_is_refused_to_four() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetBackgroundColor {
            color: [0.2, 0.4, 0.6, 1.0],
        },
    )]);
    let view = camera([0.0, 1.0, 4.0], 0.0, 0.0);
    for antialiasing in [Antialiasing::Off, Antialiasing::Msaa2, Antialiasing::Msaa4] {
        let count = antialiasing.samples();
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            },
        )]);
        // What the host sizes its target by never fails to create or draw.
        let samples = harness.renderer.samples();
        harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
        let (_, pixels) = harness.render(&view);
        let center = ((HEIGHT / 2) * WIDTH + WIDTH / 2) as usize * 4;
        assert!(pixels[center + 2] > pixels[center], "{count} samples drew");
        let readout = harness.renderer.settings_readout();
        assert_eq!(readout.effective.antialiasing.samples(), samples);
        assert_eq!(
            readout.antialiasing.is_some(),
            samples != count,
            "{count} samples: refused only when the device draws another count"
        );
    }
}

#[test]
fn a_single_sample_primary_target_draws_the_same_background() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetBackgroundColor {
            color: [0.2, 0.4, 0.6, 1.0],
        },
    )]);
    let view = camera([0.0, 1.0, 4.0], 0.0, 0.0);
    let (_, multisampled) = harness.render(&view);
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, 1);
    let (_, single) = harness.render(&view);
    let center = ((HEIGHT / 2) * WIDTH + WIDTH / 2) as usize * 4;
    assert_eq!(
        &multisampled[center..center + 3],
        &single[center..center + 3]
    );
    assert!(
        single[center + 2] > single[center],
        "the background is blue"
    );
}

#[test]
fn a_display_without_an_immediate_mode_keeps_vsync_on() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: settings(),
        },
    )]);
    assert!(!harness.renderer.vsync(), "the request turns vsync off");
    assert_eq!(
        harness.renderer.settings_readout().vsync,
        None,
        "no display seen yet, nothing to refuse"
    );

    // wgpu resolves AutoNoVsync through Immediate and Mailbox to Fifo, so
    // a display with Fifo alone waits for its refresh whatever was asked.
    harness
        .renderer
        .set_display_present_modes(&[wgpu::PresentMode::Fifo]);
    let readout = harness.renderer.settings_readout();
    assert!(readout.effective.vsync, "frames wait for the display");
    assert_eq!(readout.vsync, Some(SettingRefusal::VsyncOnly));
    assert!(!readout.requested.vsync, "the request is reported as made");

    harness
        .renderer
        .set_display_present_modes(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox]);
    let readout = harness.renderer.settings_readout();
    assert!(!readout.effective.vsync);
    assert_eq!(readout.vsync, None);

    let mut on = settings();
    on.vsync = true;
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings { settings: on },
    )]);
    harness
        .renderer
        .set_display_present_modes(&[wgpu::PresentMode::Fifo]);
    assert_eq!(
        harness.renderer.settings_readout().vsync,
        None,
        "vsync asked for is what the display does"
    );
}

#[test]
fn a_mode_the_window_shows_by_itself_is_the_players_choice() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: settings(),
        },
    )]);
    assert_eq!(
        harness.renderer.window_mode(),
        render_model::WindowMode::Fullscreen
    );

    // The window reopened maximized, as the player left it: that is the
    // player's choice, and the game's request stays fullscreen.
    harness
        .renderer
        .adopt_window_mode(render_model::WindowMode::Maximized);
    let readout = harness.renderer.settings_readout();
    assert_eq!(
        readout.player.window_mode,
        Some(render_model::WindowMode::Maximized)
    );
    assert_eq!(
        readout.product.window_mode,
        render_model::WindowMode::Fullscreen
    );
    assert_eq!(
        harness.renderer.window_mode(),
        render_model::WindowMode::Maximized
    );

    // The game asking again does not undo the player's choice.
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: settings(),
        },
    )]);
    assert_eq!(
        harness.renderer.window_mode(),
        render_model::WindowMode::Maximized
    );

    // A window showing what is requested makes no choice.
    harness
        .renderer
        .set_player_settings(RendererSettingsOverrides::default());
    harness
        .renderer
        .adopt_window_mode(render_model::WindowMode::Fullscreen);
    assert_eq!(harness.renderer.settings_readout().player.window_mode, None);
}

#[test]
fn a_window_showing_the_players_mode_leaves_the_games_request_its_own() {
    let mut harness = Harness::new(RendererOptions::default());
    let windowed = RendererSettingsDescriptor {
        window_mode: render_model::WindowMode::Windowed,
        ..settings()
    };
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings { settings: windowed },
    )]);
    let mut player = RendererSettingsOverrides::default();
    player
        .choose("windowMode", &serde_json::json!("fullscreen"))
        .unwrap();
    harness.renderer.set_player_settings(player);

    // The window shows the player's fullscreen: the game still asked for
    // a window.
    harness
        .renderer
        .adopt_window_mode(render_model::WindowMode::Fullscreen);
    let readout = harness.renderer.settings_readout();
    assert_eq!(
        readout.product.window_mode,
        render_model::WindowMode::Windowed
    );
    assert_eq!(
        readout.requested.window_mode,
        render_model::WindowMode::Fullscreen
    );

    // The player maximizes it through the window manager: that is the
    // player's choice now, and the game's request is unchanged.
    harness
        .renderer
        .adopt_window_mode(render_model::WindowMode::Maximized);
    let readout = harness.renderer.settings_readout();
    assert_eq!(
        readout.player.window_mode,
        Some(render_model::WindowMode::Maximized)
    );
    assert_eq!(
        readout.product.window_mode,
        render_model::WindowMode::Windowed
    );

    // "Game default" forgets the choice and the game's window returns.
    harness
        .renderer
        .set_player_settings(RendererSettingsOverrides::default());
    assert_eq!(
        harness.renderer.window_mode(),
        render_model::WindowMode::Windowed
    );
}
