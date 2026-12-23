#define_import_path rusty::submerged

// What a draw into the sea's submerged layer (render-wgpu
// `ocean/submerged.rs`) writes beside its colour: how near it stands and its
// own weight, each blended over what lies behind it by its alpha, so the
// layer holds the mean depth of what a pixel shows. An additive draw covers
// nothing in the colour, and still says here where it stands.
fn submerged_surface(z: f32, alpha: f32) -> vec4<f32> {
    return vec4<f32>((1.0 - z) * alpha, alpha, 0.0, alpha);
}

// The depth the layer holds at a texel of it, `surface.y` above 0.
fn submerged_depth(surface: vec4<f32>) -> f32 {
    return 1.0 - surface.x / surface.y;
}
