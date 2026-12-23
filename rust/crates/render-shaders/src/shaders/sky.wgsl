// The equirectangular sky behind the world pass, blending two panoramas;
// the sun's disc and halo (`Frame.sun`, `Frame.atmosphere`), added over the
// sky or clear colour when the atmosphere draws them, and the moons'
// (`Frame.moons`, `fs_moon`); and the cloud layer
// over both, flat (`fs_clouds`) or raymarched (`fs_clouds_march`, drawn by
// `fs_clouds_composite`). With a disc radiance the sun's light, and the
// moon's, also go to bloom (`fs_sun_glow`). Under a motion target the world
// pass writes the sky's motion where it leaves the sky open
// (`fs_sky_motion`).

#import rusty::types::{Moon, MOON_SLOTS, PI}
#import rusty::depth::DEPTH_FAR
#import rusty::view::{frame, world_equivalent}
#import rusty::clouds::{cloud_cover, cloud_coverage, cloud_density, cloud_detail, cloud_hash, cloud_kind_detail, cloud_moonlight, cloud_sunlight, CLOUD_OCTAVES}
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
    let overcast = sky.clouds.x * sky.clouds.x;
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
    layer.p = (layer.ground - sky.cloud_drift.xy * frame.time.x) / sky.clouds.z;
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
    let drift = sky.cloud_drift.xy * frame.time.x;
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
    let color = sky.cloud_color.rgb * (direct * 0.9 + ambient) * (1.0 - 0.6 * layer.coverage.y);
    return vec4<f32>(color * layer.alpha, layer.alpha);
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

// Extinction per metre of the volumetric clouds at full density.
const CLOUD_EXTINCTION: f32 = 0.004;
// Light scattered many times inside a cloud reaches deeper than Beer's law
// alone lets it: a second, weaker, longer-reaching term (after Wrenninge).
const CLOUD_MULTIPLE_SCATTER: f32 = 0.35;
const CLOUD_MULTIPLE_REACH: f32 = 0.2;
// Steps of the march toward the sun, for each sample's own shadow.
const CLOUD_LIGHT_STEPS: i32 = 2;
// How far the clouds reach before they fade into the panorama, metres.
const CLOUD_REACH: f32 = 30000.0;

// The cloud layer raymarched through a slab from its altitude up by its
// thickness, at reduced resolution (render-wgpu `cloud_march.rs`) and
// filtered over frames: `fs_clouds_march` marches each pixel of a target
// half the view's size, its step offset moving each frame, and blends it
// with that pixel's cloud as the view's previous frame saw it (reprojected
// by the camera's move and the clouds' drift); `fs_clouds_composite` draws
// that over the background, premultiplied as the flat layer.

struct CloudSample {
    // Premultiplied colour and opacity.
    color: vec4<f32>,
    // The distance along the ray of the cloud it sees, metres.
    distance: f32,
};

struct CloudMarchParams {
    // The view's previous frame: view-projection and eye.
    prev_view_proj: mat4x4<f32>,
    // xyz: the previous eye; w: seconds since the previous frame (the
    // clouds drifted that long).
    prev_eye: vec4<f32>,
    // x: the history's weight (0: none); y: this frame's step phase; zw:
    // the reduced target's size, pixels.
    temporal: vec4<f32>,
};

@group(2) @binding(0) var<uniform> cloud_march: CloudMarchParams;
@group(2) @binding(1) var cloud_history: texture_2d<f32>;
@group(2) @binding(2) var cloud_sampler: sampler;
@group(2) @binding(3) var cloud_current: texture_2d<f32>;

