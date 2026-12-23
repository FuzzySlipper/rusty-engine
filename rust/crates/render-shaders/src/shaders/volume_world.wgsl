// The world pass of a voxel volume (VOLUME, render-wgpu `volumes.rs`): the
// box around its solid cells, whose every fragment walks the grid
// (`rusty::volume`) and is lit as a mesh of the cells would be
// (`world.wgsl`).

#import rusty::types::Surface
#ifdef REFERENCE
#import rusty::types::{REFERENCE_SURFACE, REFERENCE_UNLIT}
#endif
#import rusty::view::{frame, parts, instances}
#ifdef MOTION
#import rusty::motion::{motion as drawn_motion, previous_model, surface_motion_output}
#endif
#import rusty::volume::{volume_grid, volume_corner, volume_direction, volume_trace, near_crossing, volume_beside, volume_normal, volume_corner_light}
#import rusty::volume_material::volume_surface
#import rusty::lighting::{weathered, standard_radiance}
#ifdef GUIDES
#import rusty::lighting::environment_brdf
#endif
#import rusty::finish::finish
#ifdef RAY_SHADOWS
#import rusty::ray::ray_pixel
#endif
#import rusty::decals::decaled_across

// As `world.wgsl` binds it.
struct AmbientOcclusion {
    params: vec4<f32>,
};

@group(2) @binding(0) var ambient_occlusion_map: texture_2d<f32>;
@group(2) @binding(1) var ambient_occlusion_sampler: sampler;
@group(2) @binding(2) var<uniform> ambient_occlusion: AmbientOcclusion;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    // In cells of the volume (`VolumeCorner`).
    @location(0) point: vec3<f32>,
    @location(1) @interpolate(flat) part: u32,
    @location(2) @interpolate(flat) eye: vec4<f32>,
    // The rows of cells to clip space that give a hit's depth.
    @location(3) @interpolate(flat) clip_z: vec4<f32>,
    @location(4) @interpolate(flat) clip_w: vec4<f32>,
#ifdef MOTION
    // Cells to where they stood in the previous frame, as homogeneous target
    // pixels (`rusty::motion::target_pixel_of`): its rows.
    @location(5) @interpolate(flat) previous_x: vec4<f32>,
    @location(6) @interpolate(flat) previous_y: vec4<f32>,
    @location(7) @interpolate(flat) previous_z: vec4<f32>,
    @location(8) @interpolate(flat) previous_w: vec4<f32>,
#endif
};

// A model matrix taking cells of `size` to their offset from `eye`: the large
// coordinates of the two cancel before anything is multiplied by them.
fn cells_from(model: mat4x4<f32>, size: f32, eye: vec3<f32>) -> mat4x4<f32> {
    return mat4x4<f32>(model[0] * size, model[1] * size, model[2] * size, vec4<f32>(model[3].xyz - eye, 1.0));
}

