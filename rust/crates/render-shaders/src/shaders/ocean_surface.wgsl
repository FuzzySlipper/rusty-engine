// The sea's surface (render-wgpu `ocean.rs`), drawn over a copy of the opaque
// scene: patches of a camera-centred grid moved by the wave bands' maps, then
// shaded as water: what reflects off it, what comes back out of it, what
// shows through it, and the foam on it.
//
// What a pixel cannot resolve is not lost: the maps' mips keep each band's
// mean squared slope, and the part of it the mean slope does not show is the
// surface's roughness. It widens the sun's glitter and tilts what reflects
// toward the viewer, so a rough sea's horizon is darker than its sky and
// nothing shimmers there.

#import rusty::types::{PI, Light, REACTIVE_WATER, REACTIVE_JITTERED}
#import rusty::submerged::{submerged_depth, submerged_undimmed}
#import rusty::view::{frame, lights, clusters, sky_specular, sky_sampler}
#import rusty::lighting::{add_light, add_ranged_light, fragment_cluster, scene_along, sky_irradiance_along, CLUSTER_STRIDE}
#import rusty::depth::{DEPTH_LAST, depth_behind, depth_empty}
#import rusty::scene_reflection::{viewport_of, target_pixel, scene_point, point_at, scene_depth, scene_color, scene_sampler}
#ifdef MOTION
#import rusty::motion::{previous_pixel_from, reactive_motion_output}
#endif
#ifdef RAY_SHADOWS
#import rusty::ray::ray_pixel
#endif
#import rusty::ocean::{
    OCEAN_BANDS,
    ocean,
    ocean_gradient,
    ocean_moments,
    ocean_foam,
    ocean_pattern,
    ocean_sampler,
    ocean_sharp_sampler,
    ocean_shore,
    ocean_uv,
    ocean_displaced,
    ocean_displaced_before,
    ocean_over,
    ocean_dry,
    ocean_caustics,
    ocean_depths,
}

// The grid (`ocean/grid.rs`): cells to a patch, and a level's reach and the
// share of it where its vertices start to join the next level's.
const PATCH_CELLS: u32 = 16u;
const LEVEL_REACH: f32 = 160.0;
const MORPH_FROM: f32 = 0.7;
// Past this the grid stretches out to the horizon, in metres.
const STRETCH_FROM: f32 = 60000.0;

// The two layers of ripples: repeats of theirs to one of the shortest
// band's, and the way each is turned.
const RIPPLE_SCALES: array<f32, 2> = array<f32, 2>(10.0, 26.0);
const RIPPLE_TURNS: array<vec2<f32>, 2> = array<vec2<f32>, 2>(vec2<f32>(0.8, 0.6), vec2<f32>(0.923077, -0.384615));

// How far, in metres, the sea laps over another water that meets it level.
const LAPS_OVER: f32 = 0.05;

// How far along the ray the surface bends, in metres, what it shows is
// looked for aside of the pixel.
const BENDS_WITHIN: f32 = 12.0;
// The places along that ray the submerged layer is looked at.
const SUBMERGED_LOOKS: u32 = 12u;
// How often the one it meets is looked for again from where that bends it to.
const SUBMERGED_AGAIN: u32 = 5u;
// Waves shorter than this share of a thing's distance behind the surface
// break its image up finer than the eye follows: they do not bend it.
const BLURS_WITHIN: f32 = 0.05;

// What blends under the surface (render-wgpu `ocean/submerged.rs`): its
// colour, premultiplied, and where it stands (`rusty::submerged`); one empty
// texel where nothing does.
@group(2) @binding(3) var submerged_color: texture_2d<f32>;
@group(2) @binding(4) var submerged_surface: texture_2d<f32>;

struct PatchIn {
    @builtin(vertex_index) vertex: u32,
    // xy: the patch's corner from the grid's origin, in spacings; z: its
    // spacing, metres.
    @location(0) place: vec4<f32>,
};

struct SurfaceOut {
    @builtin(position) clip: vec4<f32>,
    // The water at rest here, from the camera.
    @location(0) flat: vec2<f32>,
    // Where it is, from the camera.
    @location(1) offset: vec3<f32>,
#ifdef MOTION
    @location(2) previous: vec4<f32>,
#endif
};

