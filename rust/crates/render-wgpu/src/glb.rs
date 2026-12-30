//! Decoding an admitted animated-mesh GLB (`animated-mesh-resource/…`) into
//! CPU-side data: the node hierarchy with rest TRS, primitives, skins,
//! materials and, for GLB export, clips. The runtime admitted the bytes (`asset-import`); this reads
//! them and does not re-validate.

use glam::Mat4;

pub use animation_pose::{Channel, Clip as GlbClip, Interp, Path, Trs};

use crate::convert;
use crate::resources::{decode_jpeg, decode_png, decode_webp, DecodedImage};

pub struct GlbNode {
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub rest: Trs,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
}

pub struct GlbPrimitive {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Option<Vec<[f32; 2]>>,
    /// `TEXCOORD_1`.
    pub uvs1: Option<Vec<[f32; 2]>>,
    /// `TANGENT`: xyz and the bitangent's handedness (w = ±1).
    pub tangents: Option<Vec<[f32; 4]>>,
    pub colors: Option<Vec<[f32; 4]>>,
    pub joints: Option<Vec<[u16; 4]>>,
    /// Normalized to sum 1 (a zero sum becomes `(1, 0, 0, 0)`), with the
    /// second set's.
    pub weights: Option<Vec<[f32; 4]>>,
    /// `JOINTS_1` and `WEIGHTS_1`, where some vertex has a weight there.
    pub second: Option<SecondInfluences>,
    pub indices: Vec<u32>,
    pub material: Option<usize>,
    /// For a splat figure's matte inset core (`extras.splatCore`), drawn
    /// opaque inside its splats: what it draws lit.
    pub core: Option<GlbCore>,
    /// A hybrid splat figure's base mesh (`extras.splatBaseMesh`): it takes
    /// the figure's splat colour multiplier.
    pub base: bool,
    /// Its morph targets' position deltas, when it has any.
    pub morphs: Option<GlbMorphs>,
    /// `_HELD`: a garment, and how far each vertex is held to the pose, 1
    /// held and 0 loose (`garments.rs`).
    pub held: Option<Vec<f32>>,
    /// `_OUTSIDE`: 1 at the vertices garments may rest on.
    pub outside: Option<Vec<f32>>,
}

/// A skinned primitive with vertices that are loose (`GlbPrimitive::held`).
pub struct GlbGarment {
    /// Its GLB node, and the primitive in the node's mesh.
    pub key: (u32, u32),
    /// Its material's name, or its node's.
    pub name: String,
}

/// Four more joints a vertex, by skin joint, and their weights.
pub struct SecondInfluences {
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
}

impl GlbPrimitive {
    /// The skin joints that move vertex `vertex` and their weights, four or
    /// eight. Without a skin, morph targets move it in its node's space: it
    /// follows the one joint of a palette that holds the identity
    /// ([`Self::deforms`]).
    pub fn influences(&self, vertex: usize) -> impl Iterator<Item = (u16, f32)> + '_ {
        let first = match (&self.joints, &self.weights) {
            (Some(joints), Some(weights)) => Some((joints[vertex], weights[vertex])),
            (None, None) => Some(([0; 4], [1.0, 0.0, 0.0, 0.0])),
            _ => None,
        };
        let second =
            (self.second.as_ref()).map(|second| (second.joints[vertex], second.weights[vertex]));
        (first.into_iter().chain(second))
            .flat_map(|(joints, weights)| joints.into_iter().zip(weights))
    }

    /// Whether an instance draws vertices of its own for it at `node`: posed
    /// by the node's skin, or, without a skin, moved by its morph targets
    /// and drawn in the node's place. Any other is drawn as uploaded.
    pub fn deforms(&self, node: &GlbNode) -> bool {
        match node.skin {
            Some(_) => self.joints.is_some() && self.weights.is_some(),
            None => self.joints.is_none() && self.morphs.is_some(),
        }
    }
}

/// A primitive's morph targets as the vertices they move: each vertex's
/// nonzero deltas, by the target's place in its mesh.
pub struct GlbMorphs {
    /// Vertex `v`'s deltas are `deltas[starts[v]..starts[v + 1]]`.
    pub starts: Vec<u32>,
    pub deltas: Vec<(u32, [f32; 3])>,
}

impl GlbMorphs {
    /// Vertex `vertex` moved by `weights`.
    pub fn moved(&self, vertex: usize, position: [f32; 3], weights: &[f32]) -> [f32; 3] {
        let mut moved = position;
        let range = self.starts[vertex] as usize..self.starts[vertex + 1] as usize;
        for (target, delta) in &self.deltas[range] {
            let weight = weights.get(*target as usize).copied().unwrap_or(0.0);
            for axis in 0..3 {
                moved[axis] += weight * delta[axis];
            }
        }
        moved
    }

    /// How far any blend of weights from 0 to 1 can move vertex `vertex`,
    /// per axis.
    pub fn reach(&self, vertex: usize) -> [f32; 3] {
        let mut reach = [0.0; 3];
        let range = self.starts[vertex] as usize..self.starts[vertex + 1] as usize;
        for (_, delta) in &self.deltas[range] {
            for axis in 0..3 {
                reach[axis] += delta[axis].abs();
            }
        }
        reach
    }
}

/// A splat figure's core as a lit figure draws it: `_ALBEDO`, decoded to
/// linear light, in place of `COLOR_0`, when the core has one.
pub struct GlbCore {
    pub albedo: Option<Vec<[f32; 4]>>,
}

/// A `POINTS` primitive of Gaussian splats (`docs/splat-characters.md`):
/// each point a Gaussian with its centre, orientation, size, display colour
/// and opacity, and its skin when the primitive is skinned.
pub struct GlbSplats {
    /// `POSITION`: centres, in the primitive's space (bind space when
    /// skinned).
    pub centres: Vec<[f32; 3]>,
    /// `_ROTATION`: unit quaternions, xyzw.
    pub rotations: Vec<[f32; 4]>,
    /// `_SCALE`: the standard deviation along each of the Gaussian's own
    /// axes, in metres.
    pub scales: Vec<[f32; 3]>,
    /// `_COLOR`: sRGB-encoded display colour in rgb, linear opacity in a.
    pub colors: Vec<[f32; 4]>,
    /// `_NORMAL`, when the asset has one: each Gaussian's surface normal,
    /// pointing out of the figure, in the primitive's space.
    pub normals: Option<Vec<[f32; 3]>>,
    /// `_ALBEDO`, when the asset has one: each Gaussian's colour without
    /// its baked shading, sRGB-encoded as `_COLOR` (alpha unread).
    pub albedos: Option<Vec<[f32; 4]>>,
    /// `_GROUP`, when the asset has one: each Gaussian's group, 0 for none.
    pub groups: Option<Vec<u8>>,
    /// `_COLOR_1`/`_ALBEDO_1` and on, while there is a next: the colours an
    /// instance may draw instead of `colors` and `albedos`. `None` for a set
    /// that cannot be read, which draws the base colours.
    pub color_sets: Vec<Option<GlbColorSet>>,
    pub joints: Option<Vec<[u16; 4]>>,
    /// Normalized to sum 1 (a zero sum becomes `(1, 0, 0, 0)`).
    pub weights: Option<Vec<[f32; 4]>>,
    /// For cards (`extras.splatKind = "billboard"`): their tiles and atlas.
    /// A card's `_SCALE` is its half-extents in x and y (z 0), and it has
    /// no `_COLOR` (`colors` is empty).
    pub cards: Option<GlbCards>,
}