@vertex
fn vs_world(
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> VsOut {
    let part = instances[instance];
    let row = parts[part];
    let size = 1.0 / row.emission.w;
    let to_clip = frame.relative_view_proj * cells_from(row.model, size, frame.camera.xyz);
    let placed = volume_corner(volume_grid(row.palette), corner, normal, to_clip);
    let rows = transpose(to_clip);
    var out: VsOut;
    out.clip = placed.clip;
    out.point = placed.point;
    out.part = part;
    out.eye = placed.eye;
    out.clip_z = rows[2];
    out.clip_w = rows[3];
#ifdef MOTION
    let previous = transpose(drawn_motion.to_pixels * drawn_motion.previous_view_proj
        * cells_from(previous_model(part), size, drawn_motion.previous_camera.xyz));
    out.previous_x = previous[0];
    out.previous_y = previous[1];
    out.previous_z = previous[2];
    out.previous_w = previous[3];
#endif
    return out;
}

struct VolumeOut {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef GUIDES
    // As `world.wgsl` `OpaqueOut`.
    @location(2) diffuse_albedo: vec4<f32>,
    @location(3) specular_albedo: vec4<f32>,
    @location(4) normal_roughness: vec4<f32>,
#endif
    @builtin(frag_depth) depth: f32,
};

// The surface a fragment of the box shows.
struct Drawn {
    // Its ray met a cell before the far plane.
    found: bool,
    unlit: bool,
    depth: f32,
    // Where, in cells.
    place: vec4<f32>,
    surface: Surface,
};

fn drawn_surface(in: VsOut) -> Drawn {
    // The neighbouring pixels' rays, for how the surface runs on beside this
    // one: taken from the box, which does not jump where the cells do.
    let right = in.point + dpdx(in.point);
    let below = in.point + dpdy(in.point);
    var out: Drawn;
    let row = parts[in.part];
    let grid = volume_grid(row.palette);
    let direction = volume_direction(in.point, in.eye);
    let hit = volume_trace(grid, in.point, direction, near_crossing(in.point, direction, in.clip_z), true);
    out.place = vec4<f32>(hit.point, 1.0);
    out.depth = dot(in.clip_z, out.place) / dot(in.clip_w, out.place);
    if !hit.found || out.depth > 1.0 {
        return out;
    }
    out.found = true;
    out.depth = max(out.depth, 0.0);
    let dx = volume_beside(hit, right, in.eye) - hit.point;
    let dy = volume_beside(hit, below, in.eye) - hit.point;
    let drawn = volume_surface(grid, hit, volume_normal(hit), dx, dy,
        vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w));
    var surface = drawn.surface;
    let size = 1.0 / row.emission.w;
    let to_world = mat3x3<f32>(row.model[0].xyz * size, row.model[1].xyz * size, row.model[2].xyz * size);
    surface.world_position = to_world * hit.point + row.model[3].xyz;
    surface.normal = normalize(mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * surface.normal);
    surface.tint *= vec4<f32>(row.color.rgb, 1.0);
    surface.base *= vec4<f32>(row.color.rgb, 1.0);
#ifdef RAY_SHADOWS
    ray_pixel = vec2<u32>(in.clip.xy);
#endif
    if !drawn.unlit {
        surface.occlusion *= volume_corner_light(grid, hit);
        let screen_occlusion = textureSampleLevel(ambient_occlusion_map, ambient_occlusion_sampler,
            in.clip.xy * ambient_occlusion.params.yz, 0.0).r;
        surface.occlusion *= mix(1.0, screen_occlusion, ambient_occlusion.params.x);
        surface = weathered(surface, !drawn.keeps_dry, false, 0.0);
        surface = decaled_across(surface, to_world * dx, to_world * dy, false, false);
    }
    out.unlit = drawn.unlit;
    out.surface = surface;
    return out;
}

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(greater_equal)
#endif
fn fs_world_opaque(in: VsOut) -> VolumeOut {
    let drawn = drawn_surface(in);
    var out: VolumeOut;
    out.depth = drawn.depth;
    if !drawn.found {
        discard;
        return out;
    }
    let surface = drawn.surface;
    var shaded = surface.base.rgb;
    if !drawn.unlit {
        // A cube's faces are flat, so nothing widens the roughness
        // (`rusty::lighting::filtered_roughness`).
        shaded = standard_radiance(surface.base.rgb, surface.normal, surface.world_position,
            surface.roughness, surface.metalness, surface.occlusion) + surface.emission;
    }
    out.color = vec4<f32>(finish(vec4<f32>(shaded, 1.0), surface.world_position).rgb, 1.0);
#ifdef MOTION
    let previous = vec4<f32>(dot(in.previous_x, drawn.place), dot(in.previous_y, drawn.place), dot(in.previous_z, drawn.place),
        dot(in.previous_w, drawn.place));
    out.motion = surface_motion_output(in.clip, previous);
#endif
#ifdef GUIDES
    out.normal_roughness = vec4<f32>(surface.normal, surface.roughness);
    if !drawn.unlit {
        let f0 = mix(vec3<f32>(0.04), surface.base.rgb, surface.metalness);
        let n_dot_v = max(dot(surface.normal, normalize(frame.camera.xyz - surface.world_position)), 1e-4);
        out.diffuse_albedo = vec4<f32>(surface.base.rgb * (1.0 - surface.metalness), 1.0);
        out.specular_albedo = vec4<f32>(environment_brdf(f0, surface.roughness, n_dot_v), 1.0);
    }
#endif
    return out;
}

#ifdef REFERENCE
// As `world.wgsl` `ReferenceOut`.
struct ReferenceOut {
    @location(0) base: vec4<f32>,
    @location(1) emission: vec4<f32>,
    @location(2) normal: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(greater_equal)
#endif
fn fs_reference(in: VsOut) -> ReferenceOut {
    let drawn = drawn_surface(in);
    var out: ReferenceOut;
    out.depth = drawn.depth;
    if !drawn.found {
        discard;
        return out;
    }
    let surface = drawn.surface;
    if drawn.unlit {
        out.base = vec4<f32>(0.0, 0.0, 0.0, REFERENCE_SURFACE);
        out.emission = vec4<f32>(surface.base.rgb, 0.0);
        out.normal = vec4<f32>(surface.normal, REFERENCE_UNLIT);
    } else {
        out.base = vec4<f32>(surface.base.rgb, REFERENCE_SURFACE);
        out.emission = vec4<f32>(surface.emission, surface.metalness);
        out.normal = vec4<f32>(surface.normal, surface.roughness);
    }
    return out;
}
#endif
