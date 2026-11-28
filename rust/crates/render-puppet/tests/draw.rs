//! A poselock-trio puppet loads, plays and draws headless. One device for
//! the binary: Ubuntu's Vulkan loader cannot survive devices made or dropped
//! beside one naming objects in a debug build.

use render_puppet::{
    PuppetDrawer, PuppetLoopMode, PuppetModel, PuppetPlaybackState, PuppetPlayer,
    PUPPET_TEXTURE_FORMAT,
};

const HERO: &[u8] =
    include_bytes!("../../../../fixtures/csharp-puppets/content/puppets/hero_sword.clm");
const STEP: f64 = 1.0 / 60.0;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .ok()?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

fn read(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<u8> {
    let (width, height) = (texture.width(), texture.height());
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for line in mapped.chunks(row as usize) {
        out.extend_from_slice(&line[..(width * 4) as usize]);
    }
    out
}

#[test]
fn hero_loads_plays_and_draws() {
    let model = PuppetModel::load(HERO).unwrap();
    let clips: Vec<&str> = model.clip_names().collect();
    for clip in ["idle", "attack", "recoil", "combat_reel"] {
        assert!(clips.contains(&clip), "{clips:?}");
    }
    assert!(model.param_names().iter().any(|p| p == "breath"));
    let [x0, y0, w, h] = model.bounds();
    assert!(
        w > 100.0 && h > 100.0 && x0.is_finite() && y0.is_finite(),
        "{:?}",
        model.bounds()
    );

    // Idle loops, attack plays once and holds its last frame.
    let mut player = PuppetPlayer::new(&model);
    assert!(player.play(&model, "idle", PuppetLoopMode::Loop, 1.0));
    let mut moved = 0;
    for _ in 0..240 {
        moved += usize::from(player.advance(&model, STEP));
    }
    assert!(moved > 100, "idle moved on {moved} of 240 steps");
    assert_eq!(player.state(), PuppetPlaybackState::Playing);
    assert!(player.play(&model, "attack", PuppetLoopMode::Once, 2.0));
    for _ in 0..60 {
        player.advance(&model, STEP);
    }
    assert_eq!(player.state(), PuppetPlaybackState::Completed);
    assert!(
        !player.advance(&model, STEP),
        "a completed clip holds still"
    );
    assert!(!player.play(&model, "no such clip", PuppetLoopMode::Loop, 1.0));

    let (device, queue) = device().expect("the draw needs a wgpu adapter");
    let drawer = PuppetDrawer::new(&device, &queue);
    let (width, height) = (512, (512.0 * h / w).round() as u32);
    let mut surface = drawer.surface(&model, width, height).unwrap();
    let values = player.values().to_vec();
    let stats = drawer
        .draw(&mut surface, &model, &values, model.bounds(), false)
        .unwrap();
    assert_eq!((stats.width, stats.height), (width, height));
    assert_eq!(surface.texture().format(), PUPPET_TEXTURE_FORMAT);
    let pixels = read(&device, &queue, surface.texture());
    let covered = pixels.chunks(4).filter(|p| p[3] > 0).count();
    let total = pixels.len() / 4;
    assert!(
        covered > total / 20 && covered < total,
        "{covered} of {total} texels covered"
    );
    // A soft edge carries the figure's colour, not a darkened one: the
    // straight colour of a partly covered texel is no darker than its
    // brightest opaque neighbour by more than the figure's own outline.
    let at = |x: u32, y: u32| &pixels[((y * width + x) * 4) as usize..][..4];
    let mut edges = 0;
    let mut dark = 0;
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let p = at(x, y);
            if p[3] == 0 || p[3] == 255 {
                continue;
            }
            edges += 1;
            if p[0].max(p[1]).max(p[2]) < 8 {
                dark += 1;
            }
        }
    }
    assert!(edges > 0);
    assert!(dark * 10 < edges, "{dark} of {edges} edge texels are black");

    // The mirrored picture is the unmirrored one flipped.
    let mut mirrored = drawer.surface(&model, width, height).unwrap();
    drawer
        .draw(&mut mirrored, &model, &values, model.bounds(), true)
        .unwrap();
    let flipped = read(&device, &queue, mirrored.texture());
    let mut differing = 0;
    for y in 0..height {
        for x in 0..width {
            let a = at(x, y)[3];
            let b = flipped[((y * width + (width - 1 - x)) * 4 + 3) as usize];
            differing += usize::from(a.abs_diff(b) > 8);
        }
    }
    assert!(
        differing * 200 < total,
        "{differing} texels differ from the flip"
    );
}