/// One more colour set of a splat primitive, as the bytes the renderer
/// keeps, one value per Gaussian in each stream.
pub struct GlbColorSet {
    /// `_COLOR_n`, encoded as `_COLOR`.
    pub colors: Vec<[u8; 4]>,
    /// `_ALBEDO_n`, encoded as `_ALBEDO`, when the set has one.
    pub albedos: Option<Vec<[u8; 4]>>,
}

/// A card primitive's tiles: each card's `_TILE_ORIGIN`, in tiles from
/// the atlas's top left, the tiles' side in atlas pixels and the atlas's
/// texture (`extras.bbsplat`).
pub struct GlbCards {
    pub tiles: Vec<[u16; 2]>,
    pub tile_pixels: u32,
    pub atlas: usize,
    /// The albedo atlas's texture (`extras.bbsplat.albedoTexture`), which a
    /// lit figure draws: the colour without its baked shading, on the same
    /// tiles.
    pub albedo: Option<usize>,
}

pub struct GlbSkin {
    pub joints: Vec<usize>,
    pub(crate) inverse_binds: Vec<Mat4>,
}

impl GlbSkin {
    /// Column-major, one per joint.
    pub fn inverse_binds(&self) -> Vec<[[f32; 4]; 4]> {
        self.inverse_binds
            .iter()
            .copied()
            .map(convert::matrix_columns)
            .collect()
    }
}

pub struct GlbMaterial {
    pub base_color: [f32; 4],
    pub base_color_texture: Option<GlbTextureSlot>,
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    /// Multiplies `emissive`.
    pub emissive_texture: Option<GlbTextureSlot>,
    /// With its `scale`.
    pub normal_texture: Option<(GlbTextureSlot, f32)>,
    /// With its `strength`.
    pub occlusion_texture: Option<(GlbTextureSlot, f32)>,
    pub alpha: GlbAlpha,
    pub double_sided: bool,
    pub unlit: bool,
}

/// A material's use of one texture: which texture, the primitive's uv set it
/// reads (`texCoord`, which `KHR_texture_transform` may override), and the
/// map from that set to the texture's uv (`KHR_texture_transform`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlbTextureSlot {
    pub texture: usize,
    pub transform: UvTransform,
    pub tex_coord: u32,
}

/// An affine uv map, two rows: `u' = a·u + b·v + c`, `v' = d·u + e·v + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvTransform(pub [f32; 6]);

impl UvTransform {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);

    /// `KHR_texture_transform`: translation × rotation × scale, the rotation
    /// counter-clockwise in the image (uv's v points down).
    pub fn of(offset: [f32; 2], rotation: f32, scale: [f32; 2]) -> Self {
        let (sin, cos) = rotation.sin_cos();
        Self([
            cos * scale[0],
            sin * scale[1],
            offset[0],
            -sin * scale[0],
            cos * scale[1],
            offset[1],
        ])
    }

    /// From a texture reference's `KHR_texture_transform` extension object.
    fn from_extension(value: Option<&gltf::json::Value>) -> Self {
        let Some(value) = value else {
            return Self::IDENTITY;
        };
        let pair = |key: &str, default: [f32; 2]| {
            value
                .get(key)
                .and_then(|pair| {
                    Some([pair.get(0)?.as_f64()? as f32, pair.get(1)?.as_f64()? as f32])
                })
                .unwrap_or(default)
        };
        let rotation = value.get("rotation").and_then(gltf::json::Value::as_f64);
        Self::of(
            pair("offset", [0.0, 0.0]),
            rotation.unwrap_or(0.0) as f32,
            pair("scale", [1.0, 1.0]),
        )
    }

    pub fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d, e, f] = self.0;
        [a * uv[0] + b * uv[1] + c, d * uv[0] + e * uv[1] + f]
    }
}

#[derive(Clone, Copy)]
pub enum GlbAlpha {
    Opaque,
    Mask(f32),
    Blend,
}

pub struct GlbTexture {
    pub image: Option<DecodedImage>,
    pub nearest: bool,
    pub repeat: bool,
    /// The sampler's minFilter reads mipmaps, or (unspecified) the texture
    /// is not nearest-filtered.
    pub mipmaps: bool,
    /// Its image's colour reduced, when a material uses it as its emission
    /// map: the indirect light's bake reads the map by its mean. Made with
    /// the decode, so on a preparation worker for a deferred asset.
    pub(crate) thumb: Option<crate::probes::Thumb>,
    /// When cards draw from it as their atlas or albedo atlas, the levels
    /// after its first their minified cards read
    /// (`splats::card_levels`). Made with the decode, so on a preparation
    /// worker for a deferred asset.
    pub(crate) card_levels: Vec<DecodedImage>,
}

pub struct GlbModel {
    pub nodes: Vec<GlbNode>,
    /// Node indices, parents before children.
    pub order: Vec<usize>,
    /// Mesh index to its primitives.
    pub meshes: Vec<Vec<GlbPrimitive>>,
    /// Mesh index to its splat primitives.
    pub splats: Vec<Vec<GlbSplats>>,
    pub skins: Vec<GlbSkin>,
    /// Empty unless decoded `with_clips`: the renderer draws evaluated poses
    /// and never samples a clip.
    pub clips: Vec<GlbClip>,
    pub materials: Vec<GlbMaterial>,
    pub textures: Vec<GlbTexture>,
    /// Its morph targets, and how a pose's weights for them lie.
    pub morphs: animation_pose::MorphLayout,
    /// The primitives that are garments, in the order they are drawn.
    pub garments: Vec<GlbGarment>,
    /// The nodes whose parent link closed a cycle and was cut as the
    /// document decoded (`animation_pose::decode_nodes`), to report.
    pub cut_parents: Vec<usize>,
}

impl animation_pose::Hierarchy for GlbModel {
    fn node_count(&self) -> usize {
        self.nodes.len()
    }

    fn parent(&self, node: usize) -> Option<usize> {
        self.nodes[node].parent
    }

    fn rest(&self, node: usize) -> Trs {
        self.nodes[node].rest
    }

    fn name(&self, node: usize) -> Option<&str> {
        self.nodes[node].name.as_deref()
    }

    fn order(&self) -> &[usize] {
        &self.order
    }

