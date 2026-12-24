#define_import_path rusty::fog_reach

// The view's volumetric fog (`volumetric_fog.wgsl`) between the eye and a
// place in the view, read from its integrated grid. The fog lies over the
// solid surfaces and the background in a pass of its own (`fog_pass.wgsl`),
// before anything blends over them; what blends then takes, as it draws, the
// fog in front of itself (`fogged` and its kin). A pass without volumetric fog
// has a reach of 0, and its colours pass through unchanged. Where the eye looks
// from inside the water of a place, that is before a thing in the fog's place
// (`rusty::eye_water`).

#import rusty::view::{frame, fog_grid, probes_sampler}
#import rusty::eye_water::{in_eye_water, eye_water_before, Through}

// The light the fog scatters toward the camera (rgb) and what it lets
// through (a) from the eye to `distance` metres along the pixel at `position`
// (target pixels), read `nearer` cells before there. Inside the first cell it
// grows from none.
fn fog_to(position: vec2<f32>, distance: f32, nearer: f32) -> vec4<f32> {
    return fog_along((position - frame.viewport.xy) / frame.viewport.zw, distance, nearer);
}

// The same, along the ray at `uv` across the view.
fn fog_along(uv: vec2<f32>, distance: f32, nearer: f32) -> vec4<f32> {
    let reach = frame.volumetric_fog.x;
    let slices = frame.volumetric_fog.y;
    var depth = sqrt(clamp(distance / reach, 0.0, 1.0)) * slices;
    if distance < reach {
        depth = max(depth - nearer, 0.0);
    }
    let cell = textureSampleLevel(fog_grid, probes_sampler, vec3<f32>(uv, (max(depth, 1.0) - 0.5) / slices), 0.0);
    return mix(vec4<f32>(0.0, 0.0, 0.0, 1.0), cell, clamp(depth, 0.0, 1.0));
}

// The light that fog gives off where nothing is seen through it, by what it
// adds and hides before what stands `distance` metres away at `position`.
fn seen_fog_glow(position: vec2<f32>, distance: f32) -> vec3<f32> {
    let fog = fog_to(position, distance, 0.0);
    return fog.rgb / max(1.0 - fog.a, 1e-4);
}

// How far from the eye the view's pixel at `position` stands at depth `z`,
// metres.
fn distance_at(position: vec2<f32>, z: f32) -> f32 {
    let uv = (position - frame.viewport.xy) / frame.viewport.zw;
    let world = frame.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, z, 1.0);
    return length(world.xyz / world.w - frame.camera.xyz);
}

// The fog, or the water, in front of a fragment that blends, at `position` in
// the target and its depth.
fn fog_before(position: vec3<f32>) -> Through {
    if frame.volumetric_fog.x <= 0.0 && frame.eye_water.takes.w <= 0.0 {
        return Through(vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return before_distance(position.xy, distance_at(position.xy, position.z));
}

fn before_distance(position: vec2<f32>, distance: f32) -> Through {
    let uv = (position - frame.viewport.xy) / frame.viewport.zw;
    if in_eye_water(uv) {
        return eye_water_before(uv, distance);
    }
    if frame.volumetric_fog.x <= 0.0 {
        return Through(vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let fog = fog_to(position, distance, 0.0);
    return Through(fog.rgb, vec3<f32>(fog.a));
}

// A colour blended by its alpha, behind the fog in front of it.
fn fogged(color: vec4<f32>, position: vec3<f32>) -> vec4<f32> {
    let fog = fog_before(position);
    return vec4<f32>(color.rgb * fog.kept + fog.added, color.a);
}

// The same, premultiplied by its alpha: it stands in front of the fog that
// lies over what it covers.
fn fogged_premultiplied(color: vec4<f32>, position: vec3<f32>) -> vec4<f32> {
    let fog = fog_before(position);
    return vec4<f32>(color.rgb * fog.kept + fog.added * color.a, color.a);
}

// The same, `distance` metres from the eye.
fn fogged_premultiplied_at(color: vec4<f32>, position: vec2<f32>, distance: f32) -> vec4<f32> {
    let fog = before_distance(position, distance);
    return vec4<f32>(color.rgb * fog.kept + fog.added * color.a, color.a);
}

// A colour added to what is behind it, whose fog is there already: only
// dimmed.
fn fogged_added(color: vec4<f32>, position: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(color.rgb * fog_before(position).kept, color.a);
}

// A premultiplied colour that multiplies what is behind it by its rgb and
// one less its alpha: the fog in front takes its share of the change.
fn fogged_multiplied(color: vec4<f32>, position: vec3<f32>) -> vec4<f32> {
    let through = fog_before(position).kept;
    return vec4<f32>(color.rgb * through + color.a * (1.0 - through), color.a);
}
