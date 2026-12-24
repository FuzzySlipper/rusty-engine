// The light on the water the view's eye is in (`rusty::eye_water`), at a few
// hundred places round the eye that stay where they are as it looks about.
// The renderer copies what this finds into the view's frame
// (render-wgpu `eye_water.rs`).

#import rusty::lighting::air_light

// `LIGHTS` in render-wgpu.
const PLACES: u32 = 320u;

// xyz: a place in the world; w: how much it says of the water, less in a wall.
@group(1) @binding(0) var<uniform> places: array<vec4<f32>, PLACES>;
@group(1) @binding(1) var<storage, read_write> light: array<vec4<f32>, PLACES>;

@compute @workgroup_size(64)
fn cs_light(@builtin(global_invocation_id) id: vec3<u32>) {
    let place = places[id.x];
    // The product gave the water the colour it has seen from above, where its
    // surface takes lights like a wall does. What scatters light all ways
    // would send back a quarter of that at most: half stands for a light a
    // surface meets aslant.
    let found = 2.0 * air_light(place.xyz, vec3<f32>(0.0), 0.0, 0.5);
    light[id.x] = vec4<f32>(found, place.w);
}