    fn skin_joints(&self) -> Vec<usize> {
        self.skins
            .iter()
            .flat_map(|skin| skin.joints.iter().copied())
            .collect()
    }
}

/// Admitted content is trusted and is not validated again; a document the
/// gltf crate cannot walk is an error, not a panic.
pub(crate) fn decode(bytes: &[u8], with_clips: bool) -> Result<GlbModel, String> {
    std::panic::catch_unwind(|| decode_trusted(bytes, with_clips))
        .unwrap_or_else(|_| Err("glb: the document could not be decoded".to_owned()))
}

fn decode_trusted(bytes: &[u8], with_clips: bool) -> Result<GlbModel, String> {
    let gltf = animation_pose::decode_glb(bytes)?;
    let blob = gltf.blob.as_deref();
    let data = |buffer: gltf::Buffer<'_>| match buffer.source() {
        gltf::buffer::Source::Bin => blob,
        gltf::buffer::Source::Uri(_) => None,
    };
    let document = &gltf.document;

    let (rig_nodes, order, cut_parents) = animation_pose::decode_nodes(document)?;
    let nodes: Vec<GlbNode> = rig_nodes
        .into_iter()
        .zip(document.nodes())
        .map(|(node, source)| GlbNode {
            name: node.name,
            parent: node.parent,
            rest: node.rest,
            mesh: source.mesh().map(|mesh| mesh.index()),
            skin: source.skin().map(|skin| skin.index()),
        })
        .collect();

    let morphs = animation_pose::MorphLayout::of(document);
    let mut meshes = Vec::new();
    let mut splats = Vec::new();
    for mesh in document.meshes() {
        let mut primitives = Vec::new();
        let mut mesh_splats = Vec::new();
        for primitive in mesh.primitives() {
            if is_splat_primitive(&primitive) {
                let color_sets = color_set_count(document, mesh.index(), primitive.index());
                mesh_splats.push(decode_splats(&primitive, color_sets, data)?);
                continue;
            }
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let reader = primitive.reader(data);
            // A triangle primitive with no or empty POSITION is left out, as
            // a non-triangle one is: the import warns of it and measures
            // without it, and nothing here could index its vertices.
            let Some(positions) = reader.read_positions() else {
                continue;
            };
            let positions: Vec<[f32; 3]> = positions.collect();
            if positions.is_empty() {
                continue;
            }
            let positions_len = positions.len();
            // Per-vertex streams are indexed by vertex at install and draw
            // (`animated.rs`), so one whose count is not POSITION's panicked
            // there: it is dropped, as if the primitive had none (normals
            // +Y, tangents generated, unskinned).
            let per_vertex = |len: usize| len == positions_len;
            let normals = reader
                .read_normals()
                .map(Iterator::collect::<Vec<_>>)
                .filter(|normals| per_vertex(normals.len()))
                .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; positions_len]);
            let mut indices: Vec<u32> = match reader.read_indices() {
                Some(indices) => indices.into_u32().collect(),
                None => (0..positions.len() as u32).collect(),
            };
            // Triangles take indices in threes; a tail that is not a whole
            // triangle is ignored here, as the import ignores it, so every
            // consumer (draw, ray-query BLAS, CPU readers) sees whole ones.
            indices.truncate(indices.len() - indices.len() % 3);
            let mut second = (reader.read_joints(1))
                .zip(reader.read_weights(1))
                .map(|(joints, weights)| SecondInfluences {
                    joints: joints.into_u16().collect(),
                    weights: weights.into_f32().collect(),
                })
                .filter(|second| {
                    per_vertex(second.joints.len())
                        && per_vertex(second.weights.len())
                        && second.weights.iter().flatten().any(|weight| *weight > 0.0)
                });
            let weights = reader.read_weights(0).map(|weights| {
                weights
                    .into_f32()
                    .enumerate()
                    .map(|(vertex, w)| {
                        let more = second
                            .as_mut()
                            .and_then(|second| second.weights.get_mut(vertex));
                        let sum: f32 = w.iter().chain(more.as_deref().into_iter().flatten()).sum();
                        if sum > 0.0 {
                            if let Some(more) = more {
                                *more = more.map(|value| value / sum);
                            }
                            w.map(|value| value / sum)
                        } else {
                            [1.0, 0.0, 0.0, 0.0]
                        }
                    })
                    .collect::<Vec<_>>()
            });
            let joints = reader
                .read_joints(0)
                .map(|joints| joints.into_u16().collect::<Vec<_>>());
            // Skinning reads a vertex's joints and weights together: one
            // stream of the wrong count drops both.
            let (joints, weights) = if joints.as_ref().is_none_or(|j| per_vertex(j.len()))
                && weights.as_ref().is_none_or(|w| per_vertex(w.len()))
            {
                (joints, weights)
            } else {
                (None, None)
            };
            let second = second.filter(|_| joints.is_some() && weights.is_some());
            primitives.push(GlbPrimitive {
                uvs: reader
                    .read_tex_coords(0)
                    .map(|uvs| uvs.into_f32().collect()),
                uvs1: reader
                    .read_tex_coords(1)
                    .map(|uvs| uvs.into_f32().collect()),
                tangents: reader
                    .read_tangents()
                    .map(Iterator::collect::<Vec<_>>)
                    .filter(|tangents| per_vertex(tangents.len())),
                colors: reader
                    .read_colors(0)
                    .map(|colors| colors.into_rgba_f32().collect()),
                joints,
                weights,
                second,
                positions,
                normals,
                indices,
                material: primitive.material().index(),
                core: decode_core(&primitive, data)?,
                base: extras(&primitive).is_some_and(|extras| {
                    extras.get("splatBaseMesh").and_then(|base| base.as_bool()) == Some(true)
                }),
                morphs: decode_morphs(&reader, positions_len),
                held: vertex_values(&primitive, data, "HELD", positions_len),
                outside: vertex_values(&primitive, data, "OUTSIDE", positions_len),
            });
        }
        meshes.push(primitives);
        splats.push(mesh_splats);
    }

    let skins = document
        .skins()
        .map(|skin| {
            let joints: Vec<usize> = skin.joints().map(|joint| joint.index()).collect();
            let inverse_binds = match skin.reader(data).read_inverse_bind_matrices() {
                Some(matrices) => matrices.map(|m| Mat4::from_cols_array_2d(&m)).collect(),
                None => vec![Mat4::IDENTITY; joints.len()],
            };
            GlbSkin {
                joints,
                inverse_binds,
            }
        })
        .collect();

    let clips = if with_clips {
        animation_pose::decode_clips(document, &morphs, data)
    } else {
        Vec::new()
    };

    let materials: Vec<GlbMaterial> = document
        .materials()
        .map(|material| {
            let pbr = material.pbr_metallic_roughness();
            let strength = material.emissive_strength().unwrap_or(1.0);
            let slot = |info: gltf::texture::Info<'_>| GlbTextureSlot {
                texture: info.texture().index(),
                transform: info
                    .texture_transform()
                    .map_or(UvTransform::IDENTITY, |transform| {
                        UvTransform::of(transform.offset(), transform.rotation(), transform.scale())
                    }),
                tex_coord: info
                    .texture_transform()
                    .and_then(|transform| transform.tex_coord())
                    .unwrap_or(info.tex_coord()),
            };
            // Normal and occlusion references expose KHR_texture_transform
            // only as raw JSON.
            let ext_tex_coord = |value: Option<&gltf::json::Value>, own: u32| {
                value
                    .and_then(|value| value.get("texCoord"))
                    .and_then(gltf::json::Value::as_u64)
                    .map_or(own, |set| set as u32)
            };
            GlbMaterial {
                base_color: pbr.base_color_factor(),
                base_color_texture: pbr.base_color_texture().map(slot),
                metallic: pbr.metallic_factor(),
                roughness: pbr.roughness_factor(),
                emissive: material.emissive_factor().map(|value| value * strength),
                emissive_texture: material.emissive_texture().map(slot),
                normal_texture: material.normal_texture().map(|normal| {
                    let extension = normal.extension_value("KHR_texture_transform");
                    (
                        GlbTextureSlot {
                            texture: normal.texture().index(),
                            transform: UvTransform::from_extension(extension),
                            tex_coord: ext_tex_coord(extension, normal.tex_coord()),
                        },
                        normal.scale(),
                    )
                }),
                occlusion_texture: material.occlusion_texture().map(|occlusion| {
                    let extension = occlusion.extension_value("KHR_texture_transform");
                    (
                        GlbTextureSlot {
                            texture: occlusion.texture().index(),
                            transform: UvTransform::from_extension(extension),
                            tex_coord: ext_tex_coord(extension, occlusion.tex_coord()),
                        },
                        occlusion.strength(),
                    )
                }),
                alpha: match material.alpha_mode() {
                    gltf::material::AlphaMode::Opaque => GlbAlpha::Opaque,
                    gltf::material::AlphaMode::Mask => {
                        GlbAlpha::Mask(material.alpha_cutoff().unwrap_or(0.5))
                    }
                    gltf::material::AlphaMode::Blend => GlbAlpha::Blend,
                },
                double_sided: material.double_sided(),
                unlit: material.unlit(),
            }
        })
        .collect();

    let emissive: std::collections::HashSet<usize> = (materials.iter())
        .filter_map(|material| material.emissive_texture.map(|slot| slot.texture))
        .collect();
    let mut textures: Vec<GlbTexture> = document
        .textures()
        .map(|texture| {
            // EXT_texture_webp names its own image, preferred over the core
            // source (a fallback, or absent) as the extension specifies.
            let webp = texture
                .extensions()
                .and_then(|extensions| extensions.get("EXT_texture_webp"))
                .and_then(|extension| extension.get("source"))
                .and_then(|source| source.as_u64())
                .and_then(|index| document.images().nth(index as usize));
            let image = webp
                .or_else(|| texture.source())
                .and_then(|image| match image.source() {
                    gltf::image::Source::View { view, mime_type } => {
                        let bytes = data(view.buffer())?
                            .get(view.offset()..view.offset() + view.length())?;
                        match mime_type {
                            "image/png" => decode_png(bytes).ok(),
                            "image/jpeg" => decode_jpeg(bytes).ok(),
                            "image/webp" => decode_webp(bytes).ok(),
                            _ => None,
                        }
                    }
                    gltf::image::Source::Uri { .. } => None,
                });
            let sampler = texture.sampler();
            let nearest = matches!(
                sampler.mag_filter(),
                Some(gltf::texture::MagFilter::Nearest)
            );
            use gltf::texture::MinFilter;
            let thumb = (image.as_ref())
                .filter(|_| emissive.contains(&texture.index()))
                .map(|image| {
                    crate::probes::Thumb::of(&image.rgba, image.width, image.height, true)
                });
            GlbTexture {
                thumb,
                card_levels: Vec::new(),
                image,
                nearest,
                repeat: sampler.wrap_s() == gltf::texture::WrappingMode::Repeat,
                mipmaps: match sampler.min_filter() {
                    None => !nearest,
                    Some(MinFilter::Nearest | MinFilter::Linear) => false,
                    Some(_) => true,
                },
            }
        })
        .collect::<Vec<_>>();
    card_atlas_levels(&splats, &mut textures);

    // A normal-mapped primitive without TANGENT gets MikkTSpace tangents
    // over the normal map's uv set, the space exporters bake normal maps in.
    for primitive in meshes.iter_mut().flatten() {
        let normal_set = primitive
            .material
            .and_then(|material| materials.get(material))
            .and_then(|material| material.normal_texture)
            .map(|(slot, _)| slot.tex_coord);
        if let (Some(set), None) = (normal_set, &primitive.tangents) {
            primitive.tangents = generated_tangents(primitive, set);
        }
    }

    let garments = garments(document, &nodes, &order, &meshes);
    Ok(GlbModel {
        nodes,
        order,
        meshes,
        splats,
        skins,
        clips,
        materials,
        textures,
        morphs,
        cut_parents,
        garments,
    })
}

