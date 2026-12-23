#define_import_path rusty::submerged

#import rusty::view::frame

// What a draw into the sea's submerged layer (render-wgpu
// `ocean/submerged.rs`) writes beside its colour: how near it stands and its
// own weight, each blended over what lies behind it by its alpha, so the
// layer holds the mean depth of what a pixel shows. An additive draw covers
// nothing in the colour, and still says here where it stands. Nearness is
// one over the distance, whose own mean would bring what stands behind a
// faint leaf up to the leaf; its root's stays about where it is.
fn submerged_surface(z: f32, alpha: f32) -> vec4<f32> {
    return vec4<f32>(sqrt(z) * alpha, alpha, 0.0, alpha);
}

// What the water before a thing leaves of its light, `away` from the camera:
// all of it for an eye in the air, whose water `ocean_surface.wgsl` takes
// away. An eye in the water has each thing dimmed as it draws, since a pixel
// keeps one depth for a near leaf and the fish behind it.
fn submerged_light(away: vec3<f32>) -> vec3<f32> {
    return exp(-frame.sea.rgb * length(away));
}

// The same for what stands at a depth of the view.
fn submerged_light_at(ndc: vec2<f32>, z: f32) -> vec3<f32> {
    let point = frame.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    return submerged_light(point.xyz / point.w - frame.camera.xyz);
}

// The colour of a texel of the layer with that dimming undone at `away`, for a
// pass that takes the water's share by another way. What stands behind
// another keeps more of its own.
fn submerged_undimmed(color: vec4<f32>, away: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(color.rgb / max(submerged_light(away), vec3<f32>(1e-12)), color.a);
}

// The depth the layer holds at a texel of it, `surface.y` above 0.
fn submerged_depth(surface: vec4<f32>) -> f32 {
    let root = surface.x / surface.y;
    return root * root;
}
