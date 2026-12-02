// A skinned chain's colour from the material's last four parameter vectors,
// its second texture and its instance's own value.
//
// parameters[4]: the root's colour; [5]: the tip's; [6].x: stripes along
// the chain (product_map_b repeated); [7]: the band's colour, [7].w its
// half-width along the chain. instance_parameter.x: where the band is
// (0 at the root, 1 at the tip); .y: how brightly it shows.
#import rusty::types::Surface
#import rusty::material::{material, product_map_b, product_sampler_b}
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    let p = material.parameters;
    let along = surface.uv.y;
    let stripe = textureSample(product_map_b, product_sampler_b, vec2<f32>(surface.uv.x, along * p[6].x));
    let base = mix(p[4].rgb, p[5].rgb, along) * stripe.rgb;
    let band = 1.0 - smoothstep(0.0, p[7].w, abs(along - surface.instance_parameter.x));
    let colour = base + p[7].rgb * band * surface.instance_parameter.y;
    return finish(vec4<f32>(colour, 1.0), surface.world_position);
}
