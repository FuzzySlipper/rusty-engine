//! Voxel volumes in the ray scene (`ray_scene.rs`): rays walk a volume's
//! cells, so the sun's traced shadows, traced occlusion and ray-traced global
//! illumination meet a volume where they meet a mesh of the same cells, as it
//! stands, after it is carved and after it moves.

mod support;
mod terrain;

use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_wgpu::{
    Gpu, OffscreenTarget, ReferenceLight, ReferenceLobes, ReferencePart, ReferenceRequest,
    RendererOptions,
};
use support::*;
use terrain::Terrain;

const FLOOR: u64 = 1;
const SUN: u64 = 2;
const SKY: u64 = 3;
const GLASS: u64 = 4;
const BODY: u64 = 10;
/// Frames that fill the world cache, or empty it of a scene that was, and let
/// the temporal stage gather them.
const SETTLING_FRAMES: u32 = 120;
/// The pixels across a block of a noisy picture.
const BLOCK: u32 = 20;

const DIMS: [u32; 3] = [40, 22, 12];
const STANDS: [f32; 3] = [-2.5, 0.0, -5.5];
const STANDS_AFTER: [f32; 3] = [-1.8, 0.0, -5.0];

/// A wall with a doorway and a shelf along it, one cell thick.
fn whole([x, y, z]: [u32; 3]) -> bool {
    let wall = z == 3 && !((16..24).contains(&x) && y < 15);
    let shelf = y == 17 && z >= 3;
    let post = x == 4 && z == 9 && y < 17;
    wall || shelf || post
}

/// The boxes the carve empties: a hole in the wall, and its top.
const CARVED: [VolumeBox; 2] = [
    VolumeBox {
        min: [28, 4, 0],
        max: [36, 16, 4],
    },
    VolumeBox {
        min: [0, 20, 0],
        max: DIMS,
    },
];

fn carved(cell: [u32; 3]) -> bool {
    let within = |hole: &VolumeBox| {
        (0..3).all(|axis| (hole.min[axis]..hole.max[axis]).contains(&cell[axis]))
    };
    whole(cell) && !CARVED.iter().any(within)
}

/// The faces of the cells `solid` holds for that no other covers.
fn faces(solid: fn([u32; 3]) -> bool) -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let holds = |at: [i64; 3]| {
        (0..3).all(|axis| (0..i64::from(DIMS[axis])).contains(&at[axis]))
            && solid(at.map(|at| at as u32))
    };
    let [across, up, deep] = DIMS.map(i64::from);
    for at in (0..across)
        .flat_map(|x| (0..up).flat_map(move |y| (0..deep).map(move |z| [x, y, z])))
        .filter(|at| holds(*at))
    {
        for (axis, side) in (0..3).flat_map(|axis| [(axis, 0), (axis, 1)]) {
            let mut beside = at;
            beside[axis] += side * 2 - 1;
            if holds(beside) {
                continue;
            }
            let base = (positions.len() / 3) as u32;
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for (du, dv) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                let mut corner = at;
                corner[axis] += side;
                corner[u] += du;
                corner[v] += dv;
                positions.extend(corner.map(|at| at as f32 * CELL));
                let mut normal = [0.0; 3];
                normal[axis] = (side * 2 - 1) as f32;
                normals.extend_from_slice(&normal);
                uvs.extend_from_slice(&[0.0, 0.0]);
            }
            let turns = if side == 1 {
                [0, 1, 2, 0, 2, 3]
            } else {
                [0, 2, 1, 0, 3, 2]
            };
            indices.extend(turns.map(|corner| base + corner));
        }
    }
    let groups = [(0, indices.len() as u32)];
    payload(positions, normals, uvs, indices, &groups)
}

fn around(sun: f32, sky: f32) -> Vec<RenderDiff> {
    let light = |handle, light| RenderDiff::CreateLight {
        handle: RenderHandle::new(handle),
        parent: None,
        light,
    };
    vec![
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.8, 0.8, 0.8, 1.0], None),
        },
        RenderDiff::DefineMaterial {
            material: material(VOLUME_MATERIAL, [0.9, 0.3, 0.1, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-20.0, -0.2, -20.0], [20.0, 0.0, 20.0], |_| 0),
            "material/floor",
        ),
        instance(
            FLOOR,
            None,
            "mesh/floor",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
        light(
            SUN,
            LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: sun,
                enabled: true,
                // Through the doorway toward the camera.
                direction: [0.35, -1.0, 0.8],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        ),
        light(
            SKY,
            LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: sky,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        ),
    ]
}

