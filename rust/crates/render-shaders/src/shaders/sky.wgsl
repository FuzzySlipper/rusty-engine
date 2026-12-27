// The equirectangular sky behind the world pass, blending two panoramas;
// the sun's disc and halo (`Frame.sun`, `Frame.atmosphere`), added over the
// sky or clear colour when the atmosphere draws them, and the moons'
// (`Frame.moons`, `fs_moon`); and the cloud layer
// over both, flat (`fs_clouds`) or raymarched (`fs_clouds_march`, drawn by
// `fs_clouds_composite`). With a disc radiance the sun's light, and the
// moon's, also go to bloom (`fs_sun_glow`). Under a motion target the world
// pass writes the sky's motion where it leaves the sky open
// (`fs_sky_motion`).

#import rusty::types::{Moon, MOON_SLOTS, PI, REACTIVE_ANEW}
#import rusty::depth::{DEPTH_FAR, depth_empty}
#import rusty::view::{frame, world_equivalent}
#import rusty::land_weather::has_weather_map
#import rusty::clouds::{cloud_cover, cloud_coverage, cloud_detail, cloud_hash, cloud_kind_detail, cloud_lamps, cloud_moonlight, cloud_sunlight, CLOUD_OCTAVES}
#import rusty::cloudscape::{
    scape, CLEAR_OF, ERODED, STORM_BILLOWS, block_here, block_run, cloud_here, eroded, extinction, filled, height_along, layer_cloud, light_depths, NO_CLOUD, map_place,
    more_here, repeating, shape_noise, storm_cloud,
}
#import rusty::motion::{motion_at, previous_pixel_from, previous_pixel_toward, previous_time}

struct SkyUniform {
    // x: blend amount toward the second panorama
    amount: vec4<f32>,
    // The cloud layer: x its coverage (0 to 1), y its altitude and z the
    // size of one cloud, in metres.
    clouds: vec4<f32>,
    // xy: the layer's drift over the ground (world x, z), in metres per
    // second; z the side of its cells, metres (0: smooth); w its shades
    // (0: smooth).
    cloud_drift: vec4<f32>,
    // rgb: the tint of the light the clouds take; w how much the finer
    // octave erodes the volumetric clouds' rims in the view's march (0:
    // none; `rusty::clouds::cloud_density`).
    cloud_color: vec4<f32>,
    // rgb: what the panoramas are multiplied by where the clouds read the sky
    // behind them: 1, or over a clear colour, with white panoramas, that
    // colour.
    behind: vec4<f32>,
};

@group(1) @binding(0) var<uniform> sky: SkyUniform;
@group(1) @binding(1) var sky_first: texture_2d<f32>;
@group(1) @binding(2) var sky_second: texture_2d<f32>;
@group(1) @binding(3) var sky_first_sampler: sampler;
@group(1) @binding(4) var sky_second_sampler: sampler;

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

// A triangle covering the view.
fn sky_triangle(index: u32) -> SkyOut {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    var out: SkyOut;
    out.clip = vec4<f32>(xy, DEPTH_FAR, 1.0);
    out.ndc = xy;
    return out;
}

@vertex
fn vs_sky(@builtin(vertex_index) index: u32) -> SkyOut {
    return sky_triangle(index);
}

// The view ray through a point of the screen.
fn view_direction(ndc: vec2<f32>) -> vec3<f32> {
    let far = frame.inv_view_proj * vec4<f32>(ndc, DEPTH_FAR, 1.0);
    return normalize(far.xyz / far.w - frame.camera.xyz);
}

// The sky the clouds take their ambient light from at `uv`, at its coarsest
// detail: the panoramas, or the clear colour.
fn sky_behind(uv: vec2<f32>) -> vec3<f32> {
    return sky.behind.rgb * mix(textureSampleLevel(sky_first, sky_first_sampler, uv, 0.0).rgb,
        textureSampleLevel(sky_second, sky_second_sampler, uv, 0.0).rgb, sky.amount.x);
}

// Where `direction` falls on the panoramas.
fn panorama_uv(direction: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(
        atan2(direction.z, direction.x) / (2.0 * PI) + 0.5,
        0.5 - asin(clamp(direction.y, -1.0, 1.0)) / PI,
    );
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let uv = panorama_uv(view_direction(in.ndc));
    let first = textureSample(sky_first, sky_first_sampler, uv).rgb;
    let second = textureSample(sky_second, sky_second_sampler, uv).rgb;
    let color = mix(first, second, sky.amount.x);
    // An overcast sky reads grey: behind a heavy cloud layer the panorama
    // loses its colour and some of its brightness, as much as the coverage.
    let grey = vec3<f32>(dot(color, vec3<f32>(0.299, 0.587, 0.114)));
    var coverage = sky.clouds.x;
    if has_weather_map() && sky.clouds.z != 0.0 {
        coverage = cloud_coverage(world_equivalent(frame.camera.xyz).xz).x;
    }
    let overcast = coverage * coverage;
    return vec4<f32>(mix(color, grey * OVERCAST_SKY, overcast * OVERCAST_SHARE), 1.0);
}

// How grey and how dark the panorama goes under a full overcast.
const OVERCAST_SHARE: f32 = 0.6;
const OVERCAST_SKY: f32 = 0.8;

// The flat layer seen along `direction`: where the view ray meets the
// layer's altitude (absolute, as the ground's shade `cloud_light` and the
// volumetric slab measure it), in clouds (`p`) and over the ground
// (`ground`), the coverage there (`rusty::clouds::cloud_coverage`), the
// noise's detail, and how much cloud the ray sees (`alpha`, fading toward
// the horizon). A camera at or above the altitude sees none overhead. The
// camera stands at its world place in a backdrop pass too.
struct FlatLayer {
    // The ray the layer is read along: the view's, or its cell's.
    direction: vec3<f32>,
    p: vec2<f32>,
    ground: vec2<f32>,
    coverage: vec4<f32>,
    detail: f32,
    cover: f32,
    alpha: f32,
};

fn flat_layer(view: vec3<f32>) -> FlatLayer {
    var layer: FlatLayer;
    layer.direction = view;
    let camera = world_equivalent(frame.camera.xyz);
    let above = sky.clouds.y - camera.y;
    if above <= 0.0 {
        return layer;
    }
    let direction = cell_direction(view, camera, above);
    layer.direction = direction;
    let rise = max(direction.y, 0.02);
    layer.ground = camera.xz + direction.xz * (above / rise);
    layer.p = (layer.ground - frame.cloud_drifted.xy) / sky.clouds.z;
    // The layer's coverage raised by the regions over this point.
    layer.coverage = cloud_coverage(layer.ground);
    layer.detail = cloud_kind_detail(cloud_detail(direction.y), layer.coverage.w);
    layer.cover = stepped(cloud_cover(layer.p, layer.detail, layer.coverage.x, CLOUD_OCTAVES));
    layer.alpha = layer.cover * smoothstep(0.0, 0.25, direction.y);
    return layer;
}

// `value` (0 to 1) on the layer's shades (`SkyUniform.cloud_drift`).
fn stepped(value: f32) -> f32 {
    let steps = sky.cloud_drift.w;
    if steps <= 0.0 {
        return value;
    }
    let levels = max(steps - 1.0, 1.0);
    return round(value * levels) / levels;
}

// The most times cells merge toward the horizon, each doubling their side,
// and the pixels of the view a cell must span along it to stand alone.
const CLOUD_CELL_MERGES: i32 = 8;
const CLOUD_CELL_PIXELS: f32 = 4.0;