/// The document's garments, each by where it is drawn.
fn garments(
    document: &gltf::Document,
    nodes: &[GlbNode],
    order: &[usize],
    meshes: &[Vec<GlbPrimitive>],
) -> Vec<GlbGarment> {
    let materials: Vec<Option<&str>> = document.materials().map(|one| one.name()).collect();
    let mut garments = Vec::new();
    for &node in order {
        let row = &nodes[node];
        let (Some(mesh), Some(_)) = (row.mesh, row.skin) else {
            continue;
        };
        for (index, primitive) in meshes[mesh].iter().enumerate() {
            if primitive.held.is_some() {
                let material = primitive.material.and_then(|at| *materials.get(at)?);
                garments.push(GlbGarment {
                    key: (node as u32, index as u32),
                    name: (material.or(row.name.as_deref()))
                        .unwrap_or("unnamed")
                        .to_owned(),
                });
            }
        }
    }
    garments
}

/// Each card atlas's levels, and its albedo atlas's, for the smallest
/// power of two its primitives' tiles share (`splats::card_levels`).
fn card_atlas_levels(splats: &[Vec<GlbSplats>], textures: &mut [GlbTexture]) {
    let mut atlases: std::collections::BTreeMap<(usize, Option<usize>), u32> = Default::default();
    for cards in splats
        .iter()
        .flatten()
        .filter_map(|splats| splats.cards.as_ref())
    {
        let side = atlases
            .entry((cards.atlas, cards.albedo))
            .or_insert(cards.tile_pixels);
        if *side != cards.tile_pixels {
            // Tiles of two sides: the largest power of two dividing both.
            let halvings = |side: u32| side.trailing_zeros().min(16);
            *side = 1 << halvings(*side).min(halvings(cards.tile_pixels));
        }
    }
    for ((atlas, albedo), side) in atlases {
        let Some(colour) = textures
            .get(atlas)
            .and_then(|texture| texture.image.as_ref())
        else {
            continue;
        };
        let albedo_image = albedo
            .and_then(|albedo| textures.get(albedo))
            .and_then(|texture| texture.image.as_ref());
        let (levels, albedo_levels) = crate::splats::card_levels(colour, albedo_image, side);
        textures[atlas].card_levels = levels;
        if let Some(albedo) = albedo.filter(|_| !albedo_levels.is_empty()) {
            textures[albedo].card_levels = albedo_levels;
        }
    }
}