/// A pane before the wall, in its shadow and out of it, which traces the sun
/// itself.
fn pane() -> Vec<RenderDiff> {
    vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Blend,
                ..material("material/pane", [0.2, 0.7, 0.9, 0.7], None)
            },
        },
        static_mesh(
            "mesh/pane",
            box_mesh([-3.0, 0.5, -4.0], [3.0, 0.55, -3.4], |_| 0),
            "material/pane",
        ),
        instance(GLASS, None, "mesh/pane", transform([0.0; 3], 0.0, [1.0; 3])),
    ]
}

/// Heightfield ground over the floor, whose pages a ray meets as boxes too
/// (`rusty::terrain_ray`): its bumps reach into the wall's foot.
fn bumps() -> Vec<RenderDiff> {
    let mut ops = vec![RenderDiff::DefineMaterial {
        material: material("material/ground", [0.7, 0.8, 0.6, 1.0], None),
    }];
    let height = |x: f64, z: f64| (0.2 + 0.2 * (x * 1.7).sin() * (z * 1.3).cos()) as f32;
    ops.extend(Terrain::new(height).settle([0.0, -4.0]));
    ops
}

fn moved(at: [f32; 3]) -> RenderDiff {
    RenderDiff::Update {
        handle: RenderHandle::new(BODY),
        transform: Some(transform(at, 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }
}

/// Pictures of a scene without the body, and of each of the body's states as
/// its cells' faces and as a volume.
struct Pictures {
    empty: Vec<u8>,
    states: [(&'static str, [Vec<u8>; 2]); 3],
}

fn pictures(
    gpu: &Gpu,
    settings: RendererSettingsDescriptor,
    frames: u32,
    scene: &dyn Fn() -> Vec<RenderDiff>,
    view: &RendererCompositionCamera,
) -> Pictures {
    let start = || {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings,
                ..RendererOptions::default()
            },
        );
        harness.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, 1);
        harness.renderer.set_ray_gi_without_denoiser(true);
        harness.apply(scene());
        harness
    };
    let settled = |harness: &mut Harness| {
        for _ in 0..frames {
            harness.render(view);
        }
        harness.render(view).1
    };
    let as_faces = |solid, at| {
        let mut harness = start();
        harness.apply(vec![
            static_mesh("mesh/body", faces(solid), VOLUME_MATERIAL),
            instance(BODY, None, "mesh/body", transform(at, 0.0, [1.0; 3])),
        ]);
        settled(&mut harness)
    };
    let mut harness = start();
    let empty = settled(&mut harness);
    harness.apply(vec![
        volume("volume/body", DIMS, whole),
        volume_instance(BODY, "volume/body", STANDS, None),
    ]);
    let volume_whole = settled(&mut harness);
    let patches = CARVED.map(|region| {
        let [min, max] = [region.min, region.max];
        let mut cells = Vec::new();
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                cells.extend((min[0]..max[0]).map(|x| u16::from(carved([x, y, z]))));
            }
        }
        VolumePatch { region, cells }
    });
    harness.apply(vec![RenderDiff::UpdateVoxelVolume {
        volume: "volume/body".to_owned(),
        edit: VolumeEdit {
            patches: patches.into(),
            occupied: Some(VolumeBox {
                min: [0; 3],
                max: [DIMS[0], CARVED[1].min[1], DIMS[2]],
            }),
            palette: Vec::new(),
            materials: Vec::new(),
        },
    }]);
    let volume_carved = settled(&mut harness);
    harness.apply(vec![moved(STANDS_AFTER)]);
    let volume_moved = settled(&mut harness);
    Pictures {
        empty,
        states: [
            ("whole", [as_faces(whole, STANDS), volume_whole]),
            ("carved", [as_faces(carved, STANDS), volume_carved]),
            ("moved", [as_faces(carved, STANDS_AFTER), volume_moved]),
        ],
    }
}

