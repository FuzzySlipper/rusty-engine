
// The faces of a voxel volume that have one material with a product's shader
// (MATERIAL_CELLS), in a draw of their own: the volume's box, as
// `volume_world.wgsl` draws it, whose fragments shade what `world.wgsl`, before
// this, shades of a mesh of the faces. The rest of the volume leaves them out.
//
// A product's shader may ask how anything changes over the pixel, as over a
// mesh's triangle, so the four pixels of a quad shade each face that any of
// their own rays met together, each where its ray meets the face's plane, and
// keep the light of their own. That is one face for nearly every quad.

#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR}
#import rusty::volume::{volume_grid, volume_row, volume_direction, volume_normal, volume_corner_light, volume_sight, volume_next, near_crossing, box_across, rays_across, kept_face, kept_hit, cell_met, is_one_surface, VolumeGrid, VolumeHit}
#import rusty::depth::near_plane
#import rusty::volume_view::{VolumeFragment, volume_vertex, depth_of, previous_of, cells_origin, follow_ray, hit_drawer, keeper, blended_rays, blended_place, is_scene, edge_vertex, kept_at, samples_kept, samples_beside, samples_midst}
#import rusty::volume_material::{face_place, face_seen, SEES_SHOWN, FACE_STOPS, FACE_BLENDED}
#ifdef BLENDED_CELLS
#ifdef SCENE_COLOR
#import rusty::scene_reflection::scene_depth
#else
// The opaque world's depth, as `volume_world.wgsl` binds it.
@group(2) @binding(0) var scene_depth: texture_depth_2d;
#endif
#endif

