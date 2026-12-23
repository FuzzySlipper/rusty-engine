//! The forest fixture's four species (`fixtures/csharp-forest`), read as its
//! C# product reads them.

use std::path::Path;

use render_model::*;

use crate::support::{payload, Resources};

pub const SPECIES: [&str; 4] = ["oak", "pine", "birch", "shrub"];

/// How a species is drawn beside its mesh file.
struct Look {
    leaves: &'static str,
    bark: &'static str,
    normal_mapped_leaves: bool,
    bend: f32,
    flutter: f32,
    transmission: [f32; 3],
    leaf_cover: f32,
}

fn look(species: &str) -> Look {
    let look = |leaves,
                bark,
                normal_mapped_leaves,
                [bend, flutter]: [f32; 2],
                transmission,
                leaf_cover| Look {
        leaves,
        bark,
        normal_mapped_leaves,
        bend,
        flutter,
        transmission,
        leaf_cover,
    };
    match species {
        "oak" => look(
            "oak-leaves",
            "oak-bark",
            true,
            [0.012, 0.05],
            [0.75, 0.85, 0.35],
            0.32,
        ),
        "pine" => look(
            "pine-needles",
            "pine-bark",
            false,
            [0.018, 0.03],
            [0.3, 0.4, 0.2],
            0.44,
        ),
        "birch" => look(
            "birch-leaves",
            "birch-bark",
            false,
            [0.035, 0.07],
            [0.95, 1.0, 0.45],
            0.23,
        ),
        "shrub" => look(
            "shrub-leaves",
            "oak-bark",
            false,
            [0.03, 0.03],
            [0.5, 0.6, 0.35],
            0.39,
        ),
        other => panic!("no species {other}"),
    }
}

/// A species' mesh as read: what a card is made of and measured against.
pub struct Tree {
    pub name: &'static str,
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// The share of a leaf card that its leaves cover.
    pub leaf_cover: f32,
}

/// The leaf cards' material slot; the bark's is 0.
pub const LEAVES: u16 = 1;

impl Tree {
    pub fn height(&self) -> f32 {
        self.max[1]
    }

    pub fn center(&self) -> [f32; 3] {
        std::array::from_fn(|axis| (self.min[axis] + self.max[axis]) * 0.5)
    }

    pub fn mesh(&self) -> String {
        format!("mesh/{}", self.name)
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// The mesh file: counts, 36-byte vertices, then the bark's and the leaves'
/// indices.
fn mesh(bytes: &[u8]) -> MeshPayloadDescriptor {
    let [vertices, bark, leaves] = [0, 4, 8].map(|at| word(bytes, at));
    let (mut positions, mut normals, mut uvs, mut colors) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for row in bytes[12..12 + vertices as usize * 36].as_chunks::<36>().0 {
        let float = |at: usize| f32::from_bits(word(row, at * 4));
        positions.extend((0..3).map(float));
        normals.extend((3..6).map(float));
        uvs.extend((6..8).map(float));
        colors.extend(row[32..36].iter().map(|byte| f32::from(*byte) / 255.0));
    }
    let indices = bytes[12 + vertices as usize * 36..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|index| u32::from_le_bytes(*index))
        .collect();
    let mut payload = payload(positions, normals, uvs, indices, &[(0, bark), (1, leaves)]);
    let MeshPayloadSource::Inline { colors: slot, .. } = &mut payload.source else {
        unreachable!("an inline payload")
    };
    *slot = Some(colors.into());
    payload.layout.attributes.push(MeshAttribute {
        name: MeshAttributeName::Color,
        components: 4,
        kind: MeshAttributeKind::F32,
    });
    payload
}

fn texture(
    resources: &mut Resources,
    content: &Path,
    name: &str,
    data: bool,
    wrap: TextureWrap,
) -> RenderDiff {
    let path = content.join(format!("{name}.png"));
    let png = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let mut texture = TextureDescriptor::admit_png_rgba8_resource(
        format!("texture/{name}"),
        &png,
        TextureFilter::Linear,
        wrap,
        1,
    )
    .expect("admit a fixture texture");
    let payload = texture.payload.as_mut().expect("a payload");
    if data {
        payload.color_space = TextureColorSpace::Linear;
    }
    if let TexturePayloadSource::Resource { resource } = &payload.source {
        resources.insert(resource, png);
    }
    RenderDiff::DefineTexture { texture }
}

/// The species' textures, materials and mesh, and what they define.
pub fn define(
    resources: &mut Resources,
    content: &Path,
    name: &'static str,
) -> (Tree, Vec<RenderDiff>) {
    let look = look(name);
    let path = content.join(format!("{name}.mesh"));
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let payload = mesh(&bytes);
    let tree = Tree {
        name,
        min: payload.bounds.min,
        max: payload.bounds.max,
        leaf_cover: look.leaf_cover,
    };
    let bark_normals = format!("{}-normal", look.bark);
    let leaf_normals = format!("{}-normal", look.leaves);
    let mut ops = vec![
        texture(resources, content, look.bark, false, TextureWrap::Repeat),
        texture(resources, content, &bark_normals, true, TextureWrap::Repeat),
        texture(resources, content, look.leaves, false, TextureWrap::Clamp),
    ];
    if look.normal_mapped_leaves {
        ops.push(texture(
            resources,
            content,
            &leaf_normals,
            true,
            TextureWrap::Clamp,
        ));
    }
    let normal_map = |texture: String| MaterialNormalMapDescriptor {
        texture: format!("texture/{texture}"),
        scale: 1.0,
    };
    ops.push(RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            texture: Some(format!("texture/{}", look.bark)),
            normal_map: Some(normal_map(bark_normals)),
            roughness: 0.95,
            wind: Some(MaterialWindDescriptor {
                bend: look.bend,
                flutter: 0.0,
                bow: 0.0,
            }),
            ..RenderMaterialDescriptor::plain(format!("material/{name}-bark"))
        },
    });
    ops.push(RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            texture: Some(format!("texture/{}", look.leaves)),
            normal_map: look.normal_mapped_leaves.then(|| normal_map(leaf_normals)),
            roughness: 0.75,
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            double_sided: true,
            foliage: Some(MaterialFoliageDescriptor {
                transmission: look.transmission,
            }),
            wind: Some(MaterialWindDescriptor {
                bend: look.bend,
                flutter: look.flutter,
                bow: 0.0,
            }),
            ..RenderMaterialDescriptor::plain(format!("material/{name}-leaves"))
        },
    });
    ops.push(RenderDiff::DefineStaticMesh {
        asset: StaticMeshAsset {
            asset: tree.mesh(),
            payload,
            material_slots: vec![
                MeshMaterialSlot {
                    slot: 0,
                    material: format!("material/{name}-bark"),
                },
                MeshMaterialSlot {
                    slot: 1,
                    material: format!("material/{name}-leaves"),
                },
            ],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        },
    });
    (tree, ops)
}
