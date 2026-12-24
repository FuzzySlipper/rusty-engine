#define_import_path rusty::tonemap

// Tone mapping operators over linear colour, before the target encodes it.

// ACES filmic (Stephen Hill's RRT and ODT fit), with three.js's exposure
// normalisation (input / 0.6).
fn aces_filmic(input: vec3<f32>) -> vec3<f32> {
    let aces_in = mat3x3<f32>(
        vec3<f32>(0.59719, 0.07600, 0.02840),
        vec3<f32>(0.35458, 0.90834, 0.13383),
        vec3<f32>(0.04823, 0.01566, 0.83777),
    );
    let aces_out = mat3x3<f32>(
        vec3<f32>(1.60475, -0.10208, -0.00327),
        vec3<f32>(-0.53108, 1.10813, -0.07276),
        vec3<f32>(-0.07367, -0.00605, 1.07602),
    );
    let color = aces_in * (input / 0.6);
    let a = color * (color + 0.0245786) - 0.000090537;
    let b = color * (0.983729 * color + 0.4329510) + 0.238081;
    return clamp(aces_out * (a / b), vec3<f32>(0.0), vec3<f32>(1.0));
}

// The light `aces_filmic` shows as `shown`, each channel of it below 1. Below
// nothing in a channel: no light shows so.
fn aces_filmic_of(shown: vec3<f32>) -> vec3<f32> {
    let aces_out = mat3x3<f32>(
        vec3<f32>(0.643038, 0.059269, 0.005962),
        vec3<f32>(0.311187, 0.931436, 0.063929),
        vec3<f32>(0.045775, 0.009295, 0.930118),
    );
    let aces_in = mat3x3<f32>(
        vec3<f32>(1.764741, -0.147028, -0.036337),
        vec3<f32>(-0.675778, 1.160252, -0.162436),
        vec3<f32>(-0.088963, -0.013224, 1.198773),
    );
    let fitted = aces_out * shown;
    let a = 1.0 - 0.983729 * fitted;
    let b = 0.0245786 - 0.4329510 * fitted;
    let c = 0.000090537 + 0.238081 * fitted;
    let color = (sqrt(b * b + 4.0 * a * c) - b) / (2.0 * a);
    return aces_in * color * 0.6;
}

// Khronos PBR Neutral: colours below the compression start keep their hue
// and value (less a small toe offset); highlights compress toward white.
fn neutral(input: vec3<f32>) -> vec3<f32> {
    let start_compression = 0.8 - 0.04;
    let desaturation = 0.15;
    let lowest = min(input.r, min(input.g, input.b));
    let offset = select(0.04, lowest - 6.25 * lowest * lowest, lowest < 0.08);
    let color = input - offset;
    let peak = max(color.r, max(color.g, color.b));
    if peak < start_compression {
        return color;
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    let compressed = color * (new_peak / peak);
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(compressed, vec3<f32>(new_peak), g);
}

// The light `neutral` shows as `shown`, each channel of it below 1. Below
// nothing in a channel: no light shows so.
fn neutral_of(shown: vec3<f32>) -> vec3<f32> {
    let start_compression = 0.8 - 0.04;
    let desaturation = 0.15;
    let new_peak = max(shown.r, max(shown.g, shown.b));
    var color = shown;
    if new_peak >= start_compression {
        let d = 1.0 - start_compression;
        let peak = d * d / (1.0 - new_peak) - d + start_compression;
        let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
        color = (shown - new_peak * g) / (1.0 - g) * (peak / new_peak);
    }
    let lowest = max(min(color.r, min(color.g, color.b)), 0.0);
    return color + select(0.04, 0.4 * sqrt(lowest) - lowest, lowest < 0.04);
}

// The peak channel below which `rolloff` changes nothing.
const ROLLOFF_KNEE: f32 = 0.9;

// Exact below the knee, with no toe, so a painted palette reaches the screen
// as painted. Above it the peak channel eases toward 1, leaving the knee at
// the slope it arrived with, and the others scale with it: every channel keeps
// its share of the colour, so a saturated light keeps its hue and does not
// whiten.
fn rolloff(input: vec3<f32>) -> vec3<f32> {
    let peak = max(input.r, max(input.g, input.b));
    if peak <= ROLLOFF_KNEE {
        return input;
    }
    let room = 1.0 - ROLLOFF_KNEE;
    return input * ((1.0 - room * room / (peak - ROLLOFF_KNEE + room)) / peak);
}

// The light `rolloff` shows as `shown`, each channel of it below 1.
fn rolloff_of(shown: vec3<f32>) -> vec3<f32> {
    let peak = max(shown.r, max(shown.g, shown.b));
    if peak <= ROLLOFF_KNEE {
        return shown;
    }
    let room = 1.0 - ROLLOFF_KNEE;
    return shown * ((room * room / (1.0 - peak) + ROLLOFF_KNEE - room) / peak);
}
