#define_import_path rusty::lighting

// A standard metallic-roughness model (Lambert diffuse plus GGX specular,
// F0 0.04 tinted by metalness) under the pass's light rows, in linear light
// with no tone mapping; the sRGB target encodes the output.

#import rusty::depth::depth_flat_share
#import rusty::types::{PI, RAY_SUN, Light}
#ifdef RAY_SHADOWS
#import rusty::ray::ray_sun_shadow
#endif
#ifdef RAY_TRACE
#import rusty::ray::{ray_clear, ray_sun_transmittance, RAY_FAR}
#endif
#ifdef RAY_DIRECT
#import rusty::ray::{ray_direct_lights, DIRECT_EXACT}
#endif
#import rusty::land_weather::ground_wetness
#import rusty::clouds::{cloud_light, cloud_noise}
#import rusty::snow::{snow_cover, snow_texel, SNOW_STEEPEST, SNOW_ROUGHNESS}
#import rusty::types::Surface
#import rusty::distance_fog::{fog_color, mean_density, visibility_past}
#import rusty::finish::light_behind_fog
#import rusty::fog_reach::seen_fog_glow
#ifdef SCENE_COLOR
#import rusty::scene_reflection::{scene_reflection, scene_reflection_of, reflection_at, reflection_way}
#endif
#ifdef SCREEN_REFLECTION
#import rusty::scene_reflection::{reflection_viewport, reflection_pixel, reflection_face}
#endif
#ifdef RAY_REFLECTION
#import rusty::ray::{ray_closest, ray_lamp_clear, ray_lift}
#import rusty::ray_hit::{resolve_hit, straight_reflectance, SurfaceHit}
#endif
#ifdef SOFT_GROUND
#import rusty::ground_marks::marks_light
#endif
#import rusty::view::{frame, world_equivalent, seen_in_world, lights, shadow_maps, shadow_sampler, shadow_views, clusters, sky_specular, sky_sampler, sky_irradiance, probes, probes_sampler}
#ifdef TINTED_SHADOWS
#import rusty::view::sun_tint_maps
#endif

// The shadow atlas page's side in texels (`shadows.rs` PAGE_SIZE).
const SHADOW_PAGE_SIZE: f32 = 2048.0;
// A directional light's cascades (`shadows.rs`).
const CASCADES: u32 = 4u;
// A sun's squares held to the world, at most (render-wgpu `sun_squares.rs`).
const SQUARES: u32 = 5u;
// Over the last tenth of each cascade, blend into the next; past the last,
// to the ground's shadow in the horizon maps, or to none.
const CASCADE_BLEND: f32 = 0.1;
// The horizon maps (render-wgpu `terrain_horizon.rs` LEVELS; the far ground's
// follows them), and the texels at a map's edge a lookup keeps off.
const HORIZON_MAPS: u32 = 8u;
const HORIZON_EDGE: f32 = 2.0;
// How far along its normal a receiver looks up a layer, in that layer's
// texels at the receiver: a sloping surface rises toward the light across
// the filter's texels, so without it lit surfaces shadow themselves. A soft
// light's filter is wider.
const SHADOW_NORMAL_OFFSET: f32 = 1.5;
const SOFT_NORMAL_OFFSET: f32 = 2.5;
// How far nearer the light it looks up, in the same texels. Where two walls
// meet, a point of one lies on the other or a hair behind it, moving it along
// its own normal takes it no farther out, and a wall that faces the light has
// no slope for the casters' bias to scale with.
const LIGHT_OFFSET: f32 = 0.5;

// `light_clusters::CLUSTER_STRIDE`.
const CLUSTER_STRIDE: u32 = 64u;

// Coloured share of the sun whose shadows are rays (`RAY_SUN`) reaching what
// is being lit, in a pass that does not read them for its fragments
// (RAY_SHADOWS): such a sun has no cascades. All of it, unless the pass sent
// rays of its own and says here what they found.
var<private> traced_sun: vec3<f32> = vec3<f32>(1.0);

fn distance_attenuation(distance: f32, range: f32, decay: f32) -> f32 {
    var falloff = 1.0 / max(pow(distance, decay), 0.01);
    if range > 0.0 {
        let ratio = distance / range;
        let window = clamp(1.0 - ratio * ratio * ratio * ratio, 0.0, 1.0);
        falloff = falloff * window * window;
    }
    return falloff;
}

fn brdf_ggx(light: vec3<f32>, view: vec3<f32>, normal: vec3<f32>, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let half_vector = normalize(light + view);
    return brdf_ggx_at(clamp(dot(normal, half_vector), 0.0, 1.0), clamp(dot(normal, light), 0.0, 1.0),
        clamp(dot(normal, view), 0.0, 1.0), clamp(dot(view, half_vector), 0.0, 1.0), roughness, f0);
}

// The same from the angles' cosines.
fn brdf_ggx_at(n_dot_h: f32, n_dot_l: f32, n_dot_v: f32, v_dot_h: f32, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let alpha = roughness * roughness;
    let fresnel_weight = exp2((-5.55473 * v_dot_h - 6.98316) * v_dot_h);
    let fresnel = f0 * (1.0 - fresnel_weight) + vec3<f32>(fresnel_weight);
    let a2 = alpha * alpha;
    let gv = n_dot_l * sqrt(a2 + (1.0 - a2) * n_dot_v * n_dot_v);
    let gl = n_dot_v * sqrt(a2 + (1.0 - a2) * n_dot_l * n_dot_l);
    let visibility = 0.5 / max(gv + gl, 1e-6);
    let denominator = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    let distribution = a2 / (PI * denominator * denominator);
    return fresnel * visibility * distribution;
}

// Geometric specular antialiasing (Kaplanyan et al. 2016, as Filament
// has it): where the shading normal turns across a pixel, a GGX peak at low
// roughness lands on single pixels and jumps between them as the normal or
// the view moves. The pixel's normals are taken as a filter of variance
// `SPECULAR_AA_VARIANCE` (in the normal's screen derivatives, squared)
// added to the distribution's alpha², at most `SPECULAR_AA_THRESHOLD`, so a
// rippled or curved glossy surface shows a soft highlight rather than
// sparkle, while a flat one keeps its roughness. Off with the renderer
// setting `SpecularAntialiasing` (`Frame.modes.w`).
const SPECULAR_AA_VARIANCE: f32 = 0.25;
const SPECULAR_AA_THRESHOLD: f32 = 0.18;

// `roughness` widened by how fast `normal` turns across the pixel. It takes
// screen derivatives: call it where every fragment of the quad does
// (`rusty::shade::standard_shade` calls it on the surface it is handed).
fn filtered_roughness(normal: vec3<f32>, roughness: f32) -> f32 {
    if frame.modes.w == 0u {
        return roughness;
    }
    let dx = dpdx(normal);
    let dy = dpdy(normal);
    let kernel = min(2.0 * SPECULAR_AA_VARIANCE * (dot(dx, dx) + dot(dy, dy)), SPECULAR_AA_THRESHOLD);
    let alpha = roughness * roughness;
    return sqrt(sqrt(min(alpha * alpha + kernel, 1.0)));
}

// Point light faces: +X, -X, +Y, -Y, +Z, -Z (shadows.rs CUBE_FACES).
fn point_face(to_fragment: vec3<f32>) -> u32 {
    let a = abs(to_fragment);
    if a.x >= a.y && a.x >= a.z {
        return select(1u, 0u, to_fragment.x > 0.0);
    }
    if a.y >= a.z {
        return select(3u, 2u, to_fragment.y > 0.0);
    }
    return select(5u, 4u, to_fragment.z > 0.0);
}

// Where a receiver looks shadow layer `layer` up: moved along its normal by
// `offset` of the layer's texels at that point (a texel's width grows with
// the view's w over its x scale), then mapped into the layer's tile. `valid`
// is false outside the layer's view, which is lit.
struct ShadowLookup {
    valid: bool,
    uv: vec2<f32>,
    // The tile's texel centres the filter stays between.
    low: vec2<f32>,
    high: vec2<f32>,
    page: u32,
    depth: f32,
    // The depth `LIGHT_OFFSET` texels nearer the light, straight up the view.
    nearer: f32,
    soft: bool,
};

fn shadow_lookup(layer: u32, position: vec3<f32>, normal: vec3<f32>, offset: f32) -> ShadowLookup {
    let view = shadow_views[layer];
    let x_scale = length(vec3<f32>(view.view_proj[0].x, view.view_proj[1].x, view.view_proj[2].x));
    let at = view.view_proj * vec4<f32>(position, 1.0);
    let texel = 2.0 * at.w / (x_scale * view.params.y);
    let clip = view.view_proj * vec4<f32>(position + normal * texel * offset, 1.0);
    var lookup: ShadowLookup;
    lookup.valid = false;
    if clip.w <= 0.0 {
        return lookup;
    }
    let ndc = clip.xyz / clip.w;
    let local = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    // The step along the normal may leave the view, as it does by the edge of
    // a point light's face; the filter keeps to the tile.
    let step = 2.0 * offset / view.params.y;
    if any(local < vec2<f32>(-step)) || any(local > vec2<f32>(1.0 + step)) || ndc.z > 1.0 || ndc.z < 0.0 {
        return lookup;
    }
    let half_texel = 0.5 / SHADOW_PAGE_SIZE;
    lookup.valid = true;
    lookup.uv = view.tile.xy + local * view.tile.z;
    lookup.low = view.tile.xy + vec2<f32>(half_texel);
    lookup.high = view.tile.xy + vec2<f32>(view.tile.z - half_texel);
    lookup.page = u32(view.tile.w);
    lookup.depth = ndc.z;
    let ahead = texel * LIGHT_OFFSET;
    let depth_row = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let w_row = vec3<f32>(view.view_proj[0].w, view.view_proj[1].w, view.view_proj[2].w);
    lookup.nearer = (clip.z + ahead * length(depth_row)) / (clip.w - ahead * length(w_row));
    lookup.soft = view.params.x > 0.5;
    return lookup;
}

// Linearly filtered comparisons over a square of (2 radius + 1)² texels,
// `spacing` texels apart, kept inside the tile.
fn shadow_filter(lookup: ShadowLookup, radius: i32, spacing: f32) -> f32 {
    let step = spacing / SHADOW_PAGE_SIZE;
    var lit = 0.0;
    for (var y = -radius; y <= radius; y = y + 1) {
        for (var x = -radius; x <= radius; x = x + 1) {
            let uv = clamp(lookup.uv + vec2<f32>(f32(x), f32(y)) * step, lookup.low, lookup.high);
            lit += textureSampleCompareLevel(shadow_maps, shadow_sampler, uv, lookup.page, lookup.depth);
        }
    }
    let side = f32(2 * radius + 1);
    return lit / (side * side);
}

