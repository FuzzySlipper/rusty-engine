// The direct light of a world view's opaque surfaces, traced (render-wgpu
// `ray_direct.rs`): from the view's opaque depth, each pixel's surface is
// found again (`rusty::depth_surface`) and a few of the lights that cast
// shadows are traced to. What reaches it is kept as light rows and a share
// (`rusty::ray` `DirectLights`), and the world pass shades those with the
// fragment's own normal and material, so nothing of the picture but its
// shadows comes from here.
//
// Every light that casts is the same here, the sun and an unranged lamp too:
// the brightest `DIRECT_EXACT` of those that could light the surface take a ray
// each, and one drawn from the rest, by how bright each could be, stands for
// them all. A surface that no more than `DIRECT_EXACT` + 1 lights reach is exact,
// without noise. The candidates are the lights the forward pass would shade
// the fragment with: the global list and its cluster's, or every row where
// the view has no clusters or the pixel's holds more lights than it names.
//
// A part that glows lights what is around it too, unless global illumination
// draws, whose paths bring that: one point of all such parts, resampled from
// `GLOW_CANDIDATES` by what each would bring, takes a ray and stands for them.

#import rusty::types::Light
#import rusty::view::{frame, lights, clusters}
#import rusty::lighting::{distance_attenuation, fragment_cluster, CLUSTER_STRIDE}
#import rusty::depth::depth_empty
#import rusty::depth_surface::{depth_pixel_width, depth_surface, DepthSurface}
#import rusty::ray::{ray_params, ray_clear, ray_lift, ray_noise, ray_sun_visibility, ray_lamp_clear, direct_words, glow_words, DIRECT_EXACT, RAY_FAR}
#import rusty::ray_lights::{light_contribution, luminance, rand_f, rand_vec2f, sample_cell_face, sample_triangle, LightSample, LightSource}

struct DirectParams {
    // Places from the camera, by the pre-pass's clip space.
    inverse_view_proj: mat4x4<f32>,
    // xyz: the camera; w unused.
    camera: vec4<f32>,
    // The viewport's origin and size, pixels.
    viewport: vec4<u32>,
    // x: how many parts glow, 0 where they are not traced to.
    glowing: vec4<u32>,
};

@group(1) @binding(0) var depth: texture_depth_2d;
@group(1) @binding(1) var reached: texture_storage_2d<rgba32uint, write>;
@group(1) @binding(2) var<uniform> params: DirectParams;
@group(1) @binding(3) var<storage, read> glowing: array<LightSource>;
@group(1) @binding(4) var glow: texture_storage_2d<rg32uint, write>;
// The open faces of the volumes' cells that give off light (render-wgpu
// `volumes.rs` `GlowingFace`).
@group(1) @binding(5) var<storage, read> glowing_faces: array<vec2<u32>>;

// The distance of a pixel that shows no surface.
const NOTHING: f32 = 3.4e38;
// Where in its tile the noise that draws from the rest is read, off the
// sun's lean (`ray_sun_visibility`).
const DRAW_STEP: vec2<u32> = vec2<u32>(23u, 37u);
// The share a light behind the surface counts: a leaf lets it through, and a
// normal map may turn toward it. Nearly every such ray ends at once on the
// surface's own back.
const BEHIND: f32 = 0.05;
// How bright a light's highlight counts beside its diffuse light, and how
// narrow it is taken to be: the surface's roughness is not known here.
const HIGHLIGHT: f32 = 0.5;
const HIGHLIGHT_POWER: f32 = 16.0;

// Points on the parts that glow a pixel chooses its ray's among.
const GLOW_CANDIDATES: u32 = 32u;
// Where in its tile the noise that spreads and draws them is read.
const GLOW_STEP: vec2<u32> = vec2<u32>(47u, 11u);
// The step between two candidates' numbers, which spreads any run of them
// evenly over three dimensions (the R3 sequence).
const GLOW_SPREAD: vec3<f32> = vec3<f32>(0.8191725, 0.6710436, 0.5497005);
// The share a point on a triangle's back counts: on a closed part it is behind
// the part.
const GLOW_BACK: f32 = 0.05;

// The brightest lights, strongest first, and one drawn from the rest.
struct Chosen {
    strengths: vec4<f32>,
    rows: vec4<u32>,
    // The one drawn: its strength of the rest's `total`.
    drawn: u32,
    strength: f32,
    total: f32,
    // The number that draws, turned at each choice into a fresh one.
    noise: f32,
};