@vertex
fn vs_ocean(in: PatchIn) -> SurfaceOut {
    let node = vec2<f32>(f32(in.vertex % (PATCH_CELLS + 1u)), f32(in.vertex / (PATCH_CELLS + 1u)));
    let spacing = in.place.z;
    var flat = (in.place.xy + node) * spacing - ocean.eye.xy;
    // Odd vertices slide onto the next level's lines as the level ends, by
    // their distance alone, so patches of two levels meet without a crack.
    let far = length(vec3<f32>(flat, ocean.level.x));
    let reach = LEVEL_REACH * spacing;
    let morph = clamp((far - MORPH_FROM * reach) / ((0.98 - MORPH_FROM) * reach), 0.0, 1.0);
    flat -= fract(node * 0.5) * 2.0 * spacing * morph;
    let distance = length(flat);
    let cell = max(ocean.detail.w, length(vec3<f32>(flat, ocean.level.x)) * 0.0125);
    if distance > STRETCH_FROM {
        let past = (distance - STRETCH_FROM) / STRETCH_FROM;
        flat *= 1.0 + 20.0 * past * past;
    }
    let shore = ocean_shore(flat);
    let calm = shore.calm;
    let moved = ocean_displaced(flat, calm, cell);
    let offset = vec3<f32>(flat.x + moved.x, ocean.level.x + moved.y, flat.y + moved.z);
    var out: SurfaceOut;
    out.flat = flat;
    out.offset = offset;
    out.clip = frame.relative_view_proj * vec4<f32>(offset, 1.0);
    // Where the sea shares a place with another water, that water's level
    // surface does not show through its troughs: they are as near as the
    // still sea just over it would be on the same line of sight.
    let still = ocean.level.x + LAPS_OVER;
    if shore.sea < 0.999 && offset.y < still && still < -LAPS_OVER {
        let nearer = frame.relative_view_proj * vec4<f32>(offset * max(still / offset.y, 0.5), 1.0);
        out.clip.z = nearer.z / nearer.w * out.clip.w;
    }
    // The far plane does not end the sea.
    out.clip.z = max(out.clip.z, out.clip.w * DEPTH_LAST);
#ifdef MOTION
    let before = ocean_displaced_before(flat, calm, cell);
    out.previous = previous_pixel_from(frame.camera.xyz,
        vec3<f32>(flat.x + before.x, ocean.level.y + before.y, flat.y + before.z) + ocean.moved.xyz);
#endif
    return out;
}

// Where the water under the eye is in a ripple layer's pattern. The turns
// and scales take a whole patch to whole repeats, so the pattern stays put
// as the eye passes from one of the band's patches to the next.
fn ocean_ripple_place(layer: u32) -> vec2<f32> {
    let place = ocean.bands[OCEAN_BANDS - 1u].place.xy;
    let turn = RIPPLE_TURNS[layer];
    let run = select(ocean.ripple_drift.zw, ocean.ripple_drift.xy, layer == 0u);
    return vec2<f32>(dot(turn, place), dot(vec2<f32>(-turn.y, turn.x), place)) * RIPPLE_SCALES[layer] + run;
}

struct Lit {
    // Light falling on the surface, and what its facets throw to the eye.
    irradiance: vec3<f32>,
    specular: vec3<f32>,
    // Ambient and hemisphere light along the reflection, for a scene
    // without the sky's light.
    environment: vec3<f32>,
    // How open the sky is above.
    open: f32,
};

// Every light of the pass on the surface (`rusty::lighting`
// `standard_radiance`'s loops).
fn sea_lights(world: vec3<f32>, normal: vec3<f32>, view: vec3<f32>, reflected: vec3<f32>, roughness: f32) -> Lit {
    var lit: Lit;
    lit.open = 1.0;
    var irradiance = vec3<f32>(0.0);
    var specular = vec3<f32>(0.0);
    var environment = vec3<f32>(0.0);
    var open = 1.0;
    let f0 = vec3<f32>(0.02);
    let clustered = frame.cluster_grid.w == 1u;
    let global_base = frame.cluster_grid.x * frame.cluster_grid.y * frame.cluster_grid.z * CLUSTER_STRIDE;
    var everywhere = frame.counts.x;
    if clustered {
        everywhere = min(clusters[global_base], CLUSTER_STRIDE - 1u);
    }
    for (var slot = 0u; slot < everywhere; slot++) {
        var index = frame.counts.y + slot;
        if clustered {
            index = clusters[global_base + 1u + slot];
        }
        add_light(index, f0, view, normal, world, roughness, 1.0, reflected, 1.0, 1.0,
            &irradiance, &specular, &environment, &open);
    }
    if clustered {
        let base = fragment_cluster(world) * CLUSTER_STRIDE;
        let count = min(clusters[base], CLUSTER_STRIDE - 1u);
        for (var slot = 0u; slot < count; slot++) {
            let light = lights[clusters[base + 1u + slot]];
            add_ranged_light(light, u32(light.color_kind.w), f0, view, normal, world, roughness, &irradiance, &specular);
        }
    }
    if frame.sky_light.x > 0.0 {
        irradiance += max(sky_irradiance_along(normal), vec3<f32>(0.0)) * frame.sky_light.x * open;
    }
    lit.irradiance = irradiance;
    lit.specular = specular;
    lit.environment = environment;
    lit.open = open;
    return lit;
}