// `shadow_filter(lookup, 1, 1.0)`. A texel or more inside the tile its nine
// samples read four by four texels, which four gathers read for less: the
// inner texels count whole, the outer ones by how far the samples reach them.
fn shadow_filter_3(lookup: ShadowLookup) -> f32 {
    let texel = 1.0 / SHADOW_PAGE_SIZE;
    if any(lookup.uv - texel < lookup.low) || any(lookup.uv + texel > lookup.high) {
        return shadow_filter(lookup, 1, 1.0);
    }
    let at = lookup.uv * SHADOW_PAGE_SIZE - 0.5;
    let whole = floor(at);
    let past = at - whole;
    // The corners between the first and second texels, and the third and fourth.
    let near = whole * texel;
    let far = near + 2.0 * texel;
    let a = textureGatherCompare(shadow_maps, shadow_sampler, near, lookup.page, lookup.depth);
    let b = textureGatherCompare(shadow_maps, shadow_sampler, vec2<f32>(far.x, near.y), lookup.page, lookup.depth);
    let c = textureGatherCompare(shadow_maps, shadow_sampler, vec2<f32>(near.x, far.y), lookup.page, lookup.depth);
    let d = textureGatherCompare(shadow_maps, shadow_sampler, far, lookup.page, lookup.depth);
    // A gather's texels are lower left, lower right, upper right, upper left.
    let x = vec4<f32>(1.0 - past.x, 1.0, 1.0, past.x);
    let y = vec4<f32>(1.0 - past.y, 1.0, 1.0, past.y);
    let lit = dot(a, x.xyyx * y.yyxx) + dot(b, x.zwwz * y.yyxx)
        + dot(c, x.xyyx * y.wwzz) + dot(d, x.zwwz * y.wwzz);
    return lit / 9.0;
}

// Fraction of a light reaching `position` through shadow layer `layer`: a
// 3×3 PCF, or 5×5 for a soft light. Outside the layer's view is lit.
fn shadow_visibility(layer: u32, position: vec3<f32>, normal: vec3<f32>) -> f32 {
    let lookup = layer_lookup(layer, position, normal);
    if !lookup.valid {
        return 1.0;
    }
    return layer_lit(lookup);
}

// Where `position` looks `layer` up for its light.
fn layer_lookup(layer: u32, position: vec3<f32>, normal: vec3<f32>) -> ShadowLookup {
    let offset = select(SHADOW_NORMAL_OFFSET, SOFT_NORMAL_OFFSET, shadow_views[layer].params.x > 0.5);
    var lookup = shadow_lookup(layer, position, normal, offset);
    lookup.depth = lookup.nearer;
    return lookup;
}

// The share of the light a valid `layer_lookup` finds.
fn layer_lit(lookup: ShadowLookup) -> f32 {
    if lookup.soft {
        return shadow_filter(lookup, 2, 1.0);
    }
    return shadow_filter_3(lookup);
}

// Where `position` looks horizon map `layer` up: seen from above, lit where it
// stands no lower than the ground's shadow does there. It takes no offset
// along the normal: under a low sun that would shorten the shadow by many
// times as much.
fn horizon_lookup(layer: u32, position: vec3<f32>) -> ShadowLookup {
    let view = shadow_views[layer];
    let at = view.view_proj * vec4<f32>(position, 1.0);
    let local = vec2<f32>(at.x * 0.5 + 0.5, 0.5 - at.y * 0.5);
    let edge = HORIZON_EDGE / view.params.y;
    var lookup: ShadowLookup;
    lookup.valid = all(local >= vec2<f32>(edge)) && all(local <= vec2<f32>(1.0 - edge));
    lookup.uv = view.tile.xy + local * view.tile.z;
    lookup.low = view.tile.xy;
    lookup.high = view.tile.xy + view.tile.z;
    lookup.page = u32(view.tile.w);
    lookup.depth = clamp(at.z, 0.0, 1.0);
    lookup.soft = false;
    return lookup;
}

// Fraction of the sun the ground lets through to `position`, by the finest
// of the `count` horizon maps from layer `first` that holds it; toward the
// widest one's edge, and past it, all of it.
fn horizon_visibility(first: u32, count: u32, position: vec3<f32>) -> f32 {
    for (var index = 0u; index < count; index = index + 1u) {
        let lookup = horizon_lookup(first + index, position);
        if lookup.valid {
            let lit = shadow_filter_3(lookup);
            if index + 1u < count {
                return lit;
            }
            let view = shadow_views[first + index];
            let off = abs((lookup.uv - view.tile.xy) / view.tile.z * 2.0 - 1.0);
            return mix(lit, 1.0, smoothstep(0.85, 0.98, max(off.x, off.y)));
        }
    }
    return 1.0;
}

// Coloured sun transmittance in a cascade layer at `lookup` (`sun_tint_maps`,
// bound when TINTED_SHADOWS is enabled). Four bilinear taps cover a 3×3
// footprint matching `shadow_filter_3` (wider for soft lights), clamped
// inside the layer's tile.
fn shadow_tint(lookup: ShadowLookup) -> vec3<f32> {
#ifdef TINTED_SHADOWS
    let half = select(0.5, 1.0, lookup.soft) / SHADOW_PAGE_SIZE;
    let a = textureSampleLevel(sun_tint_maps, probes_sampler, clamp(lookup.uv + vec2<f32>(-half, -half), lookup.low, lookup.high), lookup.page, 0.0).rgb;
    let b = textureSampleLevel(sun_tint_maps, probes_sampler, clamp(lookup.uv + vec2<f32>(half, -half), lookup.low, lookup.high), lookup.page, 0.0).rgb;
    let c = textureSampleLevel(sun_tint_maps, probes_sampler, clamp(lookup.uv + vec2<f32>(-half, half), lookup.low, lookup.high), lookup.page, 0.0).rgb;
    let d = textureSampleLevel(sun_tint_maps, probes_sampler, clamp(lookup.uv + vec2<f32>(half, half), lookup.low, lookup.high), lookup.page, 0.0).rgb;
    return 0.25 * (a + b + c + d);
#else
    return vec3<f32>(1.0);
#endif
}

// Coloured share of a directional light reaching `position` through cascade
// layer `layer`: opaque shadow visibility times any tinted glass transmittance.
fn cascade_layer_visibility(layer: u32, position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let lookup = layer_lookup(layer, position, normal);
    if !lookup.valid {
        return vec3<f32>(1.0);
    }
    let lit = layer_lit(lookup);
    if lit <= 0.0 {
        return vec3<f32>(0.0);
    }
    return lit * shadow_tint(lookup);
}

// Coloured fraction of a directional light reaching `position` through its
// cascades from layer `first`, picked by the view depth along `forward` (the
// axis the cascades were fitted to); `splits` holds each cascade's far depth.
// A sun of squares held to the world has one more than their count in
// `forward.x`, which no axis reaches, and `splits`, then `forward.y`, hold
// how far about the camera each reaches. None without what is outdoors: a sun
// that has just come gives no light until what shades it is there.
fn cascade_visibility(
    first: u32,
    position: vec3<f32>,
    normal: vec3<f32>,
    splits: vec4<f32>,
    forward: vec3<f32>,
) -> vec3<f32> {
#ifdef INDOORS
    return vec3<f32>(0.0);
#else
    let along = position - frame.camera.xyz;
    var depth = dot(along, forward);
    var count = CASCADES;
    var ends = array<f32, SQUARES>(splits.x, splits.y, splits.z, splits.w, 0.0);
    if forward.x > 1.5 {
        depth = length(along);
        count = u32(forward.x) - 1u;
        ends[4] = forward.y;
    }
    // The horizon maps' first layer and how many there are, on the last
    // cascade's row.
    let horizon = vec2<u32>(shadow_views[first + count - 1u].params.zw);
    var start = 0.0;
    for (var index = 0u; index < count; index = index + 1u) {
        let end = ends[index];
        if depth <= end {
            var visibility = cascade_layer_visibility(first + index, position, normal);
            let blend = end - (end - start) * CASCADE_BLEND;
            if depth > blend {
                var next: vec3<f32>;
                if index + 1u < count {
                    next = cascade_layer_visibility(first + index + 1u, position, normal);
                } else {
                    next = vec3<f32>(horizon_visibility(horizon.x, horizon.y, position));
                }
                visibility = mix(visibility, next, (depth - blend) / (end - blend));
            }
            return under_ground_shadow(visibility, horizon, position);
        }
        start = end;
    }
    return vec3<f32>(horizon_visibility(horizon.x, horizon.y, position));
#endif
}

// `visibility` through a cascade, less what ground farther toward the light
// than the cascades' casters hides. `horizon` is as in `cascade_visibility`.
fn under_ground_shadow(visibility: vec3<f32>, horizon: vec2<u32>, position: vec3<f32>) -> vec3<f32> {
    let peak = max(visibility.r, max(visibility.g, visibility.b));
    if horizon.y > 0u && peak > 0.0 {
        let lookup = horizon_lookup(horizon.x + HORIZON_MAPS, position);
        if lookup.valid {
            let ground = shadow_filter_3(lookup);
            return visibility * (min(peak, ground) / peak);
        }
    }
    return visibility;
}

// Fraction of an ambient light's sky reaching `position` through its sky
// layer (`shadows.rs`): a 5×5 PCF two texels apart, about a metre across, so
// light fades in over a cave mouth.
fn sky_visibility(layer: u32, position: vec3<f32>, normal: vec3<f32>) -> f32 {
    let lookup = shadow_lookup(layer, position, normal, SHADOW_NORMAL_OFFSET);
    if !lookup.valid {
        return 1.0;
    }
    return shadow_filter(lookup, 2, 2.0);
}

// Specular reflectance of a uniform environment: Karis' analytic fit of the
// split-sum environment BRDF (no lookup texture).
fn environment_brdf_at(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let r = roughness * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + ab.y;
}

fn environment_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
#ifdef IMPOSTOR
    // The mean over the normals a card's fragment stands for, each of the
    // roughness it has itself: a needle seen at a slant mirrors the sky far
    // more than a surface as rough as all of them that faces the eye.
    let mean = normal_accord * n_dot_v;
    let off = sqrt(normal_spread(n_dot_v));
    return 0.5 * (environment_brdf_at(f0, own_roughness, clamp(mean - off, 0.0, 1.0))
        + environment_brdf_at(f0, own_roughness, clamp(mean + off, 0.0, 1.0)));
#else
    return environment_brdf_at(f0, roughness, n_dot_v);