// How bright light `row` could make the surface, were nothing in its way.
fn strength(row: u32, at: DepthSurface, position: vec3<f32>) -> f32 {
    let light = lights[row];
    let kind = u32(light.color_kind.w);
    // Ambient light is no ray's, and a light that casts nothing is the
    // forward pass's.
    if kind < 2u || light.extra.w <= 0.0 {
        return 0.0;
    }
    var toward = -normalize(light.direction_decay.xyz);
    var share = 1.0;
    if kind > 2u {
        let away = light.position_range.xyz - position;
        let distance = length(away);
        toward = away / max(distance, 1e-6);
        share = distance_attenuation(distance, light.position_range.w, light.direction_decay.w);
        if kind == 4u {
            share *= smoothstep(light.extra.x, light.extra.y, dot(-toward, normalize(light.direction_decay.xyz)));
        }
        if share <= 0.0 {
            return 0.0;
        }
    }
    let facing = dot(at.normal, toward);
    let mirrored = max(dot(reflect(normalize(at.place), at.normal), toward), 0.0);
    let highlight = HIGHLIGHT * pow(mirrored, HIGHLIGHT_POWER);
    let bright = dot(light.color_kind.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) * share;
    return bright * select(BEHIND * -facing, facing + highlight, facing > 0.0);
}

fn consider(row: u32, strength: f32, chosen: ptr<function, Chosen>) {
    if strength <= 0.0 {
        return;
    }
    // Into its place among the brightest; what falls out joins the rest.
    let strengths = (*chosen).strengths;
    let rows = (*chosen).rows;
    var spare = strengths.w;
    var spare_row = rows.w;
    if strength > strengths.x {
        (*chosen).strengths = vec4<f32>(strength, strengths.xyz);
        (*chosen).rows = vec4<u32>(row, rows.xyz);
    } else if strength > strengths.y {
        (*chosen).strengths = vec4<f32>(strengths.x, strength, strengths.yz);
        (*chosen).rows = vec4<u32>(rows.x, row, rows.yz);
    } else if strength > strengths.z {
        (*chosen).strengths = vec4<f32>(strengths.xy, strength, strengths.z);
        (*chosen).rows = vec4<u32>(rows.xy, row, rows.z);
    } else if strength > strengths.w {
        (*chosen).strengths.w = strength;
        (*chosen).rows.w = row;
    } else {
        spare = strength;
        spare_row = row;
    }
    if spare <= 0.0 {
        return;
    }
    (*chosen).total += spare;
    let chance = spare / (*chosen).total;
    let noise = (*chosen).noise;
    if noise < chance {
        (*chosen).drawn = spare_row;
        (*chosen).strength = spare;
        (*chosen).noise = noise / chance;
    } else {
        (*chosen).noise = (noise - chance) / max(1.0 - chance, 1e-6);
    }
}

// How far off its surface and along itself a ray starts.
struct Off {
    lift: f32,
    along: f32,
};

// Where a ray from the surface along `toward` starts, on the side it leaves by:
// a leaf's far one too.
fn ray_start(at: DepthSurface, position: vec3<f32>, toward: vec3<f32>, away: f32, off: Off) -> vec3<f32> {
    let side = select(-at.normal, at.normal, dot(at.normal, toward) >= 0.0);
    return position + side * off.lift + toward * min(off.along, 0.5 * away);
}

// Whether light `row` reaches the surface.
fn reaches(pixel: vec2<u32>, row: u32, at: DepthSurface, position: vec3<f32>, off: Off) -> bool {
    let light = lights[row];
    if u32(light.color_kind.w) > 2u {
        let ray = light.position_range.xyz - position;
        let away = length(ray);
        return ray_lamp_clear(ray_start(at, position, ray / away, away, off), light.position_range.xyz);
    }
    let toward = -normalize(light.direction_decay.xyz);
    return ray_sun_visibility(pixel, ray_start(at, position, toward, RAY_FAR, off), at.normal, toward, 0.0, 0.0) > 0.5;
}