// The ray through the centre of the cell `view` meets, so all the layer reads
// along it is one flat colour for the whole cell. Cells are squares of the
// drifting cloud plane, so they keep their shape as the camera turns and
// travel with the clouds. Toward the horizon a cell foreshortens past a pixel
// and would alias, so four neighbours merge into one twice the size, and
// again, until they span `CLOUD_CELL_PIXELS` along the view. That depends
// on where the cell lies from the camera and on the view's pixel size, never
// on the camera's turn, and each parent cell picks its own threshold (half
// to one and a half times it) so merges scatter rather than draw a ring
// around the camera. The layer's horizon fade then takes the merged cells out.
fn cell_direction(view: vec3<f32>, camera: vec3<f32>, above: f32) -> vec3<f32> {
    let pixel = sky.cloud_drift.z;
    if pixel <= 0.0 || view.y <= 0.0 {
        return view;
    }
    let drift = frame.cloud_drifted.xy;
    let drifted = camera.xz + view.xz * (above / max(view.y, 0.02)) - drift;
    var size = pixel;
    for (var merge = 0; merge < CLOUD_CELL_MERGES; merge++) {
        let parent = size * 2.0;
        let cell = floor(drifted / parent);
        let across = (cell + 0.5) * parent + drift - camera.xz;
        // A cell at distance d spans about size × above / d² along the view.
        let spans = size * above / (dot(across, across) + above * above);
        let threshold = CLOUD_CELL_PIXELS * frame.time.y * (0.5 + cloud_hash(vec2<i32>(cell) + vec2<i32>(merge * 7919)));
        if spans >= threshold {
            break;
        }
        size = parent;
    }
    let center = (floor(drifted / size) + 0.5) * size + drift - camera.xz;
    return normalize(vec3<f32>(center.x, above, center.y));
}

// The cloud layer, blended over the background (premultiplied alpha), so
// clouds shrink toward the horizon, where they fade into the panorama or
// clear colour. They
// take the sun's light (`cloud_sunlight`), less where more cloud lies
// between them and a sun above the layer, and brighter at their thin edges
// toward it; and the sky's colour behind them, so a dusk sky warms them and
// a night sky darkens them. A sun below the layer lights the undersides the
// camera sees directly, past the other clouds.
@fragment
fn fs_clouds(in: SkyOut) -> @location(0) vec4<f32> {
    let layer = flat_layer(view_direction(in.ndc));
    let direction = layer.direction;
    if layer.alpha <= 0.0 {
        return vec4<f32>(0.0);
    }
    let sun = cloud_sunlight(vec3<f32>(layer.ground.x, sky.clouds.y, layer.ground.y));
    var direct = flat_direct(layer, direction, frame.sun.xyz, sun);
    let moon = cloud_moonlight();
    if any(moon > vec3<f32>(0.0)) {
        direct += flat_direct(layer, direction, frame.moon_light.xyz, moon);
    }
    // The sky a little above the cloud, read at its coarsest detail.
    let rise = max(direction.y, 0.02);
    let uv = panorama_uv(normalize(vec3<f32>(direction.x, rise + 0.2, direction.z)));
    let behind = sky_behind(uv);
    // The sky lights them too, but mostly as grey: their colour is the sun's.
    let grey = dot(behind, vec3<f32>(0.299, 0.587, 0.114));
    let ambient = mix(vec3<f32>(grey), behind, 0.5) * 0.5;
    // A storm region's clouds are darker underneath.
    var color = (direct * 0.9 + ambient) * (1.0 - 0.6 * layer.coverage.y);
    if frame.cloud_shape.w > 0.0 {
        color = lit_more(color, cloud_lamps(vec3<f32>(layer.ground.x, sky.clouds.y, layer.ground.y)).light);
    }
    return vec4<f32>(sky.cloud_color.rgb * color * layer.alpha, layer.alpha);
}

// The light `light` from `toward` (unit) on the flat layer: less where more
// cloud lies between the cloud and a light above the layer (across the
// layer toward it, in clouds), and brighter at its thin edges toward it. A
// light below the layer lights the undersides the camera sees directly.
fn flat_direct(layer: FlatLayer, direction: vec3<f32>, toward: vec3<f32>, light: vec3<f32>) -> vec3<f32> {
    let across = toward.xz / max(length(toward.xz), 1e-3) * 0.35;
    let shadowed = stepped(cloud_cover(layer.p + across * 0.75, layer.detail, layer.coverage.x, CLOUD_OCTAVES));
    let underlit = smoothstep(UNDERLIT_EDGE, -UNDERLIT_EDGE, toward.y);
    let edge = 1.0 + 1.5 * stepped(pow(max(dot(direction, toward), 0.0), 8.0) * (1.0 - layer.cover));
    return light * mix(mix(1.0, 0.55, shadowed), 1.0, underlit) * edge;
}

// How far either side of the horizontal a light turns from lighting the
// flat layer from above to lighting it from below.
const UNDERLIT_EDGE: f32 = 0.02;

// The volumetric clouds (`rusty::cloudscape`) at reduced resolution
// (render-wgpu `clouds/views.rs`): `fs_clouds_march` follows one ray a pixel
// through them, its start moving each frame; `fs_clouds_resolve` gathers the
// frames, each pixel's cloud where the view's previous frame saw it; and
// `fs_clouds_composite` draws that over the background, premultiplied as the
// flat layer.

struct CloudSample {
    // Premultiplied colour and opacity.
    color: vec4<f32>,
    // The distance along the ray of the cloud it sees, metres.
    distance: f32,
    // What the lights within the clouds add to the colour.
    within: vec3<f32>,
};

struct CloudMarchParams {
    // The view-projection of the view's previous frame.
    prev_view_proj: mat4x4<f32>,
    // xyz: how far the clouds have moved in the scene since, metres: drifted,
    // and with the world's origin.
    gone: vec4<f32>,
    // x: the history's weight (0: none; below: nor frames to come, for a
    // still); y: this frame's step phase; zw:
    // the reduced target's size, pixels.
    temporal: vec4<f32>,
    // The view's viewport in the world's depth, pixels: x, y, width, height.
    world: vec4<f32>,
};

@group(3) @binding(8) var<uniform> cloud_march: CloudMarchParams;
@group(3) @binding(9) var cloud_marched: texture_2d<f32>;
@group(3) @binding(10) var cloud_marched_far: texture_2d<f32>;
@group(3) @binding(11) var cloud_history: texture_2d<f32>;
@group(3) @binding(12) var cloud_current: texture_2d<f32>;
@group(3) @binding(13) var cloud_current_far: texture_2d<f32>;
@group(3) @binding(14) var cloud_sampler: sampler;
// Blue noise, 64 texels a side.
@group(3) @binding(15) var cloud_grain: texture_2d<f32>;
// How far the world stands at each reduced pixel, kilometres (0: open sky).
@group(3) @binding(16) var cloud_until: texture_2d<f32>;
// The world's depth, by its samples.
@group(2) @binding(30) var world_depth: texture_depth_2d;
@group(2) @binding(31) var world_depth_multisampled: texture_depth_multisampled_2d;

// Where a ray that rises by `rise` a metre from `above` metres over a shell
// around the ground's curve meets it, nearest first (both negative: never).
fn shell(above: f32, rise: f32) -> vec2<f32> {
    let a = max((1.0 - rise * rise) / (2.0 * scape.slab.w), 1e-12);
    let inside = rise * rise - 4.0 * a * above;
    if inside < 0.0 {
        return vec2<f32>(-1.0);
    }
    let q = -0.5 * (rise + select(-1.0, 1.0, rise >= 0.0) * sqrt(inside));
    let one = q / a;
    let two = select(above / q, 0.0, q == 0.0);
    return vec2<f32>(min(one, two), max(one, two));
}