// One ray through the cloud slab (`Frame.clouds`): each sample's density (`rusty::clouds::cloud_density`) is lit by
// the sun through the cloud between it and the sun (Beer's law, with a
// forward-scattering lobe and a dark-edge powder term) and by the sky behind
// it, and dims what lies past it. Toward the horizon the clouds fade into
// the panorama, as the flat layer's do. Steps per ray: `Frame.cloud_drift.w`.
fn march_clouds(direction: vec3<f32>, pixel: vec2<f32>, phase: f32) -> CloudSample {
    var none: CloudSample;
    if direction.y <= 0.01 {
        return none;
    }
    let base = frame.clouds.y;
    let top = base + frame.clouds.w;
    let camera = frame.camera.xyz;
    let start = max((base - camera.y) / direction.y, 0.0);
    let end = min(max((top - camera.y) / direction.y, 0.0), CLOUD_REACH);
    if end <= start {
        return none;
    }
    let steps = max(i32(frame.cloud_drift.w), 1);
    let step = (end - start) / f32(steps);
    // A per-pixel offset breaks the steps' banding into fine noise; it
    // moves each frame (`phase`), so the temporal history gathers them.
    let jitter = fract(fract(sin(dot(pixel, vec2<f32>(12.9898, 78.233))) * 43758.5453) + phase);
    // Toward the sun, below the horizon too: a sun under the layer lights
    // the side of each cloud facing it, through the cloud between them.
    let toward_sun = normalize(frame.sun.xyz + vec3<f32>(0.0, 1e-3, 0.0));
    let lobe = scattering_lobe(direction, toward_sun);
    // The moon, a second light when it has one.
    let moon = cloud_moonlight();
    let moonlit = any(moon > vec3<f32>(0.0));
    let toward_moon = normalize(frame.moon_light.xyz + vec3<f32>(0.0, 1e-3, 0.0));
    let moon_lobe = scattering_lobe(direction, toward_moon);
    let light_step = frame.clouds.w * 0.18;
    // The sky a little above the horizon, at its coarsest, lights them too.
    let uv = panorama_uv(normalize(vec3<f32>(direction.x, max(direction.y, 0.05) + 0.2, direction.z)));
    let behind = sky_behind(uv);
    let grey = dot(behind, vec3<f32>(0.299, 0.587, 0.114));
    let ambient = mix(vec3<f32>(grey), behind, 0.5) * 1.05;
    var transmittance = 1.0;
    var color = vec3<f32>(0.0);
    var weighted = 0.0;
    for (var index = 0; index < steps; index = index + 1) {
        let t = start + (f32(index) + jitter) * step;
        let position = camera + direction * t;
        let density = cloud_density(position, 2, sky.cloud_color.w);
        if density <= 0.002 {
            continue;
        }
        let extinction = density * CLOUD_EXTINCTION;
        let powder = 1.0 - exp(-2.0 * extinction * step);
        let here = cloud_coverage(position.xz);
        let height = clamp((position.y - base) / max(here.z, 1.0), 0.0, 1.0);
        let darkness = here.y;
        var direct = cloud_sunlight(position) * light_through(position, toward_sun, light_step) * lobe;
        if moonlit {
            direct += moon * light_through(position, toward_moon, light_step) * moon_lobe;
        }
        let lit = (direct * mix(0.7, 1.0, powder) * 0.45
            + ambient * mix(0.6, 0.9, height)) * (1.0 - 0.6 * darkness);
        let passes = exp(-extinction * step);
        color += transmittance * lit * (1.0 - passes);
        weighted += transmittance * (1.0 - passes) * t;
        transmittance *= passes;
        if transmittance < 0.02 {
            break;
        }
    }
    let fade = smoothstep(0.02, 0.3, direction.y) * (1.0 - smoothstep(CLOUD_REACH * 0.5, CLOUD_REACH, start));
    let opacity = 1.0 - transmittance;
    var sample: CloudSample;
    sample.color = vec4<f32>(sky.cloud_color.rgb * color * fade, opacity * fade);
    // Where the cloud the ray sees stands, for reprojection: its
    // opacity-weighted distance, or the slab's middle through clear air.
    sample.distance = select((start + end) * 0.5, weighted / opacity, opacity > 1e-3);
    return sample;
}

// Forward scattering toward a light at `toward` seen along `direction`, with
// some back scatter.
fn scattering_lobe(direction: vec3<f32>, toward: vec3<f32>) -> f32 {
    let g = 0.6;
    let forward = (1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * dot(direction, toward), 1.5);
    return mix(1.0, min(forward, 4.0), 0.25);
}