// What the parts that glow bring the surface, as one light's `glow_words`.
fn glow_reaching(pixel: vec2<u32>, at: DepthSurface, position: vec3<f32>, off: Off) -> vec2<u32> {
    // A frame's own numbers where a temporal stage gathers them.
    var rng = (((pixel.y << 16u) | pixel.x) ^ (u32(ray_params.shape.y) * 0x85EBCA6Bu)) * 0x9E3779B9u;
    let start = vec3<f32>(rand_f(&rng), rand_vec2f(&rng));
    let count = params.glowing.x;
    let turn = ray_noise(pixel + GLOW_STEP);
    // The number that draws, turned at each choice as `Chosen`'s is.
    var noise = turn.y;
    var total = 0.0;
    var point = vec3<f32>(0.0);
    var light = vec3<f32>(0.0);
    for (var candidate = 0u; candidate < GLOW_CANDIDATES; candidate++) {
        // Each part gives its share of the candidates, and each candidate of
        // itself is any point of any part.
        let place = (f32(candidate) + turn.x) / f32(GLOW_CANDIDATES);
        let source = glowing[min(u32(place * f32(count)), count - 1u)];
        let numbers = fract(start + f32(candidate) * GLOW_SPREAD);
        let piece = min(u32(numbers.x * f32(source.kind.y)), source.kind.y - 1u);
        var sample: LightSample;
        if source.kind.w != 0u {
            sample = sample_cell_face(source, glowing_faces[source.kind.z + piece], numbers.yz);
        } else {
            sample = sample_triangle(source, piece, numbers.yz);
        }
        let brought = light_contribution(sample, position);
        let facing = dot(at.normal, brought.wi);
        // As `strength` counts a light row.
        let counted = luminance(brought.radiance) * select(BEHIND * -facing, facing, facing > 0.0)
            * select(1.0, GLOW_BACK, dot(sample.axis.xyz, brought.wi) > 0.0);
        let weight = counted * brought.inverse_pdf;
        if !(weight > 0.0) {
            continue;
        }
        total += weight;
        let chance = weight / total;
        if noise < chance {
            point = sample.place.xyz;
            light = brought.radiance / counted;
            noise = noise / chance;
        } else {
            noise = (noise - chance) / max(1.0 - chance, 1e-6);
        }
    }
    if total <= 0.0 {
        return vec2<u32>(0u);
    }
    let away = length(point - position);
    let toward = (point - position) / away;
    let origin = ray_start(at, position, toward, away, off);
    let ray = point - origin;
    let distance = length(ray);
    // Short of the part, which must not hide itself: only just, so its near
    // side hides its far one.
    let reach = 0.999 * distance - 0.001;
    if reach > 0.0 && !ray_clear(origin, ray / distance, reach) {
        return vec2<u32>(0u);
    }
    return glow_words(toward, light * total * f32(count) / f32(GLOW_CANDIDATES));
}

@compute @workgroup_size(8, 8)
fn cs_direct(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.viewport.zw) {
        return;
    }
    let pixel = id.xy + params.viewport.xy;
    let d = textureLoad(depth, pixel, 0);
    if depth_empty(d) {
        textureStore(reached, pixel, direct_words(vec4<u32>(0u), 0u, 1.0, NOTHING, vec3<f32>(0.0, 0.0, 1.0)));
        if params.glowing.x > 0u {
            textureStore(glow, pixel, vec4<u32>(0u));
        }
        return;
    }
    let at = depth_surface(depth, params.inverse_view_proj, params.viewport, pixel, d);
    let position = params.camera.xyz + at.place;
    var chosen: Chosen;
    chosen.noise = ray_noise(pixel + DRAW_STEP).x;

    let grid = frame.cluster_grid;
    var clustered = grid.w == 1u;
    var base = 0u;
    if clustered {
        base = fragment_cluster(position) * CLUSTER_STRIDE;
        // A cluster's count is of the lights that reach it, past those it
        // names.
        clustered = clusters[base] < CLUSTER_STRIDE;
    }
    if clustered {
        let everywhere = grid.x * grid.y * grid.z * CLUSTER_STRIDE;
        let count = min(clusters[everywhere], CLUSTER_STRIDE - 1u);
        for (var slot = 1u; slot <= count; slot++) {
            let row = clusters[everywhere + slot];
            consider(row, strength(row, at, position), &chosen);
        }
        for (var slot = 1u; slot <= clusters[base]; slot++) {
            let row = clusters[base + slot];
            consider(row, strength(row, at, position), &chosen);
        }
    } else {
        for (var slot = 0u; slot < frame.counts.x; slot++) {
            let row = frame.counts.y + slot;
            consider(row, strength(row, at, position), &chosen);
        }
    }

    let width = depth_pixel_width(params.inverse_view_proj, params.viewport, pixel, d);
    // Of several samples the depth is one's, not the pixel's middle's: the
    // place found may lie behind the surface by half a pixel.
    let lift = ray_lift(length(at.place)) + select(0.0, 0.5 * width, frame.counts.z > 1u);
    let off = Off(lift, lift + width);
    var lit = vec4<u32>(0u);
    for (var slot = 0u; slot < DIRECT_EXACT; slot++) {
        if chosen.strengths.x > 0.0 && reaches(pixel, chosen.rows.x, at, position, off) {
            lit[slot] = chosen.rows.x - frame.counts.y + 1u;
        }
        chosen.strengths = chosen.strengths.yzwx;
        chosen.rows = chosen.rows.yzwx;
    }
    var drawn = 0u;
    var share = 1.0;
    if chosen.total > 0.0 && reaches(pixel, chosen.drawn, at, position, off) {
        drawn = chosen.drawn - frame.counts.y + 1u;
        share = chosen.total / chosen.strength;
    }
    textureStore(reached, pixel, direct_words(lit, drawn, share, length(at.place), at.normal));
    if params.glowing.x > 0u {
        textureStore(glow, pixel, vec4<u32>(glow_reaching(pixel, at, position, off), 0u, 0u));
    }
}