// The sky along `direction`, blurred as facets of roughness `roughness`
// spread it.
fn sea_sky(direction: vec3<f32>, roughness: f32, lit: Lit) -> vec3<f32> {
    if frame.sky_light.x > 0.0 {
        let up = normalize(vec3<f32>(direction.x, max(direction.y, 0.004), direction.z));
        return textureSampleLevel(sky_specular, sky_sampler, up, roughness * frame.sky_light.y).rgb
            * frame.sky_light.x * lit.open;
    }
    return lit.environment / PI;
}

// How far the facets the eye sees tilt toward it on average, as a slope,
// where slopes spread by `spread` and the mean surface faces the eye by
// `facing` (its cosine): nothing looking down, about 1.25 of the spread
// grazing, where only the near faces of ripples show.
fn seen_tilt(facing: f32, spread: f32) -> f32 {
    let t = facing / max(spread * sqrt(max(1.0 - facing * facing, 0.0)), 1e-4);
    // The normal distribution's density and its integral up to t.
    let density = 0.3989423 * exp(-0.5 * t * t);
    let below = 0.5 * (1.0 + sign(t) * sqrt(max(1.0 - exp(-0.6366198 * t * t), 0.0)));
    return spread * below / max(t * below + density, 1e-4);
}

fn fresnel(cosine: f32) -> f32 {
    return 0.02 + 0.98 * pow(clamp(1.0 - cosine, 0.0, 1.0), 5.0);
}

struct SurfaceColor {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef GUIDES
    @location(2) diffuse_albedo: vec4<f32>,
    @location(3) specular_albedo: vec4<f32>,
    @location(4) normal_roughness: vec4<f32>,
#endif
};