#endif
}

// The cluster of a world position in this pass's grid: its screen tile and
// its depth slice (exponential between near and far; linear when
// orthographic).
fn fragment_cluster(world_position: vec3<f32>) -> u32 {
    let grid = frame.cluster_grid;
    let clip = frame.view_proj * vec4<f32>(world_position, 1.0);
    let ndc = clip.xyz / clip.w;
    let x = clamp(u32(max(ndc.x * 0.5 + 0.5, 0.0) * f32(grid.x)), 0u, grid.x - 1u);
    let y = clamp(u32(max(0.5 - ndc.y * 0.5, 0.0) * f32(grid.y)), 0u, grid.y - 1u);
    var slice: u32;
    if frame.cluster_depth.w == 1.0 {
        slice = u32(depth_flat_share(ndc.z) * f32(grid.z));
    } else {
        let near = frame.cluster_depth.x;
        let distance = max(clip.w, near);
        slice = u32(log(distance / near) / frame.cluster_depth.z * f32(grid.z));
    }
    slice = clamp(slice, 0u, grid.z - 1u);
    return (slice * grid.y + y) * grid.x + x;
}

// One light row's contribution to a fragment's irradiance, specular and
// environment sums (`standard_radiance`).
// What the indirect light volume (render-wgpu `probes`) gives a fragment:
// irradiance along its normal and along its reflection, how much the volume
// covers it (fading to nothing over the last cell before a place without
// probes), and the shares the ambient rows and the hemisphere, sky and other
// outside light keep.
struct ProbeLight {
    diffuse: vec3<f32>,
    reflected: vec3<f32>,
    coverage: f32,
    // The ambient rows' share: 1 - coverage where the probes see the sky, 1
    // where the ambient light is a floor the probes add to.
    ambient: f32,
    // The hemisphere rows' and the sky light's share: 1 - coverage.
    outside: f32,
};

// In probe spacings: how far along the normal the volume is sampled.
const PROBE_NORMAL_OFFSET: f32 = 0.3;

// The volume is kept in bricks of 8 probes a side, each in a slot of the
// texture: 9 texels a side, the last those of the bricks beside it, and one
// slab of them after the other. The texture's first layers say which slot a
// brick has, for a window of bricks around the volume that wraps
// (render-wgpu `probes/pool.rs`, whose constants these are).
const PROBE_SIDE: i32 = 8;
const PROBE_SLOT: i32 = 9;
const PROBE_SLOTS: i32 = 8;
const PROBE_LAYERS: i32 = 8;
const PROBE_WINDOW: vec3<i32> = vec3<i32>(64, 32, 64);

// The slot plus one of a brick, counted from the window's first; less than
// zero where a brick around it is missing, 0 for a brick without probes.
fn probe_slot(brick: vec3<i32>) -> i32 {
    if any(brick < vec3<i32>(0)) || any(brick >= PROBE_WINDOW) {
        return 0;
    }
    let first = i32(frame.probes.x);
    let row = first / PROBE_WINDOW.x;
    let at = (brick + vec3<i32>(first, row, row / PROBE_WINDOW.y)) & (PROBE_WINDOW - vec3<i32>(1));
    let four = textureLoad(probes, vec3<i32>((at.x >> 2u) | ((at.y & 3) << 4u), at.z, at.y >> 2u), 0);
    return i32(four[at.x & 3]);
}

