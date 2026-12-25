#define_import_path rusty::bloom

// What bloom spreads of a light: that above `threshold`, from `knee` below it
// on softly.
fn past_threshold(light: vec3<f32>, threshold: f32, knee: f32) -> vec3<f32> {
    let brightness = max(light.r, max(light.g, light.b));
    let width = max(knee, 1e-4);
    let soft = clamp(brightness - threshold + width, 0.0, 2.0 * width);
    let contribution = max(soft * soft / (4.0 * width), brightness - threshold) / max(brightness, 1e-4);
    return light * max(contribution, 0.0);
}
