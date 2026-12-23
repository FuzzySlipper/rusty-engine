// The sea's breaking, remembered (render-wgpu `ocean/waves.rs`): how far each
// wave band has lately squeezed the surface together, over the band's
// patch. A crest leaves what it reached behind it, and that sinks steadily
// to what the surface does now; where the bands' sum passes the sea's
// threshold the surface is drawn as foam (`rusty::ocean`). Steady sinking
// forgets a crest in a bounded time, so a renderer that starts, or a time
// that jumps, finds the foam again by running the last moments through.
//
// The maps drift with the surface water: a texel is the same water from
// step to step, `drift` patches from where the waves are evaluated, so
// nothing is resampled and the foam never blurs.

struct FoamStep {
    // Per band: xy the drift, in patches; z how far the slow memory sinks
    // in this step and w the quick one.
    bands: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> step: FoamStep;
@group(0) @binding(1) var gradient: texture_2d_array<f32>;
@group(0) @binding(2) var repeating: sampler;
@group(0) @binding(3) var previous: texture_2d_array<f32>;
@group(0) @binding(4) var next: texture_storage_2d_array<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn cs_foam(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(next);
    if any(id.xy >= size) {
        return;
    }
    let sinks = step.bands[id.z];
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size) + sinks.xy;
    let slopes = textureSampleLevel(gradient, repeating, uv, id.z, 0.0);
    // How much the band squeezes the surface here: 1 folds it.
    let squeeze = -(slopes.z + slopes.w);
    let before = textureLoad(previous, id.xy, id.z, 0);
    let kept = max(vec2<f32>(squeeze), before.xy - sinks.zw);
    // Their squares, whose mips say how the squeeze varies over what they
    // average.
    textureStore(next, id.xy, id.z, vec4<f32>(kept, kept * kept));
}