// `texel` is the sample in the first slab. `compact`
// reads the one-slab encoding a software adapter uploads: the ambient
// coefficient's colour with the vertical coefficient's luminance, which takes
// the ambient's hue; one filtered read instead of three, and no horizontal
// direction.
fn probe_sh(texel: vec3<f32>, size: vec3<f32>, d: vec3<f32>, compact: bool) -> vec3<f32> {
    let slab = vec3<f32>(0.0, 0.0, f32(PROBE_SLOT));
    let basis = vec4<f32>(0.282095, 0.488603 * d.y, 0.488603 * d.z, 0.488603 * d.x);
    if compact {
        let a = textureSampleLevel(probes, probes_sampler, texel / size, 0.0);
        let luminance = max(dot(a.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4);
        return max(a.rgb * (basis.x + a.w * basis.y / luminance), vec3<f32>(0.0));
    }
    let r = textureSampleLevel(probes, probes_sampler, texel / size, 0.0);
    let g = textureSampleLevel(probes, probes_sampler, (texel + slab) / size, 0.0);
    let b = textureSampleLevel(probes, probes_sampler, (texel + 2.0 * slab) / size, 0.0);
    return max(vec3<f32>(dot(r, basis), dot(g, basis), dot(b, basis)), vec3<f32>(0.0));
}

// Along one axis of a probe cell: where a sample `within` it reads, on its own
// side of the wall across the cell, given where it reads along the next axis
// and the one after it. `walls` packs the wall's place on each of the four
// edges along the axis (render-wgpu `probes` `cell_walls`), three bits each:
// sevenths of the cell, 7 where no wall crosses the edge. Between the edges
// the wall lies as their places do. `ahead` is the place compared with it:
// farther off the surface than the sample, as the surface's own wall is behind
// both. The sample moves to its side by the share of the face that the edges
// with a wall have, so light through an opening still reaches it.
fn beside_wall(within: f32, ahead: f32, next: vec2<f32>, walls: u32) -> f32 {
    let place = (vec4<u32>(walls) >> vec4<u32>(0u, 3u, 6u, 9u)) & vec4<u32>(7u);
    let near = 1.0 - next;
    let weight = vec4<f32>(near.x * near.y, next.x * near.y, near.x * next.y, next.x * next.y);
    let walled = select(weight, vec4<f32>(0.0), place == vec4<u32>(7u));
    let share = dot(walled, vec4<f32>(1.0));
    let side = select(0.0, 1.0, (ahead * 7.0 - 0.5) * share > dot(walled, vec4<f32>(place)));
    return mix(within, side, share);
}

// The sample `local` (in probe cells from the brick's first probe, whose
// texel is `first`) of a surface facing `normal`, kept on its side of the
// walls across its cell, which the slab after the irradiance slabs holds: so
// light beyond a wall thinner than the spacing does not reach it, and it
// changes continuously from cell to cell. In a corner each axis hangs on the
// others: the second time round they are in place. One unfiltered read;
// hardware adapters only.
fn probe_cell_side(local: vec3<f32>, normal: vec3<f32>, first: vec3<i32>) -> vec3<f32> {
    let low = floor(local);
    let within = local - low;
    let ahead = within + normal * PROBE_NORMAL_OFFSET;
    let texel = textureLoad(probes, first + vec3<i32>(low) + vec3<i32>(0, 0, 3 * PROBE_SLOT), 0);
    let walls = vec3<u32>(vec3<i32>(texel.xyz) + 2048);
    var kept = within;
    for (var time = 0; time < 2; time++) {
        kept.x = beside_wall(within.x, ahead.x, kept.yz, walls.x);
        kept.y = beside_wall(within.y, ahead.y, kept.zx, walls.y);
        kept.z = beside_wall(within.z, ahead.z, kept.xy, walls.z);
    }
    return low + kept;
}

// `want_reflected` asks for the irradiance along the reflection too (metals,
// and every surface while the sky's light is on); the other sample is skipped.
fn probe_light(position: vec3<f32>, normal: vec3<f32>, reflected: vec3<f32>, want_reflected: bool) -> ProbeLight {
    var result = ProbeLight(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, 1.0, 1.0);
    let mode = frame.probes.z;
    if mode < 0.5 {
        return result;
    }
    let place = (position - frame.probe_grid.xyz) / frame.probes.y + normal * PROBE_NORMAL_OFFSET;
    let brick = vec3<i32>(floor(place / f32(PROBE_SIDE)));
    let slot = probe_slot(brick);
    if slot == 0 {
        return result;
    }
    // The compact encoding keeps no walls: its one read is all a software
    // adapter's world pass affords.
    let compact = mode > 2.5;
    let at = abs(slot) - 1;
    let slabs = select(4, 2, compact);
    let first = vec3<i32>(
        (at & (PROBE_SLOTS - 1)) * PROBE_SLOT,
        ((at / PROBE_SLOTS) & (PROBE_SLOTS - 1)) * PROBE_SLOT,
        PROBE_LAYERS + at / (PROBE_SLOTS * PROBE_SLOTS) * PROBE_SLOT * slabs,
    );
    let size = vec3<f32>(textureDimensions(probes));
    var local = clamp(place - vec3<f32>(brick * PROBE_SIDE), vec3<f32>(0.0), vec3<f32>(f32(PROBE_SIDE) - 1e-3));
    let texel = vec3<f32>(first) + vec3<f32>(0.5);
    var coverage = 1.0;
    if slot < 0 {
        let last = vec3<f32>(0.0, 0.0, f32((slabs - 1) * PROBE_SLOT));
        coverage = textureSampleLevel(probes, probes_sampler, (texel + local + last) / size, 0.0).w;
        if coverage <= 0.0 {
            return result;
        }
    }
    if !compact {
        local = probe_cell_side(local, normal, first);
    }
    let floor_ambient = mode == 2.0 || mode == 4.0;
    result.diffuse = probe_sh(texel + local, size, normal, compact);
    if want_reflected {
        result.reflected = probe_sh(texel + local, size, reflected, compact);
    }
    result.coverage = coverage;
    result.outside = 1.0 - coverage;
    result.ambient = select(1.0 - coverage, 1.0, floor_ambient);
    return result;
}

// How far a light's diffuse reaches past the terminator (`splat_light.wgsl`
// sets it from its run; `SplatAppearance::diffuse_wrap`): a surface turned
// up to this cosine away still takes some, falling off smoothly.
#ifdef DIFFUSE_WRAP
var<private> diffuse_wrap: f32;
#endif

// A leaf (FOLIAGE): the share of the light on its far side that comes through
// (`rusty::shade` sets it from the surface), and that light, summed as the
// near side's irradiance is.
#ifdef FOLIAGE
var<private> transmission: vec3<f32>;
var<private> transmitted: vec3<f32>;
#endif

// How alike the normals a card's fragment stands for are (IMPOSTOR,
// `rusty::card`): the length of their mean, 1 where they are one.
#ifdef IMPOSTOR
var<private> normal_accord: f32;
// The roughness of each of them, as its mesh draws it (`filtered_roughness`).
var<private> own_roughness: f32;

// The variance of how far they face a direction that their mean's faces by
// `along`.
fn normal_spread(along: f32) -> f32 {
    let edge = 2.0 * normal_accord - 1.0;
    let square = (1.0 + edge + edge * edge) / 3.0;
    return max(mix(0.5 - 0.5 * square, square - normal_accord * normal_accord, along * along), 0.0);
}

// The roughness of a surface of `roughness` whose normals agree by
// `normal_accord`: its lobe widened by their variance, that of the von
// Mises-Fisher distribution with the same mean.
fn spread_roughness(roughness: f32) -> f32 {
    let agreed = clamp(normal_accord, 0.0, 0.9999);
    let variance = (1.0 - agreed * agreed) / max(agreed * (3.0 - agreed * agreed), 1e-3);
    let alpha = roughness * roughness;
    let filtered = select(0.0, min(2.0 * variance, SPECULAR_AA_THRESHOLD), frame.modes.w != 0u);
    own_roughness = sqrt(sqrt(min(alpha * alpha + filtered, 1.0)));
    return sqrt(sqrt(min(alpha * alpha + 2.0 * variance, 1.0)));
}
#endif

// What a light of `color` arriving along `direction` adds: `facing` is the
// share its angle to the surface lets in.
fn add_incident(
    color: vec3<f32>,
    attenuation: f32,
    facing: f32,
    direction: vec3<f32>,
    f0: vec3<f32>,
    view: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
    irradiance: ptr<function, vec3<f32>>,
    specular: ptr<function, vec3<f32>>,
) {
    let incident = color * attenuation * facing;
    *irradiance += incident;
#ifdef FOLIAGE
    transmitted += color * attenuation * light_facing(-normal, direction);
#endif
#ifdef DIFFUSE_WRAP
    // Only the diffuse wraps: a highlight needs the light in front.
    let lit = color * attenuation * clamp(dot(normal, direction), 0.0, 1.0);
    *specular += lit * brdf_ggx(direction, view, normal, roughness, f0);
#else
#ifdef IMPOSTOR
    // The highlight of normals spread about the mean: `roughness` holds how
    // far (`spread_roughness`), the light and the view the mean shares they
    // have of them, and few face both where one is behind the other.
    let half_vector = normalize(direction + view);
    let v_dot_h = clamp(dot(view, half_vector), 0.0, 1.0);
    let both = mix(1.41421 * v_dot_h, 1.0, normal_accord * normal_accord);
    *specular += incident * both * brdf_ggx_at(clamp(dot(normal, half_vector), 0.0, 1.0), facing,
        light_facing(normal, view), v_dot_h, roughness, f0);
#else
    *specular += incident * brdf_ggx(direction, view, normal, roughness, f0);
#endif
#endif
}

// The share of the light a surface turned `direction`'s way takes.
fn light_facing(normal: vec3<f32>, direction: vec3<f32>) -> f32 {
#ifdef DIFFUSE_WRAP
    return clamp((dot(normal, direction) + diffuse_wrap) / (1.0 + diffuse_wrap), 0.0, 1.0);
#else
#ifdef IMPOSTOR
    // The mean over normals spread evenly over the cap about `normal` whose
    // mean is as long as theirs: from how far they spread along the light,
    // within a few hundredths of the mean of each one's share.
    let along = dot(normal, direction);
    let mean = normal_accord * along;
    return clamp(0.5 * (mean + sqrt(mean * mean + 0.75 * normal_spread(along))), 0.0, 1.0);
#else
    return clamp(dot(normal, direction), 0.0, 1.0);
#endif
#endif
}

// The normal of the side a light along `direction` falls on, and the share it
// takes there: the near side, or a leaf's far one. What a light reaches and
// where its shadow is looked up go by it.
struct LitSide {
    normal: vec3<f32>,
    facing: f32,
};

fn lit_side(normal: vec3<f32>, direction: vec3<f32>, facing: f32) -> LitSide {
#ifdef FOLIAGE
    if dot(normal, direction) < 0.0 {
        return LitSide(-normal, light_facing(-normal, direction));
    }
#endif
    return LitSide(normal, facing);
}

// A point (`kind` 3) or spot (4) light. A cluster names no other kind
// (`is_global`, `light_clusters.wgsl`), so a fragment's cluster calls
// this alone, and the sky, sun, cascade and cloud code is in `add_light`
// only: a shader compiler makes a copy of everything a call reaches at
// each place that calls it.
fn add_ranged_light(
    light: Light,
    kind: u32,
    f0: vec3<f32>,
    view: vec3<f32>,
    normal: vec3<f32>,
    world_position: vec3<f32>,
    roughness: f32,
    irradiance: ptr<function, vec3<f32>>,
    specular: ptr<function, vec3<f32>>,
) {
    let to_light = light.position_range.xyz - world_position;
    let distance = length(to_light);
    let direction = to_light / max(distance, 1e-6);
    var attenuation = distance_attenuation(distance, light.position_range.w, light.direction_decay.w);
    if kind == 4u {
        let angle = dot(-direction, normalize(light.direction_decay.xyz));
        attenuation = attenuation * smoothstep(light.extra.x, light.extra.y, angle);
    }
    let facing = light_facing(normal, direction);
    // A light that cannot reach the fragment needs no shadow lookup.
    let shadow = u32(light.extra.w);
    let lit = lit_side(normal, direction, facing);
    if shadow > 0u && attenuation * lit.facing > 0.0 {
        var layer = shadow - 1u;
        if kind == 3u {
            layer += point_face(world_position - light.position_range.xyz);
        }
        attenuation = attenuation * shadow_visibility(layer, world_position, lit.normal);
    }
    add_incident(light.color_kind.rgb, attenuation, facing, direction, f0, view, normal, roughness,
        irradiance, specular);
}

fn add_light(
    index: u32,
    f0: vec3<f32>,
    view: vec3<f32>,
    normal: vec3<f32>,
    world_position: vec3<f32>,
    roughness: f32,
    occlusion: f32,
    reflected: vec3<f32>,
    probe_ambient: f32,
    probe_outside: f32,
    irradiance: ptr<function, vec3<f32>>,
    specular: ptr<function, vec3<f32>>,
    environment: ptr<function, vec3<f32>>,
    sky_open: ptr<function, f32>,
) {
    let light = lights[index];
    let kind = u32(light.color_kind.w);
    let color = light.color_kind.rgb;
    if kind == 0u {
#ifndef RAY_GI
        let sky_layer = u32(light.extra.w);
        var sky = 1.0;
        if sky_layer > 0u {
            sky = sky_visibility(sky_layer - 1u, world_position, normal);
        }
        *irradiance += color * occlusion * sky * probe_ambient;
#ifdef FOLIAGE
        transmitted += color * occlusion * sky * probe_ambient;
#endif
        *environment += color * occlusion * sky * probe_ambient;
        if sky_layer > 0u {
            *sky_open = min(*sky_open, sky);
        }
#endif
    } else if kind == 1u {
#ifndef RAY_GI
#ifdef IMPOSTOR
        let upward = normal.y * normal_accord;
#else
        let upward = normal.y;
#endif
        *irradiance += mix(light.extra.rgb, color, 0.5 * upward + 0.5) * occlusion * probe_outside;
#ifdef FOLIAGE
        transmitted += mix(light.extra.rgb, color, 0.5 - 0.5 * upward) * occlusion * probe_outside;
#endif
        *environment += mix(light.extra.rgb, color, 0.5 * reflected.y + 0.5) * occlusion * probe_outside;
#endif
    } else if kind == 2u {
        let direction = -normalize(light.direction_decay.xyz);
        var sun_tint = vec3<f32>(1.0);
        let facing = light_facing(normal, direction);
        // A light that cannot reach the fragment needs no shadow lookup.
        let shadow = u32(light.extra.w);
        let lit = lit_side(normal, direction, facing);
        if shadow > 0u && lit.facing > 0.0 {
            if shadow == RAY_SUN {
                // The sun whose shadows are traced as rays: its
                // cascades are not drawn.
#ifdef RAY_SHADOWS
                sun_tint = ray_sun_shadow(world_position, lit.normal, direction, distance(world_position, frame.camera.xyz));
#else
                sun_tint = traced_sun;
#endif
            } else {
                sun_tint = cascade_visibility(shadow - 1u, world_position, lit.normal, light.position_range, light.extra.xyz);
            }
        }
        var attenuation = 1.0;
        if any(sun_tint > vec3<f32>(0.0)) && lit.facing > 0.0 {
            // The cloud layer shades the sun and moon, drifting with it.
            attenuation = attenuation * cloud_light(world_equivalent(world_position), direction);
#ifdef SOFT_GROUND
            // No map or ray has the marks: they shade themselves.
            attenuation = attenuation * marks_light(world_position, direction);
#endif
        }
        add_incident(color * sun_tint, attenuation, facing, direction, f0, view, normal, roughness, irradiance, specular);
    } else {
        add_ranged_light(light, kind, f0, view, normal, world_position, roughness, irradiance, specular);
    }
}

#ifdef RAY_DIRECT
// Whether rays bring a light's direct light (`ray_direct.wgsl`): every one
// that casts shadows. The loops over the light rows leave it out.
fn traced(light: Light) -> bool {
    return light.color_kind.w > 1.5 && light.extra.w > 0.0;
}

// `share` of what a light that rays found reaching the fragment adds.
fn add_traced_light(
    light: Light,
    share: f32,
    sun_tint: vec3<f32>,
    f0: vec3<f32>,
    view: vec3<f32>,
    normal: vec3<f32>,
    world_position: vec3<f32>,
    roughness: f32,
    irradiance: ptr<function, vec3<f32>>,
    specular: ptr<function, vec3<f32>>,
) {
    let kind = u32(light.color_kind.w);
    var direction = -normalize(light.direction_decay.xyz);
    var attenuation = share;
    var color = light.color_kind.rgb;
    if kind == 2u {
        color *= sun_tint;
        attenuation *= cloud_light(world_equivalent(world_position), direction);
#ifdef SOFT_GROUND
        attenuation *= marks_light(world_position, direction);
#endif
    } else {
        let to_light = light.position_range.xyz - world_position;
        let distance = length(to_light);
        let axis = -direction;
        direction = to_light / max(distance, 1e-6);
        attenuation *= distance_attenuation(distance, light.position_range.w, light.direction_decay.w);
        if kind == 4u {
            attenuation *= smoothstep(light.extra.x, light.extra.y, dot(-direction, axis));
        }
    }
    add_incident(color, attenuation, light_facing(normal, direction), direction, f0, view, normal,
        roughness, irradiance, specular);
}
#endif

// The sky's irradiance along `normal`: its harmonics' sum there.
fn sky_irradiance_along(normal: vec3<f32>) -> vec3<f32> {
#ifdef IMPOSTOR
    // The mean over the normals a card's fragment stands for.
    let d = normal * normal_accord;
    let square = dot(d, d);
#else
    let d = normal;
    let square = 1.0;
#endif
    return sky_irradiance[0].rgb * 0.282095
        + sky_irradiance[1].rgb * (0.488603 * d.y)
        + sky_irradiance[2].rgb * (0.488603 * d.z)
        + sky_irradiance[3].rgb * (0.488603 * d.x)
        + sky_irradiance[4].rgb * (1.092548 * d.x * d.y)
        + sky_irradiance[5].rgb * (1.092548 * d.y * d.z)
        + sky_irradiance[6].rgb * (0.315392 * (3.0 * d.z * d.z - square))
        + sky_irradiance[7].rgb * (1.092548 * d.x * d.z)
        + sky_irradiance[8].rgb * (0.546274 * (d.x * d.x - d.y * d.y));
}


// Whether a dielectric reflects the ambient and hemisphere environment as
// metals do: water (WATER) mirrors its surroundings by Fresnel even where no
// sky cube is lit.
#ifdef WATER
const MIRRORS_ENVIRONMENT: f32 = 1.0;
#else
const MIRRORS_ENVIRONMENT: f32 = 0.0;
#endif

#ifdef RAY_REFLECTION
// The most lamps a surface seen in a reflection sends a ray to: the strongest
// there, by one ray each. The rest light it by the share of those that got
// through.
const REFLECTED_LAMPS: u32 = 4u;

// What a lamp (a point or spot light) gives a surface at `position` that
// nothing hides it from.
fn lamp_irradiance(light: Light, position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let to_light = light.position_range.xyz - position;
    let distance = length(to_light);
    let direction = to_light / max(distance, 1e-6);
    var attenuation = distance_attenuation(distance, light.position_range.w, light.direction_decay.w);
    if u32(light.color_kind.w) == 4u {
        attenuation *= smoothstep(light.extra.x, light.extra.y, dot(-direction, normalize(light.direction_decay.xyz)));
    }
    return light.color_kind.rgb * attenuation * max(dot(normal, direction), 0.0);
}

// How much of the casting directional `light` reaches what a ray met. By the
// first of its cascades that holds the place, as the view has it: a ray toward
// a low sun goes through all that stands between, leaf by leaf. A mirror shows
// places beside the view and behind it too, so no depth tells which one.
fn sun_at_hit(light: Light, position: vec3<f32>, normal: vec3<f32>, start: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    let shadow = u32(light.extra.w);
    if frame.water.w > 0.0 && shadow > 0u && shadow != RAY_SUN {
        let first = shadow - 1u;
        let count = select(CASCADES, u32(light.extra.x) - 1u, light.extra.x > 1.5);
        for (var index = 0u; index < count; index++) {
            let lookup = layer_lookup(first + index, position, normal);
            if lookup.valid {
                let ground = vec2<u32>(shadow_views[first + count - 1u].params.zw);
                let lit = layer_lit(lookup);
                let vis = select(vec3<f32>(0.0), lit * shadow_tint(lookup), lit > 0.0);
                return under_ground_shadow(vis, ground, position);
            }
        }
    }
    return ray_sun_transmittance(start, direction, RAY_FAR);
}

// The light the surface a ray met sends back along it, toward `view`: its
// own, and what the pass's lights, the probes and the sky give it. It may
// stand anywhere, outside the view too, where the clusters say nothing: every
// light is looked at, and cascades or rays tell which reach it. Its
// shine is of the sky and the probes alone, and on the sea of the sun.
fn hit_radiance(hit: SurfaceHit, view: vec3<f32>) -> vec3<f32> {
    let position = hit.position;
    let normal = hit.normal;
    let start = position + hit.geometric_normal * ray_lift(distance(position, frame.camera.xyz));
    let along = reflect(-view, normal);
    let probe = probe_light(position, normal, along, true);
    var irradiance = vec3<f32>(0.0);
    var environment = vec3<f32>(0.0);
    var open = 1.0;
    // The strongest lamps, and what the others give.
    var rows = vec4<u32>(0u);
    var strengths = vec4<f32>(0.0);
    var others = vec3<f32>(0.0);
    var glitter = vec3<f32>(0.0);
    for (var index = frame.counts.y; index < frame.counts.y + frame.counts.x; index++) {
        let light = lights[index];
        let kind = u32(light.color_kind.w);
        let color = light.color_kind.rgb;
        if kind == 0u {
            let layer = u32(light.extra.w);
            var sky = 1.0;
            if layer > 0u {
                sky = sky_visibility(layer - 1u, position, normal);
                open = min(open, sky);
            }
            irradiance += color * sky * probe.ambient;
            environment += color * sky * probe.ambient;
        } else if kind == 1u {
            irradiance += mix(light.extra.rgb, color, 0.5 * normal.y + 0.5) * probe.outside;
            environment += mix(light.extra.rgb, color, 0.5 * along.y + 0.5) * probe.outside;
        } else if kind == 2u {
            let direction = -normalize(light.direction_decay.xyz);
            let facing = max(dot(normal, direction), 0.0);
            var reaching = vec3<f32>(0.0);
            if facing > 0.0 {
                reaching = vec3<f32>(1.0);
                if light.extra.w > 0.0 {
                    reaching = sun_at_hit(light, position, normal, start, direction);
                }
            }
            if any(reaching > vec3<f32>(0.0)) {
                let given = color * facing * reaching * cloud_light(world_equivalent(position), direction);
                irradiance += given;
                if hit.sea {
                    glitter += given * brdf_ggx(direction, view, normal, hit.material.roughness, straight_reflectance(hit.material));
                }
            }
        } else {
            let given = lamp_irradiance(light, position, normal);
            var strength = given.x + given.y + given.z;
            if light.extra.w <= 0.0 {
                // It casts nothing, so nothing hides it.
                irradiance += given;
            } else if strength > 0.0 {
                others += given;
                // It takes the place of the first weaker one, that one of the next.
                var row = index + 1u;
                for (var slot = 0u; slot < REFLECTED_LAMPS; slot++) {
                    if strength > strengths[slot] {
                        let weaker = strengths[slot];
                        let its = rows[slot];
                        strengths[slot] = strength;
                        rows[slot] = row;
                        strength = weaker;
                        row = its;
                    }
                }
            }
        }
    }
    var reached = 0.0;
    var looked = 0.0;
    for (var slot = 0u; slot < REFLECTED_LAMPS; slot++) {
        if rows[slot] == 0u {
            break;
        }
        let light = lights[rows[slot] - 1u];
        let given = lamp_irradiance(light, position, normal);
        others -= given;
        looked += strengths[slot];
        if ray_lamp_clear(start, light.position_range.xyz) {
            irradiance += given;
            reached += strengths[slot];
        }
    }
    irradiance += max(others, vec3<f32>(0.0)) * (reached / max(looked, 1e-9));
    irradiance += probe.diffuse * probe.coverage;
    let material = hit.material;
    let f0 = straight_reflectance(material);
    var shine = material.metallic * (environment + probe.reflected * probe.coverage);
    let sky_intensity = frame.sky_light.x;
    if sky_intensity > 0.0 {
        let sky = sky_intensity * open * probe.outside;
        irradiance += max(sky_irradiance_along(normal), vec3<f32>(0.0)) * sky;
        shine = textureSampleLevel(sky_specular, sky_sampler, along, material.roughness * frame.sky_light.y).rgb * sky
            + probe.reflected / PI * probe.coverage;
    }
    return hit.emission + glitter + material.base_color * (1.0 - material.metallic) * irradiance / PI
        + shine * environment_brdf(f0, material.roughness, clamp(dot(normal, view), 0.0, 1.0));
}

// What a ray from the surface at `position` along `direction` meets: rgb the
// light it sends back, a 1; all 0 where it meets nothing. `normal` is the
// side of the surface it leaves by.
fn traced_reflection(position: vec3<f32>, normal: vec3<f32>, direction: vec3<f32>) -> vec4<f32> {
    let origin = position + normal * ray_lift(distance(position, frame.camera.xyz));
    let met = ray_closest(origin, direction, RAY_FAR);
    if !met.hit {
        return vec4<f32>(0.0);
    }
    let hit = resolve_hit(met, origin, direction);
    return vec4<f32>(through_fog(hit_radiance(hit, -direction), position, direction, distance(origin, hit.position)), 1.0);
}
#endif

#ifdef SCENE_COLOR
// The scene a surface at `position` reflects along `direction`, leaving it by
// its side `normal`: rgb its light, a the share of the reflection it stands
// for, the environment taking the rest. First what the view shows of it
// (`scene_reflection_of`), then, for as much as that is unsure of, what a ray
// meets (RAY_REFLECTION, the view's traced reflections).
fn scene_along(
    position: vec3<f32>,
    normal: vec3<f32>,
    direction: vec3<f32>,
    viewport: vec4<f32>,
    pixel: vec2<f32>,
) -> vec4<f32> {
    var found = vec4<f32>(0.0);
    if frame.water.y > 0.0 {
        found = scene_reflection_of(position, direction, viewport, pixel);
        if found.a > 0.0 {
            found = vec4<f32>(through_seen_fog(found.rgb, position, direction, reflection_way, reflection_at), found.a);
        }
    }
#ifdef RAY_REFLECTION
    if found.a < 1.0 {
        let traced = traced_reflection(position, normal, direction);
        let share = (1.0 - found.a) * traced.a;
        let whole = found.a + share;
        found = vec4<f32>((found.rgb * found.a + traced.rgb * share) / max(whole, 1e-4), whole);
    }
#endif
    return found;
}
#endif

#ifdef SCREEN_REFLECTION
// How far above its face (the cosine to it) a normal map's reflected ray is
// kept: one that went under it would meet the surface it leaves.
const REFLECTION_ABOVE: f32 = 0.01;

// How much of a surface's colour is not thinned by its alpha: its shine and
// its reflection, and the share of what is behind it that they take
// (`world.wgsl` `glass`).
var<private> mirrored: vec4<f32>;

// How much of its surroundings a reflecting material of `roughness` mirrors:
// in full below half the material's roughness limit, fading out toward it,
// and none at or past it.
fn mirroring(roughness: f32) -> f32 {
    let limit = reflection_pixel.z;
    if roughness >= limit {
        return 0.0;
    }
    return 1.0 - smoothstep(0.5 * limit, limit, roughness);
}

// A reflecting material's reflection of the scene, from `position` along
// `direction`, for a surface that mirrors `share` of it.
fn screen_reflection(position: vec3<f32>, direction: vec3<f32>, share: f32) -> vec4<f32> {
    if share <= 0.0 {
        return vec4<f32>(0.0);
    }
    let under = max(REFLECTION_ABOVE - dot(direction, reflection_face), 0.0);
    let kept = normalize(direction + reflection_face * under);
    return scene_along(position, reflection_face, kept, reflection_viewport, reflection_pixel.xy)
        * vec4<f32>(1.0, 1.0, 1.0, share);
}
#endif

// Diffuse plus GGX specular from every light row of the pass, before
// emission. `occlusion` scales the ambient and hemisphere (indirect) light
// only, as does an ambient light's sky layer. Metals tint specular and lose
// diffuse; they reflect ambient and hemisphere light as a uniform
// environment (the hemisphere along the reflection), while dielectrics take
// that light as diffuse only (except water, which reflects it by Fresnel
// too, `MIRRORS_ENVIRONMENT`, and a reflecting material where it finds
// nothing of the scene, `mirroring`). With the sky's light on, the sky adds its
// irradiance to the diffuse light and every surface reflects the sky,
// prefiltered by its roughness, in place of that uniform environment; the
// ambient light's sky layer and `occlusion` scale both, as they scale
// ambient light.
fn standard_radiance(
    albedo: vec3<f32>,
    normal: vec3<f32>,
    world_position: vec3<f32>,
    roughness: f32,
    metalness: f32,
    occlusion: f32,
) -> vec3<f32> {
    let f0 = mix(vec3<f32>(0.04), albedo, metalness);
    let view = normalize(frame.camera.xyz - world_position);
    var irradiance = vec3<f32>(0.0);
    var specular = vec3<f32>(0.0);
    // Ambient and hemisphere light seen along the reflection.
    var environment = vec3<f32>(0.0);
    // How open the sky above is, through an ambient light's sky layer.
    var sky_open = 1.0;
    let reflected = reflect(-view, normal);
    // The place, normal and reflection by which the probes and the sky's light
    // are read, which stand in the world. All that is held takes the light of
    // the camera's own place, from which `probe_grid` is measured: a weapon
    // that reaches into a wall is not lit from inside it.
    var place = world_position;
    var facing = normal;
    var along = reflected;
#ifdef HELD
    place = vec3<f32>(0.0);
    facing = seen_in_world(facing);
    along = seen_in_world(along);
#endif
    // Inside the indirect light volume its probes stand in for the ambient
    // and hemisphere rows and the sky's light.
#ifdef RAY_GI
    // Rays bring the indirect light after this pass (`ray_gi.wgsl`): only
    // the lights' direct light is drawn here.
    let probe = ProbeLight(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, 0.0, 0.0);
#else
    let environment_share = max(metalness, MIRRORS_ENVIRONMENT);
#ifdef SCREEN_REFLECTION
    let mirrors = mirroring(roughness);
#else
    let mirrors = 0.0;
#endif
    let probe = probe_light(place, facing, along,
        environment_share > 0.0 || mirrors > 0.0 || frame.sky_light.x > 0.0);
#endif
    // The lights every fragment takes, by one index for all of them: the
    // global list when clustered, every light of the pass otherwise.
    let clustered = frame.cluster_grid.w == 1u;
    let global_base = frame.cluster_grid.x * frame.cluster_grid.y * frame.cluster_grid.z * CLUSTER_STRIDE;
    var everywhere = frame.counts.x;
    if clustered {
        everywhere = min(clusters[global_base], CLUSTER_STRIDE - 1u);
    }
    for (var slot = 0u; slot < everywhere; slot = slot + 1u) {
        var index = frame.counts.y + slot;
        if clustered {
            index = clusters[global_base + 1u + slot];
        }
#ifdef RAY_DIRECT
        if traced(lights[index]) {
            continue;
        }
#endif
        add_light(index, f0, view, normal, world_position, roughness, occlusion, reflected,
            probe.ambient, probe.outside, &irradiance, &specular, &environment, &sky_open);
    }
    if clustered {
        // The fragment's cluster: point and spot lights with a range,
        // the only lights a cluster names (`is_global` in
        // `light_clusters.wgsl` keeps every other out; change the two
        // together, or a light goes missing). A loop of its own, because
        // the loop above reads the same rows for every fragment and
        // this one does not: together, every light's row and kind would
        // differ per fragment, and the sun and sky lose the branches a
        // GPU takes once for all fragments.
        let base = fragment_cluster(world_position) * CLUSTER_STRIDE;
        let count = min(clusters[base], CLUSTER_STRIDE - 1u);
        for (var slot = 0u; slot < count; slot = slot + 1u) {
            let light = lights[clusters[base + 1u + slot]];
#ifdef RAY_DIRECT
            if traced(light) {
                continue;
            }
#endif
            add_ranged_light(light, u32(light.color_kind.w), f0, view, normal, world_position, roughness,
                &irradiance, &specular);
        }
    }
#ifdef RAY_DIRECT
    // The lights rays found reaching the fragment: some alone, and one
    // that stands for others by its share.
    var reaching = ray_direct_lights(distance(world_position, frame.camera.xyz), normal);
    for (var slot = 0u; slot <= DIRECT_EXACT; slot = slot + 1u) {
        if reaching.rows.x > 0u {
            add_traced_light(lights[frame.counts.y + reaching.rows.x - 1u],
                select(1.0, reaching.share, slot == DIRECT_EXACT), reaching.sun_tints[slot], f0, view, normal, world_position, roughness,
                &irradiance, &specular);
        }
        reaching.rows = vec4<u32>(reaching.rows.yzw, reaching.drawn);
    }
#ifndef RAY_GI
    // Inside an indirect light volume the parts that glow are in its probes.
    let glow = reaching.glow * (1.0 - probe.coverage);
    if glow.x + glow.y + glow.z > 0.0 {
        add_incident(glow, 1.0, light_facing(normal, reaching.glow_toward), reaching.glow_toward, f0, view, normal,
            roughness, &irradiance, &specular);
    }
#endif
#endif
#ifdef RAY_GI
#ifdef FOLIAGE
    irradiance += transmitted * transmission;
#endif
    return albedo * (1.0 - metalness) * irradiance / PI + specular;
#else
    irradiance += probe.diffuse * occlusion * probe.coverage;
#ifdef FOLIAGE
    // The near side's probe light stands for the far side's.
    transmitted += probe.diffuse * occlusion * probe.coverage;
#endif
    environment += probe.reflected * occlusion * probe.coverage;
    let n_dot_v = clamp(dot(normal, view), 0.0, 1.0);
    var reflection = environment_share * environment * environment_brdf(f0, roughness, n_dot_v);
    let sky_intensity = frame.sky_light.x;
    if sky_intensity > 0.0 {
        let sky = sky_intensity * occlusion * sky_open * probe.outside;
        irradiance += max(sky_irradiance_along(facing), vec3<f32>(0.0)) * sky;
#ifdef FOLIAGE
        transmitted += max(sky_irradiance_along(-facing), vec3<f32>(0.0)) * sky;
#endif
        let prefiltered = textureSampleLevel(sky_specular, sky_sampler, along, roughness * frame.sky_light.y).rgb;
        reflection = (prefiltered * sky + probe.reflected / PI * occlusion * probe.coverage)
            * environment_brdf(f0, roughness, n_dot_v);
    }
#ifdef SCREEN_REFLECTION
    // A reflecting opaque material marches its own reflected ray, with the
    // normal and roughness it shades with.
    scene_reflection = screen_reflection(world_position, reflected, mirrors);
#endif
#ifdef SCENE_COLOR
    // The scene's reflection where water's stage or the march found it.
    reflection = mix(reflection, scene_reflection.rgb * environment_brdf(f0, roughness, n_dot_v),
        scene_reflection.a);
#endif
#ifdef SCREEN_REFLECTION
    if sky_intensity <= 0.0 {
        // A dielectric that mirrors the scene mirrors what lies past it: the
        // radiance the ambient, hemisphere and probe light stand for.
        reflection += (1.0 - environment_share) * max(mirrors - scene_reflection.a, 0.0) * environment / PI
            * environment_brdf(f0, roughness, n_dot_v);
    }
    let mirror = environment_brdf(f0, roughness, n_dot_v);
    mirrored = vec4<f32>(specular + reflection, max(max(mirror.x, mirror.y), mirror.z));
#endif
#ifdef FOLIAGE
    irradiance += transmitted * transmission;
#endif
    return albedo * (1.0 - metalness) * irradiance / PI + specular + reflection;
#endif
}

// The sun, a point or a spot light's colour as it reaches `position`: through
// its distance, its cone, its shadow and the clouds, on a surface that faces
// it. `toward` is set to the way to it.
fn light_reaching(light: Light, position: vec3<f32>, toward: ptr<function, vec3<f32>>) -> vec3<f32> {
    let kind = u32(light.color_kind.w);
    *toward = -normalize(light.direction_decay.xyz);
    var attenuation = 1.0;
    if kind != 2u {
        let to_light = light.position_range.xyz - position;
        let distance = length(to_light);
        *toward = to_light / max(distance, 1e-6);
        attenuation = distance_attenuation(distance, light.position_range.w, light.direction_decay.w);
        if kind == 4u {
            let angle = dot(-*toward, normalize(light.direction_decay.xyz));
            attenuation = attenuation * smoothstep(light.extra.x, light.extra.y, angle);
        }
    }
    let shadow = u32(light.extra.w);
    var tint = vec3<f32>(1.0);
    if shadow == RAY_SUN {
        tint = traced_sun;
    } else if shadow > 0u && attenuation > 0.0 {
        if kind == 2u {
            tint = cascade_visibility(shadow - 1u, position, *toward, light.position_range, light.extra.xyz);
        } else {
            var layer = shadow - 1u;
            if kind == 3u {
                layer += point_face(position - light.position_range.xyz);
            }
            attenuation = attenuation * shadow_visibility(layer, position, *toward);
        }
    }
    if kind == 2u {
        attenuation = attenuation * cloud_light(world_equivalent(position), *toward);
    }
    return light.color_kind.rgb * tint * attenuation;
}

// What an ambient or a hemisphere light gives `position`, in the mean over
// every way a surface there may face, beside the indirect light volume's
// `probe`.
fn ambient_reaching(light: Light, position: vec3<f32>, probe: ProbeLight) -> vec3<f32> {
    if u32(light.color_kind.w) == 1u {
        return 0.5 * (light.extra.rgb + light.color_kind.rgb) * probe.outside;
    }
    var sky = 1.0;
    let shadow = u32(light.extra.w);
    if shadow > 0u {
        sky = sky_visibility(shadow - 1u, position, vec3<f32>(0.0, 1.0, 0.0));
    }
    return light.color_kind.rgb * sky * probe.ambient;
}

// The sky's light, in the same mean, beside `probe`.
fn sky_reaching(probe: ProbeLight) -> vec3<f32> {
    if frame.sky_light.x <= 0.0 {
        return vec3<f32>(0.0);
    }
    let up = vec3<f32>(0.0, 1.0, 0.0);
    let sky = 0.5 * (sky_irradiance_along(up) + sky_irradiance_along(-up));
    return max(sky, vec3<f32>(0.0)) * frame.sky_light.x * probe.outside;
}

// Henyey–Greenstein: how much of light travelling along `toward_light`
// reversed scatters toward the camera along `ray`, normalized over the
// sphere.
fn phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (4.0 * PI * pow(max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4), 1.5));
}