@fragment
fn fs_ocean(in: SurfaceOut, @builtin(front_facing) front: bool) -> SurfaceColor {
    // Screen derivatives first, in uniform control flow.
    let across = dpdx(in.flat);
    let down = dpdy(in.flat);
    let ndc_clip = frame.relative_view_proj * vec4<f32>(in.offset, 1.0);
    let ndc = ndc_clip.xy / ndc_clip.w;
    let viewport = viewport_of(ndc, in.clip.xy);
    let shore = ocean_shore(in.flat);
    // Before a hold's planks, seen from inside it, the whole pixel has to be
    // out of it: this is the pixel's middle, and a sample beside it may lie
    // this side of them.
    var planks = 0.02;
    if ocean_dry(vec3<f32>(0.0), 0.0) && ocean_dry(scene_point(in.clip.xy, viewport) - frame.camera.xyz, 0.3) {
        planks += length(across) + length(down);
    }
    if ocean_dry(in.offset, planks) || shore.sea < mingling(in.flat, across, down, shore.sea, in.clip.xy) {
        discard;
    }
#ifdef RAY_SHADOWS
    ray_pixel = vec2<u32>(in.clip.xy);
#endif
    let distance = length(in.offset);
    let view = -in.offset / distance;
    let world = frame.camera.xyz + in.offset;

    // The bands' slopes over the pixel, how they are squeezed, and the part
    // of their variance the mean does not show.
    var slope = vec2<f32>(0.0);
    var squeeze = vec2<f32>(0.0);
    var shear = 0.0;
    var hidden = vec2<f32>(0.0);
    var crushed = vec2<f32>(0.0);
    var crushed_hidden = vec2<f32>(0.0);
    var long: LongWaves;
    for (var band = 0u; band < OCEAN_BANDS; band++) {
        if band == OCEAN_BANDS - 1u {
            long = LongWaves(slope, squeeze, shear);
        }
        let calm = shore.calm[band];
        let uv = ocean_uv(band, in.flat);
        let scale = ocean.bands[band].place.z;
        let gradient = textureSampleGrad(ocean_gradient, ocean_sharp_sampler, uv, band, across * scale, down * scale);
        // Squares are only averaged, so they do without the anisotropy, which
        // is most of what the surface costs.
        let moments = textureSampleGrad(ocean_moments, ocean_sampler, uv, band, across * scale, down * scale);
        let foam = textureSampleGrad(ocean_foam, ocean_sharp_sampler, uv + ocean.bands[band].foam.xy, band,
            across * scale, down * scale);
        slope += calm * gradient.xy;
        squeeze += calm * gradient.zw;
        shear += calm * moments.z;
        hidden += calm * calm * max(moments.xy - gradient.xy * gradient.xy, vec2<f32>(0.0));
        crushed += calm * foam.xy;
        crushed_hidden += calm * calm * max(foam.zw - foam.xy * foam.xy, vec2<f32>(0.0));
    }
    let near = OCEAN_BANDS - 1u;
    for (var layer = 0u; layer < 2u; layer++) {
        let turn = RIPPLE_TURNS[layer];
        let scale = ocean.bands[near].place.z * RIPPLE_SCALES[layer];
        let size = ocean.ripples.x * shore.calm[near];
        let along = vec2<f32>(dot(turn, in.flat), dot(vec2<f32>(-turn.y, turn.x), in.flat));
        let uv = ocean_ripple_place(layer) + along * scale;
        let dx = vec2<f32>(dot(turn, across), dot(vec2<f32>(-turn.y, turn.x), across)) * scale;
        let dy = vec2<f32>(dot(turn, down), dot(vec2<f32>(-turn.y, turn.x), down)) * scale;
        let gradient = textureSampleGrad(ocean_gradient, ocean_sharp_sampler, uv, near, dx, dy).xy * size;
        let square = textureSampleGrad(ocean_moments, ocean_sampler, uv, near, dx, dy).xy * size * size;
        slope += vec2<f32>(turn.x * gradient.x - turn.y * gradient.y, turn.y * gradient.x + turn.x * gradient.y);
        let rough = max(square - gradient * gradient, vec2<f32>(0.0));
        hidden += vec2<f32>(turn.x * turn.x * rough.x + turn.y * turn.y * rough.y, turn.y * turn.y * rough.x + turn.x * turn.x * rough.y);
    }
    hidden += 0.5 * ocean.detail.z * shore.calm[near];
    // `svc_ocean::Motion::normal`; a fold keeps its facets the right way up.
    let normal = normal_of(slope, squeeze, shear);

    // A crest's far side shows past its edge now and then; the surface is
    // seen from below only by an eye in the water.
    if !front && ocean_over(vec2<f32>(0.0)).z > 0.0 {
        return under_surface(in, viewport, normal, view, hidden);
    }

    // The facets that face the eye.
    let level_view = view.xz / max(length(view.xz), 1e-4);
    let spread = sqrt(dot(hidden, level_view * level_view));
    let facing = max(dot(normal, view), 0.0);
    let tilt = seen_tilt(facing, spread);
    let seen_normal = normalize(normal + vec3<f32>(level_view.x, 0.0, level_view.y) * tilt * normal.y);
    let seen_facing = clamp(dot(seen_normal, view), 0.02, 1.0);
    let alpha = clamp(sqrt(hidden.x + hidden.y), 0.012, 1.0);
    let roughness = sqrt(alpha);
    let reflected = reflect(-view, seen_normal);
    let mirror = fresnel(seen_facing);
    let lit = sea_lights(world, normal, view, reflected, roughness);
    var sky = sea_sky(reflected, roughness, lit);
    if roughness < 0.55 {
        let met = scene_along(world, normal, normalize(vec3<f32>(reflected.x, max(reflected.y, 0.01), reflected.z)),
            viewport, in.clip.xy);
        sky = mix(sky, met.rgb, met.a * (1.0 - smoothstep(0.3, 0.55, roughness)));
    }

    // What lies behind, seen along the ray the surface bends.
    let straight_z = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
    let straight = scene_point(in.clip.xy, viewport);
    let pixel_size = max(length(across), length(down));
    let first_guess = min(shore.depth, distance_or_far(straight, world));
    let bent = bent_by(long, in.flat, shore.calm[near], first_guess, pixel_size, view);
    // The bent ray is steeper, so it meets the bed sooner than the straight
    // one: after the water's depth there along its own way down.
    let down_bent = max(-bent.y, 0.3);
    // The water here from the wave's top to the bed; none where the bed is
    // out of the still water, which only the run of a wave covers.
    let column = min(shore.depth + max(in.offset.y - ocean.level.x, 0.0), 4.0 * shore.depth);
    let through = select(
        min(distance_or_far(straight, world), sunk(straight, world, down_bent, column) / down_bent),
        shore.depth / down_bent,
        depth_empty(straight_z),
    );
    var seen = in.clip.xy;
    let at = target_pixel(world + bent * min(through, BENDS_WITHIN), viewport);
    if at.w > 0.0 {
        let shifted = within(at.xy, in.clip.xy, viewport);
        // What stands out of the water there is not seen through it.
        if depth_behind(textureLoad(scene_depth, vec2<i32>(shifted), 0), in.clip.z)
            && (scene_point(shifted, viewport).y <= world.y || straight.y > world.y) {
            seen = shifted;
        }
    }
    let seen_z = textureLoad(scene_depth, vec2<i32>(seen), 0);
    let bed = scene_point(seen, viewport);
    let below = select(sunk(bed, world, down_bent, column), 1e5, depth_empty(seen_z));
    let path = select(min(distance_or_far(bed, world), below / down_bent), 1e5, depth_empty(seen_z));
    let shown = textureSampleLevel(scene_color, scene_sampler, seen / vec2<f32>(textureDimensions(scene_color)), 0.0);
    // Light is taken on its way down to the bed and on its way back.
    let kept = exp(-ocean.absorption.rgb * (path + below));
    let bed_flat = bed.xz - frame.camera.xz + frame.sun.xz * (min(below, 40.0) / max(frame.sun.y, 0.3)) * 0.75;
    let light_play = ocean_caustics(bed_flat, shore.calm, min(below, 60.0));
    // Daylight the water itself sends back over that way.
    let down_light = lit.irradiance / PI;
    var body = ocean.water.rgb * down_light * (1.0 - exp(-ocean.absorption.rgb * path * 1.6));
    // A crest with the sun behind it glows: the light that went in at its
    // back comes out toward the eye, the more the thinner it is.
    let height = max(in.offset.y - ocean.level.x, 0.0) / max(ocean.eye.w * 2.0, 0.05);
    let toward_sun = pow(max(dot(frame.sun.xyz, normalize(vec3<f32>(-view.x, 0.0, -view.z))), 0.0), 4.0);
    let steep = clamp(0.5 - 0.5 * dot(frame.sun.xyz, normal), 0.0, 1.0);
    let glow = (0.04 + 0.6 * min(height, 1.6) * toward_sun * (0.4 + 2.2 * steep))
        * frame.sun.w * clamp(frame.sun.y * 6.0, 0.0, 1.0) * min(shore.depth * 0.5, 1.0);
    let crest = ocean.crest.rgb * lit.irradiance * glow;
    body += crest;
    var water = shown.rgb * light_play * kept + body;
    // What blends in the water stands before the bed, each under its own
    // depth of it.
    var behind = shown.rgb;
    var veiled = 0.0;
    if textureDimensions(submerged_color).x > 1u {
        let thing = submerged_along(world, long, in.flat, shore.calm[near], pixel_size, view, bent,
            min(through, BENDS_WITHIN), in.clip, viewport);
        if thing.found {
            let deep = sunk(thing.place, world, down_bent, column);
            let way = min(distance_or_far(thing.place, world), deep / down_bent);
            let thing_flat = thing.place.xz - frame.camera.xz
                + frame.sun.xz * (min(deep, 40.0) / max(frame.sun.y, 0.3)) * 0.75;
            let light = ocean_caustics(thing_flat, shore.calm, min(deep, 60.0))
                * exp(-ocean.absorption.rgb * (way + deep));
            let before = ocean.water.rgb * down_light * (1.0 - exp(-ocean.absorption.rgb * way * 1.6)) + crest;
            veiled = thing.color.a;
            water = mix(water, before, veiled) + thing.color.rgb * light;
            behind = behind * (1.0 - veiled) + thing.color.rgb;
        }
    }

    // Foam where the bands together have lately crushed the surface past
    // breaking, and where it runs up the shore or a hull.
    let broken = foam_cover(crushed.x, crushed_hidden.x, 0.16) * 0.5;
    let fresh = foam_cover(crushed.y, crushed_hidden.y, 0.07);
    let edge = wash(in.flat, shore.depth, shore.open, below);
    let lace = foam_lace(in.flat, across, down, clamp(max(max(broken, fresh), edge), 0.0, 1.0));
    let foam = lace.x * mix(lace.y, 1.0, 0.3);
    let foam_light = lace.y * vec3<f32>(ocean.water.w, ocean.absorption.w, ocean.crest.w) * lit.irradiance / PI;

    // The last centimetres of water run out over the bed rather than end.
    let film = smoothstep(0.0, 0.06, min(below, path));
    var color = mix(water, sky, mirror) + lit.specular;
    color = mix(color, foam_light, foam);
    color = mix(behind, color, max(film, foam * 0.8 * step(0.0005, below)));

    var out: SurfaceColor;
    out.color = vec4<f32>(color, 1.0);
#ifdef MOTION
    // The waves move as they say; what shows through and reflects does not,
    // least of all what swims there.
    out.motion = reactive_motion_output(in.clip, in.previous, 1.0,
        max(0.4 * REACTIVE_WATER, veiled * REACTIVE_JITTERED));
#endif
#ifdef GUIDES
    out.diffuse_albedo = vec4<f32>(mix(ocean.water.rgb, vec3<f32>(0.9), foam), 1.0);
    out.specular_albedo = vec4<f32>(vec3<f32>(mirror * (1.0 - foam)), 1.0);
    out.normal_roughness = vec4<f32>(normal, roughness);
#endif
    return out;
}