/// MikkTSpace tangents over uv set `set`, or None without that set (or for
/// geometry MikkTSpace cannot process). A vertex the algorithm leaves out
/// keeps +X.
fn generated_tangents(primitive: &GlbPrimitive, set: u32) -> Option<Vec<[f32; 4]>> {
    struct Faces<'a> {
        primitive: &'a GlbPrimitive,
        uvs: &'a [[f32; 2]],
        tangents: Vec<[f32; 4]>,
    }
    impl Faces<'_> {
        fn vertex(&self, face: usize, corner: usize) -> usize {
            self.primitive.indices[face * 3 + corner] as usize
        }
    }
    impl bevy_mikktspace::Geometry for Faces<'_> {
        fn num_faces(&self) -> usize {
            self.primitive.indices.len() / 3
        }
        fn num_vertices_of_face(&self, _face: usize) -> usize {
            3
        }
        fn position(&self, face: usize, corner: usize) -> [f32; 3] {
            self.primitive.positions[self.vertex(face, corner)]
        }
        fn normal(&self, face: usize, corner: usize) -> [f32; 3] {
            self.primitive.normals[self.vertex(face, corner)]
        }
        // MikkTSpace takes v upward (Blender's convention, where glTF
        // exporters compute their tangents); glTF's v points down the image.
        fn tex_coord(&self, face: usize, corner: usize) -> [f32; 2] {
            let [u, v] = self.uvs[self.vertex(face, corner)];
            [u, 1.0 - v]
        }
        fn set_tangent(
            &mut self,
            tangent: Option<bevy_mikktspace::TangentSpace>,
            face: usize,
            corner: usize,
        ) {
            if let Some(tangent) = tangent {
                let vertex = self.vertex(face, corner);
                self.tangents[vertex] = tangent.tangent_encoded();
            }
        }
    }
    let uvs = match set {
        0 => primitive.uvs.as_ref(),
        1 => primitive.uvs1.as_ref(),
        _ => None,
    }?;
    if uvs.len() != primitive.positions.len()
        || primitive
            .indices
            .iter()
            .any(|&index| index as usize >= uvs.len())
    {
        return None;
    }
    let mut faces = Faces {
        primitive,
        uvs,
        tangents: vec![[1.0, 0.0, 0.0, 1.0]; primitive.positions.len()],
    };
    bevy_mikktspace::generate_tangents(&mut faces).ok()?;
    Some(faces.tangents)
}

/// Whether `primitive` is a splat primitive: `POINTS` with `_SCALE`
/// (Gaussians, or cards as admission requires).
pub(crate) fn is_splat_primitive(primitive: &gltf::Primitive<'_>) -> bool {
    primitive.mode() == gltf::mesh::Mode::Points
        && primitive
            .get(&gltf::Semantic::Extras("SCALE".to_owned()))
            .is_some()
}

/// How many colour sets a splat primitive names past its base colours:
/// `_COLOR_1` and on, while there is a next. Read from the names alone, so
/// a set that cannot be read keeps its number.
fn color_set_count(document: &gltf::Document, mesh: usize, primitive: usize) -> u32 {
    let attributes = &document.as_json().meshes[mesh].primitives[primitive].attributes;
    (1u32..)
        .take_while(|set| {
            let name = gltf::Semantic::Extras(format!("COLOR_{set}"));
            attributes.contains_key(&gltf::json::validation::Checked::Valid(name))
        })
        .count() as u32
}

fn decode_splats<'a, 's>(
    primitive: &'a gltf::Primitive<'a>,
    color_sets: u32,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
) -> Result<GlbSplats, String> {
    let attribute = |name: &str| {
        primitive
            .get(&gltf::Semantic::Extras(name.to_owned()))
            .ok_or_else(|| format!("glb: splat primitive without _{name}"))
    };
    let centres = floats::<3>(
        primitive
            .get(&gltf::Semantic::Positions)
            .ok_or("glb: splat primitive without POSITION")?,
        data.clone(),
    )?;
    let rotations = floats::<4>(attribute("ROTATION")?, data.clone())?;
    let cards = card_extras(primitive)
        .map(|(tile_pixels, atlas, albedo)| {
            let accessor = attribute("TILE_ORIGIN")?;
            let index = accessor.index();
            let tiles = gltf::accessor::Iter::<[u16; 2]>::new(accessor, data.clone())
                .map(Iterator::collect::<Vec<_>>)
                .ok_or_else(|| format!("glb: accessor {index} has no data"))?;
            Ok::<_, String>(GlbCards {
                tiles,
                tile_pixels,
                atlas,
                albedo,
            })
        })
        .transpose()?;
    // A card's half-extents in x and y; it has no colour of its own.
    let (scales, colors) = if cards.is_some() {
        let halves = floats::<2>(attribute("SCALE")?, data.clone())?;
        (
            halves.into_iter().map(|[x, y]| [x, y, 0.0]).collect(),
            Vec::new(),
        )
    } else {
        (
            floats::<3>(attribute("SCALE")?, data.clone())?,
            floats::<4>(attribute("COLOR")?, data.clone())?,
        )
    };
    let normals = attribute("NORMAL")
        .ok()
        .map(|accessor| floats::<3>(accessor, data.clone()))
        .transpose()?;
    let albedos = attribute("ALBEDO")
        .ok()
        .map(|accessor| floats::<4>(accessor, data.clone()))
        .transpose()?;
    let groups = attribute("GROUP")
        .ok()
        .map(|accessor| {
            let index = accessor.index();
            gltf::accessor::Iter::<u8>::new(accessor, data.clone())
                .map(Iterator::collect::<Vec<u8>>)
                .ok_or_else(|| format!("glb: accessor {index} has no data"))
        })
        .transpose()?;
    let color_sets = if cards.is_some() {
        Vec::new()
    } else {
        let read = |set: u32| {
            let stream = |accessor: gltf::Accessor<'a>| {
                if !is_color_stream(&accessor) {
                    return None;
                }
                let values = floats::<4>(accessor, data.clone()).ok()?;
                let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
                (values.len() == centres.len())
                    .then(|| values.into_iter().map(|value| value.map(byte)).collect())
            };
            Some(GlbColorSet {
                colors: stream(attribute(&format!("COLOR_{set}")).ok()?)?,
                albedos: match attribute(&format!("ALBEDO_{set}")) {
                    Ok(albedo) => Some(stream(albedo)?),
                    Err(_) => None,
                },
            })
        };
        // A set the gltf crate cannot walk is one that cannot be read, as
        // import warned; the figure and its other sets draw.
        (1..=color_sets)
            .map(|set| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(set)))
                    .unwrap_or_default()
            })
            .collect()
    };
    let reader = primitive.reader(data);
    let joints: Option<Vec<[u16; 4]>> = reader
        .read_joints(0)
        .map(|joints| joints.into_u16().collect());
    let weights: Option<Vec<[f32; 4]>> = reader.read_weights(0).map(|weights| {
        weights
            .into_f32()
            .map(|w| {
                let sum: f32 = w.iter().sum();
                if sum > 0.0 {
                    w.map(|value| value / sum)
                } else {
                    [1.0, 0.0, 0.0, 0.0]
                }
            })
            .collect()
    });
    // Every stream is indexed by Gaussian (`splats.rs`), the skin's too, so
    // one of another count would panic there.
    let count = centres.len();
    if [rotations.len(), scales.len()]
        .iter()
        .chain(cards.is_none().then_some(colors.len()).as_ref())
        .chain(cards.as_ref().map(|cards| cards.tiles.len()).as_ref())
        .chain(normals.as_ref().map(Vec::len).as_ref())
        .chain(albedos.as_ref().map(Vec::len).as_ref())
        .chain(groups.as_ref().map(Vec::len).as_ref())
        .chain(joints.as_ref().map(Vec::len).as_ref())
        .chain(weights.as_ref().map(Vec::len).as_ref())
        .any(|len| *len != count)
    {
        return Err("glb: splat attributes differ in count".to_owned());
    }
    Ok(GlbSplats {
        centres,
        rotations,
        scales,
        colors,
        normals,
        albedos,
        groups,
        color_sets,
        joints,
        weights,
        cards,
    })
}