@vertex
fn vs_world(
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> VolumeFragment {
    return volume_vertex(corner, normal, instance);
}

// The draw's own faces (`rusty::volume_material` `face_drawer`).
fn own_drawer(part: u32) -> u32 {
    return u32(parts[part].instance.y) + 2u;
}

// A mesh's fragment where the pixel's ray meets a face or its plane.
fn meshed(in: VolumeFragment, grid: VolumeGrid, hit: VolumeHit) -> VsOut {
    let row = parts[in.part];
    let normal = volume_normal(hit);
    var out: VsOut;
    out.clip = vec4<f32>(in.clip.xy, depth_of(in, vec4<f32>(hit.point, 1.0)), in.clip.w);
    out.world_position = (row.model * vec4<f32>(hit.point / row.emission.w, 1.0)).xyz;
    out.normal = mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * normal;
    out.part = in.part;
    out.color = vec4<f32>(1.0, 1.0, 1.0, volume_corner_light(grid, hit));
    let place = hit.point * grid.tile + cells_origin(in.part);
#ifdef TRIPLANAR
    out.texture_position = place;
    out.texture_normal = normal;
    out.uv = face_place(normal, 0u, place).uv;
#else
    out.uv = face_place(normal, volume_row(grid.palette + hit.entry).w & 3u, place).uv;
#endif
#ifdef MOTION
    out.previous = previous_of(in, vec4<f32>(hit.point, 1.0));
#endif
    return out;
}

// The quad ------------------------------------------------------------------

// The face a quad's pixels shade next: the first of the pixels' own, each its
// `next` or 0 where it has no more, and 0 once none has.
fn quad_face(pixel: vec2<f32>, next: vec3<u32>) -> vec3<u32> {
    let place = vec2<u32>(pixel) & vec2<u32>(1u);
    let toward = 1.0 - 2.0 * vec2<f32>(place);
    // In halves, which a float holds and subtracts exactly.
    let own = vec4<f32>(vec4<u32>(next.x & 0xffffu, next.x >> 16u, next.y & 0xffffu, next.y >> 16u));
    let own_z = vec2<f32>(vec2<u32>(next.z & 0xffffu, next.z >> 16u));
    let across = own + dpdxFine(own) * toward.x;
    let along = own + dpdyFine(own) * toward.y;
    let opposite = along + dpdxFine(along) * toward.x;
    let across_z = own_z + dpdxFine(own_z) * toward.x;
    let along_z = own_z + dpdyFine(own_z) * toward.y;
    let opposite_z = along_z + dpdxFine(along_z) * toward.x;
    let index = place.x + place.y * 2u;
    var all = array<vec4<f32>, 4>(own, own, own, own);
    all[index ^ 1u] = across;
    all[index ^ 2u] = along;
    all[index ^ 3u] = opposite;
    var all_z = array<vec2<f32>, 4>(own_z, own_z, own_z, own_z);
    all_z[index ^ 1u] = across_z;
    all_z[index ^ 2u] = along_z;
    all_z[index ^ 3u] = opposite_z;
    for (var at = 0u; at < 4u; at++) {
        let halves = vec4<u32>(all[at] + 0.5);
        if any(halves.xy != vec2<u32>(0u)) {
            let z = vec2<u32>(all_z[at] + 0.5);
            return vec3<u32>(halves.x | (halves.y << 16u), halves.z | (halves.w << 16u), z.x | (z.y << 16u));
        }
    }
    return vec3<u32>(0u);
}

// What `world.wgsl` makes of a face at the pixel's middle, where its own ray
// meets the face's plane, and of a blended one behind the fog in front of it.
fn face_color(in: VolumeFragment, grid: VolumeGrid, face: vec2<u32>) -> vec4<f32> {
    return hit_color(in, grid, kept_hit(grid, face, in.point, volume_direction(in.point, in.eye)));
}

#ifdef FOG_APART
// What the distance fog hides of the face `hit_color` last shaded.
var<private> face_hidden: f32;
#endif
#ifdef BLENDED_CELLS
#ifdef GLASS_REFRACTION
// Fogged premultiplied refracted background behind the face `hit_color` last shaded.
var<private> face_behind: vec4<f32>;
#endif
#endif

fn hit_color(in: VolumeFragment, grid: VolumeGrid, hit: VolumeHit) -> vec4<f32> {
#ifdef BLENDED_CELLS
    let color = world_color(meshed(in, grid, hit), !hit.back, false, false);
#ifdef SUBMERGED
#ifdef GLASS_REFRACTION
    face_behind = face_glass_behind;
#endif
    return color;
#else
    let place = vec3<f32>(in.clip.xy, depth_of(in, vec4<f32>(hit.point, 1.0)));
#ifdef FOG_APART
    face_hidden = hidden_at(place);
#endif
#ifdef GLASS_REFRACTION
    if face_glass_behind.a > 0.0 {
        let straight = face_glass_behind.rgb / max(face_glass_behind.a, 1e-4);
        face_behind = vec4<f32>(fogged(vec4<f32>(straight, 1.0), place).rgb * face_glass_behind.a, face_glass_behind.a);
    } else {
        face_behind = vec4<f32>(0.0);
    }
#endif
    return fogged(color, place);
#endif
#else
    return world_color(meshed(in, grid, hit), !hit.back, false, true);
#endif
}

#ifndef BLENDED_CELLS
struct CellsOut {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef GUIDES
    // As `OpaqueOut`.
    @location(2) diffuse_albedo: vec4<f32>,
    @location(3) specular_albedo: vec4<f32>,
    @location(4) normal_roughness: vec4<f32>,
#endif
    @builtin(frag_depth) depth: f32,
    @builtin(sample_mask) covers: u32,
};

// The surface of `face`, shaded and `guided` by now, for the samples `covers`
// of the pixel, as deep as the ray `at` so many pixels from its middle meets it.
fn covered(in: VolumeFragment, grid: VolumeGrid, face: vec2<u32>, covers: u32, at: vec2<f32>, color: vec3<f32>) -> CellsOut {
    let point = select(
        rays_across(box_across(in.point, in.clip_w), at, in.eye).point,
        in.point,
        all(at == vec2<f32>(0.0)),
    );
    let place = vec4<f32>(kept_hit(grid, face, point, volume_direction(point, in.eye)).point, 1.0);
    var out: CellsOut;
    out.covers = covers;
    out.depth = clamp(depth_of(in, place), 0.0, 1.0);
    out.color = vec4<f32>(color, 1.0);
#ifdef MOTION
    out.motion = surface_motion_output(in.clip + vec4<f32>(at, 0.0, 0.0), previous_of(in, place));
#endif
#ifdef GUIDES
    var guides: OpaqueOut;
    write_guides(&guides);
    out.diffuse_albedo = guides.diffuse_albedo;
    out.specular_albedo = guides.specular_albedo;
    out.normal_roughness = guides.normal_roughness;
#endif
    return out;
}

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_world_opaque(in: VolumeFragment) -> CellsOut {
    let grid = volume_grid(parts[in.part].palette);
    let own = kept_at(vec2<i32>(in.clip.xy));
    let covers = samples_kept(in, grid, own.xy, own_drawer(in.part));
    var next = select(vec3<u32>(0u), own, covers != 0u);
    var color = vec3<f32>(0.0);
#ifdef GUIDES
    var described: Surface;
#endif
    for (var turn = 0u; turn < 4u; turn++) {
        let face = quad_face(in.clip.xy, next);
        if face.x == 0u {
            break;
        }
        let is_own = next.x != 0u && is_one_surface(face, next);
        // In the cell its own ray meets.
        let shaded = face_color(in, grid, select(face.xy, own.xy, is_own));
        if is_own {
            next = vec3<u32>(0u);
            color = shaded.rgb;
#ifdef GUIDES
            described = guided;
#endif
        }
    }
    if covers == 0u {
        discard;
        return CellsOut();
    }
#ifdef GUIDES
    guided = described;
#endif
    return covered(in, grid, own.xy, covers, vec2<f32>(0.0), color);
}

// The surfaces that samples see beside their pixel's own (`edge_vertex`).
@vertex
fn vs_edges(@location(0) surface: vec4<u32>, @builtin(vertex_index) vertex: u32) -> VolumeFragment {
    return edge_vertex(surface, vertex >> 2u, vertex & 3u);
}

// Each is drawn over a whole quad, whose pixels shade it together.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_edges(in: VolumeFragment) -> CellsOut {
    let grid = volume_grid(parts[in.part].palette);
    let hit = kept_hit(grid, in.edge.yz, in.point, volume_direction(in.point, in.eye));
    let color = hit_color(in, grid, cell_met(grid, hit)).rgb;
    let covers = samples_beside(in);
    if covers == 0u {
        discard;
        return CellsOut();
    }
    return covered(in, grid, in.edge.yz, covers, samples_midst(covers), color);
}
#else
// The most blended faces a pixel shows, or its samples together where they do
// not see the same: those farther are left out.
const MOST_FACES: u32 = 16u;

