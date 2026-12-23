#define_import_path rusty::shade

// The standard shade stage: a surface lit by the pass's lights
// (`rusty::lighting`), plus its emission, then finished (`rusty::finish`).
// Unlit materials are finished as they are. A product shader may call it and
// change its result, or shade in its own way. The surface's roughness is
// widened by how fast its normal turns across the pixel
// (`filtered_roughness`, the `SpecularAntialiasing` setting) before
// anything is lit with it, so a product that widens its own roughness calls
// `standard_radiance` and `finish` instead.

#import rusty::types::Surface
#import rusty::lighting::{standard_radiance, filtered_roughness}
#ifdef FOLIAGE
#import rusty::lighting::transmission
#endif
#import rusty::finish::finish

#ifdef SURFACE_KEPT
// The surface the fragment's guides describe (render-wgpu `motion.rs`), or
// the offline reference lights (`ray_reference.rs`): the
// one the world pass hands the shade stage, or the one a product shader
// last shades through `standard_shade`, so a product that changes its
// material and shades that gets guides of the material it drew.
var<private> guided: Surface;
#endif

fn standard_shade(surface: Surface) -> vec4<f32> {
#ifdef SURFACE_KEPT
    guided = surface;
#endif
#ifdef REFERENCE
    // Paths light it later.
    return surface.base;
#else
#ifdef UNLIT
    return finish(surface.base, surface.world_position);
#else
#ifdef FOLIAGE
    transmission = surface.transmission;
#endif
    let roughness = filtered_roughness(surface.normal, surface.roughness);
    let radiance = standard_radiance(surface.base.rgb, surface.normal, surface.world_position,
        roughness, surface.metalness, surface.occlusion) + surface.emission;
    return finish(vec4<f32>(radiance, surface.base.a), surface.world_position);
#endif
#endif
}