/// The volume's pictures are the faces' but for `apart` of their pixels,
/// where the two draw an edge a rounding apart.
fn agree(what: &str, pictures: &Pictures, apart: f64) {
    keep(&format!("ray-{what}-empty"), &pictures.empty);
    for (state, [faces, volume]) in &pictures.states {
        keep(&format!("ray-{what}-{state}-faces"), faces);
        keep(&format!("ray-{what}-{state}-volume"), volume);
        let differing = differing_fraction(faces, volume);
        assert!(differing < apart, "{what}, {state}: {differing} differs");
    }
}

#[test]
fn a_volume_stops_rays_as_the_faces_of_its_cells_do() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let plain = RendererSettingsDescriptor {
        ambient_occlusion: AmbientOcclusionMode::Disabled,
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let view = camera([0.6, 2.2, 0.6], 0.0, -24.0);

    // The sun's shadows, on the floor and on a pane that traces its own.
    let sunlit = || [around(3.0, 0.2), pane()].concat();
    let traced = pictures(
        &gpu,
        RendererSettingsDescriptor {
            ray_traced_shadows: true,
            ..plain
        },
        1,
        &sunlit,
        &view,
    );
    agree("sun", &traced, 0.004);
    let grounded = pictures(
        &gpu,
        RendererSettingsDescriptor {
            ray_traced_shadows: true,
            ..plain
        },
        8,
        &|| [around(3.0, 0.2), bumps()].concat(),
        &view,
    );
    agree("ground", &grounded, 0.004);
    let floor = |picture: &[u8]| luminance(picture, 85..130, 0..WIDTH);
    assert!(
        floor(&traced.states[0].1[1]) < floor(&traced.empty) * 0.9,
        "the wall shades the floor before it"
    );

    // Short rays under an even sky.
    let shaded = pictures(
        &gpu,
        RendererSettingsDescriptor {
            ambient_occlusion: AmbientOcclusionMode::RayTraced,
            shadows: false,
            ..plain
        },
        1,
        &|| around(0.0, 1.0),
        &view,
    );
    agree("occlusion", &shaded, 0.01);

    // Paths: the sun's bounce off the wall's back and the sky it hides.
    let paths = pictures(
        &gpu,
        RendererSettingsDescriptor {
            antialiasing: Antialiasing::Temporal,
            global_illumination: GlobalIllumination::RayTraced,
            ..plain
        },
        SETTLING_FRAMES,
        &|| around(1.5, 0.6),
        &view,
    );
    // Each path goes its own way, so blocks of the pictures are compared.
    for (state, [faces, volume]) in &paths.states {
        keep(&format!("ray-paths-{state}-faces"), faces);
        keep(&format!("ray-paths-{state}-volume"), volume);
        for (x, y) in (0..WIDTH / BLOCK).flat_map(|x| (0..HEIGHT / BLOCK).map(move |y| (x, y))) {
            let of = |picture: &[u8]| {
                let across = |at: u32| at * BLOCK..(at + 1) * BLOCK;
                mean(picture, across(x), across(y))
            };
            let (faces, volume) = (of(faces), of(volume));
            assert!(
                (0..3).all(|channel| (faces[channel] - volume[channel]).abs() < 8.0),
                "paths, {state}, block {x} {y}: {faces:?} and {volume:?}"
            );
        }
    }
}

/// The lamp's light: low, so that no sample of a frame is past white.
const LAMP: f32 = 0.2;
const LAMP_FRAMES: u32 = 64;
/// The rows of the lamp's cells that an edit takes away: the nearer half.
const LAMP_LOST: VolumeBox = VolumeBox {
    min: [0, 0, 8],
    max: [DIMS[0], 4, DIMS[2]],
};

fn lamp([_, y, _]: [u32; 3]) -> bool {
    y < 2
}

fn lamp_left(cell: [u32; 3]) -> bool {
    lamp(cell) && cell[2] < LAMP_LOST.min[2]
}

