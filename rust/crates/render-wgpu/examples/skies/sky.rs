//! A clear sky and its sun, by the hour.

/// Where the sun stands (degrees clockwise from north, and above the
/// horizon), and its light.
pub struct Hour {
    pub azimuth: f32,
    pub height: f32,
    pub color: [f32; 3],
    pub intensity: f32,
}

pub fn hour(name: &str) -> Hour {
    let (azimuth, height, color, intensity) = match name {
        "noon" => (170.0, 62.0, [1.0, 0.96, 0.9], 3.2),
        // Behind what comes from the west, and just above it.
        "low" => (262.0, 9.0, [1.0, 0.66, 0.38], 2.4),
        "set" => (268.0, 1.5, [1.0, 0.48, 0.2], 1.6),
        "dusk" => (272.0, -3.0, [1.0, 0.5, 0.26], 1.4),
        // Behind the viewer, on the front of what comes.
        "dawn" => (95.0, 11.0, [1.0, 0.72, 0.46], 2.4),
        "moon" => (300.0, -30.0, [1.0, 0.9, 0.8], 1.0),
        _ => (215.0, 38.0, [1.0, 0.92, 0.8], 3.0),
    };
    Hour {
        azimuth,
        height,
        color,
        intensity,
    }
}

/// Toward (`azimuth`, `height`) in degrees; north is −z and east +x.
pub fn toward(azimuth: f32, height: f32) -> [f32; 3] {
    let (a, h) = (azimuth.to_radians(), height.to_radians());
    [a.sin() * h.cos(), h.sin(), -a.cos() * h.cos()]
}

/// A clear sky for that hour as an equirectangular panorama.
pub fn panorama(hour: &Hour) -> (u32, u32, Vec<u8>) {
    let (width, height) = (1024u32, 512u32);
    let sun = toward(hour.azimuth, hour.height);
    // By how high the sun stands: night, twilight, low, high.
    type Key = (f32, [f32; 3], [f32; 3], [f32; 3]);
    let keys: [Key; 5] = [
        (
            -18.0,
            [0.002, 0.004, 0.012],
            [0.006, 0.010, 0.022],
            [0.0; 3],
        ),
        (
            -4.0,
            [0.012, 0.028, 0.085],
            [0.20, 0.13, 0.14],
            [0.55, 0.20, 0.07],
        ),
        (
            2.0,
            [0.030, 0.075, 0.19],
            [0.50, 0.33, 0.24],
            [0.85, 0.36, 0.11],
        ),
        (
            12.0,
            [0.045, 0.125, 0.33],
            [0.56, 0.52, 0.50],
            [0.70, 0.42, 0.20],
        ),
        (
            40.0,
            [0.050, 0.155, 0.43],
            [0.46, 0.61, 0.78],
            [0.30, 0.28, 0.24],
        ),
    ];
    let mut at = 0;
    while at + 2 < keys.len() && hour.height > keys[at + 1].0 {
        at += 1;
    }
    let (low, high) = (&keys[at], &keys[at + 1]);
    let part = ((hour.height - low.0) / (high.0 - low.0)).clamp(0.0, 1.0);
    let blend = |a: [f32; 3], b: [f32; 3]| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * part);
    let (zenith, horizon, warm) = (
        blend(low.1, high.1),
        blend(low.2, high.2),
        blend(low.3, high.3),
    );
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let pitch = std::f32::consts::PI * (0.5 - (y as f32 + 0.5) / height as f32);
        for x in 0..width {
            let turn = std::f32::consts::TAU * (x as f32 + 0.5) / width as f32;
            let direction = [
                -turn.cos() * pitch.cos(),
                pitch.sin(),
                -turn.sin() * pitch.cos(),
            ];
            let up = direction[1].max(0.0);
            let near: f32 = direction.iter().zip(&sun).map(|(a, b)| a * b).sum();
            let air = (-up * 5.0).exp();
            let glow = (0.5 + 0.5 * near).powf(10.0);
            for channel in 0..3 {
                let light: f32 = zenith[channel]
                    + (horizon[channel] - zenith[channel]) * air
                    + warm[channel] * glow * (0.25 + 0.75 * air);
                let srgb = light.clamp(0.0, 1.0).powf(1.0 / 2.2);
                // Dithered, so a long gradient does not band.
                let noise = ((x * 7 + y * 13 + channel as u32 * 5) % 16) as f32 / 16.0;
                pixels.push((srgb * 254.0 + noise) as u8);
            }
            pixels.push(255);
        }
    }
    (width, height, pixels)
}