@fragment
fn fs_world(in: VolumeFragment) -> BlendedOut {
    let box = box_across(in.point, in.clip_w);
    let grid = volume_grid(parts[in.part].palette);
    let samples = blended_rays(in);
    var behind = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
    let drawer = own_drawer(in.part);
    let of_each = MOST_FACES / max(samples, 1u);

    // The faces each ray meets, nearest first, and which there are.
    var faces: array<vec3<u32>, MOST_FACES>;
    var held = 0u;
    var nearest = vec4<f32>(0.0);
    for (var index = 0u; index < samples; index++) {
        follow_ray(in, index, samples);
        let rays = rays_across(box, blended_place(index, samples), in.eye);
        let direction = volume_direction(rays.point, rays.eye);
        let start = near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w));
        var sight = volume_sight(grid, rays.point, direction, start, true);
        var count = 0u;
        while count < of_each {
            let hit = volume_next(grid, rays.point, direction, &sight);
            let place = vec4<f32>(hit.point, 1.0);
            let is_behind = depth_behind(depth_of(in, place), behind);
#ifdef ONE_SAMPLE
            if !hit.found || is_behind {
                break;
            }
            let means = face_seen(grid, hit, rays, cells_origin(in.part), SEES_SHOWN);
            if means == FACE_STOPS {
                break;
            }
#else
            if !hit.found {
                break;
            }
            let means = face_seen(grid, hit, rays, cells_origin(in.part), SEES_SHOWN);
            if is_behind || means == FACE_STOPS {
                if index == 0u && means == FACE_STOPS && is_scene(in, hit, rays, behind) {
                    behind = DEPTH_FAR;
                }
                break;
            }
#endif
            if means != FACE_BLENDED || hit_drawer(grid, hit) != drawer {
                continue;
            }
            nearest = select(nearest, place, held == 0u);
            faces[index * of_each + count] = kept_face(keeper(in.part), hit, true);
            held |= 1u << (index * of_each + count);
            count++;
        }
    }

    var colors: array<vec4<f32>, MOST_FACES>;