// The slopes of every band but the finest.
struct LongWaves {
    slope: vec2<f32>,
    squeeze: vec2<f32>,
    shear: f32,
};

fn normal_of(slope: vec2<f32>, squeeze: vec2<f32>, shear: f32) -> vec3<f32> {
    let stretch = max(1.0 + squeeze, vec2<f32>(0.25));
    return normalize(vec3<f32>(
        slope.y * shear - slope.x * stretch.y,
        max(stretch.x * stretch.y - shear * shear, 0.06),
        slope.x * shear - slope.y * stretch.x,
    ));
}

// The sight line `-view` past the surface at `flat`, bent by the waves that
// still show an image of what is `away` metres behind it.
fn bent_by(long: LongWaves, flat: vec2<f32>, calm: f32, away: f32, pixel_size: f32, view: vec3<f32>) -> vec3<f32> {
    let near = OCEAN_BANDS - 1u;
    let blur = max(BLURS_WITHIN * away, pixel_size) * f32(textureDimensions(ocean_gradient).x);
    let scale = ocean.bands[near].place.z;
    let gradient = textureSampleLevel(ocean_gradient, ocean_sampler, ocean_uv(near, flat), near, log2(max(blur * scale, 1.0)));
    var slope = long.slope + calm * gradient.xy;
    for (var layer = 0u; layer < 2u; layer++) {
        let turn = RIPPLE_TURNS[layer];
        let fine = scale * RIPPLE_SCALES[layer];
        let along = vec2<f32>(dot(turn, flat), dot(vec2<f32>(-turn.y, turn.x), flat));
        let ripple = textureSampleLevel(ocean_gradient, ocean_sampler, ocean_ripple_place(layer) + along * fine, near,
            log2(max(blur * fine, 1.0))).xy * ocean.ripples.x * calm;
        slope += vec2<f32>(turn.x * ripple.x - turn.y * ripple.y, turn.y * ripple.x + turn.x * ripple.y);
    }
    return refract(-view, normal_of(slope, long.squeeze + calm * gradient.zw, long.shear), 1.0 / 1.333);
}