// The stretch of a ray between the lowest and the highest cloud, stopping at
// the ground.
fn cloud_stretch(eye: f32, rise: f32, low: f32, high: f32) -> vec2<f32> {
    let bottom = shell(eye - low, rise);
    let top = shell(eye - high, rise);
    var stretch = vec2<f32>(0.0, top.y);
    if eye < low {
        stretch.x = bottom.y;
    } else if eye <= high {
        if bottom.x > 0.0 {
            stretch.y = bottom.x;
        }
    } else {
        if top.y <= 0.0 {
            return vec2<f32>(0.0);
        }
        stretch.x = max(top.x, 0.0);
        if bottom.x > 0.0 {
            stretch.y = bottom.x;
        }
    }
    let over = eye - frame.cloud_drifted.z;
    if over > 0.0 {
        let ground = shell(over, rise);
        if ground.x > 0.0 {
            stretch.y = min(stretch.y, ground.x);
        }
    }
    return stretch;
}

fn one_lobe(cosine: f32, g: f32) -> f32 {
    return (1.0 - g * g) / pow(max(1.0 + g * g - 2.0 * g * cosine, 1e-4), 1.5);
}

// The light that comes through `depth` of cloud and turns by `cosine` into
// the eye: once scattered, and as light scattered again and again, which
// reaches deeper and forgets where it came from (after Wrenninge).
fn scattered(depth: f32, cosine: f32) -> f32 {
    var sum = 0.0;
    var strength = 1.0;
    var reach = 1.0;
    var turn = 1.0;
    for (var order = 0; order < 3; order++) {
        let lobe = min(mix(one_lobe(cosine, 0.82 * turn), one_lobe(cosine, -0.28 * turn), 0.45), 4.5);
        sum += strength * lobe * exp(-depth * reach);
        strength *= 0.55;
        reach *= 0.22;
        turn *= 0.55;
    }
    return sum;
}

const RAIN_EXTINCTION: f32 = 0.0011;

struct Found {
    // How much cloud, eroded: 0 to 1.
    dense: f32,
    dark: f32,
    // The storm it is of (255: the layer's).
    storm: f32,
    // Rain falling here, 0 to 1.
    rain: f32,
    // The height it falls from.
    from_height: f32,
    // How far on the next cloud can be at the nearest, metres (0: here).
    clear: f32,
};

// The cloud at `p`, for a reader whose steps are `stride` long.
fn cloud_found(p: vec3<f32>, direction: vec3<f32>, stride: f32) -> Found {
    var found: Found;
    found.storm = 255.0;
    let place = map_place(p.xz);
    let block = block_here(place);
    if p.y > block.x || (p.y < scape.slab.x && block.y <= 0.004) {
        // Over every cloud of the block, or under it where none of it rains.
        var run = block_run(place, direction.xz);
        if p.y > block.x && direction.y < 0.0 {
            run = min(run, (p.y - block.x) / -direction.y);
        } else if p.y < scape.slab.x && direction.y > 0.0 {
            run = min(run, (scape.slab.x - p.y) / direction.y);
        }
        found.clear = max(run, stride * 0.01);
        return found;
    }
    let here = cloud_here(place);
    let more = more_here(place);
    found.dark = more.x;
    // It rains from this place's cloud, which may hang higher than the lowest.
    found.from_height = max(scape.slab.x, here.z);
    let falls = more.z > 0.004 && p.y < found.from_height;
    let texel = scape.weather[place.level].z / scape.weather[place.level].w;
    let level_run = texel * 0.9 / max(length(direction.xz), 0.05);
    if p.y < scape.slab.x {
        found.rain = more.z;
        if more.z <= 0.004 {
            // Clear air under the clouds: on to their base, or the next cell.
            var up = level_run;
            if direction.y > 0.0 {
                up = min(up, (scape.slab.x - p.y) / direction.y);
            }
            found.clear = max(up, stride);
        }
        return found;
    }
    if falls {
        found.rain = more.z;
        if more.w <= 0.0 {
            return found;
        }
    }
    let above = here.x <= 0.004 || p.y > here.w;
    if more.w <= 0.0 && above {
        found.clear = select(level_run, min(level_run, 4.0 * stride), here.x > 0.004);
        return found;
    }
    let lod = clamp(log2(stride * 128.0 / scape.drift.z) - 1.0, 0.0, 5.0);
    var rim = NO_CLOUD;
    var billowy = 1.0;
    if !above {
        rim = layer_cloud(p, here, lod);
        billowy = clamp((p.y - here.z) / max(here.w - here.z, 1.0) * 4.0, 0.15, 1.0) * min(here.y, 1.0);
    }
    if more.w > 0.0 {
        let storm = storm_cloud(p, place, lod);
        if storm.x > rim.x {
            rim = storm.xy;
            billowy = storm.z;
            found.storm = storm.w;
        } else if above && !falls && storm.x <= CLEAR_OF {
            found.clear = max(min(level_run, storm.y), stride);
            return found;
        }
    }
    if rim.x > 0.0 {
        rim = eroded(rim, p, billowy, select(1.0, STORM_BILLOWS, found.storm < 255.0), stride);
    }
    found.dense = filled(rim);
    return found;
}

// The march's steps, ever longer with distance: the count of them to `t`
// metres, and back. Every sample lies a pixel's own part of a step past a
// whole one, however it came there, so the frames gather all parts alike.
fn steps_to(t: f32) -> f32 {
    let even = scape.counts.w / scape.more.x;
    return select((1.0 + log(max(t, even) / even)) / scape.more.x, t / scape.counts.w, t < even);
}

fn reached(steps: f32) -> f32 {
    let even = 1.0 / scape.more.x;
    return select(scape.counts.w * even * exp((steps - even) * scape.more.x), steps * scape.counts.w, steps < even);
}

fn sky_toward(direction: vec3<f32>, rise: f32) -> vec3<f32> {
    let level = direction.xz / max(length(direction.xz), 1e-3);
    return sky_behind(panorama_uv(normalize(vec3<f32>(level.x, rise, level.y))));
}

// Light brighter than the background can show runs out softly.
fn shown(color: vec3<f32>) -> vec3<f32> {
    let knee = 0.62;
    let over = max(color - knee, vec3<f32>(0.0));
    return min(color, vec3<f32>(knee)) + (1.0 - knee) * (1.0 - exp(-over / (1.0 - knee)));
}

// `color` with `more` light on it, which alone runs out softly.
fn lit_more(color: vec3<f32>, more: vec3<f32>) -> vec3<f32> {
    return color + shown(color + more) - shown(color);
}

// Farther than any world: the clouds before the sky alone.
const BACKGROUND: f32 = 1e9;