#ifdef FOG_APART
    var hidden_faces: array<f32, MOST_FACES>;
#endif
#ifdef GLASS_REFRACTION
    var behind_faces: array<vec4<f32>, MOST_FACES>;
#endif
    var remain = held;
    for (var turn = 0u; turn < 4u * MOST_FACES; turn++) {
        var next = vec3<u32>(0u);
        if remain != 0u {
            next = faces[countTrailingZeros(remain)];
        }
        let face = quad_face(in.clip.xy, next);
        if face.x == 0u {
            break;
        }
        var own = face;
        var these = 0u;
        for (var left = remain; left != 0u; left &= left - 1u) {
            let index = countTrailingZeros(left);
            if is_one_surface(face, faces[index]) {
                own = select(own, faces[index], these == 0u);
                these |= 1u << index;
            }
        }
        remain &= ~these;
        let shaded = face_color(in, grid, own.xy);
        for (var left = these; left != 0u; left &= left - 1u) {
            let slot = countTrailingZeros(left);
            colors[slot] = shaded;
#ifdef FOG_APART
            hidden_faces[slot] = face_hidden;
#endif
#ifdef GLASS_REFRACTION
            behind_faces[slot] = face_behind;
#endif
        }
    }

    var out: BlendedOut;
    if held == 0u {
        discard;
        return out;
    }
    // Each through those before it, as `volume_world.wgsl` `blended_faces`.
    var light = vec3<f32>(0.0);
    var covers = 0.0;
    var covered = 0u;
#ifdef FOG_APART
    var hidden = vec4<f32>(0.0);
#endif
    for (var index = 0u; index < samples; index++) {
        var through = 1.0;
        let first = index * of_each;
        for (var at = first; at < first + of_each && (held & (1u << at)) != 0u; at++) {
            let alpha = saturate(colors[at].a);
            light += colors[at].rgb * (through * alpha);
#ifdef FOG_APART
            hidden += vec4<f32>(colors[at].rgb, 1.0) * (through * alpha * hidden_faces[at]);
#endif
            through *= 1.0 - alpha;
        }
#ifdef GLASS_REFRACTION
        if (held & (1u << first)) != 0u && through > 0.0 {
            let behind_scene = behind_faces[first];
            if behind_scene.a > 0.0 {
                light += behind_scene.rgb * through;
#ifdef FOG_APART
                hidden += vec4<f32>(behind_scene.rgb, behind_scene.a) * (through * hidden_faces[first]);
#endif
                through *= 1.0 - behind_scene.a;
            }
        }
#endif
        covers += 1.0 - through;
        covered |= u32(through < 1.0) << index;
    }
    if covers <= 0.0 {
        discard;
        return out;
    }
    out.color = vec4<f32>(light / covers, covers / f32(countOneBits(covered)));
#ifndef ONE_SAMPLE
    out.covers = select(covered, 15u, samples == 1u);
#endif
#ifdef MOTION
    out.motion = motion_output(in.clip, previous_of(in, nearest), out.color.a);
#endif
#ifdef SUBMERGED
    let row = parts[in.part];
    let place = (row.model * vec4<f32>(nearest.xyz / row.emission.w, 1.0)).xyz;
    out.color = vec4<f32>(out.color.rgb * submerged_light(place - frame.camera.xyz), out.color.a);
    out.surface = submerged_surface(min(depth_of(in, nearest), DEPTH_NEAR), out.color.a);
#endif
#ifdef FOG_APART
    let drawn = f32(countOneBits(covered));
    let fogged_apart = apart_of(vec4<f32>(light / drawn, out.color.a), hidden / drawn);
    out.fog_light = fogged_apart.light;
    out.fog_hidden = fogged_apart.hidden;
    out.fog_covers = fogged_apart.covers;
#endif
    return out;
}
#endif