// `place` as far from `pixel` as it stays inside the view: short of the
// view's edge, the shorter the nearer the edge.
fn within(place: vec2<f32>, pixel: vec2<f32>, viewport: vec4<f32>) -> vec2<f32> {
    let shift = place - pixel;
    let room = select(pixel - viewport.xy, viewport.xy + viewport.zw - pixel, shift > vec2<f32>(0.0)) - 0.5;
    return pixel + shift * room / (room + abs(shift) + 1e-3);
}

struct SubmergedThing {
    found: bool,
    color: vec4<f32>,
    place: vec3<f32>,
};

// How far from `world` the layer stands about the pixel `at`, over texels of
// `level`; negative where it is empty there or stands before the surface.
fn submerged_away(at: vec2<f32>, level: f32, world: vec3<f32>, surface_z: f32, viewport: vec4<f32>) -> f32 {
    let uv = at / vec2<f32>(textureDimensions(submerged_surface));
    let surface = textureSampleLevel(submerged_surface, scene_sampler, uv, level);
    if surface.y <= 0.01 || !depth_behind(submerged_depth(surface), surface_z) {
        return -1.0;
    }
    return distance(point_at(at, submerged_depth(surface), viewport), world);
}

// What the submerged layer shows along the sight line from the surface at
// `world`, seen at `clip`, out to `reach` metres: the first thing the line
// `bent` passes, or the one it comes nearest, and the layer read where the
// line bent for that distance is as far. What stands before the surface is
// not in the water.
fn submerged_along(
    world: vec3<f32>,
    long: LongWaves,
    flat: vec2<f32>,
    calm: f32,
    pixel_size: f32,
    view: vec3<f32>,
    bent: vec3<f32>,
    reach: f32,
    clip: vec4<f32>,
    viewport: vec4<f32>,
) -> SubmergedThing {
    var thing: SubmergedThing;
    // Looks as wide as the pixels between them leave nothing out.
    let end = within(target_pixel(world + bent * reach, viewport).xy, clip.xy, viewport);
    let level = clamp(log2(distance(end, clip.xy) / f32(SUBMERGED_LOOKS)), 0.0, 4.0);
    var nearest = 1e9;
    var far = 0.0;
    for (var look = 0u; look < SUBMERGED_LOOKS; look++) {
        let share = f32(look) / f32(SUBMERGED_LOOKS - 1u);
        let along = reach * share * (0.4 + 0.6 * share);
        let at = within(target_pixel(world + bent * along, viewport).xy, clip.xy, viewport);
        let away = submerged_away(at, level, world, clip.z, viewport);
        if away >= 0.0 && abs(away - along) < nearest {
            nearest = abs(away - along);
            far = away;
            // The line has passed it: what is farther stands behind.
            if away <= along {
                break;
            }
        }
    }
    if nearest >= 1e9 {
        return thing;
    }
    // The line bends by how far the thing it meets is, which is where that
    // line leads: looked for again until the two agree, or images tear and
    // jump with the coarse texels the first looks read.
    var at = clip.xy;
    var finer = 0.5 * level;
    for (var again = 0u; again < SUBMERGED_AGAIN; again++) {
        let line = bent_by(long, flat, calm, far, pixel_size, view);
        at = within(target_pixel(world + line * min(far, reach), viewport).xy, clip.xy, viewport);
        let closer = submerged_away(at, finer, world, clip.z, viewport);
        if closer < 0.0 {
            break;
        }
        far = 0.5 * (far + closer);
        finer *= 0.5;
    }
    let uv = at / vec2<f32>(textureDimensions(submerged_color));
    let surface = textureSampleLevel(submerged_surface, scene_sampler, uv, 0.0);
    if surface.y <= 1e-4 || !depth_behind(submerged_depth(surface), clip.z) {
        return thing;
    }
    thing.found = true;
    thing.place = point_at(at, submerged_depth(surface), viewport);
    // A lens at the waterline sees some from the air with the eye in the water.
    let color = textureSampleLevel(submerged_color, scene_sampler, uv, 0.0);
    thing.color = submerged_undimmed(color, thing.place - frame.camera.xyz);
    return thing;
}