/// The light the floor gets from a slab of glowing cells above it, linear,
/// as their faces or as a volume: whole, and with a part of it gone. The mean
/// of frames as the paths leave them, for a temporal stage takes some of so
/// few bright samples for noise. `tilted`: their normal map turns every normal
/// that way.
fn lamp_light(gpu: &Gpu, as_volume: bool, tilted: Option<[u8; 4]>) -> [f32; 2] {
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                antialiasing: Antialiasing::Off,
                shadows: true,
                global_illumination: GlobalIllumination::RayTraced,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    harness.renderer.set_ray_gi_without_denoiser(true);
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, 1);
    let mut scene = around(0.0, 0.0);
    let normal_map = tilted.map(|normal| {
        let mut texture = harness.resources.filtered_texture(
            "texture/tilted",
            [4, 4],
            &normal.repeat(16),
            TextureFilter::Linear,
            TextureWrap::Repeat,
        );
        texture.payload.as_mut().expect("a payload").color_space = TextureColorSpace::Linear;
        scene.push(RenderDiff::DefineTexture { texture });
        MaterialNormalMapDescriptor {
            texture: "texture/tilted".to_owned(),
            scale: 1.0,
        }
    });
    scene.push(RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            normal_map,
            emission_color: [1.0; 3],
            emission_intensity: LAMP,
            ..material(VOLUME_MATERIAL, [0.0, 0.0, 0.0, 1.0], None)
        },
    });
    let placed = transform([-2.5, 2.0, -3.0], 20.0, [1.0, 1.0, 1.3]);
    let drawn = |mesh| instance(BODY, None, mesh, placed);
    let less = if as_volume {
        scene.push(volume("volume/lamp", DIMS, lamp));
        let mut body = volume_instance(BODY, "volume/lamp", placed.translation, None);
        if let RenderDiff::CreateVoxelVolumeInstance { instance, .. } = &mut body {
            instance.transform = placed;
        }
        scene.push(body);
        let [across, up, deep] = LAMP_LOST.size();
        vec![RenderDiff::UpdateVoxelVolume {
            volume: "volume/lamp".to_owned(),
            edit: VolumeEdit {
                patches: [VolumePatch {
                    region: LAMP_LOST,
                    cells: vec![0; (across * up * deep) as usize],
                }]
                .into(),
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: [DIMS[0], 2, LAMP_LOST.min[2]],
                }),
                palette: Vec::new(),
                materials: Vec::new(),
            },
        }]
    } else {
        scene.push(static_mesh("mesh/lamp", faces(lamp), VOLUME_MATERIAL));
        scene.push(drawn("mesh/lamp"));
        vec![
            static_mesh("mesh/lamp-left", faces(lamp_left), VOLUME_MATERIAL),
            RenderDiff::Destroy {
                handle: RenderHandle::new(BODY),
            },
            drawn("mesh/lamp-left"),
        ]
    };
    let view = camera([0.0, 1.5, 0.0], 0.0, -45.0);
    [scene, less].map(|change| {
        harness.apply(change);
        for _ in 0..SETTLING_FRAMES {
            harness.render(&view);
        }
        let frames = (0..LAMP_FRAMES).map(|_| {
            let lit = harness.render(&view).1;
            let channels = lit.as_chunks::<4>().0;
            let light = channels.iter().map(|pixel| srgb_linear(pixel[1]));
            light.sum::<f32>() / channels.len() as f32
        });
        frames.sum::<f32>() / LAMP_FRAMES as f32
    })
}

#[test]
fn a_volumes_glowing_cells_light_what_faces_them() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let (faces, volume) = (lamp_light(&gpu, false, None), lamp_light(&gpu, true, None));
    assert!(
        faces[1] > 0.05 * LAMP && faces[1] < 0.8 * faces[0],
        "the slab lights the floor to {faces:?}"
    );
    for (faces, volume) in faces.into_iter().zip(volume) {
        assert!(
            (volume / faces - 1.0).abs() < 0.03,
            "its cells light the floor to {volume}, their faces to {faces}"
        );
    }
}

