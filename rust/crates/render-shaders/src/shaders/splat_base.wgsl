// A hybrid splat figure's base mesh on a pixel grid (render-wgpu `splats.rs`,
// #11229): drawn into its run's layer before its Gaussians, as the layer
// holds them (`splats.wgsl` `fs_splat` and `fs_splat_lit`), so the grid's
// blocks average mesh and splats alike, light them once and snap them. It
// writes the layer's own depth, which the Gaussians are tested against.

struct Base {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    model: mat4x4<f32>,
    // Linear: the material's colour and texture tint, times the figure's
    // multiplier; w 1 when the base colour texture is read.
    color: vec4<f32>,
    // Roughness, metalness, the occlusion map's strength (0 without one),
    // and 1 when the map packs roughness and metalness in its green and
    // blue (glTF's).
    material: vec4<f32>,
};

@group(0) @binding(0) var<uniform> base: Base;
@group(0) @binding(1) var base_texture: texture_2d<f32>;
@group(0) @binding(2) var base_sampler: sampler;
@group(0) @binding(3) var occlusion_texture: texture_2d<f32>;
@group(0) @binding(4) var occlusion_sampler: sampler;

struct BaseVarying {
    @builtin(position) position: vec4<f32>,
    // View space.
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

@vertex
fn vs_base(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
) -> BaseVarying {
    var out: BaseVarying;
    out.position = base.view_proj * (base.model * vec4<f32>(position, 1.0));
    out.normal = (base.view * vec4<f32>((base.model * vec4<f32>(normal, 0.0)).xyz, 0.0)).xyz;
    out.uv = uv;
    out.color = color;
    return out;
}

fn linear_to_srgb(color: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = clamped * 12.92;
    let high = 1.055 * pow(clamped, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, clamped <= vec3<f32>(0.0031308));
}

// Its colour in display space, as the Gaussians' layer holds theirs, wholly
// covering.
fn display(in: BaseVarying) -> vec4<f32> {
    var color = base.color.rgb * in.color.rgb;
    if base.color.w > 0.5 {
        color = color * textureSample(base_texture, base_sampler, in.uv).rgb;
    }
    return vec4<f32>(linear_to_srgb(color), 1.0);
}

struct BaseOut {
    @location(0) color: vec4<f32>,
    // 1 − its depth, and no motion: the composite writes the figure's.
    @location(1) surface: vec4<f32>,
};

@fragment
fn fs_base(in: BaseVarying) -> BaseOut {
    return BaseOut(display(in), vec4<f32>(1.0 - in.position.z, 0.0, 0.0, 1.0));
}

struct BaseLitOut {
    @location(0) color: vec4<f32>,
    @location(1) surface: vec4<f32>,
    // The view-space normal's xy and the occlusion (none).
    @location(2) normal: vec4<f32>,
    // Roughness and metalness.
    @location(3) material: vec4<f32>,
};

// Lit: the normal facing the viewer (a double-sided mesh's back face turns
// its normal round), and the occlusion and material the light pass reads.
@fragment
fn fs_base_lit(in: BaseVarying, @builtin(front_facing) front: bool) -> BaseLitOut {
    var normal = normalize(in.normal);
    if !front {
        normal = -normal;
    }
    let map = textureSample(occlusion_texture, occlusion_sampler, in.uv).rgb;
    let occlusion = mix(1.0, map.r, base.material.z);
    var surface = base.material.xy;
    if base.material.w > 0.5 {
        surface = surface * map.gb;
    }
    return BaseLitOut(
        display(in),
        vec4<f32>(1.0 - in.position.z, 0.0, 0.0, 1.0),
        vec4<f32>(normal.xy, occlusion, 1.0),
        vec4<f32>(surface, 0.0, 1.0),
    );
}

// A run that keeps no surface: its colour alone.
@fragment
fn fs_base_colour(in: BaseVarying) -> @location(0) vec4<f32> {
    return display(in);
}