// How deep the bent ray from `start` lies when it is as far as `thing`,
// which shows behind the surface. A bed the eye looks down on says it itself.
// A thing seen level or upward, through a wave, stands over that depth: the
// ray sinks on the way there (`down` a metre), at most the `column` of water.
fn sunk(thing: vec3<f32>, start: vec3<f32>, down: f32, column: f32) -> f32 {
    let away = distance_or_far(thing, start);
    let drop = max(start.y - thing.y, 0.0);
    let level = 1.0 - smoothstep(0.0, 0.1, drop / max(away, 1e-3));
    return max(drop, min(away * down, column) * level);
}

fn distance_or_far(point: vec3<f32>, start: vec3<f32>) -> f32 {
    return min(distance(point, start), 1e5);
}

// How much of the surface foams where it was crushed by `crushed` on
// average, with a variance of `hidden` about it: the share past breaking,
// whose edge is `softness` wide.
fn foam_cover(crushed: f32, hidden: f32, softness: f32) -> f32 {
    let past = (crushed - ocean.level.w) / sqrt(hidden + softness * softness);
    // The normal distribution's integral.
    return clamp(0.5 + 0.5 * sign(past) * sqrt(max(1.0 - exp(-0.6366198 * past * past), 0.0)), 0.0, 1.0);
}

// The share of the water the sea needs to hold a place where it meets
// another water's surface: the two mingle in tongues rather than along a line.
fn mingling(flat: vec2<f32>, across: vec2<f32>, down: vec2<f32>, share: f32, pixel: vec2<f32>) -> f32 {
    if share >= 0.9 || share <= 0.1 {
        return 0.5;
    }
    let near = OCEAN_BANDS - 1u;
    let scale = ocean.bands[near].place.z;
    let tongues = textureSampleGrad(ocean_pattern, ocean_sharp_sampler, ocean_uv(near, flat), across * scale, down * scale).x;
    let grain = fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
    return mix(0.12, 0.88, 0.6 * tongues + 0.4 * grain);
}

// Foam's lace at a cover of `cover`: x how much of the place is foam, y how
// thick it lies. The pattern's ranks below the cover are foam, so thin cover
// leaves threads and full cover closes. Where the pattern is too fine to
// see, the cover itself.
fn foam_lace(flat: vec2<f32>, across: vec2<f32>, down: vec2<f32>, cover: f32) -> vec2<f32> {
    if cover <= 0.004 {
        return vec2<f32>(0.0);
    }
    let near = OCEAN_BANDS - 1u;
    // Whole repeats to the band's patch, riding its drift.
    let place = ocean_uv(near, flat) + ocean.bands[near].foam.xy;
    let scale = ocean.bands[near].place.z;
    let wide = textureSampleGrad(ocean_pattern, ocean_sharp_sampler, place * 4.0, across * scale * 4.0, down * scale * 4.0).x;
    let fine = textureSampleGrad(ocean_pattern, ocean_sharp_sampler, place.yx * 11.0, (across * scale * 11.0).yx, (down * scale * 11.0).yx).x;
    let rank = 0.55 * wide + 0.45 * fine;
    let lost = smoothstep(0.05, 0.6, max(length(across), length(down)));
    // Two patterns' mean lies closer about the middle than one's ranks do.
    let spread = clamp(0.5 + (rank - 0.5) * 1.7, 0.0, 1.0);
    let edge = 0.10 + 0.4 * lost;
    let threads = smoothstep(1.0 - cover - edge, 1.0 - cover + edge, spread) * smoothstep(0.0, 0.2, cover);
    let thick = 0.55 + 0.45 * clamp(cover + 0.6 * (fine - 0.3), 0.0, 1.0);
    return vec2<f32>(mix(threads, cover, lost), mix(thick, 0.85, lost));
}