// The light that air at `p` scatters toward an eye that looks along `ray`, per
// unit of scattering: each light row through its shadows and a phase of
// anisotropy `g`, plus `around` of the ambient, sky and indirect light
// (radiance from all round, so its phase integrates to one). The indirect
// light volume, where it covers the air, takes the place of the ambient and
// sky light as it does on a surface: its mean over every way a surface may
// face.
fn air_light(p: vec3<f32>, ray: vec3<f32>, g: f32, around: f32) -> vec3<f32> {
    var direct = vec3<f32>(0.0);
    let probe = probe_light(p, vec3<f32>(0.0), vec3<f32>(0.0), false);
    var ambient = probe.diffuse * probe.coverage;
    for (var index = frame.counts.y; index < frame.counts.y + frame.counts.x; index = index + 1u) {
        let light = lights[index];
        if u32(light.color_kind.w) < 2u {
            ambient += ambient_reaching(light, p, probe);
        } else {
#ifdef RAY_TRACE
            if u32(light.extra.w) == RAY_SUN {
                traced_sun = ray_sun_transmittance(p, -normalize(light.direction_decay.xyz), RAY_FAR);
            }
#endif
            var toward: vec3<f32>;
            let reaching = light_reaching(light, p, &toward);
            direct += reaching * phase(dot(ray, toward), g);
        }
    }
    ambient += sky_reaching(probe);
    // Irradiance from all round over pi is the radiance of a uniform sky.
    return direct + ambient / PI * around;
}