// The clouds and rain along `direction`, as far as `most` metres, and with
// `lamps` the lights within them.
fn march_clouds(direction: vec3<f32>, pixel: vec2<f32>, phase: f32, most: f32, lamps: bool) -> CloudSample {
    var sample: CloudSample;
    let eye = world_equivalent(frame.camera.xyz);
    let raining = scape.more.z > 0.0;
    let low = select(scape.slab.x, frame.cloud_drifted.z, raining);
    let stretch = cloud_stretch(eye.y, direction.y, low, scape.slab.y);
    let end = min(min(stretch.y, scape.march.x), most);
    if end <= stretch.x && most < scape.wind.w - eye.y {
        // The world stands before them all.
        return sample;
    }
    let toward_sun = normalize(frame.sun.xyz + vec3<f32>(0.0, 1e-4, 0.0));
    let toward_moon = normalize(frame.moon_light.xyz + vec3<f32>(0.0, 1e-4, 0.0));
    let sun_turn = dot(direction, toward_sun);
    let moon_turn = dot(direction, toward_moon);
    let moon = cloud_moonlight();
    let moonlit = any(moon > vec3<f32>(0.0));
    let above = sky_toward(direction, 1.4);
    let around = sky_toward(direction, 0.12);
    let zenith = mix(vec3<f32>(dot(above, vec3<f32>(0.299, 0.587, 0.114))), above, 0.6);
    let horizon = mix(vec3<f32>(dot(around, vec3<f32>(0.299, 0.587, 0.114))), around, 0.7);
    // What the ground throws back up at their undersides.
    let ground = frame.sun_color.rgb * min(frame.sun_color.w, 1.5) * frame.sun.w * max(frame.sun.y, 0.0) * vec3<f32>(0.10, 0.10, 0.085)
        + horizon * 0.22;

    var through = 1.0;
    var color = vec3<f32>(0.0);
    var within = vec3<f32>(0.0);
    var opacity = 0.0;
    var veiled = 0.0;
    var weighted = 0.0;
    var weight = 0.0;
    let steps = i32(scape.counts.z);
    // Each pixel starts part of a step on, by blue noise that moves each
    // frame: what the steps miss is fine noise, which the frames gather.
    let grain = textureLoad(cloud_grain, vec2<i32>(pixel) & vec2<i32>(63), 0).xy;
    let jitter = fract(grain.x + phase);
    // Light scatters into a cloud's shaded parts from its lit ones: each
    // sample takes its light from a little to one side.
    let turn = 6.2831853 * fract(grain.y + phase * 5.0);
    let aside = vec3<f32>(cos(turn), 0.0, sin(turn)) * sqrt(jitter);
    var seeking = true;
    // It has just gone back to look for the rim it stepped over.
    var retreated = false;
    var missed = 0;
    if end > stretch.x {
        var gone = floor(steps_to(stretch.x)) + jitter;
        for (var step = 0; step < steps; step++) {
            let t = reached(gone);
            if t >= end {
                break;
            }
            let stride = max(scape.counts.w, t * scape.more.x);
            let p = vec3<f32>(eye.x + direction.x * t, height_along(eye.y, direction.y, t), eye.z + direction.z * t);
            let rise = direction.y + t / scape.slab.w;
            let found = cloud_found(p, vec3<f32>(direction.x, rise, direction.z), stride);
            if found.clear > 0.0 {
                // Clear air: go on to where cloud may be.
                if retreated {
                    gone += 1.0;
                } else {
                    // The first sample past it.
                    gone = max(gone + 1.0, ceil(steps_to(t + found.clear) - jitter) + jitter);
                    seeking = true;
                }
                continue;
            }
            if found.dense <= 0.0 && found.rain <= 0.0 {
                missed++;
                if missed > 3 {
                    seeking = true;
                    retreated = false;
                }
                gone += 1.0;
                continue;
            }
            if seeking && found.dense > 0.0 {
                // The rim lies between here and the last sample.
                seeking = false;
                retreated = true;
                missed = 0;
                gone -= 1.0;
                continue;
            }
            missed = 0;
            retreated = false;
            var optical = extinction(found.dense) * stride;
            var taken_steps = 1.0;
            var lit: vec3<f32>;
            var lamp_light = vec3<f32>(0.0);
            if found.dense > 0.0 {
                var depths = light_depths(p + aside * clamp(t * 0.03, 130.0, 900.0));
                // The light volume's cells are wide: a sample's own taps find
                // the billow that stands just before it.
                let tap = max(70.0, stride * 0.8);
                depths.x += own_depth(p, toward_sun, tap);
                if moonlit {
                    depths.z += own_depth(p, toward_moon, tap);
                }
                var direct = cloud_sunlight(p) * scattered(depths.x, sun_turn);
                if moonlit {
                    direct += moon * scattered(depths.z, moon_turn);
                }
                // The sky lights it from above through the cloud over it,
                // the horizon and the ground from the sides and below.
                let open = 0.7 * exp(-depths.y * 0.09) + 0.3 * exp(-depths.y * 0.025);
                let ambient = zenith * (0.14 + 0.62 * open) + horizon * 0.24 + ground * (0.4 + 0.6 * exp(-(p.y - scape.slab.x) / 900.0));
                lit = (direct * 0.62 + ambient * 0.72) * (1.0 - 0.6 * found.dark * (1.0 - 0.7 * open));
                if lamps {
                    let about = cloud_lamps(p);
                    if any(about.light != vec3<f32>(0.0)) {
                        // Brighter where little cloud lies before them.
                        let toward = about.toward / max(length(about.toward), 1e-6);
                        lamp_light = about.light * mix(LAMP_THROUGH, 1.0, exp(-own_depth(p, toward, tap) * LAMP_DEPTH));
                    }
                }
            } else {
                // Rain, streaked as it falls, silver toward the light: smooth
                // enough for longer steps, up to the clouds' base.
                let base = select(3.0, (found.from_height - p.y) / (rise * stride), rise > 0.0);
                taken_steps = clamp(floor(base), 1.0, 3.0);
                let slant = p.xz - scape.wind.xy * (p.y - scape.slab.x) * 0.22;
                let streak = textureSampleLevel(shape_noise, repeating, vec3<f32>(slant.x / 5200.0, (p.y - scape.slab.x) / 40000.0, slant.y / 5200.0), 0.0).y;
                optical = RAIN_EXTINCTION * found.rain * (0.35 + 1.3 * streak) * stride * taken_steps;
                let open = exp(-light_depths(p).y * 0.05);
                lit = (zenith * 0.32 + horizon * 0.42 + ground * 0.5) * (1.0 - 0.35 * found.dark) * mix(0.5, 1.0, open)
                    + cloud_sunlight(p) * (0.05 + 0.10 * pow(max(sun_turn, 0.0), 6.0));
                if lamps {
                    lamp_light = cloud_lamps(p).light * LAMP_ON_RAIN;
                }
            }
            let passes = exp(-optical);
            let clear = exp(-t / scape.march.y);
            let taken = through * (1.0 - passes);
            color += taken * clear * lit;
            within += taken * clear * lamp_light;
            opacity += taken * clear;
            veiled += taken * (1.0 - clear);
            weighted += taken * t;
            weight += taken;
            through *= passes;
            if through < 0.02 {
                through = 0.0;
                break;
            }
            gone += taken_steps;
        }
    }
    let distance = select(min(stretch.x + 2000.0, scape.march.x), weighted / max(weight, 1e-5), weight > 1e-3);
    if opacity > 0.0 {
        if lamps {
            within = (shown((color + within) / opacity) - shown(color / opacity)) * opacity;
        }
        color = shown(color / opacity) * opacity;
    }
    var haze = vec3<f32>(0.0);
    if most < BACKGROUND && veiled > 0.0 {
        // The haze that hides a far cloud is the sky behind it. The land
        // behind one is not to be seen through it.
        haze = sky_toward(direction, 0.02) * veiled;
        opacity += veiled;
    }
    let wisps = high_wisps(eye, direction, sun_turn, moon_turn, zenith, most);
    // Over the lower clouds, or behind them.
    if eye.y > scape.wind.w {
        color = wisps.color.rgb + color * (1.0 - wisps.color.a);
        haze *= 1.0 - wisps.color.a;
        within *= 1.0 - wisps.color.a;
        opacity = wisps.color.a + opacity * (1.0 - wisps.color.a);
    } else {
        color += wisps.color.rgb * through;
        opacity += wisps.color.a * through;
    }
    sample.color = vec4<f32>(sky.cloud_color.rgb * color + haze, opacity);
    sample.within = sky.cloud_color.rgb * within;
    sample.distance = select(distance, wisps.distance, weight <= 1e-3 && wisps.color.a > 0.0);
    return sample;
}

// The cloud just before `p` toward a light, in the sample's own taps.
fn own_depth(p: vec3<f32>, toward: vec3<f32>, tap: f32) -> f32 {
    var depth = 0.0;
    var along = 0.0;
    var stride = tap;
    for (var step = 0; step < i32(scape.more.y); step++) {
        let at = p + toward * (along + stride * 0.6);
        let place = map_place(at.xz);
        let more = more_here(place);
        let lod = clamp(log2(stride * 128.0 / scape.drift.z) - 1.0, 0.0, 4.0);
        var rim = layer_cloud(at, cloud_here(place), lod);
        var size = 1.0;
        if more.w > 0.0 {
            let storm = storm_cloud(at, place, lod);
            if storm.x > rim.x {
                rim = storm.xy;
                size = STORM_BILLOWS;
            }
        }
        if step == 0 && rim.x > 0.0 {
            // The nearest stands in the billows the eye sees.
            rim = eroded(rim, at, 1.0, size, stride);
        } else {
            rim.x -= ERODED * scape.look.z;
        }
        depth += extinction(filled(rim)) * stride;
        along += stride;
        stride *= 2.0;
    }
    return depth;
}