// The wash along the shore: the swell breaks over the last of the depth and
// runs in as bores, each a white front with its foam thinning to lace behind
// it, and a thin line where the water meets anything. `open` is how much of
// the sea's height gets there.
fn wash(flat: vec2<f32>, depth: f32, open: f32, below: f32) -> f32 {
    let line = 0.55 * (1.0 - smoothstep(0.02, 0.35, below));
    // Waves break in water about as deep as they are high.
    let breaks = 1.2 * 4.0 * ocean.eye.w * open;
    if ocean.coast.z <= 0.0 || depth > breaks || breaks < 0.05 {
        return line;
    }
    let out = depth / breaks;
    // A front is never straight: whole waves along the second band's patch,
    // 80 to 220 m long, bend it and break it up.
    let along = 6.2831853 * ocean_uv(1u, flat);
    let bend = 0.10 * sin(dot(along, vec2<f32>(3.0, -2.0))) + 0.07 * sin(dot(along, vec2<f32>(5.0, 7.0)) + 1.3);
    let strength = 0.75 + 0.25 * sin(dot(along, vec2<f32>(-9.0, 4.0)) + 0.6);
    // A bore's time to the shore goes with the root of its depth, so they
    // crowd together as they slow. 0 at a front, 1 just ahead of the next.
    let behind = fract(1.6 * sqrt(out) + ocean.eye.z + bend);
    let ahead = smoothstep(0.94, 1.0, behind);
    let front = max(pow(1.0 - behind, 4.0), ahead * ahead);
    return max(line, (1.0 - smoothstep(0.55, 1.0, out)) * (0.07 + 0.88 * front * strength));
}

// The surface from below: the sky through a round window straight up, the
// water's own light mirrored around it.
fn under_surface(in: SurfaceOut, viewport: vec4<f32>, up: vec3<f32>, view: vec3<f32>, hidden: vec2<f32>) -> SurfaceColor {
    let normal = -up;
    let world = frame.camera.xyz + in.offset;
    let facing = max(dot(normal, view), 0.0);
    let bent = refract(-view, normal, 1.333);
    let roughness = sqrt(clamp(sqrt(hidden.x + hidden.y), 0.012, 1.0));
    let lit = sea_lights(world, vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), 1.0);
    // Mirrored: the water's own light.
    let mirrored = ocean_depths(lit.irradiance, reflect(-view, normal));
    var color = mirrored;
    var passes = 0.0;
    if dot(bent, bent) > 0.0 {
        let out_facing = abs(dot(bent, normal));
        passes = 1.0 - fresnel(out_facing);
        var seen = sea_sky(bent, roughness, lit);
        // What stands above the water, by the ray that reaches it.
        let at = target_pixel(world + bent * 6.0, viewport);
        if at.w > 0.0 {
            let pixel = clamp(at.xy, viewport.xy + 0.5, viewport.xy + viewport.zw - 0.5);
            let scene = textureSampleLevel(scene_color, scene_sampler, pixel / vec2<f32>(textureDimensions(scene_color)), 0.0);
            if depth_behind(textureLoad(scene_depth, vec2<i32>(pixel), 0), in.clip.z) {
                seen = mix(seen, scene.rgb / max(scene.a, 1e-4), scene.a);
            }
        }
        // The sun, broken up by the ripples.
        let toward = max(dot(normalize(bent), frame.sun.xyz), 0.0);
        let sharp = 2.0 / max(roughness * roughness, 0.01);
        let sun = frame.sun_color.rgb * frame.sun_color.w * frame.sun.w * pow(toward, sharp * 8.0) * sharp * 0.6;
        color = mix(mirrored, seen + sun, passes);
    }
    var out: SurfaceColor;
    out.color = vec4<f32>(color, 1.0);
#ifdef MOTION
    out.motion = reactive_motion_output(in.clip, in.previous, 1.0, 0.4 * REACTIVE_WATER);
#endif
#ifdef GUIDES
    out.diffuse_albedo = vec4<f32>(ocean.water.rgb, 1.0);
    out.specular_albedo = vec4<f32>(vec3<f32>(1.0 - passes), 1.0);
    out.normal_roughness = vec4<f32>(normal, roughness);
#endif
    return out;
}