// The view's fog before what stands in a reflection, `far` metres along
// `direction` from `position`, a place the view shows. The thing is so as pale
// as the view shows it from as far off. The fog between the eye and `position`
// lies over that place itself.
//
// The way back is the end of the way to the eye. So the volumetric fog takes
// what is left of its reach, and the distance fog what is past that. Of the
// volumetric fog this is the medium that fills the air, not the fog volumes
// and regions in it.
struct FogWay {
    // From here, in the world's metres, which the eye is `before` away from.
    start: vec3<f32>,
    before: f32,
    whole: f32,
    // As far as this in volumetric fog, which leaves `through` of the thing's
    // light.
    misty: f32,
    through: f32,
    // How far along half of the light it adds is behind and half before.
    midst: f32,
};

fn fog_way(position: vec3<f32>, direction: vec3<f32>, far: f32) -> FogWay {
    var way: FogWay;
    let scale = select(1.0, frame.backdrop.w, frame.backdrop.w > 0.0);
    way.start = world_equivalent(position);
    way.before = distance(way.start, world_equivalent(frame.camera.xyz));
    way.whole = far * scale;
    way.misty = clamp(frame.volumetric_fog.x - way.before, 0.0, way.whole);
    way.through = 1.0;
    if frame.mist.x > 0.0 && way.misty > 0.0 {
        let density = frame.mist.x
            * mean_density(way.start.y, direction.y * way.misty, frame.mist.y, frame.mist.z);
        way.through = exp(-density * way.misty);
        way.midst = min(-log(0.5 + 0.5 * way.through) / max(density, 1e-9), way.misty) / scale;
    }
    return way;
}

