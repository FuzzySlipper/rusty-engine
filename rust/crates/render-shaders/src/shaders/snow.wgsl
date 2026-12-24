#define_import_path rusty::snow

#import rusty::clouds::cloud_noise
#import rusty::view::frame

// Snow (`Frame.weather.zw`, `Frame.snow_color`, `CameraView.SetSnow`): it
// lies on lit surfaces that face up and stand under the open sky. A face
// holds the whole amount when flat, less as it steepens and none from
// `SNOW_STEEPEST` (about 73 degrees from up) on. Noise over the ground in
// patches about `SNOW_PATCH_METRES` across breaks its edge, as snow falls
// from above: soft on flat ground and sharper on steep faces. With a texel
// density the cover is decided per texel of a world grid over the ground, so
// its edge steps as painted pixels. Snow lies over what is wet: covered
// ground takes the snow's colour and roughness, and the ground between
// patches stays wet.
const SNOW_STEEPEST: f32 = 0.3;
const SNOW_PATCH_METRES: f32 = 1.7;
const SNOW_BREAKUP: f32 = 0.8;
const SNOW_EDGE_FLAT: f32 = 0.04;
const SNOW_EDGE_STEEP: f32 = 0.01;
const SNOW_ROUGHNESS: f32 = 0.8;

// Where the snow decides its cover: `position`, or with a texel density the
// centre of its texel on a world grid over the ground (x and z; the height
// stays, for the sky's lookup).
fn snow_texel(position: vec3<f32>) -> vec3<f32> {
    let density = frame.weather.w;
    if density <= 0.0 {
        return position;
    }
    let snapped = (floor(position.xz * density) + 0.5) / density;
    return vec3<f32>(snapped.x, position.y, snapped.y);
}

// How much of a surface at texel `at` with up component `up` under a sky
// `open` (0 to 1) the snow covers, 0 to 1. The noise only breaks the edge:
// where the amount, the slope and the sky decide the cover whatever it says
// (open flat ground under a full cover), it is not taken.
fn snow_cover(at: vec3<f32>, up: f32, open: f32) -> f32 {
    let amount = frame.weather.z;
    if amount <= 0.0 || up <= SNOW_STEEPEST || open <= 0.0 {
        return 0.0;
    }
    let hold = smoothstep(SNOW_STEEPEST, 1.0, up);
    let level = amount * hold * open;
    let stepped = frame.weather.w > 0.0;
    let edge = select(mix(SNOW_EDGE_STEEP, SNOW_EDGE_FLAT, hold), 0.0, stepped);
    let reach = 0.5 * SNOW_BREAKUP;
    if level - reach >= 0.5 + edge {
        return 1.0;
    }
    if level + reach < 0.5 - edge {
        return 0.0;
    }
    let lies = level - snow_breakup(at);
    if stepped {
        return step(0.5, lies);
    }
    return smoothstep(0.5 - edge, 0.5 + edge, lies);
}

fn snow_breakup(at: vec3<f32>) -> f32 {
    let p = at.xz / SNOW_PATCH_METRES;
    let noise = cloud_noise(p) * 0.65 + cloud_noise(p * 2.9 + vec2<f32>(11.3, 5.1)) * 0.35;
    return (noise - 0.5) * SNOW_BREAKUP;
}

// How deep it lies there under an open sky, as a share of a whole cover's
// depth: all of it under that, and from nothing at a patch's edge.
fn snow_depth(at: vec3<f32>, up: f32) -> f32 {
    let amount = frame.weather.z;
    if amount <= 0.0 || up <= SNOW_STEEPEST {
        return 0.0;
    }
    let level = amount * smoothstep(SNOW_STEEPEST, 1.0, up);
    let whole = 0.5 - 0.5 * SNOW_BREAKUP;
    if level - 0.5 >= 0.5 * SNOW_BREAKUP + whole {
        return 1.0;
    }
    return smoothstep(0.0, mix(0.5, whole, level), level - snow_breakup(at) - 0.5);
}