/// A splat core's lit colour, or `None` for any other primitive.
fn decode_core<'a, 's>(
    primitive: &'a gltf::Primitive<'a>,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
) -> Result<Option<GlbCore>, String> {
    let core = extras(primitive).is_some_and(|extras| {
        extras.get("splatCore").and_then(|core| core.as_bool()) == Some(true)
    });
    if !core {
        return Ok(None);
    }
    let albedo = primitive
        .get(&gltf::Semantic::Extras("ALBEDO".to_owned()))
        .map(|accessor| floats::<4>(accessor, data))
        .transpose()?
        .map(|albedo| {
            albedo
                .into_iter()
                .map(|[r, g, b, _]| {
                    [
                        crate::srgb_to_linear(r),
                        crate::srgb_to_linear(g),
                        crate::srgb_to_linear(b),
                        1.0,
                    ]
                })
                .collect()
        });
    Ok(Some(GlbCore { albedo }))
}

/// A primitive's morph targets' nonzero position deltas, each by its
/// target's place in the mesh; `None` without targets or deltas.
fn decode_morphs<'a, 's, F>(
    reader: &gltf::mesh::Reader<'a, 's, F>,
    vertices: usize,
) -> Option<GlbMorphs>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    let mut per_vertex: Vec<Vec<(u32, [f32; 3])>> = vec![Vec::new(); vertices];
    for ((positions, _, _), target) in reader.read_morph_targets().zip(0u32..) {
        for (vertex, delta) in positions.into_iter().flatten().enumerate().take(vertices) {
            if delta != [0.0; 3] {
                per_vertex[vertex].push((target, delta));
            }
        }
    }
    if per_vertex.iter().all(Vec::is_empty) {
        return None;
    }
    let mut starts = Vec::with_capacity(vertices + 1);
    let mut deltas = Vec::new();
    for vertex in per_vertex {
        starts.push(deltas.len() as u32);
        deltas.extend(vertex);
    }
    starts.push(deltas.len() as u32);
    Some(GlbMorphs { starts, deltas })
}

/// A float a vertex of the application-specific attribute `_{name}`.
fn vertex_values<'a, 's>(
    primitive: &gltf::Primitive<'a>,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
    name: &str,
    vertices: usize,
) -> Option<Vec<f32>> {
    let accessor = primitive.get(&gltf::Semantic::Extras(name.to_owned()))?;
    let values: Vec<f32> = gltf::accessor::Iter::<f32>::new(accessor, data)?.collect();
    (values.len() == vertices).then_some(values)
}

/// A primitive's `extras`, read as glTF reads its JSON.
fn extras(primitive: &gltf::Primitive<'_>) -> Option<gltf::json::Value> {
    gltf::json::deserialize::from_str(primitive.extras().as_ref()?.get()).ok()
}

/// A card primitive's tile side, atlas texture and albedo atlas (`extras.splatKind =
/// "billboard"`, `extras.bbsplat`), or `None` for Gaussians.
fn card_extras(primitive: &gltf::Primitive<'_>) -> Option<(u32, usize, Option<usize>)> {
    let extras = extras(primitive)?;
    if extras.get("splatKind")?.as_str()? != "billboard" {
        return None;
    }
    let bbsplat = extras.get("bbsplat")?;
    Some((
        u32::try_from(bbsplat.get("tilePx")?.as_u64()?).ok()?,
        usize::try_from(bbsplat.get("atlasTexture")?.as_u64()?).ok()?,
        bbsplat
            .get("albedoTexture")
            .and_then(|albedo| usize::try_from(albedo.as_u64()?).ok()),
    ))
}

/// Whether a colour set's stream is encoded as one: a VEC4 of floats or
/// normalized unsigned bytes or shorts. Import reports a set with another
/// (`asset-import` `splat_glb.rs` `is_color_stream`).
fn is_color_stream(accessor: &gltf::Accessor<'_>) -> bool {
    use gltf::accessor::{DataType, Dimensions};
    accessor.dimensions() == Dimensions::Vec4
        && match accessor.data_type() {
            DataType::F32 => true,
            DataType::U8 | DataType::U16 => accessor.normalized(),
            _ => false,
        }
}