// How much of the thing the distance fog in that way leaves.
fn way_visibility(way: FogWay, direction: vec3<f32>) -> f32 {
    if frame.modes.y == 0u || way.whole <= way.misty {
        return 1.0;
    }
    let eye = world_equivalent(frame.camera.xyz);
    let to_start = max(way.before - frame.volumetric_fog.x, 0.0)
        * mean_density(eye.y, way.start.y - eye.y, frame.atmosphere.x, frame.atmosphere.y);
    let rest = way.whole - way.misty;
    let past = rest * mean_density(way.start.y + direction.y * way.misty, direction.y * rest,
        frame.atmosphere.x, frame.atmosphere.y);
    return clamp(visibility_past(to_start + past) / max(visibility_past(to_start), 1e-3), 0.0, 1.0);
}

// The thing's `light` past all of it, the volumetric fog as bright as `glow`
// where nothing is seen through it. The distance fog lies over the other, as
// the finish lays it over the whole picture.
fn fogged(way: FogWay, direction: vec3<f32>, light: vec3<f32>, glow: vec3<f32>) -> vec3<f32> {
    return light_behind_fog(mix(glow, light, way.through), fog_color(direction), way_visibility(way, direction));
}

fn any_fog() -> bool {
    return frame.modes.y != 0u || frame.mist.x > 0.0;
}

// The light the volumetric fog in that way gives off where nothing is seen
// through it, as it is in the midst of the way: no shafts.
fn fog_glow(way: FogWay, position: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    let sun_before = traced_sun;
#ifndef RAY_TRACE
#ifdef RAY_SHADOWS
    // A pipeline that sends no rays has the mask of the surface.
    traced_sun = ray_sun_shadow(position, vec3<f32>(0.0, 1.0, 0.0), frame.sun.xyz, way.before);
#endif
#endif
    let given = air_light(position + direction * way.midst, direction, frame.mist.w, frame.mist_albedo.w);
    traced_sun = sun_before;
    return frame.mist_albedo.rgb * given;
}

// `light` from what a ray met there, as it comes back to `position`.
fn through_fog(light: vec3<f32>, position: vec3<f32>, direction: vec3<f32>, far: f32) -> vec3<f32> {
    if !any_fog() {
        return light;
    }
    let way = fog_way(position, direction, far);
    var glow = vec3<f32>(0.0);
    if way.through < 0.999 {
        glow = fog_glow(way, position, direction);
    }
    return fogged(way, direction, light, glow);
}

// The same for light that a path finds bit by bit: what the fog adds, and the
// share it leaves of each bit.
struct FogShare {
    adds: vec3<f32>,
    leaves: vec3<f32>,
};