// What comes of a light within the clouds through thick cloud to its face, how
// fast cloud before it dims it to that, and what the rain under it takes.
const LAMP_THROUGH: f32 = 0.35;
const LAMP_DEPTH: f32 = 0.3;
const LAMP_ON_RAIN: f32 = 0.5;

// The wisps far above the other clouds: ice combed out along the wind, one
// thin sheet of it.
fn high_wisps(eye: vec3<f32>, direction: vec3<f32>, sun_turn: f32, moon_turn: f32, zenith: vec3<f32>, most: f32) -> CloudSample {
    var sample: CloudSample;
    if scape.look.w <= 0.0 {
        return sample;
    }
    let meets = shell(eye.y - scape.wind.w, direction.y);
    let t = select(meets.y, meets.x, eye.y > scape.wind.w);
    if t <= 0.0 || t > min(scape.march.x * 1.5, most) || direction.y < -0.02 && eye.y < scape.wind.w {
        return sample;
    }
    let at = eye.xz + direction.xz * t - scape.drift.xy * 1.6;
    let comb = vec2<f32>(dot(at, scape.wind.xy), dot(at, vec2<f32>(-scape.wind.y, scape.wind.x)));
    let bend = textureSampleLevel(shape_noise, repeating, vec3<f32>(comb / 160000.0, 0.21), 2.0).zy - 0.5;
    let curl = comb + bend * vec2<f32>(6000.0, 7000.0);
    let lod = clamp(log2(t * 0.002 * 128.0 / 9000.0), 0.0, 4.0);
    let field = textureSampleLevel(shape_noise, repeating, vec3<f32>(curl / vec2<f32>(70000.0, 42000.0), 0.63), 0.0).z;
    let strands = textureSampleLevel(shape_noise, repeating, vec3<f32>(curl / vec2<f32>(60000.0, 15000.0), 0.44), lod).z;
    let fine = textureSampleLevel(shape_noise, repeating, vec3<f32>(curl / vec2<f32>(34000.0, 4200.0), 0.91), lod + 0.5).z;
    let want = 1.0 - scape.look.w;
    let body = smoothstep(0.28 + 0.42 * want, 0.85, field * 0.6 + strands * 0.55);
    let alpha = body * mix(0.45, 1.0, smoothstep(0.3, 0.75, fine)) * 0.62 * exp(-t / (scape.march.y * 1.6));
    if alpha <= 0.002 {
        return sample;
    }
    let p = vec3<f32>(at.x, scape.wind.w, at.y);
    // The low sun reaches them through the longest way of air.
    let dusk = mix(vec3<f32>(1.0, 0.66, 0.46), vec3<f32>(1.0), smoothstep(-0.02, 0.2, frame.sun.y));
    let lit = cloud_sunlight(p) * dusk * scattered(0.25, sun_turn) * 0.62
        + cloud_moonlight() * scattered(0.25, moon_turn) * 0.62 + zenith * 0.55;
    sample.color = vec4<f32>(shown(lit) * alpha, alpha);
    sample.distance = t;
    return sample;
}

struct MarchOut {
    @location(0) color: vec4<f32>,
    // The cloud's distance, kilometres.
    @location(1) distance: vec4<f32>,
};

@fragment
fn fs_clouds_march(in: SkyOut) -> MarchOut {
    let sample = march_clouds(view_direction(in.ndc), in.clip.xy, cloud_march.temporal.y, BACKGROUND, false);
    return MarchOut(sample.color, vec4<f32>(sample.distance * 0.001, 0.0, 0.0, 0.0));
}

// The march while something lights the clouds from within. That light is kept
// apart from the colour, so the frames gather none of it: a flash is seen in
// the frames it is set for and in no other.
struct LampMarchOut {
    @location(0) color: vec4<f32>,
    @location(1) distance: vec4<f32>,
    // rgb: the light, premultiplied; a: the opacity it was taken at.
    @location(2) within: vec4<f32>,
};

@fragment
fn fs_clouds_march_lamps(in: SkyOut) -> LampMarchOut {
    let sample = march_clouds(view_direction(in.ndc), in.clip.xy, cloud_march.temporal.y, BACKGROUND, true);
    return LampMarchOut(sample.color, vec4<f32>(sample.distance * 0.001, 0.0, 0.0, 0.0), vec4<f32>(sample.within, sample.color.a));
}

// The light within the clouds onto the gathered ones (one by their opacity,
// added): what a pixel of cloud takes of it, of the pixels about it, which
// take the noise of the march's steps out as the frames do for the colour.
@group(3) @binding(17) var cloud_within: texture_2d<f32>;

@fragment
fn fs_clouds_lamps(in: SkyOut) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.clip.xy);
    let last = vec2<i32>(textureDimensions(cloud_within)) - 1;
    var light = vec4<f32>(0.0);
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let weight = f32((3 - abs(x)) * (3 - abs(y)));
            light += textureLoad(cloud_within, clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), last), 0) * weight;
        }
    }
    if light.a <= 1e-4 {
        discard;
    }
    return vec4<f32>(light.rgb / light.a, 0.0);
}

// The history at `uv`, through a Catmull-Rom filter of five taps (its corners
// left out): a turning camera does not blur the clouds a little more each
// frame, as sampling between texels alone would.
fn history_at(uv: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    let at = uv * size;
    let centre = floor(at - 0.5) + 0.5;
    let f = at - centre;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let low = (centre - 1.0) / size;
    let middle = (centre + w2 / w12) / size;
    let high = (centre + 2.0) / size;
    var sum = textureSampleLevel(cloud_history, cloud_sampler, middle, 0.0) * w12.x * w12.y;
    sum += textureSampleLevel(cloud_history, cloud_sampler, vec2<f32>(low.x, middle.y), 0.0) * w0.x * w12.y;
    sum += textureSampleLevel(cloud_history, cloud_sampler, vec2<f32>(high.x, middle.y), 0.0) * w3.x * w12.y;
    sum += textureSampleLevel(cloud_history, cloud_sampler, vec2<f32>(middle.x, low.y), 0.0) * w12.x * w0.y;
    sum += textureSampleLevel(cloud_history, cloud_sampler, vec2<f32>(middle.x, high.y), 0.0) * w12.x * w3.y;
    return sum / (w12.x * w12.y + (w0.x + w3.x) * w12.y + w12.x * (w0.y + w3.y));
}

