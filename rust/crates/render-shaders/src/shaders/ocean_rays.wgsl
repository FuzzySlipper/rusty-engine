// The sea as rays meet it (render-wgpu `ocean/rays.rs`): the bands summed into
// one map around the camera, over the place each texel is, not over the water
// at rest there, so a ray's march reads one texture. A level's texels are
// twice as far apart as the last's, and hold the mean of what is finer than
// they are (`rusty::ray_sea` reads them). Whose the water is at a place they
// do not say: a cut or a canal may be narrower than a texel.

#import rusty::ocean::{
    OCEAN_BANDS,
    ocean,
    ocean_gradient,
    ocean_moments,
    ocean_foam,
    ocean_sampler,
    ocean_shore,
    ocean_uv,
    ocean_level,
    ocean_displaced,
    ocean_normal,
    ocean_foam_cover,
    ocean_wash,
}
#import rusty::ray_sea_map::{sea_cell, SEA_LEVELS}

// Two layers a level, all the levels' first ones first (`sea_texel`).
@group(0) @binding(0) var made: texture_storage_2d_array<rgba16float, write>;

// Steps from a place to the water at rest that is there now.
const SETTLES: u32 = 3u;

@compute @workgroup_size(8, 8)
fn cs_rays(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(made);
    let cell = sea_cell(id.z, size.x);
    let offset = (vec2<f32>(id.xy) + 0.5 - 0.5 * vec2<f32>(size)) * cell;
    let shore = ocean_shore(offset);
    var flat = offset;
    var moved = vec3<f32>(0.0);
    for (var step = 0u; step < SETTLES; step++) {
        moved = ocean_displaced(flat, shore.calm, cell);
        flat = offset - moved.xz;
    }

    // As the surface's pixels sum them (`ocean_surface.wgsl` `fs_ocean`).
    var slope = vec2<f32>(0.0);
    var squeeze = vec2<f32>(0.0);
    var shear = 0.0;
    var hidden = vec2<f32>(0.0);
    var crushed = vec2<f32>(0.0);
    var crushed_hidden = vec2<f32>(0.0);
    for (var band = 0u; band < OCEAN_BANDS; band++) {
        let calm = shore.calm[band];
        let uv = ocean_uv(band, flat);
        let level = ocean_level(band, cell);
        let gradient = textureSampleLevel(ocean_gradient, ocean_sampler, uv, band, level);
        let moments = textureSampleLevel(ocean_moments, ocean_sampler, uv, band, level);
        let foam = textureSampleLevel(ocean_foam, ocean_sampler, uv + ocean.bands[band].foam.xy, band, level);
        slope += calm * gradient.xy;
        squeeze += calm * gradient.zw;
        shear += calm * moments.z;
        hidden += calm * calm * max(moments.xy - gradient.xy * gradient.xy, vec2<f32>(0.0));
        crushed += calm * foam.xy;
        crushed_hidden += calm * calm * max(foam.zw - foam.xy * foam.xy, vec2<f32>(0.0));
    }
    // Both layers of ripples are too fine for any texel: their slopes only
    // widen the shine.
    let near = OCEAN_BANDS - 1u;
    let ripples = ocean.ripples.x * shore.calm[near];
    let rough = textureSampleLevel(ocean_moments, ocean_sampler, vec2<f32>(0.5), near, 16.0).xy;
    let variance = hidden.x + hidden.y + 2.0 * ripples * ripples * (rough.x + rough.y)
        + ocean.detail.z * shore.calm[near];
    let normal = ocean_normal(slope, squeeze, shear);
    let foam = max(
        max(ocean_foam_cover(crushed.x, crushed_hidden.x, 0.16) * 0.5,
            ocean_foam_cover(crushed.y, crushed_hidden.y, 0.07)),
        ocean_wash(flat, shore.depth, shore.open, shore.depth),
    );
    textureStore(made, id.xy, id.z, vec4<f32>(moved.y, normal.xz / normal.y, 0.0));
    textureStore(made, id.xy, id.z + SEA_LEVELS, vec4<f32>(variance, clamp(foam, 0.0, 1.0), 0.0, 0.0));
}