/// A normal map turns none of a glowing cell's face: it gives the light it
/// gives without one, by the faces aimed at and those that paths find.
#[test]
fn a_normal_map_leaves_glowing_cells_their_light() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let flat = lamp_light(&gpu, true, Some([128, 128, 255, 255]));
    // Sixty degrees, along the texture and across it.
    for tilted in [[238, 128, 191, 255], [128, 17, 191, 255]] {
        let light = lamp_light(&gpu, true, Some(tilted));
        println!("flat {flat:?}, turned by {tilted:?} {light:?}");
        for (light, flat) in light.into_iter().zip(flat) {
            assert!(
                (light / flat - 1.0).abs() < 0.005,
                "turned by {tilted:?} its cells give {light}, and flat {flat}"
            );
        }
    }
}

/// The offline reference (`ray_reference.rs`) of the scene around with `body`
/// in it, or `None` where it refuses.
fn reference_with(gpu: &Gpu, scene: Vec<RenderDiff>) -> Option<ReferenceLight> {
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    if let Some((_, refused)) = harness.renderer.ray_reference_refusal() {
        eprintln!("no reference here: {refused}");
        return None;
    }
    harness.apply(scene);
    let view = camera([0.6, 2.2, 0.6], 0.0, -24.0);
    harness
        .renderer
        .set_view_composition(&composition_of(view), 0.0);
    let request = ReferenceRequest {
        width: WIDTH,
        height: HEIGHT,
        samples: 32,
        batches: 16,
        seed: 7,
        surfaces: 6,
        lobes: ReferenceLobes::default(),
    };
    let light = harness.renderer.render_reference(request, 0.0, |_| {});
    Some(light.expect("the reference renders"))
}

#[test]
fn a_volume_is_to_the_reference_what_the_faces_of_its_cells_are() {
    let (_turn, gpu) = ray_gpu();
    let glowing = RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            emission_color: [1.0, 0.5, 0.2],
            emission_intensity: 2.0,
            ..material(VOLUME_MATERIAL, [0.9, 0.3, 0.1, 1.0], None)
        },
    };
    for (what, around) in [
        ("lit", around(1.5, 0.6)),
        ("glowing", [around(0.0, 0.0), vec![glowing]].concat()),
    ] {
        let as_faces = vec![
            static_mesh("mesh/body", faces(carved), VOLUME_MATERIAL),
            instance(BODY, None, "mesh/body", transform(STANDS, 0.0, [1.0; 3])),
        ];
        let as_volume = vec![
            volume("volume/body", DIMS, carved),
            volume_instance(BODY, "volume/body", STANDS, None),
        ];
        let Some(faces) = reference_with(&gpu, [around.clone(), as_faces].concat()) else {
            return;
        };
        let volume = reference_with(&gpu, [around, as_volume].concat()).expect("as the faces'");
        let shares = |shares: Vec<f32>| shares.iter().sum::<f32>() / shares.len() as f32;
        assert!(
            shares(volume.absent()) < 0.001,
            "{what}: the traced scene has it"
        );
        for part in [ReferencePart::Total, ReferencePart::Indirect] {
            let (faces, volume) = (faces.light(part), volume.light(part));
            let whole =
                |light: &[[f32; 3]]| light.iter().flatten().sum::<f32>() / (light.len() * 3) as f32;
            let (all_faces, all_volume) = (whole(&faces), whole(&volume));
            assert!(
                all_faces > 0.0 && (all_volume / all_faces - 1.0).abs() < 0.02,
                "{what}, {part:?}: {all_volume} from the volume, {all_faces} from its faces"
            );
            for (x, y) in (0..WIDTH / BLOCK).flat_map(|x| (0..HEIGHT / BLOCK).map(move |y| (x, y)))
            {
                let block = |light: &[[f32; 3]]| {
                    let rows = y * BLOCK..(y + 1) * BLOCK;
                    let sum: f32 = rows
                        .flat_map(|row| (x * BLOCK..(x + 1) * BLOCK).map(move |at| (row, at)))
                        .map(|(row, at)| light[(row * WIDTH + at) as usize].iter().sum::<f32>())
                        .sum();
                    sum / (BLOCK * BLOCK * 3) as f32
                };
                let (faces, volume) = (block(&faces), block(&volume));
                assert!(
                    (faces - volume).abs() < 0.05 * all_faces.max(faces),
                    "{what}, {part:?}, block {x} {y}: {volume} from the volume, {faces} from its faces"
                );
            }
        }
    }
}
