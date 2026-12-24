#define_import_path rusty::finish

// The finish: exposure, colour grading, the tone mapping operator, then
// the distance fog (`rusty::distance_fog`). The world draws in linear HDR and the
// finish pass (`finish_pass.wgsl`) finishes each of its pixels, so a
// material stage's `finish` returns its colour unchanged. The background
// (clear colour or sky) is drawn before the world and never finished, so a
// fog colour equal to the background fades geometry into it exactly.

#import rusty::view::frame
#import rusty::distance_fog::{fog_color, visibility}
#import rusty::tonemap::{aces_filmic, aces_filmic_of, neutral, neutral_of, rolloff, rolloff_of}

const TONE_NEUTRAL: u32 = 1u;
const TONE_ACES_FILMIC: u32 = 2u;
const TONE_ROLLOFF: u32 = 3u;

// A material stage's finish: the finish pass does the work.
fn finish(color: vec4<f32>, world_position: vec3<f32>) -> vec4<f32> {
    return color;
}

const GRADED: u32 = 1u;
const MIDDLE_GREY: f32 = 0.18;

// Linear Rec. 709 to LMS (CAT02) and back, for white balance; a vector
// times the matrix takes each row of the usual matrix.
const LINEAR_TO_LMS: mat3x3<f32> = mat3x3<f32>(
    3.90405e-1, 5.49941e-1, 8.92632e-3,
    7.08416e-2, 9.63172e-1, 1.35775e-3,
    2.31082e-2, 1.28021e-1, 9.36245e-1,
);
const LMS_TO_LINEAR: mat3x3<f32> = mat3x3<f32>(
    2.85847e+0, -1.62879e+0, -2.48910e-2,
    -2.10182e-1, 1.15820e+0, 3.24281e-4,
    -4.18120e-2, -1.18169e-1, 1.06867e+0,
);

// The product's colour grading, before the operator: white balance, then
// contrast about middle grey on a log scale, then saturation about the
// luminance.
fn graded(rgb: vec3<f32>) -> vec3<f32> {
    if frame.modes.z != GRADED {
        return rgb;
    }
    let balanced = ((rgb * LINEAR_TO_LMS) * frame.balance.xyz) * LMS_TO_LINEAR;
    let contrasted = MIDDLE_GREY * pow(max(balanced, vec3<f32>(1e-6)) / MIDDLE_GREY, vec3<f32>(frame.grading.x));
    let luminance = dot(contrasted, vec3<f32>(0.2126, 0.7152, 0.0722));
    return max(mix(vec3<f32>(luminance), contrasted, frame.grading.y), vec3<f32>(0.0));
}

// Linear `rgb` graded and through the operator.
fn toned(rgb: vec3<f32>) -> vec3<f32> {
    let color = graded(rgb * frame.finish.x);
    if frame.modes.x == TONE_NEUTRAL {
        return neutral(color);
    } else if frame.modes.x == TONE_ACES_FILMIC {
        return aces_filmic(color);
    } else if frame.modes.x == TONE_ROLLOFF {
        return rolloff(color);
    }
    return color;
}

// The brightest a colour is taken for: no light shows as white.
const SHOWN_MOST: f32 = 0.98;
// The same for a thing's own light with next to no fog before it, so that a
// lamp far past white keeps nearly all of it.
const SHOWN_MOST_CLEAR: f32 = 0.99999;

// The light that the operator and the grading's saturation show as `shown`.
// Below nothing in a channel: no light shows so.
fn unshown(shown: vec3<f32>) -> vec3<f32> {
    var color = shown;
    if frame.modes.x == TONE_NEUTRAL {
        color = neutral_of(color);
    } else if frame.modes.x == TONE_ACES_FILMIC {
        color = aces_filmic_of(color);
    } else if frame.modes.x == TONE_ROLLOFF {
        color = rolloff_of(color);
    }
    if frame.modes.z == GRADED {
        let luminance = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
        color = mix(vec3<f32>(luminance), color, 1.0 / max(frame.grading.y, 1e-2));
    }
    return color;
}

fn least(color: vec3<f32>) -> f32 {
    return min(color.r, min(color.g, color.b));
}

fn most(color: vec3<f32>) -> f32 {
    return max(color.r, max(color.g, color.b));
}

// The world's light that the finish shows as `shown` (display-linear), or as
// near to it as it shows any: an operator turns bright light whiter, so it has no light for a
// colour both bright and strong. Its brightest channel is then taken down and
// its darkest up, by as little as finds one.
fn light_nearest(shown: vec3<f32>) -> vec3<f32> {
    var color = unshown(shown);
    if least(color) < -1e-4 {
        let low = least(shown);
        let high = most(shown);
        var short = 0.0;
        var enough = 0.5 * (high - low);
        for (var step = 0u; step < 5u; step++) {
            let by = 0.5 * (short + enough);
            if least(unshown(clamp(shown, vec3<f32>(low + by), vec3<f32>(high - by)))) < 0.0 {
                short = by;
            } else {
                enough = by;
            }
        }
        color = unshown(clamp(shown, vec3<f32>(low + enough), vec3<f32>(high - enough)));
    }
    color = max(color, vec3<f32>(0.0));
    if frame.modes.z == GRADED {
        color = MIDDLE_GREY * pow(color / MIDDLE_GREY, vec3<f32>(1.0 / max(frame.grading.x, 1e-2)));
        color = max(((color * LINEAR_TO_LMS) / frame.balance.xyz) * LMS_TO_LINEAR, vec3<f32>(0.0));
    }
    return color / max(frame.finish.x * frame.volumetric_fog.z, 1e-6);
}

// The light that shows as `light` does through distance fog of colour `fog`
// that leaves `left` of it: the finish lays that over the finished picture, so
// a lamp too bright to show dims by its share all the same.
//
// How bright a lamp is past white does not show, but a surface that mirrors
// little of it needs it. As the fog thins to nothing it all comes back.
fn light_behind_fog(light: vec3<f32>, fog: vec3<f32>, left: f32) -> vec3<f32> {
    if left >= 1.0 {
        return light;
    }
    let shown = mix(fog, toned(light * frame.volumetric_fog.z), left);
    if frame.modes.x == 0u {
        return light_nearest(max(shown, vec3<f32>(0.0)));
    }
    let clear = saturate((left - 0.9) * 10.0);
    let highest = mix(SHOWN_MOST, SHOWN_MOST_CLEAR, clear);
    let given = light_nearest(clamp(shown, vec3<f32>(0.0), vec3<f32>(highest)));
    // This one shows all light past some brightness as the same white.
    return select(given, mix(given, light, clear), frame.modes.x == TONE_ACES_FILMIC);
}

// Finish linear `rgb` seen along `ray` from the camera (zero: not fogged),
// in the world: a backdrop pass passes its world-equivalent ray.
fn finish_linear(rgb: vec3<f32>, ray: vec3<f32>) -> vec3<f32> {
    let seen = toned(rgb);
    if frame.modes.y == 0u || all(ray == vec3<f32>(0.0)) {
        return seen;
    }
    return mix(fog_color(ray), seen, visibility(ray));
}