// One pixel of the reduced clouds with the frames before: what its cloud
// looked like where it stood a frame ago (it drifted), held to what the
// pixels about it show now, so cloud that has gone leaves no ghost.
@fragment
fn fs_clouds_resolve(in: SkyOut) -> MarchOut {
    let pixel = vec2<i32>(in.clip.xy);
    let size = cloud_march.temporal.zw;
    let last = vec2<i32>(size) - 1;
    let now = textureLoad(cloud_marched, pixel, 0);
    var mean = vec4<f32>(0.0);
    var square = vec4<f32>(0.0);
    var near = 0.0;
    var near_weight = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), last);
            let one = textureLoad(cloud_marched, at, 0);
            mean += one;
            square += one * one;
            near += textureLoad(cloud_marched_far, at, 0).x * (one.a + 0.001);
            near_weight += one.a + 0.001;
        }
    }
    mean /= 9.0;
    let spread = sqrt(max(square / 9.0 - mean * mean, vec4<f32>(0.0)));
    let distance = near / near_weight;
    let weight = cloud_march.temporal.x;
    let far = vec4<f32>(distance, 0.0, 0.0, 0.0);
    if weight <= 0.0 {
        return MarchOut(mix(now, mean, select(0.6, 1.0, weight < 0.0)), far);
    }
    let point = frame.camera.xyz + view_direction(in.ndc) * distance * 1000.0;
    let drifted = point - cloud_march.gone.xyz;
    let clip = cloud_march.prev_view_proj * vec4<f32>(drifted, 1.0);
    let uv = vec2<f32>(clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5);
    if clip.w <= 0.0 || any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return MarchOut(mix(now, mean, 0.6), far);
    }
    let reach = spread * 1.5 + 0.004;
    let before = clamp(history_at(uv, size), mean - reach, mean + reach);
    return MarchOut(mix(before, now, weight), far);
}

// The reduced clouds over the view's background, upscaled.
@fragment
fn fs_clouds_composite(in: SkyOut) -> @location(0) vec4<f32> {
    let uv = vec2<f32>(in.ndc.x * 0.5 + 0.5, 0.5 - in.ndc.y * 0.5);
    return textureSampleLevel(cloud_current, cloud_sampler, uv, 0.0);
}

// The clouds and rain before the world, which the background's cannot hide:
// a storm's rain across the valley, a hilltop in its cloud, the layer seen
// from above. `fs_clouds_until` takes the world's distance at the reduced
// size, `fs_clouds_before` marches as far, the frames are gathered as the
// background's are, and `fs_clouds_over` draws that over the finished world.

fn cloud_uv(ndc: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

fn world_pixel(uv: vec2<f32>) -> vec2<i32> {
    let within = clamp(uv * cloud_march.world.zw, vec2<f32>(0.0), cloud_march.world.zw - 1.0);
    return vec2<i32>(cloud_march.world.xy + within);
}

// How far the world stands at `depth`, kilometres (0: open sky).
fn world_distance(ndc: vec2<f32>, depth: f32) -> f32 {
    if depth_empty(depth) {
        return 0.0;
    }
    let world = frame.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    return distance(world_equivalent(world.xyz / world.w), world_equivalent(frame.camera.xyz)) * 0.001;
}

// Of the world's pixels a reduced one spans, the nearest or the farthest that
// hold something, by turns: each side of an edge finds its own beside it.
fn joined_until(pixel: vec2<f32>, distances: vec4<f32>) -> vec4<f32> {
    let far = max(max(distances.x, distances.y), max(distances.z, distances.w));
    let held = select(vec4<f32>(far), distances, distances > vec4<f32>(0.0));
    let near = min(min(held.x, held.y), min(held.z, held.w));
    let at = vec2<i32>(pixel);
    return vec4<f32>(select(far, near, ((at.x + at.y) & 1) == 0));
}

fn spanned(ndc: vec2<f32>, at: i32) -> vec2<f32> {
    let aside = vec2<f32>(f32(at & 1), f32(at >> 1u)) - 0.5;
    return ndc + aside * vec2<f32>(1.0, -1.0) / cloud_march.temporal.zw;
}

@fragment
fn fs_clouds_until(in: SkyOut) -> @location(0) vec4<f32> {
    var distances: vec4<f32>;
    for (var at = 0; at < 4; at++) {
        let ndc = spanned(in.ndc, at);
        distances[at] = world_distance(ndc, textureLoad(world_depth, world_pixel(cloud_uv(ndc)), 0));
    }
    return joined_until(in.clip.xy, distances);
}

@fragment
fn fs_clouds_until_multisampled(in: SkyOut) -> @location(0) vec4<f32> {
    var distances: vec4<f32>;
    for (var at = 0; at < 4; at++) {
        let ndc = spanned(in.ndc, at);
        let pixel = world_pixel(cloud_uv(ndc));
        for (var sample = 0u; sample < textureNumSamples(world_depth_multisampled) && distances[at] <= 0.0; sample++) {
            distances[at] = world_distance(ndc, textureLoad(world_depth_multisampled, pixel, sample));
        }
    }
    return joined_until(in.clip.xy, distances);
}

// How far the farthest land stands within `BESIDE` of a pixel of open sky, 0
// for none. The frames are gathered with the pixels about each
// (`fs_clouds_resolve`): with nothing marched over the sky, the cloud before a
// skyline would be thinner along it, and the skyline show through as a line.
const BESIDE: i32 = 2;

fn land_beside(pixel: vec2<i32>) -> f32 {
    let last = vec2<i32>(cloud_march.temporal.zw) - 1;
    var until = 0.0;
    for (var y = -BESIDE; y <= BESIDE; y++) {
        for (var x = -BESIDE; x <= BESIDE; x++) {
            until = max(until, textureLoad(cloud_until, clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), last), 0).x);
        }
    }
    return until;
}

fn march_until(pixel: vec2<i32>) -> f32 {
    let until = textureLoad(cloud_until, pixel, 0).x;
    if until <= 0.0 {
        return land_beside(pixel);
    }
    return until;
}

@fragment
fn fs_clouds_before(in: SkyOut) -> MarchOut {
    let until = march_until(vec2<i32>(in.clip.xy));
    if until <= 0.0 {
        return MarchOut(vec4<f32>(0.0), vec4<f32>(0.0));
    }
    let sample = march_clouds(view_direction(in.ndc), in.clip.xy, cloud_march.temporal.y, until * 1000.0, false);
    return MarchOut(sample.color, vec4<f32>(min(sample.distance * 0.001, until), 0.0, 0.0, 0.0));
}

@fragment
fn fs_clouds_before_lamps(in: SkyOut) -> LampMarchOut {
    let until = march_until(vec2<i32>(in.clip.xy));
    if until <= 0.0 {
        return LampMarchOut(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
    }
    let sample = march_clouds(view_direction(in.ndc), in.clip.xy, cloud_march.temporal.y, until * 1000.0, true);
    return LampMarchOut(sample.color, vec4<f32>(min(sample.distance * 0.001, until), 0.0, 0.0, 0.0), vec4<f32>(sample.within, sample.color.a));
}

// Nothing hangs before the world about `ndc`, as over most of a view.
fn none_before(ndc: vec2<f32>) -> bool {
    let last = vec2<i32>(cloud_march.temporal.zw) - 1;
    let low = vec2<i32>(floor(cloud_uv(ndc) * cloud_march.temporal.zw - 0.5));
    var most = 0.0;
    for (var at = 0; at < 4; at++) {
        let texel = clamp(low + vec2<i32>(at & 1, at >> 1u), vec2<i32>(0), last);
        most = max(most, textureLoad(cloud_current, texel, 0).a);
    }
    return most <= 0.001;
}

// The reduced pixels about `ndc` that see as far as the world stands there.
fn clouds_before(ndc: vec2<f32>, until: f32) -> vec4<f32> {
    if until <= 0.0 {
        discard;
    }
    let size = cloud_march.temporal.zw;
    let at = cloud_uv(ndc) * size;
    let centre = vec2<i32>(at);
    var sum = vec4<f32>(0.0);
    var weights = 1e-6;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let texel = clamp(centre + vec2<i32>(x, y), vec2<i32>(0), vec2<i32>(size) - 1);
            let far = textureLoad(cloud_until, texel, 0).x;
            if far <= 0.0 {
                continue;
            }
            let away = abs(vec2<f32>(texel) + 0.5 - at);
            let weight = max(1.5 - away.x, 0.0) * max(1.5 - away.y, 0.0) * exp(-8.0 * abs(far - until) / until);
            sum += textureLoad(cloud_current, texel, 0) * weight;
            weights += weight;
        }
    }
    let color = sum / weights;
    if color.a <= 0.001 {
        discard;
    }
    return color;
}