/// An accessor of `N` components as floats: f32 as it is, normalized
/// integers mapped to [0, 1] or [−1, 1].
fn floats<'a, 's, const N: usize>(
    accessor: gltf::Accessor<'a>,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
) -> Result<Vec<[f32; N]>, String>
where
    [f32; N]: gltf::accessor::Item,
    [u8; N]: gltf::accessor::Item,
    [u16; N]: gltf::accessor::Item,
    [i8; N]: gltf::accessor::Item,
    [i16; N]: gltf::accessor::Item,
{
    use gltf::accessor::{DataType, Iter};
    let index = accessor.index();
    if accessor.dimensions().multiplicity() != N {
        return Err(format!("glb: accessor {index} is not {N} components"));
    }
    let normalized = accessor.normalized();
    let missing = || format!("glb: accessor {index} has no data");
    let values = match accessor.data_type() {
        DataType::F32 => Iter::<[f32; N]>::new(accessor, data)
            .ok_or_else(missing)?
            .collect(),
        DataType::U8 if normalized => Iter::<[u8; N]>::new(accessor, data)
            .ok_or_else(missing)?
            .map(|value| value.map(|c| f32::from(c) / 255.0))
            .collect(),
        DataType::U16 if normalized => Iter::<[u16; N]>::new(accessor, data)
            .ok_or_else(missing)?
            .map(|value| value.map(|c| f32::from(c) / 65535.0))
            .collect(),
        DataType::I8 if normalized => Iter::<[i8; N]>::new(accessor, data)
            .ok_or_else(missing)?
            .map(|value| value.map(|c| (f32::from(c) / 127.0).max(-1.0)))
            .collect(),
        DataType::I16 if normalized => Iter::<[i16; N]>::new(accessor, data)
            .ok_or_else(missing)?
            .map(|value| value.map(|c| (f32::from(c) / 32767.0).max(-1.0)))
            .collect(),
        other => {
            return Err(format!(
                "glb: accessor {index} is {other:?}{}; splat attributes are float or normalized integers",
                if normalized { " normalized" } else { "" }
            ))
        }
    };
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A body whose BIN reads zeros everywhere, as a companion buffer padded
    /// from an empty file is admitted: zero indices, joints, weights,
    /// inverse binds, keys and image bytes decode without a panic.
    #[test]
    fn a_body_of_zeros_decodes() {
        let mut zeros = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        )
        .to_vec();
        let json_end = 20 + u32::from_le_bytes(zeros[12..16].try_into().unwrap()) as usize;
        zeros[json_end + 8..].fill(0);
        let model = decode(&zeros, true).expect("a body of zeros decodes");
        assert!(!model.skins.is_empty() && !model.clips.is_empty());
    }

    fn textured_glb(image: &[u8], mime_type: &str) -> Vec<u8> {
        glb_with_texture(image, mime_type, r#"{"source":0}"#)
    }

    /// One embedded image and one texture (`texture`, as JSON) on a material.
    fn glb_with_texture(image: &[u8], mime_type: &str, texture: &str) -> Vec<u8> {
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"extensionsUsed":["EXT_texture_webp"],"scene":0,"scenes":[{{"nodes":[]}}],"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteLength":{}}}],"images":[{{"bufferView":0,"mimeType":"{}"}}],"textures":[{}],"materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}]}}"#,
            image.len(),
            image.len(),
            mime_type,
            texture
        );
        let mut json = json.into_bytes();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let mut bin = image.to_vec();
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let mut bytes = Vec::new();
        for word in [
            0x4654_6c67,
            2,
            (28 + json.len() + bin.len()) as u32,
            json.len() as u32,
            0x4e4f_534a,
        ] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend(json);
        bytes.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0x004e_4942u32.to_le_bytes());
        bytes.extend(bin);
        bytes
    }

    /// One mesh of three primitives sharing four indices: one with three
    /// positions, one with no POSITION and, with `empty_positions`, one whose
    /// POSITION has no items.
    fn uneven_primitives_glb(empty_positions: bool) -> Vec<u8> {
        let mut bin = Vec::new();
        for value in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        for index in [0u32, 1, 2, 0] {
            bin.extend_from_slice(&index.to_le_bytes());
        }
        let empty = if empty_positions {
            r#",{"attributes":{"POSITION":2},"indices":1}"#
        } else {
            ""
        };
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"buffers":[{{"byteLength":52}}],"bufferViews":[{{"buffer":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":16}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},{{"bufferView":1,"componentType":5125,"count":4,"type":"SCALAR"}},{{"bufferView":0,"componentType":5126,"count":0,"type":"VEC3"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}},{{"attributes":{{}},"indices":1}}{empty}]}}]}}"#
        );
        let mut json = json.into_bytes();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let mut bytes = Vec::new();
        for word in [
            0x4654_6c67,
            2,
            (28 + json.len() + bin.len()) as u32,
            json.len() as u32,
            0x4e4f_534a,
        ] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend(json);
        bytes.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0x004e_4942u32.to_le_bytes());
        bytes.extend(bin);
        bytes
    }

    fn check_uneven_primitives(bytes: &[u8]) {
        let model = decode(bytes, false).unwrap();
        assert_eq!(
            model.meshes[0].len(),
            1,
            "only the primitive with positions"
        );
        let primitive = &model.meshes[0][0];
        assert_eq!(primitive.indices, [0, 1, 2], "whole triangles only");
        assert!(primitive
            .indices
            .iter()
            .all(|&index| (index as usize) < primitive.positions.len()));
    }

    /// A triangle primitive with no POSITION is left out, as the import
    /// leaves it out, instead of keeping indices no vertex answers; an index
    /// tail that is not a whole triangle is dropped.
    #[test]
    fn a_primitive_without_positions_is_left_out_and_a_partial_triangle_dropped() {
        check_uneven_primitives(&uneven_primitives_glb(false));
    }

    /// gltf 1.4.1 reads a zero-count accessor as no items in release, but its
    /// own overflow check panics on one in a debug build, so this runs in
    /// release only (`cargo test --release`).
    #[cfg(not(debug_assertions))]
    #[test]
    fn a_primitive_with_empty_positions_is_left_out() {
        check_uneven_primitives(&uneven_primitives_glb(true));
    }

    /// One primitive (`mode`, `attributes` as JSON naming the accessors
    /// below) over 64 bytes of floats: three positions (accessor 0), and two
    /// items each of VEC3, VEC4 and u16 VEC4 (accessors 1-3), three VEC4
    /// (accessor 4).
    fn counted_glb(mode: u32, attributes: &str) -> Vec<u8> {
        let mut bin = Vec::new();
        for index in 0..16 {
            bin.extend_from_slice(&(index as f32 * 0.1).to_le_bytes());
        }
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"buffers":[{{"byteLength":64}}],"bufferViews":[{{"buffer":0,"byteLength":64}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}},{{"bufferView":0,"componentType":5126,"count":2,"type":"VEC3"}},{{"bufferView":0,"componentType":5126,"count":2,"type":"VEC4"}},{{"bufferView":0,"componentType":5123,"count":2,"type":"VEC4"}},{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC4"}}],"meshes":[{{"primitives":[{{"mode":{mode},"attributes":{attributes}}}]}}]}}"#
        );
        let mut json = json.into_bytes();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let mut bytes = Vec::new();
        for word in [
            0x4654_6c67,
            2,
            (28 + json.len() + bin.len()) as u32,
            json.len() as u32,
            0x4e4f_534a,
        ] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend(json);
        bytes.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0x004e_4942u32.to_le_bytes());
        bytes.extend(bin);
        bytes
    }

    /// #11569: a triangle primitive's NORMAL, TANGENT, JOINTS_0 or
    /// WEIGHTS_0 with fewer items than POSITION is dropped, as if absent,
    /// instead of being indexed past its end at install.
    #[test]
    fn per_vertex_streams_of_another_count_are_dropped() {
        let model = decode(
            &counted_glb(
                4,
                r#"{"POSITION":0,"NORMAL":1,"TANGENT":2,"JOINTS_0":3,"WEIGHTS_0":2}"#,
            ),
            false,
        )
        .unwrap();
        let primitive = &model.meshes[0][0];
        assert_eq!(primitive.normals, [[0.0, 1.0, 0.0]; 3]);
        assert!(primitive.tangents.is_none());
        assert!(primitive.joints.is_none() && primitive.weights.is_none());
        // Of POSITION's count, they are kept.
        let model = decode(
            &counted_glb(4, r#"{"POSITION":0,"TANGENT":4,"WEIGHTS_0":4}"#),
            false,
        )
        .unwrap();
        let primitive = &model.meshes[0][0];
        assert_eq!(primitive.tangents.as_ref().map(Vec::len), Some(3));
        assert_eq!(primitive.weights.as_ref().map(Vec::len), Some(3));
    }

    /// #11569: a splat primitive's JOINTS_0 or WEIGHTS_0 of another count
    /// than its centres joins the count refusal instead of being indexed
    /// past its end by Gaussian.
    #[test]
    fn splat_skin_streams_of_another_count_are_refused() {
        let splat = |skin: &str| {
            decode(
                &counted_glb(
                    0,
                    &format!(r#"{{"POSITION":0,"_ROTATION":4,"_SCALE":0,"_COLOR":4{skin}}}"#),
                ),
                false,
            )
        };
        assert!(splat("").is_ok());
        for skin in [r#","JOINTS_0":3"#, r#","WEIGHTS_0":2"#] {
            assert_eq!(
                splat(skin).err().as_deref(),
                Some("glb: splat attributes differ in count"),
                "{skin}"
            );
        }
    }

    /// A quad facing +Z with u along +X and v down the image (glTF): the
    /// standard layout has tangent +X and handedness +1 (bitangent
    /// cross(N, T) = +Y, up the image, as glTF normal maps expect); with u
    /// mirrored the tangent follows -X and the handedness flips.
    #[test]
    fn generated_tangents_follow_gltf_uv_conventions() {
        let quad = |u: [f32; 4]| GlbPrimitive {
            positions: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
            ],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: Some(vec![[u[0], 1.0], [u[1], 1.0], [u[2], 0.0], [u[3], 0.0]]),
            uvs1: None,
            tangents: None,
            colors: None,
            joints: None,
            weights: None,
            second: None,
            indices: vec![0, 1, 2, 0, 2, 3],
            material: None,
            core: None,
            base: false,
            morphs: None,
            held: None,
            outside: None,
        };
        for tangent in generated_tangents(&quad([0.0, 1.0, 1.0, 0.0]), 0).unwrap() {
            assert!(
                (tangent[0] - 1.0).abs() < 1e-5 && tangent[3] == 1.0,
                "{tangent:?}"
            );
        }
        for tangent in generated_tangents(&quad([1.0, 0.0, 0.0, 1.0]), 0).unwrap() {
            assert!(
                (tangent[0] + 1.0).abs() < 1e-5 && tangent[3] == -1.0,
                "{tangent:?}"
            );
        }
        assert!(generated_tangents(&quad([0.0, 1.0, 1.0, 0.0]), 1).is_none());
    }

    #[test]
    fn webp_textures_decode_from_the_extension_source_or_a_webp_core_source() {
        let rgba: Vec<u8> = (0..64u8)
            .flat_map(|index| [index * 4, 255 - index * 4, 90, 255 - index])
            .collect();
        let mut webp = Vec::new();
        image_webp::WebPEncoder::new(&mut webp)
            .encode(&rgba, 8, 8, image_webp::ColorType::Rgba8)
            .unwrap();
        for texture in [
            // The extension's own source, with no core source.
            r#"{"extensions":{"EXT_texture_webp":{"source":0}}}"#,
            // A core source whose image is WebP.
            r#"{"source":0}"#,
        ] {
            let model = decode(&glb_with_texture(&webp, "image/webp", texture), false).unwrap();
            let image = model.textures[0]
                .image
                .as_ref()
                .unwrap_or_else(|| panic!("{texture}: webp image decoded"));
            assert_eq!((image.width, image.height), (8, 8));
            assert_eq!(image.rgba, rgba, "{texture}: lossless pixels");
        }
    }

    #[test]
    fn embedded_jpeg_and_png_material_textures_keep_their_pixels() {
        let rgb = [240, 20, 10].repeat(64);
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, 100)
            .encode(&rgb, 8, 8, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        let rgba = [240, 20, 10, 255].repeat(64);
        let png = crate::resources::encode_png(8, 8, &rgba).unwrap();
        for (bytes, mime) in [(&jpeg, "image/jpeg"), (&png, "image/png")] {
            let model = decode(&textured_glb(bytes, mime), false).unwrap();
            assert_eq!(
                model.materials[0].base_color_texture,
                Some(GlbTextureSlot {
                    texture: 0,
                    transform: UvTransform::IDENTITY,
                    tex_coord: 0,
                })
            );
            let image = model.textures[0]
                .image
                .as_ref()
                .expect("embedded image decoded");
            assert_eq!((image.width, image.height), (8, 8));
            assert_eq!(image.rgba.len(), rgba.len());
            for pixel in image.rgba.as_chunks::<4>().0 {
                for channel in 0..3 {
                    assert!(pixel[channel].abs_diff(rgba[channel]) <= 3);
                }
                assert_eq!(pixel[3], 255);
            }
        }
    }

    #[test]
    fn texture_transforms_scale_then_rotate_counter_clockwise_then_offset() {
        let transform = UvTransform::of([0.5, 0.25], std::f32::consts::FRAC_PI_2, [2.0, 3.0]);
        // +u, scaled to 2, turns counter-clockwise in the image: up, -v.
        let [u, v] = transform.apply([1.0, 0.0]);
        assert!(
            (u - 0.5).abs() < 1e-6 && (v - (0.25 - 2.0)).abs() < 1e-6,
            "{u} {v}"
        );
        // +v (down the image), scaled to 3, turns to +u.
        let [u, v] = transform.apply([0.0, 1.0]);
        assert!((u - 3.5).abs() < 1e-6 && (v - 0.25).abs() < 1e-6, "{u} {v}");
        assert_eq!(
            UvTransform::of([0.0, 0.0], 0.0, [1.0, 1.0]),
            UvTransform::IDENTITY
        );
    }
}