// `whole` is about what the thing's light comes to: the finish shows no sum as
// the sum of what it shows of the bits, so they are shared out for that one.
// Bits that come to it come back as `through_fog` has it.
fn fog_share_of(position: vec3<f32>, direction: vec3<f32>, far: f32, whole: vec3<f32>) -> FogShare {
    if !any_fog() {
        return FogShare(vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let way = fog_way(position, direction, far);
    var glow = vec3<f32>(0.0);
    if way.through < 0.999 {
        glow = fog_glow(way, position, direction);
    }
    let left = way_visibility(way, direction);
    if left >= 1.0 {
        return FogShare(glow * (1.0 - way.through), vec3<f32>(way.through));
    }
    let color = fog_color(direction);
    let comes = mix(glow, whole, way.through);
    let shown = light_behind_fog(comes, color, left);
    let without = light_behind_fog(vec3<f32>(0.0), color, left);
    let share = select(
        vec3<f32>(left),
        clamp((shown - without) / max(comes, vec3<f32>(1e-3)), vec3<f32>(0.0), vec3<f32>(1.0)),
        comes > vec3<f32>(1e-3),
    );
    let leaves = way.through * share;
    return FogShare(max(shown - leaves * whole, vec3<f32>(0.0)), leaves);
}

// `light` from what the view shows there, at pixel `at` of its target: through
// fog as bright as the view's own before it, shafts and all. That is one look
// into the view's grid, so surfaces that shade a pixel many times over can ask
// for it.
fn through_seen_fog(light: vec3<f32>, position: vec3<f32>, direction: vec3<f32>, far: f32, at: vec2<f32>) -> vec3<f32> {
    if !any_fog() {
        return light;
    }
    let way = fog_way(position, direction, far);
    var glow = vec3<f32>(0.0);
    if way.through < 0.999 {
        var lit = false;
#ifdef SOFT_GROUND
#ifndef BLENDED_GROUND
        // It has the marks in the grid's place.
        glow = fog_glow(way, position, direction);
        lit = true;
#endif
#endif
        if !lit {
            glow = seen_fog_glow(at, distance(position + direction * far, frame.camera.xyz));
        }
    }
    return fogged(way, direction, light, glow);
}

// The light on what has no side to face it with, a particle at `position`:
// the mean over every way a surface there may face of what the pass's lights
// and the indirect light volume give it, the ambient and sky light in the
// volume's place where it does not reach. No particle is held.
fn irradiance_round(position: vec3<f32>) -> vec3<f32> {
    let probe = probe_light(position, vec3<f32>(0.0), vec3<f32>(0.0), false);
    var irradiance = probe.diffuse * probe.coverage + sky_reaching(probe);
    // As `standard_radiance` finds them: the global list, then the cluster's.
    let clustered = frame.cluster_grid.w == 1u;
    let global_base = frame.cluster_grid.x * frame.cluster_grid.y * frame.cluster_grid.z * CLUSTER_STRIDE;
    var bases = vec2<u32>(global_base, global_base);
    var counts = vec2<u32>(frame.counts.x, 0u);
    if clustered {
        bases.y = fragment_cluster(position) * CLUSTER_STRIDE;
        counts = min(vec2<u32>(clusters[bases.x], clusters[bases.y]), vec2<u32>(CLUSTER_STRIDE - 1u));
    }
    for (var list = 0u; list < 2u; list++) {
        for (var slot = 0u; slot < counts[list]; slot++) {
            var index = frame.counts.y + slot;
            if clustered {
                index = clusters[bases[list] + 1u + slot];
            }
            let light = lights[index];
            if u32(light.color_kind.w) < 2u {
                irradiance += ambient_reaching(light, position, probe);
            } else {
                // A quarter of what it gives a surface that faces it.
                var toward: vec3<f32>;
                irradiance += 0.25 * light_reaching(light, position, &toward);
            }
        }
    }
    return irradiance;
}

// How open the sky is above `position`: the least of the ambient lights'
// sky layers there (1 with none). Ambient lights cover the whole scene, so
// in a clustered pass they are in the global list.
fn open_sky(position: vec3<f32>, normal: vec3<f32>) -> f32 {
    return open_sky_filtered(position, normal, 2);
}

// `open_sky` read through a (2 `radius` + 1)² filter of the sky layers: 0 for
// one tap (a falling drop), 2 for the 5×5 the sky's light takes.
fn open_sky_filtered(position: vec3<f32>, normal: vec3<f32>, radius: i32) -> f32 {
    var open = 1.0;
    var first = frame.counts.y;
    var count = frame.counts.x;
    if frame.cluster_grid.w == 1u {
        let global_base = frame.cluster_grid.x * frame.cluster_grid.y * frame.cluster_grid.z * CLUSTER_STRIDE;
        count = min(clusters[global_base], CLUSTER_STRIDE - 1u);
        for (var slot = 0u; slot < count; slot = slot + 1u) {
            open = min(open, ambient_sky(clusters[global_base + 1u + slot], position, normal, radius));
        }
        return open;
    }
    for (var index = first; index < first + count; index = index + 1u) {
        open = min(open, ambient_sky(index, position, normal, radius));
    }
    return open;
}

// An ambient light's sky reaching `position` through its sky layer, or 1
// for any other light.
fn ambient_sky(index: u32, position: vec3<f32>, normal: vec3<f32>, radius: i32) -> f32 {
    let light = lights[index];
    let sky_layer = u32(light.extra.w);
    if u32(light.color_kind.w) != 0u || sky_layer == 0u {
        return 1.0;
    }
    let lookup = shadow_lookup(sky_layer - 1u, position, normal, SHADOW_NORMAL_OFFSET);
    if !lookup.valid {
        return 1.0;
    }
    return shadow_filter(lookup, radius, 2.0);
}

// Wet surfaces (`Frame.weather`, `CameraView.SetWetness`): a wet porous
// surface darkens to `WET_DARKENING` of its diffuse colour (metals do not)
// and its roughness falls toward `WET_ROUGHNESS`; up-facing surfaces take
// the full wetness, walls `WET_WALLS` of it and undersides none, and only
// under the open sky, so ground under a roof or in a cave stays dry.
// Puddles gather on flat ground in patches about `PUDDLE_METRES` across:
// darker still, nearly mirror-smooth and flat. Frozen (`Frame.water.x`, 0 to
// 1), ice grows in from each puddle's edge toward its middle, reaching it at
// 1, so a thaw reads as the ice shrinking back to water: paler and a little
// blue (`ICE_TINT`), flat, with blurred reflections (`ICE_ROUGHNESS`).
const WET_DARKENING: f32 = 0.55;
const WET_ROUGHNESS: f32 = 0.15;
const WET_WALLS: f32 = 0.5;
const PUDDLE_METRES: f32 = 2.5;
const PUDDLE_DARKENING: f32 = 0.7;
const PUDDLE_ROUGHNESS: f32 = 0.03;
// Far off, where a pixel takes in this many metres of ground, from and to,
// puddles go over into their share of it; and wet ground shines no more than
// this, for the ground a pixel takes in slopes every way.
const PUDDLES_BLUR: vec2<f32> = vec2<f32>(0.5, 1.5);
const WET_BLURS: vec2<f32> = vec2<f32>(0.5, 4.0);
const WET_FAR_ROUGHNESS: f32 = 0.5;
const ICE_TINT: vec3<f32> = vec3<f32>(0.66, 0.76, 0.86);
const ICE_COVER: f32 = 0.55;
const ICE_ROUGHNESS: f32 = 0.35;
// The width of the ice's growing edge, in the puddle's depth.
const ICE_EDGE: f32 = 0.01;
fn wetted(surface: Surface) -> Surface {
    if frame.weather.x <= 0.0 || surface.normal.y < -0.3 {
        return surface;
    }
    return wet_under(surface, open_sky(surface.world_position, surface.normal));
}

// About how many metres of level ground at `position` a pixel takes in.
fn ground_in_pixel(position: vec3<f32>) -> f32 {
    let ray = position - frame.camera.xyz;
    let away = max(length(ray), 1e-3);
    return away * frame.time.y / sqrt(max(abs(ray.y) / away, 0.01));
}

// `wetted` under a sky `open` (0 to 1) already looked up.
fn wet_under(surface: Surface, open: f32) -> Surface {
    let up = surface.normal.y;
    if frame.weather.x <= 0.0 || up < -0.3 || open <= 0.0 {
        return surface;
    }
    let wetness = ground_wetness(surface.world_position);
    let exposure = smoothstep(-0.3, 0.0, up) * mix(WET_WALLS, 1.0, clamp(up, 0.0, 1.0));
    let wet = wetness * exposure * open;
    if wet <= 0.0 {
        return surface;
    }
    var result = surface;
    result.base = vec4<f32>(result.base.rgb * mix(1.0, WET_DARKENING, wet * (1.0 - result.metalness)), result.base.a);
    let taken_in = ground_in_pixel(surface.world_position);
    let smooth_to = mix(WET_ROUGHNESS, WET_FAR_ROUGHNESS, smoothstep(WET_BLURS.x, WET_BLURS.y, taken_in));
    // Water only smooths: an already smoother surface keeps its roughness.
    result.roughness = min(result.roughness, mix(result.roughness, smooth_to, wet));
    let puddles = frame.weather.y * wet;
    if puddles > 0.0 && up > 0.85 {
        let p = surface.world_position.xz / PUDDLE_METRES;
        let shape = cloud_noise(p) * 0.65 + cloud_noise(p * 2.03 + vec2<f32>(17.1, 9.4)) * 0.35;
        let level = 1.0 - puddles * 0.6;
        let share = smoothstep(0.2, 0.8, 1.0 - level) * (1.0 - smoothstep(PUDDLES_BLUR.y, WET_BLURS.y, taken_in));
        let pool = mix(smoothstep(level - 0.04, level + 0.04, shape), share, smoothstep(PUDDLES_BLUR.x, PUDDLES_BLUR.y, taken_in))
            * smoothstep(0.85, 0.95, up);
        result.base = vec4<f32>(result.base.rgb * mix(1.0, PUDDLE_DARKENING, pool), result.base.a);
        result.roughness = min(result.roughness, mix(result.roughness, PUDDLE_ROUGHNESS, pool));
        result.normal = normalize(mix(result.normal, vec3<f32>(0.0, 1.0, 0.0), pool));
        let frozen = frame.water.x;
        if frozen > 0.0 && pool > 0.0 {
            // How far into the puddle this point is, against how far the
            // ice has reached from its edge (the deepest point is
            // `1 - level` in). Most of a puddle is shallow, so the reach
            // grows as the cube: half frozen freezes about half of it.
            var ice = pool;
            if frozen < 1.0 {
                let reach = frozen * frozen * frozen * (1.0 - level);
                ice *= 1.0 - smoothstep(reach - ICE_EDGE, reach + ICE_EDGE, shape - level);
            }
            result.base = vec4<f32>(mix(result.base.rgb, ICE_TINT, ice * ICE_COVER), result.base.a);
            result.roughness = mix(result.roughness, ICE_ROUGHNESS, ice);
            result.metalness = mix(result.metalness, 0.0, ice);
        }
    }
    return result;
}

// Grass under snow (`MaterialUniform.weather.y`, scatter copies): a copy
// sinks toward its origin by `SNOW_SINK` of its height under a full cover
// and pales toward the snow's colour by `SNOW_PALING`, as much as the snow
// lies and the sky is open over its origin.
const SNOW_SINK: f32 = 0.8;
const SNOW_PALING: f32 = 0.7;

// A scatter copy's vertex at `world`, sunk toward the copy's `origin` under
// snow with the sky `open` (0 to 1) over the origin.
fn snow_sunk(world: vec3<f32>, origin: vec3<f32>, open: f32) -> vec3<f32> {
    let sink = frame.weather.z * open * SNOW_SINK;
    if sink <= 0.0 {
        return world;
    }
    return vec3<f32>(world.x, origin.y + (world.y - origin.y) * (1.0 - sink), world.z);
}

// How far above a copy's top its sky is looked up: clear of the copy's own
// depth in the sky's layer, which it casts into.
const SNOW_SKY_CLEARANCE: f32 = 0.1;

// How open the sky is over a scatter copy whose top (its origin raised to
// its mesh's top) is `top`: one tap of the sky layers just above it, the
// same for every vertex of the copy. A roof or a crown above the copy
// shelters it; the copy itself does not.
fn copy_open_sky(top: vec3<f32>) -> f32 {
    if frame.weather.z <= 0.0 {
        return 0.0;
    }
    return open_sky_filtered(top + vec3<f32>(0.0, SNOW_SKY_CLEARANCE, 0.0), vec3<f32>(0.0, 1.0, 0.0), 0);
}

// `pale`: the least share the snow's colour takes (a sinking copy's).
fn snow_under(surface: Surface, at: vec3<f32>, open: f32, pale: f32) -> Surface {
    let cover = max(snow_cover(at, surface.normal.y, open), pale);
    if cover <= 0.0 {
        return surface;
    }
    var result = surface;
    result.base = vec4<f32>(mix(result.base.rgb, frame.snow_color.rgb, cover), result.base.a);
    result.metalness = mix(result.metalness, 0.0, cover);
    result.roughness = mix(result.roughness, SNOW_ROUGHNESS, cover);
    return result;
}

// Snow over a surface, without wetting it.
fn snowed(surface: Surface) -> Surface {
    if frame.weather.z <= 0.0 || surface.normal.y <= SNOW_STEEPEST {
        return surface;
    }
    let at = snow_texel(surface.world_position);
    return snow_under(surface, at, open_sky(at, surface.normal), 0.0);
}

// The scene's weather over a surface: wetted, then snowed, under one look
// at the open sky. `pales`: a sinking copy, which pales under snow whichever
// way it faces, as open as `copy_open` (its `copy_open_sky`, not the
// surface's own, which the copy's upper parts would shelter).
fn weathered(surface: Surface, wets: bool, pales: bool, copy_open: f32) -> Surface {
#ifdef INDOORS
    return surface;
#else
    let up = surface.normal.y;
    let wet = wets && frame.weather.x > 0.0 && up >= -0.3;
    let snow = frame.weather.z > 0.0 && (up > SNOW_STEEPEST || pales);
    if !wet && !snow {
        return surface;
    }
    // With snow the sky is looked up at its texel, so a sheltered edge
    // steps with it; the rain's wetting does not tell the difference.
    var at = surface.world_position;
    if snow {
        at = snow_texel(at);
    }
    let open = open_sky(at, surface.normal);
    var result = surface;
    if wet {
        result = wet_under(result, open);
    }
    if snow {
        let pale = select(0.0, frame.weather.z * copy_open * SNOW_PALING, pales);
        result = snow_under(result, at, open, pale);
    }
    return result;
#endif
}