@fragment
fn fs_clouds_over(in: SkyOut) -> @location(0) vec4<f32> {
    if none_before(in.ndc) {
        discard;
    }
    return clouds_before(in.ndc, world_distance(in.ndc, textureLoad(world_depth, world_pixel(cloud_uv(in.ndc)), 0)));
}

@fragment
fn fs_clouds_over_multisampled(in: SkyOut) -> @location(0) vec4<f32> {
    if none_before(in.ndc) {
        discard;
    }
    let pixel = world_pixel(cloud_uv(in.ndc));
    // Any sample that holds something: at the land's edge the rest already
    // shows the background's clouds.
    var until = 0.0;
    for (var at = 0u; at < textureNumSamples(world_depth_multisampled) && until <= 0.0; at++) {
        until = world_distance(in.ndc, textureLoad(world_depth_multisampled, pixel, at));
    }
    return clouds_before(in.ndc, until);
}

// Added onto the background (one-one blending).
@fragment
fn fs_sun(in: SkyOut) -> @location(0) vec4<f32> {
    let sun = sun_seen(view_direction(in.ndc));
    return vec4<f32>(frame.sun_color.rgb * sun_display() * (sun.x + sun.y), 0.0);
}

// The sun seen along `direction`, in its colour once scaled: x its disc,
// of the set angular radius with an antialiased rim; y its halo a few
// degrees wide, at its strength (`Frame.haze.w`).
fn sun_seen(direction: vec3<f32>) -> vec2<f32> {
    let cosine = dot(direction, frame.sun.xyz);
    let angle = acos(clamp(cosine, -1.0, 1.0));
    let rim = max(fwidth(angle), 1e-5);
    let radius = frame.atmosphere.w;
    if frame.sun.w <= 0.0 {
        return vec2<f32>(0.0);
    }
    var disc = 0.0;
    if radius > 0.0 {
        disc = 1.0 - smoothstep(radius - rim, radius + rim, angle);
    }
    return vec2<f32>(disc, frame.haze.w * pow(max(cosine, 0.0), 128.0));
}

// How bright the background shows the disc and halo: the background is
// never finished, so these are display values, at most 1. Without a
// radiance (`Frame.sky_light.z`) they follow the light's intensity.
fn sun_display() -> f32 {
    let radiance = frame.sky_light.z;
    if radiance > 0.0 {
        return min(radiance, 1.0);
    }
    return min(frame.sun_color.w, 1.0);
}

// The sun's and the moon's light for bloom, each in its colour: the sun's
// disc at its radiance (`Frame.sky_light.z`) and its halo at its strength
// when it has one, and the moon's lit disc at its radiance and its halo at
// its strength (`moon_glow`), drawn into a bloom
// chain's glow at its first mip's size (render-wgpu `frame.rs`
// `draw_sun_glow`). Bloom's prefilter adds it where the world leaves the sky
// open (`post.wgsl` `fs_bloom_prefilter`); no other pass sees it. What the
// clouds cover of it is taken away: the flat layer's cover along the view
// (`fs_sun_glow_flat`), or the raymarched clouds' opacity at the pixel
// (`fs_sun_glow_marched`). Glow below the least light bloom spreads
// (`Frame.sky_light.w`) would add nothing, so the halo's faint reach is left
// out before the clouds are read.
fn sun_glow(direction: vec3<f32>) -> vec3<f32> {
    let sun = sun_seen(direction);
    var glow = vec3<f32>(0.0);
    for (var slot = 0u; slot < MOON_SLOTS; slot++) {
        let moon = frame.moons[slot];
        let seen = moon_seen(moon, direction);
        glow += moon.color.rgb * (moon.color.w * seen.x + seen.y) * (1.0 - moons_in_front(slot, direction));
    }
    if frame.sky_light.z > 0.0 {
        glow += frame.sun_color.rgb * (frame.sky_light.z * sun.x + sun.y);
    }
    return glow;
}

// A moon's texture, or 1×1 white, with the filter it was opened with.
@group(1) @binding(10) var moon_texture: texture_2d<f32>;
@group(1) @binding(11) var moon_sampler: sampler;

struct MoonOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
    @location(1) @interpolate(flat) slot: u32,
};

// Each moon is drawn as the instance of its slot.
@vertex
fn vs_moon(@builtin(vertex_index) index: u32, @builtin(instance_index) slot: u32) -> MoonOut {
    let triangle = sky_triangle(index);
    return MoonOut(triangle.clip, triangle.ndc, slot);
}

// How much of the sky along `direction` the moons in front of `slot` hide:
// a higher slot stands in front, its whole disc, its dark part too.
fn moons_in_front(slot: u32, direction: vec3<f32>) -> f32 {
    var hidden = 0.0;
    for (var front = slot + 1u; front < MOON_SLOTS; front++) {
        let radius = frame.moons[front].toward.w;
        if radius > 0.0 {
            let angle = acos(clamp(dot(direction, frame.moons[front].toward.xyz), -1.0, 1.0));
            hidden = max(hidden, 1.0 - smoothstep(radius - frame.time.y, radius + frame.time.y, angle));
        }
    }
    return hidden;
}

// Where `direction` falls in a moon's texture region: the image stands
// upright on the disc, its top toward the sky's zenith, whatever its phase.
fn moon_art_uv(moon: Moon, direction: vec3<f32>) -> vec2<f32> {
    let toward = moon.toward.xyz;
    var up = vec3<f32>(0.0, 1.0, 0.0) - toward * toward.y;
    if dot(up, up) < 1e-8 {
        up = vec3<f32>(0.0, 0.0, -1.0) - toward * toward.z;
    }
    up = normalize(up);
    let offset = direction - toward * dot(direction, toward);
    let face = vec2<f32>(dot(offset, cross(toward, up)), dot(offset, up)) / max(sin(moon.toward.w), 1e-5);
    return mix(moon.art.xy, moon.art.zw, vec2<f32>(0.5 + 0.5 * face.x, 0.5 - 0.5 * face.y));
}

// Added onto the background (one-one blending), after the sun. A texture's
// colour and alpha multiply the disc, which keeps its round edge and phase.
@fragment
fn fs_moon(in: MoonOut) -> @location(0) vec4<f32> {
    let direction = view_direction(in.ndc);
    let moon = frame.moons[in.slot];
    let texel = textureSample(moon_texture, moon_sampler, moon_art_uv(moon, direction));
    let seen = moon_seen(moon, direction);
    let light = texel.rgb * texel.a * seen.x + seen.y;
    return vec4<f32>(moon.color.rgb * min(moon.color.w, 1.0) * light * (1.0 - moons_in_front(in.slot, direction)), 0.0);
}