// The share of a light from `toward` reaching `position` through the cloud
// between them (Beer's law, with the longer-reaching multiple scattering).
fn light_through(position: vec3<f32>, toward: vec3<f32>, light_step: f32) -> f32 {
    var optical = 0.0;
    for (var k = 1; k <= CLOUD_LIGHT_STEPS; k = k + 1) {
        optical += cloud_density(position + toward * light_step * f32(k), 1, 0.0) * light_step;
    }
    return exp(-CLOUD_EXTINCTION * optical)
        + CLOUD_MULTIPLE_SCATTER * exp(-CLOUD_EXTINCTION * CLOUD_MULTIPLE_REACH * optical);
}

// One pixel of the reduced clouds, blended with its history.
@fragment
fn fs_clouds_march(in: SkyOut) -> @location(0) vec4<f32> {
    let direction = view_direction(in.ndc);
    let current = march_clouds(direction, in.clip.xy, cloud_march.temporal.y);
    let weight = cloud_march.temporal.x;
    if weight <= 0.0 {
        return current.color;
    }
    // The cloud this pixel sees, where it stood a frame ago (it drifted),
    // as the previous view saw it.
    let point = frame.camera.xyz + direction * current.distance;
    let drifted = point - vec3<f32>(frame.cloud_drift.x, 0.0, frame.cloud_drift.y) * cloud_march.prev_eye.w;
    let clip = cloud_march.prev_view_proj * vec4<f32>(drifted, 1.0);
    if clip.w <= 0.0 {
        return current.color;
    }
    let uv = vec2<f32>(clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5);
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return current.color;
    }
    let previous = textureSampleLevel(cloud_history, cloud_sampler, uv, 0.0);
    // A pixel whose cloud moved across the target trusts its history less.
    let size = cloud_march.temporal.zw;
    let moved = length((uv - in.clip.xy / size) * size);
    return mix(previous, current.color, clamp(weight + moved * 0.5, weight, 1.0));
}

// The reduced clouds over the view's background, upscaled.
@fragment
fn fs_clouds_composite(in: SkyOut) -> @location(0) vec4<f32> {
    let uv = vec2<f32>(in.ndc.x * 0.5 + 0.5, 0.5 - in.ndc.y * 0.5);
    return textureSampleLevel(cloud_current, cloud_sampler, uv, 0.0);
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

@fragment
fn fs_sky_motion_flat(in: SkyOut) -> SkyMotionOut {
    let direction = view_direction(in.ndc);
    let layer = flat_layer(direction);
    // As `flat_layer` meets the layer: at its altitude above the camera.
    let above = sky.clouds.y - world_equivalent(frame.camera.xyz).y;
    let distance = above / max(direction.y, 0.02);
    return SkyMotionOut(sky_and_cloud_motion(in.clip, direction, distance, sky.cloud_drift.xy, layer.alpha));
}

@fragment
fn fs_sky_motion_marched(in: SkyOut) -> SkyMotionOut {
    let direction = view_direction(in.ndc);
    let uv = vec2<f32>(in.ndc.x * 0.5 + 0.5, 0.5 - in.ndc.y * 0.5);
    let coverage = textureSampleLevel(cloud_current, cloud_sampler, uv, 0.0).a;
    // The slab's middle along the ray, as `march_clouds` takes through
    // clear air: the reduced target keeps no distance.
    let base = frame.clouds.y;
    let start = max((base - frame.camera.y) / max(direction.y, 0.01), 0.0);
    let end = min(max((base + frame.clouds.w - frame.camera.y) / max(direction.y, 0.01), 0.0), CLOUD_REACH);
    let distance = max((start + end) * 0.5, start);
    return SkyMotionOut(sky_and_cloud_motion(in.clip, direction, distance, frame.cloud_drift.xy, select(0.0, coverage, direction.y > 0.01)));
}