// A moon seen along `direction` (`Frame.moons`), in its colour once
// scaled: x its disc, of the set angular radius with an antialiased rim, lit
// by its phase (`Frame.moon_shape`) with the earthshine on its dark part; y
// its halo a few degrees wide, at its strength. The sky's sun lights it:
// its lit limb turns toward the sun (up without one), and its lit fraction
// sets the angle the light comes from, from behind it (new) to the eye
// (full). The terminator softens over a couple of pixels. A full textured
// moon draws its image as it is, for a product that picks a frame per phase.
fn moon_seen(moon: Moon, direction: vec3<f32>) -> vec2<f32> {
    let toward = moon.toward.xyz;
    let radius = moon.toward.w;
    let cosine = dot(direction, toward);
    let angle = acos(clamp(cosine, -1.0, 1.0));
    let rim = max(fwidth(angle), 1e-5);
    // The moon's face: x toward its lit limb, y across it, z toward the eye.
    var limb = frame.sun.xyz - toward * dot(frame.sun.xyz, toward);
    if frame.sun.w <= 0.0 || dot(limb, limb) < 1e-8 {
        limb = vec3<f32>(0.0, 1.0, 0.0) - toward * toward.y;
    }
    if dot(limb, limb) < 1e-8 {
        limb = vec3<f32>(1.0, 0.0, 0.0) - toward * toward.x;
    }
    let along = normalize(limb);
    let across = cross(toward, along);
    let offset = direction - toward * cosine;
    let face = vec2<f32>(dot(offset, along), dot(offset, across)) / max(sin(radius), 1e-5);
    let normal = vec3<f32>(face, sqrt(max(1.0 - dot(face, face), 0.0)));
    let phase = 2.0 * moon.shape.x - 1.0;
    let light = vec3<f32>(sqrt(max(1.0 - phase * phase, 0.0)), 0.0, phase);
    let facing = dot(normal, light);
    // Lit from the terminator inward, so a new moon's rim stays dark.
    let soft = max(fwidth(facing) * 3.0, 0.04);
    var lit = smoothstep(0.0, soft, facing);
    if moon.shape.x >= 1.0 && any(moon.art.zw > moon.art.xy) {
        lit = 1.0;
    }
    if radius <= 0.0 {
        return vec2<f32>(0.0);
    }
    let disc = 1.0 - smoothstep(radius - rim, radius + rim, angle);
    let halo = moon.shape.z * pow(max(cosine, 0.0), 128.0);
    return vec2<f32>(disc * mix(moon.shape.y, 1.0, lit), halo);
}

fn spread(glow: vec3<f32>) -> bool {
    return max(glow.r, max(glow.g, glow.b)) >= frame.sky_light.w;
}

@fragment
fn fs_sun_glow(in: SkyOut) -> @location(0) vec4<f32> {
    let glow = sun_glow(view_direction(in.ndc));
    if !spread(glow) {
        discard;
    }
    return vec4<f32>(glow, 0.0);
}

@fragment
fn fs_sun_glow_flat(in: SkyOut) -> @location(0) vec4<f32> {
    let direction = view_direction(in.ndc);
    let glow = sun_glow(direction);
    if !spread(glow) {
        discard;
    }
    return vec4<f32>(glow * (1.0 - flat_layer(direction).alpha), 0.0);
}

@fragment
fn fs_sun_glow_marched(in: SkyOut) -> @location(0) vec4<f32> {
    let glow = sun_glow(view_direction(in.ndc));
    if !spread(glow) {
        discard;
    }
    let uv = vec2<f32>(in.ndc.x * 0.5 + 0.5, 0.5 - in.ndc.y * 0.5);
    let clouds = textureSampleLevel(cloud_current, cloud_sampler, uv, 0.0).a;
    return vec4<f32>(glow * (1.0 - clouds), 0.0);
}

// The sky's motion (render-wgpu `motion.rs`), drawn by the world pass at the
// far plane over its motion target, so it writes only where the world left
// the sky open. The sky, the backdrop behind the world, the sun and the
// moon stand at infinity: they move as the camera turns, not as it moves.
// The clouds the view's background drew stand at their layer's distance
// and drift: where they cover the sky, their motion is the cloud's own,
// from where it stood a frame ago (drifted back, seen by the previous
// camera), over the sky's by their coverage (`fs_sky_motion_flat`,
// `fs_sky_motion_marched`). It stood infinitely far then too: `w` is 0
// (`rusty::motion::surface_motion_output`).
struct SkyMotionOut {
    @location(1) motion: vec4<f32>,
};

@fragment
fn fs_sky_motion(in: SkyOut) -> SkyMotionOut {
    let previous = previous_pixel_toward(view_direction(in.ndc));
    return SkyMotionOut(vec4<f32>(motion_at(in.clip, previous), 0.0, 0.0));
}

// The motion at a fragment of the sky seen along `direction` with a cloud
// `distance` metres along it, drifting `drift` metres per second over the
// ground, covering `coverage` of the sky there.
fn sky_and_cloud_motion(clip: vec4<f32>, direction: vec3<f32>, distance: f32, drift: vec2<f32>, coverage: f32) -> vec4<f32> {
    let turned = motion_at(clip, previous_pixel_toward(direction));
    if coverage <= 0.0 {
        return vec4<f32>(turned, 0.0, 0.0);
    }
    let drifted = vec3<f32>(drift.x, 0.0, drift.y) * (frame.time.x - previous_time());
    let cloud = motion_at(clip, previous_pixel_from(frame.camera.xyz, direction * distance - drifted));
    return vec4<f32>(mix(turned, cloud, coverage), 0.0, 0.0);
}

fn flat_motion(in: SkyOut) -> vec4<f32> {
    let direction = view_direction(in.ndc);
    let layer = flat_layer(direction);
    // As `flat_layer` meets the layer: at its altitude above the camera.
    let above = sky.clouds.y - world_equivalent(frame.camera.xyz).y;
    let distance = above / max(direction.y, 0.02);
    return sky_and_cloud_motion(in.clip, direction, distance, sky.cloud_drift.xy, layer.alpha);
}

@fragment
fn fs_sky_motion_flat(in: SkyOut) -> SkyMotionOut {
    return SkyMotionOut(flat_motion(in));
}

fn marched_motion(in: SkyOut, uv: vec2<f32>) -> vec4<f32> {
    let direction = view_direction(in.ndc);
    let coverage = textureSampleLevel(cloud_current, cloud_sampler, uv, 0.0).a;
    let distance = textureSampleLevel(cloud_current_far, cloud_sampler, uv, 0.0).x * 1000.0;
    return sky_and_cloud_motion(in.clip, direction, distance, frame.cloud_drift.xy, coverage);
}

@fragment
fn fs_sky_motion_marched(in: SkyOut) -> SkyMotionOut {
    return SkyMotionOut(marched_motion(in, vec2<f32>(in.ndc.x * 0.5 + 0.5, 0.5 - in.ndc.y * 0.5)));
}

// The motions of a frame whose lights within the clouds are not the last
// frame's (render-wgpu `clouds/lamps.rs`). A temporal stage would let the
// light of a flash that is over fade out over many frames, so it starts anew
// where that light came or went: anywhere in the flat layer, and in the
// marched clouds where the two frames' light differs.
@fragment
fn fs_sky_motion_flat_lamps(in: SkyOut) -> SkyMotionOut {
    var motion = flat_motion(in);
    motion.z = select(0.0, REACTIVE_ANEW, flat_layer(view_direction(in.ndc)).alpha > 0.0);
    return SkyMotionOut(motion);
}

// The last frame's `cloud_within`.
@group(3) @binding(18) var cloud_within_before: texture_2d<f32>;
// The least change of light that counts, of what the cloud shows: under a
// level of the finished picture.
const LAMP_CHANGE: f32 = 1.0 / 512.0;

@fragment
fn fs_sky_motion_marched_lamps(in: SkyOut) -> SkyMotionOut {
    let uv = vec2<f32>(in.ndc.x * 0.5 + 0.5, 0.5 - in.ndc.y * 0.5);
    var motion = marched_motion(in, uv);
    // As far as `fs_clouds_lamps` spreads the light.
    let texel = 2.0 / vec2<f32>(textureDimensions(cloud_within));
    var change = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = uv + vec2<f32>(f32(x), f32(y)) * texel;
            let now = textureSampleLevel(cloud_within, cloud_sampler, at, 0.0).rgb;
            let then = textureSampleLevel(cloud_within_before, cloud_sampler, at, 0.0).rgb;
            let apart = abs(now - then);
            change = max(change, max(apart.r, max(apart.g, apart.b)));
        }
    }
    let shown = textureSampleLevel(cloud_current, cloud_sampler, uv, 0.0).rgb;
    let brightest = max(shown.r, max(shown.g, shown.b));
    motion.z = select(0.0, REACTIVE_ANEW, change > LAMP_CHANGE * brightest);
    return SkyMotionOut(motion);
}
